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

fn run_js_blocked(source: &str, blocked: Vec<String>) -> Result<Option<i32>, vaeljs_core::Error> {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.mjs");
    fs::write(&file, source).expect("write source");
    let mut runtime =
        Runtime::with_options(RuntimeOptions::default().with_blocked_builtins(blocked))
            .expect("runtime");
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
fn http_upgrade_hands_off_the_raw_socket() {
    run_js(include_str!(
        "../../../tests/js/shared/node_http_upgrade.mjs"
    ))
    .unwrap();
}

#[test]
fn http_upgrade_preserves_pipelined_bytes_and_socket_ownership() {
    run_js(include_str!(
        "../../../tests/js/shared/node_http_upgrade_ownership.mjs"
    ))
    .unwrap();
}

#[test]
fn tty_supports_color_and_process_brand() {
    for force_tty in [false, true] {
        let mut runtime =
            Runtime::with_options(RuntimeOptions::new().with_force_tty(force_tty)).unwrap();
        let source = include_str!("../../../tests/js/shared/node_tty_supports_color.mjs");
        runtime
            .run_source(
                "node-tty-supports-color.mjs",
                &format!("{source}\ncheckTty({force_tty});"),
            )
            .unwrap();
    }
}

#[test]
fn tty_supports_color_unicode_sets_on_v8() {
    // supports-color v11 uses a literal with a hyphen outside a class.
    // Lite checks the same pattern in its runtime integration tests.
    run_js(
        r#"
        import assert from "node:assert/strict";
        assert.ok(/-256(?:color)?$/iv.test("XTERM-256COLOR"));
        assert.ok(new RegExp("-256(?:color)?$", "iv").test("xterm-256"));
        assert.ok(/&&/v.test("&&"));
        assert.throws(() => new RegExp("[-]", "v"), SyntaxError);
        assert.throws(() => new RegExp("[!!]", "v"), SyntaxError);
        assert.ok(/[\-]/v.test("-"));
        "#,
    )
    .unwrap();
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
assert.equal(dnsPromises.promises, undefined);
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
    {{ type: "MX", priority: 10, exchange: "mail.example.test" }},
]);
assert.deepEqual(await resolver.resolveCname("example.test"), ["target.example.test"]);
assert.deepEqual(await resolver.resolveSrv("example.test"), [
    {{ type: "SRV", priority: 1, weight: 5, port: 8443, name: "svc.example.test" }},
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
    let expected_builtin_modules = vaeljs_node_core::canonical::SUPPORTED_NODE_MODULES.len()
        - usize::from(!cfg!(feature = "node-http2"))
        - usize::from(!cfg!(feature = "node-sqlite"))
        - usize::from(!cfg!(all(
            feature = "node-ffi",
            not(target_arch = "wasm32")
        )));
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

// Node-only / internal exports remain off globalThis by default while Web globals are installed.
for (const forbidden of [
    "AsyncLocalStorage",
    "global",
    "process",
    "Buffer",
    "setImmediate",
    "clearImmediate",
    "Deno",
]) {
    assert.equal(
        Object.prototype.hasOwnProperty.call(globalThis, forbidden),
        false,
        `globalThis.${forbidden} leaked`,
    );
}
assert.equal(globalThis.performance, performance);
assert.equal(globalThis.PerformanceEntry, (await import("node:perf_hooks")).PerformanceEntry);
assert.equal(typeof globalThis.fetch, "function");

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
// Node delivers PerformanceObserver callbacks from the check phase
// (setImmediate), not a microtask (NPERF-11).
const { setImmediate: perfSetImmediate } = await import("node:timers");
await new Promise((resolve) => perfSetImmediate(resolve));
await new Promise((resolve) => perfSetImmediate(resolve));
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
assert.equal(nodeModule.builtinModules.length, __EXPECTED_BUILTIN_MODULES__);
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
    let script = script.replace(
        "__EXPECTED_BUILTIN_MODULES__",
        &expected_builtin_modules.to_string(),
    );

    assert_eq!(run_js(&script).expect("remaining tier2 test"), None);
}

#[test]
fn http_smuggling_and_res_resume_and_proto_security() {
    let script = r#"
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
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

// Deliver the request one byte at a time so the CRLFCRLF boundary crosses
// several data events, rather than relying on a single socket packet.
const fragmentedResp = await new Promise((resolve, reject) => {
    const sock = net.connect(port, "127.0.0.1");
    const chunks = [];
    const request = Buffer.from("GET / HTTP/1.1\r\nHost: localhost\r\nX-Fragmented: \t value \t\r\nConnection: close\r\n\r\n");
    sock.on("connect", () => {
        sock.setNoDelay(true);
        for (const byte of request) sock.write(Buffer.from([byte]));
    });
    sock.on("data", (chunk) => chunks.push(chunk));
    sock.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    sock.on("error", reject);
});
assert.ok(fragmentedResp.startsWith("HTTP/1.1 200 "));
assert.equal(receivedHeaders["x-fragmented"], "value");

// An over-cap header is rejected before it can be parsed or dispatched.
const oversizedResp = await sendRaw(
    `GET / HTTP/1.1\r\nHost: localhost\r\nX-Oversized: ${"a".repeat(100_000)}\r\n\r\n`,
);
assert.ok(oversizedResp.startsWith("HTTP/1.1 431 "));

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
fn http_header_fragmentation_and_write_coalescing() {
    let script = r#"
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import http from "node:http";
import net from "node:net";
import timers from "node:timers";

const sleep = (ms) => new Promise((resolve) => timers.setTimeout(resolve, ms));

function splitHead(raw) {
    const idx = raw.indexOf("\r\n\r\n");
    assert.ok(idx > 0, "response must contain a header terminator");
    const headLines = raw.subarray(0, idx).toString("latin1").split("\r\n");
    const statusLine = headLines.shift();
    const headers = Object.create(null);
    for (const line of headLines) {
        const colon = line.indexOf(":");
        headers[line.slice(0, colon).toLowerCase()] = line.slice(colon + 1).trim();
    }
    return { statusLine, headers, body: raw.subarray(idx + 4) };
}

function decodeChunked(body) {
    const parts = [];
    let pos = 0;
    for (;;) {
        const lineEnd = body.indexOf("\r\n", pos);
        assert.ok(lineEnd >= 0, "chunk size line must be present");
        const size = parseInt(body.subarray(pos, lineEnd).toString("latin1"), 16);
        assert.ok(Number.isInteger(size) && size >= 0, "chunk size must be valid hex");
        pos = lineEnd + 2;
        if (size === 0) {
            assert.equal(body.subarray(pos, pos + 2).toString("latin1"), "\r\n", "chunked terminator");
            pos += 2;
            break;
        }
        parts.push(body.subarray(pos, pos + size));
        pos += size;
        assert.equal(body.subarray(pos, pos + 2).toString("latin1"), "\r\n", "chunk trailing CRLF");
        pos += 2;
    }
    assert.equal(pos, body.length, "no bytes may follow the chunked terminator");
    return Buffer.concat(parts);
}

function writeChunk(sock, chunk) {
    return new Promise((resolve, reject) => {
        try {
            sock.write(chunk, (err) => (err ? reject(err) : resolve()));
        } catch (err) {
            reject(err);
        }
    });
}

// Drives a raw HTTP/1.1 exchange. `splitTerminator` delivers the final four
// bytes (`\r\n\r\n`) one at a time with a gap, so the terminator must be
// recognised across four separate data events. `sliceBytes` delivers the
// whole payload in fixed slices to exercise multi-chunk accumulation.
function exchange(port, payload, options = {}) {
    const { splitTerminator = false, sliceBytes = 0, limitBytes = 0 } = options;
    return new Promise((resolve) => {
        const sock = net.connect(port, "127.0.0.1");
        const chunks = [];
        let settled = false;
        const finish = () => {
            if (settled) return;
            settled = true;
            resolve(Buffer.concat(chunks));
        };
        sock.setNoDelay(true);
        sock.on("data", (d) => chunks.push(d));
        sock.on("end", finish);
        sock.on("close", finish);
        sock.on("error", () => {});
        sock.on("connect", async () => {
            const buf = Buffer.isBuffer(payload) ? payload : Buffer.from(payload, "latin1");
            try {
                if (splitTerminator) {
                    const prefixLen = buf.length - 4;
                    await writeChunk(sock, buf.subarray(0, prefixLen));
                    for (let i = prefixLen; i < buf.length; i++) {
                        await sleep(2);
                        await writeChunk(sock, buf.subarray(i, i + 1));
                    }
                } else if (sliceBytes > 0) {
                    const stop = limitBytes > 0 ? Math.min(limitBytes, buf.length) : buf.length;
                    for (let i = 0; i < stop; i += sliceBytes) {
                        await writeChunk(sock, buf.subarray(i, i + sliceBytes));
                    }
                } else {
                    await writeChunk(sock, limitBytes > 0 ? buf.subarray(0, limitBytes) : buf);
                }
                // Deliberately do not half-close: `Connection: close` makes the
                // server end the socket after the response, and ending our side
                // early can close the server socket before it writes.
            } catch {
                // An oversized header makes the server close mid-write.
            }
        });
    });
}

const bigValue = "b".repeat(8000);
let seenBig = null;
const server = http.createServer((req, res) => {
    if (req.url === "/coalesce-cl") {
        res.writeHead(200, { "content-length": "5" });
        res.end("hello");
        return;
    }
    if (req.url === "/coalesce-chunked") {
        res.write("ab");
        res.end("cd");
        return;
    }
    if (req.url === "/coalesce-flush") {
        res.writeHead(200, { "content-type": "text/plain" });
        res.flushHeaders();
        res.write("x");
        res.end("y");
        return;
    }
    if (req.url === "/head") {
        res.writeHead(200);
        res.end("must-not-be-written-for-head");
        return;
    }
    if (req.url === "/no-content") {
        res.writeHead(204);
        res.end("must-not-be-written-for-204");
        return;
    }
    if (req.url === "/big") {
        seenBig = String(req.headers["x-big"] || "");
        res.writeHead(200, { "content-length": "2" });
        res.end("ok");
        return;
    }
    res.writeHead(200, { "content-length": "4" });
    res.end("root");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;
const get = (path) => `GET ${path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n`;

// 1. Server request terminator split across four separate data events.
const splitRaw = await exchange(port, get("/split"), { splitTerminator: true });
const split = splitHead(splitRaw);
assert.ok(split.statusLine.startsWith("HTTP/1.1 200 "), "split request terminator parsed");
assert.equal(split.body.toString("latin1"), "root");

// 2. Under-cap large request header accumulated across 64-byte chunks.
const bigReq = `GET /big HTTP/1.1\r\nHost: localhost\r\nX-Big: ${bigValue}\r\nConnection: close\r\n\r\n`;
const bigRaw = await exchange(port, Buffer.from(bigReq, "latin1"), { sliceBytes: 64 });
const big = splitHead(bigRaw);
assert.ok(big.statusLine.startsWith("HTTP/1.1 200 "), "multi-chunk request header parsed");
assert.equal(seenBig, bigValue);

// 3. Over-cap request header in 64-byte chunks is still rejected with 431.
// Only the first bytes past the cap are sent so the server's 431 reply is not
// lost to a reset caused by a large unread receive queue.
const overReq = `GET / HTTP/1.1\r\nHost: localhost\r\nX-Over: ${"a".repeat(40000)}\r\nConnection: close\r\n\r\n`;
const overRaw = await exchange(port, Buffer.from(overReq, "latin1"), { sliceBytes: 64, limitBytes: 17000 });
assert.ok(overRaw.toString("latin1").startsWith("HTTP/1.1 431 "), "over-cap request header rejected");

// 4. res.end(body) with an explicit Content-Length is one valid write.
const cl = splitHead(await exchange(port, get("/coalesce-cl")));
assert.ok(cl.statusLine.startsWith("HTTP/1.1 200 "));
assert.equal(cl.headers["content-length"], "5");
assert.equal(cl.body.toString("latin1"), "hello");

// 5. res.write + res.end with default chunked framing stays wire-valid.
const ck = splitHead(await exchange(port, get("/coalesce-chunked")));
assert.ok(ck.statusLine.startsWith("HTTP/1.1 200 "));
assert.equal(String(ck.headers["transfer-encoding"]).toLowerCase(), "chunked");
assert.equal(decodeChunked(ck.body).toString("latin1"), "abcd");

// 6. flushHeaders() before write/end keeps the head and body ordered.
const flush = splitHead(await exchange(port, get("/coalesce-flush")));
assert.ok(flush.statusLine.startsWith("HTTP/1.1 200 "));
assert.equal(decodeChunked(flush.body).toString("latin1"), "xy");

// 7. HEAD sends no body and no chunked terminator.
const head = splitHead(await exchange(port, "HEAD /head HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"));
assert.ok(head.statusLine.startsWith("HTTP/1.1 200 "));
assert.equal(head.body.length, 0);
assert.equal(head.headers["transfer-encoding"], undefined);

// 8. 204 sends no body and no framing headers.
const noContent = splitHead(await exchange(port, get("/no-content")));
assert.ok(noContent.statusLine.startsWith("HTTP/1.1 204 "));
assert.equal(noContent.body.length, 0);
assert.equal(noContent.headers["transfer-encoding"], undefined);

// 9. Client response terminator split across four separate data events.
const fragServer = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.once("data", async () => {
        sock.write("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close");
        for (const ch of ["\r", "\n", "\r", "\n"]) {
            await sleep(2);
            sock.write(ch);
        }
        sock.write("ok");
        sock.end();
    });
});
await new Promise((r) => fragServer.listen(0, "127.0.0.1", r));
const fragBody = await new Promise((resolve, reject) => {
    const req = http.request({ host: "127.0.0.1", port: fragServer.address().port, path: "/" }, (res) => {
        const chunks = [];
        res.on("data", (d) => chunks.push(d));
        res.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    });
    req.on("error", reject);
    req.end();
});
assert.equal(fragBody, "ok");
await new Promise((r) => fragServer.close(r));

// 10. Client multi-chunk response header under the cap parses exactly.
const bigHeaderValue = "c".repeat(8000);
const bigHeaderServer = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.once("data", () => {
        const buf = Buffer.from(
            `HTTP/1.1 200 OK\r\nX-Big: ${bigHeaderValue}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok`,
            "latin1",
        );
        for (let i = 0; i < buf.length; i += 64) sock.write(buf.subarray(i, i + 64));
        sock.end();
    });
});
await new Promise((r) => bigHeaderServer.listen(0, "127.0.0.1", r));
const bigHeaderResult = await new Promise((resolve, reject) => {
    const req = http.request({ host: "127.0.0.1", port: bigHeaderServer.address().port, path: "/" }, (res) => {
        resolve({ value: String(res.headers["x-big"] || ""), status: res.statusCode });
        res.resume();
    });
    req.on("error", reject);
    req.end();
});
assert.equal(bigHeaderResult.status, 200);
assert.equal(bigHeaderResult.value, bigHeaderValue);
await new Promise((r) => bigHeaderServer.close(r));

// 11. Over-cap client response header still fails with HPE_HEADER_OVERFLOW.
const overflowServer = net.createServer((sock) => {
    sock.on("error", () => {});
    sock.once("data", () => {
        const buf = Buffer.from(`HTTP/1.1 200 OK\r\nX-Giant: ${"g".repeat(40000)}\r\n\r\n`, "latin1");
        for (let i = 0; i < buf.length; i += 64) sock.write(buf.subarray(i, i + 64));
    });
});
await new Promise((r) => overflowServer.listen(0, "127.0.0.1", r));
const overflowResult = await new Promise((resolve) => {
    const req = http.request({ host: "127.0.0.1", port: overflowServer.address().port, path: "/" }, () => {
        resolve("unexpected-response");
    });
    req.on("error", (err) => resolve(err.code || err.message));
    req.end();
});
assert.equal(overflowResult, "HPE_HEADER_OVERFLOW");
await new Promise((r) => overflowServer.close(r));

http.globalAgent.destroy();
await new Promise((r) => server.close(r));
"#;
    assert_eq!(
        run_js(script).expect("http fragmentation/coalescing test"),
        None
    );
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

fn tls_loopback_fixture(source: &str) -> String {
    let (cert, key) = generate_localhost_cert();
    format!(
        "const cert = {}; const key = {};\n{source}",
        serde_json::to_string(&cert).unwrap(),
        serde_json::to_string(&key).unwrap(),
    )
}

#[test]
fn tls_upgrade_publishes_explicit_ref_before_starting_idle_reads() {
    let script = tls_loopback_fixture(include_str!(
        "../../../tests/fixtures/node-tls-upgrade-ref.mjs"
    ));
    assert_eq!(run_js(&script).expect("TLS upgrade ref"), None);
}

#[test]
fn https_keep_alive_does_not_reuse_a_different_tls_policy() {
    let script = tls_loopback_fixture(include_str!("../../../tests/fixtures/node-https-pool.mjs"));
    assert_eq!(run_js(&script).expect("HTTPS policy isolation"), None);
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

#[test]
fn http_and_https_server_handle_peer_resets_and_client_errors() {
    let (cert_pem, key_pem) = generate_localhost_cert();
    let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
    let key_js = serde_json::to_string(&key_pem).expect("key json");

    let script = format!(
        r#"
import assert from "node:assert/strict";
import {{ once }} from "node:events";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import tls from "node:tls";

const certPem = {cert_js};
const keyPem = {key_js};
const payload = "x".repeat(64 * 1024);

// 1. http.Server without a clientError listener handles ECONNRESET (both unread-response destroy
//    and explicit socket error) and responds 400 to non-reset socket errors before response.
{{
    const server = http.createServer((_req, res) => {{
        res.end(payload);
    }});
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    const port = server.address().port;

    for (let i = 0; i < 4; i++) {{
        const reqPromise = once(server, "request");
        const cli = net.connect(port, "127.0.0.1");
        cli.on("error", () => {{}});
        await once(cli, "connect");
        cli.write("GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
        await reqPromise;
        cli.destroy();
    }}

    // Direct ECONNRESET on server socket must destroy without throwing.
    const conn1 = once(server, "connection");
    const c1 = net.connect(port, "127.0.0.1");
    c1.on("error", () => {{}});
    const [srvSock1] = await conn1;
    srvSock1.emit("error", Object.assign(new Error("read ECONNRESET"), {{ code: "ECONNRESET" }}));
    assert.equal(srvSock1.destroyed, true);
    c1.destroy();

    // Non-reset error before response sends 400 Bad Request and closes socket.
    const conn2 = once(server, "connection");
    const c2 = net.connect(port, "127.0.0.1");
    let badResp = "";
    c2.on("data", (d) => {{ badResp += d.toString("latin1"); }});
    c2.on("error", () => {{}});
    const c2Closed = once(c2, "close");
    const [srvSock2] = await conn2;
    srvSock2.emit("error", Object.assign(new Error("bad socket"), {{ code: "EBADF" }}));
    await c2Closed;
    assert.match(badResp, /^HTTP\/1\.1 400 Bad Request\r\n/);

    // Server remains healthy for normal requests.
    const okBody = await new Promise((resolve, reject) => {{
        const req = http.get({{ host: "127.0.0.1", port, path: "/ok", agent: false }}, (res) => {{
            let chunks = "";
            res.on("data", (d) => {{ chunks += d.toString("latin1"); }});
            res.on("end", () => resolve(chunks));
        }});
        req.on("error", reject);
    }});
    assert.equal(okBody.length, payload.length);
    await new Promise((r) => server.close(r));
}}

// 2. http.Server with a clientError listener emits clientError exactly once.
{{
    const seen = [];
    const server = http.createServer((_req, res) => res.end("ok"));
    server.on("clientError", (err, sock) => {{
        seen.push(err.code);
        sock.destroy();
    }});
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    const conn = once(server, "connection");
    const cli = net.connect(server.address().port, "127.0.0.1");
    cli.on("error", () => {{}});
    const [srvSock] = await conn;
    srvSock.emit("error", Object.assign(new Error("read ECONNRESET"), {{ code: "ECONNRESET" }}));
    assert.deepEqual(seen, ["ECONNRESET"]);
    cli.destroy();
    await new Promise((r) => server.close(r));
}}

// 3. https.Server without a clientError listener handles unread-response client destroy cleanly.
{{
    const server = https.createServer({{ key: keyPem, cert: certPem }}, (_req, res) => {{
        res.end(payload);
    }});
    await new Promise((r) => server.listen(0, "127.0.0.1", r));
    const port = server.address().port;

    for (let i = 0; i < 3; i++) {{
        const reqPromise = once(server, "request");
        const cli = tls.connect({{ host: "127.0.0.1", port, servername: "localhost", ca: certPem }});
        cli.on("error", () => {{}});
        await once(cli, "secureConnect");
        cli.write("GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
        await reqPromise;
        cli.destroy();
    }}

    const okBody = await new Promise((resolve, reject) => {{
        const req = https.get({{ host: "127.0.0.1", port, servername: "localhost", ca: certPem, agent: false }}, (res) => {{
            let chunks = "";
            res.on("data", (d) => {{ chunks += d.toString("latin1"); }});
            res.on("end", () => resolve(chunks));
        }});
        req.on("error", reject);
    }});
    assert.equal(okBody.length, payload.length);
    await new Promise((r) => server.close(r));
}}
"#
    );

    assert_eq!(run_js(&script).expect("http/https peer reset test"), None);
}

// ---------------------------------------------------------------------------
// node:http2 (optional `node-http2` feature)
// ---------------------------------------------------------------------------

#[cfg(feature = "node-http2")]
mod http2_tier2 {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    #[derive(Clone, Copy)]
    enum H2Mode {
        Echo,
        Fixed(&'static str),
        EarlyResponse,
        Reset(u32),
        LargeBody(usize),
        FlowControlledBody(usize),
        Delay(u64),
        Hang,
        IgnoreBody,
        CloseImmediately,
        ResetInsteadOfTrailers,
    }

    struct H2TestServer {
        port: u16,
        stop: tokio::sync::watch::Sender<bool>,
        join: Option<std::thread::JoinHandle<()>>,
        received: Arc<Mutex<Vec<u8>>>,
        done: Arc<AtomicBool>,
        sent: Arc<AtomicUsize>,
        sent_paused: Arc<AtomicUsize>,
        resets: Arc<AtomicUsize>,
    }

    impl H2TestServer {
        fn shutdown(mut self) {
            let _ = self.stop.send(true);
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    fn bind_test_listener() -> (std::net::TcpListener, u16) {
        let listener =
            std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind h2 test listener");
        listener
            .set_nonblocking(true)
            .expect("nonblocking h2 test listener");
        let port = listener.local_addr().expect("h2 listener addr").port();
        (listener, port)
    }

    async fn serve_h2<S>(
        socket: S,
        mode: H2Mode,
        received: Arc<Mutex<Vec<u8>>>,
        done: Arc<AtomicBool>,
        sent: Arc<AtomicUsize>,
        sent_paused: Arc<AtomicUsize>,
        resets: Arc<AtomicUsize>,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let Ok(mut connection) = h2::server::handshake(socket).await else {
            return;
        };
        if matches!(mode, H2Mode::CloseImmediately) {
            return;
        }
        while let Some(accepted) = connection.accept().await {
            let Ok((request, mut respond)) = accepted else {
                break;
            };
            let received = Arc::clone(&received);
            let done = Arc::clone(&done);
            let sent = Arc::clone(&sent);
            let sent_paused = Arc::clone(&sent_paused);
            let resets = Arc::clone(&resets);
            tokio::spawn(async move {
                match mode {
                    H2Mode::Echo => {
                        let (_parts, mut body) = request.into_parts();
                        let mut payload = Vec::new();
                        while let Some(chunk) = body.data().await {
                            let Ok(chunk) = chunk else {
                                return;
                            };
                            let _ = body.flow_control().release_capacity(chunk.len());
                            payload.extend_from_slice(&chunk);
                        }
                        let response = http::Response::builder()
                            .status(200)
                            .header("x-echo", "yes")
                            .header("content-type", "text/plain")
                            .body(())
                            .expect("h2 test response");
                        let Ok(mut send) = respond.send_response(response, false) else {
                            return;
                        };
                        if send.send_data(bytes::Bytes::from(payload), false).is_err() {
                            return;
                        }
                        let mut trailers = http::HeaderMap::new();
                        trailers.insert("x-trailer", http::HeaderValue::from_static("done"));
                        let _ = send.send_trailers(trailers);
                    }
                    H2Mode::Fixed(text) => {
                        let (_parts, mut body) = request.into_parts();
                        while let Some(chunk) = body.data().await {
                            let Ok(chunk) = chunk else {
                                return;
                            };
                            let _ = body.flow_control().release_capacity(chunk.len());
                        }
                        let response = http::Response::builder()
                            .status(200)
                            .header("content-type", "text/plain")
                            .body(())
                            .expect("h2 fixed response");
                        let Ok(mut send) = respond.send_response(response, false) else {
                            return;
                        };
                        let _ = send.send_data(bytes::Bytes::from_static(text.as_bytes()), true);
                    }
                    H2Mode::EarlyResponse => {
                        let (_parts, mut body) = request.into_parts();
                        let response = http::Response::builder()
                            .status(200)
                            .header("content-type", "text/plain")
                            .body(())
                            .expect("h2 early response");
                        let Ok(mut send) = respond.send_response(response, false) else {
                            return;
                        };
                        // Send END_STREAM with the first response chunk, before the
                        // upload has completed. The request body must remain writable.
                        if send
                            .send_data(bytes::Bytes::from_static(b"early"), true)
                            .is_err()
                        {
                            return;
                        }
                        let mut payload = Vec::new();
                        loop {
                            match body.data().await {
                                Some(Ok(chunk)) => {
                                    let _ = body.flow_control().release_capacity(chunk.len());
                                    payload.extend_from_slice(&chunk);
                                }
                                Some(Err(_error)) => {
                                    break;
                                }
                                None => {
                                    break;
                                }
                            }
                        }
                        if let Ok(mut slot) = received.lock() {
                            *slot = payload;
                        }
                        done.store(true, Ordering::SeqCst);
                    }
                    H2Mode::Reset(code) => {
                        let (_parts, mut body) = request.into_parts();
                        while let Some(chunk) = body.data().await {
                            let Ok(chunk) = chunk else {
                                break;
                            };
                            let _ = body.flow_control().release_capacity(chunk.len());
                        }
                        let response = http::Response::builder()
                            .status(200)
                            .body(())
                            .expect("h2 reset response");
                        let Ok(mut send) = respond.send_response(response, false) else {
                            return;
                        };
                        let _ = send.send_data(bytes::Bytes::from_static(b"reset"), false);
                        send.send_reset(h2::Reason::from(code));
                    }
                    H2Mode::LargeBody(size) => {
                        let (_parts, mut body) = request.into_parts();
                        while let Some(chunk) = body.data().await {
                            let Ok(chunk) = chunk else {
                                break;
                            };
                            let _ = body.flow_control().release_capacity(chunk.len());
                        }
                        let response = http::Response::builder()
                            .status(200)
                            .header("content-type", "application/octet-stream")
                            .body(())
                            .expect("h2 large response");
                        let Ok(mut send) = respond.send_response(response, false) else {
                            return;
                        };
                        let block = vec![b'x'; 16 * 1024];
                        let mut remaining = size;
                        while remaining > 0 {
                            let take = remaining.min(block.len());
                            if send
                                .send_data(bytes::Bytes::copy_from_slice(&block[..take]), false)
                                .is_err()
                            {
                                return;
                            }
                            remaining -= take;
                        }
                        let _ = send.send_data(bytes::Bytes::new(), true);
                    }
                    H2Mode::FlowControlledBody(size) => {
                        let (_parts, mut body) = request.into_parts();
                        while let Some(chunk) = body.data().await {
                            let Ok(chunk) = chunk else {
                                break;
                            };
                            let _ = body.flow_control().release_capacity(chunk.len());
                        }
                        let response = http::Response::builder()
                            .status(200)
                            .header("content-type", "application/octet-stream")
                            .body(())
                            .expect("h2 flow-controlled response");
                        let Ok(mut send) = respond.send_response(response, false) else {
                            return;
                        };
                        let block = vec![b'x'; 16 * 1024];
                        let mut remaining = size;
                        let mut total = 0usize;
                        let started = std::time::Instant::now();
                        while remaining > 0 {
                            let want = remaining.min(block.len());
                            send.reserve_capacity(want);
                            let granted = loop {
                                match std::future::poll_fn(|cx| send.poll_capacity(cx)).await {
                                    Some(Ok(n)) if n > 0 => break n,
                                    Some(Ok(_)) => continue,
                                    Some(Err(_)) | None => return,
                                }
                            };
                            let take = granted.min(want);
                            if send
                                .send_data(bytes::Bytes::copy_from_slice(&block[..take]), false)
                                .is_err()
                            {
                                return;
                            }
                            sent.fetch_add(take, Ordering::SeqCst);
                            total += take;
                            // Sample only the first 300 ms of the client's 700 ms
                            // paused window, so a frame sent after the client resumes
                            // cannot be counted as paused-phase output.
                            if started.elapsed() < Duration::from_millis(300) {
                                sent_paused.store(total, Ordering::SeqCst);
                            }
                            remaining -= take;
                        }
                        let _ = send.send_data(bytes::Bytes::new(), true);
                    }
                    H2Mode::Delay(millis) => {
                        let (_parts, mut body) = request.into_parts();
                        while let Some(chunk) = body.data().await {
                            let Ok(chunk) = chunk else {
                                break;
                            };
                            let _ = body.flow_control().release_capacity(chunk.len());
                        }
                        tokio::time::sleep(Duration::from_millis(millis)).await;
                        let response = http::Response::builder()
                            .status(200)
                            .header("content-type", "text/plain")
                            .body(())
                            .expect("h2 delayed response");
                        let Ok(mut send) = respond.send_response(response, false) else {
                            return;
                        };
                        let _ = send.send_data(bytes::Bytes::from_static(b"delayed"), true);
                    }
                    H2Mode::Hang => {
                        let is_after = request.uri().path() == "/after";
                        let (_parts, mut body) = request.into_parts();
                        if is_after {
                            let response = http::Response::builder()
                                .status(200)
                                .body(())
                                .expect("h2 response");
                            let _ = respond.send_response(response, true);
                        } else {
                            // Keep the upload half open and observe the peer's RST.
                            while let Some(chunk) = body.data().await {
                                match chunk {
                                    Ok(chunk) => {
                                        let _ = body.flow_control().release_capacity(chunk.len());
                                    }
                                    Err(_) => {
                                        resets.fetch_add(1, Ordering::SeqCst);
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    H2Mode::IgnoreBody => {
                        let is_after = request.uri().path() == "/after";
                        let (_parts, body) = request.into_parts();
                        if is_after {
                            let response = http::Response::builder()
                                .status(200)
                                .body(())
                                .expect("h2 after response");
                            let _ = respond.send_response(response, true);
                            return;
                        }
                        let response = http::Response::builder()
                            .status(200)
                            .body(())
                            .expect("h2 ignore-body response");
                        let Ok(send) = respond.send_response(response, false) else {
                            return;
                        };
                        // Keep both the upload receiver and the response sender
                        // alive without consuming request DATA, so the client's
                        // send window stalls with the write budget held.
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        drop(send);
                        drop(body);
                    }
                    H2Mode::ResetInsteadOfTrailers => {
                        let (_parts, mut body) = request.into_parts();
                        while let Some(chunk) = body.data().await {
                            let Ok(chunk) = chunk else {
                                break;
                            };
                            let _ = body.flow_control().release_capacity(chunk.len());
                        }
                        let response = http::Response::builder()
                            .status(200)
                            .header("content-type", "text/plain")
                            .body(())
                            .expect("h2 reset-instead-of-trailers response");
                        let Ok(mut send) = respond.send_response(response, false) else {
                            return;
                        };
                        let _ = send.send_data(bytes::Bytes::from_static(b"partial-body"), false);
                        // A mid-stream reset must not be delivered as clean EOF.
                        send.send_reset(h2::Reason::INTERNAL_ERROR);
                    }
                    H2Mode::CloseImmediately => {}
                }
            });
        }
    }

    fn spawn_h2c_server(mode: H2Mode) -> H2TestServer {
        let (listener, port) = bind_test_listener();
        let (stop, mut stop_rx) = tokio::sync::watch::channel(false);
        let received = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(AtomicBool::new(false));
        let sent = Arc::new(AtomicUsize::new(0));
        let sent_paused = Arc::new(AtomicUsize::new(0));
        let resets = Arc::new(AtomicUsize::new(0));
        let received_task = Arc::clone(&received);
        let done_task = Arc::clone(&done);
        let sent_task = Arc::clone(&sent);
        let sent_paused_task = Arc::clone(&sent_paused);
        let resets_task = Arc::clone(&resets);
        let join = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("h2c server runtime");
            runtime.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).expect("tokio h2c listener");
                loop {
                    tokio::select! {
                        _ = stop_rx.changed() => break,
                        accepted = listener.accept() => {
                            if let Ok((socket, _)) = accepted {
                                tokio::spawn(serve_h2(
                                    socket,
                                    mode,
                                    Arc::clone(&received_task),
                                    Arc::clone(&done_task),
                                    Arc::clone(&sent_task),
                                    Arc::clone(&sent_paused_task),
                                    Arc::clone(&resets_task),
                                ));
                            }
                        }
                    }
                }
            });
        });
        H2TestServer {
            port,
            stop,
            join: Some(join),
            received,
            done,
            sent,
            sent_paused,
            resets,
        }
    }

    fn spawn_h2_tls_server(cert_pem: &str, key_pem: &str, mode: H2Mode) -> H2TestServer {
        use rustls_pki_types::pem::PemObject;
        use tokio_rustls::TlsAcceptor;

        let cert = rustls_pki_types::CertificateDer::from_pem_slice(cert_pem.as_bytes())
            .expect("server certificate pem");
        let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
            .expect("server key pem");
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("server tls versions")
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .expect("server tls cert/key");
        config.alpn_protocols = vec![b"h2".to_vec()];
        let acceptor = TlsAcceptor::from(std::sync::Arc::new(config));

        let (listener, port) = bind_test_listener();
        let (stop, mut stop_rx) = tokio::sync::watch::channel(false);
        let received = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(AtomicBool::new(false));
        let sent = Arc::new(AtomicUsize::new(0));
        let sent_paused = Arc::new(AtomicUsize::new(0));
        let resets = Arc::new(AtomicUsize::new(0));
        let received_task = Arc::clone(&received);
        let done_task = Arc::clone(&done);
        let sent_task = Arc::clone(&sent);
        let sent_paused_task = Arc::clone(&sent_paused);
        let resets_task = Arc::clone(&resets);
        let join = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("h2 tls server runtime");
            runtime.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).expect("tokio h2 tls listener");
                loop {
                    tokio::select! {
                        _ = stop_rx.changed() => break,
                        accepted = listener.accept() => {
                            if let Ok((socket, _)) = accepted {
                                let acceptor = acceptor.clone();
                                let received = Arc::clone(&received_task);
                                let done = Arc::clone(&done_task);
                                let sent = Arc::clone(&sent_task);
                                let sent_paused = Arc::clone(&sent_paused_task);
                                let resets = Arc::clone(&resets_task);
                                tokio::spawn(async move {
                                    if let Ok(tls) = acceptor.accept(socket).await {
                                        serve_h2(tls, mode, received, done, sent, sent_paused, resets)
                                            .await;
                                    }
                                });
                            }
                        }
                    }
                }
            });
        });
        H2TestServer {
            port,
            stop,
            join: Some(join),
            received,
            done,
            sent,
            sent_paused,
            resets,
        }
    }

    /// A trusted TLS listener that advertises no ALPN protocol at all.
    fn spawn_tls_without_alpn(cert_pem: &str, key_pem: &str) -> H2TestServer {
        use rustls_pki_types::pem::PemObject;
        use tokio::io::AsyncReadExt;
        use tokio_rustls::TlsAcceptor;

        let cert = rustls_pki_types::CertificateDer::from_pem_slice(cert_pem.as_bytes())
            .expect("server certificate pem");
        let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
            .expect("server key pem");
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("server tls versions")
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .expect("server tls cert/key");
        let acceptor = TlsAcceptor::from(std::sync::Arc::new(config));

        let (listener, port) = bind_test_listener();
        let (stop, mut stop_rx) = tokio::sync::watch::channel(false);
        let received = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(AtomicBool::new(false));
        let sent = Arc::new(AtomicUsize::new(0));
        let sent_paused = Arc::new(AtomicUsize::new(0));
        let resets = Arc::new(AtomicUsize::new(0));
        let received_task = Arc::clone(&received);
        let join = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("no-alpn tls server runtime");
            runtime.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).expect("tokio no-alpn listener");
                loop {
                    tokio::select! {
                        _ = stop_rx.changed() => break,
                        accepted = listener.accept() => {
                            if let Ok((socket, _)) = accepted {
                                let acceptor = acceptor.clone();
                                let received = Arc::clone(&received_task);
                                tokio::spawn(async move {
                                    if let Ok(mut tls) = acceptor.accept(socket).await {
                                        let mut buf = vec![0u8; 4096];
                                        let read = tokio::time::timeout(
                                            Duration::from_millis(500),
                                            tls.read(&mut buf),
                                        )
                                        .await;
                                        if let Ok(Ok(n)) = read
                                            && let Ok(mut slot) = received.lock()
                                        {
                                            slot.extend_from_slice(&buf[..n]);
                                        }
                                    }
                                });
                            }
                        }
                    }
                }
            });
        });
        H2TestServer {
            port,
            stop,
            join: Some(join),
            received,
            done,
            sent,
            sent_paused,
            resets,
        }
    }

    // ---------------------------------------------------------------------
    // Raw HTTP/2 peer
    //
    // h2 0.4.21 discards the HPACK never-indexed flag when decoding
    // ("TODO: Track that this should never be indexed"), so a peer built on h2
    // can never observe `sensitiveHeaders` through `HeaderValue::is_sensitive`.
    // These peers speak the wire format directly: HEADERS payload lengths expose
    // HPACK dynamic-table reuse, and hand-built frames let a test send a real
    // GOAWAY or a corrupt frame.
    // ---------------------------------------------------------------------

    #[derive(Clone, Copy)]
    enum RawPeerMode {
        /// Answer every request with `200`/END_STREAM and record HEADERS
        /// payload lengths in arrival order.
        Record,
        /// Send a GOAWAY carrying the given error code.
        Goaway(u32),
        /// Send a SETTINGS frame whose payload is not a multiple of six bytes.
        Corrupt,
    }

    struct RawH2Peer {
        port: u16,
        stop: tokio::sync::watch::Sender<bool>,
        join: Option<std::thread::JoinHandle<()>>,
        headers_payloads: Arc<Mutex<Vec<usize>>>,
    }

    impl RawH2Peer {
        fn shutdown(mut self) {
            let _ = self.stop.send(true);
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    async fn write_h2_frame<S>(socket: &mut S, kind: u8, flags: u8, stream_id: u32, payload: &[u8])
    where
        S: tokio::io::AsyncWrite + Unpin,
    {
        use tokio::io::AsyncWriteExt;
        let len = payload.len();
        let mut header = [0u8; 9];
        header[0] = ((len >> 16) & 0xff) as u8;
        header[1] = ((len >> 8) & 0xff) as u8;
        header[2] = (len & 0xff) as u8;
        header[3] = kind;
        header[4] = flags;
        header[5..].copy_from_slice(&(stream_id & 0x7fff_ffff).to_be_bytes());
        if socket.write_all(&header).await.is_err() {
            return;
        }
        if !payload.is_empty() && socket.write_all(payload).await.is_err() {
            return;
        }
        let _ = socket.flush().await;
    }

    async fn serve_raw_h2_peer(
        mut socket: tokio::net::TcpStream,
        mode: RawPeerMode,
        headers_payloads: Arc<Mutex<Vec<usize>>>,
    ) {
        use tokio::io::AsyncReadExt;
        let mut preface = [0u8; 24];
        if socket.read_exact(&mut preface).await.is_err() {
            return;
        }
        // The h2 client handshake completes on receiving the server SETTINGS.
        write_h2_frame(&mut socket, 0x4, 0, 0, &[]).await;
        match mode {
            RawPeerMode::Goaway(code) => {
                let mut payload = Vec::with_capacity(8);
                payload.extend_from_slice(&0u32.to_be_bytes());
                payload.extend_from_slice(&code.to_be_bytes());
                write_h2_frame(&mut socket, 0x7, 0, 0, &payload).await;
                tokio::time::sleep(Duration::from_millis(500)).await;
                return;
            }
            RawPeerMode::Corrupt => {
                // Three bytes is not a whole SETTINGS record: FRAME_SIZE_ERROR.
                write_h2_frame(&mut socket, 0x4, 0, 0, &[0, 1, 2]).await;
                tokio::time::sleep(Duration::from_millis(500)).await;
                return;
            }
            RawPeerMode::Record => {}
        }
        loop {
            let mut header = [0u8; 9];
            if socket.read_exact(&mut header).await.is_err() {
                return;
            }
            let len =
                ((header[0] as usize) << 16) | ((header[1] as usize) << 8) | header[2] as usize;
            let kind = header[3];
            let flags = header[4];
            let stream_id = u32::from_be_bytes([header[5] & 0x7f, header[6], header[7], header[8]]);
            let mut payload = vec![0u8; len];
            if len > 0 && socket.read_exact(&mut payload).await.is_err() {
                return;
            }
            match kind {
                0x4 => {
                    if flags & 0x1 == 0 {
                        write_h2_frame(&mut socket, 0x4, 0x1, 0, &[]).await;
                    }
                }
                0x1 => {
                    if flags & 0x4 != 0
                        && let Ok(mut slot) = headers_payloads.lock()
                    {
                        slot.push(len);
                    }
                    // A single indexed byte selects static entry 8 (`:status: 200`).
                    write_h2_frame(&mut socket, 0x1, 0x5, stream_id, &[0x88]).await;
                }
                0x6 => {
                    if flags & 0x1 == 0 {
                        let echo = payload.clone();
                        write_h2_frame(&mut socket, 0x6, 0x1, 0, &echo).await;
                    }
                }
                0x7 => return,
                _ => {}
            }
        }
    }

    fn spawn_raw_h2_peer(mode: RawPeerMode) -> RawH2Peer {
        let (listener, port) = bind_test_listener();
        let (stop, mut stop_rx) = tokio::sync::watch::channel(false);
        let headers_payloads = Arc::new(Mutex::new(Vec::new()));
        let payloads_task = Arc::clone(&headers_payloads);
        let join = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("raw h2 peer runtime");
            runtime.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).expect("tokio raw h2 peer");
                loop {
                    tokio::select! {
                        _ = stop_rx.changed() => break,
                        accepted = listener.accept() => {
                            if let Ok((socket, _)) = accepted {
                                tokio::spawn(serve_raw_h2_peer(
                                    socket,
                                    mode,
                                    Arc::clone(&payloads_task),
                                ));
                            }
                        }
                    }
                }
            });
        });
        RawH2Peer {
            port,
            stop,
            join: Some(join),
            headers_payloads,
        }
    }

    /// Accepts TCP connections but never speaks HTTP/2, so every connect op
    /// stays parked on the handshake while holding its admission permit.
    struct PausedListener {
        port: u16,
        stop: tokio::sync::watch::Sender<bool>,
        join: Option<std::thread::JoinHandle<()>>,
    }

    impl PausedListener {
        fn shutdown(mut self) {
            let _ = self.stop.send(true);
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    fn spawn_paused_listener() -> PausedListener {
        let (listener, port) = bind_test_listener();
        let (stop, mut stop_rx) = tokio::sync::watch::channel(false);
        let join = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("paused listener runtime");
            runtime.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).expect("tokio paused listener");
                let mut held = Vec::new();
                loop {
                    tokio::select! {
                        _ = stop_rx.changed() => break,
                        accepted = listener.accept() => {
                            if let Ok((socket, _)) = accepted {
                                held.push(socket);
                            }
                        }
                    }
                }
                drop(held);
            });
        });
        PausedListener {
            port,
            stop,
            join: Some(join),
        }
    }

    fn h2_constants_and_listen_script() -> &'static str {
        r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import { Buffer } from "node:buffer";

assert.equal(typeof http2.connect, "function");
assert.equal(typeof http2.createServer, "function");
assert.equal(typeof http2.createSecureServer, "function");
assert.equal(typeof http2.getDefaultSettings, "function");
assert.equal(typeof http2.sensitiveHeaders, "symbol");
assert.deepEqual(Object.keys(http2).sort(), [
    "ClientHttp2Session",
    "ClientHttp2Stream",
    "Http2SecureServer",
    "Http2Server",
    "Http2ServerRequest",
    "Http2ServerResponse",
    "Http2Session",
    "Http2Stream",
    "ServerHttp2Session",
    "ServerHttp2Stream",
    "connect",
    "constants",
    "createSecureServer",
    "createServer",
    "getDefaultSettings",
    "getPackedSettings",
    "getUnpackedSettings",
    "performServerHandshake",
    "sensitiveHeaders",
]);
assert.equal(Object.keys(http2.constants).length, 240);
assert.equal(http2.constants.HTTP2_HEADER_STATUS, ":status");
assert.equal(http2.constants.HTTP2_HEADER_METHOD, ":method");
assert.equal(http2.constants.HTTP2_HEADER_AUTHORITY, ":authority");
assert.equal(http2.constants.HTTP2_HEADER_SCHEME, ":scheme");
assert.equal(http2.constants.HTTP2_HEADER_PATH, ":path");
assert.equal(http2.constants.HTTP2_HEADER_SET_COOKIE, "set-cookie");
assert.equal(http2.constants.HTTP2_METHOD_GET, "GET");
assert.equal(http2.constants.HTTP2_METHOD_VERSION_CONTROL, "VERSION-CONTROL");
assert.equal(http2.constants.HTTP_STATUS_OK, 200);
assert.equal(http2.constants.HTTP_STATUS_NETWORK_AUTHENTICATION_REQUIRED, 511);
assert.equal(http2.constants.NGHTTP2_CANCEL, 8);
assert.equal(http2.constants.NGHTTP2_ERR_FRAME_SIZE_ERROR, -522);

const defaults = http2.getDefaultSettings();
assert.equal(defaults.headerTableSize, 4096);
assert.equal(defaults.initialWindowSize, 65535);
assert.equal(defaults.maxFrameSize, 16384);
assert.equal(defaults.maxConcurrentStreams, 4294967295);
assert.equal(defaults.enablePush, true);

const packed = http2.getPackedSettings({ maxConcurrentStreams: 100, initialWindowSize: 1000 });
assert.ok(packed instanceof Uint8Array);
assert.equal(packed.length, 12);
const unpacked = http2.getUnpackedSettings(packed);
assert.equal(unpacked.maxConcurrentStreams, 100);
assert.equal(unpacked.initialWindowSize, 1000);
assert.throws(() => http2.getPackedSettings({ maxFrameSize: 1 }), /maxFrameSize/);
assert.throws(() => http2.getUnpackedSettings(Buffer.from([0, 1])), /multiple of six/);

const httpServer = http2.createServer();
assert.ok(httpServer instanceof http2.Http2Server);
await new Promise((resolve, reject) => {
    httpServer.once("error", reject);
    httpServer.listen(0, "127.0.0.1", resolve);
});
assert.ok(httpServer.address().port > 0);
await new Promise((resolve, reject) => httpServer.close(error => error ? reject(error) : resolve()));
const secureServer = http2.createSecureServer({});
assert.ok(secureServer instanceof http2.Http2SecureServer);
assert.throws(() => http2.performServerHandshake(), /not implemented/i);

assert.equal(typeof http2.Http2ServerRequest, "function");
assert.equal(typeof http2.Http2ServerResponse, "function");

const headerSession = http2.connect("http://127.0.0.1:1");
headerSession.on("error", () => {});
assert.throws(
    () => headerSession.request({ ":method": "GET", "bad name": "x" }),
    { code: "ERR_INVALID_HTTP_TOKEN" },
);
assert.throws(
    () => headerSession.request({ ":method": "GET", ":path": "/", connection: "close" }),
    { code: "ERR_HTTP2_INVALID_CONNECTION_HEADERS" },
);
assert.throws(
    () => headerSession.request({ ":method": "GET", ":path": "/", te: "gzip" }),
    { code: "ERR_HTTP2_INVALID_CONNECTION_HEADERS" },
);
assert.throws(
    () => headerSession.request({ ":method": "GET", ":unknown": "x" }),
    { code: "ERR_HTTP2_INVALID_PSEUDOHEADER" },
);
assert.throws(
    () => headerSession.request({ ":method": "GET", ":status": 200 }),
    { code: "ERR_HTTP2_INVALID_PSEUDOHEADER" },
);
assert.throws(
    () => headerSession.request({ ":method": "GET", ":path": "/", " x": "y" }),
    { code: "ERR_INVALID_HTTP_TOKEN" },
);
headerSession.destroy();
"#
    }

    #[test]
    fn v8_node_http2_constants_settings_and_server_listen() {
        assert_eq!(
            run_js(h2_constants_and_listen_script()).expect("http2 constants test"),
            None
        );
    }

    const SERVER_SCRIPT: &str = include_str!("../../../tests/js/fixtures/node_http2_server.js");

    #[test]
    fn v8_node_http2_server_multiplexes_and_streams_h2c() {
        assert_eq!(
            run_js(&format!("{SERVER_SCRIPT}\nawait withDeadline(plaintext);"))
                .expect("h2c server"),
            None
        );
    }

    #[test]
    fn v8_node_http2_server_negotiates_h2_and_optional_http1() {
        let (cert, key) = generate_localhost_cert();
        let key = serde_json::to_string(&key).expect("key JSON");
        let cert = serde_json::to_string(&cert).expect("cert JSON");
        assert_eq!(
            run_js(&format!(
                "{SERVER_SCRIPT}\nawait withDeadline(phase => secure({key}, {cert}, phase));"
            ))
            .expect("TLS h2 server"),
            None
        );
    }

    #[test]
    fn v8_node_http2_server_bounds_listeners_and_cancels_handshakes() {
        assert_eq!(
            run_js(&format!(
                "{SERVER_SCRIPT}\nawait withDeadline(listenerLifecycle);"
            ))
            .expect("HTTP/2 server lifecycle"),
            None
        );
    }

    #[test]
    fn v8_node_http2_server_stream_lifecycle_and_backpressure() {
        assert_eq!(
            run_js(&format!(
                "{SERVER_SCRIPT}\nawait withDeadline(streamLifecycle);"
            ))
            .expect("HTTP/2 stream lifecycle"),
            None
        );
    }

    #[test]
    fn v8_node_http1_server_bounds_and_aborts_request_bodies() {
        assert_eq!(
            run_js(&format!(
                "{SERVER_SCRIPT}\nawait withDeadline(plaintextHttp1);"
            ))
            .expect("HTTP/1 request lifecycle"),
            None
        );
    }

    #[test]
    fn v8_node_http2_h2c_client_request_and_trailers() {
        let server = spawn_h2c_server(H2Mode::Echo);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import {{ Buffer }} from "node:buffer";
import timers from "node:timers";

await new Promise((resolve, reject) => {{
    const session = http2.connect("http://127.0.0.1:{port}");
    session.on("error", reject);
    session.on("connect", () => {{
        assert.equal(session.encrypted, false);
        const request = session.request({{
            ":method": "POST",
            ":path": "/echo",
            "content-type": "text/plain",
        }});
        let headers = null;
        let trailers = null;
        let body = "";
        request.on("error", reject);
        request.on("response", (value) => {{ headers = value; }});
        request.on("trailers", (value) => {{ trailers = value; }});
        request.on("data", (chunk) => {{ body += Buffer.from(chunk).toString("utf8"); }});
        request.on("end", () => {{
            try {{
                assert.equal(headers[":status"], 200);
                assert.equal(headers["x-echo"], "yes");
                assert.equal(headers["content-type"], "text/plain");
                assert.equal(body, "hello-h2c");
                assert.equal(trailers["x-trailer"], "done");
                session.close();
                resolve();
            }} catch (error) {{
                reject(error);
            }}
        }});
        request.end("hello-h2c");
    }});
}});
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 h2c test"), None);
    }

    #[test]
    fn v8_node_http2_string_writes_use_bounded_pure_js_encoding() {
        let server = spawn_h2c_server(H2Mode::Echo);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import {{ Buffer }} from "node:buffer";

const encodings = [
    ["hello-h2c", "utf8", "68656c6c6f2d683263"],
    ["héllo😀", "utf-8", "68c3a96c6c6ff09f9880"],
    ["héllo", "latin1", "68e96c6c6f"],
    ["héllo", "binary", "68e96c6c6f"],
    ["\u00ff\u0080A", "ascii", "ff8041"],
    ["aé😀", "utf16le", "6100e9003dd800de"],
    ["aé😀", "ucs2", "6100e9003dd800de"],
    ["aé😀", "ucs-2", "6100e9003dd800de"],
    ["aé😀", "utf-16le", "6100e9003dd800de"],
    ["aabbzzcc", "hex", "aabb"],
    ["aG!VsbG8=", "base64", "68656c6c6f"],
    ["aGVsbG8_", "base64url", "68656c6c6f3f"],
    ["\ud800x", "utf8", "efbfbd78"],
    ["a\udc00", "utf8", "61efbfbd"],
];

function send(session, body, encoding) {{
    return new Promise((resolve, reject) => {{
        const stream = session.request({{ ":method": "POST", ":path": "/echo" }});
        let status = 0;
        let hex = "";
        stream.on("error", reject);
        stream.on("response", (headers) => {{ status = headers[":status"]; }});
        stream.on("data", (chunk) => {{ hex += Buffer.from(chunk).toString("hex"); }});
        stream.on("end", () => resolve({{ status, hex, id: stream.id }}));
        stream.end(body, encoding);
    }});
}}

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});

for (const [body, encoding, expected] of encodings) {{
    const result = await send(session, body, encoding);
    assert.equal(result.status, 200, encoding);
    assert.ok(result.id > 0, `${{encoding}} stream was not attached`);
    assert.equal(result.hex, expected, `${{encoding}} bytes differ`);
}}

// A guest-installed species constructor makes the intrinsic `then` derive a
// promise whose settlement it controls. The module must never treat that
// payload as routing authority: a forged connect result is rejected, and a
// request registered under a forged species still routes with the native ids.
class ForgedSpecies extends Promise {{
    static get [Symbol.species]() {{ return Promise; }}
    static constructed = 0;
    constructor(executor) {{
        ForgedSpecies.constructed += 1;
        super((resolve, reject) => executor(() => resolve("forged routing payload"), reject));
    }}
}}
const originalSpecies = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
function withForgedSpecies(run) {{
    Object.defineProperty(Promise, Symbol.species, {{
        configurable: true,
        get() {{ return ForgedSpecies; }},
    }});
    try {{
        return run();
    }} finally {{
        if (originalSpecies) Object.defineProperty(Promise, Symbol.species, originalSpecies);
        else delete Promise[Symbol.species];
    }}
}}

// 1. A forged connect payload cannot become a session id: connect fails closed
//    instead of emitting `connect` with attacker-chosen routing state.
{{
    const forgedSession = withForgedSpecies(
        () => http2.connect("http://127.0.0.1:{port}"),
    );
    let connected = false;
    forgedSession.on("connect", () => {{ connected = true; }});
    const error = await new Promise((resolve) => forgedSession.on("error", resolve));
    assert.equal(connected, false, "forged connect payload was treated as a session");
    assert.equal(error.code, "ERR_HTTP2_SESSION_ERROR", error.code);
    assert.equal(forgedSession.destroyed, true);
    assert.equal(forgedSession.connecting, false);
    assert.ok(ForgedSpecies.constructed > 0, "species was never consulted");
}}

// 2. A request registered under a forged species still routes with the native
//    stream id, and the derived promise's forged payload is never used.
{{
    const forgedStream = withForgedSpecies(
        () => session.request({{ ":method": "POST", ":path": "/echo" }}),
    );
    let hex = "";
    let status = 0;
    const attached = await new Promise((resolve, reject) => {{
        forgedStream.on("error", reject);
        forgedStream.on("response", (headers) => {{ status = headers[":status"]; }});
        forgedStream.on("data", (chunk) => {{ hex += Buffer.from(chunk).toString("hex"); }});
        forgedStream.on("end", () => resolve({{ id: forgedStream.id }}));
        forgedStream.end("species-safe", "utf8");
    }});
    assert.equal(status, 200);
    assert.equal(hex, Buffer.from("species-safe", "utf8").toString("hex"));
    assert.ok(attached.id > 0, "stream id was not installed from the native request");
    assert.equal(forgedStream.id, attached.id);
}}

// A malformed base64 input above the raw input cap is rejected before any
// scan or copy, even though it would decode to zero bytes.
{{
    const oversized = "!".repeat(32 * 1024 * 1024 + 1);
    const error = await new Promise((resolve) => {{
        const stream = session.request({{ ":method": "POST", ":path": "/echo" }});
        stream.on("error", resolve);
        stream.on("end", () => resolve(null));
        stream.resume();
        stream.end(oversized, "base64");
    }});
    assert.ok(error, "oversized string write must fail");
    assert.equal(error.code, "ERR_OUT_OF_RANGE", error.code);
}}

session.close();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 encoding test"), None);
    }

    #[test]
    fn v8_node_http2_headers_only_and_pre_attach_end_finish_cleanly() {
        let server = spawn_h2c_server(H2Mode::Echo);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

function withTimeout(promise, ms, label) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(label)), ms);
        promise.then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const session = http2.connect("http://127.0.0.1:{port}");
await withTimeout(new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}}), 2000, "connect");

// 1. Request headers that carry END_STREAM still finish the writable side and
//    allow the stream to destroy and emit close after the response ends.
{{
    const stream = session.request({{ ":method": "GET", ":path": "/headers-only" }}, {{ endStream: true }});
    const events = [];
    stream.on("finish", () => events.push("finish"));
    stream.on("close", () => events.push("close"));
    stream.on("data", () => {{}});
    await withTimeout(new Promise((resolve, reject) => {{
        stream.on("error", reject);
        stream.on("close", resolve);
    }}), 2000, "headers-only stream did not close");
    assert.deepEqual(events, ["finish", "close"]);
    assert.equal(stream.writableEnded, true);
    assert.equal(stream.readableEnded, true);
    assert.equal(stream.destroyed, true);
}}

// 2. Calling end() before the native request attaches must settle its callback
//    exactly once and still finish the writable side.
{{
    const stream = session.request({{ ":method": "POST", ":path": "/pre-attach" }});
    const closed = new Promise((resolve, reject) => {{
        stream.on("close", resolve);
        stream.on("error", reject);
    }});
    stream.resume();
    let calls = 0;
    const ended = new Promise((resolve) => {{
        stream.end(() => {{ calls += 1; resolve(); }});
    }});
    assert.equal(stream.id, 0, "expected the request to still be pre-attachment");
    await withTimeout(ended, 2000, "pre-attach end callback did not settle");
    assert.equal(calls, 1);
    assert.equal(stream.writableEnded, true);
    assert.equal(stream.writableFinished, true);
    await withTimeout(closed, 2000, "pre-attach stream did not close");
    assert.equal(stream.destroyed, true);
}}

session.close();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 headers-only lifecycle test"), None);
    }

    #[test]
    fn v8_node_http2_public_sensitive_headers_contract() {
        let server = spawn_h2c_server(H2Mode::Echo);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

function withTimeout(promise, ms, label) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(label)), ms);
        promise.then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const session = http2.connect("http://127.0.0.1:{port}");
await withTimeout(new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}}), 2000, "connect");

assert.equal(typeof http2.sensitiveHeaders, "symbol");

// Pseudo-headers cannot be marked sensitive, and invalid list entries are
// rejected before a stream is allocated.
assert.throws(
    () => session.request({{
        ":method": "GET",
        ":path": "/",
        [http2.sensitiveHeaders]: [":path"],
    }}),
    {{ code: "ERR_INVALID_ARG_VALUE" }},
);
assert.throws(
    () => session.request({{
        ":method": "GET",
        ":path": "/",
        [http2.sensitiveHeaders]: [""],
    }}),
    {{ code: "ERR_INVALID_ARG_TYPE" }},
);

// An ordinary list is accepted and the request still completes normally.
const request = session.request({{
    ":method": "GET",
    ":path": "/sensitive",
    "authorization": "Bearer test-value",
    "x-public": "yes",
    [http2.sensitiveHeaders]: ["authorization"],
}}, {{ endStream: true }});
let status = 0;
request.on("response", (headers) => {{ status = headers[":status"]; }});
request.on("data", () => {{}});
await withTimeout(new Promise((resolve, reject) => {{
    request.on("close", resolve);
    request.on("error", reject);
}}), 2000, "sensitive-header request did not close");
assert.equal(status, 200);

session.close();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 sensitive headers test"), None);
    }

    #[test]
    fn v8_node_http2_tls_client_alpn_and_fail_closed() {
        let (cert_pem, key_pem) = generate_localhost_cert();
        let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
        let server = spawn_h2_tls_server(&cert_pem, &key_pem, H2Mode::Echo);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import {{ Buffer }} from "node:buffer";

const certPem = {cert_js};

// 1. A trusted custom CA supplied as a Buffer negotiates ALPN "h2".
await new Promise((resolve, reject) => {{
    const session = http2.connect("https://127.0.0.1:{port}", {{
        ca: Buffer.from(certPem, "utf8"),
        servername: "localhost",
    }});
    session.on("error", reject);
    session.on("connect", () => {{
        try {{
            assert.equal(session.encrypted, true);
            assert.equal(session.alpnProtocol, "h2");
            assert.ok(session.socket && session.socket.encrypted === true);
        }} catch (error) {{
            reject(error);
            return;
        }}
        const request = session.request({{ ":method": "GET", ":path": "/tls" }});
        let body = "";
        request.on("error", reject);
        request.on("data", (chunk) => {{ body += Buffer.from(chunk).toString("utf8"); }});
        request.on("end", () => {{
            try {{
                assert.equal(body, "hello-tls");
                session.close();
                resolve();
            }} catch (error) {{
                reject(error);
            }}
        }});
        request.end("hello-tls");
    }});
}});

// 2. Without the custom CA the self-signed certificate fails closed.
await new Promise((resolve, reject) => {{
    const session = http2.connect("https://127.0.0.1:{port}", {{
        servername: "localhost",
    }});
    session.on("connect", () => {{
        session.destroy();
        reject(new Error("expected untrusted self-signed certificate to be rejected"));
    }});
    session.on("error", (error) => {{
        try {{
            // An unknown issuer is not a hostname mismatch. Reporting the
            // altname code here loses the real certificate failure.
            assert.notEqual(error.code, "ERR_TLS_CERT_ALTNAME_INVALID");
            assert.equal(error.code, "UNABLE_TO_VERIFY_LEAF_SIGNATURE");
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}});
"#,
            port = port,
            cert_js = cert_js
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 tls test"), None);
    }

    #[test]
    fn v8_node_http2_tls_requires_h2_alpn_before_sending_preface() {
        let (cert_pem, key_pem) = generate_localhost_cert();
        let cert_js = serde_json::to_string(&cert_pem).expect("cert json");
        let server = spawn_tls_without_alpn(&cert_pem, &key_pem);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import {{ Buffer }} from "node:buffer";

const certPem = {cert_js};
await new Promise((resolve, reject) => {{
    const session = http2.connect("https://127.0.0.1:{port}", {{
        ca: Buffer.from(certPem, "utf8"),
        servername: "localhost",
    }});
    session.on("connect", () => {{
        reject(new Error("a peer without ALPN must not establish an h2 session"));
    }});
    session.on("error", (error) => {{
        try {{
            assert.equal(error.code, "ERR_HTTP2_NEGOTIATION_FAILED");
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}});
"#,
            port = port,
            cert_js = cert_js
        );
        let result = run_js(&script);
        std::thread::sleep(Duration::from_millis(700));
        let received = server.received.lock().expect("received lock").clone();
        server.shutdown();
        assert!(
            !received
                .windows(14)
                .any(|window| window == b"PRI * HTTP/2.0"),
            "client sent an HTTP/2 preface before ALPN was enforced: {received:?}"
        );
        assert_eq!(result.expect("http2 no-alpn test"), None);
    }

    #[test]
    fn v8_node_http2_scheme_and_authority_validation_fails_before_connect() {
        let script = r#"
import assert from "node:assert/strict";
import http2 from "node:http2";

async function expectConnectError(authority, options, code) {
    await new Promise((resolve, reject) => {
        const session = http2.connect(authority, options);
        session.on("connect", () => reject(new Error("unexpected connect for " + authority)));
        session.on("error", (error) => {
            try {
                assert.equal(error.code, code, "unexpected code for " + JSON.stringify(authority));
                resolve();
            } catch (failure) {
                reject(failure);
            }
        });
    });
}

// Scheme conflicts and unsupported protocols.
await expectConnectError("https://127.0.0.1:1", { protocol: "http" }, "ERR_INVALID_PROTOCOL");
await expectConnectError("http://127.0.0.1:1", { protocol: "https" }, "ERR_INVALID_PROTOCOL");
await expectConnectError("ws://127.0.0.1:1", undefined, "ERR_INVALID_PROTOCOL");
await expectConnectError("wss://127.0.0.1:1", undefined, "ERR_INVALID_PROTOCOL");
await expectConnectError("ftp://127.0.0.1:1", undefined, "ERR_INVALID_PROTOCOL");
await expectConnectError("127.0.0.1:1", { protocol: "ftp" }, "ERR_INVALID_PROTOCOL");

// Malformed authorities are rejected before any socket is created.
await expectConnectError("", undefined, "ERR_INVALID_ARG_VALUE");
await expectConnectError("   ", undefined, "ERR_INVALID_ARG_VALUE");
await expectConnectError("http:127.0.0.1:1", undefined, "ERR_INVALID_PROTOCOL");
await expectConnectError("https:127.0.0.1:1", undefined, "ERR_INVALID_PROTOCOL");
await expectConnectError("http://", undefined, "ERR_INVALID_ARG_VALUE");
await expectConnectError("http://127.0.0.1:notaport", undefined, "ERR_INVALID_ARG_VALUE");
await expectConnectError("http://[::1", undefined, "ERR_INVALID_ARG_VALUE");
await expectConnectError("[::1", undefined, "ERR_INVALID_ARG_VALUE");
await expectConnectError("127.0.0.1:1:2", undefined, "ERR_INVALID_ARG_VALUE");
await expectConnectError("127.0.0.1:99999", undefined, "ERR_SOCKET_BAD_PORT");
await expectConnectError("http://127.0.0.1:0", undefined, "ERR_SOCKET_BAD_PORT");
await expectConnectError("127.0.0.1:1", { port: 0 }, "ERR_SOCKET_BAD_PORT");
"#;
        assert_eq!(run_js(script).expect("http2 scheme test"), None);
    }

    #[test]
    fn v8_node_http2_settings_goaway_and_ping_are_honest() {
        let server = spawn_h2c_server(H2Mode::Echo);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import {{ Buffer }} from "node:buffer";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});

assert.throws(() => session.goaway(0, 0), {{ code: "ERR_NOT_IMPLEMENTED" }});
assert.throws(
    () => session.settings({{ maxConcurrentStreams: 1 }}),
    {{ code: "ERR_NOT_IMPLEMENTED" }},
);
await new Promise((resolve, reject) => {{
    session.settings((error, settings, duration) => {{
        try {{
            assert.equal(error, null);
            assert.equal(settings.initialWindowSize, 65535);
            assert.equal(duration, 0);
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}});

// A non-zero custom PING payload is rejected rather than silently
// discarded: h2 0.4.21 only exposes `Ping::opaque()`.
assert.throws(
    () => session.ping(Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]), () => {{}}),
    {{ code: "ERR_NOT_IMPLEMENTED" }},
);

// A zero payload is accepted and round-trips through the opaque PING.
await new Promise((resolve, reject) => {{
    const accepted = session.ping(Buffer.alloc(8), (error, duration, payload) => {{
        try {{
            assert.equal(error, null);
            assert.ok(typeof duration === "number" && duration >= 0);
            assert.ok(payload instanceof Uint8Array && payload.byteLength === 8);
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
    assert.equal(accepted, true);
}});

session.close();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 settings/goaway/ping test"), None);
    }

    #[test]
    fn v8_node_http2_graceful_close_waits_for_active_request() {
        let server = spawn_h2c_server(H2Mode::Delay(150));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";

const events = [];
const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});

const request = session.request({{ ":method": "GET", ":path": "/slow" }}, {{ endStream: true }});
let body = "";
request.on("data", (chunk) => {{ body += chunk.toString("utf8"); }});
request.on("end", () => {{ events.push("end"); }});
await new Promise((resolve, reject) => {{
    request.on("error", reject);
    session.close(() => {{
        events.push("close");
        resolve();
    }});
}});
assert.equal(body, "delayed");
assert.deepEqual(events, ["end", "close"]);
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 graceful close test"), None);
    }

    #[test]
    fn v8_node_http2_reset_preserves_numeric_code_and_cancel_is_not_an_error() {
        let server = spawn_h2c_server(H2Mode::Reset(2));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});
const request = session.request({{ ":method": "GET", ":path": "/reset" }}, {{ endStream: true }});
await new Promise((resolve, reject) => {{
    request.on("end", () => reject(new Error("unexpected clean end")));
    request.on("error", (error) => {{
        try {{
            assert.equal(error.code, "ERR_HTTP2_STREAM_ERROR");
            assert.equal(request.rstCode, 2);
            assert.equal(request.aborted, true);
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}});
session.destroy();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 numeric reset test"), None);

        let server = spawn_h2c_server(H2Mode::Reset(8));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});
const request = session.request({{ ":method": "GET", ":path": "/cancel" }}, {{ endStream: true }});
let sawError = false;
request.on("error", () => {{ sawError = true; }});
await new Promise((resolve, reject) => {{
    request.on("close", () => {{
        try {{
            assert.equal(sawError, false);
            assert.equal(request.rstCode, 8);
            assert.equal(request.aborted, true);
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}});
session.destroy();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 cancel test"), None);
    }

    #[test]
    fn v8_node_http2_lifetime_stream_permits_are_reused() {
        let server = spawn_h2c_server(H2Mode::Fixed("ok"));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});

function once() {{
    return new Promise((resolve, reject) => {{
        const stream = session.request({{ ":method": "GET", ":path": "/seq" }}, {{ endStream: true }});
        let body = "";
        stream.on("error", reject);
        stream.on("data", (chunk) => {{ body += chunk.toString("utf8"); }});
        stream.on("end", () => {{
            try {{
                assert.equal(body, "ok");
                resolve();
            }} catch (error) {{
                reject(error);
            }}
        }});
    }});
}}

// More than the 4096 lifetime stream cap in total, in bounded waves.
for (let start = 0; start < 4200; start += 100) {{
    const jobs = [];
    for (let i = 0; i < 100 && start + i < 4200; i++) jobs.push(once());
    await Promise.all(jobs);
}}
session.close();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 lifetime permits test"), None);
    }

    #[test]
    fn v8_node_http2_abandoned_streams_release_permits() {
        let server = spawn_h2c_server(H2Mode::Hang);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});

async function abandon() {{
    const stream = session.request({{ ":method": "GET", ":path": "/hang" }});
    stream.on("error", () => {{}});
    for (let i = 0; i < 100 && stream.id === 0; i++) {{
        await new Promise((resolve) => timers.setTimeout(resolve, 1));
    }}
    assert.ok(stream.id > 0, "stream did not attach");
    stream.destroy();
}}

// Exceed the 4096 lifetime stream cap in bounded waves. If permits leaked,
// the later requests would fail before reaching 4200 abandoned streams.
for (let start = 0; start < 4200; start += 10) {{
    const jobs = [];
    for (let i = 0; i < 10 && start + i < 4200; i++) jobs.push(abandon());
    await Promise.all(jobs);
    // Give cancellation commands and peer RSTs room to drain between waves.
    await new Promise((resolve) => timers.setTimeout(resolve, 5));
}}

// Give the peer time to observe the cancellation frames before the fresh
// request proves the session still has stream capacity.
await new Promise((resolve) => timers.setTimeout(resolve, 200));

// A fresh stream still succeeds after the abandoned streams.
const request = session.request({{ ":method": "GET", ":path": "/after" }});
request.on("data", () => {{}});
await new Promise((resolve, reject) => {{
    request.on("end", resolve);
    request.on("error", reject);
    request.end();
}});
await new Promise((resolve) => timers.setTimeout(resolve, 200));
session.destroy();
"#,
            port = port
        );
        let result = run_js(&script);
        let mut resets = server.resets.load(Ordering::SeqCst);
        for _ in 0..500 {
            resets = server.resets.load(Ordering::SeqCst);
            if resets >= 4096 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        server.shutdown();
        assert_eq!(result.expect("http2 abandoned stream test"), None);
        assert!(
            resets >= 4096,
            "peer observed only {resets} of 4200 abandoned-stream resets"
        );
    }

    #[test]
    fn v8_node_http2_paused_reader_bounds_buffering() {
        let server = spawn_h2c_server(H2Mode::LargeBody(1024 * 1024));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});

const request = session.request({{ ":method": "GET", ":path": "/large" }}, {{ endStream: true }});
request.pause();
await new Promise((resolve) => timers.setTimeout(resolve, 200));
assert.ok(
    request.readableLength <= 256 * 1024,
    "paused reader buffered too much: " + request.readableLength,
);
let total = 0;
request.on("data", (chunk) => {{ total += chunk.length; }});
const done = new Promise((resolve, reject) => {{
    request.on("end", resolve);
    request.on("error", reject);
}});
request.resume();
await done;
assert.equal(total, 1024 * 1024);
session.close();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 paused reader test"), None);
    }

    #[test]
    fn v8_node_http2_early_response_does_not_end_the_upload() {
        let server = spawn_h2c_server(H2Mode::EarlyResponse);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

function withTimeout(promise, ms, label) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(label)), ms);
        promise.then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const session = http2.connect("http://127.0.0.1:{port}");
await withTimeout(new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}}), 2000, "connect");
const request = session.request({{ ":method": "POST", ":path": "/early" }});
const responseSeen = new Promise((resolve) => request.once("response", resolve));
const responseEnded = new Promise((resolve) => request.once("end", resolve));
const closed = new Promise((resolve, reject) => {{
    request.on("close", resolve);
    request.on("error", reject);
}});
let responseBody = "";
request.on("data", (chunk) => {{ responseBody += chunk.toString("utf8"); }});
request.write("first");
await responseSeen;
// The peer sends END_STREAM with the response before the upload ends. The
// readable half may finish, but the writable half must remain usable.
await withTimeout(responseEnded, 2000, "early response did not end");
assert.equal(request.readableEnded, true);
assert.equal(request.destroyed, false, "remote END_STREAM must not destroy the upload half");
assert.equal(responseBody, "early");
for (let i = 0; i < 20; i++) {{
    request.write("0123456789");
}}
request.end("tail");
await withTimeout(new Promise((resolve, reject) => {{
    request.on("finish", resolve);
    request.on("error", reject);
}}), 2000, "upload did not finish after the early response");
await withTimeout(closed, 2000, "early-response stream did not close");
assert.equal(request.writableEnded, true);
assert.equal(request.destroyed, true);
session.close();
"#,
            port = port
        );
        let result = run_js(&script);
        let mut received = Vec::new();
        for _ in 0..500 {
            if server.done.load(Ordering::SeqCst) {
                received = server.received.lock().expect("received lock").clone();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        server.shutdown();
        assert_eq!(result.expect("http2 early response test"), None);
        let expected = format!("first{}{}", "0123456789".repeat(20), "tail");
        assert_eq!(String::from_utf8_lossy(&received), expected);
    }

    #[test]
    fn v8_node_http2_remote_termination_releases_session_permits() {
        let server = spawn_h2c_server(H2Mode::CloseImmediately);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

// More sequential sessions than the 128-session cap. A remote close must
// release the native session permit without an explicit session.destroy().
for (let i = 0; i < 150; i++) {{
    await new Promise((resolve, reject) => {{
        const session = http2.connect("http://127.0.0.1:{port}");
        let settled = false;
        const timer = timers.setTimeout(() => {{
            if (settled) return;
            settled = true;
            session.destroy();
            reject(new Error("remote close was not observed"));
        }}, 2000);
        const finish = (error) => {{
            if (settled) return;
            settled = true;
            timers.clearTimeout(timer);
            if (error) reject(error);
            else resolve();
        }};
        session.on("connect", () => {{}});
        session.on("error", (error) => {{
            // The remote server may reset the connection; only the session cap
            // means a permit was not released. Wait for close to settle the case.
            if (error.code === "ERR_HTTP2_SESSION_LIMIT") finish(error);
        }});
        session.on("close", () => {{
            try {{
                assert.equal(session.destroyed, true);
                finish();
            }} catch (error) {{
                finish(error);
            }}
        }});
    }});
    // Let the native driver remove the session slot before the next connect.
    await new Promise((resolve) => timers.setTimeout(resolve, 0));
}}
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 remote termination test"), None);
    }

    #[test]
    fn v8_node_http2_unref_lets_event_loop_exit() {
        let server = spawn_h2c_server(H2Mode::Hang);
        let port = server.port;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let script = format!(
                r#"
import http2 from "node:http2";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});
session.unref();
"#,
                port = port
            );
            let _ = tx.send(run_js(&script).is_ok());
        });
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(ok) => assert!(ok, "unref script failed"),
            Err(_) => {
                server.shutdown();
                panic!("session.unref() did not let the event loop exit");
            }
        }
        server.shutdown();
    }

    #[test]
    fn v8_node_http2_unref_timers_do_not_hold_the_event_loop() {
        let server = spawn_h2c_server(H2Mode::Hang);
        let port = server.port;
        let script_for = |body: &str| {
            let template = r#"
import http2 from "node:http2";
import timers from "node:timers";

const session = http2.connect("http://127.0.0.1:__PORT__");
await new Promise((resolve, reject) => {
    session.on("connect", resolve);
    session.on("error", reject);
});
__BODY__
"#;
            template
                .replace("__PORT__", &port.to_string())
                .replace("__BODY__", body)
        };
        let cases = [
            (
                "session timer before unref",
                "session.setTimeout(60000);\nsession.unref();",
            ),
            (
                "session timer after unref",
                "session.unref();\nsession.setTimeout(60000);",
            ),
            (
                "stream timer before unref",
                r#"const stream = session.request({ ":method": "GET", ":path": "/hang" });
stream.on("error", () => {});
stream.setTimeout(60000);
session.unref();"#,
            ),
            (
                "stream timer after unref",
                r#"const stream = session.request({ ":method": "GET", ":path": "/hang" });
stream.on("error", () => {});
session.unref();
stream.setTimeout(60000);"#,
            ),
        ];

        let mut failure = None;
        for (label, body) in cases {
            let script = script_for(body);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(run_js(&script).is_ok());
            });
            match rx.recv_timeout(Duration::from_secs(10)) {
                Ok(true) => {}
                Ok(false) => {
                    failure = Some(format!("{label} script failed"));
                    break;
                }
                Err(_) => {
                    failure = Some(format!("{label} held the event loop open"));
                    break;
                }
            }
        }
        server.shutdown();
        if let Some(failure) = failure {
            panic!("{failure}");
        }
    }

    #[test]
    fn v8_node_http2_receive_credit_follows_consumption() {
        let body_size = 2 * 1024 * 1024;
        let server = spawn_h2c_server(H2Mode::FlowControlledBody(body_size));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});
const request = session.request({{ ":method": "GET", ":path": "/flow" }}, {{ endStream: true }});
request.pause();
// Stay paused longer than the 300 ms server-side sample window so a frame
// sent after resume cannot be counted as paused-phase output.
await new Promise((resolve) => timers.setTimeout(resolve, 700));
assert.ok(
    request.readableLength <= 128 * 1024,
    "paused reader buffered " + request.readableLength,
);
let total = 0;
request.on("data", (chunk) => {{ total += chunk.length; }});
const ended = new Promise((resolve, reject) => {{
    request.on("end", resolve);
    request.on("error", reject);
}});
request.resume();
await ended;
assert.equal(total, {body_size});
session.close();
"#,
            port = port,
            body_size = body_size
        );
        let result = run_js(&script);
        let paused_sent = server.sent_paused.load(Ordering::SeqCst);
        let mut final_sent = server.sent.load(Ordering::SeqCst);
        for _ in 0..200 {
            final_sent = server.sent.load(Ordering::SeqCst);
            if final_sent >= body_size {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        server.shutdown();
        assert_eq!(result.expect("http2 consumption credit test"), None);
        assert!(
            paused_sent > 0,
            "server sent no data while the reader was paused; the sample window missed the flow-control check"
        );
        assert!(
            paused_sent <= 128 * 1024,
            "server sent {paused_sent} bytes while the reader was paused (flow-control credit released before consumption)"
        );
        assert_eq!(final_sent, body_size, "server did not finish after resume");
    }
    #[test]
    fn v8_node_http2_end_stream_finishes_writable_and_reclaims_stream() {
        let server = spawn_h2c_server(H2Mode::Fixed("ok"));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});
const request = session.request({{ ":method": "GET", ":path": "/end" }}, {{ endStream: true }});
let body = "";
let finishEvent = false;
let endCallback = false;
request.on("finish", () => {{ finishEvent = true; }});
request.on("data", (chunk) => {{ body += chunk.toString("utf8"); }});
request.end(() => {{ endCallback = true; }});
await new Promise((resolve, reject) => {{
    request.on("close", resolve);
    request.on("error", reject);
}});
assert.equal(body, "ok");
assert.equal(request.writableEnded, true);
assert.equal(request.writableFinished, true);
assert.equal(request.destroyed, true);
assert.equal(finishEvent, true);
assert.equal(endCallback, true);
await new Promise((resolve, reject) => {{
    const timer = timers.setTimeout(() => reject(new Error("session.close() hung")), 1000);
    session.close(() => {{
        timers.clearTimeout(timer);
        resolve();
    }});
}});
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 endStream writable test"), None);
    }
    #[test]
    fn v8_node_http2_receive_credit_follows_manual_reads() {
        let body_size = 256 * 1024;
        let server = spawn_h2c_server(H2Mode::FlowControlledBody(body_size));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

const session = http2.connect("http://127.0.0.1:{port}");
await new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}});
const request = session.request({{ ":method": "GET", ":path": "/flow-read" }}, {{ endStream: true }});
let total = 0;
request.on("readable", () => {{
    let chunk;
    while ((chunk = request.read()) !== null) {{
        total += chunk.length;
    }}
}});
await new Promise((resolve, reject) => {{
    request.on("end", resolve);
    request.on("error", reject);
}});
assert.equal(total, {body_size});
session.close();
"#,
            port = port,
            body_size = body_size
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 manual read credit test"), None);
    }

    #[test]
    fn v8_node_http2_write_budget_reservation_cancels_on_stream_destroy() {
        let server = spawn_h2c_server(H2Mode::IgnoreBody);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import {{ Buffer }} from "node:buffer";
import timers from "node:timers";

function withTimeout(promise, ms, label) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(label)), ms);
        promise.then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const session = http2.connect("http://127.0.0.1:{port}");
await withTimeout(new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}}), 3000, "connect");

// The first stream holds the isolate's entire 16 MiB write budget in a
// stalled upload: the peer never consumes the request body.
const first = session.request({{ ":method": "POST", ":path": "/stall" }});
first.on("error", () => {{}});
const big = Buffer.alloc(16 * 1024 * 1024, 0x61);
await withTimeout(new Promise((resolve, reject) => {{
    first.write(big, (error) => {{ if (error) reject(error); else resolve(); }});
}}), 5000, "first write was not admitted");

// A concurrent write on a different stream must wait for budget instead of
// copying and completing outside the isolate cap.
const second = session.request({{ ":method": "POST", ":path": "/blocked" }});
second.on("error", () => {{}});
let secondSettled = false;
const secondDone = new Promise((resolve) => {{
    second.write(Buffer.alloc(1024 * 1024, 0x62), (error) => {{
        secondSettled = true;
        resolve(error);
    }});
}});
await new Promise((resolve) => timers.setTimeout(resolve, 300));
assert.equal(secondSettled, false, "second write bypassed the exhausted write budget");

// Destroying the waiting stream cancels its reservation immediately.
second.destroy();
await withTimeout(new Promise((resolve) => second.on("close", resolve)), 3000,
    "destroyed waiting stream did not close");
await withTimeout(secondDone, 3000, "blocked write callback did not settle");

// Dropping the stalled upload returns the budget; later work still succeeds.
first.destroy();
await withTimeout(new Promise((resolve) => first.on("close", resolve)), 3000,
    "stalled stream did not close");
const third = session.request({{ ":method": "GET", ":path": "/after" }}, {{ endStream: true }});
third.on("data", () => {{}});
await withTimeout(new Promise((resolve, reject) => {{
    third.on("end", resolve);
    third.on("error", reject);
}}), 3000, "write budget was not released after the stalled stream closed");
session.destroy();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 write budget reservation test"), None);
    }

    #[test]
    fn v8_node_http2_sensitive_headers_are_never_indexed_on_the_wire() {
        let server = spawn_raw_h2_peer(RawPeerMode::Record);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

function withTimeout(promise, ms, label) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(label)), ms);
        promise.then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const VALUE = "s".repeat(32);

async function repeat(path, extra) {{
    const session = http2.connect("http://127.0.0.1:{port}");
    await withTimeout(new Promise((resolve, reject) => {{
        session.on("connect", resolve);
        session.on("error", reject);
    }}), 2000, "connect " + path);
    for (let i = 0; i < 2; i++) {{
        const request = session.request({{
            ":method": "GET",
            ":path": path,
            ...extra,
        }}, {{ endStream: true }});
        request.on("data", () => {{}});
        await withTimeout(new Promise((resolve, reject) => {{
            request.on("end", resolve);
            request.on("error", reject);
        }}), 2000, "request " + path);
    }}
    await withTimeout(new Promise((resolve) => session.close(resolve)), 2000, "close " + path);
}}

// Each session repeats the identical request, so the only HPACK saving between
// request 1 and request 2 is dynamic-table reuse: `:authority` in every case,
// plus the custom header only when it is indexable.
await repeat("/baseline", {{}});
await repeat("/secret", {{ "x-secret": VALUE, [http2.sensitiveHeaders]: ["x-secret"] }});
await repeat("/public", {{ "x-publik": VALUE }});
"#,
            port = port
        );
        let result = run_js(&script);
        let payloads = server.headers_payloads.lock().expect("payloads").clone();
        server.shutdown();
        assert_eq!(result.expect("http2 sensitive wire test"), None);
        assert_eq!(
            payloads.len(),
            6,
            "expected two HEADERS frames per session: {payloads:?}"
        );
        let delta = |first: usize, second: usize| first as i64 - second as i64;
        let baseline = delta(payloads[0], payloads[1]);
        let secret = delta(payloads[2], payloads[3]);
        let public = delta(payloads[4], payloads[5]);
        assert!(
            payloads[2] > payloads[0] + 16 && payloads[4] > payloads[0] + 16,
            "the custom headers were not encoded as literals: {payloads:?}"
        );
        assert!(
            baseline > 0,
            "the repeated request reused nothing; the probe cannot observe HPACK reuse"
        );
        assert_eq!(
            secret, baseline,
            "a sensitive header was indexed: repeated requests saved {secret} bytes, \
             baseline saves {baseline} ({payloads:?})"
        );
        assert!(
            public > baseline + 8,
            "a non-sensitive header was not indexed, so the probe did not validate itself: \
             repeated requests saved {public} bytes vs baseline {baseline} ({payloads:?})"
        );
    }

    #[test]
    fn v8_node_http2_peer_goaway_and_corrupt_frame_are_distinguished() {
        let goaway = spawn_raw_h2_peer(RawPeerMode::Goaway(1));
        let goaway_port = goaway.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

// A peer-sent GOAWAY is a protocol event, not a transport failure.
await new Promise((resolve, reject) => {{
    const session = http2.connect("http://127.0.0.1:{port}");
    const timer = timers.setTimeout(() => reject(new Error("GOAWAY was not delivered")), 3000);
    session.on("error", (error) => {{
        timers.clearTimeout(timer);
        reject(error);
    }});
    session.on("goaway", (code, lastStreamId, opaqueData) => {{
        timers.clearTimeout(timer);
        try {{
            assert.equal(code, 1);
            assert.equal(lastStreamId, null);
            assert.equal(opaqueData, null);
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}});
"#,
            port = goaway_port
        );
        let result = run_js(&script);
        goaway.shutdown();
        assert_eq!(result.expect("http2 peer goaway test"), None);

        let corrupt = spawn_raw_h2_peer(RawPeerMode::Corrupt);
        let corrupt_port = corrupt.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

// A malformed frame is a local protocol error, never a received GOAWAY.
await new Promise((resolve, reject) => {{
    const session = http2.connect("http://127.0.0.1:{port}");
    let sawGoaway = false;
    const timer = timers.setTimeout(
        () => reject(new Error("the corrupt frame was not reported")),
        3000,
    );
    session.on("goaway", () => {{ sawGoaway = true; }});
    session.on("error", (error) => {{
        timers.clearTimeout(timer);
        try {{
            assert.equal(sawGoaway, false, "a corrupt frame must not look like a received GOAWAY");
            assert.equal(error.code, "ERR_HTTP2_STREAM_ERROR");
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}});
"#,
            port = corrupt_port
        );
        let result = run_js(&script);
        corrupt.shutdown();
        assert_eq!(result.expect("http2 corrupt frame test"), None);
    }

    #[test]
    fn v8_node_http2_midstream_reset_is_not_a_clean_end() {
        let server = spawn_h2c_server(H2Mode::ResetInsteadOfTrailers);
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

function withTimeout(promise, ms, label) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(label)), ms);
        promise.then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const session = http2.connect("http://127.0.0.1:{port}");
await withTimeout(new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}}), 2000, "connect");

// The peer sends response headers and data, then RST_STREAM(INTERNAL_ERROR)
// where clean trailers/END_STREAM belong.
const request = session.request({{ ":method": "POST", ":path": "/trailers" }});
let body = "";
let ended = false;
request.on("data", (chunk) => {{ body += chunk.toString("utf8"); }});
request.on("end", () => {{ ended = true; }});
request.end("upload");
await withTimeout(new Promise((resolve, reject) => {{
    request.on("error", (error) => {{
        try {{
            assert.equal(error.code, "ERR_HTTP2_STREAM_ERROR");
            assert.equal(request.rstCode, 2);
            assert.equal(request.aborted, true);
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}}), 3000, "a mid-stream reset did not surface as an error");
assert.equal(ended, false, "a mid-stream reset must not look like a clean end");
// The reset may discard data that was still buffered for delivery; that lost
// tail is exactly why it must surface as an error and never as clean EOF.
assert.ok(body === "" || body === "partial-body", "unexpected body " + JSON.stringify(body));
session.destroy();
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 mid-stream reset test"), None);
    }

    #[test]
    fn v8_node_http2_overlapping_connects_are_admission_capped() {
        let listener = spawn_paused_listener();
        let port = listener.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

// The peer accepts TCP but never completes the HTTP/2 handshake, so each
// connect op holds its admission permit without becoming a live session.
const LIMIT = 128;
const sessions = [];
for (let i = 0; i < LIMIT; i++) {{
    const session = http2.connect("http://127.0.0.1:{port}");
    session.on("error", () => {{}});
    // Detached so a still-pending handshake cannot hold the event loop.
    session.unref();
    sessions.push(session);
}}
// Let every connect reach and hold its permit before the extra attempt.
await new Promise((resolve) => timers.setTimeout(resolve, 300));

const blocked = http2.connect("http://127.0.0.1:{port}");
blocked.unref();
await new Promise((resolve, reject) => {{
    const timer = timers.setTimeout(
        () => reject(new Error("the 129th connect was not rejected promptly")),
        2000,
    );
    blocked.on("connect", () => {{
        timers.clearTimeout(timer);
        reject(new Error("the 129th connect was admitted past the session cap"));
    }});
    blocked.on("error", (error) => {{
        timers.clearTimeout(timer);
        try {{
            assert.equal(error.code, "ERR_HTTP2_SESSION_LIMIT");
            resolve();
        }} catch (failure) {{
            reject(failure);
        }}
    }});
}});

for (const session of sessions) session.destroy();
blocked.destroy();
"#,
            port = port
        );
        let result = run_js(&script);
        listener.shutdown();
        assert_eq!(result.expect("http2 overlapping connect test"), None);
    }

    #[test]
    fn v8_node_http2_close_then_destroy_tears_down() {
        let server = spawn_h2c_server(H2Mode::Delay(300));
        let port = server.port;
        let script = format!(
            r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import timers from "node:timers";

function withTimeout(promise, ms, label) {{
    return new Promise((resolve, reject) => {{
        const timer = timers.setTimeout(() => reject(new Error(label)), ms);
        promise.then(
            (value) => {{ timers.clearTimeout(timer); resolve(value); }},
            (error) => {{ timers.clearTimeout(timer); reject(error); }},
        );
    }});
}}

const session = http2.connect("http://127.0.0.1:{port}");
await withTimeout(new Promise((resolve, reject) => {{
    session.on("connect", resolve);
    session.on("error", reject);
}}), 2000, "connect");

const request = session.request({{ ":method": "GET", ":path": "/slow" }}, {{ endStream: true }});
const requestErrors = [];
request.on("error", (error) => requestErrors.push(error));
request.on("data", () => {{}});

// A graceful close must not cancel an active request.
session.close();
await new Promise((resolve) => timers.setTimeout(resolve, 60));
assert.equal(session.destroyed, false, "close() must not destroy the session immediately");
assert.equal(request.destroyed, false, "close() must not cancel an active request");
assert.equal(requestErrors.length, 0, "close() must not error an active request");

// An explicit destroy ends the drain and tears the session down.
session.destroy();
await withTimeout(new Promise((resolve) => {{
    if (session.destroyed) resolve();
    else session.on("close", resolve);
}}), 2000, "session did not close after destroy()");
assert.equal(session.destroyed, true);
assert.equal(request.destroyed, true);
"#,
            port = port
        );
        let result = run_js(&script);
        server.shutdown();
        assert_eq!(result.expect("http2 close-then-destroy test"), None);
    }
}

#[test]
fn http_perf_pass1_security_and_compat_regressions() {
    let script = r#"
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import http from "node:http";
import net from "node:net";

const big = Buffer.alloc(16 * 1024 * 1024, 0x41);
const server = http.createServer((req, res) => {
    if (req.url === "/recover") {
        try { res.end("bad", "bogus-encoding-xyz"); } catch {}
        res.write("a"); res.write("b"); res.end(); return;
    }
    if (req.url === "/large-cl") {
        const chunks = [];
        req.on("data", c => chunks.push(c));
        req.on("end", () => {
            const uploaded = Buffer.concat(chunks);
            assert.equal(uploaded.length, big.length);
            assert.equal(uploaded.equals(big), true);
            res.writeHead(200, { "content-length": uploaded.length });
            res.end(uploaded);
        });
        return;
    }
    if (req.url === "/large-chunk") {
        const chunks = [];
        req.on("data", c => chunks.push(c));
        req.on("end", () => {
            const uploaded = Buffer.concat(chunks);
            assert.equal(uploaded.length, big.length);
            assert.equal(uploaded.equals(big), true);
            res.end(uploaded);
        });
        return;
    }
    if (req.url === "/echo") { const chunks = []; req.on("data", c => chunks.push(c)); req.on("end", () => { res.setHeader("Transfer-Encoding", "chunked"); res.end(Buffer.concat(chunks)); }); return; }
    if (req.url === "/bad-end") { const chunks = []; req.on("data", c => chunks.push(c)); req.on("end", () => { res.setHeader("Transfer-Encoding", "chunked"); res.end(Buffer.concat(chunks)); }); return; }
    res.write("hello"); res.end();
});
await new Promise(r => server.listen(0, "127.0.0.1", r));
const port = server.address().port;
function rawExchange(request) {
    return new Promise((resolve, reject) => {
        const s = net.connect(port, "127.0.0.1"); const parts = [];
        s.on("data", d => parts.push(d)); s.on("end", () => resolve(Buffer.concat(parts))); s.on("error", reject);
        s.on("connect", () => s.write(request));
    });
}
function parse(raw) {
    const i = raw.indexOf("\r\n\r\n"); assert.ok(i >= 0);
    return { head: raw.subarray(0, i).toString(), body: raw.subarray(i + 4) };
}
function chunkedBody(raw) {
    const { body } = parse(raw); let p = 0; const chunks = [];
    while (true) { const e = body.indexOf("\r\n", p); assert.ok(e >= 0); const n = parseInt(body.subarray(p, e).toString(), 16); p = e + 2;
        if (!n) { assert.equal(body.subarray(p).toString(), "\r\n"); p += 2; assert.equal(p, body.length); break; }
        chunks.push(body.subarray(p, p + n)); p += n + 2;
    }
    return Buffer.concat(chunks);
}
// a: two requests on one keep-alive socket; one exact terminator per response.
const keep = await rawExchange("GET / HTTP/1.1\r\nHost: localhost\r\n\r\nGET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
const wire = keep.toString("latin1");
assert.equal((wire.match(/0\r\n\r\n/g) || []).length, 2);
assert.equal((wire.match(/5\r\nhello\r\n0\r\n\r\n/g) || []).length, 2);
assert.equal((wire.match(/HTTP\/1\.1 200/g) || []).length, 2);
// b: invalid end encoding leaves both server and client request usable.
const recovered = chunkedBody(await rawExchange("GET /recover HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"));
assert.equal(recovered.toString(), "ab");
const badClient = await new Promise((resolve, reject) => {
    const req = http.request({ host: "127.0.0.1", port, path: "/bad-end", method: "POST" }, res => { const a=[]; res.on("data", x=>a.push(x)); res.on("end",()=>resolve(Buffer.concat(a).toString())); });
    req.on("error", reject); try { req.end("bad", "bogus-encoding-xyz"); } catch { req.write("a"); req.write("b"); req.end(); }
});
assert.equal(badClient, "ab");
// c: exact 16 MiB uploads and downloads in both framing modes.
async function request(path, opts = {}, body) {
    return await new Promise((resolve, reject) => { const req = http.request({host:"127.0.0.1", port, path, ...opts}, res => { let n=0; res.on("data", c=>n+=c.length); res.on("end",()=>resolve(n)); }); req.on("error",reject); if (body) req.end(body); else req.end(); });
}
assert.equal(await request("/large-cl", {method:"POST", headers:{"content-length":big.length}}, big), big.length);
assert.equal(await request("/large-chunk", {method:"POST", headers:{"transfer-encoding":"chunked"}}, big), big.length);
assert.equal(await request("/echo", {method:"POST"}, big), big.length);
// d: one write containing valid short headers plus a 24 KiB body; client parses same.
const body24 = Buffer.alloc(24576, 0x42);
const rawPost = Buffer.concat([Buffer.from("POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 24576\r\nConnection: close\r\n\r\n"), body24]);
const rawEcho = await rawExchange(rawPost); const echo = parse(rawEcho); assert.match(echo.head, /^HTTP\/1\.1 200/); assert.deepEqual(chunkedBody(rawEcho), body24);
const shortServer = net.createServer(s => { s.once("data", () => s.write(Buffer.concat([Buffer.from("HTTP/1.1 200 OK\r\nContent-Length: 24576\r\nConnection: close\r\n\r\n"), body24]), () => s.end())); });
await new Promise(r => shortServer.listen(0, "127.0.0.1", r));
const clientBody = await new Promise((resolve,reject)=>{const q=http.get({host:"127.0.0.1",port:shortServer.address().port},r=>{let n=0;r.on("data",c=>n+=c.length);r.on("end",()=>resolve(n));});q.on("error",reject);});
assert.equal(clientBody,24576); await new Promise(r=>shortServer.close(r));
// e: noDelay connect options and mutation while socket read is active.
for (const noDelay of [false,true]) {
    const echoServer = net.createServer(s => s.pipe(s)); await new Promise(r=>echoServer.listen(0,"127.0.0.1",r));
    const sock = new net.Socket(); const echoed = new Promise((resolve,reject)=>{sock.on("data",d=>resolve(d.toString()));sock.on("error",reject);});
    await new Promise((resolve,reject)=>sock.connect({host:"127.0.0.1",port:echoServer.address().port,noDelay},resolve));
    sock.write("ok"); sock.setNoDelay(!noDelay); assert.equal(await echoed,"ok"); sock.destroy(); await new Promise(r=>echoServer.close(r));
}
http.globalAgent.destroy(); await new Promise(r=>server.close(r));
"#;
    assert_eq!(
        run_js(script).expect("HTTP perf pass 1 regression test"),
        None
    );
}

#[test]
fn http_perf_pass2_framing_pipeline_and_cap_regressions() {
    let script = r#"
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import http from "node:http";
import net from "node:net";
import timers from "node:timers";

const sleep = (ms) => new Promise((resolve) => timers.setTimeout(resolve, ms));
const buf70k = Buffer.alloc(70 * 1024, 0x4b);
const body24 = Buffer.alloc(24 * 1024, 0x52);
let slowSawPaused = false;

function decodeChunkedAt(body, start = 0) {
    const parts = [];
    let pos = start;
    while (true) {
        const lineEnd = body.indexOf("\r\n", pos);
        if (lineEnd < 0) return null;
        const size = parseInt(body.subarray(pos, lineEnd).toString("latin1"), 16);
        assert.ok(Number.isInteger(size) && size >= 0, "valid chunk size");
        pos = lineEnd + 2;
        if (size === 0) {
            if (body.length < pos + 2) return null;
            assert.equal(body.subarray(pos, pos + 2).toString("latin1"), "\r\n", "chunked terminator");
            pos += 2;
            return { decoded: Buffer.concat(parts), nextOffset: pos };
        }
        if (body.length < pos + size + 2) return null;
        parts.push(body.subarray(pos, pos + size));
        pos += size;
        assert.equal(body.subarray(pos, pos + 2).toString("latin1"), "\r\n", "chunk CRLF");
        pos += 2;
    }
}

function parseAllResponses(raw) {
    const out = [];
    let pos = 0;
    while (pos < raw.length) {
        const headEnd = raw.indexOf("\r\n\r\n", pos);
        assert.ok(headEnd >= 0, "response head terminator");
        const headText = raw.subarray(pos, headEnd).toString("latin1");
        const lines = headText.split("\r\n");
        const statusLine = lines.shift();
        const headers = Object.create(null);
        for (const line of lines) {
            const colon = line.indexOf(":");
            headers[line.slice(0, colon).toLowerCase()] = line.slice(colon + 1).trim();
        }
        pos = headEnd + 4;
        if (String(headers["transfer-encoding"] || "").toLowerCase().includes("chunked")) {
            const res = decodeChunkedAt(raw, pos);
            assert.ok(res !== null, "complete chunked response");
            pos = res.nextOffset;
            out.push({ statusLine, headers, body: res.decoded });
        } else if (headers["content-length"] !== undefined) {
            const len = Number(headers["content-length"]);
            assert.ok(pos + len <= raw.length, "complete CL response");
            out.push({ statusLine, headers, body: raw.subarray(pos, pos + len) });
            pos += len;
        } else {
            out.push({ statusLine, headers, body: raw.subarray(pos) });
            pos = raw.length;
        }
    }
    return out;
}

const server = http.createServer((req, res) => {
    if (req.url === "/chunk70k") {
        res.setHeader("Transfer-Encoding", "chunked");
        res.end(buf70k);
        return;
    }
    if (req.url === "/empty-huge-end-arg") {
        res.setHeader("x-huge", "h".repeat(66 * 1024));
        res.end("");
        return;
    }
    if (req.url === "/empty-huge-final") {
        res.setHeader("Transfer-Encoding", "chunked");
        res.setHeader("x-huge", "h".repeat(66 * 1024));
        res.end();
        return;
    }
    if (req.url === "/slow") {
        timers.setTimeout(() => {
            if (typeof req.socket.isPaused === "function" && req.socket.isPaused()) {
                slowSawPaused = true;
            }
            if (res.socket && !res.socket.destroyed) {
                res.end("slow");
            }
        }, 30);
        return;
    }
    if (req.url === "/one") {
        const chunks = [];
        req.on("data", (c) => chunks.push(c));
        req.on("end", () => {
            timers.setTimeout(() => {
                res.end(`one:${Buffer.concat(chunks).toString("latin1")}`);
            }, 20);
        });
        return;
    }
    if (req.url === "/two" || req.url === "/three") {
        const chunks = [];
        req.on("data", (c) => chunks.push(c));
        req.on("end", () => {
            res.end(`${req.url.slice(1)}:${Buffer.concat(chunks).toString("latin1")}`);
        });
        return;
    }
    if (req.url === "/echo") {
        const chunks = [];
        req.on("data", (c) => chunks.push(c));
        req.on("end", () => res.end(Buffer.concat(chunks)));
        return;
    }
    res.end("ok");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const port = server.address().port;

// 1. Server chunked res.end(70 KiB) on keep-alive socket: single 0\r\n\r\n + clean second request.
await new Promise((resolve, reject) => {
    const sock = net.connect(port, "127.0.0.1");
    let buf = Buffer.alloc(0);
    let stage = 1;
    sock.on("error", reject);
    sock.on("connect", () => {
        sock.write("GET /chunk70k HTTP/1.1\r\nHost: localhost\r\n\r\n");
    });
    sock.on("data", async (d) => {
        buf = Buffer.concat([buf, d]);
        if (stage === 1) {
            const hEnd = buf.indexOf("\r\n\r\n");
            if (hEnd < 0) return;
            const res1 = decodeChunkedAt(buf, hEnd + 4);
            if (!res1) return;
            assert.equal(res1.decoded.equals(buf70k), true, "70 KiB server chunked body mismatch");
            assert.equal(res1.nextOffset, buf.length, "no duplicate terminator after 70 KiB response");
            stage = 2;
            await sleep(10);
            assert.equal(res1.nextOffset, buf.length, "no delayed trailing bytes after 70 KiB response");
            buf = Buffer.alloc(0);
            sock.write("GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        }
    });
    sock.on("end", () => {
        try {
            assert.equal(stage, 2);
            const resps = parseAllResponses(buf);
            assert.equal(resps.length, 1);
            assert.match(resps[0].statusLine, /^HTTP\/1\.1 200/);
            assert.equal(resps[0].body.toString("latin1"), "ok");
            resolve();
        } catch (err) {
            reject(err);
        }
    });
});

// 2. Client chunked req.end(70 KiB) on keep-alive socket: single 0\r\n\r\n + clean second request.
{
    let seenRequests = 0;
    const rawWireServer = net.createServer((sock) => {
        sock.on("error", () => {});
        let buf = Buffer.alloc(0);
        let stage = 1;
        sock.on("data", async (d) => {
            buf = Buffer.concat([buf, d]);
            if (stage === 1) {
                const hEnd = buf.indexOf("\r\n\r\n");
                if (hEnd < 0) return;
                const reqHead = buf.subarray(0, hEnd).toString("latin1");
                assert.match(reqHead, /^POST \/up1 HTTP\/1\.1/);
                const parsed = decodeChunkedAt(buf, hEnd + 4);
                if (!parsed) return;
                assert.equal(parsed.decoded.equals(buf70k), true, "70 KiB client chunked body mismatch");
                assert.equal(parsed.nextOffset, buf.length, "no duplicate terminator on client 70 KiB request");
                stage = 2;
                seenRequests += 1;
                await sleep(10);
                assert.equal(parsed.nextOffset, buf.length, "no delayed trailing bytes on client 70 KiB request");
                buf = Buffer.alloc(0);
                sock.write("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nok1");
            } else if (stage === 2) {
                const hEnd = buf.indexOf("\r\n\r\n");
                if (hEnd < 0) return;
                const reqHead = buf.subarray(0, hEnd).toString("latin1");
                assert.match(reqHead, /^POST \/up2 HTTP\/1\.1/, "second request on reused socket starts cleanly");
                const parsed = decodeChunkedAt(buf, hEnd + 4);
                if (!parsed) return;
                assert.equal(parsed.decoded.toString("latin1"), "ok2");
                assert.equal(parsed.nextOffset, buf.length);
                stage = 3;
                seenRequests += 1;
                sock.end("HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok2");
            }
        });
    });
    await new Promise((r) => rawWireServer.listen(0, "127.0.0.1", r));
    const wirePort = rawWireServer.address().port;
    const kaAgent = new http.Agent({ keepAlive: true, maxSockets: 1 });
    const doPost = (path, payload) => new Promise((resolve, reject) => {
        const req = http.request({
            host: "127.0.0.1",
            port: wirePort,
            path,
            method: "POST",
            agent: kaAgent,
            headers: { "transfer-encoding": "chunked" },
        }, (res) => {
            const parts = [];
            res.on("data", (c) => parts.push(c));
            res.on("end", () => resolve({ reused: req.reusedSocket, body: Buffer.concat(parts).toString("latin1") }));
        });
        req.on("error", reject);
        req.end(payload);
    });
    const r1 = await doPost("/up1", buf70k);
    assert.equal(r1.reused, false);
    assert.equal(r1.body, "ok1");
    const r2 = await doPost("/up2", "ok2");
    assert.equal(r2.reused, true);
    assert.equal(r2.body, "ok2");
    assert.equal(seenRequests, 2);
    kaAgent.destroy();
    await new Promise((r) => rawWireServer.close(r));
}

// 3. Empty chunked responses and requests with > 64 KiB head fall back cleanly without socket.write(null).
for (const path of ["/empty-huge-end-arg", "/empty-huge-final"]) {
    const raw = await new Promise((resolve, reject) => {
        const s = net.connect(port, "127.0.0.1");
        const parts = [];
        s.on("data", (d) => parts.push(d));
        s.on("end", () => resolve(Buffer.concat(parts)));
        s.on("error", reject);
        s.on("connect", () => s.write(`GET ${path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n`));
    });
    const parsed = parseAllResponses(raw);
    assert.equal(parsed.length, 1);
    assert.equal(parsed[0].headers["x-huge"].length, 66 * 1024);
    assert.equal(parsed[0].body.length, 0);
    if (path === "/empty-huge-final") {
        const headEnd = raw.indexOf("\r\n\r\n");
        assert.ok(headEnd >= 0);
        assert.match(raw.subarray(0, headEnd).toString("latin1"), /transfer-encoding:\s*chunked/i);
        assert.equal(raw.subarray(raw.length - 5).toString("latin1"), "0\r\n\r\n");
    }
}
for (const useArg of [true, false]) {
    const rawClientServer = net.createServer((sock) => {
        sock.on("error", () => {});
        let buf = Buffer.alloc(0);
        sock.on("data", (d) => {
            buf = Buffer.concat([buf, d]);
            const hEnd = buf.indexOf("\r\n\r\n");
            if (hEnd < 0) return;
            const dec = decodeChunkedAt(buf, hEnd + 4);
            if (!dec) return;
            assert.equal(dec.decoded.length, 0);
            assert.equal(dec.nextOffset, buf.length);
            assert.ok(buf.subarray(0, hEnd).toString("latin1").includes("x-huge:"));
            sock.end("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        });
    });
    await new Promise((r) => rawClientServer.listen(0, "127.0.0.1", r));
    const resp = await new Promise((resolve, reject) => {
        const req = http.request({
            host: "127.0.0.1",
            port: rawClientServer.address().port,
            path: "/empty-huge-client",
            method: "POST",
            headers: { "transfer-encoding": "chunked", "x-huge": "h".repeat(66 * 1024) },
        }, (res) => {
            const parts = [];
            res.on("data", (c) => parts.push(c));
            res.on("end", () => resolve(Buffer.concat(parts).toString("latin1")));
        });
        req.on("error", reject);
        if (useArg) req.end("");
        else req.end();
    });
    assert.equal(resp, "ok");
    await new Promise((r) => rawClientServer.close(r));
}

// 4. Delayed first response while subsequent pipelined requests arrive across separate data events.
{
    const raw = await new Promise((resolve, reject) => {
        const s = net.connect(port, "127.0.0.1");
        const parts = [];
        s.setNoDelay(true);
        s.on("data", (d) => parts.push(d));
        s.on("end", () => resolve(Buffer.concat(parts)));
        s.on("error", reject);
        s.on("connect", async () => {
            s.write("POST /one HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\np1");
            await sleep(3);
            s.write("POST /two HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\np2");
            await sleep(3);
            s.write("POST /three HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\np3");
        });
    });
    const resps = parseAllResponses(raw);
    assert.equal(resps.length, 3);
    assert.equal(resps[0].body.toString("latin1"), "one:p1");
    assert.equal(resps[1].body.toString("latin1"), "two:p2");
    assert.equal(resps[2].body.toString("latin1"), "three:p3");
}
// Fragmented /two header + /three arriving while /one is delayed (exercises scratch + pendingChunks path).
{
    const raw = await new Promise((resolve, reject) => {
        const s = net.connect(port, "127.0.0.1");
        const parts = [];
        s.setNoDelay(true);
        s.on("data", (d) => parts.push(d));
        s.on("end", () => resolve(Buffer.concat(parts)));
        s.on("error", reject);
        s.on("connect", async () => {
            s.write("GET /one HTTP/1.1\r\nHost: localhost\r\n\r\n");
            await sleep(2);
            s.write("POST /two HTTP/1.1\r\nHost: localhost\r\n");
            await sleep(2);
            s.write("Content-Length: 2\r\n\r\np2POST /three HTTP/1.1\r\nHost: localhost\r\n");
            await sleep(2);
            s.write("Content-Length: 2\r\nConnection: close\r\n\r\np3");
        });
    });
    const resps = parseAllResponses(raw);
    assert.equal(resps.length, 3);
    assert.equal(resps[0].body.toString("latin1"), "one:");
    assert.equal(resps[1].body.toString("latin1"), "two:p2");
    assert.equal(resps[2].body.toString("latin1"), "three:p3");
}

// 5. Pipelined second request carrying short header + 24 KiB body in ONE leftover chunk succeeds (not 431).
{
    const req1 = Buffer.from("GET /ok HTTP/1.1\r\nHost: localhost\r\n\r\n", "latin1");
    const req2 = Buffer.concat([
        Buffer.from(`POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: ${body24.length}\r\nConnection: close\r\n\r\n`, "latin1"),
        body24,
    ]);
    const combined = Buffer.concat([req1, req2]);
    const raw = await new Promise((resolve, reject) => {
        const s = net.connect(port, "127.0.0.1");
        const parts = [];
        s.on("data", (d) => parts.push(d));
        s.on("end", () => resolve(Buffer.concat(parts)));
        s.on("error", reject);
        s.on("connect", () => s.write(combined));
    });
    const resps = parseAllResponses(raw);
    assert.equal(resps.length, 2);
    assert.equal(resps[0].body.toString("latin1"), "ok");
    assert.equal(resps[1].body.equals(body24), true);
}

// 6. Exact header-cap boundary (16384 inclusive including \r\n\r\n) on server, client, and pipelined leftover.
function makeSizedReq(totalHeadBytes, close = true) {
    const prefix = `GET /ok HTTP/1.1\r\nHost: localhost\r\n${close ? "Connection: close\r\n" : ""}X-Pad: `;
    const suffix = "\r\n\r\n";
    const padLen = totalHeadBytes - prefix.length - suffix.length;
    assert.ok(padLen > 0);
    return Buffer.from(`${prefix}${"p".repeat(padLen)}${suffix}`, "latin1");
}
function sendRawBuffers(buffers) {
    return new Promise((resolve, reject) => {
        const s = net.connect(port, "127.0.0.1");
        const parts = [];
        s.setNoDelay(true);
        s.on("data", (d) => parts.push(d));
        s.on("end", () => resolve(Buffer.concat(parts)));
        s.on("error", () => resolve(Buffer.concat(parts)));
        s.on("connect", async () => {
            try {
                for (let i = 0; i < buffers.length; i++) {
                    if (i > 0) await sleep(2);
                    await new Promise((res, rej) => s.write(buffers[i], (err) => (err ? rej(err) : res())));
                }
            } catch {
                // 431 closes the socket mid-write if overflowing.
            }
        });
    });
}
// Server single-chunk and split-delimiter at cap (16384) and cap+1 (16385).
{
    const reqExact = makeSizedReq(16384);
    const reqOver = makeSizedReq(16385);
    assert.match((await sendRawBuffers([reqExact])).toString("latin1"), /^HTTP\/1\.1 200/);
    assert.match(
        (await sendRawBuffers([
            reqExact.subarray(0, 16380),
            reqExact.subarray(16380, 16381),
            reqExact.subarray(16381, 16382),
            reqExact.subarray(16382, 16383),
            reqExact.subarray(16383, 16384),
        ])).toString("latin1"),
        /^HTTP\/1\.1 200/,
    );
    assert.match((await sendRawBuffers([reqOver])).toString("latin1"), /^HTTP\/1\.1 431/);
    assert.match(
        (await sendRawBuffers([
            reqOver.subarray(0, 16381),
            reqOver.subarray(16381, 16382),
            reqOver.subarray(16382, 16383),
            reqOver.subarray(16383, 16384),
            reqOver.subarray(16384, 16385),
        ])).toString("latin1"),
        /^HTTP\/1\.1 431/,
    );
    // Pipelined second request at cap (16384) and cap+1 (16385).
    const first = Buffer.from("GET /ok HTTP/1.1\r\nHost: localhost\r\n\r\n", "latin1");
    const pipeExact = parseAllResponses(await sendRawBuffers([Buffer.concat([first, reqExact])]));
    assert.equal(pipeExact.length, 2);
    assert.match(pipeExact[0].statusLine, /^HTTP\/1\.1 200/);
    assert.match(pipeExact[1].statusLine, /^HTTP\/1\.1 200/);
    const pipeOver = parseAllResponses(await sendRawBuffers([Buffer.concat([first, reqOver])]));
    assert.equal(pipeOver.length, 2);
    assert.match(pipeOver[0].statusLine, /^HTTP\/1\.1 200/);
    assert.match(pipeOver[1].statusLine, /^HTTP\/1\.1 431/);
}
// Client single-chunk and split-delimiter at cap (16384) and cap+1 (16385).
function makeSizedRespHead(totalHeadBytes, bodyLen) {
    const prefix = `HTTP/1.1 200 OK\r\nContent-Length: ${bodyLen}\r\nConnection: close\r\nX-Pad: `;
    const suffix = "\r\n\r\n";
    const padLen = totalHeadBytes - prefix.length - suffix.length;
    assert.ok(padLen > 0);
    return Buffer.from(`${prefix}${"p".repeat(padLen)}${suffix}`, "latin1");
}
for (const [totalHeadBytes, splitDelimiter, expectOk] of [
    [16384, false, true],
    [16384, true, true],
    [16385, false, false],
    [16385, true, false],
]) {
    const headBuf = makeSizedRespHead(totalHeadBytes, 2);
    const capServer = net.createServer((sock) => {
        sock.on("error", () => {});
        sock.once("data", async () => {
            if (!splitDelimiter) {
                sock.end(Buffer.concat([headBuf, Buffer.from("ok", "latin1")]));
            } else {
                const bodyStart = headBuf.length - 4;
                sock.write(headBuf.subarray(0, bodyStart));
                for (let i = bodyStart; i < headBuf.length; i++) {
                    await sleep(2);
                    if (!sock.destroyed) sock.write(headBuf.subarray(i, i + 1));
                }
                if (!sock.destroyed) sock.end("ok");
            }
        });
    });
    await new Promise((r) => capServer.listen(0, "127.0.0.1", r));
    const outcome = await new Promise((resolve) => {
        const req = http.get({ host: "127.0.0.1", port: capServer.address().port, path: "/" }, (res) => {
            const parts = [];
            res.on("data", (c) => parts.push(c));
            res.on("end", () => resolve({ ok: true, status: res.statusCode, body: Buffer.concat(parts).toString("latin1") }));
        });
        req.on("error", (err) => resolve({ ok: false, code: err.code }));
    });
    if (expectOk) {
        assert.deepEqual(outcome, { ok: true, status: 200, body: "ok" });
    } else {
        assert.deepEqual(outcome, { ok: false, code: "HPE_HEADER_OVERFLOW" });
    }
    await new Promise((r) => capServer.close(r));
}

// 7. Pending-pipeline backpressure (> 1.2 MiB streamed while /slow delays),
// 512 KiB bodies (fresh & pipelined), and controlled close on pending overflow.
{
    const padReqPrefix = "GET /ok HTTP/1.1\r\nHost: localhost\r\nX-Pad: ";
    const padReqSuffix = "\r\n\r\n";
    const req1k = Buffer.from(`${padReqPrefix}${"q".repeat(1024 - padReqPrefix.length - padReqSuffix.length)}${padReqSuffix}`, "latin1");
    assert.equal(req1k.length, 1024);
    const count = 1280; // 1.25 MiB of pipelined requests after /slow
    const chunks = [Buffer.from("GET /slow HTTP/1.1\r\nHost: localhost\r\n\r\n", "latin1")];
    for (let i = 0; i < count - 1; i++) chunks.push(req1k);
    chunks.push(Buffer.from("GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", "latin1"));
    const payload = Buffer.concat(chunks);
    assert.ok(payload.length > 1.2 * 1024 * 1024);

    slowSawPaused = false;
    const raw = await new Promise((resolve, reject) => {
        const s = net.connect(port, "127.0.0.1");
        const parts = [];
        s.on("data", (d) => parts.push(d));
        s.on("end", () => resolve(Buffer.concat(parts)));
        s.on("error", reject);
        s.on("connect", () => s.write(payload));
    });
    assert.equal(slowSawPaused, true, "server socket must pause while /slow delays and next head is buffered");
    const resps = parseAllResponses(raw);
    assert.equal(resps.length, count + 1);
    assert.equal(resps[0].body.toString("latin1"), "slow");
    for (let i = 1; i <= count; i++) {
        assert.equal(resps[i].body.toString("latin1"), "ok");
    }
}
{
    const body512 = Buffer.alloc(512 * 1024, 0x5a);
    const post512 = Buffer.concat([
        Buffer.from(`POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: ${body512.length}\r\nConnection: close\r\n\r\n`, "latin1"),
        body512,
    ]);
    const fresh = parseAllResponses(await sendRawBuffers([post512]));
    assert.equal(fresh.length, 1);
    assert.equal(fresh[0].body.equals(body512), true);

    const pipe = parseAllResponses(await sendRawBuffers([
        Buffer.concat([Buffer.from("GET /ok HTTP/1.1\r\nHost: localhost\r\n\r\n", "latin1"), post512]),
    ]));
    assert.equal(pipe.length, 2);
    assert.equal(pipe[0].body.toString("latin1"), "ok");
    assert.equal(pipe[1].body.equals(body512), true);
}
for (const mode of ["bytes", "chunks"]) {
    class MockSocket extends EventEmitter {
        constructor() {
            super();
            this.writable = true;
            this.destroyed = false;
            this.paused = false;
        }
        setNoDelay() {}
        pause() { this.paused = true; }
        resume() { this.paused = false; }
        write(_d, cb) { if (typeof cb === "function") cb(); return true; }
        end(_d, cb) { if (typeof cb === "function") cb(); }
        destroy() { this.destroyed = true; this.writable = false; }
    }
    const mockSock = new MockSocket();
    server.emit("connection", mockSock);
    mockSock.emit("data", Buffer.from("GET /slow HTTP/1.1\r\nHost: localhost\r\n\r\n", "latin1"));
    assert.equal(mockSock.destroyed, false);
    mockSock.emit("data", Buffer.from("GET /ok HTTP/1.1\r\nHost: localhost\r\n\r\n", "latin1"));
    assert.equal(mockSock.destroyed, false);
    if (mode === "bytes") {
        const bodyLen = 65536 - "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 65473\r\n\r\n".length;
        const reqHead = `POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: ${bodyLen}\r\n\r\n`;
        const chunk64k = Buffer.concat([Buffer.from(reqHead, "latin1"), Buffer.alloc(bodyLen, 0x62)]);
        assert.equal(chunk64k.length, 65536);
        for (let i = 0; i < 16; i++) {
            mockSock.emit("data", chunk64k);
        }
        assert.equal(mockSock.destroyed, false, "pending-pipeline bytes must allow exactly 1 MiB");
        mockSock.emit("data", Buffer.from("x", "latin1"));
    } else {
        const tiny = Buffer.from("GET /ok HTTP/1.1\r\nHost: localhost\r\n\r\n", "latin1");
        for (let i = 0; i < 256; i++) {
            mockSock.emit("data", tiny);
        }
        assert.equal(mockSock.destroyed, false, "pending-pipeline chunks must allow exactly 256 chunks");
        mockSock.emit("data", tiny);
    }
    assert.equal(mockSock.destroyed, true, `pending-pipeline ${mode} overflow must destroy socket`);
    await sleep(40);
}
{
    class CoalescingClientSocket extends EventEmitter {
        constructor() {
            super();
            this.writable = true;
            this.readable = true;
            this.destroyed = false;
        }
        setNoDelay() {}
        setTimeout() {}
        write(_d, cb) { if (typeof cb === "function") cb(); return true; }
        end(_d, cb) { if (typeof cb === "function") cb(); }
        destroy() { this.destroyed = true; this.writable = false; }
    }
    const expected1200k = Buffer.alloc(1_200_000, 0x5a);
    const coalesced = Buffer.concat([
        Buffer.from("HTTP/1.1 200 OK\r\nContent-Length: 1200000\r\nConnection: close\r\n\r\n", "latin1"),
        expected1200k,
    ]);
    const agent = new http.Agent();
    agent.createConnection = () => {
        const sock = new CoalescingClientSocket();
        timers.setTimeout(() => {
            sock.emit("data", coalesced);
        }, 0);
        return sock;
    };
    const received = await new Promise((resolve, reject) => {
        const req = http.get({ host: "localhost", port: 80, path: "/coalesced", agent }, (res) => {
            const chunks = [];
            res.on("data", (c) => chunks.push(c));
            res.on("end", () => resolve(Buffer.concat(chunks)));
            res.on("error", reject);
        });
        req.on("error", reject);
    });
    assert.equal(received.length, expected1200k.length, "client coalescing transport must not truncate >1 MiB single-chunk response");
    assert.equal(received.equals(expected1200k), true);
    agent.destroy();
}

http.globalAgent.destroy();
await new Promise((r) => server.close(r));
"#;
    assert_eq!(
        run_js(script).expect("HTTP perf pass 2 framing/pipeline/cap regression test"),
        None
    );
}

#[test]
fn blocked_node_fs_makes_http2_file_responses_fail_closed() {
    let script = r#"
import assert from "node:assert/strict";
import http2 from "node:http2";
import { getBuiltinModule } from "node:process";

assert.equal(getBuiltinModule("node:fs"), undefined);
assert.equal(getBuiltinModule("fs"), undefined);

const server = http2.createServer();
server.on("stream", (stream) => {
    stream.respondWithFile("/etc/hostname", {}, {
        onError: (error) => {
            stream.respond({ ":status": 500, "x-code": error.code });
            stream.end("blocked");
        },
    });
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const port = server.address().port;
const session = http2.connect(`http://127.0.0.1:${port}`);
session.on("error", () => {});
await new Promise((resolve, reject) => {
    session.once("connect", resolve);
    session.once("error", reject);
});
const reply = await new Promise((resolve, reject) => {
    const stream = session.request({ ":path": "/", ":method": "GET" });
    const out = { headers: null, body: "" };
    stream.on("error", reject);
    stream.on("response", (headers) => { out.headers = headers; });
    stream.on("data", (chunk) => { out.body += chunk.toString(); });
    stream.on("end", () => resolve(out));
    stream.end();
});
assert.equal(reply.headers["x-code"], "ERR_ACCESS_DENIED");
assert.equal(reply.body, "blocked");
await new Promise((resolve) => session.close(resolve));
await new Promise((resolve) => server.close(resolve));
"#;
    assert_eq!(
        run_js_blocked(script, vec!["node:fs".to_owned()])
            .expect("blocked node:fs HTTP/2 file response test"),
        None
    );
}

#[test]
fn blocked_node_tls_also_disables_https_tls_capability() {
    // NTLS-04: blocking node:tls must not leave a working TLS capability
    // reachable through node:https.
    let exit = run_js_blocked(
        r#"
        import process from "node:process";
        let httpsUsable = false;
        try {
            const https = await import("node:https");
            if (https && typeof https.request === "function") {
                httpsUsable = true;
                try {
                    const req = https.request({ host: "127.0.0.1", port: 9, rejectUnauthorized: false });
                    req.on("error", () => {});
                    req.end();
                } catch {
                    httpsUsable = false;
                }
            }
        } catch {
            httpsUsable = false;
        }
        process.exitCode = httpsUsable ? 7 : 0;
        "#,
        vec!["node:tls".to_owned()],
    )
    .expect("runtime with blocked node:tls");
    assert_eq!(
        exit,
        Some(0),
        "https must not offer TLS when node:tls is blocked"
    );
}
