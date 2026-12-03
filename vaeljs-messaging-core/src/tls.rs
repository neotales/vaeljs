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

use rustls_pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::error::MessagingError;

/// Maximum wire frame or payload size across messaging protocols (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Maximum host string length in bytes.
pub const MAX_HOST_BYTES: usize = 255;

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
pub(crate) fn build_tls_connector() -> Result<TlsConnector, MessagingError> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = {
        // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        rustls::ClientConfig::builder_with_provider(provider)
    }
    .with_safe_default_protocol_versions()
    .map_err(|_| MessagingError::tls("failed to configure TLS protocol versions"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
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
pub(crate) async fn upgrade_tls(
    stream: TcpStream,
    host: &str,
    deadline: Instant,
) -> Result<TransportStream, MessagingError> {
    let server_name = ServerName::try_from(host.to_owned())
        .map_err(|_| MessagingError::config("host is not a valid TLS server name"))?;
    let connector = build_tls_connector()?;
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
    let tcp = connect_tcp(host, port, deadline).await?;
    if tls {
        upgrade_tls(tcp, host, deadline).await
    } else {
        Ok(TransportStream::Plain(tcp))
    }
}
