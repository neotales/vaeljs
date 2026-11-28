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
                        "SUBSCRIBE" => {
                            let mut rx = pub_tx.subscribe();
                            for (idx, ch) in args[1..].iter().enumerate() {
                                let mut frame = Vec::new();
                                let n = (idx + 1).to_string();
                                frame.extend_from_slice(b"*3\r\n$9\r\nsubscribe\r\n");
                                frame.extend_from_slice(format!("${}\r\n", ch.len()).as_bytes());
                                frame.extend_from_slice(ch);
                                frame.extend_from_slice(b"\r\n:");
                                frame.extend_from_slice(n.as_bytes());
                                frame.extend_from_slice(b"\r\n");
                                let _ = w.write_all(&frame).await;
                            }
                            let channels: Vec<Vec<u8>> = args[1..].to_vec();
                            loop {
                                tokio::select! {
                                    Ok((ch, msg)) = rx.recv() => {
                                        if channels.contains(&ch) {
                                            let prefix = if resp3 { ">3\r\n" } else { "*3\r\n" };
                                            let mut frame = Vec::new();
                                            frame.extend_from_slice(prefix.as_bytes());
                                            frame.extend_from_slice(b"$7\r\nmessage\r\n");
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
                                        match next_cmd {
                                            Some(c) if String::from_utf8_lossy(&c[0]).eq_ignore_ascii_case("UNSUBSCRIBE") => {
                                                let _ = w.write_all(b"*3\r\n$11\r\nunsubscribe\r\n$-1\r\n:0\r\n").await;
                                                break;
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
    let msg = sub.next().await.unwrap();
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
