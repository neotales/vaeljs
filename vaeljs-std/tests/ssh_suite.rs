//! Consolidated `vaeljs-std` SSH integration tests (client + sshd integration), grouped by shared `required-features = ["ssh"]`.

#![cfg(feature = "ssh")]

#[path = "ssh_suite/ssh.rs"]
mod ssh;

#[cfg(unix)]
#[path = "ssh_suite/sshd_integration.rs"]
mod sshd_integration;
