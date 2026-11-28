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
import { connect } from "vael:ssh";
import * as aliased from "vael:ssh";

const registry = Vael.getBuiltInModule("vael:ssh");
if (typeof registry !== "object" || registry === null) throw Error("missing registry module");
if (Vael.getBuiltInModule("vael:ssh") !== registry) throw Error("registry lookup is not cached");
if (!Object.isFrozen(registry)) throw Error("registry module is not frozen");
if (registry.connect !== connect) throw Error("import is not the registry function");
if (aliased.connect !== connect) throw Error("vael: import is not the registry function");
const registryNames = Object.keys(registry).sort().join(",");
const moduleNames = Object.keys(aliased).sort().join(",");
if (registryNames !== moduleNames) throw Error("export list drifted: " + registryNames + " / " + moduleNames);
if (registry.MAX_COMMAND_BYTES !== 65536) throw Error("MAX_COMMAND_BYTES");
if (registry.MAX_OUTPUT_BYTES !== 8388608) throw Error("MAX_OUTPUT_BYTES");
if (registry.DEFAULT_CONNECT_TIMEOUT_MS !== 15000) throw Error("DEFAULT_CONNECT_TIMEOUT_MS");
if (registry.DEFAULT_EXEC_TIMEOUT_MS !== 30000) throw Error("DEFAULT_EXEC_TIMEOUT_MS");
if (typeof globalThis.connect === "function") throw Error("connect leaked as a global");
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
import {{ connect }} from "vael:ssh";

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

expectCode("VAEL_SSH_HOST_KEY_REQUIRED", () => connect({{
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password: "fixture",
}}));
expectCode("VAEL_SSH_HOST_KEY_REQUIRED", () => connect({{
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
import {{ connect }} from "vael:ssh";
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

expectType(() => connect(), "no argument");
expectType(() => connect(base, base), "two arguments");
expectType(() => connect(null), "null options");
expectType(() => connect([]), "array options");
expectType(() => connect({{ ...base, unknownOption: true }}), "unknown option");
expectType(() => connect({{ ...base, host: 1 }}), "host type");
expectType(() => connect({{ ...base, username: null }}), "username type");
expectType(() => connect({{ ...base, password: 1 }}), "password type");
expectType(() => connect({{ ...base, privateKey: "text" }}), "privateKey type");
expectType(() => connect({{ ...base, hostKey: "text" }}), "hostKey type");
expectRange(() => connect({{ ...base, port: 0 }}), "port zero");
expectRange(() => connect({{ ...base, port: 65536 }}), "port high");
expectRange(() => connect({{ ...base, port: 1.5 }}), "port fraction");
expectRange(() => connect({{ ...base, connectTimeoutMs: 0 }}), "connect timeout zero");
expectRange(() => connect({{ ...base, execTimeoutMs: 600001 }}), "exec timeout high");

expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{ ...base, password: undefined }}), "no auth");
expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{
    ...base,
    privateKey: Uint8Array.from([1, 2, 3]),
}}), "two auth methods");
expectCode("VAEL_SSH_ARGUMENT", () => connect({{ ...base, passphrase: "x" }}), "passphrase without key");
expectCode("VAEL_SSH_CREDENTIAL", () => connect({{
    ...base,
    password: undefined,
    privateKey: new Uint8Array(0),
}}), "empty key");
expectCode("VAEL_SSH_ARGUMENT", () => connect({{ ...base, password: "\uD800" }}), "lone surrogate password");
expectType(() => connect({{ ...base, agent: 1 }}), "agent type");
expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{ ...base, agent: true }}), "two auth methods");
expectCode("VAEL_SSH_ARGUMENT", () => connect({{
    ...base,
    password: undefined,
    agent: true,
    passphrase: "unused",
}}), "agent passphrase");
expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{ ...base, password: undefined, agent: false }}), "agent false alone");
expectCode("VAEL_SSH_HOST_KEY", () => connect({{ ...base, hostKey: Uint8Array.from([1, 2, 3]) }}), "bad pin");
expectCode("VAEL_SSH_KNOWN_HOSTS", () => connect({{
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
import { connect } from "vael:ssh";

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

noSecret(() => connect({
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password,
}), "VAEL_SSH_HOST_KEY_REQUIRED");

noSecret(() => connect({
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    password: undefined,
    privateKey: key,
    passphrase,
    knownHosts: "not a known-hosts line",
}), "VAEL_SSH_KNOWN_HOSTS");

noSecret(() => connect({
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
import {{ connect }} from "vael:ssh";
let failed = false;
try {{
    connect({{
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
import {{ connect }} from "vael:ssh";
let failed = false;
try {{
    connect({{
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
import {{ connect }} from "vael:ssh";
let failed = false;
try {{
    connect({{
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
import {{ connect, MAX_COMMAND_BYTES, MAX_OUTPUT_BYTES }} from "vael:ssh";
const connection = connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
if (connection.closed) throw Error("new connection is closed");
if (MAX_COMMAND_BYTES !== 65536 || MAX_OUTPUT_BYTES !== 8388608) throw Error("limits");

function text(bytes) {{
    let result = "";
    for (let index = 0; index < bytes.length; index += 1) {{
        result += String.fromCharCode(bytes[index]);
    }}
    return result;
}}

const first = connection.exec("echo hello");
if (!(first.stdout instanceof Uint8Array)) throw Error("stdout type");
if (text(first.stdout) !== "fixture stdout\n") throw Error("stdout bytes");
if (first.status !== 0) throw Error("status");

const second = connection.exec("echo héllo");
if (text(second.stdout) !== "fixture stdout\n") throw Error("second stdout");
if (second.status !== 0) throw Error("second status");

connection.close();
connection.close();
if (!connection.closed) throw Error("close did not mark the connection closed");
try {{
    connection.exec("echo again");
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
import {{ connect }} from "vael:ssh";
const connection = connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    knownHosts: {known_hosts},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.exec("hostname");
if (result.status !== 0) throw Error("status");
if (result.stdout.length !== 12) throw Error("output length");
connection.close();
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
import {{ connect, MAX_COMMAND_BYTES }} from "vael:ssh";
const connection = connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
try {{
    connection.exec("x".repeat(MAX_COMMAND_BYTES + 1));
    throw Error("oversized command was accepted");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_LIMIT") throw error;
}}
if (connection.closed) throw Error("an argument error closed the connection");
connection.close();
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
import {{ connect }} from "vael:ssh";
const connection = connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.exec("split");
if (result.status !== 0) throw Error("status");
let text = "";
for (let index = 0; index < result.stdout.length; index += 1) {{
    text += String.fromCharCode(result.stdout[index]);
}}
if (text !== "before\nafter\n") throw Error("stdout truncated: " + JSON.stringify(text));
connection.close();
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
import {{ connect }} from "vael:ssh";
const connection = connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.exec("close-first");
if (result.status !== 0) throw Error("status");
let text = "";
for (let index = 0; index < result.stdout.length; index += 1) {{
    text += String.fromCharCode(result.stdout[index]);
}}
if (text !== "close-first\n") throw Error("stdout " + JSON.stringify(text));
connection.close();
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
import {{ connect, MAX_OUTPUT_BYTES }} from "vael:ssh";
const connection = connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 30000,
}});
try {{
    connection.exec("flood");
    throw Error("oversized output was accepted");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_LIMIT") throw error;
}}
if (!connection.closed) throw Error("the connection stayed usable after a fatal limit");
try {{
    connection.exec("echo again");
    throw Error("exec after a fatal limit succeeded");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_CLOSED") throw error;
}}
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
import {{ connect }} from "vael:ssh";
let failed = false;
try {{
    connect({{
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
import {{ connect }} from "vael:ssh";
const connection = connect({{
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
    connection.exec("stall");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_TIMEOUT") throw error;
    failed = true;
}}
if (!failed) throw Error("the silent server did not hit the exec deadline");
if (!connection.closed) throw Error("a timed-out exec left the connection usable");
try {{
    connection.exec("again");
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
import {{ connect }} from "vael:ssh";
let failed = false;
try {{
    connect({{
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
import {{ connect }} from "vael:ssh";
let failed = false;
try {{
    // Port 1 would fail to connect if the key were not validated first.
    connect({{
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
import {{ connect }} from "vael:ssh";
const connection = connect({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: undefined,
    privateKey: {private_key},
    hostKey: {host_key},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.exec("whoami");
if (result.status !== 0) throw Error("status");
if (result.stdout.length !== 12) throw Error("output length");
connection.close();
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
import {{ connect }} from "vael:ssh";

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
expectType(() => connect({{ ...base, agentSocket: 123 }}), "agentSocket number");
expectType(() => connect({{ ...base, agentSocket: null }}), "agentSocket null");
expectType(() => connect({{ ...base, agentSocket: true }}), "agentSocket boolean");
expectType(() => connect({{ ...base, agentSocket: {{}} }}), "agentSocket object");
expectCode("VAEL_SSH_ARGUMENT", () => connect({{ ...base, agentSocket: "" }}), "agentSocket empty");
expectCode("VAEL_SSH_ARGUMENT", () => connect({{ ...base, agentSocket: "bad\0sock" }}), "agentSocket NUL");
expectCode("VAEL_SSH_ARGUMENT", () => connect({{ ...base, agentSocket: "\uD800" }}), "agentSocket surrogate");
expectCode("VAEL_SSH_LIMIT", () => connect({{ ...base, agentSocket: "a".repeat(4097) }}), "agentSocket >4096");

// agentSocket conflicts
expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{ ...base, password: "pw", agentSocket: "/tmp/sock" }}), "agentSocket + password");
expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{ ...base, privateKey: Uint8Array.from([1, 2, 3]), agentSocket: "/tmp/sock" }}), "agentSocket + privateKey");
expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{ ...base, agent: false, agentSocket: "/tmp/sock" }}), "agentSocket + agent: false");
expectCode("VAEL_SSH_ARGUMENT", () => connect({{ ...base, agentSocket: "/tmp/sock", passphrase: "secret" }}), "agentSocket + passphrase");

// agentSocket path must never leak in error messages
const secretSock = "/tmp/unique-secret-agent-sock-9c41";
const errMissingHostKey = expectCode("VAEL_SSH_HOST_KEY_REQUIRED", () => connect({{
    host: "127.0.0.1",
    port: 1,
    username: "fixture",
    agentSocket: secretSock,
}}), "missing hostKey with agentSocket");
if (String(errMissingHostKey.message).includes(secretSock)) {{
    throw Error("error leaked agentSocket path");
}}
const errConflict = expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{
    ...base,
    password: "pw",
    agentSocket: secretSock,
}}), "conflict with agentSocket");
if (String(errConflict.message).includes(secretSock)) {{
    throw Error("conflict error leaked agentSocket path");
}}

// sftpTimeoutMs type & range validation
expectType(() => connect({{ ...base, password: "pw", sftpTimeoutMs: "1000" }}), "sftpTimeoutMs string");
expectType(() => connect({{ ...base, password: "pw", sftpTimeoutMs: null }}), "sftpTimeoutMs null");
expectType(() => connect({{ ...base, password: "pw", sftpTimeoutMs: true }}), "sftpTimeoutMs boolean");
expectRange(() => connect({{ ...base, password: "pw", sftpTimeoutMs: 0 }}), "sftpTimeoutMs 0");
expectRange(() => connect({{ ...base, password: "pw", sftpTimeoutMs: -1 }}), "sftpTimeoutMs -1");
expectRange(() => connect({{ ...base, password: "pw", sftpTimeoutMs: 600001 }}), "sftpTimeoutMs 600001");
expectRange(() => connect({{ ...base, password: "pw", sftpTimeoutMs: 1.5 }}), "sftpTimeoutMs fraction");
expectRange(() => connect({{ ...base, password: "pw", sftpTimeoutMs: NaN }}), "sftpTimeoutMs NaN");
expectRange(() => connect({{ ...base, password: "pw", sftpTimeoutMs: Infinity }}), "sftpTimeoutMs Infinity");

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
expectType(() => connect(withGetter), "connect getter must throw TypeError");
if (getterInvoked) throw Error("connect invoked accessor getter");

const withAgentGetter = {{ ...base }};
Object.defineProperty(withAgentGetter, "agentSocket", {{
    enumerable: true,
    get() {{
        getterInvoked = true;
        return "/tmp/sock";
    }},
}});
expectType(() => connect(withAgentGetter), "connect agentSocket getter must throw TypeError");
if (getterInvoked) throw Error("connect invoked agentSocket getter");

const nonEnum = {{ ...base, password: "pw" }};
Object.defineProperty(nonEnum, "sftpTimeoutMs", {{ enumerable: false, value: 1000 }});
expectType(() => connect(nonEnum), "non-enumerable option");

const withSym = {{ ...base, password: "pw", [Symbol("extra")]: 1 }};
expectType(() => connect(withSym), "symbol option");

expectType(() => connect(Object.create({{ ...base, password: "pw" }})), "inherited options object");
expectType(() => connect(new Proxy({{ ...base, password: "pw" }}, {{}})), "proxy options object");

// Prototype pollution on Object.prototype must not be consulted by connect()
Object.prototype.agentSocket = "/tmp/polluted-sock";
Object.prototype.sftpTimeoutMs = "bad";
try {{
    expectCode("VAEL_SSH_AUTH_METHOD", () => connect({{ ...base }}), "polluted Object.prototype ignored");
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
import {{ connect }} from "vael:ssh";

const conn = connect({{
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
if (sftpKeys !== "download,mkdir,readDir,remove,rmdir,stat,upload") {{
    throw Error("unexpected sftp keys: " + sftpKeys);
}}
if (sftp.stat.length !== 1 || sftp.readDir.length !== 1 || sftp.mkdir.length !== 1) {{
    throw Error("unexpected sftp 1-arg .length");
}}
if (sftp.remove.length !== 1 || sftp.rmdir.length !== 1) {{
    throw Error("unexpected sftp remove/rmdir .length");
}}
if (sftp.upload.length !== 2 || sftp.download.length !== 2) {{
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

// Arity checks
expectType(() => sftp.stat(), "stat 0");
expectType(() => sftp.stat("/a", "/b"), "stat 2");
expectType(() => sftp.readDir(), "readDir 0");
expectType(() => sftp.readDir("/a", {{}}, 1), "readDir 3");
expectType(() => sftp.mkdir(), "mkdir 0");
expectType(() => sftp.mkdir("/a", {{}}, 1), "mkdir 3");
expectType(() => sftp.remove(), "remove 0");
expectType(() => sftp.remove("/a", "/b"), "remove 2");
expectType(() => sftp.rmdir(), "rmdir 0");
expectType(() => sftp.rmdir("/a", "/b"), "rmdir 2");
expectType(() => sftp.upload(), "upload 0");
expectType(() => sftp.upload("/a"), "upload 1");
expectType(() => sftp.upload("/a", "/b", {{}}, 1), "upload 4");
expectType(() => sftp.download(), "download 0");
expectType(() => sftp.download("/a"), "download 1");
expectType(() => sftp.download("/a", "/b", {{}}, 1), "download 4");

// Path type & validation checks
for (const bad of [123, null, undefined, {{}}, []]) {{
    expectType(() => sftp.stat(bad), "stat path type");
    expectType(() => sftp.readDir(bad), "readDir path type");
    expectType(() => sftp.mkdir(bad), "mkdir path type");
    expectType(() => sftp.remove(bad), "remove path type");
    expectType(() => sftp.rmdir(bad), "rmdir path type");
    expectType(() => sftp.upload(bad, "/r"), "upload localPath type");
    expectType(() => sftp.upload("/l", bad), "upload remotePath type");
    expectType(() => sftp.download(bad, "/l"), "download remotePath type");
    expectType(() => sftp.download("/r", bad), "download localPath type");
}}

expectCode("VAEL_SSH_ARGUMENT", () => sftp.stat(""), "stat empty");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.stat("a\0b"), "stat NUL");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.stat("a".repeat(4097)), "stat >4096");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.stat("\uD800"), "stat surrogate");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.upload("", "/r"), "upload empty localPath");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.upload("a\0b", "/r"), "upload NUL localPath");
expectCode("VAEL_SSH_LIMIT", () => sftp.upload("a".repeat(4097), "/r"), "upload >4096 localPath");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.download("/r", ""), "download empty localPath");
expectCode("VAEL_SSH_ARGUMENT", () => sftp.download("/r", "a\0b"), "download NUL localPath");
expectCode("VAEL_SSH_LIMIT", () => sftp.download("/r", "a".repeat(4097)), "download >4096 localPath");

// Validation order parity: JS types/options before path content validation
expectType(() => sftp.readDir("", {{ badOpt: 1 }}), "readDir empty path + unknown option");
expectRange(() => sftp.readDir("", {{ maxEntries: 0 }}), "readDir empty path + range option");
expectType(() => sftp.mkdir("", {{ badOpt: 1 }}), "mkdir empty path + unknown option");
expectRange(() => sftp.mkdir("", {{ mode: -1 }}), "mkdir empty path + range option");
expectType(() => sftp.upload("", "/r", {{ badOpt: 1 }}), "upload empty path + unknown option");
expectRange(() => sftp.download("/r", "", {{ maxBytes: 0 }}), "download empty path + range option");

// SharedArrayBuffer-backed Uint8Array must be rejected with TypeError
const sab = new SharedArrayBuffer(16);
const sabView = new Uint8Array(sab);
expectType(() => conn.exec(sabView), "exec SharedArrayBuffer");

// Option validation
expectType(() => sftp.readDir("/a", null), "readDir null opts");
expectType(() => sftp.readDir("/a", []), "readDir array opts");
expectType(() => sftp.readDir("/a", {{ extra: 1 }}), "readDir unknown key");
expectType(() => sftp.readDir("/a", {{ maxEntries: "10" }}), "readDir maxEntries type");
expectRange(() => sftp.readDir("/a", {{ maxEntries: 0 }}), "readDir maxEntries 0");
expectRange(() => sftp.readDir("/a", {{ maxEntries: 100001 }}), "readDir maxEntries >100000");
expectRange(() => sftp.readDir("/a", {{ maxEntries: 1.5 }}), "readDir maxEntries fraction");

expectType(() => sftp.mkdir("/a", null), "mkdir null opts");
expectType(() => sftp.mkdir("/a", {{ extra: 1 }}), "mkdir unknown key");
expectType(() => sftp.mkdir("/a", {{ mode: "755" }}), "mkdir mode type");
expectRange(() => sftp.mkdir("/a", {{ mode: -1 }}), "mkdir mode -1");
expectRange(() => sftp.mkdir("/a", {{ mode: 0o10000 }}), "mkdir mode >0o7777");
expectRange(() => sftp.mkdir("/a", {{ mode: 1.5 }}), "mkdir mode fraction");

expectType(() => sftp.upload("/l", "/r", null), "upload null opts");
expectType(() => sftp.upload("/l", "/r", {{ extra: 1 }}), "upload unknown key");
expectType(() => sftp.upload("/l", "/r", {{ maxBytes: "10" }}), "upload maxBytes type");
expectRange(() => sftp.upload("/l", "/r", {{ maxBytes: 0 }}), "upload maxBytes 0");
expectRange(() => sftp.upload("/l", "/r", {{ maxBytes: 536870913 }}), "upload maxBytes >512MiB");
expectType(() => sftp.upload("/l", "/r", {{ overwrite: 1 }}), "upload overwrite type");
expectType(() => sftp.upload("/l", "/r", {{ mode: "644" }}), "upload mode type");
expectRange(() => sftp.upload("/l", "/r", {{ mode: 0o10000 }}), "upload mode >0o7777");
expectType(() => sftp.upload("/l", "/r", {{ followSymlinks: "yes" }}), "upload followSymlinks type");

expectType(() => sftp.download("/r", "/l", null), "download null opts");
expectType(() => sftp.download("/r", "/l", {{ mode: 0o600 }}), "download rejects mode");
expectType(() => sftp.download("/r", "/l", {{ followSymlinks: true }}), "download rejects followSymlinks");
expectType(() => sftp.download("/r", "/l", {{ maxBytes: "10" }}), "download maxBytes type");
expectRange(() => sftp.download("/r", "/l", {{ maxBytes: 0 }}), "download maxBytes 0");
expectRange(() => sftp.download("/r", "/l", {{ maxBytes: 536870913 }}), "download maxBytes >512MiB");
expectType(() => sftp.download("/r", "/l", {{ overwrite: 1 }}), "download overwrite type");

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
expectType(() => sftp.readDir("/a", getterOpts), "readDir getter rejected");
if (getterCalled) throw Error("readDir invoked option getter");
expectType(() => sftp.mkdir("/a", new Proxy({{}}, {{}})), "mkdir proxy rejected");
expectType(() => sftp.upload("/l", "/r", Object.create({{ overwrite: false }})), "upload inherited rejected");

// Validation failures never close the connection
if (conn.closed) throw Error("validation error closed connection");
const okExec = conn.exec("still-open");
if (okExec.status !== 0) throw Error("exec failed after validation errors");

// Explicit close makes every sftp method (even detached) throw VAEL_SSH_CLOSED,
// while JS argument type/option errors still surface before VAEL_SSH_CLOSED.
const {{ stat, readDir, mkdir, remove, rmdir, upload, download }} = conn.sftp;
conn.close();
if (!conn.closed) throw Error("conn.closed not true after close()");

expectType(() => stat(123), "closed stat non-string");
expectType(() => readDir("/a", {{ badOpt: 1 }}), "closed readDir unknown option");
expectRange(() => mkdir("/a", {{ mode: -1 }}), "closed mkdir range option");
expectCode("VAEL_SSH_CLOSED", () => stat(""), "closed stat empty string");
expectCode("VAEL_SSH_CLOSED", () => stat("/a"), "detached stat after close");
expectCode("VAEL_SSH_CLOSED", () => readDir("/a"), "detached readDir after close");
expectCode("VAEL_SSH_CLOSED", () => mkdir("/a"), "detached mkdir after close");
expectCode("VAEL_SSH_CLOSED", () => remove("/a"), "detached remove after close");
expectCode("VAEL_SSH_CLOSED", () => rmdir("/a"), "detached rmdir after close");
expectCode("VAEL_SSH_CLOSED", () => upload("/l", "/r"), "detached upload after close");
expectCode("VAEL_SSH_CLOSED", () => download("/r", "/l"), "detached download after close");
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
import {{ connect }} from "vael:ssh";

const conn = connect({{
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
    conn.sftp.stat("/etc/hosts");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_SESSION") throw error;
    failed = true;
}}
if (!failed) throw Error("expected VAEL_SSH_SESSION");
if (!conn.closed) throw Error("fatal SFTP error must mark connection closed");

try {{
    conn.sftp.rmdir("/tmp");
    throw Error("sftp after fatal error succeeded");
}} catch (error) {{
    if (error.code !== "VAEL_SSH_CLOSED") throw error;
}}
try {{
    conn.exec("echo hi");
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
import {{ connect }} from "vael:ssh";

const conn = connect({{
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
    conn.sftp.stat("/etc/hosts");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_TIMEOUT") throw error;
    timedOut = true;
}}
if (!timedOut) throw Error("expected VAEL_SSH_TIMEOUT");
if (!conn.closed) throw Error("sftp timeout must mark connection closed");
try {{
    conn.sftp.stat("/etc/hosts");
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

    fn find_binary(name: &str, fallbacks: &[&str]) -> Option<PathBuf> {
        for candidate in fallbacks {
            let path = Path::new(candidate);
            if path.is_file() {
                return Some(path.to_path_buf());
            }
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    let (Some(sshd_bin), Some(ssh_agent_bin), Some(ssh_keygen_bin), Some(ssh_add_bin)) = (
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
    ) else {
        eprintln!("skipping sshd/ssh-agent V8 e2e test: required OpenSSH binaries not present");
        return;
    };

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
import {{ connect }} from "vael:ssh";

const conn = connect({{
    host: "127.0.0.1",
    port: {port},
    username: {username},
    agentSocket: {agent_socket},
    hostKey: {host_key},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 5000,
}});

// exec via agentSocket auth
const exec1 = conn.exec("printf 'hello-v8'");
if (exec1.status !== 0) throw Error("exec1 status");
if (String.fromCharCode(...exec1.stdout) !== "hello-v8") throw Error("exec1 stdout");

// sftp.mkdir
conn.sftp.mkdir({remote_dir}, {{ mode: 0o750 }});

// sftp.upload
const upRes = conn.sftp.upload({local_src}, {remote_file}, {{ mode: 0o640 }});
if (Object.getPrototypeOf(upRes) !== null) throw Error("upload result proto not null");
if (!Object.isFrozen(upRes)) throw Error("upload result not frozen");
if (upRes.bytesTransferred !== {payload_len}) throw Error("upload bytesTransferred mismatch");

// sftp.upload overwrite: false -> VAEL_SSH_SFTP, leaves connection open
let overwriteErr = null;
try {{
    conn.sftp.upload({local_src}, {remote_file}, {{ overwrite: false }});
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
    conn.sftp.upload({local_src}, {remote_file}, {{ maxBytes: 512 }});
}} catch (e) {{
    upLimitErr = e;
}}
if (!upLimitErr || upLimitErr.code !== "VAEL_SSH_LIMIT") {{
    throw Error("expected VAEL_SSH_LIMIT on upload maxBytes");
}}
if (conn.closed) throw Error("upload limit closed connection");

// sftp.stat -> frozen null-prototype SftpStat
const st = conn.sftp.stat({remote_file});
if (Object.getPrototypeOf(st) !== null) throw Error("stat proto not null");
if (!Object.isFrozen(st)) throw Error("stat not frozen");
if (st.size !== {payload_len}) throw Error("stat.size");
if (st.isFile !== true || st.isDir !== false || st.isSymlink !== false) throw Error("stat flags");
if (typeof st.permissions !== "number" || (st.permissions & 0o777) !== 0o640) throw Error("stat permissions");
if (typeof st.uid !== "number" || typeof st.gid !== "number") throw Error("stat uid/gid");
if (typeof st.atime !== "number" || typeof st.mtime !== "number") throw Error("stat atime/mtime");

// sftp.readDir -> frozen Array of frozen null-prototype SftpDirEntry
const entries = conn.sftp.readDir({remote_dir}, {{ maxEntries: 10 }});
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
const dlRes = conn.sftp.download({remote_file}, {local_dst});
if (Object.getPrototypeOf(dlRes) !== null || !Object.isFrozen(dlRes)) throw Error("download result not frozen null-proto");
if (dlRes.bytesTransferred !== {payload_len}) throw Error("download bytesTransferred");

// sftp.download overwrite: false on existing local file -> VAEL_SSH_IO, leaves connection open
let dlNoClobber = null;
try {{
    conn.sftp.download({remote_file}, {local_dst}, {{ overwrite: false }});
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
    conn.sftp.download({remote_file}, {local_dst}, {{ maxBytes: 512, overwrite: true }});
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
    conn.sftp.stat({missing_remote});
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

const exec2 = conn.exec("printf 'still-alive'");
if (exec2.status !== 0) throw Error("exec2 status");
if (String.fromCharCode(...exec2.stdout) !== "still-alive") throw Error("exec2 stdout");

// sftp.remove & sftp.rmdir
conn.sftp.remove({remote_file});
conn.sftp.rmdir({remote_dir});

let afterRmErr = null;
try {{
    conn.sftp.stat({remote_dir});
}} catch (e) {{
    afterRmErr = e;
}}
if (!afterRmErr || afterRmErr.code !== "VAEL_SSH_SFTP") {{
    throw Error("expected VAEL_SSH_SFTP after rmdir");
}}
if (conn.closed) throw Error("stat after rmdir closed connection");

conn.close();
if (!conn.closed) throw Error("close() did not mark closed");
let closedErr = null;
try {{
    conn.sftp.stat({remote_dir});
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
        payload_len = payload.len(),
    ));

    assert_eq!(
        fs::read(&local_dst).expect("read downloaded file"),
        payload,
        "downloaded file bytes did not match uploaded payload"
    );
}
