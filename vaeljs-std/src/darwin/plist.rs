//! Pure-Rust, bounded Apple Property List (`XML` and binary
//! `bplist00`) parser and serializer.
//!
//! Supports `dict`, `array`, `string`, `integer`, `real`, `boolean`, `data`,
//! and `date` values with strict depth, object-count, cycle, and size bounds.
//! Runs identically on all operating systems and `wasm32`.

use std::collections::BTreeMap;
use std::fmt;

/// Maximum input byte length accepted by plist parsers (`16 MiB`).
pub const MAX_PLIST_BYTES: usize = 16 * 1024 * 1024;
/// Maximum cumulative decoded bytes across a `bplist00` tree (`16 MiB`),
/// bounding shared-object DAG heap amplification to the input size limit.
const MAX_DECODED_PLIST_BYTES: usize = MAX_PLIST_BYTES;
/// Maximum container nesting depth.
pub const MAX_PLIST_DEPTH: usize = 64;
/// Maximum total decoded or serialized plist objects.
pub const MAX_PLIST_OBJECTS: usize = 65_536;

/// Seconds between Unix epoch (`1970-01-01T00:00:00Z`) and Apple Cocoa/CF
/// absolute time epoch (`2001-01-01T00:00:00Z`).
const APPLE_EPOCH_UNIX_OFFSET_SECS: i64 = 978_307_200;
/// Minimum calendar year accepted by plist `<date>` parsing/formatting
/// (positive 4-digit ISO-8601 years only).
const MIN_PLIST_YEAR: i64 = 1;
/// Maximum calendar year accepted by plist `<date>` parsing/formatting.
const MAX_PLIST_YEAR: i64 = 9999;
/// Maximum absolute Apple-epoch seconds accepted by plist `<date>` values
/// (`~1_000_000` years, well within exact `f64` integer and `i64` bounds).
const MAX_APPLE_SECS: f64 = 3.2e13;

/// Error returned while parsing or serializing an Apple property list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlistError {
    /// Input exceeds [`MAX_PLIST_BYTES`], [`MAX_PLIST_DEPTH`], or [`MAX_PLIST_OBJECTS`].
    LimitExceeded(&'static str),
    /// Binary `bplist00` cyclic object reference detected.
    CyclicReference,
    /// Syntax, header, trailer, encoding, or structural error.
    InvalidFormat(String),
}

impl fmt::Display for PlistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LimitExceeded(msg) => write!(f, "plist limit exceeded: {msg}"),
            Self::CyclicReference => f.write_str("cyclic reference in binary plist"),
            Self::InvalidFormat(msg) => write!(f, "invalid plist: {msg}"),
        }
    }
}

impl std::error::Error for PlistError {}

/// Decoded Apple Property List value.
#[derive(Debug, Clone, PartialEq)]
pub enum PlistValue {
    /// `<dict>` mapping string keys to plist values.
    Dict(BTreeMap<String, PlistValue>),
    /// `<array>` of plist values.
    Array(Vec<PlistValue>),
    /// `<string>` UTF-8 text.
    String(String),
    /// `<integer>` signed 64-bit integer.
    ///
    /// Note: JavaScript `number` conversion at the `vael:darwin/plist`
    /// binding layer rejects magnitudes above `Number.MAX_SAFE_INTEGER`
    /// (2^53 - 1) rather than silently rounding; see `plist.d.ts`.
    Integer(i64),
    /// `<real>` IEEE-754 64-bit floating-point number.
    Real(f64),
    /// `<true/>` or `<false/>`.
    Boolean(bool),
    /// `<data>` opaque byte buffer.
    Data(Vec<u8>),
    /// `<date>` stored as seconds since `2001-01-01T00:00:00Z` (Apple epoch).
    Date(f64),
}

impl PlistValue {
    /// Returns the dictionary map if this value is [`PlistValue::Dict`].
    #[must_use]
    pub const fn as_dict(&self) -> Option<&BTreeMap<String, Self>> {
        match self {
            Self::Dict(map) => Some(map),
            _ => None,
        }
    }

    /// Returns the slice if this value is [`PlistValue::Array`].
    #[must_use]
    pub fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// Returns the string slice if this value is [`PlistValue::String`].
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// Returns the integer if this value is [`PlistValue::Integer`].
    #[must_use]
    pub const fn as_integer(&self) -> Option<i64> {
        match self {
            Self::Integer(i) => Some(*i),
            _ => None,
        }
    }

    /// Returns the floating-point value if this value is [`PlistValue::Real`].
    #[must_use]
    pub const fn as_real(&self) -> Option<f64> {
        match self {
            Self::Real(r) => Some(*r),
            _ => None,
        }
    }

    /// Returns the boolean if this value is [`PlistValue::Boolean`].
    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Boolean(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns the byte slice if this value is [`PlistValue::Data`].
    #[must_use]
    pub fn as_data(&self) -> Option<&[u8]> {
        match self {
            Self::Data(d) => Some(d),
            _ => None,
        }
    }
}

/// Parses either a binary (`bplist00`) or XML Apple Property List from raw bytes.
///
/// # Errors
///
/// Returns [`PlistError`] on malformed input or if safety bounds are exceeded.
pub fn parse_plist(bytes: &[u8]) -> Result<PlistValue, PlistError> {
    if bytes.len() > MAX_PLIST_BYTES {
        return Err(PlistError::LimitExceeded("plist exceeds 16 MiB"));
    }
    if bytes.starts_with(b"bplist00") {
        parse_binary_plist(bytes)
    } else {
        let text = std::str::from_utf8(bytes)
            .map_err(|err| PlistError::InvalidFormat(format!("plist is not valid UTF-8: {err}")))?;
        parse_xml_plist(text)
    }
}

// ============================================================================
// XML Property List Parser
// ============================================================================

/// Parses an XML Apple Property List string.
///
/// # Errors
///
/// Returns [`PlistError`] if the XML plist is malformed or exceeds bounds.
pub fn parse_xml_plist(xml: &str) -> Result<PlistValue, PlistError> {
    if xml.len() > MAX_PLIST_BYTES {
        return Err(PlistError::LimitExceeded("XML plist exceeds 16 MiB"));
    }
    // Single up-front linear scan over the ENTIRE input: XML-1.0
    // forbidden characters are rejected everywhere — inside
    // comments, processing instructions, declarations, whitespace,
    // tag text, and attribute values alike — not only in element
    // text (which `unescape_xml` also validates, along with
    // character references, during parsing).
    for ch in xml.chars() {
        validate_xml_char(ch)?;
    }
    let mut parser = XmlParser {
        src: xml.strip_prefix('\u{feff}').unwrap_or(xml),
        pos: 0,
        objects: 0,
        xml_decl_seen: false,
    };
    parser.parse_document()
}

/// Returns the byte index of the `>` that ends the tag/declaration
/// starting at `rem[0] == '<'`, skipping over single- and
/// double-quoted sections. Returns `None` on an unclosed quote or
/// when no unquoted `>` exists.
fn find_tag_end(rem: &str) -> Option<usize> {
    let bytes = rem.as_bytes();
    let mut quote: Option<u8> = None;
    for (idx, &b) in bytes.iter().enumerate().skip(1) {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
    }
    None
}

/// Maximum attributes accepted on a single XML tag (including the
/// `<?xml ... ?>` declaration). Real plist tags carry at most a
/// couple (`version`, `encoding`, `standalone`), so eight is a
/// generous bound that keeps duplicate scanning O(1) and rejects
/// attribute-spam tags before any quadratic duplicate scan.
const MAX_TAG_ATTRIBUTES: usize = 8;

/// Strict XML 1.0 whitespace (`#x20`, `#x9`, `#xD`, `#xA`) — NOT
/// Rust's Unicode `is_whitespace()`, which would also accept NBSP
/// and other Unicode spaces that are not XML whitespace.
fn is_xml_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

/// Trims strict XML whitespace from both ends.
fn trim_xml_ws(s: &str) -> &str {
    s.trim_matches(is_xml_ws)
}

/// Trims strict XML whitespace from the start only.
fn trim_xml_ws_start(s: &str) -> &str {
    s.trim_start_matches(is_xml_ws)
}

/// Parses the inside of a tag (between `<` and the real `>`) into
/// `(name, self_closing, attribute_names)`. Closing tags carry a
/// leading `/` in the name and must have no attributes or trailing
/// junk. Attributes must be well-formed `name="value"` /
/// `name='value'` pairs (quoted values may not contain `<`);
/// anything else is `InvalidFormat`. Tag/attribute separation uses
/// strict XML 1.0 whitespace only.
fn parse_tag_inner(inner: &str) -> Result<(String, bool, Vec<String>), PlistError> {
    let (name, self_closing, attrs) = parse_tag_inner_with_values(inner)?;
    Ok((
        name,
        self_closing,
        attrs
            .into_iter()
            .map(|(attr_name, _value)| attr_name)
            .collect(),
    ))
}

/// Like [`parse_tag_inner`], but also returns each attribute's quoted
/// value (used for strict `<?xml ... ?>` declaration validation).
#[allow(clippy::type_complexity)]
fn parse_tag_inner_with_values(
    inner: &str,
) -> Result<(String, bool, Vec<(String, String)>), PlistError> {
    let invalid = |msg: &str| PlistError::InvalidFormat(msg.to_owned());
    let self_closing = inner.ends_with('/');
    let body = trim_xml_ws(inner.strip_suffix('/').unwrap_or(inner));
    if let Some(rest) = body.strip_prefix('/') {
        // Closing tag: a single name token, nothing else.
        let name = trim_xml_ws(rest);
        if name.is_empty()
            || name
                .chars()
                .any(|c| is_xml_ws(c) || matches!(c, '"' | '\'' | '<' | '>' | '/' | '='))
        {
            return Err(invalid("malformed closing tag"));
        }
        if self_closing {
            return Err(invalid("malformed self-closing end tag"));
        }
        return Ok((format!("/{name}"), false, Vec::new()));
    }
    let (name, mut rest) = match body.find(is_xml_ws) {
        Some(idx) => (&body[..idx], trim_xml_ws_start(&body[idx..])),
        None => (body, ""),
    };
    if name.is_empty()
        || !name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':'))
    {
        return Err(invalid("malformed tag name"));
    }
    let mut attrs: Vec<(String, String)> = Vec::new();
    while !rest.is_empty() {
        // Cap BEFORE scanning for duplicates (and before touching
        // this attribute): attribute count is bounded so the
        // duplicate scan below is O(1), never quadratic CPU spam.
        if attrs.len() >= MAX_TAG_ATTRIBUTES {
            return Err(PlistError::LimitExceeded("too many attributes on XML tag"));
        }
        // Attribute name.
        let name_end = rest
            .find(|c: char| is_xml_ws(c) || c == '=')
            .unwrap_or(rest.len());
        let attr_name = &rest[..name_end];
        if attr_name.is_empty()
            || !attr_name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            || !attr_name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':'))
        {
            return Err(invalid("malformed XML attribute"));
        }
        // Duplicate attributes (e.g. two `version` on `<plist>`)
        // are malformed XML and rejected.
        if attrs.iter().any(|(existing, _)| existing == attr_name) {
            return Err(invalid("duplicate XML attribute"));
        }
        rest = trim_xml_ws_start(&rest[name_end..]);
        if !rest.starts_with('=') {
            return Err(invalid("XML attribute without '='"));
        }
        rest = trim_xml_ws_start(&rest[1..]);
        let quote = rest.as_bytes().first().copied();
        if !matches!(quote, Some(b'"') | Some(b'\'')) {
            return Err(invalid("XML attribute value must be quoted"));
        }
        let quote = quote.expect("quoted checked above");
        let value_start = 1;
        let Some(value_end_rel) = rest[value_start..].find(quote as char) else {
            return Err(invalid("unterminated XML attribute value"));
        };
        let value = &rest[value_start..value_start + value_end_rel];
        if value.contains('<') {
            return Err(invalid("'<' in XML attribute value"));
        }
        attrs.push((attr_name.to_owned(), value.to_owned()));
        let after_value = &rest[value_start + value_end_rel + 1..];
        // Attributes MUST be separated by strict XML whitespace:
        // `version="1.0"encoding="UTF-8"` is malformed, not two
        // attributes.
        if !after_value.is_empty() && !after_value.chars().next().is_some_and(is_xml_ws) {
            return Err(invalid("XML attributes must be separated by whitespace"));
        }
        rest = trim_xml_ws_start(after_value);
    }
    Ok((name.to_owned(), self_closing, attrs))
}

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
    objects: usize,
    /// A lowercase `<?xml` declaration was consumed: per XML 1.0
    /// §2.6 it may appear at most once, at the very start of the
    /// document (after the optional BOM stripped by the caller).
    xml_decl_seen: bool,
}

impl<'a> XmlParser<'a> {
    fn remaining(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        // Strict XML whitespace only — Unicode `trim_start()` would
        // also skip NBSP and other non-XML spaces between tags.
        let trimmed = trim_xml_ws_start(self.remaining());
        self.pos = self.src.len() - trimmed.len();
    }

    fn bump_object(&mut self) -> Result<(), PlistError> {
        self.objects += 1;
        if self.objects > MAX_PLIST_OBJECTS {
            return Err(PlistError::LimitExceeded("too many plist objects"));
        }
        Ok(())
    }

    fn skip_prologue_and_comments(&mut self) -> Result<(), PlistError> {
        loop {
            self.skip_ws();
            let rem = self.remaining();
            if let Some(after_pi) = rem.strip_prefix("<?") {
                let Some(end) = rem.find("?>") else {
                    return Err(PlistError::InvalidFormat("unterminated XML PI".to_owned()));
                };
                // The `<?xml ... ?>` DECLARATION gets the exact same
                // attribute syntax / strict-whitespace / duplicate /
                // count validation as an element tag (via
                // `parse_tag_inner` on its inner text): a malformed
                // or duplicated declaration attribute is rejected,
                // never skipped over by a blind `?>` search. Other
                // processing instructions keep the skip behavior.
                let after = after_pi;
                // `<?xml` is an XML declaration ONLY when byte 3 is
                // XML whitespace, `?`, or end-of-slice (XML 1.0
                // §2.6/§2.8): any NameChar after `xml` — including
                // UTF-8 bytes >= 0x80 such as `é` in `<?xmlé?>`
                // (PITarget `xmlé`), `-` in `<?xml-stylesheet ...?>`,
                // or a digit — makes it an ordinary PI target that
                // keeps the skip behavior, never a malformed decl.
                // Per XML 1.0 §2.6 the declaration target is
                // case-sensitive lowercase `xml`: ANY case-insensitive
                // `<?xml` (`<?XML`, `<?Xml`, ...) is rejected anywhere,
                // and lowercase `<?xml` is allowed AT MOST ONCE at the
                // very start of the document (pos 0, right after the
                // optional BOM) — never repeated, never after
                // comments/whitespace/body elements.
                // Byte-wise check: slicing `&after[..3]` would panic
                // on a multibyte UTF-8 target like `<?éé?>` (byte 3
                // is inside the second `é`). A multibyte char at
                // byte 3 has `b[3] >= 0x80`, an XML NameChar — NOT
                // whitespace/a delimiter — handled below.
                let b = after.as_bytes();
                let is_xml_ci = b.len() >= 3 && b[..3].eq_ignore_ascii_case(b"xml");
                let is_xml_decl = is_xml_ci
                    && b.get(3)
                        .is_none_or(|&c| matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'?'));
                if is_xml_decl && &b[..3] != b"xml" {
                    return Err(PlistError::InvalidFormat(
                        "XML declaration must be lowercase <?xml".to_owned(),
                    ));
                }
                if is_xml_decl && (self.xml_decl_seen || self.pos != 0) {
                    return Err(PlistError::InvalidFormat(
                        "XML declaration only allowed once at document start".to_owned(),
                    ));
                }
                if is_xml_decl {
                    let inner = &rem[2..end];
                    let (decl_name, decl_self_closing, decl_attrs) =
                        parse_tag_inner_with_values(inner)?;
                    if decl_name != "xml" || decl_self_closing {
                        return Err(PlistError::InvalidFormat(
                            "malformed XML declaration".to_owned(),
                        ));
                    }
                    // Strict declaration contents: `version="1.0"`
                    // is required FIRST, followed only by `encoding`
                    // then `standalone`, in that order — unknown or
                    // out-of-order attributes are malformed.
                    let allowed_in_order = ["version", "encoding", "standalone"];
                    let mut last_allowed_idx: Option<usize> = None;
                    for (attr_name, attr_value) in &decl_attrs {
                        let Some(idx) = allowed_in_order.iter().position(|a| a == attr_name) else {
                            return Err(PlistError::InvalidFormat(
                                "unknown XML declaration attribute".to_owned(),
                            ));
                        };
                        if last_allowed_idx.is_some_and(|last| idx <= last) {
                            return Err(PlistError::InvalidFormat(
                                "XML declaration attributes out of order".to_owned(),
                            ));
                        }
                        last_allowed_idx = Some(idx);
                        if attr_name == "version" && attr_value != "1.0" {
                            return Err(PlistError::InvalidFormat(
                                "XML declaration version must be \"1.0\"".to_owned(),
                            ));
                        }
                        if attr_name == "standalone" && !matches!(attr_value.as_str(), "yes" | "no")
                        {
                            return Err(PlistError::InvalidFormat(
                                "XML declaration standalone must be \"yes\" or \"no\"".to_owned(),
                            ));
                        }
                    }
                    if decl_attrs
                        .first()
                        .is_none_or(|(name, value)| name != "version" || value != "1.0")
                    {
                        return Err(PlistError::InvalidFormat(
                            "XML declaration must start with version=\"1.0\"".to_owned(),
                        ));
                    }
                    self.xml_decl_seen = true;
                }
                self.pos += end + 2;
            } else if rem.starts_with("<!--") {
                let Some(end) = rem.find("-->") else {
                    return Err(PlistError::InvalidFormat(
                        "unterminated XML comment".to_owned(),
                    ));
                };
                self.pos += end + 3;
            } else if rem.starts_with("<!") {
                let Some(end) = find_tag_end(rem) else {
                    return Err(PlistError::InvalidFormat(
                        "unterminated XML declaration".to_owned(),
                    ));
                };
                self.pos += end + 1;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn read_tag(&mut self) -> Result<(String, bool, Vec<String>), PlistError> {
        self.skip_prologue_and_comments()?;
        let rem = self.remaining();
        if !rem.starts_with('<') {
            return Err(PlistError::InvalidFormat("expected '<' tag".to_owned()));
        }
        // Find the REAL closing '>' respecting quoted attribute
        // values ("..." and '...'): a '>' inside quotes does not end
        // the tag, and an unclosed quote is malformed.
        let Some(gt) = find_tag_end(rem) else {
            return Err(PlistError::InvalidFormat("unterminated XML tag".to_owned()));
        };
        let inner = &rem[1..gt];
        self.pos += gt + 1;
        parse_tag_inner(inner)
    }

    fn read_text_until_close(&mut self, tag_name: &str) -> Result<String, PlistError> {
        let close = format!("</{tag_name}>");
        let rem = self.remaining();
        let Some(end) = rem.find(&close) else {
            return Err(PlistError::InvalidFormat(format!(
                "missing closing tag </{tag_name}>"
            )));
        };
        let raw = &rem[..end];
        if raw.contains('<') {
            return Err(PlistError::InvalidFormat(
                "unescaped '<' inside XML text".to_owned(),
            ));
        }
        self.pos += end + close.len();
        unescape_xml(raw)
    }

    fn parse_document(&mut self) -> Result<PlistValue, PlistError> {
        let (open, self_closing, attrs) = self.read_tag()?;
        let tag_name = open.as_str();
        if tag_name != "plist" {
            return Err(PlistError::InvalidFormat(format!(
                "expected <plist> root tag, found <{tag_name}>"
            )));
        }
        // Only the standard `version` attribute may appear on the
        // root element; anything else is unexpected.
        if attrs.iter().any(|attr| attr != "version") {
            return Err(PlistError::InvalidFormat(
                "unexpected attribute on <plist> root tag".to_owned(),
            ));
        }
        if self_closing {
            return Err(PlistError::InvalidFormat("empty <plist/> root".to_owned()));
        }
        let value = self.parse_value(0)?;
        let (close, _, _) = self.read_tag()?;
        if close != "/plist" {
            return Err(PlistError::InvalidFormat(format!(
                "expected </plist>, found <{close}>"
            )));
        }
        self.skip_ws();
        if self.pos != self.src.len() {
            return Err(PlistError::InvalidFormat(
                "trailing content after </plist>".to_owned(),
            ));
        }
        Ok(value)
    }

    fn parse_value(&mut self, depth: usize) -> Result<PlistValue, PlistError> {
        if depth >= MAX_PLIST_DEPTH {
            return Err(PlistError::LimitExceeded("plist nesting exceeds depth 64"));
        }
        self.bump_object()?;
        let (raw_tag, self_closing, attrs) = self.read_tag()?;
        let tag = raw_tag.as_str();
        // Plist value elements carry no attributes; a (syntactically
        // well-formed) attribute here is unexpected and rejected.
        if !attrs.is_empty() {
            return Err(PlistError::InvalidFormat(format!(
                "unexpected attributes on <{tag}> element"
            )));
        }
        match tag {
            "true" => {
                if !self_closing {
                    let _ = self.read_text_until_close("true")?;
                }
                Ok(PlistValue::Boolean(true))
            }
            "false" => {
                if !self_closing {
                    let _ = self.read_text_until_close("false")?;
                }
                Ok(PlistValue::Boolean(false))
            }
            "string" => {
                if self_closing {
                    return Ok(PlistValue::String(String::new()));
                }
                Ok(PlistValue::String(self.read_text_until_close("string")?))
            }
            "integer" => {
                if self_closing {
                    return Err(PlistError::InvalidFormat("empty <integer/>".to_owned()));
                }
                let text = self.read_text_until_close("integer")?;
                let trimmed = trim_xml_ws(&text);
                let n = if let Some(hex) = trimmed
                    .strip_prefix("0x")
                    .or_else(|| trimmed.strip_prefix("0X"))
                {
                    i64::from_str_radix(hex, 16)
                } else {
                    trimmed.parse::<i64>()
                }
                .map_err(|err| PlistError::InvalidFormat(format!("invalid integer: {err}")))?;
                Ok(PlistValue::Integer(n))
            }
            "real" => {
                if self_closing {
                    return Err(PlistError::InvalidFormat("empty <real/>".to_owned()));
                }
                let text = self.read_text_until_close("real")?;
                let v = trim_xml_ws(&text)
                    .parse::<f64>()
                    .map_err(|err| PlistError::InvalidFormat(format!("invalid real: {err}")))?;
                if !v.is_finite() {
                    return Err(PlistError::InvalidFormat(
                        "non-finite <real> value".to_owned(),
                    ));
                }
                Ok(PlistValue::Real(v))
            }
            "data" => {
                if self_closing {
                    return Ok(PlistValue::Data(Vec::new()));
                }
                let text = self.read_text_until_close("data")?;
                let decoded = decode_base64(&text)?;
                Ok(PlistValue::Data(decoded))
            }
            "date" => {
                if self_closing {
                    return Err(PlistError::InvalidFormat("empty <date/>".to_owned()));
                }
                let text = self.read_text_until_close("date")?;
                let secs = parse_iso8601_apple_secs(trim_xml_ws(&text))?;
                Ok(PlistValue::Date(secs))
            }
            "array" => {
                if self_closing {
                    return Ok(PlistValue::Array(Vec::new()));
                }
                let mut items = Vec::new();
                loop {
                    self.skip_prologue_and_comments()?;
                    if self.remaining().starts_with("</array") {
                        let (close, _, _) = self.read_tag()?;
                        if close != "/array" {
                            return Err(PlistError::InvalidFormat(format!(
                                "unexpected closing tag <{close}>"
                            )));
                        }
                        break;
                    }
                    items.push(self.parse_value(depth + 1)?);
                }
                Ok(PlistValue::Array(items))
            }
            "dict" => {
                if self_closing {
                    return Ok(PlistValue::Dict(BTreeMap::new()));
                }
                let mut map = BTreeMap::new();
                loop {
                    self.skip_prologue_and_comments()?;
                    if self.remaining().starts_with("</dict") {
                        let (close, _, _) = self.read_tag()?;
                        if close != "/dict" {
                            return Err(PlistError::InvalidFormat(format!(
                                "unexpected closing tag <{close}>"
                            )));
                        }
                        break;
                    }
                    let (key_tag, key_self_close, key_attrs) = self.read_tag()?;
                    if !key_attrs.is_empty() {
                        return Err(PlistError::InvalidFormat(
                            "unexpected attributes on <key> element".to_owned(),
                        ));
                    }
                    if key_tag != "key" {
                        return Err(PlistError::InvalidFormat(format!(
                            "expected <key> inside <dict>, found <{key_tag}>"
                        )));
                    }
                    let key = if key_self_close {
                        String::new()
                    } else {
                        self.read_text_until_close("key")?
                    };
                    let val = self.parse_value(depth + 1)?;
                    map.insert(key, val);
                }
                Ok(PlistValue::Dict(map))
            }
            other => Err(PlistError::InvalidFormat(format!(
                "unsupported plist tag <{other}>"
            ))),
        }
    }
}

/// Rejects a character produced by XML text or a character reference
/// when it is forbidden in XML 1.0 (see [`is_xml_forbidden_control`]
/// plus the noncharacters `U+FFFE`/`U+FFFF`).
fn validate_xml_char(ch: char) -> Result<(), PlistError> {
    if is_xml_forbidden_control(ch) || matches!(ch, '\u{fffe}' | '\u{ffff}') {
        return Err(PlistError::InvalidFormat(
            "XML-1.0 forbidden character in plist text".to_owned(),
        ));
    }
    Ok(())
}

fn unescape_xml(input: &str) -> Result<String, PlistError> {
    if !input.contains('&') {
        // Literal text is validated symmetrically with the writer.
        for ch in input.chars() {
            validate_xml_char(ch)?;
        }
        return Ok(input.to_owned());
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        for ch in rest[..amp].chars() {
            validate_xml_char(ch)?;
        }
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            return Err(PlistError::InvalidFormat(
                "unterminated XML entity".to_owned(),
            ));
        };
        let entity = &after[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let code = u32::from_str_radix(&entity[2..], 16)
                    .map_err(|_| PlistError::InvalidFormat(format!("bad XML entity &{entity};")))?;
                let ch = char::from_u32(code)
                    .ok_or_else(|| PlistError::InvalidFormat("invalid XML codepoint".to_owned()))?;
                validate_xml_char(ch)?;
                out.push(ch);
            }
            _ if entity.starts_with('#') => {
                let code = entity[1..]
                    .parse::<u32>()
                    .map_err(|_| PlistError::InvalidFormat(format!("bad XML entity &{entity};")))?;
                let ch = char::from_u32(code)
                    .ok_or_else(|| PlistError::InvalidFormat("invalid XML codepoint".to_owned()))?;
                validate_xml_char(ch)?;
                out.push(ch);
            }
            _ => {
                return Err(PlistError::InvalidFormat(format!(
                    "unknown XML entity &{entity};"
                )));
            }
        }
        rest = &after[semi + 1..];
    }
    for ch in rest.chars() {
        validate_xml_char(ch)?;
    }
    out.push_str(rest);
    Ok(out)
}

// ============================================================================
// Binary Property List (bplist00) Parser
// ============================================================================

/// Parses a binary Apple Property List (`bplist00`).
///
/// # Errors
///
/// Returns [`PlistError`] if the binary plist is malformed, cyclic, or exceeds
/// safety bounds.
pub fn parse_binary_plist(bytes: &[u8]) -> Result<PlistValue, PlistError> {
    if bytes.len() > MAX_PLIST_BYTES {
        return Err(PlistError::LimitExceeded("binary plist exceeds 16 MiB"));
    }
    if bytes.len() < 40 || !bytes.starts_with(b"bplist00") {
        return Err(PlistError::InvalidFormat(
            "missing bplist00 header/trailer".to_owned(),
        ));
    }

    let trailer = &bytes[bytes.len() - 32..];
    let offset_int_size = trailer[6] as usize;
    let object_ref_size = trailer[7] as usize;
    if !matches!(offset_int_size, 1 | 2 | 4 | 8) || !matches!(object_ref_size, 1 | 2 | 4 | 8) {
        return Err(PlistError::InvalidFormat(
            "invalid bplist integer size".to_owned(),
        ));
    }

    let num_objects_u64 = u64::from_be_bytes(trailer[8..16].try_into().expect("8 bytes"));
    let top_object_u64 = u64::from_be_bytes(trailer[16..24].try_into().expect("8 bytes"));
    let offset_table_offset_u64 = u64::from_be_bytes(trailer[24..32].try_into().expect("8 bytes"));

    if num_objects_u64 == 0 || num_objects_u64 > MAX_PLIST_OBJECTS as u64 {
        return Err(PlistError::LimitExceeded("invalid bplist object count"));
    }
    if top_object_u64 >= num_objects_u64 {
        return Err(PlistError::InvalidFormat(
            "bplist top object out of range".to_owned(),
        ));
    }

    let num_objects = num_objects_u64 as usize;
    let top_object = top_object_u64 as usize;
    let offset_table_offset = usize::try_from(offset_table_offset_u64)
        .map_err(|_| PlistError::InvalidFormat("offset table offset overflow".to_owned()))?;
    let trailer_start = bytes.len() - 32;
    let offset_table_bytes =
        num_objects
            .checked_mul(offset_int_size)
            .ok_or(PlistError::InvalidFormat(
                "offset table size overflow".to_owned(),
            ))?;
    if offset_table_offset < 8
        || offset_table_offset
            .checked_add(offset_table_bytes)
            .is_none_or(|end| end > trailer_start)
    {
        return Err(PlistError::InvalidFormat(
            "invalid bplist offset table bounds".to_owned(),
        ));
    }

    let mut offsets = Vec::with_capacity(num_objects);
    for i in 0..num_objects {
        let pos = offset_table_offset + i * offset_int_size;
        let off = read_be_uint(&bytes[pos..pos + offset_int_size]);
        let off_usize = usize::try_from(off)
            .map_err(|_| PlistError::InvalidFormat("object offset overflow".to_owned()))?;
        if off_usize < 8 || off_usize >= offset_table_offset {
            return Err(PlistError::InvalidFormat(
                "object offset out of bounds".to_owned(),
            ));
        }
        offsets.push(off_usize);
    }

    let mut sorted_offsets = offsets.clone();
    sorted_offsets.sort_unstable();
    let mut decoder = BplistDecoder {
        bytes,
        offset_table_offset,
        offsets,
        sorted_offsets,
        object_ref_size,
        visiting: vec![false; num_objects],
        decoded_nodes: 0,
        decoded_bytes: 0,
    };
    decoder.decode(top_object, 0)
}

fn read_be_uint(slice: &[u8]) -> u64 {
    let mut acc = 0u64;
    for &b in slice {
        acc = (acc << 8) | u64::from(b);
    }
    acc
}

struct BplistDecoder<'a> {
    bytes: &'a [u8],
    offset_table_offset: usize,
    offsets: Vec<usize>,
    /// Sorted copy of `offsets` for next-object bound computation.
    sorted_offsets: Vec<usize>,
    object_ref_size: usize,
    visiting: Vec<bool>,
    decoded_nodes: usize,
    decoded_bytes: usize,
}

impl<'a> BplistDecoder<'a> {
    fn charge_bytes(&mut self, bytes: usize) -> Result<(), PlistError> {
        self.decoded_bytes = self.decoded_bytes.saturating_add(bytes);
        if self.decoded_bytes > MAX_DECODED_PLIST_BYTES {
            return Err(PlistError::LimitExceeded(
                "bplist decoded byte budget exceeded",
            ));
        }
        Ok(())
    }

    /// Exclusive upper bound for bytes belonging to the object at
    /// `offset`: the next HIGHER object offset in the sorted offset
    /// table, capped at `offset_table_offset`. A malformed scalar
    /// whose payload would run into the next object's bytes (or the
    /// offset table / trailer) is rejected instead of decoding
    /// another object's bytes as its own payload.
    fn payload_bound(&self, offset: usize) -> usize {
        match self
            .sorted_offsets
            .partition_point(|&candidate| candidate <= offset)
        {
            idx if idx < self.sorted_offsets.len() => {
                self.sorted_offsets[idx].min(self.offset_table_offset)
            }
            _ => self.offset_table_offset,
        }
    }

    /// Returns `bytes[offset + skip .. offset + skip + len]`, bounded
    /// STRICTLY against the next object offset (see
    /// [`Self::payload_bound`]) — never `bytes.len()`. Malformed
    /// scalar objects whose payloads would extend into another
    /// object, the offset table, or the 32-byte trailer are
    /// rejected instead of decoding those bytes as data.
    fn object_payload(
        &self,
        offset: usize,
        skip: usize,
        len: usize,
        what: &str,
    ) -> Result<&'a [u8], PlistError> {
        let start = offset
            .checked_add(skip)
            .ok_or_else(|| PlistError::InvalidFormat(format!("truncated {what}")))?;
        let end = start
            .checked_add(len)
            .ok_or_else(|| PlistError::InvalidFormat(format!("truncated {what}")))?;
        if end > self.payload_bound(offset) {
            return Err(PlistError::InvalidFormat(format!("truncated {what}")));
        }
        self.bytes
            .get(start..end)
            .ok_or_else(|| PlistError::InvalidFormat(format!("truncated {what}")))
    }
    fn read_obj_ref(&self, pos: usize) -> Result<usize, PlistError> {
        let end = pos
            .checked_add(self.object_ref_size)
            .ok_or(PlistError::InvalidFormat("object ref overflow".to_owned()))?;
        if end > self.payload_bound(pos) {
            return Err(PlistError::InvalidFormat("truncated object ref".to_owned()));
        }
        let val = read_be_uint(&self.bytes[pos..end]);
        let idx = usize::try_from(val)
            .map_err(|_| PlistError::InvalidFormat("object ref out of range".to_owned()))?;
        if idx >= self.offsets.len() {
            return Err(PlistError::InvalidFormat(
                "object ref out of bounds".to_owned(),
            ));
        }
        Ok(idx)
    }

    fn read_length(&self, marker_pos: usize, low_nibble: u8) -> Result<(usize, usize), PlistError> {
        if low_nibble != 0x0F {
            return Ok((low_nibble as usize, marker_pos + 1));
        }
        let int_marker_pos = marker_pos + 1;
        let &int_marker = self
            .bytes
            .get(int_marker_pos)
            .ok_or_else(|| PlistError::InvalidFormat("truncated extended length".to_owned()))?;
        if (int_marker & 0xF0) != 0x10 {
            return Err(PlistError::InvalidFormat(
                "expected int marker for extended length".to_owned(),
            ));
        }
        let pow = int_marker & 0x0F;
        if pow > 3 {
            return Err(PlistError::InvalidFormat(
                "extended length integer too wide".to_owned(),
            ));
        }
        let byte_len = 1usize << pow;
        let start = int_marker_pos + 1;
        let end = start
            .checked_add(byte_len)
            .ok_or(PlistError::InvalidFormat(
                "extended length overflow".to_owned(),
            ))?;
        if end > self.payload_bound(marker_pos) {
            return Err(PlistError::InvalidFormat(
                "truncated extended length bytes".to_owned(),
            ));
        }
        let val = read_be_uint(&self.bytes[start..end]);
        let len = usize::try_from(val)
            .map_err(|_| PlistError::LimitExceeded("bplist length exceeds usize"))?;
        Ok((len, end))
    }

    fn decode(&mut self, obj_idx: usize, depth: usize) -> Result<PlistValue, PlistError> {
        if depth >= MAX_PLIST_DEPTH {
            return Err(PlistError::LimitExceeded("bplist nesting exceeds depth 64"));
        }
        self.decoded_nodes += 1;
        if self.decoded_nodes > MAX_PLIST_OBJECTS {
            return Err(PlistError::LimitExceeded(
                "bplist decoded object budget exceeded",
            ));
        }
        self.charge_bytes(std::mem::size_of::<PlistValue>())?;
        if self.visiting[obj_idx] {
            return Err(PlistError::CyclicReference);
        }
        self.visiting[obj_idx] = true;
        let res = self.decode_inner(obj_idx, depth);
        self.visiting[obj_idx] = false;
        res
    }

    fn decode_inner(&mut self, obj_idx: usize, depth: usize) -> Result<PlistValue, PlistError> {
        let offset = self.offsets[obj_idx];
        let &marker = self
            .bytes
            .get(offset)
            .ok_or_else(|| PlistError::InvalidFormat("truncated bplist object".to_owned()))?;
        let hi = marker & 0xF0;
        let lo = marker & 0x0F;

        match marker {
            0x08 => Ok(PlistValue::Boolean(false)),
            0x09 => Ok(PlistValue::Boolean(true)),
            0x22 => {
                let slice = self.object_payload(offset, 1, 4, "f32")?;
                let v = f32::from_be_bytes(slice.try_into().expect("4 bytes"));
                let v = f64::from(v);
                if !v.is_finite() {
                    return Err(PlistError::InvalidFormat(
                        "non-finite real in binary plist".to_owned(),
                    ));
                }
                Ok(PlistValue::Real(v))
            }
            0x23 => {
                let slice = self.object_payload(offset, 1, 8, "f64")?;
                let v = f64::from_be_bytes(slice.try_into().expect("8 bytes"));
                if !v.is_finite() {
                    return Err(PlistError::InvalidFormat(
                        "non-finite real in binary plist".to_owned(),
                    ));
                }
                Ok(PlistValue::Real(v))
            }
            0x33 => {
                let slice = self.object_payload(offset, 1, 8, "date")?;
                let v = f64::from_be_bytes(slice.try_into().expect("8 bytes"));
                validate_apple_date_secs(v)?;
                Ok(PlistValue::Date(v))
            }
            _ if hi == 0x10 => {
                if lo > 4 {
                    return Err(PlistError::InvalidFormat(
                        "unsupported integer byte width".to_owned(),
                    ));
                }
                let byte_len = 1usize << lo;
                let slice = self.object_payload(offset, 1, byte_len, "integer")?;
                // Per Apple's CFBinaryPList spec, 1/2/4-byte integers
                // are unsigned; only 8-byte (and wider) integers are
                // signed two's-complement. This matches the encoder,
                // which emits negatives exclusively as 8-byte 0x13.
                let val = match byte_len {
                    1 => i64::from(slice[0]),
                    2 => i64::from(u16::from_be_bytes([slice[0], slice[1]])),
                    4 => i64::from(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])),
                    8 => i64::from_be_bytes(slice.try_into().expect("8 bytes")),
                    16 => {
                        let wide = i128::from_be_bytes(slice.try_into().expect("16 bytes"));
                        i64::try_from(wide).map_err(|_| {
                            PlistError::InvalidFormat(
                                "128-bit bplist integer overflows i64".to_owned(),
                            )
                        })?
                    }
                    _ => unreachable!(),
                };
                Ok(PlistValue::Integer(val))
            }
            _ if hi == 0x40 => {
                let (len, payload_start) = self.read_length(offset, lo)?;
                let end = payload_start
                    .checked_add(len)
                    .ok_or(PlistError::InvalidFormat("data length overflow".to_owned()))?;
                if end > self.payload_bound(offset) {
                    return Err(PlistError::InvalidFormat(
                        "truncated data payload".to_owned(),
                    ));
                }
                self.charge_bytes(len)?;
                Ok(PlistValue::Data(self.bytes[payload_start..end].to_vec()))
            }
            _ if hi == 0x50 => {
                let (len, payload_start) = self.read_length(offset, lo)?;
                let end = payload_start
                    .checked_add(len)
                    .ok_or(PlistError::InvalidFormat(
                        "ASCII string overflow".to_owned(),
                    ))?;
                if end > self.payload_bound(offset) {
                    return Err(PlistError::InvalidFormat(
                        "truncated ASCII string".to_owned(),
                    ));
                }
                let s = std::str::from_utf8(&self.bytes[payload_start..end]).map_err(|err| {
                    PlistError::InvalidFormat(format!("invalid UTF-8/ASCII bplist string: {err}"))
                })?;
                self.charge_bytes(len)?;
                Ok(PlistValue::String(s.to_owned()))
            }
            _ if hi == 0x60 => {
                let (char_count, payload_start) = self.read_length(offset, lo)?;
                let byte_len = char_count.checked_mul(2).ok_or(PlistError::InvalidFormat(
                    "UTF-16 string overflow".to_owned(),
                ))?;
                let end = payload_start
                    .checked_add(byte_len)
                    .ok_or(PlistError::InvalidFormat(
                        "UTF-16 string overflow".to_owned(),
                    ))?;
                if end > self.payload_bound(offset) {
                    return Err(PlistError::InvalidFormat(
                        "truncated UTF-16 string".to_owned(),
                    ));
                }
                self.charge_bytes(byte_len)?;
                let mut units = Vec::with_capacity(char_count);
                for chunk in self.bytes[payload_start..end].as_chunks::<2>().0 {
                    units.push(u16::from_be_bytes(*chunk));
                }
                let s = String::from_utf16(&units).map_err(|err| {
                    PlistError::InvalidFormat(format!("invalid UTF-16BE bplist string: {err}"))
                })?;
                self.charge_bytes(s.len().saturating_sub(byte_len))?;
                Ok(PlistValue::String(s))
            }
            _ if hi == 0xA0 => {
                let (count, refs_start) = self.read_length(offset, lo)?;
                if count > MAX_PLIST_OBJECTS {
                    return Err(PlistError::LimitExceeded("array exceeds object limit"));
                }
                let refs_bytes = count
                    .checked_mul(self.object_ref_size)
                    .ok_or_else(|| PlistError::InvalidFormat("array refs overflow".to_owned()))?;
                let refs_end = refs_start
                    .checked_add(refs_bytes)
                    .ok_or_else(|| PlistError::InvalidFormat("array refs overflow".to_owned()))?;
                if refs_end > self.payload_bound(offset) {
                    return Err(PlistError::InvalidFormat("truncated array refs".to_owned()));
                }
                self.charge_bytes(count.saturating_mul(std::mem::size_of::<PlistValue>()))?;
                let mut items = Vec::with_capacity(count);
                for i in 0..count {
                    let ref_pos = refs_start + i * self.object_ref_size;
                    let child_idx = self.read_obj_ref(ref_pos)?;
                    items.push(self.decode(child_idx, depth + 1)?);
                }
                Ok(PlistValue::Array(items))
            }
            _ if hi == 0xD0 => {
                let (count, refs_start) = self.read_length(offset, lo)?;
                if count > MAX_PLIST_OBJECTS {
                    return Err(PlistError::LimitExceeded("dict exceeds object limit"));
                }
                let half_bytes = count
                    .checked_mul(self.object_ref_size)
                    .ok_or_else(|| PlistError::InvalidFormat("dict refs overflow".to_owned()))?;
                let total_bytes = half_bytes
                    .checked_mul(2)
                    .ok_or_else(|| PlistError::InvalidFormat("dict refs overflow".to_owned()))?;
                let refs_end = refs_start
                    .checked_add(total_bytes)
                    .ok_or_else(|| PlistError::InvalidFormat("dict refs overflow".to_owned()))?;
                if refs_end > self.payload_bound(offset) {
                    return Err(PlistError::InvalidFormat("truncated dict refs".to_owned()));
                }
                self.charge_bytes(
                    count.saturating_mul(std::mem::size_of::<(String, PlistValue)>()),
                )?;
                let val_refs_start = refs_start + half_bytes;
                let mut map = BTreeMap::new();
                for i in 0..count {
                    let key_idx = self.read_obj_ref(refs_start + i * self.object_ref_size)?;
                    let val_idx = self.read_obj_ref(val_refs_start + i * self.object_ref_size)?;
                    let key = match self.decode(key_idx, depth + 1)? {
                        PlistValue::String(s) => s,
                        _ => {
                            return Err(PlistError::InvalidFormat(
                                "dict key in bplist is not a string".to_owned(),
                            ));
                        }
                    };
                    let val = self.decode(val_idx, depth + 1)?;
                    map.insert(key, val);
                }
                Ok(PlistValue::Dict(map))
            }
            other => Err(PlistError::InvalidFormat(format!(
                "unsupported bplist marker 0x{other:02x}"
            ))),
        }
    }
}

// ============================================================================
// Serializers (XML and bplist00)
// ============================================================================

fn ensure_xml_capacity(out: &str, additional: usize) -> Result<(), PlistError> {
    if out
        .len()
        .checked_add(additional)
        .is_none_or(|len| len > MAX_PLIST_BYTES)
    {
        return Err(PlistError::LimitExceeded("XML plist output exceeds 16 MiB"));
    }
    Ok(())
}

/// Appends `text` to the XML output after verifying the document stays within
/// [`MAX_PLIST_BYTES`]. Every write to the XML buffer goes through this helper
/// so fixed tags and document framing are bounded before allocation too.
fn push_xml(out: &mut String, text: &str) -> Result<(), PlistError> {
    ensure_xml_capacity(out, text.len())?;
    out.push_str(text);
    Ok(())
}

/// Serializes a [`PlistValue`] as an XML Property List document.
///
/// # Errors
///
/// Returns [`PlistError`] if nesting depth, object count, or output size
/// bounds are exceeded or if a float/date is non-finite.
pub fn to_xml(value: &PlistValue) -> Result<String, PlistError> {
    let mut out = String::new();
    push_xml(
        &mut out,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n",
    )?;
    let mut count = 0usize;
    write_xml_value(value, 0, &mut count, &mut out)?;
    push_xml(&mut out, "</plist>\n")?;
    Ok(out)
}

fn write_xml_value(
    value: &PlistValue,
    depth: usize,
    count: &mut usize,
    out: &mut String,
) -> Result<(), PlistError> {
    if depth >= MAX_PLIST_DEPTH {
        return Err(PlistError::LimitExceeded("plist nesting exceeds depth 64"));
    }
    *count += 1;
    if *count > MAX_PLIST_OBJECTS {
        return Err(PlistError::LimitExceeded("too many plist objects"));
    }
    let indent = "\t".repeat(depth);
    match value {
        PlistValue::Dict(map) => {
            push_xml(out, &indent)?;
            if map.is_empty() {
                return push_xml(out, "<dict/>\n");
            }
            push_xml(out, "<dict>\n")?;
            let inner_indent = "\t".repeat(depth + 1);
            for (k, v) in map {
                push_xml(out, &inner_indent)?;
                push_xml(out, "<key>")?;
                write_escaped_xml(out, k)?;
                push_xml(out, "</key>\n")?;
                write_xml_value(v, depth + 1, count, out)?;
            }
            push_xml(out, &indent)?;
            push_xml(out, "</dict>\n")?;
        }
        PlistValue::Array(items) => {
            push_xml(out, &indent)?;
            if items.is_empty() {
                return push_xml(out, "<array/>\n");
            }
            push_xml(out, "<array>\n")?;
            for item in items {
                write_xml_value(item, depth + 1, count, out)?;
            }
            push_xml(out, &indent)?;
            push_xml(out, "</array>\n")?;
        }
        PlistValue::String(s) => {
            push_xml(out, &indent)?;
            push_xml(out, "<string>")?;
            write_escaped_xml(out, s)?;
            push_xml(out, "</string>\n")?;
        }
        PlistValue::Integer(n) => {
            push_xml(out, &indent)?;
            push_xml(out, "<integer>")?;
            push_xml(out, &n.to_string())?;
            push_xml(out, "</integer>\n")?;
        }
        PlistValue::Real(r) => {
            if !r.is_finite() {
                return Err(PlistError::InvalidFormat(
                    "non-finite real cannot be serialized to XML plist".to_owned(),
                ));
            }
            push_xml(out, &indent)?;
            push_xml(out, "<real>")?;
            push_xml(out, &r.to_string())?;
            push_xml(out, "</real>\n")?;
        }
        PlistValue::Boolean(b) => {
            push_xml(out, &indent)?;
            push_xml(out, if *b { "<true/>\n" } else { "<false/>\n" })?;
        }
        PlistValue::Data(bytes) => {
            let encoded_len = bytes
                .len()
                .div_ceil(3)
                .checked_mul(4)
                .ok_or(PlistError::LimitExceeded("base64 output size overflow"))?;
            let overhead = indent
                .len()
                .checked_add("<data>".len() + "</data>\n".len())
                .ok_or(PlistError::LimitExceeded("XML plist output exceeds 16 MiB"))?;
            ensure_xml_capacity(
                out,
                encoded_len
                    .checked_add(overhead)
                    .ok_or(PlistError::LimitExceeded("XML plist output exceeds 16 MiB"))?,
            )?;
            let encoded = encode_base64(bytes);
            push_xml(out, &indent)?;
            push_xml(out, "<data>")?;
            push_xml(out, &encoded)?;
            push_xml(out, "</data>\n")?;
        }
        PlistValue::Date(secs) => {
            let formatted = format_iso8601_apple_secs(*secs)?;
            push_xml(out, &indent)?;
            push_xml(out, "<date>")?;
            push_xml(out, &formatted)?;
            push_xml(out, "</date>\n")?;
        }
    }
    Ok(())
}

/// Streams XML-escaped `input` directly into `out`, checking the global
/// [`MAX_PLIST_BYTES`] cap before every chunk/entity is appended so a hostile
/// string cannot allocate an escaped copy many times larger than the cap.
/// Returns `true` for characters forbidden in XML 1.0 text
/// (`0x00..=0x08`, `0x0B`, `0x0C`, `0x0E..=0x1F`, plus the
/// noncharacters `U+FFFE`/`U+FFFF`), which cannot be represented
/// even as character references.
#[must_use]
pub fn is_xml_forbidden_control(ch: char) -> bool {
    matches!(ch, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}

/// Validates that `s` can appear in an XML plist string.
///
/// # Errors
///
/// Returns [`PlistError::InvalidFormat`] if `s` contains an
/// XML-1.0-forbidden control character.
pub fn validate_plist_string(s: &str) -> Result<(), PlistError> {
    if s.chars().any(is_xml_forbidden_control) {
        return Err(PlistError::InvalidFormat(
            "string contains XML-1.0 forbidden control character".to_owned(),
        ));
    }
    Ok(())
}

fn write_escaped_xml(out: &mut String, input: &str) -> Result<(), PlistError> {
    validate_plist_string(input)?;
    let mut last = 0;
    for (idx, ch) in input.char_indices() {
        let escaped = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&apos;",
            _ => continue,
        };
        if idx > last {
            push_xml(out, &input[last..idx])?;
        }
        push_xml(out, escaped)?;
        last = idx + ch.len_utf8();
    }
    if last < input.len() {
        push_xml(out, &input[last..])?;
    }
    Ok(())
}

/// Serializes a [`PlistValue`] as a binary `bplist00` buffer.
///
/// # Errors
///
/// Returns [`PlistError`] if nesting depth, object count, or output size
/// bounds are exceeded.
pub fn to_binary(value: &PlistValue) -> Result<Vec<u8>, PlistError> {
    let mut nodes = Vec::new();
    let mut budget = BinaryCollectBudget::new();
    budget.reserve_node()?;
    let top_idx = collect_binary_nodes(value, 0, &mut nodes, &mut budget)?;
    let num_objects = nodes.len();
    let ref_size = min_uint_bytes(num_objects as u64);

    let mut body = Vec::from(b"bplist00".as_slice());
    let mut offsets = Vec::with_capacity(num_objects);
    for node in &nodes {
        let node_len = binary_node_len(node, ref_size).ok_or(PlistError::LimitExceeded(
            "binary plist output size overflow",
        ))?;
        ensure_binary_capacity(body.len(), node_len)?;
        offsets.push(body.len() as u64);
        write_binary_node(node, ref_size, &mut body);
    }

    let offset_table_offset = body.len() as u64;
    let offset_int_size = min_uint_bytes(offset_table_offset);
    let offset_table_bytes =
        num_objects
            .checked_mul(offset_int_size)
            .ok_or(PlistError::LimitExceeded(
                "binary plist output size overflow",
            ))?;
    ensure_binary_capacity(
        body.len(),
        offset_table_bytes
            .checked_add(32)
            .ok_or(PlistError::LimitExceeded(
                "binary plist output size overflow",
            ))?,
    )?;
    for off in offsets {
        write_be_uint(&mut body, off, offset_int_size);
    }

    // 32-byte trailer
    body.extend_from_slice(&[0u8; 6]);
    body.push(offset_int_size as u8);
    body.push(ref_size as u8);
    body.extend_from_slice(&(num_objects as u64).to_be_bytes());
    body.extend_from_slice(&(top_idx as u64).to_be_bytes());
    body.extend_from_slice(&offset_table_offset.to_be_bytes());
    Ok(body)
}

fn ensure_binary_capacity(current: usize, additional: usize) -> Result<(), PlistError> {
    if current
        .checked_add(additional)
        .is_none_or(|len| len > MAX_PLIST_BYTES)
    {
        return Err(PlistError::LimitExceeded(
            "binary plist output exceeds 16 MiB",
        ));
    }
    Ok(())
}

fn binary_marker_len(len: usize) -> usize {
    if len < 15 {
        1
    } else if len <= u8::MAX as usize {
        3
    } else if len <= u16::MAX as usize {
        4
    } else if len <= u32::MAX as usize {
        6
    } else {
        10
    }
}

fn binary_node_len(node: &BinaryNode<'_>, ref_size: usize) -> Option<usize> {
    let simple = match node {
        BinaryNode::Boolean(_) => 1,
        BinaryNode::Integer(n) => {
            if *n >= 0 {
                let u = *n as u64;
                if u <= u64::from(u8::MAX) {
                    2
                } else if u <= u64::from(u16::MAX) {
                    3
                } else if u <= u64::from(u32::MAX) {
                    5
                } else {
                    9
                }
            } else {
                9
            }
        }
        BinaryNode::Real(_) | BinaryNode::Date(_) => 9,
        BinaryNode::Data(bytes) => binary_marker_len(bytes.len()).checked_add(bytes.len())?,
        BinaryNode::Str(s) => {
            if s.is_ascii() {
                binary_marker_len(s.len()).checked_add(s.len())?
            } else {
                let units = s.encode_utf16().count();
                binary_marker_len(units).checked_add(units.checked_mul(2)?)?
            }
        }
        BinaryNode::Array(refs) => {
            binary_marker_len(refs.len()).checked_add(refs.len().checked_mul(ref_size)?)?
        }
        BinaryNode::Dict(pairs) => binary_marker_len(pairs.len())
            .checked_add(pairs.len().checked_mul(ref_size)?.checked_mul(2)?)?,
    };
    Some(simple)
}

enum BinaryNode<'a> {
    Boolean(bool),
    Integer(i64),
    Real(f64),
    Date(f64),
    Data(&'a [u8]),
    Str(&'a str),
    Array(Vec<usize>),
    Dict(Vec<(usize, usize)>),
}

/// Shared accounting for binary encoding reservations across nested containers.
///
/// Both budgets cover not just already-pushed nodes but also slots reserved by
/// open ancestors for their direct children, so nested containers cannot each
/// reserve against the same unspent object/reference budget.
struct BinaryCollectBudget {
    remaining_objects: usize,
    remaining_refs: usize,
}

impl BinaryCollectBudget {
    fn new() -> Self {
        Self {
            remaining_objects: MAX_PLIST_OBJECTS,
            remaining_refs: MAX_PLIST_OBJECTS,
        }
    }

    fn reserve_node(&mut self) -> Result<(), PlistError> {
        if self.remaining_objects == 0 {
            return Err(PlistError::LimitExceeded("too many plist objects"));
        }
        self.remaining_objects -= 1;
        Ok(())
    }

    fn reserve_children(&mut self, refs: usize) -> Result<(), PlistError> {
        if refs > self.remaining_objects || refs > self.remaining_refs {
            return Err(PlistError::LimitExceeded("too many plist objects"));
        }
        self.remaining_objects -= refs;
        self.remaining_refs -= refs;
        Ok(())
    }
}

fn collect_binary_nodes<'a>(
    value: &'a PlistValue,
    depth: usize,
    nodes: &mut Vec<BinaryNode<'a>>,
    budget: &mut BinaryCollectBudget,
) -> Result<usize, PlistError> {
    if depth >= MAX_PLIST_DEPTH {
        return Err(PlistError::LimitExceeded("plist nesting exceeds depth 64"));
    }
    // This node's object slot was reserved by the caller (the root through
    // `reserve_node`, every child through its container's `reserve_children`).
    let idx = nodes.len();
    match value {
        PlistValue::Boolean(b) => nodes.push(BinaryNode::Boolean(*b)),
        PlistValue::Integer(i) => nodes.push(BinaryNode::Integer(*i)),
        PlistValue::Real(r) => {
            if !r.is_finite() {
                return Err(PlistError::InvalidFormat(
                    "non-finite real cannot be serialized to binary plist".to_owned(),
                ));
            }
            nodes.push(BinaryNode::Real(*r));
        }
        PlistValue::Date(d) => {
            validate_apple_date_secs(*d)?;
            nodes.push(BinaryNode::Date(*d));
        }
        PlistValue::Data(bytes) => nodes.push(BinaryNode::Data(bytes)),
        PlistValue::String(s) => nodes.push(BinaryNode::Str(s)),
        PlistValue::Array(items) => {
            let count = items.len();
            // Deduct the container's child slots before reserving reference
            // storage so nested containers share one budget.
            budget.reserve_children(count)?;
            let mut refs = Vec::with_capacity(count);
            nodes.push(BinaryNode::Array(Vec::new()));
            for item in items {
                refs.push(collect_binary_nodes(item, depth + 1, nodes, budget)?);
            }
            nodes[idx] = BinaryNode::Array(refs);
        }
        PlistValue::Dict(map) => {
            let pair_count = map.len();
            let child_count = pair_count
                .checked_mul(2)
                .ok_or(PlistError::LimitExceeded("too many plist objects"))?;
            budget.reserve_children(child_count)?;
            let mut pairs = Vec::with_capacity(pair_count);
            nodes.push(BinaryNode::Dict(Vec::new()));
            for (k, v) in map {
                let k_idx = nodes.len();
                nodes.push(BinaryNode::Str(k));
                let v_idx = collect_binary_nodes(v, depth + 1, nodes, budget)?;
                pairs.push((k_idx, v_idx));
            }
            nodes[idx] = BinaryNode::Dict(pairs);
        }
    }
    Ok(idx)
}

fn write_binary_node(node: &BinaryNode<'_>, ref_size: usize, out: &mut Vec<u8>) {
    match node {
        BinaryNode::Boolean(b) => out.push(if *b { 0x09 } else { 0x08 }),
        BinaryNode::Integer(n) => {
            if *n >= 0 {
                let u = *n as u64;
                if u <= u64::from(u8::MAX) {
                    out.push(0x10);
                    out.push(u as u8);
                } else if u <= u64::from(u16::MAX) {
                    out.push(0x11);
                    out.extend_from_slice(&(u as u16).to_be_bytes());
                } else if u <= u64::from(u32::MAX) {
                    out.push(0x12);
                    out.extend_from_slice(&(u as u32).to_be_bytes());
                } else {
                    out.push(0x13);
                    out.extend_from_slice(&n.to_be_bytes());
                }
            } else {
                out.push(0x13);
                out.extend_from_slice(&n.to_be_bytes());
            }
        }
        BinaryNode::Real(r) => {
            out.push(0x23);
            out.extend_from_slice(&r.to_be_bytes());
        }
        BinaryNode::Date(d) => {
            out.push(0x33);
            out.extend_from_slice(&d.to_be_bytes());
        }
        BinaryNode::Data(bytes) => {
            write_marker_with_len(out, 0x40, bytes.len());
            out.extend_from_slice(bytes);
        }
        BinaryNode::Str(s) => {
            if s.is_ascii() {
                write_marker_with_len(out, 0x50, s.len());
                out.extend_from_slice(s.as_bytes());
            } else {
                let units: Vec<u16> = s.encode_utf16().collect();
                write_marker_with_len(out, 0x60, units.len());
                for u in units {
                    out.extend_from_slice(&u.to_be_bytes());
                }
            }
        }
        BinaryNode::Array(refs) => {
            write_marker_with_len(out, 0xA0, refs.len());
            for &r in refs {
                write_be_uint(out, r as u64, ref_size);
            }
        }
        BinaryNode::Dict(pairs) => {
            write_marker_with_len(out, 0xD0, pairs.len());
            for &(k, _) in pairs {
                write_be_uint(out, k as u64, ref_size);
            }
            for &(_, v) in pairs {
                write_be_uint(out, v as u64, ref_size);
            }
        }
    }
}

fn write_marker_with_len(out: &mut Vec<u8>, kind_hi: u8, len: usize) {
    if len < 15 {
        out.push(kind_hi | (len as u8));
    } else {
        out.push(kind_hi | 0x0F);
        let u = len as u64;
        if u <= u64::from(u8::MAX) {
            out.push(0x10);
            out.push(u as u8);
        } else if u <= u64::from(u16::MAX) {
            out.push(0x11);
            out.extend_from_slice(&(u as u16).to_be_bytes());
        } else if u <= u64::from(u32::MAX) {
            out.push(0x12);
            out.extend_from_slice(&(u as u32).to_be_bytes());
        } else {
            out.push(0x13);
            out.extend_from_slice(&u.to_be_bytes());
        }
    }
}

const fn min_uint_bytes(max_val: u64) -> usize {
    if max_val <= u8::MAX as u64 {
        1
    } else if max_val <= u16::MAX as u64 {
        2
    } else if max_val <= u32::MAX as u64 {
        4
    } else {
        8
    }
}

fn write_be_uint(out: &mut Vec<u8>, val: u64, width: usize) {
    let bytes = val.to_be_bytes();
    out.extend_from_slice(&bytes[8 - width..]);
}

// ============================================================================
// Base64 & ISO-8601 Date Helpers (zero external dependencies)
// ============================================================================

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let triple = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(B64_ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_ALPHABET[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_ALPHABET[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn decode_base64(input: &str) -> Result<Vec<u8>, PlistError> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return Err(PlistError::InvalidFormat(
            "invalid base64 length in <data>".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    let (chunks, _) = clean.as_chunks::<4>();
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_last = (idx + 1) * 4 == clean.len();
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                if !is_last || i < 2 {
                    return Err(PlistError::InvalidFormat(
                        "misplaced '=' padding in <data>".to_owned(),
                    ));
                }
                pad += 1;
            } else {
                if pad > 0 {
                    return Err(PlistError::InvalidFormat(
                        "non-trailing '=' padding in <data>".to_owned(),
                    ));
                }
                vals[i] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => {
                        return Err(PlistError::InvalidFormat(
                            "invalid base64 character in <data>".to_owned(),
                        ));
                    }
                };
            }
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pad == 0 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Ok(out)
}

fn validate_apple_date_secs(apple_secs: f64) -> Result<f64, PlistError> {
    if !apple_secs.is_finite() || !(-MAX_APPLE_SECS..=MAX_APPLE_SECS).contains(&apple_secs) {
        return Err(PlistError::InvalidFormat(
            "plist date out of supported range".to_owned(),
        ));
    }
    Ok(apple_secs)
}

fn parse_iso8601_apple_secs(s: &str) -> Result<f64, PlistError> {
    // Expected format: YYYY-MM-DDTHH:MM:SSZ
    let rest = s
        .strip_suffix('Z')
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid plist <date>: {s}")))?;
    let (date_part, time_part) = rest
        .split_once('T')
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid plist <date>: {s}")))?;
    let mut d_parts = date_part.split('-');
    let year_str = d_parts
        .next()
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date year: {s}")))?;
    // Exactly four ASCII digits: `99-...`, `02026-...`, and `+2026-...`
    // are all rejected even though they parse as in-range years.
    if year_str.len() != 4 || !year_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PlistError::InvalidFormat(format!("invalid date year: {s}")));
    }
    let year: i64 = year_str
        .parse()
        .map_err(|_| PlistError::InvalidFormat(format!("invalid date year: {s}")))?;
    if !(MIN_PLIST_YEAR..=MAX_PLIST_YEAR).contains(&year) {
        return Err(PlistError::InvalidFormat(format!(
            "plist date year out of range: {s}"
        )));
    }
    let month: u32 = d_parts
        .next()
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date month: {s}")))?;
    let day: u32 = d_parts
        .next()
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date day: {s}")))?;
    if d_parts.next().is_some()
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
    {
        return Err(PlistError::InvalidFormat(format!("invalid date: {s}")));
    }

    let mut t_parts = time_part.split(':');
    let hour: u32 = t_parts
        .next()
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date hour: {s}")))?;
    let min: u32 = t_parts
        .next()
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date minute: {s}")))?;
    let sec_raw = t_parts
        .next()
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date second: {s}")))?;
    // Optional fractional seconds (`SS.fff`) are stored in the `f64`
    // Apple-seconds value.
    let (sec_str, frac_str) = match sec_raw.split_once('.') {
        Some((whole, frac)) => (whole, Some(frac)),
        None => (sec_raw, None),
    };
    let sec: u32 = sec_str
        .parse()
        .ok()
        .filter(|_| !sec_str.is_empty() && sec_str.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date second: {s}")))?;
    // Fractional seconds are parsed with pure integer millisecond
    // arithmetic (never through `f64` before rounding): take the
    // first three digits (zero-padded) as whole milliseconds, then
    // round half UP on the fourth digit — an exact half-millisecond
    // (`...5` followed by zeros) rounds away from zero, matching
    // the serializer's single `(secs * 1000).round()`.
    let frac_ms: i64 = match frac_str {
        None => 0,
        Some(frac) => {
            if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return Err(PlistError::InvalidFormat(format!(
                    "invalid date fractional seconds: {s}"
                )));
            }
            let bytes = frac.as_bytes();
            let mut ms: i64 = 0;
            for idx in 0..3 {
                let digit = bytes.get(idx).copied().unwrap_or(b'0');
                ms = ms * 10 + i64::from(digit - b'0');
            }
            if bytes.get(3).copied().is_some_and(|b| b >= b'5') {
                ms += 1;
            }
            ms
        }
    };
    if t_parts.next().is_some() || hour > 23 || min > 59 || sec > 59 {
        return Err(PlistError::InvalidFormat(format!("invalid time: {s}")));
    }

    let unix_days = days_from_civil(year, month, day)?;
    let time_secs = i64::from(hour) * 3_600 + i64::from(min) * 60 + i64::from(sec);
    let unix_secs = unix_days
        .checked_mul(86_400)
        .and_then(|v| v.checked_add(time_secs))
        .ok_or_else(|| PlistError::InvalidFormat(format!("plist date overflow: {s}")))?;
    // Total integer milliseconds (frac_ms may be 1000 after
    // rounding, carrying into the next second naturally).
    let unix_ms = unix_secs
        .checked_mul(1000)
        .and_then(|v| v.checked_add(frac_ms))
        .ok_or_else(|| PlistError::InvalidFormat(format!("plist date overflow: {s}")))?;
    // Millisecond rounding may carry past the last representable
    // instant (`9999-12-31T23:59:59.999Z`): e.g. `...59.9995Z`
    // rounds frac_ms to 1000 and carries into year 10000, which the
    // serializer (`civil_from_days`, years 0001..=9999) can never
    // emit. Reject cleanly at parse time so parsed dates are
    // ALWAYS valid for XML serialization.
    let max_unix_ms = days_from_civil(MAX_PLIST_YEAR, 12, 31)?
        .checked_mul(86_400_000)
        .and_then(|v| v.checked_add(86_399_999))
        .ok_or_else(|| PlistError::InvalidFormat(format!("plist date overflow: {s}")))?;
    if unix_ms > max_unix_ms {
        return Err(PlistError::InvalidFormat(format!(
            "plist date exceeds maximum representable date: {s}"
        )));
    }
    let apple_ms = unix_ms
        .checked_sub(APPLE_EPOCH_UNIX_OFFSET_SECS * 1000)
        .ok_or_else(|| PlistError::InvalidFormat(format!("plist date underflow: {s}")))?;
    Ok(apple_ms as f64 / 1000.0)
}

/// Returns the number of days in `month` of `year` (proleptic Gregorian,
/// leap-year aware).
#[must_use]
pub const fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            // Euclidean modulo keeps leap-year rules correct for
            // negative (BCE) years too.
            let leap =
                year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0);
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

fn format_iso8601_apple_secs(apple_secs: f64) -> Result<String, PlistError> {
    validate_apple_date_secs(apple_secs)?;
    // Preserve fractional seconds at exact MILLISECOND precision
    // (trailing zeros trimmed) instead of rounding to whole
    // seconds. Rounding the fraction to whole milliseconds —
    // rather than emitting raw nanoseconds — keeps `f64` grid
    // drift (e.g. `.002` stored at 2^29-second magnitude reading
    // back as `.002000093`) from corrupting the emitted digits:
    // `2026-01-02T03:04:05.002Z` serializes back as `.002`, and
    // `1999-12-31T23:59:59.998Z` as `.998`, exactly.
    // Split into whole seconds + integer milliseconds ONCE,
    // exactly as `apple_secs_to_js_ms` in both JS bindings does
    // (floor, then `(frac * 1000.0).round()`), then carry in pure
    // integer arithmetic — so exact half-milliseconds round-trip
    // consistently with the parser and never double-round.
    let whole = apple_secs.floor();
    if !whole.is_finite() || whole < (i64::MIN as f64) || whole >= (i64::MAX as f64) {
        return Err(PlistError::InvalidFormat(
            "plist date out of i64 range".to_owned(),
        ));
    }
    let frac = apple_secs - whole;
    let mut whole_i64 = whole as i64;
    let mut ms_frac = (frac * 1000.0).round() as i64;
    if ms_frac >= 1000 {
        whole_i64 = whole_i64
            .checked_add(1)
            .ok_or_else(|| PlistError::InvalidFormat("plist date overflow".to_owned()))?;
        ms_frac = 0;
    }
    let nanos = ms_frac * 1_000_000;
    let unix_secs = whole_i64
        .checked_add(APPLE_EPOCH_UNIX_OFFSET_SECS)
        .ok_or_else(|| PlistError::InvalidFormat("plist date overflow".to_owned()))?;
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days)?;
    // `civil_from_days` enforces positive 4-digit years (0001..=9999),
    // so the serializer never emits unreadable negative years.
    let hour = secs_of_day / 3_600;
    let min = (secs_of_day % 3_600) / 60;
    let sec = secs_of_day % 60;
    if nanos == 0 {
        return Ok(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z"
        ));
    }
    let frac_digits = format!("{nanos:09}");
    let trimmed = frac_digits.trim_end_matches('0');
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}.{trimmed}Z"
    ))
}

// Howard Hinnant's civil calendar algorithms (public domain).
fn days_from_civil(y: i64, m: u32, d: u32) -> Result<i64, PlistError> {
    if !(MIN_PLIST_YEAR..=MAX_PLIST_YEAR).contains(&y) {
        return Err(PlistError::InvalidFormat(
            "plist date year out of range".to_owned(),
        ));
    }
    let y = y
        .checked_sub(if m <= 2 { 1 } else { 0 })
        .ok_or_else(|| PlistError::InvalidFormat("plist date year overflow".to_owned()))?;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m_adj = i64::from(m) + if m > 2 { -3 } else { 9 };
    let doy = (153 * m_adj + 2) / 5 + i64::from(d) - 1;
    let doe = yoe
        .checked_mul(365)
        .and_then(|v| v.checked_add(yoe / 4))
        .and_then(|v| v.checked_sub(yoe / 100))
        .and_then(|v| v.checked_add(doy))
        .ok_or_else(|| PlistError::InvalidFormat("plist date day overflow".to_owned()))?;
    era.checked_mul(146_097)
        .and_then(|v| v.checked_add(doe))
        .and_then(|v| v.checked_sub(719_468))
        .ok_or_else(|| PlistError::InvalidFormat("plist date epoch overflow".to_owned()))
}

fn civil_from_days(z: i64) -> Result<(i64, u32, u32), PlistError> {
    let z = z
        .checked_add(719_468)
        .ok_or_else(|| PlistError::InvalidFormat("plist date day overflow".to_owned()))?;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = era
        .checked_mul(400)
        .and_then(|v| v.checked_add(yoe))
        .ok_or_else(|| PlistError::InvalidFormat("plist date year overflow".to_owned()))?;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y
        .checked_add(if m <= 2 { 1 } else { 0 })
        .ok_or_else(|| PlistError::InvalidFormat("plist date year overflow".to_owned()))?;
    if !(MIN_PLIST_YEAR..=MAX_PLIST_YEAR).contains(&year) {
        return Err(PlistError::InvalidFormat(
            "plist date year out of range".to_owned(),
        ));
    }
    Ok((year, m as u32, d as u32))
}

/// Error returned by bounded plist file helpers ([`read_file`],
/// [`write_xml_file`], [`write_binary_file`]).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub enum PlistIoError {
    /// Plist parsing or serialization failure.
    Plist(PlistError),
    /// Filesystem I/O failure.
    Io(std::io::Error),
}

#[cfg(not(target_arch = "wasm32"))]
impl fmt::Display for PlistIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plist(err) => err.fmt(f),
            Self::Io(err) => write!(f, "plist file I/O failed: {err}"),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::error::Error for PlistIoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Plist(err) => Some(err),
            Self::Io(err) => Some(err),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<PlistError> for PlistIoError {
    fn from(err: PlistError) -> Self {
        Self::Plist(err)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<std::io::Error> for PlistIoError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Reads and parses a property list file (XML or binary `bplist00`), enforcing
/// [`MAX_PLIST_BYTES`] before unbounded allocation.
///
/// # Errors
///
/// Returns [`PlistIoError::Io`] on filesystem failure or [`PlistIoError::Plist`]
/// if the file exceeds [`MAX_PLIST_BYTES`] or is malformed.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_file(path: &std::path::Path) -> Result<PlistValue, PlistIoError> {
    use std::io::Read as _;

    // Open WITHOUT ever blocking on a FIFO: on Unix the open uses
    // `O_NONBLOCK | O_CLOEXEC`, and the opened handle is immediately
    // `fstat`-checked — non-regular files (FIFOs, sockets, devices,
    // directories) are rejected BEFORE any `read()`, so a FIFO can
    // neither block a sync caller nor pin an async worker thread.
    // On Windows the handle must additionally be a disk file
    // (`GetFileType == FILE_TYPE_DISK`, any Windows build).
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(PlistIoError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "plist path is not a regular file",
        )));
    }
    #[cfg(windows)]
    {
        // Explicit `GetFileType(handle) == FILE_TYPE_DISK` check via
        // the crate-root scoped helper (this module forbids
        // `unsafe_code`, and the `windows-sys` bindings are not
        // enabled in standalone `darwin-plist` builds): pipes,
        // devices, and FIFOs are rejected consistently with Unix.
        if !crate::windows_file_is_regular_disk(&file) {
            return Err(PlistIoError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "plist path is not a regular file",
            )));
        }
    }
    let mut buf = Vec::new();
    file.take((MAX_PLIST_BYTES as u64) + 1)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_PLIST_BYTES {
        return Err(PlistIoError::Plist(PlistError::LimitExceeded(
            "plist file exceeds MAX_PLIST_BYTES",
        )));
    }
    Ok(parse_plist(&buf)?)
}

#[cfg(not(target_arch = "wasm32"))]
struct PlistTempFileGuard {
    path: std::path::PathBuf,
    armed: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl PlistTempFileGuard {
    fn new(path: std::path::PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for PlistTempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_write_target_path(path: &std::path::Path) -> Result<&std::path::Path, std::io::Error> {
    let encoded = path.as_os_str().as_encoded_bytes();
    if encoded.is_empty() || encoded.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target path must be non-empty without NUL bytes",
        ));
    }
    // Reject raw trailing separators / current-dir segments BEFORE
    // `Path::components()` (which normalizes a trailing `/.` away,
    // hiding it from a components-based check).
    let last_is_sep = encoded
        .last()
        .copied()
        .is_some_and(|b| b == b'/' || b == b'\\');
    let raw_ends_with_curdir = encoded.ends_with(b"/.") || encoded.ends_with(b"\\.");
    let ends_with_dot = raw_ends_with_curdir
        || matches!(
            path.components().next_back(),
            Some(std::path::Component::CurDir)
        );
    if last_is_sep || ends_with_dot || path.file_name().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target path must name a file",
        ));
    }
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => std::path::Path::new("."),
    };
    Ok(parent)
}

#[cfg(not(target_arch = "wasm32"))]
fn next_temp_file_name() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher as _, Hasher as _};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(seq);
    hasher.write_u32(std::process::id());
    let rand = hasher.finish();
    format!(".vaeljs-plist-tmp-{}-{seq}-{rand:016x}", std::process::id())
}

/// Whether a parent directory may be used for an atomic plist
/// write, given its owner `st_uid`, its `st_mode`, and our `euid`.
///
/// Accepted ONLY when:
/// - owned by us (`st_uid == euid`) AND not group/world-writable
///   (`(st_mode & 0o022) == 0`) unless the sticky bit is set
///   (`(st_mode & S_ISVTX) != 0`), OR
/// - root-owned (`st_uid == 0`) AND sticky — the system temp
///   directories (`/tmp`, `/var/tmp`) where no unprivileged foreign
///   user owns the parent.
///
/// ANY foreign non-root-owned directory is rejected EVEN IF sticky
/// (`st_uid != euid && !(st_uid == 0 && sticky)`): an untrusted
/// parent owner could otherwise rename/swap the staging entry
/// between the `fstatat` identity check and the `AT_REMOVEDIR`,
/// so sticky alone never legitimizes a foreign owner.
#[cfg(all(not(target_arch = "wasm32"), unix))]
fn atomic_parent_dir_allowed(
    st_uid: libc::uid_t,
    st_mode: libc::mode_t,
    euid: libc::uid_t,
) -> bool {
    let sticky = (st_mode & libc::S_ISVTX) != 0;
    (st_uid == euid && ((st_mode & 0o022) == 0 || sticky)) || (st_uid == 0 && sticky)
}

/// Unix atomic write: holds an open directory fd
/// (`O_DIRECTORY | O_RDONLY | O_CLOEXEC`) for the parent, creates
/// the temp file via `openat` (`O_CREAT | O_EXCL | O_RDWR |
/// O_NOFOLLOW`), writes + `sync_all`, verifies `fstat` of the open
/// temp fd matches the directory entry, then `renameat`s WITHIN
/// the directory fd while the temp fd is still open, and only then
/// closes. The temp file is never closed-then-renamed by pathname,
/// so a swapped parent directory or temp entry cannot redirect
/// the write.
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[allow(unsafe_code)]
fn write_bytes_atomic_unix(
    path: &std::path::Path,
    parent: &std::path::Path,
    bytes: &[u8],
) -> Result<(), PlistIoError> {
    use std::ffi::CString;
    use std::io::Write as _;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, RawFd};

    struct FdGuard(RawFd);
    impl Drop for FdGuard {
        fn drop(&mut self) {
            if self.0 >= 0 {
                // SAFETY: `self.0` is an owned fd closed exactly once.
                unsafe {
                    libc::close(self.0);
                }
            }
        }
    }

    let io_invalid = |msg: &'static str| {
        PlistIoError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, msg))
    };
    let parent_c = CString::new(parent.as_os_str().as_encoded_bytes())
        .map_err(|_| io_invalid("parent path contains NUL byte"))?;
    let dest_name = path
        .file_name()
        .ok_or_else(|| io_invalid("target path must name a file"))?;
    let dest_c = CString::new(dest_name.as_encoded_bytes())
        .map_err(|_| io_invalid("target file name contains NUL byte"))?;

    // SAFETY: `parent_c` is a valid NUL-terminated path.
    let dir_raw = unsafe {
        libc::open(
            parent_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if dir_raw < 0 {
        return Err(PlistIoError::Io(std::io::Error::last_os_error()));
    }
    let dir = FdGuard(dir_raw);

    // Fail closed BEFORE creating any staging directory unless the
    // parent passes `atomic_parent_dir_allowed`: owned by us and
    // not group/world-writable unless sticky, OR root-owned and
    // sticky (`/tmp`, `/var/tmp`). ANY foreign non-root-owned
    // directory is rejected EVEN IF sticky — an untrusted parent
    // owner could rename/swap the staging entry between the
    // `fstatat` identity check and `AT_REMOVEDIR`. This makes
    // same-GID / world-writable replacement impossible on POSIX.
    // (The `StageGuard` `(st_dev, st_ino)` verification before
    // `AT_REMOVEDIR` stays as defense in depth.)
    {
        let mut parent_st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `dir.0` is a live directory fd owned by `dir`;
        // `parent_st` is a valid out-param.
        let rc = unsafe { libc::fstat(dir.0, &mut parent_st) };
        if rc != 0 {
            return Err(PlistIoError::Io(std::io::Error::last_os_error()));
        }
        // SAFETY: `geteuid` has no preconditions.
        let euid = unsafe { libc::geteuid() };
        if !atomic_parent_dir_allowed(parent_st.st_uid, parent_st.st_mode, euid) {
            let sticky = (parent_st.st_mode & libc::S_ISVTX) != 0;
            let msg = if sticky && parent_st.st_uid != euid && parent_st.st_uid != 0 {
                "refusing atomic plist write in sticky directory owned by another user"
            } else if !sticky && (parent_st.st_mode & 0o002) != 0 {
                "refusing atomic plist write in world-writable non-sticky directory"
            } else if !sticky && (parent_st.st_mode & 0o020) != 0 {
                "refusing atomic plist write in group-writable non-sticky directory"
            } else if parent_st.st_uid != euid {
                "refusing atomic plist write in non-sticky directory owned by another user"
            } else {
                "refusing atomic plist write in group- or world-writable non-sticky directory"
            };
            return Err(PlistIoError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                msg,
            )));
        }
    }

    // Unified Unix path (Linux, macOS, FreeBSD): stage the temp file
    // inside a private `0700` staging SUBDIRECTORY created with
    // `mkdirat` inside the parent dirfd. Because the staging
    // directory is mode `0700` owned by our EUID, NO other
    // user/writer in a shared/writable parent directory can reach
    // — let alone replace — the `"tmp"` entry inside it between
    // creation and the `renameat(stage_dirfd, "tmp", dir.0, dest)`
    // publication. A Drop guard unlinks `"tmp"` from the STAGING
    // dirfd (never the parent), closes it, then removes the staging
    // directory on every path.
    struct StageGuard {
        dir: RawFd,
        stage_dir: RawFd,
        name: CString,
        /// Set ONLY after `fstat` ownership/mode/nlink verification
        /// succeeds on the opened staging-dir fd: only then is the
        /// directory entry proven to be the fresh private dir we
        /// created, so only then may Drop remove it.
        stage_dir_verified: bool,
        /// `(st_dev, st_ino)` of the verified staging directory,
        /// saved from `fstat(stage_dir)` when verification succeeds:
        /// Drop re-verifies this identity via `fstatat` before
        /// `AT_REMOVEDIR`, so a directory entry swapped in by a
        /// concurrent process in a writable parent is never removed.
        stage_dev: libc::dev_t,
        stage_ino: libc::ino_t,
        /// Set ONLY after `O_CREAT | O_EXCL` creates `"tmp"` inside
        /// the staging dir, cleared after `renameat` publishes it:
        /// only then is a `"tmp"` entry ours to unlink.
        tmp_created: bool,
    }
    impl Drop for StageGuard {
        fn drop(&mut self) {
            // SAFETY: `dir` is the live parent dirfd owned by the
            // caller, which outlives this guard; `stage_dir` is the
            // staging dirfd owned by this guard (or -1 before open).
            // Unlink `"tmp"` from the STAGING dirfd — never from the
            // destination's parent — ONLY if we created it, then
            // verify + remove the staging directory itself from the
            // parent ONLY if it was verified as ours, and ONLY THEN
            // close `stage_dir`: keeping the staging fd OPEN until
            // AFTER `fstatat` + `AT_REMOVEDIR` completes pins the
            // inode, preventing inode-number reuse while verifying
            // `(st_dev, st_ino)` + `st_uid == euid` +
            // `(st_mode & 0o777) == 0o700`.
            unsafe {
                if self.stage_dir >= 0 && self.tmp_created {
                    libc::unlinkat(self.stage_dir, c"tmp".as_ptr(), 0);
                }
                if self.stage_dir_verified {
                    // Identity verification BEFORE AT_REMOVEDIR,
                    // while `stage_dir` is still open (pinning the
                    // inode): `stage_name` in the parent must STILL
                    // be a directory with the exact `(st_dev,
                    // st_ino)` saved at verification time, owned by
                    // our EUID with mode exactly `0700`. In a
                    // writable non-sticky parent a concurrent
                    // process could have renamed/replaced the
                    // entry; never unlink a different directory.
                    let mut st: libc::stat = std::mem::zeroed();
                    let rc = libc::fstatat(
                        self.dir,
                        self.name.as_ptr(),
                        &mut st,
                        libc::AT_SYMLINK_NOFOLLOW,
                    );
                    // SAFETY: `geteuid` has no preconditions.
                    if rc == 0
                        && st.st_dev == self.stage_dev
                        && st.st_ino == self.stage_ino
                        && st.st_uid == libc::geteuid()
                        && (st.st_mode & 0o777) == 0o700
                        && (st.st_mode & libc::S_IFMT) == libc::S_IFDIR
                    {
                        libc::unlinkat(self.dir, self.name.as_ptr(), libc::AT_REMOVEDIR);
                    }
                }
                if self.stage_dir >= 0 {
                    libc::close(self.stage_dir);
                    self.stage_dir = -1;
                }
            }
        }
    }

    const MAX_TEMP_ATTEMPTS: usize = 64;
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let stage_name = format!("{}.stage", next_temp_file_name());
        let stage_c = CString::new(stage_name)
            .map_err(|_| io_invalid("temporary staging dir name contains NUL byte"))?;
        // SAFETY: `dir.0` is a live directory fd; `stage_c` is valid.
        let rc = unsafe { libc::mkdirat(dir.0, stage_c.as_ptr(), 0o700) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EEXIST) {
                continue;
            }
            return Err(PlistIoError::Io(err));
        }
        let mut stage_guard = StageGuard {
            dir: dir.0,
            stage_dir: -1,
            name: stage_c.clone(),
            stage_dir_verified: false,
            stage_dev: 0,
            stage_ino: 0,
            tmp_created: false,
        };
        // SAFETY: stage dir was just created by us via `mkdirat`.
        let stage_raw = unsafe {
            libc::openat(
                dir.0,
                stage_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if stage_raw < 0 {
            return Err(PlistIoError::Io(std::io::Error::last_os_error()));
        }
        stage_guard.stage_dir = stage_raw;
        let stage_dir_fd = stage_raw;
        // Verify the opened staging dir is the fresh private dir we
        // just created: owned by our EUID, mode exactly `0700`, and
        // link count at most 2 (a fresh empty dir is 2 on
        // ext4/APFS/UFS, 1 on overlayfs; a dir with subdirectories
        // is higher). If an attacker replaced the directory entry
        // between `mkdirat` and `openat`, `fstat` fails closed here.
        {
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: `stage_raw` is a live fd owned by the guard;
            // `st` is a valid out-param.
            let rc = unsafe { libc::fstat(stage_raw, &mut st) };
            if rc != 0 {
                return Err(PlistIoError::Io(std::io::Error::last_os_error()));
            }
            if st.st_uid != unsafe { libc::geteuid() }
                || (st.st_mode & 0o777) != 0o700
                || !(1..=2).contains(&st.st_nlink)
            {
                return Err(PlistIoError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "temporary plist staging directory identity mismatch",
                )));
            }
            // Save the verified identity for Drop's pre-unlink
            // `fstatat` check.
            stage_guard.stage_dev = st.st_dev;
            stage_guard.stage_ino = st.st_ino;
        }
        // Verification succeeded: Drop may now remove the staging
        // directory entry.
        stage_guard.stage_dir_verified = true;
        // SAFETY: `stage_raw` is a freshly opened file owned by us.
        let fd = unsafe {
            libc::openat(
                stage_dir_fd,
                c"tmp".as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EEXIST) {
                continue;
            }
            return Err(PlistIoError::Io(err));
        }
        // We created `"tmp"` (`O_CREAT | O_EXCL` succeeded): Drop
        // may unlink it on failure paths.
        stage_guard.tmp_created = true;
        // SAFETY: `fd` is a freshly opened file owned by us.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        let result = (|| -> Result<(), PlistIoError> {
            file.write_all(bytes)?;
            file.sync_all()?;
            // SAFETY: `file` is a live fd owned by this call.
            let rc = unsafe { libc::fchmod(file.as_raw_fd(), 0o600) };
            if rc != 0 {
                return Err(PlistIoError::Io(std::io::Error::last_os_error()));
            }
            // Publish atomically: `renameat` from the private staging
            // dirfd into the parent dirfd destination name.
            // SAFETY: both fds/names are valid and live.
            let rc =
                unsafe { libc::renameat(stage_dir_fd, c"tmp".as_ptr(), dir.0, dest_c.as_ptr()) };
            if rc != 0 {
                return Err(PlistIoError::Io(std::io::Error::last_os_error()));
            }
            Ok(())
        })();
        // The closure returns `Ok` only after `renameat` published
        // `"tmp"`: it is no longer ours to unlink.
        if result.is_ok() {
            stage_guard.tmp_created = false;
        }
        // `stage_guard` owns the staging dirfd: its Drop unlinks any
        // leftover `"tmp"` FROM THE STAGING DIRFD, closes it, then
        // removes the staging dir on BOTH success and error.
        drop(stage_guard);
        return result;
    }
    Err(PlistIoError::Io(std::io::Error::other(
        "could not allocate a unique temporary plist staging directory",
    )))
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(unreachable_code)] // Unix branch returns; the path-based fallback serves non-Unix.
fn write_bytes_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), PlistIoError> {
    use std::io::Write as _;

    let parent = validate_write_target_path(path)?;
    // Unix: race-free write through an open directory fd (openat +
    // renameat with the temp fd held open across the rename).
    #[cfg(unix)]
    {
        return write_bytes_atomic_unix(path, parent, bytes);
    }
    const MAX_TEMP_ATTEMPTS: usize = 64;

    let mut created = None;
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let candidate = parent.join(next_temp_file_name());
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => {
                created = Some((PlistTempFileGuard::new(candidate), file));
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(PlistIoError::Io(err)),
        }
    }

    let (mut guard, file) = created.ok_or_else(|| {
        PlistIoError::Io(std::io::Error::other(
            "could not allocate a unique temporary plist file",
        ))
    })?;

    // Scope `file` so the OS handle closes before `guard` unlinks on failure.
    {
        let mut file = file;
        file.write_all(bytes)?;
        file.sync_all()?;
    }

    std::fs::rename(guard.path(), path)?;
    guard.disarm();
    Ok(())
}

/// Serializes `value` as XML and atomically writes it to `path`.
///
/// Writes to a unique sibling temporary file via `create_new(true)`, calls
/// `sync_all()`, and atomically renames into `path` (cleaning up the temp file
/// on error).
///
/// # Errors
///
/// Returns [`PlistIoError`] on serialization or filesystem write failure.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_xml_file(path: &std::path::Path, value: &PlistValue) -> Result<(), PlistIoError> {
    let xml = to_xml(value)?;
    write_bytes_atomic(path, xml.as_bytes())
}

/// Serializes `value` as binary `bplist00` and atomically writes it to `path`.
///
/// Writes to a unique sibling temporary file via `create_new(true)`, calls
/// `sync_all()`, and atomically renames into `path` (cleaning up the temp file
/// on error).
///
/// # Errors
///
/// Returns [`PlistIoError`] on serialization or filesystem write failure.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_binary_file(path: &std::path::Path, value: &PlistValue) -> Result<(), PlistIoError> {
    let bytes = to_binary(value)?;
    write_bytes_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_xml_and_binary_plist_all_value_types() {
        let mut root = BTreeMap::new();
        root.insert(
            "ProductName".to_owned(),
            PlistValue::String("macOS & \"Sonoma\" <14>".to_owned()),
        );
        root.insert(
            "Unicode".to_owned(),
            PlistValue::String("VaelJS 🚀".to_owned()),
        );
        root.insert("Major".to_owned(), PlistValue::Integer(14));
        root.insert("Negative".to_owned(), PlistValue::Integer(-42));
        root.insert("Ratio".to_owned(), PlistValue::Real(3.5));
        root.insert("Enabled".to_owned(), PlistValue::Boolean(true));
        root.insert("Disabled".to_owned(), PlistValue::Boolean(false));
        root.insert("Payload".to_owned(), PlistValue::Data(vec![0, 1, 2, 255]));
        root.insert("Timestamp".to_owned(), PlistValue::Date(737_294_400.0));
        root.insert(
            "Items".to_owned(),
            PlistValue::Array(vec![
                PlistValue::String("one".to_owned()),
                PlistValue::Integer(2),
            ]),
        );
        let value = PlistValue::Dict(root);

        let xml = to_xml(&value).expect("to_xml");
        let from_xml = parse_plist(xml.as_bytes()).expect("parse xml");
        assert_eq!(from_xml, value);

        let bin = to_binary(&value).expect("to_binary");
        assert!(bin.starts_with(b"bplist00"));
        let from_bin = parse_plist(&bin).expect("parse bplist");
        assert_eq!(from_bin, value);
    }

    #[test]
    fn rejects_cyclic_and_malformed_bplist00() {
        // Construct a minimal bplist00 where object 0 is an array referencing object 0.
        let mut bytes = Vec::from(b"bplist00".as_slice());
        // offset 8: array of length 1, element ref = 0
        bytes.push(0xA1);
        bytes.push(0x00);
        let offset_table_off = bytes.len() as u64;
        bytes.push(8u8); // offset[0] = 8
        bytes.extend_from_slice(&[0u8; 6]);
        bytes.push(1); // offset_int_size
        bytes.push(1); // object_ref_size
        bytes.extend_from_slice(&1u64.to_be_bytes()); // num_objects
        bytes.extend_from_slice(&0u64.to_be_bytes()); // top_object
        bytes.extend_from_slice(&offset_table_off.to_be_bytes());

        assert_eq!(parse_plist(&bytes), Err(PlistError::CyclicReference));
        assert!(matches!(
            parse_plist(b"bplist00corrupt"),
            Err(PlistError::InvalidFormat(_))
        ));
    }

    #[test]
    fn rejects_extreme_xml_and_binary_dates_without_panic() {
        for bad_date in [
            "99999999999999999-01-01T00:00:00Z",
            "1000000-01-01T00:00:00Z",
            "9223372036854775807-12-31T23:59:59Z",
        ] {
            let xml = format!("<plist version=\"1.0\"><date>{bad_date}</date></plist>");
            assert!(
                matches!(parse_xml_plist(&xml), Err(PlistError::InvalidFormat(_))),
                "expected InvalidFormat for XML date {bad_date}"
            );
        }

        for bad_secs in [
            1e30_f64,
            -1e30_f64,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            i64::MAX as f64,
        ] {
            assert!(
                matches!(
                    to_xml(&PlistValue::Date(bad_secs)),
                    Err(PlistError::InvalidFormat(_))
                ),
                "expected InvalidFormat for to_xml(Date({bad_secs}))"
            );

            let mut bytes = Vec::from(b"bplist00".as_slice());
            bytes.push(0x33);
            bytes.extend_from_slice(&bad_secs.to_be_bytes());
            let offset_table_off = bytes.len() as u64;
            bytes.push(8u8); // offset[0] = 8
            bytes.extend_from_slice(&[0u8; 6]);
            bytes.push(1); // offset_int_size
            bytes.push(1); // object_ref_size
            bytes.extend_from_slice(&1u64.to_be_bytes());
            bytes.extend_from_slice(&0u64.to_be_bytes());
            bytes.extend_from_slice(&offset_table_off.to_be_bytes());

            assert!(
                matches!(parse_plist(&bytes), Err(PlistError::InvalidFormat(_))),
                "expected InvalidFormat for bplist00 date {bad_secs}"
            );
        }
    }

    #[test]
    fn rejects_truncated_array_and_dict_refs_before_allocation() {
        // Array claiming 65535 refs in a tiny buffer.
        let mut arr_bytes = Vec::from(b"bplist00".as_slice());
        arr_bytes.extend_from_slice(&[0xAF, 0x11, 0xFF, 0xFF]);
        let off_table = arr_bytes.len() as u64;
        arr_bytes.push(8u8);
        arr_bytes.extend_from_slice(&[0u8; 6]);
        arr_bytes.push(1);
        arr_bytes.push(1);
        arr_bytes.extend_from_slice(&1u64.to_be_bytes());
        arr_bytes.extend_from_slice(&0u64.to_be_bytes());
        arr_bytes.extend_from_slice(&off_table.to_be_bytes());
        assert!(matches!(
            parse_plist(&arr_bytes),
            Err(PlistError::InvalidFormat(_))
        ));

        // Dict claiming 65535 entries in a tiny buffer.
        let mut dict_bytes = Vec::from(b"bplist00".as_slice());
        dict_bytes.extend_from_slice(&[0xDF, 0x11, 0xFF, 0xFF]);
        let dict_off_table = dict_bytes.len() as u64;
        dict_bytes.push(8u8);
        dict_bytes.extend_from_slice(&[0u8; 6]);
        dict_bytes.push(1);
        dict_bytes.push(1);
        dict_bytes.extend_from_slice(&1u64.to_be_bytes());
        dict_bytes.extend_from_slice(&0u64.to_be_bytes());
        dict_bytes.extend_from_slice(&dict_off_table.to_be_bytes());
        assert!(matches!(
            parse_plist(&dict_bytes),
            Err(PlistError::InvalidFormat(_))
        ));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn atomic_plist_writes_overwrite_cleanly_and_cleanup_on_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let xml_path = dir.path().join("app.plist");
        let bin_path = dir.path().join("app.bplist");

        let mut d1 = BTreeMap::new();
        d1.insert("Version".to_owned(), PlistValue::Integer(1));
        write_xml_file(&xml_path, &PlistValue::Dict(d1)).expect("initial xml write");

        let mut d2 = BTreeMap::new();
        d2.insert("Version".to_owned(), PlistValue::Integer(2));
        let v2 = PlistValue::Dict(d2);
        write_xml_file(&xml_path, &v2).expect("overwrite xml");
        assert_eq!(read_file(&xml_path).expect("read overwritten xml"), v2);

        write_binary_file(&bin_path, &v2).expect("write binary");
        assert_eq!(read_file(&bin_path).expect("read binary"), v2);

        // Overwriting a directory must fail and leave zero `.vaeljs-plist-tmp-*` files behind.
        let sub_dir = dir.path().join("subdir");
        std::fs::create_dir(&sub_dir).expect("mkdir");
        assert!(write_xml_file(&sub_dir, &v2).is_err());

        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with(".vaeljs-plist-tmp-"))
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "unexpected leftover temp files: {leftovers:?}"
        );
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    #[test]
    fn atomic_plist_write_rejected_in_world_writable_non_sticky_dir() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let shared = dir.path().join("shared");
        std::fs::create_dir(&shared).expect("mkdir shared");
        // 0o777 with NO sticky bit: any unprivileged user could
        // replace the staging entry, so the write must fail closed
        // BEFORE any staging directory/file is created.
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777))
            .expect("chmod 0o777");
        let target = shared.join("app.plist");
        let err = write_xml_file(&target, &PlistValue::String("x".to_owned()))
            .expect_err("0o777 non-sticky parent must be rejected fail-closed");
        match &err {
            PlistIoError::Io(io_err) => {
                assert_eq!(io_err.kind(), std::io::ErrorKind::PermissionDenied);
                assert!(
                    io_err.to_string().contains(
                        "refusing atomic plist write in world-writable non-sticky directory"
                    ),
                    "unexpected error: {io_err}"
                );
            }
            other => panic!("expected PlistIoError::Io, got {other:?}"),
        }
        assert!(!target.exists(), "no plist file may be created");
        let entries: Vec<_> = std::fs::read_dir(&shared)
            .expect("read shared dir")
            .filter_map(Result::ok)
            .collect();
        assert!(
            entries.is_empty(),
            "no staging entry may be created: {entries:?}"
        );
        // Restore so tempdir cleanup is orderly.
        let _ = std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755));
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    #[test]
    fn atomic_plist_write_rejected_in_group_writable_same_gid_non_sticky_dir() {
        use std::os::unix::fs::PermissionsExt as _;

        // R12: `0o775` (group-writable, NO sticky bit, directory
        // created by us so its gid IS our egid) must ALSO fail
        // closed — same-GID replacement is now impossible. The
        // strict `(mode & 0o022) != 0 && (mode & S_ISVTX) == 0`
        // rejection passes all tempdir-based workspace tests
        // (tempdirs are `0700`/owner-only; `/tmp` is `0o1777`
        // sticky and exempt).
        let dir = tempfile::tempdir().expect("tempdir");
        let shared = dir.path().join("shared");
        std::fs::create_dir(&shared).expect("mkdir shared");
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o775))
            .expect("chmod 0o775");
        let target = shared.join("app.plist");
        let err = write_xml_file(&target, &PlistValue::String("x".to_owned()))
            .expect_err("0o775 non-sticky parent must be rejected fail-closed");
        match &err {
            PlistIoError::Io(io_err) => {
                assert_eq!(io_err.kind(), std::io::ErrorKind::PermissionDenied);
                assert!(
                    io_err.to_string().contains(
                        "refusing atomic plist write in group-writable non-sticky directory"
                    ),
                    "unexpected error: {io_err}"
                );
            }
            other => panic!("expected PlistIoError::Io, got {other:?}"),
        }
        assert!(!target.exists(), "no plist file may be created");
        let entries: Vec<_> = std::fs::read_dir(&shared)
            .expect("read shared dir")
            .filter_map(Result::ok)
            .collect();
        assert!(
            entries.is_empty(),
            "no staging entry may be created: {entries:?}"
        );
        let _ = std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755));
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    #[test]
    fn atomic_parent_dir_allowed_rejects_foreign_non_root_sticky_dirs() {
        // R13: ONLY (owner == euid, not group/world-writable unless
        // sticky) or (root-owned sticky `/tmp`-style) parents are
        // accepted. A foreign non-root sticky directory — even a
        // private `0o1700` one — is rejected, because its owner
        // could rename/swap the staging entry between the
        // `fstatat` identity check and `AT_REMOVEDIR`.
        let euid: libc::uid_t = 1000;
        let foreign: libc::uid_t = 1001;
        let root: libc::uid_t = 0;
        // File-type bits are irrelevant to the predicate (it masks
        // only `0o022` / `S_ISVTX`); permission+sticky values do.
        // Foreign non-root sticky: rejected, writable or private.
        assert!(!atomic_parent_dir_allowed(foreign, 0o1777, euid));
        assert!(!atomic_parent_dir_allowed(foreign, 0o1700, euid));
        // Foreign non-root non-sticky: rejected.
        assert!(!atomic_parent_dir_allowed(foreign, 0o700, euid));
        assert!(!atomic_parent_dir_allowed(foreign, 0o755, euid));
        // Root-owned sticky (`/tmp` / `/var/tmp`): accepted.
        assert!(atomic_parent_dir_allowed(root, 0o1777, euid));
        assert!(atomic_parent_dir_allowed(root, 0o1755, euid));
        // Root-owned non-sticky when root is not our euid: rejected.
        assert!(!atomic_parent_dir_allowed(root, 0o755, euid));
        // User-owned: private and normal dirs accepted, sticky dir
        // accepted, group/world-writable non-sticky rejected.
        assert!(atomic_parent_dir_allowed(euid, 0o700, euid));
        assert!(atomic_parent_dir_allowed(euid, 0o755, euid));
        assert!(atomic_parent_dir_allowed(euid, 0o1777, euid));
        assert!(!atomic_parent_dir_allowed(euid, 0o777, euid));
        assert!(!atomic_parent_dir_allowed(euid, 0o775, euid));
    }

    #[test]
    fn rejects_shared_object_dag_heap_amplification() {
        // Construct a small valid bplist00 (~129 KiB) where object 0 is a 512-element
        // 0xA0 Array referencing shared object 1 (a 128 KiB 0x40 Data blob) 512 times,
        // amplifying decoded payload bytes to 64 MiB (> 32 MiB decoded byte cap).
        const REPEAT_COUNT: u16 = 512;
        const DATA_LEN: u32 = 128 * 1024;

        let mut bytes = Vec::from(b"bplist00".as_slice());
        let obj0_off = bytes.len() as u32;
        bytes.extend_from_slice(&[0xAF, 0x11]);
        bytes.extend_from_slice(&REPEAT_COUNT.to_be_bytes());
        bytes.resize(bytes.len() + usize::from(REPEAT_COUNT), 0x01);

        let obj1_off = bytes.len() as u32;
        bytes.extend_from_slice(&[0x4F, 0x12]);
        bytes.extend_from_slice(&DATA_LEN.to_be_bytes());
        bytes.resize(bytes.len() + (DATA_LEN as usize), 0x41);

        let offset_table_off = bytes.len() as u64;
        bytes.extend_from_slice(&obj0_off.to_be_bytes());
        bytes.extend_from_slice(&obj1_off.to_be_bytes());

        // 32-byte trailer: offset_int_size = 4, object_ref_size = 1, num_objects = 2, top = 0.
        bytes.extend_from_slice(&[0u8; 6]);
        bytes.push(4);
        bytes.push(1);
        bytes.extend_from_slice(&2u64.to_be_bytes());
        bytes.extend_from_slice(&0u64.to_be_bytes());
        bytes.extend_from_slice(&offset_table_off.to_be_bytes());

        assert!(bytes.len() < MAX_PLIST_BYTES);
        assert!(matches!(
            parse_plist(&bytes),
            Err(PlistError::LimitExceeded(_))
        ));
    }

    #[test]
    fn rejects_shared_object_dag_amplification_over_tightened_budget() {
        // 160 references to one 128 KiB shared Data blob: ~20 MiB decoded
        // (strictly between the tightened 16 MiB budget and the legacy 32 MiB
        // budget), proving the tightened cap is specifically enforced.
        const REPEAT_COUNT: u32 = 160;
        const DATA_LEN: u32 = 128 * 1024;

        let mut bytes = Vec::from(b"bplist00".as_slice());
        let obj0_off = bytes.len() as u32;
        bytes.extend_from_slice(&[0xAF, 0x12]);
        bytes.extend_from_slice(&REPEAT_COUNT.to_be_bytes());
        bytes.resize(bytes.len() + REPEAT_COUNT as usize, 0x01);

        let obj1_off = bytes.len() as u32;
        bytes.extend_from_slice(&[0x4F, 0x12]);
        bytes.extend_from_slice(&DATA_LEN.to_be_bytes());
        bytes.resize(bytes.len() + DATA_LEN as usize, 0x41);

        let offset_table_off = bytes.len() as u64;
        bytes.extend_from_slice(&obj0_off.to_be_bytes());
        bytes.extend_from_slice(&obj1_off.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 6]);
        bytes.push(4);
        bytes.push(1);
        bytes.extend_from_slice(&2u64.to_be_bytes());
        bytes.extend_from_slice(&0u64.to_be_bytes());
        bytes.extend_from_slice(&offset_table_off.to_be_bytes());

        assert!(bytes.len() < MAX_PLIST_BYTES);
        assert!(matches!(
            parse_plist(&bytes),
            Err(PlistError::LimitExceeded(_))
        ));
    }

    #[test]
    fn serializers_enforce_output_byte_budget() {
        let value = PlistValue::Data(vec![0u8; MAX_PLIST_BYTES]);
        assert!(matches!(to_xml(&value), Err(PlistError::LimitExceeded(_))));
        assert!(matches!(
            to_binary(&value),
            Err(PlistError::LimitExceeded(_))
        ));
    }

    #[test]
    fn xml_escaping_streams_into_bounded_output() {
        // 6x expansion: raw input is well under 16 MiB, escaped output is over.
        let quoted = "\"".repeat(MAX_PLIST_BYTES / 6 + 1024);
        assert!(quoted.len() < MAX_PLIST_BYTES);
        let value = PlistValue::String(quoted);
        assert!(matches!(to_xml(&value), Err(PlistError::LimitExceeded(_))));

        // Plain oversized strings fail before being copied into the buffer.
        let plain = "a".repeat(MAX_PLIST_BYTES + 1024);
        assert!(matches!(
            to_xml(&PlistValue::String(plain)),
            Err(PlistError::LimitExceeded(_))
        ));

        // Escaping remains correct below the cap.
        let mut root = BTreeMap::new();
        root.insert(
            "a&b".to_owned(),
            PlistValue::String("<x> \"q\" 's'".to_owned()),
        );
        let xml = to_xml(&PlistValue::Dict(root)).expect("to_xml");
        assert_eq!(parse_xml_plist(&xml).unwrap(), {
            let mut map = BTreeMap::new();
            map.insert(
                "a&b".to_owned(),
                PlistValue::String("<x> \"q\" 's'".to_owned()),
            );
            PlistValue::Dict(map)
        });
    }

    #[test]
    fn binary_serializer_checks_container_budget_before_reserving() {
        let oversized_array = PlistValue::Array(vec![PlistValue::Boolean(true); MAX_PLIST_OBJECTS]);
        assert!(matches!(
            to_binary(&oversized_array),
            Err(PlistError::LimitExceeded(_))
        ));

        let mut oversized_dict = BTreeMap::new();
        for i in 0..=(MAX_PLIST_OBJECTS / 2) {
            oversized_dict.insert(format!("k{i}"), PlistValue::Boolean(false));
        }
        assert!(matches!(
            to_binary(&PlistValue::Dict(oversized_dict)),
            Err(PlistError::LimitExceeded(_))
        ));
    }

    #[test]
    fn xml_push_helper_checks_capacity_before_writing() {
        let mut out = "a".repeat(MAX_PLIST_BYTES);
        assert!(matches!(
            push_xml(&mut out, "<string>"),
            Err(PlistError::LimitExceeded(_))
        ));
        assert_eq!(out.len(), MAX_PLIST_BYTES);
        assert!(out.bytes().all(|b| b == b'a'));

        let mut out = "a".repeat(MAX_PLIST_BYTES - 1);
        push_xml(&mut out, "b").expect("exact cap allowed");
        assert_eq!(out.len(), MAX_PLIST_BYTES);
        assert!(matches!(
            push_xml(&mut out, "c"),
            Err(PlistError::LimitExceeded(_))
        ));
        assert!(out.ends_with("ab"));
    }

    #[test]
    fn binary_serializer_tracks_nested_container_budget() {
        // Each container alone would fit the remaining object count, but their
        // pending reservations share one budget, so the nested inner container
        // must fail before reserving its reference storage.
        let half = MAX_PLIST_OBJECTS / 2 + 1;
        let inner = PlistValue::Array(vec![PlistValue::Boolean(false); half]);
        let mut outer_items = Vec::with_capacity(half);
        outer_items.push(inner);
        outer_items.resize_with(half, || PlistValue::Boolean(false));
        let outer = PlistValue::Array(outer_items);
        assert!(matches!(
            to_binary(&outer),
            Err(PlistError::LimitExceeded(_))
        ));

        // A nested container exactly at the object cap still succeeds.
        let inner = PlistValue::Array(vec![PlistValue::Boolean(true); MAX_PLIST_OBJECTS - 2]);
        let nested = PlistValue::Array(vec![inner]);
        let bytes = to_binary(&nested).expect("nested container at exact object cap");
        assert!(bytes.starts_with(b"bplist00"));
    }

    #[test]
    fn binary_integer_boundary_roundtrip() {
        for v in [
            -1i64,
            -128,
            -32_768,
            0,
            127,
            128,
            255,
            32_767,
            32_768,
            65_535,
            i64::from(i32::MAX),
            0x8000_0000,
            i64::from(u32::MAX),
            i64::MIN,
            i64::MAX,
        ] {
            let bin = to_binary(&PlistValue::Integer(v)).expect("to_binary");
            assert_eq!(
                parse_binary_plist(&bin),
                Ok(PlistValue::Integer(v)),
                "roundtrip {v}"
            );
        }
        // Negative values always encode as 8-byte signed 0x13.
        let mut bytes = Vec::from(b"bplist00".as_slice());
        let neg = to_binary(&PlistValue::Integer(-1)).expect("to_binary -1");
        bytes.clear();
        bytes.extend_from_slice(&neg);
        assert_eq!(bytes[8], 0x13, "negative integer uses 0x13 marker");
        assert_eq!(
            &bytes[9..17],
            &(-1i64).to_be_bytes(),
            "negative integer is 8-byte two's complement"
        );
        // Unsigned narrow widths: 0x10/0x11/0x12 decode unsigned.
        let markers: [(i64, u8); 3] = [(255, 0x10), (65_535, 0x11), (4_294_967_295, 0x12)];
        for (v, marker) in markers {
            let bin = to_binary(&PlistValue::Integer(v)).expect("to_binary narrow");
            assert_eq!(bin[8], marker, "{v} uses marker 0x{marker:02x}");
            assert_eq!(parse_binary_plist(&bin), Ok(PlistValue::Integer(v)));
        }
    }

    #[test]
    fn binary_narrow_integers_are_unsigned() {
        // Hand-built minimal bplist00 holding a single integer object.
        fn bplist_int(marker: u8, payload: &[u8]) -> Vec<u8> {
            let mut obj = vec![marker];
            obj.extend_from_slice(payload);
            let offset_table_offset = 8 + obj.len();
            let mut bytes = Vec::with_capacity(offset_table_offset + 1 + 32);
            bytes.extend_from_slice(b"bplist00");
            bytes.extend_from_slice(&obj);
            bytes.push(8);
            let mut trailer = [0u8; 32];
            trailer[6] = 1;
            trailer[7] = 1;
            trailer[8..16].copy_from_slice(&1u64.to_be_bytes());
            trailer[16..24].copy_from_slice(&0u64.to_be_bytes());
            trailer[24..32].copy_from_slice(&(offset_table_offset as u64).to_be_bytes());
            bytes.extend_from_slice(&trailer);
            bytes
        }
        // Per CFBinaryPList, narrow widths are unsigned: 0xFF as u8,
        // 0x80 as u8, 0xFF7F as u16 (sign-extension would be wrong).
        assert_eq!(
            parse_binary_plist(&bplist_int(0x10, &[0xFF])),
            Ok(PlistValue::Integer(255))
        );
        assert_eq!(
            parse_binary_plist(&bplist_int(0x10, &[0x80])),
            Ok(PlistValue::Integer(128))
        );
        assert_eq!(
            parse_binary_plist(&bplist_int(0x11, &[0xFF, 0x7F])),
            Ok(PlistValue::Integer(65_407))
        );
    }

    #[test]
    fn dates_validate_calendar_and_accept_fractional_seconds() {
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><date>2025-02-31T00:00:00Z</date></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><date>2023-02-29T00:00:00Z</date></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        let frac =
            parse_xml_plist("<plist version=\"1.0\"><date>2024-02-29T12:00:00.5Z</date></plist>")
                .expect("leap day with fractional seconds parses");
        match frac {
            PlistValue::Date(secs) => {
                let frac_part = secs.fract();
                assert!(
                    (frac_part - 0.5).abs() < 1e-9,
                    "fractional seconds preserved: {secs}"
                );
            }
            other => panic!("expected date, got {other:?}"),
        }
        // Fractional seconds survive XML serialization (trimmed zeros,
        // not rounded to whole seconds) and round-trip losslessly.
        let parsed =
            parse_xml_plist("<plist version=\"1.0\"><date>2026-01-02T03:04:05.125Z</date></plist>")
                .expect("fractional date parses");
        let xml = to_xml(&parsed).expect("fractional date serializes");
        assert!(
            xml.contains("2026-01-02T03:04:05.125Z"),
            "fractional seconds preserved in XML: {xml}"
        );
        assert_eq!(parse_xml_plist(&xml).expect("reparse"), parsed);
        // Trailing-zero fractions trim to whole seconds.
        let whole =
            parse_xml_plist("<plist version=\"1.0\"><date>2026-01-02T03:04:05.500Z</date></plist>")
                .expect("half-second date parses");
        let xml = to_xml(&whole).expect("half-second serializes");
        assert!(xml.contains("2026-01-02T03:04:05.5Z"), "{xml}");
        // Years outside positive 4-digit range are rejected by the
        // parser and never emitted by the serializer.
        for bad in [
            "0000-01-01T00:00:00Z",
            "10000-01-01T00:00:00Z",
            "-001-01-01T00:00:00Z",
        ] {
            let xml_in = format!("<plist version=\"1.0\"><date>{bad}</date></plist>");
            assert!(
                matches!(parse_xml_plist(&xml_in), Err(PlistError::InvalidFormat(_))),
                "year-out-of-range date {bad} rejected"
            );
        }
        // Apple-seconds for year 10000 (≈ 2.52e11) and before year 1
        // (≈ -6.3e10) must fail XML serialization.
        assert!(matches!(
            to_xml(&PlistValue::Date(
                252_460_800_000.0 + APPLE_EPOCH_UNIX_OFFSET_SECS as f64
            )),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            to_xml(&PlistValue::Date(-63_200_000_000.0)),
            Err(PlistError::InvalidFormat(_))
        ));
    }

    #[test]
    fn xml_dates_preserve_exact_milliseconds() {
        // Non-dyadic millisecond fractions must round-trip through
        // the f64 Apple-seconds value without drifting a digit.
        for text in [
            "2026-01-02T03:04:05.002Z",
            "1999-12-31T23:59:59.998Z",
            "2026-01-02T03:04:05.125Z",
        ] {
            let xml_in = format!("<plist version=\"1.0\"><date>{text}</date></plist>");
            let parsed = parse_xml_plist(&xml_in).expect("date parses");
            let xml_out = to_xml(&parsed).expect("date serializes");
            assert!(
                xml_out.contains(text),
                "exact millisecond precision lost: {text} -> {xml_out}"
            );
            assert_eq!(parse_xml_plist(&xml_out).expect("reparse"), parsed);
        }
    }

    #[test]
    fn non_finite_reals_rejected_everywhere() {
        for bad in ["NaN", "inf", "-infinity"] {
            let xml = format!("<plist version=\"1.0\"><real>{bad}</real></plist>");
            assert!(
                matches!(parse_xml_plist(&xml), Err(PlistError::InvalidFormat(_))),
                "XML real {bad} must be rejected"
            );
        }
        assert!(matches!(
            to_binary(&PlistValue::Real(f64::NAN)),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            to_xml(&PlistValue::Real(f64::INFINITY)),
            Err(PlistError::InvalidFormat(_))
        ));
    }

    #[test]
    fn xml_trailing_content_raw_lt_and_controls_rejected() {
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><string>x</string></plist><junk/>"),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><string>a<b</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        // Forbidden chars are rejected in character references too.
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><string>a&#1;b</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><string>a&#x1;b</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><string>a&#xFFFE;b</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        // Literal forbidden chars are rejected by the parser, and the
        // writer rejects values constructed programmatically.
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><string>a\u{1}b</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            to_xml(&PlistValue::String("a\u{fffe}b".to_owned())),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            to_xml(&PlistValue::String("a\u{b}b".to_owned())),
            Err(PlistError::InvalidFormat(_))
        ));
        // Malformed self-closing end tags are rejected.
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><array><string>x</string></array/></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        // Trailing ASCII whitespace remains acceptable.
        assert!(parse_xml_plist("<plist version=\"1.0\"><string>x</string></plist> \n\t").is_ok());
    }

    #[test]
    fn xml_declaration_strictness_case_position_repetition_standalone() {
        // Valid: lowercase once at the very start (incl. after BOM),
        // standalone only yes/no.
        assert!(parse_xml_plist(
            "<?xml version=\"1.0\" standalone=\"yes\"?><plist version=\"1.0\"><string>x</string></plist>"
        )
        .is_ok());
        assert!(parse_xml_plist(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?><plist version=\"1.0\"><string>x</string></plist>"
        )
        .is_ok());
        assert!(
            parse_xml_plist(
                "\u{feff}<?xml version=\"1.0\"?><plist version=\"1.0\"><string>x</string></plist>"
            )
            .is_ok()
        );
        // Repeated declaration rejected.
        assert!(matches!(
            parse_xml_plist(
                "<?xml version=\"1.0\"?><?xml version=\"1.0\"?><plist version=\"1.0\"><string>x</string></plist>"
            ),
            Err(PlistError::InvalidFormat(_))
        ));
        // In-body declaration rejected.
        assert!(matches!(
            parse_xml_plist(
                "<plist version=\"1.0\"><?xml version=\"1.0\"?><string>x</string></plist>"
            ),
            Err(PlistError::InvalidFormat(_))
        ));
        // After whitespace/comment rejected (not at document start).
        assert!(matches!(
            parse_xml_plist(
                " <?xml version=\"1.0\"?><plist version=\"1.0\"><string>x</string></plist>"
            ),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_xml_plist(
                "<!--c--><?xml version=\"1.0\"?><plist version=\"1.0\"><string>x</string></plist>"
            ),
            Err(PlistError::InvalidFormat(_))
        ));
        // Any case-insensitive <?xml rejected.
        for decl in [
            "<?XML version=\"1.0\"?>",
            "<?Xml version=\"1.0\"?>",
            "<?xML version=\"1.0\"?>",
        ] {
            assert!(
                matches!(
                    parse_xml_plist(&format!(
                        "{decl}<plist version=\"1.0\"><string>x</string></plist>"
                    )),
                    Err(PlistError::InvalidFormat(_))
                ),
                "{decl} must be rejected"
            );
        }
        // Invalid standalone value rejected.
        assert!(matches!(
            parse_xml_plist(
                "<?xml version=\"1.0\" standalone=\"maybe\"?><plist version=\"1.0\"><string>x</string></plist>"
            ),
            Err(PlistError::InvalidFormat(_))
        ));
    }

    #[test]
    fn xml_pi_multibyte_target_never_panics() {
        // `<?éé?>`: byte index 3 is inside the second `é` — the old
        // `&after[..3]` slice panicked. Byte-wise inspection treats
        // it as an ordinary (non-xml) PI and skips it cleanly.
        assert!(parse_xml_plist("<?éé?><plist version=\"1.0\"><string>x</string></plist>").is_ok());
        // `<?xmlé?>`: per XML 1.0 §2.6 the PITarget is `xmlé` — a
        // valid non-`xml` XML Name (`é` is a NameChar, byte 3 is
        // >= 0x80, NOT whitespace/`?`/end), so it is an ordinary PI
        // and must be ACCEPTED (skipped), never rejected as a
        // malformed XML declaration and never a slice panic.
        assert!(
            parse_xml_plist("<?xmlé?><plist version=\"1.0\"><string>x</string></plist>").is_ok(),
            "<?xmlé?> must parse as a valid PI with target xmlé"
        );
        // NameChar continuations likewise stay ordinary PIs.
        for pi in ["<?xml-stylesheet href=\"x\"?>", "<?xml1?>", "<?xml_foo?>"] {
            assert!(
                parse_xml_plist(&format!(
                    "{pi}<plist version=\"1.0\"><string>x</string></plist>"
                ))
                .is_ok(),
                "{pi} must parse as a valid PI"
            );
        }
    }

    #[test]
    fn xml_forbidden_chars_rejected_in_comments_pis_whitespace_and_tags() {
        // Forbidden char inside a comment (prologue and trailing).
        assert!(matches!(
            parse_xml_plist("<!-- bad\u{b} --><plist version=\"1.0\"><string>x</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><string>x</string></plist><!-- \u{1} -->"),
            Err(PlistError::InvalidFormat(_))
        ));
        // Forbidden char inside a processing instruction.
        assert!(matches!(
            parse_xml_plist("<?pi \u{c}?><plist version=\"1.0\"><string>x</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        // Forbidden char in inter-tag whitespace.
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\">\u{1f}<string>x</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        // Forbidden char inside a tag/attribute.
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\u{fffe}\"><string>x</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_xml_plist("<plist version=\"1.0\"><string\u{0}>x</string></plist>"),
            Err(PlistError::InvalidFormat(_))
        ));
    }

    #[test]
    fn binary_scalar_crossing_offset_table_rejected() {
        // Top object marker byte sits at the very end of the object
        // region; its payload would fall in the offset table and
        // trailer. The old `bytes.len()` bound decoded those bytes
        // as a finite real / integer; the `offset_table_offset`
        // bound must reject both.
        let build = |marker: u8| {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"bplist00");
            bytes.push(marker);
            bytes.push(8); // offset table: object 0 at offset 8
            let mut trailer = [0u8; 32];
            trailer[6] = 1; // offset_int_size
            trailer[7] = 1; // object_ref_size
            trailer[8..16].copy_from_slice(&1u64.to_be_bytes());
            trailer[16..24].copy_from_slice(&0u64.to_be_bytes());
            trailer[24..32].copy_from_slice(&9u64.to_be_bytes()); // offset_table_offset
            bytes.extend_from_slice(&trailer);
            bytes
        };
        assert!(matches!(
            parse_binary_plist(&build(0x23)),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_binary_plist(&build(0x22)),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_binary_plist(&build(0x13)),
            Err(PlistError::InvalidFormat(_))
        ));
        assert!(matches!(
            parse_binary_plist(&build(0x33)),
            Err(PlistError::InvalidFormat(_))
        ));
    }

    #[test]
    fn xml_date_requires_four_digit_year_and_round_trips_fraction() {
        let parsed =
            parse_xml_plist("<plist version=\"1.0\"><date>2026-01-02T03:04:05.125Z</date></plist>")
                .expect("parse fractional date");
        let xml = to_xml(&parsed).expect("serialize fractional date");
        assert!(
            xml.contains("2026-01-02T03:04:05.125Z"),
            "round-trip lost fractional seconds: {xml}"
        );
        for bad_year in [
            "99-01-01T00:00:00Z",
            "02026-01-01T00:00:00Z",
            "+2026-01-01T00:00:00Z",
        ] {
            let doc = format!("<plist version=\"1.0\"><date>{bad_year}</date></plist>");
            assert!(
                matches!(parse_xml_plist(&doc), Err(PlistError::InvalidFormat(_))),
                "year in {bad_year} must be rejected"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_file_rejects_fifo_without_blocking() {
        let dir = std::env::temp_dir().join(format!(
            "vael-plist-fifo-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let fifo = dir.join("probe.plist");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if made {
            let err = read_file(&fifo).expect_err("FIFO must be rejected before reading");
            assert!(
                matches!(err, PlistIoError::Io(ref e) if e.kind() == std::io::ErrorKind::InvalidInput),
                "expected InvalidInput, got {err:?}"
            );
            let _ = std::fs::remove_file(&fifo);
        }
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn depth_limit_is_genuinely_64() {
        let nested = |n: usize| {
            format!(
                "<plist version=\"1.0\">{}<string>x</string>{}</plist>",
                "<array>".repeat(n),
                "</array>".repeat(n)
            )
        };
        assert!(parse_xml_plist(&nested(63)).is_ok());
        assert!(matches!(
            parse_xml_plist(&nested(64)),
            Err(PlistError::LimitExceeded(_))
        ));
    }
}
