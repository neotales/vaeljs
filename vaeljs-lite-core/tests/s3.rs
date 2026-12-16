//! Integration tests for the `vael:s3` built-in through the QuickJS [`Runtime`].
//!
//! Network tests use a deterministic loopback mock S3 server; no external
//! network access is performed.

use vaeljs_lite_core::Runtime;

fn run_js(source: &str) {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source("s3-test.js", source)
        .expect("s3 test module");
}

#[cfg(feature = "vael-s3")]
mod enabled {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use super::run_js;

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
            query
                .split('&')
                .find_map(|p| p.strip_prefix(&format!("{name}=")))
                .unwrap_or_default()
                .to_owned()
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
                (
                    200,
                    Vec::new(),
                    vec![("etag".into(), format!("\"etag-{part}\""))],
                )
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
                    ],
                ),
                None => (404, Vec::new(), vec![]),
            },
            "GET" => match st.objects.get(&full).cloned() {
                Some(bytes) => {
                    let data = if let Some(range) = headers.get("range") {
                        let spec = range.trim_start_matches("bytes=");
                        let (s, e) = spec.split_once('-').unwrap_or((spec, ""));
                        let start: usize = s.parse().unwrap_or(0);
                        let end: usize = if e.is_empty() {
                            bytes.len() - 1
                        } else {
                            e.parse().unwrap_or(bytes.len() - 1)
                        };
                        bytes[start..=end.min(bytes.len() - 1)].to_vec()
                    } else {
                        bytes
                    };
                    (200, data, vec![("etag".into(), "\"etag\"".into())])
                }
                None => (
                    404,
                    b"<Error><Code>NoSuchKey</Code><Message>missing</Message></Error>".to_vec(),
                    vec![],
                ),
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

    #[test]
    fn registry_exports_and_roundtrip_sync_and_async() {
        let endpoint = start_mock();
        run_js(&format!(
            r#"
import {{ S3Client, S3Error }} from "vael:s3";
import * as ns from "vael:s3";

const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:s3")) throw new Error("vael:s3 missing from list");
const reg = Vael.getBuiltInModule("vael:s3");
if (reg.S3Client !== S3Client) throw new Error("registry/ecm identity mismatch");
if (ns.S3Client !== S3Client) throw new Error("namespace identity mismatch");
if ("default" in ns) throw new Error("vael:s3 must not have a default export");
if (!Object.isFrozen(reg)) throw new Error("vael:s3 registry must be frozen");

const client = new S3Client({{
    bucket: "testbucket",
    endpoint: {endpoint:?},
    region: "us-east-1",
    accessKeyId: "AKIDEXAMPLE",
    secretAccessKey: "test-secret",
    allowInsecureHttp: true,
    allowPrivateIps: true,
}});

client.writeSync("a/b.txt", "hello sync");
if (client.textSync("a/b.txt") !== "hello sync") throw new Error("textSync roundtrip mismatch");
if (!client.existsSync("a/b.txt")) throw new Error("existsSync false negative");
if (client.existsSync("missing.txt")) throw new Error("existsSync false positive");
const st = client.statSync("a/b.txt");
if (st.size !== 10 || typeof st.lastModified.getTime !== "function") throw new Error("statSync shape: " + JSON.stringify(st));

await client.write("c.txt", new Uint8Array([104, 105])); // "hi"
if ((await client.text("c.txt")) !== "hi") throw new Error("async text mismatch");
const viaFile = client.file("a/b.txt");
if ((await viaFile.text()) !== "hello sync") throw new Error("S3File text mismatch");
if (viaFile.slice(0, 5).textSync() !== "hello") throw new Error("S3File slice textSync mismatch");

let sawNotFound = false;
try {{ client.textSync("nope.txt"); }} catch (e) {{
    sawNotFound = e instanceof S3Error && e.code === "VAEL_S3_NOT_FOUND";
}}
if (!sawNotFound) throw new Error("expected VAEL_S3_NOT_FOUND S3Error");

const presigned = client.presign("a/b.txt", {{ expiresIn: 600, method: "GET" }});
if (!presigned.includes("X-Amz-Signature=") || !presigned.includes("X-Amz-Expires=600")) {{
    throw new Error("presign malformed: " + presigned);
}}
if (presigned.includes("test-secret")) throw new Error("presign leaked secret");

// Streaming multipart writer: force via flush().
const writer = client.file("big.bin").writer({{ partSize: 1024 }});
await writer.write(new Uint8Array(1500).fill(7));
await writer.write("tail");
const written = await writer.end();
if (written.size !== 1504) throw new Error("writer size mismatch: " + JSON.stringify(written));
const big = client.bytesSync("big.bin");
if (big.length !== 1504 || big[0] !== 7) throw new Error("writer content mismatch");

client.deleteSync("c.txt");
if (client.existsSync("c.txt")) throw new Error("deleteSync did not delete");
client.close();
"#
        ));
    }

    #[test]
    fn ssrf_and_prototype_pollution_guards() {
        run_js(
            r#"
import { S3Client, S3Error } from "vael:s3";

let code;
try {
    new S3Client({ bucket: "b", endpoint: "http://127.0.0.1:9000", region: "us-east-1", accessKeyId: "AK", secretAccessKey: "SK" }).textSync("k");
} catch (e) { code = e.code; }
if (code !== "VAEL_S3_INSECURE_TRANSPORT") throw new Error("expected insecure transport, got " + code);

let protoThrew = false;
const evil = JSON.parse('{"__proto__": {"polluted": true}}');
try {
    new S3Client({ bucket: "b", accessKeyId: "AK", secretAccessKey: "SK", ...evil });
} catch (e) { protoThrew = e instanceof TypeError; }
if (!protoThrew) throw new Error("expected TypeError for __proto__ option");
if (({}).polluted === true) throw new Error("Object.prototype polluted");

let proxyThrew = false;
try {
    new S3Client(new Proxy({}, {}));
} catch (e) { proxyThrew = e instanceof TypeError; }
if (!proxyThrew) throw new Error("expected TypeError for Proxy options");
"#,
        );
    }
    #[test]
    fn from_env_reads_only_the_configured_env_store() {
        unsafe { std::env::set_var("AWS_ACCESS_KEY_ID", "HOSTKEYMUSTNOTLEAK") } // SAFETY: test-local vars, restored below
        unsafe { std::env::set_var("AWS_SECRET_ACCESS_KEY", "HOSTSECRET-MUST-NOT-LEAK") }
        run_js(
            r#"
import { S3Client, S3Error } from "vael:s3";
let err;
try {
    S3Client.fromEnv({
        endpoint: "http://127.0.0.1:9",
        bucket: "testbucket",
        region: "us-east-1",
        allowInsecureHttp: true,
        allowPrivateIps: true,
    }).textSync("k.txt");
} catch (e) { err = e; }
if (!err || !(err instanceof S3Error)) throw new Error("expected S3Error, got " + err);
if (err.code !== "VAEL_S3_INVALID_OPTION") throw new Error("expected VAEL_S3_INVALID_OPTION got " + err.code);
if (String(err.message).includes("HOSTSECRET")) throw new Error("host secret leaked into error");
"#,
        );
        unsafe { std::env::remove_var("AWS_ACCESS_KEY_ID") }
        unsafe { std::env::remove_var("AWS_SECRET_ACCESS_KEY") }
    }

    #[test]
    fn from_env_merges_overrides_over_store() {
        let endpoint = start_mock();
        run_js(&format!(
            r#"
import {{ S3Client }} from "vael:s3";
const explicit = new S3Client({{
    bucket: "testbucket",
    endpoint: {endpoint:?},
    region: "us-east-1",
    accessKeyId: "AKIDEXAMPLE",
    secretAccessKey: "test-secret",
    allowInsecureHttp: true,
    allowPrivateIps: true,
}});
explicit.writeSync("env.txt", "from-store");
const fromEnv = S3Client.fromEnv({{
    endpoint: {endpoint:?},
    bucket: "testbucket",
    region: "us-east-1",
    accessKeyId: "AKIDEXAMPLE",
    secretAccessKey: "test-secret",
    allowInsecureHttp: true,
    allowPrivateIps: true,
}});
if (fromEnv.textSync("env.txt") !== "from-store") throw new Error("fromEnv roundtrip mismatch");
fromEnv.close();
explicit.close();
"#
        ));
    }

    #[test]
    fn from_env_populated_worker_store() {
        let endpoint = start_mock();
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
        // Populated configured store (the worker snapshot of the
        // process environment at spawn): S3_* aliases win over the
        // conflicting AWS_* host values present in the same snapshot.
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
            let mut runtime = vaeljs_lite_core::Runtime::with_options(
                vaeljs_lite_core::RuntimeOptions::new().with_worker_host(true),
            )
            .expect("worker-host runtime");
            runtime
                .run_source(
                    "s3-worker-test.js",
                    &format!(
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
                    ),
                )
                .expect("worker populated-store module");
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
}
