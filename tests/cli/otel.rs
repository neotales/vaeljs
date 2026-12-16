// Shared real-binary E2E tests for the opt-in `vael:otel` feature.
// `BIN` is supplied by the including CLI test module.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use serde_json::Value;

#[derive(Clone, Debug)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
enum Scenario {
    Normal,
    RetryAfter,
    Redirect,
    Partial,
    BadRequest,
    Stalled,
}

struct TestServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(scenario: Scenario) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        listener.set_nonblocking(true).expect("nonblocking listener");
        let addr = listener.local_addr().expect("listener addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let reqs = Arc::clone(&requests);
        let stopping = Arc::clone(&stop);
        let join = thread::spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        handle_connection(stream, scenario, &reqs);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            requests,
            stop,
            join: Some(join),
        }
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn take_requests(&self) -> Vec<CapturedRequest> {
        std::mem::take(&mut *self.requests.lock().expect("requests lock"))
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.addr);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<CapturedRequest> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut parts = line.trim_end().split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut headers = BTreeMap::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            return None;
        }
        let trimmed = header.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        let (name, value) = trimmed.split_once(':')?;
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
    }
    let length = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if length > 4 * 1024 * 1024 {
        return None;
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    Some(CapturedRequest {
        method,
        path,
        headers,
        body,
    })
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Option<()> {
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
    stream.write_all(out.as_bytes()).ok()?;
    stream.write_all(body).ok()?;
    stream.flush().ok()?;
    Some(())
}

fn handle_connection(
    mut stream: TcpStream,
    scenario: Scenario,
    requests: &Arc<Mutex<Vec<CapturedRequest>>>,
) {
    let Some(request) = read_http_request(&mut stream) else {
        return;
    };
    let index = {
        let mut guard = requests.lock().expect("requests lock");
        guard.push(request.clone());
        guard.len() - 1
    };
    let json = request
        .headers
        .get("content-type")
        .is_some_and(|value| value.starts_with("application/json"));
    match scenario {
        Scenario::Normal => {
            if json {
                write_response(
                    &mut stream,
                    200,
                    "OK",
                    &[("Content-Type", "application/json")],
                    b"{}",
                );
            } else {
                write_response(
                    &mut stream,
                    200,
                    "OK",
                    &[("Content-Type", "application/x-protobuf")],
                    b"",
                );
            }
        }
        Scenario::RetryAfter => {
            if index == 0 {
                write_response(
                    &mut stream,
                    503,
                    "Service Unavailable",
                    &[("Retry-After", "0")],
                    b"",
                );
            } else if json {
                write_response(
                    &mut stream,
                    200,
                    "OK",
                    &[("Content-Type", "application/json")],
                    b"{}",
                );
            } else {
                write_response(
                    &mut stream,
                    200,
                    "OK",
                    &[("Content-Type", "application/x-protobuf")],
                    b"",
                );
            }
        }
        Scenario::Redirect => {
            write_response(
                &mut stream,
                307,
                "Temporary Redirect",
                &[("Location", "http://127.0.0.1:9/redirect-target")],
                b"",
            );
        }
        Scenario::Partial => {
            let body = br#"{"partialSuccess":{"rejectedLogRecords":"1","errorMessage":"PARTIAL_MESSAGE_CANARY"}}"#;
            write_response(
                &mut stream,
                200,
                "OK",
                &[("Content-Type", "application/json; charset=utf-8")],
                body,
            );
        }
        Scenario::BadRequest => {
            write_response(
                &mut stream,
                400,
                "Bad Request",
                &[("Content-Type", "text/plain")],
                b"COLLECTOR_BODY_CANARY",
            );
        }
        Scenario::Stalled => {
            thread::sleep(Duration::from_millis(500));
        }
    }
}

fn collector_source(config: &Value) -> String {
    format!(
        "globalThis.__OTEL_E2E_CONFIG = {};\n{}",
        serde_json::to_string(config).expect("serialize config"),
        include_str!("../js/otel/collector.js")
    )
}

fn run_cli_with_config(
    config: &Value,
    env: &[(&str, &str)],
    timeout: Duration,
) -> (Output, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("otel-e2e.js");
    fs::write(&script, collector_source(config)).expect("write collector script");
    let mut command = clean_command();
    command.current_dir(dir.path()).arg(&script);
    for (name, value) in env {
        command.env(name, value);
    }
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn CLI");
    let output = wait_child(child, timeout);
    let keep = dir.keep();
    (output, keep)
}

fn run_cli_config(config: &Value, timeout: Duration) -> Output {
    run_cli_with_config(config, &[], timeout).0
}

fn clean_command() -> Command {
    let mut command = Command::new(BIN);
    command.env_clear();
    if let Ok(path) = std::env::var("PATH") {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    {
        for key in ["SystemRoot", "TEMP", "TMP", "USERPROFILE"] {
            if let Ok(value) = std::env::var(key) {
                command.env(key, value);
            }
        }
    }
    command.env_remove("OTEL_EXPORTER_OTLP_ENDPOINT");
    command.env_remove("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT");
    command.env_remove("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT");
    command.env_remove("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT");
    command.env_remove("HTTPS_PROXY");
    command.env_remove("HTTP_PROXY");
    command
}

fn wait_child(mut child: Child, timeout: Duration) -> Output {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait().expect("wait for CLI") {
            Some(status) => {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                if let Some(mut pipe) = child.stdout.take() {
                    let _ = pipe.read_to_end(&mut stdout);
                }
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_end(&mut stderr);
                }
                return Output {
                    status,
                    stdout,
                    stderr,
                };
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("CLI did not exit within {timeout:?}");
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stats_from_output(output: &Output) -> Option<Value> {
    let text = stdout_text(output);
    text.lines()
        .find_map(|line| line.strip_prefix("OTEL_STATS "))
        .and_then(|json| serde_json::from_str(json).ok())
}

fn decompress(request: &CapturedRequest) -> Vec<u8> {
    match request.headers.get("content-encoding").map(String::as_str) {
        Some("gzip") => {
            let mut decoder = GzDecoder::new(request.body.as_slice());
            let mut out = Vec::new();
            decoder.read_to_end(&mut out).expect("valid gzip member");
            out
        }
        Some(other) => panic!("unexpected Content-Encoding {other}"),
        None => request.body.clone(),
    }
}

fn attr_map(attrs: &Value) -> BTreeMap<String, Value> {
    let mut map = BTreeMap::new();
    for item in attrs.as_array().expect("attribute array") {
        let key = item["key"].as_str().expect("attribute key").to_owned();
        let value = item["value"].clone();
        map.insert(key, value);
    }
    map
}

fn verify_resource<'a>(envelope: &'a Value, resource_key: &str, scope_key: &str) -> &'a Value {
    let spans = envelope[resource_key].as_array().expect("resource array");
    assert_eq!(spans.len(), 1, "one resource per request");
    let resource = &spans[0]["resource"];
    let attrs = attr_map(&resource["attributes"]);
    assert_eq!(
        attrs["service.name"]["stringValue"].as_str(),
        Some("collector-test")
    );
    assert_eq!(
        attrs["service.version"]["stringValue"].as_str(),
        Some("9.9.9")
    );
    let scopes = spans[0][scope_key].as_array().expect("scope array");
    assert_eq!(scopes.len(), 1);
    &spans[0][scope_key][0]
}

fn verify_json_request(request: &CapturedRequest, body: &[u8]) {
    let text = std::str::from_utf8(body).expect("UTF-8 JSON");
    assert!(!text.contains("SYNTHETIC_SECRET_CANARY_7f3a"), "secret canary leaked");
    assert!(!text.contains("SYNTHETIC_KEY_CANARY_9c1e"), "key canary leaked");
    let root: Value = serde_json::from_slice(body).expect("valid JSON body");
    match request.path.as_str() {
        "/exact/logs" => {
            let scope = verify_resource(&root, "resourceLogs", "scopeLogs");
            assert_eq!(scope["scope"]["name"].as_str(), Some("collector.app"));
            let records = scope["logRecords"].as_array().expect("log records");
            let record = records
                .iter()
                .find(|r| r["body"]["stringValue"].as_str() == Some("cart checked"))
                .expect("cart checked log record");
            assert_eq!(record["severityNumber"], 9);
            assert_eq!(record["severityText"], "INFO");
            let attrs = attr_map(&record["attributes"]);
            assert_eq!(attrs["password"]["stringValue"].as_str(), Some("[REDACTED]"));
            assert_eq!(attrs["api_key"]["stringValue"].as_str(), Some("[REDACTED]"));
            assert_eq!(attrs["note"]["stringValue"].as_str(), Some("visible"));
            let collision = attrs["collision"]["kvlistValue"]["values"]
                .as_array()
                .expect("colliding object must remain a kvlist");
            assert_eq!(collision.len(), 2, "kvlist envelope pair entries");
            assert!(attrs["collision"].get("intValue").is_none(), "must not become int");
            let collision_map: BTreeMap<&str, &Value> = collision
                .iter()
                .map(|entry| {
                    (
                        entry["key"].as_str().expect("kvlist key"),
                        &entry["value"],
                    )
                })
                .collect();
            assert_eq!(
                collision_map["$vaelOtelType"]["stringValue"].as_str(),
                Some("bigint")
            );
            assert_eq!(collision_map["value"]["stringValue"].as_str(), Some("123"));
            let collision_bytes = attrs["collisionBytes"]["kvlistValue"]["values"]
                .as_array()
                .expect("colliding bytes object must remain kvlist");
            assert_eq!(collision_bytes.len(), 2);
            assert!(attrs["collisionBytes"].get("bytesValue").is_none());
            let nested = attrs["collisionNested"]["kvlistValue"]["values"]
                .as_array()
                .expect("nested colliding object kvlist");
            assert_eq!(nested.len(), 1);
            assert_eq!(nested[0]["key"].as_str(), Some("inner"));
            assert!(nested[0]["value"]["kvlistValue"]["values"].is_array());
            let trace_id = record["traceId"].as_str().expect("traceId hex");
            let span_id = record["spanId"].as_str().expect("spanId hex");
            assert_eq!(trace_id.len(), 32, "traceId must be 32 lowercase hex characters");
            let _ = span_id;
            assert!(record["observedTimeUnixNano"].is_string());
        }
        "/tenant/v1/traces" => {
            let scope = verify_resource(&root, "resourceSpans", "scopeSpans");
            assert_eq!(scope["scope"]["name"].as_str(), Some("vael:trace"));
            let spans = scope["spans"].as_array().expect("spans");
            let root_span = spans
                .iter()
                .find(|s| s["name"].as_str() == Some("root"))
                .expect("root span");
            let child_span = spans
                .iter()
                .find(|s| s["name"].as_str() == Some("child"))
                .expect("child span");
            assert_eq!(child_span["parentSpanId"], root_span["spanId"]);
            assert_eq!(root_span["traceId"], child_span["traceId"]);
            assert_eq!(root_span["attributes"].as_array().unwrap().iter().count() > 0, true);
            assert!(
                root_span["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["name"].as_str() == Some("root-event"))
            );
            let root_attrs = attr_map(&root_span["attributes"]);
            assert_eq!(root_attrs["password"]["stringValue"].as_str(), Some("[REDACTED]"));
            assert_eq!(root_attrs["component"]["stringValue"].as_str(), Some("collector"));
            assert!(root_attrs["collision"]["kvlistValue"]["values"].is_array());
            assert!(root_attrs["collision"].get("intValue").is_none());
            assert!(root_span["startTimeUnixNano"].is_string());
        }
        "/tenant/v1/metrics" => {
            let scope = verify_resource(&root, "resourceMetrics", "scopeMetrics");
            assert_eq!(scope["scope"]["name"].as_str(), Some("collector.meter"));
            let metrics = scope["metrics"].as_array().expect("metrics");
            let find = |name: &str| {
                metrics
                    .iter()
                    .find(|m| m["name"].as_str() == Some(name))
                    .unwrap_or_else(|| panic!("missing metric {name}"))
            };
            let counter = find("items_total");
            let point = &counter["sum"]["dataPoints"][0];
            assert_eq!(point["asDouble"].as_f64(), Some(9.0));
            assert_eq!(counter["sum"]["aggregationTemporality"], 2);
            assert_eq!(counter["sum"]["isMonotonic"], true);
            let updown = find("queue_depth");
            assert_eq!(updown["sum"]["dataPoints"][0]["asDouble"].as_f64(), Some(-2.0));
            let gauge = find("temperature");
            assert_eq!(gauge["gauge"]["dataPoints"][0]["asDouble"].as_f64(), Some(21.5));
            let observable = find("observed_load");
            assert_eq!(observable["gauge"]["dataPoints"][0]["asDouble"].as_f64(), Some(42.0));
            let histogram = find("latency_ms");
            let hp = &histogram["histogram"]["dataPoints"][0];
            assert_eq!(hp["count"].as_str(), Some("3"));
            assert_eq!(hp["sum"].as_f64(), Some(12.0));
            assert_eq!(hp["min"].as_f64(), Some(1.0));
            assert_eq!(hp["max"].as_f64(), Some(8.0));
            let buckets: Vec<&str> = hp["bucketCounts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(buckets, vec!["1", "1", "1"]);
            let bounds: Vec<f64> = hp["explicitBounds"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            assert_eq!(bounds, vec![1.0, 5.0]);
        }
        other => panic!("unexpected request path {other}"),
    }
}

#[allow(dead_code)]
#[derive(Debug)]
enum ProtoField {
    Varint(u64),
    Fixed64(u64),
    Bytes(Vec<u8>),
    Fixed32(u32),
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in 0..10 {
        let byte = *bytes.get(*pos)?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << (shift * 7);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn parse_proto(bytes: &[u8]) -> Option<Vec<(u64, ProtoField)>> {
    let mut pos = 0;
    let mut fields = Vec::new();
    while pos < bytes.len() {
        let tag = read_varint(bytes, &mut pos)?;
        let number = tag >> 3;
        if number == 0 {
            return None;
        }
        let wire = tag & 7;
        let value = match wire {
            0 => ProtoField::Varint(read_varint(bytes, &mut pos)?),
            1 => {
                let slice = bytes.get(pos..pos + 8)?;
                pos += 8;
                ProtoField::Fixed64(u64::from_le_bytes(slice.try_into().ok()?))
            }
            2 => {
                let len = usize::try_from(read_varint(bytes, &mut pos)?).ok()?;
                let slice = bytes.get(pos..pos + len)?;
                pos += len;
                ProtoField::Bytes(slice.to_vec())
            }
            5 => {
                let slice = bytes.get(pos..pos + 4)?;
                pos += 4;
                ProtoField::Fixed32(u32::from_le_bytes(slice.try_into().ok()?))
            }
            _ => return None,
        };
        fields.push((number, value));
    }
    Some(fields)
}

fn collect_proto_strings(bytes: &[u8], depth: usize, out: &mut Vec<String>) {
    if depth > 8 {
        return;
    }
    let Some(fields) = parse_proto(bytes) else {
        return;
    };
    for (_, value) in fields {
        if let ProtoField::Bytes(bytes) = value {
            if let Ok(text) = std::str::from_utf8(&bytes) {
                if !text.is_empty() && text.chars().all(|c| !c.is_control() || c == '\t' || c == '\n') {
                    out.push(text.to_owned());
                }
            }
            collect_proto_strings(&bytes, depth + 1, out);
        }
    }
}

fn verify_protobuf_request(request: &CapturedRequest, body: &[u8]) {
    assert!(!body.is_empty(), "protobuf body nonempty");
    assert_eq!(body[0], 0x0a, "envelope field 1 length-delimited");
    let fields = parse_proto(body).expect("valid protobuf request");
    assert!(fields.iter().any(|(number, _)| *number == 1));
    let mut strings = Vec::new();
    collect_proto_strings(body, 0, &mut strings);
    let joined = strings.join("\n");
    assert!(!joined.contains("SYNTHETIC_SECRET_CANARY_7f3a"), "secret canary leaked");
    assert!(!joined.contains("SYNTHETIC_KEY_CANARY_9c1e"), "key canary leaked");
    assert!(joined.contains("service.name"));
    assert!(joined.contains("collector-test"));
    match request.path.as_str() {
        "/exact/logs" => {
            assert!(joined.contains("cart checked"));
            assert!(joined.contains("password"));
            assert!(joined.contains("[REDACTED]"));
            assert!(joined.contains("INFO"));
            assert!(joined.contains("$vaelOtelType"));
            assert!(joined.contains("bigint"));
        }
        "/tenant/v1/traces" => {
            assert!(joined.contains("root"));
            assert!(joined.contains("child"));
            assert!(joined.contains("root-event"));
            assert!(joined.contains("component"));
            assert!(joined.contains("$vaelOtelType"));
        }
        "/tenant/v1/metrics" => {
            assert!(joined.contains("collector.meter"));
            assert!(joined.contains("items_total"));
            assert!(joined.contains("queue_depth"));
            assert!(joined.contains("temperature"));
            assert!(joined.contains("observed_load"));
            assert!(joined.contains("latency_ms"));
        }
        other => panic!("unexpected request path {other}"),
    }
}

fn verify_request_headers(request: &CapturedRequest, protocol: &str, compression: &str) {
    assert_eq!(request.method, "POST");
    let expected = if protocol == "http/json" {
        "application/json"
    } else {
        "application/x-protobuf"
    };
    assert_eq!(request.headers.get("content-type").map(String::as_str), Some(expected));
    assert_eq!(request.headers.get("accept").map(String::as_str), Some(expected));
    assert_eq!(request.headers.get("accept-encoding").map(String::as_str), Some("identity"));
    if compression == "gzip" {
        assert_eq!(request.headers.get("content-encoding").map(String::as_str), Some("gzip"));
    } else {
        assert!(!request.headers.contains_key("content-encoding"));
    }
    if let Some(length) = request.headers.get("content-length") {
        assert_eq!(length.parse::<usize>().ok(), Some(request.body.len()));
    } else {
        panic!("missing Content-Length header");
    }
    let ua = request.headers.get("user-agent").expect("User-Agent header");
    assert!(ua.starts_with("vaeljs-otlp/"), "user agent: {ua}");
}

#[test]
fn collector_formats_roundtrip_on_real_binary() {
    for protocol in ["http/protobuf", "http/json"] {
        for compression in ["gzip", "none"] {
            let server = TestServer::start(Scenario::Normal);
            let config = serde_json::json!({
                "mode": "normal",
                "base": server.base(),
                "protocol": protocol,
                "compression": compression,
            });
            let output = run_cli_config(&config, Duration::from_secs(15));
            assert_eq!(
                output.status.code(),
                Some(0),
                "{protocol}/{compression}: stdout={} stderr={}",
                stdout_text(&output),
                stderr_text(&output)
            );
            assert!(stdout_text(&output).contains("OTEL_COLLECTOR_OK"));
            let requests = server.take_requests();
            let mut paths = std::collections::BTreeSet::new();
            for request in &requests {
                verify_request_headers(request, protocol, compression);
                assert!(
                    matches!(
                        request.path.as_str(),
                        "/tenant/v1/traces" | "/tenant/v1/metrics" | "/exact/logs"
                    ),
                    "unexpected path {}",
                    request.path
                );
                paths.insert(request.path.clone());
                let body = decompress(request);
                if protocol == "http/json" {
                    verify_json_request(request, &body);
                } else {
                    verify_protobuf_request(request, &body);
                }
            }
            for expected in ["/tenant/v1/traces", "/tenant/v1/metrics", "/exact/logs"] {
                assert!(paths.contains(expected), "{protocol}/{compression}: missing {expected}");
            }
        }
    }
}

#[test]
fn env_only_lane_uses_controlled_environment_on_real_binary() {
    let server = TestServer::start(Scenario::Normal);
    let base = server.base();
    let endpoint = format!("{base}/tenant");
    let logs_endpoint = format!("{base}/exact/logs");
    let config = serde_json::json!({ "mode": "env", "useEnv": true });
    let output = run_cli_with_config(
        &config,
        &[
            ("OTEL_EXPORTER_OTLP_ENDPOINT", &endpoint),
            ("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT", &logs_endpoint),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/json"),
            ("OTEL_EXPORTER_OTLP_COMPRESSION", "none"),
            ("OTEL_SERVICE_NAME", "env-service"),
            ("OTEL_RESOURCE_ATTRIBUTES", "deployment.environment.name=ci,service.version=7.7.7"),
        ],
        Duration::from_secs(15),
    )
    .0;
    assert_eq!(output.status.code(), Some(0), "stderr={}", stderr_text(&output));
    let requests = server.take_requests();
    assert!(requests.iter().any(|r| r.path == "/exact/logs"));
    assert!(requests.iter().any(|r| r.path == "/tenant/v1/traces"));
    let logs = requests
        .iter()
        .find(|r| r.path == "/exact/logs")
        .expect("logs request");
    let root: Value = serde_json::from_slice(&decompress(logs)).expect("JSON logs");
    let resource = &root["resourceLogs"][0]["resource"];
    let attrs = attr_map(&resource["attributes"]);
    assert_eq!(attrs["service.name"]["stringValue"].as_str(), Some("env-service"));
    assert_eq!(
        attrs["deployment.environment.name"]["stringValue"].as_str(),
        Some("ci")
    );
    assert_eq!(attrs["service.version"]["stringValue"].as_str(), Some("7.7.7"));
}

#[test]
fn default_denied_loopback_sends_nothing_on_real_binary() {
    let server = TestServer::start(Scenario::Normal);
    let config = serde_json::json!({ "mode": "denied", "base": server.base() });
    let output = run_cli_config(&config, Duration::from_secs(10));
    assert_eq!(output.status.code(), Some(0), "stderr={}", stderr_text(&output));
    assert!(stdout_text(&output).contains("OTEL_DENIED_OK"));
    assert!(server.take_requests().is_empty(), "denied loopback was contacted");
}

#[test]
fn retry_after_zero_then_success_on_real_binary() {
    let server = TestServer::start(Scenario::RetryAfter);
    let config = serde_json::json!({
        "mode": "retry",
        "base": server.base(),
        "protocol": "http/json",
        "compression": "none",
    });
    let output = run_cli_config(&config, Duration::from_secs(15));
    assert_eq!(output.status.code(), Some(0), "stderr={}", stderr_text(&output));
    let stats = stats_from_output(&output).expect("OTEL_STATS line");
    let retries = ["logs", "traces", "metrics"]
        .iter()
        .map(|s| stats[*s]["retries"].as_u64().unwrap_or(0))
        .sum::<u64>();
    assert!(retries >= 1, "no retry counted: {stats}");
    let requests = server.take_requests();
    assert!(requests.len() >= 2, "expected retry requests");
}

#[test]
fn redirect_partial_and_permanent_http_failures_are_bounded() {
    let server = TestServer::start(Scenario::Redirect);
    let config = serde_json::json!({
        "mode": "redirect",
        "base": server.base(),
        "protocol": "http/json",
        "compression": "none",
    });
    let output = run_cli_config(&config, Duration::from_secs(10));
    assert_eq!(output.status.code(), Some(0), "stderr={}", stderr_text(&output));
    assert!(stdout_text(&output).contains("OTEL_REDIRECT_OK"));
    let requests = server.take_requests();
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|r| !r.path.contains("redirect-target")));
    assert!(!stdout_text(&output).contains("REDIRECT_TARGET_CANARY"));
    assert!(!stderr_text(&output).contains("REDIRECT_TARGET_CANARY"));

    let server = TestServer::start(Scenario::Partial);
    let config = serde_json::json!({
        "mode": "partial",
        "base": server.base(),
        "protocol": "http/json",
        "compression": "none",
    });
    let output = run_cli_config(&config, Duration::from_secs(10));
    assert_eq!(output.status.code(), Some(0), "stderr={}", stderr_text(&output));
    assert!(stdout_text(&output).contains("OTEL_PARTIAL_OK"));
    assert!(!stdout_text(&output).contains("PARTIAL_MESSAGE_CANARY"));
    assert!(!stderr_text(&output).contains("PARTIAL_MESSAGE_CANARY"));

    let server = TestServer::start(Scenario::BadRequest);
    let config = serde_json::json!({
        "mode": "bad-request",
        "base": server.base(),
        "protocol": "http/json",
        "compression": "none",
    });
    let output = run_cli_config(&config, Duration::from_secs(10));
    assert_eq!(output.status.code(), Some(0), "stderr={}", stderr_text(&output));
    assert!(stdout_text(&output).contains("OTEL_HTTP400_OK"));
    assert_eq!(server.take_requests().len(), 1, "400 must not be retried");
    assert!(!stdout_text(&output).contains("COLLECTOR_BODY_CANARY"));
    assert!(!stderr_text(&output).contains("COLLECTOR_BODY_CANARY"));
}

#[test]
fn stalled_collector_shutdown_times_out_promptly_on_real_binary() {
    let server = TestServer::start(Scenario::Stalled);
    let config = serde_json::json!({
        "mode": "stalled",
        "base": server.base(),
        "protocol": "http/json",
        "compression": "none",
    });
    let started = Instant::now();
    let output = run_cli_config(&config, Duration::from_secs(8));
    assert_eq!(output.status.code(), Some(0), "stderr={}", stderr_text(&output));
    assert!(stdout_text(&output).contains("OTEL_STALL_OK"));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!server.take_requests().is_empty());
}



#[test]
fn paged_metric_collection_exports_beyond_one_tick_on_real_binary() {
    let server = TestServer::start(Scenario::Normal);
    let config = serde_json::json!({
        "mode": "metrics-paged",
        "base": server.base(),
        "protocol": "http/json",
        "compression": "none",
    });
    let output = run_cli_config(&config, Duration::from_secs(20));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        stdout_text(&output),
        stderr_text(&output)
    );
    assert!(stdout_text(&output).contains("OTEL_PAGED_OK"));
    let stats = stats_from_output(&output).expect("stats line");
    assert!(
        stats["metrics"]["sent"].as_u64().unwrap_or(0) >= 600,
        "stats: {stats}"
    );
}

#[test]
fn aggregate_metric_batch_splits_cleanly_across_chunks_on_real_binary() {
    let server = TestServer::start(Scenario::Normal);
    let config = serde_json::json!({
        "mode": "metrics-split",
        "base": server.base(),
        "protocol": "http/json",
        "compression": "none",
    });
    let output = run_cli_config(&config, Duration::from_secs(20));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        stdout_text(&output),
        stderr_text(&output)
    );
    assert!(stdout_text(&output).contains("OTEL_SPLIT_OK"));
    let requests = server.take_requests();
    let metric_requests: Vec<&CapturedRequest> = requests
        .iter()
        .filter(|request| request.path == "/tenant/v1/metrics")
        .collect();
    assert!(!metric_requests.is_empty(), "expected metrics requests");
    let mut points = 0usize;
    for request in metric_requests {
        let body = decompress(request);
        let root: Value = serde_json::from_slice(&body).expect("valid metrics JSON");
        let metrics = root["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
            .as_array()
            .expect("metrics array");
        points += metrics.len();
    }
    assert!(points >= 120, "metric splitting lost points: {points}");
}

#[test]
fn veto_rejects_before_worker_activation_with_zero_requests() {
    let server = TestServer::start(Scenario::Normal);
    let config = serde_json::json!({
        "mode": "veto",
        "base": server.base(),
    });
    let output = run_cli_config(&config, Duration::from_secs(10));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        stdout_text(&output),
        stderr_text(&output)
    );
    assert!(stdout_text(&output).contains("OTEL_VETO_OK"));
    assert!(
        server.take_requests().is_empty(),
        "vetoed configure must not activate/transmit telemetry"
    );
}

#[test]
fn repeated_flushes_reclaim_control_tickets_on_real_binary() {
    let server = TestServer::start(Scenario::Normal);
    let config = serde_json::json!({
        "mode": "repeat-flush",
        "base": server.base(),
        "protocol": "http/json",
        "compression": "none",
    });
    let output = run_cli_config(&config, Duration::from_secs(15));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        stdout_text(&output),
        stderr_text(&output)
    );
    assert!(stdout_text(&output).contains("OTEL_REPEAT_OK"));
    assert!(!server.take_requests().is_empty());
}

#[test]
fn providers_js_suite_passes_on_real_binary() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().expect("repo root");
    let suite = repo_root.join("tests/js/otel/providers.test.js");
    let output = clean_command()
        .current_dir(repo_root)
        .arg("test")
        .arg(&suite)
        .output()
        .expect("run providers.test.js");
    assert!(
        output.status.success(),
        "providers.test.js failed: stdout={} stderr={}",
        stdout_text(&output),
        stderr_text(&output)
    );
}
