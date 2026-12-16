// Minimal in-memory mock S3 (path-style) used by s3.test.js.
// Runs in its own process so synchronous client calls (which block the
// calling runtime's event loop) can still reach it over loopback TCP.
// Prints `PORT <n>` on stdout once listening.
import process from "node:process";
import { Buffer } from "node:buffer";
import { createServer } from "node:http";

const objects = new Map();
const uploads = new Map();
const captures = [];
const control = {
    failPartNumber: null,
    failComplete: false,
    embeddedErrorComplete: false,
    embeddedErrorCopy: false,
    drip: false,
    delayCreateMs: 0,
};
let counter = 0;
const esc = (s) => String(s).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

function readBody(req) {
    return new Promise((resolve) => {
        const chunks = [];
        req.on("data", (c) => chunks.push(Buffer.isBuffer(c) ? c : Buffer.from(c)));
        req.on("end", () => resolve(Buffer.concat(chunks)));
    });
}

const server = createServer(async (req, res) => {
  try {
    const body = await readBody(req);

    const url = new URL(req.url, "http://127.0.0.1");
    if (url.pathname === "/__control__" && req.method === "POST") {
        try { Object.assign(control, JSON.parse(body.toString("utf8") || "{}")); } catch { /* ignore */ }
        res.writeHead(200, { "content-type": "application/json" });
        return res.end("{}");
    }
    if (url.pathname === "/__reset__" && req.method === "POST") {
        captures.length = 0;
        control.failPartNumber = null;
        control.failComplete = false;
        control.embeddedErrorComplete = false;
        control.embeddedErrorCopy = false;
        control.drip = false;
        control.delayCreateMs = 0;
        res.writeHead(200, { "content-type": "application/json" });
        return res.end("{}");
    }
    if (url.pathname === "/__captures__" && req.method === "GET") {
        res.writeHead(200, { "content-type": "application/json" });
        return res.end(JSON.stringify(captures));
    }
    captures.push({ method: req.method, url: req.url, headers: { ...req.headers }, body: body.toString("utf8") });
    const seg = url.pathname.replace(/^\//, "").split("/");
    const bucket = decodeURIComponent(seg[0] || "");
    const key = seg.slice(1).join("/");
    const full = `${bucket}/${key}`;
    const send = (status, data, headers = {}) => {
        res.writeHead(status, headers);
        res.end(data);
    };
    const xml = (inner) => `<?xml version="1.0" encoding="UTF-8"?>${inner}`;
    const notFound = () => send(404, xml(`<Error><Code>NoSuchKey</Code><Message>missing</Message><RequestId>REQ1</RequestId></Error>`), { "content-type": "application/xml" });
    const q = url.searchParams;
    if (req.method === "PUT" && q.has("partNumber")) {
        if (control.failPartNumber !== null && Number(q.get("partNumber")) === control.failPartNumber) {
            return send(500, xml(`<Error><Code>InternalError</Code><Message>part failed</Message><RequestId>REQ-P</RequestId></Error>`), { "content-type": "application/xml" });
        }
        const id = q.get("uploadId");
        if (!uploads.has(id)) uploads.set(id, new Map());
        uploads.get(id).set(Number(q.get("partNumber")), body);
        return send(200, "", { etag: `"etag-${q.get("partNumber")}"` });
    }
    if (req.method === "PUT" && req.headers["x-amz-copy-source"] && control.embeddedErrorCopy) {
        return send(200, xml(`<Error><Code>AccessDenied</Code><Message>copy denied embedded</Message><RequestId>REQ-C</RequestId></Error>`), { "content-type": "application/xml" });
    }
    if (req.method === "PUT" && req.headers["x-amz-copy-source"]) {
        const src = String(req.headers["x-amz-copy-source"]).replace(/^\//, "");
        if (!objects.has(src)) return notFound();
        objects.set(full, objects.get(src));
        return send(200, xml(`<CopyObjectResult><ETag>"copy"</ETag><LastModified>2024-02-29T12:34:56.000Z</LastModified></CopyObjectResult>`));
    }
    if (req.method === "PUT") {
        objects.set(full, body);
        return send(200, "", { etag: `"put"` });
    }
    if (req.method === "POST" && q.has("uploads")) {
        if (control.delayCreateMs > 0) await new Promise((r) => setTimeout(r, control.delayCreateMs));
        counter += 1;
        const id = `upload-${counter}`;
        uploads.set(id, new Map());
        return send(200, xml(`<InitiateMultipartUploadResult><Bucket>${esc(bucket)}</Bucket><Key>${esc(key)}</Key><UploadId>${id}</UploadId></InitiateMultipartUploadResult>`));
    }
    if (req.method === "POST" && q.has("uploadId")) {
        if (control.embeddedErrorComplete) {
            return send(200, xml(`<Error><Code>InternalError</Code><Message>complete failed embedded</Message><RequestId>REQ-E</RequestId></Error>`), { "content-type": "application/xml" });
        }
        if (control.failComplete) {
            return send(500, xml(`<Error><Code>InternalError</Code><Message>complete failed</Message><RequestId>REQ-F</RequestId></Error>`), { "content-type": "application/xml" });
        }
        const parts = uploads.get(q.get("uploadId")) || new Map();
        uploads.delete(q.get("uploadId"));
        const ordered = [...parts.keys()].sort((a, b) => a - b).map((n) => parts.get(n));
        objects.set(full, Buffer.concat(ordered));
        return send(200, xml(`<CompleteMultipartUploadResult><ETag>"multi"</ETag></CompleteMultipartUploadResult>`));
    }
    if (req.method === "POST" && q.has("delete")) {
        const text = body.toString("utf8");
        let deleted = "";
        for (const m of text.matchAll(/<Key>(.*?)<\/Key>/g)) {
            objects.delete(`${bucket}/${m[1]}`);
            deleted += `<Deleted><Key>${esc(m[1])}</Key></Deleted>`;
        }
        return send(200, xml(`<DeleteResult>${deleted}</DeleteResult>`));
    }
    if (req.method === "DELETE" && q.has("uploadId")) {
        uploads.delete(q.get("uploadId"));
        return send(204, "");
    }
    if (req.method === "DELETE") {
        objects.delete(full);
        return send(204, "");
    }
    if (req.method === "HEAD") {
        const hit = objects.get(full);
        if (!hit) return send(404, "");
        const ifMatch = req.headers["if-match"];
        if (ifMatch && ifMatch !== `"etag"`) return send(412, xml(`<Error><Code>PreconditionFailed</Code><Message>precondition</Message></Error>`), { "content-type": "application/xml" });
        const ifNone = req.headers["if-none-match"];
        if (ifNone && ifNone.trim() === "*") return send(412, xml(`<Error><Code>PreconditionFailed</Code><Message>precondition</Message></Error>`), { "content-type": "application/xml" });
        return send(200, "", {
            "content-length": String(hit.length),
            etag: `"etag"`,
            "content-type": "application/octet-stream",
            "last-modified": "Thu, 29 Feb 2024 12:34:56 GMT",
        });
    }
    if (req.method === "GET" && control.drip && key === "slow.bin") {
        res.writeHead(200, { "content-length": "200", etag: `\"etag\"` });
        let sent = 0;
        let timer = null;
        const stop = () => { if (timer !== null) { clearInterval(timer); timer = null; } };
        timer = setInterval(() => {
            try {
                sent += 1;
                res.write("x", () => {});
                if (sent >= 200) { stop(); try { res.end(); } catch { /* closed */ } }
            } catch { stop(); }
        }, 25);
        try { res.on("close", stop); } catch { /* ignore */ }
        try { res.on("error", stop); } catch { /* ignore */ }
        return;
    }
    if (req.method === "GET" && q.get("list-type") === "2") {
        const prefix = q.get("prefix") || "";
        const keys = [...objects.keys()].filter((k) => k.startsWith(`${bucket}/`) && k.slice(bucket.length + 1).startsWith(prefix)).sort();
        let inner = `<ListBucketResult><Name>${esc(bucket)}</Name><Prefix>${esc(prefix)}</Prefix><KeyCount>${keys.length}</KeyCount><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>`;
        for (const k of keys) {
            inner += `<Contents><Key>${esc(k.slice(bucket.length + 1))}</Key><LastModified>2024-02-29T12:34:56.000Z</LastModified><ETag>"etag"</ETag><Size>${objects.get(k).length}</Size><StorageClass>STANDARD</StorageClass></Contents>`;
        }
        inner += `</ListBucketResult>`;
        return send(200, xml(inner));
    }
    if (req.method === "GET") {
        const hit = objects.get(full);
        if (!hit) return notFound();
        const range = req.headers.range;
        if (range) {
            const m = /bytes=(\d+)-(\d*)/.exec(range);
            const start = Number(m[1]);
            const end = m[2] ? Number(m[2]) : hit.length - 1;
            return send(206, hit.subarray(start, end + 1), { etag: `"etag"` });
        }
        return send(200, hit, { etag: `"etag"` });
    }
    return send(501, "");
  } catch (err) {
    process.stderr.write(`MOCK ERROR ${err && err.stack || err}\n`);
    try { res.writeHead(500); res.end("mock error"); } catch { /* ignore */ }
  }
});

server.listen(0, "127.0.0.1", () => {
    process.stdout.write(`PORT ${server.address().port}\n`);
});
