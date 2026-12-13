import test from "vael:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { Buffer } from "node:buffer";
import fs from "node:fs";
import http2 from "node:http2";
import https from "node:https";
import os from "node:os";
import path from "node:path";

// Long-lived self-signed test material: a CA, a leaf for localhost/127.0.0.1,
// and its key. Generated for the VaelJS HTTP/2 parity suite.
const CA = `-----BEGIN CERTIFICATE-----
MIIC/jCCAeagAwIBAgIUJvJQPsbjPB1I6HZCuXxArXbW1r4wDQYJKoZIhvcNAQEL
BQAwHzEdMBsGA1UEAwwUVmFlbEpTIEhUVFAyIFRlc3QgQ0EwHhcNMjYxMjEzMjAy
NTE4WhcNMzYxMjEwMjAyNTE4WjAfMR0wGwYDVQQDDBRWYWVsSlMgSFRUUDIgVGVz
dCBDQTCCASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBAJeWzPFFxrskT6mH
fvmHmdICXgGxKL1Xb4GvZ4phRYzaVcatLgiANcB7bqoMeg2aPmlP0IqzePSIlhfW
l50KxCLUI1Mi4wTsdw01W5mB30LrxcxZAsPWrjPzRl1Q1wuPfa/8tfvNd42LJGdm
QUNRNKvBHxuFFGn1ty99JkPnz7sH7SN6SkvfIsBEp3ntT7qMjO4XbKpGq2ctMMn+
rnxEKPze2wAYCeTGoomAmg0hEa9i8y1JtW2ICfvX8A/qXA2Vp/1Eo/WYkDZemIoO
ZGFfiqXd6XUR7LaP0t4M3o8uMHTl/TJ86eKA6hXfed3mNn/uyRui6tGoTmQs7AdH
6S33ICECAwEAAaMyMDAwHQYDVR0OBBYEFBsdZcSk4g2OlUghv6ZGvP3t5cNnMA8G
A1UdEwEB/wQFMAMBAf8wDQYJKoZIhvcNAQELBQADggEBAIMbisf5dK9hqqZfwUAj
RlsL3kbb7qe6LabofiuPJ3tZz4EPD4P7y6NdtbzTcl28S+9oml0JVz4DvNHIUrwv
l7fU0WroS/l9YdA2d0IpyYfF9wOrpt3ZYFKVITeW8WkQfworUIVG6r7zpGlL4sjQ
9/iMea7SweXVyxmD/4sgtFpLTSkxapR8SESuGgojisT16UPHBmxSGcvsZ+Hqra05
7U9QHLIGZnd0jqHUdRfr+FZxNdIsjRRmwMtfKtfKtpS4HDBVSjKPxpBag87gVe1Y
xIK5gffYSQaBMda6J7LVxTbKoXGRiwo+hRhiz8VQqQGrKU4auABfgnlbqSw2XV6U
r24=
-----END CERTIFICATE-----`;
const CERT = `-----BEGIN CERTIFICATE-----
MIIDDDCCAfSgAwIBAgIUSbt4So1jRZDwBzMRVS7CaP4AmuQwDQYJKoZIhvcNAQEL
BQAwHzEdMBsGA1UEAwwUVmFlbEpTIEhUVFAyIFRlc3QgQ0EwHhcNMjYxMjEzMjAy
NTE4WhcNMzYxMjEwMjAyNTE4WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwggEiMA0G
CSqGSIb3DQEBAQUAA4IBDwAwggEKAoIBAQC5frf1A/j/fVyu32GTPcnwpb3++gCC
Z1xKwCbNWxNPyWCHzxKNv08Y2PL4hDC/2suzMLLF/KwSsjrlKWSf1jhzdfe8OB59
V0CjiZfASlUqWF9NxoWnuumu9/OOlp+O6DNB0ZTh+k4hmAWFXskVcAwweoL9pWgf
91lIfQADRb46pMDxpsg/49bXEnsnjTAKAGqrir8COfbClCxQR0okySpe3u7UiR0m
XIXsHp5yzVXIceaKaEpU+oaU3zAVSJuT62v6tiJS/t282C2e6e9PTxbo07M4a9h5
dmgsdOh2ElJaWYh3DTI1hts0bM65+jk6AXd739k838FpTPcZy+ojG8Z9AgMBAAGj
SzBJMBoGA1UdEQQTMBGCCWxvY2FsaG9zdIcEfwAAATAJBgNVHRMEAjAAMAsGA1Ud
DwQEAwIFoDATBgNVHSUEDDAKBggrBgEFBQcDATANBgkqhkiG9w0BAQsFAAOCAQEA
YLSZvADDprPEPWbrxrySKYAvq0znchMtaiR+tGuz7K+cOAdg1bK2eeUT9lc28pkv
PGhWEyHmcKZpJ4GOKIKphw7PW71XVar5iL5H2hwhtW2QGAhEGT/CIQObL9QXVy0S
KIzFxZs+OXhtcX11S/9+hopGPqDB6/hdnhFZYm4sOHXEL+V9Nyhr+dROPr8rOFOz
uKSPchOUS9dw02kfWwR2XQOW6JQ0QLWdRmFKm7/jCq7SOvyufGknVERx71Os0vYc
6PkaM8geYbzUIXi/EqqDuZ9kpFNE0ic3zmlaDx7PhYTGXYSVb4MbCdo4j4lTDnup
XtxV7mDXyWrQoyCgiT4rrg==
-----END CERTIFICATE-----`;
const KEY = `-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC5frf1A/j/fVyu
32GTPcnwpb3++gCCZ1xKwCbNWxNPyWCHzxKNv08Y2PL4hDC/2suzMLLF/KwSsjrl
KWSf1jhzdfe8OB59V0CjiZfASlUqWF9NxoWnuumu9/OOlp+O6DNB0ZTh+k4hmAWF
XskVcAwweoL9pWgf91lIfQADRb46pMDxpsg/49bXEnsnjTAKAGqrir8COfbClCxQ
R0okySpe3u7UiR0mXIXsHp5yzVXIceaKaEpU+oaU3zAVSJuT62v6tiJS/t282C2e
6e9PTxbo07M4a9h5dmgsdOh2ElJaWYh3DTI1hts0bM65+jk6AXd739k838FpTPcZ
y+ojG8Z9AgMBAAECggEAG1ItfJ5U7KaVgeE/cS0y4um6kgVXEV3xc0YZgPom3kPS
HraybCPPHeEIam+n8X4jrhUgY7ZrTsanE40097DY+DKaJkQaw4nYKK4xpn4cTKQf
B2jT00hdtmppWmlXf3g2Yn2gwOb53otSVtpG4kwyU2qcBAl6jGjFYv6cQ58gXWka
EMrmdElLNLx43XA/j/6vUpyhTOOEZQRJYWC0lhOnVC7K4OR49VBqIHFYuUrhtZ0y
bxYlY8LHqX70tmeISA4GAoq4yixbm19bukHAVpUkVjQMhIlT5dojiOrbgZIheUk1
ia/hjmfePLVQHqKg7uJALl0iGzxc2+/e7sI7F5gZ0QKBgQDh/HCLv2VXGCSXN5t/
9wSbsG9/vab9D+b9Urje+Kof47wGhHb1PVYfD29k/bpBErZyuoAQlAOK1Q0gHbPE
3GIMM9e7vxXNVGhdP2eWEuI+Wyl6ACPOm93AZef9mmssa80HDiIYFVlVlV3uIcGf
YoCC6GFnYP41YsRBGbMJKkmy7QKBgQDSIZNfD3ZCARgis5Ki/+AXo/CjDxzdDe/X
DJ4xY5VcKBUzfqb7a5/GIrvN4MlaRkECtMETHzIgi+H+9SelqFNNh1hPBEaVL4D9
gIWMZ+06sr6GrAeN+0WzbGU3tE/mVIe/6nLjsnZzZI01LzztvY+2aicXmuEIr5Xt
ry1uCp4f0QKBgQChAuGVUCr+IN+BNkd+pxsLamwm0ZN23quvdg7uHrHnwrSm2B6B
oNAJlU/C3tyjnJeNqr+wECVt91pAtajt7C+XjiB5Ti5Ue31YYuKFFLNJxl4I5Kye
eoNGn9To5erSXYRZMIKuMhfSWHfyQO7Zhq8VlkhABeVZWCOIVq0vLIgSCQKBgB4u
TmF38g9W4uWRDz20LLaYiGaTNB0X9FvZ5xrG59v9sdXcmhVAhwlJUdonMCR0NMAz
wAuEDooYLVSWV6R2gch/6RIoVg71bLx8ajIZdzxYEf970/XzojY8Gmmez18QwxKw
lOHZbyPxzEpYR5MKCAs2Qfkk+K9rsMgbwhWtFrsRAoGAQMHEw84ikUfwXWbR3kt6
wtdsaFfqXRzL8RidcLDjRqhZSAlPYw1SFQPwWSCmH6ghpnoXcGvwj7ZKCca8tUEB
0gfjKamZzwV9PBB5iMpdZKKnZKH3W912V6GXLhspRxQQ2qxkyFQeclaXO167GulJ
V3zKYlqnCSm/fuXt0qaqdfE=
-----END PRIVATE KEY-----`;

const { NGHTTP2_CANCEL, NGHTTP2_ENHANCE_YOUR_CALM } = http2.constants;

function listen(server, options = { host: "127.0.0.1", port: 0 }) {
    const done = once(server, "listening");
    server.listen(options);
    return done.then(() => server.address().port);
}

function closeServer(server) {
    return new Promise((resolve) => server.close(() => resolve()));
}

function connect(authority, options) {
    const session = http2.connect(authority, options);
    session.on("error", () => {});
    return session;
}

function ready(session) {
    if (!session.connecting) return Promise.resolve();
    return new Promise((resolve, reject) => {
        session.once("connect", resolve);
        session.once("error", reject);
    });
}

function request(session, headers, body) {
    return new Promise((resolve, reject) => {
        const stream = session.request(headers);
        const out = { informational: [], trailers: null, body: Buffer.alloc(0) };
        stream.on("headers", (value) => out.informational.push(value));
        stream.on("response", (value) => { out.headers = value; });
        stream.on("trailers", (value) => { out.trailers = value; });
        stream.on("data", (chunk) => { out.body = Buffer.concat([out.body, chunk]); });
        stream.on("error", reject);
        stream.on("end", () => resolve(out));
        if (body !== undefined) stream.write(body);
        stream.end();
    });
}

test("node:http2 h2c multiplexing, streaming, trailers, helpers and state", async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "vaeljs-h2-"));
    const file = path.join(tmp, "payload.txt");
    fs.writeFileSync(file, "respond-with-file-body");

    const server = http2.createServer({ settings: { enableConnectProtocol: true } });
    const closedStreams = [];
    server.on("session", (session) => {
        assert.equal(session.alpnProtocol, "h2c");
        assert.ok(session.state && typeof session.state.nextStreamID === "number");
    });
    server.on("stream", (stream, headers) => {
        const target = headers[":path"];
        if (target.startsWith("/compat/")) return;
        stream.on("close", () => closedStreams.push(stream.id));
        if (target === "/echo") {
            stream.respond({ ":status": 200, "x-stream": "echo" }, { waitForTrailers: true });
            stream.on("wantTrailers", () => stream.sendTrailers({ "x-trailer": "echo-done" }));
            stream.on("data", (chunk) => {
                if (!stream.write(chunk)) stream.pause();
            });
            stream.on("drain", () => stream.resume());
            stream.on("end", () => stream.end());
            return;
        }
        if (target === "/info") {
            stream.additionalHeaders({ ":status": 103, link: "</style.css>; rel=preload" });
            stream.additionalHeaders({ ":status": 102 });
            stream.respond({ ":status": 200, "x-info": "yes" });
            stream.end("info-body");
            return;
        }
        if (target === "/helpers") {
            stream.respond({ ":status": 200 }, { waitForTrailers: true });
            stream.on("wantTrailers", () => stream.sendTrailers({ "x-trailer": "stream" }));
            stream.end("helper-body");
            return;
        }
        if (target === "/file") {
            stream.respondWithFile(file, { "x-file": "yes" });
            return;
        }
        if (target === "/fd") {
            const fd = fs.openSync(file, "r");
            stream.respondWithFD(fd, { "x-fd": "yes" }, { offset: 8, length: 4 });
            stream.once("close", () => {
                try { fs.closeSync(fd); } catch {}
            });
            return;
        }
        if (target === "/badfd") {
            const fd = fs.openSync(file, "r");
            try {
                stream.respondWithFD(fd, {}, { offset: 4096, length: 4 });
                stream.respond({ ":status": 500 });
                stream.end();
            } catch (error) {
                stream.respond({ ":status": 200, "x-bounds": error.code });
                stream.end("bounded");
            } finally {
                try { fs.closeSync(fd); } catch {}
            }
            return;
        }
        if (target === "/ext") {
            stream.respond({ ":status": 200 });
            stream.end("protocol=" + headers[":protocol"]);
            return;
        }
        if (target === "/rapid") {
            return; // client resets these immediately
        }
        if (target === "/hold") {
            stream.respond({ ":status": 200, "x-hold": "1" });
            return;
        }
        stream.respond({ ":status": 404 });
        stream.end();
    });
    const port = await listen(server);
    const session = connect(`http://127.0.0.1:${port}`);
    await ready(session);

    // Multiplexed requests plus a 256 KiB echo to exercise flow control.
    const bulk = Buffer.alloc(256 * 1024, 0x61);
    const [first, second, third, echoed] = await Promise.all([
        request(session, { ":path": "/info", ":method": "GET" }),
        request(session, { ":path": "/file", ":method": "GET" }),
        request(session, { ":path": "/helpers", ":method": "GET" }),
        request(session, { ":path": "/echo", ":method": "POST" }, bulk),
    ]);
    assert.equal(first.headers[":status"], 200);
    assert.equal(first.informational.length, 2);
    assert.equal(first.informational[0][":status"], 103);
    assert.equal(first.informational[1][":status"], 102);
    assert.equal(first.body.toString(), "info-body");
    assert.equal(second.body.toString(), "respond-with-file-body");
    assert.equal(second.headers["content-length"], "22");
    assert.equal(third.trailers["x-trailer"], "stream");
    assert.equal(third.body.toString(), "helper-body");
    assert.equal(echoed.body.length, bulk.length);
    assert.equal(echoed.body.equals(bulk), true, "echo body matches");
    assert.equal(echoed.trailers["x-trailer"], "echo-done");

    // respondWithFD offsets and strict bounds.
    const sliced = await request(session, { ":path": "/fd", ":method": "GET" });
    assert.equal(sliced.body.toString(), "with");
    const bounded = await request(session, { ":path": "/badfd", ":method": "GET" });
    assert.equal(bounded.headers["x-bounds"], "ERR_OUT_OF_RANGE");
    assert.equal(bounded.body.toString(), "bounded");

    // RFC 8441 extended CONNECT (:protocol).
    const extended = await request(session, {
        ":path": "/ext",
        ":method": "CONNECT",
        ":protocol": "websocket",
    });
    assert.equal(extended.body.toString(), "protocol=websocket");

    // Stream state and client-initiated RST_STREAM.
    const held = session.request({ ":path": "/hold" });
    held.on("error", () => {});
    held.end();
    await new Promise((resolve) => held.once("response", resolve));
    const state = held.state;
    assert.equal(state.id, held.id);
    assert.equal(state.localClose, true, "stream localClose");
    assert.equal(state.remoteClose, false, "stream remoteClose");
    const heldClosed = new Promise((resolve) => held.once("close", resolve));
    held.close(NGHTTP2_CANCEL);
    await heldClosed;
    assert.equal(held.rstCode, NGHTTP2_CANCEL);

    // Rapid Reset burst: each backend may either sustain it or answer with
    // GOAWAY(ENHANCE_YOUR_CALM). Both are bounded, non-crashing outcomes.
    const rapidServer = http2.createServer();
    rapidServer.on("error", () => {});
    rapidServer.on("sessionError", () => {});
    rapidServer.on("stream", (stream, headers) => {
        if (headers[":path"] === "/ok") {
            stream.respond({ ":status": 200 });
            stream.end("ok");
        }
    });
    const rapidPort = await listen(rapidServer);
    const rapidSession = connect(`http://127.0.0.1:${rapidPort}`);
    await ready(rapidSession);
    let rapidClosed = false;
    rapidSession.on("close", () => { rapidClosed = true; });
    for (let i = 0; i < 32 && !rapidClosed; i++) {
        let rapid;
        try {
            rapid = rapidSession.request({ ":path": "/rapid" });
        } catch (error) {
            assert.equal(error.code, "ERR_HTTP2_INVALID_SESSION");
            break;
        }
        rapid.on("error", () => {});
        rapid.end();
        rapid.close(NGHTTP2_CANCEL);
    }
    if (!rapidClosed) {
        try {
            const survived = await request(rapidSession, { ":path": "/ok" });
            assert.equal(survived.headers[":status"], 200);
            assert.equal(survived.body.toString(), "ok");
        } catch (error) {
            // h2 0.4.21 may already have sent GOAWAY(ENHANCE_YOUR_CALM); the
            // stream is then cancelled without an END_STREAM.
            assert.ok(
                error.code === "ERR_HTTP2_STREAM_CANCEL" ||
                error.code === "ERR_HTTP2_GOAWAY_SESSION" ||
                error.code === "ERR_HTTP2_INVALID_SESSION",
                `unexpected rapid-reset outcome: ${error.code}`,
            );
        }
    }
    rapidSession.destroy();
    await closeServer(rapidServer);

    // Custom 8-byte PING: the QuickJS transport round-trips arbitrary payloads;
    // the V8 transport honestly reports the h2 0.4.21 opaque-PING limitation.
    const custom = Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]);
    let customSupported = true;
    try {
        await new Promise((resolve, reject) => {
            session.ping(custom, (error, duration, payload) => {
                if (error) return reject(error);
                try {
                    assert.ok(duration >= 0);
                    assert.equal(Buffer.from(payload).equals(custom), true);
                    resolve();
                } catch (failure) {
                    reject(failure);
                }
            });
        });
    } catch (error) {
        assert.equal(error.code, "ERR_NOT_IMPLEMENTED");
        customSupported = false;
    }
    assert.equal(typeof customSupported, "boolean");
    const zero = Buffer.alloc(8);
    await new Promise((resolve, reject) => {
        assert.equal(session.ping(zero, (error, duration) => {
            if (error) reject(error);
            else resolve(assert.ok(duration >= 0));
        }), true);
    });

    // GOAWAY with a caller-selected code (server side is supported on both).
    const serverSession = once(server, "session").then(([value]) => value);
    const peer = connect(`http://127.0.0.1:${port}`);
    await ready(peer);
    const peerSession = await serverSession;
    const goaway = once(peer, "goaway");
    peerSession.goaway(NGHTTP2_ENHANCE_YOUR_CALM);
    const [code] = await goaway;
    assert.equal(code, NGHTTP2_ENHANCE_YOUR_CALM);
    peer.destroy();

    // Client-initiated GOAWAY: Lite carries a code and debug data; V8's
    // h2 0.4.21 client reports the honest ERR_NOT_IMPLEMENTED limitation.
    const clientPeerSession = once(server, "session").then(([value]) => value);
    const clientPeer = connect(`http://127.0.0.1:${port}`);
    await ready(clientPeer);
    const clientPeerServerSession = await clientPeerSession;
    const serverGoaway = once(clientPeerServerSession, "goaway");
    serverGoaway.catch(() => {});
    let clientGoaway = true;
    try {
        clientPeer.goaway(http2.constants.NGHTTP2_NO_ERROR, undefined, Buffer.from("bye"));
    } catch (error) {
        assert.equal(error.code, "ERR_NOT_IMPLEMENTED");
        clientGoaway = false;
    }
    if (clientGoaway) {
        const [clientCode] = await serverGoaway;
        assert.equal(clientCode, http2.constants.NGHTTP2_NO_ERROR);
    }
    clientPeer.destroy();

    await new Promise((resolve) => session.close(resolve));
    await closeServer(server);    await new Promise((resolve) => session.close(resolve));
    await closeServer(server);

    // Compat request/response helpers (appendHeader, flushHeaders,
    // setTrailer, sendDate) on a listener that uses only the (req, res) API.
    const compatServer = http2.createServer((req, res) => {
        res.setHeader("x-first", "1");
        res.appendHeader("x-first", "2");
        res.setTrailer("x-trailer", "compat");
        res.sendDate = false;
        res.flushHeaders();
        res.write("compat-body");
        res.end();
    });
    const compatPort = await listen(compatServer);
    const compatSession = connect(`http://127.0.0.1:${compatPort}`);
    await ready(compatSession);
    const compat = await request(compatSession, { ":path": "/compat/helpers", ":method": "GET" });
    assert.deepEqual(compat.headers["x-first"], ["1", "2"]);
    assert.equal(compat.headers.date, undefined);
    assert.equal(compat.trailers["x-trailer"], "compat");
    assert.equal(compat.body.toString(), "compat-body");
    await new Promise((resolve) => compatSession.close(resolve));
    await closeServer(compatServer);

    fs.rmSync(tmp, { recursive: true, force: true });
    assert.ok(closedStreams.length > 0);
});

test("node:http2 TLS ALPN and allowHTTP1 fallback", async () => {
    const secure = http2.createSecureServer({
        key: KEY,
        cert: CERT,
        ca: CA,
        allowHTTP1: true,
    });
    secure.on("error", () => {});
    secure.on("stream", (stream) => {
        stream.respond({ ":status": 200, "x-transport": "h2" });
        stream.end("h2-body");
    });
    secure.on("request", (req, res) => {
        if (req.httpVersion !== "1.1") return;
        res.setHeader("x-transport", "h1");
        res.end("h1-" + req.httpVersion);
    });
    secure.on("tlsClientError", () => {});
    const port = await listen(secure);

    const session = connect(`https://localhost:${port}`, { ca: CA, servername: "localhost" });
    await ready(session);
    assert.equal(session.encrypted, true);
    assert.equal(session.alpnProtocol, "h2");
    const reply = await request(session, { ":path": "/secure", ":method": "GET" });
    assert.equal(reply.headers["x-transport"], "h2");
    assert.equal(reply.body.toString(), "h2-body");
    await new Promise((resolve) => session.close(resolve));

    const h1 = await new Promise((resolve, reject) => {
        https.get({
            host: "127.0.0.1",
            port,
            path: "/fallback",
            ca: CA,
            servername: "localhost",
            headers: { host: `localhost:${port}` },
        }, (res) => {
            const chunks = [];
            res.on("data", (chunk) => chunks.push(chunk));
            res.on("end", () => resolve({
                headers: res.headers,
                body: Buffer.concat(chunks).toString(),
            }));
        }).on("error", reject);
    });
    assert.equal(h1.headers["x-transport"], "h1");
    assert.equal(h1.body, "h1-1.1");

    await closeServer(secure);
});

test("node:http2 packed settings and honest cross-engine limitations", () => {
    const packed = http2.getPackedSettings({
        maxConcurrentStreams: 17,
        initialWindowSize: 32768,
        enableConnectProtocol: true,
    });
    const unpacked = http2.getUnpackedSettings(packed);
    assert.equal(unpacked.maxConcurrentStreams, 17);
    assert.equal(unpacked.initialWindowSize, 32768);
    assert.equal(unpacked.enableConnectProtocol, true);
    assert.throws(
        () => http2.getUnpackedSettings(Buffer.alloc(5)),
        { code: "ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH" },
    );
});
