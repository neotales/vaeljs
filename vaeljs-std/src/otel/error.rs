//! Stable OTLP error codes and sanitized diagnostics.
//!
//! Errors never carry URLs, header values, payloads, collector text, or raw
//! library messages. They only expose a closed code, optional safe metadata,
//! and a fixed human-readable description.

use std::fmt;

use super::model::Signal;

/// Stable machine-readable OTLP error classification.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ErrorCode {
    /// Invalid option, protocol, limit, endpoint syntax, or header syntax.
    Config,
    /// Endpoint, loopback, cleartext, or credential-routing policy rejection.
    Policy,
    /// Host capability, slot, permit, or worker-thread creation failure.
    Unavailable,
    /// A configured installation or conflicting realm resource exists.
    AlreadyConfigured,
    /// Overlapping lifecycle control operation.
    Busy,
    /// Exporter is closing or closed, or the target handle is stale.
    Closed,
    /// Local queue/capacity/size loss.
    Overflow,
    /// Record or compression encoding failure.
    Encoding,
    /// Request or lifecycle budget expired.
    Timeout,
    /// DNS, connect, or socket I/O failure.
    Network,
    /// TLS verification, handshake, or configuration failure.
    Tls,
    /// Terminal HTTP status or retry exhaustion.
    Http,
    /// Invalid, mismatched, or malformed collector acknowledgement.
    Response,
    /// Collector accepted the request but explicitly rejected some items.
    Partial,
    /// Broken worker invariant, panic, or internal transport failure.
    Internal,
}

impl ErrorCode {
    /// Returns the stable `VAEL_OTEL_*` identifier string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Config => "VAEL_OTEL_CONFIG",
            Self::Policy => "VAEL_OTEL_POLICY",
            Self::Unavailable => "VAEL_OTEL_UNAVAILABLE",
            Self::AlreadyConfigured => "VAEL_OTEL_ALREADY_CONFIGURED",
            Self::Busy => "VAEL_OTEL_BUSY",
            Self::Closed => "VAEL_OTEL_CLOSED",
            Self::Overflow => "VAEL_OTEL_OVERFLOW",
            Self::Encoding => "VAEL_OTEL_ENCODING",
            Self::Timeout => "VAEL_OTEL_TIMEOUT",
            Self::Network => "VAEL_OTEL_NETWORK",
            Self::Tls => "VAEL_OTEL_TLS",
            Self::Http => "VAEL_OTEL_HTTP",
            Self::Response => "VAEL_OTEL_RESPONSE",
            Self::Partial => "VAEL_OTEL_PARTIAL",
            Self::Internal => "VAEL_OTEL_INTERNAL",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Sanitized OTLP error with only closed metadata and a fixed safe message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OtelError {
    code: ErrorCode,
    message: &'static str,
    signal: Option<Signal>,
    status: Option<u16>,
    rejected: Option<u64>,
}

impl OtelError {
    /// Creates an error with a closed code and fixed safe message.
    #[must_use]
    pub const fn new(code: ErrorCode, message: &'static str) -> Self {
        Self {
            code,
            message,
            signal: None,
            status: None,
            rejected: None,
        }
    }

    /// Attaches the affected signal to this error.
    #[must_use]
    pub const fn with_signal(mut self, signal: Signal) -> Self {
        self.signal = Some(signal);
        self
    }

    /// Attaches a terminal HTTP status to this error.
    #[must_use]
    pub const fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    /// Attaches an explicit rejected-item count to a partial error.
    #[must_use]
    pub const fn with_rejected(mut self, rejected: u64) -> Self {
        self.rejected = Some(rejected);
        self
    }

    /// Returns the stable error code.
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        self.code
    }

    /// Returns the affected signal, when known.
    #[must_use]
    pub const fn signal(&self) -> Option<Signal> {
        self.signal
    }

    /// Returns the terminal HTTP status, when applicable.
    #[must_use]
    pub const fn status(&self) -> Option<u16> {
        self.status
    }

    /// Returns the collector-rejected item count, when applicable.
    #[must_use]
    pub const fn rejected(&self) -> Option<u64> {
        self.rejected
    }

    /// Returns the fixed safe human-readable description.
    #[must_use]
    pub const fn message(&self) -> &'static str {
        self.message
    }
}

impl fmt::Display for OtelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for OtelError {}

pub(crate) const fn config_error(message: &'static str) -> OtelError {
    OtelError::new(ErrorCode::Config, message)
}

pub(crate) const fn policy_error(message: &'static str) -> OtelError {
    OtelError::new(ErrorCode::Policy, message)
}

pub(crate) const fn closed_error() -> OtelError {
    OtelError::new(ErrorCode::Closed, "exporter is closed")
}
