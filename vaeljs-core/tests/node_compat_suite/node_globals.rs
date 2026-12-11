//! Opt-in Node.js globals on the V8 runtime.

use vaeljs_core::{Runtime, RuntimeOptions};

const PROBE: &str = include_str!("../../../tests/js/shared/node_globals_probe.js");

fn run(options: RuntimeOptions, source: &str) -> Result<(), vaeljs_core::Error> {
    let mut runtime = Runtime::with_options(options)?;
    runtime.run_source("node_globals.js", source)
}

const ABSENT_WITHOUT_NODE_COMPAT: &[&str] = &[
    "Buffer",
    "process",
    "URL",
    "URLSearchParams",
    "TextEncoder",
    "TextDecoder",
    "crypto",
    "Crypto",
    "SubtleCrypto",
    "CryptoKey",
    "setTimeout",
    "setImmediate",
    "EventTarget",
    "Event",
    "CustomEvent",
    "AbortController",
    "AbortSignal",
    "DOMException",
    "global",
    "performance",
    "ReadableStream",
    "File",
    "FormData",
    "Headers",
    "Request",
    "Response",
    "fetch",
    "structuredClone",
    "queueMicrotask",
    "Deno",
];

const NODE_ONLY_ABSENT_BY_DEFAULT: &[&str] = &[
    "global",
    "process",
    "Buffer",
    "setImmediate",
    "clearImmediate",
    "Deno",
];

const WEB_PRESENT_BY_DEFAULT: &[&str] = &[
    "URL",
    "URLSearchParams",
    "TextEncoder",
    "TextDecoder",
    "atob",
    "btoa",
    "Blob",
    "File",
    "FormData",
    "crypto",
    "Crypto",
    "SubtleCrypto",
    "CryptoKey",
    "setTimeout",
    "clearTimeout",
    "setInterval",
    "clearInterval",
    "EventTarget",
    "Event",
    "CustomEvent",
    "AbortController",
    "AbortSignal",
    "DOMException",
    "performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "ReadableStream",
    "ReadableStreamDefaultController",
    "ReadableStreamDefaultReader",
    "WritableStream",
    "WritableStreamDefaultController",
    "WritableStreamDefaultWriter",
    "TransformStream",
    "TransformStreamDefaultController",
    "ByteLengthQueuingStrategy",
    "CountQueuingStrategy",
    "structuredClone",
    "queueMicrotask",
    "Headers",
    "Request",
    "Response",
    "fetch",
];

fn assert_default_layer(source_prefix: &str) -> String {
    format!(
        r#"{source_prefix}
for (const name of {absent:?}) {{
  if (globalThis[name] !== undefined) throw new Error(`globalThis.${{name}} must be undefined by default`);
}}
for (const name of {present:?}) {{
  if (globalThis[name] === undefined) throw new Error(`globalThis.${{name}} missing by default`);
}}
if (!(globalThis.crypto instanceof globalThis.Crypto)) throw new Error("crypto instanceof Crypto");
if (!(globalThis.crypto.subtle instanceof globalThis.SubtleCrypto)) throw new Error("subtle instanceof SubtleCrypto");
"#,
        absent = NODE_ONLY_ABSENT_BY_DEFAULT,
        present = WEB_PRESENT_BY_DEFAULT,
    )
}

fn assert_all_absent(source_prefix: &str) -> String {
    format!(
        "{source_prefix}\nfor (const name of {names:?}) {{\n  if (globalThis[name] !== undefined) throw new Error(`globalThis.${{name}} is defined`);\n}}\n",
        names = ABSENT_WITHOUT_NODE_COMPAT
    )
}

#[test]
fn default_runtime_does_not_install_node_globals() {
    run(
        RuntimeOptions::new(),
        &assert_default_layer("/* default */"),
    )
    .expect("default runtime");
    run(
        RuntimeOptions::new().with_node_globals(false),
        &assert_default_layer("/* explicit false */"),
    )
    .expect("explicit false");
}

#[test]
fn node_globals_installs_identity_and_event_abort_primitives() {
    run(RuntimeOptions::new().with_node_globals(true), PROBE).expect("node globals");
}

#[test]
fn abort_signal_timeout_does_not_hang_exit() {
    let start = std::time::Instant::now();
    for opts in [
        RuntimeOptions::new(),
        RuntimeOptions::new().with_node_globals(true),
    ] {
        run(
            opts,
            r#"
const signal = AbortSignal.timeout(60_000);
if (signal.aborted !== false) throw new Error("aborted immediately");
"#,
        )
        .expect("unrefed AbortSignal.timeout");
    }
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "AbortSignal.timeout(60000) took {:?}",
        start.elapsed()
    );
}

#[test]
fn deno_namespace_is_hidden_from_user_code() {
    let script = r#"
import process from "node:process";
if (typeof globalThis.Deno !== "undefined") throw new Error("Deno leaked");
const argv = globalThis.Deno ? globalThis.Deno.args : process.argv;
if (!Array.isArray(argv)) throw new Error("argv is not an array");
function hasFlag(flag, args = globalThis.Deno ? globalThis.Deno.args : process.argv) {
  return args.indexOf(flag);
}
if (typeof hasFlag("no-color") !== "number") throw new Error("hasFlag");
"#;
    run(RuntimeOptions::new(), script).expect("default hides Deno");
    run(RuntimeOptions::new().with_node_globals(true), script).expect("node-globals hides Deno");
}

#[test]
fn node_globals_without_node_compat_is_a_no_op() {
    run(
        RuntimeOptions::new()
            .with_node_compat(false)
            .with_node_globals(true),
        &assert_all_absent("/* compat off */"),
    )
    .expect("node_globals ignored when node_compat is off");
}

#[cfg(feature = "vael-fetch")]
#[test]
fn v8_whatwg_fetch_loopback_http_redirects_bodies_headers_abort_and_ssrf() {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::Duration;

    fn read_req(stream: &mut TcpStream) -> (String, String, HashMap<String, String>, Vec<u8>) {
        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
        let mut req_line = String::new();
        let _ = reader.read_line(&mut req_line);
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_owned();
        let target = parts.next().unwrap_or("").to_owned();
        let mut headers = HashMap::new();
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap_or(0);
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.trim_end_matches(['\r', '\n']).split_once(':') {
                let lower = k.trim().to_ascii_lowercase();
                let val = v.trim().to_owned();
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
        (method, target, headers, body)
    }

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_bg = Arc::clone(&shutdown);
    let server_handle = thread::spawn(move || {
        let _ = listener.set_nonblocking(false);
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
                let (method, target, headers, body) = read_req(&mut stream);
                let (status, reason, extra_headers, reply_body): (
                    u16,
                    &str,
                    Vec<(&str, String)>,
                    Vec<u8>,
                ) = match target.as_str() {
                    "/get" => (
                        200,
                        "OK",
                        vec![
                            ("Content-Type", "application/json".to_owned()),
                            ("X-Multi", "alpha".to_owned()),
                            ("X-Multi", "beta".to_owned()),
                            ("Set-Cookie", "sid=111; Path=/".to_owned()),
                            ("Set-Cookie", "pref=dark; HttpOnly".to_owned()),
                        ],
                        br#"{"ok":true,"msg":"hello"}"#.to_vec(),
                    ),
                    "/echo" => {
                        let ct = headers
                            .get("content-type")
                            .cloned()
                            .unwrap_or_else(|| "application/octet-stream".to_owned());
                        let info = format!("{method}:{}", String::from_utf8_lossy(&body));
                        let _ = info;
                        (
                            200,
                            "OK",
                            vec![("Content-Type", ct), ("X-Echo-Method", method)],
                            body,
                        )
                    }
                    "/redir" => (
                        302,
                        "Found",
                        vec![("Location", "/final".to_owned())],
                        Vec::new(),
                    ),
                    "/final" => (
                        200,
                        "OK",
                        vec![("Content-Type", "text/plain".to_owned())],
                        b"arrived".to_vec(),
                    ),
                    "/slow" => {
                        thread::sleep(Duration::from_millis(300));
                        (
                            200,
                            "OK",
                            vec![("Content-Type", "text/plain".to_owned())],
                            b"too-late".to_vec(),
                        )
                    }
                    _ => (404, "Not Found", vec![], b"missing".to_vec()),
                };
                let mut head = format!(
                    "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
                    reply_body.len()
                );
                for (k, v) in extra_headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str("\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&reply_body);
                let _ = stream.flush();
                let _ = stream.shutdown(Shutdown::Both);
            });
        }
    });

    let base = format!("http://{addr}");
    let script = format!(
        r#"
import {{ fetch as vaelFetch, FetchError }} from "vael:fetch";

const base = {base_json};

// 1. GET + Headers case-insensitivity + multi-value + getSetCookie + JSON/clone/bodyUsed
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
if (manual.status !== 302 || manual.redirected !== false || manual.headers.get("location") !== "/target".replace("/target", "/final")) {{
    throw new Error("redirect manual failed: " + manual.status + " " + manual.headers.get("location"));
}}
let redirErr = false;
try {{ await fetch(`${{base}}/redir`, {{ redirect: "error" }}); }} catch (e) {{ redirErr = e instanceof TypeError; }}
if (!redirErr) throw new Error("redirect error must reject with TypeError");

// 5. AbortSignal pre-aborted & mid-flight abort against delayed server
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
        base_json = serde_json::to_string(&base).unwrap(),
    );

    let res = run(RuntimeOptions::new(), &script);
    shutdown.store(true, Ordering::Release);
    let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(200));
    let _ = server_handle.join();
    res.expect("v8 loopback WHATWG fetch test");
}

#[cfg(feature = "vael-fetch")]
#[test]
fn v8_whatwg_fetch_streaming_upload_abort_headers_and_worker_terminate() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_bg = Arc::clone(&shutdown);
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
            thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut req_line = String::new();
                let _ = reader.read_line(&mut req_line);
                let target = req_line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let mut hdr_names = Vec::new();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    let n = reader.read_line(&mut line).unwrap_or(0);
                    if n == 0 || line == "\r\n" || line == "\n" {
                        break;
                    }
                    if let Some((k, v)) = line.trim_end_matches(['\r', '\n']).split_once(':') {
                        let lower = k.trim().to_ascii_lowercase();
                        if lower == "content-length" {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                        hdr_names.push(format!("{lower}:{}", v.trim()));
                    }
                }
                if content_len > 0 {
                    let mut body = vec![0u8; content_len];
                    let _ = reader.read_exact(&mut body);
                }

                match target.as_str() {
                    "/stream" => {
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nfirst\r\n",
                        );
                        let _ = stream.flush();
                        thread::sleep(Duration::from_millis(180));
                        let _ = stream.write_all(b"4\r\nlast\r\n0\r\n\r\n");
                        let _ = stream.flush();
                    }
                    "/redir-noloc" => {
                        let _ = stream.write_all(
                            b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                        let _ = stream.flush();
                    }
                    "/echo-headers" => {
                        let body = hdr_names.join("\n").into_bytes();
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
const t0 = Date.now();
const streamRes = await fetch(`${{base}}/stream`);
const headersMs = Date.now() - t0;
if (headersMs >= 150) {{
    throw new Error(`expected header-first fetch resolution before delayed tail, got ${{headersMs}}ms`);
}}
const reader = streamRes.body.getReader();
const c1 = await reader.read();
const firstMs = Date.now() - t0;
if (c1.done || new TextDecoder().decode(c1.value) !== "first") {{
    throw new Error("expected initial chunk 'first'");
}}
if (firstMs >= 150) {{
    throw new Error(`expected first chunk before delayed tail, got ${{firstMs}}ms`);
}}
const c2 = await reader.read();
if (c2.done || new TextDecoder().decode(c2.value) !== "last") {{
    throw new Error("expected trailing chunk 'last'");
}}
if (!(await reader.read()).done) throw new Error("expected EOF after streaming chunks");

// 2. Post-header abort rejects live Response consumption immediately.
const postAc = new AbortController();
const abortRes = await fetch(`${{base}}/stream`, {{ signal: postAc.signal }});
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
if (Date.now() - upT0 >= 250) throw new Error("upload stream abort stalled");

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

// 6. Worker termination mid-stalled fetch exits < 1s.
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
if (code !== 1 || Date.now() - wT0 >= 1000) {{
    throw new Error(`worker termination during stalled fetch failed: code=${{code}} elapsed=${{Date.now() - wT0}}ms`);
}}
"#,
        base_json = serde_json::to_string(&base).unwrap(),
    );

    let started = Instant::now();
    let res = run(RuntimeOptions::new().with_worker_host(true), &script);
    shutdown.store(true, Ordering::Release);
    let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(200));
    let _ = server_handle.join();
    res.expect("v8 streaming/upload-abort/headers/worker-terminate test");
    assert!(started.elapsed() < Duration::from_secs(5));
}
