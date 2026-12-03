//! End-to-end V8 integration tests for `vael:redis`, `vael:nats`, and `vael:amqp`.
#![cfg(feature = "vael-messaging")]

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;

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
                while let Some(args) = read_redis_cmd(&mut reader).await {
                    let cmd = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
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
                        "SUBSCRIBE" => {
                            let mut rx = pub_tx.subscribe();
                            for (i, ch) in args[1..].iter().enumerate() {
                                let mut f = b"*3\r\n$9\r\nsubscribe\r\n".to_vec();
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
                                        if chans.contains(&ch) {
                                            let mut f = b">3\r\n$7\r\nmessage\r\n".to_vec();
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
                        } else if subj.starts_with("$JS.API.CONSUMER.CREATE.") {
                            if let Some(r) = rep {
                                send_nats(&subs, r, None, b"{\"name\":\"c1\"}").await;
                            }
                        } else if let Some(rest) = subj.strip_prefix("$JS.API.CONSUMER.MSG.NEXT.") {
                            let stream = rest.split('.').next().unwrap_or("");
                            if let Some(r) = rep {
                                let mut m = js_streams.lock().await;
                                let q = m.entry(stream.to_owned()).or_default();
                                if !q.is_empty() {
                                    let item = q.remove(0);
                                    send_nats(&subs, r, Some("$JS.ACK.S"), &item).await;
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
    throw new Error("nats pub/sub headers mismatch");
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

                type Pending = (String, String, Vec<u8>, usize, Vec<u8>);
                let mut pending: Option<Pending> = None;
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
                                    queues.lock().await.entry(q.clone()).or_default();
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
                                (60, 40) => {
                                    let mut pos = 6;
                                    let ex = rs(&f.payload, &mut pos);
                                    let rk = rs(&f.payload, &mut pos);
                                    pending = Some((ex, rk, Vec::new(), 0, Vec::new()));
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
                                _ => {}
                            }
                        }
                        FRAME_HEADER => {
                            if let Some((ref ex, ref rk, ref mut hdr, ref mut exp, _)) = pending {
                                *hdr = f.payload.clone();
                                *exp = u64::from_be_bytes(f.payload[4..12].try_into().unwrap())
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
                                        .push_back((hdr.clone(), Vec::new()));
                                    pending = None;
                                }
                            }
                        }
                        FRAME_BODY => {
                            if let Some((ex, rk, hdr, exp, mut body)) = pending.take() {
                                body.extend_from_slice(&f.payload);
                                if body.len() >= exp {
                                    let target = bindings
                                        .get(&format!("{ex}:{rk}"))
                                        .cloned()
                                        .unwrap_or_else(|| rk.clone());
                                    if let Some(tag) = consumers.get(&target).cloned() {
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
                                } else {
                                    pending = Some((ex, rk, hdr, exp, body));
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
