//! Client configuration, validation, and provider addressing for `vael:s3`.

use std::fmt;
use std::time::Duration;

use url::Url;
use zeroize::Zeroizing;

use crate::fetch::security::check_url_ssrf;
use crate::s3::error::{S3Error, S3ErrorCode};
use crate::s3::sign::encode_key_path;

/// Default buffered-read limit (`64 MiB`).
pub const DEFAULT_MAX_READ_BYTES: usize = 64 * 1024 * 1024;
/// Default multipart threshold (`8 MiB`).
pub const DEFAULT_MULTIPART_THRESHOLD_BYTES: usize = 8 * 1024 * 1024;
/// Default multipart part size (`8 MiB`).
pub const DEFAULT_PART_SIZE_BYTES: usize = 8 * 1024 * 1024;
/// Minimum accepted part size. Real S3 providers additionally require parts
/// of at least `5 MiB` except the last; this floor keeps local/test endpoints
/// configurable while still rejecting degenerate values.
pub const MIN_PART_SIZE_BYTES: usize = 1024;
/// Maximum accepted part size (`512 MiB`).
pub const MAX_PART_SIZE_BYTES: usize = 512 * 1024 * 1024;
/// Maximum parts per multipart upload.
pub const MAX_PART_COUNT: usize = 10_000;
/// Default `max-keys` for list operations.
pub const DEFAULT_MAX_KEYS: u32 = 1_000;

/// Addressing style resolved from [`AddressingStyle::Auto`] or set explicitly.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AddressingStyle {
    /// Virtual-hosted for standard AWS endpoints without dots in the bucket;
    /// path-style for custom endpoints and dotted buckets.
    #[default]
    Auto,
    /// `https://endpoint/<bucket>/<key>`.
    Path,
    /// `https://<bucket>.endpoint-host/<key>`.
    VirtualHosted,
}

impl AddressingStyle {
    /// Parses the JS-facing spellings (`"auto"`, `"path"`, `"virtual-hosted"`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "path" => Some(Self::Path),
            "virtual-hosted" | "virtual" => Some(Self::VirtualHosted),
            _ => None,
        }
    }

    /// Returns the JS-facing spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Path => "path",
            Self::VirtualHosted => "virtual-hosted",
        }
    }
}

/// Checksum algorithm selectable per client or per write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChecksumAlgorithm {
    /// CRC-32 (IEEE).
    Crc32,
    /// CRC-32C (Castagnoli).
    Crc32c,
    /// SHA-256.
    Sha256,
}

impl ChecksumAlgorithm {
    /// Parses `"crc32"`, `"crc32c"`, or `"sha256"`.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "crc32" => Some(Self::Crc32),
            "crc32c" => Some(Self::Crc32c),
            "sha256" => Some(Self::Sha256),
            _ => None,
        }
    }

    /// Returns the JS-facing spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crc32 => "crc32",
            Self::Crc32c => "crc32c",
            Self::Sha256 => "sha256",
        }
    }

    /// Returns the `x-amz-checksum-*` header name for this algorithm.
    #[must_use]
    pub const fn header_name(self) -> &'static str {
        match self {
            Self::Crc32 => "x-amz-checksum-crc32",
            Self::Crc32c => "x-amz-checksum-crc32c",
            Self::Sha256 => "x-amz-checksum-sha256",
        }
    }

    /// Computes the base64 checksum header value for `data`.
    #[must_use]
    pub fn compute(self, data: &[u8]) -> String {
        use base64::Engine;
        match self {
            Self::Crc32 => {
                let mut hasher = crc32fast::Hasher::new();
                hasher.update(data);
                base64::engine::general_purpose::STANDARD.encode(hasher.finalize().to_be_bytes())
            }
            Self::Crc32c => base64::engine::general_purpose::STANDARD
                .encode(crate::s3::sign::crc32c(data).to_be_bytes()),
            Self::Sha256 => {
                use sha2::Digest;
                base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(data))
            }
        }
    }
}

/// Whether checksums are sent unless explicitly requested per write.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ChecksumPolicy {
    /// Only send a checksum when the caller asks for one (default; broadest
    /// provider compatibility — R2/MinIO/Garage reject unknown checksums).
    #[default]
    WhenRequired,
    /// Always send the configured checksum algorithm.
    Always,
}

/// Full client configuration for the synchronous Rust core.
///
/// Credentials are stored in [`Zeroizing`] buffers and never appear in
/// `Debug` output, error messages, or serialized diagnostics.
#[derive(Clone)]
pub struct S3Config {
    /// Default bucket, when supplied on the client.
    pub bucket: Option<String>,
    /// Endpoint URL (validated); `None` selects the AWS global endpoint for
    /// the configured region.
    pub endpoint: Option<String>,
    /// Region (provider spellings such as `"auto"` are accepted).
    pub region: Option<String>,
    /// Access key id.
    pub access_key_id: Option<Zeroizing<String>>,
    /// Secret access key.
    pub secret_access_key: Option<Zeroizing<String>>,
    /// Optional session token.
    pub session_token: Option<Zeroizing<String>>,
    /// Explicit unauthenticated mode (public reads); signing is skipped.
    pub anonymous: bool,
    /// Requested addressing style.
    pub addressing_style: AddressingStyle,
    /// Explicit `forcePathStyle` override (wins over `addressing_style`).
    pub force_path_style: Option<bool>,
    /// Checksum policy.
    pub checksum_policy: ChecksumPolicy,
    /// Default checksum algorithm when sending checksums.
    pub checksum_algorithm: Option<ChecksumAlgorithm>,
    /// Sign `UNSIGNED-PAYLOAD` over HTTPS (default `true`).
    pub unsigned_payload: Option<bool>,
    /// Opt in to `http://` endpoints (local MinIO/LocalStack/RustFS).
    pub allow_insecure_http: bool,
    /// Opt in to loopback/RFC1918/ULA endpoints (SSRF guard bypass).
    pub allow_private_ips: bool,
    /// Per-request timeout.
    pub timeout: Duration,
    /// Connect timeout, forwarded to the transport `timeout_connect`.
    pub connect_timeout: Option<Duration>,
    /// Requester-pays mode default (`x-amz-request-payer: requester`).
    pub request_payer: bool,
    /// Buffered-read limit.
    pub max_read_bytes: usize,
    /// Multipart threshold in bytes.
    pub multipart_threshold: usize,
    /// Multipart part size in bytes.
    pub part_size: usize,
    /// Upload concurrency knob (validated `1..=16`; parts upload with bounded
    /// memory regardless).
    pub queue_size: usize,
    /// Automatic retries for retryable failures (`0..=8`).
    pub retry: u32,
}

impl Default for S3Config {
    fn default() -> Self {
        Self {
            bucket: None,
            endpoint: None,
            region: None,
            access_key_id: None,
            secret_access_key: None,
            session_token: None,
            anonymous: false,
            addressing_style: AddressingStyle::Auto,
            force_path_style: None,
            checksum_policy: ChecksumPolicy::WhenRequired,
            checksum_algorithm: None,
            unsigned_payload: None,
            allow_insecure_http: false,
            allow_private_ips: false,
            timeout: Duration::from_secs(30),
            connect_timeout: None,
            request_payer: false,
            max_read_bytes: DEFAULT_MAX_READ_BYTES,
            multipart_threshold: DEFAULT_MULTIPART_THRESHOLD_BYTES,
            part_size: DEFAULT_PART_SIZE_BYTES,
            queue_size: 4,
            retry: 2,
        }
    }
}

/// Renders an endpoint for `Debug` output with any embedded userinfo,
/// query, and fragment removed, so credentials can never be printed
/// even before validation rejects them.
fn endpoint_for_debug(endpoint: &Option<String>) -> Option<String> {
    endpoint.as_ref().map(|raw| {
        let mut text = raw.clone();
        if let Some(scheme_end) = text.find("://") {
            let rest = &text[scheme_end + 3..];
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let authority = &rest[..authority_end];
            if let Some(at) = authority.rfind('@') {
                let redacted = format!(
                    "{}[REDACTED]@{}",
                    &text[..scheme_end + 3],
                    &authority[at + 1..]
                );
                text = format!("{redacted}{}", &rest[authority_end..]);
            }
        }
        if let Some(cut) = text.find(['?', '#']) {
            text.truncate(cut);
        }
        text
    })
}

impl fmt::Debug for S3Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Config")
            .field("bucket", &self.bucket)
            .field("endpoint", &endpoint_for_debug(&self.endpoint))
            .field("region", &self.region)
            .field(
                "access_key_id",
                &self.access_key_id.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "secret_access_key",
                &self.secret_access_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("anonymous", &self.anonymous)
            .field("addressing_style", &self.addressing_style)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("allow_private_ips", &self.allow_private_ips)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// A validated endpoint plus its resolved region.
#[derive(Clone, Debug)]
pub struct ResolvedEndpoint {
    /// Parsed endpoint URL (no query/fragment/userinfo).
    pub url: Url,
    /// Resolved region used for SigV4 credential scope.
    pub region: String,
}

/// Validates a region strictly as an ASCII signing/host label: `1..=64`
/// characters of lowercase ASCII alphanumerics and hyphens, with no
/// leading or trailing hyphen. The region is interpolated into the
/// synthesized AWS endpoint host and the SigV4 credential scope, so
/// anything else (dots, slashes, uppercase, controls) could redirect
/// signed requests to an attacker-chosen authority. The provider
/// spelling `"auto"` passes.
pub fn validate_region(region: &str) -> Result<(), S3Error> {
    let valid = !region.is_empty()
        && region.len() <= 64
        && !region.starts_with('-')
        && !region.ends_with('-')
        && region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !valid {
        return Err(S3Error::invalid_option(
            "region must be 1-64 lowercase ASCII alphanumeric or hyphen characters, without leading or trailing hyphen",
        ));
    }
    Ok(())
}

/// Validates a bucket name strictly.
///
/// Rejects empty/oversized names, path or query separators
/// (`/ \ @ ? # :`), whitespace and control characters, `..`, and any
/// character that cannot appear in a host label (virtual-hosted style
/// embeds the bucket in the `Host` header). Buckets must start and end
/// with a lowercase letter or digit when they contain `.` or `-`.
pub fn validate_bucket(bucket: &str) -> Result<(), S3Error> {
    if bucket.is_empty() || bucket.len() > 63 {
        return Err(S3Error::invalid_option(
            "bucket must be between 1 and 63 characters",
        ));
    }
    let bytes = bucket.as_bytes();
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let last = bytes[bytes.len() - 1];
    let last_ok = last.is_ascii_lowercase() || last.is_ascii_digit();
    let chars_ok = bytes.iter().all(|b| {
        b.is_ascii_lowercase()
            || b.is_ascii_digit()
            || *b == b'-'
            || *b == b'.'
            || b.is_ascii_uppercase()
    });
    // Uppercase letters are tolerated for path-style providers but are
    // never valid in a virtual-hosted authority; `validate_bucket_host`
    // rejects them there. Path separators/query/host delimiters and
    // whitespace/control characters are always rejected.
    if !first_ok
        || !last_ok
        || !chars_ok
        || bucket.contains("..")
        || bucket.contains(['/', '\\', '@', '?', '#', ':', '_', ' ', '\t'])
        || bytes
            .iter()
            .any(|b| *b < 0x20 || *b == 0x7F || b.is_ascii_whitespace())
    {
        return Err(S3Error::invalid_option("bucket name is invalid"));
    }
    Ok(())
}

/// Validates a bucket that will be embedded in a virtual-hosted authority
/// (`<bucket>.endpoint-host`): lowercase DNS labels only, and no dots
/// (dotted buckets are path-style on AWS because of wildcard TLS).
pub fn validate_bucket_virtual_hosted(bucket: &str) -> Result<(), S3Error> {
    validate_bucket(bucket)?;
    if bucket.bytes().any(|b| b.is_ascii_uppercase()) || bucket.contains('.') {
        return Err(S3Error::invalid_option(
            "bucket name is invalid for virtual-hosted addressing (use path style for dotted or uppercase buckets)",
        ));
    }
    Ok(())
}

/// Validates a `versionId` value: non-empty when present, and free of
/// CR/LF/NUL and other control characters (it lands in query strings
/// and XML bodies).
pub fn validate_version_id(version_id: &str) -> Result<(), S3Error> {
    if version_id.is_empty() || version_id.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(S3Error::invalid_option(
            "versionId must be non-empty and must not contain control characters",
        ));
    }
    Ok(())
}

/// Validates an outbound HTTP header *value*: rejects CR, LF, and NUL
/// (header injection) plus any other control character. Tab is rejected
/// as well; legal values here never need it.
pub fn validate_header_value(value: &str) -> Result<(), S3Error> {
    if value.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(S3Error::invalid_option(
            "header values must not contain CR, LF, NUL, or other control characters",
        ));
    }
    Ok(())
}

/// Validates an outbound HTTP header *name* (including `x-amz-meta-*`
/// suffixes): RFC 9110 token characters only.
pub fn validate_header_name(name: &str) -> Result<(), S3Error> {
    if name.is_empty()
        || !name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
    {
        return Err(S3Error::invalid_option("header name is invalid"));
    }
    Ok(())
}

/// Validates an object key.
pub fn validate_key(key: &str) -> Result<(), S3Error> {
    if key.is_empty() {
        return Err(S3Error::invalid_option("key must not be empty"));
    }
    if key.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
        return Err(S3Error::invalid_option(
            "key must not contain NUL, CR, or LF",
        ));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> S3Error {
    S3Error::invalid_option(message)
}

fn infer_region(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    // s3.<region>.amazonaws.com / s3.amazonaws.com / <bucket>.s3.<region>...
    let labels: Vec<&str> = host.split('.').collect();
    if host.ends_with(".amazonaws.com") || host == "amazonaws.com" {
        for (i, label) in labels.iter().enumerate() {
            if *label == "s3" && i + 1 < labels.len() && labels[i + 1] != "amazonaws" {
                return Some(labels[i + 1].to_owned());
            }
        }
        return Some("us-east-1".to_owned());
    }
    if host.ends_with(".r2.cloudflarestorage.com") || host == "storage.googleapis.com" {
        return Some("auto".to_owned());
    }
    for suffix in [
        ".backblazeb2.com",
        ".wasabisys.com",
        ".digitaloceanspaces.com",
    ] {
        if host.ends_with(suffix) {
            // s3.<region>.backblazeb2.com / <region>.digitaloceanspaces.com
            if labels.first() == Some(&"s3") {
                return labels.get(1).map(|s| (*s).to_owned());
            }
            return labels.first().map(|s| (*s).to_owned());
        }
    }
    None
}

impl S3Config {
    /// Validates this configuration fail-closed.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_S3_INVALID_OPTION` for malformed options,
    /// `VAEL_S3_INSECURE_TRANSPORT` for `http://` without the explicit opt-in,
    /// and `VAEL_S3_SSRF_BLOCKED` for literal private/loopback endpoints
    /// without `allow_private_ips`.
    pub fn validate(&self) -> Result<(), S3Error> {
        if let Some(bucket) = &self.bucket {
            validate_bucket(bucket)?;
        }
        if let Some(region) = &self.region {
            validate_region(region)?;
        }
        if self.timeout.is_zero() || self.timeout > Duration::from_secs(600) {
            return Err(invalid("timeout must be > 0 and <= 600 seconds"));
        }
        if let Some(connect) = self.connect_timeout
            && (connect.is_zero() || connect > Duration::from_secs(600))
        {
            return Err(invalid("connectTimeoutMs must be > 0 and <= 600 seconds"));
        }
        if self.max_read_bytes == 0 || self.max_read_bytes > 512 * 1024 * 1024 {
            return Err(invalid("max_read_bytes must be between 1 and 512 MiB"));
        }
        validate_part_size(self.part_size)?;
        if self.multipart_threshold == 0 {
            return Err(invalid("multipart_threshold must be greater than zero"));
        }
        if !(1..=16).contains(&self.queue_size) {
            return Err(invalid("queue_size must be between 1 and 16"));
        }
        if self.retry > 8 {
            return Err(invalid("retry must be at most 8"));
        }
        if !self.anonymous {
            let have_id = self
                .access_key_id
                .as_ref()
                .is_some_and(|v| !v.trim().is_empty());
            let have_secret = self
                .secret_access_key
                .as_ref()
                .is_some_and(|v| !v.trim().is_empty());
            if !have_id || !have_secret {
                return Err(invalid(
                    "access_key_id and secret_access_key are required (or set anonymous: true)",
                ));
            }
        }
        if let Some(endpoint) = &self.endpoint {
            let url = parse_endpoint(endpoint)?;
            check_endpoint_security(&url, self.allow_insecure_http, self.allow_private_ips)?;
        }
        Ok(())
    }

    /// Resolves the effective endpoint URL and region after validation.
    ///
    /// # Errors
    ///
    /// Propagates validation errors from [`Self::validate`].
    pub fn resolved_endpoint(&self) -> Result<ResolvedEndpoint, S3Error> {
        self.validate()?;
        let raw = self.endpoint.clone().unwrap_or_else(|| {
            let region = self
                .region
                .clone()
                .unwrap_or_else(|| "us-east-1".to_owned());
            if region == "auto" {
                "https://s3.amazonaws.com".to_owned()
            } else {
                format!("https://s3.{region}.amazonaws.com")
            }
        });
        let url = parse_endpoint(&raw)?;
        let region = self
            .region
            .clone()
            .or_else(|| infer_region(&url))
            .unwrap_or_else(|| "us-east-1".to_owned());
        // A region inferred from a crafted endpoint host is held to the
        // same label rules as an explicit one before it is signed with.
        validate_region(&region)
            .map_err(|_| invalid("region inferred from endpoint is not a valid signing label"))?;
        Ok(ResolvedEndpoint { url, region })
    }
}

/// Validates a multipart part size.
pub fn validate_part_size(part_size: usize) -> Result<(), S3Error> {
    if !(MIN_PART_SIZE_BYTES..=MAX_PART_SIZE_BYTES).contains(&part_size) {
        return Err(S3Error::invalid_option(format!(
            "part_size must be between {MIN_PART_SIZE_BYTES} and {MAX_PART_SIZE_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Parses and structurally validates an endpoint URL.
pub fn parse_endpoint(raw: &str) -> Result<Url, S3Error> {
    if raw.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err(invalid("endpoint must not contain CR, LF, or NUL"));
    }
    let mut url = Url::parse(raw).map_err(|_| invalid("endpoint is not a valid URL"))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(invalid("endpoint scheme must be http or https"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid("endpoint must not contain embedded credentials"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid("endpoint must not contain a query or fragment"));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(invalid("endpoint must include a host"));
    }
    url.set_fragment(None);
    Ok(url)
}

/// Enforces HTTPS-only and SSRF policy for an endpoint URL.
pub fn check_endpoint_security(
    url: &Url,
    allow_insecure_http: bool,
    allow_private_ips: bool,
) -> Result<(), S3Error> {
    if url.scheme() == "http" && !allow_insecure_http {
        return Err(S3Error::new(
            S3ErrorCode::InsecureTransport,
            "http:// endpoints require allow_insecure_http: true",
        ));
    }
    check_url_ssrf(url, allow_private_ips).map_err(|_| {
        S3Error::new(
            S3ErrorCode::SsrfBlocked,
            "endpoint host is blocked by SSRF policy (allow_private_ips required for local endpoints)",
        )
    })
}

/// The wire target for one bucket/key operation after addressing resolution.
#[derive(Clone, Debug)]
pub struct AddressedTarget {
    /// Full request URL without query string.
    pub url: String,
    /// `scheme://authority` host header value (with non-default port).
    pub authority: String,
    /// Canonical (percent-encoded) URI path.
    pub canonical_uri: String,
    /// Whether path-style addressing was used.
    pub path_style: bool,
    /// Resolved region (carried for signing convenience).
    pub region: String,
}

fn authority_of(url: &Url) -> String {
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => {
            let default_port =
                (url.scheme() == "https" && port == 443) || (url.scheme() == "http" && port == 80);
            if default_port {
                host.to_owned()
            } else if host.contains(':') {
                format!("[{host}]:{port}")
            } else {
                format!("{host}:{port}")
            }
        }
        (Some(host), None) => {
            if host.contains(':') {
                format!("[{host}]")
            } else {
                host.to_owned()
            }
        }
        _ => String::new(),
    }
}

/// Whether `bucket` addresses path-style for this endpoint/config.
#[must_use]
pub fn is_path_style(endpoint: &ResolvedEndpoint, config: &S3Config, bucket: &str) -> bool {
    let host = endpoint.url.host_str().unwrap_or_default();
    match config.force_path_style {
        Some(true) => true,
        Some(false) => false,
        None => match config.addressing_style {
            AddressingStyle::Path => true,
            AddressingStyle::VirtualHosted => false,
            AddressingStyle::Auto => !(host.ends_with(".amazonaws.com") && !bucket.contains('.')),
        },
    }
}

/// Resolves addressing for `bucket`/`key` against `endpoint`.
///
/// `auto`: virtual-hosted on standard `*.amazonaws.com` endpoints when the
/// bucket has no dots; path-style on custom endpoints (MinIO/R2/Garage/Ceph/
/// B2/LocalStack/RustFS/GCS) and for dotted buckets. Explicit styles and
/// `force_path_style` override.
#[must_use]
pub fn address(
    endpoint: &ResolvedEndpoint,
    config: &S3Config,
    bucket: &str,
    key: Option<&str>,
) -> AddressedTarget {
    let url = &endpoint.url;
    let host = url.host_str().unwrap_or_default();
    let path_style = is_path_style(endpoint, config, bucket);
    let base_path = url.path().trim_end_matches('/');
    let authority = if path_style {
        authority_of(url)
    } else {
        let default_port = match url.port() {
            Some(443) if url.scheme() == "https" => true,
            Some(80) if url.scheme() == "http" => true,
            Some(_) => false,
            None => true,
        };
        let host_part = format!("{bucket}.{host}");
        match url.port() {
            Some(port) if !default_port => {
                if host.contains(':') {
                    format!("[{host_part}]:{port}")
                } else {
                    format!("{host_part}:{port}")
                }
            }
            _ => host_part,
        }
    };
    let mut canonical_uri = String::new();
    if !base_path.is_empty() && base_path != "/" {
        canonical_uri.push_str(&crate::s3::sign::uri_encode(
            base_path.trim_start_matches('/'),
            false,
        ));
        canonical_uri.insert(0, '/');
    }
    if path_style {
        canonical_uri.push('/');
        canonical_uri.push_str(&crate::s3::sign::uri_encode(bucket, true));
    }
    if let Some(key) = key {
        canonical_uri.push('/');
        canonical_uri.push_str(&encode_key_path(key));
    }
    if canonical_uri.is_empty() {
        canonical_uri.push('/');
    }
    let url_string = format!("{}://{}{}", url.scheme(), authority, canonical_uri);
    AddressedTarget {
        url: url_string,
        authority,
        canonical_uri,
        path_style,
        region: endpoint.region.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_bucket_validation() {
        for bad in [
            "",
            "a/b",
            "a\\b",
            "a@b",
            "a?b",
            "a#b",
            "a b",
            "a\tb",
            "a..b",
            "..",
            "-lead",
            "trail-",
            "under_score",
            "colon:name",
        ] {
            assert!(
                validate_bucket(bad).is_err(),
                "bucket {bad:?} must be rejected"
            );
        }
        for good in ["bkt", "my-bucket", "my.bucket", "abc123"] {
            assert!(validate_bucket(good).is_ok(), "bucket {good:?} must pass");
        }
        assert!(validate_bucket("x".repeat(64).as_str()).is_err());
        // Virtual-hosted forbids dots and uppercase.
        assert!(validate_bucket_virtual_hosted("my.bucket").is_err());
        assert!(validate_bucket_virtual_hosted("MyBucket").is_err());
        assert!(validate_bucket_virtual_hosted("plain-bucket").is_ok());
    }

    #[test]
    fn region_validation() {
        for good in ["us-east-1", "auto", "eu-central-1", "a", "x1"] {
            assert!(validate_region(good).is_ok(), "region {good:?} must pass");
        }
        for bad in [
            "",
            "-lead",
            "trail-",
            "UPPER",
            "has.dot",
            "has/slash",
            "has space",
            "a\rb",
            "under_score",
        ] {
            assert!(
                validate_region(bad).is_err(),
                "region {bad:?} must be rejected"
            );
        }
        assert!(validate_region(&"x".repeat(65)).is_err());
        // Config validation applies it before any endpoint synthesis.
        let cfg = S3Config {
            region: Some("bad.region".to_owned()),
            access_key_id: Some(Zeroizing::new("AK".to_owned())),
            secret_access_key: Some(Zeroizing::new("SK".to_owned())),
            ..S3Config::default()
        };
        assert_eq!(cfg.validate().unwrap_err().code, S3ErrorCode::InvalidOption);
    }

    #[test]
    fn endpoint_debug_never_prints_userinfo() {
        let cfg = S3Config {
            endpoint: Some("https://user:p4ssw0rd@example.com:9000/base?x=1#frag".to_owned()),
            ..S3Config::default()
        };
        let rendered = format!("{cfg:?}");
        assert!(
            !rendered.contains("p4ssw0rd"),
            "debug leaked password: {rendered}"
        );
        assert!(
            !rendered.contains("user"),
            "debug leaked username: {rendered}"
        );
        assert!(
            rendered.contains("[REDACTED]@example.com"),
            "debug endpoint shape: {rendered}"
        );
    }

    #[test]
    fn header_and_version_validation() {
        assert!(validate_header_value("text/plain; charset=utf-8").is_ok());
        for bad in ["a\rb", "a\nb", "a\0b", "a\u{1}b", "a\u{7f}b"] {
            assert!(validate_header_value(bad).is_err(), "header {bad:?}");
            assert!(validate_version_id(bad).is_err(), "version {bad:?}");
        }
        assert!(validate_version_id("v-123.abc").is_ok());
        assert!(validate_version_id("").is_err());
        assert!(validate_header_name("x-amz-meta-owner").is_ok());
        assert!(validate_header_name("bad name").is_err());
        assert!(validate_header_name("bad\r\nname").is_err());
    }
}
