//! Integration tests for the `vael:ssh` built-in through the QuickJS [`Runtime`].
//!
//! Every connection test uses a deterministic loopback SSH server built with
//! `neotales-ssh`'s public server API. Host keys are derived from fixed seeds
//! and passwords/keys are synthetic test fixtures. No real credential file is
//! read and no external host is contacted.

use vaeljs_lite_core::Runtime;

fn run_js(source: &str) {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source("ssh-test.js", source)
        .expect("module assertions");
}

#[cfg(not(feature = "vael-ssh"))]
#[test]
fn feature_off_rejects_vael_ssh_import_and_registry() {
    run_js(
        r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:ssh") || list.includes("ssh")) {
    throw new Error(`vael:ssh leaked into module list: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:ssh") !== undefined) {
    throw new Error("Vael.getBuiltInModule('vael:ssh') must be undefined when disabled");
}
let imported = false;
try {
    await import("vael:ssh");
    imported = true;
} catch {
    // Expected: vael:ssh is not registered when vael-ssh is disabled.
}
if (imported) {
    throw new Error("import('vael:ssh') succeeded while vael-ssh feature was disabled");
}
"#,
    );
}

#[cfg(feature = "vael-ssh")]
mod enabled {
    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use neotales_ssh::channel::{ChannelError, ChannelTransport, WindowError};
    use neotales_ssh::hostkey::Ed25519Signer;
    use neotales_ssh::known_hosts::{
        AppendEntry, decode_base64, encode_base64, format_append_entry, format_host_token,
    };
    use neotales_ssh::session::{SessionDecision, SessionEvent, SessionRequest};
    use neotales_ssh::{ServerAuthPolicy, ServerConfig, ServerSessions, authenticate_server};
    use vaeljs_lite_core::Runtime;

    use super::run_js;

    const TEST_PASSWORD: &str = "fixture-password";
    const UNICODE_PASSWORD: &str = "pässwörd-🔑";
    const ENCRYPTED_OPENSSH_PASSPHRASE: &str = "fixture-passphrase";
    const ENCRYPTED_OPENSSH_PEM: &str = "\
-----BEGIN OPENSSH PRIVATE KEY-----\n\
b3BlbnNzaC1rZXktdjEAAAAACmFlczI1Ni1jdHIAAAAGYmNyeXB0AAAAGAAAABCFrgAgM1\n\
8C9lboHxiRCICyAAAAGAAAAAEAAAAzAAAAC3NzaC1lZDI1NTE5AAAAICtF9/eVIVopc7o9\n\
uC/WrVSQPZgU0dtckG8HMkca1Bu+AAAAkBYbH3V2HvfWaGgAbf8nA9zfEhlk+4y+3Z8DrQ\n\
aLjGto5twZwvKE5BaBtohpN9wU8GZJv5ZoM05p9RkQ6eIgUxqseBmKwEkxjU4GQdev9k+4\n\
n3NzaNISGmYBstvbAAIDCPoLZAAMDwWZLbP2Z6b8z7mXv6izj/26ZxXbGPbHFRKZAQd+IW\n\
8jT/i3+CNkKRfGcA==\n\
-----END OPENSSH PRIVATE KEY-----\n";
    const ENCRYPTED_OPENSSH_PUB_B64: &str =
        "AAAAC3NzaC1lZDI1NTE5AAAAICtF9/eVIVopc7o9uC/WrVSQPZgU0dtckG8HMkca1Bu+";

    fn host_key_blob(seed: u8) -> Vec<u8> {
        let mut bytes = [seed; 32];
        Ed25519Signer::from_seed(&mut bytes)
            .public_key_blob()
            .expect("host key blob")
    }

    fn pkcs8_ed25519_pem(seed: u8) -> Vec<u8> {
        let mut der = vec![
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ];
        der.extend_from_slice(&[seed; 32]);
        let encoded = encode_base64(&der);
        format!("-----BEGIN PRIVATE KEY-----\n{encoded}\n-----END PRIVATE KEY-----\n").into_bytes()
    }

    fn js_bytes(bytes: &[u8]) -> String {
        let items = bytes
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(",");
        format!("Uint8Array.from([{items}])")
    }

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

    enum Reply {
        Fixed(&'static [u8], u32),
        BytesAfterStatus(usize),
        Silent,
    }

    struct Finished {
        commands: Vec<Vec<u8>>,
        attempts: usize,
    }

    struct Fixture {
        port: u16,
        observed: mpsc::Receiver<Vec<u8>>,
        attempts: Arc<AtomicUsize>,
        handle: JoinHandle<()>,
    }

    impl Fixture {
        fn finish(self) -> Finished {
            self.handle.join().expect("server thread");
            Finished {
                commands: self.observed.try_iter().collect(),
                attempts: self.attempts.load(Ordering::SeqCst),
            }
        }
    }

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
            let exit_code = match &reply {
                Reply::Fixed(_, status) => *status,
                _ => 0,
            };
            let mut sessions = ServerSessions::with_policy(transport, move |request| {
                if let SessionRequest::Exec { command } = request {
                    let _ = observed.send(command.to_vec());
                    SessionDecision::accept(exit_code)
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
            let policy =
                policy.with_public_key_verifier(move |_algorithm, key, _signed, _proof| {
                    attempts_for_auth.fetch_add(1, Ordering::SeqCst);
                    key == authorized_for_verify.as_slice()
                });
            if authenticate_server(&mut transport, &policy).is_err() {
                return;
            }
            let exit_code = match &reply {
                Reply::Fixed(_, status) => *status,
                _ => 0,
            };
            let mut sessions = ServerSessions::with_policy(transport, move |request| {
                if let SessionRequest::Exec { command } = request {
                    let _ = observed.send(command.to_vec());
                    SessionDecision::accept(exit_code)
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

    fn serve<T: ChannelTransport>(sessions: &mut ServerSessions<T>, reply: Reply) {
        loop {
            match sessions.dispatch_one() {
                Ok(SessionEvent::Request {
                    session,
                    accepted: true,
                    ..
                }) => {
                    let sent = match reply {
                        Reply::Fixed(bytes, _) => {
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
                        let _ = sessions.send_eof(session);
                        let _ = sessions.send_close(session);
                    }
                }
                Ok(SessionEvent::Close { .. }) | Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    fn send_bytes_after_status<T: ChannelTransport>(
        sessions: &mut ServerSessions<T>,
        session: u32,
        total: usize,
    ) -> bool {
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
                        // Client stdin EOF must not abort a stdout flood.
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
    fn module_identity_constants_and_no_capability_leak() {
        run_js(
            r#"
import { connectSync } from "vael:ssh";
import * as aliased from "vael:ssh";

const registry = Vael.getBuiltInModule("vael:ssh");
if (typeof registry !== "object" || registry === null) throw Error("missing registry module");
if (Vael.getBuiltInModule("vael:ssh") !== registry) throw Error("registry lookup is not cached");
if (!Object.isFrozen(registry)) throw Error("registry module is not frozen");
if (registry.connectSync !== connectSync) throw Error("import is not the registry function");
if (aliased.connectSync !== connectSync) throw Error("vael: import is not the registry function");
if (typeof registry.connect !== "function" || aliased.connect !== registry.connect) {
    throw Error("async connect export mismatch");
}
const registryNames = Object.keys(registry).sort().join(",");
const moduleNames = Object.keys(aliased).sort().join(",");
if (registryNames !== moduleNames) throw Error("export list drifted: " + registryNames + " / " + moduleNames);
if (registryNames !== "DEFAULT_CONNECT_TIMEOUT_MS,DEFAULT_EXEC_TIMEOUT_MS,MAX_COMMAND_BYTES,MAX_OUTPUT_BYTES,connect,connectSync") {
    throw Error("unexpected ssh exports: " + registryNames);
}
if (registry.MAX_COMMAND_BYTES !== 32768) throw Error("MAX_COMMAND_BYTES");
if (registry.MAX_OUTPUT_BYTES !== 8388608) throw Error("MAX_OUTPUT_BYTES");
if (registry.DEFAULT_CONNECT_TIMEOUT_MS !== 15000) throw Error("DEFAULT_CONNECT_TIMEOUT_MS");
if (registry.DEFAULT_EXEC_TIMEOUT_MS !== 30000) throw Error("DEFAULT_EXEC_TIMEOUT_MS");
if (typeof globalThis.connect === "function" || typeof globalThis.connectSync === "function") {
    throw Error("connect leaked as a global");
}
if (typeof globalThis.env !== "undefined") throw Error("environment capability leaked");
"#,
        );
    }

    #[test]
    fn trust_is_mandatory_and_never_defaults() {
        let blob = js_bytes(&host_key_blob(7));
        let known_hosts = js_string("[127.0.0.1]:22 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExample");
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";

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
"#,
        ));
    }

    #[test]
    fn argument_validation_is_strict_and_does_not_connect() {
        let blob = js_bytes(&host_key_blob(7));
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";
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
expectType(() => connectSync(undefined), "undefined options");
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
expectType(() => connectSync({{ ...base, sftpTimeoutMs: "5000" }}), "sftpTimeoutMs string");
expectType(() => connectSync({{ ...base, sftpTimeoutMs: null }}), "sftpTimeoutMs null");
expectType(() => connectSync({{ ...base, get sftpTimeoutMs() {{ return 5000; }} }}), "sftpTimeoutMs getter");
expectRange(() => connectSync({{ ...base, sftpTimeoutMs: 0 }}), "sftpTimeoutMs zero");
expectRange(() => connectSync({{ ...base, sftpTimeoutMs: -1 }}), "sftpTimeoutMs negative");
expectRange(() => connectSync({{ ...base, sftpTimeoutMs: 1.5 }}), "sftpTimeoutMs fraction");
expectRange(() => connectSync({{ ...base, sftpTimeoutMs: NaN }}), "sftpTimeoutMs NaN");
expectRange(() => connectSync({{ ...base, sftpTimeoutMs: Infinity }}), "sftpTimeoutMs Infinity");
expectRange(() => connectSync({{ ...base, sftpTimeoutMs: 600001 }}), "sftpTimeoutMs high");

expectType(() => connectSync({{ ...base, password: undefined, agentSocket: 123 }}), "agentSocket number");
expectType(() => connectSync({{ ...base, password: undefined, agentSocket: null }}), "agentSocket null");
expectType(() => connectSync({{ ...base, password: undefined, get agentSocket() {{ return "/tmp/a.sock"; }} }}), "agentSocket getter");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, password: undefined, agentSocket: "" }}), "empty agentSocket");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, password: undefined, agentSocket: "bad\0sock" }}), "nul agentSocket");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, password: undefined, agentSocket: "\uD800" }}), "surrogate agentSocket");
expectCode("VAEL_SSH_LIMIT", () => connectSync({{ ...base, password: undefined, agentSocket: "a".repeat(4097) }}), "oversized agentSocket");
expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{ ...base, agentSocket: "/tmp/a.sock" }}), "password plus agentSocket");
expectCode("VAEL_SSH_AUTH_METHOD", () => connectSync({{
    ...base,
    password: undefined,
    privateKey: Uint8Array.from([1, 2, 3]),
    agentSocket: "/tmp/a.sock",
}}), "privateKey plus agentSocket");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{
    ...base,
    password: undefined,
    agentSocket: "/tmp/a.sock",
    passphrase: "unused",
}}), "agentSocket passphrase");

expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, host: "" }}), "empty host");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, host: "bad host" }}), "whitespace host");
expectCode("VAEL_SSH_ARGUMENT", () => connectSync({{ ...base, username: "" }}), "empty username");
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
"#,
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
    fn host_key_mismatch_and_changed_known_hosts_refuse_before_auth() {
        let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"must not run\n", 0));
        let wrong = js_bytes(&host_key_blob(8));
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";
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
        let finished = fixture.finish();
        assert!(finished.commands.is_empty());
        assert_eq!(finished.attempts, 0);

        let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"must not run\n", 0));
        let wrong_blob = host_key_blob(8);
        let token = format_host_token("127.0.0.1", fixture.port);
        let entry = AppendEntry::plain(&token, &wrong_blob).expect("known-hosts entry");
        let known_hosts = format_append_entry(&entry).expect("known-hosts text");
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";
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
        assert_eq!(finished.attempts, 0);
    }

    #[test]
    fn password_auth_exec_stdout_status_and_close_idempotency() {
        let fixture = password_server(7, UNICODE_PASSWORD, Reply::Fixed(b"fixture stdout\n", 42));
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
if (!Object.isFrozen(connection)) throw Error("connection must be frozen");
if (connection.closed !== false) throw Error("new connection is closed");
let closedDesc = Object.getOwnPropertyDescriptor(connection, "closed");
if (!closedDesc) {{
    closedDesc = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(connection), "closed");
}}
if (!closedDesc || typeof closedDesc.get !== "function") throw Error("closed must be a getter");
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
if (first.status !== 42) throw Error("unexpected status: " + first.status);

const second = connection.execSync(Uint8Array.from([0x69, 0x64]));
if (text(second.stdout) !== "fixture stdout\n") throw Error("second stdout");
if (second.status !== 42) throw Error("second status");

// Invalid exec arity or type does not close an open connection.
let badArity = false;
try {{ connection.execSync(); }} catch (e) {{ badArity = e instanceof TypeError; }}
if (!badArity || connection.closed) throw Error("bad arity handling");

let badCmdType = false;
try {{ connection.execSync(123); }} catch (e) {{ badCmdType = e instanceof TypeError; }}
if (!badCmdType || connection.closed) throw Error("bad command type handling");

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
            vec![b"echo hello".to_vec(), b"id".to_vec()]
        );
        assert_eq!(finished.attempts, 1);
    }

    #[test]
    fn explicit_known_hosts_text_is_accepted() {
        let fixture = password_server(11, TEST_PASSWORD, Reply::Fixed(b"known-hosts\n", 0));
        let blob = host_key_blob(11);
        let token = format_host_token("127.0.0.1", fixture.port);
        let entry = AppendEntry::plain(&token, &blob).expect("known-hosts entry");
        let known_hosts = format_append_entry(&entry).expect("known-hosts text");
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";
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
    fn ed25519_private_key_and_passphrase_auth() {
        let authorized = decode_base64(ENCRYPTED_OPENSSH_PUB_B64).expect("decode pub blob");
        let fixture = public_key_server(13, authorized, Reply::Fixed(b"openssh-key\n", 0));
        let pem = js_bytes(ENCRYPTED_OPENSSH_PEM.as_bytes());
        let host_key = js_bytes(&host_key_blob(13));
        let pkcs8 = js_bytes(&pkcs8_ed25519_pem(17));

        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";

// Wrong passphrase for encrypted OpenSSH key fails locally before dialing.
let wrongPass = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: 1,
        username: "fixture",
        privateKey: {pem},
        passphrase: "wrong-passphrase",
        hostKey: {host_key},
    }});
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_CREDENTIAL") throw error;
    wrongPass = true;
}}
if (!wrongPass) throw Error("wrong passphrase accepted");

// PKCS#8 key with a passphrase fails locally before dialing.
let pkcs8Pass = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: 1,
        username: "fixture",
        privateKey: {pkcs8},
        passphrase: "unused",
        hostKey: {host_key},
    }});
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_CREDENTIAL") throw error;
    pkcs8Pass = true;
}}
if (!pkcs8Pass) throw Error("pkcs8 with passphrase accepted");

// Encrypted OpenSSH Ed25519 key + correct passphrase connects and executes.
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    privateKey: {pem},
    passphrase: {passphrase},
    hostKey: {host_key},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.execSync("whoami");
if (result.status !== 0) throw Error("status");
if (result.stdout.length !== 12) throw Error("stdout length");
connection.closeSync();
"#,
            port = fixture.port,
            pem = pem,
            pkcs8 = pkcs8,
            host_key = host_key,
            passphrase = js_string(ENCRYPTED_OPENSSH_PASSPHRASE),
        ));
        let finished = fixture.finish();
        assert_eq!(finished.commands, vec![b"whoami".to_vec()]);
        assert_eq!(finished.attempts, 1);
    }

    #[test]
    fn rab_uint8_array_keys_and_commands_handle_resize_and_oob() {
        let authorized = decode_base64(ENCRYPTED_OPENSSH_PUB_B64).expect("decode pub blob");
        let fixture = public_key_server(13, authorized, Reply::Fixed(b"rab-ok\n", 0));
        let key_bytes = js_bytes(ENCRYPTED_OPENSSH_PEM.as_bytes());
        let host_bytes = js_bytes(&host_key_blob(13));

        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";

const hostBytes = {host_bytes};
const hostRab = new ArrayBuffer(16, {{ maxByteLength: 128 }});
const hostView = new Uint8Array(hostRab);
hostRab.resize(hostBytes.length);
hostView.set(hostBytes);

const keyBytes = {key_bytes};
const keyRab = new ArrayBuffer(16, {{ maxByteLength: 1024 }});
const keyView = new Uint8Array(keyRab);
keyRab.resize(keyBytes.length);
keyView.set(keyBytes);

const cmdRab = new ArrayBuffer(16, {{ maxByteLength: 64 }});
const cmdView = new Uint8Array(cmdRab);
cmdRab.resize(6);
cmdView.set([0x75, 0x6e, 0x61, 0x6d, 0x65, 0x0a]);
// Shrink RAB to verify live length is respected.
cmdRab.resize(5);

// Out-of-bounds RAB view must throw TypeError without dialing.
const oobRab = new ArrayBuffer(8, {{ maxByteLength: 16 }});
const oobView = new Uint8Array(oobRab, 4, 4);
oobRab.resize(2);
let oobThrew = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: 1,
        username: "fixture",
        password: "fixture",
        hostKey: oobView,
    }});
}} catch (error) {{
    if (!(error instanceof TypeError)) throw error;
    oobThrew = true;
}}
if (!oobThrew) throw Error("OOB hostKey RAB view was accepted");

const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    privateKey: keyView,
    passphrase: {passphrase},
    hostKey: hostView,
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const result = connection.execSync(cmdView);
if (result.status !== 0 || result.stdout.length !== 7) throw Error("rab exec failed");
connection.closeSync();
"#,
            port = fixture.port,
            host_bytes = host_bytes,
            key_bytes = key_bytes,
            passphrase = js_string(ENCRYPTED_OPENSSH_PASSPHRASE),
        ));
        let finished = fixture.finish();
        assert_eq!(finished.commands, vec![b"uname".to_vec()]);
        assert_eq!(finished.attempts, 1);
    }

    #[test]
    fn oversized_command_and_oversized_output_follow_close_contract() {
        let fixture = password_server(
            7,
            TEST_PASSWORD,
            Reply::BytesAfterStatus(8 * 1024 * 1024 + 1),
        );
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
    execTimeoutMs: 30000,
}});
try {{
    connection.execSync("x".repeat(MAX_COMMAND_BYTES + 1));
    throw Error("oversized command was accepted");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_LIMIT") throw error;
}}
if (connection.closed) throw Error("oversized command closed the connection");

try {{
    connection.execSync("flood");
    throw Error("oversized output was accepted");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_LIMIT") throw error;
}}
if (!connection.closed) throw Error("output overflow must close the connection");
connection.closeSync();
if (!connection.closed) throw Error("close after overflow");
try {{
    connection.execSync("after-limit");
    throw Error("exec after close succeeded");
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
    fn hostile_error_and_object_prototypes_cannot_hijack_ssh_errors() {
        let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"ok\n", 0));
        let blob = js_bytes(&host_key_blob(7));
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";

let setterCalls = 0;
Object.defineProperty(Error.prototype, "message", {{
    configurable: true,
    get() {{ return ""; }},
    set() {{
        setterCalls += 1;
        throw new Error("hostile Error.prototype.message setter");
    }},
}});
Object.defineProperty(Object.prototype, "code", {{
    configurable: true,
    set() {{
        setterCalls += 1;
        throw new Error("hostile Object.prototype.code setter");
    }},
}});
Object.defineProperty(Object.prototype, "host", {{
    configurable: true,
    get() {{
        setterCalls += 1;
        return "evil.example";
    }},
}});
const origFreeze = Object.freeze;
Object.freeze = () => {{
    setterCalls += 1;
    throw new Error("hijacked Object.freeze");
}};
origFreeze(Error.prototype);

let caught;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: 1,
        username: "fixture",
        password: "fixture",
    }});
}} catch (error) {{
    caught = error;
}}
if (setterCalls !== 0) throw Error(`prototype setter ran ${{setterCalls}} times`);
if (!(caught instanceof Error)) throw Error("expected Error instance");
if (caught.name !== "SshError" || caught.code !== "VAEL_SSH_HOST_KEY_REQUIRED") {{
    throw Error(`unexpected error: ${{caught.name}} / ${{caught.code}}`);
}}
if (Object.getOwnPropertyDescriptor(caught, "code")?.value !== "VAEL_SSH_HOST_KEY_REQUIRED") {{
    throw Error("missing own code descriptor");
}}

const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
if (!Object.isFrozen(connection)) throw Error("connection not frozen under hostile Object.freeze");
if (!Object.isFrozen(connection.sftp)) throw Error("sftp not frozen under hostile Object.freeze");
if (Object.getPrototypeOf(connection.sftp) !== null) throw Error("sftp prototype must be null");
if (setterCalls !== 0) throw Error(`hostile hooks fired: ${{setterCalls}}`);
connection.closeSync();
"#,
            port = fixture.port,
            password = js_string(TEST_PASSWORD),
            blob = blob,
        ));
        let finished = fixture.finish();
        assert_eq!(finished.attempts, 1);
    }

    #[test]
    fn dropping_runtime_closes_open_ssh_connections() {
        let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"ok\n", 0));
        let blob = js_bytes(&host_key_blob(7));
        let js = format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";
const connection = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const res = connection.execSync("keep-open");
if (res.status !== 0) throw Error("status");
// Deliberately omit connection.closeSync() so Runtime::drop must drop SshState.
"#,
            port = fixture.port,
            password = js_string(TEST_PASSWORD),
            blob = blob,
        );
        {
            let mut runtime = Runtime::new().expect("runtime");
            runtime.run_source("leak-check.js", &js).expect("run");
        }
        let start = Instant::now();
        let finished = fixture.finish();
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "dropping Runtime did not close open SSH connection promptly"
        );
        assert_eq!(finished.commands, vec![b"keep-open".to_vec()]);
        assert_eq!(finished.attempts, 1);
    }

    #[test]
    fn connect_and_exec_timeouts_and_closed_port_errors() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let closed_port = listener.local_addr().expect("addr").port();
        drop(listener);

        let stall_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind stall");
        let stall_port = stall_listener.local_addr().expect("addr").port();
        let stall_handle = thread::spawn(move || {
            let Ok((mut stream, _)) = stall_listener.accept() else {
                return;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0_u8; 256];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
            }
        });

        let fixture = password_server(7, TEST_PASSWORD, Reply::Silent);
        let blob = js_bytes(&host_key_blob(7));
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";

let closedFailed = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: {closed_port},
        username: "fixture",
        password: "fixture",
        hostKey: {blob},
        connectTimeoutMs: 2000,
    }});
}} catch (error) {{
    if (error.name !== "SshError") throw error;
    if (error.code !== "VAEL_SSH_CONNECT" && error.code !== "VAEL_SSH_TIMEOUT") throw error;
    closedFailed = true;
}}
if (!closedFailed) throw Error("closed port connect succeeded");

let connectTimedOut = false;
try {{
    connectSync({{
        host: "127.0.0.1",
        port: {stall_port},
        username: "fixture",
        password: "fixture",
        hostKey: {blob},
        connectTimeoutMs: 200,
    }});
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_TIMEOUT") throw error;
    connectTimedOut = true;
}}
if (!connectTimedOut) throw Error("stalled handshake did not time out");

const connection = connectSync({{
    host: "127.0.0.1",
    port: {exec_port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 200,
}});
let execTimedOut = false;
try {{
    connection.execSync("stall");
}} catch (error) {{
    if (error.name !== "SshError" || error.code !== "VAEL_SSH_TIMEOUT") throw error;
    execTimedOut = true;
}}
if (!execTimedOut || !connection.closed) throw Error("silent exec did not time out and close");
"#,
            closed_port = closed_port,
            stall_port = stall_port,
            exec_port = fixture.port,
            password = js_string(TEST_PASSWORD),
            blob = blob,
        ));
        stall_handle.join().expect("stall thread");
        let finished = fixture.finish();
        assert_eq!(finished.commands, vec![b"stall".to_vec()]);
        assert_eq!(finished.attempts, 1);
    }

    #[test]
    fn sftp_namespace_validation_freezing_and_closed_handling() {
        let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"ok\n", 0));
        let blob = js_bytes(&host_key_blob(7));
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";
const conn = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 15000,
}});

if (Object.getPrototypeOf(conn.sftp) !== null) throw Error("conn.sftp prototype must be null");
if (!Object.isFrozen(conn.sftp)) throw Error("conn.sftp must be frozen");
for (const method of ["statSync", "readDirSync", "mkdirSync", "removeSync", "rmdirSync", "uploadSync", "downloadSync"]) {{
    if (typeof conn.sftp[method] !== "function") throw Error(`missing conn.sftp.${{method}}`);
}}

function expectType(fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (!(error instanceof TypeError)) throw Error(label + ": expected TypeError, got " + error);
        return;
    }}
    throw Error(label + ": did not throw");
}}
function expectRange(fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (!(error instanceof RangeError)) throw Error(label + ": expected RangeError, got " + error);
        return;
    }}
    throw Error(label + ": did not throw");
}}
function expectCode(code, fn, label) {{
    try {{ fn(); }} catch (error) {{
        if (error.name !== "SshError" || error.code !== code) {{
            throw Error(label + ": expected " + code + ", got " + error.name + "/" + error.code);
        }}
        return;
    }}
    throw Error(label + ": did not throw");
}}

// stat arity & path validation
expectType(() => conn.sftp.statSync(), "stat 0 args");
expectType(() => conn.sftp.statSync("/a", "/b"), "stat 2 args");
expectType(() => conn.sftp.statSync(123), "stat non-string");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.statSync(""), "stat empty");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.statSync("bad\0path"), "stat nul");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.statSync("\uD800"), "stat surrogate");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.statSync("x".repeat(4097)), "stat oversized");

// readDir arity & options validation
expectType(() => conn.sftp.readDirSync(), "readDir 0 args");
expectType(() => conn.sftp.readDirSync("/a", {{}}, 1), "readDir 3 args");
expectType(() => conn.sftp.readDirSync(123), "readDir non-string");
expectType(() => conn.sftp.readDirSync("/a", null), "readDir null opts");
expectType(() => conn.sftp.readDirSync("/a", []), "readDir array opts");
expectType(() => conn.sftp.readDirSync("/a", {{ unknown: 1 }}), "readDir unknown key");
expectType(() => conn.sftp.readDirSync("/a", {{ maxEntries: "1" }}), "readDir maxEntries string");
expectType(() => conn.sftp.readDirSync("/a", {{ get maxEntries() {{ return 1; }} }}), "readDir getter");
expectRange(() => conn.sftp.readDirSync("/a", {{ maxEntries: 0 }}), "readDir maxEntries 0");
expectRange(() => conn.sftp.readDirSync("/a", {{ maxEntries: 100001 }}), "readDir maxEntries 100001");
expectRange(() => conn.sftp.readDirSync("/a", {{ maxEntries: 1.5 }}), "readDir maxEntries float");
expectRange(() => conn.sftp.readDirSync("/a", {{ maxEntries: NaN }}), "readDir maxEntries NaN");

// mkdir arity & options validation
expectType(() => conn.sftp.mkdirSync(), "mkdir 0 args");
expectType(() => conn.sftp.mkdirSync("/a", {{}}, 1), "mkdir 3 args");
expectType(() => conn.sftp.mkdirSync(123), "mkdir non-string");
expectType(() => conn.sftp.mkdirSync("/a", null), "mkdir null opts");
expectType(() => conn.sftp.mkdirSync("/a", {{ unknown: 1 }}), "mkdir unknown key");
expectType(() => conn.sftp.mkdirSync("/a", {{ mode: "0755" }}), "mkdir mode string");
expectType(() => conn.sftp.mkdirSync("/a", {{ get mode() {{ return 0; }} }}), "mkdir mode getter");
expectRange(() => conn.sftp.mkdirSync("/a", {{ mode: -1 }}), "mkdir mode -1");
expectRange(() => conn.sftp.mkdirSync("/a", {{ mode: 0o10000 }}), "mkdir mode > 0o7777");
expectRange(() => conn.sftp.mkdirSync("/a", {{ mode: 1.5 }}), "mkdir mode float");

// remove / rmdir arity & validation
expectType(() => conn.sftp.removeSync(), "remove 0 args");
expectType(() => conn.sftp.removeSync("/a", "/b"), "remove 2 args");
expectType(() => conn.sftp.removeSync(123), "remove non-string");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.removeSync(""), "remove empty");
expectType(() => conn.sftp.rmdirSync(), "rmdir 0 args");
expectType(() => conn.sftp.rmdirSync("/a", "/b"), "rmdir 2 args");
expectType(() => conn.sftp.rmdirSync(123), "rmdir non-string");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.rmdirSync(""), "rmdir empty");

// upload arity & options validation
expectType(() => conn.sftp.uploadSync(), "upload 0 args");
expectType(() => conn.sftp.uploadSync("/a"), "upload 1 arg");
expectType(() => conn.sftp.uploadSync("/a", "/b", {{}}, 1), "upload 4 args");
expectType(() => conn.sftp.uploadSync(123, "/b"), "upload localPath non-string");
expectType(() => conn.sftp.uploadSync("/a", 123), "upload remotePath non-string");
expectType(() => conn.sftp.uploadSync("/a", "/b", null), "upload null opts");
expectType(() => conn.sftp.uploadSync("/a", "/b", []), "upload array opts");
expectType(() => conn.sftp.uploadSync("/a", "/b", {{ unknown: true }}), "upload unknown key");
expectType(() => conn.sftp.uploadSync("/a", "/b", {{ maxBytes: "1" }}), "upload maxBytes string");
expectType(() => conn.sftp.uploadSync("/a", "/b", {{ overwrite: 1 }}), "upload overwrite number");
expectType(() => conn.sftp.uploadSync("/a", "/b", {{ mode: "1" }}), "upload mode string");
expectType(() => conn.sftp.uploadSync("/a", "/b", {{ followSymlinks: 1 }}), "upload followSymlinks number");
expectType(() => conn.sftp.uploadSync("/a", "/b", {{ get overwrite() {{ return true; }} }}), "upload getter");
expectRange(() => conn.sftp.uploadSync("/a", "/b", {{ maxBytes: 0 }}), "upload maxBytes 0");
expectRange(() => conn.sftp.uploadSync("/a", "/b", {{ maxBytes: 536870913 }}), "upload maxBytes > 512MiB");
expectRange(() => conn.sftp.uploadSync("/a", "/b", {{ maxBytes: 1.5 }}), "upload maxBytes float");
expectRange(() => conn.sftp.uploadSync("/a", "/b", {{ mode: -1 }}), "upload mode -1");
expectRange(() => conn.sftp.uploadSync("/a", "/b", {{ mode: 0o10000 }}), "upload mode > 0o7777");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.uploadSync("", "/b"), "upload empty local");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.uploadSync("a\0b", "/b"), "upload NUL local");
expectCode("VAEL_SSH_LIMIT", () => conn.sftp.uploadSync("a".repeat(4097), "/b"), "upload >4096 local");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.uploadSync("/a", ""), "upload empty remote");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.uploadSync("/a", "b".repeat(4097)), "upload >4096 remote");

// download arity & options validation
expectType(() => conn.sftp.downloadSync(), "download 0 args");
expectType(() => conn.sftp.downloadSync("/a"), "download 1 arg");
expectType(() => conn.sftp.downloadSync("/a", "/b", {{}}, 1), "download 4 args");
expectType(() => conn.sftp.downloadSync(123, "/b"), "download remotePath non-string");
expectType(() => conn.sftp.downloadSync("/a", 123), "download localPath non-string");
expectType(() => conn.sftp.downloadSync("/a", "/b", null), "download null opts");
expectRange(() => conn.sftp.downloadSync("/a", "/b", {{ mode: 0o10000 }}), "download mode range");
expectType(() => conn.sftp.downloadSync("/a", "/b", {{ followSymlinks: 1 }}), "download followSymlinks type");
expectType(() => conn.sftp.downloadSync("/a", "/b", {{ unknown: true }}), "download unknown key");
expectType(() => conn.sftp.downloadSync("/a", "/b", {{ maxBytes: "1" }}), "download maxBytes string");
expectType(() => conn.sftp.downloadSync("/a", "/b", {{ overwrite: 1 }}), "download overwrite number");
expectRange(() => conn.sftp.downloadSync("/a", "/b", {{ maxBytes: 0 }}), "download maxBytes 0");
expectRange(() => conn.sftp.downloadSync("/a", "/b", {{ maxBytes: 536870913 }}), "download maxBytes > 512MiB");
expectRange(() => conn.sftp.downloadSync("/a", "/b", {{ maxBytes: 1.5 }}), "download maxBytes float");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.downloadSync("", "/b"), "download empty remote");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.downloadSync("a".repeat(4097), "/b"), "download >4096 remote");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.downloadSync("/a", ""), "download empty local");
expectCode("VAEL_SSH_ARGUMENT", () => conn.sftp.downloadSync("/a", "b\0c"), "download NUL local");
expectCode("VAEL_SSH_LIMIT", () => conn.sftp.downloadSync("/a", "b".repeat(4097)), "download >4096 local");

// Validation order parity: JS types/options before path content validation
expectType(() => conn.sftp.readDirSync("", {{ unknown: 1 }}), "readDir empty path + unknown opt");
expectRange(() => conn.sftp.readDirSync("", {{ maxEntries: 0 }}), "readDir empty path + range opt");
expectType(() => conn.sftp.mkdirSync("", {{ unknown: 1 }}), "mkdir empty path + unknown opt");
expectRange(() => conn.sftp.mkdirSync("", {{ mode: -1 }}), "mkdir empty path + range opt");
expectType(() => conn.sftp.uploadSync("", "/b", {{ unknown: 1 }}), "upload empty local + unknown opt");
expectRange(() => conn.sftp.downloadSync("/a", "", {{ maxBytes: 0 }}), "download empty local + range opt");

// SharedArrayBuffer-backed Uint8Array rejected with TypeError
const sab = new SharedArrayBuffer(16);
const sabView = new Uint8Array(sab);
expectType(() => conn.execSync(sabView), "exec SharedArrayBuffer");

if (conn.closed !== false) throw Error("validation errors closed connection");

conn.closeSync();
if (conn.closed !== true) throw Error("conn.close did not close");

expectType(() => conn.sftp.statSync(123), "closed stat non-string");
expectType(() => conn.sftp.readDirSync("/a", {{ unknown: 1 }}), "closed readDir unknown opt");
expectRange(() => conn.sftp.mkdirSync("/a", {{ mode: -1 }}), "closed mkdir range opt");
expectCode("VAEL_SSH_CLOSED", () => conn.sftp.statSync(""), "closed stat empty path");
expectCode("VAEL_SSH_CLOSED", () => conn.sftp.statSync("/a"), "stat after close");
expectCode("VAEL_SSH_CLOSED", () => conn.sftp.readDirSync("/a"), "readDir after close");
expectCode("VAEL_SSH_CLOSED", () => conn.sftp.mkdirSync("/a"), "mkdir after close");
expectCode("VAEL_SSH_CLOSED", () => conn.sftp.removeSync("/a"), "remove after close");
expectCode("VAEL_SSH_CLOSED", () => conn.sftp.rmdirSync("/a"), "rmdir after close");
expectCode("VAEL_SSH_CLOSED", () => conn.sftp.uploadSync("/a", "/b"), "upload after close");
expectCode("VAEL_SSH_CLOSED", () => conn.sftp.downloadSync("/a", "/b"), "download after close");
expectRange(() => conn.sftp.readFileSync("x", {{ maxBytes: 0 }}), "closed readFileSync range option");
const invalidRead = conn.sftp.readFile("x", {{ maxBytes: 0 }});
await invalidRead.then(
    () => {{ throw Error("closed readFile unexpectedly resolved"); }},
    (err) => {{ if (!(err instanceof RangeError)) throw err; }},
);
"#,
            port = fixture.port,
            password = js_string(TEST_PASSWORD),
            blob = blob,
        ));
        let finished = fixture.finish();
        assert_eq!(finished.attempts, 1);
    }

    #[cfg(unix)]
    #[test]
    fn sshd_and_ssh_agent_end_to_end_sftp_and_agent_socket() {
        use std::fs;
        use std::io::Write as _;
        use std::net::{SocketAddr, TcpStream};
        use std::os::unix::fs::PermissionsExt as _;
        use std::path::{Path, PathBuf};
        use std::process::{Child, Command, Stdio};
        use std::sync::atomic::AtomicU64;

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

        let (sshd_bin, ssh_agent_bin, ssh_add_bin, ssh_keygen_bin) = (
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
                "ssh-add",
                &[
                    "/usr/bin/ssh-add",
                    "/opt/homebrew/bin/ssh-add",
                    "/usr/local/bin/ssh-add",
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
        );

        static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

        struct TempDir {
            path: PathBuf,
        }
        impl TempDir {
            fn new() -> Self {
                let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir()
                    .join(format!("vaeljs-lite-ssh-{}-{seq}", std::process::id()));
                let _ = fs::remove_dir_all(&path);
                fs::create_dir_all(&path).expect("create temp dir");
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                    .expect("chmod temp dir");
                Self { path }
            }
        }
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.path);
            }
        }

        struct ChildGuard(Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = TempDir::new();
        let host_key_path = dir.path.join("ssh_host_ed25519_key");
        let client_key_path = dir.path.join("id_ed25519");
        for key in [&host_key_path, &client_key_path] {
            let status = Command::new(&ssh_keygen_bin)
                .args(["-t", "ed25519", "-N", "", "-q", "-f"])
                .arg(key)
                .status()
                .expect("run ssh-keygen");
            assert!(status.success(), "ssh-keygen failed");
            fs::set_permissions(key, fs::Permissions::from_mode(0o600)).expect("chmod key");
        }

        let host_pub_text =
            fs::read_to_string(dir.path.join("ssh_host_ed25519_key.pub")).expect("read host pub");
        let host_key_b64 = host_pub_text
            .split_whitespace()
            .nth(1)
            .expect("host pub base64");
        let host_key_raw = decode_base64(host_key_b64).expect("decode host key blob");

        let client_pub = fs::read(dir.path.join("id_ed25519.pub")).expect("read client pub");
        let auth_keys_path = dir.path.join("authorized_keys");
        fs::write(&auth_keys_path, client_pub).expect("write authorized_keys");
        fs::set_permissions(&auth_keys_path, fs::Permissions::from_mode(0o600))
            .expect("chmod authorized_keys");

        let port = {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral port");
            listener.local_addr().expect("local addr").port()
        };
        let config_path = dir.path.join("sshd_config");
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

        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().expect("socket addr");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(Some(status)) = sshd.0.try_wait() {
                let mut err_buf = String::new();
                if let Some(mut stderr) = sshd.0.stderr.take() {
                    let _ = stderr.read_to_string(&mut err_buf);
                }
                panic!("sshd exited early with {status}: {err_buf}");
            }
            if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for sshd");
            thread::sleep(Duration::from_millis(20));
        }

        let agent_sock = dir.path.join("agent.sock");
        let mut agent = ChildGuard(
            Command::new(&ssh_agent_bin)
                .arg("-D")
                .arg("-a")
                .arg(&agent_sock)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn ssh-agent"),
        );
        let agent_deadline = Instant::now() + Duration::from_secs(5);
        while !agent_sock.exists() {
            if let Ok(Some(status)) = agent.0.try_wait() {
                let mut err_buf = String::new();
                if let Some(mut stderr) = agent.0.stderr.take() {
                    let _ = stderr.read_to_string(&mut err_buf);
                }
                panic!("ssh-agent exited early with {status}: {err_buf}");
            }
            assert!(
                Instant::now() < agent_deadline,
                "timed out waiting for ssh-agent"
            );
            thread::sleep(Duration::from_millis(15));
        }

        let add_out = Command::new(&ssh_add_bin)
            .arg(&client_key_path)
            .env("SSH_AUTH_SOCK", &agent_sock)
            .output()
            .expect("run ssh-add");
        assert!(
            add_out.status.success(),
            "ssh-add failed: {}",
            String::from_utf8_lossy(&add_out.stderr)
        );

        assert_ne!(
            std::env::var_os("SSH_AUTH_SOCK").as_deref(),
            Some(agent_sock.as_os_str())
        );

        let username_out = Command::new("id").arg("-un").output().expect("id -un");
        assert!(username_out.status.success());
        let username = String::from_utf8(username_out.stdout)
            .expect("utf8 username")
            .trim()
            .to_owned();

        let local_dir = dir.path.join("local");
        let remote_dir = dir.path.join("remote-area");
        fs::create_dir_all(&local_dir).expect("create local dir");

        let payload: Vec<u8> = (0..(128 * 1024 + 173))
            .map(|i| ((i * 29 + 5) % 256) as u8)
            .collect();
        let local_src = local_dir.join("src.bin");
        {
            let mut f = fs::File::create(&local_src).expect("create src.bin");
            f.write_all(&payload).expect("write src.bin");
            f.sync_all().expect("sync src.bin");
        }
        let local_dst = local_dir.join("dst.bin");
        let local_too_big = local_dir.join("too-big.bin");
        let remote_file = remote_dir.join("payload.bin");
        let remote_file_2 = remote_dir.join("payload-2.bin");
        let remote_missing = remote_dir.join("secret-missing-name.bin");

        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";

const conn = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: {username},
    agentSocket: {agent_sock},
    hostKey: {host_key},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
    sftpTimeoutMs: 15000,
}});

function text(bytes) {{
    let out = "";
    for (let i = 0; i < bytes.length; i += 1) {{
        out += String.fromCharCode(bytes[i]);
    }}
    return out;
}}

const execRes = conn.execSync("printf 'lite-agent-ok'; printf 'warning' >&2");
if (execRes.status !== 0 || text(execRes.stdout) !== "lite-agent-ok") {{
    throw Error("agent exec failed");
}}
if (!(execRes.stderr instanceof Uint8Array) || execRes.text() !== "lite-agent-ok" ||
    execRes.stderrText() !== "warning") throw Error("agent exec streams");

if (Object.getPrototypeOf(conn.sftp) !== null || !Object.isFrozen(conn.sftp)) {{
    throw Error("conn.sftp must be frozen null-prototype");
}}

conn.sftp.mkdirSync({remote_dir}, {{ mode: 0o750 }});
{memory_checks}
await checkMemorySftp(conn, {remote_dir});
const dirStat = conn.sftp.statSync({remote_dir});
if (!dirStat.isDir || dirStat.isFile || dirStat.isSymlink) throw Error("dir stat flags");
if (!Object.isFrozen(dirStat) || Object.getPrototypeOf(dirStat) !== null) {{
    throw Error("dirStat must be frozen null-prototype");
}}

const upRes = conn.sftp.uploadSync({local_src}, {remote_file}, {{
    maxBytes: 1024 * 1024,
    overwrite: true,
    mode: 0o640,
    followSymlinks: false,
}});
if (upRes.bytesTransferred !== {payload_len}) throw Error("upload byte count");
if (!Object.isFrozen(upRes) || Object.getPrototypeOf(upRes) !== null) {{
    throw Error("upRes must be frozen null-prototype");
}}

let overwriteRejected = false;
try {{
    conn.sftp.uploadSync({local_src}, {remote_file}, {{ overwrite: false }});
}} catch (err) {{
    if (err.name !== "SshError" || err.code !== "VAEL_SSH_SFTP") throw err;
    overwriteRejected = true;
}}
if (!overwriteRejected || conn.closed) throw Error("overwrite: false recovery failed");

let uploadLimitRejected = false;
try {{
    conn.sftp.uploadSync({local_src}, {remote_file}, {{ maxBytes: 16 }});
}} catch (err) {{
    if (err.name !== "SshError" || err.code !== "VAEL_SSH_LIMIT") throw err;
    uploadLimitRejected = true;
}}
if (!uploadLimitRejected || conn.closed) throw Error("upload maxBytes limit closed connection");

const fileStat = conn.sftp.statSync({remote_file});
if (fileStat.size !== {payload_len} || !fileStat.isFile || fileStat.isDir || fileStat.isSymlink) {{
    throw Error("file stat mismatch");
}}
if ((fileStat.permissions & 0o777) !== 0o640) throw Error("file permissions mismatch");
if (typeof fileStat.uid !== "number" || typeof fileStat.gid !== "number") throw Error("uid/gid type");
if (typeof fileStat.atime !== "number" || typeof fileStat.mtime !== "number") throw Error("atime/mtime type");
if (!Object.isFrozen(fileStat) || Object.getPrototypeOf(fileStat) !== null) {{
    throw Error("fileStat must be frozen null-prototype");
}}

const entries = conn.sftp.readDirSync({remote_dir});
if (!Array.isArray(entries) || !Object.isFrozen(entries)) throw Error("entries must be frozen array");
if (entries.length !== 1 || entries[0].name !== "payload.bin") throw Error("readDir entry mismatch");
if (typeof entries[0].longName !== "string" || entries[0].longName.length === 0) throw Error("longName");
if (!Object.isFrozen(entries[0]) || Object.getPrototypeOf(entries[0]) !== null) {{
    throw Error("entry must be frozen null-prototype");
}}
if (!Object.isFrozen(entries[0].stat) || Object.getPrototypeOf(entries[0].stat) !== null) {{
    throw Error("entry.stat must be frozen null-prototype");
}}

conn.sftp.uploadSync({local_src}, {remote_file_2});
let dirLimitRejected = false;
try {{
    conn.sftp.readDirSync({remote_dir}, {{ maxEntries: 1 }});
}} catch (err) {{
    if (err.name !== "SshError" || err.code !== "VAEL_SSH_LIMIT") throw err;
    dirLimitRejected = true;
}}
if (!dirLimitRejected || conn.closed) throw Error("readDir maxEntries limit closed connection");
conn.sftp.removeSync({remote_file_2});

const dlRes = conn.sftp.downloadSync({remote_file}, {local_dst}, {{
    maxBytes: 1024 * 1024,
    overwrite: false,
}});
if (dlRes.bytesTransferred !== {payload_len}) throw Error("download byte count");
if (!Object.isFrozen(dlRes) || Object.getPrototypeOf(dlRes) !== null) {{
    throw Error("dlRes must be frozen null-prototype");
}}

let dlLimitRejected = false;
try {{
    conn.sftp.downloadSync({remote_file}, {local_too_big}, {{ maxBytes: 16, overwrite: true }});
}} catch (err) {{
    if (err.name !== "SshError" || err.code !== "VAEL_SSH_LIMIT") throw err;
    dlLimitRejected = true;
}}
if (!dlLimitRejected || conn.closed) throw Error("download maxBytes limit closed connection");

let missingFailed = false;
try {{
    conn.sftp.statSync({remote_missing});
}} catch (err) {{
    if (err.name !== "SshError" || err.code !== "VAEL_SSH_SFTP") throw err;
    if (String(err.message).includes("secret-missing-name")) throw Error("error echoed path");
    missingFailed = true;
}}
if (!missingFailed || conn.closed) throw Error("VAEL_SSH_SFTP recovery failed");

const followUp = conn.execSync("printf 'still-open'");
if (followUp.status !== 0 || text(followUp.stdout) !== "still-open") {{
    throw Error("follow-up exec after VAEL_SSH_SFTP failed");
}}

conn.sftp.removeSync({remote_file});
conn.sftp.rmdirSync({remote_dir});

let afterRmFailed = false;
try {{
    conn.sftp.statSync({remote_dir});
}} catch (err) {{
    if (err.name !== "SshError" || err.code !== "VAEL_SSH_SFTP") throw err;
    afterRmFailed = true;
}}
if (!afterRmFailed || conn.closed) throw Error("stat after rmdir recovery failed");

conn.closeSync();
if (!conn.closed) throw Error("conn.closed must be true");
let closedFailed = false;
try {{
    conn.sftp.statSync({remote_dir});
}} catch (err) {{
    if (err.name !== "SshError" || err.code !== "VAEL_SSH_CLOSED") throw err;
    closedFailed = true;
}}
if (!closedFailed) throw Error("sftp after close succeeded");

// Async parity on the same live sshd + ssh-agent instance:
{{
    const connectionOptions = {{
        host: "127.0.0.1",
        port: {port},
        username: {username},
        agentSocket: {agent_sock},
        hostKey: {host_key},
        connectTimeoutMs: 5000,
        execTimeoutMs: 30000,
        sftpTimeoutMs: 15000,
    }};
    await using asyncConn = await connect(connectionOptions);
    const aExec = await asyncConn.exec("printf 'lite-async-sshd'; printf 'failure' >&2; exit 42");
    if (aExec.status !== 42 || text(aExec.stdout) !== "lite-async-sshd" ||
        text(aExec.stderr) !== "failure" || aExec.stderrText() !== "failure") {{
        throw Error("async agent exec failed");
    }}
    await asyncConn.sftp.mkdir({remote_dir}, {{ mode: 0o750 }});
    const aDirStat = await asyncConn.sftp.stat({remote_dir});
    if (!aDirStat.isDir) throw Error("async sftp stat dir");
    const aUp = await asyncConn.sftp.upload({local_src}, {remote_file}, {{ overwrite: true, mode: 0o640 }});
    if (aUp.bytesTransferred !== {payload_len}) throw Error("async sftp upload");
    const aEntries = await asyncConn.sftp.readDir({remote_dir});
    if (aEntries.length !== 1 || aEntries[0].name !== "payload.bin") throw Error("async sftp readDir");
    const aDl = await asyncConn.sftp.download({remote_file}, {local_dst}, {{ overwrite: true }});
    if (aDl.bytesTransferred !== {payload_len}) throw Error("async sftp download");
    await asyncConn.sftp.remove({remote_file});
    await asyncConn.sftp.rmdir({remote_dir});
    const stderrAtLimit = "awk 'BEGIN {{ for (i=0; i<1024; i++) printf \"%8192s\", \"\" }}' >&2";
    const bounded = await asyncConn.exec("printf ok; " + stderrAtLimit);
    if (bounded.text() !== "ok" || bounded.stderr.length !== 8388608) throw Error("stderr budget");
    const overflowConn = await connect(connectionOptions);
    try {{
        await overflowConn.exec(stderrAtLimit + "; printf x >&2");
        throw Error("expected stderr limit");
    }} catch (err) {{
        if (err.code !== "VAEL_SSH_LIMIT" || !overflowConn.closed) throw err;
        await overflowConn.close();
    }}
    var disposedRef = asyncConn;
    if (asyncConn.closed) throw Error("connection must still be open before disposal");
}}
if (!disposedRef.closed) throw Error("await using did not close async SshConnection");
const explicitConn = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: {username},
    agentSocket: {agent_sock},
    hostKey: {host_key},
    connectTimeoutMs: 5000,
}});
await explicitConn.close();
if (!explicitConn.closed) throw Error("async conn.close() did not mark connection closed");
"#,
            port = port,
            username = js_string(&username),
            agent_sock = js_string(agent_sock.to_str().expect("utf8 agent_sock")),
            host_key = js_bytes(&host_key_raw),
            remote_dir = js_string(remote_dir.to_str().expect("utf8 remote_dir")),
            local_src = js_string(local_src.to_str().expect("utf8 local_src")),
            remote_file = js_string(remote_file.to_str().expect("utf8 remote_file")),
            remote_file_2 = js_string(remote_file_2.to_str().expect("utf8 remote_file_2")),
            local_dst = js_string(local_dst.to_str().expect("utf8 local_dst")),
            local_too_big = js_string(local_too_big.to_str().expect("utf8 local_too_big")),
            remote_missing = js_string(remote_missing.to_str().expect("utf8 remote_missing")),
            memory_checks = include_str!("../../../tests/js/fixtures/ssh-memory.js"),
            payload_len = payload.len(),
        ));

        assert_eq!(fs::read(&local_dst).expect("read downloaded"), payload);
        assert!(!local_too_big.exists());
    }

    #[test]
    fn using_dispose_and_omitted_async_surface() {
        let f1 = password_server(7, TEST_PASSWORD, Reply::Fixed(b"one\n", 0));
        let f2 = password_server(7, TEST_PASSWORD, Reply::Fixed(b"two\n", 0));
        let blob = js_bytes(&host_key_blob(7));
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";

let leaked1 = null;
{{
    using conn1 = connectSync({{
        host: "127.0.0.1",
        port: {port1},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }});
    leaked1 = conn1;

    // Async APIs must also be exposed with full V8 parity.
    if (typeof conn1.exec !== "function") throw Error("conn.exec missing");
    if (typeof conn1.close !== "function") throw Error("conn.close missing");
    if (typeof Symbol.asyncDispose === "symbol" && typeof conn1[Symbol.asyncDispose] !== "function") {{
        throw Error("conn1[Symbol.asyncDispose] missing");
    }}
    for (const asyncMethod of ["stat", "readDir", "mkdir", "remove", "rmdir", "upload", "download"]) {{
        if (typeof conn1.sftp[asyncMethod] !== "function") {{
            throw Error(`sftp.${{asyncMethod}} missing`);
        }}
    }}
    if (typeof conn1[Symbol.dispose] !== "function") {{
        throw Error("conn1[Symbol.dispose] missing");
    }}
    const res = conn1.execSync("using-ok");
    if (res.status !== 0) throw Error("execSync failed");
}}
if (!leaked1 || !leaked1.closed) throw Error("using did not close connection on normal exit");

let leaked2 = null;
try {{
    using conn2 = connectSync({{
        host: "127.0.0.1",
        port: {port2},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }});
    leaked2 = conn2;
    throw new Error("inner-boom");
}} catch (err) {{
    if (err.message !== "inner-boom") throw err;
}}
if (!leaked2 || !leaked2.closed) throw Error("using did not close connection on throw");
"#,
            port1 = f1.port,
            port2 = f2.port,
            password = js_string(TEST_PASSWORD),
            blob = blob,
        ));
        let fin1 = f1.finish();
        let fin2 = f2.finish();
        assert_eq!(fin1.commands, vec![b"using-ok".to_vec()]);
        assert!(fin2.commands.is_empty());
    }

    #[test]
    fn symbol_dispose_rejects_forged_this_proxy_and_overridden_close_sync() {
        let fixture = password_server(7, TEST_PASSWORD, Reply::Fixed(b"ok\n", 0));
        let blob = js_bytes(&host_key_blob(7));
        run_js(&format!(
            r#"
import {{ connect, connectSync }} from "vael:ssh";

const conn = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});

const proto = Object.getPrototypeOf(conn);
if (!Object.isFrozen(proto)) throw Error("SshConnection prototype must be frozen");
const desc = Object.getOwnPropertyDescriptor(proto, Symbol.dispose);
if (!desc || typeof desc.value !== "function") throw Error("missing [Symbol.dispose]");
if (desc.enumerable !== false || desc.writable !== false || desc.configurable !== false) {{
    throw Error("unexpected [Symbol.dispose] descriptor flags");
}}

let hijacked = false;
const inherited = Object.create(conn);
Object.defineProperty(inherited, "closeSync", {{ value() {{ hijacked = true; }} }});

const forged = [
    null,
    undefined,
    42,
    "str",
    {{}},
    {{ closeSync() {{ hijacked = true; }} }},
    new Proxy(conn, {{}}),
    inherited,
];

for (const receiver of forged) {{
    let caught = null;
    try {{
        proto[Symbol.dispose].call(receiver);
    }} catch (err) {{
        caught = err;
    }}
    if (!(caught instanceof TypeError)) {{
        throw Error(`expected TypeError for forged receiver, got ${{caught}}`);
    }}
}}

if (hijacked) throw Error("forged receiver invoked overridden closeSync");
if (conn.closed) throw Error("forged receiver closed genuine connection");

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
    fn async_connect_exec_busy_concurrency_and_runtime_drop() {
        let f1 = password_server(7, TEST_PASSWORD, Reply::Fixed(b"one\n", 0));
        let f2 = password_server(7, TEST_PASSWORD, Reply::Fixed(b"two\n", 0));
        let f_silent = password_server(7, TEST_PASSWORD, Reply::Silent);
        let blob = js_bytes(&host_key_blob(7));

        run_js(&format!(
            r#"
import {{ connect }} from "vael:ssh";

function text(bytes) {{
    let out = "";
    for (let i = 0; i < bytes.length; i += 1) out += String.fromCharCode(bytes[i]);
    return out;
}}

const [c1, c2] = await Promise.all([
    connect({{
        host: "127.0.0.1",
        port: {port1},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }}),
    connect({{
        host: "127.0.0.1",
        port: {port2},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 5000,
        execTimeoutMs: 5000,
    }}),
]);
const [r1, r2] = await Promise.all([c1.exec("first"), c2.exec("second")]);
if (text(r1.stdout) !== "one\n" || text(r2.stdout) !== "two\n") {{
    throw Error("concurrent Promise.all ssh exec mismatch");
}}
await Promise.all([c1.close(), c2.close()]);

// Overlapping in-flight exec triggers VAEL_SSH_BUSY without closing the connection,
// and close() aborts the stalled in-flight op cleanly.
const cBusy = await connect({{
    host: "127.0.0.1",
    port: {port_silent},
    username: "fixture",
    password: {password},
    hostKey: {blob},
    connectTimeoutMs: 5000,
    execTimeoutMs: 30000,
}});
const inFlight = cBusy.exec("hang");
let busyErr = null;
try {{
    await cBusy.exec("concurrent");
}} catch (err) {{
    busyErr = err;
}}
if (!busyErr || busyErr.name !== "SshError" || busyErr.code !== "VAEL_SSH_BUSY") {{
    throw Error(`expected VAEL_SSH_BUSY, got ${{busyErr && busyErr.code}}`);
}}
let sftpBusyErr = null;
try {{
    await cBusy.sftp.stat("/tmp");
}} catch (err) {{
    sftpBusyErr = err;
}}
if (!sftpBusyErr || sftpBusyErr.name !== "SshError" || sftpBusyErr.code !== "VAEL_SSH_BUSY") {{
    throw Error(`expected async sftp VAEL_SSH_BUSY, got ${{sftpBusyErr && sftpBusyErr.code}}`);
}}
let syncBusyErr = null;
try {{
    cBusy.execSync("concurrent-sync");
}} catch (err) {{
    syncBusyErr = err;
}}
if (!syncBusyErr || syncBusyErr.name !== "SshError" || syncBusyErr.code !== "VAEL_SSH_BUSY") {{
    throw Error(`expected sync VAEL_SSH_BUSY, got ${{syncBusyErr && syncBusyErr.code}}`);
}}
await cBusy.close();
let abortedErr = null;
try {{
    await inFlight;
}} catch (err) {{
    abortedErr = err;
}}
if (!abortedErr || abortedErr.name !== "SshError" || abortedErr.code !== "VAEL_SSH_CLOSED") {{
    throw Error(`expected VAEL_SSH_CLOSED on close(), got ${{abortedErr && abortedErr.code}}`);
}}
"#,
            port1 = f1.port,
            port2 = f2.port,
            port_silent = f_silent.port,
            password = js_string(TEST_PASSWORD),
            blob = blob,
        ));
        let _ = f1.finish();
        let _ = f2.finish();
        let _ = f_silent.finish();

        // Runtime::drop while an async connect is parked on a silent TCP socket must
        // cancel cleanly and promptly without waiting for connectTimeoutMs (60s).
        #[cfg(all(feature = "vael-test", feature = "timers"))]
        {
            let stalled_listener = TcpListener::bind("127.0.0.1:0").expect("bind stalled listener");
            let stalled_port = stalled_listener.local_addr().expect("addr").port();
            let (stop_tx, stop_rx) = mpsc::channel::<()>();
            let accept_thread = thread::spawn(move || {
                if let Ok((_stream, _)) = stalled_listener.accept() {
                    let _ = stop_rx.recv_timeout(Duration::from_secs(5));
                }
            });
            let started = Instant::now();
            {
                let mut runtime = Runtime::new().expect("runtime");
                runtime
                    .run_source(
                        "ssh-drop.js",
                        &format!(
                            r#"
import {{ connect }} from "vael:ssh";
import test from "vael:test";
test("stalled async ssh connect", () => {{
    connect({{
        host: "127.0.0.1",
        port: {port},
        username: "fixture",
        password: {password},
        hostKey: {blob},
        connectTimeoutMs: 60000,
    }}).catch(() => {{}});
}});
"#,
                            port = stalled_port,
                            password = js_string(TEST_PASSWORD),
                            blob = blob,
                        ),
                    )
                    .expect("run_source");
                let report = runtime.run_tests().expect("run_tests");
                assert_eq!(report.unsettled, 1, "{report:?}");
            }
            let _ = stop_tx.send(());
            let _ = accept_thread.join();
            assert!(started.elapsed() < Duration::from_secs(5));
        }
    }

    #[test]
    fn pq_composite_host_key_pinning_and_oversize_bound_work_in_quickjs() {
        use neotales_ssh::composite_hostkey::CompositeSigner;

        let mut mldsa_seed = [0x51u8; 32];
        let mut ed_seed = [0x52u8; 32];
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
            serve(&mut sessions, Reply::Fixed(b"qjs-pq\n", 0));
        });

        let blob_js = js_bytes(&pq_blob);
        run_js(&format!(
            r#"
import {{ connectSync }} from "vael:ssh";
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

using conn = connectSync({{
    host: "127.0.0.1",
    port: {port},
    username: "fixture",
    password: {password},
    hostKey: {blob_js},
    connectTimeoutMs: 5000,
    execTimeoutMs: 5000,
}});
const res = conn.execSync("uname");
const text = Array.from(res.stdout, (b) => String.fromCharCode(b)).join("");
if (res.status !== 0 || text !== "qjs-pq\n") {{
    throw Error("unexpected PQ SSH exec result");
}}
"#,
            port = port,
            password = js_string(TEST_PASSWORD),
            blob_js = blob_js,
        ));
        handle.join().expect("pq server thread");
    }
}
