//! Shared TCP + fail-closed `rustls` TLS transport helpers.
//!
//! Always verifies server certificates and hostnames using the `ring` crypto
//! provider and bundled `webpki-roots`. No insecure certificate bypass exists.

#![cfg_attr(
    not(any(feature = "redis", feature = "nats", feature = "amqp")),
    allow(dead_code)
)]

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use rustls_pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    ServerName,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use zeroize::Zeroizing;

use crate::error::MessagingError;

/// Maximum wire frame or payload size across messaging protocols (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Maximum host string length in bytes.
pub const MAX_HOST_BYTES: usize = 255;

/// Maximum number of caller-supplied CA certificates.
pub const MAX_TLS_CA_CERTS: usize = 8;
/// Maximum size of one caller-supplied CA/client certificate or key blob.
pub const MAX_TLS_BLOB_BYTES: usize = 256 * 1024;
/// Maximum aggregate size of caller-supplied CA certificates.
pub const MAX_TLS_CA_TOTAL_BYTES: usize = 1024 * 1024;

/// Caller-supplied TLS trust material.
///
/// Verification always stays fail-closed: extra CA roots are *added* to the
/// bundled `webpki-roots` store, never replace it, and there is no insecure
/// bypass. Blobs may be DER bytes or PEM text; PEM blocks are decoded here
/// and any parse failure fails the connection closed.
#[derive(Clone, Default)]
pub struct TlsClientOptions {
    /// Extra CA certificates (DER or PEM), at most [`MAX_TLS_CA_CERTS`].
    pub ca_certs: Vec<Vec<u8>>,
    /// Optional client certificate (DER or PEM) for mTLS.
    pub client_cert: Option<Vec<u8>>,
    /// Optional client private key (DER or PEM) for mTLS. Zeroized on drop.
    pub client_key: Option<Zeroizing<Vec<u8>>>,
    /// Optional SNI / verification name overriding the connect host.
    pub server_name: Option<String>,
}

impl std::fmt::Debug for TlsClientOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsClientOptions")
            .field("ca_certs", &format_args!("[{} certs]", self.ca_certs.len()))
            .field(
                "client_cert",
                &self.client_cert.as_ref().map(|_| "[PRESENT]"),
            )
            .field(
                "client_key",
                &self.client_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "server_name",
                &self.server_name.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl TlsClientOptions {
    /// Validates sizes and the optional server name without echoing secrets.
    pub fn validate(&self) -> Result<(), MessagingError> {
        if self.ca_certs.len() > MAX_TLS_CA_CERTS {
            return Err(MessagingError::config("too many TLS CA certificates"));
        }
        let mut total = 0usize;
        for ca in &self.ca_certs {
            if ca.is_empty() || ca.len() > MAX_TLS_BLOB_BYTES {
                return Err(MessagingError::config("TLS CA certificate size is invalid"));
            }
            total = total
                .checked_add(ca.len())
                .ok_or_else(|| MessagingError::config("TLS CA certificate size overflow"))?;
            if total > MAX_TLS_CA_TOTAL_BYTES {
                return Err(MessagingError::config(
                    "TLS CA certificates exceed aggregate size limit",
                ));
            }
        }
        for blob in self
            .client_cert
            .iter()
            .chain(self.client_key.iter().map(|k| k.as_ref()))
        {
            if blob.is_empty() || blob.len() > MAX_TLS_BLOB_BYTES {
                return Err(MessagingError::config(
                    "TLS client certificate/key size is invalid",
                ));
            }
        }
        if self.client_cert.is_some() != self.client_key.is_some() {
            return Err(MessagingError::config(
                "TLS client certificate and key must be supplied together",
            ));
        }
        if let Some(ref name) = self.server_name {
            validate_host(name)?;
        }
        Ok(())
    }

    fn server_name_for<'a>(&'a self, host: &'a str) -> &'a str {
        self.server_name.as_deref().unwrap_or(host)
    }
}

fn base64_decode(input: &[u8]) -> Result<Zeroizing<Vec<u8>>, MessagingError> {
    fn val(b: u8) -> Result<u8, MessagingError> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(MessagingError::tls("invalid base64 in PEM TLS material")),
        }
    }
    // Pre-sized to the input length so the buffer never reallocates (and
    // so never leaves an unwiped copy of the base64 text behind).
    let mut cleaned_vec = Vec::with_capacity(input.len());
    cleaned_vec.extend(input.iter().copied().filter(|b| !b.is_ascii_whitespace()));
    let cleaned = Zeroizing::new(cleaned_vec);
    if cleaned.is_empty() || !cleaned.len().is_multiple_of(4) {
        return Err(MessagingError::tls("invalid PEM TLS material length"));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(cleaned.len() / 4 * 3));
    let n_chunks = cleaned.len() / 4;
    for (ci, chunk) in cleaned.chunks(4).enumerate() {
        let is_last = ci + 1 == n_chunks;
        let pad_positions: Vec<usize> = chunk
            .iter()
            .enumerate()
            .filter(|&(_, &b)| b == b'=')
            .map(|(i, _)| i)
            .collect();
        let pad = pad_positions.len();
        if pad > 2 || !is_last && pad > 0 {
            return Err(MessagingError::tls("invalid PEM padding"));
        }
        // `=` may only appear as the final 1-2 chars of the final chunk.
        match pad {
            0 => {}
            1 if pad_positions == [3] => {}
            2 if pad_positions == [2, 3] => {}
            _ => return Err(MessagingError::tls("invalid PEM padding")),
        }
        let mut vals = [0u8; 4];
        for (i, &b) in chunk.iter().enumerate() {
            vals[i] = if b == b'=' { 0 } else { val(b)? };
        }
        // Reject non-zero trailing bits in the final partial quantum.
        if pad == 1 && vals[2] & 0b11 != 0 {
            return Err(MessagingError::tls("invalid PEM padding"));
        }
        if pad == 2 && vals[1] & 0b1111 != 0 {
            return Err(MessagingError::tls("invalid PEM padding"));
        }
        let n = u32::from(vals[0]) << 18
            | u32::from(vals[1]) << 12
            | u32::from(vals[2]) << 6
            | u32::from(vals[3]);
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

/// Decodes PEM blocks with any of `labels` from `input`, or returns the input
/// as a single DER blob when it is not PEM. Fails closed on malformed PEM.
///
/// Every decoded block (including blocks for unwanted labels and the DER
/// fallback copy) is held in a [`Zeroizing`] buffer, so unused blocks and
/// partial decodes on error paths are wiped rather than dropped with key
/// bytes intact.
pub fn pem_or_der_blocks_zeroizing(
    input: &[u8],
    labels: &[&str],
) -> Result<Vec<Zeroizing<Vec<u8>>>, MessagingError> {
    // Enforce size BEFORE any allocation/copy (including the DER fallback).
    if input.len() > MAX_TLS_CA_TOTAL_BYTES {
        return Err(MessagingError::tls("PEM TLS material exceeds size limit"));
    }
    let text = match std::str::from_utf8(input) {
        Ok(t) if t.contains("-----BEGIN") => t,
        _ => return Ok(vec![Zeroizing::new(input.to_vec())]),
    };
    let mut out: Vec<Zeroizing<Vec<u8>>> = Vec::new();
    let mut block_label: Option<String> = None;
    // Pre-sized to the whole input so base64 accumulation never reallocates
    // (a reallocation would leave an unwiped copy of the prior buffer).
    let mut body = Zeroizing::new(Vec::with_capacity(input.len()));
    let mut saw_block = false;
    let mut total_blocks = 0usize;
    // Strict RFC 7468 line-anchored parsing: BEGIN/END must occupy their own
    // trimmed lines, and only base64 lines may appear between them (legacy
    // Proc-Type/DEK header lines and any other text are rejected).
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if block_label.is_some() {
            // `-----END <LABEL>-----`: strip the prefix, then strip the
            // trailing dashes to obtain the label cleanly.
            if let Some(end_label) = line
                .strip_prefix("-----END ")
                .and_then(|rest| rest.strip_suffix("-----"))
                .filter(|label| !label.is_empty() && !label.contains('-'))
            {
                let label = block_label.take().expect("in PEM block");
                if end_label != label {
                    return Err(MessagingError::tls("mismatched PEM block labels"));
                }
                let decoded = base64_decode(&body)?;
                // Reset the accumulator for the next block (dropping the
                // old Zeroizing buffer wipes it); pre-size again so the
                // next block never reallocates.
                body = Zeroizing::new(Vec::with_capacity(input.len()));
                if labels.contains(&label.as_str()) {
                    out.push(decoded);
                }
                continue;
            }
            if line.contains("-----") {
                return Err(MessagingError::tls("malformed PEM TLS material"));
            }
            if line.is_empty()
                || !line
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
            {
                return Err(MessagingError::tls("non-base64 data in PEM TLS material"));
            }
            body.extend_from_slice(line.as_bytes());
            continue;
        }
        if let Some(rest) = line.strip_prefix("-----BEGIN ") {
            let Some(label) = rest
                .strip_suffix("-----")
                .filter(|label| !label.is_empty() && !label.contains('-'))
            else {
                return Err(MessagingError::tls("malformed PEM TLS material"));
            };
            total_blocks += 1;
            if total_blocks > MAX_TLS_CA_CERTS + 1 {
                return Err(MessagingError::tls("too many PEM blocks in TLS material"));
            }
            saw_block = true;
            block_label = Some(label.to_owned());
            body = Zeroizing::new(Vec::with_capacity(input.len()));
            continue;
        }
        if line.contains("-----BEGIN") || line.contains("-----END") {
            return Err(MessagingError::tls("malformed PEM TLS material"));
        }
        // Non-PEM text outside blocks is ignored.
    }
    if block_label.is_some() {
        return Err(MessagingError::tls("unterminated PEM TLS material"));
    }
    if !saw_block || out.is_empty() {
        return Err(MessagingError::tls("no matching PEM block in TLS material"));
    }
    Ok(out)
}

/// Decodes PEM blocks with any of `labels` from `input`, or returns the input
/// as a single DER blob when it is not PEM. Fails closed on malformed PEM.
pub fn pem_or_der_blocks(input: &[u8], labels: &[&str]) -> Result<Vec<Vec<u8>>, MessagingError> {
    Ok(pem_or_der_blocks_zeroizing(input, labels)?
        .into_iter()
        .map(|mut block| std::mem::take(&mut *block))
        .collect())
}

/// Unified TCP or TLS stream.
pub(crate) enum TransportStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for TransportStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for TransportStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Validates a target hostname or IP string without echoing it in errors.
pub(crate) fn validate_host(host: &str) -> Result<(), MessagingError> {
    if host.is_empty() || host.len() > MAX_HOST_BYTES {
        return Err(MessagingError::config(
            "host must be a non-empty string of at most 255 bytes",
        ));
    }
    if host
        .bytes()
        .any(|b| b == 0 || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(MessagingError::config(
            "host contains invalid whitespace or control characters",
        ));
    }
    Ok(())
}

/// Builds a fail-closed `rustls` TLS connector using `ring` and `webpki-roots`.
#[allow(dead_code)]
pub(crate) fn build_tls_connector() -> Result<TlsConnector, MessagingError> {
    build_tls_connector_with(&TlsClientOptions::default())
}

/// Builds a fail-closed connector honouring caller-supplied CA / mTLS material.
pub(crate) fn build_tls_connector_with(
    opts: &TlsClientOptions,
) -> Result<TlsConnector, MessagingError> {
    opts.validate()?;
    let mut roots =
        rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for ca in &opts.ca_certs {
        for der in pem_or_der_blocks(ca, &["CERTIFICATE"])? {
            roots
                .add(CertificateDer::from(der))
                .map_err(|_| MessagingError::tls("invalid TLS CA certificate"))?;
        }
    }
    let builder = {
        // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        rustls::ClientConfig::builder_with_provider(provider)
    }
    .with_safe_default_protocol_versions()
    .map_err(|_| MessagingError::tls("failed to configure TLS protocol versions"))?
    .with_root_certificates(roots);
    let config = match (&opts.client_cert, &opts.client_key) {
        (Some(cert), Some(key)) => {
            let certs: Vec<CertificateDer<'static>> =
                pem_or_der_blocks(cert, &["CERTIFICATE", "TRUSTED CERTIFICATE"])?
                    .into_iter()
                    .map(CertificateDer::from)
                    .collect();
            let keys = pem_or_der_blocks_zeroizing(
                key.as_ref(),
                &[
                    "PRIVATE KEY",
                    "RSA PRIVATE KEY",
                    "EC PRIVATE KEY",
                    "ENCRYPTED PRIVATE KEY",
                ],
            )?;
            // Extra decoded key blocks are Zeroizing and wipe on drop of
            // `keys` at end of scope; only the first block is used.
            let mut scratch = keys
                .into_iter()
                .next()
                .ok_or_else(|| MessagingError::tls("missing TLS client key"))?;
            // Classify the DER while it is still borrowed from the
            // Zeroizing buffer: on failure `scratch` drops and wipes, so
            // no unzeroized Vec<u8> copy leaks on the error path. On
            // success the bytes move exactly once into the typed wrapper.
            enum KeyKind {
                Pkcs8,
                Sec1,
                Pkcs1,
            }
            let kind = match PrivateKeyDer::try_from(scratch.as_slice()) {
                Ok(PrivateKeyDer::Pkcs8(_)) => KeyKind::Pkcs8,
                Ok(PrivateKeyDer::Sec1(_)) => KeyKind::Sec1,
                Ok(PrivateKeyDer::Pkcs1(_)) => KeyKind::Pkcs1,
                Ok(_) => return Err(MessagingError::tls("invalid TLS client key")),
                Err(_) => return Err(MessagingError::tls("invalid TLS client key")),
            };
            let key_vec = std::mem::take(&mut *scratch);
            let key_der = match kind {
                KeyKind::Pkcs8 => PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_vec)),
                KeyKind::Sec1 => PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(key_vec)),
                KeyKind::Pkcs1 => PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(key_vec)),
            };
            // `scratch` (now empty) and any remaining Zeroizing key blocks
            // wipe on drop at end of scope.
            builder
                .with_client_auth_cert(certs, key_der)
                .map_err(|_| MessagingError::tls("invalid TLS client certificate"))?
        }
        _ => builder.with_no_client_auth(),
    };
    Ok(TlsConnector::from(Arc::new(config)))
}

/// Connects a TCP stream bounded by a shared `Instant` deadline.
pub(crate) async fn connect_tcp(
    host: &str,
    port: u16,
    deadline: Instant,
) -> Result<TcpStream, MessagingError> {
    validate_host(host)?;
    if port == 0 {
        return Err(MessagingError::config("port must be between 1 and 65535"));
    }
    let stream = tokio::time::timeout_at(deadline, TcpStream::connect((host, port)))
        .await
        .map_err(|_| MessagingError::timeout("connection timed out"))?
        .map_err(|_| MessagingError::connect("failed to establish TCP connection"))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// Upgrades a connected TCP stream to verified TLS bounded by `deadline`.
#[allow(dead_code)]
pub(crate) async fn upgrade_tls(
    stream: TcpStream,
    host: &str,
    deadline: Instant,
) -> Result<TransportStream, MessagingError> {
    upgrade_tls_with(stream, host, deadline, &TlsClientOptions::default()).await
}

/// Upgrades a connected TCP stream to verified TLS bounded by `deadline`,
/// honouring caller-supplied CA / mTLS / SNI options.
pub(crate) async fn upgrade_tls_with(
    stream: TcpStream,
    host: &str,
    deadline: Instant,
    opts: &TlsClientOptions,
) -> Result<TransportStream, MessagingError> {
    let name = opts.server_name_for(host);
    let server_name = ServerName::try_from(name.to_owned())
        .map_err(|_| MessagingError::config("host is not a valid TLS server name"))?;
    let connector = build_tls_connector_with(opts)?;
    let tls_stream = tokio::time::timeout_at(deadline, connector.connect(server_name, stream))
        .await
        .map_err(|_| MessagingError::timeout("TLS handshake timed out"))?
        .map_err(|_| MessagingError::tls("TLS handshake or certificate verification failed"))?;
    Ok(TransportStream::Tls(Box::new(tls_stream)))
}

/// Connects a plain TCP or verified TLS stream bounded by `deadline`.
#[allow(dead_code)]
pub(crate) async fn connect_stream(
    host: &str,
    port: u16,
    tls: bool,
    deadline: Instant,
) -> Result<TransportStream, MessagingError> {
    connect_stream_with(host, port, tls, deadline, &TlsClientOptions::default()).await
}

/// Connects a plain TCP or verified TLS stream bounded by `deadline`.
pub(crate) async fn connect_stream_with(
    host: &str,
    port: u16,
    tls: bool,
    deadline: Instant,
    opts: &TlsClientOptions,
) -> Result<TransportStream, MessagingError> {
    let tcp = connect_tcp(host, port, deadline).await?;
    if tls {
        upgrade_tls_with(tcp, host, deadline, opts).await
    } else {
        Ok(TransportStream::Plain(tcp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real PEM fixtures: a CA cert, and a server cert/key pair usable as
    // mTLS client material. Copies live in `tests/fixtures/` inside this
    // crate so the include paths never escape the crate root (the
    // crates.io packageability check in `eng/package-preflight.py`
    // rejects `../../tests/...` workspace-relative includes).
    const CA_PEM: &str = include_str!("../tests/fixtures/ca.pem");
    const SERVER_CERT_PEM: &str = include_str!("../tests/fixtures/server.pem");
    const SERVER_KEY_PEM: &str = include_str!("../tests/fixtures/server.key");

    #[test]
    fn pem_ca_and_mtls_material_parse() {
        let ca_blocks = pem_or_der_blocks(CA_PEM.as_bytes(), &["CERTIFICATE"])
            .expect("valid PEM CA must parse");
        assert_eq!(ca_blocks.len(), 1);
        assert!(!ca_blocks[0].is_empty());

        let opts = TlsClientOptions {
            ca_certs: vec![CA_PEM.as_bytes().to_vec()],
            client_cert: Some(SERVER_CERT_PEM.as_bytes().to_vec()),
            client_key: Some(Zeroizing::new(SERVER_KEY_PEM.as_bytes().to_vec())),
            server_name: None,
        };
        build_tls_connector_with(&opts).expect("valid PEM CA + mTLS cert/key must build");
    }

    #[test]
    fn pem_mismatched_and_malformed_rejected() {
        let mismatched = CA_PEM.replace("-----END CERTIFICATE-----", "-----END PRIVATE KEY-----");
        assert!(
            pem_or_der_blocks(mismatched.as_bytes(), &["CERTIFICATE"]).is_err(),
            "mismatched BEGIN/END labels must be rejected"
        );

        let malformed =
            "-----BEGIN CERTIFICATE-----\n!!!not-base64!!!\n-----END CERTIFICATE-----\n";
        assert!(
            pem_or_der_blocks(malformed.as_bytes(), &["CERTIFICATE"]).is_err(),
            "non-base64 PEM body must be rejected"
        );

        let unterminated = "-----BEGIN CERTIFICATE-----\nQUJD\n";
        assert!(
            pem_or_der_blocks(unterminated.as_bytes(), &["CERTIFICATE"]).is_err(),
            "unterminated PEM block must be rejected"
        );

        let bad_key_opts = TlsClientOptions {
            ca_certs: Vec::new(),
            client_cert: Some(SERVER_CERT_PEM.as_bytes().to_vec()),
            client_key: Some(Zeroizing::new(vec![0x01, 0x02, 0x03])),
            server_name: None,
        };
        assert!(
            build_tls_connector_with(&bad_key_opts).is_err(),
            "garbage client key DER must be rejected"
        );
    }
}
