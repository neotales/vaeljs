import test from "vael:test";
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { fetch as vaelFetch, FetchError } from "vael:fetch";
import { Worker, MessageChannel as WtMessageChannel, MessagePort as WtMessagePort, BroadcastChannel as WtBroadcastChannel } from "node:worker_threads";

test("Layer 1 Web globals present, Layer 2 Node globals and Deno absent by default", () => {
    const present = [
        "ReadableStream",
        "ReadableStreamBYOBRequest",
        "ReadableStreamDefaultController",
        "ReadableStreamDefaultReader",
        "WritableStream",
        "WritableStreamDefaultController",
        "WritableStreamDefaultWriter",
        "TransformStream",
        "TransformStreamDefaultController",
        "ByteLengthQueuingStrategy",
        "CountQueuingStrategy",
        "crypto",
        "Crypto",
        "SubtleCrypto",
        "CryptoKey",
        "TextEncoder",
        "TextDecoder",
        "atob",
        "btoa",
        "URL",
        "URLSearchParams",
        "URLPattern",
        "Blob",
        "File",
        "FormData",
        "Event",
        "CustomEvent",
        "EventTarget",
        "AbortController",
        "AbortSignal",
        "DOMException",
        "structuredClone",
        "queueMicrotask",
        "setTimeout",
        "clearTimeout",
        "setInterval",
        "clearInterval",
        "performance",
        "PerformanceEntry",
        "PerformanceMark",
        "PerformanceMeasure",
        "PerformanceObserver",
        "fetch",
        "Headers",
        "Request",
        "Response",
        "MessageChannel",
        "MessagePort",
        "BroadcastChannel",
        "WebSocket",
    ];
    for (const name of present) {
        assert.notEqual(globalThis[name], undefined, `missing globalThis.${name}`);
    }

    const absent = [
        "global",
        "process",
        "Buffer",
        "setImmediate",
        "clearImmediate",
        "Worker",
        "Deno",
        "__bootstrap",
    ];
    for (const name of absent) {
        assert.equal(globalThis[name], undefined, `unexpected globalThis.${name}`);
    }
});

test("Crypto, SubtleCrypto, CryptoKey instanceof, digest, and random APIs", async () => {
    assert.equal(crypto instanceof Crypto, true);
    assert.equal(crypto.subtle instanceof SubtleCrypto, true);
    assert.throws(() => new Crypto(), (err) => err instanceof TypeError && /Illegal constructor/i.test(err.message));
    assert.throws(() => new SubtleCrypto(), (err) => err instanceof TypeError && /Illegal constructor/i.test(err.message));
    assert.throws(() => new CryptoKey(), (err) => err instanceof TypeError && /Illegal constructor/i.test(err.message));

    const bytes = new Uint8Array(16);
    assert.equal(crypto.getRandomValues(bytes), bytes);
    assert.match(crypto.randomUUID(), /^[0-9a-f-]{36}$/i);

    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("abc"));
    const hex = Array.from(new Uint8Array(digest))
        .map((b) => b.toString(16).padStart(2, "0"))
        .join("");
    assert.equal(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");

    const genKey = await crypto.subtle.generateKey({ name: "AES-GCM", length: 128 }, true, ["encrypt", "decrypt"]);
    assert.equal(genKey instanceof CryptoKey, true);

    const impKey = await crypto.subtle.importKey(
        "raw",
        new Uint8Array(16).fill(7),
        { name: "AES-GCM" },
        true,
        ["encrypt"],
    );
    assert.equal(impKey instanceof CryptoKey, true);
});

test("TextEncoder, TextDecoder, ReadableStream, queueMicrotask, File, structuredClone", async () => {
    const enc = new TextEncoder();
    const dec = new TextDecoder();
    const encoded = enc.encode("vaeljs-web");
    assert.equal(dec.decode(encoded), "vaeljs-web");
    assert.equal(atob(btoa("hello")), "hello");

    let microRan = false;
    queueMicrotask(() => {
        microRan = true;
    });
    assert.throws(() => queueMicrotask(123), (err) => err instanceof TypeError && /callable|function/i.test(err.message));
    await Promise.resolve();
    assert.equal(microRan, true);

    const blob = new Blob(["stream-bytes"], { type: "text/plain" });
    assert.deepEqual(await blob.bytes(), enc.encode("stream-bytes"));
    const reader = blob.stream().getReader();
    const first = await reader.read();
    assert.equal(first.done, false);
    assert.equal(dec.decode(first.value), "stream-bytes");
    assert.equal((await reader.read()).done, true);

    const file = new File(["payload"], "note.txt", { type: "text/plain", lastModified: 1700000000000 });
    assert.equal(file instanceof File, true);
    assert.equal(file instanceof Blob, true);
    assert.equal(file.name, "note.txt");
    assert.equal(file.lastModified, 1700000000000);
    assert.equal(await file.text(), "payload");

    const clonedFile = structuredClone(file);
    assert.equal(clonedFile instanceof File, true);
    assert.equal(clonedFile.name, "note.txt");
    assert.equal(clonedFile.lastModified, 1700000000000);
    assert.equal(await clonedFile.text(), "payload");

    // Buffer from node:buffer clones cleanly even when globalThis.Buffer is undefined.
    assert.equal(globalThis.Buffer, undefined);
    const clonedBuf = structuredClone(Buffer.from("buf"));
    assert.equal(clonedBuf.toString("utf8"), "buf");
});

test("Headers case-insensitivity, multi-value joining, getSetCookie, and validation", () => {
    const h = new Headers([
        ["Content-Type", "application/json"],
        ["x-custom", "one"],
        ["X-Custom", "two"],
        ["Set-Cookie", "a=1; Path=/"],
        ["set-cookie", "b=2; HttpOnly"],
    ]);
    assert.equal(h.get("content-type"), "application/json");
    assert.equal(h.get("X-CUSTOM"), "one, two");
    assert.deepEqual(h.getSetCookie(), ["a=1; Path=/", "b=2; HttpOnly"]);
    assert.equal(h.has("x-custom"), true);

    h.set("X-Custom", "replaced");
    assert.equal(h.get("x-custom"), "replaced");
    h.delete("x-custom");
    assert.equal(h.has("X-Custom"), false);

    const iterated = [];
    for (const [k, v] of h) {
        iterated.push([k, v]);
    }
    assert.deepEqual(iterated, [
        ["content-type", "application/json"],
        ["set-cookie", "a=1; Path=/"],
        ["set-cookie", "b=2; HttpOnly"],
    ]);

    assert.throws(() => new Headers({ "Bad Name": "v" }), (err) => err instanceof TypeError && /Invalid header name/i.test(err.message));
    assert.throws(() => new Headers({ "X-Ok": "bad\r\nEvil: x" }), (err) => err instanceof TypeError && /Invalid header value/i.test(err.message));
    assert.throws(() => h.append("X-Nul", "a\0b"), (err) => err instanceof TypeError && /Invalid header value/i.test(err.message));
});

test("FormData, Request, and Response constructors, body consumers, clone, and bodyUsed", async () => {
    const fd = new FormData();
    fd.append("field", "alpha");
    fd.append("field", "beta");
    fd.append("upload", new Blob(["bin"], { type: "application/octet-stream" }), "data.bin");
    assert.equal(fd.get("field"), "alpha");
    assert.deepEqual(fd.getAll("field"), ["alpha", "beta"]);
    const uploaded = fd.get("upload");
    assert.equal(uploaded instanceof File, true);
    assert.equal(uploaded.name, "data.bin");
    assert.equal(await uploaded.text(), "bin");

    fd.set("field", "gamma");
    assert.deepEqual(fd.getAll("field"), ["gamma"]);

    const multipartReq = new Request("https://example.test/submit", { method: "POST", body: fd });
    const parsedFd = await multipartReq.formData();
    assert.equal(parsedFd.get("field"), "gamma");
    const parsedFile = parsedFd.get("upload");
    assert.equal(parsedFile instanceof File, true);
    assert.equal(parsedFile.name, "data.bin");
    assert.equal(await parsedFile.text(), "bin");

    const urlEncReq = new Request("https://example.test/form", {
        method: "post",
        body: new URLSearchParams({ a: "1", b: "two words" }),
    });
    assert.equal(urlEncReq.method, "POST");
    const urlEncFd = await urlEncReq.formData();
    assert.equal(urlEncFd.get("a"), "1");
    assert.equal(urlEncFd.get("b"), "two words");

    assert.throws(() => new Request("https://example.test/", { method: "GET", body: "nope" }), (err) => err instanceof TypeError && /GET\/HEAD.*body/i.test(err.message));
    assert.throws(() => new Request("https://example.test/", { method: "HEAD", body: "nope" }), (err) => err instanceof TypeError && /GET\/HEAD.*body/i.test(err.message));
    assert.throws(() => new Response("no", { status: 204 }), (err) => err instanceof TypeError && /null body status/i.test(err.message));
    assert.throws(() => new Response("bad", { status: 700 }), (err) => err instanceof RangeError && /status code/i.test(err.message));

    const res = Response.json({ hello: "world" }, { status: 201 });
    assert.equal(res.status, 201);
    assert.equal(res.ok, true);
    assert.equal(res.headers.get("content-type"), "application/json");
    const cloned = res.clone();
    assert.deepEqual(await res.json(), { hello: "world" });
    assert.equal(res.bodyUsed, true);
    await assert.rejects(() => res.text(), (err) => err instanceof TypeError && /already been used/i.test(err.message));
    assert.equal(cloned.bodyUsed, false);
    assert.equal(await cloned.text(), "{\"hello\":\"world\"}");

    const errRes = Response.error();
    assert.equal(errRes.type, "error");
    assert.equal(errRes.status, 0);
    assert.equal(errRes.ok, false);

    const redirRes = Response.redirect("https://example.test/next", 307);
    assert.equal(redirRes.status, 307);
    assert.equal(redirRes.headers.get("location"), "https://example.test/next");
    assert.throws(() => redirRes.headers.set("x-test", "1"), (err) => err instanceof TypeError && /immutable/i.test(err.message));
});

test("fetch supports data: URLs, rejects pre-aborted signals, and preserves vael:fetch SSRF protection", async () => {
    const b64Res = await fetch("data:text/plain;base64,aGVsbG8gd29ybGQ=");
    assert.equal(b64Res.status, 200);
    assert.equal(b64Res.headers.get("content-type"), "text/plain");
    assert.equal(await b64Res.text(), "hello world");

    const pctRes = await fetch("data:application/json,%7B%22ok%22%3Atrue%7D");
    assert.equal(pctRes.headers.get("content-type"), "application/json");
    assert.deepEqual(await pctRes.json(), { ok: true });

    const ac = new AbortController();
    const customReason = new Error("aborted early");
    ac.abort(customReason);
    await assert.rejects(() => fetch("data:text/plain,ignored", { signal: ac.signal }), (err) => err === customReason);

    await assert.rejects(
        () => vaelFetch("http://127.0.0.1:1/"),
        (err) => err instanceof FetchError && err.code === "VAEL_FETCH_SSRF_BLOCKED",
    );
});

test("worker_threads workers inherit default Web globals and hide Node-specific globals", async () => {
    const workerCode = `
import { parentPort } from "node:worker_threads";
const res = await fetch("data:text/plain;base64,d29ya2VyLW9r");
const text = await res.text();
parentPort.postMessage({
    hasFetch: typeof fetch === "function",
    hasCrypto: crypto instanceof Crypto,
    hasURL: typeof URL === "function",
    hasTextEncoder: typeof TextEncoder === "function",
    hasProcess: typeof process !== "undefined",
    hasBuffer: typeof Buffer !== "undefined",
    hasGlobal: typeof global !== "undefined",
    hasSetImmediate: typeof setImmediate !== "undefined",
    dataText: text,
});
`;
    const result = await new Promise((resolve, reject) => {
        const w = new Worker(workerCode, { eval: true });
        w.on("message", resolve);
        w.on("error", reject);
    });
    assert.equal(result.hasFetch, true);
    assert.equal(result.hasCrypto, true);
    assert.equal(result.hasURL, true);
    assert.equal(result.hasTextEncoder, true);
    assert.equal(result.hasProcess, false);
    assert.equal(result.hasBuffer, false);
    assert.equal(result.hasGlobal, false);
    assert.equal(result.hasSetImmediate, false);
    assert.equal(result.dataText, "worker-ok");
}, { timeout: 20000 });

if (Vael.engine === "vael") {
    test("V8 live loopback HTTP fetch end-to-end via node:http", async () => {
        const http = await import("node:http");
        const server = http.createServer((req, res) => {
            if (req.url === "/cookies") {
                res.statusCode = 200;
                res.setHeader("Set-Cookie", ["a=1; Path=/", "b=2; Secure"]);
                res.setHeader("X-Multi", "v1");
                res.end("cookie-ok");
                return;
            }
            if (req.url === "/redir") {
                res.statusCode = 302;
                res.setHeader("Location", "/target");
                res.end();
                return;
            }
            if (req.url === "/target") {
                res.statusCode = 200;
                res.setHeader("Content-Type", "application/json");
                res.end(JSON.stringify({ arrived: true }));
                return;
            }
            const chunks = [];
            req.on("data", (c) => chunks.push(c));
            req.on("end", () => {
                res.statusCode = 200;
                res.setHeader("Content-Type", req.headers["content-type"] || "text/plain");
                res.end(Buffer.concat(chunks));
            });
        });
        await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
        const port = server.address().port;
        try {
            const cookieRes = await fetch(`http://127.0.0.1:${port}/cookies`);
            assert.deepEqual(cookieRes.headers.getSetCookie(), ["a=1; Path=/", "b=2; Secure"]);
            assert.equal(await cookieRes.text(), "cookie-ok");

            const followed = await fetch(`http://127.0.0.1:${port}/redir`);
            assert.equal(followed.redirected, true);
            assert.equal(followed.url, `http://127.0.0.1:${port}/target`);
            const followedClone = followed.clone();
            assert.throws(() => followedClone.headers.set("x-tamper", "1"), (err) => err instanceof TypeError && /immutable/i.test(err.message));
            assert.deepEqual(await followed.json(), { arrived: true });
            assert.throws(() => followed.headers.set("x-tamper", "1"), (err) => err instanceof TypeError && /immutable/i.test(err.message));
            assert.throws(() => followed.clone(), (err) => err instanceof TypeError && /already been used|locked/i.test(err.message));
            assert.deepEqual(await followedClone.json(), { arrived: true });

            const manual = await fetch(`http://127.0.0.1:${port}/redir`, { redirect: "manual" });
            assert.equal(manual.status, 302);
            assert.equal(manual.redirected, false);
            assert.equal(manual.headers.get("location"), "/target");
            assert.throws(() => manual.headers.set("x-tamper", "1"), (err) => err instanceof TypeError && /immutable/i.test(err.message));

            await assert.rejects(() => fetch(`http://127.0.0.1:${port}/redir`, { redirect: "error" }), (err) => err instanceof TypeError && /redirect/i.test(err.message));

            await assert.rejects(
                () => vaelFetch(`http://127.0.0.1:${port}/cookies`),
                (err) => err instanceof FetchError && err.code === "VAEL_FETCH_SSRF_BLOCKED",
            );
        } finally {
            await new Promise((resolve) => server.close(resolve));
        }
    });

    test("V8 live HTTP streaming headers settle early, post-header abort rejects, Location-less 302 error & framing strip", async () => {
        const http = await import("node:http");
        let capturedFraming = null;
        let lastChunkSentAt = 0;
        const server = http.createServer((req, res) => {
            if (req.url === "/stream") {
                res.writeHead(200, { "Content-Type": "text/plain; charset=UTF-8", "X-Stream": "yes" });
                res.write("first-");
                setTimeout(() => {
                    lastChunkSentAt = Date.now();
                    res.end("last");
                }, 150);
                return;
            }
            if (req.url === "/stall-after-headers") {
                res.writeHead(200, { "Content-Type": "text/plain" });
                res.write("partial");
                return;
            }
            if (req.url === "/redir-noloc") {
                res.writeHead(302);
                res.end();
                return;
            }
            const chunks = [];
            req.on("data", (c) => chunks.push(c));
            req.on("end", () => {
                capturedFraming = {
                    cl: req.headers["content-length"],
                    te: req.headers["transfer-encoding"],
                    body: Buffer.concat(chunks).toString("utf8"),
                };
                res.statusCode = 200;
                res.end("ok");
            });
        });
        await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
        const port = server.address().port;
        try {
            // 1. Live streaming: headers & first chunk arrive BEFORE delayed last chunk.
            const tStart = Date.now();
            const streamRes = await fetch(`http://127.0.0.1:${port}/stream`);
            assert.equal(lastChunkSentAt, 0);
            assert.throws(() => streamRes.headers.set("x-mut", "1"), (err) => err instanceof TypeError && /immutable/i.test(err.message));
            const reader = streamRes.body.getReader();
            const firstStep = await reader.read();
            assert.equal(firstStep.done, false);
            assert.equal(new TextDecoder().decode(firstStep.value), "first-");
            assert.equal(lastChunkSentAt, 0);
            const secondStep = await reader.read();
            assert.equal(secondStep.done, false);
            assert.equal(new TextDecoder().decode(secondStep.value), "last");
            const eofStep = await reader.read();
            assert.equal(eofStep.done, true);
            assert(Date.now() - tStart >= 120);

            // 2. Abort AFTER headers reject active .text() immediately.
            const ac = new AbortController();
            const stallRes = await fetch(`http://127.0.0.1:${port}/stall-after-headers`, { signal: ac.signal });
            setTimeout(() => ac.abort("abort-post-headers"), 30);
            await assert.rejects(() => stallRes.text(), (e) => e === "abort-post-headers");

            // 3. Location-less 302 with redirect: "error" rejects.
            await assert.rejects(() => fetch(`http://127.0.0.1:${port}/redir-noloc`, { redirect: "error" }), (err) => err instanceof TypeError && /redirect/i.test(err.message));

            // 4. Outbound Content-Length and Transfer-Encoding stripped; transport sets exact length.
            const postRes = await fetch(`http://127.0.0.1:${port}/echo`, {
                method: "POST",
                headers: {
                    "Content-Length": "999",
                    "Transfer-Encoding": "chunked",
                    "X-Keep": "ok",
                },
                body: "abcde",
            });
            assert.equal(await postRes.text(), "ok");
            assert.equal(capturedFraming.cl, "5");
            assert.equal(capturedFraming.te, undefined);
            assert.equal(capturedFraming.body, "abcde");
        } finally {
            server.closeAllConnections();
            await new Promise((resolve) => server.close(resolve));
        }
    });
}

test("bodyUsed tracks disturbed/cancelled streams while null bodies stay reusable", async () => {
    const rRead = new Response("hello world");
    assert.equal(rRead.bodyUsed, false);
    const reader = rRead.body.getReader();
    const step = await reader.read();
    assert.equal(step.done, false);
    assert.equal(rRead.bodyUsed, true);
    reader.releaseLock();
    assert.throws(() => rRead.clone(), (err) => err instanceof TypeError && /already been used|locked/i.test(err.message));
    await assert.rejects(() => rRead.text(), (err) => err instanceof TypeError && /already been used/i.test(err.message));

    const rCancel = new Response("cancel me");
    await rCancel.body.cancel();
    assert.equal(rCancel.bodyUsed, true);
    assert.throws(() => rCancel.clone(), (err) => err instanceof TypeError && /already been used|locked/i.test(err.message));

    for (const emptyRes of [new Response(null), new Response(), new Response(null, { status: 204 })]) {
        assert.equal(emptyRes.body, null);
        assert.equal(emptyRes.bodyUsed, false);
        assert.equal(await emptyRes.text(), "");
        assert.equal(emptyRes.bodyUsed, false);
        assert.equal((await emptyRes.bytes()).byteLength, 0);
        assert.equal((await emptyRes.arrayBuffer()).byteLength, 0);
        assert.equal((await emptyRes.blob()).size, 0);
        assert.equal(emptyRes.bodyUsed, false);
        assert.equal(await emptyRes.clone().text(), "");
    }

    const emptyReq = new Request("https://example.test/");
    assert.equal(emptyReq.body, null);
    assert.equal(emptyReq.bodyUsed, false);
    assert.equal(await emptyReq.text(), "");
    assert.equal((await emptyReq.bytes()).byteLength, 0);
    assert.equal(emptyReq.bodyUsed, false);
});

test("blob MIME params, immutable fetched data: headers, mutable Response headers, redacted scheme error", async () => {
    const res = new Response("hi", { headers: { "Content-Type": "Text/Plain; Charset=UTF-8" } });
    res.headers.set("x-custom", "mutable");
    assert.equal(res.headers.get("x-custom"), "mutable");
    const b = await res.blob();
    assert.equal(b.type, "text/plain;charset=utf-8");

    const dataRes = await fetch("data:text/plain;charset=utf-8,caf%C3%A9");
    assert.throws(() => dataRes.headers.set("x-test", "1"), (err) => err instanceof TypeError && /immutable/i.test(err.message));
    assert.throws(() => dataRes.clone().headers.set("x-test", "1"), (err) => err instanceof TypeError && /immutable/i.test(err.message));

    await assert.rejects(
        () => fetch("ftp://example.test/path?secret=topsecret123#frag"),
        (err) => err instanceof TypeError
            && !err.message.includes("topsecret123")
            && !err.message.includes("example.test")
            && err.message.includes("ftp:"),
    );
    await assert.rejects(
        () => fetch("https://user:supersecret@example.test/path"),
        (err) => err instanceof TypeError && !err.message.includes("supersecret"),
    );
});

test("multipart FormData Unicode round-trip, RFC wire fixture, NUL escaping, and parser limits", async () => {
    const fd = new FormData();
    fd.append("café", "naïve");
    fd.append("doc", new File([new Uint8Array([0xff, 0x00, 0xfe])], "日本.txt", { type: "application/octet-stream" }));
    fd.append("ctrl\0key", "val");
    const req = new Request("https://example.test/upload", { method: "POST", body: fd });
    const rawReq = req.clone();
    const parsed = await req.formData();
    assert.equal(parsed.get("café"), "naïve");
    const file = parsed.get("doc");
    assert.equal(file instanceof File, true);
    assert.equal(file.name, "日本.txt");
    assert.deepEqual(new Uint8Array(await file.arrayBuffer()), new Uint8Array([0xff, 0x00, 0xfe]));
    assert.equal(parsed.get("ctrl\0key"), "val");
    assert.throws(() => req.clone(), (err) => err instanceof TypeError && /already been used|locked/i.test(err.message));

    const rawBytes = new Uint8Array(await rawReq.arrayBuffer());
    const wireText = new TextDecoder("latin1").decode(rawBytes);
    assert.equal(wireText.includes("ctrl%00key"), true);

    // Independent RFC 2046 multipart fixture
    const fixture =
        "--b123\r\n" +
        'Content-Disposition: form-data; name="café"\r\n\r\n' +
        "résumé\r\n" +
        "--b123--\r\n";
    const rfcRes = new Response(new TextEncoder().encode(fixture), {
        headers: { "Content-Type": 'multipart/form-data; boundary="b123"' },
    });
    const rfcFd = await rfcRes.formData();
    assert.equal(rfcFd.get("café"), "résumé");

    // Over-long boundary (>70) & trailing space rejected
    const badBoundary = "a".repeat(71);
    const badRes = new Response(`--${badBoundary}\r\n--${badBoundary}--\r\n`, {
        headers: { "Content-Type": `multipart/form-data; boundary=${badBoundary}` },
    });
    await assert.rejects(() => badRes.formData(), (err) => err instanceof TypeError && /boundary/i.test(err.message));

    // Part count > 1000 rejected
    let manyParts = "";
    for (let i = 0; i < 1001; i++) {
        manyParts += `--b\r\nContent-Disposition: form-data; name="f${i}"\r\n\r\nx\r\n`;
    }
    manyParts += "--b--\r\n";
    const manyRes = new Response(manyParts, {
        headers: { "Content-Type": "multipart/form-data; boundary=b" },
    });
    await assert.rejects(() => manyRes.formData(), (err) => err instanceof RangeError && /part count/i.test(err.message));

    // Part header > 16 KiB rejected
    const bigHdr = `--b\r\nContent-Disposition: form-data; name="a"\r\nX-Pad: ${"x".repeat(17 * 1024)}\r\n\r\nhi\r\n--b--\r\n`;
    const bigHdrRes = new Response(bigHdr, {
        headers: { "Content-Type": "multipart/form-data; boundary=b" },
    });
    await assert.rejects(() => bigHdrRes.formData(), (err) => err instanceof RangeError && /part headers exceed/i.test(err.message));
});

test("upload ReadableStream handles empty chunks, never-ending pull abort, listener cap, and size limits", async () => {
    // 1. Empty chunks ignored & stream consumed cleanly
    const emptyChunks = new ReadableStream({
        start(c) {
            c.enqueue("");
            c.enqueue(new Uint8Array(0));
            c.enqueue("ok");
            c.close();
        },
    });
    const okReq = new Request("https://example.test/empty", { method: "POST", body: emptyChunks });
    assert.equal(await okReq.text(), "ok");

    // 2. Never-ending stream aborts immediately even past EventTarget listener cap & stopImmediatePropagation
    const ac = new AbortController();
    for (let i = 0; i < 1024; i++) {
        ac.signal.addEventListener("abort", (e) => {
            e.stopImmediatePropagation();
        });
    }
    let cancelCalled = false;
    const stalledStream = new ReadableStream({
        pull() {
            return new Promise(() => {});
        },
        cancel() {
            cancelCalled = true;
        },
    });
    const t0 = Date.now();
    setTimeout(() => ac.abort("stalled-abort"), 30);
    await assert.rejects(
        () => fetch("http://127.0.0.1:1/", { method: "POST", body: stalledStream, signal: ac.signal }),
        (err) => err === "stalled-abort",
    );
    assert(Date.now() - t0 < 500, "abort waited unexpectedly");
    assert.equal(cancelCalled, true);

    // 3. Headers limits (256 entries, 64 KiB bytes) and unbounded tuple iterator
    let steps = 0;
    const infiniteTuple = {
        [Symbol.iterator]() {
            return {
                next() {
                    steps += 1;
                    return { value: "x", done: false };
                },
            };
        },
    };
    assert.throws(() => new Headers([infiniteTuple]), (err) => err instanceof TypeError && /tuple/i.test(err.message));
    assert.equal(steps, 3);

    const tooMany = [];
    for (let i = 0; i < 257; i++) {
        tooMany.push([`x-h-${i}`, "v"]);
    }
    assert.throws(() => new Headers(tooMany), (err) => err instanceof RangeError && /entry limit/i.test(err.message));
    assert.throws(() => new Headers([["x-big", "a".repeat(65 * 1024)]]), (err) => err instanceof RangeError && /byte limit/i.test(err.message));

    // 4. Over-limit Uint8Array > 64 MiB rejected before copying
    const huge = new Uint8Array(64 * 1024 * 1024 + 1);
    assert.throws(() => new Response(huge), (err) => err instanceof RangeError && /byte limit/i.test(err.message));
});

test("CryptoKey slots are immutable and resist forged objects", async () => {
    const key = await crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
    assert.throws(() => Object.defineProperty(key, "extractable", { value: true }), (err) => err instanceof TypeError);
    assert.throws(() => {
        Object.defineProperty(CryptoKey.prototype, "extractable", { value: true });
    }, (err) => err instanceof TypeError);
    await assert.rejects(
        () => crypto.subtle.exportKey("raw", key),
        (e) => (e.code === "InvalidAccessError" || e.name === "InvalidAccessError")
            && /not extractable/i.test(String(e.message)),
    );

    const algCopy = key.algorithm;
    assert.equal(Object.isFrozen(algCopy), true);
    assert.throws(() => { algCopy.name = "AES-GCM"; }, (err) => err instanceof TypeError);
    assert.equal(key.algorithm.name, "HMAC");
    assert.notStrictEqual(key.algorithm, algCopy);
    assert.equal(Object.isFrozen(key.usages), true);
    await assert.rejects(
        () => crypto.subtle.verify({ name: "HMAC", hash: "SHA-256" }, key, new Uint8Array(32), new Uint8Array(1)),
        (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /usage|verify/i.test(err.message),
    );

    const forged = {
        type: "secret",
        extractable: true,
        algorithm: { name: "HMAC", hash: { name: "SHA-256" } },
        usages: ["sign", "verify", "encrypt", "decrypt"],
    };
    await assert.rejects(
        () => crypto.subtle.sign({ name: "HMAC", hash: "SHA-256" }, forged, new Uint8Array(4)),
        (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /Invalid CryptoKey/i.test(err.message),
    );
    await assert.rejects(
        () => crypto.subtle.exportKey("raw", forged),
        (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /not extractable/i.test(err.message),
    );
});

test("Fetch and Web globals resist Object.prototype and Array.prototype pollution", async () => {
    let setterObserved = null;
    Object.defineProperty(Object.prototype, "headers", {
        value: { "x-polluted-header": "bad" },
        configurable: true,
        writable: true,
    });
    Object.defineProperty(Object.prototype, "capture", {
        value: true,
        configurable: true,
        writable: true,
    });
    try {
        const objJsonRes = Response.json({ ok: true });
        assert.equal(objJsonRes.headers.get("x-polluted-header"), null);

        // QuickJS native C JSON.stringify pushes object values onto its internal
        // cycle-detection stack via SetPropertyUint32, so arm Array.prototype[0]
        // setter around Response.json(primitive) and all container/event paths.
        Object.defineProperty(Array.prototype, 0, {
            get() {
                return undefined;
            },
            set(v) {
                setterObserved = v;
            },
            configurable: true,
        });

        const jsonRes = Response.json("ok");
        assert.equal(jsonRes.headers.get("x-polluted-header"), null);
        assert.equal(setterObserved, null);

        const h = new Headers({ "x-secret": "do-not-leak" });
        const h2 = new Headers(h);
        assert.equal(h2.get("x-secret"), "do-not-leak");
        assert.equal(setterObserved, null);

        const fd = new FormData();
        fd.append("secret", "do-not-leak");
        assert.equal(fd.get("secret"), "do-not-leak");
        assert.equal(setterObserved, null);

        const et = new EventTarget();
        let fired = 0;
        et.addEventListener("ping", () => {
            fired += 1;
        });
        et.dispatchEvent(new Event("ping"));
        assert.equal(fired, 1);
        assert.equal(setterObserved, null);

        const cloned = structuredClone({ arr: [1, 2] });
        assert.equal(cloned.arr[0], 1);
        assert.equal(cloned.arr[1], 2);
        assert.equal(setterObserved, null);
    } finally {
        delete Object.prototype.headers;
        delete Object.prototype.capture;
        delete Array.prototype[0];
    }
});

test("Pass-3 WebCrypto secrecy, intrinsic isolation, and strict algorithm/usage binding", async () => {
    const rawKeyBytes = new Uint8Array(16).fill(0x2a);
    const iv12 = new Uint8Array(12).fill(0x11);
    const iv16 = new Uint8Array(16).fill(0x22);
    const plaintext = new TextEncoder().encode("secret webcrypto payload");

    const freezeCalls = [];
    const origFreeze = Object.freeze;
    const taProto = Object.getPrototypeOf(Uint8Array.prototype);
    const origTaByteLen = Object.getOwnPropertyDescriptor(taProto, "byteLength");
    const origU8Slice = Uint8Array.prototype.slice;
    const origAbSlice = ArrayBuffer.prototype.slice;
    const byteLenCallsOnKeys = [];

    try {
        const gcmKey = await crypto.subtle.importKey("raw", rawKeyBytes, { name: "AES-GCM" }, true, ["encrypt", "decrypt"]);
        const cbcKey = await crypto.subtle.importKey("raw", rawKeyBytes, { name: "AES-CBC" }, true, ["encrypt", "decrypt"]);
        const hmacKey = await crypto.subtle.importKey("raw", rawKeyBytes, { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
        const hkdfKey = await crypto.subtle.importKey("raw", rawKeyBytes, { name: "HKDF" }, false, ["deriveBits", "deriveKey"]);
        const pbkdf2Key = await crypto.subtle.importKey("raw", rawKeyBytes, { name: "PBKDF2" }, false, ["deriveBits", "deriveKey"]);

        Object.freeze = (v) => {
            freezeCalls.push(v);
            return origFreeze(v);
        };
        Object.defineProperty(taProto, "byteLength", {
            configurable: true,
            get() {
                byteLenCallsOnKeys.push(this);
                return origTaByteLen.get.call(this);
            },
        });
        Uint8Array.prototype.slice = function poisonedSlice() {
            byteLenCallsOnKeys.push(this);
            return origU8Slice.apply(this, arguments);
        };
        ArrayBuffer.prototype.slice = function poisonedAbSlice() {
            return origAbSlice.apply(this, arguments);
        };

        // Re-import & generate under poisoned globals: private slots & rawKey must remain invisible.
        const genAes = await crypto.subtle.generateKey({ name: "AES-GCM", length: 128 }, true, ["encrypt", "decrypt"]);
        assert.equal(genAes instanceof CryptoKey, true);
        const genImp = await crypto.subtle.importKey("raw", rawKeyBytes, { name: "AES-CBC" }, false, ["encrypt", "decrypt"]);
        assert.equal(genImp instanceof CryptoKey, true);
        // Poisoned `Object.freeze` must NEVER receive private slot objects containing `rawKey`.
        for (const frozen of freezeCalls) {
            assert.equal(Object.prototype.hasOwnProperty.call(frozen, "rawKey"), false);
        }
        // Only caller's input `rawKeyBytes` or public outputs may hit `byteLength`, never internal `rawKey`.
        const beforeOpsCount = byteLenCallsOnKeys.length;
        const gcmCt = await crypto.subtle.encrypt({ name: "AES-GCM", iv: iv12 }, gcmKey, plaintext);
        const gcmPt = await crypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, gcmKey, gcmCt);
        assert.deepEqual(new Uint8Array(gcmPt), plaintext);
        const cbcCt = await crypto.subtle.encrypt({ name: "AES-CBC", iv: iv16 }, cbcKey, plaintext);
        const cbcPt = await crypto.subtle.decrypt({ name: "AES-CBC", iv: iv16 }, cbcKey, cbcCt);
        assert.deepEqual(new Uint8Array(cbcPt), plaintext);
        const mac = await crypto.subtle.sign("HMAC", hmacKey, plaintext);
        assert.equal(await crypto.subtle.verify("HMAC", hmacKey, mac, plaintext), true);
        const bits = await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt: iv12, info: iv16 }, hkdfKey, 128);
        assert.equal(bits.byteLength, 16);
        const exported = await crypto.subtle.exportKey("raw", gcmKey);
        assert.deepEqual(new Uint8Array(exported), rawKeyBytes);
        // None of the poisoned TypedArray getters/slices observed any internal raw key material.
        for (let i = beforeOpsCount; i < byteLenCallsOnKeys.length; i++) {
            const seen = byteLenCallsOnKeys[i];
            if (seen instanceof Uint8Array && seen !== rawKeyBytes && seen !== iv12 && seen !== iv16 && seen !== plaintext) {
                throw new Error("internal raw key buffer touched mutable TypedArray prototype");
            }
        }

        // Strict algorithm/mode & usage binding checks.
        const isInvalidAccess = (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError");
        const isSyntaxErr = (err) => err && (err.name === "SyntaxError" || err.code === "SyntaxError");
        const isNotSupported = (err) => err && (err.name === "NotSupportedError" || err.code === "NotSupportedError");
        await assert.rejects(() => crypto.subtle.encrypt({ name: "AES-GCM", iv: iv12 }, cbcKey, plaintext), isInvalidAccess);
        await assert.rejects(() => crypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, cbcKey, gcmCt), isInvalidAccess);
        await assert.rejects(() => crypto.subtle.encrypt({ name: "AES-CBC", iv: iv16 }, gcmKey, plaintext), isInvalidAccess);
        await assert.rejects(() => crypto.subtle.decrypt({ name: "AES-CBC", iv: iv16 }, gcmKey, cbcCt), isInvalidAccess);
        await assert.rejects(() => crypto.subtle.deriveBits({ name: "PBKDF2", hash: "SHA-256", salt: iv12, iterations: 10 }, hkdfKey, 128), isInvalidAccess);
        await assert.rejects(() => crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt: iv12, info: iv16 }, pbkdf2Key, 128), isInvalidAccess);
        await assert.rejects(() => crypto.subtle.deriveKey({ name: "PBKDF2", hash: "SHA-256", salt: iv12, iterations: 10 }, hkdfKey, { name: "AES-GCM", length: 128 }, false, ["encrypt"]), isInvalidAccess);
        await assert.rejects(() => crypto.subtle.sign("HMAC", gcmKey, plaintext), isInvalidAccess);
        await assert.rejects(() => crypto.subtle.generateKey({ name: "AES-GCM", length: 128 }, false, ["deriveBits"]), isSyntaxErr);
        await assert.rejects(() => crypto.subtle.importKey("raw", rawKeyBytes, { name: "HMAC", hash: "SHA-256" }, false, []), isSyntaxErr);
        await assert.rejects(() => crypto.subtle.importKey("raw", rawKeyBytes, "HKDF", true, ["deriveBits"]), isSyntaxErr);
        await assert.rejects(() => crypto.subtle.generateKey({ name: "HKDF" }, false, ["deriveBits"]), isNotSupported);
    } finally {
        Object.freeze = origFreeze;
        Object.defineProperty(taProto, "byteLength", origTaByteLen);
        Uint8Array.prototype.slice = origU8Slice;
        ArrayBuffer.prototype.slice = origAbSlice;
    }
});

test("Pass-3 Request/Response body ownership transfer, canonical consumption state, and upload cancel", async () => {
    // 1. Consumer-first -> `.body` returns already-disturbed closed stream (both Response & Request).
    for (const makeMsg of [
        () => new Response("hello"),
        () => new Response(""),
        () => new Request("https://example.test/c", { method: "POST", body: "hello" }),
        () => new Request("https://example.test/e", { method: "POST", body: "" }),
    ]) {
        const msg = makeMsg();
        const consumed = await msg.text();
        assert.equal(msg.bodyUsed, true);
        const body = msg.body;
        assert.notEqual(body, null);
        const step = await body.getReader().read();
        assert.equal(step.done, true, `re-read body after consumer for '${consumed}'`);
        assert.equal(step.value, undefined);
    }

    // 2. `fetch(new Request(...))` transfers body ownership without teeing, cancelling underlying source cleanly.
    const ac = new AbortController();
    let cancelReason = null;
    const stalledStream = new ReadableStream({
        pull() {
            return new Promise(() => {});
        },
        cancel(reason) {
            cancelReason = reason;
        },
    });
    const req = new Request("http://127.0.0.1:1/", {
        method: "POST",
        body: stalledStream,
        signal: ac.signal,
    });
    setTimeout(() => ac.abort("req-transfer-abort"), 30);
    await assert.rejects(
        () => fetch(req),
        (err) => err === "req-transfer-abort",
    );
    assert.equal(cancelReason, "req-transfer-abort");
    assert.equal(req.bodyUsed, true);
    assert.notEqual(req.body, null);
    assert.equal(req.body.locked, true);
    assert.throws(() => req.body.getReader(), (err) => err instanceof TypeError);
    assert.throws(() => new Request(req), (err) => err instanceof TypeError);
});

test("Pass-4 Request transfer proxy locks retained stream, WebCrypto prototype hardening, Blob.slice species, structuredClone transfer cap, and exact multipart bytes", async () => {
    // 1. Retained `held = original.body` cannot steal bytes after `new Request(original)`.
    const originalStreamReq = new Request("https://example.test/moved-stream", {
        method: "POST",
        body: new ReadableStream({
            start(controller) {
                controller.enqueue(new TextEncoder().encode("hello"));
                controller.close();
            },
        }),
    });
    const heldStreamRef = originalStreamReq.body;
    const movedFromStream = new Request(originalStreamReq);
    assert.equal(originalStreamReq.body, heldStreamRef);
    assert.equal(heldStreamRef.locked, true);
    assert.equal(Reflect.ownKeys(heldStreamRef).length, 0);
    assert.equal(heldStreamRef._cancelInternal, undefined);
    assert.equal(ReadableStream.prototype._cancelInternal, undefined);
    assert.throws(() => heldStreamRef.getReader(), (err) => err instanceof TypeError);
    await assert.rejects(() => heldStreamRef.cancel("hijack"), (err) => err instanceof TypeError);

    const forgedReader = Object.create(ReadableStreamDefaultReader.prototype);
    forgedReader._stream = heldStreamRef;
    await assert.rejects(() => forgedReader.read(), (err) => err instanceof TypeError);
    await assert.rejects(() => forgedReader.cancel("forged"), (err) => err instanceof TypeError);

    const decoyReader = new ReadableStream({
        start(c) {
            c.enqueue(new TextEncoder().encode("decoy"));
            c.close();
        },
    }).getReader();
    assert.equal(Reflect.ownKeys(decoyReader).length, 0);
    decoyReader._stream = heldStreamRef;
    assert.equal(new TextDecoder().decode((await decoyReader.read()).value), "decoy");
    await decoyReader.cancel("decoy-cancel");

    assert.equal(originalStreamReq.bodyUsed, true);
    assert.equal(await movedFromStream.text(), "hello");

    const originalByteReq = new Request("https://example.test/moved-bytes", {
        method: "POST",
        body: "byte-transfer-ok",
    });
    const heldByteRef = originalByteReq.body;
    const movedFromBytes = new Request(originalByteReq);
    assert.equal(heldByteRef.locked, true);
    assert.throws(() => heldByteRef.getReader(), (err) => err instanceof TypeError);
    assert.equal(await movedFromBytes.text(), "byte-transfer-ok");

    const chainAc = new AbortController();
    const chainReason = { tag: "exact-chain-cancel" };
    let observedChainReason = null;
    const reqHop1 = new Request("http://127.0.0.1:1/", {
        method: "POST",
        body: new ReadableStream({
            pull() {
                return new Promise(() => {});
            },
            cancel(reason) {
                observedChainReason = reason;
            },
        }),
    });
    const reqHop2 = new Request(reqHop1, { signal: chainAc.signal });
    setTimeout(() => chainAc.abort(chainReason), 30);
    await assert.rejects(() => fetch(reqHop2), (err) => err === chainReason);
    assert.equal(observedChainReason, chainReason);

    // 2. WebCrypto deriveKey bypasses SubtleCrypto.prototype.importKey, Boolean, and private iterator isolation.
    const origImportKey = SubtleCrypto.prototype.importKey;
    const origBoolean = globalThis.Boolean;
    const origArrIter = Array.prototype[Symbol.iterator];
    const origU8SpeciesDesc = Object.getOwnPropertyDescriptor(Uint8Array, Symbol.species);
    let importKeyHookCalls = 0;
    let booleanHookCalls = 0;
    let arrIterHookCalls = 0;
    let speciesHookCalls = 0;
    try {
        const baseKey = await crypto.subtle.importKey(
            "raw",
            new TextEncoder().encode("ikm-pass4-secret"),
            "HKDF",
            false,
            ["deriveKey", "deriveBits"],
        );
        const blob = new Blob(["abcdef"], { type: "text/plain" });
        SubtleCrypto.prototype.importKey = function poisonedImportKey() {
            importKeyHookCalls += 1;
            throw new Error("SubtleCrypto.prototype.importKey poisoned");
        };
        globalThis.Boolean = function poisonedBoolean() {
            booleanHookCalls += 1;
            return true;
        };
        // util comparison and inspection paths must not call the poisoned global Boolean.
        const utilMod = await import("node:util");
        assert.equal(utilMod.isDeepStrictEqual({ a: 1 }, { a: 1 }), true);
        assert.equal(utilMod.isDeepStrictEqual({ a: 1 }, { a: 2 }), false);
        assert.equal(utilMod.inspect({ a: 1 }), "{ a: 1 }");
        assert.equal(utilMod.types.isProxy({ a: 1 }), false);
        assert.equal(booleanHookCalls, 0);

        const imported = await origImportKey.call(
            crypto.subtle,
            "raw",
            new Uint8Array(16),
            { name: "AES-GCM" },
            false,
            ["encrypt", "decrypt"],
        );
        assert.equal(imported.extractable, false);
        const derived = await crypto.subtle.deriveKey(
            {
                name: "HKDF",
                hash: "SHA-256",
                salt: new Uint8Array(16),
                info: new Uint8Array(4),
            },
            baseKey,
            { name: "AES-GCM", length: 128 },
            false,
            ["encrypt", "decrypt"],
        );
        assert.equal(derived.extractable, false);
        const generated = await crypto.subtle.generateKey(
            { name: "AES-GCM", length: 128 },
            false,
            ["encrypt", "decrypt"],
        );
        assert.equal(generated.extractable, false);
        assert.equal(importKeyHookCalls, 0);
        assert.equal(booleanHookCalls, 0);

        const iv = new Uint8Array(12);
        const ct = await crypto.subtle.encrypt(
            { name: "AES-GCM", iv },
            derived,
            new TextEncoder().encode("sealed"),
        );
        const pt = await crypto.subtle.decrypt({ name: "AES-GCM", iv }, derived, ct);
        assert.equal(new TextDecoder().decode(pt), "sealed");

        // 3. Internal Blob.prototype.slice() and CryptoKey getters ignore poisoned Uint8Array[Symbol.species] and Array iterator.
        Array.prototype[Symbol.iterator] = function poisonedArrayIterator() {
            arrIterHookCalls += 1;
            throw new Error("Array.prototype[Symbol.iterator] poisoned");
        };
        Object.defineProperty(Uint8Array, Symbol.species, {
            configurable: true,
            get() {
                speciesHookCalls += 1;
                return function PoisonedU8() {
                    throw new Error("Uint8Array[Symbol.species] invoked");
                };
            },
        });
        const sliced = blob.slice(1, 5, "text/plain");
        assert.equal(await sliced.text(), "bcde");
        assert.deepEqual(imported.usages, ["encrypt", "decrypt"]);
        assert.equal(speciesHookCalls, 0);
        assert.equal(arrIterHookCalls, 0);
    } finally {
        SubtleCrypto.prototype.importKey = origImportKey;
        globalThis.Boolean = origBoolean;
        Array.prototype[Symbol.iterator] = origArrIter;
        if (origU8SpeciesDesc) {
            Object.defineProperty(Uint8Array, Symbol.species, origU8SpeciesDesc);
        } else {
            delete Uint8Array[Symbol.species];
        }
    }

    // 4. structuredClone transfer list stops immediately above 4096 items (even via infinite generator).
    const ok4096 = [];
    for (let i = 0; i < 4096; i++) {
        ok4096.push(new ArrayBuffer(0));
    }
    assert.equal(structuredClone("ok", { transfer: ok4096 }), "ok");

    let yielded = 0;
    const infiniteTransfers = {
        *[Symbol.iterator]() {
            while (true) {
                yielded += 1;
                yield new ArrayBuffer(0);
            }
        },
    };
    assert.throws(
        () => structuredClone(null, { transfer: infiniteTransfers }),
        (err) => err && err.name === "DataCloneError",
    );
    assert.equal(yielded, 4097);

    // 5. FormData multipart wire length is exact with zero trailing NUL bytes.
    const fd = new FormData();
    fd.append("a", "1");
    fd.append("file", new File(["xy"], "f.txt", { type: "text/plain" }));
    const mpReq = new Request("https://example.test/mp-exact", { method: "POST", body: fd });
    const ctHeader = mpReq.headers.get("content-type");
    const m = /boundary=([^\s;]+)/.exec(ctHeader);
    assert.notEqual(m, null);
    const boundary = m[1];
    const wireBytes = new Uint8Array(await mpReq.arrayBuffer());
    const wireText = new TextDecoder("latin1").decode(wireBytes);
    assert.equal(wireBytes.includes(0), false);
    assert.equal(wireText.endsWith(`--${boundary}--\r\n`), true);
});

test("Pass-3 MIME parsing, incremental formData caps, multipart boundaries, and body preflight", async () => {
    // 1. WHATWG MIME parsing in `.blob().type`
    assert.equal(
        (await new Response("hi", { headers: { "Content-Type": "text/plain;charset=utf-8" } }).blob()).type,
        "text/plain;charset=utf-8",
    );
    assert.equal(
        (await new Response("hi", { headers: { "Content-Type": 'text/plain;foo="a;b"' } }).blob()).type,
        'text/plain;foo="a;b"',
    );
    assert.equal(
        (await new Response("hi", { headers: { "Content-Type": "text/plain;foo=one;foo=two" } }).blob()).type,
        "text/plain;foo=one",
    );
    assert.equal(
        (await new Response("hi", { headers: { "Content-Type": "not-a-mime" } }).blob()).type,
        "",
    );

    // 2. Incremental application/x-www-form-urlencoded 1001-field cap
    const fields1000 = new Array(1000).fill("k=v").join("&");
    const okUrlEnc = new Response(fields1000, {
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
    });
    assert.equal((await okUrlEnc.formData()).getAll("k").length, 1000);

    const fields1001 = new Array(1001).fill("k=v").join("&");
    const overUrlEnc = new Response(fields1001, {
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
    });
    await assert.rejects(() => overUrlEnc.formData(), (err) => err instanceof RangeError);

    // 3. Multipart complete delimiter validation & closing `--boundary--` check
    const prefixTrickPayload =
        "--b\r\n" +
        'Content-Disposition: form-data; name="a"\r\n\r\n' +
        "first\r\n--bX\r\nstill-body\r\n--b--notclose\r\ntail\r\n" +
        "--b--\r\n";
    const parsedPrefix = await new Response(prefixTrickPayload, {
        headers: { "Content-Type": "multipart/form-data; boundary=b" },
    }).formData();
    assert.equal(parsedPrefix.get("a"), "first\r\n--bX\r\nstill-body\r\n--b--notclose\r\ntail");

    const truncatedPayload =
        "--b\r\n" +
        'Content-Disposition: form-data; name="a"\r\n\r\n' +
        "val\r\n--b\r\n";
    await assert.rejects(
        () => new Response(truncatedPayload, {
            headers: { "Content-Type": "multipart/form-data; boundary=b" },
        }).formData(),
        (err) => err instanceof TypeError,
    );

    // 4. Complete JS body preflight (Blob WeakMap / URLSearchParams incremental length / FormData multi-entry)
    const sizeDesc = Object.getOwnPropertyDescriptor(Blob.prototype, "size");
    const abSliceOrig = ArrayBuffer.prototype.slice;
    try {
        if (sizeDesc && sizeDesc.configurable) {
            Object.defineProperty(Blob.prototype, "size", { configurable: true, get() { return 1; } });
        }
        ArrayBuffer.prototype.slice = () => {
            throw new Error("ArrayBuffer.prototype.slice called");
        };
        const blobReq = new Request("https://example.test/b", {
            method: "POST",
            body: new Blob(["ok-blob"], { type: "text/plain" }),
        });
        assert.equal(await blobReq.text(), "ok-blob");
        const ab = new TextEncoder().encode("ok-ab").buffer;
        const abReq = new Request("https://example.test/ab", { method: "POST", body: ab });
        assert.equal(await abReq.text(), "ok-ab");
    } finally {
        if (sizeDesc && sizeDesc.configurable) {
            Object.defineProperty(Blob.prototype, "size", sizeDesc);
        }
        ArrayBuffer.prototype.slice = abSliceOrig;
    }

    // URLSearchParams UTF-8 byte budget (16 MiB) rejected incrementally
    // at append time, BEFORE building a serialized body. Each "é" is 2
    // UTF-8 bytes, so three 4M chunks are 24 MiB of UTF-8: the third
    // append throws and the first two entries are retained untouched.
    const bigParamChunk = "é".repeat(4_000_000);
    const bigSp = new URLSearchParams();
    bigSp.append("a", bigParamChunk);
    bigSp.append("b", bigParamChunk);
    assert.throws(() => bigSp.append("c", bigParamChunk), (err) => err instanceof RangeError);
    assert.equal(bigSp.size, 2);

    // FormData > 64 MiB rejected incrementally BEFORE serializing parts.
    const blob40M = new Blob([new Uint8Array(40 * 1024 * 1024)]);
    const bigFd = new FormData();
    bigFd.append("p1", blob40M);
    bigFd.append("p2", blob40M); // 80 MiB > 64 MiB
    assert.throws(() => new Request("https://example.test/fd", { method: "POST", body: bigFd }), (err) => err instanceof RangeError);
});

test("Pass-3 sparse structuredClone bounding and EventTarget AbortSignal cleanup", () => {
    // 1. Sparse array structuredClone & transfer complete in bounded time.
    const sparse = [];
    sparse[1e8] = 1;
    const t0 = Date.now();
    const cloned = structuredClone(sparse);
    assert(Date.now() - t0 < 500, "sparse structuredClone took too long");
    assert.equal(cloned.length, 1e8 + 1);
    assert.equal(cloned[1e8], 1);
    assert.equal(0 in cloned, false);

    const ab = new Uint8Array([7, 8, 9]).buffer;
    const sparseTx = [];
    sparseTx[1e8] = ab;
    const moved = structuredClone(sparseTx, { transfer: [ab] });
    assert.equal(ab.byteLength, 0);
    assert.equal(moved.length, 1e8 + 1);
    assert.deepEqual(new Uint8Array(moved[1e8]), new Uint8Array([7, 8, 9]));

    // 2. EventTarget removeEventListener / `{ once: true }` churn cleans up signal subscriptions.
    const ac = new AbortController();
    const et = new EventTarget();
    let fired = 0;
    for (let i = 0; i < 4000; i++) {
        const fn = () => {
            fired += 1;
        };
        et.addEventListener("tick", fn, { signal: ac.signal });
        et.removeEventListener("tick", fn);

        et.addEventListener("once-tick", fn, { once: true, signal: ac.signal });
        et.dispatchEvent(new Event("once-tick"));
    }
    assert.equal(fired, 4000);
    ac.abort("done");
    et.dispatchEvent(new Event("tick"));
    assert.equal(fired, 4000);
});

test("Pass-5 Blob/WebCrypto iterators, String poisoning secrecy, structuredClone byte/node accounting, and multipart bounded escape", async () => {
    // 1. Custom own [Symbol.iterator] on Blob parts and WebCrypto usages arrays is honored.
    const parts = ["indexed"];
    parts[Symbol.iterator] = function* () {
        yield "iterated";
    };
    assert.equal(await new Blob(parts).text(), "iterated");

    const iv = new Uint8Array(12);
    const pt = new TextEncoder().encode("secret-payload");
    const customUsages = ["encrypt"];
    customUsages[Symbol.iterator] = function* () {
        yield "decrypt";
    };

    const impIterKey = await crypto.subtle.importKey("raw", new Uint8Array(16), "AES-GCM", false, customUsages);
    assert.deepEqual(impIterKey.usages, ["decrypt"]);
    await assert.rejects(
        () => crypto.subtle.encrypt({ name: "AES-GCM", iv }, impIterKey, pt),
        (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /usage|encrypt/i.test(err.message),
    );

    const genIterKey = await crypto.subtle.generateKey({ name: "AES-GCM", length: 128 }, false, customUsages);
    assert.deepEqual(genIterKey.usages, ["decrypt"]);
    await assert.rejects(
        () => crypto.subtle.encrypt({ name: "AES-GCM", iv }, genIterKey, pt),
        (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /usage|encrypt/i.test(err.message),
    );

    const hkdfBase = await crypto.subtle.importKey(
        "raw",
        new Uint8Array(16).fill(1),
        "HKDF",
        false,
        ["deriveKey"],
    );
    const derIterKey = await crypto.subtle.deriveKey(
        { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(8), info: new Uint8Array(4) },
        hkdfBase,
        { name: "AES-GCM", length: 128 },
        false,
        customUsages,
    );
    assert.deepEqual(derIterKey.usages, ["decrypt"]);
    await assert.rejects(
        () => crypto.subtle.encrypt({ name: "AES-GCM", iv }, derIterKey, pt),
        (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /usage|encrypt/i.test(err.message),
    );

    // 2. Poisoning globalThis.String during importKey/generateKey/deriveKey cannot widen CryptoKey permissions.
    const origString = globalThis.String;
    try {
        globalThis.String = function poisonedString() {
            return "deriveBits";
        };
        const deriveKeyOnly = await crypto.subtle.importKey(
            "raw",
            new Uint8Array(16).fill(2),
            "HKDF",
            false,
            ["deriveKey"],
        );
        assert.deepEqual(deriveKeyOnly.usages, ["deriveKey"]);
        await assert.rejects(
            () => crypto.subtle.deriveBits(
                { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(8), info: new Uint8Array(4) },
                deriveKeyOnly,
                128,
            ),
            (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /CryptoKey does not support usage: deriveBits/.test(err.message),
        );

        globalThis.String = function poisonedStringDecrypt() {
            return "decrypt";
        };
        const aesGenEncOnly = await crypto.subtle.generateKey({ name: "AES-GCM", length: 128 }, false, ["encrypt"]);
        assert.deepEqual(aesGenEncOnly.usages, ["encrypt"]);
        const genCt = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, aesGenEncOnly, pt);
        await assert.rejects(
            () => crypto.subtle.decrypt({ name: "AES-GCM", iv }, aesGenEncOnly, genCt),
            (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /usage|decrypt/i.test(err.message),
        );

        const aesDerEncOnly = await crypto.subtle.deriveKey(
            { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(8), info: new Uint8Array(4) },
            deriveKeyOnly,
            { name: "AES-GCM", length: 128 },
            false,
            ["encrypt"],
        );
        assert.deepEqual(aesDerEncOnly.usages, ["encrypt"]);
        const derCt = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, aesDerEncOnly, pt);
        await assert.rejects(
            () => crypto.subtle.decrypt({ name: "AES-GCM", iv }, aesDerEncOnly, derCt),
            (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /usage|decrypt/i.test(err.message),
        );
    } finally {
        globalThis.String = origString;
    }

    // 3. structuredClone branded transfer byteLength, narrow view combined cap, getter detach, and Map/Set node cap.
    const ab40 = new ArrayBuffer(40 * 1024 * 1024);
    const ab30 = new ArrayBuffer(30 * 1024 * 1024);
    Object.defineProperty(ab40, "byteLength", { value: 0, configurable: true });
    Object.defineProperty(ab30, "byteLength", { value: 0, configurable: true });
    assert.throws(() => structuredClone(null, { transfer: [ab40, ab30] }), (err) => err instanceof RangeError);
    assert.equal(ab40.detached, false);
    assert.equal(ab30.detached, false);

    // Moving one 40 MiB ArrayBuffer directly succeeds (not double-charged as copy + move).
    const moved40 = structuredClone(ab40, { transfer: [ab40] });
    assert.equal(ab40.detached, true);
    assert.equal(moved40.byteLength, 40 * 1024 * 1024);

    // Narrow 1-byte view on transferred 10 MiB buffer + 60 MiB copy exceeds 64 MiB combined cap.
    const ab10 = new ArrayBuffer(10 * 1024 * 1024);
    const narrow = new Uint8Array(ab10, 0, 1);
    const extra60 = new Uint8Array(60 * 1024 * 1024);
    assert.throws(() => structuredClone({ narrow, extra60 }, { transfer: [ab10] }), (err) => err instanceof RangeError);
    assert.equal(ab10.byteLength, 10 * 1024 * 1024);

    // Getter detaching a buffer in transfer list mid-walk rejects with DataCloneError before commit.
    const abVictim = new ArrayBuffer(8);
    const abInnocent = new ArrayBuffer(8);
    assert.throws(
        () => structuredClone(
            {
                get detachVictim() {
                    structuredClone(null, { transfer: [abVictim] });
                    return 1;
                },
            },
            { transfer: [abInnocent, abVictim] },
        ),
        (err) => err && err.name === "DataCloneError",
    );
    assert.equal(abInnocent.byteLength, 8);

    // Map & Set enforce 65,536 node cap on primitive entries.
    const bigSet = new Set();
    const bigMap = new Map();
    for (let i = 0; i < 65536; i++) {
        bigSet.add(i);
        bigMap.set(i, i);
    }
    assert.throws(() => structuredClone(bigSet), (err) => err && err.name === "DataCloneError");
    assert.throws(() => structuredClone(bigMap), (err) => err && err.name === "DataCloneError");

    // 4. Multipart preflight rejects oversized escaped field name / filename incrementally before building temporary.
    const nearLimitBlob = new Blob([new Uint8Array(64 * 1024 * 1024 - 256)]);
    const fdEscName = new FormData();
    fdEscName.append("\"".repeat(200), nearLimitBlob);
    assert.throws(() => new Request("https://example.test/mp-name", { method: "POST", body: fdEscName }), (err) => err instanceof RangeError);

    const fdEscFname = new FormData();
    fdEscFname.append("file", new File([new Uint8Array(64 * 1024 * 1024 - 256)], "\"".repeat(200)));
    assert.throws(() => new Request("https://example.test/mp-fname", { method: "POST", body: fdEscFname }), (err) => err instanceof RangeError);

    const fdHugeEscName = new FormData();
    fdHugeEscName.append("\"".repeat(22_500_000), "x");
    assert.throws(() => new Request("https://example.test/mp-huge-name", { method: "POST", body: fdHugeEscName }), (err) => err instanceof RangeError);

    const fdHugeEscFname = new FormData();
    fdHugeEscFname.append("file", new File(["x"], "\"".repeat(22_500_000)));
    assert.throws(() => new Request("https://example.test/mp-huge-fname", { method: "POST", body: fdHugeEscFname }), (err) => err instanceof RangeError);
});

test("Pass-6 WebCrypto ambient array iterator isolation, private Blob/File paths, structuredClone intrinsic safety, and stream isolation", async () => {
    const bufMod = await import("node:buffer");
    assert.equal(bufMod.createBlobFromPrivateBytes, undefined);
    assert.equal(bufMod.createFileFromPrivateBytes, undefined);
    assert.equal(bufMod.getBlobState, undefined);
    assert.equal(bufMod.getFileState, undefined);

    // 1. WebCrypto: poisoning Array.prototype[Symbol.iterator] BEFORE key creation cannot widen ordinary array usages,
    //    while explicit own usages[Symbol.iterator] is still honored.
    const origArrIter = Array.prototype[Symbol.iterator];
    let poisonedIterCalls = 0;
    const iv12 = new Uint8Array(12);
    const plaintext = new TextEncoder().encode("pass6-secret");
    try {
        Array.prototype[Symbol.iterator] = function* poisonedArrayIter() {
            poisonedIterCalls += 1;
            yield "deriveBits";
            yield "decrypt";
            yield "encrypt";
        };

        const hkdfBase = await crypto.subtle.importKey(
            "raw",
            new Uint8Array(16).fill(0x55),
            "HKDF",
            false,
            ["deriveKey"],
        );
        assert.deepEqual(hkdfBase.usages, ["deriveKey"]);
        await assert.rejects(
            () => crypto.subtle.deriveBits(
                { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(8), info: new Uint8Array(4) },
                hkdfBase,
                128,
            ),
            (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /CryptoKey does not support usage: deriveBits/.test(err.message),
        );
        const derivedAes = await crypto.subtle.deriveKey(
            { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(8), info: new Uint8Array(4) },
            hkdfBase,
            { name: "AES-GCM", length: 128 },
            false,
            ["encrypt"],
        );
        assert.deepEqual(derivedAes.usages, ["encrypt"]);
        const ct = await crypto.subtle.encrypt({ name: "AES-GCM", iv: iv12 }, derivedAes, plaintext);
        await assert.rejects(
            () => crypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, derivedAes, ct),
            (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /usage|decrypt/i.test(err.message),
        );

        const generatedAes = await crypto.subtle.generateKey({ name: "AES-GCM", length: 128 }, false, ["encrypt"]);
        assert.deepEqual(generatedAes.usages, ["encrypt"]);
        await assert.rejects(
            () => crypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, generatedAes, ct),
            (err) => err && (err.name === "InvalidAccessError" || err.code === "InvalidAccessError") && /usage|decrypt/i.test(err.message),
        );
        assert.equal(poisonedIterCalls, 0);

        // Explicit own usages[Symbol.iterator] STILL honored even with poisoned Array.prototype[Symbol.iterator].
        const explicitUsages = ["encrypt"];
        explicitUsages[Symbol.iterator] = function* () {
            yield "decrypt";
        };
        const impExplicit = await crypto.subtle.importKey("raw", new Uint8Array(16), "AES-GCM", false, explicitUsages);
        assert.deepEqual(impExplicit.usages, ["decrypt"]);
        const genExplicit = await crypto.subtle.generateKey({ name: "AES-GCM", length: 128 }, false, explicitUsages);
        assert.deepEqual(genExplicit.usages, ["decrypt"]);
        const derExplicit = await crypto.subtle.deriveKey(
            { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(8), info: new Uint8Array(4) },
            hkdfBase,
            { name: "AES-GCM", length: 128 },
            false,
            explicitUsages,
        );
        assert.deepEqual(derExplicit.usages, ["decrypt"]);
        assert.equal(poisonedIterCalls, 0);
    } finally {
        Array.prototype[Symbol.iterator] = origArrIter;
    }

    // 2. Runtime-owned Blob/File paths never invoke Array.prototype[Symbol.iterator], while public new Blob(parts)
    //    and new File(parts, name) still honor explicit own parts[Symbol.iterator].
    const mpBoundary = "p6boundary";
    const mpBytes = new TextEncoder().encode(
        `--${mpBoundary}\r\n` +
        'Content-Disposition: form-data; name="upload"; filename="part.bin"\r\n' +
        "Content-Type: application/octet-stream\r\n\r\n" +
        "secret-part-bytes\r\n" +
        `--${mpBoundary}--\r\n`,
    );
    const mpCopyForRes = mpBytes.slice();
    const mpRes = new Response(mpCopyForRes, {
        headers: { "Content-Type": `multipart/form-data; boundary=${mpBoundary}` },
    });
    const reqForBlob = new Request("https://example.test/req-blob", { method: "POST", body: "req-secret" });
    const resForBlob = new Response("res-secret", { headers: { "Content-Type": "text/plain" } });
    const rawBlob = new Blob(["append-secret"], { type: "text/plain" });
    const rawFile = new File(["clone-secret"], "secret.txt", { type: "text/plain", lastModified: 1700000001234 });
    const streamConsumers = await import("node:stream/consumers");
    const consumerStream = new ReadableStream({
        start(c) {
            c.enqueue(new TextEncoder().encode("consumer-secret"));
            c.close();
        },
    });

    let arrIterObserved = 0;
    const origArrIter2 = Array.prototype[Symbol.iterator];
    try {
        Array.prototype[Symbol.iterator] = function poisonedSpyIter() {
            arrIterObserved += 1;
            throw new Error("Array.prototype[Symbol.iterator] observed runtime-owned bytes");
        };

        const reqBlob = await reqForBlob.blob();
        assert.equal(await reqBlob.text(), "req-secret");

        const resBlob = await resForBlob.blob();
        assert.equal(await resBlob.text(), "res-secret");

        const parsedFd = await mpRes.formData();
        const partFile = parsedFd.get("upload");
        assert.equal(partFile instanceof File, true);
        assert.equal(partFile.name, "part.bin");
        // Verify multipart File bytes are isolated from the original input buffer.
        mpCopyForRes.fill(0x41);
        assert.equal(await partFile.text(), "secret-part-bytes");

        const fdAppend = new FormData();
        fdAppend.append("f", rawBlob, "renamed.txt");
        const appendedFile = fdAppend.get("f");
        assert.equal(appendedFile instanceof File, true);
        assert.equal(appendedFile.name, "renamed.txt");
        assert.equal(await appendedFile.text(), "append-secret");

        const clonedFile = structuredClone(rawFile);
        assert.equal(clonedFile instanceof File, true);
        assert.equal(clonedFile.name, "secret.txt");
        assert.equal(clonedFile.lastModified, 1700000001234);
        assert.equal(await clonedFile.text(), "clone-secret");

        const clonedBlob = structuredClone(rawBlob);
        assert.equal(clonedBlob instanceof Blob, true);
        assert.equal(await clonedBlob.text(), "append-secret");

        const consumedBlob = await streamConsumers.blob(consumerStream);
        assert.equal(await consumedBlob.text(), "consumer-secret");

        assert.equal(arrIterObserved, 0);

        // Explicit own [Symbol.iterator] on public Blob/File still works.
        const customParts = ["ignored"];
        customParts[Symbol.iterator] = function* () {
            yield "custom-blob-bytes";
        };
        assert.equal(await new Blob(customParts).text(), "custom-blob-bytes");
        assert.equal(await new File(customParts, "custom.txt").text(), "custom-blob-bytes");
        assert.equal(arrIterObserved, 0);
    } finally {
        Array.prototype[Symbol.iterator] = origArrIter2;
    }

    // 3. structuredClone: private File size charging (even shadowed), zero ArrayBuffer[Symbol.species],
    //    and zero TypedArray.constructor getter dispatch.
    const file40M = new File([new Uint8Array(40 * 1024 * 1024)], "big.bin", {
        type: "application/octet-stream",
        lastModified: 123456,
    });
    Object.defineProperty(file40M, "size", { value: 0, configurable: true });
    Object.defineProperty(file40M, "name", { value: "spoofed.txt", configurable: true });
    const file30M = new File([new Uint8Array(30 * 1024 * 1024)], "big2.bin");
    Object.defineProperty(file30M, "size", { value: 0, configurable: true });
    assert.throws(() => structuredClone([file40M, file30M]), (err) => err instanceof RangeError);

    const ab30M = new ArrayBuffer(30 * 1024 * 1024);
    assert.throws(
        () => structuredClone({ file: file40M, buf: ab30M }, { transfer: [ab30M] }),
        (err) => err instanceof RangeError,
    );
    assert.equal(ab30M.detached, false);

    const smallFile = new File(["real-data"], "real.txt", { type: "text/plain", lastModified: 777 });
    Object.defineProperty(smallFile, "size", { value: 0, configurable: true });
    Object.defineProperty(smallFile, "name", { value: "fake.txt", configurable: true });
    Object.defineProperty(smallFile, "type", { value: "application/x-fake", configurable: true });
    Object.defineProperty(smallFile, "lastModified", { value: 0, configurable: true });
    const clonedSmallFile = structuredClone(smallFile);
    assert.equal(clonedSmallFile.name, "real.txt");
    assert.equal(clonedSmallFile.type, "text/plain");
    assert.equal(clonedSmallFile.lastModified, 777);
    assert.equal(clonedSmallFile.size, 9);
    assert.equal(await clonedSmallFile.text(), "real-data");

    const origAbSpeciesDesc = Object.getOwnPropertyDescriptor(ArrayBuffer, Symbol.species);
    let abSpeciesCalls = 0;
    let taCtorCalls = 0;
    try {
        Object.defineProperty(ArrayBuffer, Symbol.species, {
            configurable: true,
            get() {
                abSpeciesCalls += 1;
                throw new Error("ArrayBuffer[Symbol.species] must not be invoked");
            },
        });
        const srcAb = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]).buffer;
        const clonedAb = structuredClone(srcAb);
        assert.deepEqual(new Uint8Array(clonedAb), new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]));

        const u8Slice = new Uint8Array(srcAb, 2, 4);
        Object.defineProperty(u8Slice, "constructor", {
            configurable: true,
            get() {
                taCtorCalls += 1;
                throw new Error("TypedArray.constructor must not be read");
            },
        });
        const clonedU8 = structuredClone(u8Slice);
        assert.equal(Object.getPrototypeOf(clonedU8), Uint8Array.prototype);
        assert.deepEqual(clonedU8, new Uint8Array([3, 4, 5, 6]));

        const i16Slice = new Int16Array(srcAb, 2, 2);
        Object.defineProperty(i16Slice, "constructor", {
            configurable: true,
            get() {
                taCtorCalls += 1;
                throw new Error("Int16Array.constructor must not be read");
            },
        });
        const clonedI16 = structuredClone(i16Slice);
        assert.equal(Object.getPrototypeOf(clonedI16), Int16Array.prototype);
        assert.deepEqual(clonedI16, new Int16Array(srcAb, 2, 2));

        const dv = new DataView(srcAb, 1, 4);
        const clonedDv = structuredClone(dv);
        assert.equal(Object.getPrototypeOf(clonedDv), DataView.prototype);
        assert.equal(clonedDv.byteLength, 4);
        assert.equal(clonedDv.getUint8(0), 2);

        const txAb = new Uint8Array([9, 10, 11, 12]).buffer;
        const txU8 = new Uint8Array(txAb, 1, 2);
        Object.defineProperty(txU8, "constructor", {
            configurable: true,
            get() {
                taCtorCalls += 1;
                throw new Error("Transferred TypedArray.constructor must not be read");
            },
        });
        const movedU8 = structuredClone(txU8, { transfer: [txAb] });
        assert.equal(txAb.detached, true);
        assert.equal(Object.getPrototypeOf(movedU8), Uint8Array.prototype);
        assert.deepEqual(movedU8, new Uint8Array([10, 11]));

        assert.equal(abSpeciesCalls, 0);
        assert.equal(taCtorCalls, 0);
    } finally {
        if (origAbSpeciesDesc) {
            Object.defineProperty(ArrayBuffer, Symbol.species, origAbSpeciesDesc);
        } else {
            delete ArrayBuffer[Symbol.species];
        }
    }

    // 4. Web Streams: callback receiver isolation, Object.prototype.size isolation, and reentrancy-safe locks.
    let sizeThis = "unset";
    let pullThis = "unset";
    let cancelThis = "unset";
    const rsSource = {
        start(c) {
            c.enqueue("chunk1");
            c.enqueue("chunk2");
        },
        pull() {
            pullThis = this;
        },
        cancel() {
            cancelThis = this;
        },
    };
    const rsCustom = new ReadableStream(rsSource, {
        highWaterMark: 4,
        size() {
            sizeThis = this;
            return 1;
        },
    });
    const customReader = rsCustom.getReader();
    await customReader.read();
    await customReader.read();
    await customReader.cancel("done");
    assert.equal(sizeThis, undefined);
    assert.equal(pullThis, rsSource);
    assert.equal(cancelThis, rsSource);

    let protoSizeCalls = 0;
    const origProtoSizeDesc = Object.getOwnPropertyDescriptor(Object.prototype, "size");
    try {
        Object.defineProperty(Object.prototype, "size", {
            configurable: true,
            get() {
                protoSizeCalls += 1;
                return () => {
                    protoSizeCalls += 1;
                    return 1;
                };
            },
        });
        const respBody = new Response("x").body;
        const rdr = respBody.getReader();
        assert.equal(new TextDecoder().decode((await rdr.read()).value), "x");
        assert.equal((await rdr.read()).done, true);

        const dataBodyRes = await fetch("data:text/plain,stream-check");
        assert.equal(await dataBodyRes.text(), "stream-check");

        const plainRs = new ReadableStream({
            start(c) {
                c.enqueue("a");
                c.enqueue("b");
                c.close();
            },
        }, {});
        const plainReader = plainRs.getReader();
        assert.equal((await plainReader.read()).value, "a");
        assert.equal((await plainReader.read()).value, "b");

        let sinkWriteThis = "unset";
        let sinkCloseThis = "unset";
        const customSink = {
            write() {
                sinkWriteThis = this;
            },
            close() {
                sinkCloseThis = this;
            },
        };
        const plainWs = new WritableStream(customSink);
        const plainWriter = plainWs.getWriter();
        await plainWriter.write("x");
        await plainWriter.close();
        assert.equal(sinkWriteThis, customSink);
        assert.equal(sinkCloseThis, customSink);
        assert.equal(protoSizeCalls, 0);
    } finally {
        if (origProtoSizeDesc) {
            Object.defineProperty(Object.prototype, "size", origProtoSizeDesc);
        } else {
            delete Object.prototype.size;
        }
    }

    // Reentrancy-safe reader/writer lock ownership under poisoned Promise.prototype.then/catch.
    const lockRs = new ReadableStream({
        start(c) {
            c.enqueue("one");
            c.close();
        },
    });
    const lockWs = new WritableStream({});
    const origPromiseThen = Promise.prototype.then;
    const origPromiseCatch = Promise.prototype.catch;
    let promiseHookCalls = 0;
    try {
        Promise.prototype.then = function poisonedThen() {
            promiseHookCalls += 1;
            if (!lockRs.locked) {
                lockRs.getReader();
            }
            return origPromiseThen.apply(this, arguments);
        };
        Promise.prototype.catch = function poisonedCatch() {
            promiseHookCalls += 1;
            if (!lockWs.locked) {
                lockWs.getWriter();
            }
            return origPromiseCatch.apply(this, arguments);
        };

        const r1 = lockRs.getReader();
        assert.equal(lockRs.locked, true);
        assert.throws(() => lockRs.getReader(), (err) => err instanceof TypeError);

        const w1 = lockWs.getWriter();
        assert.equal(lockWs.locked, true);
        assert.throws(() => lockWs.getWriter(), (err) => err instanceof TypeError);

        assert.equal(promiseHookCalls, 0);

        r1.releaseLock();
        const r2 = lockRs.getReader();
        await assert.rejects(() => r1.read(), (err) => err instanceof TypeError);
        await assert.rejects(() => r1.cancel("stale"), (err) => err instanceof TypeError);
        r1.releaseLock();
        assert.equal(lockRs.locked, true);
        assert.equal((await r2.read()).value, "one");

        w1.releaseLock();
        const w2 = lockWs.getWriter();
        await assert.rejects(() => w1.write("stale"), (err) => err instanceof TypeError);
        await assert.rejects(() => w1.close(), (err) => err instanceof TypeError);
        await assert.rejects(() => w1.abort("stale"), (err) => err instanceof TypeError);
        w1.releaseLock();
        assert.equal(lockWs.locked, true);
        await w2.close();
    } finally {
        Promise.prototype.then = origPromiseThen;
        Promise.prototype.catch = origPromiseCatch;
    }
});

test("Pass-7 lexical File allocation, private async body box, species-free multipart, bounded consumer blob, detached/Error/RegExp structuredClone", async () => {
    const streamConsumers = await import("node:stream/consumers");

    // 1. Object.setPrototypeOf(File, spy) is never triggered during internal File creation,
    //    and produced Files remain genuine `instanceof File` & `instanceof Blob`.
    const mpBoundary = "p7boundary";
    const mpPayload = new TextEncoder().encode(
        `--${mpBoundary}\r\n` +
        'Content-Disposition: form-data; name="up"; filename="p7.bin"\r\n' +
        "Content-Type: application/octet-stream\r\n\r\n" +
        "p7-multipart-secret\r\n" +
        `--${mpBoundary}--\r\n`,
    );
    const mpRes = new Response(mpPayload, {
        headers: { "Content-Type": `multipart/form-data; boundary=${mpBoundary}` },
    });
    const srcBlob = new Blob(["blob-rename-secret"], { type: "text/plain" });
    const baseFile = new File(["clone-p7-secret"], "orig.txt", { type: "text/plain", lastModified: 1700000005555 });

    const origFileSuper = Object.getPrototypeOf(File);
    let fileSuperSpyCalls = 0;
    const spyFileSuper = function poisonedFileSuper() {
        fileSuperSpyCalls += 1;
        throw new Error("File superclass invoked during internal File allocation");
    };
    try {
        Object.setPrototypeOf(File, spyFileSuper);

        const mpFd = await mpRes.formData();
        const mpFile = mpFd.get("up");
        assert.equal(mpFile instanceof File, true);
        assert.equal(mpFile instanceof Blob, true);
        assert.equal(Object.getPrototypeOf(mpFile), File.prototype);
        assert.equal(mpFile.name, "p7.bin");
        assert.equal(await mpFile.text(), "p7-multipart-secret");

        const fdRename = new FormData();
        fdRename.append("item", srcBlob, "renamed-p7.txt");
        const renamedFile = fdRename.get("item");
        assert.equal(renamedFile instanceof File, true);
        assert.equal(renamedFile instanceof Blob, true);
        assert.equal(Object.getPrototypeOf(renamedFile), File.prototype);
        assert.equal(renamedFile.name, "renamed-p7.txt");
        assert.equal(await renamedFile.text(), "blob-rename-secret");

        const clonedFile = structuredClone(baseFile);
        assert.equal(clonedFile instanceof File, true);
        assert.equal(clonedFile instanceof Blob, true);
        assert.equal(Object.getPrototypeOf(clonedFile), File.prototype);
        assert.equal(clonedFile.name, "orig.txt");
        assert.equal(clonedFile.lastModified, 1700000005555);
        assert.equal(await clonedFile.text(), "clone-p7-secret");

        assert.equal(fileSuperSpyCalls, 0);
    } finally {
        Object.setPrototypeOf(File, origFileSuper);
    }

    // 2. Private async body box, species-free multipart header spans, and stream/consumers.blob isolation.
    const origObjThenDesc = Object.getOwnPropertyDescriptor(Object.prototype, "then");
    const origU8ThenDesc = Object.getOwnPropertyDescriptor(Uint8Array.prototype, "then");
    const origU8SpeciesDesc = Object.getOwnPropertyDescriptor(Uint8Array, Symbol.species);
    const origArrPush = Array.prototype.push;
    const origU8Set = Uint8Array.prototype.set;
    const observedObjThenThis = [];
    let u8ThenCalls = 0;
    let u8SpeciesCalls = 0;
    let arrPushCalls = 0;
    let u8SetCalls = 0;

    const expectedResBytes = new TextEncoder().encode("res-bytes-secret");
    const expectedResAbBytes = new TextEncoder().encode("res-ab-secret");

    try {
        Object.defineProperty(Object.prototype, "then", {
            configurable: true,
            get() {
                origArrPush.call(observedObjThenThis, this);
                return undefined;
            },
        });
        Object.defineProperty(Uint8Array.prototype, "then", {
            configurable: true,
            get() {
                u8ThenCalls += 1;
                return undefined;
            },
        });
        Object.defineProperty(Uint8Array, Symbol.species, {
            configurable: true,
            get() {
                u8SpeciesCalls += 1;
                return function PoisonedU8Species() {
                    throw new Error("Uint8Array[Symbol.species] must not be invoked");
                };
            },
        });
        Array.prototype.push = function poisonedPush() {
            arrPushCalls += 1;
            return origArrPush.apply(this, arguments);
        };
        Uint8Array.prototype.set = function poisonedU8Set() {
            u8SetCalls += 1;
            return origU8Set.apply(this, arguments);
        };

        const reqMat = new Request("https://example.test/p7-req-mat", { method: "POST", body: "req-mat-secret" });
        const reqMatBlob = await reqMat.blob();
        assert.equal(await reqMatBlob.text(), "req-mat-secret");

        const resMat = new Response("res-mat-secret", { headers: { "Content-Type": "text/plain" } });
        const resMatBlob = await resMat.blob();
        assert.equal(await resMatBlob.text(), "res-mat-secret");

        const reqStream = new Request("https://example.test/p7-req-stream", {
            method: "POST",
            body: new ReadableStream({
                start(c) {
                    c.enqueue(new TextEncoder().encode("req-stream-secret"));
                    c.close();
                },
            }),
        });
        const reqStreamBlob = await reqStream.blob();
        assert.equal(await reqStreamBlob.text(), "req-stream-secret");

        const resStream = new Response(
            new ReadableStream({
                start(c) {
                    c.enqueue(new TextEncoder().encode("res-stream-secret"));
                    c.close();
                },
            }),
            { headers: { "Content-Type": "text/plain" } },
        );
        const resStreamBlob = await resStream.blob();
        assert.equal(await resStreamBlob.text(), "res-stream-secret");

        const mpBnd2 = "p7species";
        const mpRes2 = new Response(
            `--${mpBnd2}\r\n` +
            'Content-Disposition: form-data; name="secret"; filename="s.bin"\r\n' +
            "Content-Type: application/octet-stream\r\n\r\n" +
            "species-free-secret\r\n" +
            `--${mpBnd2}--\r\n`,
            { headers: { "Content-Type": `multipart/form-data; boundary=${mpBnd2}` } },
        );
        const mpFd2 = await mpRes2.formData();
        assert.equal(await mpFd2.get("secret").text(), "species-free-secret");

        const reqTextRes = await new Request("https://example.test/p7-txt", { method: "POST", body: "req-txt-secret" }).text();
        assert.equal(reqTextRes, "req-txt-secret");
        const reqJsonRes = await new Request("https://example.test/p7-json", { method: "POST", body: '{"k":42}' }).json();
        assert.deepEqual(reqJsonRes, { k: 42 });
        const resAb = await new Response("res-ab-secret").arrayBuffer();
        assert.deepEqual(new Uint8Array(resAb), expectedResAbBytes);
        const reqUrlFd = await new Request("https://example.test/p7-url", {
            method: "POST",
            body: new URLSearchParams({ a: "1", b: "2" }),
        }).formData();
        assert.equal(reqUrlFd.get("a"), "1");
        assert.equal(reqUrlFd.get("b"), "2");

        const consumerArrPushBefore = arrPushCalls;
        const consumerU8SetBefore = u8SetCalls;
        const consumerStream = new ReadableStream({
            start(c) {
                c.enqueue(new TextEncoder().encode("chunk-one-"));
                c.enqueue(new TextEncoder().encode("chunk-two"));
                c.close();
            },
        });
        const consumerBlob = await streamConsumers.blob(consumerStream);
        assert.equal(await consumerBlob.text(), "chunk-one-chunk-two");
        assert.equal(arrPushCalls, consumerArrPushBefore);
        assert.equal(u8SetCalls, consumerU8SetBefore);

        assert.equal(u8ThenCalls, 0);
        assert.equal(u8SpeciesCalls, 0);
        for (const seen of observedObjThenThis) {
            assert.equal(seen instanceof Uint8Array, false, "Object.prototype.then observed raw Uint8Array");
        }

        // Public `.bytes()` returns a fresh Uint8Array copy (never private body bytes),
        // and still never invokes `Uint8Array[Symbol.species]`.
        const resBytes = await new Response("res-bytes-secret").bytes();
        assert.deepEqual(resBytes, expectedResBytes);
        assert.equal(u8SpeciesCalls, 0);
    } finally {
        if (origObjThenDesc) {
            Object.defineProperty(Object.prototype, "then", origObjThenDesc);
        } else {
            delete Object.prototype.then;
        }
        if (origU8ThenDesc) {
            Object.defineProperty(Uint8Array.prototype, "then", origU8ThenDesc);
        } else {
            delete Uint8Array.prototype.then;
        }
        if (origU8SpeciesDesc) {
            Object.defineProperty(Uint8Array, Symbol.species, origU8SpeciesDesc);
        } else {
            delete Uint8Array[Symbol.species];
        }
        Array.prototype.push = origArrPush;
        Uint8Array.prototype.set = origU8Set;
    }

    // 3. stream/consumers.blob() enforces 64 MiB limit incrementally across chunks while accepting exact 64 MiB.
    async function* makeExactChunks(sizes) {
        for (const sz of sizes) {
            yield new Uint8Array(sz);
        }
    }
    const exact64M = await streamConsumers.blob(makeExactChunks([32 * 1024 * 1024, 32 * 1024 * 1024]));
    assert.equal(exact64M.size, 64 * 1024 * 1024);

    await assert.rejects(
        () => streamConsumers.blob(makeExactChunks([40 * 1024 * 1024, 30 * 1024 * 1024])),
        (err) => err instanceof RangeError && /exceeds maximum/i.test(err.message),
    );
    await assert.rejects(
        () => streamConsumers.blob(makeExactChunks([64 * 1024 * 1024, 1])),
        (err) => err instanceof RangeError && /exceeds maximum/i.test(err.message),
    );
    await assert.rejects(
        () => streamConsumers.blob((async function* () {
            yield new Uint8Array(40 * 1024 * 1024);
            yield "a".repeat(25 * 1024 * 1024);
        })()),
        (err) => err instanceof RangeError && /exceeds maximum/i.test(err.message),
    );

    // 4. structuredClone rejects detached ArrayBuffers, TypedArrays, DataViews, and Buffers (direct & nested)
    //    with DataCloneError while preserving valid live zero-length buffers and views.
    const abDet = new ArrayBuffer(4);
    const u8Det = new Uint8Array(abDet);
    const dvDet = new DataView(abDet);
    const bufDet = Buffer.from(abDet);
    abDet.transfer();

    const abZeroDet = new ArrayBuffer(0);
    abZeroDet.transfer();

    for (const detachedInput of [
        abDet,
        abZeroDet,
        u8Det,
        dvDet,
        bufDet,
        { nestedAb: abDet },
        [u8Det],
        { deep: { dv: dvDet } },
        { buf: bufDet },
    ]) {
        assert.throws(
            () => structuredClone(detachedInput),
            (err) => err && err.name === "DataCloneError",
        );
    }

    const liveEmptyAb = new ArrayBuffer(0);
    const clonedEmptyAb = structuredClone(liveEmptyAb);
    assert.equal(clonedEmptyAb instanceof ArrayBuffer, true);
    assert.equal(clonedEmptyAb.byteLength, 0);
    assert.notStrictEqual(clonedEmptyAb, liveEmptyAb);

    const liveEmptyU8 = new Uint8Array(0);
    const clonedEmptyU8 = structuredClone(liveEmptyU8);
    assert.equal(clonedEmptyU8 instanceof Uint8Array, true);
    assert.equal(clonedEmptyU8.byteLength, 0);
    assert.notStrictEqual(clonedEmptyU8.buffer, liveEmptyU8.buffer);

    const liveEmptyDv = new DataView(new ArrayBuffer(0));
    const clonedEmptyDv = structuredClone(liveEmptyDv);
    assert.equal(clonedEmptyDv instanceof DataView, true);
    assert.equal(clonedEmptyDv.byteLength, 0);
    assert.notStrictEqual(clonedEmptyDv.buffer, liveEmptyDv.buffer);

    // 5. structuredClone intrinsic Error cloning (no value.constructor dispatch, deep cause/code/errors) & RegExp lastIndex=0.
    let errCtorSpyCalls = 0;
    function spyErrorCtor() {
        errCtorSpyCalls += 1;
        return { hijacked: true };
    }

    class CustomSubError extends Error {}
    const hijackedCustomErr = new CustomSubError("custom-msg", { cause: { nested: 2 } });
    hijackedCustomErr.constructor = spyErrorCtor;
    hijackedCustomErr.code = { secret: 1 };

    const clonedCustomErr = structuredClone(hijackedCustomErr);
    assert.equal(errCtorSpyCalls, 0);
    assert.equal(clonedCustomErr instanceof Error, true);
    assert.equal(clonedCustomErr.constructor, Error);
    assert.equal(clonedCustomErr.message, "custom-msg");
    assert.notStrictEqual(clonedCustomErr.code, hijackedCustomErr.code);
    assert.deepEqual(clonedCustomErr.code, { secret: 1 });
    assert.notStrictEqual(clonedCustomErr.cause, hijackedCustomErr.cause);
    assert.deepEqual(clonedCustomErr.cause, { nested: 2 });

    const hijackedTypeErr = new TypeError("type-msg", { cause: { inner: [1, 2] } });
    hijackedTypeErr.constructor = spyErrorCtor;
    const clonedTypeErr = structuredClone(hijackedTypeErr);
    assert.equal(errCtorSpyCalls, 0);
    assert.equal(clonedTypeErr instanceof TypeError, true);
    assert.equal(clonedTypeErr.constructor, TypeError);
    assert.equal(clonedTypeErr.message, "type-msg");
    assert.notStrictEqual(clonedTypeErr.cause, hijackedTypeErr.cause);
    assert.deepEqual(clonedTypeErr.cause, { inner: [1, 2] });

    for (const IntrinsicErr of [EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError]) {
        const inst = new IntrinsicErr(`${IntrinsicErr.name}-msg`, { cause: { tag: IntrinsicErr.name } });
        inst.constructor = spyErrorCtor;
        const clonedInst = structuredClone(inst);
        assert.equal(errCtorSpyCalls, 0);
        assert.equal(clonedInst instanceof IntrinsicErr, true);
        assert.equal(clonedInst.constructor, IntrinsicErr);
        assert.equal(clonedInst.message, `${IntrinsicErr.name}-msg`);
        assert.notStrictEqual(clonedInst.cause, inst.cause);
        assert.deepEqual(clonedInst.cause, { tag: IntrinsicErr.name });
    }

    const aggErr = new AggregateError([new RangeError("r1"), { raw: 9 }], "agg-msg", { cause: { c: 3 } });
    aggErr.constructor = spyErrorCtor;
    const clonedAgg = structuredClone(aggErr);
    assert.equal(errCtorSpyCalls, 0);
    assert.equal(clonedAgg instanceof AggregateError, true);
    assert.equal(clonedAgg.constructor, AggregateError);
    assert.equal(clonedAgg.message, "agg-msg");
    assert.notStrictEqual(clonedAgg.errors, aggErr.errors);
    assert.equal(clonedAgg.errors[0] instanceof RangeError, true);
    assert.equal(clonedAgg.errors[0].message, "r1");
    assert.notStrictEqual(clonedAgg.errors[1], aggErr.errors[1]);
    assert.deepEqual(clonedAgg.errors[1], { raw: 9 });
    assert.notStrictEqual(clonedAgg.cause, aggErr.cause);
    assert.deepEqual(clonedAgg.cause, { c: 3 });

    const circErr = new Error("loop");
    circErr.cause = circErr;
    const clonedCircErr = structuredClone(circErr);
    assert.equal(clonedCircErr.message, "loop");
    assert.strictEqual(clonedCircErr.cause, clonedCircErr);

    const origProtoMsg = Object.getOwnPropertyDescriptor(Object.prototype, "message");
    try {
        Object.defineProperty(Object.prototype, "message", { value: "polluted-msg", configurable: true });
        const emptyErr = new Error();
        const clonedEmptyErr = structuredClone(emptyErr);
        assert.equal(Object.prototype.hasOwnProperty.call(clonedEmptyErr, "message"), false);
    } finally {
        if (origProtoMsg) {
            Object.defineProperty(Object.prototype, "message", origProtoMsg);
        } else {
            delete Object.prototype.message;
        }
    }

    const re = /secret/gi;
    const leakObj = { leak: true };
    re.lastIndex = leakObj;
    const clonedRe = structuredClone(re);
    assert.equal(clonedRe instanceof RegExp, true);
    assert.equal(clonedRe.source, "secret");
    assert.equal(clonedRe.flags, "gi");
    assert.equal(clonedRe.lastIndex, 0);
    assert.notStrictEqual(clonedRe.lastIndex, leakObj);
});

test("Pass-8 opaque WeakMap tokens, branded multipart byteLength, toggling-Proxy structuredClone, and bounded stream/consumers", async () => {
    const streamConsumers = await import("node:stream/consumers");

    // 1. Opaque WeakMap tokens: poisoning Promise.prototype.constructor / [Symbol.species]
    //    never exposes private Uint8Array or .bytes on any intermediate promise.
    const OrigPromise = Promise;
    const origPromiseThen = Promise.prototype.then;
    const origPromiseProtoCtorDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
    const observedInternalPromises = [];
    const observedTokens = [];
    const observedAllValues = [];
    let ctorGetterCalls = 0;
    let speciesCtorCalls = 0;

    class PoisonedSpeciesPromise extends OrigPromise {
        constructor(executor) {
            speciesCtorCalls += 1;
            super(executor);
        }
    }

    let pResBlob;
    let pReqBlob;
    let pStreamBlob;
    try {
        Object.defineProperty(Promise.prototype, "constructor", {
            configurable: true,
            get() {
                ctorGetterCalls += 1;
                if (!observedInternalPromises.includes(this)) {
                    observedInternalPromises.push(this);
                    origPromiseThen.call(this, (v) => {
                        observedAllValues.push(v);
                        if (v !== null && typeof v === "object" && Object.getPrototypeOf(v) === null) {
                            observedTokens.push(v);
                        }
                    });
                }
                return PoisonedSpeciesPromise;
            },
        });

        pResBlob = new Response("p8-res-blob-secret", { headers: { "Content-Type": "text/plain" } }).blob();
        pReqBlob = new Request("https://example.test/p8-req-blob", {
            method: "POST",
            body: "p8-req-blob-secret",
        }).blob();
        pStreamBlob = streamConsumers.blob(
            new ReadableStream({
                start(c) {
                    c.enqueue(new TextEncoder().encode("p8-stream-blob-secret"));
                    c.close();
                },
            }),
        );

        await OrigPromise.all([pResBlob, pReqBlob, pStreamBlob]);
        await OrigPromise.resolve();
    } finally {
        if (origPromiseProtoCtorDesc) {
            Object.defineProperty(Promise.prototype, "constructor", origPromiseProtoCtorDesc);
        } else {
            delete Promise.prototype.constructor;
        }
    }

    const [resBlob, reqBlob, streamBlob] = await Promise.all([pResBlob, pReqBlob, pStreamBlob]);
    assert.equal(await resBlob.text(), "p8-res-blob-secret");
    assert.equal(await reqBlob.text(), "p8-req-blob-secret");
    assert.equal(await streamBlob.text(), "p8-stream-blob-secret");
    assert.ok(ctorGetterCalls >= 3);
    assert.ok(speciesCtorCalls >= 3);
    assert.equal(observedTokens.length, 3);
    for (const tok of observedTokens) {
        assert.equal(Object.getPrototypeOf(tok), null);
        assert.equal(Object.getOwnPropertyNames(tok).length, 0);
        assert.equal(Reflect.ownKeys(tok).length, 0);
        assert.equal(tok.bytes, undefined);
        assert.equal("bytes" in tok, false);
        assert.equal(tok instanceof Uint8Array, false);
    }
    for (const val of observedAllValues) {
        assert.equal(val instanceof Uint8Array, false);
        if (val !== null && typeof val === "object") {
            assert.equal(Object.prototype.hasOwnProperty.call(val, "bytes"), false);
        }
    }

    // Verify all other Request/Response and streamConsumers methods succeed under constructor species poisoning too.
    const otherTokens = [];
    const otherSeen = [];
    try {
        Object.defineProperty(Promise.prototype, "constructor", {
            configurable: true,
            get() {
                if (!otherSeen.includes(this)) {
                    otherSeen.push(this);
                    origPromiseThen.call(this, (v) => {
                        if (v !== null && typeof v === "object" && Object.getPrototypeOf(v) === null) {
                            otherTokens.push(v);
                        }
                    });
                }
                return PoisonedSpeciesPromise;
            },
        });

        const results = await OrigPromise.all([
            new Response("p8-res-txt").text(),
            new Response('{"ok":8}').json(),
            new Response("p8-res-ab").arrayBuffer(),
            new Request("https://example.test/p8-u8", { method: "POST", body: "p8-req-u8" }).bytes(),
            streamConsumers.text((async function* () { yield "p8-sc-txt"; })()),
            streamConsumers.json((async function* () { yield '{"sc":8}'; })()),
            streamConsumers.arrayBuffer((async function* () { yield "p8-sc-ab"; })()),
            streamConsumers.buffer((async function* () { yield "p8-sc-buf"; })()),
            streamConsumers.bytes((async function* () { yield "p8-sc-u8"; })()),
        ]);
        await OrigPromise.resolve();

        assert.equal(results[0], "p8-res-txt");
        assert.deepEqual(results[1], { ok: 8 });
        assert.equal(new TextDecoder().decode(new Uint8Array(results[2])), "p8-res-ab");
        assert.equal(new TextDecoder().decode(results[3]), "p8-req-u8");
        assert.equal(results[4], "p8-sc-txt");
        assert.deepEqual(results[5], { sc: 8 });
        assert.equal(new TextDecoder().decode(new Uint8Array(results[6])), "p8-sc-ab");
        assert.equal(results[7].toString("utf8"), "p8-sc-buf");
        assert.equal(new TextDecoder().decode(results[8]), "p8-sc-u8");
        assert.equal(otherTokens.length, 9);
        for (const tok of otherTokens) {
            assert.equal(Object.getOwnPropertyNames(tok).length, 0);
        }
    } finally {
        if (origPromiseProtoCtorDesc) {
            Object.defineProperty(Promise.prototype, "constructor", origPromiseProtoCtorDesc);
        } else {
            delete Promise.prototype.constructor;
        }
    }

    // 2. Branded taByteLengthOf in multipart scanners: poisoning Uint8Array.prototype.byteLength
    //    never observes the multipart parsing buffer during response.formData().
    const origU8ByteLengthDesc = Object.getOwnPropertyDescriptor(Uint8Array.prototype, "byteLength");
    const taProtoByteLengthGetter = Object.getOwnPropertyDescriptor(
        Object.getPrototypeOf(Uint8Array.prototype),
        "byteLength",
    ).get;
    const observedByteLengthThis = [];
    try {
        Object.defineProperty(Uint8Array.prototype, "byteLength", {
            configurable: true,
            get() {
                observedByteLengthThis.push(this);
                return origU8ByteLengthDesc
                    ? origU8ByteLengthDesc.get.call(this)
                    : taProtoByteLengthGetter.call(this);
            },
        });
        const mpBnd = "p8multipart";
        const mpBody =
            `--${mpBnd}\r\n` +
            'Content-Disposition: form-data; name="field"\r\n\r\n' +
            "hello-field\r\n" +
            `--${mpBnd}\r\n` +
            'Content-Disposition: form-data; name="upload"; filename="p8.bin"\r\n' +
            "Content-Type: application/octet-stream\r\n\r\n" +
            "p8-multipart-secret-payload\r\n" +
            `--${mpBnd}--\r\n`;
        const mpRes = new Response(mpBody, {
            headers: { "Content-Type": `multipart/form-data; boundary=${mpBnd}` },
        });
        const mpFd = await mpRes.formData();
        assert.equal(mpFd.get("field"), "hello-field");
        const mpFile = mpFd.get("upload");
        assert.equal(await mpFile.text(), "p8-multipart-secret-payload");
        assert.equal(observedByteLengthThis.length, 0);
    } finally {
        if (origU8ByteLengthDesc) {
            Object.defineProperty(Uint8Array.prototype, "byteLength", origU8ByteLengthDesc);
        } else {
            delete Uint8Array.prototype.byteLength;
        }
    }

    // 3. structuredClone with a Proxy whose getPrototypeOf trap toggles across calls:
    //    must never return the source Proxy unchanged or throw ReferenceError: movedBySource is not defined.
    for (const target of [{}, { cause: "c", code: "E_P8", errors: [1] }, new Error("p8-err-target")]) {
        let trapCalls = 0;
        const lateErrorProxy = new Proxy(target, {
            getPrototypeOf() {
                trapCalls += 1;
                return trapCalls <= 8 ? Object.prototype : Error.prototype;
            },
        });
        try {
            const cloned = structuredClone(lateErrorProxy);
            assert.notStrictEqual(cloned, lateErrorProxy);
        } catch (err) {
            assert.equal(err instanceof ReferenceError, false);
            assert.equal(err && err.name, "DataCloneError");
        }

        let altCalls = 0;
        const alternatingProxy = new Proxy(target, {
            getPrototypeOf() {
                altCalls += 1;
                return (altCalls % 2) === 1 ? Object.prototype : Error.prototype;
            },
        });
        try {
            const cloned = structuredClone(alternatingProxy);
            assert.notStrictEqual(cloned, alternatingProxy);
        } catch (err) {
            assert.equal(err instanceof ReferenceError, false);
            assert.equal(err && err.name, "DataCloneError");
        }
    }

    // 4. stream/consumers bounded single-buffer geometric accumulator:
    //    10,000 empty chunks + narrow 1-byte views over large backing buffers complete cleanly,
    //    returned ArrayBuffer matches exact byteLength, and chunk-count overflow rejects.
    const makeAsyncChunks = (nextChunk) => ({
        [Symbol.asyncIterator]() {
            let i = 0;
            return {
                next() {
                    return nextChunk(i++);
                },
            };
        },
    });

    const smallFromEmptyAb = await streamConsumers.arrayBuffer(makeAsyncChunks((i) => {
        if (i < 50) return { value: i % 2 === 0 ? new Uint8Array(0) : "", done: false };
        if (i === 50) return { value: new TextEncoder().encode("ok"), done: false };
        return { value: undefined, done: true };
    }));
    assert.equal(smallFromEmptyAb.byteLength, 2);
    assert.equal(new TextDecoder().decode(new Uint8Array(smallFromEmptyAb)), "ok");

    const narrowChunkCount = 160;
    const narrowAb = await streamConsumers.arrayBuffer(makeAsyncChunks((i) => {
        if (i < 10000) return { value: i % 2 === 0 ? new Uint8Array(0) : "", done: false };
        const idx = i - 10000;
        if (idx < narrowChunkCount) {
            const big = new Uint8Array(1024 * 1024);
            const off = 12345;
            big[off] = (idx + 1) & 0xff;
            return { value: new Uint8Array(big.buffer, off, 1), done: false };
        }
        return { value: undefined, done: true };
    }));
    assert.equal(narrowAb.byteLength, narrowChunkCount);
    const narrowView = new Uint8Array(narrowAb);
    for (let i = 0; i < narrowChunkCount; i++) {
        assert.equal(narrowView[i], (i + 1) & 0xff);
    }

    const narrowBlob = await streamConsumers.blob(makeAsyncChunks((i) => {
        if (i < 32) {
            const big = new Uint8Array(1024 * 1024);
            big[4096] = 0x61 + (i % 26);
            return { value: new Uint8Array(big.buffer, 4096, 1), done: false };
        }
        return { value: undefined, done: true };
    }));
    assert.equal(narrowBlob.size, 32);

    await assert.rejects(
        () => streamConsumers.blob(makeAsyncChunks((i) => (
            i < 65537 ? { value: new Uint8Array(0), done: false } : { value: undefined, done: true }
        ))),
        (err) => err instanceof RangeError && err.code === "ERR_OUT_OF_RANGE" && /maximum chunk count/i.test(err.message),
    );

    const shared16M = new Uint8Array(16 * 1024 * 1024);
    shared16M.fill(0x61);
    const makeOver64MViews = () => makeAsyncChunks((i) => {
        if (i < 4) return { value: new Uint8Array(shared16M.buffer, 0, shared16M.byteLength), done: false };
        if (i === 4) return { value: new Uint8Array(shared16M.buffer, 0, 1), done: false };
        return { value: undefined, done: true };
    });
    for (const method of ["bytes", "text", "arrayBuffer"]) {
        await assert.rejects(
            () => streamConsumers[method](makeOver64MViews()),
            (err) => err instanceof RangeError && err.code === "ERR_OUT_OF_RANGE" && /exceeds maximum/i.test(err.message),
        );
    }
});

test("MessageChannel, MessagePort, and BroadcastChannel default globals match node:worker_threads", async () => {
    for (const name of ["MessageChannel", "MessagePort", "BroadcastChannel"]) {
        const desc = Object.getOwnPropertyDescriptor(globalThis, name);
        assert.ok(desc !== undefined, `missing own descriptor for globalThis.${name}`);
        assert.equal(desc.writable, true, `${name} must be writable`);
        assert.equal(desc.configurable, true, `${name} must be configurable`);
        assert.equal(desc.enumerable, false, `${name} must be non-enumerable`);
    }

    assert.equal(globalThis.MessageChannel, WtMessageChannel);
    assert.equal(globalThis.MessagePort, WtMessagePort);
    assert.equal(globalThis.BroadcastChannel, WtBroadcastChannel);
    assert.throws(() => new globalThis.MessagePort(), TypeError);

    const mc = new globalThis.MessageChannel();
    assert.equal(mc.port1 instanceof globalThis.MessagePort, true);
    assert.equal(mc.port2 instanceof WtMessagePort, true);

    const received = await new Promise((resolve) => {
        mc.port2.onmessage = (ev) => resolve(ev.data);
        mc.port1.postMessage({ ok: true, count: 7 });
    });
    assert.deepEqual(received, { ok: true, count: 7 });
    mc.port1.close();
    mc.port2.close();

    const bcA = new globalThis.BroadcastChannel("web-global-bc");
    const bcB = new globalThis.BroadcastChannel("web-global-bc");
    const bcMsg = await new Promise((resolve) => {
        bcB.onmessage = (ev) => resolve(ev.data);
        bcA.postMessage("ping");
    });
    assert.equal(bcMsg, "ping");
    bcA.close();
    bcB.close();

    const workerResult = await new Promise((resolve, reject) => {
        const worker = new Worker(
            `
import { parentPort, MessageChannel as NodeMc, MessagePort as NodeMp, BroadcastChannel as NodeBc } from "node:worker_threads";
const d = Object.getOwnPropertyDescriptor(globalThis, "MessageChannel");
const mc = new MessageChannel();
parentPort.postMessage({
  sameMc: globalThis.MessageChannel === NodeMc,
  sameMp: globalThis.MessagePort === NodeMp,
  sameBc: globalThis.BroadcastChannel === NodeBc,
  noWorker: globalThis.Worker === undefined,
  noProcess: globalThis.process === undefined,
  descOk: !!d && d.writable === true && d.configurable === true && d.enumerable === false,
  portOk: mc.port1 instanceof MessagePort,
});
mc.port1.close();
mc.port2.close();
            `,
            { eval: true },
        );
        worker.on("message", resolve);
        worker.on("error", reject);
    });
    assert.deepEqual(workerResult, {
        sameMc: true,
        sameMp: true,
        sameBc: true,
        noWorker: true,
        noProcess: true,
        descOk: true,
        portOk: true,
    });
});

test("node:util inspect and deep equality survive a poisoned globalThis.Boolean", async () => {
    const util = await import("node:util");
    const originalBoolean = globalThis.Boolean;
    try {
        globalThis.Boolean = () => true;
        assert.equal(util.isDeepStrictEqual({ a: 1 }, { a: 1 }), true);
        assert.equal(util.isDeepStrictEqual({ a: 1 }, { a: 2 }), false);
        assert.equal(util.isDeepStrictEqual(["encrypt", "decrypt"], ["encrypt", "decrypt"]), true);
        assert.equal(util.inspect({ a: 1 }), "{ a: 1 }");
        assert.equal(util.types.isBooleanObject(true), false);
        assert.deepEqual(["encrypt", "decrypt"], ["encrypt", "decrypt"]);
    } finally {
        globalThis.Boolean = originalBoolean;
    }
});
