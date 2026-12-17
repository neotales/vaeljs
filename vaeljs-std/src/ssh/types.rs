//! Configuration, credential, trust, and result types for `vael:ssh`.

use std::fmt;
use std::time::Duration;

use neotales_ssh::hostkey::Ed25519PublicKey;
use neotales_ssh::known_hosts::KnownHosts;
use neotales_ssh::private_key;
use zeroize::Zeroizing;

use crate::ssh::error::SshError;

/// Largest command accepted by [`crate::ssh::Connection::exec`], in bytes, before the request is sent.
///
/// This matches the SSH channel string cap (`MAX_CHANNEL_PACKET_SIZE`, 32 KiB).
/// A larger command is rejected by the wire writer and would otherwise close
/// the connection with `VAEL_SSH_SESSION`.
pub const MAX_COMMAND_BYTES: usize = 32 * 1024;

/// Largest stdout or stderr stream captured from one [`crate::ssh::Connection::exec`], in bytes.
///
/// A command that produces more fails with [`crate::ssh::SshErrorCode::Limit`]
/// after the exec channel is open and closes the connection rather than
/// draining unbounded output. A command longer than [`MAX_COMMAND_BYTES`] is
/// rejected before any channel opens and leaves the connection open.
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

/// Default deadline for the TCP connect plus handshake and authentication, in milliseconds.
pub const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 15_000;

/// Default deadline for one `exec`, in milliseconds.
pub const DEFAULT_EXEC_TIMEOUT_MS: u64 = 30_000;

/// Largest accepted `connectTimeoutMs`.
pub const MAX_CONNECT_TIMEOUT_MS: u64 = 120_000;

/// Largest accepted `execTimeoutMs`.
pub const MAX_EXEC_TIMEOUT_MS: u64 = 600_000;

/// Largest accepted host name, in bytes.
pub const MAX_HOST_BYTES: usize = 1024;

/// Largest accepted user name, in bytes.
pub const MAX_USERNAME_BYTES: usize = 256;

/// Largest accepted password, in bytes.
pub const MAX_PASSWORD_BYTES: usize = 4096;

/// Largest accepted passphrase, in bytes.
pub const MAX_PASSPHRASE_BYTES: usize = 1024;

/// Largest accepted `knownHosts` document, in bytes.
pub const MAX_KNOWN_HOSTS_BYTES: usize = 1024 * 1024;

/// Largest number of agent identities tried in explicit agent mode.
///
/// The agent enumerates at most this many; more fails with a fixed
/// [`crate::ssh::SshErrorCode::Agent`] error rather than an unbounded attempt set.
pub const MAX_AGENT_IDENTITIES: usize = 16;

/// Largest accepted explicit agent socket or named-pipe path, in bytes.
pub const MAX_AGENT_SOCKET_BYTES: usize = 4_096;

/// Largest accepted SFTP remote path, in bytes.
pub const MAX_SFTP_PATH_BYTES: usize = 4_096;

/// Hard upper bound on `max_bytes` for SFTP file transfers (512 MiB).
pub const HARD_MAX_SFTP_BYTES: u64 = 512 * 1024 * 1024;

/// Default maximum transfer byte limit for streaming
/// [`crate::ssh::Connection::sftp_upload`] and
/// [`crate::ssh::Connection::sftp_download`] (512 MiB). An explicit `maxBytes`
/// is an opt-in lower guard.
pub const DEFAULT_SFTP_MAX_BYTES: u64 = HARD_MAX_SFTP_BYTES;

/// Hard ceiling for in-memory SFTP transfers (64 MiB per operation).
pub const MAX_TRANSFER_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum number of entries returned by [`crate::ssh::Connection::sftp_read_dir`].
pub const MAX_SFTP_DIR_ENTRIES: usize = 100_000;

/// Default deadline for one SFTP operation, in milliseconds.
pub const DEFAULT_SFTP_TIMEOUT_MS: u64 = 60_000;

/// Largest accepted `sftpTimeoutMs`.
pub const MAX_SFTP_TIMEOUT_MS: u64 = 600_000;

/// Largest accepted host-key pin blob, in bytes (16 KiB).
///
/// Covers classical keys (`ssh-ed25519`, `ssh-rsa`, `ecdsa-sha2-nistp*`),
/// pure ML-DSA keys, and OpenSSH 10.6+ composite PQ host keys
/// (`ssh-mldsa44-ed25519`, `ssh-mldsa87-p384`) without accepting an
/// arbitrarily large buffer.
pub const MAX_HOST_KEY_BYTES: usize = 16 * 1024;

/// Largest accepted private-key input (DER or PEM), in bytes.
pub const MAX_PRIVATE_KEY_BYTES: usize = private_key::MAX_PRIVATE_KEY_DER;

/// Largest number of simultaneously open connections held in [`crate::ssh::SshState`].
pub const MAX_OPEN_CONNECTIONS: usize = 1024;

#[derive(Clone)]
pub(crate) enum TrustInner {
    Pin {
        canonical_blob: Vec<u8>,
        preferred_algorithms: &'static [&'static str],
    },
    KnownHosts(KnownHosts),
}

fn host_key_text_forbidden(text: &str) -> bool {
    // Horizontal tab is the only control that may separate fields on one line.
    // Every other control, including `\r`, `\n`, `\0`, `\x0b`, `\x0c`, and
    // `\x7f`, is rejected, as is every non-ASCII whitespace character.
    text.chars().any(|ch| {
        (ch.is_control() && ch != '\t') || (ch.is_whitespace() && ch != ' ' && ch != '\t')
    })
}

fn max_host_key_base64_chars() -> usize {
    MAX_HOST_KEY_BYTES.div_ceil(3).saturating_mul(4)
}

fn decode_host_key_text(text: &str) -> Result<Vec<u8>, SshError> {
    if host_key_text_forbidden(text) {
        return Err(SshError::argument(
            "hostKey string must be a single line of ASCII space-separated text",
        ));
    }
    let text = text.trim_matches([' ', '\t']);
    if text.is_empty() || text.contains('\0') {
        return Err(SshError::argument(
            "hostKey string must be an OpenSSH public-key line or raw base64",
        ));
    }
    let mut parts = text.split([' ', '\t']).filter(|part| !part.is_empty());
    let first = parts
        .next()
        .ok_or_else(|| SshError::argument("hostKey string is empty"))?;
    let Some(token) = parts.next() else {
        return decode_standard_base64(first)
            .map_err(|_| SshError::argument("hostKey string is not valid standard base64"));
    };
    let blob = decode_standard_base64(token)
        .map_err(|_| SshError::argument("hostKey string is not valid standard base64"))?;
    let mut reader = neotales_ssh::Reader::new(&blob);
    let encoded = reader
        .read_string_with_limit(64)
        .map_err(|_| SshError::HostKey)?;
    if encoded != first.as_bytes() {
        return Err(SshError::argument(
            "hostKey algorithm does not match the key blob",
        ));
    }
    Ok(blob)
}

fn decode_standard_base64(input: &str) -> Result<Vec<u8>, ()> {
    fn value(byte: u8) -> Result<u8, ()> {
        match byte {
            b'A'..=b'Z' => Ok(byte - b'A'),
            b'a'..=b'z' => Ok(byte - b'a' + 26),
            b'0'..=b'9' => Ok(byte - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(()),
        }
    }
    let bytes = input.as_bytes();
    if bytes.is_empty()
        || bytes.len() > max_host_key_base64_chars()
        || !bytes.len().is_multiple_of(4)
    {
        return Err(());
    }
    let chunks = bytes.len() / 4;
    let mut out = Vec::new();
    out.try_reserve_exact(chunks * 3).map_err(|_| ())?;
    for (chunk_index, chunk) in bytes.chunks(4).enumerate() {
        let last = chunk_index + 1 == chunks;
        let pad = chunk.iter().rev().take_while(|byte| **byte == b'=').count();
        // RFC 4648: padding is a suffix of the final quantum only, and only
        // one or two '=' characters are valid.
        if pad > 2
            || (pad > 0 && !last)
            || chunk.iter().filter(|byte| **byte == b'=').count() != pad
        {
            return Err(());
        }
        let mut accum = 0u32;
        for (index, byte) in chunk.iter().enumerate() {
            let bits = if *byte == b'=' {
                if index < 4 - pad {
                    return Err(());
                }
                0
            } else if pad > 0 && index >= 4 - pad {
                return Err(());
            } else {
                u32::from(value(*byte)?)
            };
            accum = (accum << 6) | bits;
        }
        // Non-zero unused bits in the padding quantum are non-canonical.
        if pad == 1 && (accum >> 6) & 0b11 != 0 {
            return Err(());
        }
        if pad == 2 && (accum >> 12) & 0b1111 != 0 {
            return Err(());
        }
        out.push((accum >> 16) as u8);
        if pad < 2 {
            out.push((accum >> 8) as u8);
        }
        if pad < 1 {
            out.push(accum as u8);
        }
    }
    Ok(out)
}

fn parse_host_public_key_blob(blob: &[u8]) -> Result<(Vec<u8>, &'static [&'static str]), SshError> {
    let mut reader = neotales_ssh::Reader::new(blob);
    let algorithm = reader
        .read_string_with_limit(64)
        .map_err(|_| SshError::HostKey)?;
    let algorithm = std::str::from_utf8(algorithm).map_err(|_| SshError::HostKey)?;
    if algorithm.starts_with("sk-") || algorithm.contains("-cert-v01@openssh.com") {
        return Err(SshError::argument(
            "certificate and security-key host keys cannot be pinned with hostKey; use knownHosts",
        ));
    }
    match algorithm {
        "ssh-ed25519" => {
            let key = Ed25519PublicKey::from_blob(blob).map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ssh-ed25519"]))
        }
        "ssh-rsa" => {
            let key = neotales_ssh::rsa_hostkey::RsaPublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["rsa-sha2-512", "rsa-sha2-256"]))
        }
        "ecdsa-sha2-nistp256" => {
            let key = neotales_ssh::ecdsa_hostkey::EcdsaPublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ecdsa-sha2-nistp256"]))
        }
        "ecdsa-sha2-nistp384" => {
            let key = neotales_ssh::ecdsa_hostkey::EcdsaP384PublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ecdsa-sha2-nistp384"]))
        }
        "ecdsa-sha2-nistp521" => {
            let key = neotales_ssh::ecdsa_hostkey::EcdsaP521PublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ecdsa-sha2-nistp521"]))
        }
        "ssh-mldsa-44" => {
            let key = neotales_ssh::mldsa_hostkey::MldsaPublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ssh-mldsa-44"]))
        }
        "ssh-mldsa-65" => {
            let key = neotales_ssh::mldsa_hostkey::MldsaPublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ssh-mldsa-65"]))
        }
        "ssh-mldsa-87" => {
            let key = neotales_ssh::mldsa_hostkey::MldsaPublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ssh-mldsa-87"]))
        }
        "ssh-mldsa44-ed25519" => {
            let key = neotales_ssh::composite_hostkey::CompositePublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ssh-mldsa44-ed25519"]))
        }
        "ssh-mldsa87-p384" => {
            let key = neotales_ssh::composite_hostkey::CompositePublicKey::from_blob(blob)
                .map_err(|_| SshError::HostKey)?;
            let canonical = key.to_blob().map_err(|_| SshError::HostKey)?;
            Ok((canonical, &["ssh-mldsa87-p384"]))
        }
        _ => Err(SshError::HostKey),
    }
}

/// Explicit server host-key trust policy.
///
/// Exactly one of [`HostTrust::host_key`] or [`HostTrust::known_hosts`] must be
/// supplied. There is deliberately no insecure default, no trust-on-first-use
/// mode, and no ambient `~/.ssh/known_hosts` lookup.
#[derive(Clone)]
pub struct HostTrust {
    pub(crate) inner: TrustInner,
}

impl HostTrust {
    /// Trusts one OpenSSH `.pub` line (`"<alg> <base64>[ comment]"`) or a raw
    /// standard-base64 wire blob.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ssh::SshErrorCode::Argument`] when the text is not a
    /// single public-key line or strict base64, and the same errors as
    /// [`Self::host_key`] for the decoded blob.
    pub fn host_key_text(text: &str) -> Result<Self, SshError> {
        let blob = decode_host_key_text(text)?;
        Self::host_key(&blob)
    }

    /// Certificate and security-key host keys are rejected here. Pin them with
    /// [`Self::known_hosts`] instead.
    ///
    /// Trusts exactly one SSH-format public-key wire blob
    /// (`string alg || ...`), supporting classical (`ssh-ed25519`, `ssh-rsa`,
    /// `ecdsa-sha2-nistp256/384/521`), pure ML-DSA (`ssh-mldsa-44/65/87`), and
    /// OpenSSH 10.6+ composite PQ (`ssh-mldsa44-ed25519`,
    /// `ssh-mldsa87-p384`) host keys.
    ///
    /// Fails with [`crate::ssh::SshErrorCode::Limit`] if `blob` exceeds
    /// [`MAX_HOST_KEY_BYTES`] or [`crate::ssh::SshErrorCode::HostKey`] if `blob` is
    /// not a valid supported SSH host public-key blob.
    pub fn host_key(blob: &[u8]) -> Result<Self, SshError> {
        if blob.len() > MAX_HOST_KEY_BYTES {
            return Err(SshError::default_limit());
        }
        let (canonical_blob, preferred_algorithms) = parse_host_public_key_blob(blob)?;
        Ok(Self {
            inner: TrustInner::Pin {
                canonical_blob,
                preferred_algorithms,
            },
        })
    }

    /// Trusts hosts matched by an explicit `known_hosts` document.
    ///
    /// Fails with [`crate::ssh::SshErrorCode::Limit`] if `text` exceeds
    /// [`MAX_KNOWN_HOSTS_BYTES`] or [`crate::ssh::SshErrorCode::KnownHosts`] if
    /// `text` cannot be parsed as a known-hosts document.
    pub fn known_hosts(text: &str) -> Result<Self, SshError> {
        if text.len() > MAX_KNOWN_HOSTS_BYTES {
            return Err(SshError::default_limit());
        }
        let hosts = KnownHosts::parse(text).map_err(|_| SshError::KnownHosts)?;
        Ok(Self {
            inner: TrustInner::KnownHosts(hosts),
        })
    }

    /// Validates and constructs a [`HostTrust`] from optional `hostKey` and
    /// `knownHosts` inputs.
    ///
    /// Exactly one of `host_key` or `known_hosts` must be `Some`; supplying
    /// neither or both fails with [`crate::ssh::SshErrorCode::HostKeyRequired`].
    pub fn from_parts(
        host_key: Option<&[u8]>,
        known_hosts: Option<&str>,
    ) -> Result<Self, SshError> {
        if let Some(blob) = host_key
            && blob.len() > MAX_HOST_KEY_BYTES
        {
            return Err(SshError::default_limit());
        }
        if let Some(text) = known_hosts
            && text.len() > MAX_KNOWN_HOSTS_BYTES
        {
            return Err(SshError::default_limit());
        }
        match (host_key, known_hosts) {
            (Some(blob), None) => Self::host_key(blob),
            (None, Some(text)) => Self::known_hosts(text),
            _ => Err(SshError::HostKeyRequired),
        }
    }
}

impl fmt::Debug for HostTrust {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.inner {
            TrustInner::Pin { .. } => f.write_str("HostTrust::HostKey(<pinned>)"),
            TrustInner::KnownHosts(_) => f.write_str("HostTrust::KnownHosts(<parsed>)"),
        }
    }
}

/// Explicit authentication credential source.
///
/// Secrets are wrapped in [`Zeroizing`] so every validation error return and
/// drop wipes the Rust buffers. `Debug` redacts all secret material.
pub enum AuthConfig {
    /// Password authentication.
    Password(Zeroizing<String>),
    /// In-memory private key authentication (unencrypted PKCS#8 DER/PEM or
    /// binary/PEM OpenSSH container).
    PrivateKey {
        /// In-memory private key bytes.
        bytes: Zeroizing<Vec<u8>>,
        /// Optional passphrase for OpenSSH containers; rejected for PKCS#8.
        passphrase: Option<Zeroizing<String>>,
    },
    /// Explicit SSH agent authentication.
    ///
    /// On Unix, connects to `socket` if provided or `SSH_AUTH_SOCK` from the
    /// environment. On Windows, connects to `socket` if provided or the standard
    /// OpenSSH agent named pipe `\\.\pipe\openssh-ssh-agent`.
    ///
    /// The agent socket is never contacted before server host-key verification
    /// succeeds, and agent forwarding is never enabled.
    Agent {
        /// Optional explicit agent socket or named-pipe path.
        socket: Option<String>,
    },
}

impl AuthConfig {
    /// Constructs an [`AuthConfig::Agent`] using the platform default agent
    /// endpoint (`SSH_AUTH_SOCK` on Unix, `\\.\pipe\openssh-ssh-agent` on Windows).
    #[must_use]
    pub const fn agent() -> Self {
        Self::Agent { socket: None }
    }

    /// Constructs an [`AuthConfig::Agent`] targeting an explicit Unix socket
    /// or Windows named-pipe path.
    #[must_use]
    pub fn agent_socket(path: impl Into<String>) -> Self {
        Self::Agent {
            socket: Some(path.into()),
        }
    }

    /// Validates and constructs an [`AuthConfig`] from optional binding inputs
    /// without an explicit `agentSocket`.
    ///
    /// See [`AuthConfig::from_parts_with_agent_socket`] for full validation rules.
    pub fn from_parts(
        password: Option<Zeroizing<String>>,
        private_key: Option<Zeroizing<Vec<u8>>>,
        agent: bool,
        passphrase: Option<Zeroizing<String>>,
    ) -> Result<Self, SshError> {
        Self::from_parts_with_agent_socket(password, private_key, agent, None, passphrase)
    }

    /// Validates and constructs an [`AuthConfig`] from optional binding inputs.
    ///
    /// Enforces that:
    /// * secrets respect [`MAX_PASSWORD_BYTES`], [`MAX_PRIVATE_KEY_BYTES`], and
    ///   [`MAX_PASSPHRASE_BYTES`];
    /// * `agent_socket`, if supplied, is non-empty, at most
    ///   [`MAX_AGENT_SOCKET_BYTES`] bytes, and free of NUL bytes;
    /// * exactly one of `password`, `private_key`, or agent (`agent == true` or
    ///   `agent_socket.is_some()`) is set (otherwise
    ///   [`crate::ssh::SshErrorCode::AuthMethod`]);
    /// * `passphrase` is only supplied with `private_key` (otherwise
    ///   [`crate::ssh::SshErrorCode::Argument`]);
    /// * `private_key` is non-empty (otherwise
    ///   [`crate::ssh::SshErrorCode::Credential`]).
    ///
    /// Any owned secrets passed in are wiped via [`Zeroizing`] on error.
    pub fn from_parts_with_agent_socket(
        password: Option<Zeroizing<String>>,
        private_key: Option<Zeroizing<Vec<u8>>>,
        agent: bool,
        agent_socket: Option<String>,
        passphrase: Option<Zeroizing<String>>,
    ) -> Result<Self, SshError> {
        if let Some(ref password) = password
            && password.len() > MAX_PASSWORD_BYTES
        {
            return Err(SshError::default_limit());
        }
        if let Some(ref key) = private_key
            && key.len() > MAX_PRIVATE_KEY_BYTES
        {
            return Err(SshError::default_limit());
        }
        if let Some(ref passphrase) = passphrase
            && passphrase.len() > MAX_PASSPHRASE_BYTES
        {
            return Err(SshError::default_limit());
        }

        let use_agent = agent || agent_socket.is_some();
        let auth_count = usize::from(password.is_some())
            + usize::from(private_key.is_some())
            + usize::from(use_agent);
        if auth_count != 1 {
            return Err(SshError::AuthMethod);
        }
        if use_agent && passphrase.is_some() {
            return Err(SshError::default_argument());
        }
        if let Some(ref socket) = agent_socket {
            validate_agent_socket(socket)?;
        }
        if use_agent {
            return Ok(Self::Agent {
                socket: agent_socket,
            });
        }
        match (password, private_key) {
            (Some(password), None) => {
                if passphrase.is_some() {
                    return Err(SshError::default_argument());
                }
                Ok(Self::Password(password))
            }
            (None, Some(bytes)) => {
                if bytes.is_empty() {
                    return Err(SshError::Credential);
                }
                Ok(Self::PrivateKey { bytes, passphrase })
            }
            _ => Err(SshError::AuthMethod),
        }
    }
}

pub(crate) fn validate_agent_socket(socket: &str) -> Result<(), SshError> {
    if socket.len() > MAX_AGENT_SOCKET_BYTES {
        return Err(SshError::default_limit());
    }
    if socket.is_empty() || socket.as_bytes().contains(&0) {
        return Err(SshError::argument(
            "agentSocket must be a non-empty path without NUL bytes",
        ));
    }
    Ok(())
}

impl fmt::Debug for AuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.write_str("AuthConfig::Password(<redacted>)"),
            Self::PrivateKey { passphrase, .. } => f
                .debug_struct("AuthConfig::PrivateKey")
                .field("bytes", &"<redacted>")
                .field(
                    "passphrase",
                    &if passphrase.is_some() {
                        "Some(<redacted>)"
                    } else {
                        "None"
                    },
                )
                .finish(),
            Self::Agent { socket } => f
                .debug_struct("AuthConfig::Agent")
                .field(
                    "socket",
                    &if socket.is_some() {
                        "Some(<redacted>)"
                    } else {
                        "None"
                    },
                )
                .finish(),
        }
    }
}

/// Options for establishing one synchronous SSH [`crate::ssh::Connection`].
#[derive(Debug)]
pub struct ConnectOptions {
    /// Target host name or IP literal (non-empty, max [`MAX_HOST_BYTES`], no
    /// control or whitespace characters).
    pub host: String,
    /// Target TCP port (`1..=65535`).
    pub port: u16,
    /// SSH user name (non-empty, max [`MAX_USERNAME_BYTES`], no control
    /// characters).
    pub username: String,
    /// Explicit authentication credential source.
    pub auth: AuthConfig,
    /// Mandatory server host-key trust policy.
    pub trust: HostTrust,
    /// Budget covering each TCP dial attempt and socket inactivity during the
    /// handshake and authentication (`1ms..=MAX_CONNECT_TIMEOUT_MS`).
    pub connect_timeout: Duration,
    /// Budget covering each later [`crate::ssh::Connection::exec`] call
    /// (`1ms..=MAX_EXEC_TIMEOUT_MS`).
    pub exec_timeout: Duration,
    /// Budget covering each SFTP operation (`1ms..=MAX_SFTP_TIMEOUT_MS`).
    pub sftp_timeout: Duration,
    /// Absolute connect deadline captured by the caller before queueing.
    ///
    /// When set, DNS, TCP, handshake, and authentication share this instant so
    /// time spent waiting for a worker counts against `connectTimeoutMs`.
    pub connect_deadline: Option<std::time::Instant>,
}

impl ConnectOptions {
    /// Creates options with the documented default connect, exec, and SFTP timeouts
    /// ([`DEFAULT_CONNECT_TIMEOUT_MS`], [`DEFAULT_EXEC_TIMEOUT_MS`], and
    /// [`DEFAULT_SFTP_TIMEOUT_MS`]).
    #[must_use]
    pub fn new(
        host: impl Into<String>,
        port: u16,
        username: impl Into<String>,
        auth: AuthConfig,
        trust: HostTrust,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            username: username.into(),
            auth,
            trust,
            connect_timeout: Duration::from_millis(DEFAULT_CONNECT_TIMEOUT_MS),
            exec_timeout: Duration::from_millis(DEFAULT_EXEC_TIMEOUT_MS),
            sftp_timeout: Duration::from_millis(DEFAULT_SFTP_TIMEOUT_MS),
            connect_deadline: None,
        }
    }

    /// Pins the connect deadline to an instant captured before queueing.
    #[must_use]
    pub const fn with_connect_deadline(mut self, deadline: std::time::Instant) -> Self {
        self.connect_deadline = Some(deadline);
        self
    }

    /// Sets [`ConnectOptions::connect_timeout`].
    #[must_use]
    pub const fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Sets [`ConnectOptions::exec_timeout`].
    #[must_use]
    pub const fn with_exec_timeout(mut self, timeout: Duration) -> Self {
        self.exec_timeout = timeout;
        self
    }

    /// Sets [`ConnectOptions::sftp_timeout`].
    #[must_use]
    pub const fn with_sftp_timeout(mut self, timeout: Duration) -> Self {
        self.sftp_timeout = timeout;
        self
    }
}

/// Captured result of one synchronous SSH command execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecOutput {
    /// Captured standard output bytes.
    pub stdout: Vec<u8>,
    /// Captured standard error bytes, bounded independently of stdout.
    pub stderr: Vec<u8>,
    /// Exit status reported by the remote process.
    ///
    /// When the peer sends `exit-signal` and no `exit-status`, this is `128`.
    pub status: u32,
    /// Signal name from an RFC 4254 `exit-signal` request, without a `SIG` prefix.
    ///
    /// `None` when the peer reported a normal exit status. Signal termination is
    /// a completed session, not a transport failure.
    pub signal: Option<String>,
}

/// Metadata returned for a remote path by [`crate::ssh::Connection::sftp_stat`] or
/// [`crate::ssh::Connection::sftp_read_dir`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SftpStat {
    /// File size in bytes (0 if omitted by server).
    pub size: u64,
    /// Whether POSIX mode bits indicate a regular file.
    pub is_file: bool,
    /// Whether POSIX mode bits indicate a directory.
    pub is_dir: bool,
    /// Whether POSIX mode bits indicate a symbolic link.
    pub is_symlink: bool,
    /// Raw POSIX `st_mode` permissions word when provided by the server.
    pub permissions: Option<u32>,
    /// Owning user ID when provided by the server.
    pub uid: Option<u32>,
    /// Owning group ID when provided by the server.
    pub gid: Option<u32>,
    /// Last access timestamp (Unix seconds) when provided by the server.
    pub atime: Option<u32>,
    /// Last modification timestamp (Unix seconds) when provided by the server.
    pub mtime: Option<u32>,
}

/// One entry returned by [`crate::ssh::Connection::sftp_read_dir`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SftpDirEntry {
    /// Entry file or directory name (excluding `"."` and `".."`).
    pub name: String,
    /// Long listing string supplied by the SFTP server.
    pub long_name: String,
    /// Entry metadata attributes.
    pub stat: SftpStat,
}

/// Options controlling [`crate::ssh::Connection::sftp_upload`] and
/// [`crate::ssh::Connection::sftp_download`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SftpTransferOptions {
    /// Maximum bytes allowed to transfer (`1..=HARD_MAX_SFTP_BYTES`).
    pub max_bytes: u64,
    /// Whether an existing destination file may be overwritten.
    pub overwrite: bool,
    /// Optional POSIX permission bits (`0o7777` mask) applied to the destination file.
    pub mode: Option<u32>,
    /// Whether symbolic links are followed on the local/remote source path.
    pub follow_symlinks: bool,
}

/// Options for an in-memory SFTP write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SftpWriteOptions {
    /// Maximum UTF-8 or binary byte length (`1..=MAX_TRANSFER_BYTES`).
    pub max_bytes: u64,
    /// Whether to replace the contents of an existing destination.
    pub overwrite: bool,
    /// POSIX permission bits sent to the server when opening a new file.
    pub mode: Option<u32>,
}

impl Default for SftpWriteOptions {
    fn default() -> Self {
        Self {
            max_bytes: MAX_TRANSFER_BYTES,
            overwrite: true,
            mode: None,
        }
    }
}

impl Default for SftpTransferOptions {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_SFTP_MAX_BYTES,
            overwrite: true,
            mode: None,
            follow_symlinks: false,
        }
    }
}

/// Summary returned by [`crate::ssh::Connection::sftp_upload`] and
/// [`crate::ssh::Connection::sftp_download`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SftpTransferResult {
    /// Total number of payload bytes transferred.
    pub bytes_transferred: u64,
}

#[cfg(test)]
mod tests {
    use super::host_key_text_forbidden;

    #[test]
    fn host_key_text_allows_tab_and_rejects_other_controls_and_unicode_whitespace() {
        assert!(!host_key_text_forbidden("ssh-ed25519\tAAAA"));
        assert!(!host_key_text_forbidden("ssh-ed25519 AAAA"));
        for ch in [
            '\r', '\n', '\0', '\u{000b}', '\u{000c}', '\u{007f}', '\u{0085}', '\u{2028}',
            '\u{2029}', '\u{00a0}',
        ] {
            assert!(
                host_key_text_forbidden(&format!("ssh-ed25519{ch}AAAA")),
                "accepted {ch:?}"
            );
        }
    }
}
