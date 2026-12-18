#![cfg(feature = "amqp")]

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use vaeljs_messaging_core::amqp::{
    AMQP_PROTOCOL_HEADER, AmqpConfig, AmqpConnection, AmqpFieldValue, AmqpFrame, BasicProperties,
    ConsumeOptions, ExchangeDeclareOptions, FRAME_BODY, FRAME_HEADER, FRAME_HEARTBEAT,
    FRAME_METHOD, MAX_FIELD_TABLE_DEPTH, QueueDeclareOptions, decode_field_table,
    encode_field_table,
};
use vaeljs_messaging_core::{MessagingErrorKind, Zeroizing};

fn method_payload(cid: u16, mid: u16, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(4 + body.len());
    p.extend_from_slice(&cid.to_be_bytes());
    p.extend_from_slice(&mid.to_be_bytes());
    p.extend_from_slice(body);
    p
}

fn push_shortstr(out: &mut Vec<u8>, s: &str) {
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
}

fn read_shortstr(buf: &[u8], pos: &mut usize) -> String {
    let len = buf[*pos] as usize;
    *pos += 1;
    let s = std::str::from_utf8(&buf[*pos..*pos + len])
        .unwrap()
        .to_owned();
    *pos += len;
    s
}

async fn write_frame<W: AsyncWriteExt + Unpin>(w: &mut W, frame: &AmqpFrame) {
    let mut out = Vec::new();
    frame.encode(&mut out).unwrap();
    w.write_all(&out).await.unwrap();
    w.flush().await.unwrap();
}

struct MockAmqpOptions {
    expected_pass: String,
    heartbeat_secs: u16,
    silent_after_open: bool,
}

async fn spawn_mock_amqp(opts: MockAmqpOptions) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let opts = Arc::new(opts);
    type QueueStore = Arc<Mutex<HashMap<String, VecDeque<(Vec<u8>, Vec<u8>)>>>>;
    type PendingPub = (String, String, Vec<u8>, usize, Vec<u8>);
    let queues: QueueStore = Arc::new(Mutex::new(HashMap::new()));

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let opts = opts.clone();
            let queues = queues.clone();
            tokio::spawn(async move {
                let mut proto = [0u8; 8];
                if stream.read_exact(&mut proto).await.is_err() {
                    return;
                }
                assert_eq!(proto, AMQP_PROTOCOL_HEADER);

                // Connection.Start (10, 10)
                let mut start_b = vec![0, 9];
                encode_field_table(&[], &mut start_b).unwrap();
                start_b.extend_from_slice(&5u32.to_be_bytes());
                start_b.extend_from_slice(b"PLAIN");
                start_b.extend_from_slice(&5u32.to_be_bytes());
                start_b.extend_from_slice(b"en_US");
                write_frame(
                    &mut stream,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: 0,
                        payload: method_payload(10, 10, &start_b),
                    },
                )
                .await;

                // Expect Connection.StartOk (10, 11)
                let f = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
                assert_eq!(f.payload[0..4], [0, 10, 0, 11]);
                let tbl_len = u32::from_be_bytes(f.payload[4..8].try_into().unwrap()) as usize;
                let mut pos = 8 + tbl_len;
                let _mech = read_shortstr(&f.payload, &mut pos);
                let resp_len =
                    u32::from_be_bytes(f.payload[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 4;
                let sasl = &f.payload[pos..pos + resp_len];
                let parts: Vec<&[u8]> = sasl.split(|&b| b == 0).collect();
                let pass = String::from_utf8_lossy(parts.get(2).copied().unwrap_or(&[]));
                if pass != opts.expected_pass {
                    let mut close_b = Vec::new();
                    close_b.extend_from_slice(&403u16.to_be_bytes());
                    push_shortstr(&mut close_b, "ACCESS_REFUSED");
                    close_b.extend_from_slice(&10u16.to_be_bytes());
                    close_b.extend_from_slice(&11u16.to_be_bytes());
                    write_frame(
                        &mut stream,
                        &AmqpFrame {
                            frame_type: FRAME_METHOD,
                            channel: 0,
                            payload: method_payload(10, 50, &close_b),
                        },
                    )
                    .await;
                    let _ = AmqpFrame::read_from(&mut stream, 131_072).await;
                    return;
                }

                // Connection.Tune (10, 30)
                let mut tune_b = Vec::new();
                tune_b.extend_from_slice(&2048u16.to_be_bytes());
                tune_b.extend_from_slice(&131_072u32.to_be_bytes());
                tune_b.extend_from_slice(&opts.heartbeat_secs.to_be_bytes());
                write_frame(
                    &mut stream,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: 0,
                        payload: method_payload(10, 30, &tune_b),
                    },
                )
                .await;

                // TuneOk + Open
                let _tune_ok = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
                let _open = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
                let mut open_ok = Vec::new();
                push_shortstr(&mut open_ok, "");
                write_frame(
                    &mut stream,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: 0,
                        payload: method_payload(10, 41, &open_ok),
                    },
                )
                .await;

                if opts.silent_after_open {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    return;
                }

                let mut pending_pub: Option<PendingPub> = None;
                let mut next_dtag = 1u64;
                let mut bindings: HashMap<String, String> = HashMap::new();
                let mut consumers: HashMap<String, String> = HashMap::new();

                while let Ok(frame) = AmqpFrame::read_from(&mut stream, 131_072).await {
                    if frame.frame_type == FRAME_HEARTBEAT {
                        write_frame(
                            &mut stream,
                            &AmqpFrame {
                                frame_type: FRAME_HEARTBEAT,
                                channel: 0,
                                payload: Vec::new(),
                            },
                        )
                        .await;
                        continue;
                    }
                    let ch = frame.channel;
                    match frame.frame_type {
                        FRAME_METHOD => {
                            let cid = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
                            let mid = u16::from_be_bytes([frame.payload[2], frame.payload[3]]);
                            match (cid, mid) {
                                (10, 50) => {
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: 0,
                                            payload: method_payload(10, 51, &[]),
                                        },
                                    )
                                    .await;
                                    break;
                                }
                                (20, 10) => {
                                    let mut b = Vec::new();
                                    b.extend_from_slice(&0u32.to_be_bytes());
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(20, 11, &b),
                                        },
                                    )
                                    .await;
                                }
                                (20, 40) => {
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(20, 41, &[]),
                                        },
                                    )
                                    .await;
                                }
                                (40, 10) => {
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(40, 11, &[]),
                                        },
                                    )
                                    .await;
                                }
                                (40, 20) => {
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(40, 21, &[]),
                                        },
                                    )
                                    .await;
                                }
                                (50, 10) => {
                                    let mut pos = 6;
                                    let q = read_shortstr(&frame.payload, &mut pos);
                                    let qname = if q.is_empty() {
                                        "amq.gen-1".to_owned()
                                    } else {
                                        q
                                    };
                                    queues.lock().await.entry(qname.clone()).or_default();
                                    let mut b = Vec::new();
                                    push_shortstr(&mut b, &qname);
                                    b.extend_from_slice(&0u32.to_be_bytes());
                                    b.extend_from_slice(&0u32.to_be_bytes());
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(50, 11, &b),
                                        },
                                    )
                                    .await;
                                }
                                (50, 20) => {
                                    let mut pos = 6;
                                    let q = read_shortstr(&frame.payload, &mut pos);
                                    let ex = read_shortstr(&frame.payload, &mut pos);
                                    let rk = read_shortstr(&frame.payload, &mut pos);
                                    bindings.insert(format!("{ex}:{rk}"), q);
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(50, 21, &[]),
                                        },
                                    )
                                    .await;
                                }
                                (50, 40) => {
                                    let mut pos = 6;
                                    let q = read_shortstr(&frame.payload, &mut pos);
                                    let count = queues
                                        .lock()
                                        .await
                                        .remove(&q)
                                        .map(|d| d.len() as u32)
                                        .unwrap_or(0);
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(50, 41, &count.to_be_bytes()),
                                        },
                                    )
                                    .await;
                                }
                                (60, 10) => {
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(60, 11, &[]),
                                        },
                                    )
                                    .await;
                                }
                                (60, 40) => {
                                    let mut pos = 6;
                                    let ex = read_shortstr(&frame.payload, &mut pos);
                                    let rk = read_shortstr(&frame.payload, &mut pos);
                                    pending_pub = Some((ex, rk, Vec::new(), 0, Vec::new()));
                                }
                                (60, 70) => {
                                    let mut pos = 6;
                                    let q = read_shortstr(&frame.payload, &mut pos);
                                    let popped =
                                        queues.lock().await.get_mut(&q).and_then(|d| d.pop_front());
                                    if let Some((hdr, body)) = popped {
                                        let dtag = next_dtag;
                                        next_dtag += 1;
                                        let mut b = Vec::new();
                                        b.extend_from_slice(&dtag.to_be_bytes());
                                        b.push(0);
                                        push_shortstr(&mut b, "");
                                        push_shortstr(&mut b, &q);
                                        b.extend_from_slice(&0u32.to_be_bytes());
                                        write_frame(
                                            &mut stream,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: method_payload(60, 71, &b),
                                            },
                                        )
                                        .await;
                                        write_frame(
                                            &mut stream,
                                            &AmqpFrame {
                                                frame_type: FRAME_HEADER,
                                                channel: ch,
                                                payload: hdr,
                                            },
                                        )
                                        .await;
                                        for chunk in body.chunks(4088) {
                                            write_frame(
                                                &mut stream,
                                                &AmqpFrame {
                                                    frame_type: FRAME_BODY,
                                                    channel: ch,
                                                    payload: chunk.to_vec(),
                                                },
                                            )
                                            .await;
                                        }
                                    } else {
                                        let mut b = Vec::new();
                                        push_shortstr(&mut b, "");
                                        write_frame(
                                            &mut stream,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: method_payload(60, 72, &b),
                                            },
                                        )
                                        .await;
                                    }
                                }
                                (60, 20) => {
                                    let mut pos = 6;
                                    let q = read_shortstr(&frame.payload, &mut pos);
                                    let tag = read_shortstr(&frame.payload, &mut pos);
                                    let tag = if tag.is_empty() {
                                        "ctag-1".to_owned()
                                    } else {
                                        tag
                                    };
                                    consumers.insert(q.clone(), tag.clone());
                                    let mut b = Vec::new();
                                    push_shortstr(&mut b, &tag);
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(60, 21, &b),
                                        },
                                    )
                                    .await;
                                    while let Some((hdr, body)) =
                                        queues.lock().await.get_mut(&q).and_then(|d| d.pop_front())
                                    {
                                        let dtag = next_dtag;
                                        next_dtag += 1;
                                        let mut db = Vec::new();
                                        push_shortstr(&mut db, &tag);
                                        db.extend_from_slice(&dtag.to_be_bytes());
                                        db.push(0);
                                        push_shortstr(&mut db, "");
                                        push_shortstr(&mut db, &q);
                                        write_frame(
                                            &mut stream,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: method_payload(60, 60, &db),
                                            },
                                        )
                                        .await;
                                        write_frame(
                                            &mut stream,
                                            &AmqpFrame {
                                                frame_type: FRAME_HEADER,
                                                channel: ch,
                                                payload: hdr,
                                            },
                                        )
                                        .await;
                                        for chunk in body.chunks(4088) {
                                            write_frame(
                                                &mut stream,
                                                &AmqpFrame {
                                                    frame_type: FRAME_BODY,
                                                    channel: ch,
                                                    payload: chunk.to_vec(),
                                                },
                                            )
                                            .await;
                                        }
                                    }
                                }
                                (60, 30) => {
                                    let mut pos = 4;
                                    let tag = read_shortstr(&frame.payload, &mut pos);
                                    let mut b = Vec::new();
                                    push_shortstr(&mut b, &tag);
                                    write_frame(
                                        &mut stream,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: method_payload(60, 31, &b),
                                        },
                                    )
                                    .await;
                                }
                                _ => {}
                            }
                        }
                        FRAME_HEADER => {
                            if let Some((ref ex, ref rk, ref mut hdr, ref mut exp, ref mut body)) =
                                pending_pub
                            {
                                *hdr = frame.payload.clone();
                                *exp = u64::from_be_bytes(frame.payload[4..12].try_into().unwrap())
                                    as usize;
                                if *exp == 0 {
                                    let target = bindings
                                        .get(&format!("{ex}:{rk}"))
                                        .cloned()
                                        .unwrap_or_else(|| rk.clone());
                                    queues
                                        .lock()
                                        .await
                                        .entry(target)
                                        .or_default()
                                        .push_back((hdr.clone(), body.clone()));
                                    pending_pub = None;
                                }
                            }
                        }
                        FRAME_BODY => {
                            if let Some((ex, rk, hdr, exp, mut body)) = pending_pub.take() {
                                body.extend_from_slice(&frame.payload);
                                if body.len() >= exp {
                                    let target = bindings
                                        .get(&format!("{ex}:{rk}"))
                                        .cloned()
                                        .unwrap_or_else(|| rk.clone());
                                    if let Some(tag) = consumers.get(&target).cloned() {
                                        let dtag = next_dtag;
                                        next_dtag += 1;
                                        let mut db = Vec::new();
                                        push_shortstr(&mut db, &tag);
                                        db.extend_from_slice(&dtag.to_be_bytes());
                                        db.push(0);
                                        push_shortstr(&mut db, &ex);
                                        push_shortstr(&mut db, &rk);
                                        write_frame(
                                            &mut stream,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: method_payload(60, 60, &db),
                                            },
                                        )
                                        .await;
                                        write_frame(
                                            &mut stream,
                                            &AmqpFrame {
                                                frame_type: FRAME_HEADER,
                                                channel: ch,
                                                payload: hdr,
                                            },
                                        )
                                        .await;
                                        for chunk in body.chunks(4088) {
                                            write_frame(
                                                &mut stream,
                                                &AmqpFrame {
                                                    frame_type: FRAME_BODY,
                                                    channel: ch,
                                                    payload: chunk.to_vec(),
                                                },
                                            )
                                            .await;
                                        }
                                    } else {
                                        queues
                                            .lock()
                                            .await
                                            .entry(target)
                                            .or_default()
                                            .push_back((hdr, body));
                                    }
                                } else {
                                    pending_pub = Some((ex, rk, hdr, exp, body));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            });
        }
    });
    addr
}

#[tokio::test]
async fn amqp_field_table_depth_and_frame_end_validation() {
    let sample = vec![
        (
            "str".to_owned(),
            AmqpFieldValue::LongString(b"abc".to_vec()),
        ),
        ("num".to_owned(), AmqpFieldValue::I32(-7)),
        ("flag".to_owned(), AmqpFieldValue::Bool(true)),
        (
            "nested".to_owned(),
            AmqpFieldValue::Table(vec![("inner".to_owned(), AmqpFieldValue::U16(42))]),
        ),
    ];
    let mut enc = Vec::new();
    encode_field_table(&sample, &mut enc).unwrap();
    let dec = decode_field_table(&enc).unwrap();
    assert_eq!(dec, sample);

    // Depth > MAX_FIELD_TABLE_DEPTH (16) rejected
    let mut deep = vec![("leaf".to_owned(), AmqpFieldValue::Bool(true))];
    for _ in 0..=MAX_FIELD_TABLE_DEPTH {
        deep = vec![("n".to_owned(), AmqpFieldValue::Table(deep))];
    }
    let mut enc_deep = Vec::new();
    let err = encode_field_table(&deep, &mut enc_deep).unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);

    // Bad 0xCE frame-end byte rejected
    let bad_frame = [FRAME_METHOD, 0, 0, 0, 0, 0, 0, 0xFF];
    let mut cursor = Cursor::new(bad_frame.as_slice());
    let err = AmqpFrame::read_from(&mut cursor, 4096).await.unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Protocol);
}

#[tokio::test]
async fn amqp_full_channel_lifecycle_and_redaction() {
    let addr = spawn_mock_amqp(MockAmqpOptions {
        expected_pass: "amqp-secret-pw".to_owned(),
        heartbeat_secs: 60,
        silent_after_open: false,
    })
    .await;

    let cfg = AmqpConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        vhost: "/".to_owned(),
        username: "mq-user".to_owned(),
        password: Zeroizing::new("amqp-secret-pw".to_owned()),
        tls: false,
        heartbeat_secs: 60,
        frame_max: 4096,
        connect_timeout_ms: 5_000,
        command_timeout_ms: 5_000,
        tls_options: Default::default(),
    };
    let dbg = format!("{cfg:?}");
    assert!(!dbg.contains("amqp-secret-pw"));
    assert!(!dbg.contains("mq-user"));
    assert!(!dbg.contains("127.0.0.1"));

    let mut bad_cfg = cfg.clone();
    bad_cfg.password = Zeroizing::new("wrong-amqp-pw".to_owned());
    let err = AmqpConnection::connect(bad_cfg).await.err().unwrap();
    assert_eq!(err.kind(), MessagingErrorKind::Auth);
    assert!(!err.to_string().contains("wrong-amqp-pw"));
    assert!(!err.to_string().contains("mq-user"));
    assert!(!err.to_string().contains("127.0.0.1"));

    let conn = AmqpConnection::connect(cfg).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    ch.qos(10, false).await.unwrap();
    ch.declare_exchange("events", "topic", ExchangeDeclareOptions::default())
        .await
        .unwrap();
    let q = ch
        .declare_queue("q1", QueueDeclareOptions::default())
        .await
        .unwrap();
    assert_eq!(q.queue.as_deref(), Some("q1"));
    ch.bind_queue("q1", "events", "user.created", &[])
        .await
        .unwrap();

    // Empty get
    assert!(ch.get("q1", false).await.unwrap().is_none());

    // Multi-frame body (> 4096 frame_max) publish + Basic.Get + Ack
    let big_payload = vec![b'A'; 6000];
    let props = BasicProperties {
        content_type: Some("application/octet-stream".to_owned()),
        correlation_id: Some("corr-1".to_owned()),
        ..Default::default()
    };
    ch.publish("events", "user.created", &big_payload, false, false, props)
        .await
        .unwrap();
    let got = ch.get("q1", false).await.unwrap().unwrap();
    assert_eq!(got.content, big_payload);
    assert_eq!(
        got.properties.content_type.as_deref(),
        Some("application/octet-stream")
    );
    ch.ack(got.delivery_tag, false).await.unwrap();

    // Basic.Consume + Basic.Deliver + Basic.Nack + Basic.Cancel
    let (tag, consumer) = ch.consume("q1", ConsumeOptions::default()).await.unwrap();
    ch.publish(
        "events",
        "user.created",
        b"live-msg",
        false,
        false,
        BasicProperties::default(),
    )
    .await
    .unwrap();
    let delivered = consumer.next().await.unwrap().unwrap();
    assert_eq!(delivered.content, b"live-msg");
    ch.nack(delivered.delivery_tag, false, false).await.unwrap();
    ch.cancel(&tag).await.unwrap();

    ch.delete_queue("q1", false, false, false).await.unwrap();
    ch.delete_exchange("events", false, false).await.unwrap();
    ch.close().await.unwrap();
    conn.close().await.unwrap();
}

#[tokio::test]
async fn amqp_heartbeat_timeout_closes_dead_connection() {
    let addr = spawn_mock_amqp(MockAmqpOptions {
        expected_pass: "pw".to_owned(),
        heartbeat_secs: 1,
        silent_after_open: true,
    })
    .await;
    let cfg = AmqpConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        password: Zeroizing::new("pw".to_owned()),
        heartbeat_secs: 1,
        ..Default::default()
    };
    let conn = AmqpConnection::connect(cfg).await.unwrap();
    // Wait up to 3.5s for 2*1s heartbeat read timeout to fire and mark connection closed
    tokio::time::sleep(std::time::Duration::from_millis(2400)).await;
    let err = conn.create_channel().await.err().unwrap();
    assert_eq!(err.kind(), MessagingErrorKind::Closed);
}

async fn amqp_handshake_open(stream: &mut tokio::net::TcpStream) -> u16 {
    let mut proto = [0u8; 8];
    stream.read_exact(&mut proto).await.unwrap();
    assert_eq!(proto, AMQP_PROTOCOL_HEADER);
    let mut start = method_payload(10, 10, &[0, 9]);
    encode_field_table(&[], &mut start).unwrap();
    let mech = b"PLAIN";
    start.extend_from_slice(&(mech.len() as u32).to_be_bytes());
    start.extend_from_slice(mech);
    let loc = b"en_US";
    start.extend_from_slice(&(loc.len() as u32).to_be_bytes());
    start.extend_from_slice(loc);
    write_frame(
        stream,
        &AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: 0,
            payload: start,
        },
    )
    .await;
    let _ = AmqpFrame::read_from(stream, 131_072).await.unwrap(); // StartOk
    let mut tune = method_payload(10, 30, &[]);
    tune.extend_from_slice(&16u16.to_be_bytes());
    tune.extend_from_slice(&131_072u32.to_be_bytes());
    tune.extend_from_slice(&0u16.to_be_bytes());
    write_frame(
        stream,
        &AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: 0,
            payload: tune,
        },
    )
    .await;
    let _ = AmqpFrame::read_from(stream, 131_072).await.unwrap(); // TuneOk
    let _ = AmqpFrame::read_from(stream, 131_072).await.unwrap(); // Connection.Open
    write_frame(
        stream,
        &AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: 0,
            payload: method_payload(10, 41, &[0]),
        },
    )
    .await;
    let ch_open = AmqpFrame::read_from(stream, 131_072).await.unwrap();
    let ch = ch_open.channel;
    write_frame(
        stream,
        &AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: ch,
            payload: method_payload(20, 11, &[0, 0, 0, 0]),
        },
    )
    .await;
    ch
}

#[tokio::test]
async fn amqp_basic_return_and_early_consume_delivery_do_not_desync() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let ch = amqp_handshake_open(&mut stream).await;

        // 1) Read Basic.Publish + Header + Body, send Basic.Return + Header + Body back!
        let _pub_m = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
        let _pub_h = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
        let _pub_b = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();

        let mut ret = method_payload(60, 50, &312u16.to_be_bytes());
        push_shortstr(&mut ret, "NO_ROUTE");
        push_shortstr(&mut ret, "amq.direct");
        push_shortstr(&mut ret, "unroutable");
        write_frame(
            &mut stream,
            &AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: ch,
                payload: ret,
            },
        )
        .await;
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&60u16.to_be_bytes());
        hdr.extend_from_slice(&0u16.to_be_bytes());
        hdr.extend_from_slice(&3u64.to_be_bytes());
        hdr.extend_from_slice(&0u16.to_be_bytes());
        write_frame(
            &mut stream,
            &AmqpFrame {
                frame_type: FRAME_HEADER,
                channel: ch,
                payload: hdr,
            },
        )
        .await;
        write_frame(
            &mut stream,
            &AmqpFrame {
                frame_type: FRAME_BODY,
                channel: ch,
                payload: b"ret".to_vec(),
            },
        )
        .await;

        // 2) Next RPC (Basic.Consume) must receive ConsumeOk AND an immediate Basic.Deliver
        // in the same burst — early delivery must NOT be dropped!
        let consume_f = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
        let mut pos = 6; // class+method+reserved u16
        let _q = read_shortstr(&consume_f.payload, &mut pos);
        let client_tag = read_shortstr(&consume_f.payload, &mut pos);

        let mut ok_p = method_payload(60, 21, &[]);
        push_shortstr(&mut ok_p, &client_tag);
        let mut deliv_p = method_payload(60, 60, &[]);
        push_shortstr(&mut deliv_p, &client_tag);
        deliv_p.extend_from_slice(&1u64.to_be_bytes());
        deliv_p.push(0);
        push_shortstr(&mut deliv_p, "ev");
        push_shortstr(&mut deliv_p, "rk");
        let mut dhdr = Vec::new();
        dhdr.extend_from_slice(&60u16.to_be_bytes());
        dhdr.extend_from_slice(&0u16.to_be_bytes());
        dhdr.extend_from_slice(&5u64.to_be_bytes());
        dhdr.extend_from_slice(&0u16.to_be_bytes());

        // Write ConsumeOk + Deliver + Header + Body back-to-back.
        for f in [
            AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: ch,
                payload: ok_p,
            },
            AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: ch,
                payload: deliv_p,
            },
            AmqpFrame {
                frame_type: FRAME_HEADER,
                channel: ch,
                payload: dhdr,
            },
            AmqpFrame {
                frame_type: FRAME_BODY,
                channel: ch,
                payload: b"early".to_vec(),
            },
        ] {
            write_frame(&mut stream, &f).await;
        }
    });

    let cfg = AmqpConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        password: Zeroizing::new("pw".to_owned()),
        ..Default::default()
    };
    let conn = AmqpConnection::connect(cfg).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    ch.publish(
        "amq.direct",
        "unroutable",
        b"ret",
        true,
        false,
        BasicProperties::default(),
    )
    .await
    .unwrap();
    // Yield briefly so Basic.Return arrives before Consume.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let returns = ch.take_returns().await.unwrap();
    assert_eq!(returns.len(), 1);
    assert!(returns[0].returned);
    assert_eq!(returns[0].reply_code, Some(312));
    assert_eq!(returns[0].content, b"ret");
    assert!(ch.take_returns().await.unwrap().is_empty());
    let (_tag, consumer) = ch.consume("q", ConsumeOptions::default()).await.unwrap();
    let got = consumer.next().await.unwrap().unwrap();
    assert_eq!(got.content, b"early");
}

#[tokio::test]
async fn amqp_rpc_timeout_poisons_channel_against_stale_replies() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let ch = amqp_handshake_open(&mut stream).await;
        // Read first Queue.Declare, wait 250ms (past client 100ms timeout), then reply!
        let _q1 = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let mut ok1 = method_payload(50, 11, &[]);
        push_shortstr(&mut ok1, "stale-q1");
        ok1.extend_from_slice(&0u32.to_be_bytes());
        ok1.extend_from_slice(&0u32.to_be_bytes());
        let _ = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: ch,
            payload: ok1,
        }
        .encode(&mut Vec::new());
        let mut buf = Vec::new();
        AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: ch,
            payload: {
                let mut p = method_payload(50, 11, &[]);
                push_shortstr(&mut p, "stale-q1");
                p.extend_from_slice(&0u32.to_be_bytes());
                p.extend_from_slice(&0u32.to_be_bytes());
                p
            },
        }
        .encode(&mut buf)
        .unwrap();
        let _ = stream.write_all(&buf).await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    });

    let cfg = AmqpConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        password: Zeroizing::new("pw".to_owned()),
        command_timeout_ms: 100,
        ..Default::default()
    };
    let conn = AmqpConnection::connect(cfg).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    let err1 = ch
        .declare_queue("q1", QueueDeclareOptions::default())
        .await
        .err()
        .unwrap();
    assert_eq!(err1.kind(), MessagingErrorKind::Timeout);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    // Poisoned channel must fail closed instead of returning stale-q1!
    let err2 = ch
        .declare_queue("q2", QueueDeclareOptions::default())
        .await
        .err()
        .unwrap();
    assert_eq!(err2.kind(), MessagingErrorKind::Closed);
}

fn table_bytes(entries: &[u8]) -> Vec<u8> {
    let mut out = (entries.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(entries);
    out
}

#[test]
fn amqp_field_tags_interop_s_shortstr_l_unsigned_and_budget() {
    // 's' is a short string (RabbitMQ errata), not a signed short.
    let mut e = Vec::new();
    push_shortstr(&mut e, "k1");
    e.push(b's');
    push_shortstr(&mut e, "hello");
    let decoded = decode_field_table(&table_bytes(&e)).unwrap();
    assert_eq!(
        decoded,
        vec![(
            "k1".to_owned(),
            AmqpFieldValue::LongString(b"hello".to_vec())
        )]
    );

    // 'l' is unsigned long-long; values above i64::MAX stay positive.
    let mut e = Vec::new();
    push_shortstr(&mut e, "big");
    e.push(b'l');
    e.extend_from_slice(&u64::MAX.to_be_bytes());
    let decoded = decode_field_table(&table_bytes(&e)).unwrap();
    assert_eq!(decoded[0].1, AmqpFieldValue::U64(u64::MAX));

    // 'U' signed short and 'L' signed long-long round-trip with new tags.
    let entries = vec![
        ("n".to_owned(), AmqpFieldValue::I16(-5)),
        ("m".to_owned(), AmqpFieldValue::I64(-9)),
        ("u".to_owned(), AmqpFieldValue::U64(9)),
    ];
    let mut enc = Vec::new();
    encode_field_table(&entries, &mut enc).unwrap();
    assert!(enc.windows(1).any(|w| w == b"U"), "I16 must encode as 'U'");
    assert!(enc.windows(1).any(|w| w == b"L"), "I64 must encode as 'L'");
    assert!(enc.windows(1).any(|w| w == b"l"), "U64 must encode as 'l'");
    let decoded = decode_field_table(&enc).unwrap();
    assert_eq!(decoded, entries);

    // Decode budget: 5000 minimal entries exceed MAX_FIELD_TABLE_ELEMENTS.
    let mut e = Vec::new();
    for _ in 0..5000 {
        push_shortstr(&mut e, "a");
        e.push(b'V');
    }
    let err = decode_field_table(&table_bytes(&e)).unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
}

#[tokio::test]
async fn amqp_broker_basic_cancel_ends_consumer_with_closed_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let ch = amqp_handshake_open(&mut stream).await;
        let consume_f = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
        let mut pos = 6;
        let _q = read_shortstr(&consume_f.payload, &mut pos);
        let tag = read_shortstr(&consume_f.payload, &mut pos);
        let mut ok_p = method_payload(60, 21, &[]);
        push_shortstr(&mut ok_p, &tag);
        write_frame(
            &mut stream,
            &AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: ch,
                payload: ok_p,
            },
        )
        .await;
        // Broker-initiated Basic.Cancel (60, 30).
        let mut cancel_p = method_payload(60, 30, &[]);
        push_shortstr(&mut cancel_p, &tag);
        cancel_p.push(0);
        write_frame(
            &mut stream,
            &AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: ch,
                payload: cancel_p,
            },
        )
        .await;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    });
    let cfg = AmqpConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        password: Zeroizing::new("pw".to_owned()),
        ..Default::default()
    };
    let conn = AmqpConnection::connect(cfg).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    let (_tag, consumer) = ch.consume("q", ConsumeOptions::default()).await.unwrap();
    let err = tokio::time::timeout(std::time::Duration::from_secs(3), consumer.next())
        .await
        .expect("broker cancel must end next()")
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Closed);
    conn.close().await.unwrap();
}

#[tokio::test]
async fn amqp_publisher_confirm_ack_and_nack() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let ch = amqp_handshake_open(&mut stream).await;
        let mut seq = 0u64;
        let mut pending_body: Option<usize> = None;
        let mut pending_seen = 0usize;
        while let Ok(frame) = AmqpFrame::read_from(&mut stream, 131_072).await {
            match frame.frame_type {
                FRAME_METHOD => {
                    let cid = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
                    let mid = u16::from_be_bytes([frame.payload[2], frame.payload[3]]);
                    if (cid, mid) == (85, 10) {
                        write_frame(
                            &mut stream,
                            &AmqpFrame {
                                frame_type: FRAME_METHOD,
                                channel: ch,
                                payload: method_payload(85, 11, &[]),
                            },
                        )
                        .await;
                    }
                }
                FRAME_HEADER => {
                    let body_len =
                        u64::from_be_bytes(frame.payload[4..12].try_into().unwrap()) as usize;
                    if body_len == 0 {
                        seq += 1;
                        let mid = if seq == 1 { 80 } else { 120 };
                        let mut p = method_payload(60, mid, &[]);
                        p.extend_from_slice(&seq.to_be_bytes());
                        p.push(0);
                        write_frame(
                            &mut stream,
                            &AmqpFrame {
                                frame_type: FRAME_METHOD,
                                channel: ch,
                                payload: p,
                            },
                        )
                        .await;
                    } else {
                        pending_body = Some(body_len);
                        pending_seen = 0;
                    }
                }
                FRAME_BODY => {
                    if let Some(exp) = pending_body {
                        pending_seen += frame.payload.len();
                        if pending_seen >= exp {
                            pending_body = None;
                            seq += 1;
                            let mid = if seq == 1 { 80 } else { 120 };
                            let mut p = method_payload(60, mid, &[]);
                            p.extend_from_slice(&seq.to_be_bytes());
                            p.push(0);
                            write_frame(
                                &mut stream,
                                &AmqpFrame {
                                    frame_type: FRAME_METHOD,
                                    channel: ch,
                                    payload: p,
                                },
                            )
                            .await;
                        }
                    }
                }
                _ => {}
            }
        }
    });
    let cfg = AmqpConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        password: Zeroizing::new("pw".to_owned()),
        ..Default::default()
    };
    let conn = AmqpConnection::connect(cfg).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    // Confirm publish before confirm_select must fail closed.
    let err = ch
        .publish_confirmed("", "q", b"x", false, false, BasicProperties::default())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Config);
    ch.confirm_select().await.unwrap();
    ch.publish_confirmed("", "q", b"one", false, false, BasicProperties::default())
        .await
        .unwrap();
    let err = ch
        .publish_confirmed("", "q", b"two", false, false, BasicProperties::default())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Server);
    conn.close().await.unwrap();
}

fn amqp_cfg(addr: std::net::SocketAddr) -> AmqpConfig {
    AmqpConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        password: Zeroizing::new("pw".to_owned()),
        ..Default::default()
    }
}

/// Mock broker counting Basic.Publish sequences; ack/nack policy by seq:
/// ack seq 1 and 3, nack seq 2 (mixed publish/confirm test), and when
/// `ack_all` is set ack every sequence (concurrency test).
async fn spawn_confirm_mock(ack_all: bool, received: Arc<AtomicUsize>) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let ch = amqp_handshake_open(&mut stream).await;
        let mut seq = 0u64;
        while let Ok(frame) = AmqpFrame::read_from(&mut stream, 131_072).await {
            let complete = match frame.frame_type {
                FRAME_METHOD => {
                    let cid = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
                    let mid = u16::from_be_bytes([frame.payload[2], frame.payload[3]]);
                    if (cid, mid) == (85, 10) {
                        write_frame(
                            &mut stream,
                            &AmqpFrame {
                                frame_type: FRAME_METHOD,
                                channel: ch,
                                payload: method_payload(85, 11, &[]),
                            },
                        )
                        .await;
                        false
                    } else {
                        false
                    }
                }
                FRAME_HEADER => u64::from_be_bytes(frame.payload[4..12].try_into().unwrap()) == 0,
                FRAME_BODY => true,
                _ => false,
            };
            if complete {
                seq += 1;
                received.fetch_add(1, Ordering::AcqRel);
                let mid = if ack_all || seq == 1 || seq == 3 {
                    80
                } else {
                    120
                };
                let mut p = method_payload(60, mid, &[]);
                p.extend_from_slice(&seq.to_be_bytes());
                p.push(0);
                write_frame(
                    &mut stream,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: ch,
                        payload: p,
                    },
                )
                .await;
            }
        }
    });
    addr
}

#[tokio::test]
async fn amqp_mixed_plain_and_confirmed_publish_share_sequence() {
    let received = Arc::new(AtomicUsize::new(0));
    let addr = spawn_confirm_mock(false, received.clone()).await;
    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    ch.confirm_select().await.unwrap();
    // Plain publish consumes broker sequence 1 (acked, ignored).
    ch.publish("", "q", b"one", false, false, BasicProperties::default())
        .await
        .unwrap();
    // Confirmed publish is therefore seq 2 -> nack.
    let err = ch
        .publish_confirmed("", "q", b"two", false, false, BasicProperties::default())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Server);
    // Failed encoding (oversized shortstr exchange) must not consume seq 3.
    let long_exchange = "x".repeat(300);
    let err = ch
        .publish_confirmed(
            &long_exchange,
            "q",
            b"bad",
            false,
            false,
            BasicProperties::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
    // Next confirmed publish is seq 3 -> ack. If the encode failure had
    // burned a tag, this would wait on tag 4 while the broker acks 3.
    ch.publish_confirmed("", "q", b"three", false, false, BasicProperties::default())
        .await
        .unwrap();
    assert_eq!(received.load(Ordering::Acquire), 3);
    conn.close().await.unwrap();
}

#[tokio::test]
async fn amqp_concurrent_publish_confirmed_all_resolve() {
    let received = Arc::new(AtomicUsize::new(0));
    let addr = spawn_confirm_mock(true, received.clone()).await;
    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    ch.confirm_select().await.unwrap();
    let mut handles = Vec::new();
    for i in 0..8u8 {
        let ch = ch.clone();
        handles.push(tokio::spawn(async move {
            ch.publish_confirmed(
                "",
                "q",
                &[b'x', i],
                false,
                false,
                BasicProperties::default(),
            )
            .await
        }));
    }
    for h in handles {
        h.await.unwrap().unwrap();
    }
    assert_eq!(received.load(Ordering::Acquire), 8);
    conn.close().await.unwrap();
}

async fn spawn_overflow_mock(
    nacks: Arc<AtomicUsize>,
    sent: Arc<AtomicUsize>,
) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let ch = amqp_handshake_open(&mut stream).await;
        let consume_f = AmqpFrame::read_from(&mut stream, 131_072).await.unwrap();
        let mut pos = 6;
        let _q = read_shortstr(&consume_f.payload, &mut pos);
        let tag = read_shortstr(&consume_f.payload, &mut pos);
        let mut ok_p = method_payload(60, 21, &[]);
        push_shortstr(&mut ok_p, &tag);
        write_frame(
            &mut stream,
            &AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: ch,
                payload: ok_p,
            },
        )
        .await;
        // Flood MAX_DELIVERIES_QUEUE+1 tiny deliveries without the client
        // reading, forcing slow-consumer overflow on the last one.
        for i in 1..=10_001u64 {
            let mut dp = method_payload(60, 60, &[]);
            push_shortstr(&mut dp, &tag);
            dp.extend_from_slice(&i.to_be_bytes());
            dp.push(0);
            push_shortstr(&mut dp, "ev");
            push_shortstr(&mut dp, "rk");
            let mut hdr = Vec::new();
            hdr.extend_from_slice(&60u16.to_be_bytes());
            hdr.extend_from_slice(&0u16.to_be_bytes());
            hdr.extend_from_slice(&1u64.to_be_bytes());
            hdr.extend_from_slice(&0u16.to_be_bytes());
            for f in [
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: ch,
                    payload: dp,
                },
                AmqpFrame {
                    frame_type: FRAME_HEADER,
                    channel: ch,
                    payload: hdr,
                },
                AmqpFrame {
                    frame_type: FRAME_BODY,
                    channel: ch,
                    payload: b"x".to_vec(),
                },
            ] {
                write_frame(&mut stream, &f).await;
            }
            sent.fetch_add(1, Ordering::AcqRel);
        }
        // Collect any Basic.Nack frames the client sends about overflow.
        while let Ok(frame) = AmqpFrame::read_from(&mut stream, 131_072).await {
            if frame.frame_type == FRAME_METHOD && frame.payload.len() >= 4 {
                let cid = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
                let mid = u16::from_be_bytes([frame.payload[2], frame.payload[3]]);
                // Basic.Nack flags must be exactly 0x02 (multiple=false,
                // requeue=true); 0x01 would mean multiple=true.
                if (cid, mid) == (60, 120) && frame.payload.len() == 13 && frame.payload[12] == 0x02
                {
                    nacks.fetch_add(1, Ordering::AcqRel);
                }
            }
        }
    });
    addr
}

async fn run_overflow_case(no_ack: bool) -> (MessagingErrorKind, usize) {
    let nacks = Arc::new(AtomicUsize::new(0));
    let sent = Arc::new(AtomicUsize::new(0));
    let addr = spawn_overflow_mock(nacks.clone(), sent.clone()).await;
    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    let (_tag, consumer) = ch
        .consume(
            "q",
            ConsumeOptions {
                no_ack,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    // Wait until the broker finished flooding, then let the client reader
    // deterministically overflow the unread queue.
    while sent.load(Ordering::Acquire) < 10_001 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let drain = async {
        loop {
            match consumer.next().await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    return MessagingErrorKind::Closed;
                }
                Err(e) => return e.kind(),
            }
        }
    };
    let err_kind = tokio::time::timeout(std::time::Duration::from_secs(10), drain)
        .await
        .expect("overflow must terminate next() with Err, never hang");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let n = nacks.load(Ordering::Acquire);
    let _ = conn.close().await;
    (err_kind, n)
}

#[tokio::test]
async fn amqp_consumer_overflow_no_ack_never_nacks() {
    let (kind, nacks) = run_overflow_case(true).await;
    assert_eq!(kind, MessagingErrorKind::Limit);
    assert_eq!(
        nacks, 0,
        "Basic.Nack must never be sent for no_ack consumers"
    );
}

#[tokio::test]
async fn amqp_consumer_overflow_ack_nacks_once() {
    let (kind, nacks) = run_overflow_case(false).await;
    assert_eq!(kind, MessagingErrorKind::Limit);
    assert_eq!(nacks, 1, "overflow delivery must be nacked exactly once");
}

#[tokio::test]
async fn amqp_basic_return_overflow_surfaces_on_take_returns() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let ch = amqp_handshake_open(&mut stream).await;
        let mut state = 0u8; // 0 method, 1 header, 2 body-complete
        while let Ok(frame) = AmqpFrame::read_from(&mut stream, 131_072).await {
            match state {
                0 if frame.frame_type == FRAME_METHOD => state = 1,
                1 if frame.frame_type == FRAME_HEADER => state = 2,
                2 if frame.frame_type == FRAME_BODY => {
                    state = 0;
                    let mut ret = method_payload(60, 50, &312u16.to_be_bytes());
                    push_shortstr(&mut ret, "NO_ROUTE");
                    push_shortstr(&mut ret, "amq.direct");
                    push_shortstr(&mut ret, "unroutable");
                    write_frame(
                        &mut stream,
                        &AmqpFrame {
                            frame_type: FRAME_METHOD,
                            channel: ch,
                            payload: ret,
                        },
                    )
                    .await;
                    let mut hdr = Vec::new();
                    hdr.extend_from_slice(&60u16.to_be_bytes());
                    hdr.extend_from_slice(&0u16.to_be_bytes());
                    hdr.extend_from_slice(&3u64.to_be_bytes());
                    hdr.extend_from_slice(&0u16.to_be_bytes());
                    write_frame(
                        &mut stream,
                        &AmqpFrame {
                            frame_type: FRAME_HEADER,
                            channel: ch,
                            payload: hdr,
                        },
                    )
                    .await;
                    write_frame(
                        &mut stream,
                        &AmqpFrame {
                            frame_type: FRAME_BODY,
                            channel: ch,
                            payload: b"ret".to_vec(),
                        },
                    )
                    .await;
                }
                _ => {}
            }
        }
    });
    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    for _ in 0..65 {
        ch.publish(
            "amq.direct",
            "unroutable",
            b"ret",
            true,
            false,
            BasicProperties::default(),
        )
        .await
        .unwrap();
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    // 65th return exceeds the 64-message cap: retained returns are
    // delivered first, then the sticky overflow surfaces on this and
    // every subsequent take_returns() call.
    let retained = ch.take_returns().await.unwrap();
    assert_eq!(retained.len(), 64);
    assert!(retained.iter().all(|d| d.content == b"ret"));
    let err = ch.take_returns().await.unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
    let err2 = ch.take_returns().await.unwrap_err();
    assert_eq!(err2.kind(), MessagingErrorKind::Limit);
    conn.close().await.unwrap();
}

#[tokio::test]
async fn amqp_drained_consumer_queue_bytes_return_to_zero() {
    let addr = spawn_mock_amqp(MockAmqpOptions {
        expected_pass: "pw".to_owned(),
        heartbeat_secs: 60,
        silent_after_open: false,
    })
    .await;
    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    ch.declare_exchange("events", "direct", ExchangeDeclareOptions::default())
        .await
        .unwrap();
    ch.declare_queue("q1", QueueDeclareOptions::default())
        .await
        .unwrap();
    ch.bind_queue("q1", "events", "user.created", &[])
        .await
        .unwrap();
    let (_tag, consumer) = ch.consume("q1", ConsumeOptions::default()).await.unwrap();
    // Awkward size forces Vec growth during assembly; exact stored
    // charges must still refund to precisely zero once drained.
    let payload = vec![b'z'; 5000];
    ch.publish(
        "events",
        "user.created",
        &payload,
        false,
        false,
        BasicProperties::default(),
    )
    .await
    .unwrap();
    let delivered = consumer.next().await.unwrap().unwrap();
    assert_eq!(delivered.content, payload);
    assert_eq!(
        consumer.queued_bytes(),
        0,
        "drained consumer queue must report queued_bytes == 0"
    );
    conn.close().await.unwrap();
}

#[tokio::test]
async fn amqp_dropped_rpc_poisons_and_late_frames_on_closing_channel_are_absorbed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _first_ch = amqp_handshake_open(&mut stream).await;
        while let Ok(frame) = AmqpFrame::read_from(&mut stream, 131_072).await {
            if frame.frame_type != FRAME_METHOD || frame.payload.len() < 4 {
                continue;
            }
            let cid = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
            let mid = u16::from_be_bytes([frame.payload[2], frame.payload[3]]);
            let ch = frame.channel;
            match (cid, mid) {
                (20, 10) => {
                    write_frame(
                        &mut stream,
                        &AmqpFrame {
                            frame_type: FRAME_METHOD,
                            channel: ch,
                            payload: method_payload(20, 11, &[0, 0, 0, 0]),
                        },
                    )
                    .await;
                }
                (20, 40) => {
                    write_frame(
                        &mut stream,
                        &AmqpFrame {
                            frame_type: FRAME_METHOD,
                            channel: ch,
                            payload: method_payload(20, 41, &[]),
                        },
                    )
                    .await;
                }
                (50, 10) => {
                    let mut pos = 6;
                    let q = read_shortstr(&frame.payload, &mut pos);
                    if q == "delay-rpc" {
                        // Hold the reply past the client's drop, then
                        // send trailing content frames + the stale
                        // DeclareOk on the soon-poisoned channel.
                        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                        let mut hdr = Vec::new();
                        hdr.extend_from_slice(&60u16.to_be_bytes());
                        hdr.extend_from_slice(&0u16.to_be_bytes());
                        hdr.extend_from_slice(&4u64.to_be_bytes());
                        hdr.extend_from_slice(&0u16.to_be_bytes());
                        write_frame(
                            &mut stream,
                            &AmqpFrame {
                                frame_type: FRAME_HEADER,
                                channel: ch,
                                payload: hdr,
                            },
                        )
                        .await;
                        write_frame(
                            &mut stream,
                            &AmqpFrame {
                                frame_type: FRAME_BODY,
                                channel: ch,
                                payload: b"late".to_vec(),
                            },
                        )
                        .await;
                    }
                    let mut b = Vec::new();
                    push_shortstr(&mut b, &q);
                    b.extend_from_slice(&0u32.to_be_bytes());
                    b.extend_from_slice(&0u32.to_be_bytes());
                    write_frame(
                        &mut stream,
                        &AmqpFrame {
                            frame_type: FRAME_METHOD,
                            channel: ch,
                            payload: method_payload(50, 11, &b),
                        },
                    )
                    .await;
                }
                (10, 50) => {
                    write_frame(
                        &mut stream,
                        &AmqpFrame {
                            frame_type: FRAME_METHOD,
                            channel: 0,
                            payload: method_payload(10, 51, &[]),
                        },
                    )
                    .await;
                    break;
                }
                _ => {}
            }
        }
    });

    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    // Drop an in-flight rpc_call AFTER its frame was sent: the drop
    // guard must poison the channel so the delayed DeclareOk can never
    // be misrouted to a later RPC, and the trailing content frames on
    // the poisoned (closing-registered) channel must be absorbed.
    let ch_drop = ch.clone();
    let rpc = tokio::spawn(async move {
        ch_drop
            .declare_queue("delay-rpc", QueueDeclareOptions::default())
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    rpc.abort();
    let _ = rpc.await;
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    // Poisoned channel fails closed...
    let err = ch
        .declare_queue("after-drop", QueueDeclareOptions::default())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Closed);
    // ...while the connection and sibling channels keep working.
    let ch2 = conn.create_channel().await.unwrap();
    let ok = ch2
        .declare_queue("sibling-q", QueueDeclareOptions::default())
        .await
        .unwrap();
    assert_eq!(ok.queue.as_deref(), Some("sibling-q"));
    conn.close().await.unwrap();
}

#[tokio::test]
async fn amqp_unexpected_close_ok_without_outstanding_close_fails_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _first_ch = amqp_handshake_open(&mut stream).await;
        while let Ok(frame) = AmqpFrame::read_from(&mut stream, 131_072).await {
            if frame.frame_type != FRAME_METHOD || frame.payload.len() < 4 {
                continue;
            }
            let cid = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
            let mid = u16::from_be_bytes([frame.payload[2], frame.payload[3]]);
            if (cid, mid) == (50, 10) {
                // Unsolicited Channel.CloseOk: we never sent Channel.Close.
                write_frame(
                    &mut stream,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: frame.channel,
                        payload: method_payload(20, 41, &[]),
                    },
                )
                .await;
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                break;
            }
        }
    });

    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    let err = ch
        .declare_queue("q", QueueDeclareOptions::default())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Protocol);
    // The connection must be failed, not silently usable.
    let err = match conn.create_channel().await {
        Ok(_) => panic!("create_channel must fail on a failed connection"),
        Err(e) => e,
    };
    assert_eq!(err.kind(), MessagingErrorKind::Closed);
}

#[tokio::test]
async fn amqp_peer_connection_close_is_answered_with_close_ok_before_teardown() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (receipt_tx, receipt_rx) = tokio::sync::oneshot::channel::<(u16, u16)>();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        // `amqp_handshake_open` already consumed the client's first
        // Channel.Open and replied Channel.OpenOk.
        let _first_ch = amqp_handshake_open(&mut stream).await;
        let mut receipt_tx = Some(receipt_tx);
        // Peer-initiated Connection.Close right after open.
        let mut close_body = 200u16.to_be_bytes().to_vec();
        push_shortstr(&mut close_body, "bye");
        close_body.extend_from_slice(&0u16.to_be_bytes());
        close_body.extend_from_slice(&0u16.to_be_bytes());
        write_frame(
            &mut stream,
            &AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: 0,
                payload: method_payload(10, 50, &close_body),
            },
        )
        .await;
        // The client must answer Connection.CloseOk (10, 51)
        // (written+flushed by the writer BEFORE shutdown is
        // signalled) before its write half closes.
        match tokio::time::timeout(
            std::time::Duration::from_secs(3),
            AmqpFrame::read_from(&mut stream, 131_072),
        )
        .await
        {
            Ok(Ok(reply)) if reply.frame_type == FRAME_METHOD && reply.payload.len() >= 4 => {
                let rcid = u16::from_be_bytes([reply.payload[0], reply.payload[1]]);
                let rmid = u16::from_be_bytes([reply.payload[2], reply.payload[3]]);
                if let Some(tx) = receipt_tx.take() {
                    let _ = tx.send((rcid, rmid));
                }
            }
            _ => {
                if let Some(tx) = receipt_tx.take() {
                    let _ = tx.send((0, 0));
                }
            }
        }
    });

    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let _ch = conn.create_channel().await.unwrap();
    let receipt = tokio::time::timeout(std::time::Duration::from_secs(5), receipt_rx)
        .await
        .expect("mock must report the reply frame")
        .unwrap();
    assert_eq!(
        receipt,
        (10, 51),
        "peer Connection.Close must be answered with Connection.CloseOk before teardown"
    );
    conn.close().await.unwrap();
}

#[tokio::test]
async fn amqp_peer_connection_close_ok_preempts_writer_backlog() {
    // R7: the peer `Connection.Close` answer travels on the dedicated
    // priority channel the writer polls BEFORE draining the normal
    // writer queue, so a queued backlog of regular frames in
    // `writer_rx` can neither delay it past the reader's bounded ack
    // wait nor let the shutdown signal discard it.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (receipt_tx, receipt_rx) = tokio::sync::oneshot::channel::<(u16, u16)>();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _first_ch = amqp_handshake_open(&mut stream).await;
        let mut receipt_tx = Some(receipt_tx);
        // Let the client flood the writer queue with regular frames
        // (the mock deliberately does not read yet), then send a
        // peer-initiated Connection.Close and only then start
        // reading: the CloseOk must still arrive promptly.
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        let mut close_body = 200u16.to_be_bytes().to_vec();
        push_shortstr(&mut close_body, "bye");
        close_body.extend_from_slice(&0u16.to_be_bytes());
        close_body.extend_from_slice(&0u16.to_be_bytes());
        write_frame(
            &mut stream,
            &AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: 0,
                payload: method_payload(10, 50, &close_body),
            },
        )
        .await;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
        let mut receipt = (0u16, 0u16);
        while tokio::time::Instant::now() < deadline {
            match AmqpFrame::read_from(&mut stream, 131_072).await {
                Ok(reply) if reply.frame_type == FRAME_METHOD && reply.payload.len() >= 4 => {
                    let rcid = u16::from_be_bytes([reply.payload[0], reply.payload[1]]);
                    let rmid = u16::from_be_bytes([reply.payload[2], reply.payload[3]]);
                    if (rcid, rmid) == (10, 51) {
                        receipt = (rcid, rmid);
                        break;
                    }
                }
                _ => break,
            }
        }
        if let Some(tx) = receipt_tx.take() {
            let _ = tx.send(receipt);
        }
    });

    let conn = AmqpConnection::connect(amqp_cfg(addr)).await.unwrap();
    let ch = conn.create_channel().await.unwrap();
    // Flood the normal writer queue with regular ack frames from
    // many concurrent tasks while the mock is not reading, so
    // `writer_rx` carries a backlog when the peer Close arrives.
    for _ in 0..16 {
        let ch_flood = ch.clone();
        tokio::spawn(async move {
            for i in 0..200u64 {
                if ch_flood.ack(i, false).await.is_err() {
                    break;
                }
            }
        });
    }
    let receipt = tokio::time::timeout(std::time::Duration::from_secs(10), receipt_rx)
        .await
        .expect("mock must report the reply frame")
        .unwrap();
    assert_eq!(
        receipt,
        (10, 51),
        "peer Connection.Close must be answered with Connection.CloseOk even under writer backlog"
    );
    conn.close().await.unwrap();
}
