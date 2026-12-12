use vaeljs_core::Runtime;

const FIXTURE: &str = include_str!("../../../tests/js/fixtures/node_dgram_loopback.mjs");

fn run(test: &str) {
    let temp = tempfile::tempdir().expect("temp directory");
    let source = temp.path().join("udp.mjs");
    std::fs::write(&source, format!("{FIXTURE}\n{test}")).expect("write UDP fixture");
    Runtime::new().unwrap().run_file(&source).unwrap();
}

#[test]
fn dgram_ipv4_and_lifecycle() {
    run(r#"await loopback("udp4", "127.0.0.1", "IPv4"); await lifecycle();"#);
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
        const bound = once(socket, "listening");
        socket.bind();
        await bound;
        assert.equal(socket.unref(), socket);
        // Deliberately leave a native receive pending.
    "#);
}
