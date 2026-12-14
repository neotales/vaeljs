import test from "vael:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { Buffer } from "node:buffer";
import fs from "node:fs";
import http2 from "node:http2";
import https from "node:https";
import os from "node:os";
import path from "node:path";
import process from "node:process";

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

function destroySession(session) {
    if (session.destroyed) return Promise.resolve();
    const closed = once(session, "close").catch(() => {});
    session.destroy();
    return closed;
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

test("node:http2 ref/unref, protocol-disabled rejection and trailer hardening", async () => {
    const server = http2.createServer();
    server.unref();
    server.ref();
    server.on("stream", (stream, headers) => {
        const target = headers[":path"];
        if (target === "/proto-trailer") {
            stream.respond({ ":status": 200 }, { waitForTrailers: true });
            stream.on("wantTrailers", () => stream.sendTrailers({ "__proto__": "polluted" }));
            stream.end("trailer-body");
            return;
        }
        stream.respond({ ":status": 200 });
        stream.end("ok");
    });
    const port = await listen(server);
    // Inherited option properties must not redirect an explicit authority or
    // inject settings into an otherwise empty options bag.
    const polluted = Object.create({
        host: "203.0.113.1",
        port: 9,
        settings: { maxConcurrentStreams: 1 },
    });
    const session = connect(`http://127.0.0.1:${port}`, polluted);
    await ready(session);
    // Both the session and server accept ref()/unref() on V8 and Lite.
    session.unref();
    session.ref();
    server.unref();
    server.ref();

    const trailerReply = await request(session, { ":path": "/proto-trailer", ":method": "GET" });
    assert.equal(trailerReply.body.toString(), "trailer-body");
    assert.equal(Object.prototype.polluted, undefined, "trailers must not pollute Object.prototype");

    // A peer that never advertises SETTINGS_ENABLE_CONNECT_PROTOCOL must reject
    // :protocol promptly instead of deferring forever.
    const rejected = await new Promise((resolve) => {
        const stream = session.request({
            ":method": "CONNECT",
            ":path": "/ext",
            ":protocol": "websocket",
        });
        let timer = null;
        const finish = (value) => {
            if (timer !== null) clearTimeout(timer);
            timer = null;
            resolve(value);
        };
        stream.on("error", (error) => finish(error));
        stream.on("close", () => finish(new Error("closed without error")));
        stream.end();
        timer = setTimeout(() => finish(new Error("protocol request hung")), 3000);
    });
    assert.ok(rejected instanceof Error, "protocol-disabled request rejects");
    assert.equal(rejected.message === "protocol request hung", false, "protocol rejection is prompt");

    await new Promise((resolve) => session.close(resolve));
    await closeServer(server);
});

test("node:http2 respondWithFile/respondWithFD statCheck, onError and autoClose", async () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "vaeljs-h2-file-"));
    const file = path.join(tmp, "payload.txt");
    fs.writeFileSync(file, "file-options-body");
    const emptyFile = path.join(tmp, "empty.txt");
    fs.writeFileSync(emptyFile, "");
    const errors = [];
    let closedFd = null;
    let statThrowFd = null;
    let respondThrowFd = null;
    const server = http2.createServer();
    server.on("stream", (stream, headers) => {
        const target = headers[":path"];
        if (target === "/statfalse") {
            stream.respondWithFile(file, {}, {
                statCheck: () => false,
                onError: (error) => errors.push(error.code),
            });
            return;
        }
        if (target === "/onerror") {
            stream.respondWithFile(path.join(tmp, "missing.txt"), {}, {
                onError: (error) => {
                    errors.push(error.code);
                    stream.respond({ ":status": 500, "x-handled": error.code });
                    stream.end("handled");
                },
            });
            return;
        }
        if (target === "/directory") {
            stream.respondWithFile(tmp, {}, {
                onError: (error) => {
                    errors.push(error.code);
                    stream.respond({ ":status": 500, "x-dir": error.code });
                    stream.end("directory");
                },
            });
            return;
        }
        if (target === "/fdauto") {
            const fd = fs.openSync(file, "r");
            closedFd = fd;
            stream.respondWithFD(fd, { "x-auto": "1" }, { autoClose: true });
            return;
        }
        if (target === "/fd-statthrow") {
            const fd = fs.openSync(file, "r");
            statThrowFd = fd;
            stream.respondWithFD(fd, {}, {
                autoClose: true,
                statCheck: () => {
                    const error = new Error("statcheck boom");
                    error.code = "E_STATTHROW";
                    throw error;
                },
                onError: (error) => {
                    errors.push(error.code);
                    stream.respond({ ":status": 500, "x-fd-statthrow": error.code });
                    stream.end("handled");
                },
            });
            return;
        }
        if (target === "/fd-respondthrow") {
            const fd = fs.openSync(emptyFile, "r");
            respondThrowFd = fd;
            // Zero-length bodyless path: respond() rejects the bogus
            // :status before any header is sent, and the catch path must
            // still close the autoClose descriptor.
            stream.respondWithFD(fd, { ":status": 999 }, {
                autoClose: true,
                onError: (error) => {
                    errors.push(error.code);
                    stream.respond({ ":status": 500, "x-fd-respondthrow": error.code });
                    stream.end("handled");
                },
            });
            return;
        }
        if (target === "/file-statthrow") {
            stream.respondWithFile(file, {}, {
                statCheck: () => {
                    const error = new Error("statcheck boom");
                    error.code = "E_STATTHROW";
                    throw error;
                },
                onError: (error) => {
                    errors.push(error.code);
                    stream.respond({ ":status": 500, "x-file-statthrow": error.code });
                    stream.end("handled");
                },
            });
            return;
        }
        if (target === "/fddir") {
            const fd = fs.openSync(tmp, "r");
            stream.respondWithFD(fd, {}, {
                autoClose: true,
                onError: (error) => {
                    errors.push(error.code);
                    stream.respond({ ":status": 500, "x-fddir": error.code });
                    stream.end("fd-directory");
                },
            });
            return;
        }
        stream.respond({ ":status": 404 });
        stream.end();
    });
    const port = await listen(server);
    let session = null;
    let serverClosed = false;
    try {
        session = connect(`http://127.0.0.1:${port}`);
        await ready(session);

        const ok = await request(session, { ":path": "/fdauto", ":method": "GET" });
        assert.equal(ok.body.toString(), "file-options-body");
        // autoClose: true closes the caller-supplied descriptor.
        await new Promise((resolve) => setTimeout(resolve, 100));
        assert.throws(
            () => fs.fstatSync(closedFd),
            (error) => error.code === "EBADF",
        );
        const missing = await request(session, { ":path": "/onerror", ":method": "GET" });
        assert.equal(missing.headers["x-handled"], "ENOENT");
        assert.equal(missing.body.toString(), "handled");
        const directory = await request(session, { ":path": "/directory", ":method": "GET" });
        assert.equal(directory.headers["x-dir"], "ERR_HTTP2_INVALID_STREAM");
        assert.equal(directory.body.toString(), "directory");
        if (process.platform !== "win32") {
            // Windows cannot open a directory FD for reading, so only POSIX can
            // reach respondWithFD's fstat()/isFile() rejection.
            const fdDirectory = await request(session, { ":path": "/fddir", ":method": "GET" });
            assert.equal(fdDirectory.headers["x-fddir"], "ERR_HTTP2_INVALID_STREAM");
            assert.equal(fdDirectory.body.toString(), "fd-directory");
        }
        // Regression: a throwing statCheck must reach onError (not a
        // ReferenceError from the catch block) and close the descriptor.
        const fdStatThrow = await request(session, { ":path": "/fd-statthrow", ":method": "GET" });
        assert.equal(fdStatThrow.headers["x-fd-statthrow"], "E_STATTHROW");
        assert.equal(fdStatThrow.body.toString(), "handled");
        assert.throws(
            () => fs.fstatSync(statThrowFd),
            (error) => error.code === "EBADF",
            "respondWithFD closes fd when statCheck throws",
        );
        const fileStatThrow = await request(session, { ":path": "/file-statthrow", ":method": "GET" });
        assert.equal(fileStatThrow.headers["x-file-statthrow"], "E_STATTHROW");
        assert.equal(fileStatThrow.body.toString(), "handled");
        // Regression: respond() throwing on the bodyless path must also close.
        const fdRespondThrow = await request(session, { ":path": "/fd-respondthrow", ":method": "GET" });
        assert.equal(fdRespondThrow.headers["x-fd-respondthrow"], "ERR_HTTP2_STATUS_INVALID");
        assert.equal(fdRespondThrow.body.toString(), "handled");
        assert.throws(
            () => fs.fstatSync(respondThrowFd),
            (error) => error.code === "EBADF",
            "respondWithFD closes fd when respond throws",
        );

        // statCheck() === false aborts the response without sending headers.
        const aborted = await new Promise((resolve) => {
            const stream = session.request({ ":path": "/statfalse", ":method": "GET" });
            let timer = null;
            const finish = (value) => {
                if (timer !== null) clearTimeout(timer);
                timer = null;
                resolve(value);
            };
            stream.on("error", (error) => finish(error));
            stream.on("close", () => finish(new Error("statCheck false aborted")));
            stream.on("end", () => finish(new Error("statCheck false still responded")));
            stream.resume();
            stream.end();
            timer = setTimeout(() => finish(new Error("statCheck false hung")), 3000);
        });
        assert.ok(aborted instanceof Error);
        assert.notEqual(aborted.message, "statCheck false still responded");
        assert.notEqual(aborted.message, "statCheck false hung");

        await new Promise((resolve) => session.close(resolve));
        session = null;
        await closeServer(server);
        serverClosed = true;
        assert.ok(errors.includes("ENOENT"));
        assert.ok(errors.includes("ERR_HTTP2_INVALID_STREAM"));
    } finally {
        // Never leave an event-loop handle behind when an assertion above fails.
        if (session) await destroySession(session).catch(() => {});
        if (!serverClosed) await closeServer(server).catch(() => {});
        try {
            fs.rmSync(tmp, { recursive: true, force: true });
        } catch {
            // Windows can transiently hold the directory; leaking a temp path
            // must not mask the assertion failure that reached this cleanup.
        }
    }
});

test("node:http2 >16 MiB writes wait for budget instead of failing", async () => {
    const server = http2.createServer();
    server.on("stream", (stream) => {
        let received = 0;
        stream.on("data", (chunk) => { received += chunk.length; });
        stream.on("end", () => {
            stream.respond({ ":status": 200 });
            stream.end(String(received));
        });
    });
    const port = await listen(server);
    const session = connect(`http://127.0.0.1:${port}`);
    await ready(session);

    const stream = session.request({ ":path": "/big", ":method": "POST" });
    const chunks = [];
    stream.on("data", (chunk) => chunks.push(chunk));
    const done = new Promise((resolve, reject) => {
        stream.on("error", reject);
        stream.on("end", resolve);
    });
    const chunk = Buffer.alloc(6 * 1024 * 1024, 0x62);
    for (let i = 0; i < 3; i++) {
        if (!stream.write(chunk)) await once(stream, "drain");
    }
    stream.end();
    await done;
    const reported = Number(Buffer.concat(chunks).toString());
    assert.equal(reported, chunk.length * 3);

    await new Promise((resolve) => session.close(resolve));
    await closeServer(server);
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

test("node:http2 transport teardown settles on explicit close", async () => {
    // Await the session and listener closes explicitly (no sleep) so the
    // harness's final unsettled-work check observes a clean loop.
    const server = http2.createServer();
    server.on("error", () => {});
    server.on("stream", (stream) => {
        stream.respond({ ":status": 200 });
        stream.end("ok");
    });
    const port = await listen(server);
    const session = connect(`http://127.0.0.1:${port}`);
    await ready(session);
    const reply = await request(session, { ":path": "/", ":method": "GET" });
    assert.equal(reply.body.toString(), "ok");
    await new Promise((resolve) => session.close(resolve));
    await closeServer(server);
});

test("node:http2 rapid close/destroy teardown always settles", async () => {
    // Regression for the Lite close race: `http2SessionClose` used to
    // resolve before driver teardown finished, so the JS `_emitClose`
    // destroy acknowledgement could be queued after the final command
    // drain (unsettled work) or throw synchronously out of the host call
    // (unhandled rejection + a close callback that never fired). A stream
    // held open across teardown also exercises parked stream-next waiters
    // being settled by driver exit rather than parked forever.
    const server = http2.createServer();
    server.on("stream", (stream, headers) => {
        if (headers[":path"] === "/hold") return; // never responds
        stream.respond({ ":status": 200 });
        stream.end("ok");
    });
    const port = await listen(server);
    const closeGuarded = (session, label) => new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`${label} hung`)), 2000);
        session.close(() => {
            clearTimeout(timer);
            resolve();
        });
    });
    try {
        for (let i = 0; i < 25; i++) {
            const session = connect(`http://127.0.0.1:${port}`);
            await ready(session);
            const reply = await request(session, { ":path": "/", ":method": "GET" });
            assert.equal(reply.body.toString(), "ok");
            await closeGuarded(session, `session.close iter ${i}`);
            assert.equal(session.destroyed, true);
        }
        for (let i = 0; i < 15; i++) {
            const session = connect(`http://127.0.0.1:${port}`);
            await ready(session);
            // A stream pending across teardown: its native next waiter is
            // parked when the driver exits and must settle, not leak. For
            // the graceful-close half the held stream is destroyed first
            // (a graceful close legitimately waits for open streams);
            // the destroy half tears the session down around it.
            const held = session.request({ ":path": "/hold", ":method": "GET" });
            held.on("error", () => {});
            held.end();
            if (i % 2 === 0) {
                held.destroy();
                await closeGuarded(session, `held session.close iter ${i}`);
            } else {
                const closed = once(session, "close").catch(() => {});
                session.destroy();
                await closed;
            }
            assert.equal(session.destroyed, true);
        }
    } finally {
        await closeServer(server).catch(() => {});
    }
});
