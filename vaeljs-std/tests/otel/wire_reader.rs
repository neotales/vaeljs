//! Independent, test-only OTLP protobuf cursor decoder.
//!
//! This module shares no code with the production encoder: it walks tags,
//! wire types, varints, lengths and little-endian fixed payloads directly and
//! produces an OTLP/JSON-shaped semantic tree for comparison with committed
//! JSON fixtures.

use base64::Engine as _;
use serde_json::{Map, Value, json};

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos == self.bytes.len()
    }

    fn varint(&mut self) -> Result<u64, String> {
        let mut value = 0u64;
        for idx in 0..10u32 {
            let byte = *self
                .bytes
                .get(self.pos)
                .ok_or_else(|| "truncated varint".to_owned())?;
            self.pos += 1;
            if idx == 9 && byte > 1 {
                return Err("overlong varint".to_owned());
            }
            value |= u64::from(byte & 0x7f) << (idx * 7);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("varint exceeds 10 bytes".to_owned())
    }

    fn tag(&mut self) -> Result<(u32, u8), String> {
        let tag = self.varint()?;
        let field = (tag >> 3) as u32;
        let wire = (tag & 7) as u8;
        if field == 0 || field > 0x1fff_ffff {
            return Err("invalid field number".to_owned());
        }
        if !matches!(wire, 0 | 1 | 2 | 5) {
            return Err(format!("illegal wire type {wire}"));
        }
        Ok((field, wire))
    }

    fn bytes_len(&mut self, len: u64) -> Result<&'a [u8], String> {
        let len = usize::try_from(len).map_err(|_| "length overflow".to_owned())?;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "length overflow".to_owned())?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| "truncated length-delimited field".to_owned())?;
        self.pos = end;
        Ok(slice)
    }

    fn delimited<F, T>(&mut self, wire: u8, f: F) -> Result<T, String>
    where
        F: FnOnce(&mut Cursor<'a>) -> Result<T, String>,
    {
        if wire != 2 {
            return Err(format!("expected wire 2, got {wire}"));
        }
        let len = self.varint()?;
        let slice = self.bytes_len(len)?;
        let mut inner = Cursor::new(slice);
        let value = f(&mut inner)?;
        if !inner.done() {
            return Err("trailing bytes in message".to_owned());
        }
        Ok(value)
    }

    fn string(&mut self, wire: u8) -> Result<String, String> {
        if wire != 2 {
            return Err(format!("expected wire 2 string, got {wire}"));
        }
        let len = self.varint()?;
        let slice = self.bytes_len(len)?;
        std::str::from_utf8(slice)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8".to_owned())
    }

    fn raw_bytes(&mut self, wire: u8) -> Result<Vec<u8>, String> {
        if wire != 2 {
            return Err(format!("expected wire 2 bytes, got {wire}"));
        }
        let len = self.varint()?;
        Ok(self.bytes_len(len)?.to_vec())
    }

    fn fixed64(&mut self, wire: u8) -> Result<u64, String> {
        if wire != 1 {
            return Err(format!("expected wire 1 fixed64, got {wire}"));
        }
        let end = self.pos + 8;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| "truncated fixed64".to_owned())?;
        self.pos = end;
        Ok(u64::from_le_bytes(slice.try_into().expect("8 bytes")))
    }

    fn fixed32(&mut self, wire: u8) -> Result<u32, String> {
        if wire != 5 {
            return Err(format!("expected wire 5 fixed32, got {wire}"));
        }
        let end = self.pos + 4;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| "truncated fixed32".to_owned())?;
        self.pos = end;
        Ok(u32::from_le_bytes(slice.try_into().expect("4 bytes")))
    }

    fn double(&mut self, wire: u8) -> Result<f64, String> {
        let bits = self.fixed64(wire)?;
        let value = f64::from_bits(bits);
        if !value.is_finite() {
            return Err("non-finite double".to_owned());
        }
        Ok(value)
    }

    fn packed_fixed64(&mut self, wire: u8) -> Result<Vec<u64>, String> {
        let raw = self.raw_bytes(wire)?;
        if raw.len() % 8 != 0 {
            return Err("packed fixed64 not multiple of 8".to_owned());
        }
        let mut out = Vec::new();
        for chunk in raw.as_chunks::<8>().0 {
            out.push(u64::from_le_bytes(*chunk));
        }
        Ok(out)
    }

    fn packed_doubles(&mut self, wire: u8) -> Result<Vec<f64>, String> {
        let raw = self.raw_bytes(wire)?;
        if raw.len() % 8 != 0 {
            return Err("packed double not multiple of 8".to_owned());
        }
        let mut out = Vec::new();
        for chunk in raw.as_chunks::<8>().0 {
            let value = f64::from_le_bytes(*chunk);
            if !value.is_finite() {
                return Err("non-finite packed double".to_owned());
            }
            out.push(value);
        }
        Ok(out)
    }

    fn number(value: f64) -> Result<Value, String> {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| "non-finite JSON number".to_owned())
    }
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn obj() -> Map<String, Value> {
    Map::new()
}

fn set_first(map: &mut Map<String, Value>, key: &str, value: Value) {
    assert!(!map.contains_key(key), "duplicate field {key}");
    map.insert(key.to_owned(), value);
}

fn append_array(map: &mut Map<String, Value>, key: &str, value: Value) {
    match map.get_mut(key) {
        Some(Value::Array(items)) => items.push(value),
        _ => {
            map.insert(key.to_owned(), Value::Array(vec![value]));
        }
    }
}

pub fn decode_traces(bytes: &[u8]) -> Result<Value, String> {
    let mut cur = Cursor::new(bytes);
    let mut root = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let rs = cur.delimited(wire, decode_resource_spans)?;
                append_array(&mut root, "resourceSpans", rs);
            }
            _ => {
                return Err(format!(
                    "unexpected ExportTraceServiceRequest field {field}"
                ));
            }
        }
    }
    Ok(Value::Object(root))
}

pub fn decode_logs(bytes: &[u8]) -> Result<Value, String> {
    let mut cur = Cursor::new(bytes);
    let mut root = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let rl = cur.delimited(wire, decode_resource_logs)?;
                append_array(&mut root, "resourceLogs", rl);
            }
            _ => return Err(format!("unexpected ExportLogsServiceRequest field {field}")),
        }
    }
    Ok(Value::Object(root))
}

pub fn decode_metrics(bytes: &[u8]) -> Result<Value, String> {
    let mut cur = Cursor::new(bytes);
    let mut root = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let rm = cur.delimited(wire, decode_resource_metrics)?;
                append_array(&mut root, "resourceMetrics", rm);
            }
            _ => {
                return Err(format!(
                    "unexpected ExportMetricsServiceRequest field {field}"
                ));
            }
        }
    }
    Ok(Value::Object(root))
}

fn decode_resource(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "attributes", kv);
            }
            2 => set_first(&mut map, "droppedAttributesCount", json!(cur.varint()?)),
            _ => return Err(format!("unexpected Resource field {field} wire {wire}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_scope(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "name", json!(cur.string(wire)?)),
            2 => set_first(&mut map, "version", json!(cur.string(wire)?)),
            3 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "attributes", kv);
            }
            4 => set_first(&mut map, "droppedAttributesCount", json!(cur.varint()?)),
            _ => return Err(format!("unexpected InstrumentationScope field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_any(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    let mut arms = 0usize;
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        if fields_arm(field) {
            arms += 1;
            if arms > 1 {
                return Err("multiple AnyValue oneof arms".to_owned());
            }
        }
        match field {
            1 => set_first(&mut map, "stringValue", json!(cur.string(wire)?)),
            2 => set_first(&mut map, "boolValue", json!(cur.varint()? != 0)),
            3 => {
                let raw = cur.varint()?;
                set_first(&mut map, "intValue", json!((raw as i64).to_string()))
            }
            4 => set_first(&mut map, "doubleValue", Cursor::number(cur.double(wire)?)?),
            5 => set_first(
                &mut map,
                "arrayValue",
                cur.delimited(wire, decode_array_value)?,
            ),
            6 => set_first(&mut map, "kvlistValue", cur.delimited(wire, decode_kvlist)?),
            7 => {
                let bytes = cur.raw_bytes(wire)?;
                set_first(
                    &mut map,
                    "bytesValue",
                    json!(base64::engine::general_purpose::STANDARD.encode(bytes)),
                );
            }
            _ => return Err(format!("unexpected AnyValue field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn fields_arm(field: u32) -> bool {
    (1..=7).contains(&field)
}

fn decode_array_value(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let value = cur.delimited(wire, decode_any)?;
                append_array(&mut map, "values", value);
            }
            _ => return Err(format!("unexpected ArrayValue field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_kvlist(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "values", kv);
            }
            _ => return Err(format!("unexpected KeyValueList field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_key_value(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    let mut value = None;
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "key", json!(cur.string(wire)?)),
            2 => {
                if value.is_some() {
                    return Err("duplicate KeyValue value".to_owned());
                }
                value = Some(cur.delimited(wire, decode_any)?);
            }
            _ => return Err(format!("unexpected KeyValue field {field}")),
        }
    }
    if let Some(value) = value {
        map.insert("value".to_owned(), value);
    }
    Ok(Value::Object(map))
}

fn decode_status(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            2 => set_first(&mut map, "message", json!(cur.string(wire)?)),
            3 => set_first(&mut map, "code", json!(cur.varint()?)),
            _ => return Err(format!("unexpected Status field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_event(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(
                &mut map,
                "timeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            2 => set_first(&mut map, "name", json!(cur.string(wire)?)),
            3 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "attributes", kv);
            }
            4 => set_first(&mut map, "droppedAttributesCount", json!(cur.varint()?)),
            _ => return Err(format!("unexpected Span.Event field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_link(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "traceId", json!(hex(&cur.raw_bytes(wire)?))),
            2 => set_first(&mut map, "spanId", json!(hex(&cur.raw_bytes(wire)?))),
            3 => set_first(&mut map, "traceState", json!(cur.string(wire)?)),
            4 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "attributes", kv);
            }
            5 => set_first(&mut map, "droppedAttributesCount", json!(cur.varint()?)),
            6 => set_first(&mut map, "flags", json!(cur.fixed32(wire)?)),
            _ => return Err(format!("unexpected Span.Link field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_span(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "traceId", json!(hex(&cur.raw_bytes(wire)?))),
            2 => set_first(&mut map, "spanId", json!(hex(&cur.raw_bytes(wire)?))),
            3 => set_first(&mut map, "traceState", json!(cur.string(wire)?)),
            4 => set_first(&mut map, "parentSpanId", json!(hex(&cur.raw_bytes(wire)?))),
            5 => set_first(&mut map, "name", json!(cur.string(wire)?)),
            6 => set_first(&mut map, "kind", json!(cur.varint()?)),
            7 => set_first(
                &mut map,
                "startTimeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            8 => set_first(
                &mut map,
                "endTimeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            9 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "attributes", kv);
            }
            10 => set_first(&mut map, "droppedAttributesCount", json!(cur.varint()?)),
            11 => {
                let ev = cur.delimited(wire, decode_event)?;
                append_array(&mut map, "events", ev);
            }
            12 => set_first(&mut map, "droppedEventsCount", json!(cur.varint()?)),
            13 => {
                let link = cur.delimited(wire, decode_link)?;
                append_array(&mut map, "links", link);
            }
            14 => set_first(&mut map, "droppedLinksCount", json!(cur.varint()?)),
            15 => set_first(&mut map, "status", cur.delimited(wire, decode_status)?),
            16 => {
                let flags = cur.fixed32(wire)?;
                set_first(&mut map, "flags", json!(flags));
            }
            _ => return Err(format!("unexpected Span field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_scope_spans(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "scope", cur.delimited(wire, decode_scope)?),
            2 => {
                let span = cur.delimited(wire, decode_span)?;
                append_array(&mut map, "spans", span);
            }
            3 => set_first(&mut map, "schemaUrl", json!(cur.string(wire)?)),
            _ => return Err(format!("unexpected ScopeSpans field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_resource_spans(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "resource", cur.delimited(wire, decode_resource)?),
            2 => {
                let scope = cur.delimited(wire, decode_scope_spans)?;
                append_array(&mut map, "scopeSpans", scope);
            }
            3 => set_first(&mut map, "schemaUrl", json!(cur.string(wire)?)),
            _ => return Err(format!("unexpected ResourceSpans field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_log_record(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(
                &mut map,
                "timeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            2 => set_first(&mut map, "severityNumber", json!(cur.varint()?)),
            3 => set_first(&mut map, "severityText", json!(cur.string(wire)?)),
            4 => return Err("reserved LogRecord field 4".to_owned()),
            5 => set_first(&mut map, "body", cur.delimited(wire, decode_any)?),
            6 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "attributes", kv);
            }
            7 => set_first(&mut map, "droppedAttributesCount", json!(cur.varint()?)),
            8 => set_first(&mut map, "flags", json!(cur.fixed32(wire)?)),
            9 => set_first(&mut map, "traceId", json!(hex(&cur.raw_bytes(wire)?))),
            10 => set_first(&mut map, "spanId", json!(hex(&cur.raw_bytes(wire)?))),
            11 => set_first(
                &mut map,
                "observedTimeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            _ => return Err(format!("unexpected LogRecord field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_scope_logs(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "scope", cur.delimited(wire, decode_scope)?),
            2 => {
                let log = cur.delimited(wire, decode_log_record)?;
                append_array(&mut map, "logRecords", log);
            }
            3 => set_first(&mut map, "schemaUrl", json!(cur.string(wire)?)),
            _ => return Err(format!("unexpected ScopeLogs field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_resource_logs(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "resource", cur.delimited(wire, decode_resource)?),
            2 => {
                let scope = cur.delimited(wire, decode_scope_logs)?;
                append_array(&mut map, "scopeLogs", scope);
            }
            3 => set_first(&mut map, "schemaUrl", json!(cur.string(wire)?)),
            _ => return Err(format!("unexpected ResourceLogs field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_number_point(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    let mut value_arm = false;
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            2 => set_first(
                &mut map,
                "startTimeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            3 => set_first(
                &mut map,
                "timeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            4 => {
                if value_arm {
                    return Err("multiple NumberDataPoint value arms".to_owned());
                }
                value_arm = true;
                set_first(&mut map, "asDouble", Cursor::number(cur.double(wire)?)?);
            }
            6 => {
                if value_arm {
                    return Err("multiple NumberDataPoint value arms".to_owned());
                }
                value_arm = true;
                let raw = cur.fixed64(wire)?;
                set_first(&mut map, "asInt", json!((raw as i64).to_string()));
            }
            7 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "attributes", kv);
            }
            8 => set_first(&mut map, "flags", json!(cur.fixed32(wire)?)),
            _ => return Err(format!("unexpected NumberDataPoint field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_histogram_point(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            2 => set_first(
                &mut map,
                "startTimeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            3 => set_first(
                &mut map,
                "timeUnixNano",
                json!(cur.fixed64(wire)?.to_string()),
            ),
            4 => set_first(&mut map, "count", json!(cur.fixed64(wire)?.to_string())),
            5 => set_first(&mut map, "sum", Cursor::number(cur.double(wire)?)?),
            6 => {
                let values = cur.packed_fixed64(wire)?;
                set_first(
                    &mut map,
                    "bucketCounts",
                    Value::Array(values.into_iter().map(|v| json!(v.to_string())).collect()),
                );
            }
            7 => {
                let values = cur.packed_doubles(wire)?;
                let mut arr = Vec::new();
                for value in values {
                    arr.push(Cursor::number(value)?);
                }
                set_first(&mut map, "explicitBounds", Value::Array(arr));
            }
            9 => {
                let kv = cur.delimited(wire, decode_key_value)?;
                append_array(&mut map, "attributes", kv);
            }
            10 => set_first(&mut map, "flags", json!(cur.fixed32(wire)?)),
            11 => set_first(&mut map, "min", Cursor::number(cur.double(wire)?)?),
            12 => set_first(&mut map, "max", Cursor::number(cur.double(wire)?)?),
            _ => return Err(format!("unexpected HistogramDataPoint field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_gauge(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let point = cur.delimited(wire, decode_number_point)?;
                append_array(&mut map, "dataPoints", point);
            }
            _ => return Err(format!("unexpected Gauge field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_sum(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let point = cur.delimited(wire, decode_number_point)?;
                append_array(&mut map, "dataPoints", point);
            }
            2 => set_first(&mut map, "aggregationTemporality", json!(cur.varint()?)),
            3 => set_first(&mut map, "isMonotonic", json!(cur.varint()? != 0)),
            _ => return Err(format!("unexpected Sum field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_histogram(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => {
                let point = cur.delimited(wire, decode_histogram_point)?;
                append_array(&mut map, "dataPoints", point);
            }
            2 => set_first(&mut map, "aggregationTemporality", json!(cur.varint()?)),
            _ => return Err(format!("unexpected Histogram field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_metric(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    let mut arms = 0usize;
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "name", json!(cur.string(wire)?)),
            2 => set_first(&mut map, "description", json!(cur.string(wire)?)),
            3 => set_first(&mut map, "unit", json!(cur.string(wire)?)),
            5 | 7 | 9 => {
                arms += 1;
                if arms > 1 {
                    return Err("multiple Metric data arms".to_owned());
                }
                match field {
                    5 => set_first(&mut map, "gauge", cur.delimited(wire, decode_gauge)?),
                    7 => set_first(&mut map, "sum", cur.delimited(wire, decode_sum)?),
                    9 => set_first(
                        &mut map,
                        "histogram",
                        cur.delimited(wire, decode_histogram)?,
                    ),
                    _ => unreachable!(),
                }
            }
            10..=12 => return Err(format!("forbidden Metric field {field}")),
            _ => return Err(format!("unexpected Metric field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_scope_metrics(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "scope", cur.delimited(wire, decode_scope)?),
            2 => {
                let metric = cur.delimited(wire, decode_metric)?;
                append_array(&mut map, "metrics", metric);
            }
            3 => set_first(&mut map, "schemaUrl", json!(cur.string(wire)?)),
            _ => return Err(format!("unexpected ScopeMetrics field {field}")),
        }
    }
    Ok(Value::Object(map))
}

fn decode_resource_metrics(cur: &mut Cursor<'_>) -> Result<Value, String> {
    let mut map = obj();
    while !cur.done() {
        let (field, wire) = cur.tag()?;
        match field {
            1 => set_first(&mut map, "resource", cur.delimited(wire, decode_resource)?),
            2 => {
                let scope = cur.delimited(wire, decode_scope_metrics)?;
                append_array(&mut map, "scopeMetrics", scope);
            }
            3 => set_first(&mut map, "schemaUrl", json!(cur.string(wire)?)),
            _ => return Err(format!("unexpected ResourceMetrics field {field}")),
        }
    }
    Ok(Value::Object(map))
}
