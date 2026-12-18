//! Slowloris header and slow-body 408 timeout tests using the `test-support`
//! `op_vael_http_set_test_timeouts` hook.

use std::fs;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use vaeljs_core::Runtime;

fn read_response_allowing_peer_reset(stream: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err)
                if !buf.is_empty()
                    && matches!(
                        err.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::UnexpectedEof
                    ) =>
            {
                break;
            }
            Err(err) => panic!("read HTTP response failed: {err}"),
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn send_raw_http(addr: &str, raw_request: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect to live vael:http server");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    stream
        .write_all(raw_request.as_bytes())
        .expect("write HTTP request");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).expect("read HTTP response");
    String::from_utf8_lossy(&buf).into_owned()
}

fn spawn_test_server(
    js_template: &str,
) -> (tempfile::TempDir, String, std::thread::JoinHandle<()>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let ready_file = dir.path().join("server.addr");
    let entry = dir.path().join("server.js");
    let ready_lit = format!("{:?}", ready_file.to_str().unwrap());
    let js = js_template.replace("__READY_PATH__", &ready_lit);
    fs::write(&entry, js).expect("write test server script");

    let handle = std::thread::spawn(move || {
        let mut runtime = Runtime::new().expect("runtime");
        runtime.run_file(&entry).expect("test server run_file");
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let addr = loop {
        if let Ok(contents) = fs::read_to_string(&ready_file)
            && !contents.trim().is_empty()
        {
            break contents.trim().to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for test server ready"
        );
        std::thread::sleep(Duration::from_millis(10));
    };

    (dir, addr, handle)
}

#[test]
fn live_server_times_out_slowloris_partial_headers_and_slow_body_with_408() {
    let (_dir, addr, handle) = spawn_test_server(
        r#"
import { writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

const timeoutRes = globalThis.__vaelTestSupport.op_vael_http_set_test_timeouts(150, 150);
if (!timeoutRes || timeoutRes.ok !== true) {
    throw new Error("failed to configure test timeouts");
}

let server;
const mux = createRouter()
    .get("/ok", () => text("ok"))
    .post("/echo", async (req) => text(await req.text()))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });

server = serve({ host: "127.0.0.1", port: 0 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
    );

    // 1. Slowloris partial headers (never finishes \r\n\r\n) -> 408 Request Timeout.
    {
        let mut stream = TcpStream::connect(&addr).expect("connect slowloris header");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("read timeout");
        stream
            .write_all(b"GET /ok HTTP/1.1\r\nHost: local")
            .expect("write partial headers");
        stream.flush().expect("flush partial headers");

        let resp = read_response_allowing_peer_reset(&mut stream);
        assert!(
            resp.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
            "expected 408 for slowloris headers, got: {resp:?}"
        );
    }

    // 2. Slow trickle POST body (incomplete Content-Length) -> 408 Request Timeout.
    {
        let mut stream = TcpStream::connect(&addr).expect("connect slow trickle body");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("read timeout");
        stream
            .write_all(
                b"POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhello",
            )
            .expect("write partial body");
        stream.flush().expect("flush partial body");
        std::thread::sleep(Duration::from_millis(30));
        let _ = stream.write_all(b"!");
        let _ = stream.flush();

        let resp = read_response_allowing_peer_reset(&mut stream);
        assert!(
            resp.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
            "expected 408 for slow body, got: {resp:?}"
        );
    }

    // 3. Normal fast request still succeeds and server shuts down cleanly.
    let ok_resp = send_raw_http(
        &addr,
        "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(ok_resp.starts_with("HTTP/1.1 200 OK\r\n"), "{ok_resp}");
    assert!(ok_resp.ends_with("ok"), "{ok_resp}");

    let shut = send_raw_http(
        &addr,
        "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
    handle.join().expect("slowloris server exited cleanly");
}

#[cfg(unix)]
fn connect_tiny_recv_window(addr: &str) -> TcpStream {
    use std::os::fd::FromRawFd;

    let parsed: std::net::SocketAddr = addr.parse().expect("server addr");
    let std::net::SocketAddr::V4(v4) = parsed else {
        panic!("write-deadline test expects an IPv4 listener");
    };
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    assert!(
        fd >= 0,
        "socket failed: {}",
        std::io::Error::last_os_error()
    );
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            unsafe { libc::close(fd) };
            panic!("fcntl FD_CLOEXEC failed: {err}");
        }
    }
    let buf: libc::c_int = 1024;
    let rc = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVBUF,
            &buf as *const libc::c_int as *const libc::c_void,
            std::mem::size_of_val(&buf) as libc::socklen_t,
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        panic!("setsockopt SO_RCVBUF failed: {err}");
    }
    let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    sa.sin_family = libc::AF_INET as libc::sa_family_t;
    sa.sin_port = v4.port().to_be();
    sa.sin_addr = libc::in_addr {
        // `s_addr` is stored in network byte order; native bytes keep 127.0.0.1 intact.
        s_addr: u32::from_ne_bytes(v4.ip().octets()),
    };
    let rc = unsafe {
        libc::connect(
            fd,
            &sa as *const libc::sockaddr_in as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        panic!("connect failed: {err}");
    }
    unsafe { TcpStream::from_raw_fd(fd) }
}

#[test]
fn live_server_write_deadline_aborts_a_stalled_response() {
    let (_dir, addr, handle) = spawn_test_server(
        r#"
import { writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const payload = "y".repeat(4 * 1024 * 1024);
const mux = createRouter()
    .get("/big", () => text(payload))
    .get("/ok", () => text("ok"))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });

server = serve({ host: "127.0.0.1", port: 0, writeTimeoutMs: 400 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
    );

    #[cfg(unix)]
    {
        let mut stream = connect_tiny_recv_window(&addr);
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .expect("write timeout");
        stream
            .write_all(b"GET /big HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .expect("write stalled request");
        let started = Instant::now();
        // Let the server fill the socket send buffer and stall on poll_write
        // before this client begins draining the tiny receive window.
        std::thread::sleep(Duration::from_millis(800));
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("read timeout");
        let mut buf = [0_u8; 8192];
        let mut total = 0usize;
        let mut closed = false;
        while started.elapsed() < Duration::from_secs(2) {
            match stream.read(&mut buf) {
                Ok(0) => {
                    closed = true;
                    break;
                }
                Ok(n) => total += n,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::BrokenPipe
                            | ErrorKind::UnexpectedEof
                            | ErrorKind::TimedOut
                            | ErrorKind::WouldBlock
                    ) =>
                {
                    if matches!(
                        err.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::BrokenPipe
                            | ErrorKind::UnexpectedEof
                    ) {
                        closed = true;
                        break;
                    }
                }
                Err(err) => panic!("unexpected read error: {err}"),
            }
        }
        assert!(
            closed,
            "stalled response must be aborted by writeTimeoutMs (read {total} bytes)"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "write deadline took too long: {:?}",
            started.elapsed()
        );
    }

    let ok = send_raw_http(
        &addr,
        "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"), "{ok}");
    assert!(ok.ends_with("ok"), "{ok}");

    let shut = send_raw_http(
        &addr,
        "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
    handle.join().expect("write-deadline server exited cleanly");
}

#[test]
fn live_server_pipelined_writes_do_not_disarm_write_deadline() {
    let (_dir, addr, handle) = spawn_test_server(
        r#"
import { writeTextFile } from "vael:fs";
import { createRouter, serve, text } from "vael:http";

let server;
const payload = "y".repeat(4 * 1024 * 1024);
const mux = createRouter()
    .get("/big", () => text(payload))
    .get("/ok", () => text("ok"))
    .post("/shutdown", () => {
        Promise.resolve().then(() => server.close());
        return text("bye");
    });

server = serve({ host: "127.0.0.1", port: 0, writeTimeoutMs: 400 }, mux);
writeTextFile(__READY_PATH__, server.addr);
await server.finished;
"#,
    );

    #[cfg(unix)]
    {
        let payload_len = 4 * 1024 * 1024;
        let mut stream = connect_tiny_recv_window(&addr);
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .expect("write timeout");
        // One pipelined write: the second request's bytes arrive on the
        // socket while the first response is stalled. They must not disarm
        // the in-progress write deadline.
        stream
            .write_all(
                b"GET /big HTTP/1.1\r\nHost: localhost\r\n\r\n\
                  GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
            .expect("write pipelined requests");
        let started = Instant::now();
        std::thread::sleep(Duration::from_millis(900));
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("read timeout");
        let mut buf = [0_u8; 8192];
        let mut total = 0usize;
        let mut closed = false;
        while started.elapsed() < Duration::from_secs(3) {
            match stream.read(&mut buf) {
                Ok(0) => {
                    closed = true;
                    break;
                }
                Ok(n) => total += n,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::BrokenPipe
                            | ErrorKind::UnexpectedEof
                    ) =>
                {
                    closed = true;
                    break;
                }
                Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    continue;
                }
                Err(err) => panic!("unexpected read error: {err}"),
            }
        }
        assert!(
            closed,
            "pipelined input must not disarm the write deadline (read {total} bytes)"
        );
        assert!(
            total < payload_len,
            "stalled response must be aborted before the full payload drains (read {total} of {payload_len})"
        );
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "write deadline took too long: {:?}",
            started.elapsed()
        );
    }

    let ok = send_raw_http(
        &addr,
        "GET /ok HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"), "{ok}");
    assert!(ok.ends_with("ok"), "{ok}");

    let shut = send_raw_http(
        &addr,
        "POST /shutdown HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    assert!(shut.starts_with("HTTP/1.1 200 OK\r\n"), "{shut}");
    handle
        .join()
        .expect("pipelined write-deadline server exited cleanly");
}
