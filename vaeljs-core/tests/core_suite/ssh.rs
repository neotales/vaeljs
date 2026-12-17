//! Integration tests for the `ssh` built-in through the public `Runtime`.
//!
//! Every connection test uses a deterministic loopback SSH server built with
//! `neotales-ssh`'s public server API. The host key is derived from a fixed
//! seed, the password verifier accepts a fixed test value, and the server never
//! contacts an external host. Host-key failures are exercised by pinning a
//! different valid key, and the server is asserted to have observed no command.
//! No real credential file is read.

use std::fs;
use std::io::Read;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::thread::JoinHandle;
use std::time::Duration;

use neotales_ssh::ServerAuthPolicy;
use neotales_ssh::ServerConfig;
use neotales_ssh::ServerSessions;
use neotales_ssh::authenticate_server;
use neotales_ssh::channel::ChannelTransport;
use neotales_ssh::hostkey::Ed25519Signer;
use neotales_ssh::known_hosts::AppendEntry;
use neotales_ssh::known_hosts::format_append_entry;
use neotales_ssh::known_hosts::format_host_token;
use neotales_ssh::session::SessionDecision;
use neotales_ssh::session::SessionEvent;
use neotales_ssh::session::SessionRequest;
use vaeljs_core::Runtime;

/// Writes a module into a fresh temporary directory and runs it.
fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

/// A test password. It is not a credential and is used only on loopback.
const TEST_PASSWORD: &str = "fixture-password";

/// A non-ASCII test password, used to check UTF-8 encoding on the wire.
const UNICODE_PASSWORD: &str = "pässwörd-🔑";

/// Build the complete Ed25519 host-key blob for a fixed seed.
fn host_key_blob(seed: u8) -> Vec<u8> {
    let mut bytes = [seed; 32];
    Ed25519Signer::from_seed(&mut bytes)
        .public_key_blob()
        .expect("host key blob")
}

/// A JavaScript expression for a `Uint8Array` containing `bytes`.
fn js_bytes(bytes: &[u8]) -> String {
    let items = bytes
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!("Uint8Array.from([{items}])")
}

/// A JavaScript string literal for `value`, with JSON escaping.
fn js_string(value: &str) -> String {
    let mut escaped = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character if character.is_control() => {
                escaped.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => escaped.push(character),
        }
    }
    escaped.push('"');
    escaped
}

/// How much stdout the fixture sends after an accepted `exec`.
enum Reply {
    Fixed(&'static [u8]),
    /// Send stdout, then the exit status, then more stdout, then EOF/CLOSE.
    Split(&'static [u8], &'static [u8]),
    /// Send stdout and the exit status, then CLOSE without a preceding EOF.
    CloseBeforeEof(&'static [u8]),
    /// Send the exit status before all stdout, so the client must keep
    /// collecting and enforce the limit after status.
    BytesAfterStatus(usize),
    /// Accept the request and send nothing, so the client must hit its
    /// `execTimeoutMs` deadline.
    Silent,
    /// Sleep `ms` milliseconds after receiving the exec request before sending
    /// fixed stdout and closing the session.
    Delayed(&'static [u8], u64),
}

/// What the server observed after the client closed the connection.
struct Finished {
    /// Every `exec` command the server accepted, in order.
    commands: Vec<Vec<u8>>,
    /// Authentication proofs the server evaluated. A host-key rejection must
    /// leave this at zero.
    attempts: usize,
}

struct Fixture {
    port: u16,
    observed: mpsc::Receiver<Vec<u8>>,
    attempts: Arc<AtomicUsize>,
    handle: JoinHandle<()>,
}

impl Fixture {
    /// Stop the server and return what it observed.
    fn finish(self) -> Finished {
        self.handle.join().expect("server thread");
        Finished {
            commands: self.observed.try_iter().collect(),
            attempts: self.attempts.load(Ordering::SeqCst),
        }
    }
}

/// Run the deterministic password-authenticated loopback server.
fn password_server(seed: u8, password: &'static str, reply: Reply) -> Fixture {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let port = listener.local_addr().expect("local address").port();
    let (observed, observed_rx) = mpsc::channel();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_auth = Arc::clone(&attempts);
    let handle = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        // Keep a broken client or a test panic from hanging the suite.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
        let mut key_seed = [seed; 32];
        let config = ServerConfig::new(Ed25519Signer::from_seed(&mut key_seed));
        let Ok(mut transport) = config.accept(stream) else {
            return;
        };
        let Ok(policy) = ServerAuthPolicy::new(4).map(|policy| {
            policy.with_password_verifier(move |candidate: &str| {
                attempts_for_auth.fetch_add(1, Ordering::SeqCst);
                candidate == password
            })
        }) else {
            return;
        };
        if authenticate_server(&mut transport, &policy).is_err() {
            return;
        }
        let mut sessions = ServerSessions::with_policy(transport, move |request| {
            if let SessionRequest::Exec { command } = request {
                let _ = observed.send(command.to_vec());
                SessionDecision::accept(0)
            } else {
                SessionDecision::reject()
            }
        });
        serve(&mut sessions, reply);
    });
    Fixture {
        port,
        observed: observed_rx,
        attempts,
        handle,
    }
}

/// Serve one connection's session events until the peer closes.
fn serve<T: ChannelTransport>(sessions: &mut ServerSessions<T>, reply: Reply) {
    loop {
        match sessions.dispatch_one() {
            Ok(SessionEvent::Request {
                session,
                accepted: true,
                ..
            }) => {
                let sent = match reply {
                    Reply::Fixed(bytes) => {
                        sessions.send_data(session, bytes).is_ok()
                            && sessions.send_exit_status(session).is_ok()
                    }
                    Reply::Split(before, after) => {
                        sessions.send_data(session, before).is_ok()
                            && sessions.send_exit_status(session).is_ok()
                            && sessions.connection_mut().write_data(session, after).is_ok()
                    }
                    Reply::CloseBeforeEof(bytes) => {
                        sessions.send_data(session, bytes).is_ok()
                            && sessions.send_exit_status(session).is_ok()
                    }
                    Reply::BytesAfterStatus(total) => {
                        sessions.send_exit_status(session).is_ok()
                            && send_bytes_after_status(sessions, session, total)
                    }
                    Reply::Silent => false,
                    Reply::Delayed(bytes, ms) => {
                        thread::sleep(Duration::from_millis(ms));
                        sessions.send_data(session, bytes).is_ok()
                            && sessions.send_exit_status(session).is_ok()
                    }
                };
                if sent {
                    if matches!(reply, Reply::CloseBeforeEof(_)) {
                        // The session API requires EOF before CLOSE; the
                        // channel writer lets the fixture exercise a peer that
                        // closes first instead.
                        let _ = sessions.connection_mut().send_close(session);
                    } else {
                        let _ = sessions.send_eof(session);
                        let _ = sessions.send_close(session);
                    }
                }
            }
            // A channel close ends one command, not the connection: the client
            // may open another session on the same authenticated transport.
            Ok(SessionEvent::Close { .. }) => {}
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

/// Send `total` bytes through the lower-level channel writer, bypassing the
/// session API's rule that no data may follow `exit-status`.
///
/// The SSH channel layer and the receiving client both allow this ordering;
/// the server convenience wrapper forbids it, so a peer-emulation test needs
/// the channel writer directly.
fn send_bytes_after_status<T: ChannelTransport>(
    sessions: &mut ServerSessions<T>,
    session: u32,
    total: usize,
) -> bool {
    use neotales_ssh::channel::ChannelError;
    use neotales_ssh::channel::WindowError;

    let chunk = vec![b'x'; 32 * 1024];
    let mut remaining = total;
    let mut limit = chunk.len();
    while remaining > 0 {
        let length = remaining.min(limit);
        match sessions
            .connection_mut()
            .write_data(session, &chunk[..length])
        {
            Ok(written) => {
                remaining -= written;
                limit = chunk.len();
            }
            Err(ChannelError::Window(WindowError::Insufficient { available, .. }))
                if available > 0 =>
            {
                limit = usize::try_from(available).unwrap_or(limit).min(chunk.len());
            }
            Err(ChannelError::Window(WindowError::Insufficient { .. })) => {
                match sessions.dispatch_one() {
                    Ok(SessionEvent::WindowAdjusted { .. }) => limit = chunk.len(),
                    // Client stdin EOF must not abort a stdout flood. The
                    // limit test depends on delivering more than
                    // `MAX_OUTPUT_BYTES` after the client half-closes stdin.
                    Ok(SessionEvent::Eof { .. } | SessionEvent::Data { .. }) => {}
                    _ => return false,
                }
            }
            Err(_) => return false,
        }
    }
    true
}

#[test]
fn module_identity_constants_and_no_network_capability_leak() {
    run_js(
        r#"
import { connect, connectSync } from "vael:ssh";
import * as aliased from "vael:ssh";

const registry = Vael.getBuiltInModule("vael:ssh");
if (typeof registry !== "object" || registry === null) throw Error("missing registry module");
if (Vael.getBuiltInModule("vael:ssh") !== registry) throw Error("registry lookup is not cached");
if (!Object.isFrozen(registry)) throw Error("registry module is not frozen");
if (registry.connect !== connect) throw Error("import is not the registry function");
if (registry.connectSync !== connectSync) throw Error("connectSync is not the registry function");
if (aliased.connect !== connect || aliased.connectSync !== connectSync) {
    throw Error("vael: import is not the registry function");
}
const registryNames = Object.keys(registry).sort().join(",");
const moduleNames = Object.keys(aliased).sort().join(",");
if (registryNames !== moduleNames) throw Error("export list drifted: " + registryNames + " / " + moduleNames);
if (registryNames !== "DEFAULT_CONNECT_TIMEOUT_MS,DEFAULT_EXEC_TIMEOUT_MS,MAX_COMMAND_BYTES,MAX_OUTPUT_BYTES,connect,connectSync") {
    throw Error("unexpected v8 ssh exports: " + registryNames);
}
if (registry.MAX_COMMAND_BYTES !== 32768) throw Error("MAX_COMMAND_BYTES");
if (registry.MAX_OUTPUT_BYTES !== 8388608) throw Error("MAX_OUTPUT_BYTES");
if (registry.DEFAULT_CONNECT_TIMEOUT_MS !== 15000) throw Error("DEFAULT_CONNECT_TIMEOUT_MS");
if (registry.DEFAULT_EXEC_TIMEOUT_MS !== 30000) throw Error("DEFAULT_EXEC_TIMEOUT_MS");
if (typeof globalThis.connect === "function" || typeof globalThis.connectSync === "function") {
    throw Error("connect leaked as a global");
}
if (typeof globalThis.fs !== "undefined" || typeof globalThis.env !== "undefined") {
    throw Error("filesystem or environment capability leaked");
}
"#,
    );
}

#[test]
fn trust_is_mandatory_and_never_defaults() {
    let blob = js_bytes(&host_key_blob(7));
    let known_hosts = js_string("[127.0.0.1]:22 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExample");
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";

function expectCode(code, fn) {{
    try {{
        fn();
    }} catch (error) {{
        if (error.name !== "SshError") throw error;
        if (error.code !== code) throw Error(`expected ${{code}}, got ${{error.code}}`);
        return;
    }}
    throw Error("expected " + code);
}}

expectCode("VAEL_SSH_HOST_KEY_REQUIRED", () => connectSync({{
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password: "fixture",
}}));
expectCode("VAEL_SSH_HOST_KEY_REQUIRED", () => connectSync({{
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password: "fixture",
    hostKey: {blob},
    knownHosts: {known_hosts},
}}));
"#
    ));
}

#[test]
fn argument_validation_is_strict_and_does_not_connect() {
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
const base = {{
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password: "fixture",
    hostKey: {blob},
}};

function expectType(fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (!(error instanceof TypeError)) throw error;
        if ("code" in error) throw Error(label + ": unexpected code");
        return;
    }}
    throw Error(label + ": expected TypeError");
}}
function expectRange(fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (!(error instanceof RangeError)) throw error;
        return;
    }}
    throw Error(label + ": expected RangeError");
}}
function expectCode(code, fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (error.name !== "SshError" || error.code !== code) throw error;
        return;
    }}
    throw Error(label + ": expected " + code);
}}

expectType(() => connectSync(), "no argument");
expectType(() => connectSync(base, base), "two arguments");
expectType(() => connectSync(null), "null options");
expectType(() => connectSync([]), "array options");
expectType(() => connectSync({{ ...base, unknownOption: true }}), "unknown option");
expectType(() => connectSync({{ ...base, host: 1 }}), "host type");
expectType(() => connectSync({{ ...base, username: null }}), "username type");
expectType(() => connectSync({{ ...base, password: 1 }}), "password type");
expectType(() => connectSync({{ ...base, privateKey: "text" }}), "privateKey type");
expectCode("VAEL_SSH_HOST_KEY", () => connectSync({{ ...base, hostKey: "text" }}), "bad hostKey string");
expectRange(() => connectSync({{ ...base, port: 0 }}), "port zero");
expectRange(() => connectSync({{ ...base, port: 65536 }}), "port high");
expectRange(() => connectSync({{ ...base, port: 1.5 }}), "port fraction");
expectRange(() => connectSync({{ ...base, connectTimeoutMs: 0 }}), "connect timeout zero");
expectRange(() => connectSync({{ ...base, execTimeoutMs: 600001 }}), "exec timeout high");

expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{ ...base, password: undefined }}), "no auth");
expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{
    ...base,
    privateKey: Uint8Array.from([1, 2, 3]),
}}), "two auth methods");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, passphrase: "x" }}), "passphrase without key");
expectCode("VAEL_SSH_CREDENTIAL", () => connectSync({{
    ...base,
    password: undefined,
    privateKey: new Uint8Array(0),
}}), "empty key");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, password: "\uD800" }}), "lone surrogate password");
expectType(() => connectSync({{ ...base, agent: 1 }}), "agent type");
expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{ ...base, agent: true }}), "two auth methods");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{
    ...base,
    password: undefined,
    agent: true,
    passphrase: "unused",
}}), "agent passphrase");
expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{ ...base, password: undefined, agent: false }}), "agent false alone");
expectCode("VAEL_SSH_HOST_KEY", () => connectSync({{ ...base, hostKey: Uint8Array.from([1, 2, 3]) }}), "bad pin");
expectCode("VAEL_SSH_KNOWN_HOSTS", () => connectSync({{
    ...base,
    hostKey: undefined,
    knownHosts: "not a known-hosts line",
}}), "bad known hosts");
"#
    ));
}

#[test]
fn errors_do_not_echo_passwords_passphrases_or_key_bytes() {
    run_js(
        r#"
import { connectSync } from "vael:ssh";

const password = "UNIQUE-PASSWORD-7f3a9c";
const passphrase = "UNIQUE-PASSPHRASE-2b8d41";
const key = Uint8Array.from([0xde, 0xad, 0xbe, 0xef, 0x11, 0x22]);
const needles = [password, passphrase, "222,173,190,239", "deadbeef"];

function noSecret(fn, code) {
    try {
        fn();
    } catch (error) {
        if (error.name !== "SshError" || error.code !== code) throw error;
        const text = [String(error), String(error.message), String(error.stack)].join("\n");
        for (const needle of needles) {
            if (text.includes(needle)) throw Error("error echoed a secret");
        }
        return;
    }
    throw Error("expected " + code);
}

noSecret(() => connectSync({
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password,
}), "VAEL_SSH_HOST_KEY_REQUIRED");

noSecret(() => connectSync({
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password: undefined,
    privateKey: key,
    passphrase,
    knownHosts: "not a known-hosts line",
}), "VAEL_SSH_KNOWN_HOSTS");

noSecret(() => connectSync({
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password,
    privateKey: key,
}), "VAEL_SSH_AUTH_METHOD");
"#,
    );
}

#[test]
fn a_wrong_host_key_is_refused_before_any_command() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"must not run\n"));
    let wrong = js_bytes(&host_key_blob(8));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
let failed = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: {port},
        username: "fixture",
        password: {password},
        hostKey: {wrong},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }});
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_HOST_KEY") throw error;
    failed = true;
}}
if (!failed) throw Error("connect accepted an untrusted host key");
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        wrong = wrong,
    ));
    // The module must not leave the server a session or command to observe,
    // and it must not have reached authentication.
    let finished = fixture.finish();
    assert!(
        finished.commands.is_empty(),
        "the server accepted a command despite the host-key mismatch"
    );
    assert_eq!(
        finished.attempts, 0,
        "authentication ran before host-key verification"
    );
}

#[test]
fn a_changed_known_hosts_entry_is_refused_before_any_command() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"must not run\n"));
    let wrong_blob = host_key_blob(8);
    let token = format_host_token("127.0.0.1", fixture.port);
    let entry = AppendEntry::plain(&token, &wrong_blob).expect("known-hosts entry");
    let known_hosts = format_append_entry(&entry).expect("known-hosts text");
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
let failed = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: {port},
        username: "fixture",
        password: {password},
        knownHosts: {known_hosts},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }});
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_HOST_KEY") throw error;
    failed = true;
}}
if (!failed) throw Error("connect accepted a changed known-hosts key");
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        known_hosts = js_string(&known_hosts),
    ));
    let finished = fixture.finish();
    assert!(finished.commands.is_empty());
    assert_eq!(
        finished.attempts, 0,
        "authentication ran before known-hosts verification"
    );
}

#[test]
fn a_wrong_password_is_an_authentication_failure() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"must not run\n"));
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
let failed = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: {port},
        username: "fixture",
        password: "wrong",
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }});
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_AUTH") throw error;
    failed = true;
}}
if (!failed) throw Error("connect accepted the wrong password");
"#,
        port = fixture.port,
        blob = blob,
    ));
    let finished = fixture.finish();
    assert!(finished.commands.is_empty());
    assert_eq!(finished.attempts, 1, "the wrong password was not evaluated");
}

#[test]
fn exec_roundtrips_bytes_reuses_the_connection_and_closes() {
    let fixture = password_server(7, UNICODE_PASSWORD, Reply::Fixed(b"fixture stdout\n"));
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync, MAX_COMMAND_BYTES, MAX_OUTPUT_BYTES }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
if (connection.closed) throw Error("new connection is closed");
if (MAX_COMMAND_BYTES !== 32768 || MAX_OUTPUT_BYTES !== 8388608) throw Error("limits");

function text(bytes) {{
    let result = "";
    for (let index = 0; index < bytes.length; index += 1) {{
        result += String.fromCharCode(bytes[index]);
    }}
    return result;
}}

const first = connection.execSync("echo hello");
if (!(first.stdout instanceof Uint8Array)) throw Error("stdout type");
if (text(first.stdout) !== "fixture stdout\n") throw Error("stdout bytes");
if (first.status !== 0) throw Error("status");

const second = connection.execSync("echo héllo");
if (text(second.stdout) !== "fixture stdout\n") throw Error("second stdout");
if (second.status !== 0) throw Error("second status");

connection.closeSync();
connection.closeSync();
if (!connection.closed) throw Error("close did not mark the connection closed");
try {{
    connection.execSync("echo again");
    throw Error("exec after close succeeded");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_CLOSED") throw error;
}}
"#,
        port = fixture.port,
        password = js_string(UNICODE_PASSWORD),
        blob = blob,
    ));
    let finished = fixture.finish();
    assert_eq!(
        finished.commands,
        vec![b"echo hello".to_vec(), "echo héllo".as_bytes().to_vec()],
        "the server did not observe the exact command bytes"
    );
    assert_eq!(finished.attempts, 1);
}

#[test]
fn explicit_known_hosts_text_is_accepted() {
    let fixture = password_server(11, TEST_PASSWORD, Reply::Fixed(b"known-hosts\n"));
    let blob = host_key_blob(11);
    let token = format_host_token("127.0.0.1", fixture.port);
    let entry = AppendEntry::plain(&token, &blob).expect("known-hosts entry");
    let known_hosts = format_append_entry(&entry).expect("known-hosts text");
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    knownHosts: {known_hosts},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.execSync("hostname");
if (result.status !== 0) throw Error("status");
if (result.stdout.length !== 12) throw Error("output length");
connection.closeSync();
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        known_hosts = js_string(&known_hosts),
    ));
    let finished = fixture.finish();
    assert_eq!(finished.commands, vec![b"hostname".to_vec()]);
    assert_eq!(finished.attempts, 1);
}

#[test]
fn oversized_command_is_refused_without_a_round_trip() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"must not run\n"));
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync, MAX_COMMAND_BYTES }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
try {{
    connection.execSync("x".repeat(MAX_COMMAND_BYTES + 1));
    throw Error("oversized command was accepted");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_LIMIT") throw error;
}}
if (connection.closed) throw Error("an argument error closed the connection");
connection.closeSync();
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let finished = fixture.finish();
    assert!(finished.commands.is_empty());
    assert_eq!(finished.attempts, 1, "the connection was not authenticated");
}

#[test]
fn stdout_after_the_exit_status_is_collected() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Split(b"before\n", b"after\n"));
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.execSync("split");
if (result.status !== 0) throw Error("status");
let text = "";
for (let index = 0; index < result.stdout.length; index += 1) {{
    text += String.fromCharCode(result.stdout[index]);
}}
if (text !== "before\nafter\n") throw Error("stdout truncated: " + JSON.stringify(text));
connection.closeSync();
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let finished = fixture.finish();
    assert_eq!(finished.commands, vec![b"split".to_vec()]);
    assert_eq!(finished.attempts, 1);
}

#[test]
fn peer_close_before_eof_returns_the_captured_result() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::CloseBeforeEof(b"close-first\n"));
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.execSync("close-first");
if (result.status !== 0) throw Error("status");
let text = "";
for (let index = 0; index < result.stdout.length; index += 1) {{
    text += String.fromCharCode(result.stdout[index]);
}}
if (text !== "close-first\n") throw Error("stdout " + JSON.stringify(text));
connection.closeSync();
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let finished = fixture.finish();
    assert_eq!(finished.commands, vec![b"close-first".to_vec()]);
    assert_eq!(finished.attempts, 1);
}

#[test]
fn output_over_the_limit_after_status_closes_the_connection() {
    let fixture = password_server(
        7,
        TEST_PASSWORD,
        Reply::BytesAfterStatus(8 * 1024 * 1024 + 1),
    );
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync, MAX_OUTPUT_BYTES }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 30000,
}});
try {{
    connection.execSync("flood");
    throw Error("oversized output was accepted");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_LIMIT") throw error;
}}
if (!connection.closed) throw Error("output overflow must close the connection");
connection.closeSync();
if (!connection.closed) throw Error("close after overflow");
if (MAX_OUTPUT_BYTES !== 8388608) throw Error("limit constant");
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let finished = fixture.finish();
    assert_eq!(finished.commands, vec![b"flood".to_vec()]);
    assert_eq!(finished.attempts, 1);
}

#[test]
fn a_server_that_never_speaks_ssh_hits_the_connect_deadline() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let port = listener.local_addr().expect("address").port();
    let handle = thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        // The client sends an SSH identification and waits for ours. Keep
        // reading until the client gives up and closes its side; returning
        // early would drop the socket and turn the deadline into a reset.
        let mut buffer = [0_u8; 256];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    });
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
let failed = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: {port},
        username: "fixture",
        password: "fixture",
        hostKey: {blob},
        connectTimeoutMs: 200,
    }});
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_TIMEOUT") throw error;
    failed = true;
}}
if (!failed) throw Error("the stalled server did not hit the connect deadline");
"#,
        port = port,
        blob = blob,
    ));
    handle.join().expect("stalled server thread");
}

#[test]
fn an_exec_that_never_answers_hits_the_exec_deadline() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Silent);
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 200,
}});
let failed = false;
try {{
    connection.execSync("stall");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_TIMEOUT") throw error;
    failed = true;
}}
if (!failed) throw Error("the silent server did not hit the exec deadline");
if (!connection.closed) throw Error("a timed-out exec left the connection usable");
try {{
    connection.execSync("again");
    throw Error("exec after the deadline succeeded");
}} catch (error) {{
    if (error.code !== "VAEL_SSH_CLOSED") throw error;
}}
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let finished = fixture.finish();
    assert_eq!(finished.commands, vec![b"stall".to_vec()]);
    assert_eq!(finished.attempts, 1);
}

#[test]
fn a_tcp_connect_failure_is_reported() {
    // Bind and release a loopback port, then connect to it with a valid pin.
    // The validation of host, auth, and trust happens before the dial.
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().expect("address").port();
    drop(listener);
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
let failed = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: {port},
        username: "fixture",
        password: "fixture",
        hostKey: {blob},
        connectTimeoutMs: 2000,
    }});
}} catch (error) {{
    if (error.name !== "SshError") throw error;
    if (error.code !== "VAEL_SSH_CONNECT" && error.code !== "VAEL_SSH_TIMEOUT") {{
        throw Error("unexpected code: " + error.code);
    }}
    failed = true;
}}
if (!failed) throw Error("connect succeeded on a closed port");
"#,
        port = port,
        blob = blob,
    ));
}

#[test]
fn a_pkcs8_passphrase_is_refused_before_dialing() {
    use ed25519_dalek::pkcs8::EncodePrivateKey as _;

    let signing = ed25519_dalek::SigningKey::from_bytes(&[17; 32]);
    let der = signing.to_pkcs8_der().expect("pkcs8 der");
    let encoded = neotales_ssh::known_hosts::encode_base64(der.as_bytes());
    let pem =
        format!("-----BEGIN PRIVATE KEY-----\n{encoded}\n-----END PRIVATE KEY-----\n").into_bytes();
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
let failed = false;
try {{
    // Port 1 would fail to connect if the key were not validated first.
    connectSync({{
        host: "127.0.0.1",
        port: 1,
        username: "fixture",
        password: undefined,
        privateKey: {private_key},
        passphrase: "unused",
        hostKey: {blob},
    }});
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_CREDENTIAL") throw error;
    failed = true;
}}
if (!failed) throw Error("a PKCS#8 key with a passphrase was accepted");
"#,
        private_key = js_bytes(&pem),
        blob = blob,
    ));
}

#[test]
fn a_private_key_pem_authenticates_and_runs_one_command() {
    use ed25519_dalek::pkcs8::EncodePrivateKey as _;

    let signing = ed25519_dalek::SigningKey::from_bytes(&[13; 32]);
    let public = signing.verifying_key().to_bytes();
    // The authorized-key blob is the SSH string encoding of ssh-ed25519.
    let mut key_blob = Vec::new();
    key_blob.extend_from_slice(&(11_u32).to_be_bytes());
    key_blob.extend_from_slice(b"ssh-ed25519");
    key_blob.extend_from_slice(&(32_u32).to_be_bytes());
    key_blob.extend_from_slice(&public);
    let der = signing.to_pkcs8_der().expect("pkcs8 der");
    let encoded = neotales_ssh::known_hosts::encode_base64(der.as_bytes());
    let pem =
        format!("-----BEGIN PRIVATE KEY-----\n{encoded}\n-----END PRIVATE KEY-----\n").into_bytes();

    let fixture = public_key_server(13, key_blob, Reply::Fixed(b"private key\n"));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: undefined,
    privateKey: {private_key},
    hostKey: {host_key},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.execSync("whoami");
if (result.status !== 0) throw Error("status");
if (result.stdout.length !== 12) throw Error("output length");
connection.closeSync();
"#,
        port = fixture.port,
        private_key = js_bytes(&pem),
        host_key = js_bytes(&host_key_blob(13)),
    ));
    let finished = fixture.finish();
    assert_eq!(finished.commands, vec![b"whoami".to_vec()]);
    assert_eq!(finished.attempts, 1);
}

/// A loopback server that authorizes one Ed25519 public-key blob.
fn public_key_server(seed: u8, authorized: Vec<u8>, reply: Reply) -> Fixture {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let port = listener.local_addr().expect("local address").port();
    let (observed, observed_rx) = mpsc::channel();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_auth = Arc::clone(&attempts);
    let handle = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
        let mut key_seed = [seed; 32];
        let config = ServerConfig::new(Ed25519Signer::from_seed(&mut key_seed));
        let Ok(mut transport) = config.accept(stream) else {
            return;
        };
        let authorized_for_verify = authorized.clone();
        let Ok(policy) =
            ServerAuthPolicy::new(4).and_then(|policy| policy.with_authorized_key(&authorized))
        else {
            return;
        };
        let policy = policy.with_public_key_verifier(move |_algorithm, key, _signed, _proof| {
            attempts_for_auth.fetch_add(1, Ordering::SeqCst);
            key == authorized_for_verify.as_slice()
        });
        if authenticate_server(&mut transport, &policy).is_err() {
            return;
        }
        let mut sessions = ServerSessions::with_policy(transport, move |request| {
            if let SessionRequest::Exec { command } = request {
                let _ = observed.send(command.to_vec());
                SessionDecision::accept(0)
            } else {
                SessionDecision::reject()
            }
        });
        serve(&mut sessions, reply);
    });
    Fixture {
        port,
        observed: observed_rx,
        attempts,
        handle,
    }
}

#[test]
fn agent_socket_and_sftp_timeout_validation_and_own_data_properties() {
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";

const base = {{
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    hostKey: {blob},
}};

function expectType(fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (!(error instanceof TypeError)) throw error;
        if ("code" in error) throw Error(label + ": unexpected code");
        return;
    }}
    throw Error(label + ": expected TypeError");
}}

function expectRange(fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (!(error instanceof RangeError)) throw error;
        return;
    }}
    throw Error(label + ": expected RangeError");
}}

function expectCode(code, fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (error.name !== "SshError" || error.code !== code) {{
            throw Error(`${{label}}: expected ${{code}}, got ${{error.name}}:${{error.code}} (${{error.message}})`);
        }}
        return error;
    }}
    throw Error(label + ": expected " + code);
}}

// agentSocket type & content validation
expectType(() => connectSync({{ ...base, agentSocket: 123 }}), "agentSocket number");
expectType(() => connectSync({{ ...base, agentSocket: null }}), "agentSocket null");
expectType(() => connectSync({{ ...base, agentSocket: true }}), "agentSocket boolean");
expectType(() => connectSync({{ ...base, agentSocket: {{}} }}), "agentSocket object");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, agentSocket: "" }}), "agentSocket empty");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, agentSocket: "bad\0sock" }}), "agentSocket NUL");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, agentSocket: "\uD800" }}), "agentSocket surrogate");
expectCode("VAEL_SSH_LIMIT", () => connectSync({{ ...base, agentSocket: "a".repeat(4097) }}), "agentSocket >4096");

// agentSocket conflicts
expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{ ...base, password: "pw", agentSocket: "/tmp/sock" }}), "agentSocket + password");
expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{ ...base, privateKey: Uint8Array.from([1, 2, 3]), agentSocket: "/tmp/sock" }}), "agentSocket + privateKey");
expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{ ...base, agent: false, agentSocket: "/tmp/sock" }}), "agentSocket + agent: false");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, agentSocket: "/tmp/sock", passphrase: "secret" }}), "agentSocket + passphrase");

// agentSocket path must never leak in error messages
const secretSock = "/tmp/unique-secret-agent-sock-9c41";
const errMissingHostKey = expectCode("VAEL_SSH_HOST_KEY_REQUIRED", () => connectSync({{
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    agentSocket: secretSock,
}}), "missing hostKey with agentSocket");
if (String(errMissingHostKey.message).includes(secretSock)) {{
    throw Error("error leaked agentSocket path");
}}
const errConflict = expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{
    ...base,
    password: "pw",
    agentSocket: secretSock,
}}), "conflict with agentSocket");
if (String(errConflict.message).includes(secretSock)) {{
    throw Error("conflict error leaked agentSocket path");
}}

// sftpTimeoutMs type & range validation
expectType(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: "1000" }}), "sftpTimeoutMs string");
expectType(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: null }}), "sftpTimeoutMs null");
expectType(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: true }}), "sftpTimeoutMs boolean");
expectRange(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: 0 }}), "sftpTimeoutMs 0");
expectRange(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: -1 }}), "sftpTimeoutMs -1");
expectRange(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: 600001 }}), "sftpTimeoutMs 600001");
expectRange(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: 1.5 }}), "sftpTimeoutMs fraction");
expectRange(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: NaN }}), "sftpTimeoutMs NaN");
expectRange(() => connectSync({{ ...base, password: "pw", sftpTimeoutMs: Infinity }}), "sftpTimeoutMs Infinity");

// Own-data-property enforcement (no accessor invocation, no prototype walks)
let getterInvoked = false;
const withGetter = {{ ...base, password: "pw" }};
Object.defineProperty(withGetter, "sftpTimeoutMs", {{
    enumerable: true,
    get() {{
        getterInvoked = true;
        return 1000;
    }},
}});
expectType(() => connectSync(withGetter), "connect getter must throw TypeError");
if (getterInvoked) throw Error("connect invoked accessor getter");

const withAgentGetter = {{ ...base }};
Object.defineProperty(withAgentGetter, "agentSocket", {{
    enumerable: true,
    get() {{
        getterInvoked = true;
        return "/tmp/sock";
    }},
}});
expectType(() => connectSync(withAgentGetter), "connect agentSocket getter must throw TypeError");
if (getterInvoked) throw Error("connect invoked agentSocket getter");

const nonEnum = {{ ...base, password: "pw" }};
Object.defineProperty(nonEnum, "sftpTimeoutMs", {{ enumerable: false, value: 1000 }});
expectType(() => connectSync(nonEnum), "non-enumerable option");

const withSym = {{ ...base, password: "pw", [Symbol("extra")]: 1 }};
expectType(() => connectSync(withSym), "symbol option");

expectType(() => connectSync(Object.create({{ ...base, password: "pw" }})), "inherited options object");
expectType(() => connectSync(new Proxy({{ ...base, password: "pw" }}, {{}})), "proxy options object");

// Prototype pollution on Object.prototype must not be consulted by connectSync()
Object.prototype.agentSocket = "/tmp/polluted-sock";
Object.prototype.sftpTimeoutMs = "bad";
try {{
    expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{ ...base }}), "polluted Object.prototype ignored");
}} finally {{
    delete Object.prototype.agentSocket;
    delete Object.prototype.sftpTimeoutMs;
}}
"#
    ));
}

#[test]
fn sftp_namespace_arity_option_validation_and_closed_handling() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"ok\n"));
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";

const conn = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 5000,
}});

const sftp = conn.sftp;
if (conn.sftp !== sftp) throw Error("conn.sftp getter is not stable");
if (!Object.isFrozen(conn)) throw Error("conn is not frozen");
if (Object.getPrototypeOf(sftp) !== null) throw Error("conn.sftp prototype is not null");
if (!Object.isFrozen(sftp)) throw Error("conn.sftp is not frozen");
const sftpKeys = Object.keys(sftp).sort().join(",");
if (sftpKeys !== "download,downloadSync,mkdir,mkdirSync,readDir,readDirSync,readFile,readFileSync,readTextFile,readTextFileSync,remove,removeSync,rmdir,rmdirSync,stat,statSync,upload,uploadSync,writeFile,writeFileSync,writeTextFile,writeTextFileSync") {{
    throw Error("unexpected sftp keys: " + sftpKeys);
}}
if (sftp.stat.length !== 1 || sftp.readDir.length !== 1 || sftp.mkdir.length !== 1) {{
    throw Error("unexpected sftp 1-arg .length");
}}
if (sftp.statSync.length !== 1 || sftp.readDirSync.length !== 1 || sftp.mkdirSync.length !== 1) {{
    throw Error("unexpected sftpSync 1-arg .length");
}}
if (sftp.remove.length !== 1 || sftp.rmdir.length !== 1 || sftp.removeSync.length !== 1 || sftp.rmdirSync.length !== 1) {{
    throw Error("unexpected sftp remove/rmdir .length");
}}
if (sftp.upload.length !== 2 || sftp.download.length !== 2 || sftp.uploadSync.length !== 2 || sftp.downloadSync.length !== 2) {{
    throw Error("unexpected sftp upload/download .length");
}}

function expectType(fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (!(error instanceof TypeError)) throw Error(`${{label}}: expected TypeError, got ${{error}}`);
        if ("code" in error) throw Error(label + ": unexpected code");
        return;
    }}
    throw Error(label + ": expected TypeError");
}}

function expectRange(fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (!(error instanceof RangeError)) throw Error(`${{label}}: expected RangeError, got ${{error}}`);
        return;
    }}
    throw Error(label + ": expected RangeError");
}}

function expectCode(code, fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (error.name !== "SshError" || error.code !== code) {{
            throw Error(`${{label}}: expected ${{code}}, got ${{error.name}}:${{error.code}}`);
        }}
        return;
    }}
    throw Error(label + ": expected " + code);
}}

// Arity checks (sync)
expectType(() => sftp.statSync(), "statSync 0");
expectType(() => sftp.statSync("/a", "/b"), "statSync 2");
expectType(() => sftp.readDirSync(), "readDirSync 0");
expectType(() => sftp.readDirSync("/a", {{}}, 1), "readDirSync 3");
expectType(() => sftp.mkdirSync(), "mkdirSync 0");
expectType(() => sftp.mkdirSync("/a", {{}}, 1), "mkdirSync 3");
expectType(() => sftp.removeSync(), "removeSync 0");
expectType(() => sftp.removeSync("/a", "/b"), "removeSync 2");
expectType(() => sftp.rmdirSync(), "rmdirSync 0");
expectType(() => sftp.rmdirSync("/a", "/b"), "rmdirSync 2");
expectType(() => sftp.uploadSync(), "uploadSync 0");
expectType(() => sftp.uploadSync("/a"), "uploadSync 1");
expectType(() => sftp.uploadSync("/a", "/b", {{}}, 1), "uploadSync 4");
expectType(() => sftp.downloadSync(), "downloadSync 0");
expectType(() => sftp.downloadSync("/a"), "downloadSync 1");
expectType(() => sftp.downloadSync("/a", "/b", {{}}, 1), "downloadSync 4");

// Path type & validation checks (sync)
for (const bad of [123, null, undefined, {{}}, []]) {{
    expectType(() => sftp.statSync(bad), "statSync path type");
    expectType(() => sftp.readDirSync(bad), "readDirSync path type");
    expectType(() => sftp.mkdirSync(bad), "mkdirSync path type");
    expectType(() => sftp.removeSync(bad), "removeSync path type");
    expectType(() => sftp.rmdirSync(bad), "rmdirSync path type");
    expectType(() => sftp.uploadSync(bad, "/r"), "uploadSync localPath type");
    expectType(() => sftp.uploadSync("/l", bad), "uploadSync remotePath type");
    expectType(() => sftp.downloadSync(bad, "/l"), "downloadSync remotePath type");
    expectType(() => sftp.downloadSync("/r", bad), "downloadSync localPath type");
}}

expectCode("VAEL_SSH_ARGUMENT", () => sftp.statSync(""), "statSync empty");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.statSync("a\0b"), "statSync NUL");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.statSync("a".repeat(4097)), "statSync >4096");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.statSync("\uD800"), "statSync surrogate");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.uploadSync("", "/r"), "uploadSync empty localPath");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.uploadSync("a\0b", "/r"), "uploadSync NUL localPath");
expectCode("VAEL_SSH_LIMIT", () => sftp.uploadSync("a".repeat(4097), "/r"), "uploadSync >4096 localPath");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.downloadSync("/r", ""), "downloadSync empty localPath");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.downloadSync("/r", "a\0b"), "downloadSync NUL localPath");
expectCode("VAEL_SSH_LIMIT", () => sftp.downloadSync("/r", "a".repeat(4097)), "downloadSync >4096 localPath");

// Validation order parity: JS types/options before path content validation
expectType(() => sftp.readDirSync("", {{ badOpt: 1 }}), "readDirSync empty path + unknown option");
expectRange(() => sftp.readDirSync("", {{ maxEntries: 0 }}), "readDirSync empty path + range option");
expectType(() => sftp.mkdirSync("", {{ badOpt: 1 }}), "mkdirSync empty path + unknown option");
expectRange(() => sftp.mkdirSync("", {{ mode: -1 }}), "mkdirSync empty path + range option");
expectType(() => sftp.uploadSync("", "/r", {{ badOpt: 1 }}), "uploadSync empty path + unknown option");
expectRange(() => sftp.downloadSync("/r", "", {{ maxBytes: 0 }}), "downloadSync empty path + range option");

// Async SFTP validation rejections
async function expectRejectType(fn, label) {{
    let caught = null;
    try {{ await fn(); }} catch (e) {{ caught = e; }}
    if (!(caught instanceof TypeError)) throw Error(`${{label}}: expected TypeError, got ${{caught}}`);
}}
async function expectRejectCode(code, fn, label) {{
    let caught = null;
    try {{ await fn(); }} catch (e) {{ caught = e; }}
    if (!caught || caught.name !== "SshError" || caught.code !== code) {{
        throw Error(`${{label}}: expected ${{code}}, got ${{caught}}`);
    }}
}}
await expectRejectType(() => sftp.stat(), "async stat 0");
await expectRejectType(() => sftp.stat(123), "async stat non-string");
await expectRejectCode("VAEL_SSH_ARGUMENT", () => sftp.stat(""), "async stat empty");
await expectRejectType(() => sftp.readDir("/a", {{ extra: 1 }}), "async readDir unknown key");

// SharedArrayBuffer-backed Uint8Array must be rejected with TypeError
const sab = new SharedArrayBuffer(16);
const sabView = new Uint8Array(sab);
expectType(() => conn.execSync(sabView), "execSync SharedArrayBuffer");
await expectRejectType(() => conn.exec(sabView), "async exec SharedArrayBuffer");

// Option validation
expectType(() => sftp.readDirSync("/a", null), "readDirSync null opts");
expectType(() => sftp.readDirSync("/a", []), "readDirSync array opts");
expectType(() => sftp.readDirSync("/a", {{ extra: 1 }}), "readDirSync unknown key");
expectType(() => sftp.readDirSync("/a", {{ maxEntries: "10" }}), "readDirSync maxEntries type");
expectRange(() => sftp.readDirSync("/a", {{ maxEntries: 0 }}), "readDirSync maxEntries 0");
expectRange(() => sftp.readDirSync("/a", {{ maxEntries: 100001 }}), "readDirSync maxEntries >100000");
expectRange(() => sftp.readDirSync("/a", {{ maxEntries: 1.5 }}), "readDirSync maxEntries fraction");

expectType(() => sftp.mkdirSync("/a", null), "mkdirSync null opts");
expectType(() => sftp.mkdirSync("/a", {{ extra: 1 }}), "mkdirSync unknown key");
expectType(() => sftp.mkdirSync("/a", {{ mode: "755" }}), "mkdirSync mode type");
expectRange(() => sftp.mkdirSync("/a", {{ mode: -1 }}), "mkdirSync mode -1");
expectRange(() => sftp.mkdirSync("/a", {{ mode: 0o10000 }}), "mkdirSync mode >0o7777");
expectRange(() => sftp.mkdirSync("/a", {{ mode: 1.5 }}), "mkdirSync mode fraction");

expectType(() => sftp.uploadSync("/l", "/r", null), "uploadSync null opts");
expectType(() => sftp.uploadSync("/l", "/r", {{ extra: 1 }}), "uploadSync unknown key");
expectType(() => sftp.uploadSync("/l", "/r", {{ maxBytes: "10" }}), "uploadSync maxBytes type");
expectRange(() => sftp.uploadSync("/l", "/r", {{ maxBytes: 0 }}), "uploadSync maxBytes 0");
expectRange(() => sftp.uploadSync("/l", "/r", {{ maxBytes: 536870913 }}), "uploadSync maxBytes >512MiB");
expectType(() => sftp.uploadSync("/l", "/r", {{ overwrite: 1 }}), "uploadSync overwrite type");
expectType(() => sftp.uploadSync("/l", "/r", {{ mode: "644" }}), "uploadSync mode type");
expectRange(() => sftp.uploadSync("/l", "/r", {{ mode: 0o10000 }}), "uploadSync mode >0o7777");
expectType(() => sftp.uploadSync("/l", "/r", {{ followSymlinks: "yes" }}), "uploadSync followSymlinks type");

expectType(() => sftp.downloadSync("/r", "/l", null), "downloadSync null opts");
expectRange(() => sftp.downloadSync("/r", "/l", {{ mode: 0o10000 }}), "downloadSync mode range");
expectType(() => sftp.downloadSync("/r", "/l", {{ followSymlinks: 1 }}), "downloadSync followSymlinks type");
expectType(() => sftp.downloadSync("/r", "/l", {{ maxBytes: "10" }}), "downloadSync maxBytes type");
expectRange(() => sftp.downloadSync("/r", "/l", {{ maxBytes: 0 }}), "downloadSync maxBytes 0");
expectRange(() => sftp.downloadSync("/r", "/l", {{ maxBytes: 536870913 }}), "downloadSync maxBytes >512MiB");
expectType(() => sftp.downloadSync("/r", "/l", {{ overwrite: 1 }}), "downloadSync overwrite type");

// Own-data-property checks on SFTP options (getters/proxies/prototypes rejected)
let getterCalled = false;
const getterOpts = {{}};
Object.defineProperty(getterOpts, "maxEntries", {{
    enumerable: true,
    get() {{
        getterCalled = true;
        return 10;
    }},
}});
expectType(() => sftp.readDirSync("/a", getterOpts), "readDirSync getter rejected");
if (getterCalled) throw Error("readDirSync invoked option getter");
expectType(() => sftp.mkdirSync("/a", new Proxy({{}}, {{}})), "mkdirSync proxy rejected");
expectType(() => sftp.uploadSync("/l", "/r", Object.create({{ overwrite: false }})), "uploadSync inherited rejected");

// Validation failures never close the connection
if (conn.closed) throw Error("validation error closed connection");
const okExec = conn.execSync("still-open");
if (okExec.status !== 0) throw Error("exec failed after validation errors");

// Explicit close makes every sftp method (even detached) throw VAEL_SSH_CLOSED,
// while JS argument type/option errors still surface before VAEL_SSH_CLOSED.
const {{ statSync, readDirSync, mkdirSync, removeSync, rmdirSync, uploadSync, downloadSync }} = conn.sftp;
conn.closeSync();
if (!conn.closed) throw Error("conn.closed not true after close()");

expectType(() => statSync(123), "closed stat non-string");
expectType(() => readDirSync("/a", {{ badOpt: 1 }}), "closed readDir unknown option");
expectRange(() => mkdirSync("/a", {{ mode: -1 }}), "closed mkdir range option");
expectRange(() => conn.sftp.readFileSync("x", {{ maxBytes: 0 }}), "closed readFileSync range option");
const invalidRead = conn.sftp.readFile("x", {{ maxBytes: 0 }});
await invalidRead.then(
    () => {{ throw Error("closed readFile unexpectedly resolved"); }},
    (err) => {{ if (!(err instanceof RangeError)) throw err; }},
);
expectCode("VAEL_SSH_CLOSED", () => statSync(""), "closed stat empty string");
expectCode("VAEL_SSH_CLOSED", () => statSync("/a"), "detached stat after close");
expectCode("VAEL_SSH_CLOSED", () => readDirSync("/a"), "detached readDir after close");
expectCode("VAEL_SSH_CLOSED", () => mkdirSync("/a"), "detached mkdir after close");
expectCode("VAEL_SSH_CLOSED", () => removeSync("/a"), "detached remove after close");
expectCode("VAEL_SSH_CLOSED", () => rmdirSync("/a"), "detached rmdir after close");
expectCode("VAEL_SSH_CLOSED", () => uploadSync("/l", "/r"), "detached upload after close");
expectCode("VAEL_SSH_CLOSED", () => downloadSync("/r", "/l"), "detached download after close");
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let finished = fixture.finish();
    assert_eq!(finished.commands, vec![b"still-open".to_vec()]);
    assert_eq!(finished.attempts, 1);
}

#[test]
fn fatal_sftp_session_rejection_and_timeout_close_connection() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"ok\n"));
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";

const conn = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 5000,
}});

// Loopback fixture rejects Subsystem requests -> VAEL_SSH_SESSION (fatal transport close)
let failed = false;
try {{
    conn.sftp.statSync("/etc/hosts");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_SESSION") throw error;
    failed = true;
}}
if (!failed) throw Error("expected VAEL_SSH_SESSION");
if (!conn.closed) throw Error("fatal SFTP error must mark connection closed");

try {{
    conn.sftp.rmdirSync("/tmp");
    throw Error("sftp after fatal error succeeded");
}} catch (error) {{
    if (error.code !== "VAEL_SSH_CLOSED") throw error;
}}
try {{
    conn.execSync("echo hi");
    throw Error("exec after fatal SFTP error succeeded");
}} catch (error) {{
    if (error.code !== "VAEL_SSH_CLOSED") throw error;
}}
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let _ = fixture.finish();

    // Also verify sftpTimeoutMs triggers VAEL_SSH_TIMEOUT and closes the connection.
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let silent_port = listener.local_addr().expect("local address").port();
    let silent_handle = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
        let mut key_seed = [7_u8; 32];
        let config = ServerConfig::new(Ed25519Signer::from_seed(&mut key_seed));
        let Ok(mut transport) = config.accept(stream) else {
            return;
        };
        let Ok(policy) = ServerAuthPolicy::new(4)
            .map(|p| p.with_password_verifier(|cand: &str| cand == TEST_PASSWORD))
        else {
            return;
        };
        if authenticate_server(&mut transport, &policy).is_err() {
            return;
        }
        let mut sessions = ServerSessions::with_policy(transport, |_| SessionDecision::accept(0));
        serve(&mut sessions, Reply::Silent);
    });

    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";

const conn = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 150,
}});

let timedOut = false;
try {{
    conn.sftp.statSync("/etc/hosts");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_TIMEOUT") throw error;
    timedOut = true;
}}
if (!timedOut) throw Error("expected VAEL_SSH_TIMEOUT");
if (!conn.closed) throw Error("sftp timeout must mark connection closed");
try {{
    conn.sftp.statSync("/etc/hosts");
    throw Error("sftp after timeout succeeded");
}} catch (error) {{
    if (error.code !== "VAEL_SSH_CLOSED") throw error;
}}
"#,
        port = silent_port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    silent_handle.join().expect("silent sftp server thread");
}

#[cfg(unix)]
#[test]
fn sshd_and_ssh_agent_end_to_end_sftp_and_exec() {
    use std::io::Write as _;
    use std::net::SocketAddr;
    use std::net::TcpStream;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    fn find_binary(name: &str, fallbacks: &[&str]) -> PathBuf {
        for candidate in fallbacks {
            let path = Path::new(candidate);
            if path.is_file() {
                return path.to_path_buf();
            }
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        panic!(
            "OpenSSH binary `{name}` not found in {fallbacks:?} or PATH; install openssh-server / openssh-client to run SSH integration tests"
        );
    }

    let (sshd_bin, ssh_agent_bin, ssh_keygen_bin, ssh_add_bin) = (
        find_binary(
            "sshd",
            &[
                "/usr/sbin/sshd",
                "/usr/bin/sshd",
                "/opt/homebrew/sbin/sshd",
                "/usr/local/sbin/sshd",
            ],
        ),
        find_binary(
            "ssh-agent",
            &[
                "/usr/bin/ssh-agent",
                "/opt/homebrew/bin/ssh-agent",
                "/usr/local/bin/ssh-agent",
            ],
        ),
        find_binary(
            "ssh-keygen",
            &[
                "/usr/bin/ssh-keygen",
                "/opt/homebrew/bin/ssh-keygen",
                "/usr/local/bin/ssh-keygen",
            ],
        ),
        find_binary(
            "ssh-add",
            &[
                "/usr/bin/ssh-add",
                "/opt/homebrew/bin/ssh-add",
                "/usr/local/bin/ssh-add",
            ],
        ),
    );

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let tmp = tempfile::tempdir().expect("temp dir");
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).expect("chmod tmp");

    let host_key_path = tmp.path().join("ssh_host_ed25519_key");
    let client_key_path = tmp.path().join("id_ed25519");
    for key_path in [&host_key_path, &client_key_path] {
        let status = Command::new(&ssh_keygen_bin)
            .args(["-t", "ed25519", "-N", "", "-q", "-f"])
            .arg(key_path)
            .status()
            .expect("ssh-keygen");
        assert!(status.success(), "ssh-keygen failed");
        fs::set_permissions(key_path, fs::Permissions::from_mode(0o600)).expect("chmod key");
    }

    let host_pub_text =
        fs::read_to_string(tmp.path().join("ssh_host_ed25519_key.pub")).expect("read host pub");
    let host_pub_b64 = host_pub_text
        .split_whitespace()
        .nth(1)
        .expect("host pub b64");
    let host_key_blob =
        neotales_ssh::known_hosts::decode_base64(host_pub_b64).expect("decode host key blob");

    let client_pub = fs::read(tmp.path().join("id_ed25519.pub")).expect("read client pub");
    let auth_keys_path = tmp.path().join("authorized_keys");
    fs::write(&auth_keys_path, client_pub).expect("write authorized_keys");
    fs::set_permissions(&auth_keys_path, fs::Permissions::from_mode(0o600))
        .expect("chmod authorized_keys");

    let user_out = Command::new("id").arg("-un").output().expect("id -un");
    assert!(user_out.status.success());
    let username = String::from_utf8(user_out.stdout)
        .expect("utf8 username")
        .trim()
        .to_owned();

    let port = TcpListener::bind(("127.0.0.1", 0))
        .expect("bind port")
        .local_addr()
        .expect("local addr")
        .port();

    let config_path = tmp.path().join("sshd_config");
    let config = format!(
        "Port {port}\n\
         ListenAddress 127.0.0.1\n\
         HostKey {}\n\
         AuthorizedKeysFile {}\n\
         Subsystem sftp internal-sftp\n\
         StrictModes no\n\
         UsePAM no\n\
         PidFile none\n\
         PasswordAuthentication no\n\
         PubkeyAuthentication yes\n\
         KbdInteractiveAuthentication no\n\
         LogLevel ERROR\n",
        host_key_path.display(),
        auth_keys_path.display(),
    );
    fs::write(&config_path, config).expect("write sshd_config");

    let mut sshd = ChildGuard(
        Command::new(&sshd_bin)
            .args(["-D", "-e", "-f"])
            .arg(&config_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sshd"),
    );

    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().expect("addr");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(status)) = sshd.0.try_wait() {
            let mut err = String::new();
            if let Some(mut stderr) = sshd.0.stderr.take() {
                let _ = stderr.read_to_string(&mut err);
            }
            panic!("sshd exited early ({status}): {err}");
        }
        if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for sshd");
        thread::sleep(Duration::from_millis(20));
    }

    let socket_path: PathBuf = tmp.path().join("agent.sock");
    let mut agent = ChildGuard(
        Command::new(&ssh_agent_bin)
            .arg("-D")
            .arg("-a")
            .arg(&socket_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn ssh-agent"),
    );
    let agent_deadline = Instant::now() + Duration::from_secs(5);
    while !socket_path.exists() {
        if let Ok(Some(status)) = agent.0.try_wait() {
            let mut err = String::new();
            if let Some(mut stderr) = agent.0.stderr.take() {
                let _ = stderr.read_to_string(&mut err);
            }
            panic!("ssh-agent exited early ({status}): {err}");
        }
        assert!(
            Instant::now() < agent_deadline,
            "timed out waiting for ssh-agent socket"
        );
        thread::sleep(Duration::from_millis(15));
    }
    let add_out = Command::new(&ssh_add_bin)
        .arg(&client_key_path)
        .env("SSH_AUTH_SOCK", &socket_path)
        .output()
        .expect("ssh-add");
    assert!(
        add_out.status.success(),
        "ssh-add failed: {}",
        String::from_utf8_lossy(&add_out.stderr)
    );

    let local_dir = tmp.path().join("local");
    let remote_parent = tmp.path().join("remote");
    fs::create_dir_all(&local_dir).expect("create local dir");
    fs::create_dir_all(&remote_parent).expect("create remote parent");

    let local_src = local_dir.join("src.bin");
    let payload: Vec<u8> = (0..4096_u32).map(|i| (i % 251) as u8).collect();
    {
        let mut f = fs::File::create(&local_src).expect("create local src");
        f.write_all(&payload).expect("write local src");
    }

    let remote_dir = remote_parent.join("sftp-v8-dir");
    let remote_file = remote_dir.join("payload.bin");
    let local_dst = local_dir.join("downloaded.bin");
    let missing_remote = remote_dir.join("missing-secret-file-name.bin");

    run_js(&format!(
        r#"
import {{ connectSync }} from "vael:ssh";

const connectionOptions = {{
    host: "127.0.0.1",
    port: {port},
    username: {username},
    agentSocket: {agent_socket},
    hostKey: {host_key},
    connectTimeoutMs: 5000,
    execTimeoutMs: 30000,
    sftpTimeoutMs: 5000,
}};
const conn = connectSync(connectionOptions);

// exec via agentSocket auth
const exec1 = conn.execSync("printf 'hello-v8'; printf 'warning' >&2");
if (exec1.status !== 0) throw Error("exec1 status");
if (String.fromCharCode(...exec1.stdout) !== "hello-v8") throw Error("exec1 stdout");
if (!(exec1.stderr instanceof Uint8Array) || exec1.text() !== "hello-v8" ||
    exec1.stderrText() !== "warning") throw Error("exec1 streams");

// sftp.mkdir
conn.sftp.mkdirSync({remote_dir}, {{ mode: 0o750 }});
{memory_checks}
await checkMemorySftp(conn, {remote_dir});

// sftp.upload
const upRes = conn.sftp.uploadSync({local_src}, {remote_file}, {{ mode: 0o640 }});
if (Object.getPrototypeOf(upRes) !== null) throw Error("upload result proto not null");
if (!Object.isFrozen(upRes)) throw Error("upload result not frozen");
if (upRes.bytesTransferred !== {payload_len}) throw Error("upload bytesTransferred mismatch");

// sftp.upload overwrite: false -> VAEL_SSH_SFTP, leaves connection open
let overwriteErr = null;
try {{
    conn.sftp.uploadSync({local_src}, {remote_file}, {{ overwrite: false }});
}} catch (e) {{
    overwriteErr = e;
}}
if (!overwriteErr || overwriteErr.name !== "SshError" || overwriteErr.code !== "VAEL_SSH_SFTP") {{
    throw Error("expected VAEL_SSH_SFTP on overwrite: false, got " + overwriteErr);
}}
if (conn.closed) throw Error("overwrite error closed connection");

// sftp.upload maxBytes exceeded -> VAEL_SSH_LIMIT, leaves connection open
let upLimitErr = null;
try {{
    conn.sftp.uploadSync({local_src}, {remote_file}, {{ maxBytes: 512 }});
}} catch (e) {{
    upLimitErr = e;
}}
if (!upLimitErr || upLimitErr.code !== "VAEL_SSH_LIMIT") {{
    throw Error("expected VAEL_SSH_LIMIT on upload maxBytes");
}}
if (conn.closed) throw Error("upload limit closed connection");

// sftp.stat -> frozen null-prototype SftpStat
const st = conn.sftp.statSync({remote_file});
if (Object.getPrototypeOf(st) !== null) throw Error("stat proto not null");
if (!Object.isFrozen(st)) throw Error("stat not frozen");
if (st.size !== {payload_len}) throw Error("stat.size");
if (st.isFile !== true || st.isDir !== false || st.isSymlink !== false) throw Error("stat flags");
if (typeof st.permissions !== "number" || (st.permissions & 0o777) !== 0o640) throw Error("stat permissions");
if (typeof st.uid !== "number" || typeof st.gid !== "number") throw Error("stat uid/gid");
if (typeof st.atime !== "number" || typeof st.mtime !== "number") throw Error("stat atime/mtime");

// sftp.readDir -> frozen Array of frozen null-prototype SftpDirEntry
const entries = conn.sftp.readDirSync({remote_dir}, {{ maxEntries: 10 }});
if (!Array.isArray(entries)) throw Error("readDir not array");
if (!Object.isFrozen(entries)) throw Error("readDir array not frozen");
if (entries.length !== 1) throw Error("readDir length: " + entries.length);
const entry = entries[0];
if (Object.getPrototypeOf(entry) !== null || !Object.isFrozen(entry)) throw Error("entry not frozen null-proto");
if (Object.getPrototypeOf(entry.stat) !== null || !Object.isFrozen(entry.stat)) throw Error("entry.stat not frozen null-proto");
if (entry.name !== "payload.bin") throw Error("entry.name: " + entry.name);
if (typeof entry.longName !== "string" || entry.longName.length === 0) throw Error("entry.longName");
if (entry.stat.size !== {payload_len}) throw Error("entry.stat.size");

// sftp.download
const dlRes = conn.sftp.downloadSync({remote_file}, {local_dst});
if (Object.getPrototypeOf(dlRes) !== null || !Object.isFrozen(dlRes)) throw Error("download result not frozen null-proto");
if (dlRes.bytesTransferred !== {payload_len}) throw Error("download bytesTransferred");

// sftp.download overwrite: false on existing local file -> VAEL_SSH_IO, leaves connection open
let dlNoClobber = null;
try {{
    conn.sftp.downloadSync({remote_file}, {local_dst}, {{ overwrite: false }});
}} catch (e) {{
    dlNoClobber = e;
}}
if (!dlNoClobber || dlNoClobber.code !== "VAEL_SSH_IO") {{
    throw Error("expected VAEL_SSH_IO on download overwrite: false, got " + dlNoClobber);
}}
if (conn.closed) throw Error("download no-clobber closed connection");

// sftp.download maxBytes limit -> VAEL_SSH_LIMIT, leaves connection open
let dlLimitErr = null;
try {{
    conn.sftp.downloadSync({remote_file}, {local_dst}, {{ maxBytes: 512, overwrite: true }});
}} catch (e) {{
    dlLimitErr = e;
}}
if (!dlLimitErr || dlLimitErr.code !== "VAEL_SSH_LIMIT") {{
    throw Error("expected VAEL_SSH_LIMIT on download maxBytes");
}}
if (conn.closed) throw Error("download limit closed connection");

// Non-fatal VAEL_SSH_SFTP recovery + path non-leakage + follow-up exec
let missingErr = null;
try {{
    conn.sftp.statSync({missing_remote});
}} catch (e) {{
    missingErr = e;
}}
if (!missingErr || missingErr.name !== "SshError" || missingErr.code !== "VAEL_SSH_SFTP") {{
    throw Error("expected VAEL_SSH_SFTP on missing file");
}}
if (String(missingErr.message).includes("missing-secret-file-name")) {{
    throw Error("VAEL_SSH_SFTP leaked path");
}}
if (conn.closed) throw Error("VAEL_SSH_SFTP closed connection");

const exec2 = conn.execSync("printf 'still-alive'");
if (exec2.status !== 0) throw Error("exec2 status");
if (String.fromCharCode(...exec2.stdout) !== "still-alive") throw Error("exec2 stdout");

// sftp.remove & sftp.rmdir
conn.sftp.removeSync({remote_file});
conn.sftp.rmdirSync({remote_dir});

let afterRmErr = null;
try {{
    conn.sftp.statSync({remote_dir});
}} catch (e) {{
    afterRmErr = e;
}}
if (!afterRmErr || afterRmErr.code !== "VAEL_SSH_SFTP") {{
    throw Error("expected VAEL_SSH_SFTP after rmdir");
}}
if (conn.closed) throw Error("stat after rmdir closed connection");

const stderrAtLimit = "awk 'BEGIN {{ for (i=0; i<1024; i++) printf \"%8192s\", \"\" }}' >&2";
const bounded = conn.execSync("printf ok; " + stderrAtLimit);
if (bounded.text() !== "ok" || bounded.stderr.length !== 8388608) throw Error("stderr budget");
const overflowConn = connectSync(connectionOptions);
try {{
    overflowConn.execSync(stderrAtLimit + "; printf x >&2");
    throw Error("expected stderr limit");
}} catch (err) {{
    if (err.code !== "VAEL_SSH_LIMIT" || !overflowConn.closed) throw err;
    overflowConn.closeSync();
}}
if (conn.closed) throw Error("connection must still be open before closeSync()");
conn.closeSync();
if (!conn.closed) throw Error("close() did not mark closed");
let closedErr = null;
try {{
    conn.sftp.statSync({remote_dir});
}} catch (e) {{
    closedErr = e;
}}
if (!closedErr || closedErr.code !== "VAEL_SSH_CLOSED") {{
    throw Error("expected VAEL_SSH_CLOSED after close()");
}}
"#,
        port = port,
        username = js_string(&username),
        agent_socket = js_string(socket_path.to_str().expect("utf8 socket path")),
        host_key = js_bytes(&host_key_blob),
        remote_dir = js_string(remote_dir.to_str().expect("utf8 remote_dir")),
        local_src = js_string(local_src.to_str().expect("utf8 local_src")),
        remote_file = js_string(remote_file.to_str().expect("utf8 remote_file")),
        local_dst = js_string(local_dst.to_str().expect("utf8 local_dst")),
        missing_remote = js_string(missing_remote.to_str().expect("utf8 missing_remote")),
        memory_checks = include_str!("../../../tests/js/fixtures/ssh-memory.js"),
        payload_len = payload.len(),
    ));

    assert_eq!(
        fs::read(&local_dst).expect("read downloaded file"),
        payload,
        "downloaded file bytes did not match uploaded payload"
    );

    // Exercise the async-first API against the same sshd + ssh-agent fixture.
    let remote_async_dir = remote_parent.join("sftp-v8-async-dir");
    let remote_async_file = remote_async_dir.join("payload.bin");
    let local_async_dst = local_dir.join("downloaded-async.bin");
    let missing_async_remote = remote_async_dir.join("missing-async.bin");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:ssh";

const conn = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: {username},
    agentSocket: {agent_socket},
    hostKey: {host_key},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 5000,
}});

const exec1 = await conn.exec("printf 'hello-async'; printf 'failure' >&2; exit 42");
if (exec1.status !== 42) throw Error("async exec1 status");
if (String.fromCharCode(...exec1.stdout) !== "hello-async") throw Error("async exec1 stdout");
if (String.fromCharCode(...exec1.stderr) !== "failure" ||
    exec1.stderrText() !== "failure") throw Error("async exec1 stderr");

await conn.sftp.mkdir({remote_dir}, {{ mode: 0o750 }});
const upRes = await conn.sftp.upload({local_src}, {remote_file}, {{ mode: 0o640 }});
if (upRes.bytesTransferred !== {payload_len}) throw Error("async upload bytesTransferred");

const st = await conn.sftp.stat({remote_file});
if (st.size !== {payload_len} || !st.isFile) throw Error("async stat");

const entries = await conn.sftp.readDir({remote_dir}, {{ maxEntries: 10 }});
if (entries.length !== 1 || entries[0].name !== "payload.bin") throw Error("async readDir");

const dlRes = await conn.sftp.download({remote_file}, {local_dst});
if (dlRes.bytesTransferred !== {payload_len}) throw Error("async download bytesTransferred");

let missingErr = null;
try {{
    await conn.sftp.stat({missing_remote});
}} catch (e) {{
    missingErr = e;
}}
if (!missingErr || missingErr.code !== "VAEL_SSH_SFTP") throw Error("expected async VAEL_SSH_SFTP");
if (conn.closed) throw Error("async VAEL_SSH_SFTP closed connection");

await conn.sftp.remove({remote_file});
await conn.sftp.rmdir({remote_dir});
await conn.close();
if (!conn.closed) throw Error("async close() did not mark closed");
await conn.close();
"#,
        port = port,
        username = js_string(&username),
        agent_socket = js_string(socket_path.to_str().expect("utf8 socket path")),
        host_key = js_bytes(&host_key_blob),
        remote_dir = js_string(remote_async_dir.to_str().expect("utf8 remote_async_dir")),
        local_src = js_string(local_src.to_str().expect("utf8 local_src")),
        remote_file = js_string(remote_async_file.to_str().expect("utf8 remote_async_file")),
        local_dst = js_string(local_async_dst.to_str().expect("utf8 local_async_dst")),
        missing_remote = js_string(
            missing_async_remote
                .to_str()
                .expect("utf8 missing_async_remote")
        ),
        payload_len = payload.len(),
    ));
    assert_eq!(
        fs::read(&local_async_dst).expect("read async downloaded file"),
        payload,
        "async downloaded file bytes did not match uploaded payload"
    );
}

#[test]
fn async_connect_exec_sftp_failure_and_timeout() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"async-ok\n"));
    let silent = password_server(7, TEST_PASSWORD, Reply::Silent);
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connect }} from "vael:ssh";

// Async argument / trust validation rejects with expected error types.
let badType = null;
try {{ await connect(null); }} catch (e) {{ badType = e; }}
if (!(badType instanceof TypeError)) throw Error("expected TypeError from async connect(null)");

let missingKey = null;
try {{
    await connect({{ host: "127.0.0.1", port: 1, username: "u", password: "p" }});
}} catch (e) {{ missingKey = e; }}
if (!missingKey || missingKey.code !== "VAEL_SSH_HOST_KEY_REQUIRED") {{
    throw Error("expected VAEL_SSH_HOST_KEY_REQUIRED");
}}

const conn = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 5000,
}});
const res = await conn.exec("async-cmd");
if (res.status !== 0 || String.fromCharCode(...res.stdout) !== "async-ok\n") {{
    throw Error("async exec failed");
}}
let sftpErr = null;
try {{
    await conn.sftp.stat("/etc/hosts");
}} catch (e) {{
    sftpErr = e;
}}
if (!sftpErr || sftpErr.code !== "VAEL_SSH_SESSION" || !conn.closed) {{
    throw Error("fatal async sftp rejection must close connection");
}}

const silentConn = await connect({{
    host: "127.0.0.1",
    port: {silent_port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 150,
}});
let timeoutErr = null;
try {{
    await silentConn.exec("stall");
}} catch (e) {{
    timeoutErr = e;
}}
if (!timeoutErr || timeoutErr.code !== "VAEL_SSH_TIMEOUT" || !silentConn.closed) {{
    throw Error("async exec timeout must close connection");
}}
"#,
        port = fixture.port,
        silent_port = silent.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let fin = fixture.finish();
    assert_eq!(fin.commands, vec![b"async-cmd".to_vec()]);
    let _ = silent.finish();
}

#[test]
fn busy_error_for_async_plus_async_and_sync_during_async_leaves_connection_open() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Delayed(b"slow-ok\n", 250));
    let blob = js_bytes(&host_key_blob(7));
    run_js(&format!(
        r#"
import {{ connect }} from "vael:ssh";

const conn = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 5000,
}});

let p1Done = false;
const p1 = conn.exec("slow-1").then((r) => {{
    p1Done = true;
    return r;
}});

async function expectRejectBusy(fn, label) {{
    let caught = null;
    try {{
        await fn();
    }} catch (err) {{
        caught = err;
    }}
    if (!caught || caught.name !== "SshError" || caught.code !== "VAEL_SSH_BUSY") {{
        throw Error(`${{label}}: expected VAEL_SSH_BUSY, got ${{caught}}`);
    }}
}}

function expectSyncBusy(fn, label) {{
    let caught = null;
    try {{
        fn();
    }} catch (err) {{
        caught = err;
    }}
    if (!caught || caught.name !== "SshError" || caught.code !== "VAEL_SSH_BUSY") {{
        throw Error(`${{label}}: expected VAEL_SSH_BUSY, got ${{caught}}`);
    }}
}}

// Concurrent async + async and sync-during-async must all fail with VAEL_SSH_BUSY
// and leave conn.closed === false.
await expectRejectBusy(() => conn.exec("busy-async-exec"), "async exec while busy");
await expectRejectBusy(() => conn.sftp.stat("/busy"), "async sftp while busy");
expectSyncBusy(() => conn.execSync("busy-sync-exec"), "sync exec while busy");
expectSyncBusy(() => conn.sftp.statSync("/busy"), "sync sftp while busy");
if (p1Done) throw Error("p1 completed before busy checks finished");
if (conn.closed !== false) throw Error("VAEL_SSH_BUSY must leave conn.closed === false");

const r1 = await p1;
if (r1.status !== 0 || String.fromCharCode(...r1.stdout) !== "slow-ok\n") {{
    throw Error("in-flight p1 did not succeed");
}}
if (conn.closed !== false) throw Error("connection closed unexpectedly after p1");

// Recovery afterward via both async and sync.
const r2 = await conn.exec("after-busy-async");
if (r2.status !== 0) throw Error("recovery async exec failed");
const r3 = conn.execSync("after-busy-sync");
if (r3.status !== 0) throw Error("recovery sync exec failed");

await conn.close();
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let finished = fixture.finish();
    assert_eq!(
        finished.commands,
        vec![
            b"slow-1".to_vec(),
            b"after-busy-async".to_vec(),
            b"after-busy-sync".to_vec(),
        ]
    );
}

#[test]
fn close_and_close_sync_abort_in_flight_blocked_op_with_vael_ssh_closed() {
    let silent1 = password_server(7, TEST_PASSWORD, Reply::Silent);
    let silent2 = password_server(7, TEST_PASSWORD, Reply::Silent);
    let probe = password_server(7, TEST_PASSWORD, Reply::Fixed(b"probe\n"));
    let blob = js_bytes(&host_key_blob(7));

    let start = std::time::Instant::now();
    run_js(&format!(
        r#"
import {{ connect }} from "vael:ssh";

const [conn1, conn2, probeConn] = await Promise.all([
    connect({{
        host: "127.0.0.1",
        port: {port1},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 30000,
    }}),
    connect({{
        host: "127.0.0.1",
        port: {port2},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 30000,
    }}),
    connect({{
        host: "127.0.0.1",
        port: {probe_port},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }}),
]);

// Case 1: close() aborts in-flight blocked op deterministically with VAEL_SSH_CLOSED.
const p1 = conn1.exec("blocked-1");
await probeConn.exec("sync-point-1");
await conn1.close();
if (!conn1.closed) throw Error("conn1.closed must be true");
let err1 = null;
try {{
    await p1;
}} catch (e) {{
    err1 = e;
}}
if (!err1 || err1.name !== "SshError" || err1.code !== "VAEL_SSH_CLOSED") {{
    throw Error("expected VAEL_SSH_CLOSED on close() abort, got " + err1);
}}

// Case 2: closeSync() aborts in-flight blocked op deterministically with VAEL_SSH_CLOSED.
const p2 = conn2.exec("blocked-2");
await probeConn.exec("sync-point-2");
conn2.closeSync();
if (!conn2.closed) throw Error("conn2.closed must be true");
let err2 = null;
try {{
    await p2;
}} catch (e) {{
    err2 = e;
}}
if (!err2 || err2.name !== "SshError" || err2.code !== "VAEL_SSH_CLOSED") {{
    throw Error("expected VAEL_SSH_CLOSED on closeSync() abort, got " + err2);
}}

await probeConn.close();
"#,
        port1 = silent1.port,
        port2 = silent2.port,
        probe_port = probe.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "close/closeSync abort took too long (did not abort blocked op)"
    );
    let _ = silent1.finish();
    let _ = silent2.finish();
    let _ = probe.finish();
}

#[test]
fn two_independent_connections_run_concurrently_in_promise_all() {
    let f1 = password_server(7, TEST_PASSWORD, Reply::Delayed(b"slow1\n", 350));
    let f2 = password_server(7, TEST_PASSWORD, Reply::Delayed(b"slow2\n", 350));
    let f3 = password_server(7, TEST_PASSWORD, Reply::Delayed(b"slow3\n", 350));
    let f4 = password_server(7, TEST_PASSWORD, Reply::Delayed(b"slow4\n", 350));
    let f5 = password_server(11, TEST_PASSWORD, Reply::Fixed(b"fast5\n"));
    let blob1 = js_bytes(&host_key_blob(7));
    let blob2 = js_bytes(&host_key_blob(11));

    run_js(&format!(
        r#"
import {{ connect }} from "vael:ssh";

// Five concurrent connections (4 delayed + 1 fast) prove that async SSH
// uses its dedicated 64-thread pool and is not blocked by Runtime.driver's
// 4-thread blocking cap.
const conns = await Promise.all([
    connect({{
        host: "127.0.0.1",
        port: {port1},
        username: "fixture",
        password: {password},
        hostKey: {blob1},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }}),
    connect({{
        host: "127.0.0.1",
        port: {port2},
        username: "fixture",
        password: {password},
        hostKey: {blob1},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }}),
    connect({{
        host: "127.0.0.1",
        port: {port3},
        username: "fixture",
        password: {password},
        hostKey: {blob1},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }}),
    connect({{
        host: "127.0.0.1",
        port: {port4},
        username: "fixture",
        password: {password},
        hostKey: {blob1},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }}),
    connect({{
        host: "127.0.0.1",
        port: {port5},
        username: "fixture",
        password: {password},
        hostKey: {blob2},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }}),
]);

const order = [];
const results = await Promise.all([
    conns[0].exec("one").then((res) => {{ order.push("slow1"); return res; }}),
    conns[1].exec("two").then((res) => {{ order.push("slow2"); return res; }}),
    conns[2].exec("three").then((res) => {{ order.push("slow3"); return res; }}),
    conns[3].exec("four").then((res) => {{ order.push("slow4"); return res; }}),
    conns[4].exec("five").then((res) => {{ order.push("fast5"); return res; }}),
]);
if (String.fromCharCode(...results[0].stdout) !== "slow1\n") throw Error("r0 stdout");
if (String.fromCharCode(...results[4].stdout) !== "fast5\n") throw Error("r4 stdout");
if (order[0] !== "fast5") {{
    throw Error("fast5 did not complete independently before 4 delayed ops: " + JSON.stringify(order));
}}

await Promise.all(conns.map((c) => c.close()));
"#,
        port1 = f1.port,
        port2 = f2.port,
        port3 = f3.port,
        port4 = f4.port,
        port5 = f5.port,
        password = js_string(TEST_PASSWORD),
        blob1 = blob1,
        blob2 = blob2,
    ));
    assert_eq!(f1.finish().commands, vec![b"one".to_vec()]);
    assert_eq!(f2.finish().commands, vec![b"two".to_vec()]);
    assert_eq!(f3.finish().commands, vec![b"three".to_vec()]);
    assert_eq!(f4.finish().commands, vec![b"four".to_vec()]);
    assert_eq!(f5.finish().commands, vec![b"five".to_vec()]);
}

#[test]
fn await_using_and_using_dispose_close_connections() {
    let f1 = password_server(7, TEST_PASSWORD, Reply::Fixed(b"async-dispose\n"));
    let f2 = password_server(7, TEST_PASSWORD, Reply::Fixed(b"sync-dispose\n"));
    let f3 = password_server(7, TEST_PASSWORD, Reply::Fixed(b"throw-dispose\n"));
    let blob = js_bytes(&host_key_blob(7));

    run_js(&format!(
        r#"
import {{ connect, connectSync }} from "vael:ssh";

let leakedAsync = null;
{{
    await using c1 = await connect({{
        host: "127.0.0.1",
        port: {port1},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }});
    leakedAsync = c1;
    const res = await c1.exec("a");
    if (res.status !== 0) throw Error("c1 exec");
}}
if (!leakedAsync || !leakedAsync.closed) throw Error("await using did not close connection");

let leakedSync = null;
{{
    using c2 = connectSync({{
        host: "127.0.0.1",
        port: {port2},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }});
    leakedSync = c2;
    const res = c2.execSync("b");
    if (res.status !== 0) throw Error("c2 execSync");
}}
if (!leakedSync || !leakedSync.closed) throw Error("using did not close connection");

let leakedThrow = null;
try {{
    await using c3 = await connect({{
        host: "127.0.0.1",
        port: {port3},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }});
    leakedThrow = c3;
    throw new Error("boom");
}} catch (err) {{
    if (err.message !== "boom") throw err;
}}
if (!leakedThrow || !leakedThrow.closed) throw Error("await using did not close on throw");
"#,
        port1 = f1.port,
        port2 = f2.port,
        port3 = f3.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let _ = f1.finish();
    let _ = f2.finish();
    let _ = f3.finish();
}

#[test]
fn failed_connect_rolls_back_open_connection_slots() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"slot-ok\n"));
    let blob = js_bytes(&host_key_blob(7));

    run_js(&format!(
        r#"
import {{ connect, connectSync }} from "vael:ssh";

// Repeated failed connects exceeding MAX_OPEN_CONNECTIONS (1024) must roll back
// their slot reservation so subsequent connects never hit VAEL_SSH_LIMIT.
const badKey = Uint8Array.from([1, 2, 3, 4]);
for (let i = 0; i < 1030; i += 1) {{
    let err = null;
    try {{
        connectSync({{
            host: "127.0.0.1",
            port: 1,
            username: "fixture",
            privateKey: badKey,
            hostKey: {blob},
        }});
    }} catch (e) {{
        err = e;
    }}
    if (!err || err.code !== "VAEL_SSH_CREDENTIAL") {{
        throw Error(`iteration ${{i}}: expected VAEL_SSH_CREDENTIAL, got ${{err?.code}}`);
    }}
}}

// Async failed connect must also roll back its slot before/after connect failure.
let asyncErr = null;
try {{
    await connect({{
        host: "127.0.0.1",
        port: 1,
        username: "fixture",
        privateKey: badKey,
        hostKey: {blob},
    }});
}} catch (e) {{
    asyncErr = e;
}}
if (!asyncErr || asyncErr.code !== "VAEL_SSH_CREDENTIAL") {{
    throw Error("expected VAEL_SSH_CREDENTIAL on async failed connect");
}}

const conn = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const res = await conn.exec("slot-check");
if (res.status !== 0) throw Error("connect after failed slots failed");
await conn.close();
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let fin = fixture.finish();
    assert_eq!(fin.commands, vec![b"slot-check".to_vec()]);
}

#[test]
fn frozen_prototype_dispose_descriptors_and_forged_this_rejection() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"ok\n"));
    let blob = js_bytes(&host_key_blob(7));

    run_js(&format!(
        r#"
import {{ connect }} from "vael:ssh";

const conn = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});

const proto = Object.getPrototypeOf(conn);
if (!Object.isFrozen(conn)) throw Error("conn must be frozen");
if (!Object.isFrozen(proto)) throw Error("SshConnection.prototype must be frozen");
if (!Object.isFrozen(proto.constructor)) throw Error("SshConnection constructor must be frozen");

const syncDesc = Object.getOwnPropertyDescriptor(proto, Symbol.dispose);
if (!syncDesc || typeof syncDesc.value !== "function") throw Error("missing [Symbol.dispose]");
if (syncDesc.enumerable !== false || syncDesc.writable !== false || syncDesc.configurable !== false) {{
    throw Error("unexpected [Symbol.dispose] descriptor flags");
}}

const asyncDesc = Object.getOwnPropertyDescriptor(proto, Symbol.asyncDispose);
if (!asyncDesc || typeof asyncDesc.value !== "function") throw Error("missing [Symbol.asyncDispose]");
if (asyncDesc.enumerable !== false || asyncDesc.writable !== false || asyncDesc.configurable !== false) {{
    throw Error("unexpected [Symbol.asyncDispose] descriptor flags");
}}

let hijacked = false;
const inherited = Object.create(conn);
Object.defineProperty(inherited, "closeSync", {{ value() {{ hijacked = true; }} }});
Object.defineProperty(inherited, "close", {{ async value() {{ hijacked = true; }} }});

const forgedSyncReceivers = [
    null,
    undefined,
    42,
    "str",
    {{}},
    {{ closeSync() {{ hijacked = true; }} }},
    new Proxy(conn, {{}}),
    inherited,
];

for (const receiver of forgedSyncReceivers) {{
    let caught = null;
    try {{
        proto[Symbol.dispose].call(receiver);
    }} catch (err) {{
        caught = err;
    }}
    if (!(caught instanceof TypeError)) {{
        throw Error(`expected TypeError for sync forged receiver, got ${{caught}}`);
    }}
}}

const forgedAsyncReceivers = [
    null,
    undefined,
    42,
    "str",
    {{}},
    {{ async close() {{ hijacked = true; }} }},
    new Proxy(conn, {{}}),
    inherited,
];

for (const receiver of forgedAsyncReceivers) {{
    let caught = null;
    try {{
        await proto[Symbol.asyncDispose].call(receiver);
    }} catch (err) {{
        caught = err;
    }}
    if (!(caught instanceof TypeError)) {{
        throw Error(`expected TypeError for async forged receiver, got ${{caught}}`);
    }}
}}

if (hijacked) throw Error("forged receiver invoked overridden close/closeSync");
if (conn.closed) throw Error("forged receiver checks closed genuine connection");

conn[Symbol.dispose]();
if (!conn.closed) throw Error("genuine conn[Symbol.dispose]() did not close connection");
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let _ = fixture.finish();
}

#[test]
fn hostile_object_and_error_prototype_pollution_on_async_ops() {
    let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"polluted-ok\n"));
    let blob = js_bytes(&host_key_blob(7));

    run_js(&format!(
        r#"
import {{ connect }} from "vael:ssh";

const pollutedKeys = [
    "ok",
    "value",
    "stdout",
    "status",
    "code",
    "name",
    "message",
    "closed",
    "id",
    "sftpTimeoutMs",
    "agentSocket",
];
let setterTriggered = false;
for (const key of pollutedKeys) {{
    Object.defineProperty(Object.prototype, key, {{
        __proto__: null,
        configurable: true,
        get() {{ return "polluted-" + key; }},
        set() {{ setterTriggered = true; }},
    }});
}}
for (const key of ["code", "name", "message"]) {{
    Object.defineProperty(Error.prototype, key, {{
        __proto__: null,
        configurable: true,
        get() {{ return "err-proto-" + key; }},
        set() {{ setterTriggered = true; }},
    }});
}}

try {{
    // Async connect rejection under polluted prototypes.
    let authMethodErr = null;
    try {{
        await connect({{
            host: "127.0.0.1",
            port: 1,
            username: "fixture",
            hostKey: {blob},
        }});
    }} catch (err) {{
        authMethodErr = err;
    }}
    if (!authMethodErr || authMethodErr.name !== "SshError" || authMethodErr.code !== "VAEL_SSH_AUTH_METHOD") {{
        throw Error("polluted prototypes hijacked async connect error");
    }}

    // Async connect + exec + fatal sftp error + close under polluted prototypes.
    const conn = await connect({{
        host: "127.0.0.1",
        port: {port},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
        sftpTimeoutMs: 5000,
    }});
    const res = await conn.exec("probe");
    if (res.status !== 0 || String.fromCharCode(...res.stdout) !== "polluted-ok\n") {{
        throw Error("polluted prototypes corrupted async exec result");
    }}

    let sftpErr = null;
    try {{
        await conn.sftp.stat("/missing");
    }} catch (err) {{
        sftpErr = err;
    }}
    if (!sftpErr || sftpErr.name !== "SshError" || sftpErr.code !== "VAEL_SSH_SESSION" || !conn.closed) {{
        throw Error("polluted prototypes corrupted async sftp error");
    }}
    if (setterTriggered) {{
        throw Error("SSH async ops triggered hostile prototype setter");
    }}
}} finally {{
    for (const key of pollutedKeys) {{
        delete Object.prototype[key];
    }}
    for (const key of ["code", "name", "message"]) {{
        delete Error.prototype[key];
    }}
}}
"#,
        port = fixture.port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
    ));
    let fin = fixture.finish();
    assert_eq!(fin.commands, vec![b"probe".to_vec()]);
}

#[test]
fn aborting_in_flight_sftp_download_returns_closed_and_leaves_no_temp_files() {
    use neotales_ssh::channel::MAX_CHANNEL_DATA_SIZE;
    use neotales_ssh::sftp::SftpServer;
    use std::collections::{HashMap, VecDeque};
    use std::io::{self, Read as _};
    use std::sync::atomic::AtomicBool;

    struct ServerSftpChannel<'a, T: ChannelTransport> {
        sessions: &'a mut ServerSessions<T>,
        session: u32,
        incoming: VecDeque<u8>,
        eof: bool,
        stall_on_write: Arc<AtomicBool>,
        mid_transfer_tx: Option<mpsc::Sender<()>>,
    }

    impl<T: ChannelTransport> io::Read for ServerSftpChannel<'_, T> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            while self.incoming.is_empty() {
                if self.eof {
                    return Ok(0);
                }
                match self.sessions.dispatch_one() {
                    Ok(SessionEvent::Data { session, data }) if session == self.session => {
                        let len = data.len();
                        self.incoming.extend(data);
                        if len > 0 {
                            let _ = self
                                .sessions
                                .increase_local_window(self.session, len as u32);
                        }
                    }
                    Ok(SessionEvent::Eof { session }) | Ok(SessionEvent::Close { session })
                        if session == self.session =>
                    {
                        self.eof = true;
                        return Ok(0);
                    }
                    Ok(_) => {}
                    Err(_) => {
                        self.eof = true;
                        return Ok(0);
                    }
                }
            }
            let n = buf.len().min(self.incoming.len());
            for dst in &mut buf[..n] {
                *dst = self.incoming.pop_front().expect("buffered byte");
            }
            Ok(n)
        }
    }

    impl<T: ChannelTransport> io::Write for ServerSftpChannel<'_, T> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.stall_on_write.load(Ordering::Acquire) {
                if let Some(tx) = self.mid_transfer_tx.take() {
                    let _ = tx.send(());
                }
                let mut drain = [0_u8; 64];
                while let Ok(n) = self.read(&mut drain) {
                    if n == 0 {
                        break;
                    }
                }
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "aborted"));
            }
            if buf.is_empty() {
                return Ok(0);
            }
            loop {
                let Some(ch) = self.sessions.connection().channel(self.session) else {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "channel closed"));
                };
                let n = buf
                    .len()
                    .min(ch.remote_window() as usize)
                    .min(ch.remote_maximum_packet_size() as usize)
                    .min(MAX_CHANNEL_DATA_SIZE);
                if n > 0 {
                    return self
                        .sessions
                        .send_data(self.session, &buf[..n])
                        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "send failed"));
                }
                match self.sessions.dispatch_one() {
                    Ok(SessionEvent::WindowAdjusted { .. }) => {}
                    _ => return Err(io::Error::new(io::ErrorKind::BrokenPipe, "window closed")),
                }
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let (mid_transfer_tx, mid_transfer_rx) = mpsc::channel::<()>();

    // SFTP server: serves INIT, LSTAT, OPEN, first 32 KiB READ, then reads the
    // second READ request (guaranteeing temp file creation and chunk 1 write),
    // signals `mid_transfer_tx`, and stalls until the client closes the socket.
    let sftp_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind sftp");
    let sftp_port = sftp_listener.local_addr().expect("addr").port();
    let sftp_server_handle = thread::spawn(move || {
        let Ok((stream, _)) = sftp_listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let mut key_seed = [7_u8; 32];
        let config = ServerConfig::new(Ed25519Signer::from_seed(&mut key_seed));
        let Ok(mut transport) = config.accept(stream) else {
            return;
        };
        let policy = ServerAuthPolicy::new(4)
            .expect("policy")
            .with_password_verifier(|cand: &str| cand == TEST_PASSWORD);
        if authenticate_server(&mut transport, &policy).is_err() {
            return;
        }
        let mut sessions = ServerSessions::with_policy(transport, |req| {
            if matches!(req, SessionRequest::Subsystem { name } if name == b"sftp") {
                SessionDecision::accept(0)
            } else {
                SessionDecision::reject()
            }
        });
        let sftp_session = loop {
            match sessions.dispatch_one() {
                Ok(SessionEvent::Request {
                    session,
                    accepted: true,
                    ..
                }) => break session,
                Ok(_) => {}
                Err(_) => return,
            }
        };

        let mut files = HashMap::new();
        files.insert(b"/remote/big.bin".to_vec(), vec![b'z'; 128 * 1024]);
        let stall_on_write = Arc::new(AtomicBool::new(false));
        let channel = ServerSftpChannel {
            sessions: &mut sessions,
            session: sftp_session,
            incoming: VecDeque::new(),
            eof: false,
            stall_on_write: Arc::clone(&stall_on_write),
            mid_transfer_tx: Some(mid_transfer_tx),
        };
        let mut server = SftpServer::new(channel, files);
        // 1: INIT, 2: LSTAT, 3: OPEN, 4: READ #1 (32 KiB)
        for _ in 0..4 {
            if server.serve_one().is_err() {
                return;
            }
        }
        // Arm stall-on-write so `serve_one` #5 reads READ #2 (proving the
        // client created its temp file and wrote chunk #1) and then blocks on
        // the reply write until the client aborts the connection.
        stall_on_write.store(true, Ordering::Release);
        let _ = server.serve_one();
    });

    // Probe server blocks until `mid_transfer_rx` fires, synchronizing JS cleanly.
    let probe_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind probe");
    let probe_port = probe_listener.local_addr().expect("addr").port();
    let probe_handle = thread::spawn(move || {
        let Ok((stream, _)) = probe_listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let mut key_seed = [7_u8; 32];
        let config = ServerConfig::new(Ed25519Signer::from_seed(&mut key_seed));
        let Ok(mut transport) = config.accept(stream) else {
            return;
        };
        let policy = ServerAuthPolicy::new(4)
            .expect("policy")
            .with_password_verifier(|cand: &str| cand == TEST_PASSWORD);
        if authenticate_server(&mut transport, &policy).is_err() {
            return;
        }
        let mut sessions = ServerSessions::with_policy(transport, |req| {
            if matches!(req, SessionRequest::Exec { .. }) {
                SessionDecision::accept(0)
            } else {
                SessionDecision::reject()
            }
        });
        loop {
            match sessions.dispatch_one() {
                Ok(SessionEvent::Request {
                    session,
                    accepted: true,
                    ..
                }) => {
                    let _ = mid_transfer_rx.recv();
                    let _ = sessions.send_data(session, b"mid-transfer\n");
                    let _ = sessions.send_exit_status(session);
                    let _ = sessions.send_eof(session);
                    let _ = sessions.send_close(session);
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });

    let local_dir = tempfile::tempdir().expect("temp dir");
    let local_dst = local_dir.path().join("aborted-download.bin");
    let blob = js_bytes(&host_key_blob(7));

    run_js(&format!(
        r#"
import {{ connect }} from "vael:ssh";

const [conn, probe] = await Promise.all([
    connect({{
        host: "127.0.0.1",
        port: {sftp_port},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        sftpTimeoutMs: 30000,
    }}),
    connect({{
        host: "127.0.0.1",
        port: {probe_port},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 10000,
    }}),
]);

const dlPromise = conn.sftp.download("/remote/big.bin", {local_dst});
const syncRes = await probe.exec("sync");
if (syncRes.status !== 0) throw Error("probe failed");

await conn.close();
if (!conn.closed) throw Error("conn.closed must be true after close()");

let dlErr = null;
try {{
    await dlPromise;
}} catch (err) {{
    dlErr = err;
}}
if (!dlErr || dlErr.name !== "SshError" || dlErr.code !== "VAEL_SSH_CLOSED") {{
    throw Error("expected VAEL_SSH_CLOSED on aborted sftp.download, got " + dlErr);
}}

await probe.close();
"#,
        sftp_port = sftp_port,
        probe_port = probe_port,
        password = js_string(TEST_PASSWORD),
        blob = blob,
        local_dst = js_string(local_dst.to_str().expect("utf8 local_dst")),
    ));

    let leftover: Vec<_> = fs::read_dir(local_dir.path())
        .expect("read_dir")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert!(
        leftover.is_empty(),
        "aborted sftp.download left partial/temp files behind: {leftover:?}"
    );

    sftp_server_handle.join().expect("sftp server thread");
    probe_handle.join().expect("probe server thread");
}

#[test]
fn pq_composite_host_key_pinning_and_oversize_bound_work_in_v8() {
    use neotales_ssh::composite_hostkey::CompositeSigner;

    let mut mldsa_seed = [0x41u8; 32];
    let mut ed_seed = [0x42u8; 32];
    let signer = CompositeSigner::from_mldsa44_ed25519_seeds(&mut mldsa_seed, &mut ed_seed);
    let pq_blob = signer.public_key_blob().expect("pq blob");
    assert!(pq_blob.len() > 1024);

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback");
    let port = listener.local_addr().expect("local address").port();
    let handle = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
        let mut key_seed = [7u8; 32];
        let config = ServerConfig::new(Ed25519Signer::from_seed(&mut key_seed))
            .with_composite_host_key(signer);
        let Ok(mut transport) = config.accept(stream) else {
            return;
        };
        let Ok(policy) = ServerAuthPolicy::new(4)
            .map(|policy| policy.with_password_verifier(|pw: &str| pw == TEST_PASSWORD))
        else {
            return;
        };
        if authenticate_server(&mut transport, &policy).is_err() {
            return;
        }
        let mut sessions = ServerSessions::with_policy(transport, |request| {
            if let SessionRequest::Exec { .. } = request {
                SessionDecision::accept(0)
            } else {
                SessionDecision::reject()
            }
        });
        serve(&mut sessions, Reply::Fixed(b"v8-pq\n"));
    });

    let blob_js = js_bytes(&pq_blob);
    run_js(&format!(
        r#"
import {{ connect, connectSync }} from "vael:ssh";
let limitErr = null;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: 1,
        username: "fixture",
        password: {password},
        hostKey: new Uint8Array(16385),
    }});
}} catch (err) {{
    limitErr = err;
}}
if (!limitErr || limitErr.code !== "VAEL_SSH_LIMIT") {{
    throw Error("expected VAEL_SSH_LIMIT for 16385B hostKey, got " + limitErr);
}}

await using conn = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob_js},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const res = await conn.exec("uname");
const text = Array.from(res.stdout, (b) => String.fromCharCode(b)).join("");
if (res.status !== 0 || text !== "v8-pq\n") {{
    throw Error("unexpected PQ SSH exec result");
}}
"#,
        port = port,
        password = js_string(TEST_PASSWORD),
        blob_js = blob_js,
    ));
    handle.join().expect("pq server thread");
}
