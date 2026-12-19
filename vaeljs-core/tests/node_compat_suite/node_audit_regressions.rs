//! Regression coverage for the HTTP/net/TLS/URL/path security audit highs.

use std::fs;

use vaeljs_core::{Runtime, RuntimeOptions};

fn run_js(source: &str) -> Result<Option<i32>, vaeljs_core::Error> {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.mjs");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::with_options(RuntimeOptions::default()).expect("runtime");
    runtime.run_file(&file)?;
    Ok(runtime.exit_code())
}

fn generate_localhost_cert() -> (String, String) {
    let certified =
        rcgen::generate_simple_self_signed(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])
            .expect("generate self-signed cert");
    (certified.cert.pem(), certified.signing_key.serialize_pem())
}

#[test]
fn http_header_crlf_toctou_and_protocol_agent_validation() {
    let script = r#"
import assert from "node:assert/strict";
import http from "node:http";
import https from "node:https";

let writes = 0;
const socket = {
    destroyed: false,
    writable: true,
    write(data, cb) {
        writes++;
        if (typeof cb === "function") cb();
        return true;
    },
    setTimeout() {},
};
const req = { socket, headers: {}, method: "POST", httpVersionMinor: 1 };
const res = new http.ServerResponse(req);

let calls = 0;
const safeThenEvil = {
    toString() {
        calls += 1;
        return calls === 1 ? "safe" : "x\r\nInjected: 1";
    },
};
res.setHeader("x-double", safeThenEvil);
assert.equal(calls, 1);
assert.equal(res.getHeader("x-double"), "safe");
assert.equal(res.getHeaderNames().includes("x-double"), true);
res.removeHeader("x-double");
res.setHeader("x-array", ["a", "b"]);
res.getHeader("x-array")[0] = "evil\r\nInjected: 6";
assert.deepEqual(res.getHeader("x-array"), ["a", "b"]);
res.removeHeader("x-array");

res.setHeader("x-nested", ["a", ["b"], 1]);
const nested = res.getHeader("x-nested");
assert.deepEqual(nested, ["a", "b", "1"]);
for (const item of nested) assert.equal(typeof item, "string");
res.removeHeader("x-nested");
res.appendHeader("x-nested-append", ["a", ["b"]]);
assert.deepEqual(res.getHeader("x-nested-append"), ["a", "b"]);
res.removeHeader("x-nested-append");
assert.throws(() => res.setHeader("x-nested-bad", ["ok", ["evil\r\nInjected: 7"]]), {
    code: "ERR_INVALID_CHAR",
});
assert.throws(() => res.appendHeader("x-nested-bad", ["ok", ["evil\r\nInjected: 8"]]), {
    code: "ERR_INVALID_CHAR",
});
{
    const res2 = new http.ServerResponse(req);
    res2.writeHead(200, [["X-Nested"], ["ok", ["two"]]]);
    assert.deepEqual(res2.getHeader("X-Nested"), ["ok", "two"]);
    res2.writeEarlyHints({ Link: ["</a.css>; rel=preload", ["</b.css>; rel=preload"]] });
}

let appendCalls = 0;
res.appendHeader("x-append", {
    toString() {
        appendCalls += 1;
        return appendCalls === 1 ? "a" : "b\r\nInjected: 2";
    },
});
assert.equal(appendCalls, 1);
assert.equal(res.getHeader("x-append"), "a");
res.removeHeader("x-append");

assert.throws(() => res.setHeader("x-evil", {
    toString() { return "x\r\nInjected: 3"; },
}), { code: "ERR_INVALID_CHAR" });
assert.throws(() => res.appendHeader("x-evil", "x\r\nInjected: 4"), { code: "ERR_INVALID_CHAR" });

let hintReads = 0;
const hints = {};
Object.defineProperty(hints, "Link", {
    enumerable: true,
    get() {
        hintReads += 1;
        return hintReads === 1 ? "</ok.css>; rel=preload" : "</evil>\r\nInjected: 5";
    },
});
res.writeEarlyHints(hints);
assert.equal(hintReads, 1);
assert.ok(writes >= 1);

assert.throws(() => http.request("https://example.com/"), { code: "ERR_INVALID_PROTOCOL" });
assert.throws(() => https.request("https://example.com/", { agent: http.globalAgent }), {
    code: "ERR_INVALID_PROTOCOL",
});
assert.throws(() => http.request("http://example.com/", { agent: https.globalAgent }), {
    code: "ERR_INVALID_PROTOCOL",
});
const forgedHttp = new http.Agent();
forgedHttp.protocol = "https:";
assert.throws(() => https.request("https://example.com/", { agent: forgedHttp }), {
    code: "ERR_INVALID_PROTOCOL",
});
const forgedHttps = new https.Agent();
forgedHttps.protocol = "http:";
assert.throws(() => http.request("http://example.com/", { agent: forgedHttps }), {
    code: "ERR_INVALID_PROTOCOL",
});
let destroyedWrongTransport = false;
const wrongTransport = new https.Agent();
wrongTransport.createConnection = () => ({
    encrypted: false,
    destroyed: false,
    writable: true,
    readable: true,
    setTimeout() {},
    setNoDelay() {},
    setKeepAlive() {},
    on() {},
    once() {},
    removeListener() {},
    write() {},
    end() { this.destroyed = true; },
    destroy() { destroyedWrongTransport = true; this.destroyed = true; },
});
assert.throws(() => https.request({ host: "example.com", port: 443, agent: wrongTransport }), {
    code: "ERR_INVALID_PROTOCOL",
});
assert.equal(destroyedWrongTransport, true);
let destroyedSpoofedTls = false;
const spoofedTlsAgent = new https.Agent();
spoofedTlsAgent.createConnection = () => ({
    encrypted: true,
    destroyed: false,
    writable: true,
    readable: true,
    setTimeout() {},
    setNoDelay() {},
    setKeepAlive() {},
    on() {},
    once() {},
    removeListener() {},
    write() {},
    end() { this.destroyed = true; },
    destroy() { destroyedSpoofedTls = true; this.destroyed = true; },
});
assert.throws(() => https.request({ host: "example.com", port: 443, agent: spoofedTlsAgent }), {
    code: "ERR_INVALID_PROTOCOL",
});
assert.equal(destroyedSpoofedTls, true);

// Tampering with WeakSet.prototype.has must not forge the private TLSSocket brand.
let destroyedWeakSetSpoof = false;
const weakSetSpoofAgent = new https.Agent();
weakSetSpoofAgent.createConnection = () => ({
    encrypted: true,
    destroyed: false,
    writable: true,
    readable: true,
    setTimeout() {},
    setNoDelay() {},
    setKeepAlive() {},
    on() {},
    once() {},
    removeListener() {},
    write() {},
    end() { this.destroyed = true; },
    destroy() { destroyedWeakSetSpoof = true; this.destroyed = true; },
});
const originalWeakSetHas = WeakSet.prototype.has;
try {
    WeakSet.prototype.has = () => true;
    assert.throws(() => https.request({ host: "example.com", port: 443, agent: weakSetSpoofAgent }), {
        code: "ERR_INVALID_PROTOCOL",
    });
    assert.equal(destroyedWeakSetSpoof, true);
} finally {
    WeakSet.prototype.has = originalWeakSetHas;
}
"#;
    run_js(script).expect("http header/protocol regression");
}

#[test]
fn http_expect_continue_information_and_truncated_responses() {
    let script = r#"
import assert from "node:assert/strict";
import http from "node:http";
import net from "node:net";
import timers from "node:timers";
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";

{
    const server = http.createServer((req, res) => {
        let body = "";
        req.setEncoding("utf8");
        req.on("data", (c) => { body += c; });
        req.on("end", () => res.end("ok:" + body));
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;
    const sock = net.connect(port, "127.0.0.1");
    sock.on("error", () => {});
    await once(sock, "connect");
    sock.write("POST / HTTP/1.1\r\nHost: localhost\r\nExpect: 100-continue\r\nContent-Length: 2\r\nConnection: close\r\n\r\n");
    let input = "";
    sock.on("data", (d) => {
        input += d.toString("latin1");
        if (input.includes("100 Continue")) sock.write("hi");
    });
    await once(sock, "close");
    assert.ok(input.startsWith("HTTP/1.1 100 Continue\r\n"), JSON.stringify(input));
    assert.ok(input.includes("HTTP/1.1 200 OK"), JSON.stringify(input));
    assert.ok(input.includes("ok:hi"), JSON.stringify(input));
    await new Promise((r) => server.close(r));
}

{
    let sawCheck = 0;
    let sawRequest = 0;
    const server = http.createServer((_req, res) => {
        sawRequest++;
        res.end("plain");
    });
    server.on("checkContinue", (req, res) => {
        sawCheck++;
        res.writeContinue();
        res.end("continued");
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;
    const sock = net.connect(port, "127.0.0.1");
    sock.on("error", () => {});
    await once(sock, "connect");
    sock.write("POST / HTTP/1.1\r\nHost: localhost\r\nExpect: 100-continue\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let out = "";
    sock.on("data", (d) => { out += d.toString("latin1"); });
    await once(sock, "close");
    assert.equal(sawCheck, 1);
    assert.equal(sawRequest, 0);
    assert.ok(out.startsWith("HTTP/1.1 100 Continue\r\n"), JSON.stringify(out));
    assert.ok(out.includes("continued"), JSON.stringify(out));
    await new Promise((r) => server.close(r));
}

{
    const wire = "HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\n\r\n"
        + "HTTP/1.1 100 Continue\r\n\r\n"
        + "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi";
    const server = net.createServer((socket) => {
        socket.on("data", () => socket.end(wire));
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const info = [];
    let continued = 0;
    const status = await new Promise((resolve, reject) => {
        const req = http.request({
            host: "127.0.0.1",
            port: server.address().port,
            path: "/",
            agent: false,
        }, (res) => {
            let body = "";
            res.setEncoding("utf8");
            res.on("data", (d) => { body += d; });
            res.on("end", () => resolve({ status: res.statusCode, body }));
        });
        req.on("information", (msg) => info.push(msg.statusCode));
        req.on("continue", () => { continued++; });
        req.on("error", reject);
        req.end();
    });
    assert.deepEqual(info, [103, 100]);
    assert.equal(continued, 1);
    assert.deepEqual(status, { status: 200, body: "hi" });
    await new Promise((r) => server.close(r));
}

{
    const server = net.createServer((socket) => {
        socket.on("data", () => {
            socket.end("HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabc");
        });
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const outcome = await new Promise((resolve, reject) => {
        let aborted = false;
        let error = null;
        let ended = false;
        const timer = timers.setTimeout(() => reject(new Error("truncated response hung")), 2000);
        timer.unref();
        const req = http.get({
            host: "127.0.0.1",
            port: server.address().port,
            path: "/",
            agent: false,
        }, (res) => {
            res.on("aborted", () => { aborted = true; });
            res.on("end", () => { ended = true; });
            res.on("error", (err) => { error = err; });
            res.on("close", () => resolve({
                aborted,
                complete: res.complete,
                error: error !== null,
                ended,
                closed: true,
            }));
        });
        req.on("error", () => {});
    });
    assert.equal(outcome.aborted, true);
    assert.equal(outcome.error, true);
    assert.equal(outcome.complete, false);
    assert.equal(outcome.ended, false);
    assert.equal(outcome.closed, true);
    await new Promise((r) => server.close(r));
}

{
    let socketClosed = false;
    const server = net.createServer((socket) => {
        socket.on("close", () => { socketClosed = true; });
        socket.on("data", () => {
            socket.write("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n");
        });
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    let sawResponse = false;
    await new Promise((resolve, reject) => {
        const timer = timers.setTimeout(() => reject(new Error("101 response hung")), 1500);
        timer.unref();
        const req = http.get({
            host: "127.0.0.1",
            port: server.address().port,
            path: "/",
            agent: false,
        }, () => { sawResponse = true; resolve(); });
        req.on("error", () => {});
        req.on("close", () => resolve());
    });
    // Closing may race the server-side close callback.
    await delay(50);
    assert.equal(sawResponse, false);
    assert.equal(socketClosed, true);
    await new Promise((r) => server.close(r));
}
"#;
    run_js(script).expect("http expect/1xx/truncation regression");
}

#[test]
fn http_real_timeouts_and_idle_close() {
    let script = r#"
import assert from "node:assert/strict";
import http from "node:http";
import net from "node:net";
import timers from "node:timers";
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";

{
    const server = http.createServer((_req, res) => res.end("ok"));
    server.headersTimeout = 80;
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;
    const sock = net.connect(port, "127.0.0.1");
    sock.on("error", () => {});
    await once(sock, "connect");
    sock.write("GET / HTTP/1.1\r\nHost: local");
    let out = "";
    sock.on("data", (d) => { out += d.toString("latin1"); });
    await Promise.race([
        once(sock, "close"),
        delay(1500).then(() => { throw new Error("headersTimeout did not close socket"); }),
    ]);
    assert.ok(out.startsWith("HTTP/1.1 408 "), JSON.stringify(out));
    await new Promise((r) => server.close(r));
}

{
    const server = http.createServer((_req, _res) => {});
    server.requestTimeout = 100;
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;
    const sock = net.connect(port, "127.0.0.1");
    sock.on("error", () => {});
    await once(sock, "connect");
    sock.write("POST / HTTP/1.1\r\nHost: local\r\nContent-Length: 10\r\n\r\nx");
    let out = "";
    sock.on("data", (d) => { out += d.toString("latin1"); });
    await Promise.race([
        once(sock, "close"),
        delay(1500).then(() => { throw new Error("requestTimeout did not close socket"); }),
    ]);
    assert.ok(out.startsWith("HTTP/1.1 408 "), JSON.stringify(out));
    await new Promise((r) => server.close(r));
}

{
    const server = http.createServer((_req, res) => res.end("ok"));
    server.keepAliveTimeout = 70;
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;
    const sock = net.connect(port, "127.0.0.1");
    sock.on("error", () => {});
    await once(sock, "connect");
    sock.write("GET / HTTP/1.1\r\nHost: local\r\nConnection: keep-alive\r\n\r\n");
    await once(sock, "data");
    await Promise.race([
        once(sock, "close"),
        delay(1500).then(() => { throw new Error("keepAliveTimeout did not close socket"); }),
    ]);
    await new Promise((r) => server.close(r));
}

{
    const server = http.createServer((_req, res) => res.end("ok"));
    server.setTimeout(60);
    await once(server.listen(0, "127.0.0.1"), "listening");
    const sock = net.connect(server.address().port, "127.0.0.1");
    sock.on("error", () => {});
    await once(sock, "connect");
    await Promise.race([
        once(sock, "close"),
        delay(1500).then(() => { throw new Error("unhandled server timeout did not close socket"); }),
    ]);
    await new Promise((r) => server.close(r));
}

{
    const server = http.createServer((_req, res) => res.end("ok"));
    let timedOut = 0;
    server.setTimeout(60, () => { timedOut++; });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const sock = net.connect(server.address().port, "127.0.0.1");
    sock.on("error", () => {});
    let closed = false;
    sock.on("close", () => { closed = true; });
    await once(sock, "connect");
    await delay(220);
    assert.ok(timedOut >= 1, "timeout listener did not run");
    assert.equal(closed, false, "timeout listener must keep socket alive");
    let out = "";
    sock.on("data", (d) => { out += d.toString("latin1"); });
    sock.write("GET / HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n");
    await Promise.race([
        once(sock, "close"),
        delay(1500).then(() => { throw new Error("listener-managed socket did not finish request"); }),
    ]);
    assert.ok(out.startsWith("HTTP/1.1 200 "), JSON.stringify(out));
    await new Promise((r) => server.close(r));
}

{
    const server = http.createServer((req, res) => {
        let body = "";
        req.setEncoding("utf8");
        req.on("data", (chunk) => { body += chunk; });
        req.on("end", () => timers.setTimeout(() => res.end("slow:" + body), 140));
    });
    server.requestTimeout = 40;
    server.headersTimeout = 1000;
    server.keepAliveTimeout = 1000;
    await once(server.listen(0, "127.0.0.1"), "listening");
    const result = await new Promise((resolve, reject) => {
        const req = http.request({
            host: "127.0.0.1",
            port: server.address().port,
            path: "/",
            method: "POST",
            agent: false,
            headers: { "content-length": "2" },
        }, (res) => {
            let body = "";
            res.setEncoding("utf8");
            res.on("data", (chunk) => { body += chunk; });
            res.on("end", () => resolve({ status: res.statusCode, body }));
        });
        req.on("error", reject);
        req.end("hi");
    });
    assert.deepEqual(result, { status: 200, body: "slow:hi" });
    await new Promise((r) => server.close(r));
}

{
    const server = http.createServer((_req, res) => res.end("ok"));
    server.keepAliveTimeout = 10000;
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;
    const agent = new http.Agent({ keepAlive: true });
    await new Promise((resolve, reject) => {
        const req = http.get({ host: "127.0.0.1", port, path: "/", agent }, (res) => {
            res.resume();
            res.on("end", resolve);
        });
        req.on("error", reject);
    });
    await Promise.race([
        new Promise((resolve) => server.close(resolve)),
        delay(1500).then(() => { throw new Error("server.close did not clean up idle keep-alive socket"); }),
    ]);
    agent.destroy();
}
"#;
    run_js(script).expect("http timeout regression");
}

#[test]
fn http_request_timeout_disarms_after_headers_sent() {
    let script = r#"
import assert from "node:assert/strict";
import http from "node:http";
import net from "node:net";
import timers from "node:timers";
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";

const server = http.createServer((_req, res) => {
    res.writeHead(200, { "content-type": "text/plain" });
    res.flushHeaders();
    res.write("first");
    timers.setTimeout(() => res.end("last"), 220);
});
server.requestTimeout = 60;
server.headersTimeout = 1000;
await once(server.listen(0, "127.0.0.1"), "listening");
const sock = net.connect(server.address().port, "127.0.0.1");
sock.on("error", () => {});
await once(sock, "connect");
let out = "";
const responseDone = new Promise((resolve, reject) => {
    sock.on("data", (d) => {
        out += d.toString("latin1");
        if (out.includes("last")) resolve();
    });
    const timer = timers.setTimeout(
        () => reject(new Error("slow streaming response was killed: " + JSON.stringify(out))),
        2000,
    );
    timer.unref();
});
// R2 Reviewer #3: requestTimeout stays armed until the request body has
// fully arrived; with the complete 4-byte body received, the timer
// disarms once headers are sent and the slow streaming response survives.
sock.write("POST / HTTP/1.1\r\nHost: local\r\nContent-Length: 4\r\n\r\nabcd");
await responseDone;
await delay(30);
assert.ok(out.startsWith("HTTP/1.1 200 "), JSON.stringify(out));
assert.ok(out.includes("first") && out.includes("last"), JSON.stringify(out));
assert.equal(out.includes("408"), false, JSON.stringify(out));
sock.destroy();
await delay(20);
await new Promise((r) => server.close(r));
"#;
    run_js(script).expect("request timeout headers-sent regression");
}

#[test]
fn http_aborts_incoming_message_on_reset_and_malformed_chunks() {
    let script = r#"
import assert from "node:assert/strict";
import http from "node:http";
import net from "node:net";
import timers from "node:timers";
import { once } from "node:events";

{
    const server = net.createServer((socket) => {
        socket.on("data", () => {
            socket.write(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                + "5\r\nhello\r\nZZZ\r\n",
            );
        });
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const outcome = await new Promise((resolve, reject) => {
        const timer = timers.setTimeout(() => reject(new Error("malformed chunk response hung")), 2000);
        timer.unref();
        const req = http.get({
            host: "127.0.0.1",
            port: server.address().port,
            path: "/",
            agent: false,
        }, (res) => {
            let aborted = false;
            let errors = 0;
            let ended = false;
            let chunks = "";
            res.setEncoding("utf8");
            res.on("data", (c) => { chunks += c; });
            res.on("aborted", () => { aborted = true; });
            res.on("error", () => { errors++; });
            res.on("end", () => { ended = true; });
            res.on("close", () => resolve({
                aborted,
                errors,
                ended,
                complete: res.complete,
                chunks,
            }));
        });
        req.on("error", () => {});
    });
    assert.equal(outcome.aborted, true);
    assert.ok(outcome.errors >= 1);
    assert.equal(outcome.ended, false);
    assert.equal(outcome.complete, false);
    assert.equal(outcome.chunks, "hello");
    await new Promise((r) => server.close(r));
}

{
    const server = net.createServer({ pauseOnConnect: true }, (socket) => {
        socket.on("error", () => {});
        socket.write("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npartial");
        timers.setTimeout(() => socket.destroy(), 80);
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const outcome = await new Promise((resolve, reject) => {
        const timer = timers.setTimeout(() => reject(new Error("reset response hung")), 2000);
        timer.unref();
        const req = http.request({
            host: "127.0.0.1",
            port: server.address().port,
            path: "/",
            method: "POST",
            agent: false,
            headers: { "content-length": String(256 * 1024) },
        }, (res) => {
            let aborted = false;
            let errors = 0;
            let ended = false;
            let body = "";
            res.setEncoding("latin1");
            res.on("data", (c) => { body += c; });
            res.on("aborted", () => { aborted = true; });
            res.on("error", () => { errors++; });
            res.on("end", () => { ended = true; });
            res.on("close", () => resolve({
                aborted,
                errors,
                ended,
                complete: res.complete,
                body,
            }));
        });
        req.on("error", () => {});
        req.write("x".repeat(256 * 1024));
    });
    assert.equal(outcome.aborted, true);
    assert.ok(outcome.errors >= 1);
    assert.equal(outcome.ended, false);
    assert.equal(outcome.complete, false);
    assert.equal(outcome.body, "partial");
    await new Promise((r) => server.close(r));
}
"#;
    run_js(script).expect("incoming message reset/parser regression");
}

#[test]
fn v8_stalled_native_writes_interrupt_on_destroy() {
    let (cert_pem, key_pem) = generate_localhost_cert();
    let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
    let key_js = serde_json::to_string(&key_pem).expect("key json");
    let script = format!(
        r#"
import assert from "node:assert/strict";
import net from "node:net";
import tls from "node:tls";
import {{ Buffer }} from "node:buffer";
import {{ once }} from "node:events";
import {{ setTimeout as delay }} from "node:timers/promises";

const cert = {cert_js};
const key = {key_js};

async function expectDestroyInterrupts(stream, chunk) {{
    // `write()` reports JS highWaterMark backpressure (16 KiB), not a full
    // kernel/TLS send buffer. Windows loopback absorbed one 16 MiB write
    // before the stall check. Pump 4 MiB copies until an in-flight callback
    // is still pending, capped at 64 MiB so the test cannot OOM.
    const piece = chunk.length > 4 * 1024 * 1024 ? chunk.subarray(0, 4 * 1024 * 1024) : chunk;
    const limit = 64 * 1024 * 1024;
    let queued = 0;
    let settled = false;
    let writeError = null;
    let resolveWrite = () => {{}};
    let writeDone = Promise.resolve();
    let stalled = false;
    while (queued + piece.length <= limit) {{
        settled = false;
        writeError = null;
        writeDone = new Promise((resolve) => {{
            resolveWrite = resolve;
        }});
        stream.write(piece, (err) => {{
            settled = true;
            writeError = err || null;
            resolveWrite();
        }});
        queued += piece.length;
        await delay(80);
        if (!settled) {{
            stalled = true;
            break;
        }}
    }}
    assert.equal(stalled, true, "write must still be stalled before destroy");
    assert.equal(settled, false, "write must still be stalled before destroy");
    stream.destroy();
    await Promise.race([
        writeDone,
        delay(2000).then(() => {{ throw new Error("stalled native write was not interrupted by destroy"); }}),
    ]);
    assert.ok(writeError instanceof Error, "stalled write should fail after destroy");
}}

{{
    let serverSock = null;
    const server = net.createServer({{ pauseOnConnect: true }}, (s) => {{
        serverSock = s;
        s.on("error", () => {{}});
    }});
    await once(server.listen(0, "127.0.0.1"), "listening");
    const client = net.connect(server.address().port, "127.0.0.1");
    client.on("error", () => {{}});
    await once(client, "connect");
    await expectDestroyInterrupts(client, Buffer.alloc(4 * 1024 * 1024, 0x61));
    serverSock?.destroy();
    await new Promise((r) => server.close(r));
}}

{{
    let serverSock = null;
    const server = tls.createServer({{ cert, key }}, (s) => {{
        serverSock = s;
        s.on("error", () => {{}});
        s.pause();
    }});
    await once(server.listen(0, "127.0.0.1"), "listening");
    const client = tls.connect({{
        host: "127.0.0.1",
        port: server.address().port,
        servername: "localhost",
        ca: cert,
    }});
    client.on("error", () => {{}});
    await once(client, "secureConnect");
    await expectDestroyInterrupts(client, Buffer.alloc(4 * 1024 * 1024, 0x62));
    serverSock?.destroy();
    await new Promise((r) => server.close(r));
}}
"#
    );
    run_js(&script).expect("stalled native write teardown regression");
}

#[test]
fn http_keepalive_paused_response_socket_reused() {
    let script = r#"
import assert from "node:assert/strict";
import http from "node:http";
import timers from "node:timers";
import { once } from "node:events";

const bigBody = "y".repeat(32 * 1024);
const server = http.createServer((req, res) => {
    if (req.url === "/big") res.end(bigBody);
    else res.end("second");
});
await once(server.listen(0, "127.0.0.1"), "listening");
const port = server.address().port;
const agent = new http.Agent({ keepAlive: true, maxSockets: 1 });
const first = await new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port, path: "/big", agent }, (res) => {
        // Delay consuming until the parser has finished and pooled the socket.
        timers.setTimeout(() => {
            let size = 0;
            res.on("data", (chunk) => { size += chunk.length; });
            res.on("end", () => resolve({ size, complete: res.complete }));
            res.resume();
        }, 100);
    });
    req.on("error", reject);
});
assert.equal(first.size, bigBody.length);
assert.equal(first.complete, true);
const second = await new Promise((resolve, reject) => {
    const req = http.get({ host: "127.0.0.1", port, path: "/second", agent }, (res) => {
        let body = "";
        res.setEncoding("utf8");
        res.on("data", (chunk) => { body += chunk; });
        res.on("end", () => resolve({ body, reused: req.reusedSocket }));
    });
    req.on("error", reject);
    const timer = timers.setTimeout(() => reject(new Error("second request on pooled paused socket hung")), 2000);
    timer.unref();
});
assert.equal(second.reused, true);
assert.equal(second.body, "second");
agent.destroy();
await new Promise((resolve) => server.close(resolve));
"#;
    run_js(script).expect("http keep-alive paused socket regression");
}

#[test]
fn https_server_options_and_timeouts() {
    let (cert_pem, key_pem) = generate_localhost_cert();
    let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
    let key_js = serde_json::to_string(&key_pem).expect("key json");
    let script = format!(
        r#"
import assert from "node:assert/strict";
import https from "node:https";
import tls from "node:tls";
import timers from "node:timers";
import {{ once }} from "node:events";
import {{ setTimeout as delay }} from "node:timers/promises";

const cert = {cert_js};
const key = {key_js};

async function tlsConnect(port) {{
    const sock = tls.connect({{ host: "127.0.0.1", port, servername: "localhost", ca: cert }});
    await once(sock, "secureConnect");
    sock.on("error", () => {{}});
    return sock;
}}

{{
    const server = https.createServer({{
        cert,
        key,
        headersTimeout: 80,
        requestTimeout: 130,
        keepAliveTimeout: 90,
    }}, (req, res) => {{
        if (req.method === "POST") {{
            req.resume();
            return;
        }}
        res.end("ok");
    }});
    assert.equal(server.headersTimeout, 80);
    assert.equal(server.requestTimeout, 130);
    assert.equal(server.keepAliveTimeout, 90);
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;

    const headerSock = await tlsConnect(port);
    const headerClosed = new Promise((resolve) => headerSock.on("close", resolve));
    headerSock.write("GET / HTTP/1.1\r\nHost: local");
    let out = "";
    headerSock.on("data", (d) => {{ out += d.toString("latin1"); }});
    await Promise.race([
        headerClosed,
        delay(2000).then(() => {{ throw new Error("HTTPS headersTimeout did not close socket"); }}),
    ]);
    assert.ok(out.startsWith("HTTP/1.1 408 "), JSON.stringify(out));

    const bodySock = await tlsConnect(port);
    const bodyClosed = new Promise((resolve) => bodySock.on("close", resolve));
    bodySock.write("POST / HTTP/1.1\r\nHost: local\r\nContent-Length: 10\r\n\r\nx");
    let bodyOut = "";
    bodySock.on("data", (d) => {{ bodyOut += d.toString("latin1"); }});
    await Promise.race([
        bodyClosed,
        delay(2000).then(() => {{ throw new Error("HTTPS requestTimeout did not close socket"); }}),
    ]);
    assert.ok(bodyOut.startsWith("HTTP/1.1 408 "), JSON.stringify(bodyOut));
    await new Promise((r) => server.close(r));
}}

{{
    const server = https.createServer({{
        cert,
        key,
        requestTimeout: 40,
        headersTimeout: 1000,
    }}, (req, res) => {{
        let body = "";
        req.setEncoding("utf8");
        req.on("data", (chunk) => {{ body += chunk; }});
        req.on("end", () => timers.setTimeout(() => res.end("done:" + body), 140));
    }});
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;
    const sock = await tlsConnect(port);
    let response = "";
    const done = new Promise((resolve, reject) => {{
        sock.on("data", (d) => {{
            response += d.toString("latin1");
            if (response.includes("done:hi")) resolve();
        }});
        sock.on("close", () => reject(new Error("slow HTTPS handler was aborted: " + response)));
        const timer = timers.setTimeout(() => reject(new Error("slow HTTPS handler hung")), 2000);
        timer.unref();
    }});
    sock.write("POST / HTTP/1.1\r\nHost: local\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi");
    await done;
    assert.ok(response.startsWith("HTTP/1.1 200 "), JSON.stringify(response));
    sock.destroy();
    await new Promise((r) => server.close(r));
}}
"#
    );
    run_js(&script).expect("https timeout regression");
}

#[test]
fn http_server_max_connections_drops_excess_and_continues() {
    let script = r#"
import assert from "node:assert/strict";
import http from "node:http";
import net from "node:net";
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";

const server = http.createServer({ maxConnections: 2 }, (_req, res) => res.end("ok"));
let serverErrors = 0;
server.on("error", () => { serverErrors++; });
await once(server.listen(0, "127.0.0.1"), "listening");
const port = server.address().port;
const first = net.connect(port, "127.0.0.1");
const second = net.connect(port, "127.0.0.1");
const firstConnected = once(first, "connect");
const secondConnected = once(second, "connect");
first.on("error", () => {});
second.on("error", () => {});
await Promise.race([
    firstConnected,
    delay(1000).then(() => { throw new Error("first connection did not connect"); }),
]);
await Promise.race([
    secondConnected,
    delay(1000).then(() => { throw new Error("second connection did not connect"); }),
]);
await delay(30);
const third = net.connect(port, "127.0.0.1");
third.on("error", () => {});
await Promise.race([
    once(third, "close"),
    delay(1000).then(() => { throw new Error("excess connection was not dropped"); }),
]);
assert.equal(serverErrors, 0);
first.destroy();
await delay(40);
const fourth = net.connect(port, "127.0.0.1");
fourth.on("error", () => {});
let ok = "";
fourth.on("data", (d) => { ok += d.toString("latin1"); });
await Promise.race([
    once(fourth, "connect"),
    delay(1000).then(() => { throw new Error("replacement connection was not accepted"); }),
]);
fourth.write("GET / HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n");
await Promise.race([
    once(fourth, "close"),
    delay(1000).then(() => { throw new Error("replacement connection did not close"); }),
]);
assert.ok(ok.startsWith("HTTP/1.1 200 "), JSON.stringify(ok));
second.destroy();
await Promise.race([
    new Promise((r) => server.close(r)),
    delay(1000).then(() => { throw new Error("server.close hung"); }),
]);
"#;
    run_js(script).expect("http max connections regression");
}

#[test]
fn tls_authorized_flag_and_real_root_certificates() {
    let (cert_pem, key_pem) = generate_localhost_cert();
    let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
    let key_js = serde_json::to_string(&key_pem).expect("key json");
    let script = format!(
        r#"
import assert from "node:assert/strict";
import tls from "node:tls";
import {{ once }} from "node:events";
import {{ Buffer }} from "node:buffer";

assert.ok(Array.isArray(tls.rootCertificates));
assert.ok(tls.rootCertificates.length > 50);
let seen = new Set();
for (let i = 0; i < Math.min(8, tls.rootCertificates.length); i++) {{
    const pem = tls.rootCertificates[i];
    assert.ok(pem.includes("-----BEGIN CERTIFICATE-----"));
    assert.ok(pem.includes("-----END CERTIFICATE-----"));
    const der = Buffer.from(pem.split("\n").filter((l) => !l.startsWith("-----")).join(""), "base64");
    assert.ok(der.length > 200);
    assert.equal(der[0], 0x30);
    seen.add(der.toString("hex"));
}}
assert.ok(seen.size >= 2);

const cert = {cert_js};
const key = {key_js};
const server = tls.createServer({{ cert, key }}, (sock) => {{
    sock.on("error", () => {{}});
    sock.end("ok");
}});
await once(server.listen(0, "127.0.0.1"), "listening");
const port = server.address().port;

const okClient = tls.connect({{ host: "127.0.0.1", port, servername: "localhost", ca: cert }});
await once(okClient, "secureConnect");
assert.equal(okClient.authorized, true);
assert.equal(okClient.authorizationError, null);
okClient.destroy();

const trustedInsecure = tls.connect({{
    host: "127.0.0.1",
    port,
    servername: "localhost",
    ca: cert,
    rejectUnauthorized: false,
}});
await once(trustedInsecure, "secureConnect");
assert.equal(trustedInsecure.authorized, true);
assert.equal(trustedInsecure.authorizationError, null);
trustedInsecure.destroy();

const insecure = tls.connect({{ host: "127.0.0.1", port, servername: "localhost", rejectUnauthorized: false }});
await once(insecure, "secureConnect");
assert.equal(insecure.authorized, false);
assert.ok(typeof insecure.authorizationError === "string" && insecure.authorizationError.length > 0);
insecure.destroy();

const wrongName = tls.connect({{
    host: "127.0.0.1",
    port,
    servername: "wrong.invalid",
    peerIdentity: "wrong.invalid",
    ca: cert,
    rejectUnauthorized: false,
}});
await once(wrongName, "secureConnect");
assert.equal(wrongName.authorized, false);
assert.equal(wrongName.authorizationError, "ERR_TLS_CERT_ALTNAME_INVALID");
wrongName.destroy();

const throwingIdentity = tls.connect({{
    host: "127.0.0.1",
    port,
    servername: "localhost",
    ca: cert,
    checkServerIdentity() {{ throw new Error("identity boom"); }},
}});
const identityError = await new Promise((resolve) => {{
    throwingIdentity.on("error", resolve);
    throwingIdentity.on("secureConnect", () => resolve(new Error("unexpected secureConnect")));
}});
assert.ok(identityError instanceof Error);
assert.equal(throwingIdentity.authorized, false);
assert.equal(throwingIdentity.authorizationError, "identity boom");
await new Promise((r) => server.close(r));
"#
    );
    run_js(&script).expect("tls authorized/root certificates regression");
}

#[test]
fn url_format_encoding_and_parse_backslash_regressions() {
    let script = r#"
import assert from "node:assert/strict";
import url from "node:url";

assert.equal(
    url.format({ protocol: "http:", auth: "u:p@evil.com/", host: "good.com", pathname: "/x" }),
    "http://u:p%40evil.com%2F@good.com/x",
);
assert.equal(
    url.format({ protocol: "http:", host: "good.com", pathname: "/x?redirect=evil.com" }),
    "http://good.com/x%3Fredirect=evil.com",
);
assert.equal(url.format({ protocol: "http:", auth: "a b", host: "x", pathname: "/" }), "http://a%20b@x/");
assert.equal(
    url.format({ protocol: "http:", auth: "u:p#?", host: "x", pathname: "/a#b" }),
    "http://u:p%23%3F@x/a%23b",
);
assert.equal(url.format({ protocol: "http:", auth: "ü", host: "x", pathname: "/ü" }), "http://%C3%BC@x/ü");

for (const [input, expectedHost, expectedPathname, expectedAuth] of [
    ["http://example.com\\@evil.com/", "example.com", "/@evil.com/", null],
    ["http://a\\b/c?x=1", "a", "/b/c", null],
    ["\\x", null, "/x", null],
]) {
    const parsed = url.parse(input);
    assert.equal(parsed.host, expectedHost);
    assert.equal(parsed.pathname, expectedPathname);
    assert.equal(parsed.auth, expectedAuth);
}
for (const input of [
    "https:\\\\example.com\\x",
    "file:/etc/passwd",
    "file:///etc/passwd",
    "file:foo",
    "ht\ntps://example.test/",
    "file://C:/docs",
]) {
    const parsed = url.parse(input);
    const whatwg = new URL(input);
    assert.equal(parsed.host, whatwg.host, input);
    assert.equal(parsed.pathname, whatwg.pathname, input);
    assert.equal(parsed.protocol, whatwg.protocol, input);
}
// Node v26 legacy rules for special schemes (R2): an authority is parsed
// only when `//` is present; otherwise `host` stays `null` (or `""` for
// `///…`) and the remainder is the pathname verbatim.
for (const [input, expectedHost, expectedPathname] of [
    ["http:foo/bar", null, "foo/bar"],
    ["http:example.com/x", null, "example.com/x"],
    ["http:/example.com/x", null, "/example.com/x"],
    ["http:///example.com/x", "", "/example.com/x"],
    ["http:////example.com/x", "", "//example.com/x"],
    ["ws:/example.com/x", null, "/example.com/x"],
    ["ftp:///ftp.example.com/x", "", "/ftp.example.com/x"],
    ["http:example.com?x=1", null, "example.com"],
]) {
    const parsed = url.parse(input);
    assert.equal(parsed.host, expectedHost, input);
    assert.equal(parsed.pathname, expectedPathname, input);
    assert.equal(parsed.protocol, `${input.split(":")[0]}:`, input);
}
assert.equal(url.parse("ht\ntps://example.test/").href, "https://example.test/");
assert.equal(url.parse("file://C:/docs").href, "file:///C:/docs");
"#;
    run_js(script).expect("url regression");
}

#[cfg(feature = "node-quic")]
#[test]
fn quic_receive_stream_and_datagram_budget_regression() {
    let cert = include_str!("../../../tests/js/shared/fixtures/quic/server.pem");
    let key = include_str!("../../../tests/js/shared/fixtures/quic/server.key");
    let ca = include_str!("../../../tests/js/shared/fixtures/quic/ca.pem");
    let cert_js = serde_json::to_string(cert).expect("cert json");
    let key_js = serde_json::to_string(key).expect("key json");
    let ca_js = serde_json::to_string(ca).expect("ca json");
    let script = format!(
        r#"
import assert from "node:assert/strict";
import {{ listen, connect }} from "node:quic";
import timers from "node:timers";

function withTimeout(promise, ms, message) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(message)), ms);
        if (typeof timer.unref === "function") timer.unref();
        Promise.resolve(promise).then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const BIG = 512 * 1024;
let resolveReceived;
const receivedPromise = new Promise((resolve) => {{ resolveReceived = resolve; }});
let receivedBytes = 0;
let resolveServerSession;
const serverSessionPromise = new Promise((resolve) => {{ resolveServerSession = resolve; }});
const endpoint = await listen((session) => {{
    session.on("error", () => {{}});
    session.on("stream", (stream) => {{
        stream.on("error", () => {{}});
        if (stream.direction !== "bidi") return;
        void (async () => {{
            for await (const chunk of stream) {{
                receivedBytes += chunk.byteLength;
                if (receivedBytes >= BIG) resolveReceived(receivedBytes);
            }}
        }})().catch(() => {{}});
    }});
    resolveServerSession(session);
}}, {{
    address: "127.0.0.1:0",
    alpn: "vael-quic-budget",
    certs: [{cert_js}],
    keys: [{key_js}],
}});
const session = await connect(endpoint.address, {{
    alpn: "vael-quic-budget",
    ca: [{ca_js}],
    servername: "localhost",
}});
session.on("error", () => {{}});
await session.opened;
const serverSession = await serverSessionPromise;
await serverSession.opened;

// Exceeds both the 54 KiB stream receive window and the 432 KiB connection
// receive window, exercising flow-control replenishment under the budget.
const big = await session.createBidirectionalStream();
const chunk = new Uint8Array(32 * 1024).fill(0x5a);
for (let written = 0; written < BIG; written += chunk.length) {{
    await big.write(chunk);
}}
await big.end();
const total = await withTimeout(receivedPromise, 5000, "large QUIC stream transfer stalled");
assert.equal(total, BIG);

// Locally initiated bidi streams have receive halves and share the 24-stream
// per-session receive budget (8 remote bidi + 8 remote uni + 8 local bidi).
const streams = [big];
for (let i = 1; i < 8; i++) streams.push(await session.createBidirectionalStream());
let streamLimitError = null;
try {{
    await session.createBidirectionalStream();
}} catch (error) {{
    streamLimitError = error;
}}
assert.equal(streamLimitError?.code, "ERR_QUIC_STREAM_LIMIT");
assert.match(String(streamLimitError?.message), /locally opened/);
const stats = await session.refreshStats();
assert.equal(stats.bidiOutStreamCount, 8n);
assert.ok(stats.openStreams >= 8n);

// Datagrams budget: oversized sends are rejected instead of buffered.
let datagramError = null;
try {{
    await session.sendDatagram(new Uint8Array(65507));
}} catch (error) {{
    datagramError = error;
}}
assert.equal(datagramError?.code, "ERR_QUIC_DATAGRAM_TOO_LARGE");
const datagram = new Uint8Array(1024);
for (let i = 0; i < datagram.length; i++) datagram[i] = i & 0xff;
const datagramPromise = new Promise((resolve) => serverSession.once("datagram", resolve));
await session.sendDatagram(datagram);
const received = await withTimeout(datagramPromise, 2000, "QUIC datagram delivery timed out");
assert.equal(received.length, datagram.length);
assert.equal(received[0], datagram[0]);
assert.equal(received[received.length - 1], datagram[datagram.length - 1]);

for (const stream of streams) stream.destroy();
await session.close();
await endpoint.close();
"#
    );
    run_js(&script).expect("quic receive/datagram budget regression");
}

#[cfg(feature = "node-quic")]
#[test]
fn quic_datagram_receive_pressure_stays_bounded() {
    let cert = include_str!("../../../tests/js/shared/fixtures/quic/server.pem");
    let key = include_str!("../../../tests/js/shared/fixtures/quic/server.key");
    let ca = include_str!("../../../tests/js/shared/fixtures/quic/ca.pem");
    let cert_js = serde_json::to_string(cert).expect("cert json");
    let key_js = serde_json::to_string(key).expect("key json");
    let ca_js = serde_json::to_string(ca).expect("ca json");
    let dir = tempfile::tempdir().expect("temp dir");
    let path_js = |name: &str| {
        serde_json::to_string(&dir.path().join(name).to_string_lossy()).expect("path json")
    };
    let addr_file = path_js("addr");
    let ready_file = path_js("ready");
    let sent_file = path_js("sent");
    let fresh_file = path_js("fresh");
    let done_file = path_js("done");
    let fail_file = path_js("fail");

    let receiver_script = format!(
        r#"
import assert from "node:assert/strict";
import fs from "node:fs";
import timers from "node:timers";
import {{ listen }} from "node:quic";

const addrFile = {addr_file};
const readyFile = {ready_file};
const sentFile = {sent_file};
const freshFile = {fresh_file};
const doneFile = {done_file};
const failFile = {fail_file};

function sleep(ms) {{
    return new Promise((resolve) => timers.setTimeout(resolve, ms));
}}
function withTimeout(promise, ms, message) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(message)), ms);
        if (typeof timer.unref === "function") timer.unref();
        Promise.resolve(promise).then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const BURST_COUNT = 120;
const BURST_SIZE = 1000;
// Atomic signal files: rename a fully-written temp file over the
// target so a polling peer never observes an empty partial write.
function writeAtomic(file, data) {{
    const tmp = `${{file}}.tmp`;
    fs.writeFileSync(tmp, data);
    fs.renameSync(tmp, file);
}}
let endpoint = null;
try {{
    let resolveServerSession;
    const serverSessionPromise = new Promise((resolve) => {{ resolveServerSession = resolve; }});
    let resolveGrow;
    const growDone = new Promise((resolve) => {{ resolveGrow = resolve; }});
    endpoint = await withTimeout(listen((session) => {{
        session.on("error", () => {{}});
        session.on("stream", (stream) => {{
            stream.on("error", () => {{}});
            void (async () => {{
                for await (const chunk of stream) {{ void chunk; }}
                resolveGrow();
            }})().catch(() => {{}});
        }});
        resolveServerSession(session);
    }}, {{
        address: "127.0.0.1:0",
        alpn: "vael-quic-pressure",
        certs: [{cert_js}],
        keys: [{key_js}],
    }}), 5000, "receiver endpoint did not listen");
    writeAtomic(addrFile, endpoint.address);
    const serverSession = await withTimeout(
        serverSessionPromise,
        10000,
        "receiver did not observe the sender session",
    );
    await withTimeout(serverSession.opened, 10000, "receiver session did not open");
    await withTimeout(growDone, 15000, "receiver grow stream did not finish");

    let burstReceived = 0;
    let burstBytes = 0;
    const onBurstDatagram = (data) => {{
        burstReceived += 1;
        burstBytes += data.byteLength;
    }};
    serverSession.on("datagram", onBurstDatagram);
    writeAtomic(readyFile, "1");
    // Busy-spin so this isolate does not drain datagram events while the
    // sender transmits a burst larger than the 64 KiB receive cap. The UDP
    // driver runs off this thread and queues the burst; the next yield pumps
    // it once and drops anything past the cap.
    const spinDeadline = Date.now() + 15000;
    while (!fs.existsSync(sentFile) && Date.now() < spinDeadline) {{
        if (fs.existsSync(failFile)) break;
    }}
    const senderFailure = fs.existsSync(failFile) ? fs.readFileSync(failFile, "utf8") : "";
    assert.equal(senderFailure, "", `sender failed before the burst settled: ${{senderFailure}}`);
    assert.ok(fs.existsSync(sentFile), "sender did not finish the datagram burst");
    // Last in-flight UDP datagrams land in the driver queue before we yield.
    const settleUntil = Date.now() + 50;
    while (Date.now() < settleUntil) {{}}
    let lastCount = -1;
    let stable = 0;
    for (let i = 0; i < 200 && stable < 3; i++) {{
        await sleep(20);
        if (burstReceived === lastCount) {{
            stable += 1;
        }} else {{
            lastCount = burstReceived;
            stable = 0;
        }}
    }}
    serverSession.off("datagram", onBurstDatagram);
    assert.ok(burstBytes > 0, "receiver never observed the datagram burst");
    assert.ok(
        burstBytes <= 64 * 1024,
        `received burst bytes exceeded the 64 KiB per-session buffer: ${{burstBytes}}`,
    );
    // The cap holds drops for a short quiet period so a paced burst cannot
    // refill it. Wait that out before asking for the recovery datagram.
    await sleep(300);

    const freshPromise = new Promise((resolve) => serverSession.once("datagram", resolve));
    writeAtomic(freshFile, "1");
    const fresh = await withTimeout(freshPromise, 5000, "fresh datagram timed out");
    assert.equal(fresh.byteLength, 1024);
    assert.equal(fresh[0], 0);
    assert.equal(fresh[fresh.length - 1], 0xff);
    writeAtomic(doneFile, "1");
}} catch (error) {{
    try {{ writeAtomic(failFile, String(error && error.message || error)); }} catch {{}}
    throw error;
}} finally {{
    if (endpoint !== null) {{
        try {{
            await withTimeout(endpoint.close(), 5000, "receiver endpoint close timed out");
        }} catch {{
            try {{ endpoint.destroy(); }} catch {{}}
        }}
    }}
}}
"#
    );

    let sender_script = format!(
        r#"
import fs from "node:fs";
import timers from "node:timers";
import {{ connect }} from "node:quic";

const addrFile = {addr_file};
const readyFile = {ready_file};
const sentFile = {sent_file};
const freshFile = {fresh_file};
const doneFile = {done_file};
const failFile = {fail_file};

const BURST_COUNT = 120;
const BURST_SIZE = 1000;

// Atomic signal files: rename a fully-written temp file over the
// target so a polling peer never observes an empty partial write.
function writeAtomic(file, data) {{
    const tmp = `${{file}}.tmp`;
    fs.writeFileSync(tmp, data);
    fs.renameSync(tmp, file);
}}
function sleep(ms) {{
    return new Promise((resolve) => timers.setTimeout(resolve, ms));
}}
function withTimeout(promise, ms, message) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(message)), ms);
        if (typeof timer.unref === "function") timer.unref();
        Promise.resolve(promise).then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}
function receiverFailure() {{
    return fs.existsSync(failFile) ? fs.readFileSync(failFile, "utf8") : null;
}}
async function waitForFile(file, label) {{
    for (let i = 0; i < 1000; i++) {{
        const failure = receiverFailure();
        if (failure !== null) throw new Error(`receiver failed: ${{failure}}`);
        // addrFile carries data, not just presence: never hand an
        // empty (still-being-written) address to connect().
        if (fs.existsSync(file) && (file !== addrFile || fs.readFileSync(file, "utf8").length > 0)) return;
        await sleep(10);
    }}
    const failure = receiverFailure();
    if (failure !== null) throw new Error(`receiver failed: ${{failure}}`);
    throw new Error(`timed out waiting for ${{label}}`);
}}

let session = null;
try {{
    await waitForFile(addrFile, "address");
    const address = fs.readFileSync(addrFile, "utf8");
    session = await withTimeout(connect(address, {{
        alpn: "vael-quic-pressure",
        ca: [{ca_js}],
        servername: "localhost",
    }}), 10000, "sender connect timed out");
    session.on("error", () => {{}});
    await withTimeout(session.opened, 10000, "sender session did not open");

    // Grow the sender congestion window so the burst can be transmitted while
    // the receiver is not draining.
    const grow = await withTimeout(
        session.createBidirectionalStream(),
        5000,
        "sender grow stream did not open",
    );
    const chunk = new Uint8Array(32 * 1024);
    for (let i = 0; i < chunk.length; i++) chunk[i] = 0x33;
    const GROW = 8 * 1024 * 1024;
    for (let sent = 0; sent < GROW; sent += chunk.length) await grow.write(chunk);
    await grow.end();
    await waitForFile(readyFile, "ready");

    const burstPayload = new Uint8Array(BURST_SIZE);
    for (let i = 0; i < burstPayload.length; i++) burstPayload[i] = 0x5a;
    const sends = [];
    for (let i = 0; i < BURST_COUNT; i++) sends.push(session.sendDatagram(burstPayload));
    await Promise.all(sends);
    await sleep(1000);
    writeAtomic(sentFile, "1");
    await waitForFile(freshFile, "fresh");
    const freshPayload = new Uint8Array(1024);
    for (let i = 0; i < freshPayload.length; i++) freshPayload[i] = i & 0xff;
    await session.sendDatagram(freshPayload);
    await waitForFile(doneFile, "done");
}} catch (error) {{
    try {{ writeAtomic(failFile, String(error && error.message || error)); }} catch {{}}
    throw error;
}} finally {{
    if (session !== null) {{
        try {{
            await withTimeout(session.close(), 5000, "sender session close timed out");
        }} catch {{
            try {{ session.destroy(); }} catch {{}}
        }}
    }}
}}
"#
    );

    let sender = std::thread::spawn(move || {
        let mut runtime = Runtime::with_options(RuntimeOptions::default()).expect("sender runtime");
        runtime.run_source("quic-pressure-sender.mjs", &sender_script)
    });
    let mut runtime = Runtime::with_options(RuntimeOptions::default()).expect("receiver runtime");
    let receiver_result = runtime.run_source("quic-pressure-receiver.mjs", &receiver_script);
    let sender_result = sender.join().expect("sender thread");
    if let Err(error) = receiver_result {
        let sender_error = sender_result
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        panic!("receiver failed: {error}; sender: {sender_error}");
    }
    if let Err(error) = sender_result {
        panic!("sender failed: {error}");
    }
}

#[test]
fn path_win32_cve_2024_36139_regression() {
    let script = r#"
import assert from "node:assert/strict";
import path from "node:path";

assert.equal(path.win32.normalize("test/../C:/Windows"), ".\\C:\\Windows");
assert.equal(path.win32.normalize("a\\..\\C:\\Windows\\System32"), ".\\C:\\Windows\\System32");
assert.equal(path.win32.join("./upload", "/../C:/Windows"), ".\\C:\\Windows");
assert.equal(path.win32.normalize("C:\\Windows"), "C:\\Windows");
assert.equal(path.win32.normalize("a\\b"), "a\\b");
assert.equal(path.win32.join("C:", "foo"), "C:\\foo");
assert.equal(path.win32.join("C:", "\\foo"), "C:\\foo");
assert.equal(path.win32.join("C:", "/foo/bar"), "C:\\foo\\bar");
assert.equal(path.win32.join("C:", ".."), "C:\\");
assert.equal(path.win32.join("C:", ".", "foo"), "C:\\foo");
assert.equal(path.win32.join("C:", ""), "C:.");
assert.equal(path.win32.normalize("C:foo"), "C:foo");
"#;
    run_js(script).expect("path win32 CVE regression");
}
