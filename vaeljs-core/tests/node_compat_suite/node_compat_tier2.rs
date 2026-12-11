//! V8 integration tests for all 14 Tier 2 `node:*` compatibility modules:
//! `node:net`, `node:tls`, `node:http`, `node:https`, `node:dns`, `node:dns/promises`,
//! `node:tty`, `node:readline`, `node:readline/promises`, `node:async_hooks`,
//! `node:diagnostics_channel`, `node:perf_hooks`, `node:module`, and `node:console`.

use std::fs;
use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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

fn encode_dns_name(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() {
            continue;
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out
}

fn spawn_mock_dns_server() -> (u16, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let sock = UdpSocket::bind("127.0.0.1:0").expect("bind mock dns udp");
    sock.set_read_timeout(Some(Duration::from_millis(50)))
        .expect("set read timeout");
    let port = sock.local_addr().expect("local addr").port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    let handle = std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        while !stop_flag.load(Ordering::Relaxed) {
            let Ok((len, peer)) = sock.recv_from(&mut buf) else {
                continue;
            };
            if len < 17 {
                continue;
            }
            let req = &buf[..len];
            // Walk QNAME to find QTYPE/QCLASS.
            let mut idx = 12;
            while idx < len {
                let l = req[idx] as usize;
                idx += 1;
                if l == 0 {
                    break;
                }
                idx += l;
            }
            if idx + 4 > len {
                continue;
            }
            let qtype = u16::from_be_bytes([req[idx], req[idx + 1]]);
            let qend = idx + 4;

            let mut resp = Vec::with_capacity(256);
            resp.extend_from_slice(&req[0..2]); // TXID
            resp.extend_from_slice(&[0x85, 0x80]); // QR=1, AA=1, RD=1, RA=1
            resp.extend_from_slice(&[0x00, 0x01]); // QDCOUNT=1
            resp.extend_from_slice(&[0x00, 0x01]); // ANCOUNT=1
            resp.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // NSCOUNT=0, ARCOUNT=0
            resp.extend_from_slice(&req[12..qend]);

            // Answer RR: pointer to offset 12 (0xC00C)
            resp.extend_from_slice(&[0xC0, 0x0C]);
            resp.extend_from_slice(&qtype.to_be_bytes());
            resp.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
            resp.extend_from_slice(&60u32.to_be_bytes()); // TTL 60

            let rdata: Vec<u8> = match qtype {
                1 => vec![127, 0, 0, 42],                                   // A
                28 => vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], // AAAA (::1)
                16 => {
                    // TXT
                    let txt = b"v=spf1 ~all";
                    let mut v = vec![txt.len() as u8];
                    v.extend_from_slice(txt);
                    v
                }
                15 => {
                    // MX
                    let mut v = vec![0x00, 0x0A]; // priority 10
                    v.extend_from_slice(&encode_dns_name("mail.example.test"));
                    v
                }
                5 => encode_dns_name("target.example.test"), // CNAME
                12 => encode_dns_name("ptr.example.test"),   // PTR
                33 => {
                    // SRV: priority=1, weight=5, port=8443, target=svc.example.test
                    let mut v = Vec::new();
                    v.extend_from_slice(&1u16.to_be_bytes());
                    v.extend_from_slice(&5u16.to_be_bytes());
                    v.extend_from_slice(&8443u16.to_be_bytes());
                    v.extend_from_slice(&encode_dns_name("svc.example.test"));
                    v
                }
                _ => continue,
            };

            resp.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
            resp.extend_from_slice(&rdata);
            let _ = sock.send_to(&resp, peer);
        }
    });

    (port, stop, handle)
}

#[test]
fn v8_node_net_tcp_unix_and_ip_helpers() {
    let dir = tempfile::tempdir().expect("temp dir");
    let unix_path_js =
        serde_json::to_string(&dir.path().join("echo.sock").to_string_lossy().into_owned())
            .expect("serialize path");

    let script = format!(
        r#"
import assert from "node:assert/strict";
import net from "node:net";

assert.equal(net.isIP("127.0.0.1"), 4);
assert.equal(net.isIP("::1"), 6);
assert.equal(net.isIP("not-an-ip"), 0);
assert.equal(net.isIPv4("10.0.0.1"), true);
assert.equal(net.isIPv6("::1"), true);

const sa = new net.SocketAddress({{ address: "127.0.0.1", port: 8080, family: "ipv4" }});
assert.equal(sa.address, "127.0.0.1");
assert.equal(sa.port, 8080);

const bl = new net.BlockList();
bl.addAddress("192.0.2.1");
bl.addSubnet("10.0.0.0", 8, "ipv4");
bl.addRange("198.51.100.10", "198.51.100.20", "ipv4");
assert.equal(bl.check("192.0.2.1"), true);
assert.equal(bl.check("10.20.30.40"), true);
assert.equal(bl.check("198.51.100.15"), true);
assert.equal(bl.check("8.8.8.8"), false);

// Loopback TCP echo server + client + SAB rejection
await new Promise((resolve, reject) => {{
    const server = net.createServer((sock) => {{
        sock.setNoDelay(true);
        sock.setKeepAlive(true, 1000);
        sock.on("data", (chunk) => {{
            sock.write("echo:" + chunk.toString("utf8"));
        }});
        sock.on("end", () => sock.end());
    }});
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {{
        const addr = server.address();
        assert.ok(addr && addr.port > 0);
        const client = net.connect({{ host: "127.0.0.1", port: addr.port }}, () => {{
            client.write("ping-tcp");
        }});
        let received = "";
        client.on("data", (chunk) => {{
            received += chunk.toString("utf8");
            if (received === "echo:ping-tcp") {{
                client.end();
            }}
        }});
        client.on("close", async () => {{
            // Also verify SharedArrayBuffer write is rejected
            await new Promise((ok, fail) => {{
                const sabClient = net.connect({{ host: "127.0.0.1", port: addr.port }}, () => {{
                    let sawErr = null;
                    sabClient.on("error", (err) => {{
                        sawErr = err;
                        sabClient.destroy();
                    }});
                    sabClient.on("close", () => {{
                        try {{
                            assert.match(String(sawErr), /SharedArrayBuffer/);
                            ok();
                        }} catch (e) {{
                            fail(e);
                        }}
                    }});
                    sabClient.write(new Uint8Array(new SharedArrayBuffer(4)), (err) => {{
                        if (!sawErr) sawErr = err;
                        sabClient.destroy();
                    }});
                }});
            }});
            server.close(() => resolve());
        }});
        client.on("error", reject);
    }});
}});

if ({is_unix}) {{
    await new Promise((resolve, reject) => {{
        const sockPath = {unix_path_js};
        const unixServer = net.createServer((sock) => {{
            sock.on("data", (chunk) => sock.end("unix:" + chunk.toString("utf8")));
            sock.on("end", () => {{ if (!sock.writableEnded) sock.end(); }});
        }});
        unixServer.on("error", reject);
        unixServer.listen(sockPath, () => {{
            const client = net.connect(sockPath, () => {{
                client.write("hello");
            }});
            let out = "";
            client.on("data", (d) => {{ out += d.toString("utf8"); }});
            client.on("end", () => {{
                assert.equal(out, "unix:hello");
                client.end();
            }});
            client.on("close", () => {{
                unixServer.close(() => resolve());
            }});
            client.on("error", reject);
        }});
    }});
}}
"#,
        is_unix = cfg!(unix),
        unix_path_js = unix_path_js,
    );

    assert_eq!(run_js(&script).expect("tcp/unix net test"), None);
}

#[test]
fn v8_node_net_socket_eof_matches_node_half_close() {
    let script = r#"
import assert from "node:assert/strict";
import net from "node:net";
import timers from "node:timers";

function wait(ms) {
    return new Promise((resolve) => {
        timers.setTimeout(resolve, ms);
    });
}

function withTimeout(promise, ms, label) {
    return new Promise((resolve, reject) => {
        const timer = timers.setTimeout(() => reject(new Error(label)), ms);
        promise.then(
            (value) => {
                timers.clearTimeout(timer);
                resolve(value);
            },
            (err) => {
                timers.clearTimeout(timer);
                reject(err);
            },
        );
    });
}

function track(socket) {
    const rec = { ends: 0, finishes: 0, closes: 0 };
    socket.on("end", () => {
        rec.ends += 1;
    });
    socket.on("finish", () => {
        rec.finishes += 1;
    });
    socket.on("close", () => {
        rec.closes += 1;
    });
    return rec;
}

function listen(opts, onConnection) {
    return new Promise((resolve, reject) => {
        const server = net.createServer(opts, onConnection);
        server.on("error", reject);
        server.listen(0, "127.0.0.1", () => resolve(server));
    });
}

async function closeServer(server) {
    if (server.listening) {
        await new Promise((resolve) => server.close(resolve));
    }
}

// 1. Empty EOF, readableFlowing === null, allowHalfOpen false.
// Listeners attached in the connect callback (same turn as connect, before
// the read promise observes FIN) must still see end/finish/close once.
{
    const server = await listen({}, (sock) => {
        sock.end();
    });
    try {
        const result = await withTimeout(new Promise((resolve, reject) => {
            const c = net.connect({ host: "127.0.0.1", port: server.address().port });
            const rec = track(c);
            c.on("error", reject);
            c.on("connect", () => {
                assert.equal(c.readableFlowing, null);
                assert.equal(typeof c.read, "function");
                assert.equal(typeof c.resume, "function");
            });
            c.on("close", () => {
                resolve({
                    rec,
                    writableEnded: c.writableEnded,
                    destroyed: c.destroyed,
                    readableEnded: c.readableEnded,
                });
            });
        }), 2000, "empty EOF did not close");
        assert.equal(result.rec.ends, 1);
        assert.equal(result.rec.finishes, 1);
        assert.equal(result.rec.closes, 1);
        assert.equal(result.writableEnded, true);
        assert.equal(result.destroyed, true);
        assert.equal(result.readableEnded, true);
    } finally {
        await closeServer(server);
    }
}

// 2. Empty EOF, allowHalfOpen true: end, but do not finish or close.
{
    const server = await listen({}, (sock) => {
        sock.end();
    });
    try {
        const c = net.connect({
            host: "127.0.0.1",
            port: server.address().port,
            allowHalfOpen: true,
        });
        const rec = track(c);
        await withTimeout(new Promise((resolve, reject) => {
            c.on("error", reject);
            c.on("end", () => resolve());
        }), 2000, "allowHalfOpen EOF did not end");
        await wait(50);
        assert.equal(rec.ends, 1);
        assert.equal(rec.finishes, 0);
        assert.equal(rec.closes, 0);
        assert.equal(c.writableEnded, false);
        assert.equal(c.destroyed, false);
        assert.equal(c.readableEnded, true);
        c.destroy();
        await withTimeout(new Promise((resolve) => c.on("close", resolve)), 2000, "half-open destroy did not close");
        assert.equal(rec.ends, 1);
    } finally {
        await closeServer(server);
    }
}

// 3a. Explicit pause, no `readable` listener: defer end until read().
{
    let markFinished;
    const serverFinished = new Promise((resolve) => {
        markFinished = resolve;
    });
    const server = await listen({}, (sock) => {
        sock.on("finish", () => markFinished());
        sock.end();
    });
    try {
        const c = net.connect({ host: "127.0.0.1", port: server.address().port });
        c.pause();
        const rec = track(c);
        await withTimeout(new Promise((resolve, reject) => {
            c.on("error", reject);
            c.on("connect", () => resolve());
        }), 2000, "paused EOF did not connect");
        await withTimeout(serverFinished, 2000, "paused EOF server did not finish");
        await wait(50);
        assert.equal(c.readableFlowing, false);
        assert.equal(c.listenerCount("readable"), 0);
        assert.equal(rec.ends, 0);
        assert.equal(rec.finishes, 0);
        assert.equal(rec.closes, 0);
        assert.equal(c.destroyed, false);
        assert.equal(c.readableEnded, false);
        assert.equal(c.writableEnded, false);
        assert.equal(c.read(), null);
        await withTimeout(new Promise((resolve, reject) => {
            c.on("error", reject);
            c.on("close", () => resolve());
        }), 2000, "paused EOF did not close after read()");
        assert.equal(rec.ends, 1);
        assert.equal(rec.finishes, 1);
        assert.equal(rec.closes, 1);
        assert.equal(c.writableEnded, true);
        assert.equal(c.destroyed, true);
        assert.equal(c.readableEnded, true);
        c.read();
        c.resume();
        await wait(20);
        assert.equal(rec.ends, 1);
    } finally {
        await closeServer(server);
    }
}

// 3b. Explicit pause, no `readable` listener: resume() also ends once.
{
    let markFinished;
    const serverFinished = new Promise((resolve) => {
        markFinished = resolve;
    });
    const server = await listen({}, (sock) => {
        sock.on("finish", () => markFinished());
        sock.end();
    });
    try {
        const c = net.connect({ host: "127.0.0.1", port: server.address().port });
        c.pause();
        const rec = track(c);
        await withTimeout(new Promise((resolve, reject) => {
            c.on("error", reject);
            c.on("connect", () => resolve());
        }), 2000, "paused resume EOF did not connect");
        await withTimeout(serverFinished, 2000, "paused resume EOF server did not finish");
        await wait(50);
        assert.equal(rec.ends, 0);
        assert.equal(rec.finishes, 0);
        assert.equal(rec.closes, 0);
        assert.equal(c.destroyed, false);
        c.resume();
        await withTimeout(new Promise((resolve, reject) => {
            c.on("error", reject);
            c.on("close", () => resolve());
        }), 2000, "paused EOF did not close after resume()");
        assert.equal(rec.ends, 1);
        assert.equal(rec.finishes, 1);
        assert.equal(rec.closes, 1);
        assert.equal(c.writableEnded, true);
        assert.equal(c.destroyed, true);
        assert.equal(c.readableEnded, true);
        c.read();
        c.resume();
        await wait(20);
        assert.equal(rec.ends, 1);
    } finally {
        await closeServer(server);
    }
}

// 3c. Explicit pause WITH a `readable` listener: inside the listener `end`
// has not fired; after it returns, end/finish/close happen without read().
{
    const server = await listen({}, (sock) => {
        sock.end();
    });
    try {
        const c = net.connect({ host: "127.0.0.1", port: server.address().port });
        c.pause();
        const rec = track(c);
        let insideEnds = -1;
        await withTimeout(new Promise((resolve, reject) => {
            c.on("error", reject);
            c.on("readable", () => {
                insideEnds = rec.ends;
                resolve();
            });
        }), 2000, "paused EOF did not become readable");
        assert.equal(insideEnds, 0);
        assert.equal(c.readableFlowing, false);
        assert.equal(rec.ends, 1);
        assert.equal(c.readableEnded, true);
        if (rec.closes === 0) {
            await withTimeout(new Promise((resolve, reject) => {
                c.on("error", reject);
                c.on("close", () => resolve());
            }), 2000, "paused readable EOF did not close");
        }
        assert.equal(rec.ends, 1);
        assert.equal(rec.finishes, 1);
        assert.equal(rec.closes, 1);
        assert.equal(c.writableEnded, true);
        assert.equal(c.destroyed, true);
        assert.equal(c.readableEnded, true);
        c.read();
        c.resume();
        await wait(20);
        assert.equal(rec.ends, 1);
    } finally {
        await closeServer(server);
    }
}

// 4. Data + EOF, flowing === null, waits until the buffer is drained.
{
    const server = await listen({}, (sock) => {
        sock.end("hi");
    });
    try {
        const c = net.connect({ host: "127.0.0.1", port: server.address().port });
        const rec = track(c);
        const started = Date.now();
        while (c.readableLength === 0) {
            if (Date.now() - started > 2000) {
                throw new Error("data + EOF did not buffer");
            }
            await wait(10);
        }
        await wait(50);
        assert.equal(c.readableFlowing, null);
        assert.equal(c.readableLength > 0, true);
        assert.equal(rec.ends, 0);
        assert.equal(rec.finishes, 0);
        assert.equal(rec.closes, 0);
        assert.equal(c.destroyed, false);
        assert.equal(c.readableEnded, false);
        const chunk = c.read();
        assert.equal(chunk.toString("utf8"), "hi");
        await withTimeout(new Promise((resolve, reject) => {
            c.on("error", reject);
            c.on("close", resolve);
        }), 2000, "data + EOF did not close after drain");
        assert.equal(rec.ends, 1);
        assert.equal(rec.finishes, 1);
        assert.equal(rec.closes, 1);
        assert.equal(c.writableEnded, true);
        assert.equal(c.destroyed, true);
        assert.equal(c.readableEnded, true);
        c.read();
        await wait(20);
        assert.equal(rec.ends, 1);
    } finally {
        await closeServer(server);
    }
}
"#;

    assert_eq!(run_js(script).expect("net socket eof"), None);
}

#[test]
fn v8_node_tls_loopback_fail_closed_and_custom_ca() {
    let (cert_pem, key_pem) = generate_localhost_cert();
    let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
    let key_js = serde_json::to_string(&key_pem).expect("key json");

    let script = format!(
        r#"
import assert from "node:assert/strict";
import tls from "node:tls";
import {{ Buffer }} from "node:buffer";

assert.ok(Array.isArray(tls.rootCertificates));
assert.ok(tls.rootCertificates.length > 50);
assert.ok(tls.rootCertificates[0].includes("BEGIN CERTIFICATE"));

const certPem = {cert_js};
const keyPem = {key_js};

await new Promise((resolve, reject) => {{
    // Pass cert/key as Buffer to exercise PEM normalization
    const server = tls.createServer({{
        key: Buffer.from(keyPem, "utf8"),
        cert: Buffer.from(certPem, "utf8"),
    }}, (sock) => {{
        sock.on("error", () => {{}});
        sock.on("data", (chunk) => {{
            sock.write("tls:" + chunk.toString("utf8"));
            sock.end();
        }});
        sock.on("end", () => {{
            if (!sock.writableEnded) sock.end();
        }});
    }});
    server.on("error", reject);
    server.listen(0, "127.0.0.1", async () => {{
        const {{ port }} = server.address();
        try {{
            // 1. Valid custom CA + localhost SNI succeeds
            await new Promise((ok, fail) => {{
                const client = tls.connect({{
                    host: "127.0.0.1",
                    port,
                    servername: "localhost",
                    ca: Buffer.from(certPem, "utf8"),
                }}, () => {{
                    const peer = client.getPeerCertificate();
                    assert.ok(peer && typeof peer.fingerprint256 === "string");
                    assert.ok(typeof client.getProtocol() === "string");
                    client.write("secret-msg");
                }});
                let out = "";
                client.on("data", (d) => {{ out += d.toString("utf8"); }});
                client.on("end", () => {{
                    assert.equal(out, "tls:secret-msg");
                    client.end();
                }});
                client.on("close", () => ok());
                client.on("error", fail);
            }});

            // 2. Missing custom CA fails closed
            await new Promise((ok, fail) => {{
                const bad = tls.connect({{
                    host: "127.0.0.1",
                    port,
                    servername: "localhost",
                }}, () => fail(new Error("expected untrusted self-signed cert to be rejected")));
                bad.on("error", () => ok());
            }});

            // 3. Custom checkServerIdentity mismatch fails closed
            await new Promise((ok, fail) => {{
                const mismatch = tls.connect({{
                    host: "127.0.0.1",
                    port,
                    servername: "localhost",
                    ca: certPem,
                    checkServerIdentity: () => new Error("ERR_TLS_CERT_ALTNAME_INVALID"),
                }}, () => fail(new Error("expected checkServerIdentity to fail connection")));
                mismatch.on("error", () => ok());
            }});

            server.close(() => resolve());
        }} catch (err) {{
            server.close(() => reject(err));
        }}
    }});
}});
"#
    );

    assert_eq!(run_js(&script).expect("tls loopback test"), None);
}

#[test]
fn v8_node_http_and_https_loopback_and_header_validation() {
    let (cert_pem, key_pem) = generate_localhost_cert();
    let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
    let key_js = serde_json::to_string(&key_pem).expect("key json");

    let script = format!(
        r#"
import assert from "node:assert/strict";
import http from "node:http";
import https from "node:https";

assert.ok(Array.isArray(http.METHODS) && http.METHODS.includes("GET"));
assert.equal(http.STATUS_CODES[200], "OK");
assert.throws(() => http.validateHeaderName("Bad\r\nHeader"));
assert.throws(() => http.validateHeaderValue("x-test", "ok\r\nEvil: 1"));

await new Promise((resolve, reject) => {{
    const server = http.createServer((req, res) => {{
        const chunks = [];
        req.on("data", (c) => chunks.push(c));
        req.on("end", () => {{
            const body = chunks.map((b) => b.toString("utf8")).join("");
            res.writeHead(201, {{ "content-type": "application/json", "x-echo": "yes" }});
            res.end(JSON.stringify({{ method: req.method, url: req.url, body }}));
        }});
    }});
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {{
        const {{ port }} = server.address();
        const req = http.request({{
            host: "127.0.0.1",
            port,
            path: "/items?q=1",
            method: "POST",
            headers: {{ "content-type": "text/plain" }},
        }}, (res) => {{
            assert.equal(res.statusCode, 201);
            assert.equal(res.headers["x-echo"], "yes");
            let data = "";
            res.on("data", (d) => {{ data += d.toString("utf8"); }});
            res.on("end", () => {{
                const parsed = JSON.parse(data);
                assert.equal(parsed.method, "POST");
                assert.equal(parsed.url, "/items?q=1");
                assert.equal(parsed.body, "payload-body");
                server.close(() => resolve());
            }});
        }});
        req.on("error", reject);
        req.end("payload-body");
    }});
}});

const certPem = {cert_js};
const keyPem = {key_js};

await new Promise((resolve, reject) => {{
    const server = https.createServer({{ key: keyPem, cert: certPem }}, (req, res) => {{
        res.writeHead(200, {{ "content-type": "text/plain" }});
        res.end("https-ok:" + req.url);
    }});
    server.on("error", reject);
    server.listen(0, "127.0.0.1", async () => {{
        const {{ port }} = server.address();
        try {{
            await new Promise((ok, fail) => {{
                https.get({{
                    host: "127.0.0.1",
                    port,
                    path: "/secure",
                    servername: "localhost",
                    ca: certPem,
                }}, (res) => {{
                    assert.equal(res.statusCode, 200);
                    let body = "";
                    res.on("data", (c) => {{ body += c.toString("utf8"); }});
                    res.on("end", () => {{
                        assert.equal(body, "https-ok:/secure");
                        ok();
                    }});
                }}).on("error", fail);
            }});

            // Without CA, https.get fails closed
            await new Promise((ok, fail) => {{
                https.get({{
                    host: "127.0.0.1",
                    port,
                    path: "/fail",
                    servername: "localhost",
                }}, () => fail(new Error("expected https without ca to reject")))
                    .on("error", () => ok());
            }});

            server.close(() => resolve());
        }} catch (err) {{
            server.close(() => reject(err));
        }}
    }});
}});
"#
    );

    assert_eq!(run_js(&script).expect("http/https loopback test"), None);
}

#[test]
fn v8_node_dns_lookup_and_udp_resolver() {
    let (port, stop, handle) = spawn_mock_dns_server();
    let script = format!(
        r#"
import assert from "node:assert/strict";
import dns from "node:dns";
import dnsPromises from "node:dns/promises";

assert.equal(dns.promises, dnsPromises);
assert.equal(dnsPromises.promises, dnsPromises);
assert.ok(Array.isArray(dns.getServers()));

const looked = await dnsPromises.lookup("localhost");
assert.ok(looked.address === "127.0.0.1" || looked.address === "::1");
assert.ok(looked.family === 4 || looked.family === 6);

const svc = await dnsPromises.lookupService("127.0.0.1", 80);
assert.equal(svc.service, "http");
assert.ok(typeof svc.hostname === "string" && svc.hostname.length > 0);

const resolver = new dnsPromises.Resolver();
resolver.setServers(["127.0.0.1:{port}"]);

assert.deepEqual(await resolver.resolve4("example.test"), ["127.0.0.42"]);
assert.deepEqual(await resolver.resolve6("example.test"), ["::1"]);
assert.deepEqual(await resolver.resolveTxt("example.test"), [["v=spf1 ~all"]]);
assert.deepEqual(await resolver.resolveMx("example.test"), [
    {{ priority: 10, exchange: "mail.example.test" }},
]);
assert.deepEqual(await resolver.resolveCname("example.test"), ["target.example.test"]);
assert.deepEqual(await resolver.resolveSrv("example.test"), [
    {{ priority: 1, weight: 5, port: 8443, name: "svc.example.test" }},
]);
assert.deepEqual(await resolver.reverse("127.0.0.1"), ["ptr.example.test"]);

await new Promise((resolve, reject) => {{
    const cbResolver = new dns.Resolver();
    cbResolver.setServers(["127.0.0.1:{port}"]);
    cbResolver.resolve4("example.test", (err, addrs) => {{
        if (err) return reject(err);
        assert.deepEqual(addrs, ["127.0.0.42"]);
        resolve();
    }});
}});
"#
    );

    let res = run_js(&script);
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    assert_eq!(res.expect("dns resolver test"), None);
}

#[test]
fn v8_node_async_hooks_als_propagation_across_async_timers_nexttick() {
    let script = r#"
import assert from "node:assert/strict";
import {
    AsyncLocalStorage,
    AsyncResource,
    executionAsyncId,
    triggerAsyncId,
} from "node:async_hooks";
import process from "node:process";
import timers from "node:timers";

const als = new AsyncLocalStorage();
assert.equal(als.getStore(), undefined);

const syncVal = als.run({ id: "sync" }, () => {
    assert.equal(als.getStore().id, "sync");
    return als.exit(() => {
        assert.equal(als.getStore(), undefined);
        return "exited";
    });
});
assert.equal(syncVal, "exited");
assert.equal(als.getStore(), undefined);

// Async/await + Promise.then + concurrent Promise.all isolation
async function worker(label, delayMs) {
    return als.run({ label }, async () => {
        assert.equal(als.getStore().label, label);
        await new Promise((r) => timers.setTimeout(r, delayMs));
        assert.equal(als.getStore().label, label);
        const chained = await Promise.resolve().then(() => als.getStore().label);
        assert.equal(chained, label);
        await new Promise((r) => process.nextTick(r));
        assert.equal(als.getStore().label, label);
        await new Promise((r) => timers.setImmediate(r));
        assert.equal(als.getStore().label, label);
        return als.getStore().label;
    });
}

const results = await Promise.all([worker("req-A", 15), worker("req-B", 5)]);
assert.deepEqual(results, ["req-A", "req-B"]);
assert.equal(als.getStore(), undefined);

// AsyncResource preserves context explicitly across runInAsyncScope
const res = als.run({ tag: "resource" }, () => new AsyncResource("CustomJob"));
assert.equal(als.getStore(), undefined);
const insideRes = res.runInAsyncScope(() => {
    assert.ok(executionAsyncId() > 0);
    assert.ok(triggerAsyncId() >= 0);
    return als.getStore()?.tag;
});
assert.equal(insideRes, "resource");
res.emitDestroy();
"#;

    assert_eq!(run_js(script).expect("async_hooks test"), None);
}

#[test]
fn v8_node_async_hooks_als_propagates_across_http_net_and_microtask() {
    let script = r#"
import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import http from "node:http";
import net from "node:net";
import { PassThrough } from "node:stream";
import process from "node:process";

const als = new AsyncLocalStorage();

const micro = await new Promise((resolve, reject) => {
    als.run({ id: "micro" }, () => {
        const stream = new PassThrough();
        stream.on("error", () => {});
        stream.on("close", () => resolve(als.getStore()?.id ?? "missing"));
        stream.destroy();
        process.nextTick(() => {
            if (stream.closed) return;
            reject(new Error("close was not scheduled"));
        });
    });
});
assert.equal(micro, "micro");

await new Promise((resolve, reject) => {
    const server = http.createServer((_req, res) => {
        res.writeHead(200, { "content-length": "2" });
        res.end("ok");
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
        const { port } = server.address();
        als.run({ id: "http" }, () => {
            const req = http.get({ hostname: "127.0.0.1", port, path: "/" }, (res) => {
                const chunks = [];
                res.on("data", (chunk) => chunks.push(chunk));
                res.on("end", () => {
                    try {
                        assert.equal(als.getStore()?.id, "http");
                        server.close(() => resolve());
                    } catch (err) {
                        server.close(() => reject(err));
                    }
                });
            });
            req.on("error", reject);
        });
    });
});

await new Promise((resolve, reject) => {
    const server = net.createServer((socket) => {
        socket.end("ok");
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        als.run({ id: "net" }, () => {
            const client = net.connect({ host: "127.0.0.1", port: addr.port }, () => {
                try {
                    assert.equal(als.getStore()?.id, "net");
                    client.end();
                } catch (err) {
                    client.destroy();
                    server.close(() => reject(err));
                }
            });
            // `socket.end("ok")` buffers a chunk. Paused mode will not emit
            // `end`/`close` until that chunk is consumed (same as Node).
            let received = "";
            client.on("data", (chunk) => {
                try {
                    assert.equal(als.getStore()?.id, "net");
                    received += chunk.toString("utf8");
                } catch (err) {
                    client.destroy();
                    server.close(() => reject(err));
                }
            });
            client.on("end", () => {
                try {
                    assert.equal(als.getStore()?.id, "net");
                    assert.equal(received, "ok");
                } catch (err) {
                    client.destroy();
                    server.close(() => reject(err));
                }
            });
            client.on("close", () => {
                try {
                    assert.equal(als.getStore()?.id, "net");
                    assert.equal(received, "ok");
                    server.close(() => resolve());
                } catch (err) {
                    server.close(() => reject(err));
                }
            });
            client.on("error", reject);
        });
    });
});
"#;

    assert_eq!(run_js(script).expect("als http/net/microtask test"), None);
}

#[test]
fn v8_node_http_als_propagation_and_net_als_propagation_enter_with_does_not_leak() {
    let script = r#"
import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import http from "node:http";
import net from "node:net";

const als = new AsyncLocalStorage();

function onceNet(port) {
    return new Promise((resolve, reject) => {
        const client = net.connect({ host: "127.0.0.1", port }, () => {
            client.end();
        });
        let received = "";
        client.on("data", (chunk) => {
            received += chunk.toString("utf8");
        });
        client.on("error", reject);
        client.on("end", () => {
            try {
                assert.equal(received, "ok");
            } catch (err) {
                client.destroy();
                reject(err);
            }
        });
        client.on("close", () => {
            try {
                assert.equal(received, "ok");
                resolve();
            } catch (err) {
                reject(err);
            }
        });
    });
}

function onceHttp(port) {
    return new Promise((resolve, reject) => {
        const req = http.get({ hostname: "127.0.0.1", port, path: "/", agent: false }, (res) => {
            res.on("data", () => {});
            res.on("end", () => resolve());
            res.on("error", reject);
        });
        req.on("error", reject);
    });
}

await new Promise((resolve, reject) => {
    const seen = [];
    const server = net.createServer();
    server.on("connection", (socket) => {
        seen.push(als.getStore()?.leaked === true);
        als.enterWith({ leaked: true });
        socket.end("ok");
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
        const port = server.address().port;
        onceNet(port).then(() => onceNet(port)).then(() => {
            try {
                assert.deepEqual(seen, [false, false]);
                server.close(() => resolve());
            } catch (err) {
                server.close(() => reject(err));
            }
        }, (err) => server.close(() => reject(err)));
    });
});

await new Promise((resolve, reject) => {
    const seen = [];
    const server = http.createServer((_req, res) => {
        seen.push(als.getStore()?.leaked === true);
        als.enterWith({ leaked: true });
        res.writeHead(200, { "content-length": "2" });
        res.end("ok");
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
        const port = server.address().port;
        onceHttp(port).then(() => onceHttp(port)).then(() => {
            try {
                assert.deepEqual(seen, [false, false]);
                server.close(() => resolve());
            } catch (err) {
                server.close(() => reject(err));
            }
        }, (err) => server.close(() => reject(err)));
    });
});

await new Promise((resolve, reject) => {
    const seen = [];
    let server;
    als.run({ id: "create" }, () => {
        server = http.createServer((_req, res) => {
            seen.push(als.getStore()?.id ?? "none");
            res.writeHead(200, { "content-length": "2" });
            res.end("ok");
        });
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
        const port = server.address().port;
        onceHttp(port).then(() => {
            try {
                assert.deepEqual(seen, ["none"]);
                server.close(() => resolve());
            } catch (err) {
                server.close(() => reject(err));
            }
        }, (err) => server.close(() => reject(err)));
    });
});
"#;

    assert_eq!(
        run_js(script).expect("als enterWith must not leak across accepts"),
        None
    );
}

#[test]
fn v8_node_tier2_remaining_modules_and_zero_global_leakage() {
    let script = r#"
import assert from "node:assert/strict";
import {
    PerformanceObserver,
    constants as perfConstants,
    monitorEventLoopDelay,
    performance,
} from "node:perf_hooks";
import dc from "node:diagnostics_channel";
import tty from "node:tty";
import readline from "node:readline";
import readlinePromises from "node:readline/promises";
import nodeModule from "node:module";
import { Console } from "node:console";
import { PassThrough, Writable } from "node:stream";

// Zero ambient globalThis leakage
for (const forbidden of [
    "performance",
    "AsyncLocalStorage",
    "process",
    "Buffer",
    "setTimeout",
    "setImmediate",
]) {
    assert.equal(
        Object.prototype.hasOwnProperty.call(globalThis, forbidden),
        false,
        `globalThis.${forbidden} leaked`,
    );
}

// node:perf_hooks
assert.ok(typeof performance.now() === "number");
assert.ok(typeof perfConstants === "object");
const observed = [];
const obs = new PerformanceObserver((list) => {
    for (const e of list.getEntries()) observed.push(e.name);
});
obs.observe({ entryTypes: ["mark", "measure"] });
performance.mark("t-start");
performance.mark("t-end");
const m = performance.measure("t-span", "t-start", "t-end");
assert.equal(m.name, "t-span");
await Promise.resolve();
assert.ok(observed.includes("t-start") && observed.includes("t-span"));
obs.disconnect();
const eld = monitorEventLoopDelay();
eld.enable();
eld.disable();

// node:diagnostics_channel
const ch = dc.channel("vael:test-ch");
assert.equal(ch.hasSubscribers, false);
const seen = [];
const onMsg = (msg) => seen.push(msg);
dc.subscribe("vael:test-ch", onMsg);
assert.equal(dc.hasSubscribers("vael:test-ch"), true);
ch.publish({ ok: 1 });
assert.deepEqual(seen, [{ ok: 1 }]);
dc.unsubscribe("vael:test-ch", onMsg);
assert.equal(dc.hasSubscribers("vael:test-ch"), false);

// node:tty
assert.equal(tty.isatty(-1), false);
assert.equal(typeof tty.ReadStream, "function");
assert.equal(typeof tty.WriteStream, "function");

// node:readline & node:readline/promises
const input1 = new PassThrough();
const rl = readline.createInterface({ input: input1 });
const lines = [];
rl.on("line", (line) => lines.push(line));
input1.write("alpha\nbeta\n");
input1.end();
await new Promise((r) => rl.once("close", r));
assert.deepEqual(lines, ["alpha", "beta"]);

const input2 = new PassThrough();
const output2 = new PassThrough();
const rlp = readlinePromises.createInterface({ input: input2, output: output2 });
const qPromise = rlp.question("Prompt? ");
input2.write("answer-42\n");
assert.equal(await qPromise, "answer-42");
rlp.close();

// node:module
assert.equal(nodeModule.builtinModules.length, 42);
assert.equal(nodeModule.isBuiltin("node:net"), true);
assert.equal(nodeModule.isBuiltin("net"), true);
assert.equal(nodeModule.isBuiltin("vael:fs"), false);
assert.equal(typeof nodeModule.createRequire, "function");
assert.equal(typeof nodeModule.syncBuiltinESMExports, "function");

// node:console
const logged = [];
const sink = new Writable({
    write(chunk, _enc, cb) {
        logged.push(chunk.toString("utf8"));
        cb();
    },
});
const c = new Console({ stdout: sink, stderr: sink });
c.log("hello", 123);
assert.ok(logged.join("").includes("hello 123"));
"#;

    assert_eq!(run_js(script).expect("remaining tier2 test"), None);
}

#[test]
fn http_smuggling_and_res_resume_and_proto_security() {
    let script = r#"
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import http from "node:http";
import net from "node:net";

// 1. Server rejects TE+CL, hex CL, invalid TE, and isolates __proto__ in headersDistinct.
let receivedHeaders = null;
let receivedDistinct = null;
const server = http.createServer((req, res) => {
    receivedHeaders = req.headers;
    receivedDistinct = req.headersDistinct;
    req.resume();
    req.on("end", () => {
        res.writeHead(200, "OK", { "Content-Type": "text/plain" });
        res.end("pong");
    });
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;

async function sendRaw(rawReq) {
    return await new Promise((resolve, reject) => {
        const sock = net.connect(port, "127.0.0.1");
        const chunks = [];
        sock.on("connect", () => sock.write(rawReq));
        sock.on("data", (d) => chunks.push(d));
        sock.on("end", () => {
            sock.end();
            resolve(Buffer.concat(chunks).toString("utf8"));
        });
        sock.on("error", reject);
    });
}

// TE + CL -> 400 Bad Request + connection closed
const teClResp = await sendRaw(
    "POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n"
);
assert.ok(teClResp.startsWith("HTTP/1.1 400 "));

// Hex Content-Length -> 400
const hexClResp = await sendRaw(
    "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0x10\r\n\r\n"
);
assert.ok(hexClResp.startsWith("HTTP/1.1 400 "));

// Substring xchunked -> 400
const badTeResp = await sendRaw(
    "POST / HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: xchunked\r\n\r\n"
);
assert.ok(badTeResp.startsWith("HTTP/1.1 400 "));

// __proto__ header must not pollute Object.prototype or break headersDistinct
const protoResp = await sendRaw(
    "GET / HTTP/1.1\r\nHost: localhost\r\n__proto__: polluted\r\nConnection: close\r\n\r\n"
);
assert.ok(protoResp.startsWith("HTTP/1.1 200 "));
assert.equal(({}).polluted, undefined);
assert.equal(Object.getPrototypeOf(receivedHeaders), null);
assert.equal(Object.getPrototypeOf(receivedDistinct), null);
assert.deepEqual(receivedDistinct["__proto__"], ["polluted"]);

// 2. Client empty POST sends Content-Length: 0 and res.resume() drains to end!
const clientBody = await new Promise((resolve, reject) => {
    const req = http.request({ host: "127.0.0.1", port, path: "/", method: "POST" }, (res) => {
        let ended = false;
        res.resume();
        res.on("end", () => {
            ended = true;
            resolve(ended);
        });
    });
    req.on("error", reject);
    req.end();
});
assert.equal(clientBody, true);
assert.equal(receivedHeaders["content-length"], "0");

// 3. ClientRequest rejects CR/LF/space in path & ServerResponse rejects CR/LF statusMessage
assert.throws(
    () => http.request({ host: "127.0.0.1", port, path: "/bad path HTTP/1.1" }),
    { code: "ERR_INVALID_CHAR" },
);

http.globalAgent.destroy();
await new Promise((r) => server.close(r));
"#;
    assert_eq!(run_js(script).expect("http security test"), None);
}

#[test]
fn tls_mtls_fail_closed_and_dns_spoof_rejection() {
    // Build a tiny CA + server cert + client cert using rcgen.
    let ca_params = rcgen::CertificateParams::new(vec!["Test CA".to_owned()]).unwrap();
    let mut ca_params = ca_params;
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let ca_issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);

    let mut srv_params =
        rcgen::CertificateParams::new(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])
            .unwrap();
    srv_params.is_ca = rcgen::IsCa::NoCa;
    let srv_key = rcgen::KeyPair::generate().unwrap();
    let srv_cert = srv_params.signed_by(&srv_key, &ca_issuer).unwrap();

    let mut cli_params = rcgen::CertificateParams::new(vec!["client.local".to_owned()]).unwrap();
    cli_params.is_ca = rcgen::IsCa::NoCa;
    let cli_key = rcgen::KeyPair::generate().unwrap();
    let cli_cert = cli_params.signed_by(&cli_key, &ca_issuer).unwrap();

    // Also spawn a mock DNS server that sends a SPOOFED TXID + wrong QNAME before the real reply!
    let sock = UdpSocket::bind("127.0.0.1:0").expect("bind spoof dns");
    sock.set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let dns_port = sock.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let dns_handle = std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        while !stop_flag.load(Ordering::Relaxed) {
            let Ok((len, peer)) = sock.recv_from(&mut buf) else {
                continue;
            };
            if len < 17 {
                continue;
            }
            let req = &buf[..len];
            let mut idx = 12;
            while idx < len {
                let l = req[idx] as usize;
                idx += 1;
                if l == 0 {
                    break;
                }
                idx += l;
            }
            if idx + 4 > len {
                continue;
            }
            let qend = idx + 4;
            // Send wrong TXID packet first (must be discarded!)
            let mut spoof = Vec::new();
            spoof.extend_from_slice(&[req[0] ^ 0xff, req[1] ^ 0xff]);
            spoof.extend_from_slice(&[0x85, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00]);
            spoof.extend_from_slice(&req[12..qend]);
            spoof.extend_from_slice(&[
                0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, 1, 2, 3, 4,
            ]);
            let _ = sock.send_to(&spoof, peer);

            // Send valid matching response
            let mut good = Vec::new();
            good.extend_from_slice(&req[0..2]);
            good.extend_from_slice(&[0x85, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00]);
            good.extend_from_slice(&req[12..qend]);
            good.extend_from_slice(&[
                0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, 127, 0, 0,
                99,
            ]);
            let _ = sock.send_to(&good, peer);
        }
    });

    let script = format!(
        r#"
import assert from "node:assert/strict";
import {{ Buffer }} from "node:buffer";
import tls from "node:tls";
import dns from "node:dns/promises";

const ca = {ca:?};
const cert = {srv_cert:?};
const key = {srv_key:?};
const cliCert = {cli_cert:?};
const cliKey = {cli_key:?};

// 1. mTLS server rejects missing client cert when requestCert: true & rejectUnauthorized: true
const srv = tls.createServer({{
    cert,
    key,
    ca,
    requestCert: true,
    rejectUnauthorized: true,
}}, (socket) => {{
    socket.resume();
    socket.end("mtls-ok");
}});
await new Promise((r) => srv.listen(0, "127.0.0.1", r));
const port = srv.address().port;

await assert.rejects(async () => {{
    await new Promise((resolve, reject) => {{
        const c = tls.connect({{ host: "127.0.0.1", servername: "localhost", port, ca, rejectUnauthorized: true }}, () => {{
            c.on("data", () => resolve("unexpected"));
        }});
        c.on("error", reject);
        c.on("close", () => reject(new Error("closed without data")));
    }});
}});

// With valid client cert -> succeeds!
const okData = await new Promise((resolve, reject) => {{
    const c = tls.connect({{
        host: "127.0.0.1",
        servername: "localhost",
        port,
        ca,
        cert: cliCert,
        key: cliKey,
        rejectUnauthorized: true,
    }});
    const chunks = [];
    c.on("data", (d) => chunks.push(d));
    c.on("end", () => {{
        c.end();
        resolve(Buffer.concat(chunks).toString("utf8"));
    }});
    c.on("error", reject);
}});
assert.equal(okData, "mtls-ok");
await new Promise((r) => srv.close(r));

// 2. NUL byte in SAN/CN must fail checkServerIdentity
const nulErr = tls.checkServerIdentity("good.com", {{ subject: {{ CN: "good.com\0evil.com" }} }});
assert.ok(nulErr instanceof Error && nulErr.code === "ERR_TLS_CERT_ALTNAME_INVALID");

// 3. DNS must discard spoofed TXID (1.2.3.4) and return valid response (127.0.0.99)
const resolver = new dns.Resolver();
resolver.setServers(["127.0.0.1:{dns_port}"]);
const addrs = await resolver.resolve4("spoofcheck.example");
assert.deepEqual(addrs, ["127.0.0.99"]);
"#,
        ca = ca_cert.pem(),
        srv_cert = srv_cert.pem(),
        srv_key = srv_key.serialize_pem(),
        cli_cert = cli_cert.pem(),
        cli_key = cli_key.serialize_pem(),
        dns_port = dns_port,
    );

    let res = run_js(&script);
    stop.store(true, Ordering::Relaxed);
    let _ = dns_handle.join();
    assert_eq!(res.expect("mtls & dns spoof test"), None);
}

#[test]
fn https_agent_false_and_pem_collision_and_concurrent_tls_and_pipelining() {
    let (cert_pem, key_pem) = generate_localhost_cert();
    let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
    let key_js = serde_json::to_string(&key_pem).expect("key json");

    let script = format!(
        r#"
import assert from "node:assert/strict";
import {{ Buffer }} from "node:buffer";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import tls from "node:tls";
import {{ setTimeout as sleep }} from "node:timers/promises";

const certPem = {cert_js};
const keyPem = {key_js};

// 1. Distinct equal-length CA PEMs must NOT collide in HttpsAgent.getName().
const agent = new https.Agent();
const caA = "-----BEGIN CERTIFICATE-----\n" + "A".repeat(32) + "\n-----END CERTIFICATE-----\n";
const caB = "-----BEGIN CERTIFICATE-----\n" + "B".repeat(32) + "\n-----END CERTIFICATE-----\n";
assert.equal(caA.length, caB.length);
assert.notEqual(
    agent.getName({{ host: "example.com", port: 443, ca: caA }}),
    agent.getName({{ host: "example.com", port: 443, ca: caB }}),
);

// 2. https.request({{ agent: false }}) MUST dial TLS (fails against plaintext HTTP, succeeds against HTTPS).
const plainServer = net.createServer((s) => {{
    s.resume();
    s.once("data", () => s.end("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nplain"));
}});
await new Promise((r) => plainServer.listen(0, "127.0.0.1", r));
const plainPort = plainServer.address().port;

await assert.rejects(() => new Promise((resolve, reject) => {{
    const req = https.request({{ host: "127.0.0.1", port: plainPort, agent: false }}, (res) => {{
        resolve(res.statusCode);
    }});
    req.on("error", reject);
    req.end();
}}));
await new Promise((r) => plainServer.close(r));

const tlsHttpServer = https.createServer({{ key: keyPem, cert: certPem }}, (req, res) => {{
    res.end("tls-agent-false:" + req.url);
}});
await new Promise((r) => tlsHttpServer.listen(0, "127.0.0.1", r));
const tlsPort = tlsHttpServer.address().port;

const tlsBody = await new Promise((resolve, reject) => {{
    const req = https.request({{
        host: "127.0.0.1",
        port: tlsPort,
        servername: "localhost",
        ca: certPem,
        path: "/ok",
        agent: false,
    }}, (res) => {{
        const chunks = [];
        res.on("data", (d) => chunks.push(d));
        res.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    }});
    req.on("error", reject);
    req.end();
}});
assert.equal(tlsBody, "tls-agent-false:/ok");
await new Promise((r) => tlsHttpServer.close(r));

// 3. Inverted TLS versions (minVersion > maxVersion) must fail cleanly.
await assert.rejects(() => new Promise((resolve, reject) => {{
    const sock = tls.connect({{
        host: "127.0.0.1",
        port: tlsPort,
        minVersion: "TLSv1.3",
        maxVersion: "TLSv1.2",
    }}, () => resolve("unexpected"));
    sock.on("error", reject);
}}));

// 4. Stalled non-TLS TCP client on tls.Server must NOT block another TLS client.
const concServer = tls.createServer({{ key: keyPem, cert: certPem }}, (sock) => {{
    sock.resume();
    sock.end("conc-ok");
}});
concServer.on("tlsClientError", () => {{}});
await new Promise((r) => concServer.listen(0, "127.0.0.1", r));
const concPort = concServer.address().port;

const stalled = net.connect(concPort, "127.0.0.1");
await new Promise((r) => stalled.once("connect", r));

const concData = await new Promise((resolve, reject) => {{
    const c = tls.connect({{ host: "127.0.0.1", port: concPort, servername: "localhost", ca: certPem }});
    const chunks = [];
    c.on("data", (d) => chunks.push(d));
    c.on("end", () => {{
        c.end();
        resolve(Buffer.concat(chunks).toString("utf8"));
    }});
    c.on("error", reject);
}});
assert.equal(concData, "conc-ok");
stalled.destroy();
await new Promise((r) => concServer.close(r));

// 5. HTTP/1.1 async response pipelining gate (in-order responses) + DEL 0x7F path rejection.
assert.throws(
    () => http.request({{ host: "127.0.0.1", port: 80, path: "/bad\x7fpath" }}),
    {{ code: "ERR_INVALID_CHAR" }},
);

let reqNum = 0;
const pipeServer = http.createServer(async (req, res) => {{
    const n = ++reqNum;
    if (n === 1) await sleep(30);
    res.writeHead(200, {{ "content-type": "text/plain", "content-length": "2" }});
    res.end("r" + n);
}});
await new Promise((r) => pipeServer.listen(0, "127.0.0.1", r));
const pipePort = pipeServer.address().port;

const pipeRaw = await new Promise((resolve, reject) => {{
    const s = net.connect(pipePort, "127.0.0.1");
    const chunks = [];
    s.on("connect", () => {{
        s.write(
            "GET /1 HTTP/1.1\r\nHost: localhost\r\n\r\n" +
            "GET /2 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        );
    }});
    s.on("data", (d) => chunks.push(d));
    s.on("end", () => {{
        s.end();
        resolve(Buffer.concat(chunks).toString("utf8"));
    }});
    s.on("error", reject);
}});
const idx1 = pipeRaw.indexOf("r1");
const idx2 = pipeRaw.indexOf("r2");
assert.ok(idx1 !== -1 && idx2 > idx1, "expected r1 before r2 in pipelined response");
await new Promise((r) => pipeServer.close(r));
"#
    );

    assert_eq!(run_js(&script).expect("final tier2 regression test"), None);
}
