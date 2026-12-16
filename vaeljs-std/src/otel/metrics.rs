//! Bounded normalization and validation for metric point ingress.
//!
//! The bridge splits a metric chunk into one point per queued item; this
//! module validates descriptor/label/value semantics and converts cumulative
//! histogram buckets into OTLP differences with an always-present residual.

use super::error::{ErrorCode, OtelError};
use super::model::{
    KeyValue, MetricDescriptor, MetricType, NumberValue, Scrubber, UnixNanos, Value,
    is_sensitive_key, parse_ingress_json,
};
use super::wire::response::JsonValue;

const MAX_LABELS: usize = 16;
const MAX_LABEL_KEY_BYTES: usize = 64;
const MAX_LABEL_VALUE_BYTES: usize = 256;
const MAX_DESCRIPTOR_BYTES: usize = 1024;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Validated metric point waiting to be grouped into a collection batch.
#[derive(Clone, Debug)]
pub(crate) struct RawMetricPoint {
    pub(crate) meter: String,
    pub(crate) descriptor: MetricDescriptor,
    pub(crate) timestamp: UnixNanos,
    pub(crate) start_time: Option<UnixNanos>,
    pub(crate) labels: Vec<KeyValue>,
    pub(crate) value: RawMetricValue,
}

#[derive(Clone, Debug)]
pub(crate) enum RawMetricValue {
    Number(NumberValue),
    Histogram {
        count: u64,
        sum: Option<f64>,
        min: Option<f64>,
        max: Option<f64>,
        bucket_counts: Vec<u64>,
        explicit_bounds: Vec<f64>,
    },
}

fn enc_err(message: &'static str) -> OtelError {
    OtelError::new(ErrorCode::Encoding, message)
}

struct ObjReader<'a> {
    pairs: &'a [(String, JsonValue)],
    used: Vec<bool>,
}

impl<'a> ObjReader<'a> {
    fn new(value: &'a JsonValue, message: &'static str) -> Result<Self, OtelError> {
        let pairs = value.as_object().ok_or_else(|| enc_err(message))?;
        Ok(Self {
            pairs,
            used: vec![false; pairs.len()],
        })
    }

    fn get(&mut self, key: &str) -> Result<Option<&'a JsonValue>, OtelError> {
        let mut found = None;
        let mut found_idx = None;
        for (idx, (k, v)) in self.pairs.iter().enumerate() {
            if k == key {
                if found.is_some() {
                    return Err(enc_err("duplicate structural key"));
                }
                found = Some(v);
                found_idx = Some(idx);
            }
        }
        if let Some(idx) = found_idx {
            self.used[idx] = true;
        }
        Ok(found)
    }

    fn finish(self) -> Result<(), OtelError> {
        if self.used.iter().any(|used| !used) {
            return Err(enc_err("unknown structural key"));
        }
        Ok(())
    }
}

fn parse_u64_ms(value: &JsonValue) -> Result<UnixNanos, OtelError> {
    let raw = value
        .number_raw()
        .ok_or_else(|| enc_err("invalid timestampMs"))?;
    if raw.starts_with('-') || raw.contains('.') || raw.contains('e') || raw.contains('E') {
        return Err(enc_err("invalid timestampMs"));
    }
    let ms = raw
        .parse::<u64>()
        .map_err(|_| enc_err("timestampMs overflow"))?;
    UnixNanos::from_epoch_millis(ms).ok_or_else(|| enc_err("timestampMs out of range"))
}

fn parse_f64(value: &JsonValue) -> Result<f64, OtelError> {
    let raw = value
        .number_raw()
        .ok_or_else(|| enc_err("expected finite number"))?;
    let parsed = raw.parse::<f64>().map_err(|_| enc_err("invalid number"))?;
    if !parsed.is_finite() {
        return Err(enc_err("number must be finite"));
    }
    Ok(parsed)
}

fn parse_nonnegative_int(value: &JsonValue, message: &'static str) -> Result<u64, OtelError> {
    let raw = value.number_raw().ok_or_else(|| enc_err(message))?;
    if raw.starts_with('-') || raw.contains('.') || raw.contains('e') || raw.contains('E') {
        return Err(enc_err(message));
    }
    let parsed = raw.parse::<u64>().map_err(|_| enc_err(message))?;
    if parsed > MAX_SAFE_INTEGER {
        return Err(enc_err(message));
    }
    Ok(parsed)
}

fn parse_label_value(value: &JsonValue, scrubber: &Scrubber) -> Result<String, OtelError> {
    let raw = match value {
        JsonValue::String(s) => s.clone(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Number(n) => n.clone(),
        JsonValue::Null => String::new(),
        _ => return Err(enc_err("unsupported metric label value")),
    };
    let scrubbed = scrubber.scrub(&raw);
    if scrubbed.len() > MAX_LABEL_VALUE_BYTES {
        return Err(enc_err("metric label value too long"));
    }
    Ok(scrubbed)
}

fn parse_labels(
    value: Option<&JsonValue>,
    scrubber: &Scrubber,
) -> Result<Vec<KeyValue>, OtelError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if matches!(value, JsonValue::Null) {
        return Ok(Vec::new());
    }
    let pairs = value
        .as_object()
        .ok_or_else(|| enc_err("labels must be an object"))?;
    if pairs.len() > MAX_LABELS {
        return Err(enc_err("too many metric labels"));
    }
    let mut out: Vec<KeyValue> = Vec::with_capacity(pairs.len());
    for (key, item) in pairs {
        if key.is_empty()
            || key.len() > MAX_LABEL_KEY_BYTES
            || key.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(enc_err("invalid metric label key"));
        }
        if out.iter().any(|p| p.key == *key) {
            return Err(enc_err("duplicate metric label key"));
        }
        let value = if is_sensitive_key(key) {
            Value::String("[REDACTED]".to_owned())
        } else {
            Value::String(parse_label_value(item, scrubber)?)
        };
        out.push(KeyValue {
            key: key.clone(),
            value,
        });
    }
    out.sort_by(|a, b| a.key.as_bytes().cmp(b.key.as_bytes()));
    Ok(out)
}

fn parse_numeric_value(value: &JsonValue) -> Result<NumberValue, OtelError> {
    if let Some(pairs) = value.as_object() {
        // Exact signed integral model input uses the same private tag shape as
        // attribute values.
        if pairs.len() == 2
            && let Some(tag) = pairs
                .iter()
                .find(|(k, _)| k == "$vaelOtelType")
                .and_then(|(_, v)| v.as_str())
            && tag == "int"
            && let Some(payload) = pairs.iter().find(|(k, _)| k == "value").map(|(_, v)| v)
        {
            let text = payload
                .as_str()
                .ok_or_else(|| enc_err("invalid int value tag"))?;
            let parsed = text
                .parse::<i64>()
                .map_err(|_| enc_err("invalid int value tag"))?;
            return Ok(NumberValue::Int(parsed));
        }
        return Err(enc_err("invalid metric value"));
    }
    Ok(NumberValue::Double(parse_f64(value)?))
}

fn parse_buckets(value: &JsonValue, count: u64) -> Result<(Vec<u64>, Vec<f64>), OtelError> {
    let items = value
        .as_array()
        .ok_or_else(|| enc_err("buckets must be an array"))?;
    if items.len() > 65 {
        return Err(enc_err("too many histogram buckets"));
    }
    let mut finite_bounds: Vec<f64> = Vec::new();
    let mut cumulative: Vec<u64> = Vec::new();
    let mut terminal_inf: Option<u64> = None;
    let mut previous_bound: Option<f64> = None;
    for item in items {
        let mut obj = ObjReader::new(item, "invalid histogram bucket")?;
        let bound_value = obj
            .get("bound")?
            .ok_or_else(|| enc_err("missing bucket bound"))?;
        let bucket_count_value = obj
            .get("count")?
            .ok_or_else(|| enc_err("missing bucket count"))?;
        obj.finish()?;
        let bucket_count = parse_nonnegative_int(bucket_count_value, "invalid bucket count")?;
        if bucket_count > count {
            return Err(enc_err("bucket count exceeds total"));
        }
        if let Some(text) = bound_value.as_str() {
            if text != "+Inf" {
                return Err(enc_err("invalid bucket bound string"));
            }
            if terminal_inf.is_some() {
                return Err(enc_err("duplicate +Inf bucket"));
            }
            terminal_inf = Some(bucket_count);
            if finite_bounds.len() > 64 {
                return Err(enc_err("too many histogram bounds"));
            }
            continue;
        }
        if terminal_inf.is_some() {
            return Err(enc_err("finite bound after +Inf"));
        }
        let bound = parse_f64(bound_value)?;
        if let Some(prev) = previous_bound
            && bound <= prev
        {
            return Err(enc_err("histogram bounds must increase"));
        }
        if let Some(prev_count) = cumulative.last()
            && bucket_count < *prev_count
        {
            return Err(enc_err("decreasing cumulative bucket count"));
        }
        if finite_bounds.len() >= 64 {
            return Err(enc_err("too many histogram bounds"));
        }
        previous_bound = Some(bound);
        finite_bounds.push(bound);
        cumulative.push(bucket_count);
    }
    if let Some(inf_count) = terminal_inf
        && inf_count != count
    {
        return Err(enc_err("+Inf bucket count must equal total"));
    }
    if let Some(last) = cumulative.last()
        && *last > count
    {
        return Err(enc_err("cumulative bucket count exceeds total"));
    }
    let mut bucket_counts: Vec<u64> = Vec::with_capacity(finite_bounds.len().saturating_add(1));
    let mut previous = 0u64;
    for value in cumulative {
        bucket_counts.push(value - previous);
        previous = value;
    }
    // Always append the residual, even when zero.
    bucket_counts.push(count - previous);
    if bucket_counts.iter().sum::<u64>() != count {
        return Err(enc_err("histogram bucket total mismatch"));
    }
    Ok((bucket_counts, finite_bounds))
}

/// Normalizes one metric point ingress item.
pub(crate) fn normalize_metric_point(
    text: &str,
    scrubber: &Scrubber,
) -> Result<RawMetricPoint, OtelError> {
    let root = parse_ingress_json(text)?;
    let mut root_obj = ObjReader::new(&root, "metric chunk must be an object")?;
    let timestamp = parse_u64_ms(
        root_obj
            .get("timestampMs")?
            .ok_or_else(|| enc_err("missing timestampMs"))?,
    )?;
    let points_value = root_obj
        .get("points")?
        .ok_or_else(|| enc_err("missing points"))?;
    let points = points_value
        .as_array()
        .ok_or_else(|| enc_err("points must be an array"))?;
    if points.len() != 1 {
        return Err(enc_err("metric ingress item must contain one point"));
    }
    root_obj.finish()?;
    let mut point_obj = ObjReader::new(&points[0], "metric point must be an object")?;
    let meter = point_obj
        .get("meter")?
        .and_then(|v| v.as_str())
        .ok_or_else(|| enc_err("missing metric meter"))?;
    let name = point_obj
        .get("name")?
        .and_then(|v| v.as_str())
        .ok_or_else(|| enc_err("missing metric name"))?;
    let type_text = point_obj
        .get("type")?
        .and_then(|v| v.as_str())
        .ok_or_else(|| enc_err("missing metric type"))?;
    let description = point_obj
        .get("description")?
        .map(|v| {
            v.as_str()
                .ok_or_else(|| enc_err("invalid metric description"))
        })
        .transpose()?
        .unwrap_or("");
    let unit = point_obj
        .get("unit")?
        .map(|v| v.as_str().ok_or_else(|| enc_err("invalid metric unit")))
        .transpose()?
        .unwrap_or("");
    if meter.is_empty()
        || name.is_empty()
        || meter.len() > MAX_DESCRIPTOR_BYTES
        || name.len() > MAX_DESCRIPTOR_BYTES
        || description.len() > MAX_DESCRIPTOR_BYTES
        || unit.len() > MAX_DESCRIPTOR_BYTES
    {
        return Err(enc_err("invalid metric descriptor"));
    }
    let kind = MetricType::parse(type_text).ok_or_else(|| enc_err("unsupported metric type"))?;
    let start_time = match point_obj.get("startMs")? {
        Some(JsonValue::Null) | None => None,
        Some(value) => {
            let start = parse_u64_ms(value)?;
            if start > timestamp {
                return Err(enc_err("metric clock regression"));
            }
            Some(start)
        }
    };
    let labels = parse_labels(point_obj.get("labels")?, scrubber)?;
    let value_key = point_obj.get("value")?;
    let count_key = point_obj.get("count")?;
    let sum_key = point_obj.get("sum")?;
    let min_key = point_obj.get("min")?;
    let max_key = point_obj.get("max")?;
    let buckets_key = point_obj.get("buckets")?;
    point_obj.finish()?;

    let descriptor = MetricDescriptor {
        name: scrubber.scrub(name),
        description: scrubber.scrub(description),
        unit: scrubber.scrub(unit),
        kind,
    };
    let meter = scrubber.scrub(meter);
    let labels = labels
        .into_iter()
        .map(|pair| KeyValue {
            key: pair.key,
            value: match pair.value {
                Value::String(s) => Value::String(scrubber.scrub(&s)),
                other => other,
            },
        })
        .collect();

    let value = match kind {
        MetricType::Histogram => {
            if value_key.is_some() {
                return Err(enc_err("histogram point must not carry value"));
            }
            let count = parse_nonnegative_int(
                count_key.ok_or_else(|| enc_err("missing histogram count"))?,
                "invalid histogram count",
            )?;
            let sum = match sum_key {
                Some(JsonValue::Null) | None => None,
                Some(v) => Some(parse_f64(v)?),
            };
            let min = match min_key {
                Some(JsonValue::Null) | None => None,
                Some(v) => Some(parse_f64(v)?),
            };
            let max = match max_key {
                Some(JsonValue::Null) | None => None,
                Some(v) => Some(parse_f64(v)?),
            };
            if count == 0 {
                if min.is_some() || max.is_some() {
                    return Err(enc_err("histogram extremes require positive count"));
                }
            } else {
                let Some(min_value) = min else {
                    return Err(enc_err("missing histogram min"));
                };
                let Some(max_value) = max else {
                    return Err(enc_err("missing histogram max"));
                };
                if min_value > max_value {
                    return Err(enc_err("histogram min exceeds max"));
                }
            }
            let (bucket_counts, explicit_bounds) = match buckets_key {
                Some(JsonValue::Null) | None => (vec![count], Vec::new()),
                Some(value) => parse_buckets(value, count)?,
            };
            let sum = if min.is_some_and(|m| m < 0.0) {
                None
            } else {
                sum
            };
            RawMetricValue::Histogram {
                count,
                sum,
                min,
                max,
                bucket_counts,
                explicit_bounds,
            }
        }
        MetricType::Counter
        | MetricType::UpDownCounter
        | MetricType::Gauge
        | MetricType::ObservableGauge => {
            if count_key.is_some()
                || buckets_key.is_some()
                || min_key.is_some()
                || max_key.is_some()
            {
                return Err(enc_err("numeric metric point carries histogram fields"));
            }
            let _ = sum_key;
            let value =
                parse_numeric_value(value_key.ok_or_else(|| enc_err("missing metric value"))?)?;
            if let NumberValue::Double(v) = value
                && !v.is_finite()
            {
                return Err(enc_err("non-finite metric value"));
            }
            RawMetricValue::Number(value)
        }
    };
    Ok(RawMetricPoint {
        meter,
        descriptor,
        timestamp,
        start_time: if kind.is_sum() || kind == MetricType::Histogram {
            start_time
        } else {
            None
        },
        labels,
        value,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::otel::model::Scrubber;

    fn scrubber() -> Scrubber {
        Scrubber::from_header_values(std::iter::empty())
    }

    fn chunk(point: serde_json::Value) -> String {
        serde_json::json!({"timestampMs": 1700000005000u64, "points": [point]}).to_string()
    }

    fn histogram_point(extra: serde_json::Value) -> String {
        let mut point = serde_json::json!({
            "meter": "m",
            "name": "h",
            "type": "histogram",
            "startMs": 1700000000000u64,
            "labels": {},
            "count": 3,
            "sum": 12.0,
            "min": 1.0,
            "max": 8.0,
        });
        let obj = point.as_object_mut().unwrap();
        for (k, v) in extra.as_object().unwrap() {
            obj.insert(k.clone(), v.clone());
        }
        chunk(point)
    }

    #[test]
    fn histogram_spec_example_and_residual_always_appended() {
        let text = histogram_point(serde_json::json!({
            "buckets": [
                {"bound": 1.0, "count": 1},
                {"bound": 5.0, "count": 2}
            ]
        }));
        let point = normalize_metric_point(&text, &scrubber()).unwrap();
        let RawMetricValue::Histogram {
            count,
            sum,
            min,
            max,
            bucket_counts,
            explicit_bounds,
        } = point.value
        else {
            panic!("expected histogram");
        };
        assert_eq!(count, 3);
        assert_eq!(sum, Some(12.0));
        assert_eq!(min, Some(1.0));
        assert_eq!(max, Some(8.0));
        assert_eq!(bucket_counts, vec![1, 1, 1]);
        assert_eq!(explicit_bounds, vec![1.0, 5.0]);

        let text = histogram_point(serde_json::json!({
            "count": 2,
            "buckets": [{"bound": 1.0, "count": 2}]
        }));
        let point = normalize_metric_point(&text, &scrubber()).unwrap();
        let RawMetricValue::Histogram {
            bucket_counts,
            explicit_bounds,
            ..
        } = point.value
        else {
            panic!("expected histogram");
        };
        assert_eq!(bucket_counts, vec![2, 0]);
        assert_eq!(explicit_bounds, vec![1.0]);

        let text = histogram_point(serde_json::json!({"count": 2, "buckets": []}));
        let point = normalize_metric_point(&text, &scrubber()).unwrap();
        let RawMetricValue::Histogram {
            bucket_counts,
            explicit_bounds,
            ..
        } = point.value
        else {
            panic!("expected histogram");
        };
        assert_eq!(bucket_counts, vec![2]);
        assert!(explicit_bounds.is_empty());
    }

    #[test]
    fn histogram_inf_bound_checked_then_stripped_and_negative_sum_omitted() {
        let text = histogram_point(serde_json::json!({
            "buckets": [
                {"bound": 1.0, "count": 1},
                {"bound": 5.0, "count": 2},
                {"bound": "+Inf", "count": 3}
            ]
        }));
        let point = normalize_metric_point(&text, &scrubber()).unwrap();
        let RawMetricValue::Histogram {
            bucket_counts,
            explicit_bounds,
            ..
        } = point.value
        else {
            panic!("expected histogram");
        };
        assert_eq!(bucket_counts, vec![1, 1, 1]);
        assert_eq!(explicit_bounds, vec![1.0, 5.0]);

        let text = histogram_point(serde_json::json!({
            "buckets": [
                {"bound": 1.0, "count": 1},
                {"bound": "+Inf", "count": 2}
            ]
        }));
        assert!(normalize_metric_point(&text, &scrubber()).is_err());

        let text = histogram_point(serde_json::json!({
            "labels": {"token": "secret", "url": "https://u:p@example.test/p?token=c"},
            "min": -3.0,
            "max": -1.0,
            "sum": -4.0,
            "buckets": [],
            "count": 1
        }));
        let point = normalize_metric_point(&text, &scrubber()).unwrap();
        assert_eq!(point.labels[0].key, "token");
        assert_eq!(
            point.labels[0].value,
            Value::String("[REDACTED]".to_owned())
        );
        assert_eq!(point.labels[1].key, "url");
        assert_eq!(
            point.labels[1].value,
            Value::String("https://[REDACTED]@example.test/p?token=[REDACTED]".to_owned())
        );
        let RawMetricValue::Histogram { sum, .. } = point.value else {
            panic!("expected histogram");
        };
        assert_eq!(sum, None);
    }

    #[test]
    fn histogram_rejects_bad_bounds_and_counts() {
        for buckets in [
            serde_json::json!([{"bound": 1.0, "count": 2}, {"bound": 5.0, "count": 1}]),
            serde_json::json!([{"bound": 5.0, "count": 1}, {"bound": 1.0, "count": 1}]),
            serde_json::json!([{"bound": 1.0, "count": 4}]),
            serde_json::json!([{"bound": 1.0, "count": -1}]),
            serde_json::json!([{"bound": 1.0, "count": 1}, {"bound": 5.0, "count": 2}, {"bound": 6.0, "count": 4}]),
        ] {
            let text = histogram_point(serde_json::json!({"buckets": buckets}));
            assert!(normalize_metric_point(&text, &scrubber()).is_err());
        }
        let text =
            histogram_point(serde_json::json!({"count": 0, "min": 1.0, "max": 2.0, "buckets": []}));
        assert!(normalize_metric_point(&text, &scrubber()).is_err());
        let text = histogram_point(serde_json::json!({"count": 3, "min": null}));
        assert!(normalize_metric_point(&text, &scrubber()).is_err());
    }

    #[test]
    fn metric_numeric_values_and_clock_regression() {
        let text = chunk(serde_json::json!({
            "meter": "m",
            "name": "g",
            "type": "gauge",
            "labels": {"b": "2", "a": "1"},
            "value": 0.0
        }));
        let point = normalize_metric_point(&text, &scrubber()).unwrap();
        assert_eq!(point.descriptor.kind, MetricType::Gauge);
        assert_eq!(point.start_time, None);
        assert_eq!(point.labels[0].key, "a");
        assert_eq!(point.labels[1].key, "b");
        assert!(matches!(
            point.value,
            RawMetricValue::Number(NumberValue::Double(v)) if v == 0.0
        ));

        let text = chunk(serde_json::json!({
            "meter": "m",
            "name": "g",
            "type": "gauge",
            "startMs": 1700000006000u64,
            "value": 1.0
        }));
        assert!(normalize_metric_point(&text, &scrubber()).is_err());

        let text = chunk(serde_json::json!({
            "meter": "m",
            "name": "g",
            "type": "gauge",
            "startMs": 1700000000000u64,
            "labels": {"s": "line\nbreak"},
            "value": 1.0
        }));
        // Labels with controls are accepted only through sanitization checks:
        // value controls are scrubbed/kept as strings by design; key controls
        // are rejected.
        assert!(normalize_metric_point(&text, &scrubber()).is_ok());
    }
}
