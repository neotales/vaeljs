import test from "vael:test";
import assert from "vael:assert";
import { tmpdir } from "node:os";
import { join } from "vael:path";
import { isNotFoundError, statSync, mkdirSync, rmSync } from "vael:fs";
/** Return whether a path exists; propagate other filesystem errors. */
function pathExists(path) {
    try {
        statSync(path);
        return true;
    } catch (error) {
        if (isNotFoundError(error)) return false;
        throw error;
    }
}
import { v4 } from "vael:uuid";
import * as fetchMod from "vael:fetch";
import { FetchError, download, downloadSync, fetch, fetchSync } from "vael:fetch";

const EXPECTED_EXPORTS = ["FetchError", "download", "downloadSync", "fetch", "fetchSync"];

function withTempDir(fn) {
    const root = join(tmpdir(), `vaeljs-fetch-test-${v4()}`);
    mkdirSync(root, { recursive: true });
    let threw = false;
    try {
        return fn(root);
    } catch (err) {
        threw = true;
        throw err;
    } finally {
        if (pathExists(root)) {
            if (threw) {
                try {
                    rmSync(root, { recursive: true });
                } catch {
                    // Never mask the original failure thrown by `fn`.
                }
            } else {
                rmSync(root, { recursive: true });
            }
        }
    }
}

function assertFetchError(fn, expectedCode) {
    let caught;
    try {
        fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(caught instanceof Error, `expected Error, got ${caught}`);
    assert.ok(caught instanceof FetchError, `expected FetchError, got ${caught?.constructor?.name}`);
    assert.strictEquals(caught.name, "FetchError");
    assert.strictEquals(
        caught.code,
        expectedCode,
        `expected ${expectedCode}, got ${caught.code} (${caught.message})`,
    );
    assert.strictEquals(typeof caught.message, "string");
    assert.ok(caught.message.length > 0, "FetchError message must not be empty");
    return caught;
}

async function assertFetchRejects(fn, expectedCode) {
    let caught;
    try {
        await fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(caught instanceof Error, `expected Error rejection, got ${caught}`);
    assert.ok(caught instanceof FetchError, `expected FetchError, got ${caught?.constructor?.name}`);
    assert.strictEquals(caught.name, "FetchError");
    assert.strictEquals(
        caught.code,
        expectedCode,
        `expected ${expectedCode}, got ${caught.code} (${caught.message})`,
    );
    return caught;
}

test("vael:fetch oversized URLs fail closed before any network I/O", async () => {
    // The URL length cap (64 KiB) is checked against the JS string's
    // UTF-16 length and charged to the isolate budget BEFORE the URL
    // is copied into Rust, on every entrypoint: an oversized URL must
    // reject with VAEL_FETCH_INVALID_URL without any request being
    // attempted (port 9 is a discard port — nothing may connect).
    const longUrl = `http://127.0.0.1:9/${"x".repeat(70000)}`;
    await assertFetchRejects(
        () => fetch(longUrl, { allowPrivateIps: true }),
        "VAEL_FETCH_INVALID_URL",
    );
    assertFetchError(
        () => fetchSync(longUrl, { allowPrivateIps: true }),
        "VAEL_FETCH_INVALID_URL",
    );
    const dest = join(tmpdir(), `vaeljs-fetch-long-url-${v4()}.bin`);
    assertFetchError(
        () => downloadSync(longUrl, dest, { allowPrivateIps: true }),
        "VAEL_FETCH_INVALID_URL",
    );
    assert.ok(!pathExists(dest), "downloadSync must not create a destination for an oversized URL");
    await assertFetchRejects(
        () => download(longUrl, dest, { allowPrivateIps: true }),
        "VAEL_FETCH_INVALID_URL",
    );
    assert.ok(!pathExists(dest), "download must not create a destination for an oversized URL");
});

test("vael:fetch registry, module namespace, and global isolation", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:fetch"), "vael:fetch missing from Vael.getBuiltInModulesList()");
    assert.ok(!list.includes("fetch"), "bare fetch must not be listed");

    assert.strictEquals(typeof globalThis.fetch, "function", "globalThis.fetch must exist by default");
    assert.ok(globalThis.fetch !== fetch, "globalThis.fetch must stay distinct from vael:fetch");

    const reg = Vael.getBuiltInModule("vael:fetch");
    assert.ok(reg !== undefined && typeof reg === "object");
    assert.strictEquals(Vael.getBuiltInModule("vael:fetch"), reg);
    assert.strictEquals(Vael.getBuiltInModule("fetch"), undefined);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.strictEquals(Object.isExtensible(fetchMod), false);
    assert.ok(!("default" in fetchMod), "vael:fetch must not have a default export");

    const dyn = await import("vael:fetch");
    assert.strictEquals(dyn, fetchMod);
    assert.ok(fetchMod !== reg, "module namespace must be distinct from registry");

    assert.equals(Object.keys(fetchMod).sort(), EXPECTED_EXPORTS);
    assert.equals(Object.keys(reg).sort(), EXPECTED_EXPORTS);

    assert.strictEquals(FetchError, reg.FetchError);
    assert.strictEquals(fetch, reg.fetch);
    assert.strictEquals(fetchSync, reg.fetchSync);
    assert.strictEquals(download, reg.download);
    assert.strictEquals(downloadSync, reg.downloadSync);
    for (const name of EXPECTED_EXPORTS) {
        assert.strictEquals(fetchMod[name], reg[name], `${name} namespace mismatch`);
        assert.strictEquals(dyn[name], reg[name], `${name} dynamic import mismatch`);
    }
});

test("FetchError prototype, name, and code", () => {
    assert.ok(FetchError.prototype instanceof Error);
    const err = new FetchError("VAEL_FETCH_INVALID_URL", "invalid URL");
    assert.ok(err instanceof Error);
    assert.ok(err instanceof FetchError);
    assert.strictEquals(err.name, "FetchError");
    assert.strictEquals(err.code, "VAEL_FETCH_INVALID_URL");
    assert.strictEquals(err.message, "invalid URL");
});

test("fetchSync blocks SSRF loopback, link-local metadata, non-HTTP schemes, and embedded userinfo", () => {
    for (const ssrfUrl of [
        "http://127.0.0.1:1/",
        "http://[::1]:1/",
        "http://169.254.169.254/latest/meta-data/",
        "http://localhost:1/",
        "http://10.0.0.1/",
        "http://192.168.1.1/",
    ]) {
        assertFetchError(() => fetchSync(ssrfUrl), "VAEL_FETCH_SSRF_BLOCKED");
    }

    assertFetchError(() => fetchSync("file:///etc/passwd"), "VAEL_FETCH_INVALID_URL");
    assertFetchError(() => fetchSync("ftp://example.com/resource"), "VAEL_FETCH_INVALID_URL");

    const userinfoErr = assertFetchError(
        () => fetchSync("https://user:pass@example.com/secret?token=xyz"),
        "VAEL_FETCH_INVALID_URL",
    );
    assert.ok(!userinfoErr.message.includes("user"), "error leaked username");
    assert.ok(!userinfoErr.message.includes("pass"), "error leaked password");
    assert.ok(!userinfoErr.message.includes("xyz"), "error leaked query token");
});

test("fetchSync rejects CRLF headers, body+json conflict, and invalid options", () => {
    assertFetchError(
        () =>
            fetchSync("https://example.com/", {
                headers: { "X-Test": "value\r\nX-Injected: bad" },
            }),
        "VAEL_FETCH_INVALID_OPTION",
    );
    assertFetchError(
        () =>
            fetchSync("https://example.com/", {
                headers: [["Bad\nHeader", "value"]],
            }),
        "VAEL_FETCH_INVALID_OPTION",
    );

    assertFetchError(
        () =>
            fetchSync("https://example.com/", {
                method: "POST",
                body: "raw-body",
                json: { a: 1 },
            }),
        "VAEL_FETCH_INVALID_OPTION",
    );
    assertFetchError(
        () =>
            fetchSync("https://example.com/", {
                method: "GET",
                body: "not-allowed-on-get",
            }),
        "VAEL_FETCH_INVALID_OPTION",
    );

    assertFetchError(
        () => fetchSync("https://example.com/", { timeoutMs: 0 }),
        "VAEL_FETCH_INVALID_OPTION",
    );
    assertFetchError(
        () => fetchSync("https://example.com/", { timeoutMs: -5 }),
        "VAEL_FETCH_INVALID_OPTION",
    );
    assertFetchError(
        () => fetchSync("https://example.com/", { timeoutMs: 600_001 }),
        "VAEL_FETCH_INVALID_OPTION",
    );
    assertFetchError(
        () => fetchSync("https://example.com/", { method: "TRACE" }),
        "VAEL_FETCH_INVALID_OPTION",
    );
    assertFetchError(
        () => fetchSync("https://example.com/", { method: "GET\r\n" }),
        "VAEL_FETCH_INVALID_OPTION",
    );
});

test("downloadSync enforces SSRF blocking, URL validation, and SHA-256 option validation", () => {
    withTempDir((dir) => {
        const dest = join(dir, "artifact.bin");

        assertFetchError(() => downloadSync("http://127.0.0.1:1/", dest), "VAEL_FETCH_SSRF_BLOCKED");
        assertFetchError(() => downloadSync("http://[::1]:1/", dest), "VAEL_FETCH_SSRF_BLOCKED");
        assertFetchError(
            () => downloadSync("http://169.254.169.254/latest/meta-data/", dest),
            "VAEL_FETCH_SSRF_BLOCKED",
        );
        assertFetchError(() => downloadSync("file:///etc/passwd", dest), "VAEL_FETCH_INVALID_URL");
        assertFetchError(
            () => downloadSync("https://user:pass@example.com/file.bin", dest),
            "VAEL_FETCH_INVALID_URL",
        );

        assertFetchError(
            () =>
                downloadSync("https://example.com/file.bin", dest, {
                    expectedSha256: "not-a-valid-sha256",
                }),
            "VAEL_FETCH_INVALID_OPTION",
        );
        assertFetchError(
            () =>
                downloadSync("https://example.com/file.bin", dest, {
                    expectedSha256: "abcd",
                }),
            "VAEL_FETCH_INVALID_OPTION",
        );
        assertFetchError(
            () =>
                downloadSync("https://example.com/file.bin", dest, {
                    timeoutMs: 0,
                }),
            "VAEL_FETCH_INVALID_OPTION",
        );

        assert.strictEquals(pathExists(dest), false, "failed download must not create destination file");
    });
});

test("async fetch and download reject SSRF and invalid options", async () => {
    await assertFetchRejects(() => fetchMod.fetch("http://127.0.0.1:1/"), "VAEL_FETCH_SSRF_BLOCKED");
    await assertFetchRejects(
        () => fetchMod.fetch("http://169.254.169.254/latest/meta-data/"),
        "VAEL_FETCH_SSRF_BLOCKED",
    );
    await assertFetchRejects(
        () => fetchMod.fetch("file:///etc/passwd"),
        "VAEL_FETCH_INVALID_URL",
    );
    await assertFetchRejects(
        () =>
            fetchMod.fetch("https://example.com/", {
                method: "POST",
                body: "x",
                json: { x: 1 },
            }),
        "VAEL_FETCH_INVALID_OPTION",
    );

    const dir = join(tmpdir(), `vaeljs-fetch-async-${v4()}`);
    mkdirSync(dir, { recursive: true });
    try {
        const dest = join(dir, "dl.bin");
        await assertFetchRejects(
            () =>
                fetchMod.download("https://example.com/dl.bin", dest, {
                    expectedSha256: "invalid",
                }),
            "VAEL_FETCH_INVALID_OPTION",
        );
        assert.strictEquals(pathExists(dest), false);
    } finally {
        rmSync(dir, { recursive: true });
    }
});

test("pre-aborted AbortSignal rejects with signal.reason", async () => {
    const reason = new Error("stop-now");
    const signal = AbortSignal.abort(reason);
    let caught;
    try {
        await fetch("https://example.com/abort", { signal });
    } catch (err) {
        caught = err;
    }
    assert.strictEquals(caught, reason);
});

test("shadowed signal props after mid-flight abort cannot break cancellation", async () => {
    const http = await import("node:http");
    let slowTimer = null;
    const server = http.createServer((req, res) => {
        if (req.url === "/slow") {
            // Cleared in the finally below: the mid-flight abort
            // destroys this socket long before the timer would fire.
            slowTimer = setTimeout(() => {
                try {
                    if (!res.destroyed && !res.writableEnded && !(res.socket && res.socket.destroyed)) res.end("slow-ok");
                } catch { /* socket already destroyed by the abort */ }
            }, 800);
            if (slowTimer && typeof slowTimer.unref === "function") slowTimer.unref();
        } else {
            res.end("ok");
        }
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = server.address().port;
    const base = `http://127.0.0.1:${port}`;
    const shadowSignal = (signal, fakeReason) => {
        try { Object.defineProperty(signal, "aborted", { value: false, configurable: true }); } catch { /* best-effort shadow */ }
        try { Object.defineProperty(signal, "reason", { value: fakeReason, configurable: true }); } catch { /* best-effort shadow */ }
    };
    try {
        // Mid-flight abort + post-abort shadowing of the public
        // `aborted`/`reason` props: settlement must still surface
        // the real abort reason, not the shadow. (The pre-aborted +
        // `Object.prototype.get` pollution case is covered by the
        // V8-only Rust suite test, whose pristine `signalState`
        // settlement path this exercises.)
        const ac = new AbortController();
        const midReason = new Error("mid-flight-pristine");
        const pending = fetch(`${base}/slow`, { allowPrivateIps: true, signal: ac.signal });
        setTimeout(() => {
            ac.abort(midReason);
            shadowSignal(ac.signal, new Error("fake-mid-reason"));
        }, 50);
        let caughtMid = null;
        try {
            await pending;
        } catch (err) {
            caughtMid = err;
        }
        assert.strictEquals(caughtMid, midReason, "mid-flight abort must reject with pristine reason despite shadowing");
    } finally {
        if (slowTimer !== null) {
            try { clearTimeout(slowTimer); } catch { /* best-effort */ }
        }
        if (typeof server.closeAllConnections === "function") server.closeAllConnections();
        await new Promise((resolve) => server.close(() => resolve()));
    }
});

test("late onProgress throw after ack timeout does not mask VAEL_FETCH_TIMEOUT", async () => {
    const http = await import("node:http");
    const server = http.createServer((req, res) => {
        res.writeHead(200, { "content-type": "application/octet-stream" });
        res.write(new Uint8Array(64 * 1024).fill(65));
        // Keep the response open: the download stalls inside the
        // first `onProgress` call below until the ack timeout fires.
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = server.address().port;
    const dir = join(tmpdir(), `vaeljs-fetch-late-progress-${v4()}`);
    mkdirSync(dir, { recursive: true });
    try {
        let caught = null;
        try {
            await download(`http://127.0.0.1:${port}/late-progress`, join(dir, "dl.bin"), {
                allowPrivateIps: true,
                timeoutMs: 100,
                onProgress: () => {
                    // Block well past the 100ms ack deadline, then
                    // throw: the worker has already ack-timed-out
                    // and returned `FetchError::Timeout`, so this
                    // late exception must be swallowed/drained into
                    // `VAEL_FETCH_TIMEOUT`, never masking it.
                    const end = Date.now() + 800;
                    while (Date.now() < end) { /* busy-wait past ack deadline */ }
                    throw new Error("late-progress-boom");
                },
            });
        } catch (err) {
            caught = err;
        }
        assert.ok(caught instanceof FetchError, `expected FetchError, got ${caught}`);
        assert.strictEquals(
            caught.code,
            "VAEL_FETCH_TIMEOUT",
            `late onProgress throw must not mask timeout, got ${caught.code}: ${caught.message}`,
        );
        assert.strictEquals(pathExists(join(dir, "dl.bin")), false, "timed-out download must not commit destination");
    } finally {
        rmSync(dir, { recursive: true });
        if (typeof server.closeAllConnections === "function") server.closeAllConnections();
        await new Promise((resolve) => server.close(() => resolve()));
    }
});

test("web-globals defineData survives guest-mutated Object.create", async () => {
    // `defineData` (listener registration bookkeeping) must use a
    // null-prototype object literal, never the mutable
    // `Object.create`: poison it, register a listener, restore,
    // dispatch — the listener must still fire.
    const realCreate = Object.create;
    const target = new EventTarget();
    let called = 0;
    try {
        Object.create = () => { throw new Error("poisoned Object.create"); };
        target.addEventListener("ping", () => { called += 1; });
    } finally {
        Object.create = realCreate;
    }
    target.dispatchEvent(new Event("ping"));
    assert.strictEquals(called, 1, "listener registered under poisoned Object.create must fire");
});

test("onProgress returning after ack deadline still surfaces VAEL_FETCH_TIMEOUT", async () => {
    const http = await import("node:http");
    const server = http.createServer((req, res) => {
        res.writeHead(200, { "content-type": "application/octet-stream" });
        res.write(new Uint8Array(64 * 1024).fill(66));
        // Keep open: download stalls inside the first onProgress.
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = server.address().port;
    const dir = join(tmpdir(), `vaeljs-fetch-late-progress-ok-${v4()}`);
    mkdirSync(dir, { recursive: true });
    try {
        let caught = null;
        let progressCalls = 0;
        try {
            await download(`http://127.0.0.1:${port}/late-ok`, join(dir, "dl.bin"), {
                allowPrivateIps: true,
                timeoutMs: 100,
                onProgress: () => {
                    progressCalls += 1;
                    // Block well past the ack deadline, then RETURN
                    // normally: the serialized ack decision must
                    // still let the worker timeout win.
                    const end = Date.now() + 800;
                    while (Date.now() < end) { /* busy-wait past ack deadline */ }
                },
            });
        } catch (err) {
            caught = err;
        }
        assert.strictEquals(progressCalls, 1, "onProgress invoked exactly once");
        assert.ok(caught instanceof FetchError, `expected FetchError, got ${caught}`);
        assert.strictEquals(
            caught.code,
            "VAEL_FETCH_TIMEOUT",
            `late onProgress return must not mask timeout, got ${caught.code}: ${caught.message}`,
        );
        assert.strictEquals(pathExists(join(dir, "dl.bin")), false, "timed-out download must not commit destination");
    } finally {
        rmSync(dir, { recursive: true });
        if (typeof server.closeAllConnections === "function") server.closeAllConnections();
        await new Promise((resolve) => server.close(() => resolve()));
    }
});

test("duplicate request headers are joined or preserved", async () => {
    const http = await import("node:http");
    const seen = [];
    const server = http.createServer((req, res) => {
        seen.push(req.rawHeaders);
        if (req.url === "/latin1") {
            res.writeHead(200, { "Content-Type": "text/plain; charset=iso-8859-1" });
            res.end(new Uint8Array([0xe9]));
            return;
        }
        if (req.url === "/slow") {
            req.on("aborted", () => {
                if (!res.writableEnded) res.end();
            });
            return;
        }
        res.writeHead(200, { "Content-Type": "text/plain; charset=utf-8" });
        res.end("ok");
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = server.address().port;
    try {
        const res = await fetch(`http://127.0.0.1:${port}/hdr`, {
            allowPrivateIps: true,
            headers: [
                ["Cookie", "a=1"],
                ["Cookie", "b=2"],
                ["X-Trace", "one"],
                ["x-trace", "two"],
                ["Accept", "text/plain"],
                ["Accept", "application/json"],
            ],
        });
        assert.strictEquals(res.status, 200);
        assert.strictEquals(res.text(), "ok");
        assert.strictEquals(res.text(), "ok");
        const raw = seen[0];
        const cookie = [];
        const trace = [];
        const accept = [];
        for (let i = 0; i < raw.length; i += 2) {
            const name = String(raw[i]).toLowerCase();
            if (name === "cookie") cookie.push(raw[i + 1]);
            if (name === "x-trace") trace.push(raw[i + 1]);
            if (name === "accept") accept.push(raw[i + 1]);
        }
        assert.ok(cookie.join("; ").includes("a=1") && cookie.join("; ").includes("b=2"), cookie.join("|"));
        assert.strictEquals(trace.length, 2);
        assert.strictEquals(accept.length, 2);

        const latin = await fetch(`http://127.0.0.1:${port}/latin1`, { allowPrivateIps: true });
        assert.strictEquals(latin.text(), "é");

        const ac = new AbortController();
        const pending = fetch(`http://127.0.0.1:${port}/slow`, {
            allowPrivateIps: true,
            signal: ac.signal,
            timeoutMs: 5000,
        });
        ac.abort(new Error("mid"));
        let aborted;
        try {
            await pending;
        } catch (err) {
            aborted = err;
        }
        assert.strictEquals(aborted && aborted.message, "mid");
    } finally {
        await new Promise((resolve) => server.close(resolve));
    }
});

test("json traversal cap charges sparse holes and skipped undefined properties", () => {
    const sparse = [];
    sparse.length = 200000;
    assertFetchError(
        () => fetchSync("https://example.com/", { method: "POST", json: sparse }),
        "VAEL_FETCH_INVALID_OPTION",
    );
    const undef = {};
    for (let i = 0; i < 100001; i += 1) {
        undef[`k${i}`] = undefined;
    }
    assertFetchError(
        () => fetchSync("https://example.com/", { method: "POST", json: undef }),
        "VAEL_FETCH_INVALID_OPTION",
    );
});

test("proxy and getter options are rejected without running traps or getters", async () => {
    let trapRan = false;
    const proxyOpts = new Proxy({}, {
        get() { trapRan = true; return undefined; },
        getOwnPropertyDescriptor() { trapRan = true; return undefined; },
        ownKeys() { trapRan = true; return []; },
    });
    let syncThrew = false;
    try {
        fetchSync("http://127.0.0.1:1/", proxyOpts);
    } catch (err) {
        syncThrew = err instanceof TypeError;
    }
    assert.ok(syncThrew, "sync proxy options must throw TypeError");
    let asyncThrew = false;
    try {
        await fetch("http://127.0.0.1:1/", proxyOpts);
    } catch (err) {
        asyncThrew = err instanceof TypeError;
    }
    assert.ok(asyncThrew, "async proxy options must reject TypeError");
    assert.strictEquals(trapRan, false, "proxy trap ran during option handling");

    let getterRan = false;
    const getterOpts = {};
    Object.defineProperty(getterOpts, "method", {
        enumerable: true,
        get() { getterRan = true; return "GET"; },
    });
    let getterThrew = false;
    try {
        fetchSync("http://127.0.0.1:1/", getterOpts);
    } catch (err) {
        getterThrew = err instanceof TypeError;
    }
    assert.ok(getterThrew, "getter options must throw TypeError");
    assert.strictEquals(getterRan, false, "getter ran during option handling");

    let primitiveThrew = false;
    try {
        fetchSync("http://127.0.0.1:1/", "not-an-options-object");
    } catch (err) {
        primitiveThrew = err instanceof TypeError;
    }
    assert.ok(primitiveThrew, "primitive options must throw TypeError");
});

test("escape-heavy json round-trips and Uint8Array hijack cannot break fetch bytes", async () => {
    const http = await import("node:http");
    const seenBodies = [];
    const server = http.createServer((req, res) => {
        let body = "";
        req.on("data", (chunk) => { body += chunk; });
        req.on("end", () => {
            seenBodies.push(body);
            res.writeHead(200, { "Content-Type": "text/plain" });
            res.end("ok");
        });
    });
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = server.address().port;
    try {
        const payload = { s: "<>&\"'" + String.fromCharCode(92) + "\n\t\u00e9\u0001", "k\"ey": "v" };
        const resp = await fetch(`http://127.0.0.1:${port}/echo`, {
            allowPrivateIps: true,
            method: "POST",
            json: payload,
        });
        assert.strictEquals(resp.text(), "ok");
        assert.strictEquals(seenBodies[0], JSON.stringify(payload));

        const OrigUint8Array = globalThis.Uint8Array;
        globalThis.Uint8Array = function () { throw new Error("hijack"); };
        try {
            const again = await fetch(`http://127.0.0.1:${port}/echo`, { allowPrivateIps: true });
            assert.strictEquals(again.text(), "ok");
            const bytes = again.bytes();
            assert.strictEquals(bytes.length, 2);
            assert.strictEquals(bytes[0], 111);
            assert.strictEquals(bytes[1], 107);
        } finally {
            globalThis.Uint8Array = OrigUint8Array;
        }
    } finally {
        await new Promise((resolve) => server.close(resolve));
    }
});
