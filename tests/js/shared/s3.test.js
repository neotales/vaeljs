import test from "vael:test";
import assert from "vael:assert";
import { S3Client, S3Error } from "vael:s3";

// The mock S3 runs in a child process: synchronous client ops block the
// calling runtime's event loop, so an in-process HTTP server could never
// answer them.
import process from "node:process";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

function startMockS3() {
    const script = fileURLToPath(new URL("./fixtures/s3-mock-server.mjs", import.meta.url));
    const child = spawn(process.execPath, [script], { stdio: ["ignore", "pipe", "pipe"] });
    return new Promise((resolve, reject) => {
        let buffer = "";
        child.stdout.on("data", (chunk) => {
            buffer += chunk.toString("utf8");
            const m = /PORT (\d+)/.exec(buffer);
            if (m) {
                resolve({
                    endpoint: `http://127.0.0.1:${m[1]}`,
                    close() {
                        try { child.kill("SIGKILL"); } catch { /* already gone */ }
                    },
                });
            }
        });
        child.on("error", reject);
        child.on("exit", (code) => {
            if (code !== null && code !== 0) reject(new Error(`s3 mock server exited with ${code}`));
        });
    });
}

function makeClient(endpoint) {
    return new S3Client({
        bucket: "testbucket",
        endpoint,
        region: "us-east-1",
        accessKeyId: "AKIDEXAMPLE",
        secretAccessKey: "test-secret",
        allowInsecureHttp: true,
        allowPrivateIps: true,
    });
}

test("vael:s3 registry, identity, and frozen namespace", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:s3"), "vael:s3 missing from module list");
    const reg = Vael.getBuiltInModule("vael:s3");
    assert.ok(reg && Object.isFrozen(reg), "registry missing or unfrozen");
    const ns = await import("vael:s3");
    assert.strictEquals(ns.S3Client, S3Client);
    assert.strictEquals(reg.S3Client, S3Client);
    assert.ok(!("default" in ns), "vael:s3 must not have a default export");
});

test("vael:s3 sync and async roundtrips against a MinIO-style endpoint", async () => {
    const mock = await startMockS3();
    const { endpoint } = mock;
    try {
        const client = makeClient(endpoint);
        // Sync surface.
        client.writeSync("a/b.txt", "hello sync");
        assert.strictEquals(client.textSync("a/b.txt"), "hello sync");
        assert.strictEquals(client.bytesSync("a/b.txt").length, 10);
        assert.ok(client.existsSync("a/b.txt"));
        assert.ok(!client.existsSync("missing.txt"));
        const stat = client.statSync("a/b.txt");
        assert.strictEquals(stat.size, 10);
        assert.strictEquals(stat.key, "a/b.txt");
        client.writeSync("data.json", JSON.stringify({ n: 3 }));
        assert.strictEquals(client.jsonSync("data.json").n, 3);
        assert.strictEquals(client.file("a/b.txt").slice(0, 5).textSync(), "hello");

        // Async surface.
        await client.write("c.txt", new Uint8Array([104, 105]));
        assert.strictEquals(await client.text("c.txt"), "hi");
        assert.strictEquals(await client.file("a/b.txt").text(), "hello sync");
        const copied = await client.file("a/b.txt").copyTo("a/copy.txt");
        assert.ok(copied.etag.length > 0);
        assert.ok(client.existsSync("a/copy.txt"));
        const copy2 = client.copyObjectSync({ bucket: "testbucket", key: "c.txt" }, { bucket: "testbucket", key: "c2.txt" });
        assert.ok(copy2.etag.length > 0);

        // Stream read.
        const stream = client.file("a/b.txt").stream();
        const reader = stream.getReader();
        const chunks = [];
        for (;;) {
            const step = await reader.read();
            if (step.done) break;
            chunks.push(new TextDecoder().decode(step.value));
        }
        assert.strictEquals(chunks.join(""), "hello sync");

        // List + deleteMany (batched Content-MD5 path and sequential fallback).
        client.writeSync("a/1.txt", "1");
        client.writeSync("a/2.txt", "22");
        const page = await client.list({ prefix: "a/" });
        const listed = page.contents.map((c) => c.key);
        assert.ok(listed.includes("a/1.txt") && listed.includes("a/2.txt"), `list missed keys: ${listed}`);
        const pageSyncKeys = client.listSync({ prefix: "a/" }).contents.map((c) => c.key);
        assert.ok(pageSyncKeys.includes("a/copy.txt"));
        const del = await client.deleteMany(["a/1.txt", "a/2.txt"]);
        assert.strictEquals(del.deleted.length, 2);
        const delSeq = client.deleteManySync(["c.txt"], { sequentialFallback: true });
        assert.strictEquals(delSeq.deleted.length, 1);

        // Streaming multipart writer: buffered parts then complete.
        const writer = client.file("big.bin").writer({ partSize: 1024 });
        await writer.write(new Uint8Array(1500).fill(7));
        await writer.write("tail");
        assert.strictEquals(writer.bytesWritten, 1504);
        const written = await writer.end();
        assert.strictEquals(written.size, 1504);
        assert.strictEquals(client.bytesSync("big.bin").length, 1504);

        // AsyncDispose aborts an unfinished multipart upload.
        const w2 = client.file("aborted.bin").writer({ partSize: 1024 });
        await w2.write(new Uint8Array(1200).fill(1));
        await w2[Symbol.asyncDispose]();
        assert.ok(!client.existsSync("aborted.bin"));

        // Presign is local and path-style on custom endpoints.
        const url = client.presign("a/b.txt", { expiresIn: 600 });
        assert.ok(url.startsWith(`${endpoint}/testbucket/a/b.txt?`), `presign target: ${url}`);
        assert.ok(url.includes("X-Amz-Signature=") && url.includes("X-Amz-Expires=600"), `presign params: ${url}`);
        assert.ok(!url.includes("test-secret"), "presign leaked secret");

        client.deleteSync("a/b.txt");
        assert.ok(!client.existsSync("a/b.txt"));
        await client.delete("a/copy.txt");
        assert.ok(!(await client.exists("a/copy.txt")));
        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 error codes, SSRF fail-closed defaults, and prototype-pollution guards", async () => {
    const mock = await startMockS3();
    const { endpoint } = mock;
    try {
        const client = makeClient(endpoint);
        let notFound;
        try {
            client.textSync("nope.txt");
        } catch (e) {
            notFound = e;
        }
        assert.ok(notFound instanceof S3Error, "expected S3Error");
        assert.strictEquals(notFound.code, "VAEL_S3_NOT_FOUND");
        assert.strictEquals(notFound.s3Code, "NoSuchKey");
        assert.ok(!String(notFound.message).includes("test-secret"));

        let insecure;
        try {
            new S3Client({ bucket: "b", endpoint: "http://127.0.0.1:9000", accessKeyId: "AK", secretAccessKey: "SK" }).textSync("k");
        } catch (e) {
            insecure = e;
        }
        assert.strictEquals(insecure?.code, "VAEL_S3_INSECURE_TRANSPORT");

        let ssrf;
        try {
            new S3Client({ bucket: "b", endpoint: "https://127.0.0.1:9000", accessKeyId: "AK", secretAccessKey: "SK" }).textSync("k");
        } catch (e) {
            ssrf = e;
        }
        assert.strictEquals(ssrf?.code, "VAEL_S3_SSRF_BLOCKED");

        const evil = JSON.parse('{"__proto__": {"polluted": true}}');
        assert.throws(() => new S3Client({ bucket: "b", accessKeyId: "AK", secretAccessKey: "SK", ...evil }), TypeError);
        assert.strictEquals({}.polluted, undefined);
        assert.throws(() => new S3Client(new Proxy({}, {})), TypeError);
        client.close();
    } finally {
        mock.close();
    }
});

async function mockControl(endpoint, path, body) {
    const res = await fetch(`${endpoint}${path}`, {
        method: body === undefined ? "GET" : "POST",
        body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    return text ? JSON.parse(text) : null;
}
async function resetMock(endpoint) {
    await mockControl(endpoint, "/__reset__", {});
}
async function capturesOf(endpoint) {
    return mockControl(endpoint, "/__captures__");
}

test("vael:s3 versioned ops, preconditions, sliced composition, requestPayer", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const client = makeClient(endpoint);
        const payload = new Uint8Array(300);
        for (let i = 0; i < payload.length; i++) payload[i] = i % 251;
        client.writeSync("v.bin", payload);
        await resetMock(endpoint);

        // Chained slices compose and clamp.
        const chained = client.file("v.bin").slice(100, 200).slice(10, 20).bytesSync();
        assert.strictEquals(chained.length, 10);
        for (let i = 0; i < 10; i++) assert.strictEquals(chained[i], payload[110 + i]);
        const clamped = client.file("v.bin").slice(0, 10).slice(5, 500).bytesSync();
        assert.strictEquals(clamped.length, 5);
        for (let i = 0; i < 5; i++) assert.strictEquals(clamped[i], payload[5 + i]);

        // Empty slice returns empty bytes without any Range request.
        const beforeEmpty = (await capturesOf(endpoint)).length;
        const empty = client.file("v.bin").slice(7, 7).bytesSync();
        assert.strictEquals(empty.length, 0);
        const afterEmpty = (await capturesOf(endpoint)).length;
        assert.strictEquals(afterEmpty, beforeEmpty);

        // Versioned stat/get + read preconditions + requester-pays reach the wire.
        const st = client.statSync("v.bin", { versionId: "v-1", requestPayer: "requester" });
        assert.strictEquals(st.size, 300);
        const got = client.bytesSync("v.bin", {
            versionId: "v-2",
            ifMatch: '"etag"',
            ifModifiedSince: "Wed, 21 Oct 2015 07:28:00 GMT",
            ifUnmodifiedSince: "Wed, 21 Oct 2015 07:28:00 GMT",
            requestPayer: "requester",
        });
        assert.strictEquals(got.length, 300);
        let caps = await capturesOf(endpoint);
        const head = caps.find((c) => c.method === "HEAD");
        assert.ok(head && head.url.includes("versionId=v-1"), `HEAD versioned: ${head && head.url}`);
        assert.strictEquals(head.headers["x-amz-request-payer"], "requester");
        const getCap = caps.find((c) => c.method === "GET" && c.url.includes("v-2"));
        assert.ok(getCap, "versioned GET captured");
        assert.strictEquals(getCap.headers["if-match"], '"etag"');
        assert.strictEquals(getCap.headers["if-modified-since"], "Wed, 21 Oct 2015 07:28:00 GMT");
        assert.strictEquals(getCap.headers["if-unmodified-since"], "Wed, 21 Oct 2015 07:28:00 GMT");
        assert.strictEquals(getCap.headers["x-amz-request-payer"], "requester");

        // Versioned single delete and deleteMany (<VersionId> in XML).
        client.writeSync("dv.bin", "x");
        await resetMock(endpoint);
        client.deleteSync("dv.bin", { versionId: "v-del" });
        caps = await capturesOf(endpoint);
        const del = caps.find((c) => c.method === "DELETE");
        assert.ok(del && del.url.includes("versionId=v-del"), `DELETE versioned: ${del && del.url}`);

        client.writeSync("dm1.bin", "x");
        client.writeSync("dm2.bin", "x");
        await resetMock(endpoint);
        const delMany = client.deleteManySync(
            [{ key: "dm1.bin", versionId: "vm-1" }, "dm2.bin"],
            {},
        );
        assert.strictEquals(delMany.deleted.length, 2);
        caps = await capturesOf(endpoint);
        const batch = caps.find((c) => c.method === "POST" && c.body.includes("<VersionId>"));
        assert.ok(batch, `DeleteObjects XML carries VersionId: ${JSON.stringify(caps.map((c) => c.body))}`);
        assert.ok(batch.body.includes("<VersionId>vm-1</VersionId>"));

        // Sequential fallback forwards versionId per object.
        client.writeSync("dm3.bin", "x");
        await resetMock(endpoint);
        client.deleteManySync([{ key: "dm3.bin", versionId: "vm-seq" }], { sequentialFallback: true });
        caps = await capturesOf(endpoint);
        assert.ok(
            caps.some((c) => c.method === "DELETE" && c.url.includes("versionId=vm-seq")),
            `sequential versioned delete: ${JSON.stringify(caps.map((c) => c.url))}`,
        );

        // Control characters in versionId are rejected client-side.
        let badCode;
        try { client.bytesSync("v.bin", { versionId: "a\r\nb" }); } catch (e) { badCode = e.code; }
        assert.strictEquals(badCode, "VAEL_S3_INVALID_OPTION");
        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 multipart path, conditional complete, embedded 200 errors, abort cleanup", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const client = makeClient(endpoint);

        // Initiation goes to the OBJECT path; complete forwards conditions.
        await resetMock(endpoint);
        const w = client.file("cond.bin").writer({ partSize: 1024, ifNoneMatch: "*" });
        await w.write(new Uint8Array(1500).fill(5));
        await w.end();
        let caps = await capturesOf(endpoint);
        const init = caps.find((c) => c.method === "POST" && c.url.includes("uploads"));
        assert.ok(init, "initiation captured");
        const initUrl = new URL(init.url, endpoint);
        assert.strictEquals(initUrl.pathname, "/testbucket/cond.bin");
        assert.ok(initUrl.searchParams.has("uploads"));
        assert.ok(!initUrl.searchParams.has("key"), "key must not be a query param");
        const complete = caps.find((c) => c.method === "POST" && c.url.includes("uploadId="));
        assert.ok(complete, "complete captured");
        assert.strictEquals(complete.headers["if-none-match"], "*");

        // HTTP 200 with root <Error> on copy is VAEL_S3_SERVICE, not success.
        client.writeSync("csrc.bin", "data");
        await resetMock(endpoint);
        await mockControl(endpoint, "/__control__", { embeddedErrorCopy: true });
        let copyErr;
        try { client.copyObjectSync({ bucket: "testbucket", key: "csrc.bin" }, { bucket: "testbucket", key: "cdst.bin" }); }
        catch (e) { copyErr = e; }
        assert.ok(copyErr instanceof S3Error, "copy error type");
        assert.strictEquals(copyErr.code, "VAEL_S3_SERVICE");
        assert.strictEquals(copyErr.s3Code, "AccessDenied");
        assert.strictEquals(copyErr.requestId, "REQ-C");

        // HTTP 200 root <Error> on complete + abort cleanup.
        await mockControl(endpoint, "/__control__", { embeddedErrorCopy: false, embeddedErrorComplete: true });
        await resetMock(endpoint);
        await mockControl(endpoint, "/__control__", { embeddedErrorComplete: true });
        const w2 = client.file("cfail.bin").writer({ partSize: 1024 });
        await w2.write(new Uint8Array(1500).fill(6));
        let compErr;
        try { await w2.end(); } catch (e) { compErr = e; }
        assert.ok(compErr instanceof S3Error, "complete error type");
        assert.strictEquals(compErr.code, "VAEL_S3_SERVICE");
        assert.strictEquals(compErr.s3Code, "InternalError");
        caps = await capturesOf(endpoint);
        assert.ok(
            caps.some((c) => c.method === "DELETE" && c.url.includes("uploadId=")),
            "completion failure aborts the upload",
        );

        // Part failure aborts without masking the original error.
        await resetMock(endpoint);
        await mockControl(endpoint, "/__control__", { failPartNumber: 1 });
        const w3 = client.file("pfail.bin").writer({ partSize: 1024 });
        let partErr;
        try { await w3.write(new Uint8Array(1500).fill(7)); } catch (e) { partErr = e; }
        assert.ok(partErr instanceof S3Error, "part error type");
        assert.strictEquals(partErr.s3Code, "InternalError");
        caps = await capturesOf(endpoint);
        assert.ok(
            caps.some((c) => c.method === "DELETE" && c.url.includes("uploadId=")),
            "part failure aborts the upload",
        );
        // Dispose before completion also aborts.
        await resetMock(endpoint);
        const w4 = client.file("disp.bin").writer({ partSize: 1024 });
        await w4.write(new Uint8Array(1200).fill(1));
        await w4[Symbol.asyncDispose]();
        caps = await capturesOf(endpoint);
        assert.ok(
            caps.some((c) => c.method === "DELETE" && c.url.includes("uploadId=")),
            "asyncDispose aborts unfinished upload",
        );
        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 in-flight AbortSignal, native streaming beyond cap, reader cancel", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const client = makeClient(endpoint);
        const big = new Uint8Array(5000);
        for (let i = 0; i < big.length; i++) big[i] = i % 251;
        client.writeSync("stream.bin", big);

        // Streaming is not constrained by maxReadBytes: tiny cap, full body.
        const smallCap = new S3Client({
            bucket: "testbucket",
            endpoint,
            region: "us-east-1",
            accessKeyId: "AKIDEXAMPLE",
            secretAccessKey: "test-secret",
            allowInsecureHttp: true,
            allowPrivateIps: true,
            maxReadBytes: 16,
        });
        let capErr;
        try { smallCap.bytesSync("stream.bin"); } catch (e) { capErr = e; }
        assert.strictEquals(capErr.code, "VAEL_S3_BODY_TOO_LARGE");
        const reader = smallCap.file("stream.bin").stream().getReader();
        let total = 0;
        const got = [];
        for (;;) {
            const step = await reader.read();
            if (step.done) break;
            got.push(step.value);
            total += step.value.length;
        }
        assert.strictEquals(total, 5000);
        smallCap.close();

        // In-flight abort of a slow-drip download.
        await mockControl(endpoint, "/__control__", { drip: true });
        const controller = new AbortController();
        const started = Date.now();
        const pending = client.bytes("slow.bin", { signal: controller.signal });
        setTimeout(() => controller.abort(), 150);
        let abortErr;
        try { await pending; } catch (e) { abortErr = e; }
        assert.ok(abortErr instanceof S3Error, "abort error type");
        assert.strictEquals(abortErr.code, "VAEL_S3_ABORTED");
        assert.ok(Date.now() - started < 4000, "abort settled promptly");

        // reader.cancel() drops the native stream immediately.
        const r2 = client.file("slow.bin").stream().getReader();
        const first = await r2.read();
        assert.ok(!first.done);
        await r2.cancel();
        const after = await r2.read();
        assert.ok(after.done);
        await mockControl(endpoint, "/__control__", { drip: false });
        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 refreshing credential providers (sync, async, caching, Promise-in-sync)", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const base = {
            bucket: "testbucket",
            endpoint,
            region: "us-east-1",
            allowInsecureHttp: true,
            allowPrivateIps: true,
        };
        client0: {
            // Sync provider works with sync methods.
            const syncClient = new S3Client({
                ...base,
                credentials: () => ({
                    accessKeyId: "AKIDEXAMPLE",
                    secretAccessKey: "test-secret",
                }),
            });
            syncClient.writeSync("cred.bin", "via-sync-provider");
            assert.strictEquals(syncClient.textSync("cred.bin"), "via-sync-provider");
            syncClient.close();
        }
        // Async provider with future expiry is cached across calls.
        let calls = 0;
        const cached = new S3Client({
            ...base,
            credentials: async () => {
                calls += 1;
                return {
                    accessKeyId: "AKIDEXAMPLE",
                    secretAccessKey: "test-secret",
                    expiresAt: Date.now() + 3600000,
                };
            },
        });
        assert.strictEquals(await cached.text("cred.bin"), "via-sync-provider");
        assert.strictEquals(await cached.text("cred.bin"), "via-sync-provider");
        assert.strictEquals(calls, 1);
        cached.close();
        // Expired provider is re-invoked (refresh).
        let calls2 = 0;
        const refreshing = new S3Client({
            ...base,
            credentials: async () => {
                calls2 += 1;
                return {
                    accessKeyId: "AKIDEXAMPLE",
                    secretAccessKey: "test-secret",
                    expiresAt: Date.now() - 1000,
                };
            },
        });
        await refreshing.text("cred.bin");
        await refreshing.text("cred.bin");
        assert.strictEquals(calls2, 2);
        refreshing.close();
        // Promise-returning provider in a *Sync method is VAEL_S3_INVALID_OPTION.
        const asyncOnly = new S3Client({
            ...base,
            credentials: async () => ({
                accessKeyId: "AKIDEXAMPLE",
                secretAccessKey: "test-secret",
            }),
        });
        let syncErr;
        try { asyncOnly.textSync("cred.bin"); } catch (e) { syncErr = e; }
        assert.ok(syncErr instanceof S3Error, "sync provider error type");
        assert.strictEquals(syncErr.code, "VAEL_S3_INVALID_OPTION");
        // ...but the async method works.
        assert.strictEquals(await asyncOnly.text("cred.bin"), "via-sync-provider");
        asyncOnly.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 requester-pays on list/deleteMany/multipart, oversized range, empty-slice preconditions", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const client = makeClient(endpoint);
        const payerClient = new S3Client({
            bucket: "testbucket", endpoint, region: "us-east-1",
            accessKeyId: "AKIDEXAMPLE", secretAccessKey: "test-secret",
            allowInsecureHttp: true, allowPrivateIps: true, requestPayer: "requester",
        });
        client.writeSync("payer.bin", new Uint8Array(300).fill(3));
        await resetMock(endpoint);

        // Client-default payer reaches list.
        payerClient.listSync({ prefix: "payer" });
        let caps = await capturesOf(endpoint);
        const listCap = caps.find((c) => c.method === "GET" && c.url.includes("list-type=2"));
        assert.strictEquals(listCap.headers["x-amz-request-payer"], "requester");

        // Per-call payer reaches batched deleteMany.
        await resetMock(endpoint);
        client.deleteManySync(["payer.bin"], { requestPayer: "requester" });
        caps = await capturesOf(endpoint);
        const delBatch = caps.find((c) => c.method === "POST" && c.body.includes("<Delete>"));
        assert.ok(delBatch, "batched delete captured");
        assert.strictEquals(delBatch.headers["x-amz-request-payer"], "requester");

        // Payer reaches every multipart operation incl. abort cleanup.
        await resetMock(endpoint);
        const w = client.file("payer-multi.bin").writer({ partSize: 1024, requestPayer: "requester" });
        await w.write(new Uint8Array(1500).fill(9));
        await w.end();
        caps = await capturesOf(endpoint);
        for (const [label, cap] of [
            ["create", caps.find((c) => c.method === "POST" && c.url.includes("uploads="))],
            ["part", caps.find((c) => c.method === "PUT" && c.url.includes("partNumber="))],
            ["complete", caps.find((c) => c.method === "POST" && c.url.includes("uploadId="))],
        ]) {
            assert.ok(cap, `${label} captured`);
            assert.strictEquals(cap.headers["x-amz-request-payer"], "requester", `${label} payer`);
        }
        const w2 = client.file("payer-abort.bin").writer({ partSize: 1024, requestPayer: "requester" });
        await w2.write(new Uint8Array(1500).fill(1));
        await resetMock(endpoint);
        await w2.abort();
        caps = await capturesOf(endpoint);
        const abortCap = caps.find((c) => c.method === "DELETE" && c.url.includes("uploadId="));
        assert.ok(abortCap, "abort captured");
        assert.strictEquals(abortCap.headers["x-amz-request-payer"], "requester");

        // Oversized explicit range fails with VAEL_S3_LIMIT, cap untouched.
        let rangeErr;
        try { client.file("payer-multi.bin").slice(0, 100).bytesSync({ maxBytes: 10 }); }
        catch (e) { rangeErr = e; }
        assert.strictEquals(rangeErr?.code, "VAEL_S3_LIMIT");

        // Empty slices still validate signal/preconditions.
        client.writeSync("empty.bin", "0123456789");
        const controller = new AbortController();
        controller.abort();
        let abortErr;
        try { client.file("empty.bin").slice(5, 5).bytesSync({ signal: controller.signal }); }
        catch (e) { abortErr = e; }
        assert.strictEquals(abortErr?.code, "VAEL_S3_ABORTED");
        let preErr;
        try { client.file("empty.bin").slice(5, 5).bytesSync({ ifMatch: '"bogus"' }); }
        catch (e) { preErr = e; }
        assert.strictEquals(preErr?.code, "VAEL_S3_PRECONDITION");
        assert.strictEquals(client.file("empty.bin").slice(5, 5).bytesSync({ ifMatch: '"etag"' }).length, 0);
        payerClient.close();
        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 credential rotation replaces the whole set atomically", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        let step = 0;
        const client = new S3Client({
            bucket: "testbucket", endpoint, region: "us-east-1",
            accessKeyId: "BASEKEY", secretAccessKey: "base-secret", sessionToken: "base-token",
            allowInsecureHttp: true, allowPrivateIps: true,
            credentials: () => {
                step += 1;
                if (step === 1) {
                    return { accessKeyId: "AKIDEXAMPLE", secretAccessKey: "test-secret", sessionToken: "temp-token" };
                }
                // Long-lived keys without a session token: the old
                // (base/temp) token must NOT be retained.
                return { accessKeyId: "AKIDEXAMPLE", secretAccessKey: "test-secret" };
            },
        });
        client.writeSync("rot.bin", "rotated");
        assert.strictEquals(client.textSync("rot.bin"), "rotated");
        await resetMock(endpoint);
        assert.strictEquals(client.textSync("rot.bin"), "rotated");
        const caps = await capturesOf(endpoint);
        const getCap = caps.find((c) => c.method === "GET");
        assert.ok(getCap, "second GET captured");
        assert.strictEquals(getCap.headers["x-amz-security-token"], undefined);
        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 writer abort racing initiation and incremental stream write", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const client = makeClient(endpoint);

        // Abort while CreateMultipartUpload is in flight: the late
        // upload id is aborted, no part is uploaded afterwards.
        await resetMock(endpoint);
        await mockControl(endpoint, "/__control__", { delayCreateMs: 400 });
        const w = client.file("race.bin").writer({ partSize: 1024 });
        const pendingWrite = w.write(new Uint8Array(1500).fill(4));
        // Let initiation actually get in flight (mock delays it 400ms),
        // then abort mid-initiation.
        await new Promise((r) => setTimeout(r, 80));
        const aborted = w.abort();
        let writeErr;
        try { await pendingWrite; } catch (e) { writeErr = e; }
        await aborted;
        assert.ok(writeErr instanceof S3Error, "raced write rejects");
        let caps = await capturesOf(endpoint);
        assert.ok(
            !caps.some((c) => c.method === "PUT" && c.url.includes("partNumber=")),
            "no part uploaded after abort: " + JSON.stringify(caps.map((c) => c.method + " " + c.url)),
        );
        assert.ok(
            caps.some((c) => c.method === "DELETE" && c.url.includes("uploadId=")),
            "late initiation aborted server-side",
        );
        assert.ok(!client.existsSync("race.bin"));
        await mockControl(endpoint, "/__control__", { delayCreateMs: 0 });

        // ReadableStream uploads pipe incrementally through the writer.
        let pulls = 0;
        const src = new ReadableStream({
            pull(controller) {
                pulls += 1;
                if (pulls === 1) controller.enqueue(new Uint8Array(700).fill(1));
                else if (pulls === 2) controller.enqueue(new Uint8Array(700).fill(2));
                else controller.close();
            },
        });
        await client.write("streamed.bin", src, { partSize: 1024 });
        const streamed = client.bytesSync("streamed.bin");
        assert.strictEquals(streamed.length, 1400);
        assert.strictEquals(streamed[0], 1);
        assert.strictEquals(streamed[1399], 2);

        // When the upload fails mid-stream, the source reader is
        // cancelled/released in `finally` (observed via source cancel).
        await mockControl(endpoint, "/__control__", { failPartNumber: 1 });
        let cancelSeen = false;
        let emitted = 0;
        const bad = new ReadableStream({
            pull(controller) {
                emitted += 1;
                if (emitted === 1) controller.enqueue(new Uint8Array(1500).fill(5));
                // Later pulls never enqueue: the write fails on part 1
                // before another read is issued.
            },
            cancel() { cancelSeen = true; },
        });
        let streamErr;
        try { await client.write("badstream.bin", bad, { partSize: 1024 }); }
        catch (e) { streamErr = e; }
        assert.ok(streamErr instanceof S3Error, "upload error surfaces: " + streamErr);
        assert.ok(cancelSeen, "source reader cancelled/released on failure");
        assert.ok(!client.existsSync("badstream.bin"));
        await mockControl(endpoint, "/__control__", { failPartNumber: null });

        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 stalled ReadableStream upload rejects promptly on AbortSignal", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const client = makeClient(endpoint);
        let cancelSeen = false;
        let pulls = 0;
        const stalled = new ReadableStream({
            pull(controller) {
                pulls += 1;
                if (pulls === 1) controller.enqueue(new Uint8Array(700).fill(3));
                // Later pulls never enqueue or close: read() stalls.
            },
            cancel() { cancelSeen = true; },
        });
        const controller = new AbortController();
        const started = Date.now();
        const writeSettled = client.write("stalled.bin", stalled, { partSize: 1024, signal: controller.signal })
            .then(() => null, (e) => e);
        setTimeout(() => controller.abort(), 150);
        const err = await writeSettled;
        assert.ok(err instanceof S3Error, "stalled upload error type: " + err);
        assert.strictEquals(err.code, "VAEL_S3_ABORTED");
        assert.ok(Date.now() - started < 4000, "stalled upload settled promptly");
        assert.ok(cancelSeen, "stalled source reader cancelled on abort");
        assert.ok(!client.existsSync("stalled.bin"));
        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 concurrent writer submissions are bounded (VAEL_S3_LIMIT)", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const client = makeClient(endpoint);
        // partSize 1024 * max(2, queueSize 1) = 2048 pending-byte ceiling:
        // two 1024-byte writes are admitted, the rest reject immediately
        // without aborting the writer.
        const w = client.file("bounded.bin").writer({ partSize: 1024, queueSize: 1 });
        const submissions = [];
        for (let i = 0; i < 8; i++) submissions.push(w.write(new Uint8Array(1024).fill(i + 1)));
        const results = await Promise.allSettled(submissions);
        const fulfilled = results.filter((r) => r.status === "fulfilled");
        const rejected = results.filter((r) => r.status === "rejected");
        assert.strictEquals(fulfilled.length, 2, `admitted writes: ${JSON.stringify(results.map((r) => r.status))}`);
        assert.strictEquals(rejected.length, 6);
        for (const r of rejected) {
            assert.ok(r.reason instanceof S3Error, "limit error type");
            assert.strictEquals(r.reason.code, "VAEL_S3_LIMIT");
        }
        // Admitted writes still complete cleanly after the rejections.
        const written = await w.end();
        assert.strictEquals(written.size, 2048);
        const body = client.bytesSync("bounded.bin");
        assert.strictEquals(body.length, 2048);
        assert.strictEquals(body[0], 1);
        assert.strictEquals(body[1024], 2);
        client.close();
    } finally {
        mock.close();
    }
});

test("vael:s3 repeated abort/asyncDispose share one cleanup promise", async () => {
    const mock = await startMockS3();
    try {
        const { endpoint } = mock;
        const client = makeClient(endpoint);

        // Abort during delayed initiation, then repeat abort + dispose:
        // all return the same promise and none resolves before the
        // remote AbortMultipartUpload for the late upload id lands.
        await resetMock(endpoint);
        await mockControl(endpoint, "/__control__", { delayCreateMs: 400 });
        const w = client.file("race2.bin").writer({ partSize: 1024 });
        const writeSettled = w.write(new Uint8Array(1500).fill(4)).then(() => null, (e) => e);
        await new Promise((r) => setTimeout(r, 80));
        const a1 = w.abort();
        const a2 = w.abort();
        const ad = w[Symbol.asyncDispose]();
        assert.strictEquals(a1, a2, "repeated abort() returns the shared cleanup promise");
        assert.strictEquals(a1, ad, "asyncDispose returns the shared cleanup promise");
        await a2;
        const writeErr = await writeSettled;
        assert.ok(writeErr instanceof S3Error, "raced write rejects");
        let caps = await capturesOf(endpoint);
        assert.ok(
            caps.some((c) => c.method === "DELETE" && c.url.includes("uploadId=")),
            "awaited repeated abort waited for remote cleanup: " + JSON.stringify(caps.map((c) => c.method + " " + c.url)),
        );
        assert.ok(!client.existsSync("race2.bin"));
        await mockControl(endpoint, "/__control__", { delayCreateMs: 0 });

        // Signal-triggered abort followed by awaited abort() also waits
        // for the same remote cleanup.
        await resetMock(endpoint);
        const controller = new AbortController();
        const w2 = client.file("sigabort.bin").writer({ partSize: 1024, signal: controller.signal });
        await w2.write(new Uint8Array(1200).fill(1));
        controller.abort();
        await w2.abort();
        caps = await capturesOf(endpoint);
        assert.ok(
            caps.some((c) => c.method === "DELETE" && c.url.includes("uploadId=")),
            "abort() after signal waits for remote cleanup",
        );
        assert.ok(!client.existsSync("sigabort.bin"));
        client.close();
    } finally {
        mock.close();
    }
});
