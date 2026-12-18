use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tempfile::tempdir;
use vaeljs_std::fetch::{
    DEFAULT_USER_AGENT, DownloadOptions, DownloadProgress, FetchBody, FetchCancelToken, FetchError,
    FetchErrorCode, FetchMemoryBudget, FetchOptions, FetchRequest, FetchResponse,
    MAX_REQUEST_BODY_BYTES, MAX_REQUEST_HEADERS, RedirectPolicy, Zeroizing, download_sync,
    download_sync_cancellable, fetch_request_sync, fetch_stream_open,
    fetch_stream_open_with_budget, fetch_stream_open_with_deadline, fetch_sync,
    fetch_sync_cancellable,
};

#[derive(Clone, Debug)]
struct CapturedRequest {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
    raw: String,
}

struct ScriptedReply {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    delay: Duration,
    omit_content_length: bool,
}

impl ScriptedReply {
    fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
            body: body.into(),
            delay: Duration::ZERO,
            omit_content_length: false,
        }
    }

    fn json(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: body.into(),
            delay: Duration::ZERO,
            omit_content_length: false,
        }
    }

    fn redirect(status: u16, location: impl Into<String>) -> Self {
        Self {
            status,
            reason: "Redirect",
            headers: vec![("Location".to_owned(), location.into())],
            body: Vec::new(),
            delay: Duration::ZERO,
            omit_content_length: false,
        }
    }
}

struct TestServer {
    addr: SocketAddr,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    fn spawn<F>(max_requests: usize, handler: F) -> Self
    where
        F: Fn(usize, &CapturedRequest) -> ScriptedReply + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_bg = Arc::clone(&captured);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);

        let handle = thread::spawn(move || {
            for idx in 0..max_requests {
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(_) => break,
                };
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let req = read_http_request(&mut stream);
                let reply = handler(idx, &req);
                captured_bg.lock().unwrap().push(req);
                if !reply.delay.is_zero() {
                    thread::sleep(reply.delay);
                }
                let _ = write_http_reply(&mut stream, &reply);
                let _ = stream.shutdown(Shutdown::Both);
            }
        });

        Self {
            addr,
            captured,
            shutdown,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.captured.lock().unwrap().clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            // Wake blocked accept if fewer requests were sent than `max_requests`.
            self.shutdown.store(true, Ordering::Release);
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(500));
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> CapturedRequest {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    let _ = reader.read_line(&mut request_line);
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("").to_owned();

    let mut headers = HashMap::new();
    let mut raw = request_line.clone();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line).unwrap_or(0);
        raw.push_str(&line);
        if bytes == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let key = name.trim().to_ascii_lowercase();
            let val = value.trim().to_owned();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        let _ = reader.read_exact(&mut body);
    }

    CapturedRequest {
        method,
        target,
        headers,
        body,
        raw,
    }
}

fn write_http_reply(stream: &mut TcpStream, reply: &ScriptedReply) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {} {}\r\n", reply.status, reply.reason);
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !reply.omit_content_length {
        head.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&reply.body)?;
    stream.flush()
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[test]
fn ssrf_and_url_policy_reject_private_targets_and_credentials() {
    let opts = FetchOptions::default();

    let ssrf_urls = [
        "http://127.0.0.1/secret",
        "http://[::1]/secret",
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.1/internal",
        "http://100.64.0.1/cgnat",
        "http://[::ffff:127.0.0.1]/mapped",
        "http://[64:ff9b::7f00:1]/nat64",
        "http://localhost:8080/admin",
        "http://0.0.0.0/",
        "http://172.16.0.5/",
        "http://192.168.1.10/",
        "http://[fe80::1]/",
        "http://[fc00::1]/",
        "http://255.255.255.255/",
    ];
    for url in ssrf_urls {
        let err = fetch_sync(url, &opts).unwrap_err();
        assert_eq!(
            err.code(),
            FetchErrorCode::SsrfBlocked,
            "expected SsrfBlocked for {url}, got {err:?}"
        );
    }

    let invalid_urls = [
        "file:///etc/passwd",
        "ftp://example.com/resource",
        "https://alice:s3cr3t-pw@example.com/private?secret=xyz",
        "not-a-url",
    ];
    for url in invalid_urls {
        let err = fetch_sync(url, &opts).unwrap_err();
        assert_eq!(
            err.code(),
            FetchErrorCode::InvalidUrl,
            "expected InvalidUrl for {url}, got {err:?}"
        );
        let msg = format!("{err} {err:?}");
        assert!(!msg.contains("alice"));
        assert!(!msg.contains("s3cr3t-pw"));
        assert!(!msg.contains("secret=xyz"));
    }
}

#[test]
fn fetch_get_query_headers_and_bearer_redaction() {
    let server = TestServer::spawn(1, |_, _| {
        let mut reply = ScriptedReply::ok(b"hello vael");
        reply.headers.push(("X-Multi".to_owned(), "one".to_owned()));
        reply.headers.push(("X-Multi".to_owned(), "two".to_owned()));
        reply
    });

    let opts = FetchOptions {
        allow_private_ips: true,
        query: vec![
            ("q".to_owned(), "hello world".to_owned()),
            ("api_key".to_owned(), "top-secret-query".to_owned()),
        ],
        headers: vec![
            ("X-Trace".to_owned(), "trace-42".to_owned()),
            (
                "Cookie".to_owned(),
                "session=super-secret-cookie".to_owned(),
            ),
        ],
        bearer_token: Some(Zeroizing::new("bearer-secret-999".to_owned())),
        ..Default::default()
    };

    let debug_repr = format!("{opts:?}");
    assert!(!debug_repr.contains("bearer-secret-999"));
    assert!(!debug_repr.contains("super-secret-cookie"));
    assert!(!debug_repr.contains("top-secret-query"));
    assert!(debug_repr.contains("[REDACTED]"));

    let resp = fetch_sync(&server.url("/items"), &opts).unwrap();
    assert_eq!(resp.status, 200);
    assert!(resp.ok);
    assert!(!resp.redirected);
    assert_eq!(resp.text().unwrap(), "hello vael");
    assert_eq!(resp.header("content-type"), Some("text/plain"));
    assert_eq!(resp.header_values("x-multi"), vec!["one", "two"]);

    let captured = server.requests();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].method, "GET");
    assert_eq!(
        captured[0].target,
        "/items?q=hello+world&api_key=top-secret-query"
    );
    assert_eq!(
        captured[0].headers.get("authorization").map(String::as_str),
        Some("Bearer bearer-secret-999")
    );
    assert_eq!(
        captured[0].headers.get("user-agent").map(String::as_str),
        Some(concat!("vaeljs/", env!("CARGO_PKG_VERSION")))
    );
    assert_eq!(
        captured[0].headers.get("x-trace").map(String::as_str),
        Some("trace-42")
    );
}

#[test]
fn explicit_authorization_header_takes_precedence_over_bearer_token() {
    let server = TestServer::spawn(1, |_, _| ScriptedReply::ok(b"ok"));
    let opts = FetchOptions {
        allow_private_ips: true,
        headers: vec![("authorization".to_owned(), "Basic dXNlcjpwYXNz".to_owned())],
        bearer_token: Some(Zeroizing::new("ignored-token".to_owned())),
        ..Default::default()
    };

    let resp = fetch_sync(&server.url("/auth"), &opts).unwrap();
    assert_eq!(resp.status, 200);
    let captured = server.requests();
    assert_eq!(
        captured[0].headers.get("authorization").map(String::as_str),
        Some("Basic dXNlcjpwYXNz")
    );
}

#[test]
fn post_json_sets_content_type_and_parses_json_response() {
    let server = TestServer::spawn(1, |_, req| {
        assert_eq!(req.method, "POST");
        assert_eq!(
            req.headers.get("content-type").map(String::as_str),
            Some("application/json; charset=utf-8")
        );
        let parsed: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(parsed["hello"], "world");
        ScriptedReply::json(br#"{"accepted":true,"count":3}"#)
    });

    let opts = FetchOptions {
        method: "post".to_owned(),
        allow_private_ips: true,
        body: FetchBody::Json(serde_json::json!({ "hello": "world" })),
        ..Default::default()
    };

    let resp = fetch_request_sync(&FetchRequest::new(server.url("/submit"), opts)).unwrap();
    assert_eq!(resp.status, 200);
    let val = resp.json_value().unwrap();
    assert_eq!(val["accepted"], true);
    assert_eq!(val["count"], 3);
}

#[test]
fn cross_origin_redirect_strips_authorization_proxy_auth_and_cookie() {
    let target_server = TestServer::spawn(1, |_, req| {
        assert!(!req.headers.contains_key("authorization"));
        assert!(!req.headers.contains_key("proxy-authorization"));
        assert!(!req.headers.contains_key("cookie"));
        assert_eq!(
            req.headers.get("x-keep").map(String::as_str),
            Some("still-here")
        );
        ScriptedReply::ok(b"final-destination")
    });

    let target_url = target_server.url("/final");
    let origin_server = TestServer::spawn(1, move |_, req| {
        assert_eq!(
            req.headers.get("authorization").map(String::as_str),
            Some("Bearer cross-origin-secret")
        );
        assert_eq!(
            req.headers.get("proxy-authorization").map(String::as_str),
            Some("Basic cHJveHk=")
        );
        assert_eq!(
            req.headers.get("cookie").map(String::as_str),
            Some("sid=secret-cookie")
        );
        ScriptedReply::redirect(302, target_url.clone())
    });

    let opts = FetchOptions {
        allow_private_ips: true,
        bearer_token: Some(Zeroizing::new("cross-origin-secret".to_owned())),
        headers: vec![
            (
                "Proxy-Authorization".to_owned(),
                "Basic cHJveHk=".to_owned(),
            ),
            ("Cookie".to_owned(), "sid=secret-cookie".to_owned()),
            ("X-Keep".to_owned(), "still-here".to_owned()),
        ],
        ..Default::default()
    };

    let resp = fetch_sync(&origin_server.url("/start"), &opts).unwrap();
    assert!(resp.redirected);
    assert_eq!(resp.url, target_server.url("/final"));
    assert_eq!(resp.text().unwrap(), "final-destination");
}

#[test]
fn redirect_method_and_body_rewrites_follow_fetch_semantics() {
    // 303 rewrites POST -> GET and drops body + Content-Type + Content-Length.
    let server_303 = TestServer::spawn(2, |idx, req| match idx {
        0 => {
            assert_eq!(req.method, "POST");
            assert_eq!(req.body, br#"{"a":1}"#);
            ScriptedReply::redirect(303, "/after-303")
        }
        _ => {
            assert_eq!(req.method, "GET");
            assert!(req.body.is_empty());
            assert!(!req.headers.contains_key("content-type"));
            assert!(!req.headers.contains_key("content-length"));
            ScriptedReply::ok(b"rewritten")
        }
    });

    let opts_303 = FetchOptions {
        method: "POST".to_owned(),
        allow_private_ips: true,
        body: FetchBody::Json(serde_json::json!({"a": 1})),
        ..Default::default()
    };
    let resp_303 = fetch_sync(&server_303.url("/post"), &opts_303).unwrap();
    assert!(resp_303.redirected);
    assert_eq!(resp_303.text().unwrap(), "rewritten");

    // 307 preserves POST, body, and Content-Type.
    let server_307 = TestServer::spawn(2, |idx, req| match idx {
        0 => ScriptedReply::redirect(307, "/after-307"),
        _ => {
            assert_eq!(req.method, "POST");
            assert_eq!(req.body, b"preserve-me");
            assert_eq!(
                req.headers.get("content-type").map(String::as_str),
                Some("text/plain")
            );
            ScriptedReply::ok(b"preserved")
        }
    });

    let opts_307 = FetchOptions {
        method: "POST".to_owned(),
        allow_private_ips: true,
        headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
        body: FetchBody::Text("preserve-me".to_owned()),
        ..Default::default()
    };
    let resp_307 = fetch_sync(&server_307.url("/post"), &opts_307).unwrap();
    assert!(resp_307.redirected);
    assert_eq!(resp_307.text().unwrap(), "preserved");
}

#[test]
fn redirect_limit_enforced_as_too_many_redirects() {
    let server = TestServer::spawn(3, |idx, _| {
        ScriptedReply::redirect(302, format!("/hop/{}", idx + 1))
    });

    let opts = FetchOptions {
        allow_private_ips: true,
        max_redirects: 2,
        query: vec![("token".to_owned(), "secret-val".to_owned())],
        ..Default::default()
    };

    let err = fetch_sync(&server.url("/hop/0"), &opts).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::TooManyRedirects);
    let rendered = format!("{err} {err:?}");
    assert!(!rendered.contains("secret-val"));
}

#[test]
fn max_response_bytes_enforced_for_declared_and_streamed_bodies() {
    let declared_server = TestServer::spawn(1, |_, _| ScriptedReply::ok(vec![b'x'; 256]));
    let opts = FetchOptions {
        allow_private_ips: true,
        max_response_bytes: 128,
        ..Default::default()
    };
    let err = fetch_sync(&declared_server.url("/big"), &opts).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::BodyTooLarge);

    let streamed_server = TestServer::spawn(1, |_, _| {
        let mut reply = ScriptedReply::ok(vec![b'y'; 256]);
        reply.omit_content_length = true;
        reply
    });
    let err = fetch_sync(&streamed_server.url("/stream"), &opts).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::BodyTooLarge);
}

#[test]
fn validation_rejects_crlf_headers_invalid_methods_and_bad_bounds() {
    let bad_header_name = FetchOptions {
        allow_private_ips: true,
        headers: vec![("Bad Header".to_owned(), "ok".to_owned())],
        ..Default::default()
    };
    assert_eq!(
        fetch_sync("http://127.0.0.1:1/", &bad_header_name)
            .unwrap_err()
            .code(),
        FetchErrorCode::InvalidOption
    );

    let crlf_header_val = FetchOptions {
        allow_private_ips: true,
        headers: vec![("X-Test".to_owned(), "val\r\nEvil: injected".to_owned())],
        ..Default::default()
    };
    assert_eq!(
        fetch_sync("http://127.0.0.1:1/", &crlf_header_val)
            .unwrap_err()
            .code(),
        FetchErrorCode::InvalidOption
    );

    let nul_bearer = FetchOptions {
        allow_private_ips: true,
        bearer_token: Some(Zeroizing::new("abc\0def".to_owned())),
        ..Default::default()
    };
    assert_eq!(
        fetch_sync("http://127.0.0.1:1/", &nul_bearer)
            .unwrap_err()
            .code(),
        FetchErrorCode::InvalidOption
    );

    let bad_method = FetchOptions {
        method: "TRACE".to_owned(),
        allow_private_ips: true,
        ..Default::default()
    };
    assert_eq!(
        fetch_sync("http://127.0.0.1:1/", &bad_method)
            .unwrap_err()
            .code(),
        FetchErrorCode::InvalidOption
    );

    let get_with_body = FetchOptions {
        method: "GET".to_owned(),
        body: FetchBody::Text("nope".to_owned()),
        allow_private_ips: true,
        ..Default::default()
    };
    assert_eq!(
        fetch_sync("http://127.0.0.1:1/", &get_with_body)
            .unwrap_err()
            .code(),
        FetchErrorCode::InvalidOption
    );

    let zero_timeout = FetchOptions {
        timeout: Duration::ZERO,
        allow_private_ips: true,
        ..Default::default()
    };
    assert_eq!(
        fetch_sync("http://127.0.0.1:1/", &zero_timeout)
            .unwrap_err()
            .code(),
        FetchErrorCode::InvalidOption
    );
}

#[test]
fn download_sync_streams_verifies_sha256_and_reports_progress() {
    // 200 KiB payload (> 3 chunks of 64 KiB).
    let payload: Vec<u8> = (0..(200 * 1024)).map(|i| (i % 251) as u8).collect();
    let expected_hex = sha256_hex(&payload);

    let payload_clone = payload.clone();
    let server = TestServer::spawn(1, move |_, _| {
        let mut reply = ScriptedReply::ok(payload_clone.clone());
        reply.headers = vec![
            (
                "Content-Type".to_owned(),
                "application/octet-stream".to_owned(),
            ),
            ("ETag".to_owned(), "\"abc123\"".to_owned()),
        ];
        reply
    });

    let dir = tempdir().unwrap();
    let dest = dir.path().join("artifact.bin");
    let opts = DownloadOptions {
        allow_private_ips: true,
        expected_sha256: Some(expected_hex.to_ascii_uppercase()),
        ..Default::default()
    };

    let mut progress_events: Vec<DownloadProgress> = Vec::new();
    let mut cb = |p: DownloadProgress| progress_events.push(p);
    let result = download_sync(&server.url("/artifact.bin"), &dest, &opts, Some(&mut cb)).unwrap();

    assert_eq!(result.path, dest);
    assert_eq!(result.status, 200);
    assert_eq!(result.bytes_written, payload.len() as u64);
    assert_eq!(result.sha256, expected_hex);
    assert_eq!(
        result.content_type.as_deref(),
        Some("application/octet-stream")
    );
    assert_eq!(result.etag.as_deref(), Some("\"abc123\""));
    assert_eq!(std::fs::read(&dest).unwrap(), payload);

    assert!(progress_events.len() >= 2);
    assert_eq!(
        progress_events.last().unwrap().bytes_written,
        payload.len() as u64
    );
    assert_eq!(
        progress_events.last().unwrap().total_bytes,
        Some(payload.len() as u64)
    );

    // No leftover temp files.
    let entries: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["artifact.bin".to_owned()]);
}

#[test]
fn download_sync_cleans_up_temp_on_sha256_mismatch_max_bytes_and_http_error() {
    let payload = b"actual-server-bytes".to_vec();
    let wrong_sha = "0".repeat(64);

    // 1. Checksum mismatch deletes temp file and does not create dest.
    let p1 = payload.clone();
    let server1 = TestServer::spawn(1, move |_, _| ScriptedReply::ok(p1.clone()));
    let dir = tempdir().unwrap();
    let dest1 = dir.path().join("bad-sha.bin");
    let opts1 = DownloadOptions {
        allow_private_ips: true,
        expected_sha256: Some(wrong_sha),
        ..Default::default()
    };
    let err1 = download_sync(&server1.url("/file"), &dest1, &opts1, None).unwrap_err();
    assert_eq!(err1.code(), FetchErrorCode::ChecksumMismatch);
    assert!(!dest1.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    // 2. Streaming max_bytes overflow deletes temp file and does not create dest.
    let server2 = TestServer::spawn(1, |_, _| {
        let mut reply = ScriptedReply::ok(vec![b'z'; 1024]);
        reply.omit_content_length = true;
        reply
    });
    let dest2 = dir.path().join("too-big.bin");
    let opts2 = DownloadOptions {
        allow_private_ips: true,
        max_bytes: 512,
        ..Default::default()
    };
    let err2 = download_sync(&server2.url("/big"), &dest2, &opts2, None).unwrap_err();
    assert_eq!(err2.code(), FetchErrorCode::BodyTooLarge);
    assert!(!dest2.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    // 3. Non-2xx HTTP status returns FetchError::HttpStatus with redacted query.
    let server3 = TestServer::spawn(1, |_, _| ScriptedReply {
        status: 404,
        reason: "Not Found",
        headers: Vec::new(),
        body: b"missing".to_vec(),
        delay: Duration::ZERO,
        omit_content_length: false,
    });
    let dest3 = dir.path().join("missing.bin");
    let opts3 = DownloadOptions {
        allow_private_ips: true,
        query: vec![("sig".to_owned(), "secret-signature".to_owned())],
        ..Default::default()
    };
    let err3 = download_sync(&server3.url("/missing"), &dest3, &opts3, None).unwrap_err();
    assert_eq!(err3.code(), FetchErrorCode::HttpStatus);
    assert!(matches!(err3, FetchError::HttpStatus { status: 404, .. }));
    let err3_str = format!("{err3} {err3:?}");
    assert!(!err3_str.contains("secret-signature"));
    assert!(!dest3.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn download_with_expiring_deadline_creates_no_staging_leftovers() {
    // Regression (#6): staging creation re-tests liveness
    // (`check_live`) immediately before every creation syscall
    // (Linux `O_TMPFILE`, Unix `mkdirat`/`O_CREAT`, Windows
    // `create_new`), so a download whose deadline expires around
    // staging must fail cleanly and leave the destination
    // directory completely untouched — no dest file, no staging
    // dir/file remnants.
    let server = TestServer::spawn(1, |_, _| {
        let mut reply = ScriptedReply::ok(vec![b'y'; 4096]);
        reply.delay = Duration::from_millis(500);
        reply
    });
    let dir = tempdir().unwrap();
    let dest = dir.path().join("expired.bin");
    let opts = DownloadOptions {
        allow_private_ips: true,
        timeout: Duration::from_millis(1),
        ..Default::default()
    };
    let err = download_sync(&server.url("/slow"), &dest, &opts, None).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::Timeout);
    assert!(!dest.exists());
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "expired download must leave zero staging entries"
    );
}

#[test]
fn download_sync_respects_overwrite_flag_and_validates_sha256_upfront() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join("existing.txt");
    std::fs::write(&dest, b"original").unwrap();

    // overwrite == false fails without touching existing file or hitting network.
    let opts_no_overwrite = DownloadOptions {
        allow_private_ips: true,
        overwrite: false,
        ..Default::default()
    };
    let err =
        download_sync("http://127.0.0.1:1/never", &dest, &opts_no_overwrite, None).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::AlreadyExists);
    assert_eq!(std::fs::read(&dest).unwrap(), b"original");

    // Invalid expected_sha256 fails up front before hitting network.
    let opts_bad_sha = DownloadOptions {
        allow_private_ips: true,
        expected_sha256: Some("not-hex".to_owned()),
        overwrite: true,
        ..Default::default()
    };
    let err = download_sync("http://127.0.0.1:1/never", &dest, &opts_bad_sha, None).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::InvalidOption);

    // overwrite == true atomically replaces existing file.
    let server = TestServer::spawn(1, |_, _| ScriptedReply::ok(b"replaced-content"));
    let opts_overwrite = DownloadOptions {
        allow_private_ips: true,
        overwrite: true,
        ..Default::default()
    };
    let res = download_sync(&server.url("/new"), &dest, &opts_overwrite, None).unwrap();
    assert_eq!(res.bytes_written, b"replaced-content".len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), b"replaced-content");
}

#[cfg(unix)]
#[test]
fn download_sync_rejects_symlink_destination_even_with_overwrite() {
    let dir = tempdir().unwrap();
    let real_target = dir.path().join("target.txt");
    std::fs::write(&real_target, b"do-not-clobber").unwrap();
    let link = dir.path().join("link.txt");
    std::os::unix::fs::symlink(&real_target, &link).unwrap();

    let opts = DownloadOptions {
        allow_private_ips: true,
        overwrite: true,
        ..Default::default()
    };
    let err = download_sync("http://127.0.0.1:1/never", &link, &opts, None).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::InvalidOption);
    assert_eq!(std::fs::read(&real_target).unwrap(), b"do-not-clobber");
}

#[test]
fn request_timeout_returns_timeout_error_without_query_leak() {
    let server = TestServer::spawn(1, |_, _| ScriptedReply {
        status: 200,
        reason: "OK",
        headers: Vec::new(),
        body: b"too-late".to_vec(),
        delay: Duration::from_millis(350),
        omit_content_length: false,
    });

    let opts = FetchOptions {
        allow_private_ips: true,
        timeout: Duration::from_millis(80),
        query: vec![("secret".to_owned(), "do-not-leak".to_owned())],
        ..Default::default()
    };
    let err = fetch_sync(&server.url("/slow"), &opts).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::Timeout);
    let rendered = format!("{err} {err:?}");
    assert!(!rendered.contains("do-not-leak"));
}

#[test]
fn user_agent_none_omits_header_and_zero_byte_download_emits_progress() {
    let server = TestServer::spawn(3, |_, _| ScriptedReply::ok(b""));
    let default_resp = fetch_sync(
        &server.url("/default-ua"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(default_resp.status, 200);

    let no_ua_resp = fetch_sync(
        &server.url("/no-ua"),
        &FetchOptions {
            allow_private_ips: true,
            user_agent: None,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(no_ua_resp.status, 200);

    let dir = tempdir().unwrap();
    let empty_dest = dir.path().join("empty.bin");
    let mut events = Vec::new();
    let mut cb = |p: DownloadProgress| events.push(p);
    let dl = download_sync(
        &server.url("/empty"),
        &empty_dest,
        &DownloadOptions {
            allow_private_ips: true,
            user_agent: None,
            ..Default::default()
        },
        Some(&mut cb),
    )
    .unwrap();
    assert_eq!(dl.bytes_written, 0);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].bytes_written, 0);
    assert_eq!(events[0].total_bytes, Some(0));

    let reqs = server.requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(
        reqs[0].headers.get("user-agent").map(String::as_str),
        Some(DEFAULT_USER_AGENT)
    );
    assert!(
        reqs[1]
            .headers
            .get("user-agent")
            .is_none_or(String::is_empty),
        "expected no non-empty user-agent when FetchOptions::user_agent is None, got {:?}",
        reqs[1].headers
    );
    assert!(
        reqs[2]
            .headers
            .get("user-agent")
            .is_none_or(String::is_empty),
        "expected no non-empty user-agent when DownloadOptions::user_agent is None, got {:?}",
        reqs[2].headers
    );
}

#[test]
fn pooled_agent_cache_key_separates_default_and_none_user_agent() {
    // Regression: the pooled-agent cache key must include the
    // User-Agent policy. A `user_agent: None` request (JS
    // `userAgent: null`) must never reuse an agent configured with
    // the default `vaeljs/...` fallback header, and vice versa.
    let server = TestServer::spawn(4, |_, _| ScriptedReply::ok(b"ua-policy"));
    let default_opts = FetchOptions {
        allow_private_ips: true,
        keep_alive: true,
        ..Default::default()
    };
    let none_opts = FetchOptions {
        user_agent: None,
        ..default_opts.clone()
    };
    for opts in [&default_opts, &none_opts, &default_opts, &none_opts] {
        let resp = fetch_sync(&server.url("/ua-policy"), opts).unwrap();
        assert_eq!(resp.status, 200);
    }
    let reqs = server.requests();
    assert_eq!(reqs.len(), 4);
    for (idx, req) in reqs.iter().enumerate() {
        let ua = req.headers.get("user-agent").map(String::as_str);
        if idx % 2 == 0 {
            assert_eq!(
                ua,
                Some(DEFAULT_USER_AGENT),
                "request {idx}: default policy must send the default agent"
            );
        } else {
            assert!(
                ua.is_none_or(str::is_empty),
                "request {idx}: null policy must not inherit the pooled default agent, got {ua:?}"
            );
        }
    }
}

#[test]
fn download_sync_cancellable_aborts_before_commit_on_callback_error_or_cancel_flag() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let server = TestServer::spawn(2, |_, _| ScriptedReply::ok(b"should-not-commit"));
    let dir = tempdir().unwrap();

    // 1. Callback error prevents committing dest_path and cleans temp file.
    let dest1 = dir.path().join("aborted.bin");
    let mut abort_cb = |_p: DownloadProgress| -> Result<(), FetchError> {
        Err(FetchError::Io {
            reason: "aborted by progress".to_owned(),
        })
    };
    let err1 = download_sync_cancellable(
        &server.url("/abort"),
        &dest1,
        &DownloadOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        None,
        Some(&mut abort_cb),
    )
    .unwrap_err();
    assert_eq!(err1.code(), FetchErrorCode::Io);
    assert!(!dest1.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    // 2. Cancel flag flipped inside progress callback prevents commit.
    let dest2 = dir.path().join("cancelled.bin");
    let cancel = Arc::new(AtomicBool::new(false));
    let mut cancel_cb = |_p: DownloadProgress| -> Result<(), FetchError> {
        cancel.store(true, Ordering::Release);
        Ok(())
    };
    let err2 = download_sync_cancellable(
        &server.url("/cancel"),
        &dest2,
        &DownloadOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        Some(&cancel),
        Some(&mut cancel_cb),
    )
    .unwrap_err();
    assert_eq!(err2.code(), FetchErrorCode::Io);
    assert!(!dest2.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn redirect_policy_manual_and_error_behave_per_spec() {
    let server = TestServer::spawn(2, |_, _| ScriptedReply::redirect(302, "/next-hop"));

    // Manual returns 302 directly with location and redirected == false.
    let manual = fetch_sync(
        &server.url("/start"),
        &FetchOptions {
            allow_private_ips: true,
            redirect: RedirectPolicy::Manual,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(manual.status, 302);
    assert!(!manual.redirected);
    assert_eq!(manual.url, server.url("/start"));
    assert_eq!(manual.header("location"), Some("/next-hop"));

    // Error rejects 3xx redirects cleanly.
    let err = fetch_sync(
        &server.url("/start"),
        &FetchOptions {
            allow_private_ips: true,
            redirect: RedirectPolicy::Error,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::Network);
}

#[test]
fn redirect_policy_error_rejects_locationless_3xx_in_sync_and_stream() {
    for status in [301u16, 302, 303, 307, 308] {
        let server = TestServer::spawn(2, move |_, _| ScriptedReply {
            status,
            reason: "Redirect Without Location",
            headers: Vec::new(),
            body: Vec::new(),
            delay: Duration::ZERO,
            omit_content_length: false,
        });

        let err_sync = fetch_sync(
            &server.url("/no-location"),
            &FetchOptions {
                allow_private_ips: true,
                redirect: RedirectPolicy::Error,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err_sync.code(), FetchErrorCode::Network);

        let token = FetchCancelToken::new();
        let err_stream = fetch_stream_open(
            &server.url("/no-location"),
            &FetchOptions {
                allow_private_ips: true,
                redirect: RedirectPolicy::Error,
                ..Default::default()
            },
            &token,
        )
        .unwrap_err();
        assert_eq!(err_stream.code(), FetchErrorCode::Network);
    }
}

#[test]
fn stream_open_is_header_first_handles_slow_ttfb_chunked_1xx_and_cancel() {
    // 1. Slow TTFB (120ms > 50ms IO poll slice) succeeds. Gate each body
    // chunk on client progress rather than guessing which thread runs first.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("addr");
    let (release_chunk, wait_for_release) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut req_buf = [0u8; 2048];
        let _ = stream.read(&mut req_buf);
        // Simulate TTFB > 50ms poll slice
        thread::sleep(Duration::from_millis(120));
        stream
            .write_all(
                b"HTTP/1.1 103 Early Hints\r\nLink: </pre.js>\r\n\r\n\
HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/plain\r\n\r\n",
            )
            .unwrap();
        stream.flush().unwrap();
        // One-byte payloads also make read_chunk assertions independent of TCP segmentation.
        for chunk in [b"1\r\nf\r\n".as_slice(), b"1\r\nl\r\n0\r\n\r\n"] {
            // If the client fails, dropping its sender lets the server exit.
            if wait_for_release.recv().is_err() {
                return;
            }
            stream.write_all(chunk).unwrap();
            stream.flush().unwrap();
        }
    });

    let token = FetchCancelToken::new();
    // The generous deadline bounds a regression that waits for body bytes.
    let resp = fetch_stream_open_with_deadline(
        &format!("http://{addr}/stream"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        Instant::now() + Duration::from_secs(10),
        &token,
    )
    .expect("stream open");
    assert_eq!(resp.status, 200);
    let mut reader = resp.body.expect("body reader present");
    release_chunk.send(()).unwrap();
    let (first, first_eof) = reader.read_chunk(1024).unwrap();
    assert!(!first_eof);
    assert_eq!(first, b"f");
    release_chunk.send(()).unwrap();
    let (second, second_eof) = reader.read_chunk(1024).unwrap();
    assert_eq!(second, b"l");
    if !second_eof {
        let (tail, tail_eof) = reader.read_chunk(1024).unwrap();
        assert!(tail.is_empty());
        assert!(tail_eof);
    }
    let (after_eof, done_again) = reader.read_chunk(1024).unwrap();
    assert!(after_eof.is_empty());
    assert!(done_again);
    drop(reader);
    handle.join().unwrap();

    // 2. Cancellation unblocks a stalled read before its deadline, while the
    // peer is still connected and has not sent the rest of the body.
    let listener2 = TcpListener::bind("127.0.0.1:0").expect("bind cancel");
    let addr2 = listener2.local_addr().expect("addr2");
    let (server_stop, stall_until_stop) = mpsc::channel::<()>();
    let handle2 = thread::spawn(move || {
        let (mut stream, _) = listener2.accept().expect("accept");
        let mut req_buf = [0u8; 2048];
        let _ = stream.read(&mut req_buf);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nh")
            .unwrap();
        stream.flush().unwrap();
        let _ = stall_until_stop.recv();
    });

    let token2 = FetchCancelToken::new();
    let resp2 = fetch_stream_open_with_deadline(
        &format!("http://{addr2}/stall"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        Instant::now() + Duration::from_secs(10),
        &token2,
    )
    .expect("open stall");
    let mut reader2 = resp2.body.expect("reader");
    let (head, head_eof) = reader2.read_chunk(64).unwrap();
    assert!(!head_eof);
    assert_eq!(head, b"h");
    let token2_killer = token2.clone();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(40));
        token2_killer.cancel();
    });
    let err = reader2.read_chunk(64).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::Cancelled);
    drop(server_stop);
    canceller.join().unwrap();
    handle2.join().unwrap();
}

#[test]
fn framing_headers_and_request_limits_are_enforced_and_debug_is_redacted() {
    // 1. Outbound framing headers rejected case-insensitively on both sync and stream.
    let token = FetchCancelToken::new();
    for bad in [
        "Content-Length",
        "content-length",
        "Transfer-Encoding",
        "transfer-encoding",
    ] {
        let opts = FetchOptions {
            headers: vec![(bad.to_owned(), "123".to_owned())],
            allow_private_ips: true,
            ..Default::default()
        };
        assert_eq!(
            fetch_sync("http://127.0.0.1:1/", &opts).unwrap_err().code(),
            FetchErrorCode::InvalidOption
        );
        assert_eq!(
            fetch_stream_open("http://127.0.0.1:1/", &opts, &token)
                .unwrap_err()
                .code(),
            FetchErrorCode::InvalidOption
        );
    }

    // 2. Request header count limit enforced natively.
    let too_many_headers: Vec<(String, String)> = (0..=MAX_REQUEST_HEADERS)
        .map(|i| (format!("X-H-{i}"), "v".to_owned()))
        .collect();
    let err = fetch_sync(
        "http://127.0.0.1:1/",
        &FetchOptions {
            headers: too_many_headers,
            allow_private_ips: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::InvalidOption);

    // 3. Request body limit enforced cleanly.
    let err = fetch_sync(
        "http://127.0.0.1:1/",
        &FetchOptions {
            method: "POST".to_owned(),
            body: FetchBody::Bytes(vec![0u8; MAX_REQUEST_BODY_BYTES + 1]),
            allow_private_ips: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::InvalidOption);

    // 4. Redacting Debug formatter on FetchBody, FetchRequest, FetchResponse, FetchStreamResponse.
    let body_dbg = format!(
        "{:?}",
        FetchBody::Text("super-secret-body-token".to_owned())
    );
    assert!(!body_dbg.contains("super-secret-body-token"), "{body_dbg}");

    let req = FetchRequest {
        url: "https://example.test/api?token=secret-query-val#frag".to_owned(),
        options: FetchOptions {
            method: "POST".to_owned(),
            headers: vec![
                (
                    "Authorization".to_owned(),
                    "Bearer top-secret-jwt".to_owned(),
                ),
                ("X-Trace".to_owned(), "public-id".to_owned()),
            ],
            body: FetchBody::Bytes(b"raw-secret-bytes".to_vec()),
            ..Default::default()
        },
    };
    let req_dbg = format!("{req:?}");
    assert!(!req_dbg.contains("secret-query-val"), "{req_dbg}");
    assert!(!req_dbg.contains("top-secret-jwt"), "{req_dbg}");
    assert!(!req_dbg.contains("raw-secret-bytes"), "{req_dbg}");
    assert!(req_dbg.contains("public-id"), "{req_dbg}");

    let resp = FetchResponse {
        status: 200,
        status_text: "OK".to_owned(),
        ok: true,
        url: "https://example.test/api?access_token=leak-me".to_owned(),
        redirected: false,
        headers: vec![
            ("Set-Cookie".to_owned(), "sid=supersecretcookie".to_owned()),
            ("Content-Type".to_owned(), "text/plain".to_owned()),
        ],
        body: b"private-response-payload".to_vec(),
        body_hold: None,
    };
    let resp_dbg = format!("{resp:?}");
    assert!(!resp_dbg.contains("leak-me"), "{resp_dbg}");
    assert!(!resp_dbg.contains("supersecretcookie"), "{resp_dbg}");
    assert!(!resp_dbg.contains("private-response-payload"), "{resp_dbg}");
    assert!(!resp_dbg.contains("text/plain"), "{resp_dbg}");
    assert!(resp_dbg.contains("Set-Cookie"), "{resp_dbg}");
    assert!(resp_dbg.contains("Content-Type"), "{resp_dbg}");

    // 5. Wire smuggling defenses: ambiguous CL+TE and conflicting CL rejected by streaming reader.
    let smuggle = TcpListener::bind("127.0.0.1:0").expect("bind smuggle");
    let s_addr = smuggle.local_addr().unwrap();
    let s_handle = thread::spawn(move || {
        for reply in [
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\nhello",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 9\r\n\r\nhello",
        ] {
            if let Ok((mut s, _)) = smuggle.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(reply.as_bytes());
                let _ = s.flush();
            }
        }
    });
    for _ in 0..2 {
        let err = fetch_stream_open(
            &format!("http://{s_addr}/smuggle"),
            &FetchOptions {
                allow_private_ips: true,
                ..Default::default()
            },
            &token,
        )
        .unwrap_err();
        assert_eq!(err.code(), FetchErrorCode::Network);
    }
    let _ = s_handle.join();
}

fn read_all_chunks(
    reader: &mut vaeljs_std::fetch::FetchBodyReader,
    max_len: usize,
) -> Result<Vec<u8>, FetchError> {
    let mut out = Vec::new();
    loop {
        let (chunk, eof) = reader.read_chunk(max_len)?;
        out.extend_from_slice(&chunk);
        if eof {
            break;
        }
    }
    Ok(out)
}

fn encode_gzip(data: &[u8]) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn encode_zlib(data: &[u8]) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn encode_raw_deflate(data: &[u8]) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn encode_brotli(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = brotli::CompressorWriter::new(&mut out, 4096, 5, 22);
        enc.write_all(data).unwrap();
    }
    out
}

#[test]
fn content_encoding_decodes_gzip_deflate_brotli_stacked_and_delayed_chunks() {
    let payload = b"hello vaeljs streaming decoder! ".repeat(24);
    let mut multi_gzip = encode_gzip(b"part-one-");
    multi_gzip.extend_from_slice(&encode_gzip(b"part-two"));

    let stacked_gzip_then_br = encode_brotli(&encode_gzip(&payload));

    let cases: Vec<(&'static str, Vec<u8>, Vec<u8>)> = vec![
        ("gzip", encode_gzip(&payload), payload.clone()),
        ("x-gzip", encode_gzip(&payload), payload.clone()),
        ("gzip", multi_gzip, b"part-one-part-two".to_vec()),
        ("deflate", encode_zlib(&payload), payload.clone()),
        ("deflate", encode_raw_deflate(&payload), payload.clone()),
        ("br", encode_brotli(&payload), payload.clone()),
        ("gzip, br", stacked_gzip_then_br, payload.clone()),
        ("identity", payload.clone(), payload.clone()),
        ("x-custom-unknown", payload.clone(), payload.clone()),
    ];

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind encoding server");
    let addr = listener.local_addr().expect("addr");
    let server_cases: Vec<(&'static str, Vec<u8>)> = cases
        .iter()
        .map(|(enc, wire, _)| (*enc, wire.clone()))
        .collect();
    let handle = thread::spawn(move || {
        for (enc, wire) in server_cases {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Encoding: {enc}\r\nContent-Length: {}\r\n\r\n",
                    wire.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&wire);
                let _ = stream.flush();
            }
        }
    });

    for (enc, _, expected) in &cases {
        let token = FetchCancelToken::new();
        let resp = fetch_stream_open(
            &format!("http://{addr}/enc"),
            &FetchOptions {
                allow_private_ips: true,
                ..Default::default()
            },
            &token,
        )
        .unwrap_or_else(|e| panic!("open failed for {enc}: {e}"));
        let mut reader = resp.body.expect("body reader");
        let got = read_all_chunks(&mut reader, 64)
            .unwrap_or_else(|e| panic!("read failed for {enc}: {e}"));
        assert_eq!(&got, expected, "mismatch for Content-Encoding: {enc}");
    }
    let _ = handle.join();

    // Delayed streaming chunked gzip: first decoded part arrives BEFORE second wire chunk.
    let big_first = b"FIRST-PART-VISIBLE-IMMEDIATELY-".repeat(128);
    let big_second = b"SECOND-PART-AFTER-DELAY-".repeat(128);
    let mut full_raw = big_first.clone();
    full_raw.extend_from_slice(&big_second);
    let gz_wire = encode_gzip(&full_raw);
    let split_at = gz_wire.len() / 2;
    let first_half = gz_wire[..split_at].to_vec();
    let second_half = gz_wire[split_at..].to_vec();

    let d_listener = TcpListener::bind("127.0.0.1:0").expect("bind delayed gzip");
    let d_addr = d_listener.local_addr().unwrap();
    let d_handle = thread::spawn(move || {
        let (mut s, _) = d_listener.accept().unwrap();
        let mut req = [0u8; 1024];
        let _ = s.read(&mut req);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
            first_half.len()
        );
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(&first_half);
        let _ = s.write_all(b"\r\n");
        let _ = s.flush();
        thread::sleep(Duration::from_millis(200));
        let tail = format!("{:x}\r\n", second_half.len());
        let _ = s.write_all(tail.as_bytes());
        let _ = s.write_all(&second_half);
        let _ = s.write_all(b"\r\n0\r\n\r\n");
        let _ = s.flush();
    });

    let token = FetchCancelToken::new();
    let t0 = Instant::now();
    let resp = fetch_stream_open(
        &format!("http://{d_addr}/delayed-gz"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        &token,
    )
    .unwrap();
    assert!(t0.elapsed() < Duration::from_millis(160));
    let mut reader = resp.body.unwrap();
    let (first_decoded, first_eof) = reader.read_chunk(16 * 1024).unwrap();
    assert!(!first_eof);
    assert!(!first_decoded.is_empty());
    assert!(
        t0.elapsed() < Duration::from_millis(180),
        "delayed gzip waited for EOF before emitting first bytes: {:?}",
        t0.elapsed()
    );
    let mut combined = first_decoded;
    combined.extend_from_slice(&read_all_chunks(&mut reader, 16 * 1024).unwrap());
    assert_eq!(combined, full_raw);
    let _ = d_handle.join();
}

#[test]
fn content_encoding_rejects_corrupt_truncated_and_over_limit_bodies() {
    let gz_trunc = {
        let full = encode_gzip(b"hello world compressed payload");
        full[..full.len() - 4].to_vec()
    };
    let br_trunc = {
        let full = encode_brotli(b"hello brotli payload");
        full[..full.len().saturating_sub(2).max(1)].to_vec()
    };
    let deflate_bad = b"not valid deflate bytes at all!".to_vec();
    let over_limit_gz = encode_gzip(&vec![b'A'; 4096]);

    let cases = vec![
        ("gzip", gz_trunc, 4096usize, FetchErrorCode::Network),
        ("br", br_trunc, 4096usize, FetchErrorCode::Network),
        ("deflate", deflate_bad, 4096usize, FetchErrorCode::Network),
        ("gzip", over_limit_gz, 64usize, FetchErrorCode::BodyTooLarge),
    ];

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind bad enc");
    let addr = listener.local_addr().unwrap();
    let server_cases: Vec<(&'static str, Vec<u8>)> = cases
        .iter()
        .map(|(enc, wire, _, _)| (*enc, wire.clone()))
        .collect();
    let handle = thread::spawn(move || {
        for (enc, wire) in server_cases {
            if let Ok((mut s, _)) = listener.accept() {
                let mut req = [0u8; 1024];
                let _ = s.read(&mut req);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Encoding: {enc}\r\nContent-Length: {}\r\n\r\n",
                    wire.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&wire);
                let _ = s.flush();
            }
        }
        // Extra case: Content-Encoding: gzip with Content-Length: 0 yields empty EOF.
        if let Ok((mut s, _)) = listener.accept() {
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n",
            );
            let _ = s.flush();
        }
    });

    for (enc, _, limit, expected_code) in &cases {
        let token = FetchCancelToken::new();
        let resp = fetch_stream_open(
            &format!("http://{addr}/bad"),
            &FetchOptions {
                allow_private_ips: true,
                max_response_bytes: *limit,
                ..Default::default()
            },
            &token,
        )
        .unwrap();
        let mut reader = resp.body.unwrap();
        let err = read_all_chunks(&mut reader, 4096).unwrap_err();
        assert_eq!(
            err.code(),
            *expected_code,
            "wrong error for {enc} (limit {limit}): {err}"
        );
    }

    let token = FetchCancelToken::new();
    let empty_resp = fetch_stream_open(
        &format!("http://{addr}/empty-gz"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        &token,
    )
    .unwrap();
    if let Some(mut r) = empty_resp.body {
        let (buf, eof) = r.read_chunk(1024).unwrap();
        assert!(buf.is_empty());
        assert!(eof);
    }
    let _ = handle.join();
}

#[test]
fn wire_framing_hardening_latin1_1byte_reads_chunk_ext_trailers_1xx_redaction_and_expiry() {
    // 1. Latin-1 / ByteString response headers preserve UTF-8 octets & raw 0xFF without loss.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind framing server");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        // Req 0: Latin-1 headers + Debug redaction check.
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let mut raw = Vec::new();
            raw.extend_from_slice(b"HTTP/1.1 200 OK\r\n");
            raw.extend_from_slice(b"X-Name: caf\xc3\xa9\r\n");
            raw.extend_from_slice(b"X-Jp: \xe6\x97\xa5\xe6\x9c\xac\r\n");
            raw.extend_from_slice(b"X-Raw: \xff\r\n");
            raw.extend_from_slice(b"Set-Cookie: sid=top-secret-cookie\r\n");
            raw.extend_from_slice(b"Content-Length: 2\r\n\r\nok");
            let _ = s.write_all(&raw);
            let _ = s.flush();
        }
        // Req 1: 1-byte-at-a-time fragmented head + chunk extensions + valid trailer.
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let wire =
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nX-Fragmented: yes\r\n\r\n\
5;ext=1;quoted=\"a\\;b\"\r\nhello\r\n0;fin\r\nX-Trailer: ok\r\n\r\n";
            for byte in wire {
                let _ = s.write_all(&[*byte]);
                let _ = s.flush();
            }
        }
        // Req 2: Invalid chunk extension syntax.
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;=bad\r\nhello\r\n0\r\n\r\n");
        }
        // Req 3: Invalid trailer header syntax.
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\nBad Header: x\r\n\r\n");
        }
        // Req 4: Invalid 1xx interim header syntax.
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 103 Early\r\nBad Header: x\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        }
        // Req 5: Idle stream expiry test (server holds open while deadline passes).
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhi");
            let _ = s.flush();
            thread::sleep(Duration::from_millis(120));
        }
    });

    let token = FetchCancelToken::new();
    // 1. ByteString headers & FetchStreamResponse Debug redaction.
    let resp0 = fetch_stream_open(
        &format!("http://{addr}/latin1"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        &token,
    )
    .unwrap();
    let stream_dbg = format!("{resp0:?}");
    assert!(!stream_dbg.contains("top-secret-cookie"), "{stream_dbg}");
    assert!(stream_dbg.contains("Set-Cookie"), "{stream_dbg}");
    assert!(stream_dbg.contains("X-Name"), "{stream_dbg}");

    let header_bytes = |name: &str| -> Vec<u8> {
        resp0
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .expect(name)
            .1
            .chars()
            .map(|c| c as u8)
            .collect()
    };
    assert_eq!(header_bytes("X-Name"), b"caf\xc3\xa9");
    assert_eq!(header_bytes("X-Jp"), b"\xe6\x97\xa5\xe6\x9c\xac");
    assert_eq!(header_bytes("X-Raw"), b"\xff");
    let mut r0 = resp0.body.unwrap();
    assert_eq!(read_all_chunks(&mut r0, 64).unwrap(), b"ok");

    // 2. Fragmented 1-byte reads + valid chunk extensions + valid trailer.
    let resp1 = fetch_stream_open(
        &format!("http://{addr}/frag"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        &token,
    )
    .unwrap();
    assert_eq!(
        resp1
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("X-Fragmented"))
            .unwrap()
            .1,
        "yes"
    );
    let mut r1 = resp1.body.unwrap();
    assert_eq!(read_all_chunks(&mut r1, 64).unwrap(), b"hello");

    // 3. Invalid chunk extension fails closed.
    let resp2 = fetch_stream_open(
        &format!("http://{addr}/bad-ext"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        &token,
    )
    .unwrap();
    assert_eq!(
        read_all_chunks(&mut resp2.body.unwrap(), 64)
            .unwrap_err()
            .code(),
        FetchErrorCode::Network
    );

    // 4. Invalid trailer header fails closed.
    let resp3 = fetch_stream_open(
        &format!("http://{addr}/bad-trailer"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        &token,
    )
    .unwrap();
    assert_eq!(
        read_all_chunks(&mut resp3.body.unwrap(), 64)
            .unwrap_err()
            .code(),
        FetchErrorCode::Network
    );

    // 5. Invalid 1xx interim header fails closed during stream open.
    let err4 = fetch_stream_open(
        &format!("http://{addr}/bad-1xx"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        &token,
    )
    .unwrap_err();
    assert_eq!(err4.code(), FetchErrorCode::Network);

    // 6. Idle deadline expiration surfaced by `is_expired()`.
    let resp5 = fetch_stream_open_with_deadline(
        &format!("http://{addr}/expiry"),
        &FetchOptions {
            allow_private_ips: true,
            ..Default::default()
        },
        Instant::now() + Duration::from_millis(60),
        &token,
    )
    .unwrap();
    let reader5 = resp5.body.unwrap();
    assert!(!reader5.is_expired());
    thread::sleep(Duration::from_millis(80));
    assert!(reader5.is_expired());
    drop(reader5);

    let _ = handle.join();
}

#[test]
fn pass4_framing_eof_empty_ratio_and_strict_metadata() {
    let payload = b"complete-encoded-payload-".repeat(16);
    let deflate_wire = encode_raw_deflate(&payload);
    let br_wire = encode_brotli(&payload);
    let gz_wire = encode_gzip(&payload);
    let stacked_gz_br_wire = encode_brotli(&gz_wire);

    let mut deflate_plus_garbage = deflate_wire.clone();
    deflate_plus_garbage.extend_from_slice(b"EXTRA");
    let mut br_plus_garbage = br_wire.clone();
    br_plus_garbage.extend_from_slice(b"EXTRA");

    // 1000:1 expansion ratio bomb > 1 MiB floor (~1.05 MiB uncompressed zeros in ~1.1 KiB gzip).
    let ratio_bomb_gz = encode_gzip(&vec![0u8; 1024 * 1024 + 65_536]);
    let huge_chunk_bws = " ".repeat(8 * 1024);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind pass4 listener");
    let addr = listener.local_addr().unwrap();

    let handle = thread::spawn(move || {
        // 0: 200 Content-Length: 0 plain
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
            let _ = s.flush();
        }
        // 1: 200 Content-Length: 0 + Content-Encoding: gzip
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n",
            );
            let _ = s.flush();
        }
        // 2: Complete deflate inside truncated Content-Length
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: deflate\r\nContent-Length: {}\r\n\r\n",
                deflate_wire.len() + 4
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&deflate_wire);
            let _ = s.flush();
        }
        // 3: Complete brotli inside truncated Content-Length
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\n\r\n",
                br_wire.len() + 3
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&br_wire);
            let _ = s.flush();
        }
        // 4: Complete deflate inside incomplete chunked response (missing final chunk CRLF / 0\r\n\r\n)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: deflate\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                deflate_wire.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&deflate_wire);
            let _ = s.flush();
        }
        // 5: Complete brotli inside incomplete chunked response (missing 0\r\n\r\n)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                br_wire.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&br_wire);
            let _ = s.write_all(b"\r\n0\r\n"); // missing final CRLF!
            let _ = s.flush();
        }
        // 6: Stacked gzip, br inside truncated chunked framing
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: gzip, br\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                stacked_gz_br_wire.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&stacked_gz_br_wire);
            let _ = s.write_all(b"\r\n"); // no 0\r\n\r\n!
            let _ = s.flush();
        }
        // 7: Trailing bytes after complete deflate stream
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: deflate\r\nContent-Length: {}\r\n\r\n",
                deflate_plus_garbage.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&deflate_plus_garbage);
            let _ = s.flush();
        }
        // 8: Trailing bytes after complete brotli stream
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\n\r\n",
                br_plus_garbage.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&br_plus_garbage);
            let _ = s.flush();
        }
        // 9: Expansion ratio bomb (>1000:1 above 1 MiB floor)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
                ratio_bomb_gz.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&ratio_bomb_gz);
            let _ = s.flush();
        }
        // 10: 204 No Content with Transfer-Encoding: chunked (must reject)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 204 No Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            );
            let _ = s.flush();
        }
        // 11: 204 No Content with Content-Length: 5 (must reject)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 5\r\n\r\nhello");
            let _ = s.flush();
        }
        // 12: Chunked response with huge leading BWS before chunk extension
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let body = format!("1{huge_chunk_bws};x=1\r\na\r\n0\r\n\r\n");
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
            let _ = s.write_all(body.as_bytes());
            let _ = s.flush();
        }
        // 13: Chunked response with trailing BWS after extension without `;`
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1;ext=1   \r\na\r\n0\r\n\r\n",
            );
            let _ = s.flush();
        }
        // 14: 205 Reset Content with valid empty chunked framing (must succeed with body: None)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            );
            let _ = s.flush();
        }
        // 15: 205 Reset Content with valid empty chunked framing + trailers (must succeed with body: None)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-Trailer: ok\r\n\r\n",
            );
            let _ = s.flush();
        }
        // 16: 205 Reset Content with Content-Length: 0 (must succeed with body: None)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 205 Reset Content\r\nContent-Length: 0\r\n\r\n");
            let _ = s.flush();
        }
        // 17: 205 Reset Content with non-empty chunked payload (must reject)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n0\r\n\r\n",
            );
            let _ = s.flush();
        }
        // 18: 205 Reset Content with truncated chunked framing (missing final CRLF, must reject)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n",
            );
            let _ = s.flush();
        }
        // 19: 205 Reset Content with malformed chunked trailer (must reject)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nBadTrailer\r\n\r\n",
            );
            let _ = s.flush();
        }
        // 20: 205 Reset Content with Content-Length: 5 (must reject)
        {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 205 Reset Content\r\nContent-Length: 5\r\n\r\nhello");
            let _ = s.flush();
        }
    });

    let token = FetchCancelToken::new();
    let opts = FetchOptions {
        allow_private_ips: true,
        ..Default::default()
    };

    // 0 & 1: Content-Length: 0 (plain and gzip) are clean EOF, never expired
    for path in ["/empty-plain", "/empty-gz"] {
        let resp = fetch_stream_open(&format!("http://{addr}{path}"), &opts, &token).unwrap();
        let mut reader = resp.body.expect("Content-Length: 0 returns reader at EOF");
        assert!(reader.is_eof());
        assert!(!reader.is_expired());
        let (chunk, eof) = reader.read_chunk(1024).unwrap();
        assert!(chunk.is_empty());
        assert!(eof);
    }

    // 2..=8: All incomplete framing and trailing garbage fail closed
    for path in [
        "/trunc-cl-deflate",
        "/trunc-cl-br",
        "/trunc-chunk-deflate",
        "/trunc-chunk-br",
        "/trunc-stacked-gzip-br",
        "/trailing-deflate",
        "/trailing-br",
    ] {
        let resp = fetch_stream_open(&format!("http://{addr}{path}"), &opts, &token).unwrap();
        let err =
            read_all_chunks(&mut resp.body.unwrap(), 4096).expect_err(&format!("{path} must fail"));
        assert_eq!(err.code(), FetchErrorCode::Network, "{path}: {err}");
    }

    // 9: Expansion ratio bomb emits distinct error naming 1000:1 and 1048576
    let resp_bomb = fetch_stream_open(&format!("http://{addr}/ratio-bomb"), &opts, &token).unwrap();
    let bomb_err = read_all_chunks(&mut resp_bomb.body.unwrap(), 65_536).unwrap_err();
    assert_eq!(bomb_err.code(), FetchErrorCode::BodyTooLarge);
    let bomb_msg = bomb_err.to_string();
    assert!(
        bomb_msg.contains("1000:1") && bomb_msg.contains("1048576"),
        "expected distinct expansion ratio message, got: {bomb_msg}"
    );

    // 10 & 11: 204 with Transfer-Encoding or Content-Length rejected at head validation
    for path in ["/204-chunked", "/204-cl"] {
        let err = fetch_stream_open(&format!("http://{addr}{path}"), &opts, &token)
            .expect_err(&format!("{path} must fail"));
        assert_eq!(err.code(), FetchErrorCode::Network, "{path}: {err}");
    }

    // 12 & 13: Chunk extension BWS limits / trailing BWS rejected
    for path in ["/huge-bws", "/trailing-ext-bws"] {
        let resp = fetch_stream_open(&format!("http://{addr}{path}"), &opts, &token).unwrap();
        let err =
            read_all_chunks(&mut resp.body.unwrap(), 1024).expect_err(&format!("{path} must fail"));
        assert_eq!(err.code(), FetchErrorCode::Network, "{path}: {err}");
    }

    // 14..=16: Valid zero-content 205 (empty chunked, empty chunked + trailer, CL: 0) -> body: None
    for path in ["/205-chunked-empty", "/205-chunked-trailer", "/205-cl0"] {
        let resp = fetch_stream_open(&format!("http://{addr}{path}"), &opts, &token)
            .unwrap_or_else(|e| panic!("{path} should succeed, got: {e}"));
        assert_eq!(resp.status, 205, "{path}");
        assert!(resp.body.is_none(), "{path} must preserve null body");
    }

    // 17..=20: Non-empty/malformed chunked 205 and CL > 0 205 must reject
    for path in [
        "/205-chunked-nonempty",
        "/205-chunked-truncated",
        "/205-chunked-bad-trailer",
        "/205-cl5",
    ] {
        let err = fetch_stream_open(&format!("http://{addr}{path}"), &opts, &token)
            .expect_err(&format!("{path} must fail"));
        assert_eq!(err.code(), FetchErrorCode::Network, "{path}: {err}");
    }

    let _ = handle.join();
}

#[test]
fn brotli_shared_memory_budget_bounds_concurrent_readers_and_recovers_on_close() {
    struct SharedTestBudget {
        max_bytes: usize,
        used_bytes: AtomicUsize,
    }

    impl SharedTestBudget {
        fn new(max_bytes: usize) -> Arc<Self> {
            Arc::new(Self {
                max_bytes,
                used_bytes: AtomicUsize::new(0),
            })
        }

        fn used(&self) -> usize {
            self.used_bytes.load(Ordering::Acquire)
        }
    }

    impl FetchMemoryBudget for SharedTestBudget {
        fn try_reserve(&self, bytes: usize) -> bool {
            let mut cur = self.used_bytes.load(Ordering::Acquire);
            loop {
                let Some(next) = cur.checked_add(bytes) else {
                    return false;
                };
                if next > self.max_bytes {
                    return false;
                }
                match self.used_bytes.compare_exchange_weak(
                    cur,
                    next,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => return true,
                    Err(actual) => cur = actual,
                }
            }
        }

        fn release(&self, bytes: usize) {
            self.used_bytes.fetch_sub(bytes, Ordering::AcqRel);
        }
    }

    let mut payload = Vec::with_capacity(5 * 1024 * 1024);
    for i in 0..(5 * 1024 * 1024usize) {
        payload.push(((i.wrapping_mul(2654435761)) ^ (i >> 7)) as u8);
    }
    let mut br_wire = Vec::new();
    {
        let mut enc = brotli::CompressorWriter::new(&mut br_wire, 64 * 1024, 1, 22);
        enc.write_all(&payload).unwrap();
    }
    let split_at = (br_wire.len() * 3) / 4;
    assert!(split_at > 1024);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind shared budget listener");
    let addr = listener.local_addr().expect("addr");
    let (release_first_tx, release_first_rx) = std::sync::mpsc::channel::<()>();
    let br_server = br_wire.clone();
    let server = thread::spawn(move || {
        // Connection 1: send first half in chunked framing and keep open until signaled.
        let (mut s1, _) = listener.accept().unwrap();
        let mut req = [0u8; 1024];
        let _ = s1.read(&mut req);
        let head1 = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
            split_at
        );
        let _ = s1.write_all(head1.as_bytes());
        let _ = s1.write_all(&br_server[..split_at]);
        let _ = s1.write_all(b"\r\n");
        let _ = s1.flush();

        // Connection 2: send full chunked Brotli stream (will reject on concurrent shared cap).
        let (mut s2, _) = listener.accept().unwrap();
        let _ = s2.read(&mut req);
        let head2 = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\n\r\n",
            br_server.len()
        );
        let _ = s2.write_all(head2.as_bytes());
        let _ = s2.write_all(&br_server);
        let _ = s2.flush();
        drop(s2);

        // Wait until test drops reader 1 before ending connection 1.
        let _ = release_first_rx.recv_timeout(Duration::from_secs(5));
        drop(s1);

        // Connection 3: full valid Brotli response after reader 1 closed (must recover).
        let (mut s3, _) = listener.accept().unwrap();
        let _ = s3.read(&mut req);
        let head3 = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\n\r\n",
            br_server.len()
        );
        let _ = s3.write_all(head3.as_bytes());
        let _ = s3.write_all(&br_server);
        let _ = s3.flush();
    });

    // 6 MiB shared budget fits one lgwin=22 (~4 MiB) Brotli decoder, rejects two concurrent ones.
    let shared_budget = SharedTestBudget::new(6 * 1024 * 1024);
    let budget_dyn: Arc<dyn FetchMemoryBudget> = Arc::clone(&shared_budget) as _;
    let token = FetchCancelToken::new();
    let opts = FetchOptions {
        allow_private_ips: true,
        ..Default::default()
    };
    let deadline = Instant::now() + Duration::from_secs(10);

    let resp1 = fetch_stream_open_with_budget(
        &format!("http://{addr}/first"),
        &opts,
        deadline,
        &token,
        Some(Arc::clone(&budget_dyn)),
    )
    .unwrap();
    let mut reader1 = resp1.body.unwrap();
    let mut read1_bytes = 0usize;
    while read1_bytes < 2_500_000 {
        let (chunk1, eof1) = reader1.read_chunk(64 * 1024).unwrap();
        assert!(!chunk1.is_empty());
        assert!(!eof1);
        read1_bytes += chunk1.len();
    }
    let live_after_first = shared_budget.used();
    assert!(
        live_after_first > 3 * 1024 * 1024 && live_after_first <= 6 * 1024 * 1024,
        "expected reader1 Brotli cells (~4 MiB) accounted in shared budget, got {live_after_first}"
    );

    // Second concurrent open reader hits shared 6 MiB cap -> SharedDecompressionMemoryExceeded.
    let resp2 = fetch_stream_open_with_budget(
        &format!("http://{addr}/second"),
        &opts,
        deadline,
        &token,
        Some(Arc::clone(&budget_dyn)),
    )
    .unwrap();
    let mut reader2 = resp2.body.unwrap();
    let err2 = read_all_chunks(&mut reader2, 4096).expect_err("second concurrent Brotli must fail");
    assert!(
        matches!(err2, FetchError::SharedDecompressionMemoryExceeded { .. }),
        "expected SharedDecompressionMemoryExceeded, got: {err2:?}"
    );
    assert_eq!(err2.code(), FetchErrorCode::BodyTooLarge);
    let err2_msg = err2.to_string();
    assert!(
        err2_msg.contains("shared native decompression memory budget")
            && !err2_msg.contains("byte decoder budget")
            && !err2_msg.contains("34603008"),
        "shared-budget refusal must not report unrelated local cap: {err2_msg}"
    );
    drop(reader2);
    assert_eq!(
        shared_budget.used(),
        live_after_first,
        "failed reader2 must roll back/release all cells without disturbing reader1"
    );

    // Close reader 1 -> shared budget drops cleanly back to 0.
    drop(reader1);
    let _ = release_first_tx.send(());
    assert_eq!(shared_budget.used(), 0);

    // Third reader succeeds completely once budget is freed, then returns budget to 0.
    let resp3 = fetch_stream_open_with_budget(
        &format!("http://{addr}/third"),
        &opts,
        deadline,
        &token,
        Some(budget_dyn),
    )
    .unwrap();
    let decoded3 = read_all_chunks(&mut resp3.body.unwrap(), 16 * 1024).unwrap();
    assert_eq!(decoded3, payload);
    assert_eq!(shared_budget.used(), 0);

    let _ = server.join();
}

/// Loopback responder writing exact raw response bytes (one entry per
/// accepted connection), for wire-level tests the scripted reply helper
/// cannot express (custom/empty reason phrases, interim responses).
struct RawTestServer {
    addr: SocketAddr,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl RawTestServer {
    fn spawn(responses: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_bg = Arc::clone(&captured);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let total = responses.len();

        let handle = thread::spawn(move || {
            for response in responses {
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(_) => break,
                };
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let req = read_http_request(&mut stream);
                captured_bg.lock().unwrap().push(req);
                let _ = stream.write_all(&response);
                let _ = stream.flush();
                let _ = stream.shutdown(Shutdown::Both);
            }
            let _ = total;
        });

        Self {
            addr,
            captured,
            shutdown,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.captured.lock().unwrap().clone()
    }
}

impl Drop for RawTestServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.shutdown.store(true, Ordering::Release);
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(500));
            let _ = handle.join();
        }
    }
}

fn raw_reply(status_line: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("{status_line}\r\n").into_bytes();
    for (name, value) in headers {
        out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    out.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(body);
    out
}

fn loopback_fetch_options() -> FetchOptions {
    FetchOptions {
        allow_private_ips: true,
        timeout: Duration::from_secs(10),
        ..FetchOptions::default()
    }
}

#[test]
fn oversized_status_line_give_up_never_rescans_body_bytes() {
    // The status line exceeds the observer's 8 KiB scan bound, so the
    // scan gives up with the slot still `None`. Body bytes that look
    // like a fresh status line must NOT be rescanned (that was the
    // bug: a `None` slot was misread as "new hop started"), so the
    // canonical reason is used instead of the body's fake phrase.
    let long_reason = "x".repeat(9_000);
    let body: &[u8] = b"HTTP/1.1 200 BodyFake\r\nContent-Length: 0\r\n\r\n";
    let response_bytes = raw_reply(&format!("HTTP/1.1 200 {long_reason}"), &[], body);
    let server = RawTestServer::spawn(vec![response_bytes]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.body, body);
    assert_ne!(
        response.status_text, "BodyFake",
        "body bytes must never be rescanned as a status line after give-up"
    );
    assert_eq!(
        response.status_text, "OK",
        "canonical reason is the fallback"
    );
}

#[test]
fn fetch_joins_cookie_and_preserves_repeated_headers() {
    let server = RawTestServer::spawn(vec![raw_reply("HTTP/1.1 200 OK", &[], b"ok")]);
    let mut opts = loopback_fetch_options();
    opts.headers = vec![
        ("Cookie".to_owned(), "a=1".to_owned()),
        ("cookie".to_owned(), "b=2".to_owned()),
        ("X-Trace".to_owned(), "one".to_owned()),
        ("x-trace".to_owned(), "two".to_owned()),
        ("Accept".to_owned(), "text/plain".to_owned()),
        ("ACCEPT".to_owned(), "application/json".to_owned()),
    ];
    let response = fetch_sync(&server.url("/"), &opts).expect("fetch");
    assert_eq!(response.status, 200);
    let req = server.requests().pop().expect("captured request");
    let raw = req.raw.to_lowercase();
    assert!(
        raw.contains("cookie: a=1; b=2"),
        "cookie join missing: {raw}"
    );
    assert!(
        raw.matches("x-trace:").count() >= 2,
        "x-trace not repeated: {raw}"
    );
    assert!(
        raw.matches("accept:").count() >= 2,
        "accept not repeated: {raw}"
    );
}

#[test]
fn fetch_preserves_non_ascii_utf8_response_header() {
    let server = RawTestServer::spawn(vec![raw_reply(
        "HTTP/1.1 200 OK",
        &[("X-Name", "café")],
        b"ok",
    )]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert!(
        response
            .headers
            .iter()
            .any(|(name, value)| name == "x-name" && value == "café"),
        "headers: {:?}",
        response.headers
    );
}

#[test]
fn fetch_follows_non_ascii_utf8_redirect_location() {
    let server = RawTestServer::spawn(vec![
        raw_reply("HTTP/1.1 302 Found", &[("Location", "/café")], b""),
        raw_reply("HTTP/1.1 200 OK", &[], b"landed"),
    ]);
    let response = fetch_sync(&server.url("/start"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"landed");
    assert!(response.redirected);
    let requests = server.requests();
    assert_eq!(requests.len(), 2, "redirect hop must be followed");
    assert_eq!(requests[1].target, "/caf%C3%A9");
}

#[test]
fn fetch_preserves_noncanonical_wire_status_text() {
    let server = RawTestServer::spawn(vec![raw_reply("HTTP/1.1 200 Custom", &[], b"ok")]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.status_text, "Custom");
}

#[test]
fn fetch_preserves_unknown_status_code_and_wire_text() {
    let server = RawTestServer::spawn(vec![raw_reply("HTTP/1.1 299 Weird", &[], b"ok")]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 299);
    assert_eq!(response.status_text, "Weird");
    assert!(response.ok);
}

#[test]
fn fetch_empty_wire_status_text_stays_empty() {
    // Status line with no reason phrase at all: "HTTP/1.1 200\r\n".
    let server = RawTestServer::spawn(vec![raw_reply("HTTP/1.1 200", &[], b"ok")]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.status_text, "");
}

#[test]
fn fetch_status_text_skips_interim_100_continue() {
    let mut raw = b"HTTP/1.1 100 Continue\r\n\r\n".to_vec();
    raw.extend_from_slice(&raw_reply("HTTP/1.1 200 Custom", &[], b"ok"));
    let server = RawTestServer::spawn(vec![raw]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.status_text, "Custom");
}

#[test]
fn fetch_status_text_with_large_response_headers() {
    // >12 KiB of headers (within ureq's 64 KiB limit): the reason phrase is
    // captured at the end of the status line, not after the header block.
    let pad = "x".repeat(13 * 1024);
    let server = RawTestServer::spawn(vec![raw_reply(
        "HTTP/1.1 200 Custom",
        &[("X-Pad", &pad)],
        b"ok",
    )]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.status_text, "Custom");
}

#[test]
fn fetch_status_text_lf_only_response() {
    let raw = b"HTTP/1.1 200 Custom\nContent-Length: 0\n\n".to_vec();
    let server = RawTestServer::spawn(vec![raw]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.status_text, "Custom");
    assert!(response.body.is_empty());
}

#[test]
fn fetch_status_text_skips_lf_only_interim_100_continue() {
    let mut raw = b"HTTP/1.1 100 Continue\n\n".to_vec();
    raw.extend_from_slice(b"HTTP/1.1 200 Custom\nContent-Length: 0\n\n");
    let server = RawTestServer::spawn(vec![raw]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.status_text, "Custom");
}

#[test]
fn fetch_status_text_skips_large_interim_100_continue_headers() {
    // ~12 KiB of interim headers (within ureq's 64 KiB cap) before the
    // final response: the interim block is skipped and the final wire
    // reason phrase is preserved.
    let pad = "x".repeat(12 * 1024);
    let mut raw = format!("HTTP/1.1 100 Continue\r\nX-Pad: {pad}\r\n\r\n").into_bytes();
    raw.extend_from_slice(&raw_reply("HTTP/1.1 200 Custom", &[], b"ok"));
    let server = RawTestServer::spawn(vec![raw]);
    let response = fetch_sync(&server.url("/"), &loopback_fetch_options()).expect("fetch");
    assert_eq!(response.status, 200);
    assert_eq!(response.status_text, "Custom");
    assert_eq!(response.body, b"ok");
}

#[test]
fn pooled_keepalive_connection_uses_current_request_deadline_cancel_and_wire_status() {
    // One accepted connection serves three sequential keep-alive
    // requests. The pooled transport must consult the CURRENT request's
    // bound deadline/cancel token/wire slot on every I/O call: request 2
    // runs after request 1's deadline has passed AND its cancel flag has
    // been set, yet must succeed and observe its own reason phrase;
    // request 3 (delayed reply, short deadline) must time out on its own
    // deadline rather than inheriting request 2's generous one.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_bg = Arc::clone(&accepts);
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept pooled conn");
        accepts_bg.fetch_add(1, Ordering::SeqCst);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let replies: [(&str, &str, Duration); 3] = [
            ("FirstCustom", "one", Duration::ZERO),
            ("SecondCustom", "two", Duration::ZERO),
            ("ThirdCustom", "three", Duration::from_millis(800)),
        ];
        for (reason, body, delay) in replies {
            let _req = read_http_request(&mut stream);
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            let head = format!(
                "HTTP/1.1 200 {reason}\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            if stream.write_all(head.as_bytes()).is_err() {
                break;
            }
            if stream.write_all(body.as_bytes()).is_err() {
                break;
            }
            let _ = stream.flush();
            // No `Connection: close`: HTTP/1.1 keep-alive pooling.
        }
    });
    let url = format!("http://{addr}/pooled");
    let mut opts = loopback_fetch_options();
    opts.keep_alive = true;
    opts.timeout = Duration::from_millis(500);
    let first_cancel = Arc::new(AtomicBool::new(false));
    let first =
        fetch_sync_cancellable(&url, &opts, Some(&first_cancel), None).expect("first pooled fetch");
    assert_eq!(first.status_text, "FirstCustom");
    assert_eq!(first.body, b"one");

    first_cancel.store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(650));

    let second_cancel = Arc::new(AtomicBool::new(false));
    opts.timeout = Duration::from_secs(5);
    let second = fetch_sync_cancellable(&url, &opts, Some(&second_cancel), None)
        .expect("second pooled fetch must not inherit first deadline/cancel");
    assert_eq!(second.status, 200);
    assert_eq!(
        second.status_text, "SecondCustom",
        "reused connection must record the second request's wire reason"
    );
    assert_eq!(second.body, b"two");

    opts.timeout = Duration::from_millis(150);
    let started = Instant::now();
    let third = fetch_sync(&url, &opts);
    assert!(
        matches!(third, Err(FetchError::Timeout { .. })),
        "third pooled fetch must time out on its own deadline, got {third:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "third pooled fetch settled too late: {:?}",
        started.elapsed()
    );
    assert_eq!(
        accepts.load(Ordering::SeqCst),
        1,
        "all three requests must reuse the single pooled connection"
    );
    let _ = server.join();
}

#[test]
fn download_gzip_bomb_drains_in_bounded_chunks_and_enforces_max_bytes() {
    // One small wire chunk expands to 512 KiB; the download loop must drain
    // decoded output in fixed chunks (progress per chunk) and stop exactly
    // at max_bytes instead of buffering the whole expansion.
    let plain = vec![0u8; 512 * 1024];
    let compressed = encode_gzip(&plain);
    assert!(
        compressed.len() < 4096,
        "fixture must be a high-ratio bomb: {} bytes",
        compressed.len()
    );

    let compressed_err = compressed.clone();
    let server_err = TestServer::spawn(1, move |_, _| {
        let mut reply = ScriptedReply::ok(compressed_err.clone());
        reply.headers = vec![("Content-Encoding".to_owned(), "gzip".to_owned())];
        reply.omit_content_length = true;
        reply
    });
    let dir = tempdir().unwrap();
    let dest_err = dir.path().join("bomb.bin");
    let opts_err = DownloadOptions {
        allow_private_ips: true,
        max_bytes: 256 * 1024,
        ..Default::default()
    };
    let mut progress_err: Vec<DownloadProgress> = Vec::new();
    let mut cb_err = |prog: DownloadProgress| progress_err.push(prog);
    let err = download_sync(
        &server_err.url("/bomb"),
        &dest_err,
        &opts_err,
        Some(&mut cb_err),
    )
    .unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::BodyTooLarge);
    assert!(
        !dest_err.exists(),
        "bomb download must not commit a destination"
    );
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "temp file must be cleaned up"
    );
    assert!(
        progress_err
            .iter()
            .all(|prog| prog.bytes_written <= 256 * 1024),
        "progress must never exceed max_bytes: {progress_err:?}"
    );
    assert!(
        progress_err.len() >= 2,
        "expected bounded drain progress chunks: {progress_err:?}"
    );

    let compressed_ok = compressed.clone();
    let server_ok = TestServer::spawn(1, move |_, _| {
        let mut reply = ScriptedReply::ok(compressed_ok.clone());
        reply.headers = vec![("Content-Encoding".to_owned(), "gzip".to_owned())];
        reply.omit_content_length = true;
        reply
    });
    let dest_ok = dir.path().join("bomb-ok.bin");
    let opts_ok = DownloadOptions {
        allow_private_ips: true,
        max_bytes: 512 * 1024,
        ..Default::default()
    };
    let mut progress_ok: Vec<DownloadProgress> = Vec::new();
    let mut cb_ok = |prog: DownloadProgress| progress_ok.push(prog);
    let result = download_sync(
        &server_ok.url("/bomb"),
        &dest_ok,
        &opts_ok,
        Some(&mut cb_ok),
    )
    .unwrap();
    assert_eq!(result.bytes_written, 512 * 1024);
    assert_eq!(std::fs::read(&dest_ok).unwrap(), plain);
    assert!(
        progress_ok.len() >= 4,
        "expected many 64 KiB drain chunks incl. EOF drain: {progress_ok:?}"
    );
    assert_eq!(progress_ok.last().unwrap().bytes_written, 512 * 1024);
}

#[test]
fn download_no_content_commits_empty_file() {
    let server = TestServer::spawn(1, |_, _| ScriptedReply {
        status: 204,
        reason: "No Content",
        headers: Vec::new(),
        body: b"must-not-be-written".to_vec(),
        delay: Duration::ZERO,
        omit_content_length: false,
    });
    let dir = tempdir().unwrap();
    let dest = dir.path().join("empty.bin");
    let opts = DownloadOptions {
        allow_private_ips: true,
        ..Default::default()
    };
    let result = download_sync(&server.url("/empty"), &dest, &opts, None).unwrap();
    assert_eq!(result.status, 204);
    assert_eq!(result.bytes_written, 0);
    assert_eq!(std::fs::read(&dest).unwrap(), Vec::<u8>::new());
    assert_eq!(
        result.sha256,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn cross_origin_redirect_strips_traceparent_and_tracestate() {
    let target_server = TestServer::spawn(1, |_, req| {
        assert!(
            !req.headers.contains_key("traceparent"),
            "traceparent leaked cross-origin: {:?}",
            req.headers
        );
        assert!(
            !req.headers.contains_key("tracestate"),
            "tracestate leaked cross-origin: {:?}",
            req.headers
        );
        assert_eq!(
            req.headers.get("x-keep").map(String::as_str),
            Some("still-here")
        );
        ScriptedReply::ok(b"final")
    });
    let target_url = target_server.url("/final");
    let origin_server = TestServer::spawn(1, move |_, _req| {
        ScriptedReply::redirect(302, target_url.clone())
    });

    let opts = FetchOptions {
        allow_private_ips: true,
        headers: vec![
            (
                "traceparent".to_owned(),
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_owned(),
            ),
            ("Tracestate".to_owned(), "vendor=value".to_owned()),
            ("X-Keep".to_owned(), "still-here".to_owned()),
        ],
        ..Default::default()
    };
    let resp = fetch_sync(&origin_server.url("/start"), &opts).unwrap();
    assert!(resp.redirected);
    assert_eq!(resp.text().unwrap(), "final");
}

#[test]
fn loopback_proxy_connect_works_with_allow_private_and_blocks_without() {
    // Minimal CONNECT proxy: record the CONNECT authority, tunnel, then
    // serve the tunneled origin-form request.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel::<(String, String)>();
    let proxy_thread = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut reader = BufReader::new(stream);
        let mut connect_line = String::new();
        reader.read_line(&mut connect_line).unwrap();
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
        }
        let mut tunneled_line = String::new();
        // CONNECT headers are already consumed; write the tunnel handshake
        // through the buffered reader's underlying stream.
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .unwrap();
        reader.read_line(&mut tunneled_line).unwrap();
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
        }
        let target = connect_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("")
            .to_owned();
        let tunneled_target = tunneled_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("")
            .to_owned();
        tx.send((target, tunneled_target)).unwrap();
        reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nvia-proxy",
            )
            .unwrap();
        let _ = reader.get_mut().shutdown(Shutdown::Both);
    });
    let proxy_url = format!("http://{proxy_addr}");
    let opts = FetchOptions {
        allow_private_ips: true,
        proxy: Some(proxy_url.clone()),
        ..Default::default()
    };
    let resp = fetch_sync("http://127.0.0.1:9/thing", &opts).unwrap();
    assert_eq!(resp.text().unwrap(), "via-proxy");
    let (connect_target, tunneled_target) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(connect_target, "127.0.0.1:9");
    assert_eq!(tunneled_target, "/thing");
    proxy_thread.join().unwrap();

    // With SSRF protection on, a loopback proxy/destination is refused
    // before any dial, on the initial hop.
    let blocked_opts = FetchOptions {
        allow_private_ips: false,
        proxy: Some(proxy_url),
        ..Default::default()
    };
    let err = fetch_sync("http://127.0.0.1:9/thing", &blocked_opts).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::SsrfBlocked, "{err:?}");
}

#[test]
fn cancelled_proxy_dns_maps_to_cancelled_not_network() {
    // A pre-cancelled request whose proxy would need DNS resolution:
    // the connector's cancelled-proxy-DNS `ConnectionAborted` error
    // must surface as `Cancelled`, never a generic network error.
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let opts = FetchOptions {
        allow_private_ips: true,
        proxy: Some("http://nonexistent.invalid:8080".to_owned()),
        ..Default::default()
    };
    let err =
        fetch_sync_cancellable("http://127.0.0.1:9/thing", &opts, Some(&cancel), None).unwrap_err();
    assert_eq!(err.code(), FetchErrorCode::Cancelled, "{err:?}");
}

#[test]
fn bound_plain_http_proxy_connects_to_validated_ip() {
    // Bound mode (`allow_private_ips == false`) with a hostname HTTP target
    // must CONNECT through the proxy to the policy-validated destination
    // IP — never the hostname — and then send the origin-form request with
    // the original `Host:` over that tunnel. Exercising this needs the
    // proxy itself on a public IP (a loopback proxy is SSRF-blocked in
    // bound mode), so the test binds 93.184.216.34 (example.com's public
    // address) when the host provides that loopback alias and skips
    // cleanly where it does not.
    let listener = match TcpListener::bind("93.184.216.34:0") {
        Ok(listener) => listener,
        Err(_) => return,
    };
    let proxy_addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let (tx, rx) = mpsc::channel::<(String, String, String)>();
    let proxy_thread = thread::spawn(move || {
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    if stop_thread.load(std::sync::atomic::Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return,
            }
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_nonblocking(false);
        let mut reader = BufReader::new(stream);
        let mut connect_line = String::new();
        if reader.read_line(&mut connect_line).is_err() {
            return;
        }
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) if line == "\r\n" || line == "\n" => break,
                Ok(_) => {}
            }
        }
        if reader
            .get_mut()
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .is_err()
        {
            return;
        }
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).is_err() {
            return;
        }
        let mut host_header = String::new();
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) if line == "\r\n" || line == "\n" => break,
                Ok(_) => {
                    if line.to_ascii_lowercase().starts_with("host:") {
                        host_header = line.trim().to_owned();
                    }
                }
            }
        }
        let target = connect_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("")
            .to_owned();
        let tunneled = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("")
            .to_owned();
        let _ = tx.send((target, tunneled, host_header));
        let _ = reader.get_mut().write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 14\r\nConnection: close\r\n\r\nvia-ip-connect",
        );
        let _ = reader.get_mut().shutdown(Shutdown::Both);
    });
    let opts = FetchOptions {
        allow_private_ips: false,
        proxy: Some(format!("http://{proxy_addr}")),
        timeout: Duration::from_secs(15),
        ..Default::default()
    };
    let result = fetch_sync("http://example.com:8080/thing", &opts);
    let observed = rx.recv_timeout(Duration::from_secs(2)).ok();
    stop.store(true, std::sync::atomic::Ordering::Release);
    let _ = proxy_thread.join();
    let Some((connect_target, tunneled_target, host_header)) = observed else {
        // No CONNECT was ever received (e.g. DNS unavailable in this
        // sandbox): nothing to assert about the tunnel.
        return;
    };
    let resp = result.expect("bound plain-HTTP proxy fetch");
    assert_eq!(resp.text().unwrap(), "via-ip-connect");
    assert_ne!(connect_target, "example.com:8080");
    assert!(
        !connect_target.to_ascii_lowercase().contains("example.com"),
        "CONNECT must target the validated IP, got {connect_target}"
    );
    let authority_ip = connect_target
        .rsplit_once(':')
        .map(|(ip, _port)| ip.trim_matches(['[', ']']))
        .unwrap_or("");
    assert!(
        authority_ip.parse::<std::net::IpAddr>().is_ok(),
        "CONNECT authority must be an IP literal, got {connect_target}"
    );
    assert_eq!(tunneled_target, "/thing");
    assert_eq!(host_header.to_ascii_lowercase(), "host: example.com:8080");
}

#[test]
fn download_rejects_symlinked_parent_directory() {
    let server = TestServer::spawn(1, |_, _| ScriptedReply::ok(b"data"));
    let dir = tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &link).unwrap();
    #[cfg(not(unix))]
    {
        return;
    }
    #[cfg(unix)]
    {
        let dest = link.join("file.bin");
        let opts = DownloadOptions {
            allow_private_ips: true,
            ..Default::default()
        };
        let err = download_sync(&server.url("/file"), &dest, &opts, None).unwrap_err();
        assert_eq!(err.code(), FetchErrorCode::InvalidOption, "{err:?}");
        assert!(!real.join("file.bin").exists());
    }
}
