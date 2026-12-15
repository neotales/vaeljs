//! Integration tests for `vaeljs-std` S3 against a loopback mock S3 server.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use vaeljs_std::s3::{
    AddressingStyle, ChecksumAlgorithm, PutOptions, S3Client, S3Config, address, parse_endpoint,
};
use zeroize::Zeroizing;

#[derive(Default)]
struct MockState {
    objects: HashMap<String, Vec<u8>>, // "bucket/key"
    uploads: HashMap<String, HashMap<u32, Vec<u8>>>,
    aborted_uploads: Vec<String>,
    requests: Vec<String>,
    saw_content_md5: bool,
    saw_authorization: bool,
    saw_unsigned_payload: bool,
    upload_counter: u64,
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn parse_range(header: &str, len: usize) -> (usize, usize) {
    // bytes=start-end
    let spec = header.trim_start_matches("bytes=");
    let (start_s, end_s) = spec.split_once('-').unwrap_or((spec, ""));
    let start: usize = start_s.parse().unwrap_or(0);
    let end: usize = if end_s.is_empty() {
        len.saturating_sub(1)
    } else {
        end_s.parse().unwrap_or(len - 1)
    };
    (start.min(len), end.min(len.saturating_sub(1)))
}

fn handle(stream: &mut std::net::TcpStream, state: &Arc<Mutex<MockState>>) {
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
    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; content_length];
    let _ = reader.read_exact(&mut body);
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0].to_owned();
    let raw_path = parts[1].to_owned();
    let (path, query) = match raw_path.split_once('?') {
        Some((p, q)) => (p.to_owned(), q.to_owned()),
        None => (raw_path.clone(), String::new()),
    };
    let query_map: HashMap<String, String> = query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        })
        .collect();

    let (status, resp_headers, resp_body): (u16, Vec<(String, String)>, Vec<u8>) = {
        let mut st = state.lock().unwrap();
        st.requests.push(format!("{method} {raw_path}"));
        if headers.contains_key("authorization") {
            st.saw_authorization = true;
        }
        if headers
            .get("x-amz-content-sha256")
            .is_some_and(|v| v == "UNSIGNED-PAYLOAD")
        {
            // Over HTTP the client must hash for real; record only that the
            // header was present so tests can assert it is not unsigned.
            st.saw_unsigned_payload = true;
        }
        if headers.contains_key("content-md5") {
            st.saw_content_md5 = true;
        }
        let segments: Vec<&str> = path.trim_start_matches('/').splitn(2, '/').collect();
        let bucket = segments.first().copied().unwrap_or("").to_owned();
        let key = segments.get(1).copied().unwrap_or("").to_owned();
        let full_key = format!("{bucket}/{key}");
        let xml =
            |inner: &str| format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>{inner}").into_bytes();
        let not_found = |code: &str, message: &str| {
            (
                404u16,
                vec![("content-type".to_owned(), "application/xml".to_owned())],
                xml(&format!(
                    "<Error><Code>{code}</Code><Message>{message}</Message><RequestId>REQ1</RequestId><HostId>HOST1</HostId></Error>"
                )),
            )
        };
        match method.as_str() {
            "PUT" if query_map.contains_key("partNumber") => {
                let upload_id = query_map.get("uploadId").cloned().unwrap_or_default();
                let part_number: u32 = query_map
                    .get("partNumber")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                st.uploads
                    .entry(upload_id)
                    .or_default()
                    .insert(part_number, body.clone());
                (
                    200,
                    vec![("etag".to_owned(), format!("\"etag-{part_number}\""))],
                    Vec::new(),
                )
            }
            "PUT" if headers.contains_key("x-amz-copy-source") => {
                let source = headers
                    .get("x-amz-copy-source")
                    .cloned()
                    .unwrap_or_default();
                let src_key = source.trim_start_matches('/').to_owned();
                match st.objects.get(&src_key).cloned() {
                    Some(bytes) => {
                        st.objects.insert(full_key.clone(), bytes);
                        (
                            200,
                            vec![],
                            xml(
                                "<CopyObjectResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><ETag>\"copy-etag\"</ETag><LastModified>2024-02-29T12:34:56.000Z</LastModified></CopyObjectResult>",
                            ),
                        )
                    }
                    None => not_found("NoSuchKey", "source missing"),
                }
            }
            "PUT" => {
                st.objects.insert(full_key, body.clone());
                (
                    200,
                    vec![("etag".to_owned(), "\"put-etag\"".to_owned())],
                    Vec::new(),
                )
            }
            "POST" if query_map.contains_key("uploads") => {
                st.upload_counter += 1;
                let upload_id = format!("upload-{}", st.upload_counter);
                st.uploads.insert(upload_id.clone(), HashMap::new());
                (
                    200,
                    vec![],
                    xml(&format!(
                        "<InitiateMultipartUploadResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Bucket>{}</Bucket><Key>{}</Key><UploadId>{upload_id}</UploadId></InitiateMultipartUploadResult>",
                        xml_escape(&bucket),
                        xml_escape(&key)
                    )),
                )
            }
            "POST" if query_map.contains_key("uploadId") => {
                let upload_id = query_map.get("uploadId").cloned().unwrap_or_default();
                let upload_parts = st.uploads.remove(&upload_id).unwrap_or_default();
                let mut assembled: Vec<u8> = Vec::new();
                let mut numbers: Vec<u32> = upload_parts.keys().copied().collect();
                numbers.sort_unstable();
                for n in numbers {
                    assembled.extend_from_slice(&upload_parts[&n]);
                }
                st.objects.insert(full_key, assembled);
                (
                    200,
                    vec![],
                    xml(&format!(
                        "<CompleteMultipartUploadResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Location>http://example.com/{}</Location><Bucket>{}</Bucket><Key>{}</Key><ETag>\"multi-etag\"</ETag></CompleteMultipartUploadResult>",
                        xml_escape(&key),
                        xml_escape(&bucket),
                        xml_escape(&key)
                    )),
                )
            }
            "POST" if query_map.contains_key("delete") => {
                let text = String::from_utf8_lossy(&body);
                let mut deleted_xml = String::new();
                let mut remaining = text.as_ref();
                while let Some(start) = remaining.find("<Key>") {
                    let after = &remaining[start + 5..];
                    let Some(end) = after.find("</Key>") else {
                        break;
                    };
                    let deleted_key = &after[..end];
                    st.objects.remove(&format!("{bucket}/{deleted_key}"));
                    deleted_xml.push_str(&format!(
                        "<Deleted><Key>{}</Key></Deleted>",
                        xml_escape(deleted_key)
                    ));
                    remaining = &after[end..];
                }
                (
                    200,
                    vec![],
                    xml(&format!(
                        "<DeleteResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">{deleted_xml}</DeleteResult>"
                    )),
                )
            }
            "DELETE" if query_map.contains_key("uploadId") => {
                let upload_id = query_map.get("uploadId").cloned().unwrap_or_default();
                st.uploads.remove(&upload_id);
                st.aborted_uploads.push(upload_id);
                (204, vec![], Vec::new())
            }
            "DELETE" => {
                st.objects.remove(&full_key);
                (204, vec![], Vec::new())
            }
            "HEAD" => match st.objects.get(&full_key) {
                Some(bytes) => (
                    200,
                    vec![
                        ("content-length".to_owned(), bytes.len().to_string()),
                        ("etag".to_owned(), "\"etag\"".to_owned()),
                        (
                            "last-modified".to_owned(),
                            "Thu, 29 Feb 2024 12:34:56 GMT".to_owned(),
                        ),
                        (
                            "content-type".to_owned(),
                            "application/octet-stream".to_owned(),
                        ),
                        ("x-amz-meta-foo".to_owned(), "bar".to_owned()),
                    ],
                    Vec::new(),
                ),
                None => (404, vec![], Vec::new()),
            },
            "GET" if query_map.contains_key("list-type") => {
                let prefix = query_map.get("prefix").cloned().unwrap_or_default();
                let mut keys: Vec<&String> = st
                    .objects
                    .keys()
                    .filter(|k| {
                        k.starts_with(&format!("{bucket}/"))
                            && k[bucket.len() + 1..].starts_with(&prefix)
                    })
                    .collect();
                keys.sort();
                let mut inner = format!(
                    "<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>{}</Name><Prefix>{}</Prefix><KeyCount>{}</KeyCount><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>",
                    xml_escape(&bucket),
                    xml_escape(&prefix),
                    keys.len()
                );
                for k in keys {
                    let obj_key = &k[bucket.len() + 1..];
                    inner.push_str(&format!(
                        "<Contents><Key>{}</Key><LastModified>2024-02-29T12:34:56.000Z</LastModified><ETag>\"etag\"</ETag><Size>{}</Size><StorageClass>STANDARD</StorageClass></Contents>",
                        xml_escape(obj_key),
                        st.objects.get(k).map_or(0, Vec::len)
                    ));
                }
                inner.push_str("</ListBucketResult>");
                (200, vec![], xml(&inner))
            }
            "GET" => match st.objects.get(&full_key).cloned() {
                Some(bytes) => {
                    let (data, code) = if let Some(range) = headers.get("range") {
                        let (start, end) = parse_range(range, bytes.len());
                        (bytes[start..=end.min(bytes.len() - 1)].to_vec(), 206)
                    } else {
                        (bytes.clone(), 200)
                    };
                    (
                        code,
                        vec![
                            ("content-length".to_owned(), data.len().to_string()),
                            ("etag".to_owned(), "\"etag\"".to_owned()),
                            (
                                "content-type".to_owned(),
                                "application/octet-stream".to_owned(),
                            ),
                        ],
                        data,
                    )
                }
                None => not_found("NoSuchKey", "The specified key does not exist."),
            },
            _ => (501, vec![], Vec::new()),
        }
    };
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        206 => "Partial Content",
        404 => "Not Found",
        _ => "Error",
    };
    let mut response = format!("HTTP/1.1 {status} {reason}\r\n");
    let mut has_length = false;
    for (name, value) in &resp_headers {
        if name == "content-length" {
            has_length = true;
        }
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    if !has_length {
        response.push_str(&format!("content-length: {}\r\n", resp_body.len()));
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
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct MockServer {
    endpoint: String,
    state: Arc<Mutex<MockState>>,
}

fn start_mock() -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(MockState::default()));
    let server_state = Arc::clone(&state);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let conn_state = Arc::clone(&server_state);
            thread::spawn(move || handle(&mut stream, &conn_state));
        }
    });
    MockServer {
        endpoint: format!("http://127.0.0.1:{port}"),
        state,
    }
}

fn test_config(endpoint: &str) -> S3Config {
    S3Config {
        bucket: Some("testbucket".to_owned()),
        endpoint: Some(endpoint.to_owned()),
        region: Some("us-east-1".to_owned()),
        access_key_id: Some(Zeroizing::new("AKIDEXAMPLE".to_owned())),
        secret_access_key: Some(Zeroizing::new("test-secret-value".to_owned())),
        allow_insecure_http: true,
        allow_private_ips: true,
        ..S3Config::default()
    }
}

#[test]
fn roundtrip_put_get_stat_exists_delete_and_range() {
    let mock = start_mock();
    let client = S3Client::new(test_config(&mock.endpoint)).unwrap();
    let payload: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
    let put_opts = PutOptions {
        content_type: Some("application/x-test".to_owned()),
        metadata: vec![("owner".to_owned(), "integration".to_owned())],
        checksum_algorithm: Some(ChecksumAlgorithm::Crc32),
        ..PutOptions::default()
    };
    let result = client
        .put_bytes(None, "dir/object.bin", &payload, &put_opts, None)
        .unwrap();
    assert_eq!(result.size, payload.len() as u64);
    assert!(result.checksum.is_some());

    assert!(client.exists(None, "dir/object.bin", None).unwrap());
    assert!(!client.exists(None, "missing.bin", None).unwrap());

    let stat = client.stat(None, "dir/object.bin", None).unwrap();
    assert_eq!(stat.size, payload.len() as u64);
    assert_eq!(stat.key, "dir/object.bin");

    let got = client
        .get_bytes(None, "dir/object.bin", None, None, None)
        .unwrap();
    assert_eq!(got.bytes, payload);

    let range = client
        .get_bytes(None, "dir/object.bin", Some((10, Some(19))), None, None)
        .unwrap();
    assert_eq!(range.bytes.as_slice(), &payload[10..20]);

    let copy = client
        .copy_object(
            None,
            "dir/object.bin",
            None,
            None,
            "dir/copy.bin",
            &vaeljs_std::s3::CopyOptions::default(),
            None,
        )
        .unwrap();
    assert!(!copy.etag.is_empty());
    assert!(client.exists(None, "dir/copy.bin", None).unwrap());

    client.delete_object(None, "dir/object.bin", None).unwrap();
    assert!(!client.exists(None, "dir/object.bin", None).unwrap());

    let err = client
        .get_bytes(None, "dir/object.bin", None, None, None)
        .unwrap_err();
    assert_eq!(err.code.as_str(), "VAEL_S3_NOT_FOUND");
    assert_eq!(err.s3_code.as_deref(), Some("NoSuchKey"));
    assert_eq!(err.request_id.as_deref(), Some("REQ1"));

    let state = mock.state.lock().unwrap();
    assert!(state.saw_authorization, "Authorization header was signed");
    assert!(
        !state.saw_unsigned_payload,
        "HTTP transport must sign the real payload hash"
    );
}

#[test]
fn list_and_delete_many_with_content_md5() {
    let mock = start_mock();
    let client = S3Client::new(test_config(&mock.endpoint)).unwrap();
    for name in ["a/1.txt", "a/2.txt", "b.txt"] {
        client
            .put_bytes(None, name, b"data", &PutOptions::default(), None)
            .unwrap();
    }
    let page = client
        .list(None, Some("a/"), None, None, None, None, false, None)
        .unwrap();
    let keys: Vec<&str> = page.contents.iter().map(|c| c.key.as_str()).collect();
    assert_eq!(keys, vec!["a/1.txt", "a/2.txt"]);

    let result = client
        .delete_many(
            None,
            &["a/1.txt".to_owned(), "a/2.txt".to_owned()],
            false,
            false,
            None,
        )
        .unwrap();
    assert_eq!(result.deleted.len(), 2);
    assert!(result.errors.is_empty());
    assert!(mock.state.lock().unwrap().saw_content_md5);

    // Sequential fallback (GCS HMAC style).
    let result = client
        .delete_many(None, &["b.txt".to_owned()], false, true, None)
        .unwrap();
    assert_eq!(result.deleted.len(), 1);
    assert!(!client.exists(None, "b.txt", None).unwrap());
}

#[test]
fn multipart_put_and_writer_abort_cleanup() {
    let mock = start_mock();
    let client = S3Client::new(test_config(&mock.endpoint)).unwrap();
    let payload: Vec<u8> = (0..3000u32).map(|i| (i % 97) as u8).collect();
    let opts = PutOptions {
        part_size: Some(1024),
        multipart_threshold: Some(2048),
        ..PutOptions::default()
    };
    let result = client
        .put_bytes(None, "big.bin", &payload, &opts, None)
        .unwrap();
    assert_eq!(result.size, 3000);
    let got = client.get_bytes(None, "big.bin", None, None, None).unwrap();
    assert_eq!(got.bytes, payload);

    // Writer abort must issue AbortMultipartUpload.
    let mut writer = client.writer(None, "aborted.bin", opts.clone());
    writer.write(&vec![7u8; 2500], None).unwrap();
    assert!(writer.parts_uploaded() >= 1);
    writer.abort(None).unwrap();
    let state = mock.state.lock().unwrap();
    assert!(
        state
            .requests
            .iter()
            .any(|r| r.contains("uploadId=upload-")),
        "abort request recorded"
    );
    assert!(
        !state.aborted_uploads.is_empty(),
        "server saw AbortMultipartUpload"
    );
}

#[test]
fn addressing_modes() {
    let aws = parse_endpoint("https://s3.eu-west-1.amazonaws.com").unwrap();
    let aws_ep = vaeljs_std::s3::ResolvedEndpoint {
        url: aws,
        region: "eu-west-1".to_owned(),
    };
    let cfg = S3Config {
        access_key_id: Some(Zeroizing::new("AK".to_owned())),
        secret_access_key: Some(Zeroizing::new("SK".to_owned())),
        ..S3Config::default()
    };
    let target = address(&aws_ep, &cfg, "mybucket", Some("a/b.txt"));
    assert_eq!(
        target.url,
        "https://mybucket.s3.eu-west-1.amazonaws.com/a/b.txt"
    );
    assert!(!target.path_style);
    // Dotted bucket falls back to path style on AWS.
    let dotted = address(&aws_ep, &cfg, "my.bucket", Some("k"));
    assert!(
        dotted.path_style,
        "dotted bucket uses path style: {}",
        dotted.url
    );

    let minio = parse_endpoint("http://127.0.0.1:9000").unwrap();
    let minio_ep = vaeljs_std::s3::ResolvedEndpoint {
        url: minio,
        region: "us-east-1".to_owned(),
    };
    let target = address(&minio_ep, &cfg, "bucket", Some("k e y.txt"));
    assert_eq!(target.url, "http://127.0.0.1:9000/bucket/k%20e%20y.txt");
    assert!(target.path_style);

    // forcePathStyle wins on AWS too.
    let mut forced = cfg.clone();
    forced.force_path_style = Some(true);
    let target = address(&aws_ep, &forced, "mybucket", Some("k"));
    assert!(target.path_style);

    // Explicit virtual-hosted wins on a custom endpoint.
    let mut vh = cfg;
    vh.addressing_style = AddressingStyle::VirtualHosted;
    let target = address(&minio_ep, &vh, "bucket", Some("k"));
    assert!(!target.path_style);
    assert!(
        target.url.starts_with("http://bucket.127.0.0.1:9000/k"),
        "{}",
        target.url
    );
}

#[test]
fn security_defaults_fail_closed() {
    // http without opt-in
    let mut cfg = test_config("http://minio.example.com");
    cfg.allow_insecure_http = false;
    cfg.allow_private_ips = false;
    let err = S3Client::new(cfg).unwrap_err();
    assert_eq!(err.code.as_str(), "VAEL_S3_INSECURE_TRANSPORT");

    // https loopback without allow_private_ips
    let mut cfg = test_config("https://127.0.0.1:9000");
    cfg.allow_insecure_http = true;
    cfg.allow_private_ips = false;
    let err = S3Client::new(cfg).unwrap_err();
    assert_eq!(err.code.as_str(), "VAEL_S3_SSRF_BLOCKED");

    // missing credentials
    let mut cfg = test_config("https://s3.us-east-1.amazonaws.com");
    cfg.access_key_id = None;
    let err = S3Client::new(cfg).unwrap_err();
    assert_eq!(err.code.as_str(), "VAEL_S3_INVALID_OPTION");
    assert!(
        !err.message.contains("test-secret-value"),
        "secret must never appear in errors: {err}"
    );
}

#[test]
fn credential_redaction_in_debug_and_errors() {
    let cfg = test_config("https://s3.us-east-1.amazonaws.com");
    let debug = format!("{cfg:?}");
    assert!(
        !debug.contains("test-secret-value"),
        "secret leaked: {debug}"
    );
    assert!(!debug.contains("AKIDEXAMPLE"), "access key leaked: {debug}");
    let client = S3Client::new(cfg).unwrap();
    let debug = format!("{client:?}");
    assert!(!debug.contains("test-secret-value"));
}

#[test]
fn presign_query_params_and_path_style() {
    let mock = start_mock();
    let client = S3Client::new(test_config(&mock.endpoint)).unwrap();
    let url = client
        .presign(
            None,
            "dir/a file.txt",
            &vaeljs_std::s3::PresignOptions {
                method: "GET".to_owned(),
                expires_in: 600,
                response_content_type: Some("text/plain".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(url.contains("/testbucket/dir/a%20file.txt"), "url: {url}");
    assert!(
        url.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"),
        "url: {url}"
    );
    assert!(url.contains("X-Amz-Expires=600"), "url: {url}");
    assert!(
        url.contains("X-Amz-Credential=AKIDEXAMPLE%2F"),
        "url: {url}"
    );
    assert!(
        url.contains("response-content-type=text%2Fplain"),
        "url: {url}"
    );
    let signature = url.rsplit("X-Amz-Signature=").next().unwrap();
    assert_eq!(signature.len(), 64, "url: {url}");
    assert!(signature.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(!url.contains("test-secret-value"));
}
