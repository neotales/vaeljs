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
import { Buffer } from "node:buffer";

const fixtureRoot = fileURLToPath(new URL("./fixtures/quic/", import.meta.url));
const certPem = readTextFileSync(fixtureRoot + "server.pem");
const keyPem = readTextFileSync(fixtureRoot + "server.key");
const caPem = readTextFileSync(fixtureRoot + "ca.pem");
const otherCaPem = readTextFileSync(fixtureRoot + "other-ca.pem");
const certs = [certPem];
const keys = [keyPem];
const ca = [caPem];
const otherCa = [otherCaPem];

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

    // Multiplexed concurrent streams within the documented 8-stream cap.
    // The finished stream's credit is replenished by a peer MAX_STREAMS frame
    // after the transport ACKs both FINs; wait for its native slot to retire
    // and retry the one stream that waits for replenishment so this is
    // deterministic across Linux, macOS, and Windows timing.
    const waitForSlots = async (target, label) => {
        const startedAt = Date.now();
        for (;;) {
            const stats = await target.refreshStats();
            if (stats.openStreams === 0n) return;
            if (Date.now() - startedAt > 15000) {
                throw new Error(`timed out waiting for ${label}: openStreams=${stats.openStreams}`);
            }
            await sleep(5);
        }
    };
    await waitForSlots(session, "client stream retirement");
    await waitForSlots(serverSession, "server stream retirement");
    const streams = [];
    const openStartedAt = Date.now();
    while (streams.length < 8) {
        try {
            streams.push(await session.createBidirectionalStream());
        } catch (error) {
            if (error?.code !== "ERR_QUIC_STREAM_LIMIT") throw error;
            if (Date.now() - openStartedAt > 15000) throw error;
            await sleep(5);
        }
    }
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
    // Wrap the entire acquired-resource lifetime: the outer finally owns
    // the endpoint from the moment `listen` succeeds, and the inner finally
    // owns the session from the moment `connect` returns it, so a failure
    // during connection, stream setup, reset, stopSending, or write still
    // cleans up instead of leaking into later tests.
    // Preserve the primary failure, but do not swallow cleanup failures
    // on the happy path: cleanup errors are recorded independently and
    // rethrown only when no earlier failure exists.
    const NO_ERROR = Symbol("no-error");
    let primaryError = NO_ERROR;
    let cleanupError = NO_ERROR;
    try {
        const session = await connect(
            endpoint.address,
            clientOptions({ alpn: "vael-quic-reset" }),
        );
        try {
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
            // Synchronize on STOP_SENDING delivery before writing again.
            // This write used to race delivery of the STOP_SENDING packet
            // (and, on Lite/macOS, the driver thread's subsequent
            // STOP_SENDING -> RESET_STREAM -> ACK cleanup, after which
            // the native slot and Quinn's stop reason are both retired),
            // so the identical write could succeed, reject with
            // ERR_QUIC_STOPPED, or reject with ERR_QUIC_STREAM_CLOSED
            // depending purely on driver scheduling latency. Awaiting
            // the peer-stop error first makes the write deterministically
            // take the stopped-stream path; the assertions are unchanged
            // in strength (same codes, plus the write errorCode).
            const stopError = await stopped;
            assert.strictEqual(stopError.code, "ERR_QUIC_STOPPED");
            assert.strictEqual(stopError.errorCode, 3);
            const writeError = await second.write("blocked by peer").then(
                () => null,
                (error) => error,
            );
            assert.ok(writeError !== null, "write after peer STOP_SENDING must reject");
            assert.strictEqual(writeError.code, "ERR_QUIC_STOPPED");
            assert.strictEqual(writeError.errorCode, 3);
        } catch (error) {
            primaryError = error;
        } finally {
            // Attempt session cleanup on every outcome, independently of
            // the endpoint cleanup below: a failed session close is
            // recorded (never masking a primary failure, never skipping
            // endpoint.close()) and rethrown only on the happy path.
            try {
                await session.close();
            } catch (error) {
                if (cleanupError === NO_ERROR) {
                    cleanupError = error;
                }
            }
        }
    } catch (error) {
        if (primaryError === NO_ERROR) {
            primaryError = error;
        }
    } finally {
        try {
            await endpoint.close();
        } catch (error) {
            if (cleanupError === NO_ERROR) {
                cleanupError = error;
            }
        }
    }
    if (primaryError !== NO_ERROR) {
        throw primaryError;
    }
    if (cleanupError !== NO_ERROR) {
        throw cleanupError;
    }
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

// --- Regression coverage for the audit findings -------------------------
//
// Every case below failed before the Q-01..Q-15 / reviewer fixes landed.

test("binary TLS material accepts Buffer, Uint8Array, and ArrayBuffer", async () => {
    // Blocking #1/#2: `bytesToBase64` called the Uint8Array constructor without
    // `new`, so any non-string cert/key/CA threw immediately.
    const variants = [
        ["Buffer", (text) => Buffer.from(text)],
        ["Uint8Array", (text) => new TextEncoder().encode(text)],
        ["ArrayBuffer", (text) => new TextEncoder().encode(text).buffer],
    ];
    for (const [label, toBinary] of variants) {
        const alpn = `vael-quic-binary-${label.toLowerCase()}`;
        const endpoint = await listen(
            (session) => {
                session.on("error", () => {});
                session.on("stream", (stream) => {
                    stream.on("error", () => {});
                    void (async () => {
                        for await (const chunk of stream) await stream.write(chunk);
                        await stream.end();
                    })().catch(() => {});
                });
            },
            {
                address: "127.0.0.1:0",
                alpn,
                certs: [toBinary(certPem)],
                keys: [toBinary(keyPem)],
            },
        );
        const session = await connect(endpoint.address, {
            alpn,
            ca: [toBinary(caPem)],
            servername: "localhost",
            rejectUnauthorized: true,
        });
        session.on("error", () => {});
        await session.opened;
        const stream = await session.openStream({ body: `binary-${label}` });
        assert.strictEqual(new TextDecoder().decode(await readAll(stream)), `binary-${label}`);
        await session.close();
        await endpoint.close();
    }
});

test("openStream honours body and ArrayBuffer payloads", async () => {
    // Blocking #2: `openStream({ body })` silently produced an empty stream and
    // write()/sendDatagram() rejected ArrayBuffer.
    const server = await echoServer({ alpn: "vael-quic-body" });
    const session = await connect(
        server.endpoint.address,
        clientOptions({ alpn: "vael-quic-body" }),
    );
    session.on("error", () => {});
    await session.opened;
    await server.nextSession();

    const viaOpen = await session.openStream({ body: "open-body" });
    await viaOpen.end();
    assert.strictEqual(new TextDecoder().decode(await readAll(viaOpen)), "open-body");

    const viaUni = await session.openStream({ direction: "uni", body: "uni-body" });
    assert.strictEqual(viaUni.direction, "uni");

    const payload = new TextEncoder().encode("array-buffer");
    const viaArrayBuffer = await session.createBidirectionalStream();
    await viaArrayBuffer.write(payload.buffer);
    await viaArrayBuffer.end();
    assert.strictEqual(new TextDecoder().decode(await readAll(viaArrayBuffer)), "array-buffer");

    await session.close();
    await server.endpoint.close();
});

test("concurrent reads on two streams never lose wakeups", async () => {
    // Q-06/Blocking #4: one shared `Notify::notify_one` woke a single parked
    // reader and deadlocked the other.
    const labelled = new Map();
    let resolveLabelled;
    const labelledReady = new Promise((resolve) => {
        resolveLabelled = resolve;
    });
    const endpoint = await listen(
        (session) => {
            session.on("error", () => {});
            session.on("stream", (stream) => {
                stream.on("error", () => {});
                void (async () => {
                    const label = new TextDecoder().decode(await stream.read());
                    labelled.set(label, stream);
                    if (labelled.size === 2) resolveLabelled();
                })().catch(() => {});
            });
        },
        serverOptions({ alpn: "vael-quic-concurrent-read" }),
    );

    const session = await connect(
        endpoint.address,
        clientOptions({ alpn: "vael-quic-concurrent-read" }),
    );
    session.on("error", () => {});
    await session.opened;

    const first = await session.createBidirectionalStream();
    const second = await session.createBidirectionalStream();
    // Labels let the server pair streams regardless of arrival order.
    await first.write("A");
    await second.write("B");
    await labelledReady;

    // Park both client readers before any response bytes exist.
    const firstRead = first.read();
    const secondRead = second.read();

    await labelled.get("B").write("second-only");
    assert.strictEqual(new TextDecoder().decode(await secondRead), "second-only");

    await labelled.get("A").write("first-later");
    assert.strictEqual(new TextDecoder().decode(await firstRead), "first-later");

    await labelled.get("A").end();
    await first.end();
    await labelled.get("B").end();
    await second.end();
    await session.close();
    await endpoint.close();
});

test("destroying a stream settles parked reads", async () => {
    // Blocking #8: `stream.destroy()` left an in-flight `read()` pending forever.
    const server = await echoServer({ alpn: "vael-quic-destroy-read" });
    const session = await connect(
        server.endpoint.address,
        clientOptions({ alpn: "vael-quic-destroy-read" }),
    );
    session.on("error", () => {});
    await session.opened;
    await server.nextSession();

    const stream = await session.createBidirectionalStream();
    stream.on("error", () => {});
    const parked = stream.read();
    await sleep(20);
    stream.destroy();
    assert.strictEqual(await parked, null, "parked read must settle on destroy");
    assert.strictEqual(stream.destroyed, true);

    await session.close();
    await server.endpoint.close();
});

test("peer stopSending keeps a parked reader reading until peer FIN", async () => {
    // NQUIC-13 (root-cause semantics): STOP_SENDING closes only the
    // client's send half. A read parked before the stop stays parked and
    // resolves with data the peer sends after the stop, then finishes
    // cleanly on the peer's FIN; local writes fail ERR_QUIC_STOPPED.
    let resolveServerStream;
    const serverStreamPromise = new Promise((resolve) => {
        resolveServerStream = resolve;
    });
    const endpoint = await listen(
        (session) => {
            session.on("error", () => {});
            session.on("stream", (stream) => {
                stream.on("error", () => {});
                resolveServerStream(stream);
            });
        },
        serverOptions({ alpn: "vael-quic-parked-stop" }),
    );
    const session = await connect(
        endpoint.address,
        clientOptions({ alpn: "vael-quic-parked-stop" }),
    );
    session.on("error", () => {});
    await session.opened;

    const stream = await session.createBidirectionalStream();
    stream.on("error", () => {});
    await stream.write("pending");
    const serverStream = await serverStreamPromise;
    const parked = stream.read();
    let parkedSettled = false;
    void parked.then(() => { parkedSettled = true; }, () => { parkedSettled = true; });
    await sleep(20);
    serverStream.stopSending(77);
    await sleep(100);
    assert.strictEqual(parkedSettled, false, "parked read must stay parked after STOP_SENDING");
    assert.strictEqual(stream.writable, false);
    await assert.rejects(stream.write("late"), (error) => {
        assert.strictEqual(error.code, "ERR_QUIC_STOPPED");
        return true;
    });
    await serverStream.write("after-stop");
    await serverStream.end();
    const chunk = await parked;
    assert.strictEqual(new TextDecoder().decode(chunk), "after-stop");
    assert.strictEqual(await stream.read(), null);

    await session.close();
    await endpoint.close();
});

test("endpoint.close notifies connected peers", async () => {
    // Blocking #6: `close_endpoint` short-circuited `poll` before the queued
    // CONNECTION_CLOSE was transmitted, so peers never observed the close.
    const server = await echoServer({ alpn: "vael-quic-endpoint-close" });
    const session = await connect(
        server.endpoint.address,
        clientOptions({ alpn: "vael-quic-endpoint-close" }),
    );
    session.on("error", () => {});
    await session.opened;
    await server.nextSession();

    const closed = new Promise((resolve) => session.once("close", resolve));
    let timer = null;
    const timeout = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error("peer never observed endpoint close")), 5000);
    });
    await server.endpoint.close();
    try {
        await Promise.race([closed, timeout]);
    } finally {
        clearTimeout(timer);
    }
    assert.strictEqual(session.closed, true);
    session.destroy();
    server.endpoint.destroy();
});

test("an unlistened session error rejects opened without hanging", async () => {
    // Blocking #3: `emit("error")` without a listener threw out of `_dispatch`
    // before the session was marked closed, hanging `opened` forever.
    const server = await echoServer({ alpn: "vael-quic-unlistened" });
    const session = await connect(
        server.endpoint.address,
        clientOptions({ alpn: "vael-quic-unlistened", ca: otherCa }),
    );
    // Deliberately no `session.on("error")` handler.
    await assert.rejects(session.opened, (error) => {
        assert.ok(typeof error.code === "string");
        return true;
    });
    await server.endpoint.close();
});

test("reusing an endpoint keeps per-connect TLS options", async () => {
    // Q-01: the first `connect` used to pin its ClientConfig and servername on
    // the endpoint, silently downgrading later `connectOn` calls.
    const server = await echoServer({ alpn: "vael-quic-per-connect" });
    const clientEndpoint = new QuicEndpoint();

    // The first session disables verification; that must not leak onward.
    const insecure = await clientEndpoint.connect(server.endpoint.address, {
        alpn: "vael-quic-per-connect",
        servername: "localhost",
        rejectUnauthorized: false,
    });
    insecure.on("error", () => {});
    await insecure.opened;
    await server.nextSession();

    const rejected = await clientEndpoint.connect(server.endpoint.address, {
        alpn: "vael-quic-per-connect",
        servername: "localhost",
        rejectUnauthorized: true,
        ca: otherCa,
    });
    rejected.on("error", () => {});
    await assert.rejects(rejected.opened, (error) => {
        assert.ok(typeof error.code === "string");
        return true;
    });

    // A later call with the right CA still verifies and connects, proving the
    // endpoint was not left permanently insecure.
    const secure = await clientEndpoint.connect(server.endpoint.address, {
        alpn: "vael-quic-per-connect",
        servername: "localhost",
        rejectUnauthorized: true,
        ca,
    });
    secure.on("error", () => {});
    await secure.opened;
    assert.strictEqual(secure.hostname, "localhost");

    await insecure.close();
    await secure.close();
    await server.endpoint.close();
    clientEndpoint.destroy();
});
