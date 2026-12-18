//! End-to-end V8 integration tests for `vael:redis`, `vael:nats`, and `vael:amqp`.
#![cfg(feature = "vael-messaging")]

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, broadcast, mpsc};
use vaeljs_core::Runtime;
use vaeljs_messaging_core::amqp::{
    AMQP_PROTOCOL_HEADER, AmqpFrame, FRAME_BODY, FRAME_HEADER, FRAME_HEARTBEAT, FRAME_METHOD,
    encode_field_table,
};

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("V8 execution");
}

fn spawn_broker_thread<F, Fut>(f: F) -> SocketAddr
where
    F: FnOnce(tokio::sync::oneshot::Sender<SocketAddr>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + 'static,
{
    let (addr_tx, addr_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("broker tokio rt");
        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.spawn(async move {
            if let Ok(addr) = rx.await {
                let _ = addr_tx.send(addr);
            }
        });
        rt.block_on(f(tx));
    });
    addr_rx.recv().expect("broker bound addr")
}

// ---------------------------------------------------------------------------
// Redis V8 end-to-end
// ---------------------------------------------------------------------------
async fn read_redis_cmd(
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

fn start_mock_redis(expected_pass: &'static str) -> SocketAddr {
    spawn_broker_thread(move |ready| async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _ = ready.send(addr);

        let kv: Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>> = Arc::new(Mutex::new(HashMap::new()));
        type HashMapStore = Arc<Mutex<HashMap<Vec<u8>, Vec<(Vec<u8>, Vec<u8>)>>>>;
        let hashes: HashMapStore = Arc::new(Mutex::new(HashMap::new()));
        type ListStore = Arc<Mutex<HashMap<Vec<u8>, VecDeque<Vec<u8>>>>>;
        let lists: ListStore = Arc::new(Mutex::new(HashMap::new()));
        let (pub_tx, _) = broadcast::channel::<(Vec<u8>, Vec<u8>)>(64);

        while let Ok((sock, _)) = listener.accept().await {
            let kv = kv.clone();
            let hashes = hashes.clone();
            let lists = lists.clone();
            let pub_tx = pub_tx.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut reader = BufReader::new(r);
                let mut authed = false;
                let mut resp3 = false;
                let mut multi_queue: Option<Vec<Vec<Vec<u8>>>> = None;
                while let Some(args) = read_redis_cmd(&mut reader).await {
                    let cmd = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
                    if let Some(queue) = multi_queue.as_mut()
                        && !matches!(cmd.as_str(), "EXEC" | "DISCARD" | "MULTI")
                    {
                        queue.push(args);
                        let _ = w.write_all(b"+QUEUED\r\n").await;
                        let _ = w.flush().await;
                        continue;
                    }
                    match cmd.as_str() {
                        "HELLO" => {
                            if args.len() >= 5
                                && String::from_utf8_lossy(&args[2]).eq_ignore_ascii_case("AUTH")
                                && String::from_utf8_lossy(&args[4]) == expected_pass
                            {
                                authed = true;
                                resp3 = true;
                                let _ = w.write_all(b"%1\r\n+proto\r\n:3\r\n").await;
                            } else {
                                let _ = w.write_all(b"-WRONGPASS bad credentials\r\n").await;
                            }
                        }
                        "MULTI" => {
                            multi_queue = Some(Vec::new());
                            let _ = w.write_all(b"+OK\r\n").await;
                        }
                        "EXEC" => {
                            let queued = multi_queue.take().unwrap_or_default();
                            let mut out = format!("*{}\r\n", queued.len()).into_bytes();
                            for q in &queued {
                                let c = String::from_utf8_lossy(&q[0]).to_ascii_uppercase();
                                match c.as_str() {
                                    "SET" => {
                                        kv.lock().await.insert(q[1].clone(), q[2].clone());
                                        out.extend_from_slice(b"+OK\r\n");
                                    }
                                    "INCR" => {
                                        let mut g = kv.lock().await;
                                        let cur: i64 = g
                                            .get(&q[1])
                                            .and_then(|b| std::str::from_utf8(b).ok())
                                            .and_then(|x| x.parse().ok())
                                            .unwrap_or(0);
                                        let next = cur + 1;
                                        g.insert(q[1].clone(), next.to_string().into_bytes());
                                        out.extend_from_slice(format!(":{next}\r\n").as_bytes());
                                    }
                                    "GET" => match kv.lock().await.get(&q[1]).cloned() {
                                        Some(v) => {
                                            out.extend_from_slice(
                                                format!("${}\r\n", v.len()).as_bytes(),
                                            );
                                            out.extend_from_slice(&v);
                                            out.extend_from_slice(b"\r\n");
                                        }
                                        None => out.extend_from_slice(b"$-1\r\n"),
                                    },
                                    "PING" => out.extend_from_slice(b"+PONG\r\n"),
                                    _ => out.extend_from_slice(b"-ERR unknown command\r\n"),
                                }
                            }
                            let _ = w.write_all(&out).await;
                        }
                        "DISCARD" => {
                            multi_queue = None;
                            let _ = w.write_all(b"+OK\r\n").await;
                        }
                        _ if !authed => {
                            let _ = w.write_all(b"-NOAUTH Authentication required\r\n").await;
                        }
                        "SELECT" => {
                            let _ = w.write_all(b"+OK\r\n").await;
                        }
                        "PING" => {
                            if args.len() > 1 {
                                let m = &args[1];
                                let _ = w.write_all(format!("${}\r\n", m.len()).as_bytes()).await;
                                let _ = w.write_all(m).await;
                                let _ = w.write_all(b"\r\n").await;
                            } else {
                                let _ = w.write_all(b"+PONG\r\n").await;
                            }
                        }
                        "SET" => {
                            kv.lock().await.insert(args[1].clone(), args[2].clone());
                            let _ = w.write_all(b"+OK\r\n").await;
                        }
                        "GET" => {
                            let g = kv.lock().await;
                            match g.get(&args[1]) {
                                Some(v) => {
                                    let _ =
                                        w.write_all(format!("${}\r\n", v.len()).as_bytes()).await;
                                    let _ = w.write_all(v).await;
                                    let _ = w.write_all(b"\r\n").await;
                                }
                                None => {
                                    let _ = w
                                        .write_all(if resp3 { b"_\r\n" } else { b"$-1\r\n" })
                                        .await;
                                }
                            }
                        }
                        "DEL" => {
                            let mut g = kv.lock().await;
                            let mut n = 0i64;
                            for k in &args[1..] {
                                if g.remove(k).is_some() {
                                    n += 1;
                                }
                            }
                            let _ = w.write_all(format!(":{n}\r\n").as_bytes()).await;
                        }
                        "EXISTS" => {
                            let g = kv.lock().await;
                            let n = args[1..].iter().filter(|k| g.contains_key(*k)).count();
                            let _ = w.write_all(format!(":{n}\r\n").as_bytes()).await;
                        }
                        "EXPIRE" => {
                            let _ = w.write_all(b":1\r\n").await;
                        }
                        "INCR" => {
                            let mut g = kv.lock().await;
                            let cur = g
                                .get(&args[1])
                                .and_then(|b| std::str::from_utf8(b).ok())
                                .and_then(|s| s.parse::<i64>().ok())
                                .unwrap_or(0);
                            let next = cur + 1;
                            g.insert(args[1].clone(), next.to_string().into_bytes());
                            let _ = w.write_all(format!(":{next}\r\n").as_bytes()).await;
                        }
                        "MSET" => {
                            let mut g = kv.lock().await;
                            let mut i = 1;
                            while i + 1 < args.len() {
                                g.insert(args[i].clone(), args[i + 1].clone());
                                i += 2;
                            }
                            drop(g);
                            let _ = w.write_all(b"+OK\r\n").await;
                        }
                        "HSET" => {
                            let mut h = hashes.lock().await;
                            let e = h.entry(args[1].clone()).or_default();
                            e.push((args[2].clone(), args[3].clone()));
                            let _ = w.write_all(b":1\r\n").await;
                        }
                        "HGET" => {
                            let h = hashes.lock().await;
                            let found = h
                                .get(&args[1])
                                .and_then(|e| e.iter().rev().find(|(k, _)| *k == args[2]))
                                .map(|(_, v)| v.clone());
                            match found {
                                Some(v) => {
                                    let _ =
                                        w.write_all(format!("${}\r\n", v.len()).as_bytes()).await;
                                    let _ = w.write_all(&v).await;
                                    let _ = w.write_all(b"\r\n").await;
                                }
                                None => {
                                    let _ = w.write_all(b"_\r\n").await;
                                }
                            }
                        }
                        "HGETALL" => {
                            let h = hashes.lock().await;
                            let entries = h.get(&args[1]).cloned().unwrap_or_default();
                            let _ = w
                                .write_all(format!("%{}\r\n", entries.len()).as_bytes())
                                .await;
                            for (k, v) in entries {
                                let _ = w.write_all(format!("${}\r\n", k.len()).as_bytes()).await;
                                let _ = w.write_all(&k).await;
                                let _ = w.write_all(b"\r\n").await;
                                let _ = w.write_all(format!("${}\r\n", v.len()).as_bytes()).await;
                                let _ = w.write_all(&v).await;
                                let _ = w.write_all(b"\r\n").await;
                            }
                        }
                        "LPUSH" => {
                            let mut l = lists.lock().await;
                            let q = l.entry(args[1].clone()).or_default();
                            for item in &args[2..] {
                                q.push_front(item.clone());
                            }
                            let _ = w.write_all(format!(":{}\r\n", q.len()).as_bytes()).await;
                        }
                        "RPUSH" => {
                            let mut l = lists.lock().await;
                            let q = l.entry(args[1].clone()).or_default();
                            for item in &args[2..] {
                                q.push_back(item.clone());
                            }
                            let _ = w.write_all(format!(":{}\r\n", q.len()).as_bytes()).await;
                        }
                        "LPOP" => {
                            let mut l = lists.lock().await;
                            let val = l.get_mut(&args[1]).and_then(VecDeque::pop_front);
                            match val {
                                Some(v) => {
                                    let _ =
                                        w.write_all(format!("${}\r\n", v.len()).as_bytes()).await;
                                    let _ = w.write_all(&v).await;
                                    let _ = w.write_all(b"\r\n").await;
                                }
                                None => {
                                    let _ = w.write_all(b"_\r\n").await;
                                }
                            }
                        }
                        "RPOP" => {
                            let mut l = lists.lock().await;
                            let val = l.get_mut(&args[1]).and_then(VecDeque::pop_back);
                            match val {
                                Some(v) => {
                                    let _ =
                                        w.write_all(format!("${}\r\n", v.len()).as_bytes()).await;
                                    let _ = w.write_all(&v).await;
                                    let _ = w.write_all(b"\r\n").await;
                                }
                                None => {
                                    let _ = w.write_all(b"_\r\n").await;
                                }
                            }
                        }
                        "LRANGE" => {
                            let l = lists.lock().await;
                            let items: Vec<Vec<u8>> = l
                                .get(&args[1])
                                .map(|q| q.iter().cloned().collect())
                                .unwrap_or_default();
                            let _ = w
                                .write_all(format!("*{}\r\n", items.len()).as_bytes())
                                .await;
                            for it in items {
                                let _ = w.write_all(format!("${}\r\n", it.len()).as_bytes()).await;
                                let _ = w.write_all(&it).await;
                                let _ = w.write_all(b"\r\n").await;
                            }
                        }
                        "PUBLISH" => {
                            let n = pub_tx.receiver_count() as i64;
                            let _ = pub_tx.send((args[1].clone(), args[2].clone()));
                            let _ = w.write_all(format!(":{n}\r\n").as_bytes()).await;
                        }
                        "SUBSCRIBE" | "PSUBSCRIBE" => {
                            let pattern = cmd == "PSUBSCRIBE";
                            let mut rx = pub_tx.subscribe();
                            for (i, ch) in args[1..].iter().enumerate() {
                                let mut f = if pattern {
                                    b"*3\r\n$10\r\npsubscribe\r\n".to_vec()
                                } else {
                                    b"*3\r\n$9\r\nsubscribe\r\n".to_vec()
                                };
                                f.extend_from_slice(format!("${}\r\n", ch.len()).as_bytes());
                                f.extend_from_slice(ch);
                                f.extend_from_slice(format!("\r\n:{}\r\n", i + 1).as_bytes());
                                let _ = w.write_all(&f).await;
                            }
                            let _ = w.flush().await;
                            let chans: Vec<Vec<u8>> = args[1..].to_vec();
                            loop {
                                tokio::select! {
                                    Ok((ch, msg)) = rx.recv() => {
                                        let matched = if pattern {
                                            chans.iter().any(|pat| {
                                                let pat_s = String::from_utf8_lossy(pat);
                                                let ch_s = String::from_utf8_lossy(&ch);
                                                pat_s.strip_suffix('*').is_some_and(|pre| ch_s.starts_with(pre))
                                            })
                                        } else {
                                            chans.contains(&ch)
                                        };
                                        if matched {
                                            let mut f = Vec::new();
                                            if pattern {
                                                f.extend_from_slice(b">4\r\n$8\r\npmessage\r\n");
                                                let pat0 = &chans[0];
                                                f.extend_from_slice(format!("${}\r\n", pat0.len()).as_bytes());
                                                f.extend_from_slice(pat0);
                                                f.extend_from_slice(b"\r\n");
                                            } else {
                                                f.extend_from_slice(b">3\r\n$7\r\nmessage\r\n");
                                            }
                                            f.extend_from_slice(format!("${}\r\n", ch.len()).as_bytes());
                                            f.extend_from_slice(&ch);
                                            f.extend_from_slice(b"\r\n");
                                            f.extend_from_slice(format!("${}\r\n", msg.len()).as_bytes());
                                            f.extend_from_slice(&msg);
                                            f.extend_from_slice(b"\r\n");
                                            if w.write_all(&f).await.is_err() { break; }
                                            let _ = w.flush().await;
                                        }
                                    }
                                    c = read_redis_cmd(&mut reader) => {
                                        if c.is_none() { break; }
                                        let _ = w.write_all(b"*3\r\n$11\r\nunsubscribe\r\n$-1\r\n:0\r\n").await;
                                        let _ = w.flush().await;
                                        break;
                                    }
                                }
                            }
                            break;
                        }
                        _ => {
                            let _ = w.write_all(b"-ERR unknown command\r\n").await;
                        }
                    }
                    let _ = w.flush().await;
                }
            });
        }
    })
}

#[test]
fn redis_v8_end_to_end_and_input_validation() {
    let addr = start_mock_redis("s3cr3t-v8-redis");
    run_js(&format!(
        r#"
import {{ connect, RedisError }} from "vael:redis";

// Option validation: getter, unknown key, NaN, negative, SharedArrayBuffer
let threw = false;
try {{
    await connect({{ get host() {{ return "127.0.0.1"; }} }});
}} catch (e) {{
    threw = e instanceof TypeError;
}}
if (!threw) throw new Error("expected getter rejection");

threw = false;
try {{
    await connect({{ host: "127.0.0.1", bogusKey: 1 }});
}} catch (e) {{
    threw = e instanceof TypeError;
}}
if (!threw) throw new Error("expected unknown key rejection");

threw = false;
try {{
    await connect({{ host: "127.0.0.1", port: NaN }});
}} catch (e) {{
    threw = e instanceof RangeError;
}}
if (!threw) throw new Error("expected NaN port rejection");

threw = false;
try {{
    await connect({{ host: "127.0.0.1", port: -5 }});
}} catch (e) {{
    threw = e instanceof RangeError;
}}
if (!threw) throw new Error("expected negative port rejection");

// Auth failure redacts password and host
let authErr = null;
try {{
    await connect({{ host: "127.0.0.1", port: {port}, password: "wrong-v8-secret-pw" }});
}} catch (e) {{
    authErr = e;
}}
if (!(authErr instanceof RedisError)) throw new Error("expected RedisError on bad auth");
if (authErr.message.includes("wrong-v8-secret-pw") || authErr.message.includes("127.0.0.1")) {{
    throw new Error("auth error leaked secret or host");
}}

const client = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: "default",
    password: "s3cr3t-v8-redis",
    db: 1,
}});

// SharedArrayBuffer rejected
const sab = new SharedArrayBuffer(4);
const sabView = new Uint8Array(sab);
let sabRejected = false;
try {{
    await client.set("sab-key", sabView);
}} catch (e) {{
    sabRejected = e instanceof TypeError;
}}
if (!sabRejected) throw new Error("expected SharedArrayBuffer rejection");

if (await client.ping() !== "PONG") throw new Error("ping failed");
if (await client.set("greeting", "hello", {{ ex: 60, nx: true }}) !== "OK") throw new Error("set failed");
if (await client.get("greeting") !== "hello") throw new Error("get failed");
if (await client.exists("greeting") !== 1) throw new Error("exists failed");
if (await client.expire("greeting", 30) !== 1) throw new Error("expire failed");
if (await client.incr("cnt") !== 1) throw new Error("incr failed");
if (await client.hset("hash", "f1", "v1") !== 1) throw new Error("hset failed");
if (await client.hget("hash", "f1") !== "v1") throw new Error("hget failed");
const hall = await client.hgetall("hash");
if (hall.f1 !== "v1") throw new Error("hgetall failed");

await client.lpush("list", "b", "a");
await client.rpush("list", "c");
const items = await client.lrange("list", 0, -1);
if (items.length !== 3) throw new Error("lrange failed");
if (await client.lpop("list") !== "a") throw new Error("lpop failed");
if (await client.rpop("list") !== "c") throw new Error("rpop failed");
if (await client.del("greeting") !== 1) throw new Error("del failed");

const pipe = await client.pipeline([["INCR", "cnt"], ["PING"]]);
if (pipe[0] !== 2 || pipe[1] !== "PONG") throw new Error("pipeline failed");

const received = [];
let resolvePubSub;
const pubSubDone = new Promise((r) => {{ resolvePubSub = r; }});
const sub = await client.subscribe("events", (msg, ch) => {{
    received.push({{ msg, ch }});
    resolvePubSub();
}});
await client.publish("events", "hi-from-v8");
await pubSubDone;
if (received.length !== 1 || received[0].msg !== "hi-from-v8" || received[0].ch !== "events") {{
    throw new Error("pubsub failed");
}}
await sub.unsubscribe();
await sub.close();
await client[Symbol.asyncDispose]();
"#,
        port = addr.port()
    ));
}

// ---------------------------------------------------------------------------
// NATS V8 end-to-end
// ---------------------------------------------------------------------------
fn start_mock_nats(expected_token: &'static str) -> SocketAddr {
    spawn_broker_thread(move |ready| async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _ = ready.send(addr);

        #[derive(Clone)]
        struct Sub {
            subj: String,
            sid: String,
            tx: mpsc::UnboundedSender<Vec<u8>>,
        }
        let subs: Arc<Mutex<Vec<Sub>>> = Arc::new(Mutex::new(Vec::new()));
        let js_streams: Arc<Mutex<HashMap<String, Vec<Vec<u8>>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let mut cid = 0usize;
        while let Ok((sock, _)) = listener.accept().await {
            cid += 1;
            let my_id = cid;
            let subs = subs.clone();
            let js_streams = js_streams.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut reader = BufReader::new(r);
                let _ = w
                    .write_all(b"INFO {\"server_id\":\"MOCK\",\"headers\":true,\"tls_required\":false}\r\n")
                    .await;
                let _ = w.flush().await;
                let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
                let wt = tokio::spawn(async move {
                    while let Some(buf) = out_rx.recv().await {
                        if w.write_all(&buf).await.is_err() {
                            break;
                        }
                        let _ = w.flush().await;
                    }
                });
                let mut authed = false;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        break;
                    }
                    let line = line.trim_end_matches(['\r', '\n']);
                    if let Some(j) = line.strip_prefix("CONNECT ") {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(j)
                            && v.get("auth_token").and_then(|x| x.as_str()) == Some(expected_token)
                        {
                            authed = true;
                        } else {
                            let _ = out_tx.send(b"-ERR 'Authorization Violation'\r\n".to_vec());
                            break;
                        }
                    } else if line == "PING" {
                        if !authed {
                            let _ = out_tx.send(b"-ERR 'Authorization Violation'\r\n".to_vec());
                            break;
                        }
                        let _ = out_tx.send(b"PONG\r\n".to_vec());
                    } else if let Some(rest) = line.strip_prefix("SUB ") {
                        let p: Vec<&str> = rest.split_ascii_whitespace().collect();
                        let (subj, sid) = match p.as_slice() {
                            [s, id] => (*s, *id),
                            [s, _, id] => (*s, *id),
                            _ => continue,
                        };
                        subs.lock().await.push(Sub {
                            subj: subj.to_owned(),
                            sid: format!("{my_id}:{sid}"),
                            tx: out_tx.clone(),
                        });
                    } else if let Some(rest) = line.strip_prefix("UNSUB ") {
                        let mut parts = rest.split_ascii_whitespace();
                        let sid = parts.next().unwrap_or("");
                        if parts.next().is_none() {
                            let full = format!("{my_id}:{sid}");
                            subs.lock().await.retain(|s| s.sid != full);
                        }
                    } else if let Some(rest) = line.strip_prefix("PUB ") {
                        let p: Vec<&str> = rest.split_ascii_whitespace().collect();
                        let (subj, rep, len) = match p.as_slice() {
                            [s, l] => (*s, None, l.parse::<usize>().unwrap_or(0)),
                            [s, r, l] => (*s, Some(*r), l.parse::<usize>().unwrap_or(0)),
                            _ => continue,
                        };
                        let mut payload = vec![0u8; len];
                        if reader.read_exact(&mut payload).await.is_err() {
                            break;
                        }
                        let mut crlf = [0u8; 2];
                        let _ = reader.read_exact(&mut crlf).await;
                        if let Some(stream) = subj.strip_prefix("$JS.API.STREAM.CREATE.") {
                            js_streams
                                .lock()
                                .await
                                .entry(stream.to_owned())
                                .or_default();
                            if let Some(r) = rep {
                                send_nats(
                                    &subs,
                                    r,
                                    None,
                                    format!("{{\"config\":{{\"name\":\"{stream}\"}}}}").as_bytes(),
                                )
                                .await;
                            }
                        } else if let Some(stream) = subj.strip_prefix("$JS.API.STREAM.INFO.") {
                            if let Some(r) = rep {
                                let n = js_streams
                                    .lock()
                                    .await
                                    .get(stream)
                                    .map(Vec::len)
                                    .unwrap_or(0);
                                send_nats(
                                    &subs,
                                    r,
                                    None,
                                    format!("{{\"state\":{{\"messages\":{n}}}}}").as_bytes(),
                                )
                                .await;
                            }
                        } else if let Some(stream) = subj.strip_prefix("$JS.API.STREAM.DELETE.") {
                            js_streams.lock().await.remove(stream);
                            if let Some(r) = rep {
                                send_nats(&subs, r, None, b"{\"success\":true}").await;
                            }
                        } else if subj.starts_with("$JS.API.CONSUMER.DELETE.") {
                            if let Some(r) = rep {
                                send_nats(&subs, r, None, b"{\"success\":true}").await;
                            }
                        } else if let Some(stream) = subj.strip_prefix("$JS.API.STREAM.MSG.GET.") {
                            let _ = stream;
                            if let Some(r) = rep {
                                send_nats(
                                    &subs,
                                    r,
                                    None,
                                    b"{\"message\":{\"header\":{},\"data\":\"\"}}",
                                )
                                .await;
                            }
                        } else if subj.starts_with("$JS.API.CONSUMER.CREATE.") {
                            if let Some(r) = rep {
                                send_nats(&subs, r, None, b"{\"name\":\"c1\"}").await;
                            }
                        } else if let Some(rest) = subj.strip_prefix("$JS.API.CONSUMER.MSG.NEXT.") {
                            let stream = rest.split('.').next().unwrap_or("");
                            if let Some(r) = rep {
                                let present = js_streams.lock().await.contains_key(stream);
                                if !present {
                                    // HMSG with 404 status frame.
                                    let guard = subs.lock().await;
                                    for sub in guard.iter() {
                                        if nats_match(&sub.subj, r) {
                                            let wsid = sub
                                                .sid
                                                .split_once(':')
                                                .map(|(_, x)| x)
                                                .unwrap_or(&sub.sid);
                                            let hdr = b"NATS/1.0 404 No Messages\r\n\r\n";
                                            let line = format!(
                                                "HMSG {r} {wsid} {} {}\r\n",
                                                hdr.len(),
                                                hdr.len()
                                            );
                                            let mut f = line.into_bytes();
                                            f.extend_from_slice(hdr);
                                            f.extend_from_slice(b"\r\n");
                                            let _ = sub.tx.send(f);
                                        }
                                    }
                                } else {
                                    let mut m = js_streams.lock().await;
                                    let q = m.get_mut(stream).unwrap();
                                    if !q.is_empty() {
                                        let item = q.remove(0);
                                        send_nats(&subs, r, Some("$JS.ACK.S"), &item).await;
                                    }
                                }
                            }
                        } else if subj == "js.orders"
                            && let Some(r) = rep
                        {
                            let mut m = js_streams.lock().await;
                            let q = m.entry("ORDERS".to_owned()).or_default();
                            q.push(payload);
                            let seq = q.len();
                            send_nats(
                                &subs,
                                r,
                                None,
                                format!(
                                    "{{\"stream\":\"ORDERS\",\"seq\":{seq},\"duplicate\":false}}"
                                )
                                .as_bytes(),
                            )
                            .await;
                        } else {
                            send_nats(&subs, subj, rep, &payload).await;
                        }
                    } else if let Some(rest) = line.strip_prefix("HPUB ") {
                        let p: Vec<&str> = rest.split_ascii_whitespace().collect();
                        let (subj, rep, hlen, tlen) = match p.as_slice() {
                            [s, h, t] => (
                                *s,
                                None,
                                h.parse::<usize>().unwrap_or(0),
                                t.parse::<usize>().unwrap_or(0),
                            ),
                            [s, r, h, t] => (
                                *s,
                                Some(*r),
                                h.parse::<usize>().unwrap_or(0),
                                t.parse::<usize>().unwrap_or(0),
                            ),
                            _ => continue,
                        };
                        let mut buf = vec![0u8; tlen];
                        if reader.read_exact(&mut buf).await.is_err() {
                            break;
                        }
                        let mut crlf = [0u8; 2];
                        let _ = reader.read_exact(&mut crlf).await;
                        let guard = subs.lock().await;
                        for sub in guard.iter() {
                            if nats_match(&sub.subj, subj) {
                                let wsid =
                                    sub.sid.split_once(':').map(|(_, s)| s).unwrap_or(&sub.sid);
                                let l = match rep {
                                    Some(r) => format!("HMSG {subj} {wsid} {r} {hlen} {tlen}\r\n"),
                                    None => format!("HMSG {subj} {wsid} {hlen} {tlen}\r\n"),
                                };
                                let mut f = l.into_bytes();
                                f.extend_from_slice(&buf);
                                f.extend_from_slice(b"\r\n");
                                let _ = sub.tx.send(f);
                            }
                        }
                    }
                }
                drop(out_tx);
                let _ = wt.await;
            });
        }

        async fn send_nats(
            subs: &Arc<Mutex<Vec<Sub>>>,
            subj: &str,
            rep: Option<&str>,
            payload: &[u8],
        ) {
            let guard = subs.lock().await;
            for sub in guard.iter() {
                if nats_match(&sub.subj, subj) {
                    let wsid = sub.sid.split_once(':').map(|(_, s)| s).unwrap_or(&sub.sid);
                    let l = match rep {
                        Some(r) => format!("MSG {subj} {wsid} {r} {}\r\n", payload.len()),
                        None => format!("MSG {subj} {wsid} {}\r\n", payload.len()),
                    };
                    let mut f = l.into_bytes();
                    f.extend_from_slice(payload);
                    f.extend_from_slice(b"\r\n");
                    let _ = sub.tx.send(f);
                }
            }
        }

        fn nats_match(pat: &str, subj: &str) -> bool {
            if pat == subj {
                return true;
            }
            let pp: Vec<&str> = pat.split('.').collect();
            let sp: Vec<&str> = subj.split('.').collect();
            pp.len() == sp.len() && pp.iter().zip(sp.iter()).all(|(a, b)| *a == "*" || a == b)
        }
    })
}

#[test]
fn nats_v8_end_to_end_and_jetstream() {
    let addr = start_mock_nats("nats-v8-tok");
    run_js(&format!(
        r#"
import {{ connect, NatsError }} from "vael:nats";

let authErr = null;
try {{
    await connect({{ host: "127.0.0.1", port: {port}, token: "wrong-nats-tok" }});
}} catch (e) {{
    authErr = e;
}}
if (!(authErr instanceof NatsError)) throw new Error("expected NatsError");
if (authErr.message.includes("wrong-nats-tok") || authErr.message.includes("127.0.0.1")) {{
    throw new Error("auth error leaked token or host");
}}

const nc = await connect({{ host: "127.0.0.1", port: {port}, token: "nats-v8-tok" }});
const sub = nc.subscribe("greet.*");
await nc.flush();
await nc.publish("greet.world", "hello-nats", {{ headers: {{ "X-Env": "test" }} }});

let got = null;
for await (const msg of sub) {{
    got = msg;
    break;
}}
if (!got || got.string() !== "hello-nats" || got.headers["X-Env"][0] !== "test") {{
    throw new Error("nats pub/sub headers mismatch gotType=" + typeof got + " subj=" + (got && got.subject) + " str=" + (got && got.string()) + " hdr=" + JSON.stringify(got && got.headers));
}}

const reqSub = nc.subscribe("rpc.echo");
await nc.flush();
(async () => {{
    const m = await reqSub.next();
    if (m) await m.respond("pong:" + m.string());
    await reqSub.unsubscribe();
}})();
const rep = await nc.request("rpc.echo", "ping");
if (rep.string() !== "pong:ping") throw new Error("nats request/reply failed");

const js = nc.jetstream();
await js.createStream({{ name: "ORDERS", subjects: ["js.*"] }});
const ack = await js.publish("js.orders", "order-v8");
if (ack.stream !== "ORDERS" || ack.seq !== 1) throw new Error("js publish failed");
const info = await js.streamInfo("ORDERS");
if (info.state.messages !== 1) throw new Error("js streamInfo failed");
await js.createConsumer("ORDERS", {{ durable_name: "c1" }});
const fetched = await js.fetch("ORDERS", "c1", {{ maxMessages: 1, expiresMs: 500 }});
if (fetched.length !== 1 || fetched[0].string() !== "order-v8") throw new Error("js fetch failed");
await fetched[0].ack();
const del = await js.deleteStream("ORDERS");
if (!del.success) throw new Error("js deleteStream failed");
await nc.close();
"#,
        port = addr.port()
    ));
}

// ---------------------------------------------------------------------------
// AMQP V8 end-to-end
// ---------------------------------------------------------------------------
fn start_mock_amqp(expected_pass: &'static str) -> SocketAddr {
    spawn_broker_thread(move |ready| async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _ = ready.send(addr);
        type QueueMap = Arc<Mutex<HashMap<String, VecDeque<(Vec<u8>, Vec<u8>)>>>>;
        let queues: QueueMap = Arc::new(Mutex::new(HashMap::new()));

        fn mp(cid: u16, mid: u16, body: &[u8]) -> Vec<u8> {
            let mut p = Vec::with_capacity(4 + body.len());
            p.extend_from_slice(&cid.to_be_bytes());
            p.extend_from_slice(&mid.to_be_bytes());
            p.extend_from_slice(body);
            p
        }
        fn ps(out: &mut Vec<u8>, s: &str) {
            out.push(s.len() as u8);
            out.extend_from_slice(s.as_bytes());
        }
        fn rs(buf: &[u8], pos: &mut usize) -> String {
            let l = buf[*pos] as usize;
            *pos += 1;
            let s = std::str::from_utf8(&buf[*pos..*pos + l])
                .unwrap()
                .to_owned();
            *pos += l;
            s
        }
        async fn wf(w: &mut tokio::net::TcpStream, f: &AmqpFrame) {
            let mut b = Vec::new();
            f.encode(&mut b).unwrap();
            let _ = w.write_all(&b).await;
            let _ = w.flush().await;
        }

        while let Ok((mut s, _)) = listener.accept().await {
            let queues = queues.clone();
            tokio::spawn(async move {
                let mut hdr = [0u8; 8];
                if s.read_exact(&mut hdr).await.is_err() || hdr != AMQP_PROTOCOL_HEADER {
                    return;
                }
                let mut start_b = vec![0, 9];
                encode_field_table(&[], &mut start_b).unwrap();
                start_b.extend_from_slice(&5u32.to_be_bytes());
                start_b.extend_from_slice(b"PLAIN");
                start_b.extend_from_slice(&5u32.to_be_bytes());
                start_b.extend_from_slice(b"en_US");
                wf(
                    &mut s,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: 0,
                        payload: mp(10, 10, &start_b),
                    },
                )
                .await;

                let ok = AmqpFrame::read_from(&mut s, 131_072).await.unwrap();
                let tlen = u32::from_be_bytes(ok.payload[4..8].try_into().unwrap()) as usize;
                let mut pos = 8 + tlen;
                let _ = rs(&ok.payload, &mut pos);
                let rlen =
                    u32::from_be_bytes(ok.payload[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 4;
                let sasl = &ok.payload[pos..pos + rlen];
                let parts: Vec<&[u8]> = sasl.split(|&b| b == 0).collect();
                if parts.get(2).copied().unwrap_or(&[]) != expected_pass.as_bytes() {
                    let mut cb = 403u16.to_be_bytes().to_vec();
                    ps(&mut cb, "ACCESS_REFUSED");
                    cb.extend_from_slice(&10u16.to_be_bytes());
                    cb.extend_from_slice(&11u16.to_be_bytes());
                    wf(
                        &mut s,
                        &AmqpFrame {
                            frame_type: FRAME_METHOD,
                            channel: 0,
                            payload: mp(10, 50, &cb),
                        },
                    )
                    .await;
                    let _ = AmqpFrame::read_from(&mut s, 131_072).await;
                    return;
                }
                let mut tb = Vec::new();
                tb.extend_from_slice(&2048u16.to_be_bytes());
                tb.extend_from_slice(&131_072u32.to_be_bytes());
                tb.extend_from_slice(&60u16.to_be_bytes());
                wf(
                    &mut s,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: 0,
                        payload: mp(10, 30, &tb),
                    },
                )
                .await;
                let _ = AmqpFrame::read_from(&mut s, 131_072).await.unwrap();
                let _ = AmqpFrame::read_from(&mut s, 131_072).await.unwrap();
                let mut ob = Vec::new();
                ps(&mut ob, "");
                wf(
                    &mut s,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: 0,
                        payload: mp(10, 41, &ob),
                    },
                )
                .await;

                type Pending = (String, String, Vec<u8>, usize, Vec<u8>, u16);
                let mut pending: Option<Pending> = None;
                let mut confirm_next: HashMap<u16, u64> = HashMap::new();
                let mut returning = false;
                let mut bindings: HashMap<String, String> = HashMap::new();
                let mut consumers: HashMap<String, String> = HashMap::new();
                let mut dtag = 1u64;

                while let Ok(f) = AmqpFrame::read_from(&mut s, 131_072).await {
                    if f.frame_type == FRAME_HEARTBEAT {
                        continue;
                    }
                    let ch = f.channel;
                    match f.frame_type {
                        FRAME_METHOD => {
                            let cid = u16::from_be_bytes([f.payload[0], f.payload[1]]);
                            let mid = u16::from_be_bytes([f.payload[2], f.payload[3]]);
                            match (cid, mid) {
                                (10, 50) => {
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: 0,
                                            payload: mp(10, 51, &[]),
                                        },
                                    )
                                    .await;
                                    break;
                                }
                                (20, 10) => {
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(20, 11, &[0, 0, 0, 0]),
                                        },
                                    )
                                    .await
                                }
                                (20, 40) => {
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(20, 41, &[]),
                                        },
                                    )
                                    .await
                                }
                                (40, 10) => {
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(40, 11, &[]),
                                        },
                                    )
                                    .await
                                }
                                (40, 20) => {
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(40, 21, &[]),
                                        },
                                    )
                                    .await
                                }
                                (50, 10) => {
                                    let mut pos = 6;
                                    let q = rs(&f.payload, &mut pos);
                                    let bits = if pos < f.payload.len() {
                                        f.payload[pos]
                                    } else {
                                        0
                                    };
                                    queues.lock().await.entry(q.clone()).or_default();
                                    if bits & 0x10 != 0 {
                                        // nowait: a real broker sends no reply.
                                    } else {
                                        let mut b = Vec::new();
                                        ps(&mut b, &q);
                                        b.extend_from_slice(&[0; 8]);
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: mp(50, 11, &b),
                                            },
                                        )
                                        .await;
                                    }
                                }
                                (50, 20) => {
                                    let mut pos = 6;
                                    let q = rs(&f.payload, &mut pos);
                                    let ex = rs(&f.payload, &mut pos);
                                    let rk = rs(&f.payload, &mut pos);
                                    bindings.insert(format!("{ex}:{rk}"), q);
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(50, 21, &[]),
                                        },
                                    )
                                    .await;
                                }
                                (50, 40) => {
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(50, 41, &[0, 0, 0, 0]),
                                        },
                                    )
                                    .await
                                }
                                (60, 10) => {
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(60, 11, &[]),
                                        },
                                    )
                                    .await
                                }
                                (85, 10) => {
                                    confirm_next.insert(ch, 0);
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(85, 11, &[]),
                                        },
                                    )
                                    .await;
                                }
                                (60, 40) => {
                                    let mut pos = 6;
                                    let ex = rs(&f.payload, &mut pos);
                                    let rk = rs(&f.payload, &mut pos);
                                    let bits = if pos < f.payload.len() {
                                        f.payload[pos]
                                    } else {
                                        0
                                    };
                                    returning = false;
                                    if bits & 1 != 0
                                        && !bindings.contains_key(&format!("{ex}:{rk}"))
                                    {
                                        returning = true;
                                        let mut rb = Vec::new();
                                        rb.extend_from_slice(&312u16.to_be_bytes());
                                        ps(&mut rb, "NO_ROUTE");
                                        ps(&mut rb, &ex);
                                        ps(&mut rb, &rk);
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: mp(60, 50, &rb),
                                            },
                                        )
                                        .await;
                                    }
                                    pending = Some((ex, rk, Vec::new(), 0, Vec::new(), ch));
                                }
                                (60, 70) => {
                                    let mut pos = 6;
                                    let q = rs(&f.payload, &mut pos);
                                    if let Some((hdr, body)) = queues
                                        .lock()
                                        .await
                                        .get_mut(&q)
                                        .and_then(VecDeque::pop_front)
                                    {
                                        dtag += 1;
                                        let mut b = dtag.to_be_bytes().to_vec();
                                        b.push(0);
                                        ps(&mut b, "");
                                        ps(&mut b, &q);
                                        b.extend_from_slice(&0u32.to_be_bytes());
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: mp(60, 71, &b),
                                            },
                                        )
                                        .await;
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_HEADER,
                                                channel: ch,
                                                payload: hdr,
                                            },
                                        )
                                        .await;
                                        if !body.is_empty() {
                                            wf(
                                                &mut s,
                                                &AmqpFrame {
                                                    frame_type: FRAME_BODY,
                                                    channel: ch,
                                                    payload: body,
                                                },
                                            )
                                            .await;
                                        }
                                    } else {
                                        let mut b = Vec::new();
                                        ps(&mut b, "");
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: mp(60, 72, &b),
                                            },
                                        )
                                        .await;
                                    }
                                }
                                (60, 20) => {
                                    let mut pos = 6;
                                    let q = rs(&f.payload, &mut pos);
                                    let tag = "ctag-v8".to_owned();
                                    consumers.insert(q, tag.clone());
                                    let mut b = Vec::new();
                                    ps(&mut b, &tag);
                                    wf(
                                        &mut s,
                                        &AmqpFrame {
                                            frame_type: FRAME_METHOD,
                                            channel: ch,
                                            payload: mp(60, 21, &b),
                                        },
                                    )
                                    .await;
                                }
                                (60, 30) => {
                                    let mut pos = 4;
                                    let tag = rs(&f.payload, &mut pos);
                                    let nowait = pos < f.payload.len() && f.payload[pos] != 0;
                                    if nowait {
                                        // No CancelOk for nowait cancels.
                                    } else {
                                        let mut b = Vec::new();
                                        ps(&mut b, &tag);
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: mp(60, 31, &b),
                                            },
                                        )
                                        .await;
                                    }
                                }
                                _ => {}
                            }
                        }
                        FRAME_HEADER => {
                            if let Some((ref ex, ref rk, ref mut hdr, ref mut exp, _, _)) = pending
                            {
                                *hdr = f.payload.clone();
                                *exp = u64::from_be_bytes(f.payload[4..12].try_into().unwrap())
                                    as usize;
                                if *exp == 0 {
                                    if !returning {
                                        let target = bindings
                                            .get(&format!("{ex}:{rk}"))
                                            .cloned()
                                            .unwrap_or_else(|| rk.clone());
                                        queues
                                            .lock()
                                            .await
                                            .entry(target)
                                            .or_default()
                                            .push_back((hdr.clone(), Vec::new()));
                                    }
                                    pending = None;
                                    let ack_tag = confirm_next.get_mut(&ch).map(|n| {
                                        *n += 1;
                                        *n
                                    });
                                    if let Some(t) = ack_tag {
                                        let mut ab = Vec::new();
                                        ab.extend_from_slice(&t.to_be_bytes());
                                        ab.push(0);
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: mp(60, 80, &ab),
                                            },
                                        )
                                        .await;
                                    }
                                }
                            }
                        }
                        FRAME_BODY => {
                            if let Some((ex, rk, hdr, exp, mut body, pch)) = pending.take() {
                                body.extend_from_slice(&f.payload);
                                if body.len() >= exp {
                                    let target = bindings
                                        .get(&format!("{ex}:{rk}"))
                                        .cloned()
                                        .unwrap_or_else(|| rk.clone());
                                    if returning {
                                        // Echo the content back after Basic.Return,
                                        // as a real broker does.
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_HEADER,
                                                channel: pch,
                                                payload: hdr.clone(),
                                            },
                                        )
                                        .await;
                                        if !body.is_empty() {
                                            wf(
                                                &mut s,
                                                &AmqpFrame {
                                                    frame_type: FRAME_BODY,
                                                    channel: pch,
                                                    payload: body.clone(),
                                                },
                                            )
                                            .await;
                                        }
                                    } else if let Some(tag) = consumers.get(&target).cloned() {
                                        dtag += 1;
                                        let mut db = Vec::new();
                                        ps(&mut db, &tag);
                                        db.extend_from_slice(&dtag.to_be_bytes());
                                        db.push(0);
                                        ps(&mut db, &ex);
                                        ps(&mut db, &rk);
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: ch,
                                                payload: mp(60, 60, &db),
                                            },
                                        )
                                        .await;
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_HEADER,
                                                channel: ch,
                                                payload: hdr,
                                            },
                                        )
                                        .await;
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_BODY,
                                                channel: ch,
                                                payload: body,
                                            },
                                        )
                                        .await;
                                    } else {
                                        queues
                                            .lock()
                                            .await
                                            .entry(target)
                                            .or_default()
                                            .push_back((hdr, body));
                                    }
                                    let ack_tag = confirm_next.get_mut(&pch).map(|n| {
                                        *n += 1;
                                        *n
                                    });
                                    if let Some(t) = ack_tag {
                                        let mut ab = Vec::new();
                                        ab.extend_from_slice(&t.to_be_bytes());
                                        ab.push(0);
                                        wf(
                                            &mut s,
                                            &AmqpFrame {
                                                frame_type: FRAME_METHOD,
                                                channel: pch,
                                                payload: mp(60, 80, &ab),
                                            },
                                        )
                                        .await;
                                    }
                                } else {
                                    pending = Some((ex, rk, hdr, exp, body, pch));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            });
        }
    })
}

#[test]
fn amqp_v8_end_to_end() {
    let addr = start_mock_amqp("amqp-v8-pw");
    run_js(&format!(
        r#"
import {{ connect, AmqpError }} from "vael:amqp";

let authErr = null;
try {{
    await connect({{ host: "127.0.0.1", port: {port}, username: "u", password: "wrong-amqp-v8-pw" }});
}} catch (e) {{
    authErr = e;
}}
if (!(authErr instanceof AmqpError)) throw new Error("expected AmqpError");
if (authErr.message.includes("wrong-amqp-v8-pw") || authErr.message.includes("127.0.0.1")) {{
    throw new Error("amqp error leaked secret or host");
}}

const conn = await connect({{
    host: "127.0.0.1",
    port: {port},
    vhost: "/",
    username: "u",
    password: "amqp-v8-pw",
}});
const ch = await conn.createChannel();
await ch.qos(5, false);
await ch.declareExchange("ev", "direct", {{ durable: true }});
const q = await ch.declareQueue("jobs", {{ durable: true }});
if (q.queue !== "jobs") throw new Error("declareQueue mismatch");
await ch.bindQueue("jobs", "ev", "job.run");

if (await ch.get("jobs") !== null) throw new Error("expected empty queue");

await ch.publish("ev", "job.run", "task-1", {{ contentType: "text/plain", headers: {{ "x-id": 1 }} }});
const got = await ch.get("jobs");
if (!got || String.fromCharCode(...got.content) !== "task-1" || got.properties.headers["x-id"] !== 1) {{
    throw new Error("amqp get mismatch");
}}
await ch.ack(got.deliveryTag);

const delivered = [];
let resolveConsume;
const consumeDone = new Promise((r) => {{ resolveConsume = r; }});
const tag = await ch.consume("jobs", (m) => {{
    delivered.push(String.fromCharCode(...m.content));
    resolveConsume();
}});
await ch.publish("ev", "job.run", "task-2");
await consumeDone;
if (delivered.length !== 1 || delivered[0] !== "task-2") throw new Error("amqp consume mismatch");
await ch.cancel(tag);

await ch.deleteQueue("jobs");
await ch.deleteExchange("ev");
await ch.close();
await conn.close();
"#,
        port = addr.port()
    ));
}

#[cfg(feature = "node-compat")]
#[test]
fn messaging_tls_fails_closed_for_untrusted_and_hostname_mismatch() {
    use rustls_pki_types::pem::PemObject;
    use tokio_rustls::TlsAcceptor;

    let cert = rcgen::generate_simple_self_signed(vec!["wrong.example.test".to_owned()])
        .expect("self-signed cert");
    let cert_der = cert.cert.der().clone();
    let key_der = rustls_pki_types::PrivateKeyDer::from_pem_slice(
        cert.signing_key.serialize_pem().as_bytes(),
    )
    .expect("private key");

    // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server_cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("tls versions")
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .expect("server tls config");
    let acceptor = TlsAcceptor::from(Arc::new(server_cfg));

    let addr = spawn_broker_thread(move |tx| async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let _ = tx.send(listener.local_addr().expect("addr"));
        while let Ok((stream, _)) = listener.accept().await {
            let acc = acceptor.clone();
            tokio::spawn(async move {
                let _ = acc.accept(stream).await;
            });
        }
    });

    run_js(&format!(
        r#"
import * as redis from "vael:redis";
import * as nats from "vael:nats";
import * as amqp from "vael:amqp";

async function expectTlsFail(fn, expectedName) {{
    let err = null;
    try {{
        await fn();
    }} catch (e) {{
        err = e;
    }}
    if (!err) throw new Error(expectedName + " succeeded unexpectedly without trusted TLS cert");
    if (err.name !== expectedName) throw new Error("expected " + expectedName + ", got " + err.name);
}}

await expectTlsFail(() => redis.connect({{ host: "localhost", port: {port}, tls: true, connectTimeoutMs: 2000 }}), "RedisError");
await expectTlsFail(() => nats.connect({{ host: "localhost", port: {port}, tls: true, connectTimeoutMs: 2000 }}), "NatsError");
await expectTlsFail(() => amqp.connect({{ host: "localhost", port: {port}, tls: true, connectTimeoutMs: 2000 }}), "AmqpError");
"#,
        port = addr.port()
    ));
}

#[test]
fn messaging_js_resource_cleanup_and_table_bounds() {
    let nats_addr = start_mock_nats("nats-bounds-tok");
    let redis_addr = start_mock_redis("pw-sub");
    let amqp_addr = start_mock_amqp("pw-amqp-bounds");
    run_js(&format!(
        r#"
import * as redis from "vael:redis";
import * as nats from "vael:nats";
import * as amqp from "vael:amqp";

// Redis: subscribe + close cycle > 128 times must not leak sub slots.
const rc = await redis.connect({{ host: "127.0.0.1", port: {redis_port}, password: "pw-sub" }});
for (let i = 0; i < 140; i++) {{
    const s = await rc.subscribe(["c." + i], () => {{}});
    await s.close();
}}
await rc.close();

// NATS: max: 1 auto-exhaustion > 256 times must release Rust sub RIDs.
const nc = await nats.connect({{ host: "127.0.0.1", port: {nats_port}, token: "nats-bounds-tok" }});
for (let i = 0; i < 270; i++) {{
    const sub = nc.subscribe("m." + i, {{ max: 1 }});
    await nc.flush();
    await nc.publish("m." + i, "ok");
    const m = await sub.next();
    if (!m) throw new Error("missing nats msg");
    const done = await sub.next();
    if (done !== null) throw new Error("expected null after max: 1");
}}
await nc.close();

// AMQP: > 4096 nested array elements must be rejected cleanly with RangeError.
const ac = await amqp.connect({{ host: "127.0.0.1", port: {amqp_port}, username: "u", password: "pw-amqp-bounds" }});
const ch = await ac.createChannel();
const huge = new Array(5000).fill(1);
let rangeErr = null;
try {{
    await ch.declareQueue("q-bounds", {{ arguments: {{ huge }} }});
}} catch (e) {{
    rangeErr = e;
}}
if (!(rangeErr instanceof RangeError)) {{
    throw new Error("expected RangeError for huge AMQP field table, got " + rangeErr);
}}
await ch.close();
await ac.close();
"#,
        redis_port = redis_addr.port(),
        nats_port = nats_addr.port(),
        amqp_port = amqp_addr.port(),
    ));
}

#[test]
fn redis_v8_hardening_regressions() {
    let addr = start_mock_redis("s3cr3t-v8-redis");
    run_js(&format!(
        r#"
import {{ connect, RedisError }} from "vael:redis";

const client = await connect({{
    host: "127.0.0.1",
    port: {port},
    username: "default",
    password: "s3cr3t-v8-redis",
}});

// Stateful + AUTH commands are rejected before touching the pool.
for (const bad of ["MULTI", "EXEC", "AUTH", "HELLO", "SELECT"]) {{
    let threw = false;
    try {{
        await client.command(bad, "1");
    }} catch (e) {{
        threw = e instanceof TypeError;
    }}
    if (!threw) throw new Error("expected TypeError for stateful " + bad);
}}

// transaction() runs MULTI/EXEC atomically on one pinned connection.
const tx = await client.transaction([["SET", "tk", "tv"], ["INCR", "tn"]]);
if (!tx || tx[0] !== "OK" || tx[1] !== 1) throw new Error("transaction EXEC reply mismatch");
if (await client.get("tk") !== "tv") throw new Error("transaction SET not visible");

// Cumulative argument byte budget (9 MiB x2 > 16 MiB frame).
const big = "x".repeat(9 * 1024 * 1024);
let rangeThrew = false;
try {{
    await client.command("SET", big, big);
}} catch (e) {{
    rangeThrew = e instanceof RangeError;
}}
if (!rangeThrew) throw new Error("expected RangeError for cumulative oversize command");

// Sparse pipeline tuple (hole) is rejected by own-descriptor array reads.
Array.prototype[0] = "PING";
let sparseThrew = false;
try {{
    await client.pipeline([new Array(1)]);
}} catch (e) {{
    sparseThrew = e instanceof TypeError || e instanceof RangeError;
}}
delete Array.prototype[0];
if (!sparseThrew) throw new Error("expected rejection for sparse pipeline tuple");

// Binary hash fields decode to a Map without lossy key collapse.
await client.hset("bin", new Uint8Array([255, 254]), "vbin");
const hall = await client.hgetall("bin");
if (!(hall instanceof Map)) throw new Error("binary hgetall must return a Map");
let foundBin = false;
for (const [k, v] of hall) {{
    if (k instanceof Uint8Array && k[0] === 255 && k[1] === 254 && v === "vbin") foundBin = true;
}}
if (!foundBin) throw new Error("binary hash field missing or corrupted in Map");

// Server-supplied __proto__ field stays an own property on a null-prototype object.
await client.hset("hp", "__proto__", "harmless");
const hp = await client.hgetall("hp");
if (Object.getPrototypeOf(hp) !== null) throw new Error("hgetall must be null-prototype");
if (hp["__proto__"] !== "harmless") throw new Error("__proto__ field value lost");
if (({{}}).polluted !== undefined) throw new Error("prototype polluted");

// A throwing onMessage terminates the subscription observably.
let calls = 0;
const boom = new Error("boom-handler");
const sub = await client.subscribe("evthrow", async () => {{
    calls++;
    throw boom;
}});
await client.publish("evthrow", "x");
let closedErr = null;
try {{
    await sub.closed;
}} catch (e) {{
    closedErr = e;
}}
if (closedErr !== boom) throw new Error("sub.closed must reject with the handler error");
if (sub.lastError !== boom) throw new Error("sub.lastError must record the handler error");
await client.publish("evthrow", "y");
if (calls !== 1) throw new Error("handler must not run after termination");

// unsubscribe() with a non-string argument is rejected, subscription survives.
let calls2 = 0;
let resolve2;
const done2 = new Promise((r) => {{ resolve2 = r; }});
const sub2 = await client.subscribe("evok", () => {{
    calls2++;
    resolve2();
}});
let unsubThrew = false;
try {{
    await sub2.unsubscribe({{}});
}} catch (e) {{
    unsubThrew = e instanceof TypeError;
}}
if (!unsubThrew) throw new Error("expected TypeError for unsubscribe({{}})");
await client.publish("evok", "hello");
await done2;
if (calls2 !== 1) throw new Error("subscription must survive invalid unsubscribe");
await sub2.close();

// URL connect form + aborted signal.
const c2 = await connect("redis://default:s3cr3t-v8-redis@127.0.0.1:{port}/1");
if (await c2.ping() !== "PONG") throw new Error("URL connect ping failed");
await c2.close();
const ac = new AbortController();
ac.abort();
let abortErr = null;
try {{
    await client.command("PING", [], {{ signal: ac.signal }});
}} catch (e) {{
    abortErr = e;
}}
if (!(abortErr instanceof RedisError) || abortErr.code !== "VAEL_REDIS_CLOSED") {{
    throw new Error("expected VAEL_REDIS_CLOSED for aborted signal");
}}
await client.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn nats_v8_hardening_regressions() {
    let addr = start_mock_nats("nats-v8-tok");
    run_js(&format!(
        r#"
import {{ connect, NatsError }} from "vael:nats";

// username/password aliases are accepted alongside user/pass/token.
const nc = await connect({{
    host: "127.0.0.1",
    port: {port},
    token: "nats-v8-tok",
    username: "alias-user",
    password: "alias-pass",
    commandTimeoutMs: 5000,
}});

// publish() rejects timeoutMs; request() rejects reply (split option bags).
let typeThrew = false;
try {{
    await nc.publish("s", "x", {{ timeoutMs: 100 }});
}} catch (e) {{
    typeThrew = e instanceof TypeError;
}}
if (!typeThrew) throw new Error("expected TypeError for publish timeoutMs");
typeThrew = false;
try {{
    await nc.request("s", "x", {{ reply: "y" }});
}} catch (e) {{
    typeThrew = e instanceof TypeError;
}}
if (!typeThrew) throw new Error("expected TypeError for request reply option");

// Header element accessor is rejected without growing past the cap.
const hostile = [];
Object.defineProperty(hostile, 0, {{
    get() {{
        return "v";
    }},
}});
let headerThrew = false;
try {{
    await nc.publish("s", "x", {{ headers: {{ H: hostile }} }});
}} catch (e) {{
    headerThrew = e instanceof TypeError;
}}
if (!headerThrew) throw new Error("expected TypeError for header accessor");
await nc.flush();

// JetStream fetch of a missing stream is NOT_FOUND, not an empty batch.
let notFound = null;
try {{
    await nc.jetstream().fetch("NOPE", "c1", {{ maxMessages: 1, expiresMs: 300 }});
}} catch (e) {{
    notFound = e;
}}
if (!(notFound instanceof NatsError) || notFound.code !== "VAEL_NATS_NOT_FOUND") {{
    throw new Error("expected VAEL_NATS_NOT_FOUND for missing stream fetch");
}}
const del = await nc.jetstream().deleteConsumer("ORDERS", "worker");
if (!del.success) throw new Error("deleteConsumer failed");
const gm = await nc.jetstream().getMsg("ORDERS", 1);
if (!gm || !gm.message) throw new Error("getMsg failed");

// Subscription [Symbol.asyncDispose] unsubscribes.
const sub = nc.subscribe("dispose.me");
await nc.flush();
await sub[Symbol.asyncDispose]();
const afterDispose = await sub.next();
if (afterDispose !== null) throw new Error("next() after dispose must be null");

if (nc.lastError() !== null) throw new Error("lastError must be null before close");
await nc.close();
await nc.closed();
"#,
        port = addr.port()
    ));
}

#[test]
fn amqp_v8_hardening_regressions() {
    let addr = start_mock_amqp("amqp-v8-pw");
    run_js(&format!(
        r#"
import {{ connect, AmqpError }} from "vael:amqp";

const conn = await connect({{
    host: "127.0.0.1",
    port: {port},
    vhost: "/",
    username: "u",
    password: "amqp-v8-pw",
}});
const ch = await conn.createChannel();
await ch.declareExchange("ev", "direct", {{ durable: true }});
await ch.declareQueue("jobs", {{ durable: true }});
await ch.bindQueue("jobs", "ev", "job.run");

// priority is an octet (0..=255) at runtime as documented.
await ch.publish("ev", "job.run", "prio-10", {{ priority: 10 }});
const got0 = await ch.get("jobs");
if (!got0 || got0.properties.priority !== 10) throw new Error("priority 10 must round-trip");
await ch.ack(got0.deliveryTag);

// noWait declare reports unknown fields as null instead of fabricating them.
const nw = await ch.declareQueue("nwq", {{ noWait: true }});
if (nw.queue !== null || nw.messageCount !== null || nw.consumerCount !== null) {{
    throw new Error("nowait declareQueue must return null fields");
}}

// mandatory unroutable publish is retained for takeReturns().
await ch.publish("", "no.such.queue", "lost", {{ mandatory: true }});
let rets = [];
for (let i = 0; i < 200 && rets.length === 0; i++) {{
    rets = await ch.takeReturns();
    if (rets.length === 0) await new Promise((r) => setTimeout(r, 10));
}}
if (rets.length !== 1 || !rets[0].returned || rets[0].replyCode !== 312) {{
    throw new Error("Basic.Return must be retained with replyCode 312");
}}
const retText = String.fromCharCode(...rets[0].content);
if (retText !== "lost") throw new Error("returned content mismatch: " + retText);

// Throwing handler: onError + consumerDone reject, registry slot is freed.
let onErrorErr = null;
const tag = await ch.consume("jobs", async (m) => {{
    throw new Error("amqp-boom");
}}, {{ onError: (e) => {{ onErrorErr = e; }} }});
await ch.publish("ev", "job.run", "task-x");
let doneErr = null;
try {{
    await ch.consumerDone(tag);
}} catch (e) {{
    doneErr = e;
}}
if (!doneErr || doneErr.message !== "amqp-boom") throw new Error("consumerDone must reject with handler error");
if (!onErrorErr || onErrorErr.message !== "amqp-boom") throw new Error("onError must receive handler error");

let resolve2;
const done2 = new Promise((r) => {{ resolve2 = r; }});
const got2 = [];
const tag2 = await ch.consume("jobs", (m) => {{
    got2.push(m);
    resolve2();
}});
await ch.publish("ev", "job.run", "task-y");
await done2;
if (got2.length !== 1) throw new Error("consumer slot must be reusable after handler throw");
await ch.cancel(tag2);

// Publisher confirms: confirmSelect + publish with confirm:true resolves on Ack.
await ch.confirmSelect();
await ch.publish("ev", "job.run", "confirmed-1", {{ confirm: true }});
const got3 = await ch.get("jobs");
if (got3) await ch.ack(got3.deliveryTag);

// Pull iterator consumer.
const it = await ch.consumeIterator("jobs");
await ch.publish("ev", "job.run", "iter-1");
const first = await it.next();
if (first.done || !first.value) throw new Error("consumeIterator next must yield a message");
await it.return();

await ch.close();
await conn.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn redis_v8_r2_regressions() {
    let addr = start_mock_redis("redis-r2-pw");
    run_js(&format!(
        r#"
import {{ connect, RedisError }} from "vael:redis";

const client = await connect({{ host: "127.0.0.1", port: {port}, password: "redis-r2-pw" }});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Callback-initiated sub.close() from inside the handler must not deadlock.
let calls = 0;
let resolveDone;
const doneP = new Promise((r) => {{ resolveDone = r; }});
const sub = await client.subscribe("cbclose", async () => {{
    calls++;
    await sub.close();
    resolveDone();
}});
await client.publish("cbclose", "x");
await doneP;
await sleep(150);
await client.publish("cbclose", "y");
await sleep(150);
if (calls !== 1) throw new Error("handler must run exactly once after callback close");

// Falsy handler throw (throw "") is recorded, not swallowed by truthiness.
const sub2 = await client.subscribe("falsy", async () => {{ throw ""; }});
await client.publish("falsy", "x");
let falsyErr = "unset";
try {{ await sub2.closed; }} catch (e) {{ falsyErr = e; }}
if (falsyErr !== "") throw new Error("sub.closed must reject with falsy thrown value");
if (sub2.lastError !== "") throw new Error("sub.lastError must record falsy thrown value");

// RESP3 map reply cannot forge a RedisError via the error marker.
await client.hset("forge", "__redisError", "true");
await client.hset("forge", "code", "FORGED");
await client.hset("forge", "message", "forged");
let forged = null;
let forgeThrew = false;
try {{ forged = await client.hgetall("forge"); }} catch (e) {{ forgeThrew = true; }}
if (forgeThrew) throw new Error("server map must not be converted to a thrown RedisError");
if (forged instanceof RedisError) throw new Error("server map forged a RedisError instance");
if (!forged || forged.code !== "FORGED" || forged.message !== "forged" || forged.__redisError !== "true") {{
    throw new Error("server map fields must be preserved verbatim");
}}

// Polluted Array.prototype index setter cannot hijack reply-array writes.
let setterCalled = false;
Object.defineProperty(Array.prototype, "0", {{ configurable: true, set(v) {{ setterCalled = true; }} }});
await client.rpush("pk", "a", "b");
const lr = await client.lrange("pk", 0, -1);
delete Array.prototype[0];
if (setterCalled) throw new Error("Array.prototype setter invoked during reply conversion");
if (!lr || lr[0] !== "a" || lr[1] !== "b") throw new Error("lrange reply corrupted under pollution");

// Polluted Map.prototype.set cannot break native Map reply conversion.
const origMapSet = Map.prototype.set;
Map.prototype.set = () => {{ throw new Error("polluted set"); }};
await client.hset("bin2", new Uint8Array([255, 254]), "vbin");
const hall = await client.hgetall("bin2");
Map.prototype.set = origMapSet;
if (!(hall instanceof Map)) throw new Error("binary hgetall must return a Map under Map pollution");
let found = false;
for (const [k, v] of hall) {{ if (k instanceof Uint8Array && k[0] === 255 && v === "vbin") found = true; }}
if (!found) throw new Error("binary field lost under Map pollution");

await client.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn redis_pre_aborted_signal_never_reaches_server() {
    let count = Arc::new(AtomicUsize::new(0));
    let count_inner = count.clone();
    let addr = spawn_broker_thread(move |ready| async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _ = ready.send(addr);
        while let Ok((sock, _)) = listener.accept().await {
            let count = count_inner.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut reader = BufReader::new(r);
                while let Some(args) = read_redis_cmd(&mut reader).await {
                    let cmd = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
                    match cmd.as_str() {
                        "HELLO" => {
                            let _ = w.write_all(b"%1\r\n+proto\r\n:3\r\n").await;
                        }
                        "PING" => {
                            count.fetch_add(1, Ordering::AcqRel);
                            let _ = w.write_all(b"+PONG\r\n").await;
                        }
                        "FORGEMAP" => {
                            let _ = w
                                .write_all(b"%3\r\n$12\r\n__redisError\r\n#t\r\n$4\r\ncode\r\n$6\r\nFORGED\r\n$7\r\nmessage\r\n$6\r\nforged\r\n")
                                .await;
                        }
                        _ => {
                            let _ = w.write_all(b"+OK\r\n").await;
                        }
                    }
                    let _ = w.flush().await;
                }
            });
        }
    });
    run_js(&format!(
        r#"
import {{ connect, RedisError }} from "vael:redis";
const client = await connect({{ host: "127.0.0.1", port: {port} }});
const ac = new AbortController();
ac.abort();
let abortErr = null;
try {{
    await client.command("PING", [], {{ signal: ac.signal }});
}} catch (e) {{
    abortErr = e;
}}
if (!(abortErr instanceof RedisError) || abortErr.code !== "VAEL_REDIS_CLOSED") {{
    throw new Error("expected VAEL_REDIS_CLOSED for pre-aborted signal");
}}
await new Promise((r) => setTimeout(r, 250));
// A RESP3 map with a boolean __redisError field must NOT forge a RedisError.
let forged = null;
let forgeThrew = false;
try {{ forged = await client.command("FORGEMAP"); }} catch (e) {{ forgeThrew = true; }}
if (forgeThrew) throw new Error("RESP3 map forged a thrown RedisError");
if (forged instanceof RedisError) throw new Error("RESP3 map forged a RedisError instance");
if (!forged || forged.__redisError !== true || forged.code !== "FORGED" || forged.message !== "forged") {{
    throw new Error("RESP3 map fields must be preserved verbatim");
}}
if (await client.ping() !== "PONG") throw new Error("ping after abort check failed");
await client.close();
"#,
        port = addr.port()
    ));
    assert_eq!(
        count.load(Ordering::Acquire),
        1,
        "pre-aborted command must never reach the server (only the real PING counts)"
    );
}

#[test]
fn nats_v8_r2_regressions() {
    let addr = start_mock_nats("nats-r2-tok");
    run_js(&format!(
        r#"
import {{ connect, NatsError }} from "vael:nats";
const nc = await connect({{ host: "127.0.0.1", port: {port}, token: "nats-r2-tok" }});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// onMessage throwing a falsy value still terminates observably.
const sub = await nc.consume("falsy", async () => {{ throw ""; }});
await nc.publish("falsy", "x");
let falsyErr = "unset";
try {{ await sub.closed; }} catch (e) {{ falsyErr = e; }}
if (falsyErr !== "") throw new Error("sub.closed must reject with falsy handler value");
if (sub.lastError !== "") throw new Error("sub.lastError must record falsy handler value");

// onMessage throwing an Error records it the same way.
const boom = new Error("nats-boom");
const sub2 = await nc.consume("boom", async () => {{ throw boom; }});
await nc.publish("boom", "x");
let got = null;
try {{ await sub2.closed; }} catch (e) {{ got = e; }}
if (got !== boom) throw new Error("sub.closed must reject with handler error");
if (sub2.lastError !== boom) throw new Error("sub.lastError must record handler error");
await nc.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn amqp_v8_r2_regressions() {
    let addr = start_mock_amqp("amqp-r2-pw");
    run_js(&format!(
        r#"
import {{ connect, AmqpError }} from "vael:amqp";
const conn = await connect({{
    host: "127.0.0.1", port: {port}, vhost: "/", username: "u", password: "amqp-r2-pw",
}});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Callback-initiated channel.close() from inside the handler must not deadlock.
const ch = await conn.createChannel();
await ch.declareQueue("cbq", {{ durable: true }});
let calls = 0;
let resolveDone;
const doneP = new Promise((r) => {{ resolveDone = r; }});
const tag = await ch.consume("cbq", async () => {{
    calls++;
    await ch.close();
    resolveDone();
}});
await ch.publish("", "cbq", "x");
await doneP;
await sleep(150);
if (calls !== 1) throw new Error("handler must run exactly once after callback channel close");

// Falsy handler throw + awaited onError.
const ch2 = await conn.createChannel();
await ch2.declareQueue("fq", {{ durable: true }});
let onErrorVal = "unset";
let onErrorDone = false;
const tag2 = await ch2.consume("fq", async () => {{ throw ""; }}, {{
    onError: async (e) => {{ await sleep(20); onErrorVal = e; onErrorDone = true; }},
}});
await ch2.publish("", "fq", "x");
let doneErr = "unset";
try {{ await ch2.consumerDone(tag2); }} catch (e) {{ doneErr = e; }}
if (doneErr !== "") throw new Error("consumerDone must reject with falsy handler value");
await sleep(100);
if (!onErrorDone || onErrorVal !== "") throw new Error("onError must be awaited with falsy handler value");

// consumeIterator is closed by channel.close(): next() ends cleanly.
const it = await ch2.consumeIterator("fq");
await ch2.publish("", "fq", "iter-x");
const first = await it.next();
if (first.done || !first.value) throw new Error("consumeIterator must yield a message");
await ch2.close();
const after = await it.next();
if (!after.done) throw new Error("consumeIterator must end after channel close");

// Polluted Map.prototype.set must not break consumer registration.
const origSet = Map.prototype.set;
Map.prototype.set = () => {{ throw new Error("polluted"); }};
const ch3 = await conn.createChannel();
await ch3.declareQueue("pq", {{ durable: true }});
let resolve3;
const done3 = new Promise((r) => {{ resolve3 = r; }});
const tag3 = await ch3.consume("pq", () => {{ resolve3(); }});
await ch3.publish("", "pq", "y");
await done3;
Map.prototype.set = origSet;
await ch3.cancel(tag3);
await ch3.close();
await conn.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn redis_v8_r4_hostile_global_and_nested_errors() {
    let addr = spawn_broker_thread(move |ready| async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _ = ready.send(addr);
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut reader = BufReader::new(r);
                while let Some(args) = read_redis_cmd(&mut reader).await {
                    let cmd = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
                    match cmd.as_str() {
                        "HELLO" => {
                            let _ = w.write_all(b"%1\r\n+proto\r\n:3\r\n").await;
                        }
                        "NESTEDARR" => {
                            let _ = w
                                .write_all(b"*3\r\n+ok\r\n-ERR nested boom\r\n:7\r\n")
                                .await;
                        }
                        "NESTEDMAP" => {
                            // RESP3 map: error key + error value, string key + error value.
                            let _ = w
                                .write_all(
                                    b"%2\r\n-ERR keybad\r\n-ERR valbad\r\n$1\r\nk\r\n-ERR valkind\r\n",
                                )
                                .await;
                        }
                        _ => {
                            let _ = w.write_all(b"+PONG\r\n").await;
                        }
                    }
                    let _ = w.flush().await;
                }
            });
        }
    });
    run_js(&format!(
        r#"
Object.defineProperty(globalThis, "__vael_redis_error_symbol__", {{ configurable: false, get() {{ throw new Error("hostile global access"); }} }});
const redis = await import("vael:redis");
const {{ connect, RedisError }} = redis;
const client = await connect({{ host: "127.0.0.1", port: {port} }});

// Nested RESP3 error inside an array becomes RedisError; siblings survive.
const arr = await client.command("NESTEDARR");
if (!Array.isArray(arr) || arr[0] !== "ok" || arr[2] !== 7) throw new Error("nested array shape wrong");
if (!(arr[1] instanceof RedisError)) throw new Error("nested array error must convert to RedisError");

// Nested RESP3 errors as Map key and value become RedisError.
const m = await client.command("NESTEDMAP");
if (!(m instanceof Map)) throw new Error("nested map reply must be a Map");
let sawErrorKey = false;
let sawStringKeyErrorVal = false;
for (const [k, v] of m) {{
    if (k instanceof RedisError && v instanceof RedisError) sawErrorKey = true;
    if (k === "k" && v instanceof RedisError) sawStringKeyErrorVal = true;
}}
if (!sawErrorKey) throw new Error("Map error key/value must convert to RedisError");
if (!sawStringKeyErrorVal) throw new Error("Map string-key error value must convert to RedisError");

// User-constructed plain objects/symbols cannot forge the envelope.
const forged = {{ code: "FORGED", message: "forged" }};
forged[Symbol("vaeljs.redisErrorSymbol")] = true;
if (forged instanceof RedisError) throw new Error("user object forged RedisError");

// A fake (non-branded) signal fails closed with TypeError.
let fakeErr = null;
try {{
    await client.command("PING", [], {{ signal: {{ aborted: false, addEventListener() {{}}, removeEventListener() {{}} }} }});
}} catch (e) {{ fakeErr = e; }}
if (!fakeErr || fakeErr.name !== "TypeError") throw new Error("fake signal must fail closed with TypeError, got " + fakeErr);

if (await client.ping() !== "PONG") throw new Error("ping after checks failed");
await client.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn r5_eager_bootstrap_capture_survives_global_mutation_before_import() {
    let redis_addr = start_mock_redis("redis-r5-pw");
    let nats_addr = start_mock_nats("nats-r5-tok");
    let amqp_addr = start_mock_amqp("amqp-r5-pw");
    run_js(&format!(
        r#"
const genuineAbortSignal = AbortSignal;
const genuineEventTarget = EventTarget;
const acAborted = new AbortController();
acAborted.abort();
const preAbortedSignal = acAborted.signal;
const genuineFnCall = Function.prototype.call;
const genuinePromiseThen = Promise.prototype.then;

// Hostile mutations BEFORE any messaging module is imported. If the
// facades captured lazily at first import, every check below breaks.
globalThis.AbortSignal = class ForgedAbortSignal {{}};
Object.defineProperty(genuineAbortSignal.prototype, "aborted", {{
    __proto__: null,
    configurable: true,
    get() {{ return false; }},
}});
genuineEventTarget.prototype.addEventListener = () => {{ throw new Error("forged addEventListener"); }};
genuineEventTarget.prototype.removeEventListener = () => {{ throw new Error("forged removeEventListener"); }};
Function.prototype.call = () => {{ throw new Error("forged Function.prototype.call"); }};
Promise.prototype.then = () => {{ throw new Error("forged Promise.prototype.then"); }};
Object.hasOwn = () => false;
Object.prototype.hasOwnProperty = () => false;
FinalizationRegistry.prototype.unregister = () => {{ throw new Error("forged unregister"); }};
Map.prototype[Symbol.iterator] = function () {{ throw new Error("forged Map iterator"); }};

const redisMod = await import("vael:redis");
const natsMod = await import("vael:nats");
const amqpMod = await import("vael:amqp");
const RedisError = redisMod.RedisError;

// Genuine pre-aborted signal still aborts redis.connect with signal,
// read through the bootstrap-captured aborted getter (the mutated
// prototype getter above would report `false`).
let abortErr = null;
try {{
    await redisMod.connect({{ host: "127.0.0.1", port: {redis_port}, password: "redis-r5-pw", signal: preAbortedSignal }});
}} catch (e) {{ abortErr = e; }}
if (!(abortErr instanceof RedisError) || abortErr.code !== "VAEL_REDIS_CLOSED") {{
    throw new Error("pre-aborted genuine signal must abort connect, got " + abortErr);
}}

// A forged plain-object signal (not an AbortSignal instance at all) is
// rejected with TypeError by the captured brand check.
const forgedSignal = {{ aborted: false, addEventListener() {{}}, removeEventListener() {{}} }};
let forgedErr = null;
try {{
    await redisMod.connect({{ host: "127.0.0.1", port: {redis_port}, password: "redis-r5-pw", signal: forgedSignal }});
}} catch (e) {{ forgedErr = e; }}
if (!forgedErr || forgedErr.name !== "TypeError") {{
    throw new Error("forged signal must be rejected with TypeError, got " + forgedErr);
}}

// The abort/forged checks above ran under FULL mutation (including
// Function.prototype.call and Promise.prototype.then). Restore those
// TWO for the host-op calls below: deno_core's async-op stubs
// internally dispatch via `.call` and chain op promises via `.then`
// (runtime infrastructure, not facade code), so no async host op can
// run under those two mutations. Every other mutation (AbortSignal
// ctor/getter, EventTarget methods, Object.hasOwn, hasOwnProperty,
// FinalizationRegistry.unregister, Map iterator) stays active for the
// connect/teardown checks that follow.
Function.prototype.call = genuineFnCall;
Promise.prototype.then = genuinePromiseThen;

// Genuine connect + ping succeed despite the mutated
// Promise.prototype.then (the facade's captured then is used for its
// internal promise chaining, never a live lookup).
const client = await redisMod.connect({{ host: "127.0.0.1", port: {redis_port}, password: "redis-r5-pw" }});
if (await client.ping() !== "PONG") throw new Error("ping must succeed under mutation");
await client.close();

// NATS teardown under mutation (FinalizationRegistry unregister is the
// bootstrap-captured raw function invoked via Reflect.apply).
const nc = await natsMod.connect({{ host: "127.0.0.1", port: {nats_port}, token: "nats-r5-tok" }});
await nc.publish("r5.capture", "x");
await nc.flush();
const nsub = nc.subscribe("r5.capture");
await nsub.unsubscribe();
await nc.close();

// AMQP import + full teardown under mutation.
const conn = await amqpMod.connect({{ host: "127.0.0.1", port: {amqp_port}, vhost: "/", username: "u", password: "amqp-r5-pw" }});
const ch = await conn.createChannel();
await ch.declareQueue("r5q", {{}});
await ch.close();
await conn.close();
"#,
        redis_port = redis_addr.port(),
        nats_port = nats_addr.port(),
        amqp_port = amqp_addr.port()
    ));
}

#[test]
fn r5_nats_unsubscribe_deadlock_and_concurrency() {
    let addr = start_mock_nats("nats-r5u-tok");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:nats";
const nc = await connect({{ host: "127.0.0.1", port: {port}, token: "nats-r5u-tok" }});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
function withTimeout(p, label) {{
    return Promise.race([p, new Promise((resolve, reject) => setTimeout(() => reject(new Error("timeout: " + label)), 4000))]);
}}

// (a) Async handler self-unsubscribing via handlerSub AFTER an await.
let calls = 0;
let resolveHandlerDone;
const handlerDone = new Promise((r) => {{ resolveHandlerDone = r; }});
const sub = await nc.consume("selfunsub", async (msg, handlerSub) => {{
    calls++;
    await sleep(30);
    await handlerSub.unsubscribe();
    resolveHandlerDone();
}});
await nc.publish("selfunsub", "x");
await withTimeout(handlerDone, "async handlerSub unsubscribe");
await withTimeout(sub.closed, "closed after handlerSub unsubscribe");
await nc.publish("selfunsub", "y");
await sleep(150);
if (calls !== 1) throw new Error("handlerSub unsubscribe must stop dispatch, calls=" + calls);

// Synchronous self-unsubscribe via the OUTER handle (inHandlerSync path).
let calls2 = 0;
const sub2 = await nc.consume("syncself", async () => {{
    calls2++;
    await sub2.unsubscribe();
}});
await nc.publish("syncself", "x");
await withTimeout(sub2.closed, "closed after sync outer unsubscribe");
await nc.publish("syncself", "y");
await sleep(150);
if (calls2 !== 1) throw new Error("sync outer unsubscribe must stop dispatch, calls2=" + calls2);

// (b)+(c) Handler throws; two concurrent external unsubscribe() calls
// BOTH wait for the in-flight handler and neither hangs the pump finally.
const boom = new Error("r5-boom");
let releaseGate;
const gate = new Promise((r) => {{ releaseGate = r; }});
const sub3 = await nc.consume("thrower", async () => {{
    await gate;
    throw boom;
}});
await nc.publish("thrower", "x");
await sleep(120);
const unsub1 = sub3.unsubscribe();
const unsub2 = sub3.unsubscribe();
releaseGate();
await withTimeout(Promise.all([unsub1, unsub2]), "concurrent external unsubscribes");
let closedErr = null;
try {{ await sub3.closed; }} catch (e) {{ closedErr = e; }}
if (closedErr !== boom) throw new Error("sub.closed must reject with handler error");
if (sub3.lastError !== boom) throw new Error("sub.lastError must record handler error");

// Plain handler throw: pump finally completes (no self-await deadlock).
const sub4 = await nc.consume("plainthrow", async () => {{ throw boom; }});
await nc.publish("plainthrow", "x");
let plainErr = null;
try {{
    await withTimeout(sub4.closed, "plain throw closed");
}} catch (e) {{ plainErr = e; }}
if (plainErr !== boom) throw new Error("plain handler throw must reject closed with boom, got " + plainErr);

await nc.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn r5_redis_proxy_before_read_and_max_command_args() {
    let addr = start_mock_redis("redis-r5max-pw");
    run_js(&format!(
        r#"
import {{ connect, RedisError }} from "vael:redis";
const client = await connect({{ host: "127.0.0.1", port: {port}, password: "redis-r5max-pw" }});
const MAX = 1048576;

// (a) Proxy array passed to command(): rejected WITHOUT invoking the
// "length" get trap.
let trapFired = false;
const prox = new Proxy([], {{
    get(target, key) {{
        if (key === "length") trapFired = true;
        return Reflect.get(target, key);
    }},
}});
let proxyErr = null;
try {{ await client.command(prox); }} catch (e) {{ proxyErr = e; }}
if (!proxyErr || proxyErr.name !== "TypeError") throw new Error("proxy command must throw TypeError, got " + proxyErr);
if (trapFired) throw new Error("proxy length trap must not fire for command(proxy)");

let argsTrapFired = false;
const proxArgs = new Proxy([], {{
    get(target, key) {{
        if (key === "length") argsTrapFired = true;
        return Reflect.get(target, key);
    }},
}});
let proxArgsErr = null;
try {{ await client.command("MGET", proxArgs); }} catch (e) {{ proxArgsErr = e; }}
if (!proxArgsErr || proxArgsErr.name !== "TypeError") throw new Error("proxy args must throw TypeError, got " + proxArgsErr);
if (argsTrapFired) throw new Error("proxy length trap must not fire for command(name, proxyArgs)");

// (b) command(name, args) counting the prepended name:
// args.length === MAX_COMMAND_ARGS means a total of MAX + 1 -> RangeError in JS.
const bigArgs = new Array(MAX);
for (let i = 0; i < MAX; i++) bigArgs[i] = "k";
let maxErr = null;
try {{ await client.command("MGET", bigArgs); }} catch (e) {{ maxErr = e; }}
if (!(maxErr instanceof RangeError) || !String(maxErr.message).includes("exceeds limit")) {{
    throw new Error("command(name, MAX args) must throw RangeError exceeds limit, got " + maxErr);
}}

// Array form at MAX + 1 elements is likewise rejected in JS.
const bigArrayForm = new Array(MAX + 1);
for (let i = 0; i <= MAX; i++) bigArrayForm[i] = "k";
bigArrayForm[0] = "MGET";
let maxErr2 = null;
try {{ await client.command(bigArrayForm); }} catch (e) {{ maxErr2 = e; }}
if (!(maxErr2 instanceof RangeError)) throw new Error("command(MAX+1 array) must throw RangeError, got " + maxErr2);

// Variadic/object helpers: mset with entries totaling MAX + 2 args
// (command name + 2 per entry) throws before any copying.
const manyPairs = {{}};
for (let i = 0; i < 524289; i++) manyPairs["k" + i] = "v";
let msetErr = null;
try {{ await client.mset(manyPairs); }} catch (e) {{ msetErr = e; }}
if (!(msetErr instanceof RangeError) || !String(msetErr.message).includes("exceeds limit")) {{
    throw new Error("mset over MAX must throw RangeError exceeds limit, got " + msetErr);
}}

// Object-form variadic helper (single-arg call, so the facade guard is
// reachable): hset entries total MAX + 2 with name+key -> our RangeError.
const manyFields = {{}};
for (let i = 0; i < 524288; i++) manyFields["f" + i] = "v";
let hsetErr = null;
try {{ await client.hset("h", manyFields); }} catch (e) {{ hsetErr = e; }}
if (!(hsetErr instanceof RangeError) || !String(hsetErr.message).includes("exceeds limit")) {{
    throw new Error("hset object over MAX must throw RangeError exceeds limit, got " + hsetErr);
}}

// Variadic helper at exactly MAX keys (total MAX + 1 with the name):
// the engine's own arg-count limit may preempt the facade guard, but
// the call must fail immediately in JS with a RangeError either way —
// never reach the server.
let delErr = null;
try {{
    await Reflect.apply(client.del, client, bigArgs);
}} catch (e) {{ delErr = e; }}
if (!(delErr instanceof RangeError)) {{
    throw new Error("del over MAX must throw RangeError, got " + delErr);
}}

if (await client.ping() !== "PONG") throw new Error("ping after limit checks failed");
await client.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn r6_redis_proxy_and_stateful_set_regressions() {
    // (a) hset/mset reject Proxy FIRST without firing traps, reject
    // >MAX keys pre-copy, and reject accessor values cleanly.
    // (b) Poisoned Set.prototype.add / Array iterator BEFORE import
    // must not defeat the stateful-command guard.
    let addr = start_mock_redis("redis-r6-pw");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:redis";
const client = await connect({{ host: "127.0.0.1", port: {port}, password: "redis-r6-pw" }});

let trapFired = false;
const prox = new Proxy({{}}, {{
    get(t, k) {{ trapFired = true; return Reflect.get(t, k); }},
    ownKeys(t) {{ trapFired = true; return Reflect.ownKeys(t); }},
    getOwnPropertyDescriptor(t, k) {{ trapFired = true; return Reflect.getOwnPropertyDescriptor(t, k); }},
}});
let err = null;
try {{ await client.hset("h", prox); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("hset(Proxy) must throw TypeError, got " + err);
if (trapFired) throw new Error("hset(Proxy) must not fire any Proxy trap");
trapFired = false;
err = null;
try {{ await client.mset(prox); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("mset(Proxy) must throw TypeError, got " + err);
if (trapFired) throw new Error("mset(Proxy) must not fire any Proxy trap");

const many = {{}};
for (let i = 0; i < 524289; i++) many["k" + i] = "v";
err = null;
try {{ await client.mset(many); }} catch (e) {{ err = e; }}
if (!(err instanceof RangeError)) throw new Error("mset over MAX keys must throw RangeError pre-copy, got " + err);

let getterFired = false;
const acc = {{}};
Object.defineProperty(acc, "good", {{ enumerable: true, configurable: true, get() {{ getterFired = true; return "v"; }} }});
err = null;
try {{ await client.mset(acc); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("mset accessor must throw TypeError, got " + err);
if (getterFired) throw new Error("mset accessor getter must never fire");

await client.hset("h2", {{ f: "v" }});
if (await client.hget("h2", "f") !== "v") throw new Error("valid object-form hset must work");
await client.mset({{ mk: "mv" }});
if (await client.get("mk") !== "mv") throw new Error("valid object-form mset must work");
await client.close();
"#,
        port = addr.port()
    ));
    run_js(&format!(
        r#"
// (b) Poison BEFORE dynamic import: Set.prototype.add is a no-op and
// Array.prototype[Symbol.iterator] throws. The facade captures the
// raw setAddFn at bootstrap and builds STATEFUL_CMDS empty +
// captured-add, so MULTI/SELECT stay blocked.
Set.prototype.add = function () {{ return this; }};
Array.prototype[Symbol.iterator] = function () {{ throw new Error("iterator poison"); }};
const redis = await import("vael:redis");
const client2 = await redis.connect({{ host: "127.0.0.1", port: {port}, password: "redis-r6-pw" }});
let serr = null;
try {{ await client2.command("MULTI"); }} catch (e) {{ serr = e; }}
if (!serr || serr.name !== "TypeError") throw new Error("MULTI must stay blocked under Set.prototype.add poison, got " + serr);
serr = null;
try {{ await client2.command("SELECT", "1"); }} catch (e) {{ serr = e; }}
if (!serr || serr.name !== "TypeError") throw new Error("SELECT must stay blocked under poison, got " + serr);
if (await client2.ping() !== "PONG") throw new Error("ping must work under poison");
await client2.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn r6_amqp_consume_onerror_strict_opts_regression() {
    // (c) consume() with onError + accessor `exclusive` must throw
    // TypeError (strict validation preserved), never silently drop
    // the accessor; likewise non-enumerable and symbol keys.
    let addr = start_mock_amqp("amqp-r6-pw");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:amqp";
const conn = await connect({{ host: "127.0.0.1", port: {port}, vhost: "/", username: "u", password: "amqp-r6-pw" }});
const ch = await conn.createChannel();
await ch.declareQueue("jobs", {{ durable: true }});

let getterFired = false;
const opts = {{ onError: () => {{}} }};
Object.defineProperty(opts, "exclusive", {{ enumerable: true, configurable: true, get() {{ getterFired = true; return true; }} }});
let err = null;
try {{ await ch.consume("jobs", () => {{}}, opts); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("accessor exclusive + onError must throw TypeError, got " + err);
if (getterFired) throw new Error("accessor exclusive getter must never fire");

const opts2 = {{ onError: () => {{}} }};
Object.defineProperty(opts2, "noAck", {{ value: true, enumerable: false, configurable: true }});
err = null;
try {{ await ch.consume("jobs", () => {{}}, opts2); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("non-enumerable opt + onError must throw TypeError, got " + err);

const opts3 = {{ onError: () => {{}} }};
opts3[Symbol("r6sym")] = 1;
err = null;
try {{ await ch.consume("jobs", () => {{}}, opts3); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("symbol opt key + onError must throw TypeError, got " + err);

const tag = await ch.consume("jobs", () => {{}}, {{ onError: () => {{}}, exclusive: false }});
await ch.cancel(tag);
await ch.close();
await conn.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn r6_nats_close_and_drain_from_handler_regressions() {
    // (d) nc.close()/nc.drain() awaited from inside an async
    // consume() handler (after an await) must complete without
    // deadlock; pump internals must not be discoverable on the sub.
    let addr = start_mock_nats("nats-r6-tok");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:nats";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
function withTimeout(p, label) {{
    return Promise.race([p, new Promise((resolve, reject) => setTimeout(() => reject(new Error("timeout: " + label)), 4000))]);
}}

const nc = await connect({{ host: "127.0.0.1", port: {port}, token: "nats-r6-tok" }});
let resolveDone;
const handlerDone = new Promise((r) => {{ resolveDone = r; }});
const sub = await nc.consume("r6close", async () => {{
    await Promise.resolve();
    await nc.close();
    resolveDone();
}});
await nc.publish("r6close", "x");
await withTimeout(handlerDone, "nc.close() from async consume handler");
await withTimeout(sub.closed, "sub.closed after nc.close from handler");

// Pump controls must not be discoverable on the frozen sub object.
const subKeys = Reflect.ownKeys(sub);
for (let ki = 0; ki < subKeys.length; ki++) {{
    const d = Object.getOwnPropertyDescriptor(sub, subKeys[ki]);
    const v = d && "value" in d ? d.value : undefined;
    if (v && (typeof v === "object" || typeof v === "function") && "clearPump" in v) {{
        throw new Error("pump internals must not be discoverable on the subscription object");
    }}
    if (v && (typeof v === "object" || typeof v === "function") && "setPump" in v) {{
        throw new Error("pump internals must not be discoverable (setPump) on the subscription object");
    }}
}}

const nc2 = await connect({{ host: "127.0.0.1", port: {port}, token: "nats-r6-tok" }});
let resolveDone2;
const handlerDone2 = new Promise((r) => {{ resolveDone2 = r; }});
const sub2 = await nc2.consume("r6drain", async () => {{
    await Promise.resolve();
    await nc2.drain();
    resolveDone2();
}});
await nc2.publish("r6drain", "y");
await withTimeout(handlerDone2, "nc.drain() from async consume handler");
await withTimeout(sub2.closed, "sub2.closed after nc.drain from handler");
"#,
        port = addr.port()
    ));
}

#[test]
fn r7_nats_plain_sub_closed_after_close_and_drain() {
    // Plain (no-pump) subscriptions: `sub.closed` must resolve after
    // `nc.close()` and after `nc.drain()`. Also exercises the
    // null-prototype jetstream handle under a poisoned `then`.
    let addr = start_mock_nats("nats-r7-tok");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:nats";
function withTimeout(p, label) {{
    return Promise.race([p, new Promise((resolve, reject) => setTimeout(() => reject(new Error("timeout: " + label)), 4000))]);
}}

const nc = await connect({{ host: "127.0.0.1", port: {port}, token: "nats-r7-tok" }});
const sub = nc.subscribe("r7.plain.close");
await nc.flush();

// JetStream handle is null-prototype: awaiting it cannot consult a
// poisoned Object.prototype.then.
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ throw new Error("then poison"); }} }});
let jsOk = false;
try {{
    const js = await nc.jetstream();
    jsOk = !!js && typeof js.publish === "function" && Object.getPrototypeOf(js) === null;
}} catch (e) {{ jsOk = false; }}
delete Object.prototype.then;
if (!jsOk) throw new Error("jetstream() must resolve cleanly under Object.prototype.then poison");

await nc.close();
await withTimeout(sub.closed, "plain sub.closed after nc.close()");

const nc2 = await connect({{ host: "127.0.0.1", port: {port}, token: "nats-r7-tok" }});
const sub2 = nc2.subscribe("r7.plain.drain");
await nc2.drain();
await withTimeout(sub2.closed, "plain sub.closed after nc.drain()");
"#,
        port = addr.port()
    ));
}

#[test]
fn r7_redis_plain_object_proto_and_preloop_limit() {
    // plainObjectFlatArgs: prototype-safe plain-object check (no
    // instanceof walk / Proxy-prototype trap) and total-count check
    // BEFORE any descriptor reads.
    let addr = start_mock_redis("redis-r7-pw");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:redis";
const client = await connect({{ host: "127.0.0.1", port: {port}, password: "redis-r7-pw" }});

let protoTrapFired = false;
let getTrapFired = false;
const evilProto = new Proxy({{}}, {{
    getPrototypeOf(t) {{ protoTrapFired = true; return Reflect.getPrototypeOf(t); }},
    get(t, k) {{ getTrapFired = true; return Reflect.get(t, k); }},
}});
const ppObj = Object.create(evilProto);
ppObj.f = "v";
protoTrapFired = false;
getTrapFired = false;
let err = null;
try {{ await client.mset(ppObj); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("mset(Proxy-prototype object) must throw TypeError, got " + err);
if (protoTrapFired) throw new Error("mset must not fire the Proxy getPrototypeOf trap");
if (getTrapFired) throw new Error("mset must not fire the Proxy get trap");

err = null;
try {{ await client.hset("h", ppObj); }} catch (e) {{ err = e; }}
if (!err) throw new Error("hset(Proxy-prototype object) must reject");
if (protoTrapFired) throw new Error("hset must not fire the Proxy getPrototypeOf trap");

err = null;
try {{ await client.mset(new Uint8Array([65, 66])); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("mset(Uint8Array) must throw TypeError, got " + err);

// Over-limit object whose first key is an accessor: the pre-loop
// count check must throw RangeError before any descriptor/getter.
let getterFired = false;
const accMany = {{}};
Object.defineProperty(accMany, "a0", {{ enumerable: true, configurable: true, get() {{ getterFired = true; return "v"; }} }});
for (let i = 1; i < 524289; i++) accMany["k" + i] = "v";
err = null;
try {{ await client.mset(accMany); }} catch (e) {{ err = e; }}
if (!(err instanceof RangeError)) throw new Error("mset over MAX with accessor first key must throw RangeError pre-loop, got " + err);
if (getterFired) throw new Error("accessor getter must never fire when the pre-loop limit rejects");

await client.hset("h2", {{ f: "v" }});
if (await client.hget("h2", "f") !== "v") throw new Error("valid object-form hset must work");
await client.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn r7_amqp_then_poison_null_proto_handles() {
    // connect / createChannel / consumeIterator return
    // null-prototype frozen handles, so a poisoned
    // Object.prototype.then (throwing getter) can never intercept
    // async resolution after native acquisition.
    let addr = start_mock_amqp("amqp-r7-pw");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:amqp";

let thenFired = false;
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ thenFired = true; throw new Error("then poison"); }} }});
let conn = null;
let ch = null;
let it = null;
let poisonErr = null;
try {{
    conn = await connect({{ host: "127.0.0.1", port: {port}, vhost: "/", username: "u", password: "amqp-r7-pw" }});
    ch = await conn.createChannel();
}} catch (e) {{ poisonErr = e; }}
delete Object.prototype.then;
if (poisonErr) throw new Error("connect/createChannel must resolve under Object.prototype.then poison, got " + poisonErr);
if (!conn) throw new Error("connect must resolve under Object.prototype.then poison");
if (!ch) throw new Error("createChannel must resolve under Object.prototype.then poison");
if (Object.getPrototypeOf(conn) !== null) throw new Error("connection handle must be null-prototype");
if (Object.getPrototypeOf(ch) !== null) throw new Error("channel handle must be null-prototype");
if (thenFired) throw new Error("Object.prototype.then getter must never fire for null-prototype handles");
await ch.declareQueue("r7q", {{ durable: true }});

// consumeIterator under poison (fresh channel, poison re-armed).
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ thenFired = true; throw new Error("then poison"); }} }});
thenFired = false;
try {{
    it = await ch.consumeIterator("r7q");
}} catch (e) {{ poisonErr = e; }}
delete Object.prototype.then;
if (poisonErr) throw new Error("consumeIterator must resolve under Object.prototype.then poison, got " + poisonErr);
if (!it) throw new Error("consumeIterator must return a handle under poison");
if (Object.getPrototypeOf(it) !== null) throw new Error("consumer iterator must be null-prototype");
if (thenFired) throw new Error("Object.prototype.then getter must never fire for null-prototype handles");

// Handles are fully usable afterwards (no leaked native state).
await ch.publish("", "r7q", "after-poison");

// R8.6: actually await it.next() WHILE the throwing
// Object.prototype.then getter is armed. The dequeue happens
// inside next(); a plain value/done result would inherit the
// poisoned `then`, reject the async next() promise, and lose the
// message. The null-prototype result must arrive intact.
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ thenFired = true; throw new Error("then poison"); }} }});
thenFired = false;
poisonErr = null;
let first = null;
try {{
    first = await it.next();
}} catch (e) {{ poisonErr = e; }}
delete Object.prototype.then;
if (poisonErr) throw new Error("consumeIterator next() must resolve under Object.prototype.then poison, got " + poisonErr);
if (thenFired) throw new Error("Object.prototype.then getter must never fire for iterator results");
if (!first || first.done || !first.value) throw new Error("iterator must yield its dequeued message under poison");
if (Object.getPrototypeOf(first) !== null) throw new Error("iterator value/done result must be null-prototype");

// The done:true result of return() is likewise null-prototype.
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ thenFired = true; throw new Error("then poison"); }} }});
thenFired = false;
poisonErr = null;
let ret = null;
try {{
    ret = await it.return();
}} catch (e) {{ poisonErr = e; }}
delete Object.prototype.then;
if (poisonErr) throw new Error("consumeIterator return() must resolve under Object.prototype.then poison, got " + poisonErr);
if (thenFired) throw new Error("Object.prototype.then getter must never fire for iterator results");
if (!ret || !ret.done) throw new Error("iterator return() must report done under poison");
if (Object.getPrototypeOf(ret) !== null) throw new Error("iterator value/done result must be null-prototype");
await ch.close();
await conn.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn r8_nats_then_poison_null_proto_iterator_results() {
    // R8.6 (NATS): every async-iterator `{value, done}` result —
    // subscription iterator and JetStream consume iterator, both
    // the value and done:true shapes — is null-prototype, so a
    // throwing Object.prototype.then getter can never intercept
    // or reject next() after a message was dequeued.
    let addr = start_mock_nats("nats-r8-tok");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:nats";

const nc = await connect({{ host: "127.0.0.1", port: {port}, token: "nats-r8-tok" }});
const sub = nc.subscribe("r8.iter.poison");
await nc.flush();
await nc.publish("r8.iter.poison", "hello-poison");
await nc.flush();
const it = sub[Symbol.asyncIterator]();

// JetStream stream/consumer/message for the NONEMPTY batch
// below: the mock broker replies to CONSUMER.MSG.NEXT for
// ORDERS/c1 with this queued message.
const js = nc.jetstream();
await js.createStream({{ name: "ORDERS", subjects: ["js.*"] }});
await js.publish("js.orders", "order-poison-r9");
await js.createConsumer("ORDERS", {{ durable_name: "c1" }});

// JetStream consume iterator with max: 0 settles done:true
// locally (no fetch), exercising that result shape.
const jsIt = nc.jetstream().consume("S", "C", {{ max: 0 }});

// Nonempty JetStream consume iterator: max: 1 fetches exactly
// the queued mock message (exercises fetchMessagesRaw).
const jsIt2 = js.consume("ORDERS", "c1", {{ max: 1 }});

let thenFired = false;
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ thenFired = true; throw new Error("then poison"); }} }});
let poisonErr = null;
let first = null;
try {{
    first = await it.next();
}} catch (e) {{ poisonErr = e; }}
delete Object.prototype.then;
if (poisonErr) throw new Error("NATS sub iterator next() must resolve under Object.prototype.then poison, got " + poisonErr);
if (thenFired) throw new Error("Object.prototype.then getter must never fire for NATS iterator results");
if (!first || first.done || !first.value) throw new Error("NATS sub iterator must yield its dequeued message under poison");
if (Object.getPrototypeOf(first) !== null) throw new Error("NATS iterator {{value,done}} result must be null-prototype");
if (first.value.string() !== "hello-poison") throw new Error("NATS iterator yielded wrong payload");

// Subscription iterator return(): done:true null-prototype.
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ thenFired = true; throw new Error("then poison"); }} }});
thenFired = false;
poisonErr = null;
let ret = null;
try {{
    ret = await it.return();
}} catch (e) {{ poisonErr = e; }}
delete Object.prototype.then;
if (poisonErr) throw new Error("NATS sub iterator return() must resolve under poison, got " + poisonErr);
if (thenFired) throw new Error("Object.prototype.then getter must never fire for NATS iterator results");
if (!ret || !ret.done) throw new Error("NATS sub iterator return() must report done under poison");
if (Object.getPrototypeOf(ret) !== null) throw new Error("NATS iterator {{value,done}} result must be null-prototype");

// JetStream consume iterator: done:true null-prototype.
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ thenFired = true; throw new Error("then poison"); }} }});
thenFired = false;
poisonErr = null;
let jsRes = null;
try {{
    jsRes = await jsIt.next();
}} catch (e) {{ poisonErr = e; }}
delete Object.prototype.then;
if (poisonErr) throw new Error("JetStream iterator next() must resolve under poison, got " + poisonErr);
if (thenFired) throw new Error("Object.prototype.then getter must never fire for JetStream iterator results");
if (!jsRes || !jsRes.done) throw new Error("JetStream iterator with max: 0 must report done");
if (Object.getPrototypeOf(jsRes) !== null) throw new Error("JetStream iterator {{value,done}} result must be null-prototype");

// JetStream consume iterator, NONEMPTY batch (R9): next() must
// fetch a real message (max: 1) while the throwing
// Object.prototype.then getter is active. The internal
// fetchMessagesRaw resolves null-prototype {{items}}, never an
// ordinary Array, so no then lookup can fire on the
// intermediate batch promise.
Object.defineProperty(Object.prototype, "then", {{ configurable: true, get() {{ thenFired = true; throw new Error("then poison"); }} }});
thenFired = false;
poisonErr = null;
let jsRes2 = null;
try {{
    jsRes2 = await jsIt2.next();
}} catch (e) {{ poisonErr = e; }}
delete Object.prototype.then;
if (poisonErr) throw new Error("JetStream iterator next() with nonempty batch must resolve under poison, got " + poisonErr);
if (thenFired) throw new Error("Object.prototype.then getter must never fire for JetStream iterator results");
if (!jsRes2 || jsRes2.done || !jsRes2.value) throw new Error("JetStream iterator with max: 1 must yield the fetched message under poison");
if (Object.getPrototypeOf(jsRes2) !== null) throw new Error("JetStream iterator {{value,done}} result must be null-prototype");
if (jsRes2.value.string() !== "order-poison-r9") throw new Error("JetStream iterator yielded wrong payload under poison");

await nc.close();
"#,
        port = addr.port()
    ));
}

#[test]
fn r7_amqp_copy_opts_custom_prototype_rejected() {
    // copyOptsWithout validates the source prototype is
    // Object.prototype or null before copying.
    let addr = start_mock_amqp("amqp-r7opts-pw");
    run_js(&format!(
        r#"
import {{ connect }} from "vael:amqp";
const conn = await connect({{ host: "127.0.0.1", port: {port}, vhost: "/", username: "u", password: "amqp-r7opts-pw" }});
const ch = await conn.createChannel();
await ch.declareQueue("jobs", {{ durable: true }});

const custom = Object.create({{ marker: 1 }});
custom.onError = () => {{}};
custom.exclusive = false;
let err = null;
try {{ await ch.consume("jobs", () => {{}}, custom); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("consume with custom-prototype opts (+onError) must throw TypeError plain object, got " + err);

const custom2 = Object.create({{ marker: 2 }});
custom2.exclusive = false;
err = null;
try {{ await ch.consume("jobs", () => {{}}, custom2); }} catch (e) {{ err = e; }}
if (!err || err.name !== "TypeError") throw new Error("consume with custom-prototype opts must throw TypeError plain object, got " + err);

const nullOpts = Object.create(null);
nullOpts.onError = () => {{}};
nullOpts.exclusive = false;
const tag = await ch.consume("jobs", () => {{}}, nullOpts);
await ch.cancel(tag);
await ch.close();
await conn.close();
"#,
        port = addr.port()
    ));
}
