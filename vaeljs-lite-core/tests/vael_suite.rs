//! Consolidated `vaeljs-lite-core` `vael:*` integration tests with no feature gate (ansi/fmt, async std parity, exec, fetch, ssh, remote/npm).

#[path = "vael_suite/ansi_fmt.rs"]
mod ansi_fmt;

#[path = "vael_suite/async_std_parity.rs"]
mod async_std_parity;

#[path = "vael_suite/exec.rs"]
mod exec;

#[path = "vael_suite/fetch.rs"]
mod fetch;

#[path = "vael_suite/ssh.rs"]
mod ssh;

#[path = "vael_suite/remote_npm.rs"]
mod remote_npm;
