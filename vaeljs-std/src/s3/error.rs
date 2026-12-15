//! Structured, credential-redacted error type for `vael:s3`.

use std::fmt;

use serde::Serialize;

/// Machine-readable classification for [`S3Error`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize)]
#[non_exhaustive]
pub enum S3ErrorCode {
    /// Invalid client or call option.
    InvalidOption,
    /// Authentication failed (`401`, `SignatureDoesNotMatch`, bad key).
    Auth,
    /// Object or bucket not found.
    NotFound,
    /// Access denied (`403`).
    AccessDenied,
    /// Conditional request precondition failed (`412`).
    Precondition,
    /// Conflict (`409`).
    Conflict,
    /// Forbidden.
    Forbidden,
    /// Rate limited (`429`, `SlowDown`).
    RateLimited,
    /// Unexpected HTTP status without a recognised S3 code.
    HttpStatus,
    /// Blocked by the SSRF guard.
    SsrfBlocked,
    /// Plain HTTP attempted without `allow_insecure_http`.
    InsecureTransport,
    /// DNS resolution timed out.
    DnsTimeout,
    /// Request timed out.
    Timeout,
    /// Transport/network failure.
    Network,
    /// Operation aborted via cancellation token or `AbortSignal`.
    Aborted,
    /// A configured size/count limit was exceeded.
    Limit,
    /// The service returned an error status or embedded S3 `<Error>`.
    Service,
    /// Response body exceeded the configured byte budget.
    BodyTooLarge,
    /// Response was not well-formed or expected S3 XML.
    MalformedResponse,
    /// Checksum verification failed.
    ChecksumMismatch,
    /// Multipart upload failed.
    Multipart,
    /// Response body is not valid UTF-8.
    InvalidUtf8,
    /// Response body is not valid JSON.
    InvalidJson,
    /// Client or writer already closed.
    Closed,
}

impl S3ErrorCode {
    /// Returns the stable `VAEL_S3_*` identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidOption => "VAEL_S3_INVALID_OPTION",
            Self::Auth => "VAEL_S3_AUTH",
            Self::NotFound => "VAEL_S3_NOT_FOUND",
            Self::AccessDenied => "VAEL_S3_ACCESS_DENIED",
            Self::Precondition => "VAEL_S3_PRECONDITION",
            Self::Conflict => "VAEL_S3_CONFLICT",
            Self::Forbidden => "VAEL_S3_FORBIDDEN",
            Self::RateLimited => "VAEL_S3_RATE_LIMITED",
            Self::HttpStatus => "VAEL_S3_HTTP_STATUS",
            Self::SsrfBlocked => "VAEL_S3_SSRF_BLOCKED",
            Self::InsecureTransport => "VAEL_S3_INSECURE_TRANSPORT",
            Self::DnsTimeout => "VAEL_S3_DNS_TIMEOUT",
            Self::Timeout => "VAEL_S3_TIMEOUT",
            Self::Network => "VAEL_S3_NETWORK",
            Self::Aborted => "VAEL_S3_ABORTED",
            Self::Limit => "VAEL_S3_LIMIT",
            Self::Service => "VAEL_S3_SERVICE",
            Self::BodyTooLarge => "VAEL_S3_BODY_TOO_LARGE",
            Self::MalformedResponse => "VAEL_S3_MALFORMED_RESPONSE",
            Self::ChecksumMismatch => "VAEL_S3_CHECKSUM_MISMATCH",
            Self::Multipart => "VAEL_S3_MULTIPART",
            Self::InvalidUtf8 => "VAEL_S3_INVALID_UTF8",
            Self::InvalidJson => "VAEL_S3_INVALID_JSON",
            Self::Closed => "VAEL_S3_CLOSED",
        }
    }
}

impl fmt::Display for S3ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Redacted S3 error. Messages never contain credentials, `Authorization`
/// values, or signed-query signatures.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct S3Error {
    /// Machine-readable code.
    pub code: S3ErrorCode,
    /// Human-readable, redacted message.
    pub message: Box<str>,
    /// HTTP status, when the failure came from a response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// S3 XML `<Code>` value, when present.
    #[serde(rename = "s3Code", skip_serializing_if = "Option::is_none")]
    pub s3_code: Option<Box<str>>,
    /// `x-amz-request-id` / XML `RequestId`, when present.
    #[serde(rename = "requestId", skip_serializing_if = "Option::is_none")]
    pub request_id: Option<Box<str>>,
    /// `x-amz-id-2` / XML `HostId`, when present.
    #[serde(rename = "hostId", skip_serializing_if = "Option::is_none")]
    pub host_id: Option<Box<str>>,
    /// Bucket involved, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bucket: Option<Box<str>>,
    /// Key involved, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<Box<str>>,
    /// Whether retrying may succeed.
    pub retryable: bool,
    /// `Retry-After` hint in milliseconds, when present.
    #[serde(rename = "retryAfterMs", skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

impl S3Error {
    /// Creates an error with no HTTP/S3 context.
    #[must_use]
    pub fn new(code: S3ErrorCode, message: impl Into<String>) -> Self {
        let retryable = matches!(
            code,
            S3ErrorCode::RateLimited
                | S3ErrorCode::Timeout
                | S3ErrorCode::DnsTimeout
                | S3ErrorCode::Network
        );
        Self {
            code,
            message: Box::from(message.into()),
            status: None,
            s3_code: None,
            request_id: None,
            host_id: None,
            bucket: None,
            key: None,
            retryable,
            retry_after_ms: None,
        }
    }

    /// Creates an `VAEL_S3_INVALID_OPTION` error.
    #[must_use]
    pub fn invalid_option(message: impl Into<String>) -> Self {
        Self::new(S3ErrorCode::InvalidOption, message)
    }

    /// Attaches bucket/key context (both are caller-supplied, non-secret).
    #[must_use]
    pub fn with_context(mut self, bucket: Option<&str>, key: Option<&str>) -> Self {
        self.bucket = bucket.map(Box::from);
        self.key = key.map(Box::from);
        self
    }
}

impl fmt::Display for S3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for S3Error {}

/// `Result` alias for S3 operations.
pub type S3Result<T> = Result<T, S3Error>;
