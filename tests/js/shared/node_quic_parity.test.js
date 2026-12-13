// Cross-engine `node:quic` Phase 1 parity coverage. This file runs unchanged
// on both `vjs` (V8) and `vjs-lite` (zero-Tokio QuickJS).
import test from "vael:test";
import vaelAssert from "vael:assert";
import assert from "node:assert/strict";
import process from "node:process";
import * as moduleMod from "node:module";
import {
    QuicEndpoint,
    QuicError,
    QuicSession,
    QuicStream,
    connect,
    constants,
    listEndpoints,
    listen,
} from "node:quic";
import { readTextFileSync } from "vael:fs";
import { fileURLToPath } from "node:url";

const fixtureRoot = fileURLToPath(new URL("./fixtures/quic/", import.meta.url));
const certs = [readTextFileSync(fixtureRoot + "server.pem")];
const keys = [readTextFileSync(fixtureRoot + "server.key")];
const ca = [readTextFileSync(fixtureRoot + "ca.pem")];
const otherCa = [readTextFileSync(fixtureRoot + "other-ca.pem")];

function sleep(ms) {
    return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(predicate, label, timeout = 15000) {
    const started = Date.now();
    while (!predicate()) {
        if (Date.now() - started > timeout) throw new Error(`timed out waiting for ${label}`);
        await sleep(5);
    }
}

function serverOptions(extra = {}) {
    return {
        address: "127.0.0.1:0",
        alpn: "vael-quic-parity",
        certs,
        keys,
        ...extra,
    };
}

function clientOptions(extra = {}) {
    return {
        alpn: "vael-quic-parity",
        ca,
        servername: "localhost",
        rejectUnauthorized: true,
        ...extra,
    };
}

async function echoServer(extra = {}) {
    const sessions = [];
    const waiting = [];
    const endpoint = await listen((session) => {
        sessions.push(session);
        session.on("error", () => {});
        session.on("stream", (stream) => {
            stream.on("error", () => {});
            void (async () => {
                for await (const chunk of stream) {
                    if (stream.direction === "uni") continue;
                    await stream.write(chunk);
                }
                if (stream.direction !== "uni") await stream.end();
            })().catch(() => {});
        });
        if (waiting.length > 0) waiting.shift()(session);
    }, serverOptions(extra));
    return {
        endpoint,
        sessions,
        nextSession() {
            if (sessions.length > 0) return Promise.resolve(sessions.shift());
            return new Promise((resolve) => waiting.push(resolve));
        },
    };
}

async function readAll(stream) {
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

test("node:quic exports, frozen constants, and prefix-only resolution", async () => {
    assert.strictEqual(typeof connect, "function");
    assert.strictEqual(typeof listen, "function");
    assert.strictEqual(typeof listEndpoints, "function");
    assert.strictEqual(typeof QuicEndpoint, "function");
    assert.strictEqual(typeof QuicSession, "function");
    assert.strictEqual(typeof QuicStream, "function");
    assert.strictEqual(typeof QuicError, "function");

    assert.ok(Object.isFrozen(constants));
    assert.ok(Object.isFrozen(constants.cc));
    assert.strictEqual(constants.cc.RENO, "reno");
    assert.strictEqual(constants.cc.CUBIC, "cubic");
    assert.strictEqual(constants.cc.BBR, "bbr");
    assert.strictEqual(typeof constants.DEFAULT_CIPHERS, "string");
    assert.strictEqual(typeof constants.DEFAULT_GROUPS, "string");

    assert.strictEqual(moduleMod.isBuiltin("node:quic"), true);
    assert.strictEqual(moduleMod.isBuiltin("quic"), false);
    assert.ok(moduleMod.builtinModules.includes("node:quic"));
    assert.strictEqual(moduleMod.builtinModules.includes("quic"), false);
    assert.strictEqual(process.getBuiltinModule("quic"), undefined);
    assert.strictEqual(typeof process.getBuiltinModule("node:quic"), "object");

    let bareImportError = null;
    try {
        await import("quic");
    } catch (error) {
        bareImportError = error;
    }
    assert.ok(bareImportError, "bare quic import must fail");
    assert.ok(
        bareImportError.code === "MODULE_NOT_FOUND"
            || bareImportError.code === "ERR_MODULE_NOT_FOUND"
            || /bare module specifiers are not implemented/.test(bareImportError.message),
        `unexpected bare import error: ${bareImportError.code} ${bareImportError.message}`,
    );
});

test("loopback bidi, uni, ALPN, datagrams, stats, and graceful close", async () => {
    const server = await echoServer();
    assert.ok(listEndpoints().includes(server.endpoint), "listEndpoints includes listener");
    const session = await connect(server.endpoint.address, clientOptions());
    session.on("error", () => {});
    await session.opened;
    assert.strictEqual(session.protocol, "vael-quic-parity");
    assert.strictEqual(session.hostname, "localhost");
    const serverSession = await server.nextSession();
    await serverSession.opened;
    assert.strictEqual(serverSession.protocol, "vael-quic-parity");
    assert.strictEqual(serverSession.hostname, "localhost");

    // Bidirectional echo.
    const bidi = await session.createBidirectionalStream();
    assert.strictEqual(bidi.direction, "bidi");
    await bidi.write("hello bidi");
    await bidi.end();
    assert.strictEqual(new TextDecoder().decode(await readAll(bidi)), "hello bidi");

    // Unidirectional client -> server.
    const uni = await session.createUnidirectionalStream({ body: "hello uni" });
    assert.strictEqual(uni.direction, "uni");

    // Multiplexed concurrent streams.
    const streams = await Promise.all(
        Array.from({ length: 8 }, (_, index) => session.createBidirectionalStream()),
    );
    await Promise.all(streams.map((stream, index) => stream.write(`stream-${index}`)));
    await Promise.all(streams.map((stream) => stream.end()));
    const echoed = await Promise.all(streams.map((stream) => readAll(stream)));
    for (let index = 0; index < streams.length; index++) {
        assert.strictEqual(new TextDecoder().decode(echoed[index]), `stream-${index}`);
    }

    // Unreliable datagrams (RFC 9221).
    const datagram = new Promise((resolve) => serverSession.once("datagram", resolve));
    await session.sendDatagram(new TextEncoder().encode("unreliable"));
    const received = await datagram;
    assert.strictEqual(new TextDecoder().decode(received), "unreliable");

    const sessionStats = await session.refreshStats();
    assert.ok(sessionStats.bytesSent > 0n, "client bytesSent");
    assert.ok(sessionStats.bytesReceived > 0n, "client bytesReceived");
    const endpointStats = await server.endpoint.refreshStats();
    assert.ok(endpointStats.serverSessions >= 1n, "serverSessions");
    assert.ok(endpointStats.activeSessions >= 1n, "activeSessions");

    assert.strictEqual(session.unref(), session);
    assert.strictEqual(session.ref(), session);
    assert.strictEqual(server.endpoint.unref(), server.endpoint);
    assert.strictEqual(server.endpoint.ref(), server.endpoint);

    await session.close(0, "done");
    assert.strictEqual(session.closed, true);
    await server.endpoint.close();
    assert.strictEqual(server.endpoint.destroyed, true);
});

test("sequential stream reuse does not leak stream slots", async () => {
    const server = await echoServer({ alpn: "vael-quic-sequential" });
    const session = await connect(
        server.endpoint.address,
        clientOptions({ alpn: "vael-quic-sequential" }),
    );
    session.on("error", () => {});
    await session.opened;
    const serverSession = await server.nextSession();
    for (let index = 0; index < 1000; index++) {
        const stream = await session.createBidirectionalStream();
        await stream.write(`s${index}`);
        await stream.end();
        const payload = new TextDecoder().decode(await readAll(stream));
        assert.strictEqual(payload, `s${index}`);
        if (index % 100 === 0) {
            const stats = await session.refreshStats();
            assert.ok(stats.openStreams < 16, `client stream slots leaked: ${stats.openStreams}`);
            const serverStats = await serverSession.refreshStats();
            assert.ok(
                serverStats.openStreams < 16,
                `server stream slots leaked: ${serverStats.openStreams}`,
            );
        }
    }
    await session.close();
    await server.endpoint.close();
});

test("ALPN mismatch and untrusted certificates fail closed", async () => {
    const server = await echoServer({ alpn: "server-only" });
    const mismatch = await connect(
        server.endpoint.address,
        clientOptions({ alpn: "client-only" }),
    );
    mismatch.on("error", () => {});
    await assert.rejects(mismatch.opened, (error) => {
        assert.ok(error.code !== undefined);
        return true;
    });
    await server.endpoint.close();

    const trusted = await echoServer({ alpn: "vael-quic-trust" });
    const untrusted = await connect(
        trusted.endpoint.address,
        clientOptions({ alpn: "vael-quic-trust", ca: otherCa }),
    );
    untrusted.on("error", () => {});
    await assert.rejects(untrusted.opened, (error) => {
        assert.ok(error.code !== undefined);
        return true;
    });
    await trusted.endpoint.close();

    const insecure = await echoServer({ alpn: "vael-quic-insecure" });
    const accepted = await connect(
        insecure.endpoint.address,
        clientOptions({
            alpn: "vael-quic-insecure",
            ca: otherCa,
            rejectUnauthorized: false,
        }),
    );
    accepted.on("error", () => {});
    await accepted.opened;
    assert.strictEqual(accepted.protocol, "vael-quic-insecure");
    await accepted.close();
    await insecure.endpoint.close();
});

test("stream reset and stopSending surface clean errors", async () => {
    let resolveSession;
    const sessionPromise = new Promise((resolve) => { resolveSession = resolve; });
    const streams = [];
    let resolveStream = null;
    const nextServerStream = () => {
        if (streams.length > 0) return Promise.resolve(streams.shift());
        return new Promise((resolve) => { resolveStream = resolve; });
    };
    const endpoint = await listen((session) => {
        session.on("error", () => {});
        resolveSession(session);
        session.on("stream", (stream) => {
            stream.on("error", () => {});
            if (resolveStream !== null) {
                const resolve = resolveStream;
                resolveStream = null;
                resolve(stream);
            } else {
                streams.push(stream);
            }
        });
    }, serverOptions({ alpn: "vael-quic-reset" }));
    const session = await connect(
        endpoint.address,
        clientOptions({ alpn: "vael-quic-reset" }),
    );
    session.on("error", () => {});
    await session.opened;
    await sessionPromise;

    const first = await session.createBidirectionalStream();
    await first.write("first");
    const serverFirst = await nextServerStream();
    const serverError = new Promise((resolve) => serverFirst.once("error", resolve));
    first.reset(7);
    const error = await serverError;
    assert.strictEqual(error.code, "ERR_QUIC_STREAM_RESET");
    assert.strictEqual(error.errorCode, 7);

    const second = await session.createBidirectionalStream();
    await second.write("second");
    const serverSecond = await nextServerStream();
    const stopped = new Promise((resolve) => second.once("error", resolve));
    serverSecond.stopSending(3);
    await second.write("blocked by peer");
    const stopError = await stopped;
    assert.strictEqual(stopError.code, "ERR_QUIC_STOPPED");
    await session.close();
    await endpoint.close();
});

test("Phase 2 HTTP/3 and diagnostic options are explicit ERR_NOT_IMPLEMENTED", async () => {
    const endpoint = await echoServer({ alpn: "vael-quic-phase2" });
    const session = await connect(
        endpoint.endpoint.address,
        clientOptions({ alpn: "vael-quic-phase2" }),
    );
    session.on("error", () => {});
    await session.opened;
    for (const method of ["sendHeaders", "sendInformationalHeaders", "sendTrailers"]) {
        let thrown;
        try {
            session[method]({});
        } catch (error) {
            thrown = error;
        }
        assert.strictEqual(thrown?.code, "ERR_NOT_IMPLEMENTED");
    }
    await assert.rejects(
        connect(endpoint.endpoint.address, clientOptions({ qlog: true })),
        (error) => error.code === "ERR_NOT_IMPLEMENTED",
    );
    await assert.rejects(
        connect(endpoint.endpoint.address, clientOptions({ enableEarlyData: true })),
        (error) => error.code === "ERR_NOT_IMPLEMENTED",
    );
    await session.close();
    await endpoint.endpoint.close();
});

test("prototype pollution cannot supply QUIC options", async () => {
    Object.prototype.alpn = "polluted";
    Object.prototype.servername = "polluted.example";
    Object.prototype.cc = "bbr";
    try {
        const server = await echoServer();
        const session = await connect(server.endpoint.address, clientOptions());
        session.on("error", () => {});
        await session.opened;
        assert.strictEqual(session.protocol, "vael-quic-parity");
        assert.strictEqual(session.hostname, "localhost");
        await session.close();
        await server.endpoint.close();
    } finally {
        delete Object.prototype.alpn;
        delete Object.prototype.servername;
        delete Object.prototype.cc;
    }
});

test("endpoint destroy and async disposal are idempotent", async () => {
    const endpoint = new QuicEndpoint();
    assert.strictEqual(endpoint.address, null);
    assert.strictEqual(endpoint.closed, false);
    endpoint.destroy();
    assert.strictEqual(endpoint.destroyed, true);
    endpoint.destroy();
    const disposable = new QuicEndpoint();
    disposable.destroy();
    await disposable[Symbol.asyncDispose ?? Symbol.for("nodejs.asyncDispose")]();
    assert.strictEqual(disposable.destroyed, true);
});
