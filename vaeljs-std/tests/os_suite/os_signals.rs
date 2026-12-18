#[cfg(unix)]
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use vaeljs_std::os::{Signal, SignalError, supported_signals, wait_for_signal};
#[cfg(unix)]
use vaeljs_std::os::{SignalSendTarget, send_signal, subscribe_signal};

#[test]
fn supported_signals_table_and_timeout_work() {
    let list = supported_signals();
    assert!(list.iter().any(|(name, _)| *name == "SIGINT"));
    assert!(list.iter().any(|(name, _)| *name == "SIGTERM"));
    assert!(list.iter().any(|(name, _)| *name == "SIGKILL"));

    let (tx, rx) = mpsc::channel();
    let _wait = wait_for_signal(
        if cfg!(unix) {
            Signal::SigAlrm
        } else {
            Signal::SigInt
        },
        Some(Duration::from_millis(20)),
        Box::new(move |res| {
            let _ = tx.send(res);
        }),
    )
    .expect("wait_for_signal");
    let res = rx.recv_timeout(Duration::from_secs(2)).expect("recv");
    assert!(matches!(res, Err(SignalError::Timeout(_))));
}

#[cfg(unix)]
#[test]
fn self_signaling_sigusr1_and_sigusr2_work() {
    let pid = std::process::id();
    send_signal(pid, SignalSendTarget::Number(0)).expect("liveness probe");

    let (tx, rx) = mpsc::channel();
    let mut sub = subscribe_signal(
        Signal::SigUsr1,
        Arc::new(move |sig| {
            let _ = tx.send(sig);
        }),
    )
    .expect("subscribe SIGUSR1");

    send_signal(pid, SignalSendTarget::Signal(Signal::SigUsr1)).expect("send SIGUSR1");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("recv"),
        Signal::SigUsr1
    );
    sub.dispose();
    assert!(sub.is_disposed());

    let (wtx, wrx) = mpsc::channel();
    let _wait = wait_for_signal(
        Signal::SigUsr2,
        Some(Duration::from_secs(2)),
        Box::new(move |res| {
            let _ = wtx.send(res);
        }),
    )
    .expect("wait_for SIGUSR2");
    send_signal(pid, SignalSendTarget::Signal(Signal::SigUsr2)).expect("send SIGUSR2");
    let got = wrx
        .recv_timeout(Duration::from_secs(2))
        .expect("recv wait")
        .expect("ok");
    assert_eq!(got, Signal::SigUsr2);
}
