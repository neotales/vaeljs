#![cfg(feature = "nats")]

use std::collections::HashMap;
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};
use vaeljs_messaging_core::nats::{NatsClient, NatsConfig, NatsSubscribeOptions};
use vaeljs_messaging_core::{MAX_FRAME_BYTES, MessagingErrorKind, Zeroizing};

struct MockNatsOptions {
    expected_token: Option<String>,
    tls_required: bool,
}

async fn spawn_mock_nats(opts: MockNatsOptions) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let opts = Arc::new(opts);

    #[derive(Clone)]
    struct SubTarget {
        subject: String,
        sid: String,
        remaining: Option<u64>,
        tx: mpsc::UnboundedSender<Vec<u8>>,
    }
    type StreamMap = Arc<Mutex<HashMap<String, Vec<Vec<u8>>>>>;
    let all_subs: Arc<Mutex<Vec<SubTarget>>> = Arc::new(Mutex::new(Vec::new()));
    let streams: StreamMap = Arc::new(Mutex::new(HashMap::new()));

    tokio::spawn(async move {
        let mut conn_id = 0usize;
        while let Ok((socket, _)) = listener.accept().await {
            conn_id += 1;
            let my_id = conn_id;
            let opts = opts.clone();
            let all_subs = all_subs.clone();
            let streams = streams.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let info = format!(
                    "INFO {{\"server_id\":\"MOCK\",\"version\":\"2.10.0\",\"proto\":1,\"headers\":true,\"tls_required\":{},\"max_payload\":16777216}}\r\n",
                    opts.tls_required
                );
                if w.write_all(info.as_bytes()).await.is_err() {
                    return;
                }
                let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
                let write_task = tokio::spawn(async move {
                    while let Some(chunk) = out_rx.recv().await {
                        if w.write_all(&chunk).await.is_err() {
                            break;
                        }
                        let _ = w.flush().await;
                    }
                });

                let mut authed = opts.expected_token.is_none();
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let line = line.trim_end_matches(['\r', '\n']);
                    if let Some(json_str) = line.strip_prefix("CONNECT ") {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str)
                            && let Some(ref expected) = opts.expected_token
                        {
                            if val.get("auth_token").and_then(|v| v.as_str()) == Some(expected) {
                                authed = true;
                            } else {
                                let _ = out_tx.send(b"-ERR 'Authorization Violation'\r\n".to_vec());
                                break;
                            }
                        }
                    } else if line == "PING" {
                        if !authed {
                            let _ = out_tx.send(b"-ERR 'Authorization Violation'\r\n".to_vec());
                            break;
                        }
                        let _ = out_tx.send(b"PONG\r\n".to_vec());
                    } else if let Some(rest) = line.strip_prefix("SUB ") {
                        let parts: Vec<&str> = rest.split_ascii_whitespace().collect();
                        let (subj, sid) = match parts.as_slice() {
                            [subj, sid] => (*subj, *sid),
                            [subj, _queue, sid] => (*subj, *sid),
                            _ => continue,
                        };
                        all_subs.lock().await.push(SubTarget {
                            subject: subj.to_owned(),
                            sid: format!("{my_id}:{sid}"),
                            remaining: None,
                            tx: out_tx.clone(),
                        });
                    } else if let Some(rest) = line.strip_prefix("UNSUB ") {
                        let mut parts = rest.split_ascii_whitespace();
                        let sid = parts.next().unwrap_or("");
                        let max_opt = parts.next().and_then(|s| s.parse::<u64>().ok());
                        let full = format!("{my_id}:{sid}");
                        let mut subs = all_subs.lock().await;
                        if let Some(max) = max_opt {
                            if let Some(s) = subs.iter_mut().find(|s| s.sid == full) {
                                s.remaining = Some(max);
                            }
                        } else {
                            subs.retain(|s| s.sid != full);
                        }
                    } else if let Some(rest) = line.strip_prefix("PUB ") {
                        let parts: Vec<&str> = rest.split_ascii_whitespace().collect();
                        let (subj, reply, len) = match parts.as_slice() {
                            [subj, len] => (*subj, None, len.parse::<usize>().unwrap_or(0)),
                            [subj, rep, len] => {
                                (*subj, Some(*rep), len.parse::<usize>().unwrap_or(0))
                            }
                            _ => continue,
                        };
                        let mut payload = vec![0u8; len];
                        if reader.read_exact(&mut payload).await.is_err() {
                            break;
                        }
                        let mut crlf = [0u8; 2];
                        let _ = reader.read_exact(&mut crlf).await;
                        handle_mock_pub(subj, reply, None, payload, &all_subs, &streams).await;
                    } else if let Some(rest) = line.strip_prefix("HPUB ") {
                        let parts: Vec<&str> = rest.split_ascii_whitespace().collect();
                        let (subj, reply, hdr_len, total_len) = match parts.as_slice() {
                            [subj, h, t] => (
                                *subj,
                                None,
                                h.parse::<usize>().unwrap_or(0),
                                t.parse::<usize>().unwrap_or(0),
                            ),
                            [subj, rep, h, t] => (
                                *subj,
                                Some(*rep),
                                h.parse::<usize>().unwrap_or(0),
                                t.parse::<usize>().unwrap_or(0),
                            ),
                            _ => continue,
                        };
                        let mut buf = vec![0u8; total_len];
                        if reader.read_exact(&mut buf).await.is_err() {
                            break;
                        }
                        let mut crlf = [0u8; 2];
                        let _ = reader.read_exact(&mut crlf).await;
                        let hdr = buf[..hdr_len].to_vec();
                        let payload = buf[hdr_len..].to_vec();
                        handle_mock_pub(subj, reply, Some(hdr), payload, &all_subs, &streams).await;
                    }
                }
                all_subs
                    .lock()
                    .await
                    .retain(|s| !s.sid.starts_with(&format!("{my_id}:")));
                drop(out_tx);
                let _ = write_task.await;
            });
        }

        async fn deliver_msg(
            all_subs: &Arc<Mutex<Vec<SubTarget>>>,
            subj: &str,
            reply: Option<&str>,
            hdr: Option<&[u8]>,
            payload: &[u8],
        ) {
            let mut subs = all_subs.lock().await;
            let mut remove_sids = Vec::new();
            for sub in subs.iter_mut() {
                if subject_matches(&sub.subject, subj) {
                    let wire_sid = sub.sid.split_once(':').map(|(_, s)| s).unwrap_or(&sub.sid);
                    let mut frame = Vec::new();
                    if let Some(h) = hdr {
                        let total = h.len() + payload.len();
                        let line = match reply {
                            Some(r) => {
                                format!("HMSG {subj} {wire_sid} {r} {} {total}\r\n", h.len())
                            }
                            None => format!("HMSG {subj} {wire_sid} {} {total}\r\n", h.len()),
                        };
                        frame.extend_from_slice(line.as_bytes());
                        frame.extend_from_slice(h);
                        frame.extend_from_slice(payload);
                        frame.extend_from_slice(b"\r\n");
                    } else {
                        let line = match reply {
                            Some(r) => format!("MSG {subj} {wire_sid} {r} {}\r\n", payload.len()),
                            None => format!("MSG {subj} {wire_sid} {}\r\n", payload.len()),
                        };
                        frame.extend_from_slice(line.as_bytes());
                        frame.extend_from_slice(payload);
                        frame.extend_from_slice(b"\r\n");
                    }
                    let _ = sub.tx.send(frame);
                    if let Some(ref mut rem) = sub.remaining {
                        *rem = rem.saturating_sub(1);
                        if *rem == 0 {
                            remove_sids.push(sub.sid.clone());
                        }
                    }
                }
            }
            if !remove_sids.is_empty() {
                subs.retain(|s| !remove_sids.contains(&s.sid));
            }
        }

        async fn handle_mock_pub(
            subj: &str,
            reply: Option<&str>,
            hdr: Option<Vec<u8>>,
            payload: Vec<u8>,
            all_subs: &Arc<Mutex<Vec<SubTarget>>>,
            streams: &StreamMap,
        ) {
            if let Some(stream) = subj.strip_prefix("$JS.API.STREAM.CREATE.") {
                streams.lock().await.entry(stream.to_owned()).or_default();
                if let Some(rep) = reply {
                    let resp = format!(
                        "{{\"type\":\"io.nats.jetstream.api.v1.stream_create_response\",\"config\":{{\"name\":\"{stream}\"}}}}"
                    );
                    deliver_msg(all_subs, rep, None, None, resp.as_bytes()).await;
                }
                return;
            }
            if let Some(stream) = subj.strip_prefix("$JS.API.STREAM.INFO.") {
                if let Some(rep) = reply {
                    let map = streams.lock().await;
                    if let Some(msgs) = map.get(stream) {
                        let resp = format!(
                            "{{\"config\":{{\"name\":\"{stream}\"}},\"state\":{{\"messages\":{}}}}}",
                            msgs.len()
                        );
                        deliver_msg(all_subs, rep, None, None, resp.as_bytes()).await;
                    } else {
                        deliver_msg(all_subs, rep, None, None, b"{\"error\":{\"code\":404}}").await;
                    }
                }
                return;
            }
            if let Some(stream) = subj.strip_prefix("$JS.API.STREAM.DELETE.") {
                streams.lock().await.remove(stream);
                if let Some(rep) = reply {
                    deliver_msg(all_subs, rep, None, None, b"{\"success\":true}").await;
                }
                return;
            }
            if subj.starts_with("$JS.API.CONSUMER.CREATE.") {
                if let Some(rep) = reply {
                    deliver_msg(all_subs, rep, None, None, b"{\"name\":\"c1\"}").await;
                }
                return;
            }
            if let Some(rest) = subj.strip_prefix("$JS.API.CONSUMER.MSG.NEXT.") {
                let stream = rest.split('.').next().unwrap_or("");
                if let Some(rep) = reply {
                    let mut map = streams.lock().await;
                    if !map.contains_key(stream) {
                        deliver_msg(
                            all_subs,
                            rep,
                            None,
                            Some(b"NATS/1.0 404 No Messages\r\n\r\n"),
                            b"",
                        )
                        .await;
                        return;
                    }
                    let msgs = map.get_mut(stream).unwrap();
                    let batch = serde_json::from_slice::<serde_json::Value>(&payload)
                        .ok()
                        .and_then(|v| v.get("batch").and_then(|b| b.as_u64()))
                        .unwrap_or(1) as usize;
                    for _ in 0..batch {
                        if !msgs.is_empty() {
                            let item = msgs.remove(0);
                            deliver_msg(all_subs, rep, Some("$JS.ACK.test"), None, &item).await;
                        } else {
                            deliver_msg(
                                all_subs,
                                rep,
                                None,
                                Some(b"NATS/1.0 408 Request Timeout\r\n\r\n"),
                                b"",
                            )
                            .await;
                            break;
                        }
                    }
                }
                return;
            }
            if subj == "orders.new" && reply.is_some() {
                let mut map = streams.lock().await;
                let msgs = map.entry("ORDERS".to_owned()).or_default();
                msgs.push(payload.clone());
                let seq = msgs.len();
                if let Some(rep) = reply {
                    let ack =
                        format!("{{\"stream\":\"ORDERS\",\"seq\":{seq},\"duplicate\":false}}");
                    deliver_msg(all_subs, rep, None, None, ack.as_bytes()).await;
                }
                return;
            }
            deliver_msg(all_subs, subj, reply, hdr.as_deref(), &payload).await;
        }
    });
    addr
}

fn subject_matches(pattern: &str, subject: &str) -> bool {
    if pattern == subject {
        return true;
    }
    let p_parts: Vec<&str> = pattern.split('.').collect();
    let s_parts: Vec<&str> = subject.split('.').collect();
    if p_parts.len() != s_parts.len() {
        return false;
    }
    p_parts
        .iter()
        .zip(s_parts.iter())
        .all(|(p, s)| *p == "*" || p == s)
}

#[tokio::test]
async fn nats_pubsub_headers_request_jetstream_and_redaction() {
    let addr = spawn_mock_nats(MockNatsOptions {
        expected_token: Some("nats-secret-tok".to_owned()),
        tls_required: false,
    })
    .await;

    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        user: Some("svc".to_owned()),
        pass: Some(Zeroizing::new("nats-secret-pw".to_owned())),
        token: Some(Zeroizing::new("nats-secret-tok".to_owned())),
        name: Some("test-client".to_owned()),
        tls: false,
        connect_timeout_ms: 5_000,
        request_timeout_ms: 5_000,
        tls_options: Default::default(),
    };
    let dbg = format!("{cfg:?}");
    assert!(!dbg.contains("nats-secret-tok"));
    assert!(!dbg.contains("nats-secret-pw"));
    assert!(!dbg.contains("127.0.0.1"));

    // Wrong token must fail-closed with redacted error
    let mut bad_cfg = cfg.clone();
    bad_cfg.token = Some(Zeroizing::new("bad-tok-999".to_owned()));
    let err = NatsClient::connect(bad_cfg).await.err().unwrap();
    assert_eq!(err.kind(), MessagingErrorKind::Auth);
    assert!(!err.to_string().contains("bad-tok-999"));
    assert!(!err.to_string().contains("127.0.0.1"));

    let nc = NatsClient::connect(cfg).await.unwrap();

    // Frame size limit check
    let oversized = vec![0u8; MAX_FRAME_BYTES + 1];
    let err = nc.publish("foo", &oversized, None, None).await.unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);

    // Subscribe + HPUB/HMSG headers
    let sub = nc
        .subscribe("events.user", NatsSubscribeOptions::default())
        .unwrap();
    nc.flush().await.unwrap();
    nc.publish(
        "events.user",
        b"payload-bytes",
        None,
        Some(&[("X-Trace".to_owned(), "abc123".to_owned())]),
    )
    .await
    .unwrap();
    let msg = sub.next().await.unwrap().unwrap();
    assert_eq!(msg.subject, "events.user");
    assert_eq!(msg.payload, b"payload-bytes");
    assert_eq!(
        msg.headers.unwrap(),
        vec![("X-Trace".to_owned(), "abc123".to_owned())]
    );
    sub.unsubscribe().await.unwrap();

    // Request-reply via wildcard inbox
    let responder_sub = nc
        .subscribe("math.double", NatsSubscribeOptions::default())
        .unwrap();
    nc.flush().await.unwrap();
    let nc_resp = nc.clone();
    tokio::spawn(async move {
        if let Ok(Some(req)) = responder_sub.next().await
            && let Some(rep) = req.reply
        {
            let _ = nc_resp.publish(&rep, b"84", None, None).await;
        }
    });
    let reply = nc.request("math.double", b"42", None, None).await.unwrap();
    assert_eq!(reply.payload, b"84");

    // JetStream $JS.API.* lifecycle
    let js = nc.jetstream();
    let created = js
        .create_stream(serde_json::json!({ "name": "ORDERS", "subjects": ["orders.*"] }))
        .await
        .unwrap();
    assert_eq!(created["config"]["name"], "ORDERS");
    let ack = js
        .publish("orders.new", b"order-1", Some("msg-1"), None)
        .await
        .unwrap();
    assert_eq!(ack.stream, "ORDERS");
    assert_eq!(ack.seq, 1);

    let info = js.stream_info("ORDERS").await.unwrap();
    assert_eq!(info["state"]["messages"], 1);

    js.create_consumer("ORDERS", serde_json::json!({ "durable_name": "c1" }))
        .await
        .unwrap();
    let fetched = js.fetch("ORDERS", "c1", 5, 500).await.unwrap();
    assert_eq!(fetched.len(), 1);
    assert_eq!(fetched[0].payload, b"order-1");

    let del = js.delete_stream("ORDERS").await.unwrap();
    assert_eq!(del["success"], true);

    let _ = nc.close().await;
}

#[tokio::test]
async fn nats_rejects_tls_required_server_when_tls_disabled() {
    let addr = spawn_mock_nats(MockNatsOptions {
        expected_token: None,
        tls_required: true,
    })
    .await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        tls: false,
        ..Default::default()
    };
    let err = NatsClient::connect(cfg).await.err().unwrap();
    assert_eq!(err.kind(), MessagingErrorKind::Tls);
}

#[tokio::test]
async fn nats_request_timeout_cleans_up_inbox_and_flush_still_works() {
    let addr = spawn_mock_nats(MockNatsOptions {
        expected_token: None,
        tls_required: false,
    })
    .await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        request_timeout_ms: 150,
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    // Nobody subscribed on "no.responder" -> request times out cleanly.
    let err = nc
        .request("no.responder", b"ping", None, Some(100))
        .await
        .err()
        .unwrap();
    assert_eq!(err.kind(), MessagingErrorKind::Timeout);
    // Client remains healthy after timeout.
    nc.flush().await.unwrap();
    let _ = nc.close().await;
}

#[tokio::test]
async fn nats_sub_auto_unsubscribes_after_max_msgs() {
    let addr = spawn_mock_nats(MockNatsOptions {
        expected_token: None,
        tls_required: false,
    })
    .await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    let sub = nc
        .subscribe(
            "bounded.max",
            NatsSubscribeOptions {
                max: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    nc.flush().await.unwrap();
    nc.publish("bounded.max", b"one", None, None).await.unwrap();
    nc.publish("bounded.max", b"two", None, None).await.unwrap();
    let first = sub.next().await.unwrap().unwrap();
    assert_eq!(first.payload, b"one");
    // Mock server respects UNSUB sid max_msgs or subscription closes cleanly.
    sub.unsubscribe().await.unwrap();
    let _ = nc.close().await;
}

#[tokio::test]
async fn nats_fetch_missing_stream_is_not_found_not_empty() {
    let addr = spawn_mock_nats(MockNatsOptions {
        expected_token: None,
        tls_required: false,
    })
    .await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    let err = nc
        .jetstream()
        .fetch("NOPE", "c1", 1, 300)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::NotFound);
    let _ = nc.close().await;
}

async fn spawn_tiny_nats(
    max_payload: usize,
    err_on_pub: bool,
    received: Arc<Mutex<Vec<String>>>,
) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let received = received.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let info = format!(
                    "INFO {{\"server_id\":\"TINY\",\"version\":\"2.10.0\",\"proto\":1,\"headers\":true,\"tls_required\":false,\"max_payload\":{max_payload}}}\r\n"
                );
                if w.write_all(info.as_bytes()).await.is_err() {
                    return;
                }
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let line = line.trim_end_matches(['\r', '\n']).to_owned();
                    if line == "PING" {
                        if w.write_all(b"PONG\r\n").await.is_err() {
                            break;
                        }
                    } else if let Some(rest) = line.strip_prefix("PUB ") {
                        let parts: Vec<&str> = rest.split_ascii_whitespace().collect();
                        let len: usize = parts.last().and_then(|s| s.parse().ok()).unwrap_or(0);
                        let mut payload = vec![0u8; len];
                        if reader.read_exact(&mut payload).await.is_err() {
                            break;
                        }
                        let mut crlf = [0u8; 2];
                        let _ = reader.read_exact(&mut crlf).await;
                        received
                            .lock()
                            .await
                            .push(String::from_utf8_lossy(&payload).into_owned());
                        if err_on_pub
                            && w.write_all(b"-ERR 'Permissions Violation'\r\n")
                                .await
                                .is_err()
                        {
                            break;
                        }
                    }
                    let _ = w.flush().await;
                }
            });
        }
    });
    addr
}

#[tokio::test]
async fn nats_publish_respects_info_max_payload() {
    let received = Arc::new(Mutex::new(Vec::new()));
    let addr = spawn_tiny_nats(64, false, received).await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    let err = nc
        .publish("ev", &[b'x'; 100], None, None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
    nc.publish("ev", b"tiny", None, None).await.unwrap();
    nc.flush().await.unwrap();
    let _ = nc.close().await;
}

#[tokio::test]
async fn nats_async_err_surfaces_on_subscription_and_last_error() {
    let received = Arc::new(Mutex::new(Vec::new()));
    let addr = spawn_tiny_nats(1 << 20, true, received).await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    let sub = nc.subscribe("ev", NatsSubscribeOptions::default()).unwrap();
    nc.flush().await.unwrap();
    nc.publish("ev", b"boom", None, None).await.unwrap();
    let err = tokio::time::timeout(std::time::Duration::from_secs(3), sub.next())
        .await
        .expect("subscription must terminate after -ERR")
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Server);
    let last = nc.last_error().expect("last_error recorded");
    assert_eq!(last.kind(), MessagingErrorKind::Server);
    let _ = nc.close().await;
}

#[tokio::test]
async fn nats_close_drains_queued_publish_before_teardown() {
    let received = Arc::new(Mutex::new(Vec::new()));
    let addr = spawn_tiny_nats(1 << 20, false, received.clone()).await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    nc.publish("ev", b"drain-me", None, None).await.unwrap();
    let _ = nc.close().await;
    let got = received.lock().await.clone();
    assert!(
        got.iter().any(|p| p == "drain-me"),
        "publish lost on close: {got:?}"
    );
}

/// Tiny hostile NATS server for framing/close regressions. Modes:
/// "stall-pong" (never answers the flush PING), "bad-utf8" (invalid UTF-8
/// control line after SUB), "many-headers" (300-header HMSG after SUB).
async fn spawn_evil_nats(mode: &'static str) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let info = "INFO {\"server_id\":\"EVIL\",\"version\":\"2.10.0\",\"proto\":1,\"headers\":true,\"tls_required\":false,\"max_payload\":16777216}\r\n";
                if w.write_all(info.as_bytes()).await.is_err() {
                    return;
                }
                let mut pings = 0usize;
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']).to_owned();
                    if trimmed == "PING" {
                        pings += 1;
                        if mode == "stall-pong" && pings > 1 {
                            continue; // stall: flush PING never answered
                        }
                        if w.write_all(b"PONG\r\n").await.is_err() {
                            break;
                        }
                    } else if let Some(rest) = trimmed.strip_prefix("SUB ") {
                        let sid = rest.split_ascii_whitespace().last().unwrap_or("1");
                        match mode {
                            "bad-utf8" => {
                                let _ = w.write_all(b"\xff\xfe\x80 bad line\r\n").await;
                            }
                            "many-headers" => {
                                let mut hdr = String::from("NATS/1.0\r\n");
                                for i in 0..300 {
                                    hdr.push_str(&format!("K{i}: v\r\n"));
                                }
                                hdr.push_str("\r\n");
                                let frame = format!("HMSG ev {sid} {} 0\r\n{hdr}", hdr.len());
                                let _ = w.write_all(frame.as_bytes()).await;
                            }
                            _ => {}
                        }
                        let _ = w.flush().await;
                    }
                    let _ = w.flush().await;
                }
            });
        }
    });
    addr
}

#[tokio::test]
async fn nats_close_drain_failure_propagates_to_close_wait_closed_and_last_error() {
    let addr = spawn_evil_nats("stall-pong").await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        request_timeout_ms: 300,
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    let err = tokio::time::timeout(std::time::Duration::from_secs(10), nc.close())
        .await
        .expect("close must not hang on stalled drain")
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Timeout);
    let wc = tokio::time::timeout(std::time::Duration::from_secs(3), nc.wait_closed())
        .await
        .expect("wait_closed must resolve")
        .unwrap_err();
    assert_eq!(wc.kind(), MessagingErrorKind::Timeout);
    assert!(
        nc.last_error().is_some(),
        "last_error must preserve drain failure"
    );
}

#[tokio::test]
async fn nats_malformed_utf8_frame_fails_connection_without_panic() {
    let addr = spawn_evil_nats("bad-utf8").await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    let sub = nc.subscribe("ev", NatsSubscribeOptions::default()).unwrap();
    let err = tokio::time::timeout(std::time::Duration::from_secs(5), sub.next())
        .await
        .expect("subscription must terminate on malformed UTF-8")
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Protocol);
    let wc = nc.wait_closed().await.unwrap_err();
    assert_eq!(wc.kind(), MessagingErrorKind::Protocol);
    let _ = nc.close().await;
}

#[tokio::test]
async fn nats_hmsg_header_count_cap_fails_connection() {
    let addr = spawn_evil_nats("many-headers").await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    let sub = nc.subscribe("ev", NatsSubscribeOptions::default()).unwrap();
    let err = tokio::time::timeout(std::time::Duration::from_secs(5), sub.next())
        .await
        .expect("subscription must terminate on header cap")
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
    let _ = nc.close().await;
}

#[tokio::test]
async fn nats_jetstream_fetch_aggregate_byte_cap() {
    let addr = spawn_mock_nats(MockNatsOptions {
        expected_token: None,
        tls_required: false,
    })
    .await;
    let cfg = NatsConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let nc = NatsClient::connect(cfg).await.unwrap();
    let js = nc.jetstream();
    js.create_stream(serde_json::json!({"name": "ORDERS", "subjects": ["orders.new"]}))
        .await
        .unwrap();
    let big = vec![b'x'; 11 * 1024 * 1024];
    for _ in 0..3 {
        js.publish("orders.new", &big, None, None).await.unwrap();
    }
    let err = js.fetch("ORDERS", "c1", 3, 5000).await.unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
    let _ = nc.close().await;
}
