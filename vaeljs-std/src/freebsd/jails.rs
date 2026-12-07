//! FreeBSD jail state inspection (`sysctlbyname`) and `jls --libxo=json`
//! enumeration (`vael:freebsd/jails`).

use std::collections::BTreeMap;

use super::FreeBsdError;

/// Maximum accepted jail name or JID string length in bytes.
pub const MAX_JAIL_ID_BYTES: usize = 256;

/// Maximum `jls --libxo=json` payload size (`4 MiB`).
pub const MAX_JLS_JSON_BYTES: usize = 4 * 1024 * 1024;

/// Maximum JSON nesting depth accepted by [`parse_jls_json`].
const MAX_JSON_DEPTH: usize = 32;

/// Descriptor for a running FreeBSD jail parsed from `jls --libxo=json -v`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JailInfo {
    /// Numeric jail ID (`jid`).
    pub jid: i32,
    /// Jail name (`name`).
    pub name: String,
    /// Configured jail hostname (`host.hostname`).
    pub host_hostname: Option<String>,
    /// Jail root filesystem path (`path`).
    pub path: Option<String>,
    /// Assigned IPv4 addresses (`ip4.addr`).
    pub ipv4: Vec<String>,
    /// Assigned IPv6 addresses (`ip6.addr`).
    pub ipv6: Vec<String>,
    /// Jail lifecycle state (`state`) when reported.
    pub state: Option<String>,
    /// Flat string representation of all parsed attributes.
    pub raw: BTreeMap<String, String>,
}

/// Validates a FreeBSD jail name or numeric JID string
/// (`[A-Za-z0-9_.\-]+`, never starting with `'-'` or `'.'`, no `".."`).
///
/// # Errors
///
/// Returns [`FreeBsdError::InvalidInput`] if validation fails.
pub fn validate_jail_identifier(id: &str) -> Result<(), FreeBsdError> {
    if id.is_empty() {
        return Err(FreeBsdError::InvalidInput(
            "jail identifier must not be empty",
        ));
    }
    if id.len() > MAX_JAIL_ID_BYTES {
        return Err(FreeBsdError::InvalidInput(
            "jail identifier exceeds max length",
        ));
    }
    if id.starts_with('-') || id.starts_with('.') {
        return Err(FreeBsdError::InvalidInput(
            "jail identifier must not start with '-' or '.'",
        ));
    }
    if id.contains("..") {
        return Err(FreeBsdError::InvalidInput(
            "jail identifier must not contain '..'",
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(FreeBsdError::InvalidInput(
            "jail identifier contains disallowed characters",
        ));
    }
    Ok(())
}

/// Returns `true` when FreeBSD jail inspection is available on this host.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "freebsd")
}

/// Returns `true` if the current process is executing inside a FreeBSD jail
/// (`sysctlbyname("security.jail.jailed") != 0`).
///
/// # Errors
///
/// Returns [`FreeBsdError::UnsupportedPlatform`] on non-FreeBSD targets or
/// [`FreeBsdError`] on `sysctlbyname` failure.
pub fn is_jailed() -> Result<bool, FreeBsdError> {
    #[cfg(target_os = "freebsd")]
    {
        Ok(freebsd_impl::sysctl_i32(c"security.jail.jailed")? != 0)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Returns the current FreeBSD jail ID (`0` on the host, `> 0` inside a jail)
/// via `sysctlbyname("security.jail.jid")`.
///
/// # Errors
///
/// Returns [`FreeBsdError::UnsupportedPlatform`] on non-FreeBSD targets or
/// [`FreeBsdError`] on `sysctlbyname` failure.
pub fn current_jid() -> Result<i32, FreeBsdError> {
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::sysctl_i32(c"security.jail.jid")
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Lists all active FreeBSD jails via argv-only `jls --libxo=json -v`.
///
/// # Errors
///
/// Returns [`FreeBsdError::UnsupportedPlatform`] on non-FreeBSD targets or
/// [`FreeBsdError`] on command/JSON failure.
pub fn list() -> Result<Vec<JailInfo>, FreeBsdError> {
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::list()
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Queries a specific FreeBSD jail by numeric JID or name via
/// `jls --libxo=json -v -j <jid_or_name>`.
///
/// Returns `Ok(None)` when the jail does not exist.
///
/// # Errors
///
/// Returns [`FreeBsdError::InvalidInput`] on invalid identifier,
/// [`FreeBsdError::UnsupportedPlatform`] on non-FreeBSD targets, or
/// [`FreeBsdError`] on command/JSON failure.
pub fn get(jid_or_name: &str) -> Result<Option<JailInfo>, FreeBsdError> {
    validate_jail_identifier(jid_or_name)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::get(jid_or_name)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        Err(FreeBsdError::UnsupportedPlatform)
    }
}

/// Parses `jls --libxo=json -v` output into [`JailInfo`] records.
///
/// Uses a bounded pure-Rust JSON parser (zero external crate dependencies).
///
/// # Errors
///
/// Returns [`FreeBsdError::LimitExceeded`] if input exceeds
/// [`MAX_JLS_JSON_BYTES`] or depth bounds, or [`FreeBsdError::InvalidFormat`]
/// on malformed JSON.
pub fn parse_jls_json(text: &str) -> Result<Vec<JailInfo>, FreeBsdError> {
    if text.len() > MAX_JLS_JSON_BYTES {
        return Err(FreeBsdError::LimitExceeded("jls JSON exceeds 4 MiB limit"));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let val = json::parse(trimmed)?;
    let Some(root) = val.as_object() else {
        return Err(FreeBsdError::InvalidFormat(
            "jls JSON root must be an object",
        ));
    };
    let Some(info_val) = root.get("jail-information") else {
        return Err(FreeBsdError::InvalidFormat(
            "jls JSON missing 'jail-information'",
        ));
    };
    let Some(info_obj) = info_val.as_object() else {
        return Err(FreeBsdError::InvalidFormat(
            "jls JSON 'jail-information' must be an object",
        ));
    };
    let Some(jail_val) = info_obj.get("jail") else {
        return Ok(Vec::new());
    };
    let Some(jail_arr) = jail_val.as_array() else {
        return Err(FreeBsdError::InvalidFormat(
            "jls JSON 'jail' must be an array",
        ));
    };

    let mut out = Vec::with_capacity(jail_arr.len());
    for item in jail_arr {
        let Some(obj) = item.as_object() else {
            return Err(FreeBsdError::InvalidFormat("jail entry must be an object"));
        };
        out.push(decode_jail_object(obj)?);
    }
    Ok(out)
}

fn decode_jail_object(obj: &BTreeMap<String, json::Value>) -> Result<JailInfo, FreeBsdError> {
    let mut raw = BTreeMap::new();
    for (k, v) in obj {
        raw.insert(k.clone(), v.to_compact_string());
    }
    let jid = match obj.get("jid") {
        Some(json::Value::Number(n)) => n
            .parse::<i32>()
            .map_err(|_| FreeBsdError::InvalidFormat("invalid numeric jail jid"))?,
        Some(json::Value::String(s)) => s
            .trim()
            .parse::<i32>()
            .map_err(|_| FreeBsdError::InvalidFormat("invalid string jail jid"))?,
        _ => return Err(FreeBsdError::InvalidFormat("jail entry missing 'jid'")),
    };
    let name = obj
        .get("name")
        .and_then(json::Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| jid.to_string());
    let host_hostname = obj
        .get("host.hostname")
        .or_else(|| obj.get("hostname"))
        .and_then(json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let path = obj
        .get("path")
        .and_then(json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let state = obj
        .get("state")
        .and_then(json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let ipv4 = extract_ip_list(obj.get("ip4.addr"));
    let ipv6 = extract_ip_list(obj.get("ip6.addr"));

    Ok(JailInfo {
        jid,
        name,
        host_hostname,
        path,
        ipv4,
        ipv6,
        state,
        raw,
    })
}

fn extract_ip_list(val: Option<&json::Value>) -> Vec<String> {
    match val {
        Some(json::Value::String(s)) => s
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty() && *p != "-")
            .map(ToOwned::to_owned)
            .collect(),
        Some(json::Value::Array(arr)) => arr
            .iter()
            .filter_map(json::Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty() && *p != "-")
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Bounded pure-Rust JSON value parser (internal to `freebsd::jails` so the
/// `freebsd` Cargo feature carries zero `serde`/`serde_json` dependencies).
mod json {
    use std::collections::BTreeMap;

    use super::{FreeBsdError, MAX_JSON_DEPTH};

    #[derive(Debug, Clone)]
    pub(super) enum Value {
        Null,
        Bool(bool),
        Number(String),
        String(String),
        Array(Vec<Value>),
        Object(BTreeMap<String, Value>),
    }

    impl Value {
        pub(super) fn as_object(&self) -> Option<&BTreeMap<String, Self>> {
            match self {
                Self::Object(map) => Some(map),
                _ => None,
            }
        }

        pub(super) fn as_array(&self) -> Option<&[Self]> {
            match self {
                Self::Array(arr) => Some(arr),
                _ => None,
            }
        }

        pub(super) fn as_str(&self) -> Option<&str> {
            match self {
                Self::String(s) => Some(s),
                _ => None,
            }
        }

        pub(super) fn to_compact_string(&self) -> String {
            match self {
                Self::Null => "null".to_owned(),
                Self::Bool(b) => b.to_string(),
                Self::Number(n) => n.clone(),
                Self::String(s) => s.clone(),
                Self::Array(arr) => arr
                    .iter()
                    .map(Self::to_compact_string)
                    .collect::<Vec<_>>()
                    .join(","),
                Self::Object(_) => "[object]".to_owned(),
            }
        }
    }

    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len()
                && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
            {
                self.pos += 1;
            }
        }

        fn peek(&mut self) -> Option<u8> {
            self.skip_ws();
            self.bytes.get(self.pos).copied()
        }

        fn parse_value(&mut self, depth: usize) -> Result<Value, FreeBsdError> {
            if depth > MAX_JSON_DEPTH {
                return Err(FreeBsdError::LimitExceeded("jls JSON nesting too deep"));
            }
            let Some(ch) = self.peek() else {
                return Err(FreeBsdError::InvalidFormat("unexpected EOF in jls JSON"));
            };
            match ch {
                b'{' => self.parse_object(depth + 1),
                b'[' => self.parse_array(depth + 1),
                b'"' => self.parse_string().map(Value::String),
                b't' => self.expect_literal(b"true", Value::Bool(true)),
                b'f' => self.expect_literal(b"false", Value::Bool(false)),
                b'n' => self.expect_literal(b"null", Value::Null),
                b'-' | b'0'..=b'9' => self.parse_number(),
                _ => Err(FreeBsdError::InvalidFormat("unexpected token in jls JSON")),
            }
        }

        fn expect_literal(&mut self, lit: &[u8], val: Value) -> Result<Value, FreeBsdError> {
            if self.bytes[self.pos..].starts_with(lit) {
                self.pos += lit.len();
                Ok(val)
            } else {
                Err(FreeBsdError::InvalidFormat("invalid JSON literal"))
            }
        }

        fn parse_number(&mut self) -> Result<Value, FreeBsdError> {
            let start = self.pos;
            while self.pos < self.bytes.len()
                && matches!(
                    self.bytes[self.pos],
                    b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                )
            {
                self.pos += 1;
            }
            let s = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| FreeBsdError::InvalidFormat("invalid JSON number"))?;
            Ok(Value::Number(s.to_owned()))
        }

        fn parse_string(&mut self) -> Result<String, FreeBsdError> {
            if self.bytes.get(self.pos) != Some(&b'"') {
                return Err(FreeBsdError::InvalidFormat("expected JSON string"));
            }
            self.pos += 1;
            let mut out = String::new();
            while self.pos < self.bytes.len() {
                let b = self.bytes[self.pos];
                self.pos += 1;
                match b {
                    b'"' => return Ok(out),
                    b'\\' => {
                        let esc = *self
                            .bytes
                            .get(self.pos)
                            .ok_or(FreeBsdError::InvalidFormat("unterminated escape"))?;
                        self.pos += 1;
                        match esc {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            b'b' => out.push('\x08'),
                            b'f' => out.push('\x0c'),
                            b'n' => out.push('\n'),
                            b'r' => out.push('\r'),
                            b't' => out.push('\t'),
                            b'u' => {
                                let cp = self.parse_hex4()?;
                                if (0xD800..=0xDBFF).contains(&cp) {
                                    // Surrogate pair.
                                    if !self.bytes[self.pos..].starts_with(b"\\u") {
                                        return Err(FreeBsdError::InvalidFormat(
                                            "unpaired UTF-16 surrogate",
                                        ));
                                    }
                                    self.pos += 2;
                                    let low = self.parse_hex4()?;
                                    if !(0xDC00..=0xDFFF).contains(&low) {
                                        return Err(FreeBsdError::InvalidFormat(
                                            "invalid UTF-16 low surrogate",
                                        ));
                                    }
                                    let combined = 0x10000
                                        + (((u32::from(cp) - 0xD800) << 10)
                                            | (u32::from(low) - 0xDC00));
                                    let ch = char::from_u32(combined).ok_or(
                                        FreeBsdError::InvalidFormat("invalid unicode scalar"),
                                    )?;
                                    out.push(ch);
                                } else {
                                    let ch = char::from_u32(u32::from(cp)).ok_or(
                                        FreeBsdError::InvalidFormat("invalid unicode scalar"),
                                    )?;
                                    out.push(ch);
                                }
                            }
                            _ => return Err(FreeBsdError::InvalidFormat("invalid JSON escape")),
                        }
                    }
                    0..=0x1f => {
                        return Err(FreeBsdError::InvalidFormat(
                            "unescaped control character in JSON string",
                        ));
                    }
                    _ => {
                        // Copy UTF-8 scalar cleanly.
                        self.pos -= 1;
                        let rest = std::str::from_utf8(&self.bytes[self.pos..])
                            .map_err(|_| FreeBsdError::InvalidFormat("invalid UTF-8 in JSON"))?;
                        let ch = rest
                            .chars()
                            .next()
                            .ok_or(FreeBsdError::InvalidFormat("unexpected EOF"))?;
                        out.push(ch);
                        self.pos += ch.len_utf8();
                    }
                }
            }
            Err(FreeBsdError::InvalidFormat("unterminated JSON string"))
        }

        fn parse_hex4(&mut self) -> Result<u16, FreeBsdError> {
            let slice = self
                .bytes
                .get(self.pos..self.pos + 4)
                .ok_or(FreeBsdError::InvalidFormat("truncated \\u escape"))?;
            let hex = std::str::from_utf8(slice)
                .map_err(|_| FreeBsdError::InvalidFormat("invalid \\u escape"))?;
            self.pos += 4;
            u16::from_str_radix(hex, 16)
                .map_err(|_| FreeBsdError::InvalidFormat("invalid hex in \\u escape"))
        }

        fn parse_array(&mut self, depth: usize) -> Result<Value, FreeBsdError> {
            self.pos += 1; // '['
            let mut items = Vec::new();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(Value::Array(items));
            }
            loop {
                items.push(self.parse_value(depth)?);
                match self.peek() {
                    Some(b',') => self.pos += 1,
                    Some(b']') => {
                        self.pos += 1;
                        return Ok(Value::Array(items));
                    }
                    _ => return Err(FreeBsdError::InvalidFormat("expected ',' or ']' in array")),
                }
            }
        }

        fn parse_object(&mut self, depth: usize) -> Result<Value, FreeBsdError> {
            self.pos += 1; // '{'
            let mut map = BTreeMap::new();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(Value::Object(map));
            }
            loop {
                if self.peek() != Some(b'"') {
                    return Err(FreeBsdError::InvalidFormat("expected JSON object key"));
                }
                let key = self.parse_string()?;
                if self.peek() != Some(b':') {
                    return Err(FreeBsdError::InvalidFormat("expected ':' after key"));
                }
                self.pos += 1;
                let val = self.parse_value(depth)?;
                map.insert(key, val);
                match self.peek() {
                    Some(b',') => self.pos += 1,
                    Some(b'}') => {
                        self.pos += 1;
                        return Ok(Value::Object(map));
                    }
                    _ => return Err(FreeBsdError::InvalidFormat("expected ',' or '}' in object")),
                }
            }
        }
    }

    pub(super) fn parse(input: &str) -> Result<Value, FreeBsdError> {
        let mut p = Parser {
            bytes: input.as_bytes(),
            pos: 0,
        };
        let val = p.parse_value(0)?;
        if p.peek().is_some() {
            return Err(FreeBsdError::InvalidFormat("trailing tokens in jls JSON"));
        }
        Ok(val)
    }
}

#[cfg(target_os = "freebsd")]
#[allow(unsafe_code)]
mod freebsd_impl {
    use std::ffi::{CStr, c_void};
    use std::io::Read as _;
    use std::process::{Command, Stdio};
    use std::ptr;
    use std::time::{Duration, Instant};

    use super::{JailInfo, MAX_JLS_JSON_BYTES, parse_jls_json};
    use crate::freebsd::FreeBsdError;

    const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

    pub(super) fn sysctl_i32(name: &CStr) -> Result<i32, FreeBsdError> {
        unsafe extern "C" {
            fn sysctlbyname(
                name: *const std::ffi::c_char,
                oldp: *mut c_void,
                oldlenp: *mut usize,
                newp: *const c_void,
                newlen: usize,
            ) -> i32;
        }
        let mut value: i32 = 0;
        let mut len: usize = std::mem::size_of::<i32>();
        // SAFETY: `name` is NUL-terminated; `value` has `len` bytes writable.
        let rc = unsafe {
            sysctlbyname(
                name.as_ptr(),
                (&raw mut value).cast::<c_void>(),
                &raw mut len,
                ptr::null(),
                0,
            )
        };
        if rc == 0 {
            Ok(value)
        } else {
            Err(FreeBsdError::System(std::io::Error::last_os_error()))
        }
    }

    fn read_bounded<R: std::io::Read>(mut reader: R) -> Result<String, FreeBsdError> {
        let mut buf = Vec::new();
        (&mut reader)
            .take((MAX_JLS_JSON_BYTES as u64) + 1)
            .read_to_end(&mut buf)?;
        if buf.len() > MAX_JLS_JSON_BYTES {
            return Err(FreeBsdError::LimitExceeded("jls output exceeded 4 MiB"));
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    fn run_jls(args: &[&str]) -> Result<(Option<i32>, String, String), FreeBsdError> {
        let mut cmd = Command::new("/usr/sbin/jls");
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        let out_pipe = child.stdout.take();
        let err_pipe = child.stderr.take();
        let out_h = std::thread::spawn(move || match out_pipe {
            Some(r) => read_bounded(r),
            None => Ok(String::new()),
        });
        let err_h = std::thread::spawn(move || match err_pipe {
            Some(r) => read_bounded(r),
            None => Ok(String::new()),
        });
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let status = loop {
            match child.try_wait()? {
                Some(st) => break st,
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(FreeBsdError::Timeout("jls"));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };
        let stdout = out_h
            .join()
            .map_err(|_| FreeBsdError::System(std::io::Error::other("stdout reader panicked")))??;
        let stderr = err_h
            .join()
            .map_err(|_| FreeBsdError::System(std::io::Error::other("stderr reader panicked")))??;
        Ok((status.code(), stdout, stderr))
    }

    pub(super) fn list() -> Result<Vec<JailInfo>, FreeBsdError> {
        let (code, stdout, _) = run_jls(&["--libxo=json", "-v"])?;
        if code != Some(0) {
            return Err(FreeBsdError::CommandFailed {
                context: "jls",
                exit_code: code,
            });
        }
        parse_jls_json(&stdout)
    }

    pub(super) fn get(jid_or_name: &str) -> Result<Option<JailInfo>, FreeBsdError> {
        let (code, stdout, stderr) = run_jls(&["--libxo=json", "-v", "-j", jid_or_name])?;
        if code != Some(0) {
            let lower = stderr.to_ascii_lowercase();
            if lower.contains("not found") || lower.contains("does not exist") {
                return Ok(None);
            }
            return Err(FreeBsdError::CommandFailed {
                context: "jls -j",
                exit_code: code,
            });
        }
        Ok(parse_jls_json(&stdout)?.into_iter().next())
    }
}
