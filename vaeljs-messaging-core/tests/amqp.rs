#![cfg(feature = "amqp")]

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::Arc;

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
    assert_eq!(q.queue, "q1");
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
    let delivered = consumer.next().await.unwrap();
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
