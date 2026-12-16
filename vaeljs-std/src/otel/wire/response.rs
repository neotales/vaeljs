//! Bounded OTLP success-response reader and small strict JSON parser.
//!
//! Only the three `Export*ServiceResponse` messages are understood. Unknown
//! protobuf fields are skipped by wire type; unknown JSON keys are ignored.
//! The parser rejects duplicate known keys, wrong types, invalid UTF-8,
//! malformed/overlong varints, groups, invalid field numbers and nesting
//! deeper than 16.

use super::super::config::Protocol;
use super::super::error::{ErrorCode, OtelError};
use super::super::model::Signal;

/// Result of a valid success acknowledgement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodedSuccess {
    /// Number of accepted items (sent minus explicitly rejected).
    pub accepted: u64,
    /// `true` when a zero-count partial success carried a nonempty message.
    pub warnings: bool,
}

const MAX_JSON_DEPTH: usize = 16;

/// Small owned JSON tree preserving duplicate object keys and raw numbers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub(crate) fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            Self::Object(pairs) => Some(pairs),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub(crate) fn number_raw(&self) -> Option<&str> {
        match self {
            Self::Number(raw) => Some(raw),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, ()> {
        self.skip_ws();
        let b = *self.bytes.get(self.pos).ok_or(())?;
        match b {
            b'{' => {
                if depth >= MAX_JSON_DEPTH {
                    return Err(());
                }
                self.parse_object(depth + 1)
            }
            b'[' => {
                if depth >= MAX_JSON_DEPTH {
                    return Err(());
                }
                self.parse_array(depth + 1)
            }
            b'"' => Ok(JsonValue::String(self.parse_string()?)),
            b't' => {
                self.expect_literal(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            b'f' => {
                self.expect_literal(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            b'n' => {
                self.expect_literal(b"null")?;
                Ok(JsonValue::Null)
            }
            b'-' | b'0'..=b'9' => Ok(JsonValue::Number(self.parse_number()?)),
            _ => Err(()),
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), ()> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(())
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, ()> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut pairs = Vec::new();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(pairs));
        }
        loop {
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b'"') {
                return Err(());
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return Err(());
            }
            self.pos += 1;
            let value = self.parse_value(depth)?;
            pairs.push((key, value));
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(pairs));
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, ()> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            let value = self.parse_value(depth)?;
            items.push(value);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(());
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let b = *self.bytes.get(self.pos).ok_or(())?;
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self.bytes.get(self.pos).ok_or(())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let first = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&first) {
                                if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                    return Err(());
                                }
                                self.pos += 2;
                                let second = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err(());
                                }
                                let scalar = 0x10000
                                    + ((u32::from(first) - 0xD800) << 10)
                                    + (u32::from(second) - 0xDC00);
                                out.push(char::from_u32(scalar).ok_or(())?);
                            } else if (0xDC00..=0xDFFF).contains(&first) {
                                return Err(());
                            } else {
                                out.push(char::from_u32(u32::from(first)).ok_or(())?);
                            }
                        }
                        _ => return Err(()),
                    }
                }
                0x00..=0x1f => return Err(()),
                0x20..=0x7f => out.push(b as char),
                _ => {
                    // Decode one UTF-8 scalar from the input bytes (the whole
                    // input was validated as UTF-8 before parsing).
                    let start = self.pos - 1;
                    let width = if b & 0xE0 == 0xC0 {
                        2
                    } else if b & 0xF0 == 0xE0 {
                        3
                    } else if b & 0xF8 == 0xF0 {
                        4
                    } else {
                        return Err(());
                    };
                    let end = start + width;
                    let slice = self.bytes.get(start..end).ok_or(())?;
                    let text = std::str::from_utf8(slice).map_err(|_| ())?;
                    out.push_str(text);
                    self.pos = end;
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, ()> {
        let mut value: u16 = 0;
        for _ in 0..4 {
            let b = *self.bytes.get(self.pos).ok_or(())?;
            self.pos += 1;
            let digit = match b {
                b'0'..=b'9' => u16::from(b - b'0'),
                b'a'..=b'f' => u16::from(b - b'a') + 10,
                b'A'..=b'F' => u16::from(b - b'A') + 10,
                _ => return Err(()),
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<String, ()> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match self.bytes.get(self.pos) {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    return Err(());
                }
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(()),
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                return Err(());
            }
            while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| ())?;
        Ok(raw.to_owned())
    }
}

/// Parses bounded strict JSON. Duplicate object keys are preserved for the
/// caller to reject where the schema requires it.
pub(crate) fn parse_json_value(input: &[u8], max_depth: usize) -> Result<JsonValue, ()> {
    std::str::from_utf8(input).map_err(|_| ())?;
    let mut parser = JsonParser {
        bytes: input,
        pos: 0,
    };
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != input.len() {
        return Err(());
    }
    let _ = max_depth;
    Ok(value)
}

fn response_error(signal: Signal) -> OtelError {
    OtelError::new(ErrorCode::Response, "invalid collector acknowledgement").with_signal(signal)
}

fn rejected_field_name(signal: Signal) -> &'static str {
    match signal {
        Signal::Traces => "rejectedSpans",
        Signal::Logs => "rejectedLogRecords",
        Signal::Metrics => "rejectedDataPoints",
    }
}

/// Independently decodes a valid OTLP success response body.
///
/// Only HTTP 200 bodies reach this function. It rejects malformed messages,
/// duplicate known fields, negative or excessive counts, and signal-mismatched
/// fields, and never retains the collector's `errorMessage`.
pub fn decode_success(
    signal: Signal,
    protocol: Protocol,
    bytes: &[u8],
    sent_count: u64,
) -> Result<DecodedSuccess, OtelError> {
    match protocol {
        Protocol::Protobuf => decode_protobuf_response(signal, bytes, sent_count),
        Protocol::Json => decode_json_response(signal, bytes, sent_count),
    }
}

struct PbCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> PbCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn read_varint(&mut self) -> Result<u64, ()> {
        let mut value: u64 = 0;
        for idx in 0..10 {
            let b = *self.bytes.get(self.pos).ok_or(())?;
            self.pos += 1;
            if idx == 9 && b > 1 {
                return Err(());
            }
            value |= u64::from(b & 0x7f) << (idx * 7);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(())
    }

    fn read_tag(&mut self) -> Result<(u32, u8), ()> {
        let tag = self.read_varint()?;
        let field = tag >> 3;
        let wire = (tag & 7) as u8;
        if field == 0 || field > 0x1fff_ffff {
            return Err(());
        }
        if !matches!(wire, 0 | 1 | 2 | 5) {
            return Err(());
        }
        Ok((field as u32, wire))
    }

    fn read_len_slice(&mut self, len: u64) -> Result<&'a [u8], ()> {
        let len = usize::try_from(len).map_err(|_| ())?;
        let end = self.pos.checked_add(len).ok_or(())?;
        let slice = self.bytes.get(self.pos..end).ok_or(())?;
        self.pos = end;
        Ok(slice)
    }

    fn read_string(&mut self, len: u64) -> Result<&'a str, ()> {
        let slice = self.read_len_slice(len)?;
        std::str::from_utf8(slice).map_err(|_| ())
    }

    fn skip_field(&mut self, wire: u8) -> Result<(), ()> {
        match wire {
            0 => {
                let _ = self.read_varint()?;
            }
            1 => {
                let end = self.pos.checked_add(8).ok_or(())?;
                if end > self.bytes.len() {
                    return Err(());
                }
                self.pos = end;
            }
            2 => {
                let len = self.read_varint()?;
                let _ = self.read_len_slice(len)?;
            }
            5 => {
                let end = self.pos.checked_add(4).ok_or(())?;
                if end > self.bytes.len() {
                    return Err(());
                }
                self.pos = end;
            }
            _ => return Err(()),
        }
        Ok(())
    }
}

struct PartialResponse {
    rejected: u64,
    has_message: bool,
}

fn decode_protobuf_response(
    signal: Signal,
    bytes: &[u8],
    sent_count: u64,
) -> Result<DecodedSuccess, OtelError> {
    let bad = || response_error(signal);
    let mut cursor = PbCursor::new(bytes);
    let mut partial: Option<PartialResponse> = None;
    while !cursor.is_empty() {
        let (field, wire) = cursor.read_tag().map_err(|()| bad())?;
        if field == 1 {
            if wire != 2 || partial.is_some() {
                return Err(bad());
            }
            let len = cursor.read_varint().map_err(|()| bad())?;
            let inner = cursor.read_len_slice(len).map_err(|()| bad())?;
            let mut pc = PbCursor::new(inner);
            let mut rejected: Option<u64> = None;
            let mut message_seen = false;
            let mut has_message = false;
            while !pc.is_empty() {
                let (pf, pw) = pc.read_tag().map_err(|()| bad())?;
                match pf {
                    1 => {
                        if pw != 0 || rejected.is_some() {
                            return Err(bad());
                        }
                        let raw = pc.read_varint().map_err(|()| bad())?;
                        let signed = raw as i64;
                        if signed < 0 {
                            return Err(bad());
                        }
                        rejected = Some(signed as u64);
                    }
                    2 => {
                        if pw != 2 || message_seen {
                            return Err(bad());
                        }
                        message_seen = true;
                        let len = pc.read_varint().map_err(|()| bad())?;
                        let text = pc.read_string(len).map_err(|()| bad())?;
                        has_message = !text.is_empty();
                    }
                    _ => pc.skip_field(pw).map_err(|()| bad())?,
                }
            }
            let rejected = rejected.unwrap_or(0);
            partial = Some(PartialResponse {
                rejected,
                has_message,
            });
        } else {
            cursor.skip_field(wire).map_err(|()| bad())?;
        }
    }
    finish_response(signal, partial, sent_count)
}

fn finish_response(
    signal: Signal,
    partial: Option<PartialResponse>,
    sent_count: u64,
) -> Result<DecodedSuccess, OtelError> {
    let Some(partial) = partial else {
        return Ok(DecodedSuccess {
            accepted: sent_count,
            warnings: false,
        });
    };
    if partial.rejected > sent_count {
        return Err(response_error(signal));
    }
    if partial.rejected > 0 {
        return Err(
            OtelError::new(ErrorCode::Partial, "collector rejected some items")
                .with_signal(signal)
                .with_rejected(partial.rejected),
        );
    }
    Ok(DecodedSuccess {
        accepted: sent_count,
        warnings: partial.has_message,
    })
}

fn parse_response_count(value: &JsonValue) -> Result<u64, ()> {
    match value {
        JsonValue::String(text) => {
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(());
            }
            // Reject values larger than signed 64-bit.
            let parsed = text.parse::<i64>().map_err(|_| ())?;
            if parsed < 0 {
                return Err(());
            }
            Ok(parsed as u64)
        }
        JsonValue::Number(raw) => {
            if raw.is_empty()
                || raw.starts_with('-')
                || raw.contains('.')
                || raw.contains('e')
                || raw.contains('E')
            {
                return Err(());
            }
            let parsed = raw.parse::<i64>().map_err(|_| ())?;
            if parsed < 0 {
                return Err(());
            }
            Ok(parsed as u64)
        }
        _ => Err(()),
    }
}

fn decode_json_response(
    signal: Signal,
    bytes: &[u8],
    sent_count: u64,
) -> Result<DecodedSuccess, OtelError> {
    let bad = || response_error(signal);
    let root = parse_json_value(bytes, MAX_JSON_DEPTH).map_err(|()| bad())?;
    let pairs = root.as_object().ok_or_else(bad)?;
    let mut partial_seen = false;
    let mut partial_value: Option<&JsonValue> = None;
    for (key, value) in pairs {
        if key == "partialSuccess" {
            if partial_seen {
                return Err(bad());
            }
            partial_seen = true;
            partial_value = Some(value);
        }
    }
    let Some(partial_value) = partial_value else {
        return finish_response(signal, None, sent_count);
    };
    let inner = partial_value.as_object().ok_or_else(bad)?;
    let expected = rejected_field_name(signal);
    let wrong_names: Vec<&str> = ["rejectedSpans", "rejectedLogRecords", "rejectedDataPoints"]
        .into_iter()
        .filter(|name| *name != expected)
        .collect();
    let mut rejected: Option<u64> = None;
    let mut error_message_seen = false;
    let mut has_message = false;
    for (key, value) in inner {
        if key == expected {
            if rejected.is_some() {
                return Err(bad());
            }
            rejected = Some(parse_response_count(value).map_err(|()| bad())?);
        } else if wrong_names.contains(&key.as_str()) {
            return Err(bad());
        } else if key == "errorMessage" {
            if error_message_seen {
                return Err(bad());
            }
            error_message_seen = true;
            let text = value.as_str().ok_or_else(bad)?;
            has_message = !text.is_empty();
        }
        // Unknown keys are ignored (any JSON type, already bounded).
    }
    finish_response(
        signal,
        Some(PartialResponse {
            rejected: rejected.unwrap_or(0),
            has_message,
        }),
        sent_count,
    )
}

fn write_json_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Serializes a previously parsed bounded JSON value without changing number
/// spelling, used only by private metric chunk splitting in the bridge.
pub(crate) fn stringify_json_value(value: &JsonValue) -> String {
    let mut out = String::new();
    write_json_value(&mut out, value);
    out
}

fn write_json_value(out: &mut String, value: &JsonValue) {
    match value {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonValue::Number(raw) => out.push_str(raw),
        JsonValue::String(s) => write_json_string(out, s),
        JsonValue::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_value(out, item);
            }
            out.push(']');
        }
        JsonValue::Object(pairs) => {
            out.push('{');
            for (idx, (k, v)) in pairs.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_string(out, k);
                out.push(':');
                write_json_value(out, v);
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protobuf_cursor_rejects_overlong_varints_groups_and_bad_fields() {
        // 11-byte varint body in partialSuccess rejected field.
        let mut overlong = vec![0x0a, 0x0c, 0x08];
        overlong.extend_from_slice(&[0xff; 10]);
        overlong.push(0x01);
        assert_eq!(
            decode_success(Signal::Logs, Protocol::Protobuf, &overlong, 1)
                .unwrap_err()
                .code(),
            ErrorCode::Response
        );
        // 10th byte > 1
        let mut tenth = vec![0x0a, 0x0b, 0x08];
        tenth.extend_from_slice(&[0xff; 9]);
        tenth.push(0x02);
        assert!(decode_success(Signal::Logs, Protocol::Protobuf, &tenth, 1).is_err());
        // group wire type at top level tag (field 1 wire 3 -> tag 0x0b)
        assert!(decode_success(Signal::Logs, Protocol::Protobuf, &[0x0b], 1).is_err());
        // field number zero tag 0x00
        assert!(decode_success(Signal::Logs, Protocol::Protobuf, &[0x00], 1).is_err());
        // truncated length
        assert!(decode_success(Signal::Logs, Protocol::Protobuf, &[0x0a, 0x05, 0x08], 1).is_err());
        // duplicate known field inside partialSuccess
        assert!(
            decode_success(
                Signal::Logs,
                Protocol::Protobuf,
                &[0x0a, 0x04, 0x08, 0x00, 0x08, 0x00],
                1
            )
            .is_err()
        );
        // wrong wire type for rejected count
        assert!(
            decode_success(
                Signal::Logs,
                Protocol::Protobuf,
                &[0x0a, 0x02, 0x0a, 0x00],
                1
            )
            .is_err()
        );
        // Unknown top-level field is skipped.
        let decoded = decode_success(Signal::Logs, Protocol::Protobuf, &[0x10, 0x00], 0).unwrap();
        assert_eq!(decoded.accepted, 0);
        assert!(!decoded.warnings);
    }

    #[test]
    fn json_response_rejects_depth_wrong_signal_and_nonlossless_counts() {
        let deep = format!("{{\"x\":{}{}}}", "[".repeat(20), "]".repeat(20));
        assert!(decode_success(Signal::Logs, Protocol::Json, deep.as_bytes(), 1).is_err());
        // Wrong signal rejected field in logs response.
        assert!(
            decode_success(
                Signal::Logs,
                Protocol::Json,
                b"{\"partialSuccess\":{\"rejectedSpans\":\"0\"}}",
                1
            )
            .is_err()
        );
        // Fraction/exponent/exponent string counts are not lossless integers.
        for count in [b"\"1.0\"".as_slice(), b"1.0", b"1e2", b"\"-1\"", b"-1"] {
            let mut body = b"{\"partialSuccess\":{\"rejectedLogRecords\":".to_vec();
            body.extend_from_slice(count);
            body.extend_from_slice(b"}}");
            assert!(
                decode_success(Signal::Logs, Protocol::Json, &body, 2).is_err(),
                "{:?}",
                String::from_utf8_lossy(&body)
            );
        }
        // Numeric and string lossless counts within sent_count succeed.
        assert_eq!(
            decode_success(
                Signal::Logs,
                Protocol::Json,
                b"{\"partialSuccess\":{\"rejectedLogRecords\":1,\"errorMessage\":\"\"}}",
                1
            )
            .unwrap_err()
            .code(),
            ErrorCode::Partial
        );
        let ok = decode_success(
            Signal::Logs,
            Protocol::Json,
            b"{\"unknown\":[1,2,3],\"partialSuccess\":{\"rejectedLogRecords\":\"0\",\"errorMessage\":\"notice\"}}",
            4,
        )
        .unwrap();
        assert_eq!(ok.accepted, 4);
        assert!(ok.warnings);
        // Duplicate unknown keys are ignored; duplicate known keys rejected.
        assert!(
            decode_success(
                Signal::Logs,
                Protocol::Json,
                b"{\"partialSuccess\":{\"errorMessage\":1}}",
                4
            )
            .is_err()
        );
        assert!(
            decode_success(
                Signal::Logs,
                Protocol::Json,
                b"{\"partialSuccess\":{\"errorMessage\":\"a\",\"errorMessage\":\"b\"}}",
                4
            )
            .is_err()
        );
    }

    #[test]
    fn json_parser_depth_and_duplicate_preservation() {
        assert!(parse_json_value(b"{\"a\":{\"b\":1}}", 16).is_ok());
        let nested = format!("{}{}", "[".repeat(17), "]".repeat(17));
        assert!(parse_json_value(nested.as_bytes(), 16).is_err());
        let value = parse_json_value(b"{\"a\":1,\"a\":2}", 16).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 2);
        assert!(parse_json_value(b"{\"a\":\"\\ud800\"}", 16).is_err());
        assert!(parse_json_value(b"{\"a\":01}", 16).is_err());
        assert!(parse_json_value(b"{\"a\":1} trailing", 16).is_err());
    }
}
