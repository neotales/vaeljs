//! Integration tests for the `vael:fetch` built-in through the QuickJS [`Runtime`].
//!
//! Every network test uses a deterministic local loopback TCP server; no
//! external network access is performed.

use vaeljs_lite_core::Runtime;

fn run_js(source: &str) {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source("fetch-test.js", source)
        .expect("fetch test module");
}

#[cfg(not(feature = "vael-fetch"))]
#[test]
fn feature_off_rejects_vael_fetch_import_and_registry() {
    #[cfg(feature = "node-compat")]
    run_js(
        r#"
if (typeof globalThis.fetch !== "function") {
    throw new Error("globalThis.fetch must be installed when node-compat is enabled");
}
let fetchRejected = false;
try {
    await globalThis.fetch("http://127.0.0.1:1/");
} catch (err) {
    fetchRejected = err instanceof TypeError && err.message.includes("not available in this build");
}
if (!fetchRejected) {
    throw new Error("globalThis.fetch must reject with TypeError when vael-fetch is disabled");
}
"#,
    );
    run_js(
        r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:fetch") || list.includes("fetch")) {
    throw new Error(`vael:fetch leaked into module list: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:fetch") !== undefined) {
    throw new Error("Vael.getBuiltInModule('vael:fetch') must be undefined when disabled");
}
let imported = false;
try {
    await import("vael:fetch");
    imported = true;
} catch {
    // Expected when vael-fetch is disabled.
}
if (imported) {
    throw new Error("import('vael:fetch') succeeded while vael-fetch feature was disabled");
}
"#,
    );
}

#[test]
fn web_globals_never_leak_http_inspect_carrier() {
    // Lite has no `vael:http`: the private buffered-Response inspector
    // must never appear on `globalThis` or on any bootstrap carrier.
    run_js(
        r#"
if ("__vaelInspectWebResponseBody" in globalThis) {
    throw new Error("__vaelInspectWebResponseBody must never exist on globalThis in Lite");
}
if (globalThis.__vaelHttpBootstrap && "inspectWebResponseBody" in globalThis.__vaelHttpBootstrap) {
    throw new Error("inspectWebResponseBody must never be exposed on __vaelHttpBootstrap in Lite");
}
"#,
    );
}

#[cfg(feature = "vael-fetch")]
mod enabled {
    use std::collections::HashMap;
    use std::fs;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use sha2::{Digest, Sha256};
    use tempfile::tempdir;

    use super::run_js;

    #[derive(Clone, Debug)]
    struct CapturedRequest {
        method: String,
        target: String,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    struct ScriptedReply {
        status: u16,
        reason: &'static str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        delay: Duration,
    }

    impl ScriptedReply {
        fn ok(body: impl Into<Vec<u8>>) -> Self {
            Self {
                status: 200,
                reason: "OK",
                headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
                body: body.into(),
                delay: Duration::ZERO,
            }
        }

        fn json(body: impl Into<Vec<u8>>) -> Self {
            Self {
                status: 200,
                reason: "OK",
                headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
                body: body.into(),
                delay: Duration::ZERO,
            }
        }

        fn redirect(status: u16, location: impl Into<String>) -> Self {
            Self {
                status,
                reason: "Redirect",
                headers: vec![("Location".to_owned(), location.into())],
                body: Vec::new(),
                delay: Duration::ZERO,
            }
        }
    }

    struct TestServer {
        addr: SocketAddr,
        captured: Arc<Mutex<Vec<CapturedRequest>>>,
        shutdown: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn spawn<F>(max_requests: usize, handler: F) -> Self
        where
            F: Fn(usize, &CapturedRequest) -> ScriptedReply + Send + Sync + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            let addr = listener.local_addr().expect("local addr");
            let captured = Arc::new(Mutex::new(Vec::new()));
            let captured_bg = Arc::clone(&captured);
            let shutdown = Arc::new(AtomicBool::new(false));
            let shutdown_bg = Arc::clone(&shutdown);

            let handle = thread::spawn(move || {
                for idx in 0..max_requests {
                    if shutdown_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let (mut stream, _) = match listener.accept() {
                        Ok(pair) => pair,
                        Err(_) => break,
                    };
                    if shutdown_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let req = read_http_request(&mut stream);
                    let reply = handler(idx, &req);
                    captured_bg.lock().unwrap().push(req);
                    if !reply.delay.is_zero() {
                        thread::sleep(reply.delay);
                    }
                    let _ = write_http_reply(&mut stream, &reply);
                    let _ = stream.shutdown(Shutdown::Both);
                }
            });

            Self {
                addr,
                captured,
                shutdown,
                handle: Some(handle),
            }
        }

        fn url(&self, path: &str) -> String {
            format!("http://{}{}", self.addr, path)
        }

        fn requests(&self) -> Vec<CapturedRequest> {
            self.captured.lock().unwrap().clone()
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                self.shutdown.store(true, Ordering::Release);
                let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(500));
                let _ = handle.join();
            }
        }
    }

    fn read_http_request(stream: &mut TcpStream) -> CapturedRequest {
        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
        let mut request_line = String::new();
        let _ = reader.read_line(&mut request_line);
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_owned();
        let target = parts.next().unwrap_or("").to_owned();

        let mut headers = HashMap::new();
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            let read = reader.read_line(&mut line).unwrap_or(0);
            if read == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((name, value)) = line.trim_end_matches(['\r', '\n']).split_once(':') {
                let lower = name.trim().to_ascii_lowercase();
                let val = value.trim().to_owned();
                if lower == "content-length" {
                    content_length = val.parse().unwrap_or(0);
                }
                headers.insert(lower, val);
            }
        }

        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            let _ = reader.read_exact(&mut body);
        }

        CapturedRequest {
            method,
            target,
            headers,
            body,
        }
    }

    fn write_http_reply(stream: &mut TcpStream, reply: &ScriptedReply) -> std::io::Result<()> {
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nConnection: close\r\nContent-Length: {}\r\n",
            reply.status,
            reply.reason,
            reply.body.len()
        );
        for (name, value) in &reply.headers {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(&reply.body)?;
        stream.flush()
    }

    fn js_str(value: &str) -> String {
        serde_json::to_string(value).expect("json string")
    }

    #[test]
    fn queued_fetches_time_out_without_deadlocking_the_worker_pool() {
        // Regression: admission waiters used to park worker-pool
        // threads on a condvar waiting for a permit, with the
        // request timeout only starting once a worker finally ran
        // the fetch. With concurrency above both the 32-permit
        // admission cap and the worker count, that can deadlock the
        // pool and never times out. Waiters must now queue
        // non-blocking on the JS thread with an invocation-time
        // deadline: every slow fetch below times out cleanly and a
        // later fast fetch still succeeds (pool alive).
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let server_handle = thread::spawn(move || {
            while !shutdown_bg.load(Ordering::Acquire) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(_) => break,
                };
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let req = read_http_request(&mut stream);
                    let (body, delay): (&[u8], Duration) = if req.target.starts_with("/slow") {
                        (b"slow-ok", Duration::from_millis(700))
                    } else {
                        (b"fast-ok", Duration::ZERO)
                    };
                    if !delay.is_zero() {
                        thread::sleep(delay);
                    }
                    let reply = ScriptedReply {
                        status: 200,
                        reason: "OK",
                        headers: Vec::new(),
                        body: body.to_vec(),
                        delay: Duration::ZERO,
                    };
                    let _ = write_http_reply(&mut stream, &reply);
                    let _ = stream.shutdown(Shutdown::Both);
                });
            }
        });
        let slow_url = js_str(&format!("http://{addr}/slow"));
        let fast_url = js_str(&format!("http://{addr}/fast"));
        let result = std::panic::catch_unwind(move || {
            run_js(&format!(
                r#"
import {{ fetch }} from "vael:fetch";
const results = await Promise.allSettled(
    Array.from({{ length: 48 }}, () => fetch({slow_url}, {{ allowPrivateIps: true, timeoutMs: 250 }})),
);
const bad = [];
for (let i = 0; i < results.length; i += 1) {{
    const r = results[i];
    if (r.status !== "rejected" || !r.reason || r.reason.code !== "VAEL_FETCH_TIMEOUT") {{
        bad.push(`${{i}}:${{r.status}}:${{r.reason && r.reason.code}}`);
    }}
}}
if (bad.length > 0) {{
    throw new Error(`queued slow fetches must all time out cleanly, got: ${{bad.slice(0, 8).join(", ")}}`);
}}
const after = await fetch({fast_url}, {{ allowPrivateIps: true, timeoutMs: 2000 }});
if (after.status !== 200 || (await after.text()) !== "fast-ok") {{
    throw new Error("worker pool deadlocked: fetch after queued timeouts failed");
}}
"#
            ));
        });
        shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(500));
        let _ = server_handle.join();
        if let Err(err) = result {
            std::panic::resume_unwind(err);
        }
    }

    #[test]
    fn lite_shadowed_signal_props_cannot_suppress_cancellation() {
        // Regression: Lite fetch must read `{ aborted, reason }`
        // and subscribe through the private bootstrap hooks
        // (`signalState`/`signalSubscribe` wired onto the fetch
        // host bag), so instance-shadowed `aborted`/`reason`/
        // `addEventListener` on a genuine `AbortSignal` can never
        // suppress fetch/download cancellation.
        let server = TestServer::spawn(2, |_, _| {
            let mut reply = ScriptedReply::ok("slow-ok");
            reply.delay = Duration::from_millis(600);
            reply
        });
        let url_json = js_str(&server.url("/slow"));
        let dir = tempdir().expect("temp dir");
        let dest = dir.path().join("shadow-dl.bin");
        let dest_json = js_str(dest.to_str().expect("utf8 path"));
        run_js(&format!(
            r#"
import {{ fetch, download }} from "vael:fetch";
const url = {url_json};
function shadow(signal, fakeReason) {{
    Object.defineProperty(signal, "aborted", {{ value: false, configurable: true }});
    Object.defineProperty(signal, "reason", {{ value: fakeReason, configurable: true }});
    Object.defineProperty(signal, "addEventListener", {{
        value: () => {{ throw new Error("shadowed addEventListener must not be used"); }},
        configurable: true,
    }});
    if (signal.aborted !== false || signal.reason !== fakeReason) {{
        throw new Error("shadow did not apply; test would be vacuous");
    }}
}}
// Pre-aborted + shadowed: pristine state must win.
const ac1 = new AbortController();
const real1 = new Error("real-pre-abort");
ac1.abort(real1);
shadow(ac1.signal, new Error("fake-pre-reason"));
let caught1 = null;
try {{ await fetch(url, {{ allowPrivateIps: true, signal: ac1.signal }}); }} catch (err) {{ caught1 = err; }}
if (caught1 !== real1) throw new Error("pre-aborted shadowed fetch must reject with real reason, got: " + caught1);

// Mid-flight fetch + shadowed before abort: pristine subscribe
// must deliver the abort despite the shadowed addEventListener.
const ac2 = new AbortController();
const real2 = new Error("real-mid-abort");
shadow(ac2.signal, new Error("fake-mid-reason"));
const t0 = Date.now();
setTimeout(() => ac2.abort(real2), 50);
let caught2 = null;
try {{ await fetch(url, {{ allowPrivateIps: true, signal: ac2.signal, timeoutMs: 5000 }}); }} catch (err) {{ caught2 = err; }}
if (caught2 !== real2) throw new Error("mid-flight shadowed fetch must reject with real reason, got: " + caught2);
if (Date.now() - t0 >= 600) throw new Error("mid-flight shadowed abort waited for slow server");

// Mid-flight download + shadowed signal.
const ac3 = new AbortController();
const real3 = new Error("real-download-abort");
shadow(ac3.signal, new Error("fake-download-reason"));
setTimeout(() => ac3.abort(real3), 50);
let caught3 = null;
try {{
    await download(url, {dest_json}, {{ allowPrivateIps: true, signal: ac3.signal, timeoutMs: 5000 }});
}} catch (err) {{ caught3 = err; }}
if (caught3 !== real3) throw new Error("shadowed download must reject with real reason, got: " + caught3);
"#,
        ));
    }

    #[test]
    fn lite_abort_reason_never_consults_shadowed_reason_getter() {
        // Regression: once the pristine `signalState` brand probe
        // succeeds (non-null state), `abortReasonFrom` must return
        // `state.reason` directly — even when it is `undefined` on
        // an aborted `AbortSignal.any()` dependent signal (see the
        // mid-flight case below) — and must never fall back to the
        // shadowable public `signal.reason` getter.
        let server = TestServer::spawn(3, |_, _| {
            let mut reply = ScriptedReply::ok("slow-ok");
            reply.delay = Duration::from_millis(600);
            reply
        });
        let url_json = js_str(&server.url("/slow"));
        run_js(&format!(
            r#"
import {{ fetch }} from "vael:fetch";
const url = {url_json};
const fake = new Error("fake-shadowed-reason");
let getterCalled = false;
function shadowReasonGetter(signal) {{
    Object.defineProperty(signal, "reason", {{
        configurable: true,
        get() {{ getterCalled = true; return fake; }},
    }});
    const desc = Object.getOwnPropertyDescriptor(signal, "reason");
    if (!desc || typeof desc.get !== "function") {{
        throw new Error("shadow reason getter did not apply; test would be vacuous");
    }}
}}
async function expectRejects(promise, label) {{
    try {{ await promise; }} catch (err) {{ return err; }}
    throw new Error(label + " fetch must reject");
}}

// Genuine pre-aborted AbortSignal + shadowed reason getter: the
// pristine reason must win and the getter must never run.
const ac1 = new AbortController();
const real1 = new Error("real-pre-abort");
ac1.abort(real1);
shadowReasonGetter(ac1.signal);
getterCalled = false;
const caught1 = await expectRejects(fetch(url, {{ allowPrivateIps: true, signal: ac1.signal }}), "pre-aborted");
if (caught1 !== real1) throw new Error("pre-aborted fetch must reject with real reason, got: " + caught1);
if (getterCalled) throw new Error("shadowed reason getter must never be consulted (pre-aborted)");

// Genuine mid-flight AbortSignal.any() whose pristine reason is
// undefined at cancellation: shadow the SOURCE signal's public
// `reason` getter to return undefined, so when the source aborts
// the `any` follow closure (`markAborted(combined, source.reason)`)
// propagates undefined into the dependent signal's pristine state
// (aborted=true, reason=undefined). Then shadow the dependent
// signal's `reason` with a spoofed getter. If abortReasonFrom fell
// back to the public getter when state.reason is undefined, it
// would consult the spoofed getter and reject with "spoofed".
const ac2 = new AbortController();
const anySignal = AbortSignal.any([ac2.signal]);
if (anySignal.aborted !== false) throw new Error("precondition: fresh AbortSignal.any must not be aborted; test would be vacuous");
const pristineReasonGet = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "reason")?.get;
if (typeof pristineReasonGet !== "function") throw new Error("precondition: pristine AbortSignal reason getter unavailable; test would be vacuous");
Object.defineProperty(ac2.signal, "reason", {{
    configurable: true,
    get() {{ return undefined; }},
}});
const sourceDesc = Object.getOwnPropertyDescriptor(ac2.signal, "reason");
if (!sourceDesc || typeof sourceDesc.get !== "function") throw new Error("source shadow reason getter did not apply; test would be vacuous");
let getterHit = false;
Object.defineProperty(anySignal, "reason", {{
    configurable: true,
    get() {{ getterHit = true; return "spoofed"; }},
}});
const dependentDesc = Object.getOwnPropertyDescriptor(anySignal, "reason");
if (!dependentDesc || typeof dependentDesc.get !== "function") throw new Error("shadowed dependent reason getter did not apply; test would be vacuous");
getterHit = false;
const real2 = new Error("real-any-abort");
setTimeout(() => ac2.abort(real2), 50);
const caught2 = await expectRejects(fetch(url, {{ allowPrivateIps: true, signal: anySignal, timeoutMs: 5000 }}), "AbortSignal.any");
if (getterHit) throw new Error("shadowed reason getter must never be consulted (AbortSignal.any undefined reason)");
const caught2Text = String(caught2 && caught2.message !== undefined ? caught2.message : caught2);
if (caught2 === "spoofed" || caught2Text.includes("spoofed")) throw new Error("AbortSignal.any fetch must not reject with spoofed reason, got: " + caught2Text);
if (anySignal.aborted !== true) throw new Error("precondition: AbortSignal.any must be aborted after source abort; test would be vacuous");
if (pristineReasonGet.call(anySignal) !== undefined) throw new Error("precondition: aborted AbortSignal.any pristine reason must be undefined; test would be vacuous");

"#,
        ));
    }

    #[test]
    fn lite_queued_timeout_message_and_url_survive_long_urls() {
        // Regression (#5): the queued-timeout resolution reserves
        // budget for BOTH the timeout URL copy and the formatted
        // error message (which embeds the URL again) before
        // allocating either, then trims to the retained message
        // capacity — the settled error must still carry the full
        // URL and the exact `request timed out for {url}` message.
        let server = TestServer::spawn(40, |_, _| {
            let mut reply = ScriptedReply::ok("slow-ok");
            reply.delay = Duration::from_millis(700);
            reply
        });
        let padding = "a".repeat(2048);
        // Padding in the PATH: redacted URLs strip query/fragment,
        // but keep the path verbatim.
        let url_json = js_str(&server.url(&format!("/slow/{padding}")));
        run_js(&format!(
            r#"
import {{ fetch }} from "vael:fetch";
const url = {url_json};
const results = await Promise.allSettled(
    Array.from({{ length: 40 }}, () => fetch(url, {{ allowPrivateIps: true, timeoutMs: 250 }})),
);
for (let i = 0; i < results.length; i += 1) {{
    const r = results[i];
    if (r.status !== "rejected" || !r.reason || r.reason.code !== "VAEL_FETCH_TIMEOUT") {{
        throw new Error(`queued fetch ${{i}} must time out, got: ${{r.status}}:${{r.reason && r.reason.code}}`);
    }}
    if (r.reason.url !== url) {{
        throw new Error(`queued timeout url mismatch at ${{i}}: len ${{String(r.reason.url).length}} vs ${{url.length}}`);
    }}
    if (r.reason.message !== "request timed out for " + url) {{
        throw new Error(`queued timeout message mismatch at ${{i}}: ${{String(r.reason.message).slice(0, 60)}}...`);
    }}
}}
"#,
        ));
    }

    #[test]
    fn exports_identity_and_primordial_isolation() {
        run_js(
            r#"
if (typeof globalThis.fetch !== "function") {
    throw new Error("globalThis.fetch must be installed");
}
const ns = await import("vael:fetch");
if (globalThis.fetch === ns.fetch) {
    throw new Error("globalThis.fetch must remain distinct from vael:fetch");
}
const reg = Vael.getBuiltInModule("vael:fetch");
if (Object.keys(ns).sort().join(",") !== "FetchError,download,downloadSync,fetch,fetchSync") {
    throw new Error(`unexpected exports: ${Object.keys(ns).sort().join(",")}`);
}
if ("default" in ns) {
    throw new Error("vael:fetch must not have a default export");
}
if (!Object.isFrozen(reg)) {
    throw new Error("registry object must be frozen");
}
if (
    ns.FetchError !== reg.FetchError ||
    ns.fetch !== reg.fetch ||
    ns.fetchSync !== reg.fetchSync ||
    ns.download !== reg.download ||
    ns.downloadSync !== reg.downloadSync
) {
    throw new Error("namespace/registry export identity mismatch");
}

// Mutate global primordials after import and ensure module operations still work safely.
globalThis.Error = function FakeError() { return {}; };
globalThis.JSON = { parse: () => ({ hijacked: true }), stringify: () => "hijacked" };
globalThis.Uint8Array = function FakeUint8Array() {};
Object.defineProperty(Object.prototype, "status", {
    set() { throw new Error("Object.prototype setter invoked"); },
    configurable: true,
});
Object.defineProperty(Object.prototype, "code", {
    set() { throw new Error("Object.prototype.code setter invoked"); },
    configurable: true,
});

const err = new ns.FetchError("VAEL_FETCH_HTTP_STATUS", "boom", 503);
if (!(err instanceof ns.FetchError) || err.name !== "FetchError" || err.code !== "VAEL_FETCH_HTTP_STATUS" || err.status !== 503) {
    throw new Error("FetchError construction failed under mutated primordials");
}
let threw = false;
try {
    ns.fetchSync("http://127.0.0.1:1/test");
} catch (caught) {
    threw = true;
    if (!(caught instanceof ns.FetchError) || caught.code !== "VAEL_FETCH_SSRF_BLOCKED") {
        throw new Error(`unexpected error: ${caught && caught.code} ${caught && caught.message}`);
    }
}
if (!threw) throw new Error("expected SSRF error");
delete Object.prototype.status;
delete Object.prototype.code;
"#,
        );
    }

    #[test]
    fn fetch_sync_get_post_json_query_headers_and_response_methods() {
        let server = TestServer::spawn(3, |idx, _req| match idx {
            0 => ScriptedReply {
                status: 200,
                reason: "OK",
                headers: vec![
                    ("Content-Type".to_owned(), "application/json".to_owned()),
                    ("X-Multi".to_owned(), "one".to_owned()),
                    ("X-Multi".to_owned(), "two".to_owned()),
                ],
                body: br#"{"hello":"world","n":42}"#.to_vec(),
                delay: Duration::ZERO,
            },
            1 => ScriptedReply::json(br#"{"received":true}"#),
            _ => ScriptedReply::ok(b"raw-bytes"),
        });

        let url0 = js_str(&server.url("/items"));
        let url1 = js_str(&server.url("/submit"));
        let url2 = js_str(&server.url("/bin"));

        run_js(&format!(
            r#"
import {{ fetchSync }} from "vael:fetch";

// 1. GET with query, headers, bearerToken, custom userAgent
const r0 = fetchSync({url0}, {{
    query: {{ a: "1", b: "hello world" }},
    headers: {{ "X-Custom": "val" }},
    bearerToken: "secret-tok",
    userAgent: "vael-test-ua/1.0",
    allowPrivateIps: true,
}});
if (r0.status !== 200 || r0.statusText !== "OK" || r0.ok !== true || r0.redirected !== false) {{
    throw new Error(`unexpected response metadata: ${{JSON.stringify(r0)}}`);
}}
if (r0.header("content-type") !== "application/json" || r0.header("X-MULTI") !== "one, two") {{
    throw new Error(`header lookup failed: ${{r0.header("X-MULTI")}}`);
}}
if (JSON.stringify(r0.headerValues("x-multi")) !== JSON.stringify(["one", "two"])) {{
    throw new Error(`headerValues lookup failed: ${{JSON.stringify(r0.headerValues("x-multi"))}}`);
}}
if (r0.header("x-missing") !== undefined) {{
    throw new Error("missing header should return undefined");
}}
if (r0.headers["x-multi"] !== "one, two") {{
    throw new Error("collapsed headers object mismatch");
}}
const parsed = r0.json();
if (parsed.hello !== "world" || parsed.n !== 42) {{
    throw new Error("json() mismatch");
}}
if (r0.text() !== '{{"hello":"world","n":42}}') {{
    throw new Error("text() mismatch");
}}
const b = r0.bytes();
if (!(b instanceof Uint8Array) || b.length === 0) {{
    throw new Error("bytes() must return Uint8Array");
}}
// Defensive copy check on body/bytes
const view = r0.body;
view[0] = 0;
if (r0.bytes()[0] === 0) {{
    throw new Error("mutating response.body mutated internal bytes");
}}

// 2. POST with json option
const r1 = fetchSync({url1}, {{
    method: "post",
    json: {{ kind: "widget", count: 3 }},
    allowPrivateIps: true,
}});
if (!r1.ok || r1.json().received !== true) {{
    throw new Error("POST json failed");
}}

// 3. PUT with Uint8Array body & userAgent: null
const r2 = fetchSync({url2}, {{
    method: "PUT",
    body: new Uint8Array([1, 2, 3, 4]),
    userAgent: null,
    allowPrivateIps: true,
}});
if (!r2.ok || r2.text() !== "raw-bytes") {{
    throw new Error("PUT bytes failed");
}}
"#
        ));

        let reqs = server.requests();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].method, "GET");
        assert_eq!(reqs[0].target, "/items?a=1&b=hello+world");
        assert_eq!(
            reqs[0].headers.get("authorization").map(String::as_str),
            Some("Bearer secret-tok")
        );
        assert_eq!(
            reqs[0].headers.get("user-agent").map(String::as_str),
            Some("vael-test-ua/1.0")
        );
        assert_eq!(
            reqs[0].headers.get("x-custom").map(String::as_str),
            Some("val")
        );

        assert_eq!(reqs[1].method, "POST");
        assert_eq!(
            reqs[1].headers.get("content-type").map(String::as_str),
            Some("application/json; charset=utf-8")
        );
        let posted: serde_json::Value = serde_json::from_slice(&reqs[1].body).unwrap();
        assert_eq!(posted, serde_json::json!({ "kind": "widget", "count": 3 }));

        assert_eq!(reqs[2].method, "PUT");
        assert_eq!(reqs[2].body, vec![1, 2, 3, 4]);
        assert!(
            reqs[2]
                .headers
                .get("user-agent")
                .is_none_or(String::is_empty),
            "expected userAgent: null to suppress default User-Agent, got {:?}",
            reqs[2].headers.get("user-agent")
        );
    }

    #[test]
    fn fetch_sync_redirects_ssrf_validation_and_error_codes() {
        let server = TestServer::spawn(7, |_idx, req| {
            if req.target == "/start" {
                ScriptedReply::redirect(302, "/final")
            } else if req.target == "/final" {
                ScriptedReply::ok(b"arrived")
            } else if req.target == "/bad-utf8" {
                ScriptedReply::ok(vec![0xff, 0xfe, 0x80])
            } else if req.target == "/bad-json" {
                ScriptedReply::ok(b"{not-json")
            } else if req.target == "/slow" {
                ScriptedReply {
                    status: 200,
                    reason: "OK",
                    headers: Vec::new(),
                    body: b"late".to_vec(),
                    delay: Duration::from_millis(600),
                }
            } else {
                ScriptedReply::ok(b"0123456789abcdef")
            }
        });

        let start_url = js_str(&server.url("/start"));
        let bad_utf8_url = js_str(&server.url("/bad-utf8"));
        let bad_json_url = js_str(&server.url("/bad-json"));
        let slow_url = js_str(&server.url("/slow"));
        let big_url = js_str(&server.url("/big"));

        run_js(&format!(
            r#"
import {{ FetchError, fetchSync }} from "vael:fetch";

function expectCode(fn, expectedCode) {{
    let caught = null;
    try {{
        fn();
    }} catch (err) {{
        caught = err;
    }}
    if (!caught) throw new Error(`expected FetchError(${{expectedCode}}), got success`);
    if (!(caught instanceof FetchError) || !(caught instanceof Error)) {{
        throw new Error(`expected FetchError instance, got ${{caught}}`);
    }}
    if (caught.code !== expectedCode) {{
        throw new Error(`expected code ${{expectedCode}}, got ${{caught.code}}: ${{caught.message}}`);
    }}
    return caught;
}}

// Redirect followed
const redirected = fetchSync({start_url}, {{ allowPrivateIps: true }});
if (!redirected.redirected || !redirected.url.endsWith("/final") || redirected.text() !== "arrived") {{
    throw new Error("redirect test failed");
}}

// maxRedirects: 0 -> VAEL_FETCH_TOO_MANY_REDIRECTS
expectCode(
    () => fetchSync({start_url}, {{ maxRedirects: 0, allowPrivateIps: true }}),
    "VAEL_FETCH_TOO_MANY_REDIRECTS",
);

// SSRF blocked by default
expectCode(() => fetchSync({start_url}), "VAEL_FETCH_SSRF_BLOCKED");

// Invalid URL & userinfo
expectCode(() => fetchSync("ftp://example.com/file"), "VAEL_FETCH_INVALID_URL");
expectCode(() => fetchSync("https://user:pass@example.com/"), "VAEL_FETCH_INVALID_URL");

// Mutually exclusive body and json -> VAEL_FETCH_INVALID_OPTION
expectCode(
    () => fetchSync({big_url}, {{ method: "POST", body: "a", json: {{ a: 1 }}, allowPrivateIps: true }}),
    "VAEL_FETCH_INVALID_OPTION",
);

// Proxy / getter trap on options must fail without invoking trap
let trapCalled = false;
const proxyOpts = new Proxy({{}}, {{
    get() {{ trapCalled = true; return "GET"; }},
    ownKeys() {{ trapCalled = true; return ["method"]; }},
}});
let proxyThrew = false;
try {{
    fetchSync({big_url}, proxyOpts);
}} catch {{
    proxyThrew = true;
}}
if (!proxyThrew || trapCalled) {{
    throw new Error("proxy options must be rejected without running traps");
}}

const getterOpts = {{}};
Object.defineProperty(getterOpts, "method", {{
    enumerable: true,
    get() {{ trapCalled = true; return "GET"; }},
}});
let getterThrew = false;
try {{
    fetchSync({big_url}, getterOpts);
}} catch {{
    getterThrew = true;
}}
if (!getterThrew || trapCalled) {{
    throw new Error("accessor options must be rejected without running getter");
}}

// Invalid UTF-8 & invalid JSON
const rUtf8 = fetchSync({bad_utf8_url}, {{ allowPrivateIps: true }});
expectCode(() => rUtf8.text(), "VAEL_FETCH_INVALID_UTF8");
expectCode(() => rUtf8.json(), "VAEL_FETCH_INVALID_UTF8");

const rJson = fetchSync({bad_json_url}, {{ allowPrivateIps: true }});
expectCode(() => rJson.json(), "VAEL_FETCH_INVALID_JSON");

// maxResponseBytes exceeded
expectCode(
    () => fetchSync({big_url}, {{ maxResponseBytes: 4, allowPrivateIps: true }}),
    "VAEL_FETCH_BODY_TOO_LARGE",
);

// Timeout
expectCode(
    () => fetchSync({slow_url}, {{ timeoutMs: 120, allowPrivateIps: true }}),
    "VAEL_FETCH_TIMEOUT",
);
"#
        ));
    }

    #[test]
    fn download_sync_streams_verifies_checksum_progress_and_overwrite() {
        let payload = b"vael-lite-download-payload-0123456789";
        let expected_sha: String = Sha256::digest(payload)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        let server = TestServer::spawn(5, |_idx, req| {
            if req.target == "/missing" {
                ScriptedReply {
                    status: 404,
                    reason: "Not Found",
                    headers: Vec::new(),
                    body: b"nope".to_vec(),
                    delay: Duration::ZERO,
                }
            } else {
                ScriptedReply {
                    status: 200,
                    reason: "OK",
                    headers: vec![
                        (
                            "Content-Type".to_owned(),
                            "application/octet-stream".to_owned(),
                        ),
                        ("ETag".to_owned(), "\"v1\"".to_owned()),
                    ],
                    body: payload.to_vec(),
                    delay: Duration::ZERO,
                }
            }
        });

        let dir = tempdir().expect("tempdir");
        let file_ok = dir.path().join("artifact.bin");
        let file_bad_sha = dir.path().join("bad-sha.bin");
        let file_404 = dir.path().join("missing.bin");
        let file_cb_err = dir.path().join("cb-err.bin");

        let ok_url = js_str(&server.url("/artifact.bin"));
        let missing_url = js_str(&server.url("/missing"));
        let path_ok = js_str(file_ok.to_str().unwrap());
        let path_bad_sha = js_str(file_bad_sha.to_str().unwrap());
        let path_404 = js_str(file_404.to_str().unwrap());
        let path_cb_err = js_str(file_cb_err.to_str().unwrap());
        let sha_js = js_str(&expected_sha);
        let wrong_sha_js = js_str(&"0".repeat(64));

        run_js(&format!(
            r#"
import {{ FetchError, downloadSync }} from "vael:fetch";

const events = [];
const res = downloadSync({ok_url}, {path_ok}, {{
    allowPrivateIps: true,
    expectedSha256: {sha_js},
    onProgress: (p) => events.push(p),
}});
if (
    res.path !== {path_ok} ||
    res.status !== 200 ||
    res.bytesWritten !== {len} ||
    res.sha256 !== {sha_js} ||
    res.contentType !== "application/octet-stream" ||
    res.etag !== '"v1"'
) {{
    throw new Error(`unexpected DownloadResult: ${{JSON.stringify(res)}}`);
}}
if (events.length === 0 || events[events.length - 1].bytesWritten !== {len}) {{
    throw new Error(`progress events invalid: ${{JSON.stringify(events)}}`);
}}
if (events[events.length - 1].totalBytes !== {len}) {{
    throw new Error(`totalBytes mismatch: ${{JSON.stringify(events)}}`);
}}

// Existing file without overwrite -> VAEL_FETCH_ALREADY_EXISTS
let errExists = null;
try {{
    downloadSync({ok_url}, {path_ok}, {{ allowPrivateIps: true }});
}} catch (e) {{
    errExists = e;
}}
if (!(errExists instanceof FetchError) || errExists.code !== "VAEL_FETCH_ALREADY_EXISTS") {{
    throw new Error(`expected VAEL_FETCH_ALREADY_EXISTS, got ${{errExists && errExists.code}}`);
}}

// overwrite: true succeeds
const overwritten = downloadSync({ok_url}, {path_ok}, {{
    allowPrivateIps: true,
    overwrite: true,
}});
if (overwritten.bytesWritten !== {len}) throw new Error("overwrite failed");

// Checksum mismatch -> VAEL_FETCH_CHECKSUM_MISMATCH
let errSha = null;
try {{
    downloadSync({ok_url}, {path_bad_sha}, {{
        allowPrivateIps: true,
        expectedSha256: {wrong_sha_js},
    }});
}} catch (e) {{
    errSha = e;
}}
if (!(errSha instanceof FetchError) || errSha.code !== "VAEL_FETCH_CHECKSUM_MISMATCH") {{
    throw new Error(`expected VAEL_FETCH_CHECKSUM_MISMATCH, got ${{errSha && errSha.code}}`);
}}

// Non-2xx status -> VAEL_FETCH_HTTP_STATUS with status
let err404 = null;
try {{
    downloadSync({missing_url}, {path_404}, {{ allowPrivateIps: true }});
}} catch (e) {{
    err404 = e;
}}
if (!(err404 instanceof FetchError) || err404.code !== "VAEL_FETCH_HTTP_STATUS" || err404.status !== 404 || err404.url !== {missing_url}) {{
    throw new Error(`expected 404 FetchError with url, got ${{err404 && err404.code}} ${{err404 && err404.status}} ${{err404 && err404.url}}`);
}}

// Exception thrown inside onProgress propagates cleanly
let cbCaught = null;
try {{
    downloadSync({ok_url}, {path_cb_err}, {{
        allowPrivateIps: true,
        onProgress: () => {{ throw new TypeError("progress aborted"); }},
    }});
}} catch (e) {{
    cbCaught = e;
}}
if (!cbCaught || cbCaught.message !== "progress aborted") {{
    throw new Error(`expected progress callback error, got ${{cbCaught}}`);
}}

// Unknown or wrongly-typed options throw TypeError
let optTypeErr = null;
try {{
    downloadSync({ok_url}, {path_cb_err}, {{ allowPrivateIps: "yes" }});
}} catch (e) {{
    optTypeErr = e;
}}
if (!(optTypeErr instanceof TypeError)) {{
    throw new Error(`expected TypeError for invalid option type, got ${{optTypeErr}}`);
}}
"#,
            len = payload.len()
        ));

        assert_eq!(fs::read(&file_ok).unwrap(), payload);
        assert!(!file_bad_sha.exists());
        assert!(!file_404.exists());
        assert!(!file_cb_err.exists());
    }

    #[test]
    fn lite_whatwg_fetch_loopback_http_redirects_bodies_headers_abort_and_ssrf() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let server_handle = thread::spawn(move || {
            while !shutdown_bg.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let req = read_http_request(&mut stream);
                    let reply = match req.target.as_str() {
                        "/get" => {
                            let mut r =
                                ScriptedReply::json(br#"{"ok":true,"msg":"hello"}"#.to_vec());
                            r.headers.push(("X-Multi".to_owned(), "alpha".to_owned()));
                            r.headers.push(("X-Multi".to_owned(), "beta".to_owned()));
                            r.headers
                                .push(("Set-Cookie".to_owned(), "sid=111; Path=/".to_owned()));
                            r.headers
                                .push(("Set-Cookie".to_owned(), "pref=dark; HttpOnly".to_owned()));
                            r
                        }
                        "/echo" => {
                            let ct = req
                                .headers
                                .get("content-type")
                                .cloned()
                                .unwrap_or_else(|| "application/octet-stream".to_owned());
                            ScriptedReply {
                                status: 200,
                                reason: "OK",
                                headers: vec![("Content-Type".to_owned(), ct)],
                                body: req.body,
                                delay: Duration::ZERO,
                            }
                        }
                        "/redir" => ScriptedReply::redirect(302, "/final"),
                        "/final" => ScriptedReply::ok(b"arrived".to_vec()),
                        "/slow" => ScriptedReply {
                            status: 200,
                            reason: "OK",
                            headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
                            body: b"too-late".to_vec(),
                            delay: Duration::from_millis(300),
                        },
                        _ => ScriptedReply {
                            status: 404,
                            reason: "Not Found",
                            headers: vec![],
                            body: b"missing".to_vec(),
                            delay: Duration::ZERO,
                        },
                    };
                    if !reply.delay.is_zero() {
                        thread::sleep(reply.delay);
                    }
                    let _ = write_http_reply(&mut stream, &reply);
                    let _ = stream.shutdown(Shutdown::Both);
                });
            }
        });

        let base = format!("http://{addr}");
        let script = format!(
            r#"
import {{ fetch as vaelFetch, FetchError }} from "vael:fetch";

const base = {base_json};

// 1. GET + Headers + multi-value + getSetCookie + JSON/clone/bodyUsed
const getRes = await fetch(`${{base}}/get`);
if (getRes.status !== 200 || !getRes.ok || getRes.redirected !== false) {{
    throw new Error("GET metadata mismatch");
}}
if (getRes.headers.get("X-MULTI") !== "alpha, beta") {{
    throw new Error("multi header mismatch: " + getRes.headers.get("X-MULTI"));
}}
const cookies = getRes.headers.getSetCookie();
if (cookies.length !== 2 || cookies[0] !== "sid=111; Path=/" || cookies[1] !== "pref=dark; HttpOnly") {{
    throw new Error("getSetCookie mismatch: " + JSON.stringify(cookies));
}}
const clone1 = getRes.clone();
const clone2 = getRes.clone();
const clone3 = getRes.clone();
const clone4 = getRes.clone();
const json = await getRes.json();
if (!json.ok || json.msg !== "hello") throw new Error("json mismatch");
if (!getRes.bodyUsed) throw new Error("bodyUsed must be true");
let doubleRead = false;
try {{ await getRes.text(); }} catch (e) {{ doubleRead = e instanceof TypeError; }}
if (!doubleRead) throw new Error("double read must reject with TypeError");
if (await clone1.text() !== '{{"ok":true,"msg":"hello"}}') throw new Error("clone1 text");
if (new TextDecoder().decode(await clone2.arrayBuffer()) !== '{{"ok":true,"msg":"hello"}}') throw new Error("clone2 ab");
if (new TextDecoder().decode(await clone3.bytes()) !== '{{"ok":true,"msg":"hello"}}') throw new Error("clone3 bytes");
if (await (await clone4.blob()).text() !== '{{"ok":true,"msg":"hello"}}') throw new Error("clone4 blob");

// 2. ReadableStream response body reading
const streamRes = await fetch(`${{base}}/get`);
const reader = streamRes.body.getReader();
const chunk = await reader.read();
if (chunk.done || new TextDecoder().decode(chunk.value) !== '{{"ok":true,"msg":"hello"}}') {{
    throw new Error("stream body chunk mismatch");
}}
if (!(await reader.read()).done) throw new Error("stream body EOF mismatch");

// 3. POST string, Uint8Array, URLSearchParams, Blob, FormData, ReadableStream
const strPost = await fetch(`${{base}}/echo`, {{ method: "POST", body: "hello-str" }});
if (await strPost.text() !== "hello-str") throw new Error("POST string");

const u8Post = await fetch(`${{base}}/echo`, {{ method: "POST", body: new Uint8Array([1, 2, 3]) }});
const u8Back = await u8Post.bytes();
if (u8Back.length !== 3 || u8Back[0] !== 1 || u8Back[2] !== 3) throw new Error("POST Uint8Array");

const uspPost = await fetch(`${{base}}/echo`, {{ method: "POST", body: new URLSearchParams({{ x: "1", y: "two" }}) }});
const uspFd = await uspPost.formData();
if (uspFd.get("x") !== "1" || uspFd.get("y") !== "two") throw new Error("POST URLSearchParams/formData");

const blobPost = await fetch(`${{base}}/echo`, {{ method: "POST", body: new Blob(["blob-data"], {{ type: "text/plain" }}) }});
if (await blobPost.text() !== "blob-data") throw new Error("POST Blob");

const fd = new FormData();
fd.append("field", "val");
fd.append("file", new File(["file-bytes"], "doc.txt", {{ type: "text/plain" }}));
const fdPost = await fetch(`${{base}}/echo`, {{ method: "POST", body: fd }});
const fdParsed = await fdPost.formData();
if (fdParsed.get("field") !== "val") throw new Error("POST FormData field");
const uploaded = fdParsed.get("file");
if (!(uploaded instanceof File) || uploaded.name !== "doc.txt" || await uploaded.text() !== "file-bytes") {{
    throw new Error("POST FormData File");
}}

const reqStream = new ReadableStream({{
    start(c) {{
        c.enqueue(new TextEncoder().encode("part1-"));
        c.enqueue(new TextEncoder().encode("part2"));
        c.close();
    }},
}});
const streamPost = await fetch(`${{base}}/echo`, {{ method: "POST", body: reqStream }});
if (await streamPost.text() !== "part1-part2") throw new Error("POST ReadableStream");

// 4. Redirect modes: follow, manual, error
const followed = await fetch(`${{base}}/redir`);
if (!followed.redirected || followed.url !== `${{base}}/final` || await followed.text() !== "arrived") {{
    throw new Error("redirect follow failed");
}}
const manual = await fetch(`${{base}}/redir`, {{ redirect: "manual" }});
if (manual.status !== 302 || manual.redirected !== false || manual.headers.get("location") !== "/final") {{
    throw new Error("redirect manual failed");
}}
let redirErr = false;
try {{ await fetch(`${{base}}/redir`, {{ redirect: "error" }}); }} catch (e) {{ redirErr = e instanceof TypeError; }}
if (!redirErr) throw new Error("redirect error must reject with TypeError");

// 5. AbortSignal pre-aborted & mid-flight abort
const preAc = new AbortController();
preAc.abort("early");
let preCaught = null;
try {{ await fetch(`${{base}}/get`, {{ signal: preAc.signal }}); }} catch (e) {{ preCaught = e; }}
if (preCaught !== "early") throw new Error("pre-aborted fetch failed");

const midAc = new AbortController();
const t0 = Date.now();
setTimeout(() => midAc.abort("mid-flight"), 25);
let midCaught = null;
try {{ await fetch(`${{base}}/slow`, {{ signal: midAc.signal }}); }} catch (e) {{ midCaught = e; }}
if (midCaught !== "mid-flight") throw new Error("mid-flight abort failed: " + midCaught);
if (Date.now() - t0 >= 250) throw new Error("mid-flight abort waited for slow server");

// 6. vael:fetch SSRF regression: blocks loopback while global fetch succeeds
let ssrfBlocked = false;
try {{
    await vaelFetch(`${{base}}/get`);
}} catch (e) {{
    ssrfBlocked = e instanceof FetchError && e.code === "VAEL_FETCH_SSRF_BLOCKED";
}}
if (!ssrfBlocked) throw new Error("vael:fetch did not block loopback SSRF");
"#,
            base_json = js_str(&base),
        );

        let result = std::panic::catch_unwind(|| run_js(&script));
        shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(200));
        let _ = server_handle.join();
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    #[cfg(feature = "node-compat")]
    #[test]
    fn lite_whatwg_fetch_streaming_upload_abort_headers_and_worker_terminate() {
        use std::time::Instant;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let release_tail = Arc::new(AtomicBool::new(false));
        let server_handle = thread::spawn(move || {
            let _ = listener.set_nonblocking(false);
            while !shutdown_bg.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                let stop = Arc::clone(&shutdown_bg);
                let release_tail = Arc::clone(&release_tail);
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let req = read_http_request(&mut stream);
                    match req.target.as_str() {
                        "/stream" | "/stream-hold" => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nfirst\r\n",
                            );
                            let _ = stream.flush();
                            let started = Instant::now();
                            while !stop.load(Ordering::Acquire)
                                && started.elapsed() < Duration::from_secs(5)
                                && (req.target == "/stream-hold"
                                    || !release_tail.load(Ordering::Acquire))
                            {
                                thread::sleep(Duration::from_millis(20));
                            }
                            if req.target == "/stream"
                                && release_tail.load(Ordering::Acquire)
                                && !stop.load(Ordering::Acquire)
                            {
                                let _ = stream.write_all(b"4\r\nlast\r\n0\r\n\r\n");
                                let _ = stream.flush();
                            }
                        }
                        "/release-tail" => {
                            release_tail.store(true, Ordering::Release);
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            );
                            let _ = stream.flush();
                        }
                        "/redir-noloc" => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                            let _ = stream.flush();
                        }
                        "/echo-headers" => {
                            let mut pairs: Vec<String> = req
                                .headers
                                .iter()
                                .map(|(k, v)| format!("{k}:{v}"))
                                .collect();
                            pairs.sort();
                            let body = pairs.join("\n").into_bytes();
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(&body);
                            let _ = stream.flush();
                        }
                        "/stalled" => {
                            while !stop.load(Ordering::Acquire) {
                                thread::sleep(Duration::from_millis(20));
                            }
                        }
                        _ => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                    }
                    let _ = stream.shutdown(Shutdown::Both);
                });
            }
        });

        let base = format!("http://{addr}");
        let script = format!(
            r#"
import {{ Worker }} from "node:worker_threads";

const base = {base_json};

// 1. Live streaming: headers + first chunk arrive BEFORE delayed "last" chunk.
const streamRes = await fetch(`${{base}}/stream`);
if (!streamRes.ok) throw new Error("expected successful streaming headers");
const reader = streamRes.body.getReader();
const c1 = await reader.read();
if (c1.done || new TextDecoder().decode(c1.value) !== "first") {{
    throw new Error("expected initial chunk 'first'");
}}
const releaseRes = await fetch(`${{base}}/release-tail`);
if (!releaseRes.ok || await releaseRes.text() !== "ok") throw new Error("tail release failed");
const c2 = await reader.read();
if (c2.done || new TextDecoder().decode(c2.value) !== "last") {{
    throw new Error("expected trailing chunk 'last'");
}}
if (!(await reader.read()).done) throw new Error("expected EOF after streaming chunks");

// 2. Post-header abort rejects live Response consumption immediately.
const postAc = new AbortController();
const abortRes = await fetch(`${{base}}/stream-hold`, {{ signal: postAc.signal }});
setTimeout(() => postAc.abort("post-header-abort"), 30);
let postErr = null;
try {{
    await abortRes.text();
}} catch (e) {{
    postErr = e;
}}
if (postErr !== "post-header-abort") {{
    throw new Error("expected post-header abort reason, got " + postErr);
}}

// 3. Never-ending upload ReadableStream + abort settles promptly and cancels reader.
let uploadCancelled = false;
let cancelReason = null;
const neverStream = new ReadableStream({{
    pull() {{
        return new Promise(() => {{}});
    }},
    cancel(reason) {{
        uploadCancelled = true;
        cancelReason = reason;
    }},
}});
const upAc = new AbortController();
setTimeout(() => upAc.abort("upload-aborted"), 25);
const upT0 = Date.now();
let upErr = null;
try {{
    await fetch(`${{base}}/echo-headers`, {{
        method: "POST",
        body: neverStream,
        signal: upAc.signal,
    }});
}} catch (e) {{
    upErr = e;
}}
if (upErr !== "upload-aborted") throw new Error("unexpected upload abort err: " + upErr);
if (!uploadCancelled || cancelReason !== "upload-aborted") {{
    throw new Error(`expected upload reader cancel with abort reason, got ${{uploadCancelled}} ${{cancelReason}}`);
}}
if (Date.now() - upT0 >= 2000) throw new Error("upload stream abort stalled");

// 4. Location-less 302 with redirect: "error" rejects with TypeError.
let noLocErr = false;
try {{
    await fetch(`${{base}}/redir-noloc`, {{ redirect: "error" }});
}} catch (e) {{
    noLocErr = e instanceof TypeError;
}}
if (!noLocErr) throw new Error("location-less 302 with redirect:'error' must reject TypeError");

// 5. Immutable headers on fetched HTTP/data responses & clones; framing headers stripped.
let immErr = false;
try {{ streamRes.headers.set("x-mut", "1"); }} catch (e) {{ immErr = e instanceof TypeError; }}
if (!immErr) throw new Error("fetched HTTP headers must be immutable");

const dataRes = await fetch("data:text/plain;charset=utf-8,hi");
let dataImmErr = false;
try {{ dataRes.headers.append("x-a", "1"); }} catch (e) {{ dataImmErr = e instanceof TypeError; }}
if (!dataImmErr) throw new Error("fetched data: headers must be immutable");
const mutableRes = new Response("ok");
mutableRes.headers.set("x-mut", "yes");
if (mutableRes.headers.get("x-mut") !== "yes") throw new Error("Response ctor headers must stay mutable");

const hdrRes = await fetch(`${{base}}/echo-headers`, {{
    method: "POST",
    headers: {{
        "Transfer-Encoding": "chunked",
        "Content-Length": "9999",
        "X-Custom": "kept",
    }},
    body: "ab",
}});
const httpClone = hdrRes.clone();
let cloneImmErr = false;
try {{ httpClone.headers.delete("content-type"); }} catch (e) {{ cloneImmErr = e instanceof TypeError; }}
if (!cloneImmErr) throw new Error("cloned HTTP headers must remain immutable");
const sentHeaders = await hdrRes.text();
if (sentHeaders.includes("transfer-encoding:")) {{
    throw new Error("outbound Transfer-Encoding should be stripped: " + sentHeaders);
}}
if (!sentHeaders.includes("content-length:2") || !sentHeaders.includes("x-custom:kept")) {{
    throw new Error("unexpected outbound headers: " + sentHeaders);
}}

// 6. Worker termination mid-stalled fetch exits promptly.
const worker = new Worker(
    `import {{ parentPort }} from "node:worker_threads";
     parentPort.postMessage("armed");
     fetch(${{JSON.stringify(base)}} + "/stalled").catch(() => {{}});`,
    {{ eval: true }},
);
await new Promise((resolve) => {{
    worker.once("message", (m) => {{ if (m === "armed") resolve(); }});
}});
await new Promise((resolve) => setTimeout(resolve, 25));
const wT0 = Date.now();
const exited = new Promise((resolve) => worker.once("exit", resolve));
const code = await worker.terminate();
await exited;
if (code !== 1 || Date.now() - wT0 >= 3000) {{
    throw new Error(`worker termination during stalled fetch failed: code=${{code}} elapsed=${{Date.now() - wT0}}ms`);
}}
"#,
            base_json = js_str(&base),
        );

        let started = Instant::now();
        let result = std::panic::catch_unwind(|| {
            let mut runtime = vaeljs_lite_core::Runtime::with_options(
                vaeljs_lite_core::RuntimeOptions::new().with_worker_host(true),
            )
            .expect("worker host runtime");
            runtime
                .run_source("lite-fetch-streaming-test.js", &script)
                .expect("lite fetch streaming test");
        });
        shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(200));
        let _ = server_handle.join();
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn poisoned_define_property_and_object_create_do_not_leak_fetch_response() {
        let server = TestServer::spawn(2, |_idx, _req| ScriptedReply {
            status: 200,
            reason: "OK",
            headers: vec![
                ("Content-Type".to_owned(), "application/json".to_owned()),
                ("X-Vael-Token".to_owned(), "ok".to_owned()),
            ],
            body: br#"{"hello":"world"}"#.to_vec(),
            delay: Duration::ZERO,
        });
        let url_json = serde_json::to_string(&server.url("/probe")).expect("url json");
        let script = format!(
            r#"
let defineCalls = 0;
let createCalls = 0;
let freezeCalls = 0;
let parseCalls = 0;
const seenTargets = [];

const realDefineProperty = Object.defineProperty;
const realCreate = Object.create;
const realFreeze = Object.freeze;
const realParse = JSON.parse;

function installPoison() {{
    Object.defineProperty = function (target, key, desc) {{
        defineCalls += 1;
        seenTargets.push(target);
        return realDefineProperty.call(Object, target, key, desc);
    }};
    Object.create = function (proto, props) {{
        createCalls += 1;
        return realCreate.call(Object, proto, props);
    }};
    Object.freeze = function (value) {{
        freezeCalls += 1;
        return realFreeze.call(Object, value);
    }};
    JSON.parse = function (...args) {{
        parseCalls += 1;
        return realParse.apply(JSON, args);
    }};
}}

function restorePoison() {{
    Object.defineProperty = realDefineProperty;
    Object.create = realCreate;
    Object.freeze = realFreeze;
    JSON.parse = realParse;
}}

installPoison();
let fetchMod;
try {{
    fetchMod = await import("vael:fetch");
}} finally {{
    restorePoison();
}}

if (defineCalls !== 0 || createCalls !== 0 || freezeCalls !== 0 || parseCalls !== 0 || seenTargets.length !== 0) {{
    throw new Error(
        `vael:fetch first import invoked poisoned globals: define=${{defineCalls}}, create=${{createCalls}}, freeze=${{freezeCalls}}, parse=${{parseCalls}}`,
    );
}}

let syncRes;
let asyncRes;
let errProbe;
let decoded;
installPoison();
try {{
    syncRes = fetchMod.fetchSync({url_json}, {{ allowPrivateIps: true }});
    asyncRes = await fetchMod.fetch({url_json}, {{ allowPrivateIps: true }});
    decoded = syncRes.json();
    const bodyCopy = asyncRes.body;
    const bytesCopy = asyncRes.bytes();
    if (bodyCopy.length !== bytesCopy.length) {{
        throw new Error("body/bytes length mismatch");
    }}
    errProbe = new fetchMod.FetchError("VAEL_FETCH_NETWORK", "probe");
}} finally {{
    restorePoison();
}}

if (
    defineCalls !== 0 ||
    createCalls !== 0 ||
    freezeCalls !== 0 ||
    parseCalls !== 0 ||
    seenTargets.includes(syncRes) ||
    seenTargets.includes(asyncRes) ||
    seenTargets.includes(errProbe)
) {{
    throw new Error(
        `vael:fetch operations invoked poisoned globals: define=${{defineCalls}}, create=${{createCalls}}, freeze=${{freezeCalls}}, parse=${{parseCalls}}`,
    );
}}

if (!Object.isFrozen(syncRes) || !Object.isFrozen(syncRes.headers)) {{
    throw new Error("FetchResponse or headers were not frozen");
}}
if (decoded.hello !== "world" || asyncRes.header("x-vael-token") !== "ok") {{
    throw new Error("unexpected response body or header");
}}
if (syncRes.headerValues("X-Vael-Token").length !== 1 || errProbe.code !== "VAEL_FETCH_NETWORK") {{
    throw new Error("unexpected headerValues or FetchError");
}}
"#
        );
        run_js(&script);
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn async_fetch_ignores_object_then_and_promise_species() {
        let server = TestServer::spawn(6, |idx, _req| {
            if idx == 3 || idx == 5 {
                ScriptedReply {
                    status: 404,
                    reason: "Not Found",
                    headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
                    body: b"missing".to_vec(),
                    delay: Duration::ZERO,
                }
            } else {
                ScriptedReply::json(br#"{"hello":"world"}"#.to_vec())
            }
        });
        let dir = tempdir().expect("temp dir");
        let download_path = dir.path().join("downloaded.json");
        let download_path_json =
            serde_json::to_string(download_path.to_str().expect("utf8 path")).expect("path json");
        let missing_path = dir.path().join("missing.json");
        let missing_path_json =
            serde_json::to_string(missing_path.to_str().expect("utf8 path")).expect("path json");
        let url_json = serde_json::to_string(&server.url("/probe")).expect("url json");
        let script = format!(
            r#"
import * as fetchMod from "vael:fetch";

const seen = [];
const speciesSeen = [];
const realThenDesc = Object.getOwnPropertyDescriptor(Object.prototype, "then");
const realPromise = globalThis.Promise;
const realSpeciesDesc = Object.getOwnPropertyDescriptor(realPromise, Symbol.species);
const realProtoThen = realPromise.prototype.then;

function installObjectThen() {{
    Object.defineProperty(Object.prototype, "then", {{
        configurable: true,
        get() {{
            seen.push(this);
            return undefined;
        }},
    }});
}}

function restoreObjectThen() {{
    if (realThenDesc) {{
        Object.defineProperty(Object.prototype, "then", realThenDesc);
    }} else {{
        delete Object.prototype.then;
    }}
}}

function installPromiseSpecies() {{
    Object.defineProperty(realPromise, Symbol.species, {{
        configurable: true,
        value: class FakePromise extends realPromise {{
            constructor(exec) {{
                super((res, rej) => exec((v) => {{
                    speciesSeen.push(v);
                    res(v);
                }}, rej));
            }}
        }},
    }});
}}

function restorePromiseSpecies() {{
    if (realSpeciesDesc) {{
        Object.defineProperty(realPromise, Symbol.species, realSpeciesDesc);
    }} else {{
        delete realPromise[Symbol.species];
    }}
}}

function assertNoLeak(label) {{
    if (seen.length !== 0) {{
        throw new Error(`${{label}}: Object.prototype.then fired ${{seen.length}} times`);
    }}
    for (const item of speciesSeen) {{
        if (item !== undefined) {{
            throw new Error(`${{label}}: Promise[Symbol.species] observed ${{typeof item}}`);
        }}
    }}
}}

// 1. Object.prototype.then alone
installObjectThen();
let res1;
try {{
    res1 = await fetchMod.fetch({url_json}, {{ allowPrivateIps: true }});
}} finally {{
    restoreObjectThen();
}}
assertNoLeak("object-then-only");
const proto = Object.getPrototypeOf(res1);
const thenDesc = Object.getOwnPropertyDescriptor(proto, "then");
if (
    !thenDesc ||
    thenDesc.value !== undefined ||
    thenDesc.writable !== false ||
    thenDesc.enumerable !== false ||
    thenDesc.configurable !== false
) {{
    throw new Error(`FetchResponse.prototype.then descriptor not hardened: ${{JSON.stringify(thenDesc)}}`);
}}
if (res1.json().hello !== "world") {{
    throw new Error("object-then-only: unexpected json body");
}}

// 2. Promise[Symbol.species] alone
seen.length = 0;
speciesSeen.length = 0;
installPromiseSpecies();
let res2;
try {{
    res2 = await fetchMod.fetch({url_json}, {{ allowPrivateIps: true }});
}} finally {{
    restorePromiseSpecies();
}}
assertNoLeak("species-only");
if (res2.json().hello !== "world") {{
    throw new Error("species-only: unexpected json body");
}}

// 3. Combined Object.prototype.then + Promise[Symbol.species] + Promise.prototype.then + globalThis.Promise
seen.length = 0;
speciesSeen.length = 0;
installObjectThen();
installPromiseSpecies();
realPromise.prototype.then = function (onFulfilled, onRejected) {{
    seen.push(this);
    return realProtoThen.call(this, onFulfilled, onRejected);
}};
globalThis.Promise = class FakeGlobalPromise {{
    constructor() {{
        throw new Error("globalThis.Promise must not be consulted");
    }}
}};
let res3;
let res404;
let dl;
let downloadRejected = false;
try {{
    res3 = await fetchMod.fetch({url_json}, {{ allowPrivateIps: true }});
    res404 = await fetchMod.fetch({url_json}, {{ allowPrivateIps: true }});
    dl = await fetchMod.download({url_json}, {download_path_json}, {{ allowPrivateIps: true }});
    try {{
        await fetchMod.download({url_json}, {missing_path_json}, {{ allowPrivateIps: true }});
    }} catch (err) {{
        if (err && err.code === "VAEL_FETCH_HTTP_STATUS" && err.status === 404) {{
            downloadRejected = true;
        }} else {{
            throw err;
        }}
    }}
}} finally {{
    globalThis.Promise = realPromise;
    realPromise.prototype.then = realProtoThen;
    restorePromiseSpecies();
    restoreObjectThen();
}}
assertNoLeak("combined");
if (
    res3.json().hello !== "world" ||
    res404.status !== 404 ||
    res404.ok !== false ||
    dl.status !== 200 ||
    Object.getPrototypeOf(dl) !== null ||
    !downloadRejected
) {{
    throw new Error("combined: unexpected fetch/download outcome");
}}
"#
        );
        run_js(&script);
        assert_eq!(server.requests().len(), 6);
    }

    #[test]
    fn async_fetch_and_download_ignore_throwing_promise_species() {
        let server = TestServer::spawn(6, |idx, _req| {
            if idx == 2 {
                ScriptedReply {
                    status: 404,
                    reason: "Not Found",
                    headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
                    body: b"missing".to_vec(),
                    delay: Duration::ZERO,
                }
            } else {
                ScriptedReply::json(br#"{"hello":"world"}"#.to_vec())
            }
        });
        let closed_listener = TcpListener::bind("127.0.0.1:0").expect("bind closed port");
        let closed_addr = closed_listener.local_addr().expect("closed local addr");
        drop(closed_listener);
        let closed_url_json =
            serde_json::to_string(&format!("http://{closed_addr}/closed")).expect("closed url");

        let dir = tempdir().expect("temp dir");
        let download_path = dir.path().join("downloaded.json");
        let download_path_json =
            serde_json::to_string(download_path.to_str().expect("utf8 path")).expect("path json");
        let missing_path = dir.path().join("missing.json");
        let missing_path_json =
            serde_json::to_string(missing_path.to_str().expect("utf8 path")).expect("path json");
        let aborted_path = dir.path().join("aborted.json");
        let aborted_path_json =
            serde_json::to_string(aborted_path.to_str().expect("utf8 path")).expect("path json");
        let url_json = serde_json::to_string(&server.url("/probe")).expect("url json");
        let script = format!(
            r#"
import * as fetchMod from "vael:fetch";

// Suspend the top-level async module once before mutating Promise[Symbol.species]
// so QuickJS's async-module wrapper attaches its completion handlers first;
// subsequent `await`s inside the module use `perform_promise_then`.
await Promise.resolve();

const realPromise = globalThis.Promise;
const realSpeciesDesc = Object.getOwnPropertyDescriptor(realPromise, Symbol.species);

Object.defineProperty(realPromise, Symbol.species, {{
    configurable: true,
    get() {{
        throw new Error("species boom");
    }},
}});

let res;
let dl;
let fetchRejected = false;
let downloadRejected = false;
let fetchPreSubRejected = false;
let downloadPreSubRejected = false;
try {{
    res = await fetchMod.fetch({url_json}, {{ allowPrivateIps: true }});
    dl = await fetchMod.download({url_json}, {download_path_json}, {{ allowPrivateIps: true }});

    try {{
        await fetchMod.download({url_json}, {missing_path_json}, {{ allowPrivateIps: true }});
    }} catch (err) {{
        if (err && err.code === "VAEL_FETCH_HTTP_STATUS" && err.status === 404) {{
            downloadRejected = true;
        }} else {{
            throw err;
        }}
    }}

    try {{
        await fetchMod.fetch({closed_url_json}, {{ allowPrivateIps: true }});
    }} catch (err) {{
        if (err && err.code === "VAEL_FETCH_NETWORK") {{
            fetchRejected = true;
        }} else {{
            throw err;
        }}
    }}

    // Exercise the pre-subscription catch path as well (signal.addEventListener throws
    // after host start, before promiseThen attaches reactions).
    try {{
        await fetchMod.fetch({url_json}, {{
            allowPrivateIps: true,
            signal: {{
                aborted: false,
                addEventListener() {{
                    throw new Error("listener boom");
                }},
            }},
        }});
    }} catch (err) {{
        if (err && err.message === "listener boom") {{
            fetchPreSubRejected = true;
        }} else {{
            throw err;
        }}
    }}

    try {{
        await fetchMod.download({url_json}, {aborted_path_json}, {{
            allowPrivateIps: true,
            signal: {{
                aborted: false,
                addEventListener() {{
                    throw new Error("dl listener boom");
                }},
            }},
        }});
    }} catch (err) {{
        if (err && err.message === "dl listener boom") {{
            downloadPreSubRejected = true;
        }} else {{
            throw err;
        }}
    }}
}} finally {{
    if (realSpeciesDesc) {{
        Object.defineProperty(realPromise, Symbol.species, realSpeciesDesc);
    }} else {{
        delete realPromise[Symbol.species];
    }}
}}

if (
    res.json().hello !== "world" ||
    dl.status !== 200 ||
    !fetchRejected ||
    !downloadRejected ||
    !fetchPreSubRejected ||
    !downloadPreSubRejected
) {{
    throw new Error("unexpected outcome under throwing Promise[Symbol.species]");
}}
"#
        );
        let mut runtime = super::Runtime::new().expect("runtime");
        runtime
            .load_source("fetch-throwing-species-test.js", &script)
            .expect("fetch test module must drain cleanly with zero unhandled rejections");
        runtime
            .load_source("fetch-followup.js", "export const ok = 1;")
            .expect("runtime must remain clean with no leaked reactor ops");
    }

    #[test]
    fn async_fetch_and_download_handle_sync_abort_then_throw_in_add_event_listener() {
        // Hold any accepted socket open until after `load_source` returns so an
        // uncancelled reactor op would stall runtime drain instead of releasing.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind held loopback");
        let addr = listener.local_addr().expect("held local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let accept_handle = thread::spawn(move || {
            let mut held_streams = Vec::new();
            while !shutdown_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if shutdown_bg.load(Ordering::Acquire) {
                            break;
                        }
                        held_streams.push(stream);
                    }
                    Err(_) => break,
                }
            }
        });
        struct ListenerGuard {
            addr: SocketAddr,
            shutdown: Arc<AtomicBool>,
            handle: Option<thread::JoinHandle<()>>,
        }
        impl Drop for ListenerGuard {
            fn drop(&mut self) {
                self.shutdown.store(true, Ordering::Release);
                let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
                if let Some(handle) = self.handle.take() {
                    let _ = handle.join();
                }
            }
        }
        let _listener_guard = ListenerGuard {
            addr,
            shutdown,
            handle: Some(accept_handle),
        };

        let dir = tempdir().expect("temp dir");
        let dl_path = dir.path().join("sync-abort-throw.bin");
        let dl_path_json =
            serde_json::to_string(dl_path.to_str().expect("utf8 path")).expect("path json");
        let url_json = serde_json::to_string(&format!("http://{addr}/held")).expect("url json");

        let script = format!(
            r#"
import * as fetchMod from "vael:fetch";

let removeCalls = 0;
let addedListener = null;
let removedType = null;
let removedListener = null;
let fetchErr = null;

try {{
    await fetchMod.fetch({url_json}, {{
        allowPrivateIps: true,
        timeoutMs: 5000,
        signal: {{
            aborted: false,
            reason: new Error("sync abort reason"),
            addEventListener(type, listener) {{
                addedListener = listener;
                listener();
                throw new Error("sync abort then throw");
            }},
            removeEventListener(type, listener) {{
                removeCalls += 1;
                removedType = type;
                removedListener = listener;
            }},
        }},
    }});
}} catch (err) {{
    fetchErr = err;
}}

if (!fetchErr || fetchErr.message !== "sync abort then throw") {{
    throw new Error(`expected registration error for fetch, got: ${{fetchErr}}`);
}}
if (removeCalls !== 1 || removedType !== "abort" || removedListener !== addedListener) {{
    throw new Error(`expected best-effort removeEventListener cleanup, got calls=${{removeCalls}} type=${{removedType}}`);
}}

let fetchNoRemoveErr = null;
try {{
    await fetchMod.fetch({url_json}, {{
        allowPrivateIps: true,
        timeoutMs: 5000,
        signal: {{
            aborted: false,
            reason: new Error("sync abort reason no remove"),
            addEventListener(_type, listener) {{
                listener();
                throw new Error("sync abort then throw no remove");
            }},
        }},
    }});
}} catch (err) {{
    fetchNoRemoveErr = err;
}}
if (!fetchNoRemoveErr || fetchNoRemoveErr.message !== "sync abort then throw no remove") {{
    throw new Error(`expected registration error without removeEventListener, got: ${{fetchNoRemoveErr}}`);
}}

let dlRemoveAttempted = false;
let dlErr = null;
try {{
    await fetchMod.download({url_json}, {dl_path_json}, {{
        allowPrivateIps: true,
        timeoutMs: 5000,
        signal: {{
            aborted: false,
            reason: new Error("dl sync abort reason"),
            addEventListener(_type, listener) {{
                listener();
                throw new Error("dl sync abort then throw");
            }},
            removeEventListener() {{
                dlRemoveAttempted = true;
                throw new Error("cleanup boom");
            }},
        }},
    }});
}} catch (err) {{
    dlErr = err;
}}

if (!dlRemoveAttempted) {{
    throw new Error("expected download catch to attempt best-effort removeEventListener cleanup");
}}
if (!dlErr || dlErr.message !== "dl sync abort then throw") {{
    throw new Error(`expected registration error for download (cleanup error must be swallowed), got: ${{dlErr}}`);
}}

let syncAbortOnlyErr = null;
const abortReason = new Error("abort only reason");
try {{
    await fetchMod.fetch({url_json}, {{
        allowPrivateIps: true,
        timeoutMs: 5000,
        signal: {{
            aborted: false,
            reason: abortReason,
            addEventListener(_type, listener) {{
                listener();
            }},
        }},
    }});
}} catch (err) {{
    syncAbortOnlyErr = err;
}}
if (syncAbortOnlyErr !== abortReason) {{
    throw new Error(`expected abortReason when addEventListener fires abort without throwing, got: ${{syncAbortOnlyErr}}`);
}}
"#
        );

        let started = std::time::Instant::now();
        let mut runtime = super::Runtime::new().expect("runtime");
        runtime
            .load_source("fetch-sync-abort-throw-test.js", &script)
            .expect(
                "sync abort + throw during registration must drain with zero unhandled rejections",
            );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "reactor op was not released immediately (elapsed {:?})",
            started.elapsed()
        );
        runtime
            .load_source("fetch-sync-abort-followup.js", "export const ok = 1;")
            .expect("runtime must remain clean with no leaked reactor ops");
    }

    #[test]
    fn json_node_cap_charges_sparse_and_skipped_and_uint8array_hijack_is_inert() {
        let server = TestServer::spawn(2, |_, _| ScriptedReply::ok(b"ok"));
        let script = format!(
            r#"
const {{ fetchSync }} = Vael.getBuiltInModule("vael:fetch");
const sparse = [];
sparse.length = 200000;
let sparseCode = null;
try {{ fetchSync("https://example.com/", {{ method: "POST", json: sparse }}); }} catch (e) {{ sparseCode = e.code; }}
if (sparseCode !== "VAEL_FETCH_INVALID_OPTION") throw new Error(`sparse cap: ${{sparseCode}}`);
const undef = {{}};
for (let i = 0; i < 100001; i += 1) undef[`k${{i}}`] = undefined;
let undefCode = null;
try {{ fetchSync("https://example.com/", {{ method: "POST", json: undef }}); }} catch (e) {{ undefCode = e.code; }}
if (undefCode !== "VAEL_FETCH_INVALID_OPTION") throw new Error(`undefined cap: ${{undefCode}}`);
const OrigUint8Array = globalThis.Uint8Array;
globalThis.Uint8Array = function () {{ throw new Error("hijack"); }};
try {{
    const res = fetchSync("{url}", {{ allowPrivateIps: true }});
    const bytes = res.bytes();
    if (bytes.length !== 2 || bytes[0] !== 111 || bytes[1] !== 107) throw new Error("hijacked bytes wrong");
}} finally {{
    globalThis.Uint8Array = OrigUint8Array;
}}
"#,
            url = server.url("/hijack")
        );
        run_js(&script);
    }
    #[test]
    fn throwing_getter_on_option_value_preserves_original_error() {
        // A getter invoked during option conversion (signal.aborted /
        // addEventListener reads) throws a custom RangeError: the exact
        // error must propagate, never be masked by a generic TypeError.
        // Strict-string conversions likewise never invoke a value's
        // toString at all (a throwing toString is inert and the value is
        // rejected as a non-string TypeError).
        run_js(
            r#"
const { fetchSync } = Vael.getBuiltInModule("vael:fetch");
const url = "http://127.0.0.1:1/";
let caught = null;
try {
    fetchSync(url, {
        signal: {
            get aborted() { throw new RangeError("custom-aborted-getter"); },
            addEventListener() {},
        },
    });
} catch (e) { caught = e; }
if (!caught || caught.name !== "RangeError" || caught.message !== "custom-aborted-getter") {
    throw new Error(`signal getter error not preserved: ${caught && caught.name}: ${caught && caught.message}`);
}
let listenerCaught = null;
try {
    fetchSync(url, {
        signal: {
            aborted: false,
            get addEventListener() { throw new RangeError("custom-listener-getter"); },
        },
    });
} catch (e) { listenerCaught = e; }
if (!listenerCaught || listenerCaught.name !== "RangeError" || listenerCaught.message !== "custom-listener-getter") {
    throw new Error(`listener getter error not preserved: ${listenerCaught && listenerCaught.name}: ${listenerCaught && listenerCaught.message}`);
}
let toStringCalled = false;
const badHeaderValue = new String("v");
badHeaderValue.toString = () => { toStringCalled = true; throw new RangeError("custom-tostring"); };
let headerErr = null;
try { fetchSync(url, { headers: { "x-a": badHeaderValue } }); } catch (e) { headerErr = e; }
if (!headerErr || headerErr.name !== "TypeError") {
    throw new Error(`non-string header value must be a TypeError, got ${headerErr && headerErr.name}`);
}
if (toStringCalled) throw new Error("strict conversion must never invoke toString");
"#,
        );
    }

    #[test]
    fn many_header_pairs_referencing_one_large_string_fail_closed_before_copying() {
        // 64 pairs all referencing ONE 8 KiB JS string cross the 64 KiB
        // header budget after ~8 pairs: parsing must reject from the
        // pre-copy UTF-16 lengths (+ isolate budget charge) with
        // VAEL_FETCH_INVALID_OPTION, never reaching the network (a
        // network attempt to 127.0.0.1:1 would surface a NETWORK code).
        run_js(
            r#"
const { fetchSync } = Vael.getBuiltInModule("vael:fetch");
const url = "http://127.0.0.1:1/pairs";
const big = "x".repeat(8192);
const headerPairs = [];
const queryPairs = [];
for (let i = 0; i < 64; i += 1) {
    headerPairs.push(["x-big-" + i, big]);
    queryPairs.push(["q" + i, big]);
}
let headerCode = null;
try { fetchSync(url, { allowPrivateIps: true, headers: headerPairs }); }
catch (e) { headerCode = e.code; }
if (headerCode !== "VAEL_FETCH_INVALID_OPTION") {
    throw new Error(`expected VAEL_FETCH_INVALID_OPTION for headers, got ${headerCode}`);
}
let queryCode = null;
try { fetchSync(url, { allowPrivateIps: true, query: queryPairs }); }
catch (e) { queryCode = e.code; }
if (queryCode !== "VAEL_FETCH_INVALID_OPTION") {
    throw new Error(`expected VAEL_FETCH_INVALID_OPTION for query, got ${queryCode}`);
}
let singleCode = null;
try { fetchSync(url, { allowPrivateIps: true, headers: [["x-one", "y".repeat(70000)]] }); }
catch (e) { singleCode = e.code; }
if (singleCode !== "VAEL_FETCH_INVALID_OPTION") {
    throw new Error(`expected VAEL_FETCH_INVALID_OPTION for single pair, got ${singleCode}`);
}
"#,
        );
    }

    #[test]
    fn oversized_object_form_header_and_query_keys_rejected_before_copy() {
        // Object-form (record) headers/query: the KEY is huge (70k units
        // > the 64 KiB pair budget). It must be rejected from its
        // pre-copy UTF-16 length — before `atom.to_string()` copies it
        // into Rust memory — with VAEL_FETCH_INVALID_OPTION (a network
        // attempt to 127.0.0.1:1 would surface a NETWORK code instead).
        run_js(
            r#"
const { fetchSync } = Vael.getBuiltInModule("vael:fetch");
const url = "http://127.0.0.1:1/object-keys";
const hugeKey = "x".repeat(70000);
const hugeHeaders = {};
hugeHeaders[hugeKey] = "v";
let headerCode = null;
try { fetchSync(url, { allowPrivateIps: true, headers: hugeHeaders }); }
catch (e) { headerCode = e.code; }
if (headerCode !== "VAEL_FETCH_INVALID_OPTION") {
    throw new Error(`expected VAEL_FETCH_INVALID_OPTION for oversized object header key, got ${headerCode}`);
}
const hugeQuery = {};
hugeQuery["q-" + hugeKey] = "v";
let queryCode = null;
try { fetchSync(url, { allowPrivateIps: true, query: hugeQuery }); }
catch (e) { queryCode = e.code; }
if (queryCode !== "VAEL_FETCH_INVALID_OPTION") {
    throw new Error(`expected VAEL_FETCH_INVALID_OPTION for oversized object query key, got ${queryCode}`);
}
"#,
        );
    }

    #[test]
    fn array_pair_huge_string_key_with_non_string_value_rejected_before_copy() {
        // `[[hugeStr, 123]]`: the string key alone blows the pair
        // budget, but the value is not a string. Parsing must throw
        // TypeError BEFORE copying the uncapped key (the pre-copy
        // guards cover both entries, not only the both-strings case).
        run_js(
            r#"
const { fetchSync } = Vael.getBuiltInModule("vael:fetch");
const url = "http://127.0.0.1:1/huge-key-nonstring";
const hugeKey = "x".repeat(70000);
let err = null;
try { fetchSync(url, { allowPrivateIps: true, headers: [[hugeKey, 123]] }); }
catch (e) { err = e; }
if (!err || err.name !== "TypeError") {
    throw new Error(`expected TypeError for huge key + non-string value, got ${err && err.name} (${err && err.code})`);
}
let codeErr = null;
try { fetchSync(url, { allowPrivateIps: true, headers: [[hugeKey, "v"]] }); }
catch (e) { codeErr = e; }
if (!codeErr || codeErr.code !== "VAEL_FETCH_INVALID_OPTION") {
    throw new Error(`expected VAEL_FETCH_INVALID_OPTION for huge key + string value, got ${codeErr && codeErr.name} (${codeErr && codeErr.code})`);
}
"#,
        );
    }
}
