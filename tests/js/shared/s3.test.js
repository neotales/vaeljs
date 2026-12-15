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
