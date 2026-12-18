#![cfg(feature = "redis")]

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, broadcast};
use vaeljs_messaging_core::redis::{
    MAX_RESP_DEPTH, RedisClient, RedisConfig, RedisProtocol, RespValue, decode_resp_value,
    encode_command,
};
use vaeljs_messaging_core::{MAX_FRAME_BYTES, MessagingErrorKind, Zeroizing};

async fn read_mock_cmd(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
) -> Option<Vec<Vec<u8>>> {
    let mut line = String::new();
    if reader.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    let count: usize = line.trim().strip_prefix('*')?.parse().ok()?;
    let mut args = Vec::with_capacity(count);
    for _ in 0..count {
        let mut len_line = String::new();
        if reader.read_line(&mut len_line).await.ok()? == 0 {
            return None;
        }
        let len: usize = len_line.trim().strip_prefix('$')?.parse().ok()?;
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).await.ok()?;
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).await.ok()?;
        args.push(buf);
    }
    Some(args)
}

#[derive(Clone)]
struct MockRedisOptions {
    support_hello: bool,
    expected_pass: Option<String>,
    drop_next_get: Arc<AtomicUsize>,
    resp3_hgetall: bool,
    hello_bulk_error: Option<String>,
    unsub_verbs: Arc<Mutex<Vec<String>>>,
}

async fn spawn_mock_redis(opts: MockRedisOptions) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    type HashStore = Arc<Mutex<HashMap<Vec<u8>, Vec<(Vec<u8>, Vec<u8>)>>>>;
    let store: Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
    let hashes: HashStore = Arc::new(Mutex::new(HashMap::new()));
    let (pub_tx, _) = broadcast::channel::<(Vec<u8>, Vec<u8>)>(64);

    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let opts = opts.clone();
            let store = store.clone();
            let hashes = hashes.clone();
            let pub_tx = pub_tx.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let mut resp3 = false;
                let mut authed = opts.expected_pass.is_none();

                while let Some(args) = read_mock_cmd(&mut reader).await {
                    let cmd = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
                    match cmd.as_str() {
                        "HELLO" => {
                            if let Some(ref bulk_err) = opts.hello_bulk_error {
                                let _ = w
                                    .write_all(
                                        format!("!{}\r\n{bulk_err}\r\n", bulk_err.len()).as_bytes(),
                                    )
                                    .await;
                                continue;
                            }
                            if !opts.support_hello {
                                let _ = w.write_all(b"-ERR unknown command 'HELLO'\r\n").await;
                                continue;
                            }
                            if args.len() >= 5
                                && String::from_utf8_lossy(&args[2]).eq_ignore_ascii_case("AUTH")
                            {
                                let pass = String::from_utf8_lossy(&args[4]);
                                if Some(pass.as_ref()) == opts.expected_pass.as_deref() {
                                    authed = true;
                                } else {
                                    let _ = w
                                        .write_all(b"-WRONGPASS invalid username-password pair\r\n")
                                        .await;
                                    continue;
                                }
                            }
                            resp3 = true;
                            let _ = w
                                .write_all(
                                    b"%2\r\n$6\r\nserver\r\n$5\r\nredis\r\n$5\r\nproto\r\n:3\r\n",
                                )
                                .await;
                        }
                        "AUTH" => {
                            let provided = if args.len() >= 3 {
                                String::from_utf8_lossy(&args[2]).into_owned()
                            } else if args.len() == 2 {
                                String::from_utf8_lossy(&args[1]).into_owned()
                            } else {
                                String::new()
                            };
                            if Some(provided.as_str()) == opts.expected_pass.as_deref() {
                                authed = true;
                                let _ = w.write_all(b"+OK\r\n").await;
                            } else {
                                let _ = w.write_all(b"-WRONGPASS invalid password\r\n").await;
                            }
                        }
                        _ if !authed => {
                            let _ = w.write_all(b"-NOAUTH Authentication required.\r\n").await;
                        }
                        "SELECT" => {
                            let _ = w.write_all(b"+OK\r\n").await;
                        }
                        "PING" => {
                            if args.len() > 1 {
                                let msg = &args[1];
                                let hdr = format!("${}\r\n", msg.len());
                                let _ = w.write_all(hdr.as_bytes()).await;
                                let _ = w.write_all(msg).await;
                                let _ = w.write_all(b"\r\n").await;
                            } else {
                                let _ = w.write_all(b"+PONG\r\n").await;
                            }
                        }
                        "SET" => {
                            if args.len() >= 3 {
                                store.lock().await.insert(args[1].clone(), args[2].clone());
                                let _ = w.write_all(b"+OK\r\n").await;
                            } else {
                                let _ = w.write_all(b"-ERR wrong number of arguments\r\n").await;
                            }
                        }
                        "GET" => {
                            if opts.drop_next_get.load(Ordering::Acquire) > 0 {
                                opts.drop_next_get.fetch_sub(1, Ordering::AcqRel);
                                break;
                            }
                            let map = store.lock().await;
                            match map.get(&args[1]) {
                                Some(val) => {
                                    let hdr = format!("${}\r\n", val.len());
                                    let _ = w.write_all(hdr.as_bytes()).await;
                                    let _ = w.write_all(val).await;
                                    let _ = w.write_all(b"\r\n").await;
                                }
                                None => {
                                    let _ = w
                                        .write_all(if resp3 { b"_\r\n" } else { b"$-1\r\n" })
                                        .await;
                                }
                            }
                        }
                        "INCR" => {
                            let mut map = store.lock().await;
                            let cur = map
                                .get(&args[1])
                                .and_then(|b| std::str::from_utf8(b).ok())
                                .and_then(|s| s.parse::<i64>().ok())
                                .unwrap_or(0);
                            let next = cur + 1;
                            map.insert(args[1].clone(), next.to_string().into_bytes());
                            let _ = w.write_all(format!(":{next}\r\n").as_bytes()).await;
                        }
                        "DEL" => {
                            let mut map = store.lock().await;
                            let mut removed = 0i64;
                            for k in &args[1..] {
                                if map.remove(k).is_some() {
                                    removed += 1;
                                }
                            }
                            let _ = w.write_all(format!(":{removed}\r\n").as_bytes()).await;
                        }
                        "HSET" => {
                            let mut h = hashes.lock().await;
                            let entry = h.entry(args[1].clone()).or_default();
                            if let Some(pair) = entry.iter_mut().find(|(f, _)| *f == args[2]) {
                                pair.1 = args[3].clone();
                                let _ = w.write_all(b":0\r\n").await;
                            } else {
                                entry.push((args[2].clone(), args[3].clone()));
                                let _ = w.write_all(b":1\r\n").await;
                            }
                        }
                        "HGETALL" => {
                            let h = hashes.lock().await;
                            let entries = h.get(&args[1]).cloned().unwrap_or_default();
                            if opts.resp3_hgetall && resp3 {
                                let _ = w
                                    .write_all(format!("%{}\r\n", entries.len()).as_bytes())
                                    .await;
                            } else {
                                let _ = w
                                    .write_all(format!("*{}\r\n", entries.len() * 2).as_bytes())
                                    .await;
                            }
                            for (k, v) in entries {
                                let _ = w.write_all(format!("${}\r\n", k.len()).as_bytes()).await;
                                let _ = w.write_all(&k).await;
                                let _ = w.write_all(b"\r\n").await;
                                let _ = w.write_all(format!("${}\r\n", v.len()).as_bytes()).await;
                                let _ = w.write_all(&v).await;
                                let _ = w.write_all(b"\r\n").await;
                            }
                        }
                        "PUBLISH" => {
                            let count = pub_tx.receiver_count() as i64;
                            let _ = pub_tx.send((args[1].clone(), args[2].clone()));
                            let _ = w.write_all(format!(":{count}\r\n").as_bytes()).await;
                        }
                        "SUBSCRIBE" | "PSUBSCRIBE" => {
                            let pattern = cmd == "PSUBSCRIBE";
                            let mut rx = pub_tx.subscribe();
                            for (idx, ch) in args[1..].iter().enumerate() {
                                let mut frame = Vec::new();
                                let n = (idx + 1).to_string();
                                if pattern {
                                    frame.extend_from_slice(b"*3\r\n$10\r\npsubscribe\r\n");
                                } else {
                                    frame.extend_from_slice(b"*3\r\n$9\r\nsubscribe\r\n");
                                }
                                frame.extend_from_slice(format!("${}\r\n", ch.len()).as_bytes());
                                frame.extend_from_slice(ch);
                                frame.extend_from_slice(b"\r\n:");
                                frame.extend_from_slice(n.as_bytes());
                                frame.extend_from_slice(b"\r\n");
                                let _ = w.write_all(&frame).await;
                            }
                            let mut channels: Vec<Vec<u8>> = args[1..].to_vec();
                            loop {
                                tokio::select! {
                                    Ok((ch, msg)) = rx.recv() => {
                                        let matched = if pattern {
                                            channels.iter().any(|pat| {
                                                let p = String::from_utf8_lossy(pat);
                                                let c = String::from_utf8_lossy(&ch);
                                                p.strip_suffix('*').is_some_and(|pre| c.starts_with(pre))
                                            })
                                        } else {
                                            channels.contains(&ch)
                                        };
                                        if matched {
                                            let mut frame = Vec::new();
                                            if pattern {
                                                frame.extend_from_slice(b">4\r\n$8\r\npmessage\r\n");
                                                let pat = &channels[0];
                                                frame.extend_from_slice(format!("${}\r\n", pat.len()).as_bytes());
                                                frame.extend_from_slice(pat);
                                                frame.extend_from_slice(b"\r\n");
                                            } else {
                                                let prefix = if resp3 { ">3\r\n" } else { "*3\r\n" };
                                                frame.extend_from_slice(prefix.as_bytes());
                                                frame.extend_from_slice(b"$7\r\nmessage\r\n");
                                            }
                                            frame.extend_from_slice(format!("${}\r\n", ch.len()).as_bytes());
                                            frame.extend_from_slice(&ch);
                                            frame.extend_from_slice(b"\r\n");
                                            frame.extend_from_slice(format!("${}\r\n", msg.len()).as_bytes());
                                            frame.extend_from_slice(&msg);
                                            frame.extend_from_slice(b"\r\n");
                                            if w.write_all(&frame).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                    next_cmd = read_mock_cmd(&mut reader) => {
                                        let verb = next_cmd.as_ref().map(|c| String::from_utf8_lossy(&c[0]).to_ascii_uppercase());
                                        match verb.as_deref() {
                                            Some("UNSUBSCRIBE") | Some("PUNSUBSCRIBE") => {
                                                let verb = verb.unwrap();
                                                opts.unsub_verbs.lock().await.push(verb.clone());
                                                let c = next_cmd.unwrap();
                                                if c.len() <= 1 {
                                                    channels.clear();
                                                } else {
                                                    channels.retain(|ch| !c[1..].contains(ch));
                                                }
                                                let remaining = channels.len().to_string();
                                                let mut ack = Vec::new();
                                                if verb == "PUNSUBSCRIBE" {
                                                    ack.extend_from_slice(b"*3\r\n$12\r\npunsubscribe\r\n");
                                                } else {
                                                    ack.extend_from_slice(b"*3\r\n$11\r\nunsubscribe\r\n");
                                                }
                                                if c.len() > 1 {
                                                    ack.extend_from_slice(format!("${}\r\n", c[1].len()).as_bytes());
                                                    ack.extend_from_slice(&c[1]);
                                                    ack.extend_from_slice(b"\r\n");
                                                } else {
                                                    ack.extend_from_slice(b"$-1\r\n");
                                                }
                                                ack.extend_from_slice(b":");
                                                ack.extend_from_slice(remaining.as_bytes());
                                                ack.extend_from_slice(b"\r\n");
                                                let _ = w.write_all(&ack).await;
                                                let _ = w.flush().await;
                                                if channels.is_empty() {
                                                    break;
                                                }
                                            }
                                            _ => break,
                                        }
                                    }
                                }
                            }
                            break;
                        }
                        "BADTYPE" => {
                            let _ = w
                                .write_all(b"-WRONGTYPE Operation against a key holding the wrong kind of value\r\n")
                                .await;
                        }
                        _ => {
                            let _ = w.write_all(b"-ERR unknown command\r\n").await;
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
async fn resp2_and_resp3_codec_roundtrip_and_limits() {
    let wire = b"|1\r\n+meta\r\n:1\r\n+OK\r\n-ERR fail\r\n:-42\r\n$5\r\nhello\r\n$-1\r\n_\r\n#t\r\n#f\r\n,3.5\r\n,inf\r\n(12345678901234567890\r\n!4\r\nBOOM\r\n=9\r\ntxt:world\r\n%1\r\n+k\r\n:7\r\n~2\r\n:1\r\n:2\r\n>2\r\n+push\r\n$1\r\nx\r\n*2\r\n+a\r\n*-1\r\n";
    let mut reader = BufReader::new(Cursor::new(wire.as_slice()));
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::SimpleString("OK".to_owned())
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::SimpleError("ERR fail".to_owned())
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Integer(-42)
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::BulkString(b"hello".to_vec())
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Null
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Null
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Boolean(true)
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Boolean(false)
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Double(3.5)
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Double(f64::INFINITY)
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::BigNumber("12345678901234567890".to_owned())
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::BulkError(b"BOOM".to_vec())
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::VerbatimString {
            format: *b"txt",
            data: b"world".to_vec()
        }
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Map(vec![(
            RespValue::SimpleString("k".to_owned()),
            RespValue::Integer(7)
        )])
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Set(vec![RespValue::Integer(1), RespValue::Integer(2)])
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Push(vec![
            RespValue::SimpleString("push".to_owned()),
            RespValue::BulkString(b"x".to_vec())
        ])
    );
    assert_eq!(
        decode_resp_value(&mut reader).await.unwrap(),
        RespValue::Array(vec![
            RespValue::SimpleString("a".to_owned()),
            RespValue::Null
        ])
    );

    // Depth limit check (> MAX_RESP_DEPTH = 32)
    let mut deep = Vec::new();
    for _ in 0..=(MAX_RESP_DEPTH + 1) {
        deep.extend_from_slice(b"*1\r\n");
    }
    deep.extend_from_slice(b":1\r\n");
    let mut deep_reader = BufReader::new(Cursor::new(deep));
    let err = decode_resp_value(&mut deep_reader).await.unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);

    // Frame limit check (> MAX_FRAME_BYTES)
    let huge = format!("${}\r\n", MAX_FRAME_BYTES + 1);
    let mut huge_reader = BufReader::new(Cursor::new(huge.into_bytes()));
    let err = decode_resp_value(&mut huge_reader).await.unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);

    let mut enc = Vec::new();
    let too_big = vec![0u8; MAX_FRAME_BYTES + 1];
    let err =
        encode_command(&[b"SET".as_slice(), b"k".as_slice(), &too_big], &mut enc).unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
}

#[tokio::test]
async fn redis_resp3_pool_pipeline_pubsub_and_redaction() {
    let drop_next_get = Arc::new(AtomicUsize::new(1));
    let addr = spawn_mock_redis(MockRedisOptions {
        support_hello: true,
        expected_pass: Some("super-secret-redis-pw".to_owned()),
        drop_next_get: drop_next_get.clone(),
        resp3_hgetall: true,
        hello_bulk_error: None,
        unsub_verbs: Arc::new(Mutex::new(Vec::new())),
    })
    .await;

    let cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        username: Some("alice".to_owned()),
        password: Some(Zeroizing::new("super-secret-redis-pw".to_owned())),
        db: 2,
        tls: false,
        protocol: None,
        max_connections: 4,
        connect_timeout_ms: 5_000,
        command_timeout_ms: 5_000,
        tls_options: Default::default(),
        client_name: None,
    };
    let dbg = format!("{cfg:?}");
    assert!(!dbg.contains("super-secret-redis-pw"));
    assert!(!dbg.contains("alice"));
    assert!(!dbg.contains("127.0.0.1"));

    // Wrong password must fail-closed without leaking secret/user/host
    let mut bad_cfg = cfg.clone();
    bad_cfg.password = Some(Zeroizing::new("wrong-secret-xyz".to_owned()));
    let err = RedisClient::connect(bad_cfg).await.err().unwrap();
    assert_eq!(err.kind(), MessagingErrorKind::Auth);
    let err_str = err.to_string();
    assert!(!err_str.contains("wrong-secret-xyz"));
    assert!(!err_str.contains("alice"));
    assert!(!err_str.contains("127.0.0.1"));

    let client = RedisClient::connect(cfg).await.unwrap();
    assert_eq!(
        client.command(&[b"PING".to_vec()]).await.unwrap(),
        RespValue::SimpleString("PONG".to_owned())
    );
    assert_eq!(
        client
            .command(&[b"SET".to_vec(), b"k1".to_vec(), b"v1".to_vec()])
            .await
            .unwrap(),
        RespValue::SimpleString("OK".to_owned())
    );

    // First GET simulates dirty connection drop; second GET opens a clean connection from pool
    let first_get = client.command(&[b"GET".to_vec(), b"k1".to_vec()]).await;
    assert!(first_get.is_err());
    assert_eq!(
        client
            .command(&[b"GET".to_vec(), b"k1".to_vec()])
            .await
            .unwrap(),
        RespValue::BulkString(b"v1".to_vec())
    );

    // Pipeline with mixed success and server error
    let replies = client
        .pipeline(&[
            vec![b"INCR".to_vec(), b"counter".to_vec()],
            vec![b"BADTYPE".to_vec()],
            vec![b"INCR".to_vec(), b"counter".to_vec()],
        ])
        .await
        .unwrap();
    assert_eq!(replies[0], RespValue::Integer(1));
    assert!(matches!(replies[1], RespValue::SimpleError(_)));
    assert_eq!(replies[2], RespValue::Integer(2));

    // Pub/Sub on dedicated connection
    let sub = client.subscribe(vec![b"news".to_vec()]).await.unwrap();
    let count = client
        .command(&[
            b"PUBLISH".to_vec(),
            b"news".to_vec(),
            b"hello-pubsub".to_vec(),
        ])
        .await
        .unwrap();
    assert_eq!(count, RespValue::Integer(1));
    let msg = sub.next().await.unwrap().unwrap();
    assert_eq!(msg.channel, b"news");
    assert_eq!(msg.message, b"hello-pubsub");
    sub.unsubscribe(vec![]).await.unwrap();
    client.close().await;
}

#[tokio::test]
async fn redis_resp2_fallback_when_hello_unsupported() {
    let addr = spawn_mock_redis(MockRedisOptions {
        support_hello: false,
        expected_pass: Some("resp2-pass".to_owned()),
        drop_next_get: Arc::new(AtomicUsize::new(0)),
        resp3_hgetall: false,
        hello_bulk_error: None,
        unsub_verbs: Arc::new(Mutex::new(Vec::new())),
    })
    .await;

    let cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        username: None,
        password: Some(Zeroizing::new("resp2-pass".to_owned())),
        db: 0,
        tls: false,
        protocol: None,
        max_connections: 2,
        connect_timeout_ms: 5_000,
        command_timeout_ms: 5_000,
        tls_options: Default::default(),
        client_name: None,
    };
    let client = RedisClient::connect(cfg).await.unwrap();
    client
        .command(&[
            b"HSET".to_vec(),
            b"h".to_vec(),
            b"f1".to_vec(),
            b"v1".to_vec(),
        ])
        .await
        .unwrap();
    let res = client
        .command(&[b"HGETALL".to_vec(), b"h".to_vec()])
        .await
        .unwrap();
    assert_eq!(
        res,
        RespValue::Array(vec![
            RespValue::BulkString(b"f1".to_vec()),
            RespValue::BulkString(b"v1".to_vec()),
        ])
    );

    // Explicit RESP2 mode
    let resp2_cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        password: Some(Zeroizing::new("resp2-pass".to_owned())),
        protocol: Some(RedisProtocol::Resp2),
        ..Default::default()
    };
    let client2 = RedisClient::connect(resp2_cfg).await.unwrap();
    assert_eq!(
        client2.command(&[b"PING".to_vec()]).await.unwrap(),
        RespValue::SimpleString("PONG".to_owned())
    );
    client.close().await;
    client2.close().await;
}

#[tokio::test]
async fn redis_stateful_and_auth_rejected_in_command_and_pipeline() {
    let addr = spawn_mock_redis(MockRedisOptions {
        support_hello: true,
        expected_pass: None,
        drop_next_get: Arc::new(AtomicUsize::new(0)),
        resp3_hgetall: true,
        hello_bulk_error: None,
        unsub_verbs: Arc::new(Mutex::new(Vec::new())),
    })
    .await;
    let cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let client = RedisClient::connect(cfg).await.unwrap();
    for cmd in [
        "MULTI", "EXEC", "WATCH", "SELECT", "AUTH", "HELLO", "CLIENT",
    ] {
        let err = client
            .command(&[cmd.as_bytes().to_vec(), b"1".to_vec()])
            .await
            .unwrap_err();
        assert_eq!(err.kind(), MessagingErrorKind::Config, "{cmd}");
    }
    let err = client
        .pipeline(&[vec![b"AUTH".to_vec(), b"x".to_vec()]])
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Config);
    // Ordinary commands still work after rejections.
    assert_eq!(
        client.command(&[b"PING".to_vec()]).await.unwrap(),
        RespValue::SimpleString("PONG".to_owned())
    );
    client.close().await;
}

#[tokio::test]
async fn redis_hello_bulk_error_is_not_misclassified_as_auth() {
    let addr = spawn_mock_redis(MockRedisOptions {
        support_hello: true,
        expected_pass: Some("pw".to_owned()),
        drop_next_get: Arc::new(AtomicUsize::new(0)),
        resp3_hgetall: true,
        hello_bulk_error: Some("LOADING Redis is loading".to_owned()),
        unsub_verbs: Arc::new(Mutex::new(Vec::new())),
    })
    .await;
    let cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        password: Some(Zeroizing::new("pw".to_owned())),
        ..Default::default()
    };
    let err = RedisClient::connect(cfg).await.err().unwrap();
    assert_eq!(err.kind(), MessagingErrorKind::Server);
    assert!(err.to_string().contains("LOADING"));
}

#[tokio::test]
async fn redis_psubscribe_delivers_pattern_messages() {
    let unsub_verbs = Arc::new(Mutex::new(Vec::new()));
    let addr = spawn_mock_redis(MockRedisOptions {
        support_hello: true,
        expected_pass: None,
        drop_next_get: Arc::new(AtomicUsize::new(0)),
        resp3_hgetall: true,
        hello_bulk_error: None,
        unsub_verbs: unsub_verbs.clone(),
    })
    .await;
    let cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let client = RedisClient::connect(cfg).await.unwrap();
    let sub = client.psubscribe(vec![b"ev:*".to_vec()]).await.unwrap();
    client
        .command(&[
            b"PUBLISH".to_vec(),
            b"ev:1".to_vec(),
            b"hello-pattern".to_vec(),
        ])
        .await
        .unwrap();
    let msg = tokio::time::timeout(std::time::Duration::from_secs(3), sub.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(msg.channel, b"ev:1");
    assert_eq!(msg.message, b"hello-pattern");
    sub.unsubscribe(vec![]).await.unwrap();
    // Pattern unsubscribe must send PUNSUBSCRIBE (recorded by the mock).
    let verbs = unsub_verbs.lock().await.clone();
    assert_eq!(verbs, vec!["PUNSUBSCRIBE".to_string()]);
    client.close().await;
}

#[tokio::test]
async fn redis_pubsub_byte_overflow_surfaces_limit_after_draining() {
    let addr = spawn_mock_redis(MockRedisOptions {
        support_hello: true,
        expected_pass: None,
        drop_next_get: Arc::new(AtomicUsize::new(0)),
        resp3_hgetall: true,
        hello_bulk_error: None,
        unsub_verbs: Arc::new(Mutex::new(Vec::new())),
    })
    .await;
    let cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let client = RedisClient::connect(cfg).await.unwrap();
    let sub = client.subscribe(vec![b"flood".to_vec()]).await.unwrap();
    let big = vec![b'x'; 11 * 1024 * 1024];
    for _ in 0..3 {
        client
            .command(&[b"PUBLISH".to_vec(), b"flood".to_vec(), big.clone()])
            .await
            .unwrap();
    }
    // Let the reader task queue/overflow deterministically before draining.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let mut received = 0usize;
    let mut terminal = None;
    for _ in 0..4 {
        match sub.next().await {
            Ok(Some(_m)) => received += 1,
            Ok(None) => break,
            Err(e) => {
                terminal = Some(e);
                break;
            }
        }
    }
    let err = terminal.expect("overflow must surface as an error, not a clean end");
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
    assert!(
        received <= 2,
        "byte budget must cap queued messages, got {received}"
    );
    client.close().await;
}

#[tokio::test]
async fn redis_decoder_depth_exactly_32_accepted_33_rejected() {
    for (levels, ok) in [(MAX_RESP_DEPTH, true), (MAX_RESP_DEPTH + 1, false)] {
        let mut wire = Vec::new();
        for _ in 0..levels {
            wire.extend_from_slice(b"*1\r\n");
        }
        wire.extend_from_slice(b":7\r\n");
        let mut reader = BufReader::new(Cursor::new(wire));
        let res = decode_resp_value(&mut reader).await;
        if ok {
            assert!(res.is_ok(), "depth {levels} must decode: {res:?}");
        } else {
            assert_eq!(res.unwrap_err().kind(), MessagingErrorKind::Limit);
        }
    }
}

async fn spawn_tiny_redis_exec() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                let mut kv: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();
                let mut in_multi = false;
                let mut queued: Vec<Vec<Vec<u8>>> = Vec::new();
                while let Some(args) = read_mock_cmd(&mut reader).await {
                    let cmd = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
                    if cmd == "HELLO" {
                        let _ = w.write_all(b"%1\r\n+proto\r\n:3\r\n").await;
                    } else if cmd == "MULTI" {
                        in_multi = true;
                        let _ = w.write_all(b"+OK\r\n").await;
                    } else if cmd == "EXEC" {
                        in_multi = false;
                        let mut out = format!("*{}\r\n", queued.len()).into_bytes();
                        for q in queued.drain(..) {
                            let c = String::from_utf8_lossy(&q[0]).to_ascii_uppercase();
                            match c.as_str() {
                                "SET" => {
                                    kv.insert(q[1].clone(), q[2].clone());
                                    out.extend_from_slice(b"+OK\r\n");
                                }
                                "INCR" => {
                                    let cur: i64 = kv
                                        .get(&q[1])
                                        .and_then(|b| std::str::from_utf8(b).ok())
                                        .and_then(|s| s.parse().ok())
                                        .unwrap_or(0);
                                    let next = cur + 1;
                                    kv.insert(q[1].clone(), next.to_string().into_bytes());
                                    out.extend_from_slice(format!(":{next}\r\n").as_bytes());
                                }
                                _ => out.extend_from_slice(b"-ERR unknown\r\n"),
                            }
                        }
                        let _ = w.write_all(&out).await;
                    } else if in_multi {
                        queued.push(args);
                        let _ = w.write_all(b"+QUEUED\r\n").await;
                    } else {
                        match cmd.as_str() {
                            "PING" => {
                                let _ = w.write_all(b"+PONG\r\n").await;
                            }
                            "GET" => match kv.get(&args[1]) {
                                Some(v) => {
                                    let _ =
                                        w.write_all(format!("${}\r\n", v.len()).as_bytes()).await;
                                    let _ = w.write_all(v).await;
                                    let _ = w.write_all(b"\r\n").await;
                                }
                                None => {
                                    let _ = w.write_all(b"$-1\r\n").await;
                                }
                            },
                            _ => {
                                let _ = w.write_all(b"-ERR unknown command\r\n").await;
                            }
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
async fn redis_transaction_executes_atomically_on_one_connection() {
    let addr = spawn_tiny_redis_exec().await;
    let cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let client = RedisClient::connect(cfg).await.unwrap();
    let res = client
        .transaction(&[
            vec![b"SET".to_vec(), b"tk".to_vec(), b"tv".to_vec()],
            vec![b"INCR".to_vec(), b"tn".to_vec()],
        ])
        .await
        .unwrap();
    assert_eq!(
        res,
        RespValue::Array(vec![
            RespValue::SimpleString("OK".to_owned()),
            RespValue::Integer(1),
        ])
    );
    assert_eq!(
        client
            .command(&[b"GET".to_vec(), b"tk".to_vec()])
            .await
            .unwrap(),
        RespValue::BulkString(b"tv".to_vec())
    );
    let err = client
        .transaction(&[vec![b"MULTI".to_vec()]])
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Config);
    client.close().await;
}

#[tokio::test]
async fn redis_pipeline_replies_share_one_decode_budget() {
    let payload = vec![b'y'; 12 * 1024 * 1024];
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let payload = Arc::new(payload);
        while let Ok((socket, _)) = listener.accept().await {
            let payload = payload.clone();
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut reader = BufReader::new(r);
                while let Some(args) = read_mock_cmd(&mut reader).await {
                    let cmd = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
                    if cmd == "HELLO" {
                        let _ = w.write_all(b"%1\r\n+proto\r\n:3\r\n").await;
                    } else if cmd == "GET" {
                        let _ = w
                            .write_all(format!("${}\r\n", payload.len()).as_bytes())
                            .await;
                        let _ = w.write_all(&payload).await;
                        let _ = w.write_all(b"\r\n").await;
                    } else {
                        let _ = w.write_all(b"+PONG\r\n").await;
                    }
                    let _ = w.flush().await;
                }
            });
        }
    });
    let cfg = RedisConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        ..Default::default()
    };
    let client = RedisClient::connect(cfg).await.unwrap();
    let err = client
        .pipeline(&[
            vec![b"GET".to_vec(), b"a".to_vec()],
            vec![b"GET".to_vec(), b"b".to_vec()],
            vec![b"GET".to_vec(), b"c".to_vec()],
        ])
        .await
        .unwrap_err();
    assert_eq!(err.kind(), MessagingErrorKind::Limit);
    client.close().await;
}
