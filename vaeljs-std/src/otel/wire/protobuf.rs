//! Hand-written OTLP protobuf encoder over the validated model.
//!
//! Every field number follows `opentelemetry-proto` v1.3.2. Lengths and byte
//! budgets are checked before allocation; there is no generated code, build
//! script, `prost`, or `unsafe`.

use super::super::error::{ErrorCode, OtelError};
use super::super::model::{
    Batch, EndedSpan, Event, HistogramPoint, KeyValue, Link, Log, Metric, MetricData, NumberPoint,
    NumberValue, Resource, Scope, ScopeLogs, ScopeMetrics, ScopeSpans, SpanKind, StatusCode, Value,
};

struct Writer {
    buf: Vec<u8>,
    limit: usize,
}

impl Writer {
    fn new(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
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

    fn varint_raw(&mut self, mut value: u64) -> Result<(), OtelError> {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                self.ensure(1)?;
                self.buf.push(byte);
                return Ok(());
            }
            self.ensure(1)?;
            self.buf.push(byte | 0x80);
        }
    }

    fn tag(&mut self, field: u32, wire: u8) -> Result<(), OtelError> {
        self.varint_raw((u64::from(field) << 3) | u64::from(wire))
    }

    fn field_varint(&mut self, field: u32, value: u64) -> Result<(), OtelError> {
        self.tag(field, 0)?;
        self.varint_raw(value)
    }

    fn field_int64(&mut self, field: u32, value: i64) -> Result<(), OtelError> {
        self.tag(field, 0)?;
        self.varint_raw(value as u64)
    }

    fn field_fixed64(&mut self, field: u32, value: u64) -> Result<(), OtelError> {
        self.tag(field, 1)?;
        self.ensure(8)?;
        self.buf.extend_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn field_double(&mut self, field: u32, value: f64) -> Result<(), OtelError> {
        if !value.is_finite() {
            return Err(OtelError::new(
                ErrorCode::Encoding,
                "non-finite floating point value",
            ));
        }
        self.field_fixed64(field, value.to_bits())
    }

    fn field_fixed32(&mut self, field: u32, value: u32) -> Result<(), OtelError> {
        self.tag(field, 5)?;
        self.ensure(4)?;
        self.buf.extend_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn field_bytes(&mut self, field: u32, value: &[u8]) -> Result<(), OtelError> {
        self.tag(field, 2)?;
        self.varint_raw(value.len() as u64)?;
        self.ensure(value.len())?;
        self.buf.extend_from_slice(value);
        Ok(())
    }

    fn field_string(&mut self, field: u32, value: &str) -> Result<(), OtelError> {
        self.field_bytes(field, value.as_bytes())
    }

    fn field_message<F>(&mut self, field: u32, encode: F) -> Result<(), OtelError>
    where
        F: FnOnce(&mut Writer) -> Result<(), OtelError>,
    {
        let remaining = self.limit.saturating_sub(self.buf.len());
        let mut child = Writer::new(remaining);
        encode(&mut child)?;
        self.tag(field, 2)?;
        self.varint_raw(child.buf.len() as u64)?;
        self.ensure(child.buf.len())?;
        self.buf.extend_from_slice(&child.buf);
        Ok(())
    }

    fn packed_fixed64(&mut self, field: u32, values: &[u64]) -> Result<(), OtelError> {
        if values.is_empty() {
            return Ok(());
        }
        let len = values
            .len()
            .checked_mul(8)
            .ok_or_else(|| OtelError::new(ErrorCode::Overflow, "packed array overflow"))?;
        self.tag(field, 2)?;
        self.varint_raw(len as u64)?;
        self.ensure(len)?;
        for value in values {
            self.buf.extend_from_slice(&value.to_le_bytes());
        }
        Ok(())
    }

    fn packed_doubles(&mut self, field: u32, values: &[f64]) -> Result<(), OtelError> {
        for value in values {
            if !value.is_finite() {
                return Err(OtelError::new(
                    ErrorCode::Encoding,
                    "non-finite floating point value",
                ));
            }
        }
        let bits: Vec<u64> = values.iter().map(|v| v.to_bits()).collect();
        self.packed_fixed64(field, &bits)
    }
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
            if items.len() > 1024 {
                return Err(OtelError::new(ErrorCode::Encoding, "array too large"));
            }
            for item in items {
                validate_value(item, depth + 1)?;
            }
            Ok(())
        }
        Value::KvList(pairs) => {
            if pairs.len() > 1024 {
                return Err(OtelError::new(ErrorCode::Encoding, "kvlist too large"));
            }
            check_sorted_unique(pairs)?;
            Ok(())
        }
        _ => Ok(()),
    }
}

fn encode_any_value(w: &mut Writer, value: &Value) -> Result<(), OtelError> {
    match value {
        Value::String(s) => w.field_string(1, s),
        Value::Bool(b) => w.field_varint(2, u64::from(*b)),
        Value::Int(v) => w.field_int64(3, *v),
        Value::Double(v) => w.field_double(4, *v),
        Value::Array(items) => w.field_message(5, |c| {
            for item in items {
                c.field_message(1, |cc| encode_any_value(cc, item))?;
            }
            Ok(())
        }),
        Value::KvList(pairs) => w.field_message(6, |c| {
            for pair in pairs {
                c.field_message(1, |cc| encode_key_value(cc, pair))?;
            }
            Ok(())
        }),
        Value::Bytes(bytes) => w.field_bytes(7, bytes),
        Value::Empty => Ok(()),
    }
}

fn encode_key_value(w: &mut Writer, pair: &KeyValue) -> Result<(), OtelError> {
    if !pair.key.is_empty() {
        w.field_string(1, &pair.key)?;
    }
    w.field_message(2, |c| encode_any_value(c, &pair.value))
}

fn encode_resource(w: &mut Writer, resource: &Resource) -> Result<(), OtelError> {
    check_sorted_unique(&resource.attributes)?;
    for attr in &resource.attributes {
        w.field_message(1, |c| encode_key_value(c, attr))?;
    }
    if resource.dropped_attributes_count != 0 {
        w.field_varint(2, u64::from(resource.dropped_attributes_count))?;
    }
    Ok(())
}

fn encode_scope(w: &mut Writer, scope: &Scope) -> Result<(), OtelError> {
    check_sorted_unique(&scope.attributes)?;
    if !scope.name.is_empty() {
        w.field_string(1, &scope.name)?;
    }
    if let Some(version) = &scope.version {
        w.field_string(2, version)?;
    }
    for attr in &scope.attributes {
        w.field_message(3, |c| encode_key_value(c, attr))?;
    }
    if scope.dropped_attributes_count != 0 {
        w.field_varint(4, u64::from(scope.dropped_attributes_count))?;
    }
    Ok(())
}

fn encode_status(w: &mut Writer, code: StatusCode, message: Option<&str>) -> Result<(), OtelError> {
    if code == StatusCode::Unset {
        return Ok(());
    }
    if code == StatusCode::Error
        && let Some(message) = message
        && !message.is_empty()
    {
        w.field_string(2, message)?;
    }
    w.field_varint(3, u64::from(code.number()))
}

fn encode_event(w: &mut Writer, event: &Event) -> Result<(), OtelError> {
    if event.time.get() != 0 {
        w.field_fixed64(1, event.time.get())?;
    }
    if !event.name.is_empty() {
        w.field_string(2, &event.name)?;
    }
    check_sorted_unique(&event.attributes)?;
    for attr in &event.attributes {
        w.field_message(3, |c| encode_key_value(c, attr))?;
    }
    if event.dropped_attributes_count != 0 {
        w.field_varint(4, u64::from(event.dropped_attributes_count))?;
    }
    Ok(())
}

fn encode_link(w: &mut Writer, link: &Link) -> Result<(), OtelError> {
    if link.trace_id == [0u8; 16] || link.span_id == [0u8; 8] {
        return Err(OtelError::new(ErrorCode::Encoding, "zero link ID"));
    }
    w.field_bytes(1, &link.trace_id)?;
    w.field_bytes(2, &link.span_id)?;
    if let Some(state) = &link.trace_state
        && !state.is_empty()
    {
        w.field_string(3, state)?;
    }
    check_sorted_unique(&link.attributes)?;
    for attr in &link.attributes {
        w.field_message(4, |c| encode_key_value(c, attr))?;
    }
    if link.dropped_attributes_count != 0 {
        w.field_varint(5, u64::from(link.dropped_attributes_count))?;
    }
    if link.flags != 0 {
        w.field_fixed32(6, u32::from(link.flags))?;
    }
    Ok(())
}

fn encode_span(w: &mut Writer, span: &EndedSpan) -> Result<(), OtelError> {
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
    w.field_bytes(1, &span.trace_id)?;
    w.field_bytes(2, &span.span_id)?;
    if let Some(state) = &span.trace_state
        && !state.is_empty()
    {
        w.field_string(3, state)?;
    }
    if let Some(parent) = &span.parent_span_id {
        w.field_bytes(4, parent)?;
    }
    if !span.name.is_empty() {
        w.field_string(5, &span.name)?;
    }
    if span.kind != SpanKind::Unspecified {
        w.field_varint(6, u64::from(span.kind.number()))?;
    }
    if span.start_time.get() != 0 {
        w.field_fixed64(7, span.start_time.get())?;
    }
    if span.end_time.get() != 0 {
        w.field_fixed64(8, span.end_time.get())?;
    }
    check_sorted_unique(&span.attributes)?;
    for attr in &span.attributes {
        w.field_message(9, |c| encode_key_value(c, attr))?;
    }
    if span.dropped_attributes_count != 0 {
        w.field_varint(10, u64::from(span.dropped_attributes_count))?;
    }
    for event in &span.events {
        w.field_message(11, |c| encode_event(c, event))?;
    }
    if span.dropped_events_count != 0 {
        w.field_varint(12, u64::from(span.dropped_events_count))?;
    }
    for link in &span.links {
        w.field_message(13, |c| encode_link(c, link))?;
    }
    if span.dropped_links_count != 0 {
        w.field_varint(14, u64::from(span.dropped_links_count))?;
    }
    if let Some(status) = &span.status
        && status.code != StatusCode::Unset
    {
        w.field_message(15, |c| {
            encode_status(c, status.code, status.message.as_deref())
        })?;
    }
    if span.flags != 0 {
        w.field_fixed32(16, u32::from(span.flags))?;
    }
    Ok(())
}

fn encode_log(w: &mut Writer, log: &Log) -> Result<(), OtelError> {
    if log.time.get() != 0 {
        w.field_fixed64(1, log.time.get())?;
    }
    if log.severity_number != 0 {
        w.field_varint(2, u64::from(log.severity_number))?;
    }
    if !log.severity_text.is_empty() {
        w.field_string(3, &log.severity_text)?;
    }
    w.field_message(5, |c| encode_any_value(c, &log.body))?;
    check_sorted_unique(&log.attributes)?;
    for attr in &log.attributes {
        w.field_message(6, |c| encode_key_value(c, attr))?;
    }
    if log.dropped_attributes_count != 0 {
        w.field_varint(7, u64::from(log.dropped_attributes_count))?;
    }
    if log.flags != 0 {
        w.field_fixed32(8, u32::from(log.flags))?;
    }
    if let Some(trace_id) = &log.trace_id {
        if *trace_id == [0u8; 16] {
            return Err(OtelError::new(ErrorCode::Encoding, "zero log trace ID"));
        }
        w.field_bytes(9, trace_id)?;
    }
    if let Some(span_id) = &log.span_id {
        if *span_id == [0u8; 8] {
            return Err(OtelError::new(ErrorCode::Encoding, "zero log span ID"));
        }
        w.field_bytes(10, span_id)?;
    }
    if log.observed_time.get() != 0 {
        w.field_fixed64(11, log.observed_time.get())?;
    }
    Ok(())
}

fn encode_number_point(w: &mut Writer, point: &NumberPoint) -> Result<(), OtelError> {
    if point.flags != 0 {
        return Err(OtelError::new(
            ErrorCode::Encoding,
            "metric point flags must be zero",
        ));
    }
    if let Some(start) = point.start_time {
        w.field_fixed64(2, start.get())?;
    }
    if point.time.get() != 0 {
        w.field_fixed64(3, point.time.get())?;
    }
    match point.value {
        NumberValue::Double(v) => w.field_double(4, v)?,
        NumberValue::Int(v) => w.field_fixed64(6, v as u64)?,
    }
    check_sorted_unique(&point.attributes)?;
    for attr in &point.attributes {
        w.field_message(7, |c| encode_key_value(c, attr))?;
    }
    Ok(())
}

fn encode_histogram_point(w: &mut Writer, point: &HistogramPoint) -> Result<(), OtelError> {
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
    if let Some(start) = point.start_time {
        w.field_fixed64(2, start.get())?;
    }
    if point.time.get() != 0 {
        w.field_fixed64(3, point.time.get())?;
    }
    if point.count != 0 {
        w.field_fixed64(4, point.count)?;
    }
    if let Some(sum) = point.sum
        && !point.min.is_some_and(|min| min < 0.0)
    {
        w.field_double(5, sum)?;
    }
    if !point.bucket_counts.is_empty() {
        w.packed_fixed64(6, &point.bucket_counts)?;
    }
    if !point.explicit_bounds.is_empty() {
        w.packed_doubles(7, &point.explicit_bounds)?;
    }
    check_sorted_unique(&point.attributes)?;
    for attr in &point.attributes {
        w.field_message(9, |c| encode_key_value(c, attr))?;
    }
    if let Some(min) = point.min {
        w.field_double(11, min)?;
    }
    if let Some(max) = point.max {
        w.field_double(12, max)?;
    }
    Ok(())
}

fn encode_metric(w: &mut Writer, metric: &Metric) -> Result<(), OtelError> {
    if !metric.descriptor.name.is_empty() {
        w.field_string(1, &metric.descriptor.name)?;
    }
    if !metric.descriptor.description.is_empty() {
        w.field_string(2, &metric.descriptor.description)?;
    }
    if !metric.descriptor.unit.is_empty() {
        w.field_string(3, &metric.descriptor.unit)?;
    }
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
            w.field_message(5, |c| {
                for point in points {
                    c.field_message(1, |cc| encode_number_point(cc, point))?;
                }
                Ok(())
            })?;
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
            w.field_message(7, |c| {
                for point in points {
                    c.field_message(1, |cc| encode_number_point(cc, point))?;
                }
                if *temporality != 0 {
                    c.field_varint(2, u64::from(*temporality))?;
                }
                if *monotonic {
                    c.field_varint(3, 1)?;
                }
                Ok(())
            })?;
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
            w.field_message(9, |c| {
                for point in points {
                    c.field_message(1, |cc| encode_histogram_point(cc, point))?;
                }
                if *temporality != 0 {
                    c.field_varint(2, u64::from(*temporality))?;
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

fn encode_batch(w: &mut Writer, batch: &Batch) -> Result<(), OtelError> {
    if batch.item_count() == 0 {
        return Err(OtelError::new(ErrorCode::Encoding, "empty request batch"));
    }
    match batch {
        Batch::Traces { resource, scopes } => w.field_message(1, |rs| {
            rs.field_message(1, |c| encode_resource(c, resource))?;
            for scope_spans in scopes {
                rs.field_message(2, |c| encode_scope_spans(c, scope_spans))?;
            }
            Ok(())
        }),
        Batch::Logs { resource, scopes } => w.field_message(1, |rl| {
            rl.field_message(1, |c| encode_resource(c, resource))?;
            for scope_logs in scopes {
                rl.field_message(2, |c| encode_scope_logs(c, scope_logs))?;
            }
            Ok(())
        }),
        Batch::Metrics { resource, scopes } => w.field_message(1, |rm| {
            rm.field_message(1, |c| encode_resource(c, resource))?;
            for scope_metrics in scopes {
                rm.field_message(2, |c| encode_scope_metrics(c, scope_metrics))?;
            }
            Ok(())
        }),
    }
}

fn encode_scope_spans(w: &mut Writer, scope_spans: &ScopeSpans) -> Result<(), OtelError> {
    w.field_message(1, |c| encode_scope(c, &scope_spans.scope))?;
    for span in &scope_spans.spans {
        w.field_message(2, |c| encode_span(c, span))?;
    }
    Ok(())
}

fn encode_scope_logs(w: &mut Writer, scope_logs: &ScopeLogs) -> Result<(), OtelError> {
    w.field_message(1, |c| encode_scope(c, &scope_logs.scope))?;
    for log in &scope_logs.logs {
        w.field_message(2, |c| encode_log(c, log))?;
    }
    Ok(())
}

fn encode_scope_metrics(w: &mut Writer, scope_metrics: &ScopeMetrics) -> Result<(), OtelError> {
    w.field_message(1, |c| encode_scope(c, &scope_metrics.scope))?;
    for metric in &scope_metrics.metrics {
        w.field_message(2, |c| encode_metric(c, metric))?;
    }
    Ok(())
}

pub(super) fn encode(batch: &Batch, limit: usize) -> Result<Vec<u8>, OtelError> {
    let mut writer = Writer::new(limit);
    encode_batch(&mut writer, batch)?;
    Ok(writer.buf)
}
