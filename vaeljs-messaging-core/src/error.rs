//! Redacted error types for `vaeljs-messaging-core`.
//!
//! Error messages never echo credentials (`password`, `token`, `pass`),
//! usernames, hostnames, IP addresses, or message payloads.

use std::borrow::Cow;

use thiserror::Error;

/// Stable category for messaging failures across Redis, NATS, and AMQP.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum MessagingErrorKind {
    /// Invalid configuration or option value.
    Config,
    /// TCP connection establishment failed.
    Connect,
    /// TLS handshake or certificate/hostname verification failed.
    Tls,
    /// Broker authentication failed.
    Auth,
    /// Connect, command, or request deadline expired.
    Timeout,
    /// Wire protocol framing or decoding error.
    Protocol,
    /// Broker returned an application or channel error.
    Server,
    /// A configured frame, depth, queue, or pool limit was exceeded.
    Limit,
    /// Connection, pool, channel, or subscription is closed.
    Closed,
    /// Transport I/O failure.
    Io,
    /// Requested resource or responder was not found / no responders.
    NotFound,
}

impl MessagingErrorKind {
    /// Returns a stable uppercase identifier for this error category.
    #[must_use]
    pub const fn as_suffix(self) -> &'static str {
        match self {
            Self::Config => "CONFIG",
            Self::Connect => "CONNECT",
            Self::Tls => "TLS",
            Self::Auth => "AUTH",
            Self::Timeout => "TIMEOUT",
            Self::Protocol => "PROTOCOL",
            Self::Server => "SERVER",
            Self::Limit => "LIMIT",
            Self::Closed => "CLOSED",
            Self::Io => "IO",
            Self::NotFound => "NOT_FOUND",
        }
    }
}

/// Redacted error returned by messaging operations.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
#[error("{message}")]
pub struct MessagingError {
    kind: MessagingErrorKind,
    message: Cow<'static, str>,
}

impl MessagingError {
    /// Creates a new error with a static redacted message.
    #[must_use]
    pub const fn new(kind: MessagingErrorKind, message: &'static str) -> Self {
        Self {
            kind,
            message: Cow::Borrowed(message),
        }
    }

    /// Creates a configuration error.
    #[must_use]
    pub const fn config(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Config, message)
    }

    /// Creates a TCP connection error.
    #[must_use]
    pub const fn connect(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Connect, message)
    }

    /// Creates a TLS error.
    #[must_use]
    pub const fn tls(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Tls, message)
    }

    /// Creates an authentication error.
    #[must_use]
    pub const fn auth(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Auth, message)
    }

    /// Creates a timeout error.
    #[must_use]
    pub const fn timeout(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Timeout, message)
    }

    /// Creates a wire protocol error.
    #[must_use]
    pub const fn protocol(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Protocol, message)
    }

    /// Creates a server-rejected error with a pre-sanitized message containing no secrets or payloads.
    #[must_use]
    #[allow(dead_code)]
    pub(crate) fn server_sanitized(message: String) -> Self {
        Self {
            kind: MessagingErrorKind::Server,
            message: Cow::Owned(message),
        }
    }

    /// Creates a server-rejected error with a static message.
    #[must_use]
    pub const fn server(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Server, message)
    }

    /// Creates a limit-exceeded error.
    #[must_use]
    pub const fn limit(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Limit, message)
    }

    /// Creates a closed-resource error.
    #[must_use]
    pub const fn closed(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Closed, message)
    }

    /// Creates an I/O error.
    #[must_use]
    pub const fn io(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::Io, message)
    }

    /// Creates a not-found / no-responders error.
    #[must_use]
    #[allow(dead_code)]
    pub const fn not_found(message: &'static str) -> Self {
        Self::new(MessagingErrorKind::NotFound, message)
    }

    /// Returns the error category.
    #[must_use]
    pub const fn kind(&self) -> MessagingErrorKind {
        self.kind
    }

    /// Returns the redacted error message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}
