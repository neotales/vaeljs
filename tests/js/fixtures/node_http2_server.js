// Embedded by the V8 integration suite; TLS material is generated per test.
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { once } from "node:events";
import http2 from "node:http2";
import https from "node:https";
import net from "node:net";
import tls from "node:tls";

async function withDeadline(run) {
    let timer;
    let phase = "startup";
    try {
        await Promise.race([
            run(value => { phase = value; }),
            new Promise((_, reject) => {
                timer = setTimeout(() => reject(new Error(`HTTP/2 server test timed out: ${phase}`)), 10000);
            }),
        ]);
    } finally {
        clearTimeout(timer);
    }
}

async function bind(server) {
    const listening = once(server, "listening");
    assert.equal(server.listen({ port: 0, host: "127.0.0.1" }), server);
    await listening;
    assert.equal(server.listening, true);
    assert.equal(server.address().address, "127.0.0.1");
    return server.address().port;
}

async function stop(server) {
    await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    assert.equal(server.listening, false);
    assert.equal(server.address(), null);
}

function exchange(session, headers, chunks = [], options) {
    return new Promise((resolve, reject) => {
        const stream = session.request(headers, options);
        const result = { body: "" };
        stream.on("error", reject);
        stream.on("response", value => { result.headers = value; });
        stream.on("trailers", value => { result.trailers = value; });
        stream.on("data", chunk => { result.body += chunk.toString(); });
        stream.on("end", () => resolve(result));
        for (const chunk of chunks) stream.write(chunk);
        stream.end();
    });
}

async function plaintext(phase) {
    const server = http2.createServer({ settings: { maxConcurrentStreams: 999 } });
    const observed = [];
    const sessions = [];
    server.on("session", session => {
        sessions.push(session);
        assert.ok(session instanceof http2.ServerHttp2Session);
        assert.equal(session.alpnProtocol, "h2c");
        assert.equal(session.socket.remoteAddress, "127.0.0.1");
        assert.equal(session.localSettings.maxConcurrentStreams, 256);
        session.on("stream", stream => { observed.push(stream.id); });
    });
    let captured;
    server.on("stream", (stream, headers, flags) => {
        assert.ok(stream instanceof http2.ServerHttp2Stream);
        assert.ok(stream.session instanceof http2.ServerHttp2Session);
        assert.equal(observed.at(-1), stream.id);
        const path = headers[":path"];
        if (path === "/cancel") {
            stream.close(http2.constants.NGHTTP2_CANCEL);
            assert.equal(stream.rstCode, http2.constants.NGHTTP2_CANCEL);
            return;
        }
        if (path === "/peer-reset") {
            captured = stream;
            stream.on("end", () => { stream.session.emit("requestRead"); });
            stream.resume();
            return;
        }
        if (path === "/disconnect") {
            captured = stream;
            stream.session.emit("requestAttached");
            return;
        }
        if (path === "/headers-only") {
            assert.ok(flags & http2.constants.NGHTTP2_FLAG_END_STREAM);
            stream.respond({ ":status": 204 }, { endStream: true });
            return;
        }
        if (path === "/drain") {
            stream.session.emit("requestAttached", stream);
            return;
        }
        if (path === "/post") {
            assert.throws(() => stream.respond({ connection: "close" }), { code: "ERR_HTTP2_INVALID_CONNECTION_HEADERS" });
            assert.throws(() => stream.respond({ "transfer-encoding": "chunked" }), { code: "ERR_HTTP2_INVALID_CONNECTION_HEADERS" });
            assert.throws(() => stream.respond({ "x-header": "a\r\nb" }), { code: "ERR_INVALID_CHAR" });
            assert.throws(() => stream.respond({ ":status": 101 }), { code: "ERR_HTTP2_STATUS_INVALID" });
            assert.throws(() => stream.respondWithFile("ignored"), { code: "ERR_NOT_IMPLEMENTED" });
            assert.throws(() => stream.sendTrailers({}), { code: "ERR_HTTP2_TRAILERS_NOT_READY" });
            stream.respond({ ":status": 202, "x-method": headers[":method"] }, { waitForTrailers: true });
            assert.equal(stream.headersSent, true);
            assert.throws(() => stream.respond(), { code: "ERR_HTTP2_HEADERS_SENT" });
            stream.on("wantTrailers", () => stream.sendTrailers({ "x-trailer": "done" }));
            stream.on("data", chunk => {
                if (!stream.write(chunk)) stream.pause();
            });
            stream.on("drain", () => stream.resume());
            stream.on("end", () => stream.end());
            return;
        }
        stream.respond({ "x-path": path });
        stream.end(path);
    });

    phase("h2c bind");
    const port = await bind(server);
    server.unref().ref();
    const session = http2.connect(`http://127.0.0.1:${port}`, { settings: { maxConcurrentStreams: 17 } });
    await once(session, "connect");
    const requests = Array.from({ length: 16 }, (_, index) =>
        exchange(session, { ":path": `/parallel/${index}` }));
    const payload = "x".repeat(144 * 1024);
    const post = exchange(session, { ":method": "POST", ":path": "/post" },
        Array.from({ length: 9 }, () => Buffer.alloc(16 * 1024, 120)));
    phase("multiplexed exchanges");
    const results = await Promise.all(requests);
    for (const [index, result] of results.entries()) {
        assert.equal(result.headers[":status"], 200);
        assert.equal(result.headers["x-path"], `/parallel/${index}`);
        assert.equal(result.body, `/parallel/${index}`);
    }
    const reply = await post;
    assert.equal(reply.headers[":status"], 202);
    assert.equal(reply.headers["x-method"], "POST");
    assert.equal(reply.body, payload);
    assert.equal(reply.trailers["x-trailer"], "done");
    assert.equal(sessions.length, 1);
    assert.equal(observed.length, 17);
    assert.equal(new Set(observed).size, 17);
    const empty = await exchange(session, { ":path": "/headers-only" }, [], { endStream: true });
    assert.equal(empty.headers[":status"], 204);
    assert.equal(empty.body, "");
    const peer = sessions[0];
    assert.equal(peer.remoteSettings.maxConcurrentStreams, 17);
    phase("server PING and SETTINGS");
    await new Promise((resolve, reject) => peer.ping((error, duration) => {
        if (error) reject(error);
        else resolve(assert.ok(duration >= 0));
    }));
    await new Promise((resolve, reject) => peer.settings({ initialWindowSize: 32768 }, (error, settings) => {
        if (error) reject(error);
        else resolve(assert.equal(settings.initialWindowSize, 32768));
    }));
    assert.equal(peer.localSettings.initialWindowSize, 32768);

    phase("server-initiated reset");
    const cancel = session.request({ ":path": "/cancel" });
    const canceled = once(cancel, "close");
    cancel.end();
    await canceled;
    assert.equal(cancel.rstCode, http2.constants.NGHTTP2_CANCEL);

    phase("client-initiated reset");
    const read = once(peer, "requestRead");
    const resetByClient = session.request({ ":path": "/peer-reset" });
    resetByClient.end();
    await read;
    const reset = once(captured, "close");
    resetByClient.close(http2.constants.NGHTTP2_CANCEL);
    await reset;
    assert.equal(captured.rstCode, http2.constants.NGHTTP2_CANCEL);

    phase("graceful GOAWAY");
    const draining = once(peer, "requestAttached");
    const lastExchange = exchange(session, { ":path": "/drain" });
    const [active] = await draining;
    const clientClosed = once(session, "close");
    const closed = once(peer, "close");
    peer.close();
    active.resume();
    active.end("drained");
    assert.equal((await lastExchange).body, "drained");
    await closed;
    await clientClosed;
    await checkGoaway(server, port);

    phase("abrupt disconnect");
    const abort = http2.connect(`http://127.0.0.1:${port}`);
    const nextSession = once(server, "session");
    await once(abort, "connect");
    const [abortedPeer] = await nextSession;
    const attached = once(abortedPeer, "requestAttached");
    const abandoned = abort.request({ ":method": "POST", ":path": "/disconnect" });
    abandoned.on("error", () => {});
    await attached;
    const peerClosed = once(abortedPeer, "close");
    abort.destroy();
    await peerClosed;
    assert.equal(captured.destroyed, true);
    await stop(server);
    await bind(server);
    await stop(server);
}

async function checkGoaway(server, port) {
    const accepted = once(server, "session");
    const socket = net.connect(port, "127.0.0.1");
    const goaway = new Promise((resolve, reject) => {
        let pending = Buffer.alloc(0);
        socket.on("error", reject);
        socket.on("data", chunk => {
            pending = Buffer.concat([pending, chunk]);
            while (pending.length >= 9) {
                const length = pending[0] * 65536 + pending[1] * 256 + pending[2];
                if (pending.length < length + 9) return;
                if (pending[3] === 7) resolve(pending.readUInt32BE(13));
                pending = pending.subarray(length + 9);
            }
        });
    });
    await once(socket, "connect");
    socket.write(Buffer.concat([
        Buffer.from("PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"),
        Buffer.from([0, 0, 0, 4, 0, 0, 0, 0, 0]), // Empty client SETTINGS.
    ]));
    const [peer] = await accepted;
    peer.goaway();
    assert.equal(await goaway, http2.constants.NGHTTP2_NO_ERROR);
    socket.destroy();
}

async function secure(key, cert, phase) {
    for (const allowHTTP1 of [false, true]) {
        const server = http2.createSecureServer({ key, cert, allowHTTP1 }, (req, res) => {
            const isHttp2 = req.httpVersion === "2.0";
            if (isHttp2) {
                assert.ok(req instanceof http2.Http2ServerRequest);
                assert.ok(res instanceof http2.Http2ServerResponse);
                assert.equal(req.scheme, "https");
                assert.ok(req.authority.startsWith("127.0.0.1:"));
                assert.equal(req.method, "POST");
                assert.ok(req.rawHeaders.includes("x-input"));
                assert.equal(req.socket.alpnProtocol, "h2");
            } else {
                phase("HTTP/1.1 request headers");
                assert.equal(req.httpVersion, "1.1");
            }
            res.setHeader("x-remove", "gone");
            assert.equal(res.getHeader("x-remove"), "gone");
            res.removeHeader("x-remove");
            res.setHeader("x-version", req.httpVersion);
            let body = "";
            req.on("data", chunk => { body += chunk.toString(); });
            req.on("end", () => {
                if (!isHttp2) phase("HTTP/1.1 request body complete");
                res.writeHead(201, { "x-url": req.url });
                if (isHttp2) {
                    assert.equal(res.headersSent, true);
                    res.addTrailers({ "x-compat-trailer": "yes" });
                }
                res.write("echo:");
                res.end(body);
                assert.equal(res.writableEnded, true);
            });
        });
        server.on("clientError", error => phase(`HTTP/1.1 socket error (${error.message})`));
        server.on("tlsClientError", error => phase(`server TLS error (${error.message})`));
        phase(`TLS bind (allowHTTP1=${allowHTTP1})`);
        const port = await bind(server);
        const connected = once(server, "session");
        const session = http2.connect(`https://127.0.0.1:${port}`, { ca: cert });
        await once(session, "connect");
        const [peer] = await connected;
        assert.equal(peer.alpnProtocol, "h2");
        assert.equal(session.alpnProtocol, "h2");
        assert.equal(peer.socket.encrypted, true);
        phase(`TLS HTTP/2 exchange (allowHTTP1=${allowHTTP1})`);
        const h2 = await exchange(session, { ":method": "POST", ":path": "/h2", "x-input": "yes" }, ["secure"]);
        assert.equal(h2.headers[":status"], 201);
        assert.equal(h2.headers["x-version"], "2.0");
        assert.equal(h2.headers["x-url"], "/h2");
        assert.equal(h2.headers["x-remove"], undefined);
        assert.equal(h2.trailers["x-compat-trailer"], "yes");
        assert.equal(h2.body, "echo:secure");

        if (allowHTTP1) {
            for (const ALPNProtocols of [["http/1.1"], undefined]) {
                phase(`HTTP/1.1 fallback (ALPN=${ALPNProtocols})`);
                server.once("secureConnection", socket => {
                    phase(`HTTP/1.1 socket accepted (ALPN=${socket.alpnProtocol})`);
                });
                const h1 = await new Promise((resolve, reject) => {
                    const request = https.request({
                        host: "127.0.0.1", port, path: "/fallback", method: "POST",
                        ca: cert, ALPNProtocols, agent: false,
                    }, (res) => {
                        phase("HTTP/1.1 response headers received");
                        let body = "";
                        res.on("data", chunk => { body += chunk.toString(); });
                        res.on("end", () => resolve({ res, body }));
                        res.on("error", reject);
                    });
                    request.on("error", reject);
                    request.end("fallback");
                });
                assert.equal(h1.res.statusCode, 201);
                assert.equal(h1.res.headers["x-version"], "1.1");
                assert.equal(h1.res.headers["x-url"], "/fallback");
                assert.equal(h1.body, "echo:fallback");
            }
        } else {
            phase("TLS without ALPN and fallback disabled");
            const unknown = tls.connect({ host: "127.0.0.1", port, ca: cert });
            const rejected = once(unknown, "end");
            unknown.resume();
            await once(unknown, "secureConnect");
            assert.equal(unknown.alpnProtocol, false);
            await rejected;
            unknown.destroy();
        }
        session.on("error", () => {});
        await stop(server); // Also closes the active h2 session.
        assert.equal(peer.destroyed, true);
    }
}

async function listenerLifecycle() {
    const servers = Array.from({ length: 64 }, () => http2.createServer());
    const ports = await Promise.all(servers.map(bind));
    const extra = http2.createServer();
    const refused = new Promise(resolve => extra.once("error", resolve));
    extra.listen(0, "127.0.0.1");
    assert.equal((await refused).code, "EMFILE");
    const raw = net.connect(ports[0], "127.0.0.1");
    raw.resume();
    await once(raw, "connect"); // Send no client preface.
    const gone = once(raw, "close");
    await stop(servers[0]);
    await gone;
    await bind(extra); // The listener permit is released before close().
    await Promise.all([...servers.slice(1), extra].map(stop));

    const idleServer = http2.createServer();
    const idled = new Promise(resolve => idleServer.setTimeout(20, (peer) => {
        peer.destroy();
        resolve();
    }));
    const port = await bind(idleServer);
    const idle = http2.connect(`http://127.0.0.1:${port}`);
    idle.on("error", () => {});
    await idled;
    idle.destroy();
    await stop(idleServer);

    const unrefed = http2.createServer();
    await bind(unrefed);
    unrefed.unref(); // A bound listener alone must not keep the isolate alive.
}
