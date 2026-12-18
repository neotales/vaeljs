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

/// Maximum fields retained per jail/object in [`parse_jls_json`] output.
/// Enforced in the parser so a jail's `raw` map can never exceed this
/// bound (matching the fuzz-target assertion).
pub const MAX_JAIL_FIELDS: usize = 4096;

/// Maximum total JSON nodes (values + object entries) allocated by
/// the bounded `jls` JSON parser in a single document. Charged
/// BEFORE each value/entry is allocated, so a 4 MiB payload of
/// shallow tokens cannot amplify into >100 MiB of heap nodes.
pub const MAX_JLS_JSON_NODES: usize = 65_536;

/// Maximum total array items allocated by the bounded `jls` JSON
/// parser across all arrays in a single document. Charged BEFORE
/// each element is allocated.
pub const MAX_JLS_ARRAY_ITEMS: usize = 16_384;

/// Maximum comma-delimited IP entries accepted for a single jail
/// across BOTH address families (`ip4.addr` + `ip6.addr`). Every
/// element produced by splitting comma-delimited fields is counted
/// against this budget BEFORE any individual `String` is allocated,
/// so one field inside the 4 MiB input limit cannot expand into
/// millions of heap strings.
pub const MAX_IP_ENTRIES_PER_JAIL: usize = 64;

/// Maximum comma-delimited IP entries accepted across a whole
/// `jls` document (all jails). Mirrors the overall JSON array-item
/// budget ([`MAX_JLS_ARRAY_ITEMS`]).
pub const MAX_IP_ENTRIES_TOTAL: usize = MAX_JLS_ARRAY_ITEMS;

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
    /// Flat string representation of all parsed attributes. Nested
    /// arrays/objects are serialized as compact JSON (never a
    /// placeholder), so no structure is silently destroyed.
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

/// Lists all active FreeBSD jails bounded by an absolute `deadline`
/// computed by the caller before any semaphore/worker admission.
///
/// # Errors
///
/// Same as [`list`], plus [`FreeBsdError::Timeout`] when `deadline`
/// passes before or during execution.
pub fn list_with_deadline(deadline: std::time::Instant) -> Result<Vec<JailInfo>, FreeBsdError> {
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::list_with_deadline(deadline)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = deadline;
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

/// Queries a specific FreeBSD jail bounded by an absolute `deadline`
/// computed by the caller before any semaphore/worker admission.
///
/// # Errors
///
/// Same as [`get`], plus [`FreeBsdError::Timeout`] when `deadline`
/// passes before or during execution.
pub fn get_with_deadline(
    jid_or_name: &str,
    deadline: std::time::Instant,
) -> Result<Option<JailInfo>, FreeBsdError> {
    validate_jail_identifier(jid_or_name)?;
    #[cfg(target_os = "freebsd")]
    {
        freebsd_impl::get_with_deadline(jid_or_name, deadline)
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        let _ = deadline;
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
    let json::Value::Object(mut root) = val else {
        return Err(FreeBsdError::InvalidFormat(
            "jls JSON root must be an object",
        ));
    };
    // An empty root object is how some libxo versions/wrappers report
    // "no jails"; treat it like empty input instead of an error.
    if root.is_empty() {
        return Ok(Vec::new());
    }
    let Some(info_val) = root.remove("jail-information") else {
        return Err(FreeBsdError::InvalidFormat(
            "jls JSON missing 'jail-information'",
        ));
    };
    let json::Value::Object(mut info_obj) = info_val else {
        return Err(FreeBsdError::InvalidFormat(
            "jls JSON 'jail-information' must be an object",
        ));
    };
    let Some(jail_val) = info_obj.remove("jail") else {
        return Ok(Vec::new());
    };
    let json::Value::Array(jail_arr) = jail_val else {
        return Err(FreeBsdError::InvalidFormat(
            "jls JSON 'jail' must be an array",
        ));
    };

    let mut out = Vec::with_capacity(jail_arr.len());
    let mut ip_budget_total = MAX_IP_ENTRIES_TOTAL;
    for item in jail_arr {
        let json::Value::Object(obj) = item else {
            return Err(FreeBsdError::InvalidFormat("jail entry must be an object"));
        };
        out.push(decode_jail_object(obj, &mut ip_budget_total)?);
    }
    Ok(out)
}

fn decode_jail_object(
    obj: json::ObjectMap,
    ip_budget_total: &mut usize,
) -> Result<JailInfo, FreeBsdError> {
    if obj.len() > MAX_JAIL_FIELDS {
        return Err(FreeBsdError::LimitExceeded(
            "jls JSON jail object exceeds max fields",
        ));
    }
    // Single pass: build `raw` while moving typed values out of the
    // parsed tree instead of cloning every field twice.
    let mut raw = BTreeMap::new();
    let mut jid_val: Option<json::Value> = None;
    let mut name_val: Option<String> = None;
    let mut host_val: Option<String> = None;
    let mut path_val: Option<String> = None;
    let mut state_val: Option<String> = None;
    let mut ipv4_val: Option<json::Value> = None;
    let mut ipv6_val: Option<json::Value> = None;
    for (k, v) in obj {
        raw.insert(k.clone(), v.to_compact_string());
        match k.as_str() {
            "jid" => jid_val = Some(v),
            "name" => {
                if let json::Value::String(s) = v {
                    name_val = Some(s);
                }
            }
            "host.hostname" | "hostname" => {
                if host_val.is_none()
                    && let json::Value::String(s) = v
                    && !s.is_empty()
                {
                    host_val = Some(s);
                }
            }
            "path" => {
                if let json::Value::String(s) = v
                    && !s.is_empty()
                {
                    path_val = Some(s);
                }
            }
            "state" => {
                if let json::Value::String(s) = v
                    && !s.is_empty()
                {
                    state_val = Some(s);
                }
            }
            "ip4.addr" => ipv4_val = Some(v),
            "ip6.addr" => ipv6_val = Some(v),
            _ => {}
        }
    }
    let jid = match jid_val {
        Some(json::Value::Number(n)) => n
            .parse::<i32>()
            .map_err(|_| FreeBsdError::InvalidFormat("invalid numeric jail jid"))?,
        Some(json::Value::String(s)) => s
            .trim()
            .parse::<i32>()
            .map_err(|_| FreeBsdError::InvalidFormat("invalid string jail jid"))?,
        _ => return Err(FreeBsdError::InvalidFormat("jail entry missing 'jid'")),
    };
    let name = name_val.unwrap_or_else(|| jid.to_string());
    let host_hostname = host_val;
    let path = path_val;
    let state = state_val;
    let mut ip_budget = IpScanBudget {
        jail_remaining: MAX_IP_ENTRIES_PER_JAIL,
        total_remaining: ip_budget_total,
    };
    let ipv4 = extract_ip_list(ipv4_val.as_ref(), &mut ip_budget)?;
    let ipv6 = extract_ip_list(ipv6_val.as_ref(), &mut ip_budget)?;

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

/// Remaining comma-delimited IP-entry budget: per-jail (shared by
/// both address families) plus the document-wide total.
struct IpScanBudget<'a> {
    jail_remaining: usize,
    total_remaining: &'a mut usize,
}

fn push_ip_parts(
    out: &mut Vec<String>,
    text: &str,
    budget: &mut IpScanBudget<'_>,
) -> Result<(), FreeBsdError> {
    // Count EVERY element the split would produce BEFORE allocating
    // any individual `String`, and fail closed when the budgets
    // would be exceeded.
    let count = text
        .split(',')
        .filter(|part| {
            let part = part.trim();
            !part.is_empty() && part != "-"
        })
        .count();
    if count > budget.jail_remaining || count > *budget.total_remaining {
        return Err(FreeBsdError::LimitExceeded(
            "jls JSON IP entries exceed limit",
        ));
    }
    budget.jail_remaining -= count;
    *budget.total_remaining -= count;
    for part in text.split(',') {
        let part = part.trim();
        if !part.is_empty() && part != "-" {
            out.push(part.to_owned());
        }
    }
    Ok(())
}

fn extract_ip_list(
    val: Option<&json::Value>,
    budget: &mut IpScanBudget<'_>,
) -> Result<Vec<String>, FreeBsdError> {
    match val {
        Some(json::Value::String(s)) => {
            let mut out = Vec::new();
            push_ip_parts(&mut out, s, budget)?;
            Ok(out)
        }
        Some(json::Value::Array(arr)) => {
            let mut out = Vec::new();
            for item in arr {
                match item {
                    json::Value::String(s) => push_ip_parts(&mut out, s, budget)?,
                    // Object-form entries, e.g.
                    // `{"addr":"10.0.0.1","netmask":"255.255.255.0"}`.
                    json::Value::Object(map) => {
                        for key in ["addr", "address", "ip"] {
                            if let Some(json::Value::String(s)) = map.get(key) {
                                push_ip_parts(&mut out, s, budget)?;
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(out)
        }
        Some(json::Value::Object(map)) => {
            let mut out = Vec::new();
            for key in ["addr", "address", "ip"] {
                if let Some(json::Value::String(s)) = map.get(key) {
                    push_ip_parts(&mut out, s, budget)?;
                    break;
                }
            }
            Ok(out)
        }
        _ => Ok(Vec::new()),
    }
}

/// Centralized `jls` "no such jail" stderr classifier (FREEBSD-15).
/// Phrase-based matching is inherently version-fragile; keep the known
/// phrases in one place so wording changes are a one-line update.
#[cfg_attr(not(target_os = "freebsd"), allow(dead_code))]
pub(crate) fn jls_stderr_not_found(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("not found") || lower.contains("does not exist")
}

/// Bounded pure-Rust JSON value parser (internal to `freebsd::jails` so the
/// `freebsd` Cargo feature carries zero `serde`/`serde_json` dependencies).
mod json {
    use std::collections::HashMap;

    use super::{
        FreeBsdError, MAX_JAIL_FIELDS, MAX_JLS_ARRAY_ITEMS, MAX_JLS_JSON_NODES, MAX_JSON_DEPTH,
    };

    /// JSON object backed by insertion-ordered entries plus an O(1)
    /// `HashMap<String, usize>` key index (no linear scans on
    /// insert/get/remove, unlike a Vec-only ordered map).
    #[derive(Debug, Clone)]
    pub(super) struct ObjectMap {
        entries: Vec<(String, Value)>,
        index: HashMap<String, usize>,
    }

    impl ObjectMap {
        pub(super) fn new() -> Self {
            Self {
                entries: Vec::new(),
                index: HashMap::new(),
            }
        }

        pub(super) fn len(&self) -> usize {
            self.entries.len()
        }

        pub(super) fn is_empty(&self) -> bool {
            self.entries.is_empty()
        }

        pub(super) fn get(&self, key: &str) -> Option<&Value> {
            let &idx = self.index.get(key)?;
            self.entries.get(idx).map(|(_, v)| v)
        }

        pub(super) fn insert(&mut self, key: String, value: Value) {
            if let Some(&idx) = self.index.get(&key) {
                if let Some(slot) = self.entries.get_mut(idx) {
                    slot.1 = value;
                }
            } else {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }

        pub(super) fn remove(&mut self, key: &str) -> Option<Value> {
            let idx = self.index.remove(key)?;
            let (_, value) = self.entries.swap_remove(idx);
            if idx < self.entries.len() {
                let moved_key = self.entries[idx].0.clone();
                self.index.insert(moved_key, idx);
            }
            Some(value)
        }

        pub(super) fn iter(&self) -> impl Iterator<Item = &(String, Value)> {
            self.entries.iter()
        }
    }

    impl IntoIterator for ObjectMap {
        type Item = (String, Value);
        type IntoIter = std::vec::IntoIter<(String, Value)>;

        fn into_iter(self) -> Self::IntoIter {
            self.entries.into_iter()
        }
    }

    #[derive(Debug, Clone)]
    pub(super) enum Value {
        Null,
        Bool(bool),
        Number(String),
        String(String),
        Array(Vec<Value>),
        Object(ObjectMap),
    }

    impl Value {
        /// Scalar values render plainly (`String` unquoted, as before);
        /// nested arrays/objects render as compact JSON so structure
        /// is preserved instead of collapsing to a placeholder.
        pub(super) fn to_compact_string(&self) -> String {
            match self {
                Self::Null => "null".to_owned(),
                Self::Bool(b) => b.to_string(),
                Self::Number(n) => n.clone(),
                Self::String(s) => s.clone(),
                Self::Array(arr) => {
                    let inner: Vec<String> = arr.iter().map(Self::to_compact_json).collect();
                    format!("[{}]", inner.join(","))
                }
                Self::Object(map) => {
                    let inner: Vec<String> = map
                        .iter()
                        .map(|(k, v)| format!("{}:{}", escape_json_string(k), v.to_compact_json()))
                        .collect();
                    format!("{{{}}}", inner.join(","))
                }
            }
        }

        fn to_compact_json(&self) -> String {
            match self {
                Self::String(s) => escape_json_string(s),
                other => other.to_compact_string(),
            }
        }
    }

    fn escape_json_string(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => {
                    out.push_str(&format!("\\u{:04x}", c as u32));
                }
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    struct Parser<'a> {
        text: &'a str,
        bytes: &'a [u8],
        pos: usize,
        /// Total JSON nodes charged so far (checked against
        /// `MAX_JLS_JSON_NODES` BEFORE each allocation).
        nodes: usize,
        /// Total array items charged so far (checked against
        /// `MAX_JLS_ARRAY_ITEMS` BEFORE each element allocation).
        array_items: usize,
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

        /// Charges one JSON node against the total node budget
        /// BEFORE the caller allocates the value/entry it accounts
        /// for.
        fn charge_node(&mut self) -> Result<(), FreeBsdError> {
            self.nodes += 1;
            if self.nodes > MAX_JLS_JSON_NODES {
                return Err(FreeBsdError::LimitExceeded("jls JSON node budget exceeded"));
            }
            Ok(())
        }

        fn parse_value(&mut self, depth: usize) -> Result<Value, FreeBsdError> {
            if depth > MAX_JSON_DEPTH {
                return Err(FreeBsdError::LimitExceeded("jls JSON nesting too deep"));
            }
            self.charge_node()?;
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
            // Strict RFC 8259 grammar:
            //   number = [ minus ] int [ frac ] [ exp ]
            //   int    = zero / (digit1-9 *DIGIT)
            //   frac   = decimal-point 1*DIGIT
            //   exp    = e [ minus / plus ] 1*DIGIT
            // Rejects leading zeros (`01`), trailing dots (`1.`), bare
            // `-`, and malformed exponents (`1e+`).
            let invalid = || FreeBsdError::InvalidFormat("invalid JSON number");
            let bytes = self.bytes;
            let start = self.pos;
            if bytes.get(self.pos) == Some(&b'-') {
                self.pos += 1;
            }
            match bytes.get(self.pos) {
                Some(b'0') => {
                    self.pos += 1;
                    if matches!(bytes.get(self.pos), Some(b'0'..=b'9')) {
                        return Err(invalid());
                    }
                }
                Some(b'1'..=b'9') => {
                    self.pos += 1;
                    while matches!(bytes.get(self.pos), Some(b'0'..=b'9')) {
                        self.pos += 1;
                    }
                }
                _ => return Err(invalid()),
            }
            if bytes.get(self.pos) == Some(&b'.') {
                self.pos += 1;
                if !matches!(bytes.get(self.pos), Some(b'0'..=b'9')) {
                    return Err(invalid());
                }
                while matches!(bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            if matches!(bytes.get(self.pos), Some(b'e' | b'E')) {
                self.pos += 1;
                if matches!(bytes.get(self.pos), Some(b'+' | b'-')) {
                    self.pos += 1;
                }
                if !matches!(bytes.get(self.pos), Some(b'0'..=b'9')) {
                    return Err(invalid());
                }
                while matches!(bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            let s = std::str::from_utf8(&bytes[start..self.pos]).map_err(|_| invalid())?;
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
                        // The input is already valid UTF-8 (`&str`); decode one
                        // scalar from the current position without rescanning
                        // the remaining suffix on every character.
                        self.pos -= 1;
                        let ch = self
                            .text
                            .get(self.pos..)
                            .and_then(|rest| rest.chars().next())
                            .ok_or(FreeBsdError::InvalidFormat("invalid UTF-8 in JSON"))?;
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
            // Every byte must be an ASCII hex digit before parsing:
            // `u16::from_str_radix` otherwise accepts a leading `+`
            // (e.g. `"\u+041"`), which is not valid JSON.
            if !slice.iter().all(|b| b.is_ascii_hexdigit()) {
                return Err(FreeBsdError::InvalidFormat("invalid hex in \\u escape"));
            }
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
                // Charge the array-item budget BEFORE allocating
                // this element (and before its own node charge).
                self.array_items += 1;
                if self.array_items > MAX_JLS_ARRAY_ITEMS {
                    return Err(FreeBsdError::LimitExceeded(
                        "jls JSON array item budget exceeded",
                    ));
                }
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
            let mut map = ObjectMap::new();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(Value::Object(map));
            }
            loop {
                if self.peek() != Some(b'"') {
                    return Err(FreeBsdError::InvalidFormat("expected JSON object key"));
                }
                // Charge this object entry BEFORE allocating its key.
                self.charge_node()?;
                let key = self.parse_string()?;
                if self.peek() != Some(b':') {
                    return Err(FreeBsdError::InvalidFormat("expected ':' after key"));
                }
                self.pos += 1;
                let val = self.parse_value(depth)?;
                map.insert(key, val);
                if map.len() > MAX_JAIL_FIELDS {
                    return Err(FreeBsdError::LimitExceeded(
                        "jls JSON object exceeds max fields",
                    ));
                }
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
            text: input,
            bytes: input.as_bytes(),
            pos: 0,
            nodes: 0,
            array_items: 0,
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
    use std::process::Command;
    use std::ptr;

    use super::{JailInfo, MAX_JLS_JSON_BYTES, parse_jls_json};
    use crate::freebsd::FreeBsdError;
    use crate::freebsd::process::{
        COMMAND_TIMEOUT, PostExitPolicy, run_command, run_command_with_deadline,
    };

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

    fn run_jls(args: &[&str]) -> Result<(Option<i32>, String, String), FreeBsdError> {
        let mut cmd = Command::new("/usr/sbin/jls");
        // Privileged helper: never inherit the JS-mutable environment.
        cmd.env_clear();
        cmd.env("PATH", "/sbin:/bin:/usr/sbin:/usr/bin");
        cmd.args(args);
        run_command(
            &mut cmd,
            MAX_JLS_JSON_BYTES,
            "jls output exceeded 4 MiB",
            COMMAND_TIMEOUT,
            "jls",
            PostExitPolicy::FailOnLingeringPipes,
        )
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
            if super::jls_stderr_not_found(&stderr) {
                return Ok(None);
            }
            return Err(FreeBsdError::CommandFailed {
                context: "jls -j",
                exit_code: code,
            });
        }
        Ok(parse_jls_json(&stdout)?.into_iter().next())
    }

    fn run_jls_with_deadline(
        args: &[&str],
        deadline: std::time::Instant,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        let mut cmd = Command::new("/usr/sbin/jls");
        cmd.env_clear();
        cmd.env("PATH", "/sbin:/bin:/usr/sbin:/usr/bin");
        cmd.args(args);
        run_command_with_deadline(
            &mut cmd,
            MAX_JLS_JSON_BYTES,
            "jls output exceeded 4 MiB",
            deadline,
            "jls",
            PostExitPolicy::FailOnLingeringPipes,
        )
    }

    pub(super) fn list_with_deadline(
        deadline: std::time::Instant,
    ) -> Result<Vec<JailInfo>, FreeBsdError> {
        let (code, stdout, _) = run_jls_with_deadline(&["--libxo=json", "-v"], deadline)?;
        if code != Some(0) {
            return Err(FreeBsdError::CommandFailed {
                context: "jls",
                exit_code: code,
            });
        }
        parse_jls_json(&stdout)
    }

    pub(super) fn get_with_deadline(
        jid_or_name: &str,
        deadline: std::time::Instant,
    ) -> Result<Option<JailInfo>, FreeBsdError> {
        let (code, stdout, stderr) =
            run_jls_with_deadline(&["--libxo=json", "-v", "-j", jid_or_name], deadline)?;
        if code != Some(0) {
            if super::jls_stderr_not_found(&stderr) {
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

#[cfg(test)]
mod budget_tests {
    use super::{FreeBsdError, MAX_JLS_ARRAY_ITEMS, parse_jls_json};

    #[test]
    fn huge_shallow_json_array_fails_fast_with_limit_exceeded() {
        // `[0,0,0,...]` with far more than MAX_JLS_ARRAY_ITEMS
        // elements: the array-item budget must trip during parsing,
        // long before the document could allocate proportionally.
        let mut text = String::from("[0");
        for _ in 0..(MAX_JLS_ARRAY_ITEMS + 1024) {
            text.push_str(",0");
        }
        text.push(']');
        let err = parse_jls_json(&text).expect_err("oversized shallow JSON array must fail fast");
        assert!(
            matches!(err, FreeBsdError::LimitExceeded(_)),
            "expected LimitExceeded, got {err:?}"
        );
    }

    #[test]
    fn huge_flat_object_fails_fast_with_limit_exceeded() {
        // Node budget: one charge per object entry plus per value.
        let mut text = String::from("{\"k0\":0");
        for i in 1..40_000 {
            text.push_str(&format!(",\"k{i}\":0"));
        }
        text.push('}');
        let err = parse_jls_json(&text).expect_err("oversized flat JSON object must fail fast");
        assert!(
            matches!(err, FreeBsdError::LimitExceeded(_)),
            "expected LimitExceeded, got {err:?}"
        );
    }
}
