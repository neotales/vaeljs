//! Engine-neutral synchronous SSH and SFTP core for `vael:ssh`.
//!
//! This crate provides synchronous, fail-closed SSH command execution and SFTP
//! operations shared by both the V8 runtime (`vaeljs-core`) and the QuickJS
//! runtime (`vaeljs-lite-core`). It carries zero JavaScript engine dependencies
//! and zero `tokio` dependencies.
//!
//! The SSH protocol, key exchange, authentication, transport protection,
//! session channels, SFTP framing, and host-key verification are provided by
//! the MIT-licensed `neotales-ssh` crate.
//!
//! # Security and resource contract
//!
//! * **Mandatory trust**: [`HostTrust`] requires exactly one of an explicit
//!   SSH-format host public-key wire blob ([`HostTrust::host_key`]) or an
//!   explicit `known_hosts` document ([`HostTrust::known_hosts`]). There is no
//!   unknown-host mode, no trust-on-first-use, and no ambient
//!   `~/.ssh/known_hosts` lookup.
//! * **Explicit credentials & zeroization**: [`AuthConfig`] requires exactly
//!   one of a password, an in-memory private key (PKCS#8 DER/PEM or OpenSSH
//!   binary/PEM, with an optional passphrase for OpenSSH containers only), or
//!   an explicit `Agent` opt-in (`agent: true` or `agentSocket`). Secrets are
//!   held in [`Zeroizing`] buffers so validation failures and drops wipe Rust
//!   copies, and error strings never echo credentials, keys, commands, stdout,
//!   paths, or peer banners.
//! * **Agent isolation**: [`AuthConfig::Agent`] connects only after server
//!   host-key verification succeeds (using an explicit `socket` path if given,
//!   or `SSH_AUTH_SOCK` on Unix / `\\.\pipe\openssh-ssh-agent` on Windows),
//!   caps enumeration at [`MAX_AGENT_IDENTITIES`] (16) identities, bounds
//!   explicit socket paths at [`MAX_AGENT_SOCKET_BYTES`] (4096), and never
//!   forwards the agent.
//! * **Bounded deadlines and sizes**: TCP dial, handshake/auth, `exec`, and
//!   SFTP sessions enforce configured deadlines ([`DEFAULT_CONNECT_TIMEOUT_MS`],
//!   [`DEFAULT_EXEC_TIMEOUT_MS`], [`DEFAULT_SFTP_TIMEOUT_MS`]) and documented
//!   bounds ([`MAX_COMMAND_BYTES`], [`MAX_OUTPUT_BYTES`],
//!   [`MAX_SFTP_PATH_BYTES`], [`HARD_MAX_SFTP_BYTES`], [`MAX_SFTP_DIR_ENTRIES`],
//!   [`MAX_OPEN_CONNECTIONS`]).
//! * **Fail-closed connection lifecycle**: any `exec` error after borrowing a
//!   connection, or any fatal transport/session/timeout error during SFTP,
//!   closes and drops the transport; recoverable [`SshErrorCode::Sftp`],
//!   [`SshErrorCode::Argument`], [`SshErrorCode::Limit`], and local
//!   [`SshErrorCode::Io`] errors keep the connection open.
//!
//! # Example
//!
//! ```
//! use vaeljs_std::ssh::{AuthConfig, HostTrust, SshErrorCode, Zeroizing};
//!
//! // Missing both hostKey and knownHosts is refused with VAEL_SSH_HOST_KEY_REQUIRED.
//! let trust_err = HostTrust::from_parts(None, None).unwrap_err();
//! assert_eq!(trust_err.code(), SshErrorCode::HostKeyRequired);
//!
//! // Supplying multiple auth methods is refused with VAEL_SSH_AUTH_METHOD.
//! let auth_err = AuthConfig::from_parts(
//!     Some(Zeroizing::new("secret".to_owned())),
//!     None,
//!     true,
//!     None,
//! )
//! .unwrap_err();
//! assert_eq!(auth_err.code(), SshErrorCode::AuthMethod);
//! ```
//!
//! Connecting to a host with an explicit Ed25519 host-key pin and running one
//! command:
//!
//! ```no_run
//! use vaeljs_std::ssh::{AuthConfig, ConnectOptions, HostTrust, Zeroizing, connect};
//!
//! # fn main() -> Result<(), vaeljs_std::ssh::SshError> {
//! let host_key_blob: &[u8] = &[]; // SSH wire-format "ssh-ed25519" blob
//! let trust = HostTrust::host_key(host_key_blob)?;
//! let auth = AuthConfig::Password(Zeroizing::new("password".to_owned()));
//! let options = ConnectOptions::new("127.0.0.1", 22, "user", auth, trust);
//!
//! let mut conn = connect(options)?;
//! let output = conn.exec(b"uname -a")?;
//! assert_eq!(output.status, 0);
//! conn.close();
//! # Ok(())
//! # }
//! ```

mod client;
mod error;
mod sftp;
mod types;

pub use client::{
    Connection, ShutdownHandle, SshState, connect, connect_with_cancel, validate_host,
    validate_username,
};
pub use error::{SshError, SshErrorCode};
pub use types::{
    AuthConfig, ConnectOptions, DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_EXEC_TIMEOUT_MS,
    DEFAULT_SFTP_MAX_BYTES, DEFAULT_SFTP_TIMEOUT_MS, ExecOutput, HARD_MAX_SFTP_BYTES, HostTrust,
    MAX_AGENT_IDENTITIES, MAX_AGENT_SOCKET_BYTES, MAX_COMMAND_BYTES, MAX_CONNECT_TIMEOUT_MS,
    MAX_EXEC_TIMEOUT_MS, MAX_HOST_BYTES, MAX_HOST_KEY_BYTES, MAX_KNOWN_HOSTS_BYTES,
    MAX_OPEN_CONNECTIONS, MAX_OUTPUT_BYTES, MAX_PASSPHRASE_BYTES, MAX_PASSWORD_BYTES,
    MAX_PRIVATE_KEY_BYTES, MAX_SFTP_DIR_ENTRIES, MAX_SFTP_PATH_BYTES, MAX_SFTP_TIMEOUT_MS,
    MAX_TRANSFER_BYTES, MAX_USERNAME_BYTES, SftpDirEntry, SftpStat, SftpTransferOptions,
    SftpTransferResult, SftpWriteOptions,
};
pub use zeroize::Zeroizing;

/// The canonical `vael:ssh` import specifier and module registry key.
pub const SPECIFIER: &str = "vael:ssh";

/// The named exports of the full `vael:ssh` JavaScript module (`vjs`), in property order.
pub const EXPORTS: &[&str] = &[
    "connect",
    "connectSync",
    "MAX_COMMAND_BYTES",
    "MAX_OUTPUT_BYTES",
    "DEFAULT_CONNECT_TIMEOUT_MS",
    "DEFAULT_EXEC_TIMEOUT_MS",
];

/// The named exports of the `vjs-lite` `vael:ssh` JavaScript module, in property order.
pub const LITE_EXPORTS: &[&str] = &[
    "connectSync",
    "MAX_COMMAND_BYTES",
    "MAX_OUTPUT_BYTES",
    "DEFAULT_CONNECT_TIMEOUT_MS",
    "DEFAULT_EXEC_TIMEOUT_MS",
];

/// Test-only hooks. Compiled only with the off-by-default `test-support`
/// feature, which a normal build never enables.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub mod test_support {
    /// Makes the next required peer-close reply fail with
    /// [`crate::ssh::SshErrorCode::Io`].
    ///
    /// Has no effect unless `test-support` is enabled.
    pub fn fail_next_peer_close_reply() {
        crate::ssh::client::FAIL_NEXT_PEER_CLOSE_REPLY
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
