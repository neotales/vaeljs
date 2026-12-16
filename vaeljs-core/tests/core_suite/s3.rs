//! V8 integration tests for `vael:s3` (enabled builds only; the module is
//! registered in `core_suite.rs` behind `vael-s3`).

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use vaeljs_core::Runtime;

#[derive(Default)]
struct State {
    objects: HashMap<String, Vec<u8>>,
    uploads: HashMap<String, HashMap<u32, Vec<u8>>>,
    counter: u64,
}

fn handle(stream: &mut std::net::TcpStream, state: &Arc<Mutex<State>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    let _ = reader.read_exact(&mut body);
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0];
    let raw = parts[1];
    let (path, query) = raw.split_once('?').unwrap_or((raw, ""));
    let has = |name: &str| {
        query
            .split('&')
            .any(|p| p == name || p.starts_with(&format!("{name}=")))
    };
    let query_get = |name: &str| -> String {
        percent_decode(
            query
                .split('&')
                .find_map(|p| p.strip_prefix(&format!("{name}=")))
                .unwrap_or_default(),
        )
    };
    let mut st = state.lock().unwrap();
    let segments: Vec<&str> = path.trim_start_matches('/').splitn(2, '/').collect();
    let bucket = segments.first().copied().unwrap_or("");
    let key = segments.get(1).copied().unwrap_or("");
    let full = format!("{bucket}/{key}");
    let (status, resp_body, extra): (u16, Vec<u8>, Vec<(String, String)>) = match method {
        "PUT" if has("partNumber") => {
            let upload = query_get("uploadId");
            let part: u32 = query_get("partNumber").parse().unwrap_or(0);
            st.uploads.entry(upload).or_default().insert(part, body);
            (200, Vec::new(), vec![("etag".into(), format!("\"etag-{part}\""))])
        }
        "PUT" if headers.contains_key("x-amz-copy-source") => {
            let source = headers
                .get("x-amz-copy-source")
                .cloned()
                .unwrap_or_default()
                .trim_start_matches('/')
                .to_owned();
            match st.objects.get(&source).cloned() {
                Some(bytes) => {
                    st.objects.insert(full, bytes);
                    (
                        200,
                        b"<CopyObjectResult><ETag>\"copy\"</ETag><LastModified>2024-02-29T12:34:56.000Z</LastModified></CopyObjectResult>".to_vec(),
                        vec![],
                    )
                }
                None => (404, b"<Error><Code>NoSuchKey</Code><Message>missing</Message></Error>".to_vec(), vec![]),
            }
        }
        "PUT" => {
            st.objects.insert(full, body);
            (200, Vec::new(), vec![("etag".into(), "\"put\"".into())])
        }
        "POST" if has("uploads") => {
            st.counter += 1;
            let id = format!("upload-{}", st.counter);
            st.uploads.insert(id.clone(), HashMap::new());
            (
                200,
                format!("<InitiateMultipartUploadResult><Bucket>{bucket}</Bucket><Key>{key}</Key><UploadId>{id}</UploadId></InitiateMultipartUploadResult>").into_bytes(),
                vec![],
            )
        }
        "POST" if has("uploadId") => {
            let id = query_get("uploadId");
            let parts_map = st.uploads.remove(&id).unwrap_or_default();
            let mut numbers: Vec<u32> = parts_map.keys().copied().collect();
            numbers.sort_unstable();
            let mut data = Vec::new();
            for n in numbers {
                data.extend_from_slice(&parts_map[&n]);
            }
            st.objects.insert(full, data);
            (
                200,
                b"<CompleteMultipartUploadResult><ETag>\"multi\"</ETag></CompleteMultipartUploadResult>".to_vec(),
                vec![],
            )
        }
        "POST" if has("delete") => {
            let text = String::from_utf8_lossy(&body).into_owned();
            let mut deleted_xml = String::new();
            let mut rest = text.as_str();
            while let Some(start) = rest.find("<Key>") {
                let after = &rest[start + 5..];
                let Some(end) = after.find("</Key>") else { break };
                let deleted_key = &after[..end];
                st.objects.remove(&format!("{bucket}/{deleted_key}"));
                deleted_xml.push_str(&format!("<Deleted><Key>{deleted_key}</Key></Deleted>"));
                rest = &after[end..];
            }
            (
                200,
                format!("<DeleteResult>{deleted_xml}</DeleteResult>").into_bytes(),
                vec![],
            )
        }
        "DELETE" if has("uploadId") => {
            st.uploads.remove(&query_get("uploadId"));
            (204, Vec::new(), vec![])
        }
        "DELETE" => {
            st.objects.remove(&full);
            (204, Vec::new(), vec![])
        }
        "HEAD" => match st.objects.get(&full) {
            Some(bytes) => (
                200,
                Vec::new(),
                vec![
                    ("content-length".into(), bytes.len().to_string()),
                    ("etag".into(), "\"etag\"".into()),
                    ("content-type".into(), "application/octet-stream".into()),
                    ("last-modified".into(), "Thu, 29 Feb 2024 12:34:56 GMT".into()),
                ],
            ),
            None => (404, Vec::new(), vec![]),
        },
        "GET" if query.contains("list-type") => {
            let prefix = query_get("prefix");
            let mut keys: Vec<String> = st
                .objects
                .keys()
                .filter(|k| k.starts_with(&format!("{bucket}/")) && k[bucket.len() + 1..].starts_with(&prefix))
                .cloned()
                .collect();
            keys.sort();
            let mut inner = format!(
                "<ListBucketResult><Name>{bucket}</Name><Prefix>{prefix}</Prefix><KeyCount>{}</KeyCount><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>",
                keys.len()
            );
            for k in &keys {
                let obj_key = &k[bucket.len() + 1..];
                inner.push_str(&format!(
                    "<Contents><Key>{obj_key}</Key><LastModified>2024-02-29T12:34:56.000Z</LastModified><ETag>\"etag\"</ETag><Size>{}</Size><StorageClass>STANDARD</StorageClass></Contents>",
                    st.objects.get(k).map_or(0, Vec::len)
                ));
            }
            inner.push_str("</ListBucketResult>");
            (200, inner.into_bytes(), vec![])
        }
        "GET" => match st.objects.get(&full).cloned() {
            Some(bytes) => {
                let data = if let Some(range) = headers.get("range") {
                    let spec = range.trim_start_matches("bytes=");
                    let (s, e) = spec.split_once('-').unwrap_or((spec, ""));
                    let start: usize = s.parse().unwrap_or(0);
                    let end: usize = if e.is_empty() { bytes.len() - 1 } else { e.parse().unwrap_or(bytes.len() - 1) };
                    bytes[start..=end.min(bytes.len() - 1)].to_vec()
                } else {
                    bytes
                };
                (200, data, vec![("etag".into(), "\"etag\"".into())])
            }
            None => (404, b"<Error><Code>NoSuchKey</Code><Message>missing</Message><RequestId>R1</RequestId></Error>".to_vec(), vec![]),
        },
        _ => (501, Vec::new(), vec![]),
    };
    let reason = if status == 200 {
        "OK"
    } else if status == 204 {
        "No Content"
    } else {
        "Error"
    };
    let has_cl = extra.iter().any(|(n, _)| n == "content-length");
    let mut response = format!("HTTP/1.1 {status} {reason}\r\n");
    if !has_cl {
        response.push_str(&format!("content-length: {}\r\n", resp_body.len()));
    }
    for (name, value) in &extra {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str("connection: close\r\n\r\n");
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(&resp_body);
    let _ = stream.flush();
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("0");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn start_mock() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(State::default()));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let conn_state = Arc::clone(&state);
            thread::spawn(move || handle(&mut stream, &conn_state));
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("s3 module assertions");
}

#[test]
fn module_contract_and_roundtrips() {
    let endpoint = start_mock();
    run_js(&format!(
        r#"
import {{ S3Client, S3Error, S3File, S3MultipartWriter }} from "vael:s3";
import * as ns from "vael:s3";

const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:s3")) throw new Error("vael:s3 missing from list");
if (list.includes("s3")) throw new Error("bare s3 in list");
const reg = Vael.getBuiltInModule("vael:s3");
if (!reg || !Object.isFrozen(reg)) throw new Error("registry missing or unfrozen");
if (Vael.getBuiltInModule("s3") !== undefined) throw new Error("bare name accepted");
const dyn = await import("vael:s3");
if (Object.prototype.hasOwnProperty.call(ns, "default")) throw new Error("vael:s3 must not have a default export");
const keys = Object.keys(ns).sort().join(",");
const expectedKeys = "DEFAULT_MAX_KEYS,DEFAULT_MAX_READ_BYTES,DEFAULT_MULTIPART_THRESHOLD_BYTES,DEFAULT_PART_SIZE_BYTES,MAX_PART_COUNT,S3Client,S3Error,S3File,S3MultipartWriter";
if (keys !== expectedKeys) throw new Error(`unexpected exports: ${{keys}}`);
if (Object.keys(reg).sort().join(",") !== keys) throw new Error("registry keys drifted");
if (dyn.S3Client !== S3Client || reg.S3Client !== S3Client) throw new Error("S3Client identity");
if (import.meta.resolve("vael:s3") !== "vael:s3") throw new Error("resolve failed");

const client = new S3Client({{
    bucket: "testbucket",
    endpoint: {endpoint:?},
    region: "us-east-1",
    accessKeyId: "AKIDEXAMPLE",
    secretAccessKey: "test-secret",
    allowInsecureHttp: true,
    allowPrivateIps: true,
}});

// Sync roundtrips.
client.writeSync("a/b.txt", "hello sync");
if (client.textSync("a/b.txt") !== "hello sync") throw new Error("textSync mismatch");
if (client.bytesSync("a/b.txt").length !== 10) throw new Error("bytesSync length");
if (!client.existsSync("a/b.txt") || client.existsSync("missing.txt")) throw new Error("existsSync mismatch");
const st = client.statSync("a/b.txt");
if (st.size !== 10 || st.key !== "a/b.txt") throw new Error("statSync shape");
client.writeSync("data.json", JSON.stringify({{ ok: true, n: 3 }}));
if (client.jsonSync("data.json").n !== 3) throw new Error("jsonSync mismatch");

// Async roundtrips + S3File.
await client.write("c.txt", new Uint8Array([104, 105]));
if ((await client.text("c.txt")) !== "hi") throw new Error("async text mismatch");
const f = client.file("a/b.txt");
if (!(f instanceof S3File)) throw new Error("file() must return S3File");
if (f.key !== "a/b.txt") throw new Error("file key mismatch");
if (f.slice(0, 5).textSync() !== "hello") throw new Error("slice mismatch");
if ((await f.bytes()).length !== 10) throw new Error("file bytes mismatch");
const copied = await f.copyTo("a/copy.txt");
if (!copied.etag) throw new Error("copyTo etag missing");
if (!client.existsSync("a/copy.txt")) throw new Error("copyTo destination missing");

// List + deleteMany (batched and sequential fallback).
client.writeSync("a/1.txt", "1");
client.writeSync("a/2.txt", "22");
const page = client.listSync({{ prefix: "a/" }});
const listed = page.contents.map((c) => c.key);
if (!listed.includes("a/1.txt") || !listed.includes("a/2.txt")) throw new Error("listSync missed keys: " + listed.join(","));
const del = await client.deleteMany(["a/1.txt", "a/2.txt"]);
if (del.deleted.length !== 2) throw new Error("deleteMany deleted count: " + JSON.stringify(del));
const delSeq = client.deleteManySync(["c.txt"], {{ sequentialFallback: true }});
if (delSeq.deleted.length !== 1) throw new Error("deleteManySync sequential mismatch");

// Multipart writer (async flush path) and asyncDispose abort.
const writer = client.file("big.bin").writer({{ partSize: 1024 }});
if (!(writer instanceof S3MultipartWriter)) throw new Error("writer() must return S3MultipartWriter");
await writer.write(new Uint8Array(1500).fill(7));
await writer.write("tail");
const written = await writer.end();
if (written.size !== 1504) throw new Error("writer size: " + JSON.stringify(written));
if (client.bytesSync("big.bin").length !== 1504) throw new Error("writer content length");
{{
    const w2 = client.file("aborted.bin").writer({{ partSize: 1024 }});
    await w2.write(new Uint8Array(1200).fill(1));
    await w2[Symbol.asyncDispose]();
}}
if (client.existsSync("aborted.bin")) throw new Error("disposed writer object must not exist");

// Presign: local, path-style for the loopback custom endpoint.
const url = client.presign("a/b.txt", {{ expiresIn: 600 }});
if (!url.startsWith({endpoint:?} + "/testbucket/a/b.txt?")) throw new Error("presign target: " + url);
if (!url.includes("X-Amz-Signature=") || !url.includes("X-Amz-Expires=600")) throw new Error("presign params: " + url);
if (url.includes("test-secret")) throw new Error("presign leaked secret");

// Errors: not found carries codes; SSRF/HTTP opt-ins fail closed.
let code;
try {{ client.textSync("nope.txt"); }} catch (e) {{ code = e.code; if (!(e instanceof S3Error)) throw new Error("expected S3Error"); }}
if (code !== "VAEL_S3_NOT_FOUND") throw new Error("expected NOT_FOUND got " + code);

let ssrfCode;
try {{
    new S3Client({{ bucket: "b", endpoint: "http://127.0.0.1:9000", accessKeyId: "AK", secretAccessKey: "SK" }}).textSync("k");
}} catch (e) {{ ssrfCode = e.code; }}
if (ssrfCode !== "VAEL_S3_INSECURE_TRANSPORT") throw new Error("expected INSECURE_TRANSPORT got " + ssrfCode);

client.deleteSync("a/b.txt");
if (client.existsSync("a/b.txt")) throw new Error("deleteSync failed");
client.close();
let closedCode;
try {{ client.existsSync("a/b.txt"); }} catch (e) {{ closedCode = e.code; }}
if (closedCode !== "VAEL_S3_CLOSED") throw new Error("expected CLOSED got " + closedCode);
"#
    ));
}

#[test]
fn from_env_never_reads_host_process_environment() {
    // Host process env must never leak into an isolated runtime's
    // S3Client.fromEnv(): the configured env store is empty here, so
    // credentials are missing and the call fails closed.
    unsafe { std::env::set_var("AWS_ACCESS_KEY_ID", "HOSTKEYMUSTNOTLEAK") } // SAFETY: test-local vars, restored below
    unsafe { std::env::set_var("AWS_SECRET_ACCESS_KEY", "HOSTSECRET-MUST-NOT-LEAK") }
    let endpoint = start_mock();
    run_js(&format!(
        r#"
import {{ S3Client, S3Error }} from "vael:s3";
let err;
try {{
    S3Client.fromEnv({{
        endpoint: {endpoint:?},
        bucket: "testbucket",
        region: "us-east-1",
        allowInsecureHttp: true,
        allowPrivateIps: true,
    }}).textSync("k.txt");
}} catch (e) {{ err = e; }}
if (!err) throw new Error("fromEnv unexpectedly succeeded from host env");
if (!(err instanceof S3Error)) throw new Error("expected S3Error, got " + err);
if (err.code !== "VAEL_S3_INVALID_OPTION") throw new Error("expected VAEL_S3_INVALID_OPTION got " + err.code);
if (String(err.message).includes("HOSTSECRET")) throw new Error("host secret leaked into error");
"#
    ));
    unsafe { std::env::remove_var("AWS_ACCESS_KEY_ID") }
    unsafe { std::env::remove_var("AWS_SECRET_ACCESS_KEY") }
}

#[test]
fn from_env_populated_worker_store() {
    let endpoint = start_mock();
    // Seed via an explicit client in a throwaway runtime.
    run_js(&format!(
        r#"
import {{ S3Client }} from "vael:s3";
const c = new S3Client({{
    bucket: "testbucket", endpoint: {endpoint:?}, region: "us-east-1",
    accessKeyId: "AKIDEXAMPLE", secretAccessKey: "test-secret",
    allowInsecureHttp: true, allowPrivateIps: true,
}});
c.writeSync("populated.txt", "from-populated-store");
c.close();
"#
    ));
    // The configured store for a worker is the snapshot taken when the
    // runtime/worker is created. Populate S3_* (winning aliases) plus
    // conflicting AWS_* host values BEFORE creating the runtime.
    for (key, value) in [
        ("S3_ACCESS_KEY_ID", "AKIDEXAMPLE"),
        ("S3_SECRET_ACCESS_KEY", "test-secret"),
        ("S3_REGION", "us-east-1"),
        ("S3_ENDPOINT", endpoint.as_str()),
        ("S3_BUCKET", "testbucket"),
        ("AWS_ACCESS_KEY_ID", "HOSTKEYMUSTNOTWIN"),
        ("AWS_SECRET_ACCESS_KEY", "host-secret-must-not-win"),
        ("AWS_ENDPOINT_URL_S3", "http://127.0.0.1:9"),
    ] {
        unsafe { std::env::set_var(key, value) } // SAFETY: test-local vars, restored below
    }
    let result = std::panic::catch_unwind(|| {
        run_js(&format!(
            r#"
import {{ Worker }} from "node:worker_threads";
const w = new Worker(
    `
    import * as wt from "node:worker_threads";
    import {{ S3Client }} from "vael:s3";
    const {{ parentPort }} = wt;
    try {{
        const fromEnv = S3Client.fromEnv({{ allowInsecureHttp: true, allowPrivateIps: true }});
        const text = fromEnv.textSync("populated.txt");
        const overridden = S3Client.fromEnv({{
            bucket: "testbucket", endpoint: {endpoint:?},
            allowInsecureHttp: true, allowPrivateIps: true,
        }});
        const text2 = overridden.textSync("populated.txt");
        parentPort.postMessage({{ ok: true, text, text2 }});
    }} catch (e) {{
        parentPort.postMessage({{ ok: false, code: e.code || null, message: String(e && e.message || e) }});
    }}
    parentPort.close();
    `,
    {{ eval: true }},
);
const exited = new Promise((resolve) => w.once("exit", resolve));
const report = await new Promise((resolve, reject) => {{
    w.once("message", resolve);
    w.once("error", reject);
}});
await exited;
if (!report || report.ok !== true) throw new Error("worker fromEnv failed: " + JSON.stringify(report));
if (report.text !== "from-populated-store" || report.text2 !== "from-populated-store") {{
    throw new Error("populated store mismatch: " + JSON.stringify(report));
}}
"#
        ));
    });
    for key in [
        "S3_ACCESS_KEY_ID",
        "S3_SECRET_ACCESS_KEY",
        "S3_REGION",
        "S3_ENDPOINT",
        "S3_BUCKET",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_ENDPOINT_URL_S3",
    ] {
        unsafe { std::env::remove_var(key) }
    }
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}
