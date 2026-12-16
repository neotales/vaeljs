//! OTLP/HTTP JSON encoder following the OTLP JSON deviations.
//!
//! All 64-bit integers are decimal strings, trace/span IDs are lowercase hex,
//! `bytesValue` is padded standard base64, enums are numbers, and selected
//! oneof zero/false/empty values are preserved while implicit defaults and
//! empty repeated fields are omitted.

use base64::Engine as _;

use super::super::error::{ErrorCode, OtelError};
use super::super::model::{
    Batch, EndedSpan, Event, HistogramPoint, KeyValue, Link, Log, Metric, MetricData, NumberPoint,
    NumberValue, Resource, Scope, ScopeLogs, ScopeMetrics, ScopeSpans, SpanKind, StatusCode, Value,
};

struct JsonWriter {
    buf: String,
    limit: usize,
}

impl JsonWriter {
    fn new(limit: usize) -> Self {
        Self {
            buf: String::new(),
            limit,
        }
    }

    fn ensure(&self, add: usize) -> Result<(), OtelError> {
        self.buf
            .len()
            .checked_add(add)
            .filter(|&n| n <= self.limit)
            .map(|_| ())
            .ok_or_else(|| OtelError::new(ErrorCode::Overflow, "encoded batch exceeds size limit"))
    }

    fn push_raw(&mut self, text: &str) -> Result<(), OtelError> {
        self.ensure(text.len())?;
        self.buf.push_str(text);
        Ok(())
    }

    fn push_char(&mut self, ch: char) -> Result<(), OtelError> {
        self.ensure(ch.len_utf8())?;
        self.buf.push(ch);
        Ok(())
    }

    fn push_string(&mut self, text: &str) -> Result<(), OtelError> {
        // Worst case each byte expands to six bytes (`\u00XX`).
        self.ensure(text.len().saturating_mul(6).saturating_add(2))?;
        self.buf.push('"');
        for ch in text.chars() {
            match ch {
                '"' => self.buf.push_str("\\\""),
                '\\' => self.buf.push_str("\\\\"),
                '\u{0008}' => self.buf.push_str("\\b"),
                '\u{000c}' => self.buf.push_str("\\f"),
                '\n' => self.buf.push_str("\\n"),
                '\r' => self.buf.push_str("\\r"),
                '\t' => self.buf.push_str("\\t"),
                c if (c as u32) < 0x20 => {
                    use std::fmt::Write as _;
                    let _ = write!(self.buf, "\\u{:04x}", c as u32);
                }
                c => self.buf.push(c),
            }
        }
        self.buf.push('"');
        Ok(())
    }

    fn push_key(&mut self, key: &str, first: bool) -> Result<(), OtelError> {
        if !first {
            self.push_char(',')?;
        }
        self.push_string(key)?;
        self.push_char(':')
    }

    fn push_u64_string(&mut self, value: u64) -> Result<(), OtelError> {
        self.push_char('"')?;
        self.push_raw(&value.to_string())?;
        self.push_char('"')
    }

    fn push_i64_string(&mut self, value: i64) -> Result<(), OtelError> {
        self.push_char('"')?;
        self.push_raw(&value.to_string())?;
        self.push_char('"')
    }

    fn push_f64(&mut self, value: f64) -> Result<(), OtelError> {
        if !value.is_finite() {
            return Err(OtelError::new(
                ErrorCode::Encoding,
                "non-finite floating point value",
            ));
        }
        let text = serde_json::to_string(&value).map_err(|_| {
            OtelError::new(ErrorCode::Encoding, "failed to format floating point value")
        })?;
        self.push_raw(&text)
    }

    fn push_opt_f64(
        &mut self,
        field: &str,
        value: Option<f64>,
        first: &mut bool,
    ) -> Result<(), OtelError> {
        if let Some(value) = value {
            if !value.is_finite() {
                return Err(OtelError::new(
                    ErrorCode::Encoding,
                    "non-finite floating point value",
                ));
            }
            self.push_key(field, *first)?;
            *first = false;
            self.push_f64(value)?;
        }
        Ok(())
    }

    fn push_opt_u32(&mut self, field: &str, value: u32, first: &mut bool) -> Result<(), OtelError> {
        if value != 0 {
            self.push_key(field, *first)?;
            *first = false;
            self.push_raw(&value.to_string())?;
        }
        Ok(())
    }

    fn push_opt_u64_string(
        &mut self,
        field: &str,
        value: u64,
        first: &mut bool,
    ) -> Result<(), OtelError> {
        if value != 0 {
            self.push_key(field, *first)?;
            *first = false;
            self.push_u64_string(value)?;
        }
        Ok(())
    }

    fn push_opt_str(
        &mut self,
        field: &str,
        value: &str,
        first: &mut bool,
    ) -> Result<(), OtelError> {
        if !value.is_empty() {
            self.push_key(field, *first)?;
            *first = false;
            self.push_string(value)?;
        }
        Ok(())
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn check_sorted_unique(attributes: &[KeyValue]) -> Result<(), OtelError> {
    for pair in attributes.windows(2) {
        if pair[0].key.as_bytes() >= pair[1].key.as_bytes() {
            return Err(OtelError::new(
                ErrorCode::Encoding,
                "attributes must be sorted and unique",
            ));
        }
    }
    for attr in attributes {
        validate_value(&attr.value, 0)?;
    }
    Ok(())
}

fn validate_value(value: &Value, depth: usize) -> Result<(), OtelError> {
    if depth > 8 {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "value nesting too deep",
        ));
    }
    match value {
        Value::Double(v) if !v.is_finite() => Err(OtelError::new(
            ErrorCode::Encoding,
            "non-finite attribute value",
        )),
        Value::Array(items) => {
            for item in items {
                validate_value(item, depth + 1)?;
            }
            Ok(())
        }
        Value::KvList(pairs) => {
            check_sorted_unique(pairs)?;
            Ok(())
        }
        _ => Ok(()),
    }
}

fn encode_any_value(w: &mut JsonWriter, value: &Value) -> Result<(), OtelError> {
    w.push_char('{')?;
    match value {
        Value::String(s) => {
            w.push_key("stringValue", true)?;
            w.push_string(s)?;
        }
        Value::Bool(b) => {
            w.push_key("boolValue", true)?;
            w.push_raw(if *b { "true" } else { "false" })?;
        }
        Value::Int(v) => {
            w.push_key("intValue", true)?;
            w.push_i64_string(*v)?;
        }
        Value::Double(v) => {
            w.push_key("doubleValue", true)?;
            w.push_f64(*v)?;
        }
        Value::Array(items) => {
            w.push_key("arrayValue", true)?;
            w.push_char('{')?;
            if !items.is_empty() {
                w.push_key("values", true)?;
                w.push_char('[')?;
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        w.push_char(',')?;
                    }
                    encode_any_value(w, item)?;
                }
                w.push_char(']')?;
            }
            w.push_char('}')?;
        }
        Value::KvList(pairs) => {
            w.push_key("kvlistValue", true)?;
            w.push_char('{')?;
            if !pairs.is_empty() {
                w.push_key("values", true)?;
                w.push_char('[')?;
                for (idx, pair) in pairs.iter().enumerate() {
                    if idx > 0 {
                        w.push_char(',')?;
                    }
                    encode_key_value(w, pair)?;
                }
                w.push_char(']')?;
            }
            w.push_char('}')?;
        }
        Value::Bytes(bytes) => {
            w.push_key("bytesValue", true)?;
            let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
            w.push_string(&encoded)?;
        }
        Value::Empty => {}
    }
    w.push_char('}')
}

fn encode_key_value(w: &mut JsonWriter, pair: &KeyValue) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    w.push_opt_str("key", &pair.key, &mut first)?;
    w.push_key("value", first)?;
    encode_any_value(w, &pair.value)?;
    w.push_char('}')
}

fn encode_attributes(
    w: &mut JsonWriter,
    name: &str,
    attributes: &[KeyValue],
    first: &mut bool,
) -> Result<(), OtelError> {
    if attributes.is_empty() {
        return Ok(());
    }
    check_sorted_unique(attributes)?;
    w.push_key(name, *first)?;
    *first = false;
    w.push_char('[')?;
    for (idx, attr) in attributes.iter().enumerate() {
        if idx > 0 {
            w.push_char(',')?;
        }
        encode_key_value(w, attr)?;
    }
    w.push_char(']')
}

fn encode_resource(w: &mut JsonWriter, resource: &Resource) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    encode_attributes(w, "attributes", &resource.attributes, &mut first)?;
    w.push_opt_u32(
        "droppedAttributesCount",
        resource.dropped_attributes_count,
        &mut first,
    )?;
    w.push_char('}')
}

fn encode_scope(w: &mut JsonWriter, scope: &Scope) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    w.push_opt_str("name", &scope.name, &mut first)?;
    if let Some(version) = &scope.version {
        w.push_key("version", first)?;
        first = false;
        w.push_string(version)?;
    }
    encode_attributes(w, "attributes", &scope.attributes, &mut first)?;
    w.push_opt_u32(
        "droppedAttributesCount",
        scope.dropped_attributes_count,
        &mut first,
    )?;
    w.push_char('}')
}

fn encode_status(
    w: &mut JsonWriter,
    code: StatusCode,
    message: Option<&str>,
) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    if code == StatusCode::Error
        && let Some(message) = message
        && !message.is_empty()
    {
        w.push_key("message", first)?;
        first = false;
        w.push_string(message)?;
    }
    if code != StatusCode::Unset {
        w.push_key("code", first)?;
        w.push_raw(&code.number().to_string())?;
    }
    let _ = first;
    w.push_char('}')
}

fn encode_event(w: &mut JsonWriter, event: &Event) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    w.push_opt_u64_string("timeUnixNano", event.time.get(), &mut first)?;
    w.push_opt_str("name", &event.name, &mut first)?;
    encode_attributes(w, "attributes", &event.attributes, &mut first)?;
    w.push_opt_u32(
        "droppedAttributesCount",
        event.dropped_attributes_count,
        &mut first,
    )?;
    w.push_char('}')
}

fn encode_link(w: &mut JsonWriter, link: &Link) -> Result<(), OtelError> {
    if link.trace_id == [0u8; 16] || link.span_id == [0u8; 8] {
        return Err(OtelError::new(ErrorCode::Encoding, "zero link ID"));
    }
    w.push_char('{')?;
    let mut first = true;
    w.push_key("traceId", first)?;
    first = false;
    w.push_string(&hex_lower(&link.trace_id))?;
    w.push_key("spanId", first)?;
    first = false;
    w.push_string(&hex_lower(&link.span_id))?;
    if let Some(state) = &link.trace_state
        && !state.is_empty()
    {
        w.push_key("traceState", first)?;
        first = false;
        w.push_string(state)?;
    }
    encode_attributes(w, "attributes", &link.attributes, &mut first)?;
    w.push_opt_u32(
        "droppedAttributesCount",
        link.dropped_attributes_count,
        &mut first,
    )?;
    if link.flags != 0 {
        w.push_key("flags", first)?;
        w.push_raw(&link.flags.to_string())?;
    }
    w.push_char('}')
}

fn encode_span(w: &mut JsonWriter, span: &EndedSpan) -> Result<(), OtelError> {
    if span.trace_id == [0u8; 16] || span.span_id == [0u8; 8] {
        return Err(OtelError::new(ErrorCode::Encoding, "zero span ID"));
    }
    if span.parent_span_id == Some([0u8; 8]) {
        return Err(OtelError::new(ErrorCode::Encoding, "zero parent span ID"));
    }
    if span.end_time < span.start_time {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "inverted span interval",
        ));
    }
    w.push_char('{')?;
    let mut first = true;
    w.push_key("traceId", first)?;
    first = false;
    w.push_string(&hex_lower(&span.trace_id))?;
    w.push_key("spanId", first)?;
    first = false;
    w.push_string(&hex_lower(&span.span_id))?;
    if let Some(state) = &span.trace_state
        && !state.is_empty()
    {
        w.push_key("traceState", first)?;
        first = false;
        w.push_string(state)?;
    }
    if let Some(parent) = &span.parent_span_id {
        w.push_key("parentSpanId", first)?;
        first = false;
        w.push_string(&hex_lower(parent))?;
    }
    w.push_opt_str("name", &span.name, &mut first)?;
    if span.kind != SpanKind::Unspecified {
        w.push_key("kind", first)?;
        first = false;
        w.push_raw(&span.kind.number().to_string())?;
    }
    w.push_opt_u64_string("startTimeUnixNano", span.start_time.get(), &mut first)?;
    w.push_opt_u64_string("endTimeUnixNano", span.end_time.get(), &mut first)?;
    encode_attributes(w, "attributes", &span.attributes, &mut first)?;
    w.push_opt_u32(
        "droppedAttributesCount",
        span.dropped_attributes_count,
        &mut first,
    )?;
    if !span.events.is_empty() {
        w.push_key("events", first)?;
        first = false;
        w.push_char('[')?;
        for (idx, event) in span.events.iter().enumerate() {
            if idx > 0 {
                w.push_char(',')?;
            }
            encode_event(w, event)?;
        }
        w.push_char(']')?;
    }
    w.push_opt_u32("droppedEventsCount", span.dropped_events_count, &mut first)?;
    if !span.links.is_empty() {
        w.push_key("links", first)?;
        first = false;
        w.push_char('[')?;
        for (idx, link) in span.links.iter().enumerate() {
            if idx > 0 {
                w.push_char(',')?;
            }
            encode_link(w, link)?;
        }
        w.push_char(']')?;
    }
    w.push_opt_u32("droppedLinksCount", span.dropped_links_count, &mut first)?;
    if let Some(status) = &span.status
        && status.code != StatusCode::Unset
    {
        w.push_key("status", first)?;
        first = false;
        encode_status(w, status.code, status.message.as_deref())?;
    }
    if span.flags != 0 {
        w.push_key("flags", first)?;
        w.push_raw(&span.flags.to_string())?;
    }
    w.push_char('}')
}

fn encode_log(w: &mut JsonWriter, log: &Log) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    w.push_opt_u64_string("timeUnixNano", log.time.get(), &mut first)?;
    w.push_opt_u32("severityNumber", log.severity_number, &mut first)?;
    w.push_opt_str("severityText", &log.severity_text, &mut first)?;
    w.push_key("body", first)?;
    first = false;
    encode_any_value(w, &log.body)?;
    encode_attributes(w, "attributes", &log.attributes, &mut first)?;
    w.push_opt_u32(
        "droppedAttributesCount",
        log.dropped_attributes_count,
        &mut first,
    )?;
    if log.flags != 0 {
        w.push_key("flags", first)?;
        first = false;
        w.push_raw(&log.flags.to_string())?;
    }
    if let Some(trace_id) = &log.trace_id {
        if *trace_id == [0u8; 16] {
            return Err(OtelError::new(ErrorCode::Encoding, "zero log trace ID"));
        }
        w.push_key("traceId", first)?;
        first = false;
        w.push_string(&hex_lower(trace_id))?;
    }
    if let Some(span_id) = &log.span_id {
        if *span_id == [0u8; 8] {
            return Err(OtelError::new(ErrorCode::Encoding, "zero log span ID"));
        }
        w.push_key("spanId", first)?;
        first = false;
        w.push_string(&hex_lower(span_id))?;
    }
    w.push_opt_u64_string("observedTimeUnixNano", log.observed_time.get(), &mut first)?;
    w.push_char('}')
}

fn encode_number_point(w: &mut JsonWriter, point: &NumberPoint) -> Result<(), OtelError> {
    if point.flags != 0 {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "metric point flags must be zero",
        ));
    }
    w.push_char('{')?;
    let mut first = true;
    if let Some(start) = point.start_time {
        w.push_key("startTimeUnixNano", first)?;
        first = false;
        w.push_u64_string(start.get())?;
    }
    w.push_opt_u64_string("timeUnixNano", point.time.get(), &mut first)?;
    match point.value {
        NumberValue::Double(v) => {
            w.push_key("asDouble", first)?;
            first = false;
            w.push_f64(v)?;
        }
        NumberValue::Int(v) => {
            w.push_key("asInt", first)?;
            first = false;
            w.push_i64_string(v)?;
        }
    }
    encode_attributes(w, "attributes", &point.attributes, &mut first)?;
    w.push_char('}')
}

fn validate_histogram(point: &HistogramPoint) -> Result<(), OtelError> {
    if point.flags != 0 {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "metric point flags must be zero",
        ));
    }
    if point.bucket_counts.len() != point.explicit_bounds.len() + 1 {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "histogram bucket count mismatch",
        ));
    }
    let mut total: u64 = 0;
    for count in &point.bucket_counts {
        total = total
            .checked_add(*count)
            .ok_or_else(|| OtelError::new(ErrorCode::Encoding, "histogram count overflow"))?;
    }
    if total != point.count {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "histogram bucket total mismatch",
        ));
    }
    for pair in point.explicit_bounds.windows(2) {
        if !pair[0].is_finite() || !pair[1].is_finite() || pair[0] >= pair[1] {
            return Err(OtelError::new(
                ErrorCode::Encoding,
                "histogram bounds must increase",
            ));
        }
    }
    if point.explicit_bounds.iter().any(|b| !b.is_finite()) {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "histogram bounds must be finite",
        ));
    }
    if let Some(v) = point.sum
        && !v.is_finite()
    {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "non-finite histogram sum",
        ));
    }
    for extreme in [point.min, point.max].into_iter().flatten() {
        if !extreme.is_finite() {
            return Err(OtelError::new(
                ErrorCode::Encoding,
                "non-finite histogram extreme",
            ));
        }
        if point.count == 0 {
            return Err(OtelError::new(
                ErrorCode::Encoding,
                "histogram extreme with zero count",
            ));
        }
    }
    if let (Some(min), Some(max)) = (point.min, point.max)
        && min > max
    {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "histogram min exceeds max",
        ));
    }
    Ok(())
}

fn encode_histogram_point(w: &mut JsonWriter, point: &HistogramPoint) -> Result<(), OtelError> {
    validate_histogram(point)?;
    w.push_char('{')?;
    let mut first = true;
    if let Some(start) = point.start_time {
        w.push_key("startTimeUnixNano", first)?;
        first = false;
        w.push_u64_string(start.get())?;
    }
    w.push_opt_u64_string("timeUnixNano", point.time.get(), &mut first)?;
    w.push_opt_u64_string("count", point.count, &mut first)?;
    if let Some(sum) = point.sum
        && !point.min.is_some_and(|min| min < 0.0)
    {
        w.push_key("sum", first)?;
        first = false;
        w.push_f64(sum)?;
    }
    if !point.bucket_counts.is_empty() {
        w.push_key("bucketCounts", first)?;
        first = false;
        w.push_char('[')?;
        for (idx, count) in point.bucket_counts.iter().enumerate() {
            if idx > 0 {
                w.push_char(',')?;
            }
            w.push_u64_string(*count)?;
        }
        w.push_char(']')?;
    }
    if !point.explicit_bounds.is_empty() {
        w.push_key("explicitBounds", first)?;
        first = false;
        w.push_char('[')?;
        for (idx, bound) in point.explicit_bounds.iter().enumerate() {
            if idx > 0 {
                w.push_char(',')?;
            }
            w.push_f64(*bound)?;
        }
        w.push_char(']')?;
    }
    encode_attributes(w, "attributes", &point.attributes, &mut first)?;
    w.push_opt_f64("min", point.min, &mut first)?;
    w.push_opt_f64("max", point.max, &mut first)?;
    w.push_char('}')
}

fn encode_metric(w: &mut JsonWriter, metric: &Metric) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    w.push_opt_str("name", &metric.descriptor.name, &mut first)?;
    w.push_opt_str("description", &metric.descriptor.description, &mut first)?;
    w.push_opt_str("unit", &metric.descriptor.unit, &mut first)?;
    match &metric.data {
        MetricData::Gauge(points) => {
            if !matches!(
                metric.descriptor.kind,
                super::super::model::MetricType::Gauge
                    | super::super::model::MetricType::ObservableGauge
            ) {
                return Err(OtelError::new(
                    ErrorCode::Encoding,
                    "metric descriptor/data mismatch",
                ));
            }
            w.push_key("gauge", first)?;
            first = false;
            w.push_char('{')?;
            if !points.is_empty() {
                w.push_key("dataPoints", true)?;
                w.push_char('[')?;
                for (idx, point) in points.iter().enumerate() {
                    if idx > 0 {
                        w.push_char(',')?;
                    }
                    encode_number_point(w, point)?;
                }
                w.push_char(']')?;
            }
            w.push_char('}')?;
        }
        MetricData::Sum {
            points,
            temporality,
            monotonic,
        } => {
            let expected_monotonic =
                metric.descriptor.kind == super::super::model::MetricType::Counter;
            if !metric.descriptor.kind.is_sum()
                || *temporality != 2
                || *monotonic != expected_monotonic
            {
                return Err(OtelError::new(
                    ErrorCode::Encoding,
                    "invalid sum metric semantics",
                ));
            }
            w.push_key("sum", first)?;
            first = false;
            w.push_char('{')?;
            let mut sfirst = true;
            if !points.is_empty() {
                w.push_key("dataPoints", sfirst)?;
                sfirst = false;
                w.push_char('[')?;
                for (idx, point) in points.iter().enumerate() {
                    if idx > 0 {
                        w.push_char(',')?;
                    }
                    encode_number_point(w, point)?;
                }
                w.push_char(']')?;
            }
            if *temporality != 0 {
                w.push_key("aggregationTemporality", sfirst)?;
                sfirst = false;
                w.push_raw(&temporality.to_string())?;
            }
            if *monotonic {
                w.push_key("isMonotonic", sfirst)?;
                w.push_raw("true")?;
            }
            w.push_char('}')?;
        }
        MetricData::Histogram {
            points,
            temporality,
        } => {
            if metric.descriptor.kind != super::super::model::MetricType::Histogram
                || *temporality != 2
            {
                return Err(OtelError::new(
                    ErrorCode::Encoding,
                    "invalid histogram metric semantics",
                ));
            }
            w.push_key("histogram", first)?;
            first = false;
            w.push_char('{')?;
            let mut hfirst = true;
            if !points.is_empty() {
                w.push_key("dataPoints", hfirst)?;
                hfirst = false;
                w.push_char('[')?;
                for (idx, point) in points.iter().enumerate() {
                    if idx > 0 {
                        w.push_char(',')?;
                    }
                    encode_histogram_point(w, point)?;
                }
                w.push_char(']')?;
            }
            if *temporality != 0 {
                w.push_key("aggregationTemporality", hfirst)?;
                w.push_raw(&temporality.to_string())?;
            }
            w.push_char('}')?;
        }
    }
    let _ = first;
    w.push_char('}')
}

fn encode_batch(w: &mut JsonWriter, batch: &Batch) -> Result<(), OtelError> {
    if batch.item_count() == 0 {
        return Err(OtelError::new(ErrorCode::Encoding, "empty request batch"));
    }
    w.push_char('{')?;
    match batch {
        Batch::Traces { resource, scopes } => {
            w.push_key("resourceSpans", true)?;
            w.push_char('[')?;
            w.push_char('{')?;
            let mut first = true;
            w.push_key("resource", first)?;
            first = false;
            encode_resource(w, resource)?;
            if !scopes.is_empty() {
                w.push_key("scopeSpans", first)?;
                w.push_char('[')?;
                for (idx, scope_spans) in scopes.iter().enumerate() {
                    if idx > 0 {
                        w.push_char(',')?;
                    }
                    encode_scope_spans(w, scope_spans)?;
                }
                w.push_char(']')?;
            }
            w.push_char('}')?;
            w.push_char(']')?;
        }
        Batch::Logs { resource, scopes } => {
            w.push_key("resourceLogs", true)?;
            w.push_char('[')?;
            w.push_char('{')?;
            let mut first = true;
            w.push_key("resource", first)?;
            first = false;
            encode_resource(w, resource)?;
            if !scopes.is_empty() {
                w.push_key("scopeLogs", first)?;
                w.push_char('[')?;
                for (idx, scope_logs) in scopes.iter().enumerate() {
                    if idx > 0 {
                        w.push_char(',')?;
                    }
                    encode_scope_logs(w, scope_logs)?;
                }
                w.push_char(']')?;
            }
            w.push_char('}')?;
            w.push_char(']')?;
        }
        Batch::Metrics { resource, scopes } => {
            w.push_key("resourceMetrics", true)?;
            w.push_char('[')?;
            w.push_char('{')?;
            let mut first = true;
            w.push_key("resource", first)?;
            first = false;
            encode_resource(w, resource)?;
            if !scopes.is_empty() {
                w.push_key("scopeMetrics", first)?;
                w.push_char('[')?;
                for (idx, scope_metrics) in scopes.iter().enumerate() {
                    if idx > 0 {
                        w.push_char(',')?;
                    }
                    encode_scope_metrics(w, scope_metrics)?;
                }
                w.push_char(']')?;
            }
            w.push_char('}')?;
            w.push_char(']')?;
        }
    }
    w.push_char('}')
}

fn encode_scope_spans(w: &mut JsonWriter, scope_spans: &ScopeSpans) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    w.push_key("scope", first)?;
    first = false;
    encode_scope(w, &scope_spans.scope)?;
    if !scope_spans.spans.is_empty() {
        w.push_key("spans", first)?;
        w.push_char('[')?;
        for (idx, span) in scope_spans.spans.iter().enumerate() {
            if idx > 0 {
                w.push_char(',')?;
            }
            encode_span(w, span)?;
        }
        w.push_char(']')?;
    }
    w.push_char('}')
}

fn encode_scope_logs(w: &mut JsonWriter, scope_logs: &ScopeLogs) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    w.push_key("scope", first)?;
    first = false;
    encode_scope(w, &scope_logs.scope)?;
    if !scope_logs.logs.is_empty() {
        w.push_key("logRecords", first)?;
        w.push_char('[')?;
        for (idx, log) in scope_logs.logs.iter().enumerate() {
            if idx > 0 {
                w.push_char(',')?;
            }
            encode_log(w, log)?;
        }
        w.push_char(']')?;
    }
    w.push_char('}')
}

fn encode_scope_metrics(w: &mut JsonWriter, scope_metrics: &ScopeMetrics) -> Result<(), OtelError> {
    w.push_char('{')?;
    let mut first = true;
    w.push_key("scope", first)?;
    first = false;
    encode_scope(w, &scope_metrics.scope)?;
    if !scope_metrics.metrics.is_empty() {
        w.push_key("metrics", first)?;
        w.push_char('[')?;
        for (idx, metric) in scope_metrics.metrics.iter().enumerate() {
            if idx > 0 {
                w.push_char(',')?;
            }
            encode_metric(w, metric)?;
        }
        w.push_char(']')?;
    }
    w.push_char('}')
}

pub(super) fn encode(batch: &Batch, limit: usize) -> Result<Vec<u8>, OtelError> {
    let mut writer = JsonWriter::new(limit);
    encode_batch(&mut writer, batch)?;
    Ok(writer.buf.into_bytes())
}
