//! Bounded loopback HTTP/1.1 test collector for OTLP integration tests.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// One captured HTTP request.
#[derive(Clone, Debug)]
pub struct CapturedRequest {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl CapturedRequest {
    #[allow(dead_code)]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    #[allow(dead_code)]
    pub fn headers_all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect()
    }
}

/// One scripted response.
#[derive(Clone)]
pub struct ResponseSpec {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub stall: Option<Arc<(Mutex<bool>, Condvar)>>,
}

/// Handle to release a stalled scripted response.
pub struct Stall {
    state: Arc<(Mutex<bool>, Condvar)>,
}

impl Stall {
    pub fn release(&self) {
        let (lock, cv) = &*self.state;
        let mut released = lock.lock().unwrap_or_else(|e| e.into_inner());
        *released = true;
        cv.notify_all();
    }
}

impl ResponseSpec {
    pub fn new(status: u16, reason: &str, headers: &[(&str, &str)], body: &[u8]) -> Self {
        Self {
            status,
            reason: reason.to_owned(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body: body.to_vec(),
            stall: None,
        }
    }

    pub fn protobuf_ok() -> Self {
        Self::new(
            200,
            "OK",
            &[("Content-Type", "application/x-protobuf")],
            &[],
        )
    }

    pub fn json_ok() -> Self {
        Self::new(200, "OK", &[("Content-Type", "application/json")], b"{}")
    }

    pub fn with_stall(mut self) -> (Self, Stall) {
        let state = Arc::new((Mutex::new(false), Condvar::new()));
        self.stall = Some(Arc::clone(&state));
        (self, Stall { state })
    }
}

/// Loopback collector serving scripted responses and recording requests.
pub struct MockCollector {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    captured: Arc<(Mutex<Vec<CapturedRequest>>, Condvar)>,
}

impl MockCollector {
    #[allow(dead_code)]
    pub fn start(script: Vec<ResponseSpec>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind collector");
        let addr = listener.local_addr().expect("collector addr");
        let stop = Arc::new(AtomicBool::new(false));
        let captured = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        let stop_thread = Arc::clone(&stop);
        let captured_thread = Arc::clone(&captured);
        let join = thread::Builder::new()
            .name("otel-test-collector".to_owned())
            .spawn(move || {
                while !stop_thread.load(Ordering::Acquire) {
                    let Ok((stream, _peer)) = listener.accept() else {
                        break;
                    };
                    if stop_thread.load(Ordering::Acquire) {
                        break;
                    }
                    handle_connection(stream, &script, &captured_thread);
                }
            })
            .expect("spawn collector");
        Self {
            addr,
            stop,
            join: Some(join),
            captured,
        }
    }

    pub fn endpoint_base(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn endpoint_signal(&self, signal: &str) -> String {
        format!("{}/v1/{}", self.endpoint_base(), signal)
    }

    pub fn wait_for_requests(&self, count: usize, timeout: Duration) -> Vec<CapturedRequest> {
        let (lock, cv) = &*self.captured;
        let deadline = Instant::now() + timeout;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if guard.len() >= count {
                return guard.clone();
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return guard.clone();
            };
            let (next, _) = cv
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
        }
    }

    pub fn request_count(&self) -> usize {
        self.captured
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    #[allow(dead_code)]
    pub fn requests(&self) -> Vec<CapturedRequest> {
        self.captured
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for MockCollector {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.addr);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    script: &Arc<Mutex<VecDeque<ResponseSpec>>>,
    captured: &Arc<(Mutex<Vec<CapturedRequest>>, Condvar)>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    {
        let (lock, cv) = &**captured;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.push(request);
        cv.notify_all();
    }
    let response = script
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop_front()
        .unwrap_or_else(ResponseSpec::protobuf_ok);
    if let Some(stall) = &response.stall {
        let (lock, cv) = &**stall;
        let mut released = lock.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !*released {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, _) = cv
                .wait_timeout(released, remaining)
                .unwrap_or_else(|e| e.into_inner());
            released = next;
        }
    }
    let mut head = format!("HTTP/1.1 {} {}\r\n", response.status, response.reason);
    let mut has_content_length = false;
    let mut has_connection = false;
    for (name, value) in &response.headers {
        if name.eq_ignore_ascii_case("content-length") {
            has_content_length = true;
        }
        if name.eq_ignore_ascii_case("connection") {
            has_connection = true;
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if !has_content_length {
        head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
    }
    if !has_connection {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&response.body);
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn read_request(stream: &mut TcpStream) -> Option<CapturedRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            return None;
        }
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':')?;
        let name = name.trim().to_owned();
        let value = value.trim().to_owned();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.parse().ok()?;
        }
        headers.push((name, value));
    }
    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();
    while body.len() < content_length {
        let want = (content_length - body.len()).min(tmp.len());
        let n = stream.read(&mut tmp[..want]).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    if body.len() != content_length {
        return None;
    }
    Some(CapturedRequest {
        method,
        target,
        headers,
        body,
    })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}
