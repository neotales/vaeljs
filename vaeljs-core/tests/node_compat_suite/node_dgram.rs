use std::{sync::mpsc, thread, time::Duration};

use vaeljs_core::Runtime;

const FIXTURE: &str = include_str!("../../../tests/js/fixtures/node_dgram_loopback.mjs");

fn run(test: &str) {
    let (done, completed) = mpsc::channel();
    let source = format!("{FIXTURE}\n{test}");
    thread::spawn(move || {
        let temp = tempfile::tempdir().expect("temp directory");
        let path = temp.path().join("udp.mjs");
        std::fs::write(&path, source).expect("write UDP fixture");
        let result = Runtime::new().and_then(|mut runtime| runtime.run_file(&path));
        let _ = done.send(result.map_err(|error| error.to_string()));
    });
    completed
        .recv_timeout(Duration::from_secs(10))
        .expect("UDP test did not finish within the host deadline")
        .unwrap_or_else(|error| panic!("{error}"));
}

#[test]
fn dgram_ipv4_and_lifecycle() {
    run(r#"await loopback("udp4", "127.0.0.1", "IPv4"); await lifecycle();"#);
}

#[test]
fn dgram_ready_sends() {
    run("await readySends();");
}

#[test]
fn dgram_callback_order_and_bind_getters() {
    run("await callbackOrder(); await bindGetters();");
}

#[test]
fn dgram_ipv6() {
    if std::net::UdpSocket::bind("[::1]:0").is_err() {
        eprintln!("IPv6 loopback unavailable");
        return;
    }
    run(r#"await loopback("udp6", "::1", "IPv6");"#);
}

#[test]
fn dgram_unref() {
    run(r#"
        const socket = createSocket("udp4");
        const listening = once(socket, "listening");
        socket.bind();
        await listening;
        assert.equal(socket.unref(), socket);
        // Deliberately leave a native receive pending.
    "#);
}
