//! Engine-neutral pure-Rust async messaging core for `vael:redis`, `vael:nats`, and `vael:amqp`.
//!
//! All three protocols share a fail-closed TLS transport (`rustls` + `ring` +
//! `webpki-roots`), redacted errors, `Zeroizing` credential buffers, bounded
//! frame sizes (`16 MiB`), bounded nesting depth, and shared `Instant` deadlines.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod error;
mod tls;

#[cfg(feature = "amqp")]
pub mod amqp;
#[cfg(feature = "nats")]
pub mod nats;
#[cfg(feature = "redis")]
pub mod redis;

pub use error::{MessagingError, MessagingErrorKind};
pub use tls::{
    MAX_FRAME_BYTES, MAX_HOST_BYTES, MAX_TLS_BLOB_BYTES, MAX_TLS_CA_CERTS, MAX_TLS_CA_TOTAL_BYTES,
    TlsClientOptions, pem_or_der_blocks, pem_or_der_blocks_zeroizing,
};
pub use zeroize::Zeroizing;

#[cfg(all(doctest, feature = "redis", feature = "nats", feature = "amqp"))]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
