//! Pure-Rust, zero-`unsafe`, bounded Apple Property List (`XML` and binary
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
/// Minimum calendar year accepted by plist `<date>` parsing/formatting.
const MIN_PLIST_YEAR: i64 = -999_999;
/// Maximum calendar year accepted by plist `<date>` parsing/formatting.
const MAX_PLIST_YEAR: i64 = 999_999;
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
    let mut parser = XmlParser {
        src: xml.strip_prefix('\u{feff}').unwrap_or(xml),
        pos: 0,
        objects: 0,
    };
    parser.parse_document()
}

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
    objects: usize,
}

impl<'a> XmlParser<'a> {
    fn remaining(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        let trimmed = self.remaining().trim_start();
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
            if rem.starts_with("<?") {
                let Some(end) = rem.find("?>") else {
                    return Err(PlistError::InvalidFormat("unterminated XML PI".to_owned()));
                };
                self.pos += end + 2;
            } else if rem.starts_with("<!--") {
                let Some(end) = rem.find("-->") else {
                    return Err(PlistError::InvalidFormat(
                        "unterminated XML comment".to_owned(),
                    ));
                };
                self.pos += end + 3;
            } else if rem.starts_with("<!") {
                let Some(end) = rem.find('>') else {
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

    fn read_tag(&mut self) -> Result<(&'a str, bool), PlistError> {
        self.skip_prologue_and_comments()?;
        let rem = self.remaining();
        if !rem.starts_with('<') {
            return Err(PlistError::InvalidFormat("expected '<' tag".to_owned()));
        }
        let Some(gt) = rem.find('>') else {
            return Err(PlistError::InvalidFormat("unterminated XML tag".to_owned()));
        };
        let inner = &rem[1..gt];
        self.pos += gt + 1;
        let self_closing = inner.ends_with('/');
        let clean = inner.strip_suffix('/').unwrap_or(inner).trim();
        Ok((clean, self_closing))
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
        self.pos += end + close.len();
        unescape_xml(raw)
    }

    fn parse_document(&mut self) -> Result<PlistValue, PlistError> {
        let (open, self_closing) = self.read_tag()?;
        let tag_name = open.split_whitespace().next().unwrap_or("");
        if tag_name != "plist" {
            return Err(PlistError::InvalidFormat(format!(
                "expected <plist> root tag, found <{tag_name}>"
            )));
        }
        if self_closing {
            return Err(PlistError::InvalidFormat("empty <plist/> root".to_owned()));
        }
        let value = self.parse_value(0)?;
        let (close, _) = self.read_tag()?;
        if close != "/plist" {
            return Err(PlistError::InvalidFormat(format!(
                "expected </plist>, found <{close}>"
            )));
        }
        Ok(value)
    }

    fn parse_value(&mut self, depth: usize) -> Result<PlistValue, PlistError> {
        if depth > MAX_PLIST_DEPTH {
            return Err(PlistError::LimitExceeded("plist nesting exceeds depth 64"));
        }
        self.bump_object()?;
        let (raw_tag, self_closing) = self.read_tag()?;
        let tag = raw_tag.split_whitespace().next().unwrap_or("");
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
                let trimmed = text.trim();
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
                let v = text
                    .trim()
                    .parse::<f64>()
                    .map_err(|err| PlistError::InvalidFormat(format!("invalid real: {err}")))?;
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
                let secs = parse_iso8601_apple_secs(text.trim())?;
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
                        let (close, _) = self.read_tag()?;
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
                        let (close, _) = self.read_tag()?;
                        if close != "/dict" {
                            return Err(PlistError::InvalidFormat(format!(
                                "unexpected closing tag <{close}>"
                            )));
                        }
                        break;
                    }
                    let (key_tag, key_self_close) = self.read_tag()?;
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

fn unescape_xml(input: &str) -> Result<String, PlistError> {
    if !input.contains('&') {
        return Ok(input.to_owned());
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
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
                out.push(ch);
            }
            _ if entity.starts_with('#') => {
                let code = entity[1..]
                    .parse::<u32>()
                    .map_err(|_| PlistError::InvalidFormat(format!("bad XML entity &{entity};")))?;
                let ch = char::from_u32(code)
                    .ok_or_else(|| PlistError::InvalidFormat("invalid XML codepoint".to_owned()))?;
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

    let mut decoder = BplistDecoder {
        bytes,
        offset_table_offset,
        offsets,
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
    fn read_obj_ref(&self, pos: usize) -> Result<usize, PlistError> {
        let end = pos
            .checked_add(self.object_ref_size)
            .ok_or(PlistError::InvalidFormat("object ref overflow".to_owned()))?;
        if end > self.offset_table_offset {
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
        if end > self.offset_table_offset {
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
        if depth > MAX_PLIST_DEPTH {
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
                let slice = self
                    .bytes
                    .get(offset + 1..offset + 5)
                    .ok_or_else(|| PlistError::InvalidFormat("truncated f32".to_owned()))?;
                let v = f32::from_be_bytes(slice.try_into().expect("4 bytes"));
                Ok(PlistValue::Real(f64::from(v)))
            }
            0x23 => {
                let slice = self
                    .bytes
                    .get(offset + 1..offset + 9)
                    .ok_or_else(|| PlistError::InvalidFormat("truncated f64".to_owned()))?;
                let v = f64::from_be_bytes(slice.try_into().expect("8 bytes"));
                Ok(PlistValue::Real(v))
            }
            0x33 => {
                let slice = self
                    .bytes
                    .get(offset + 1..offset + 9)
                    .ok_or_else(|| PlistError::InvalidFormat("truncated date".to_owned()))?;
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
                let slice = self
                    .bytes
                    .get(offset + 1..offset + 1 + byte_len)
                    .ok_or_else(|| PlistError::InvalidFormat("truncated integer".to_owned()))?;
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
                if end > self.offset_table_offset {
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
                if end > self.offset_table_offset {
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
                if end > self.offset_table_offset {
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
                if refs_end > self.offset_table_offset {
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
                if refs_end > self.offset_table_offset {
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
    if depth > MAX_PLIST_DEPTH {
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
fn write_escaped_xml(out: &mut String, input: &str) -> Result<(), PlistError> {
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
    if depth > MAX_PLIST_DEPTH {
        return Err(PlistError::LimitExceeded("plist nesting exceeds depth 64"));
    }
    // This node's object slot was reserved by the caller (the root through
    // `reserve_node`, every child through its container's `reserve_children`).
    let idx = nodes.len();
    match value {
        PlistValue::Boolean(b) => nodes.push(BinaryNode::Boolean(*b)),
        PlistValue::Integer(i) => nodes.push(BinaryNode::Integer(*i)),
        PlistValue::Real(r) => nodes.push(BinaryNode::Real(*r)),
        PlistValue::Date(d) => nodes.push(BinaryNode::Date(*d)),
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
    let year: i64 = d_parts
        .next()
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date year: {s}")))?;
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
    if d_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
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
    let sec: u32 = t_parts
        .next()
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| PlistError::InvalidFormat(format!("invalid date second: {s}")))?;
    if t_parts.next().is_some() || hour > 23 || min > 59 || sec > 59 {
        return Err(PlistError::InvalidFormat(format!("invalid time: {s}")));
    }

    let unix_days = days_from_civil(year, month, day)?;
    let time_secs = i64::from(hour) * 3_600 + i64::from(min) * 60 + i64::from(sec);
    let unix_secs = unix_days
        .checked_mul(86_400)
        .and_then(|v| v.checked_add(time_secs))
        .ok_or_else(|| PlistError::InvalidFormat(format!("plist date overflow: {s}")))?;
    let apple_secs = unix_secs
        .checked_sub(APPLE_EPOCH_UNIX_OFFSET_SECS)
        .ok_or_else(|| PlistError::InvalidFormat(format!("plist date underflow: {s}")))?;
    Ok(apple_secs as f64)
}

fn format_iso8601_apple_secs(apple_secs: f64) -> Result<String, PlistError> {
    validate_apple_date_secs(apple_secs)?;
    let rounded = apple_secs.round();
    if !rounded.is_finite() || rounded < (i64::MIN as f64) || rounded >= (i64::MAX as f64) {
        return Err(PlistError::InvalidFormat(
            "plist date out of i64 range".to_owned(),
        ));
    }
    let apple_i64 = rounded as i64;
    let unix_secs = apple_i64
        .checked_add(APPLE_EPOCH_UNIX_OFFSET_SECS)
        .ok_or_else(|| PlistError::InvalidFormat("plist date overflow".to_owned()))?;
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days)?;
    let hour = secs_of_day / 3_600;
    let min = (secs_of_day % 3_600) / 60;
    let sec = secs_of_day % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z"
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

    let file = std::fs::File::open(path)?;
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
    let last_is_sep = encoded
        .last()
        .copied()
        .is_some_and(|b| b == b'/' || (cfg!(windows) && b == b'\\'));
    let ends_with_dot = matches!(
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

#[cfg(not(target_arch = "wasm32"))]
fn write_bytes_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), PlistIoError> {
    use std::io::Write as _;

    let parent = validate_write_target_path(path)?;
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
}
