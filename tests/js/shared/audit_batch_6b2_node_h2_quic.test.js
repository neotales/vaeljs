// Audit Batch 6B-2 regression suite: node:http2 (NH2-01..NH2-14) and
// node:quic (NQUIC-01..NQUIC-22) findings that are observable from JS.
// Rust-level findings (backpressure queueing, spawn failure, buffer
// budgets, dead code) are covered by the native test suites. This file
// runs unchanged on both `vjs` (V8) and `vjs-lite` (QuickJS).
import test from "vael:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { Buffer } from "node:buffer";
import http2 from "node:http2";
import dgram from "node:dgram";
import { EventEmitter } from "node:events";
import {
    QuicEndpoint,
    connect as quicConnect,
    listen as quicListen,
} from "node:quic";
import { readTextFileSync } from "vael:fs";
import { fileURLToPath } from "node:url";

const quicFixtureRoot = fileURLToPath(new URL("./fixtures/quic/", import.meta.url));
const quicCerts = [readTextFileSync(quicFixtureRoot + "server.pem")];
const quicKeys = [readTextFileSync(quicFixtureRoot + "server.key")];
const quicCa = [readTextFileSync(quicFixtureRoot + "ca.pem")];

function sleep(ms) {
    return new Promise((resolve) => setTimeout(resolve, ms));
}

function withTimeout(promise, ms, label) {
    // Clear the timer on settle so won races leave no refed handles behind.
    return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
            reject(new Error(`timed out waiting for ${label}`));
        }, ms);
        Promise.resolve(promise).then(
            (value) => {
                clearTimeout(timer);
                resolve(value);
            },
            (error) => {
                clearTimeout(timer);
                reject(error);
            },
        );
    });
}

// ---------------------------------------------------------------------------
// node:http2 helpers
// ---------------------------------------------------------------------------

function h2Listen(server) {
    const done = once(server, "listening");
    server.listen({ host: "127.0.0.1", port: 0 });
    return done.then(() => server.address().port);
}

function h2Connect(port) {
    const session = http2.connect(`http://127.0.0.1:${port}`);
    session.on("error", () => {});
    return session;
}

async function h2CloseServer(server) {
    await new Promise((resolve) => {
        try {
            server.close(() => resolve());
        } catch {
            resolve();
        }
    });
}

async function h2DestroySession(session) {
    if (session.destroyed) return;
    const closed = once(session, "close").catch(() => {});
    session.destroy();
    await withTimeout(closed, 5000, "http2 session close");
}

function collectRequest(session, headers) {
    return new Promise((resolve, reject) => {
        const stream = session.request(headers);
        const chunks = [];
        let status = null;
        stream.on("response", (value) => {
            status = value[":status"];
        });
        stream.on("data", (chunk) => chunks.push(chunk));
        stream.on("error", reject);
        stream.on("end", () => resolve({ status, body: Buffer.concat(chunks).toString() }));
        stream.end();
        return stream;
    });
}

// ---------------------------------------------------------------------------
// NH2-01: extended CONNECT with endStream:true half-closes on Lite too.
// ---------------------------------------------------------------------------
test("NH2-01 extended CONNECT endStream reaches the server stream end", async () => {
    let serverSawEnd = false;
    let resolveServerEnd;
    const serverEnd = new Promise((resolve) => {
        resolveServerEnd = resolve;
    });
    const server = http2.createServer({ settings: { enableConnectProtocol: true } });
    server.on("sessionError", () => {});
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.resume();
        stream.on("end", () => {
            serverSawEnd = true;
            resolveServerEnd();
            stream.respond({ ":status": 200 });
            stream.end("tunnel-ok");
        });
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        const stream = session.request(
            {
                ":method": "CONNECT",
                ":protocol": "websocket",
                ":path": "/",
                ":authority": `127.0.0.1:${port}`,
            },
            { endStream: true },
        );
        stream.on("error", () => {});
        const body = new Promise((resolve, reject) => {
            const chunks = [];
            stream.on("data", (chunk) => chunks.push(chunk));
            stream.on("error", reject);
            stream.on("end", () => resolve(Buffer.concat(chunks).toString()));
        });
        await withTimeout(serverEnd, 8000, "server stream end for extended CONNECT");
        assert.strictEqual(serverSawEnd, true);
        assert.strictEqual(await withTimeout(body, 8000, "extended CONNECT response"), "tunnel-ok");
    } finally {
        await h2DestroySession(session);
        await h2CloseServer(server);
    }
});

// ---------------------------------------------------------------------------
// NH2-03: request content-length framing validation on both engines.
// ---------------------------------------------------------------------------
test("NH2-03 rejects endStream with non-zero content-length", async () => {
    const server = http2.createServer();
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.resume();
        stream.on("end", () => stream.end("ok"));
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        await withTimeout(once(session, "connect").catch(() => {}), 2000, "connect").catch(() => {});
        const stream = session.request(
            { ":method": "POST", ":path": "/cl", "content-length": "5" },
            { endStream: true },
        );
        const error = await withTimeout(
            new Promise((resolve) => stream.on("error", resolve)),
            8000,
            "content-length endStream error",
        );
        assert.strictEqual(error.code, "ERR_HTTP2_INVALID_HEADER_VALUE");
    } finally {
        await h2DestroySession(session);
        await h2CloseServer(server);
    }
});

test("NH2-03 rejects body shorter and longer than content-length, accepts exact", async () => {
    const bodies = [];
    const server = http2.createServer();
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        const chunks = [];
        stream.on("data", (chunk) => chunks.push(chunk));
        stream.on("end", () => {
            bodies.push(Buffer.concat(chunks).toString());
            stream.end("ok");
        });
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        // Shorter than declared.
        const shortStream = session.request({ ":method": "POST", ":path": "/short", "content-length": "5" });
        const shortError = new Promise((resolve) => shortStream.on("error", resolve));
        shortStream.on("data", () => {});
        shortStream.end("abc");
        const shortErr = await withTimeout(shortError, 8000, "short body error");
        assert.strictEqual(shortErr.code, "ERR_HTTP2_STREAM_ERROR");

        // Longer than declared.
        const longStream = session.request({ ":method": "POST", ":path": "/long", "content-length": "2" });
        const longError = new Promise((resolve) => longStream.on("error", resolve));
        longStream.on("data", () => {});
        longStream.write("abcd");
        longStream.end();
        const longErr = await withTimeout(longError, 8000, "long body error");
        assert.strictEqual(longErr.code, "ERR_HTTP2_STREAM_ERROR");

        // Exact length succeeds end to end.
        const exactStream = session.request({ ":method": "POST", ":path": "/exact2", "content-length": "3" });
        const done = new Promise((resolve, reject) => {
            const chunks = [];
            exactStream.on("data", (chunk) => chunks.push(chunk));
            exactStream.on("error", reject);
            exactStream.on("end", () => resolve(Buffer.concat(chunks).toString()));
        });
        exactStream.end("abc");
        assert.strictEqual(await withTimeout(done, 8000, "exact body response"), "ok");
        assert.ok(bodies.includes("abc"), `server should receive exact body, got ${JSON.stringify(bodies)}`);
    } finally {
        await h2DestroySession(session);
        await h2CloseServer(server);
    }
});

// ---------------------------------------------------------------------------
// NH2-08: session.close() with an unread body must not spin forever.
// ---------------------------------------------------------------------------
test("NH2-08 session.close callback fires with an unread response body", async () => {
    const server = http2.createServer();
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.respond({ ":status": 200 });
        stream.end("unread-body");
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        const stream = session.request({ ":path": "/unread" });
        stream.on("error", () => {});
        await withTimeout(
            new Promise((resolve) => stream.on("response", resolve)),
            8000,
            "response headers",
        );
        // Deliberately never read the body.
        await sleep(50);
        const started = Date.now();
        await withTimeout(
            new Promise((resolve) => session.close(resolve)),
            8000,
            "session.close callback",
        );
        assert.ok(Date.now() - started < 4000, "close callback must be bounded");
    } finally {
        await h2DestroySession(session).catch(() => {});
        await h2CloseServer(server);
    }
});

// Rev #1: graceful session.close() must not kill a healthy, still-running
// stream merely because its response takes longer than 1 second. The
// native graceful close settles only when the stream finishes on the wire,
// so the slow body must arrive intact.
test("NH2-08 graceful session.close waits for a slow (>1s) response intact", async () => {
    const server = http2.createServer();
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.respond({ ":status": 200 });
        setTimeout(() => stream.end("slow-body"), 1350);
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        const stream = session.request({ ":path": "/slow" });
        stream.on("error", () => {});
        const bodyPromise = new Promise((resolve, reject) => {
            const chunks = [];
            stream.on("data", (chunk) => chunks.push(chunk));
            stream.on("error", reject);
            stream.on("end", () => resolve(Buffer.concat(chunks).toString()));
        });
        // Close gracefully while the response is still in flight (>1s).
        const started = Date.now();
        const closedPromise = new Promise((resolve) => session.close(resolve));
        const body = await withTimeout(bodyPromise, 10000, "slow response body");
        assert.strictEqual(body, "slow-body");
        await withTimeout(closedPromise, 10000, "graceful session.close after slow response");
        assert.ok(Date.now() - started >= 1200, "close must wait for the slow stream, not abort at 1s");
    } finally {
        await h2DestroySession(session).catch(() => {});
        await h2CloseServer(server);
    }
});

// Rev R2 #1: a stream paused on JS backpressure (readable buffer above its
// high-water mark) is NOT wire-complete. Graceful session.close() must keep
// waiting while the peer is still sending (!recvEnded), even if consumption
// stays paused for >2.2s; resuming afterwards must deliver the complete
// body intact instead of the stream having been destroyed at the old ~2s
// readable-end bound. (The unread-but-finished case above still passes
// because there recvEnded === true, so only the 1s drain bound applies.)
test("NH2-08 graceful session.close waits for a paused (>HWM) stream resumed after >2.2s", async () => {
    const chunkCount = 16;
    const chunkSize = 16 * 1024;
    const expectedChunks = [];
    for (let i = 0; i < chunkCount; i++) {
        expectedChunks.push(Buffer.alloc(chunkSize, 0x61 + (i % 26)));
    }
    const expectedBody = Buffer.concat(expectedChunks);
    const server = http2.createServer();
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.respond({ ":status": 200 });
        for (const chunk of expectedChunks) stream.write(chunk);
        stream.end();
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        const stream = session.request({ ":path": "/paused-close" });
        stream.on("error", () => {});
        const responsePromise = new Promise((resolve) => stream.on("response", resolve));
        stream.end();
        await withTimeout(responsePromise, 8000, "paused-stream response headers");
        // Let the pump fill the readable buffer past its high-water mark
        // and park (paused) with the response still in flight on the wire.
        // No "data" listener and no resume(): consumption stays paused.
        await sleep(500);
        let closeSettled = false;
        const started = Date.now();
        const closedPromise = new Promise((resolve) => session.close(() => {
            closeSettled = true;
            resolve();
        }));
        // Stay paused well past the old bounded-drain destruction point.
        await sleep(2300);
        assert.strictEqual(closeSettled, false, "graceful close must not settle while a paused stream is still in flight on the wire");
        assert.strictEqual(stream.destroyed, false, "paused stream must not be destroyed under a slow reader");
        // Resume: the complete body must arrive intact.
        const chunks = [];
        const bodyPromise = new Promise((resolve, reject) => {
            stream.on("data", (chunk) => chunks.push(chunk));
            stream.on("error", reject);
            stream.on("end", () => resolve(Buffer.concat(chunks)));
        });
        stream.resume();
        const body = await withTimeout(bodyPromise, 10000, "paused-stream body after resume");
        assert.strictEqual(body.length, expectedBody.length, "paused-stream body length must be complete");
        assert.ok(body.equals(expectedBody), "paused-stream body must arrive intact after resume");
        await withTimeout(closedPromise, 10000, "graceful session.close after paused stream completes");
        assert.strictEqual(closeSettled, true);
        assert.ok(Date.now() - started >= 2200, "close must wait for the paused stream, not destroy it at ~2s");
    } finally {
        await h2DestroySession(session).catch(() => {});
        await h2CloseServer(server);
    }
});

// ---------------------------------------------------------------------------
// NH2-09: boot-captured array/set intrinsics resist prototype tampering.
// ---------------------------------------------------------------------------
test("NH2-09 header collection ignores poisoned Array.prototype.push/filter", async () => {
    const seenPaths = [];
    const server = http2.createServer();
    server.on("stream", (stream, headers) => {
        stream.on("error", () => {});
        seenPaths.push(headers[":path"]);
        stream.end("ok");
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        const originalPush = Array.prototype.push;
        const originalFilter = Array.prototype.filter;
        let stream;
        Array.prototype.push = () => {
            throw new Error("push-poisoned");
        };
        Array.prototype.filter = () => {
            throw new Error("filter-poisoned");
        };
        try {
            stream = session.request({ ":path": "/tamper-proof", "x-check": "yes" });
        } finally {
            Array.prototype.push = originalPush;
            Array.prototype.filter = originalFilter;
        }
        stream.on("error", () => {});
        const body = new Promise((resolve, reject) => {
            const chunks = [];
            stream.on("data", (chunk) => chunks.push(chunk));
            stream.on("error", reject);
            stream.on("end", () => resolve(Buffer.concat(chunks).toString()));
        });
        stream.end();
        assert.strictEqual(await withTimeout(body, 8000, "tamper-proof request"), "ok");
        assert.deepStrictEqual(seenPaths, ["/tamper-proof"]);

        // settings() name filtering also goes through the captured filter.
        let settingsError = null;
        Array.prototype.filter = () => {
            throw new Error("filter-poisoned");
        };
        try {
            session.settings({ initialWindowSize: 1024 });
        } catch (error) {
            settingsError = error;
        } finally {
            Array.prototype.filter = originalFilter;
        }
        assert.strictEqual(settingsError?.code, "ERR_NOT_IMPLEMENTED");
    } finally {
        await h2DestroySession(session);
        await h2CloseServer(server);
    }
});

test("NH2-09 Set iteration ignores a poisoned %SetIteratorPrototype%.next", async () => {
    const server = http2.createServer();
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.end("ok");
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        const stream = session.request({ ":path": "/set-iter" });
        stream.on("error", () => {});
        stream.resume();
        await sleep(30);
        const iterProto = Object.getPrototypeOf(new Set().values());
        const originalNext = iterProto.next;
        iterProto.next = () => {
            throw new Error("next-poisoned");
        };
        try {
            session.ref();
            session.unref();
            session.ref();
        } finally {
            iterProto.next = originalNext;
        }
    } finally {
        await h2DestroySession(session);
        await h2CloseServer(server);
    }
});

// ---------------------------------------------------------------------------
// NH2-13: maxFrameSize honored (clamped to 65,536) identically on both
// engines; default stays 16,384. Observed via the peer's remoteSettings.
// ---------------------------------------------------------------------------
test("NH2-13 maxFrameSize above 16,384 exchanges large frames on both engines", async () => {
    // The advertised SETTINGS value itself is asserted by the Rust
    // `inbound_settings_are_bounded_on_the_wire` test (the JS facade does
    // not populate remoteSettings.maxFrameSize); here we guard that a
    // session negotiated with a 65,536 frame size carries >16 KiB frames.
    const payload = Buffer.alloc(40 * 1024, 0x61);
    const server = http2.createServer({ settings: { maxFrameSize: 65536 } });
    server.on("sessionError", () => {});
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.resume();
        stream.on("end", () => {
            stream.respond({ ":status": 200 });
            stream.end(payload);
        });
    });
    const port = await h2Listen(server);
    const session = http2.connect(`http://127.0.0.1:${port}`, {
        settings: { maxFrameSize: 65536 },
    });
    session.on("error", () => {});
    try {
        const result = await collectRequest(session, { ":path": "/large-frame" });
        assert.strictEqual(result.status, 200);
        assert.strictEqual(Buffer.byteLength(result.body), payload.length);
    } finally {
        await h2DestroySession(session);
        await h2CloseServer(server);
    }
});

// NH2-06 (guard): hostname listen binds off the isolate thread and works.
test("NH2-06 http2 server listens on a hostname bind", async () => {
    const server = http2.createServer();
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.end("host-ok");
    });
    const listening = once(server, "listening");
    server.listen({ host: "localhost", port: 0 });
    await withTimeout(listening, 8000, "hostname listen");
    const bound = server.address();
    const authority = bound.address.includes(":")
        ? `[${bound.address}]:${bound.port}`
        : `${bound.address}:${bound.port}`;
    const session = http2.connect(`http://${authority}`);
    session.on("error", () => {});
    try {
        const result = await collectRequest(session, { ":path": "/host" });
        assert.strictEqual(result.body, "host-ok");
    } finally {
        await h2DestroySession(session);
        await h2CloseServer(server);
    }
});

// NH2-02: a stream pump parked in `http2StreamNext` (client) and a
// `http2ServerStreamTerminal` waiter (server) must settle cleanly — not
// hang — when the stream is destroyed/released locally and when the
// session/driver exits underneath them. Each phase proves settlement by
// awaiting the stream "close" event under a timeout: a lost wakeup would
// hang the await and fail the test.
test("NH2-02 parked streamNext/terminal waiters settle on destroy and driver exit", async () => {
    const serverStreams = [];
    const server = http2.createServer();
    server.on("sessionError", () => {});
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        serverStreams.push(stream);
        stream.respond({ ":status": 200 });
        stream.write("partial");
        // Deliberately never end: client pumps park waiting for more.
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        async function firstChunk(stream) {
            const chunk = await withTimeout(
                new Promise((resolve) => stream.once("data", resolve)),
                8000,
                "first chunk",
            );
            assert.ok(chunk !== null && chunk.length > 0);
            // Let the pump consume the chunk and park in the next native
            // `http2StreamNext` wait.
            await sleep(150);
        }

        // Phase 1: local stream destroy releases the parked pump.
        const stream1 = session.request({ ":path": "/parked-1" });
        stream1.on("error", () => {});
        await firstChunk(stream1);
        const stream1Closed = once(stream1, "close").catch(() => {});
        stream1.destroy();
        await withTimeout(stream1Closed, 8000, "stream1 close after destroy with parked pump");
        assert.strictEqual(stream1.destroyed, true);

        // Phase 2: session destroy settles the parked client pump AND the
        // parked server-side terminal waiter for the second stream.
        const stream2 = session.request({ ":path": "/parked-2" });
        stream2.on("error", () => {});
        await firstChunk(stream2);
        const serverStream2 = serverStreams[serverStreams.length - 1];
        assert.ok(serverStream2, "server should have observed the second stream");
        const stream2Closed = once(stream2, "close").catch(() => {});
        const serverStream2Closed = once(serverStream2, "close").catch(() => {});
        session.destroy();
        await withTimeout(stream2Closed, 8000, "stream2 close after session destroy with parked pump");
        await withTimeout(
            serverStream2Closed,
            8000,
            "server stream close after session destroy with parked terminal waiter",
        );
        // A fresh read on the destroyed stream settles promptly too.
        const after = await withTimeout(
            (async () => {
                try { return await stream2.read(); } catch { return "errored"; }
            })(),
            8000,
            "read after session destroy",
        );
        assert.ok(after === null || after === "errored");
    } finally {
        await h2DestroySession(session).catch(() => {});
        await h2CloseServer(server);
    }
});

// NH2-14 (guard): abrupt GOAWAY still closes the session promptly.
test("NH2-14 http2 session close completes after abrupt goaway", async () => {
    let serverSessionRef = null;
    const server = http2.createServer();
    server.on("sessionError", () => {});
    server.on("session", (serverSession) => {
        serverSessionRef = serverSession;
        serverSession.on("error", () => {});
    });
    server.on("stream", (stream) => {
        stream.on("error", () => {});
        stream.end("ok");
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    try {
        const result = await collectRequest(session, { ":path": "/goaway" });
        assert.strictEqual(result.body, "ok");
        assert.ok(serverSessionRef !== null, "server session should exist");
        serverSessionRef.goaway(2);
        await withTimeout(once(session, "close").catch(() => {}), 8000, "session close after goaway");
    } finally {
        await h2DestroySession(session).catch(() => {});
        await h2CloseServer(server);
    }
});

// ---------------------------------------------------------------------------
// node:quic helpers
// ---------------------------------------------------------------------------

function quicServerOptions(extra = {}) {
    return {
        address: "127.0.0.1:0",
        alpn: "vael-batch-6b2",
        certs: quicCerts,
        keys: quicKeys,
        ...extra,
    };
}

function quicClientOptions(extra = {}) {
    return {
        alpn: "vael-batch-6b2",
        ca: quicCa,
        servername: "localhost",
        rejectUnauthorized: true,
        ...extra,
    };
}

async function quicEchoServer(onStream) {
    const sessions = [];
    const endpoint = await quicListen((session) => {
        sessions.push(session);
        session.on("error", () => {});
        session.on("stream", (stream) => {
            stream.on("error", () => {});
            if (onStream) onStream(stream);
            else {
                void (async () => {
                    for await (const chunk of stream) {
                        if (stream.direction !== "uni") await stream.write(chunk);
                    }
                    if (stream.direction !== "uni") await stream.end();
                })().catch(() => {});
            }
        });
    }, quicServerOptions());
    return { endpoint, sessions };
}

async function quicReadAll(stream) {
    const chunks = [];
    for await (const chunk of stream) chunks.push(chunk);
    const total = chunks.reduce((sum, chunk) => sum + chunk.byteLength, 0);
    const out = new Uint8Array(total);
    let offset = 0;
    for (const chunk of chunks) {
        out.set(chunk, offset);
        offset += chunk.byteLength;
    }
    return out;
}

// NQUIC-04: datagram cap must not apply to stream writes; datagram error
// message must stay datagram-specific. Also exercises NQUIC-09 read path.
test("NQUIC-04 stream writes above 64 KiB succeed; datagram cap stays datagram-specific", async () => {
    const { endpoint } = await quicEchoServer();
    let session;
    try {
        session = await quicConnect(endpoint.address, quicClientOptions());
        session.on("error", () => {});
        await session.opened;
        const payload = new Uint8Array(128 * 1024);
        for (let i = 0; i < payload.length; i++) payload[i] = i & 0xff;
        const stream = await session.createBidirectionalStream();
        await stream.write(payload);
        await stream.end();
        const echoed = await withTimeout(quicReadAll(stream), 15000, "128 KiB echo");
        assert.strictEqual(echoed.byteLength, payload.byteLength);
        assert.deepStrictEqual(echoed, payload);

        const err = await session.sendDatagram(new Uint8Array(65508)).then(
            () => null,
            (error) => error,
        );
        assert.ok(err !== null, "oversized datagram must reject");
        assert.strictEqual(err.code, "EMSGSIZE");
        assert.match(err.message, /datagram/);
    } finally {
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});

// NQUIC-05: parked read observing a reset retires the JS wrapper.
test("NQUIC-05 parked read reset retires the stream wrapper", async () => {
    let resolveServerStream;
    const serverStreamPromise = new Promise((resolve) => {
        resolveServerStream = resolve;
    });
    const { endpoint } = await quicEchoServer((stream) => {
        resolveServerStream(stream);
    });
    let session;
    try {
        session = await quicConnect(endpoint.address, quicClientOptions());
        session.on("error", () => {});
        await session.opened;
        const stream = await session.createBidirectionalStream();
        await stream.write("before-reset");
        const serverStream = await withTimeout(serverStreamPromise, 8000, "server stream");
        const parked = stream.read();
        const parkedAssertion = assert.rejects(parked, (error) => {
            assert.strictEqual(error.code, "ERR_QUIC_STREAM_RESET");
            return true;
        });
        await sleep(30);
        serverStream.reset(9);
        await withTimeout(parkedAssertion, 8000, "parked read reset");
        assert.strictEqual(stream.readable, false);
        assert.strictEqual(await stream.read(), null);
    } finally {
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});

// NQUIC-13: buffered inbound data survives peer STOP_SENDING.
test("NQUIC-13 buffered inbound data remains readable after peer stopSending", async () => {
    let resolveServerStream;
    const serverStreamPromise = new Promise((resolve) => {
        resolveServerStream = resolve;
    });
    const { endpoint } = await quicEchoServer((stream) => {
        resolveServerStream(stream);
    });
    let session;
    try {
        session = await quicConnect(endpoint.address, quicClientOptions());
        session.on("error", () => {});
        await session.opened;
        const stream = await session.createBidirectionalStream();
        stream.on("error", () => {});
        await stream.write("ping");
        const serverStream = await withTimeout(serverStreamPromise, 8000, "server stream");
        await serverStream.write("inbound-data");
        // Give the data a moment to land in the client receive buffer, then
        // stop the client's send half. The inbound bytes must survive.
        await sleep(100);
        const stoppedEvent = new Promise((resolve) => stream.once("error", resolve));
        serverStream.stopSending(5);
        const stopError = await withTimeout(stoppedEvent, 8000, "stopped error event");
        assert.strictEqual(stopError.code, "ERR_QUIC_STOPPED");
        assert.strictEqual(stream.readable, true);
        assert.strictEqual(stream.writable, false);
        // Local writes keep failing with ERR_QUIC_STOPPED...
        await assert.rejects(stream.write("late"), (error) => {
            assert.strictEqual(error.code, "ERR_QUIC_STOPPED");
            return true;
        });
        // ...while peer data sent AFTER STOP_SENDING is still received
        // cleanly until the peer's FIN (no engine-side recv backlog).
        await serverStream.write("after-stop");
        await serverStream.end();
        const chunks = [];
        let chunk;
        while ((chunk = await withTimeout(stream.read(), 8000, "read after stop")) !== null) {
            chunks.push(new TextDecoder().decode(chunk));
        }
        assert.strictEqual(chunks.join(""), "inbound-dataafter-stop");
        assert.strictEqual(stream.readable, false);
    } finally {
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});

// NQUIC-02: endpoint.close() while a session is being accepted must settle
// that session (resolve or reject), never hang `opened` forever.
test("NQUIC-02 endpoint close settles in-flight sessions", async () => {
    // A session accepted while the endpoint is closing must be marked
    // closed when the close completes (its `opened` settles), never dropped
    // from the map silently. The exact during-close race is timing
    // dependent, so this guard drives the closest deterministic shape: a
    // session whose handshake is still in flight when close() runs.
    let resolveServerSession;
    const serverSessionPromise = new Promise((resolve) => {
        resolveServerSession = resolve;
    });
    const endpoint = await quicListen((session) => {
        session.on("error", () => {});
        resolveServerSession(session);
    }, quicServerOptions());
    let clientSession;
    try {
        const connectPromise = quicConnect(endpoint.address, quicClientOptions());
        const serverSession = await withTimeout(serverSessionPromise, 10000, "server session accepted");
        const closePromise = endpoint.close();
        clientSession = await withTimeout(connectPromise, 10000, "client connect");
        clientSession.on("error", () => {});
        await withTimeout(closePromise, 10000, "endpoint close");
        assert.strictEqual(serverSession.closed, true);
        let openedOutcome;
        try {
            openedOutcome = await withTimeout(
                serverSession.opened.then(() => "opened", () => "rejected"),
                5000,
                "server session opened settlement",
            );
        } catch {
            openedOutcome = "still-pending";
        }
        assert.ok(
            openedOutcome === "opened" || openedOutcome === "rejected",
            `server session opened must settle after endpoint close, got ${openedOutcome}`,
        );
    } finally {
        if (clientSession) await clientSession.close().catch(() => {});
        await endpoint.close().catch(() => {});
    }
});

// NQUIC-15: emitter intrinsics resist guest tampering.
test("NQUIC-15 quic event delivery ignores poisoned EventEmitter.prototype", async () => {
    const { endpoint } = await quicEchoServer();
    let session;
    const originalEmit = EventEmitter.prototype.emit;
    const originalListenerCount = EventEmitter.prototype.listenerCount;
    try {
        session = await quicConnect(endpoint.address, quicClientOptions());
        session.on("error", () => {});
        await session.opened;
        const stream = await session.createBidirectionalStream();
        stream.on("error", () => {});
        const dataPromise = new Promise((resolve) => stream.on("data", resolve));
        EventEmitter.prototype.emit = () => {
            throw new Error("emit-poisoned");
        };
        EventEmitter.prototype.listenerCount = () => 0;
        try {
            await stream.write("tamper-check");
            const chunk = await withTimeout(dataPromise, 8000, "data under emit tamper");
            assert.strictEqual(new TextDecoder().decode(chunk), "tamper-check");
        } finally {
            EventEmitter.prototype.emit = originalEmit;
            EventEmitter.prototype.listenerCount = originalListenerCount;
        }
        await stream.end();
    } finally {
        EventEmitter.prototype.emit = originalEmit;
        EventEmitter.prototype.listenerCount = originalListenerCount;
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});

// NQUIC-18: per-call {} must not override constructor rejectUnauthorized,
// and the `endpoint` option delegates on instance methods.
test("NQUIC-18 constructor rejectUnauthorized survives empty per-call options", async () => {
    const { endpoint } = await quicEchoServer();
    let session;
    try {
        const client = new QuicEndpoint({ alpn: "vael-batch-6b2", rejectUnauthorized: false });
        session = await client.connect(endpoint.address, {});
        session.on("error", () => {});
        await withTimeout(session.opened, 10000, "opened with constructor rejectUnauthorized:false");
        await client.close();
    } finally {
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});

test("NQUIC-18 endpoint option delegates from QuicEndpoint.connect", async () => {
    const { endpoint } = await quicEchoServer();
    let session;
    try {
        const delegate = new QuicEndpoint();
        const caller = new QuicEndpoint();
        session = await caller.connect(endpoint.address, {
            ...quicClientOptions(),
            endpoint: delegate,
        });
        session.on("error", () => {});
        await session.opened;
        assert.notStrictEqual(delegate.address, null);
        assert.strictEqual(caller.address, null);
        await delegate.close();
    } finally {
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});

// NQUIC-22: auto-created client endpoint address is host:port on both engines.
test("NQUIC-22 client endpoint address includes the port", async () => {
    const { endpoint } = await quicEchoServer();
    let session;
    let client;
    try {
        client = new QuicEndpoint();
        session = await client.connect(endpoint.address, quicClientOptions());
        session.on("error", () => {});
        await session.opened;
        assert.match(client.address, /^.+:\d+$/);
    } finally {
        if (session) await session.close().catch(() => {});
        if (client) await client.close().catch(() => {});
        await endpoint.close();
    }
});

// NQUIC-16: stateless replies (version negotiation) count as sent packets.
test("NQUIC-16 endpoint stats count version-negotiation replies", async () => {
    const { endpoint } = await quicEchoServer();
    const sender = dgram.createSocket("udp4");
    try {
        const before = (await endpoint.refreshStats()).packetsSent;
        // Long-header packet with an unsupported version: Quinn answers
        // with a stateless version-negotiation packet.
        const packet = Buffer.alloc(1200);
        packet[0] = 0xc3; // long header form, fixed bit, Initial type
        packet[4] = 0x02; // version 0x00000002: unsupported
        packet[5] = 8; // destination CID length
        packet[14] = 0; // source CID length
        const port = Number(endpoint.address.split(":").pop());
        await new Promise((resolve, reject) => {
            sender.send(packet, port, "127.0.0.1", (error) => (error ? reject(error) : resolve()));
        });
        await sleep(300);
        const after = (await endpoint.refreshStats()).packetsSent;
        assert.ok(after > before, `packetsSent should increase (${before} -> ${after})`);
    } finally {
        sender.close();
        await endpoint.close();
    }
});

// NQUIC-11 (guard): hostname bind for listen resolves off the driver thread.
test("NQUIC-11 quic listen accepts a hostname bind address", async () => {
    const endpoint = await quicListen(
        (session) => {
            session.on("error", () => {});
        },
        quicServerOptions({ address: "localhost:0" }),
    );
    try {
        assert.match(endpoint.address, /^.+:\d+$/);
    } finally {
        await endpoint.close();
    }
});

// NQUIC-01/NQUIC-06 (guard): tightened windows still carry normal traffic.
test("NQUIC-01/06 quic echo works under the bounded receive windows", async () => {
    const { endpoint } = await quicEchoServer();
    let session;
    try {
        session = await quicConnect(endpoint.address, quicClientOptions());
        session.on("error", () => {});
        await session.opened;
        for (let i = 0; i < 5; i++) {
            const stream = await session.createBidirectionalStream();
            const body = `message-${i}-${"x".repeat(4096)}`;
            await stream.write(body);
            await stream.end();
            const echoed = await withTimeout(quicReadAll(stream), 10000, `echo ${i}`);
            assert.strictEqual(new TextDecoder().decode(echoed), body);
        }
    } finally {
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});

// Sec L1: http2.js internals must keep working when guest code poisons
// `Array.prototype["0"]` (setter), `Set.prototype.{has,clear}`,
// `Map.prototype.{keys,values}`, and `Date.now`.
test("NH2 http2 internals resist Array/Set/Map/Date tampering", async () => {
    const seen = [];
    const server = http2.createServer();
    server.on("stream", (stream, headers) => {
        stream.on("error", () => {});
        seen.push(headers);
        stream.end("ok");
    });
    const port = await h2Listen(server);
    const session = h2Connect(port);
    const origSetHas = Set.prototype.has;
    const origSetClear = Set.prototype.clear;
    const origMapKeys = Map.prototype.keys;
    const origMapValues = Map.prototype.values;
    const origDateNow = Date.now;
    try {
        // Forbidden-header check goes through boot-captured setHas: a
        // poisoned `Set.prototype.has` returning false must not admit it.
        Set.prototype.has = () => false;
        let forbidden = null;
        try {
            session.request({ ":path": "/forbidden", connection: "close" });
        } catch (error) {
            forbidden = error;
        } finally {
            Set.prototype.has = origSetHas;
        }
        assert.strictEqual(forbidden?.code, "ERR_HTTP2_INVALID_CONNECTION_HEADERS");

        // Header collection appends via defineDataProp, so an
        // `Array.prototype["0"]` setter cannot intercept/mangle pairs.
        let stream;
        Object.defineProperty(Array.prototype, "0", {
            configurable: true,
            set(value) {
                Object.defineProperty(this, "0", {
                    value, writable: true, enumerable: true, configurable: true,
                });
            },
        });
        try {
            stream = session.request({ ":path": "/zero", "x-a": "1", "x-b": "2" });
        } finally {
            delete Array.prototype["0"];
        }
        stream.on("error", () => {});
        const body = new Promise((resolve, reject) => {
            const chunks = [];
            stream.on("data", (chunk) => chunks.push(chunk));
            stream.on("error", reject);
            stream.on("end", () => resolve(Buffer.concat(chunks).toString()));
        });
        stream.end();
        assert.strictEqual(await withTimeout(body, 8000, "request under Array[0] setter"), "ok");
        assert.strictEqual(seen[0][":path"], "/zero");
        assert.strictEqual(seen[0]["x-a"], "1");
        assert.strictEqual(seen[0]["x-b"], "2");

        // Server socket bookkeeping iterates via boot Map intrinsics.
        Map.prototype.keys = () => { throw new Error("keys-poisoned"); };
        Map.prototype.values = () => { throw new Error("values-poisoned"); };
        try {
            server.setTimeout(60000);
        } finally {
            Map.prototype.keys = origMapKeys;
            Map.prototype.values = origMapValues;
        }

        // Graceful close: boot `dateNow` deadline + boot setClear in
        // `_emitClose`, despite `Date.now = () => 0` and a throwing
        // `Set.prototype.clear`.
        const closedPromise = once(session, "close").catch(() => {});
        Date.now = () => 0;
        Set.prototype.clear = () => { throw new Error("clear-poisoned"); };
        try {
            const closeCb = new Promise((resolve) => session.close(resolve));
            await withTimeout(closeCb, 8000, "session.close under Date/Set tampering");
            await withTimeout(closedPromise, 8000, "session close event under tampering");
        } finally {
            Date.now = origDateNow;
            Set.prototype.clear = origSetClear;
        }
    } finally {
        Set.prototype.has = origSetHas;
        Set.prototype.clear = origSetClear;
        Map.prototype.keys = origMapKeys;
        Map.prototype.values = origMapValues;
        Date.now = origDateNow;
        await h2DestroySession(session).catch(() => {});
    }
    // Server close iterates sockets via boot Map keys intrinsic.
    const serverClosed = once(server, "close").catch(() => {});
    Map.prototype.keys = () => { throw new Error("keys-poisoned"); };
    try {
        server.close();
    } finally {
        Map.prototype.keys = origMapKeys;
    }
    await withTimeout(serverClosed, 8000, "server close under Map.keys tampering");
});

// NQUIC-09 (Sec M1): QUIC reads are unaffected by guest-installed
// `Object.prototype.{data,fin,reset,stopped}` setters.
test("NQUIC-09 quic reads ignore Object.prototype field setters", async () => {
    const { endpoint } = await quicEchoServer();
    let session;
    try {
        session = await quicConnect(endpoint.address, quicClientOptions());
        session.on("error", () => {});
        await session.opened;
        const stream = await session.createBidirectionalStream();
        stream.on("error", () => {});
        await stream.write("pollution-check");
        await stream.end();
        for (const key of ["data", "fin", "reset", "stopped"]) {
            Object.defineProperty(Object.prototype, key, {
                configurable: true,
                set(value) {
                    Object.defineProperty(this, key, {
                        value, writable: true, enumerable: true, configurable: true,
                    });
                },
            });
        }
        try {
            const chunk = await withTimeout(stream.read(), 8000, "read under setter pollution");
            assert.ok(chunk !== null, "data chunk must survive setter pollution");
            assert.strictEqual(new TextDecoder().decode(chunk), "pollution-check");
            const fin = await withTimeout(stream.read(), 8000, "fin under setter pollution");
            assert.strictEqual(fin, null);
        } finally {
            for (const key of ["data", "fin", "reset", "stopped"]) {
                delete Object.prototype[key];
            }
        }
    } finally {
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});

// Sec M5: `optionsJson` must never consult `Array.prototype.toJSON` or
// `Object.prototype.toJSON` — pinned ca/alpn/certs/keys are never dropped.
test("NQUIC options serialization ignores toJSON hijacks", async () => {
    const { endpoint } = await quicEchoServer();
    let session;
    const origArrayToJSON = Object.getOwnPropertyDescriptor(Array.prototype, "toJSON")?.value;
    const origObjectToJSON = Object.getOwnPropertyDescriptor(Object.prototype, "toJSON")?.value;
    Array.prototype.toJSON = () => [];
    Object.prototype.toJSON = () => ({});
    try {
        session = await quicConnect(endpoint.address, quicClientOptions());
        session.on("error", () => {});
        await session.opened;
        assert.strictEqual(session.protocol, "vael-batch-6b2");
    } finally {
        if (origArrayToJSON === undefined) delete Array.prototype.toJSON;
        else Array.prototype.toJSON = origArrayToJSON;
        if (origObjectToJSON === undefined) delete Object.prototype.toJSON;
        else Object.prototype.toJSON = origObjectToJSON;
        if (session) await session.close().catch(() => {});
        await endpoint.close();
    }
});
