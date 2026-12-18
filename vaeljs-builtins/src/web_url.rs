//! Shared WHATWG URL parsing and component updates backing global `URL`.
//!
//! Enforces a strict [`MAX_URL_BYTES`] (`64 KiB`) input ceiling and rejects
//! embedded NUL bytes across both `parse_url` and `update_url`.

use std::fmt;

use url::Url;

/// Maximum input byte length accepted by [`parse_url`] and [`update_url`] (`64 KiB`).
pub const MAX_URL_BYTES: usize = 64 * 1024;

/// Parsed WHATWG URL components backing the native `URL` class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    /// Complete serialized URL (`url.href`).
    pub href: String,
    /// Serialized origin (`url.origin`).
    pub origin: String,
    /// Scheme including trailing colon (`"https:"`).
    pub protocol: String,
    /// Percent-encoded username (`url.username`).
    pub username: String,
    /// Percent-encoded password (`url.password`).
    pub password: String,
    /// Host and optional port (`"example.com:8080"` or `"example.com"`).
    pub host: String,
    /// Hostname without port (`"example.com"`).
    pub hostname: String,
    /// Decimal port string or `""`.
    pub port: String,
    /// Path component (`"/a/b"`).
    pub pathname: String,
    /// Query string including leading `"?"`, or `""`.
    pub search: String,
    /// Fragment including leading `"#"`, or `""`.
    pub hash: String,
}

/// Mutable URL component selector for [`update_url`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlComponent {
    /// Full URL string (`href`).
    Href,
    /// Scheme (`protocol`).
    Protocol,
    /// Username (`username`).
    Username,
    /// Password (`password`).
    Password,
    /// Host and optional port (`host`).
    Host,
    /// Hostname without port (`hostname`).
    Hostname,
    /// Port (`port`).
    Port,
    /// Path (`pathname`).
    Pathname,
    /// Query (`search`).
    Search,
    /// Fragment (`hash`).
    Hash,
}

impl UrlComponent {
    /// Parses a JS property name into a [`UrlComponent`].
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "href" => Some(Self::Href),
            "protocol" => Some(Self::Protocol),
            "username" => Some(Self::Username),
            "password" => Some(Self::Password),
            "host" => Some(Self::Host),
            "hostname" => Some(Self::Hostname),
            "port" => Some(Self::Port),
            "pathname" => Some(Self::Pathname),
            "search" => Some(Self::Search),
            "hash" => Some(Self::Hash),
            _ => None,
        }
    }
}

/// Typed error returned by [`parse_url`] and [`update_url`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebUrlError {
    /// Input exceeded [`MAX_URL_BYTES`].
    InputTooLarge {
        /// Maximum allowed byte length.
        limit: usize,
        /// Observed byte length.
        actual: usize,
    },
    /// Input could not be parsed or contained a NUL byte.
    InvalidUrl {
        /// Human-readable reason the URL was rejected.
        reason: &'static str,
    },
}

impl WebUrlError {
    /// Returns the stable error code (`"ERR_INVALID_URL"`).
    ///
    /// Matches Node.js and VaelJS `URL` error codes across both oversized and
    /// malformed inputs.
    #[must_use]
    pub const fn code(self) -> &'static str {
        "ERR_INVALID_URL"
    }
}

impl fmt::Display for WebUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge { limit, .. } => {
                write!(f, "URL input exceeds maximum length of {limit} bytes")
            }
            Self::InvalidUrl { reason } => write!(f, "invalid URL: {reason}"),
        }
    }
}

impl std::error::Error for WebUrlError {}

fn to_parsed_url(parsed: &Url) -> ParsedUrl {
    let hostname = parsed.host_str().unwrap_or("").to_owned();
    let port = parsed.port().map(|p| p.to_string()).unwrap_or_default();
    let host = if port.is_empty() {
        hostname.clone()
    } else {
        format!("{hostname}:{port}")
    };
    let search = match parsed.query() {
        Some(q) if !q.is_empty() => format!("?{q}"),
        _ => String::new(),
    };
    let hash = match parsed.fragment() {
        Some(f) if !f.is_empty() => format!("#{f}"),
        _ => String::new(),
    };
    ParsedUrl {
        href: parsed.as_str().to_owned(),
        origin: parsed.origin().ascii_serialization(),
        protocol: format!("{}:", parsed.scheme()),
        username: parsed.username().to_owned(),
        password: parsed.password().unwrap_or("").to_owned(),
        host,
        hostname,
        port,
        pathname: parsed.path().to_owned(),
        search,
        hash,
    }
}

fn validate_url_input(value: &str) -> Result<(), WebUrlError> {
    if value.len() > MAX_URL_BYTES {
        return Err(WebUrlError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: value.len(),
        });
    }
    if value.as_bytes().contains(&0) {
        return Err(WebUrlError::InvalidUrl {
            reason: "URL input must not contain a NUL byte",
        });
    }
    Ok(())
}

/// Parses `input` (optionally resolved against `base`) into a [`ParsedUrl`].
pub fn parse_url(input: &str, base: Option<&str>) -> Result<ParsedUrl, WebUrlError> {
    validate_url_input(input)?;
    let parsed = if let Some(base_str) = base {
        validate_url_input(base_str)?;
        let base_url = Url::parse(base_str).map_err(|_| WebUrlError::InvalidUrl {
            reason: "invalid base URL",
        })?;
        base_url.join(input).map_err(|_| WebUrlError::InvalidUrl {
            reason: "invalid URL",
        })?
    } else {
        Url::parse(input).map_err(|_| WebUrlError::InvalidUrl {
            reason: "invalid URL",
        })?
    };
    let result = to_parsed_url(&parsed);
    // Percent-encoding during serialization can expand the output past
    // the input ceiling; the stored `href` must never exceed it.
    if result.href.len() > MAX_URL_BYTES {
        return Err(WebUrlError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: result.href.len(),
        });
    }
    Ok(result)
}

fn is_non_file_special_scheme(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp")
}

fn can_clear_host(parsed: &Url) -> bool {
    parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && !is_non_file_special_scheme(parsed.scheme())
}

fn clear_host(parsed: &mut Url) -> bool {
    if !can_clear_host(parsed) {
        return false;
    }
    if parsed.scheme() == "file" {
        parsed.set_host(None).is_ok()
    } else {
        parsed.set_host(Some("")).is_ok()
    }
}

/// Parses the leading ASCII-digit prefix of a port setter value, matching
/// WHATWG/Node behavior: no leading digits (or an out-of-range prefix) is a
/// no-op, trailing non-digits are ignored (NURL-16).
fn parse_port_prefix(value: &str) -> Option<u16> {
    let mut port: u32 = 0;
    let mut seen_digit = false;
    for byte in value.bytes() {
        if !byte.is_ascii_digit() {
            break;
        }
        seen_digit = true;
        port = port * 10 + u32::from(byte - b'0');
        if port > 65_535 {
            return None;
        }
    }
    if seen_digit { Some(port as u16) } else { None }
}

fn truncate_host_value(value: &str, special: bool) -> &str {
    let end = value
        .find(|ch| matches!(ch, '/' | '?' | '#') || (special && ch == '\\'))
        .unwrap_or(value.len());
    &value[..end]
}

/// Updates one component on `href` and returns the re-serialized [`ParsedUrl`].
pub fn update_url(
    href: &str,
    component: UrlComponent,
    value: &str,
) -> Result<ParsedUrl, WebUrlError> {
    validate_url_input(href)?;
    validate_url_input(value)?;
    if component == UrlComponent::Href {
        return parse_url(value, None);
    }
    let mut parsed = Url::parse(href).map_err(|_| WebUrlError::InvalidUrl {
        reason: "invalid URL",
    })?;
    match component {
        UrlComponent::Href => unreachable!(),
        UrlComponent::Protocol => {
            let scheme = value.strip_suffix(':').unwrap_or(value);
            // The `url` crate refuses special -> `file:` whenever the URL
            // has an authority; WHATWG/Node only refuse it with credentials
            // or a port (NURL-16). The scheme match is ASCII
            // case-insensitive (`FILE:` works like `file:` in Node), and
            // the `url` crate's own localhost normalization is preserved.
            if scheme.eq_ignore_ascii_case("file")
                && is_non_file_special_scheme(parsed.scheme())
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.port().is_none()
                && let Some(rest) = parsed
                    .as_str()
                    .strip_prefix(&format!("{}:", parsed.scheme()))
                && let Ok(file_url) = Url::parse(&format!("file:{rest}"))
            {
                parsed = file_url;
            } else {
                let _ = parsed.set_scheme(scheme);
            }
        }
        UrlComponent::Username => {
            let _ = parsed.set_username(value);
        }
        UrlComponent::Password => {
            let pw = if value.is_empty() { None } else { Some(value) };
            let _ = parsed.set_password(pw);
        }
        UrlComponent::Host => {
            let special = is_non_file_special_scheme(parsed.scheme()) || parsed.scheme() == "file";
            let value = truncate_host_value(value, special);
            if let Some(colon) = value.rfind(':')
                && !value[colon + 1..].contains(']')
            {
                let host_part = &value[..colon];
                let port_part = &value[colon + 1..];
                if host_part.is_empty() {
                    if clear_host(&mut parsed) {
                        if port_part.is_empty() {
                            let _ = parsed.set_port(None);
                        } else if let Some(p) = parse_port_prefix(port_part) {
                            let _ = parsed.set_port(Some(p));
                        }
                    }
                } else if parsed.set_host(Some(host_part)).is_ok() {
                    if port_part.is_empty() {
                        let _ = parsed.set_port(None);
                    } else if let Some(p) = parse_port_prefix(port_part) {
                        let _ = parsed.set_port(Some(p));
                    }
                }
            } else if value.is_empty() {
                if clear_host(&mut parsed) {
                    let _ = parsed.set_port(None);
                }
            } else {
                // No replacement port in the new host value: WHATWG/Node
                // preserve the existing port (`example.net:8080` with
                // host set to `example.com` keeps `:8080`).
                let _ = parsed.set_host(Some(value));
            }
        }
        UrlComponent::Hostname => {
            let special = is_non_file_special_scheme(parsed.scheme()) || parsed.scheme() == "file";
            let value = truncate_host_value(value, special);
            if value.is_empty() {
                clear_host(&mut parsed);
            } else {
                let _ = parsed.set_host(Some(value));
            }
        }
        UrlComponent::Port => {
            if value.is_empty() {
                let _ = parsed.set_port(None);
            } else if let Some(p) = parse_port_prefix(value) {
                let _ = parsed.set_port(Some(p));
            }
        }
        UrlComponent::Pathname => {
            parsed.set_path(value);
        }
        UrlComponent::Search => {
            // A lone "?" keeps an empty query present (`http://x/p?`).
            if value.is_empty() {
                parsed.set_query(None);
            } else {
                let stripped = value.strip_prefix('?').unwrap_or(value);
                parsed.set_query(Some(stripped));
            }
        }
        UrlComponent::Hash => {
            if value.is_empty() {
                parsed.set_fragment(None);
            } else {
                let stripped = value.strip_prefix('#').unwrap_or(value);
                parsed.set_fragment(Some(stripped));
            }
        }
    }
    let result = to_parsed_url(&parsed);
    if result.href.len() > MAX_URL_BYTES {
        return Err(WebUrlError::InputTooLarge {
            limit: MAX_URL_BYTES,
            actual: result.href.len(),
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_host_and_hostname_updates_ignore_ports_credentials_and_special_schemes() {
        let res = update_url("sc://test:12/", UrlComponent::Host, "").unwrap();
        assert_eq!(res.href, "sc://test:12/");

        let res_hn = update_url("sc://test:12/", UrlComponent::Hostname, "").unwrap();
        assert_eq!(res_hn.href, "sc://test:12/");

        let res_auth = update_url("sc://user@test/", UrlComponent::Host, "").unwrap();
        assert_eq!(res_auth.href, "sc://user@test/");

        let res_http = update_url("http://example.com/", UrlComponent::Host, "").unwrap();
        assert_eq!(res_http.href, "http://example.com/");

        let res_clear = update_url("sc://test/path", UrlComponent::Host, "").unwrap();
        assert_eq!(res_clear.href, "sc:///path");

        let res_file = update_url("file://hi/x", UrlComponent::Host, "").unwrap();
        assert_eq!(res_file.href, "file:///x");
    }

    #[test]
    fn enforces_max_url_bytes_and_rejects_nul_bytes() {
        let prefix = "https://example.com/";
        let at_cap = format!("{prefix}{}", "a".repeat(MAX_URL_BYTES - prefix.len()));
        assert_eq!(at_cap.len(), MAX_URL_BYTES);
        assert_eq!(parse_url(&at_cap, None).unwrap().href.len(), MAX_URL_BYTES);

        let over_cap = format!("{at_cap}a");
        assert!(matches!(
            parse_url(&over_cap, None),
            Err(WebUrlError::InputTooLarge {
                limit: MAX_URL_BYTES,
                actual,
            }) if actual == MAX_URL_BYTES + 1
        ));
        assert!(matches!(
            parse_url("https://example.com/\0", None),
            Err(WebUrlError::InvalidUrl { .. })
        ));
        assert!(matches!(
            parse_url("/x", Some("https://example.com/\0")),
            Err(WebUrlError::InvalidUrl { .. })
        ));
        assert!(matches!(
            update_url("https://example.com/", UrlComponent::Pathname, "/a\0b"),
            Err(WebUrlError::InvalidUrl { .. })
        ));
    }

    #[test]
    fn parses_components_and_updates_all_fields() {
        let parsed = parse_url("https://u:p@example.com:8080/a/b?x=1#top", None).unwrap();
        assert_eq!(parsed.protocol, "https:");
        assert_eq!(parsed.username, "u");
        assert_eq!(parsed.password, "p");
        assert_eq!(parsed.host, "example.com:8080");
        assert_eq!(parsed.hostname, "example.com");
        assert_eq!(parsed.port, "8080");
        assert_eq!(parsed.pathname, "/a/b");
        assert_eq!(parsed.search, "?x=1");
        assert_eq!(parsed.hash, "#top");
        assert_eq!(parsed.origin, "https://example.com:8080");

        let rel = parse_url("../c?z=2", Some("https://example.com/a/b")).unwrap();
        assert_eq!(rel.href, "https://example.com/c?z=2");

        let updated = update_url(&parsed.href, UrlComponent::Search, "?y=9").unwrap();
        assert_eq!(updated.search, "?y=9");
        let cleared = update_url(&updated.href, UrlComponent::Hash, "").unwrap();
        assert_eq!(cleared.hash, "");
    }

    #[test]
    fn setter_edge_cases_match_node() {
        // http: -> file: with no credentials/port (NURL-16).
        let switched = update_url("http://x/p", UrlComponent::Protocol, "file").unwrap();
        assert_eq!(switched.href, "file://x/p");
        let refused = update_url("http://u:p@x:12/p", UrlComponent::Protocol, "file").unwrap();
        assert_eq!(refused.href, "http://u:p@x:12/p");

        // Lone delimiters keep an empty query/fragment present.
        let search = update_url("http://x/p", UrlComponent::Search, "?").unwrap();
        assert_eq!(search.href, "http://x/p?");
        let hash = update_url("http://x/p", UrlComponent::Hash, "#").unwrap();
        assert_eq!(hash.href, "http://x/p#");

        // Port setter uses the leading digit prefix only.
        let port = update_url("http://x/p", UrlComponent::Port, "+12").unwrap();
        assert_eq!(port.href, "http://x/p");
        let port = update_url("http://x/p", UrlComponent::Port, "8080+2").unwrap();
        assert_eq!(port.href, "http://x:8080/p");
        let port = update_url("http://x/p", UrlComponent::Port, "65536").unwrap();
        assert_eq!(port.href, "http://x/p");

        // Host setter truncates at path/query/fragment delimiters.
        let host = update_url(
            "http://example.net/path",
            UrlComponent::Host,
            "example.com/stuff",
        )
        .unwrap();
        assert_eq!(host.href, "http://example.com/path");
        let host = update_url(
            "http://example.net/path",
            UrlComponent::Host,
            "example.com:8080/stuff",
        )
        .unwrap();
        assert_eq!(host.href, "http://example.com:8080/path");
    }

    #[test]
    fn host_setter_preserves_port_and_file_transition_is_case_insensitive() {
        // Host setter without a replacement port preserves the port.
        let host = update_url(
            "http://example.net:8080/p",
            UrlComponent::Host,
            "example.com",
        )
        .unwrap();
        assert_eq!(host.href, "http://example.com:8080/p");
        assert_eq!(host.port, "8080");

        // `http` -> `file` matches ASCII-case-insensitively, and the
        // url crate's localhost handling is preserved.
        let switched = update_url("http://x/p", UrlComponent::Protocol, "FILE").unwrap();
        assert_eq!(switched.href, "file://x/p");
        let local = update_url("http://localhost/p", UrlComponent::Protocol, "file").unwrap();
        assert_eq!(local.href, "file:///p");
    }

    #[test]
    fn post_expansion_href_never_exceeds_max_url_bytes() {
        // 30k spaces encode to 90k `%20` bytes: input fits the cap,
        // serialized href does not.
        let value = format!("/{}", " ".repeat(30_000));
        assert!(matches!(
            update_url("https://example.com/", UrlComponent::Pathname, &value),
            Err(WebUrlError::InputTooLarge {
                limit: MAX_URL_BYTES,
                ..
            })
        ));
        let at_cap = "https://example.com/".to_owned() + &"a".repeat(40_000);
        let ok = update_url(&at_cap, UrlComponent::Hash, "x").unwrap();
        assert!(ok.href.len() <= MAX_URL_BYTES);
    }
}
