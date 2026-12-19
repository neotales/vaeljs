use std::net::{TcpListener, UdpSocket};
use std::time::Duration;

use base64::Engine as _;
#[cfg(feature = "node-http2")]
use vaeljs_lite_core::HostValue;
use vaeljs_lite_core::{Runtime, RuntimeOptions};

fn run(source: &str) {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source("lite-net.mjs", source)
        .expect("network script");
}

// This public loopback-only test certificate has a deliberately public
// Ed25519 seed (32 zero bytes). It is never a trusted production identity.
const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBMzCB5qADAgECAgEBMAUGAytlcDAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwIBcN
MDAwMTAxMDAwMDAwWhgPMjA5OTAxMDEwMDAwMDBaMBQxEjAQBgNVBAMMCWxvY2Fs
aG9zdDAqMAUGAytlcAMhADtqJ7zOtqQtYqOo0CpvDXNlMhV3HeJDpjrASKGLWdop
o1swWTAMBgNVHRMBAf8EAjAAMBoGA1UdEQQTMBGCCWxvY2FsaG9zdIcEfwAAATAd
BgNVHSUEFjAUBggrBgEFBQcDAQYIKwYBBQUHAwIwDgYDVR0PAQH/BAQDAgeAMAUG
AytlcANBANZwSXhDaiHCgSwW5ejXdBFPQgVYjCGKV/fsZrkfLFXL27nJ6QlCDe2V
i8dK/3ynGaCD6Wo2rjpZgil8dfPO+Ac=
-----END CERTIFICATE-----
";

fn tls_script(source: &str) -> String {
    let mut pkcs8 = [
        0x30, 0x2e, 2, 1, 0, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 4, 0x22, 4, 0x20,
    ]
    .to_vec();
    pkcs8.extend([0; 32]);
    let key = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        base64::engine::general_purpose::STANDARD.encode(pkcs8)
    );
    format!(
        "const cert = {}; const key = {};\n{source}",
        serde_json::to_string(CERT).unwrap(),
        serde_json::to_string(&key).unwrap()
    )
}

#[test]
fn tcp_duplex_with_concurrent_idle_listeners_timers_and_clean_eof() {
    run(r#"
import net from "node:net";
import { once } from "node:events";
import { setTimeout } from "node:timers/promises";
import { strictEqual, ok } from "node:assert";
async function collect(s) {
    const chunks = [];
    s.setEncoding("utf8");
    s.on("data", c => chunks.push(c));
    await once(s, "end");
    return chunks.join("");
}
const idle = Array.from({length: 6}, () => net.createServer());
await Promise.all(idle.map(s => once(s.listen(0, "127.0.0.1"), "listening")));
const server = net.createServer({allowHalfOpen: true});
await once(server.listen(0, "127.0.0.1"), "listening");
const addr = server.address();
ok(addr.port > 0);
strictEqual(addr.family, "IPv4");
const accepted = once(server, "connection");
const c = net.connect(addr.port, addr.address);
const [s] = await accepted;
await setTimeout(15);
const incoming = collect(s);
const outgoing = collect(c);
const deadline = setTimeout(2000, undefined, {ref:false}).then(() => { throw Error("TCP duplex timed out"); });
c.end("a".repeat(180000));
strictEqual((await Promise.race([incoming, deadline])).length, 180000);
s.write("first");
s.end("second");
strictEqual(await Promise.race([outgoing, deadline]), "firstsecond");
c.destroy();
s.destroy();
await Promise.all([...idle, server].map(s => new Promise(resolve => s.close(resolve))));
"#);
}

#[test]
fn socket_unref_reactor_exit_and_late_close_races() {
    for _ in 0..4 {
        run(r#"
import net from "node:net";
import { once } from "node:events";
import { setTimeout } from "node:timers/promises";
const doomed = net.createServer(() => { throw Error("late accept"); });
doomed.listen(0, "127.0.0.1", () => { throw Error("late listen"); });
doomed.close();
const server = net.createServer(peer => peer.unref());
await once(server.listen(0, "127.0.0.1"), "listening");
const accepted = once(server, "connection");
const late = net.connect(server.address().port, "127.0.0.1");
late.destroy();
const client = net.connect(server.address().port, "127.0.0.1");
await once(client, "connect");
const [peer] = await accepted;
peer.unref();
client.unref();
server.unref();
await setTimeout(12);
if (!server.listening) throw Error("unref closed the server");
"#);
    }
}

#[test]
fn listener_limit_and_explicitly_unsupported_socket_options() {
    run(r#"
import net from "node:net";
import process from "node:process";
import { once } from "node:events";
import { rejects } from "node:assert";
// localAddress is honored now: a valid bind reaches the dial (refused here).
await rejects(once(net.connect({port: 12345, localAddress: "127.0.0.1"}), "connect"), {code:"ECONNREFUSED"});
// ipv6Only is honored now: binding ::1 works where IPv6 loopback exists.
try {
    const v6 = net.createServer();
    await once(v6.listen({port: 0, host: "::1", ipv6Only: true}), "listening");
    await new Promise(resolve => v6.close(resolve));
} catch (err) {
    if (!["EADDRNOTAVAIL", "EAFNOSUPPORT", "ENOTSUP"].includes(err.code)) throw err;
}
// Unix connect is implemented on Unix (ENOENT for a missing path) and
// reports ENOTSUP on Windows.
await rejects(
    once(net.connect({path:"unused-socket"}), "connect"),
    {code: process.platform === "win32" ? "ENOTSUP" : "ENOENT"},
);
// Listener cap is sized from the process fd limit (at least the old 64):
// keep creating listeners until the engine reports EMFILE.
const listeners = [];
let capped = false;
for (let i = 0; i < 400; i++) {
    const server = net.createServer();
    try {
        await once(server.listen(0, "127.0.0.1"), "listening");
        listeners.push(server);
    } catch (err) {
        if (err.code === "EMFILE") { capped = true; break; }
        throw err;
    }
}
if (!capped) throw Error("listener cap never reported EMFILE");
if (listeners.length < 64) throw Error("listener cap below historical 64: " + listeners.length);
await Promise.all(listeners.map(s => new Promise(resolve => s.close(resolve))));
"#);
}

#[cfg(all(unix, feature = "vael-unix"))]
fn ensure_nofile_capacity() {
    use vaeljs_std::unix::rlimit::{self, Resource};

    // Leave room for runtime descriptors above the simultaneous socket slots
    // (the engine cap is fd-limit-derived, at least the historical 512).
    const TARGET_NOFILE: u64 = 20000;
    let current = rlimit::get(Resource::NoFile).expect("read RLIMIT_NOFILE");
    if current.soft.is_some_and(|soft| soft < TARGET_NOFILE) {
        let target = current
            .hard
            .map_or(TARGET_NOFILE, |hard| hard.min(TARGET_NOFILE));
        rlimit::set(Resource::NoFile, Some(target), current.hard)
            .expect("raise soft RLIMIT_NOFILE");
    }
}

#[test]
fn socket_pool_limits_clients_and_accepts_together_and_reuses_slots() {
    #[cfg(all(unix, feature = "vael-unix"))]
    ensure_nofile_capacity();

    run(r#"
import net from "node:net";
import { once } from "node:events";
import { rejects, strictEqual } from "node:assert";
import { setTimeout } from "node:timers/promises";
const server = net.createServer();
await once(server.listen(0, "127.0.0.1"), "listening");
const port = server.address().port;
async function pair() {
    const accept = once(server, "connection");
    const client = net.connect(port, "127.0.0.1");
    const [, [peer]] = await Promise.all([once(client, "connect"), accept]);
    return [client, peer];
}
const sockets = [];
let capped = false;
for (let i = 0; i < 1200; i++) {
    try {
        sockets.push(...await pair());
    } catch (err) {
        if (err.code === "EMFILE") { capped = true; break; }
        throw err;
    }
}
if (!capped) throw Error("socket cap never reported EMFILE");
if (sockets.length < 512) throw Error("socket cap below historical 512: " + sockets.length);
const atCap = sockets.length;
for (const socket of sockets.splice(0, 2)) socket.destroy();
await setTimeout(20);
sockets.push(...await pair());
strictEqual(sockets.length, atCap);
for (const socket of sockets) socket.destroy();
await new Promise(resolve => server.close(resolve));
"#);
}

#[test]
fn verified_tls_metadata_alpn_and_fail_closed_options() {
    run(&tls_script(
        r#"
import tls from "node:tls";
import { Buffer } from "node:buffer";
import { once } from "node:events";
import { strictEqual, ok, rejects } from "node:assert";
const bytes = Buffer.from(cert);
const server = tls.createServer({
    cert: [new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)],
    key: Buffer.from(key),
    ALPNProtocols: ["http/1.1", "h2"],
    minVersion: "TLSv1.2", maxVersion: "TLSv1.2",
}, s => s.end("verified"));
await once(server.listen(0, "127.0.0.1"), "listening");
const options = {port: server.address().port, host: "127.0.0.1", ca: [bytes]};
for (const [overrides, code] of [
    [{servername: "wrong.invalid"}, "ERR_TLS_CERT_ALTNAME_INVALID"],
    [{ca: undefined}, "UNABLE_TO_VERIFY_LEAF_SIGNATURE"],
    [{ciphers: "anything"}, "ERR_NOT_IMPLEMENTED"],
]) {
    await rejects(once(tls.connect({...options, ...overrides}), "secureConnect"), {code});
}
let serverSocket;
server.on("secureConnection", s => { serverSocket = s; });
const client = tls.connect({...options, ALPNProtocols: [Buffer.from("http/1.1")]});
let body = "";
client.setEncoding("utf8").on("data", chunk => body += chunk);
const end = once(client, "end");
await once(client, "secureConnect");
strictEqual(client.authorized, true);
strictEqual(client.alpnProtocol, "http/1.1");
strictEqual(client.getProtocol(), "TLSv1.2");
strictEqual(client.getPeerCertificate().subject.CN, "localhost");
ok(client.getPeerCertificate().subjectaltname.includes("127.0.0.1"));
ok(/^(?:[A-F0-9]{2}:){31}[A-F0-9]{2}$/.test(client.getPeerCertificate().fingerprint256));
await end;
strictEqual(body, "verified");
client.destroy();
serverSocket.destroy();
await new Promise(resolve => server.close(resolve));
ok(Array.isArray(tls.rootCertificates) && tls.rootCertificates.length > 50);
ok(tls.rootCertificates[0].includes("BEGIN CERTIFICATE"));
"#,
    ));
}

#[test]
fn idle_tcp_peer_cannot_block_a_second_tls_handshake() {
    run(&tls_script(
        r#"
import net from "node:net";
import tls from "node:tls";
import { once } from "node:events";
import { setTimeout } from "node:timers/promises";
const server = tls.createServer({cert, key});
await once(server.listen(0, "127.0.0.1"), "listening");
const host = "127.0.0.1", port = server.address().port;
const idle = net.connect(port, host);
await once(idle, "connect");
const accept = once(server, "secureConnection");
const client = tls.connect({host, port, ca:cert});
const [, [peer]] = await Promise.race([
    Promise.all([once(client, "secureConnect"), accept]),
    setTimeout(2000, undefined, {ref:false}).then(() => { throw Error("idle peer blocked accept"); }),
]);
client.destroy();
peer.destroy();
await new Promise(resolve => server.close(resolve));
idle.destroy();
"#,
    ));
}

#[test]
fn mutual_tls_requires_a_verified_client_certificate() {
    run(&tls_script(
        r#"
import tls from "node:tls";
import { once } from "node:events";
import { rejects, strictEqual } from "node:assert";
const server = tls.createServer({cert, key, ca:cert, requestCert:true, maxVersion:"TLSv1.2"});
await once(server.listen(0, "127.0.0.1"), "listening");
const opts = {host:"127.0.0.1", port:server.address().port, ca:cert, maxVersion:"TLSv1.2"};
const handshakeError = once(server, "tlsClientError");
// The peer can close while the client's TLS flight is still being written.
// The server must report the TLS rejection; the client's kernel can report
// an aborted, reset, or broken connection before it delivers the alert.
await rejects(once(tls.connect(opts), "secureConnect"),
    e => ["ERR_TLS_HANDSHAKE_FAILED", "EPIPE", "ECONNRESET", "ECONNABORTED"].includes(e.code));
strictEqual((await handshakeError)[0].code, "ERR_TLS_HANDSHAKE_FAILED");
const accepted = once(server, "secureConnection");
const client = tls.connect({...opts, cert, key});
const [, [serverSocket]] = await Promise.all([once(client, "secureConnect"), accepted]);
strictEqual(serverSocket.authorized, true);
strictEqual(serverSocket.getPeerCertificate().subject.CN, "localhost");
const closed = Promise.all([once(client, "close"), once(serverSocket, "close")]);
serverSocket.on("end", () => serverSocket.end());
client.end();
await closed.catch(e => { throw Error(`mutual TLS shutdown: ${e.code}: ${e.message}`); });
await new Promise(resolve => server.close(resolve));
"#,
    ));
}

#[test]
fn upgrade_consumes_idle_plaintext_socket_and_rejects_busy_socket() {
    run(&tls_script(
        r#"
import net from "node:net";
import tls from "node:tls";
import { once } from "node:events";
import { rejects, strictEqual } from "node:assert";
let peer;
const server = tls.createServer({cert, key}, socket => {
    strictEqual(socket.authorized, false);
    peer = socket;
    socket.end("upgraded");
});
await once(server.listen(0, "127.0.0.1"), "listening");
const port = server.address().port;
let accepts = 0;
const forwarded = new Set();
const proxy = net.createServer(inbound => {
    accepts++;
    const outbound = net.connect(port, "127.0.0.1");
    forwarded.add(inbound);
    forwarded.add(outbound);
    inbound.pipe(outbound).pipe(inbound);
});
await once(proxy.listen(0, "127.0.0.1"), "listening");
const proxyPort = proxy.address().port;
const base = net.connect(proxyPort, "127.0.0.1").unref();
strictEqual(base.connecting, true);
let identity;
const socket = tls.connect({socket: base, port: proxyPort, ca: cert, checkServerIdentity(name) { identity = name; }});
socket.unref().ref();
const body = once(socket, "data");
await once(socket, "secureConnect");
strictEqual(identity, "127.0.0.1");
strictEqual(accepts, 1);
strictEqual(base._socketId, undefined);
strictEqual((await body)[0].toString(), "upgraded");
socket.destroy();
peer.destroy();
for (const side of forwarded) side.destroy();
await new Promise(resolve => proxy.close(resolve));
await new Promise(resolve => server.close(resolve));
// STARTTLS pattern (NTLS-23): upgrading after the plain `connect` event —
// when the base read loop is already parked — must succeed by transferring
// ownership of the socket halves, not fail with EBUSY.
let busyPeer;
const tlsServer2 = tls.createServer({cert, key}, s => { busyPeer = s; s.end("upgraded2"); });
await once(tlsServer2.listen(0, "127.0.0.1"), "listening");
const busy = net.connect(tlsServer2.address().port, "127.0.0.1");
await once(busy, "connect"); // the base read was started after emitting connect
const upgraded = tls.connect({socket: busy, ca: cert});
const upgradedBody = once(upgraded, "data");
await once(upgraded, "secureConnect");
strictEqual((await upgradedBody)[0].toString(), "upgraded2");
upgraded.destroy();
busyPeer.destroy();
await new Promise(resolve => tlsServer2.close(resolve));
"#,
    ));
}

#[test]
fn tls_upgrade_failure_detaches_consumed_socket_without_plaintext_error() {
    run(&tls_script(
        r#"
import net from "node:net";
import tls from "node:tls";
import { once } from "node:events";
import { deepStrictEqual, rejects, strictEqual } from "node:assert";
const server = tls.createServer({cert, key});
await once(server.listen(0, "127.0.0.1"), "listening");
const base = net.connect(server.address().port, "127.0.0.1");
const errors = [];
base.on("error", err => errors.push(err.code));
const baseClosed = once(base, "close");
const client = new tls.TLSSocket(base, {ca: cert, servername:"wrong.example"});
await rejects(once(client, "secureConnect"), {code:"ERR_TLS_CERT_ALTNAME_INVALID"});
await baseClosed;
strictEqual(base.destroyed, true);
strictEqual(base._socketId, undefined);
deepStrictEqual(errors, []);
await new Promise(resolve => server.close(resolve));

const closed = new net.Socket().destroy();
await rejects(once(tls.connect({socket:closed}), "secureConnect"), {code:"ERR_STREAM_DESTROYED"});
"#,
    ));
}

#[test]
fn tls_upgrade_publishes_explicit_ref_before_starting_idle_reads() {
    run(&tls_script(include_str!(
        "../../../tests/fixtures/node-tls-upgrade-ref.mjs"
    )));
}

#[test]
fn tcp_and_tls_idle_server_close_once_per_listen_generation() {
    run(&tls_script(
        r#"
import net from "node:net";
import tls from "node:tls";
import { once } from "node:events";
import { setTimeout } from "node:timers/promises";
import { strictEqual } from "node:assert";
for (const server of [net.createServer(), tls.createServer({cert, key})]) {
    let closes = 0;
    server.on("close", () => closes++);
    server.listen(0, "127.0.0.1", () => { throw Error("closed generation became listening"); });
    await new Promise(resolve => server.close(resolve));
    for (let generation = 2; generation <= 3; generation++) {
        await once(server.listen(0, "127.0.0.1"), "listening");
        await new Promise(resolve => server.close(resolve));
        await setTimeout(20); // allow the old parked accept to complete
        strictEqual(closes, generation);
    }
}
"#,
    ));
}

#[test]
fn outgoing_tls_and_https_local_bind_reject_before_dial() {
    run(r#"
import net from "node:net";
import tls from "node:tls";
import https from "node:https";
import { once } from "node:events";
import { setTimeout } from "node:timers/promises";
import { rejects, strictEqual } from "node:assert";
let accepts = 0;
const server = net.createServer(socket => { accepts++; socket.destroy(); });
await once(server.listen(0, "127.0.0.1"), "listening");
const target = {host:"127.0.0.1", port:server.address().port};
// An unbindable local address fails before any dial happens (NNET-10/NTLS-18).
await rejects(
    once(tls.connect({...target, localAddress:"192.0.2.77"}), "secureConnect"),
    {code:"EADDRNOTAVAIL"},
);
{
    const request = https.request({...target, localAddress:"192.0.2.77"});
    const response = once(request, "response");
    request.end();
    await rejects(response, {code:"EADDRNOTAVAIL"});
}
await setTimeout(20);
strictEqual(accepts, 0);
// A valid local bind dials for real; the plain server destroys the socket
// mid-handshake, which surfaces as a handshake failure, not a policy error.
for (const local of [{localAddress:"127.0.0.1"}, {localPort:0}]) {
    await rejects(
        once(tls.connect({...target, ...local}), "secureConnect"),
        err => ["ERR_TLS_HANDSHAKE_FAILED", "EPIPE", "ECONNRESET", "ECONNABORTED"].includes(err.code),
    );
    const request = https.request({...target, ...local});
    const response = once(request, "response");
    request.end();
    await rejects(
        response,
        err => ["ERR_TLS_HANDSHAKE_FAILED", "EPIPE", "ECONNRESET", "ECONNABORTED"].includes(err.code),
    );
}
await setTimeout(50);
strictEqual(accepts, 4);
await new Promise(resolve => server.close(resolve));
"#);
}

#[test]
fn https_keep_alive_does_not_reuse_a_different_tls_policy() {
    run(&tls_script(include_str!(
        "../../../tests/fixtures/node-https-pool.mjs"
    )));
}

#[test]
fn loopback_http_and_https_stream_get_and_chunked_post() {
    run(&tls_script(
        r#"
import http from "node:http";
import https from "node:https";
import { once } from "node:events";
import { strictEqual } from "node:assert";
import { setTimeout } from "node:timers/promises";
async function body(stream) {
    stream.setEncoding("utf8");
    let content = "";
    stream.on("data", chunk => content += chunk);
    await once(stream, "end");
    return content;
}
for (const mod of [http, https]) {
    let requests = 0;
    const server = mod.createServer(mod === https ? {cert, key, ALPNProtocols:["h2"]} : {}, async (req, res) => {
        requests++;
        const content = await body(req);
        if (req.method === "POST") strictEqual(req.headers["transfer-encoding"], "chunked");
        if (mod === https) strictEqual(req.socket.alpnProtocol, "http/1.1");
        res.write(req.url + ":");
        await setTimeout(5);
        res.end(content);
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const options = {host: "127.0.0.1", port: server.address().port, ca: cert, agent:false};
    const [first] = await once(mod.get({...options, path:"/get"}), "response");
    strictEqual(await body(first), "/get:");
    const req = mod.request({...options, method:"POST", path:"/post"});
    const response = once(req, "response");
    req.write("abc");
    await setTimeout(5);
    req.end("def");
    strictEqual(await body((await response)[0]), "/post:abcdef");
    strictEqual(requests, 2);
    await new Promise(resolve => server.close(resolve));
}
"#,
    ));
}

#[test]
fn http_and_https_server_handle_peer_resets_and_client_errors() {
    run(&tls_script(
        r#"
import http from "node:http";
import https from "node:https";
import net from "node:net";
import tls from "node:tls";
import { once } from "node:events";
import { deepStrictEqual, match, strictEqual } from "node:assert";

const payload = "x".repeat(64 * 1024);

{
    const server = http.createServer((_req, res) => res.end(payload));
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;

    for (let i = 0; i < 4; i++) {
        const reqPromise = once(server, "request");
        const cli = net.connect(port, "127.0.0.1");
        cli.on("error", () => {});
        await once(cli, "connect");
        cli.write("GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
        await reqPromise;
        cli.destroy();
    }

    const conn1 = once(server, "connection");
    const c1 = net.connect(port, "127.0.0.1");
    c1.on("error", () => {});
    const [srvSock1] = await conn1;
    srvSock1.emit("error", Object.assign(new Error("read ECONNRESET"), { code: "ECONNRESET" }));
    strictEqual(srvSock1.destroyed, true);
    c1.destroy();

    const conn2 = once(server, "connection");
    const c2 = net.connect(port, "127.0.0.1");
    let badResp = "";
    c2.on("data", (d) => { badResp += d.toString("latin1"); });
    c2.on("error", () => {});
    const c2Closed = once(c2, "close");
    const [srvSock2] = await conn2;
    srvSock2.emit("error", Object.assign(new Error("bad socket"), { code: "EBADF" }));
    await c2Closed;
    match(badResp, /^HTTP\/1\.1 400 Bad Request\r\n/);

    const okBody = await new Promise((resolve, reject) => {
        const req = http.get({ host: "127.0.0.1", port, path: "/ok", agent: false }, (res) => {
            let chunks = "";
            res.on("data", (d) => { chunks += d.toString("latin1"); });
            res.on("end", () => resolve(chunks));
        });
        req.on("error", reject);
    });
    strictEqual(okBody.length, payload.length);
    await new Promise((r) => server.close(r));
}

{
    const seen = [];
    const server = http.createServer((_req, res) => res.end("ok"));
    server.on("clientError", (err, sock) => {
        seen.push(err.code);
        sock.destroy();
    });
    await once(server.listen(0, "127.0.0.1"), "listening");
    const conn = once(server, "connection");
    const cli = net.connect(server.address().port, "127.0.0.1");
    cli.on("error", () => {});
    const [srvSock] = await conn;
    srvSock.emit("error", Object.assign(new Error("read ECONNRESET"), { code: "ECONNRESET" }));
    deepStrictEqual(seen, ["ECONNRESET"]);
    cli.destroy();
    await new Promise((r) => server.close(r));
}

{
    const server = https.createServer({ key, cert }, (_req, res) => res.end(payload));
    await once(server.listen(0, "127.0.0.1"), "listening");
    const port = server.address().port;

    for (let i = 0; i < 3; i++) {
        const reqPromise = once(server, "request");
        const cli = tls.connect({ host: "127.0.0.1", port, servername: "localhost", ca: cert });
        cli.on("error", () => {});
        await once(cli, "secureConnect");
        cli.write("GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
        await reqPromise;
        cli.destroy();
    }

    const okBody = await new Promise((resolve, reject) => {
        const req = https.get({ host: "127.0.0.1", port, servername: "localhost", ca: cert, agent: false }, (res) => {
            let chunks = "";
            res.on("data", (d) => { chunks += d.toString("latin1"); });
            res.on("end", () => resolve(chunks));
        });
        req.on("error", reject);
    });
    strictEqual(okBody.length, payload.length);
    await new Promise((r) => server.close(r));
}
"#,
    ));
}

#[test]
fn dns_ignores_spoofed_answers_and_times_out_without_valid_response() {
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let port = udp.local_addr().unwrap().port();
    let mock = std::thread::spawn(move || {
        let mut packet = [0; 4096];
        for good in [true, false] {
            let (n, client) = udp.recv_from(&mut packet).unwrap();
            let mut answer = packet[..n].to_vec();
            answer[2..4].copy_from_slice(&[0x81, 0x80]);
            answer[6..8].copy_from_slice(&[0, 1]);
            answer.extend([0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 192, 0, 2, 5]);
            let mut wrong_id = answer.clone();
            wrong_id[0] ^= 1;
            udp.send_to(&wrong_id, client).unwrap();
            let mut wrong_question = answer.clone();
            wrong_question[13] = b'x';
            udp.send_to(&wrong_question, client).unwrap();
            // NDNS-08: unknown-owner, CH-class and TC packets are no
            // longer whole-packet rejects (Node returns/filters/retries
            // them; covered by the shared JS suite), so they are not
            // part of this spoof set any more.
            let spoof = UdpSocket::bind("127.0.0.1:0").unwrap();
            spoof.send_to(&answer, client).unwrap();
            if good {
                udp.send_to(&answer, client).unwrap();
            }
        }
        udp // Keep the resolver endpoint open during the timeout.
    });
    let mut runtime = Runtime::new().unwrap();
    let result = runtime.run_source(
        "dns-loopback.mjs",
        &r#"
import dns from "node:dns";
import dp from "node:dns/promises";
import { deepStrictEqual, rejects, strictEqual } from "node:assert";
import { getBuiltinModule } from "node:process";
strictEqual(getBuiltinModule("dns/promises"), dp);
strictEqual(getBuiltinModule("node:dns"), dns);
deepStrictEqual(await dp.lookup("localhost", {family:4, all:true}), [{address:"127.0.0.1", family:4}]);
deepStrictEqual(await dp.lookupService("127.0.0.1", 80), {hostname:"localhost", service:"http"});
const resolver = new dp.Resolver();
resolver.setServers(["127.0.0.1:PORT"]);
resolver.setLocalAddress("127.0.0.1");
deepStrictEqual(await resolver.resolve4("loop.test", {ttl:true}), [{address:"192.0.2.5", ttl:30}]);
await rejects(resolver.resolve4("loop.test"), {code:"ETIMEOUT"});
"#.replace("PORT", &port.to_string()),
    );
    drop(mock.join().unwrap());
    result.expect("DNS operations");
}

#[cfg(feature = "node-http2")]
#[test]
fn http2_module_identity_and_real_h2c_transport() {
    run(r#"
import h2 from "node:http2";
import { Buffer } from "node:buffer";
import { getBuiltinModule } from "node:process";
import { strictEqual } from "node:assert";
for (const name of ["net", "tls", "dns", "dns/promises", "http", "https", "http2"]) {
    const loaded = await import("node:" + name);
    strictEqual(loaded.default, getBuiltinModule(name));
    strictEqual(loaded.default, getBuiltinModule("node:" + name));
}
const original = {initialWindowSize: 4096, enablePush: false};
const decoded = h2.getUnpackedSettings(h2.getPackedSettings(original));
strictEqual(decoded.initialWindowSize, 4096);
strictEqual(decoded.enablePush, false);

// Real zero-Tokio h2c wire transport: server, ALPN-less session, request,
// trailers, custom PING payload, and graceful close.
const server = h2.createServer((req, res) => {
    res.setHeader("x-transport", "h2c");
    res.end("h2c-ok");
});
await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
});
const port = server.address().port;
const session = h2.connect(`http://127.0.0.1:${port}`);
await new Promise((resolve, reject) => {
    session.once("connect", resolve);
    session.once("error", reject);
});
strictEqual(session.encrypted, false);
const req = session.request({":path": "/", ":method": "GET"});
req.end();
let body = "";
req.setEncoding("utf8");
req.on("data", (chunk) => { body += chunk; });
await new Promise((resolve, reject) => {
    req.once("end", resolve);
    req.once("error", reject);
});
strictEqual(body, "h2c-ok");
const payload = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]);
await new Promise((resolve, reject) => {
    session.ping(payload, (error, duration, echoed) => {
        if (error) reject(error);
        else {
            strictEqual(duration >= 0, true);
            strictEqual(Buffer.from(echoed).equals(Buffer.from(payload)), true);
            resolve();
        }
    });
});
await new Promise((resolve) => session.close(resolve));
await new Promise((resolve) => server.close(resolve));
"#);
}

#[cfg(not(feature = "node-http2"))]
#[test]
fn http2_settings_and_module_identity_but_no_transport() {
    run(r#"
import h2 from "node:http2";
import { getBuiltinModule } from "node:process";
import { strictEqual, throws } from "node:assert";
for (const name of ["net", "tls", "dns", "dns/promises", "http", "https", "http2"]) {
    const loaded = await import("node:" + name);
    strictEqual(loaded.default, getBuiltinModule(name));
    strictEqual(loaded.default, getBuiltinModule("node:" + name));
}
const original = {initialWindowSize: 4096, enablePush: false};
const decoded = h2.getUnpackedSettings(h2.getPackedSettings(original));
strictEqual(decoded.initialWindowSize, 4096);
strictEqual(decoded.enablePush, false);
for (const op of [
    () => h2.connect("https://127.0.0.1"),
    () => new h2.ClientHttp2Session("https://127.0.0.1"),
    () => new h2.ServerHttp2Session(),
    ...["goaway", "close", "ping", "settings", "destroy", "ref", "unref", "setTimeout"]
        .map(name => () => h2.ServerHttp2Session.prototype[name].call({})),
    () => h2.createServer(),
    () => h2.createSecureServer(),
    () => new h2.Http2Server().listen(0, "127.0.0.1"),
    () => h2.performServerHandshake(),
]) throws(op, {code:"ERR_NOT_IMPLEMENTED"});
"#);
}

#[test]
fn dropped_runtime_releases_listeners() {
    for _ in 0..4 {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        run(&format!(
            r#"
import net from "node:net";
import {{ once }} from "node:events";
const server = net.createServer();
await once(server.listen({}, "127.0.0.1"), "listening");
server.unref();
"#,
            addr.port()
        ));
        TcpListener::bind(addr).expect("listener released before Runtime::drop returns");
    }
}

#[test]
fn commonjs_and_process_reuse_esm_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.mjs");
    std::fs::write(
        &path,
        r#"
import { strictEqual } from "node:assert";
import { createRequire } from "node:module";
import { getBuiltinModule } from "node:process";
const require = createRequire(import.meta.url);
for (const name of ["net", "tls", "dns", "dns/promises", "http", "https", "http2"]) {
    const builtin = (await import("node:" + name)).default;
    strictEqual(require(name), builtin);
    strictEqual(require("node:" + name), builtin);
    strictEqual(getBuiltinModule(name), builtin);
}
"#,
    )
    .unwrap();
    Runtime::with_options(RuntimeOptions::new().with_local_cjs_root(dir.path()))
        .unwrap()
        .run_file(path)
        .unwrap();
}

#[cfg(feature = "node-http2")]
#[test]
fn lite_http2_serves_more_than_4096_sequential_streams_on_one_session() {
    let mut runtime = Runtime::new().expect("runtime");
    let loaded = runtime
        .load_source(
            "h2-sequential.mjs",
            r#"
import http2 from "node:http2";
const server = http2.createServer();
server.on("error", () => {});
server.on("sessionError", () => {});
server.on("stream", (stream) => {
    stream.respond({ ":status": 204 });
    stream.end();
});
let session = null;
export async function start() {
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = server.address().port;
    session = http2.connect(`http://127.0.0.1:${port}`);
    await new Promise((resolve, reject) => {
        session.once("connect", resolve);
        session.once("error", reject);
    });
    return 0;
}
export async function step() {
    return await new Promise((resolve, reject) => {
        const stream = session.request({ ":path": "/", ":method": "GET" }, { endStream: true });
        stream.on("error", reject);
        stream.resume();
        stream.on("end", () => resolve(1));
    });
}
export async function finish() {
    await new Promise((resolve) => session.close(resolve));
    await new Promise((resolve) => server.close(resolve));
    return "ok";
}
"#,
        )
        .expect("load sequential HTTP/2 module");
    runtime
        .call_export(&loaded, "start", vec![])
        .expect("start HTTP/2 session");
    for _ in 0..4100 {
        assert_eq!(
            runtime
                .call_export(&loaded, "step", vec![])
                .expect("sequential stream"),
            HostValue::Int(1)
        );
    }
    assert_eq!(
        runtime
            .call_export(&loaded, "finish", vec![])
            .expect("finish"),
        HostValue::String("ok".to_owned())
    );
}

/// Minimal raw HTTP/2 peer for the locally-closed-stream test: answers
/// every HEADERS frame with `:status 204` + END_STREAM and ignores
/// RST_STREAM. A simoom-h2 server cannot be used here because its
/// (correct) Rapid Reset budget legitimately GOAWAYs a session after 200
/// received RST_STREAM frames in 10s, long before 4,100 are sent.
#[cfg(feature = "node-http2")]
fn spawn_raw_h2_peer() -> u16 {
    use std::io::{Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").expect("raw h2 peer bind");
    let port = listener.local_addr().expect("raw h2 peer addr").port();
    std::thread::spawn(move || {
        let Ok((mut tcp, _)) = listener.accept() else {
            return;
        };
        let _ = tcp.set_nodelay(true);
        let mut preface = [0u8; 24];
        if tcp.read_exact(&mut preface).is_err() {
            return;
        }
        // Server SETTINGS (empty payload).
        if tcp.write_all(&[0, 0, 0, 4, 0, 0, 0, 0, 0]).is_err() {
            return;
        }
        let mut header = [0u8; 9];
        loop {
            if tcp.read_exact(&mut header).is_err() {
                return;
            }
            let len =
                ((header[0] as usize) << 16) | ((header[1] as usize) << 8) | header[2] as usize;
            let ty = header[3];
            let flags = header[4];
            let stream = u32::from_be_bytes([header[5] & 0x7f, header[6], header[7], header[8]]);
            let mut payload = vec![0u8; len];
            if tcp.read_exact(&mut payload).is_err() {
                return;
            }
            match ty {
                0x06 if flags & 0x01 == 0 => {
                    // PING -> PING ACK with the same payload.
                    let mut out = vec![0, 0, 8, 6, 1, 0, 0, 0, 0];
                    out.extend_from_slice(&payload[..payload.len().min(8)]);
                    if tcp.write_all(&out).is_err() {
                        return;
                    }
                }
                0x04 if flags & 0x01 == 0 => {
                    // SETTINGS -> SETTINGS ACK.
                    if tcp.write_all(&[0, 0, 0, 4, 1, 0, 0, 0, 0]).is_err() {
                        return;
                    }
                }
                0x01 => {
                    // HEADERS -> 204 + END_STREAM. HPACK literal without
                    // indexing, name index 8 (:status), value "204".
                    let mut out = vec![
                        0,
                        0,
                        5,
                        1,
                        0x05,
                        (stream >> 24) as u8,
                        (stream >> 16) as u8,
                        (stream >> 8) as u8,
                        stream as u8,
                    ];
                    out.extend_from_slice(&[0x08, 0x03, b'2', b'0', b'4']);
                    if tcp.write_all(&out).is_err() {
                        return;
                    }
                }
                0x07 => return, // GOAWAY: client is done.
                _ => {}
            }
        }
    });
    port
}

#[cfg(feature = "node-http2")]
#[test]
fn lite_http2_serves_more_than_4096_locally_closed_streams_on_one_session() {
    let port = spawn_raw_h2_peer();
    let mut runtime = Runtime::new().expect("runtime");
    let loaded = runtime
        .load_source(
            "h2-locally-closed.mjs",
            &(format!(
                r#"
import http2 from "node:http2";
let session = null;
export async function start() {{
    session = http2.connect(`http://127.0.0.1:{port}`);
    await new Promise((resolve, reject) => {{
        session.once("connect", resolve);
        session.once("error", reject);
    }});
    return 0;
}}
"#,
            ) + r#"
let steps = 0;
export async function step() {
    const closed = await new Promise((resolve, reject) => {
        const stream = session.request({ ":path": "/", ":method": "GET" }, { endStream: true });
        stream.on("error", (error) => {
            // A stream-limit rejection means a closed slot leaked; every
            // other terminal error is an expected consequence of our RST.
            if (error.code === "ERR_HTTP2_STREAM_LIMIT") reject(error);
        });
        stream.once("close", () => resolve(1));
        // Local close (RST_STREAM) before the response arrives: this path
        // never calls http2StreamRelease, so the native slot must be
        // retired by StreamClose itself or the session exhausts MAX_STREAMS.
        stream.close(8);
    });
    // Local closes settle without a network round trip, so pace the loop
    // occasionally to let the reactor deliver completions instead of
    // accumulating thousands of in-flight ops.
    if (++steps % 128 === 0) await new Promise((resolve) => setTimeout(resolve, 0));
    return closed;
}
export async function finish() {
    await new Promise((resolve) => setTimeout(resolve, 20));
    await new Promise((resolve) => session.close(resolve));
    return "ok";
}
"#),
        )
        .expect("load locally closed HTTP/2 module");
    runtime
        .call_export(&loaded, "start", vec![])
        .expect("start HTTP/2 session");
    for _ in 0..4100 {
        assert_eq!(
            runtime
                .call_export(&loaded, "step", vec![])
                .expect("locally closed stream"),
            HostValue::Int(1)
        );
    }
    assert_eq!(
        runtime
            .call_export(&loaded, "finish", vec![])
            .expect("finish"),
        HostValue::String("ok".to_owned())
    );
}

#[cfg(feature = "node-http2")]
#[test]
fn lite_http2_pre_listen_unref_lets_runtime_exit() {
    // server.unref() before listen() must propagate to the native accept
    // pump once the listen op resolves; otherwise run_source hangs on the
    // parked serverNext op.
    run(r#"
import http2 from "node:http2";
const server = http2.createServer();
server.on("error", () => {});
server.on("stream", () => {});
server.unref();
server.listen(0, "127.0.0.1");
"#);
}

#[cfg(feature = "node-http2")]
#[test]
fn lite_http2_open_stream_session_unref_lets_runtime_exit() {
    // With a request in flight whose response never arrives, unref'ing the
    // client session (and the server) must unref every parked stream op so
    // run_source returns instead of hanging.
    run(r#"
import http2 from "node:http2";
let sawServerStream;
const serverStreamSeen = new Promise((resolve) => { sawServerStream = resolve; });
const server = http2.createServer();
server.on("error", () => {});
server.on("sessionError", () => {});
server.on("stream", (stream) => {
    stream.on("error", () => {});
    sawServerStream();
    // Never respond: the exchange stays open on both peers.
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const session = http2.connect(`http://127.0.0.1:${server.address().port}`);
session.on("error", () => {});
await new Promise((resolve, reject) => {
    session.once("connect", resolve);
    session.once("error", reject);
});
const stream = session.request({ ":path": "/hang", ":method": "GET" });
stream.on("error", () => {});
stream.end();
await serverStreamSeen;
session.unref();
server.unref();
"#);
}

#[cfg(feature = "node-http2")]
#[test]
fn lite_http2_graceful_goaway_drains_and_abrupt_close_settles() {
    let mut runtime = Runtime::new().expect("runtime");
    let loaded = runtime
        .load_source(
            "h2-goaway.mjs",
            r#"
import { once } from "node:events";
import http2 from "node:http2";

async function withServer(handler, body) {
    const server = http2.createServer();
    server.on("error", () => {});
    server.on("sessionError", () => {});
    server.on("stream", handler);
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = server.address().port;
    const session = http2.connect(`http://127.0.0.1:${port}`);
    session.on("error", () => {});
    await new Promise((resolve, reject) => {
        session.once("connect", resolve);
        session.once("error", reject);
    });
    const serverSession = once(server, "session").then(([value]) => value);
    try {
        return await body(session, serverSession);
    } finally {
        session.destroy();
        await new Promise((resolve) => server.close(resolve));
    }
}

function request(session, path) {
    return new Promise((resolve, reject) => {
        const stream = session.request({ ":path": path, ":method": "GET" });
        const out = { body: "", error: null };
        stream.on("data", (chunk) => { out.body += chunk.toString(); });
        stream.on("error", (error) => { out.error = error; resolve(out); });
        stream.on("end", () => resolve(out));
        stream.end();
    });
}

export async function gracefulDrain() {
    let sawDrain;
    const drainSeen = new Promise((resolve) => { sawDrain = resolve; });
    return await withServer((stream, headers) => {
        if (headers[":path"] === "/drain") sawDrain();
        stream.respond({ ":status": 200 });
        setTimeout(() => stream.end("drained-body"), 50);
    }, async (session, serverSession) => {
        const peer = await serverSession;
        const reply = request(session, "/drain");
        // Wait until the server accepted the stream before GOAWAY(0), so
        // the drain never races stream creation (last-stream-id rules).
        await drainSeen;
        peer.goaway(0);
        return (await reply).body;
    });
}

export async function rapidReset() {
    const server = http2.createServer();
    server.on("error", () => {});
    server.on("sessionError", () => {});
    server.on("stream", (stream, headers) => {
        if (headers[":path"] === "/ok") {
            stream.respond({ ":status": 200 });
            stream.end("ok");
        }
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const session = http2.connect(`http://127.0.0.1:${server.address().port}`);
    session.on("error", () => {});
    await new Promise((resolve, reject) => {
        session.once("connect", resolve);
        session.once("error", reject);
    });
    let closed = false;
    session.on("close", () => { closed = true; });
    for (let i = 0; i < 32 && !closed; i++) {
        let stream;
        try {
            stream = session.request({ ":path": "/rapid" });
        } catch {
            break;
        }
        stream.on("error", () => {});
        stream.end();
        stream.close(8);
    }
    let survived = false;
    if (!closed) {
        const reply = await request(session, "/ok");
        survived = reply.error === null && reply.body === "ok";
    }
    session.destroy();
    await new Promise((resolve) => setTimeout(resolve, 50));
    await new Promise((resolve) => server.close(resolve));
    return survived ? "ok" : "closed";
}

export async function abruptClose() {
    return await withServer((stream) => {
        stream.respond({ ":status": 200 });
        // Tear the session down mid-response; the client must observe an
        // error/close instead of hanging forever.
        setTimeout(() => stream.session.destroy(), 10);
    }, async (session) => {
        const reply = await request(session, "/abrupt");
        return reply.error === null ? "closed" : "error";
    });
}
"#,
        )
        .expect("load HTTP/2 goaway module");
    assert_eq!(
        runtime
            .call_export(&loaded, "gracefulDrain", vec![])
            .expect("graceful drain"),
        HostValue::String("drained-body".to_owned())
    );
    let abrupt = runtime
        .call_export(&loaded, "abruptClose", vec![])
        .expect("abrupt close");
    assert!(
        matches!(abrupt, HostValue::String(ref value) if value == "error" || value == "closed"),
        "unexpected abrupt-close result: {abrupt:?}"
    );
    let rapid = runtime
        .call_export(&loaded, "rapidReset", vec![])
        .expect("rapid reset");
    assert!(
        matches!(rapid, HostValue::String(ref value) if value == "ok" || value == "closed"),
        "unexpected rapid-reset result: {rapid:?}"
    );
}

#[cfg(feature = "node-http2")]
#[test]
fn lite_http2_goaway_delivered_without_spurious_reset() {
    // Regression (Windows ARM64 smoke): a graceful GOAWAY must reach the
    // peer as a goaway event, not be clobbered by a TCP RST from closing
    // the sending socket with unread inbound bytes.
    let mut runtime = Runtime::new().expect("runtime");
    let loaded = runtime
        .load_source(
            "h2-goaway-delivery.mjs",
            r#"
import { once } from "node:events";
import http2 from "node:http2";

export async function goawayDelivery() {
    const server = http2.createServer();
    server.on("error", () => {});
    server.on("sessionError", () => {});
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const errors = [];
    const serverSession = once(server, "session").then(([value]) => value);
    const session = http2.connect(`http://127.0.0.1:${server.address().port}`);
    session.on("error", (error) => errors.push(String(error.code ?? error)));
    await new Promise((resolve, reject) => {
        session.once("connect", resolve);
        session.once("error", reject);
    });
    const peerSession = await serverSession;
    const goaway = once(session, "goaway");
    peerSession.goaway(http2.constants.NGHTTP2_ENHANCE_YOUR_CALM);
    const [code] = await goaway;
    session.destroy();
    await new Promise((resolve) => setTimeout(resolve, 50));
    await new Promise((resolve) => server.close(resolve));
    return errors.length === 0 ? `goaway:${code}` : `errors:${errors.join(",")},goaway:${code}`;
}
"#,
        )
        .expect("load HTTP/2 goaway delivery module");
    assert_eq!(
        runtime
            .call_export(&loaded, "goawayDelivery", vec![])
            .expect("goaway delivery"),
        HostValue::String("goaway:11".to_owned())
    );
}

#[cfg(unix)]
#[test]
fn unix_socket_unlinked_synchronously_on_close_and_relisten_survives_old_teardown() {
    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("close-race.sock");
    run(&format!(
        r#"
import net from "node:net";
import fs from "node:fs";
import {{ once }} from "node:events";
import {{ setTimeout }} from "node:timers/promises";
import {{ strictEqual }} from "node:assert";
const sockPath = {};
const server = net.createServer();
await once(server.listen(sockPath), "listening");
strictEqual(fs.existsSync(sockPath), true);
await new Promise(resolve => server.close(resolve));
// No delay: the socket file must already be unlinked when "close" fires.
strictEqual(fs.existsSync(sockPath), false, "unix socket must be unlinked by close");
const server2 = net.createServer();
await once(server2.listen(sockPath), "listening");
strictEqual(fs.existsSync(sockPath), true);
// Give the old listener's background driver teardown time to wake up; its
// inode-checked unlink must not remove the new socket at the same path.
await setTimeout(100);
strictEqual(fs.existsSync(sockPath), true, "old teardown must not unlink new socket");
const client = net.connect(sockPath);
await once(client, "connect");
const clientClosed = once(client, "close");
client.destroy();
await clientClosed;
await new Promise(resolve => server2.close(resolve));
strictEqual(fs.existsSync(sockPath), false, "second close must unlink synchronously");
"#,
        serde_json::to_string(sock_path.to_str().unwrap()).unwrap()
    ));
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_filesystem_denies_network_work() {
    for module in [
        "net",
        "tls",
        "dns",
        "dns/promises",
        "http",
        "https",
        "http2",
    ] {
        let source = format!("import 'node:{module}';");
        let err = Runtime::with_options(
            RuntimeOptions::new()
                .with_virtual_fs([("/main.mjs".into(), source.as_bytes().into())].into()),
        )
        .unwrap()
        .run_file("/main.mjs")
        .expect_err("virtual filesystem must not import native networking");
        assert!(
            err.to_string()
                .contains("Node.js built-in modules are disabled")
        );
    }
}
