#[path = "otel/collector.rs"]
mod collector;
#[path = "otel/wire_reader.rs"]
mod wire_reader;

use std::io::Read;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use serde_json::{Value, json};
use vaeljs_std::otel::config::Protocol;
use vaeljs_std::otel::model::{
    Batch, EndedSpan, Event, HistogramPoint, KeyValue, Log, Metric, MetricData, MetricDescriptor,
    MetricType, NumberPoint, NumberValue, Resource, Scope, ScopeLogs, ScopeMetrics, ScopeSpans,
    SpanKind, Status, StatusCode, UnixNanos, Value as AttrValue,
};
use vaeljs_std::otel::wire::{decode_success, encode};
use vaeljs_std::otel::{
    Admission, Completion, ControlKind, DropReason, DropReason as Reason, ErrorCode, ExporterState,
    ExporterTable, OtelError, Poll,
};

use collector::{MockCollector, ResponseSpec};

fn decode_hex(text: &str) -> Vec<u8> {
    let trimmed = text.trim();
    assert!(trimmed.len().is_multiple_of(2));
    let bytes = trimmed.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = (pair[0] as char).to_digit(16).expect("hex") as u8;
        let lo = (pair[1] as char).to_digit(16).expect("hex") as u8;
        out.push((hi << 4) | lo);
    }
    out
}

fn kv(key: &str, value: AttrValue) -> KeyValue {
    KeyValue {
        key: key.to_owned(),
        value,
    }
}

fn resource_attrs() -> Vec<KeyValue> {
    vec![
        kv("service.name", AttrValue::String("checkout".to_owned())),
        kv("service.version", AttrValue::String("1.2.3".to_owned())),
        kv("telemetry.sdk.name", AttrValue::String("vaeljs".to_owned())),
    ]
}

fn fixture_traces_batch() -> Batch {
    let res = Resource {
        attributes: resource_attrs(),
        dropped_attributes_count: 0,
    };
    let span1 = EndedSpan {
        trace_id: decode_hex("0102030405060708090a0b0c0d0e0f10")
            .try_into()
            .unwrap(),
        span_id: decode_hex("1112131415161718").try_into().unwrap(),
        trace_state: Some("vendor=value,other=x".to_owned()),
        parent_span_id: Some(decode_hex("2122232425262728").try_into().unwrap()),
        name: "cart.check".to_owned(),
        kind: SpanKind::Client,
        start_time: UnixNanos(1_700_000_000_123_000_000),
        end_time: UnixNanos(1_700_000_000_456_000_000),
        attributes: vec![
            kv("bool.false", AttrValue::Bool(false)),
            kv("bytes.val", AttrValue::Bytes(vec![0, 1, 2, 255])),
            kv("empty.str", AttrValue::String(String::new())),
            kv("int.neg", AttrValue::Int(-1)),
            kv("int.pos", AttrValue::Int(42)),
            kv(
                "kv.list",
                AttrValue::KvList(vec![
                    kv("a", AttrValue::String("x".to_owned())),
                    kv("b", AttrValue::Double(1.5)),
                ]),
            ),
            kv(
                "nested.array",
                AttrValue::Array(vec![
                    AttrValue::String("s".to_owned()),
                    AttrValue::Int(7),
                    AttrValue::Double(0.0),
                    AttrValue::Empty,
                    AttrValue::Bool(true),
                ]),
            ),
            kv("zero.double", AttrValue::Double(0.0)),
        ],
        dropped_attributes_count: 2,
        events: vec![Event {
            time: UnixNanos(1_700_000_000_200_000_000),
            name: "exception".to_owned(),
            attributes: vec![
                kv("exception.message", AttrValue::String("boom".to_owned())),
                kv("exception.type", AttrValue::String("Error".to_owned())),
            ],
            dropped_attributes_count: 1,
        }],
        dropped_events_count: 3,
        links: Vec::new(),
        dropped_links_count: 0,
        status: Some(Status {
            code: StatusCode::Error,
            message: Some("boom".to_owned()),
        }),
        flags: 1,
        scope: Scope {
            name: "vael:trace".to_owned(),
            version: None,
            attributes: Vec::new(),
            dropped_attributes_count: 0,
        },
    };
    let span2 = EndedSpan {
        trace_id: decode_hex("0a0b0c0d0e0f10111213141516171819")
            .try_into()
            .unwrap(),
        span_id: decode_hex("3132333435363738").try_into().unwrap(),
        trace_state: None,
        parent_span_id: None,
        name: "root".to_owned(),
        kind: SpanKind::Internal,
        start_time: UnixNanos(1_700_000_000_001_000_000),
        end_time: UnixNanos(1_700_000_000_006_000_000),
        attributes: Vec::new(),
        dropped_attributes_count: 0,
        events: Vec::new(),
        dropped_events_count: 0,
        links: Vec::new(),
        dropped_links_count: 0,
        status: Some(Status {
            code: StatusCode::Ok,
            message: None,
        }),
        flags: 0,
        scope: Scope {
            name: "worker".to_owned(),
            version: Some("2.0.0".to_owned()),
            attributes: vec![kv("scope.attr", AttrValue::String("v".to_owned()))],
            dropped_attributes_count: 1,
        },
    };
    Batch::Traces {
        resource: res,
        scopes: vec![
            ScopeSpans {
                scope: Scope {
                    name: "vael:trace".to_owned(),
                    version: None,
                    attributes: Vec::new(),
                    dropped_attributes_count: 0,
                },
                spans: vec![span1],
            },
            ScopeSpans {
                scope: Scope {
                    name: "worker".to_owned(),
                    version: Some("2.0.0".to_owned()),
                    attributes: vec![kv("scope.attr", AttrValue::String("v".to_owned()))],
                    dropped_attributes_count: 1,
                },
                spans: vec![span2],
            },
        ],
    }
}

fn fixture_logs_batch() -> Batch {
    let res = Resource {
        attributes: resource_attrs(),
        dropped_attributes_count: 0,
    };
    let log1 = Log {
        time: UnixNanos(1_700_000_000_123_000_000),
        observed_time: UnixNanos(1_700_000_000_123_000_000),
        severity_number: 9,
        severity_text: "INFO".to_owned(),
        body: AttrValue::String("cart checked".to_owned()),
        attributes: vec![
            kv("bool.flag", AttrValue::Bool(true)),
            kv("num.int", AttrValue::Int(2)),
            kv("vael.target", AttrValue::String("checkout.cart".to_owned())),
        ],
        dropped_attributes_count: 1,
        flags: 1,
        trace_id: Some(
            decode_hex("0102030405060708090a0b0c0d0e0f10")
                .try_into()
                .unwrap(),
        ),
        span_id: Some(decode_hex("1112131415161718").try_into().unwrap()),
    };
    let log2 = Log {
        time: UnixNanos(1_700_000_000_200_000_000),
        observed_time: UnixNanos(1_700_000_000_200_000_000),
        severity_number: 13,
        severity_text: "WARN".to_owned(),
        body: AttrValue::String(String::new()),
        attributes: Vec::new(),
        dropped_attributes_count: 0,
        flags: 0,
        trace_id: None,
        span_id: None,
    };
    let log3 = Log {
        time: UnixNanos(1_700_000_000_300_000_000),
        observed_time: UnixNanos(1_700_000_000_300_000_000),
        severity_number: 17,
        severity_text: "ERROR".to_owned(),
        body: AttrValue::String("failed: token=[REDACTED]".to_owned()),
        attributes: vec![kv(
            "exception.type",
            AttrValue::String("TypeError".to_owned()),
        )],
        dropped_attributes_count: 0,
        flags: 0,
        trace_id: None,
        span_id: None,
    };
    Batch::Logs {
        resource: res,
        scopes: vec![
            ScopeLogs {
                scope: Scope {
                    name: "checkout.cart".to_owned(),
                    version: None,
                    attributes: Vec::new(),
                    dropped_attributes_count: 0,
                },
                logs: vec![log1, log2],
            },
            ScopeLogs {
                scope: Scope {
                    name: "vael:log".to_owned(),
                    version: None,
                    attributes: Vec::new(),
                    dropped_attributes_count: 0,
                },
                logs: vec![log3],
            },
        ],
    }
}

fn fixture_metrics_batch() -> Batch {
    let res = Resource {
        attributes: resource_attrs(),
        dropped_attributes_count: 0,
    };
    let pub_ms = UnixNanos(1_700_000_000_000_000_000);
    let metric1 = Metric {
        descriptor: MetricDescriptor {
            name: "carts_checked".to_owned(),
            description: "Carts checked".to_owned(),
            unit: "1".to_owned(),
            kind: MetricType::Counter,
        },
        data: MetricData::Sum {
            points: vec![
                NumberPoint {
                    start_time: Some(pub_ms),
                    time: UnixNanos(1_700_000_005_000_000_000),
                    value: NumberValue::Double(5.0),
                    attributes: vec![kv("result", AttrValue::String("ok".to_owned()))],
                    flags: 0,
                },
                NumberPoint {
                    start_time: Some(pub_ms),
                    time: UnixNanos(1_700_000_010_000_000_000),
                    value: NumberValue::Double(9.0),
                    attributes: vec![kv("result", AttrValue::String("ok".to_owned()))],
                    flags: 0,
                },
            ],
            temporality: 2,
            monotonic: true,
        },
    };
    let metric2 = Metric {
        descriptor: MetricDescriptor {
            name: "queue_depth".to_owned(),
            description: String::new(),
            unit: String::new(),
            kind: MetricType::UpDownCounter,
        },
        data: MetricData::Sum {
            points: vec![NumberPoint {
                start_time: Some(pub_ms),
                time: UnixNanos(1_700_000_005_000_000_000),
                value: NumberValue::Double(-2.0),
                attributes: Vec::new(),
                flags: 0,
            }],
            temporality: 2,
            monotonic: false,
        },
    };
    let metric3 = Metric {
        descriptor: MetricDescriptor {
            name: "cpu_temp".to_owned(),
            description: String::new(),
            unit: "C".to_owned(),
            kind: MetricType::Gauge,
        },
        data: MetricData::Gauge(vec![NumberPoint {
            start_time: None,
            time: UnixNanos(1_700_000_005_000_000_000),
            value: NumberValue::Double(0.0),
            attributes: vec![kv("host", AttrValue::String("a".to_owned()))],
            flags: 0,
        }]),
    };
    let metric4 = Metric {
        descriptor: MetricDescriptor {
            name: "req_latency".to_owned(),
            description: "Latency".to_owned(),
            unit: "s".to_owned(),
            kind: MetricType::Histogram,
        },
        data: MetricData::Histogram {
            points: vec![
                HistogramPoint {
                    start_time: Some(pub_ms),
                    time: UnixNanos(1_700_000_005_000_000_000),
                    count: 3,
                    sum: Some(12.0),
                    bucket_counts: vec![1, 1, 1],
                    explicit_bounds: vec![1.0, 5.0],
                    attributes: vec![kv("route", AttrValue::String("/x".to_owned()))],
                    flags: 0,
                    min: Some(1.0),
                    max: Some(8.0),
                },
                HistogramPoint {
                    start_time: Some(pub_ms),
                    time: UnixNanos(1_700_000_010_000_000_000),
                    count: 0,
                    sum: Some(0.0),
                    bucket_counts: vec![0, 0, 0],
                    explicit_bounds: vec![1.0, 5.0],
                    attributes: vec![kv("route", AttrValue::String("/empty".to_owned()))],
                    flags: 0,
                    min: None,
                    max: None,
                },
            ],
            temporality: 2,
        },
    };
    let metric5 = Metric {
        descriptor: MetricDescriptor {
            name: "temp_delta".to_owned(),
            description: String::new(),
            unit: "C".to_owned(),
            kind: MetricType::Histogram,
        },
        data: MetricData::Histogram {
            points: vec![HistogramPoint {
                start_time: Some(pub_ms),
                time: UnixNanos(1_700_000_005_000_000_000),
                count: 1,
                sum: Some(-2.0),
                bucket_counts: vec![1],
                explicit_bounds: Vec::new(),
                attributes: Vec::new(),
                flags: 0,
                min: Some(-3.0),
                max: Some(-1.0),
            }],
            temporality: 2,
        },
    };
    let metric6 = Metric {
        descriptor: MetricDescriptor {
            name: "worker_jobs".to_owned(),
            description: String::new(),
            unit: String::new(),
            kind: MetricType::Gauge,
        },
        data: MetricData::Gauge(vec![NumberPoint {
            start_time: None,
            time: UnixNanos(1_700_000_005_000_000_000),
            value: NumberValue::Double(3.0),
            attributes: vec![kv("__overflow", AttrValue::String("true".to_owned()))],
            flags: 0,
        }]),
    };
    Batch::Metrics {
        resource: res,
        scopes: vec![
            ScopeMetrics {
                scope: Scope {
                    name: "checkout".to_owned(),
                    version: None,
                    attributes: Vec::new(),
                    dropped_attributes_count: 0,
                },
                metrics: vec![metric1, metric2, metric3, metric4, metric5],
            },
            ScopeMetrics {
                scope: Scope {
                    name: "worker".to_owned(),
                    version: None,
                    attributes: Vec::new(),
                    dropped_attributes_count: 0,
                },
                metrics: vec![metric6],
            },
        ],
    }
}

#[test]
fn golden_fixtures_match_both_encoders_and_independent_reader() {
    let limit = 4 * 1024 * 1024;
    for (name, batch, proto, json_fixture, decode) in [
        (
            "traces",
            fixture_traces_batch(),
            include_str!("otel/fixtures/traces.hex"),
            include_str!("otel/fixtures/traces.json"),
            wire_reader::decode_traces as fn(&[u8]) -> Result<Value, String>,
        ),
        (
            "logs",
            fixture_logs_batch(),
            include_str!("otel/fixtures/logs.hex"),
            include_str!("otel/fixtures/logs.json"),
            wire_reader::decode_logs as fn(&[u8]) -> Result<Value, String>,
        ),
        (
            "metrics",
            fixture_metrics_batch(),
            include_str!("otel/fixtures/metrics.hex"),
            include_str!("otel/fixtures/metrics.json"),
            wire_reader::decode_metrics as fn(&[u8]) -> Result<Value, String>,
        ),
    ] {
        let fixture_bytes = decode_hex(proto);
        let fixture_json: Value = serde_json::from_str(json_fixture).expect("fixture json");
        let proto_bytes = encode(&batch, Protocol::Protobuf, limit).expect("encode proto");
        assert_eq!(
            proto_bytes, fixture_bytes,
            "{name} protobuf bytes differ from independent fixture"
        );
        let json_bytes = encode(&batch, Protocol::Json, limit).expect("encode json");
        let encoded_json: Value = serde_json::from_slice(&json_bytes).expect("encoded json");
        assert_eq!(
            encoded_json, fixture_json,
            "{name} JSON semantics differ from fixture"
        );
        assert_eq!(
            decode(&fixture_bytes).expect("independent decode"),
            fixture_json,
            "{name} independent protobuf decode differs"
        );
        assert_eq!(
            decode(&proto_bytes).expect("independent decode own"),
            fixture_json,
            "{name} independent decode of encoder output differs"
        );
        // Basic JSON deviation checks independent of exact formatting.
        let text = String::from_utf8(json_bytes).unwrap();
        assert!(!text.contains("trace_id"));
        assert!(!text.contains("time_unix_nano"));
    }
}

fn local_options(base: &str, protocol: &str, compression: &str, extra: Value) -> String {
    let mut obj = json!({
        "endpoint": base,
        "allowLoopback": true,
        "allowInsecureLoopback": true,
        "protocol": protocol,
        "compression": compression,
        "timeoutMs": 2000,
    });
    if let (Some(target), Some(source)) = (obj.as_object_mut(), extra.as_object()) {
        for (k, v) in source {
            target.insert(k.clone(), v.clone());
        }
    }
    obj.to_string()
}

fn prepare_local(
    table: &ExporterTable,
    base: &str,
    protocol: &str,
    compression: &str,
    extra: Value,
) -> u64 {
    let prepared = table
        .prepare(&local_options(base, protocol, compression, extra), |_| None)
        .expect("prepare local");
    assert!(prepared.enabled);
    table.activate(prepared.id).expect("activate local");
    prepared.id
}

fn poll_ready(table: &ExporterTable, ticket: vaeljs_std::otel::Ticket) -> Completion {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match table.poll(ticket) {
            Poll::Ready(completion) => return completion,
            Poll::Pending => {
                assert!(Instant::now() < deadline, "poll timed out");
                std::thread::yield_now();
            }
            Poll::Consumed => panic!("ticket was already consumed"),
        }
    }
}

fn wait_for_state(
    table: &ExporterTable,
    id: u64,
    state: ExporterState,
    timeout: Duration,
) -> vaeljs_std::otel::Stats {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(stats) = table.stats(id)
            && stats.state == state
        {
            return stats;
        }
        assert!(Instant::now() < deadline, "state wait timed out");
        std::thread::yield_now();
    }
}

fn log_json(message: &str) -> String {
    json!({
        "timestampMs": 1_700_000_000_123u64,
        "level": "info",
        "target": "checkout.cart",
        "logger": "checkout.cart",
        "message": message,
        "fields": {"user": "ada"},
    })
    .to_string()
}

fn trace_json() -> String {
    json!({
        "name": "cart.check",
        "kind": "client",
        "traceId": "0102030405060708090a0b0c0d0e0f10",
        "spanId": "1112131415161718",
        "parentSpanId": "2122232425262728",
        "traceFlags": 1,
        "tracestate": "vendor=value",
        "status": {"code": "ok"},
        "attributes": {"result": "ok"},
        "events": [],
        "startMs": 1_700_000_000_123u64,
        "endMs": 1_700_000_000_456u64,
    })
    .to_string()
}

fn metrics_json() -> String {
    json!({
        "timestampMs": 1_700_000_005_000u64,
        "points": [
            {
                "meter": "checkout",
                "name": "carts_checked",
                "type": "counter",
                "description": "Carts checked",
                "unit": "1",
                "startMs": 1_700_000_000_000u64,
                "labels": {"result": "ok"},
                "value": 5.0,
            },
            {
                "meter": "checkout",
                "name": "req_latency",
                "type": "histogram",
                "description": "Latency",
                "unit": "s",
                "startMs": 1_700_000_000_000u64,
                "labels": {"route": "/x"},
                "count": 3,
                "sum": 12.0,
                "min": 1.0,
                "max": 8.0,
                "buckets": [
                    {"bound": 1.0, "count": 1},
                    {"bound": 5.0, "count": 2},
                    {"bound": "+Inf", "count": 3}
                ],
            }
        ]
    })
    .to_string()
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut decoder = GzDecoder::new(bytes);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).expect("gzip decode");
    out
}

struct StallGuard(collector::Stall);

impl StallGuard {
    fn release(&self) {
        self.0.release();
    }
}

impl Drop for StallGuard {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[test]
fn protobuf_gzip_end_to_end_flush_and_shutdown() {
    let collector = MockCollector::start(vec![
        ResponseSpec::protobuf_ok(),
        ResponseSpec::protobuf_ok(),
        ResponseSpec::protobuf_ok(),
        ResponseSpec::protobuf_ok(),
    ]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "gzip",
        json!({"serviceName": "checkout-svc"}),
    );
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json("cart checked"),
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Traces,
                &trace_json(),
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    let collect = table.begin(id, ControlKind::Collect, 5000).unwrap();
    let admission = table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Metrics,
            &metrics_json(),
            Some(collect),
        )
        .unwrap();
    assert_eq!(admission, Admission::Accepted);
    table.seal(collect).unwrap();

    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result, Ok(()));
    assert_eq!(completion.stats.logs.sent, 1);
    assert_eq!(completion.stats.traces.sent, 1);
    assert_eq!(completion.stats.metrics.sent, 2);

    let requests = collector.wait_for_requests(3, Duration::from_secs(3));
    assert_eq!(requests.len(), 3);
    let mut paths: Vec<String> = requests.iter().map(|r| r.target.clone()).collect();
    paths.sort();
    assert_eq!(paths, vec!["/v1/logs", "/v1/metrics", "/v1/traces"]);

    let mut logs_body = None;
    let mut traces_body = None;
    let mut metrics_body = None;
    for req in &requests {
        assert_eq!(req.method, "POST");
        assert_eq!(req.header("content-type"), Some("application/x-protobuf"));
        assert_eq!(req.header("accept"), Some("application/x-protobuf"));
        assert_eq!(req.header("accept-encoding"), Some("identity"));
        assert_eq!(req.header("content-encoding"), Some("gzip"));
        assert!(
            req.header("user-agent")
                .unwrap()
                .starts_with("vaeljs-otlp/")
        );
        assert_eq!(
            req.header("content-length")
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            req.body.len()
        );
        let raw = gunzip(&req.body);
        match req.target.as_str() {
            "/v1/logs" => logs_body = Some(raw),
            "/v1/traces" => traces_body = Some(raw),
            "/v1/metrics" => metrics_body = Some(raw),
            other => panic!("unexpected path {other}"),
        }
    }
    let logs = wire_reader::decode_logs(&logs_body.unwrap()).unwrap();
    let log_entries = logs["resourceLogs"][0]["scopeLogs"][0]["logRecords"]
        .as_array()
        .unwrap();
    assert_eq!(log_entries[0]["severityText"], "INFO");
    assert_eq!(log_entries[0]["body"]["stringValue"], "cart checked");
    let resource_attrs = logs["resourceLogs"][0]["resource"]["attributes"]
        .as_array()
        .unwrap();
    let service_name = resource_attrs
        .iter()
        .find(|a| a["key"] == "service.name")
        .unwrap();
    assert_eq!(service_name["value"]["stringValue"], "checkout-svc");
    let traces = wire_reader::decode_traces(&traces_body.unwrap()).unwrap();
    assert_eq!(
        traces["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["name"],
        "cart.check"
    );
    let metrics = wire_reader::decode_metrics(&metrics_body.unwrap()).unwrap();
    let metric_list = metrics["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
        .as_array()
        .unwrap();
    assert_eq!(metric_list[0]["name"], "carts_checked");
    assert_eq!(metric_list[0]["sum"]["isMonotonic"], true);
    assert_eq!(
        metric_list[1]["histogram"]["dataPoints"][0]["bucketCounts"],
        json!(["1", "1", "1"])
    );
    assert_eq!(
        metric_list[1]["histogram"]["dataPoints"][0]["explicitBounds"],
        json!([1.0, 5.0])
    );

    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    let done = poll_ready(&table, shutdown);
    assert_eq!(done.result, Ok(()));
    assert_eq!(done.stats.state, ExporterState::Closed);
}

#[test]
fn json_none_end_to_end() {
    let collector = MockCollector::start(vec![ResponseSpec::json_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/json",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("json log"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result, Ok(()));
    let requests = collector.wait_for_requests(1, Duration::from_secs(2));
    let req = &requests[0];
    assert_eq!(req.target, "/v1/logs");
    assert_eq!(req.header("content-type"), Some("application/json"));
    assert_eq!(req.header("accept"), Some("application/json"));
    assert_eq!(req.header("content-encoding"), None);
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(
        body["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0]["body"]["stringValue"],
        "json log"
    );
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn retry_after_and_identical_body() {
    let collector = MockCollector::start(vec![
        ResponseSpec::new(503, "Service Unavailable", &[("Retry-After", "0")], &[]),
        ResponseSpec::protobuf_ok(),
    ]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("retry"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result, Ok(()));
    assert_eq!(completion.stats.logs.retries, 1);
    assert_eq!(completion.stats.logs.sent, 1);
    let requests = collector.wait_for_requests(2, Duration::from_secs(3));
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].target, requests[1].target);
    assert_eq!(requests[0].body, requests[1].body);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn redirect_not_followed_and_no_second_target_hit() {
    let target = MockCollector::start(vec![]);
    let redirect = MockCollector::start(vec![ResponseSpec::new(
        307,
        "Temporary Redirect",
        &[("Location", target.endpoint_signal("logs").as_str())],
        &[],
    )]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &redirect.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("redirect"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    let err = completion.result.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Http);
    assert_eq!(err.status(), Some(307));
    assert_eq!(redirect.request_count(), 1);
    assert_eq!(target.request_count(), 0);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn partial_success_and_canary_absence() {
    // ExportLogsServiceResponse partialSuccess: field1 { field1 rejected=1,
    // field2 errorMessage = "CANARY_SECRET" }.
    let mut inner = vec![0x08, 0x01, 0x12, 0x0d];
    inner.extend_from_slice(b"CANARY_SECRET");
    let mut body = vec![0x0a, inner.len() as u8];
    body.extend_from_slice(&inner);
    let collector = MockCollector::start(vec![ResponseSpec::new(
        200,
        "OK",
        &[("Content-Type", "application/x-protobuf")],
        &body,
    )]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("partial"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    let rendered = format!("{completion:?}");
    let err = completion.result.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Partial);
    assert_eq!(err.signal(), Some(vaeljs_std::otel::model::Signal::Logs));
    assert_eq!(err.rejected(), Some(1));
    assert_eq!(completion.stats.logs.rejected, 1);
    assert_eq!(completion.stats.logs.sent, 0);
    assert!(!format!("{rendered} {err:?} {err}").contains("CANARY_SECRET"));
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

fn response_scenario(
    response: ResponseSpec,
    body_text: &str,
    expect_ok: bool,
    expect_code: ErrorCode,
) {
    let collector = MockCollector::start(vec![response]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json(body_text),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    if expect_ok {
        assert_eq!(completion.result, Ok(()), "expected success");
    } else {
        let err = completion.result.unwrap_err();
        assert_eq!(err.code(), expect_code, "unexpected error code {err:?}");
        assert!(!format!("{err:?} {err}").contains("CANARY_RESPONSE"));
    }
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn response_validation_scenarios() {
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[("Content-Type", "text/html")],
            b"<html>CANARY_RESPONSE</html>",
        ),
        "html",
        false,
        ErrorCode::Response,
    );
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[
                ("Content-Type", "application/x-protobuf"),
                ("Content-Encoding", "gzip"),
            ],
            &[],
        ),
        "content-encoding",
        false,
        ErrorCode::Response,
    );
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[
                ("Content-Type", "application/x-protobuf"),
                ("Content-Length", "10"),
            ],
            b"\x00CANARY_RESPONSE",
        ),
        "truncated",
        false,
        ErrorCode::Response,
    );
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[("Content-Type", "application/x-protobuf")],
            b"\x80",
        ),
        "malformed-varint",
        false,
        ErrorCode::Response,
    );
    // rejected count 5 > sent count 1
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[("Content-Type", "application/x-protobuf")],
            &[0x0a, 0x02, 0x08, 0x05],
        ),
        "excessive-count",
        false,
        ErrorCode::Response,
    );
    // negative rejected int64 -1
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[("Content-Type", "application/x-protobuf")],
            &[
                0x0a, 0x0b, 0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
            ],
        ),
        "negative-count",
        false,
        ErrorCode::Response,
    );
    // duplicate partialSuccess outer field
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[("Content-Type", "application/x-protobuf")],
            &[0x0a, 0x00, 0x0a, 0x00],
        ),
        "duplicate-field",
        false,
        ErrorCode::Response,
    );
    // JSON wrong type
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[("Content-Type", "application/json")],
            b"{\"partialSuccess\":{\"rejectedLogRecords\":true}}",
        ),
        "json-wrong-type",
        false,
        ErrorCode::Response,
    );
    // JSON duplicate known key
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[("Content-Type", "application/json")],
            b"{\"partialSuccess\":{},\"partialSuccess\":{}}",
        ),
        "json-duplicate",
        false,
        ErrorCode::Response,
    );
    // JSON excessive count
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[("Content-Type", "application/json")],
            b"{\"partialSuccess\":{\"rejectedLogRecords\":\"5\"}}",
        ),
        "json-excessive",
        false,
        ErrorCode::Response,
    );
    // JSON empty string body is not an ACK
    response_scenario(
        ResponseSpec::new(200, "OK", &[("Content-Type", "application/json")], b"\"\""),
        "json-string",
        false,
        ErrorCode::Response,
    );
}

#[test]
fn response_accepts_empty_protobuf_without_content_type_and_json_objects() {
    let collector = MockCollector::start(vec![ResponseSpec::new(200, "OK", &[], &[])]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("empty ack"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    assert_eq!(poll_ready(&table, flush).result, Ok(()));
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());

    let collector = MockCollector::start(vec![ResponseSpec::json_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/json",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("json ack"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    assert_eq!(poll_ready(&table, flush).result, Ok(()));
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn decode_success_warning_message_is_not_retained() {
    let message = b"warn_msg_xyz1";
    let mut body = vec![0x0a, (message.len() + 2) as u8, 0x12, message.len() as u8];
    body.extend_from_slice(message);
    let decoded = decode_success(
        vaeljs_std::otel::model::Signal::Logs,
        Protocol::Protobuf,
        &body,
        2,
    )
    .unwrap();
    assert_eq!(decoded.accepted, 2);
    assert!(decoded.warnings);
}

#[test]
fn disabled_preparation_is_inert_and_skips_env_reads() {
    let table = ExporterTable::new();
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let calls_ref = std::rc::Rc::clone(&calls);
    let prepared = table
        .prepare(r#"{"disabled":true,"endpoint":"not a url"}"#, move |key| {
            calls_ref.borrow_mut().push(key.to_owned());
            None
        })
        .unwrap();
    assert!(!prepared.enabled);
    assert_eq!(prepared.id, 0);
    assert!(calls.borrow().is_empty());
    table.activate(0).unwrap();
    let ticket = table.begin(0, ControlKind::Flush, 100).unwrap();
    table.seal(ticket).unwrap();
    match table.poll(ticket) {
        Poll::Ready(completion) => assert_eq!(completion.result, Ok(())),
        other => panic!("unexpected poll {other:?}"),
    }
    assert!(
        table
            .enqueue(0, vaeljs_std::otel::model::Signal::Logs, "{}", None)
            .is_err()
    );
    assert_eq!(table.stats(0).unwrap().state, ExporterState::Disabled);

    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let calls_ref = std::rc::Rc::clone(&calls);
    let env = |key: &str| -> Option<String> {
        match key {
            "OTEL_SDK_DISABLED" => Some(" TRUE ".to_owned()),
            "OTEL_EXPORTER_OTLP_PROTOCOL" => Some("grpc".to_owned()),
            _ => None,
        }
    };
    let prepared = table
        .prepare("{}", move |key| {
            calls_ref.borrow_mut().push(key.to_owned());
            env(key)
        })
        .unwrap();
    assert!(!prepared.enabled);
    assert_eq!(*calls.borrow(), vec!["OTEL_SDK_DISABLED".to_owned()]);
}

fn prepare_error(options: &str, env: &[(&str, &str)]) -> OtelError {
    let table = ExporterTable::new();
    let map: std::collections::HashMap<String, String> = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    match table.prepare(options, |key| map.get(key).cloned()) {
        Ok(prepared) => {
            if prepared.id != 0 {
                let _ = table.cancel(prepared.id);
            }
            panic!("expected prepare error for {options}");
        }
        Err(err) => err,
    }
}

#[test]
fn configuration_validation_and_policy() {
    let base_https = "https://collector.example/tenant";
    // Invalid options JSON / types / unknown keys / duplicates.
    assert_eq!(
        prepare_error(r#"{"disabled":null}"#, &[]).code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(r#"{"unknown":1}"#, &[]).code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            r#"{"endpoint":"https://a.example","endpoint":"https://b.example"}"#,
            &[]
        )
        .code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(r#"{"endpoint":"https://a.example","protocol":"grpc"}"#, &[]).code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            r#"{"endpoint":"https://a.example","compression":"deflate"}"#,
            &[]
        )
        .code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            r#"{"endpoint":"https://a.example","sampler":"always_on","samplerArg":0.5}"#,
            &[]
        )
        .code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(r#"{"endpoint":"https://a.example","maxQueueSize":0}"#, &[]).code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            r#"{"endpoint":"https://a.example","maxQueueSize":2,"maxBatchSize":3}"#,
            &[]
        )
        .code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            r#"{"endpoint":"https://a.example","allowInsecureLoopback":true}"#,
            &[]
        )
        .code(),
        ErrorCode::Config
    );

    // Missing endpoints / base missing exact signal.
    assert_eq!(prepare_error("{}", &[]).code(), ErrorCode::Config);
    assert_eq!(
        prepare_error(r#"{"endpoints":{"logs":"https://a.example/v1/logs"}}"#, &[]).code(),
        ErrorCode::Config
    );

    // Loopback and plaintext policy.
    let loopback = r#"{"endpoint":"http://127.0.0.1:4318"}"#;
    assert_eq!(prepare_error(loopback, &[]).code(), ErrorCode::Policy);
    let loopback_no_port =
        r#"{"endpoint":"http://127.0.0.1","allowLoopback":true,"allowInsecureLoopback":true}"#;
    assert_eq!(
        prepare_error(loopback_no_port, &[]).code(),
        ErrorCode::Policy
    );
    let loopback_https_no_port = r#"{"endpoint":"https://localhost","allowLoopback":true}"#;
    assert_eq!(
        prepare_error(loopback_https_no_port, &[]).code(),
        ErrorCode::Policy
    );
    let loopback_no_insecure = r#"{"endpoint":"http://localhost:4318","allowLoopback":true}"#;
    assert_eq!(
        prepare_error(loopback_no_insecure, &[]).code(),
        ErrorCode::Policy
    );
    let headers_on_http = r#"{"endpoint":"http://127.0.0.1:4318","allowLoopback":true,"allowInsecureLoopback":true,"headers":{"X":"secret-CANARY"}}"#;
    let err = prepare_error(headers_on_http, &[]);
    assert_eq!(err.code(), ErrorCode::Policy);
    assert!(!format!("{err:?} {err}").contains("CANARY"));

    // Public endpoint policy rejections.
    for url in [
        "http://collector.example",
        "https://10.0.0.1",
        "https://192.168.1.1",
        "https://169.254.169.254",
        "https://192.0.2.1",
        "https://192.88.99.1",
        "https://198.18.0.1",
        "https://198.51.100.1",
        "https://203.0.113.1",
        "https://[2001:db8::1]",
        "https://[2001::1]",
        "https://[2002::1]",
        "https://[3fff::1]",
        "https://[fc00::1]",
        "https://metadata.google.internal",
        "https://collector.local",
        "https://collector.localhost",
    ] {
        let options = json!({"endpoint": url}).to_string();
        assert_eq!(
            prepare_error(&options, &[]).code(),
            ErrorCode::Policy,
            "expected policy rejection for {url}"
        );
    }

    // URL syntax rejections.
    for url in [
        "not-a-url",
        "ftp://collector.example",
        "https://user:pass@collector.example",
        "https://collector.example:/path",
        "https://collector.example:0",
        "https://collector.example/v1?trace=1",
        "https://collector.example/v1#frag",
        "https://collector.example/\\evil",
        "https://collector.example/a/../b",
        "https://collector.example/a/%2e%2e/b",
        "https://collector.example/a%2fb",
        "https://collector.example/%zz",
        "https://127.1/",
        "https://[fe80::1%25eth0]/",
        "http://collector.example",
    ] {
        let options = json!({"endpoint": url}).to_string();
        let code = prepare_error(&options, &[]).code();
        assert!(
            matches!(code, ErrorCode::Config | ErrorCode::Policy),
            "endpoint {url} unexpectedly accepted code {code:?}"
        );
    }

    // Custom header rules.
    for headers in [
        json!({"Host": "evil"}),
        json!({"Content-Type": "text/plain"}),
        json!({"Transfer-Encoding": "chunked"}),
        json!({"User-Agent": "x"}),
        json!({"Proxy-Authorization": "x"}),
        json!({"X-Forwarded-For": "x"}),
        json!({"Traceparent": "x"}),
        json!({"X": "line\r\nbreak"}),
        json!({"X": " pad"}),
        json!({"X": "pad "}),
        json!({"X": ""}),
        json!({"X": "1", "x": "2"}),
    ] {
        let options = json!({"endpoint": base_https, "headers": headers}).to_string();
        assert_eq!(
            prepare_error(&options, &[]).code(),
            ErrorCode::Config,
            "expected header rejection for {headers}"
        );
    }

    // Cross-origin header map rejection.
    let options = json!({
        "endpoints": {
            "traces": "https://a.example/v1/traces",
            "logs": "https://b.example/v1/logs",
            "metrics": "https://a.example/v1/metrics"
        },
        "headers": {"Authorization": "Bearer CANARY"}
    })
    .to_string();
    let err = prepare_error(&options, &[]);
    assert_eq!(err.code(), ErrorCode::Config);
    assert!(!format!("{err:?} {err}").contains("CANARY"));

    // Public HTTPS base is accepted.
    let table = ExporterTable::new();
    let prepared = table
        .prepare(
            &json!({
                "endpoint": base_https,
                "sampler": "parentbased_traceidratio",
                "samplerArg": 0.5,
                "resourceAttributes": {"service.version": "2.0.0"},
            })
            .to_string(),
            |_| None,
        )
        .unwrap();
    assert!(prepared.enabled);
    assert_eq!(prepared.sampler_threshold, Some(4_611_686_018_427_387_904));
    table.cancel(prepared.id).unwrap();

    // Environment pair parsing / invalid values.
    assert_eq!(
        prepare_error(
            "{}",
            &[
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                ("OTEL_EXPORTER_OTLP_PROTOCOL", "grpc"),
            ]
        )
        .code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            "{}",
            &[
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                ("OTEL_EXPORTER_OTLP_HEADERS", "A=1,,B=2"),
            ]
        )
        .code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            "{}",
            &[
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                ("OTEL_EXPORTER_OTLP_HEADERS", "A=1,a=2"),
            ]
        )
        .code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            "{}",
            &[
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                ("OTEL_TRACES_SAMPLER", "traceidratio"),
                ("OTEL_TRACES_SAMPLER_ARG", "2.0"),
            ]
        )
        .code(),
        ErrorCode::Config
    );
    assert_eq!(
        prepare_error(
            "{}",
            &[
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                ("OTEL_SDK_DISABLED", "maybe"),
            ]
        )
        .code(),
        ErrorCode::Config
    );

    // Env-sourced headers on public HTTPS are accepted; ignored after
    // programmatic endpoint override (verified in config unit tests too).
    let table = ExporterTable::new();
    let prepared = table
        .prepare("{}", |key| match key {
            "OTEL_EXPORTER_OTLP_ENDPOINT" => Some("https://collector.example/tenant/".to_owned()),
            "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT" => {
                Some("https://collector.example/exact/traces".to_owned())
            }
            "OTEL_EXPORTER_OTLP_HEADERS" => Some("Authorization=Bearer%20abc,X-Test=1".to_owned()),
            _ => None,
        })
        .unwrap();
    assert!(prepared.enabled);
    table.cancel(prepared.id).unwrap();
}

#[test]
fn queue_full_drop_newest_and_flush_cut_isolation() {
    let (stalled, stall) = ResponseSpec::protobuf_ok().with_stall();
    let collector = MockCollector::start(vec![stalled, ResponseSpec::protobuf_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"maxQueueSize": 2, "maxBatchSize": 1, "scheduleDelayMs": 600000}),
    );
    // First item is picked up and blocks on the stalled response; the next
    // one fills the single free credit; the third drops newest.
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json("first"),
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    collector.wait_for_requests(1, Duration::from_secs(2));
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json("second"),
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json("third"),
                None
            )
            .unwrap(),
        Admission::Dropped { count: 1 }
    );
    let stats = table.stats(id).unwrap();
    assert_eq!(stats.logs.accepted, 2);
    assert_eq!(stats.logs.dropped, 1);
    assert_eq!(stats.logs.in_flight, 1);
    assert_eq!(stats.logs.queued, 1);
    stall.release();
    // Wait for first response and then flush covers both admitted items.
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    // The admission overflow in this interval is reported.
    assert_eq!(completion.result.unwrap_err().code(), ErrorCode::Overflow);
    assert_eq!(completion.stats.logs.dropped, 1);
    assert_eq!(completion.stats.logs.sent, 2);
    let requests = collector.wait_for_requests(2, Duration::from_secs(2));
    assert_eq!(requests.len(), 2);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn flush_cut_excludes_later_admitted_records() {
    let collector = MockCollector::start(vec![
        ResponseSpec::protobuf_ok(),
        ResponseSpec::protobuf_ok(),
    ]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("before-cut"),
            None,
        )
        .unwrap();
    let flush1 = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush1).unwrap();
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("after-cut"),
            None,
        )
        .unwrap();
    assert_eq!(poll_ready(&table, flush1).result, Ok(()));
    let flush2 = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush2).unwrap();
    assert_eq!(poll_ready(&table, flush2).result, Ok(()));
    let requests = collector.wait_for_requests(2, Duration::from_secs(2));
    assert_eq!(requests.len(), 2);
    let bodies: Vec<Vec<u8>> = requests.iter().map(|r| r.body.clone()).collect();
    assert_ne!(bodies[0], bodies[1]);
    let first = wire_reader::decode_logs(&bodies[0]).unwrap();
    let second = wire_reader::decode_logs(&bodies[1]).unwrap();
    assert_eq!(
        first["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0]["body"]["stringValue"],
        "before-cut"
    );
    assert_eq!(
        second["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0]["body"]["stringValue"],
        "after-cut"
    );
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn note_drop_latches_and_sampled_out() {
    let collector = MockCollector::start(vec![ResponseSpec::protobuf_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .note_drop(
            id,
            vaeljs_std::otel::model::Signal::Traces,
            DropReason::SampledOut,
            4,
        )
        .unwrap();
    table
        .note_drop(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            DropReason::ObservableWarning,
            2,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    assert_eq!(poll_ready(&table, flush).result, Ok(()));
    let stats = table.stats(id).unwrap();
    assert_eq!(stats.traces.sampled_out, 4);
    assert_eq!(stats.logs.warnings, 2);

    table
        .note_drop(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            DropReason::Encoding,
            1,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result.unwrap_err().code(), ErrorCode::Encoding);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn shutdown_timeout_aborts_and_reaps() {
    let (stalled, stall) = ResponseSpec::protobuf_ok().with_stall();
    let collector = MockCollector::start(vec![stalled]);
    let stall = StallGuard(stall);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("timeout"),
            None,
        )
        .unwrap();
    // A flush is pending; shutdown supersedes scheduling but both controls
    // settle on the timeout.
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    collector.wait_for_requests(1, Duration::from_secs(2));
    let shutdown = table.begin(id, ControlKind::Shutdown, 100).unwrap();
    table.seal(shutdown).unwrap();
    let started = Instant::now();
    let completion = poll_ready(&table, shutdown);
    let err = completion.result.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Timeout);
    assert!(started.elapsed() < Duration::from_secs(2));
    // The pending flush also settled as timed out.
    let flush_completion = poll_ready(&table, flush);
    assert_eq!(
        flush_completion.result.unwrap_err().code(),
        ErrorCode::Timeout
    );
    let stats = wait_for_state(&table, id, ExporterState::Closed, Duration::from_secs(3));
    assert!(
        stats.logs.dropped >= 1,
        "expected dropped >= 1, got {stats:?}"
    );
    stall.release();
    table.close_all().unwrap();
}

#[test]
fn reap_finished_preserves_unconsumed_shutdown_ticket() {
    let collector = MockCollector::start(vec![]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    let stats = wait_for_state(&table, id, ExporterState::Closed, Duration::from_secs(3));
    assert_eq!(stats.logs.dropped, 0);
    // Let the worker thread finish so an incorrect reaper would remove the
    // slot while its shutdown ticket is still unconsumed.
    std::thread::sleep(Duration::from_millis(50));
    for _ in 0..20 {
        table.reap_finished();
        assert!(
            table.stats(id).is_ok(),
            "reaper removed slot before shutdown ticket was consumed"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let completion = poll_ready(&table, shutdown);
    assert_eq!(completion.result, Ok(()));
    assert!(table.stats(id).is_err());
}

#[test]
fn flush_timeout_then_reflush_and_busy_rules() {
    let (stalled, stall) = ResponseSpec::protobuf_ok().with_stall();
    let collector = MockCollector::start(vec![stalled]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("slow"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5).unwrap();
    // Second flush while one is pending rejects BUSY.
    let busy = table.begin(id, ControlKind::Flush, 100).unwrap_err();
    assert_eq!(busy.code(), ErrorCode::Busy);
    table.seal(flush).unwrap();
    // Wait until worker picked the request (so the ticket is pending).
    collector.wait_for_requests(1, Duration::from_secs(2));
    let completion = poll_ready(&table, flush);
    let err = completion.result.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Timeout);
    // Exporter stays running and background delivery may continue.
    let stats = table.stats(id).unwrap();
    assert_eq!(stats.state, ExporterState::Running);
    stall.release();
    // Wait for the background request to complete.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let stats = table.stats(id).unwrap();
        if stats.logs.sent == 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "background delivery did not finish"
        );
        std::thread::yield_now();
    }
    let flush = table.begin(id, ControlKind::Flush, 1000).unwrap();
    table.seal(flush).unwrap();
    assert_eq!(poll_ready(&table, flush).result, Ok(()));
    let shutdown = table.begin(id, ControlKind::Shutdown, 1000).unwrap();
    let shutdown_again = table.begin(id, ControlKind::Shutdown, 1).unwrap();
    assert_eq!(shutdown, shutdown_again);
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
    assert!(table.begin(id, ControlKind::Flush, 100).is_err());
}

#[test]
fn cancel_settles_pending_controls_closed() {
    let (stalled, stall) = ResponseSpec::protobuf_ok().with_stall();
    let collector = MockCollector::start(vec![stalled]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("cancel"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    collector.wait_for_requests(1, Duration::from_secs(2));
    table.cancel(id).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result.unwrap_err().code(), ErrorCode::Closed);
    stall.release();
    let _ = wait_for_state(&table, id, ExporterState::Closed, Duration::from_secs(3));
    table.close_all().unwrap();
    assert!(table.stats(id).is_err());
}

#[test]
fn repeated_worker_lifecycle_releases_process_permit() {
    // Process-wide limit is 32 workers; sequential create/cancel/close cycles
    // must not leak permits or leave an unusable table.
    let collector = MockCollector::start(vec![]);
    let table = ExporterTable::new();
    for _ in 0..40 {
        let id = prepare_local(
            &table,
            &collector.endpoint_base(),
            "http/protobuf",
            "none",
            json!({"scheduleDelayMs": 600000}),
        );
        table.cancel(id).unwrap();
        table.close_all().unwrap();
    }
}

#[test]
fn reserved_slots_are_bounded_to_four() {
    let table = ExporterTable::new();
    let mut ids = Vec::new();
    for _ in 0..4 {
        let prepared = table
            .prepare(
                r#"{"endpoint":"https://collector.example","resourceAttributes":{}}"#,
                |_| None,
            )
            .unwrap();
        ids.push(prepared.id);
    }
    let err = table
        .prepare(r#"{"endpoint":"https://collector.example"}"#, |_| None)
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Unavailable);
    for id in ids {
        table.cancel(id).unwrap();
    }
}

#[test]
fn metric_zero_and_negative_histograms_semantics() {
    // Histogram with bounds [1,5] and observations [1,3,8] via pre-aggregated
    // cumulative buckets; plus negative observations omit sum.
    let collector = MockCollector::start(vec![ResponseSpec::protobuf_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    let chunk = json!({
        "timestampMs": 1_700_000_005_000u64,
        "points": [
            {
                "meter": "m",
                "name": "h",
                "type": "histogram",
                "startMs": 1_700_000_000_000u64,
                "labels": {},
                "count": 3,
                "sum": 12.0,
                "min": 1.0,
                "max": 8.0,
                "buckets": [
                    {"bound": 1.0, "count": 1},
                    {"bound": 5.0, "count": 2}
                ]
            },
            {
                "meter": "m",
                "name": "neg",
                "type": "histogram",
                "startMs": 1_700_000_000_000u64,
                "labels": {},
                "count": 1,
                "sum": -4.0,
                "min": -5.0,
                "max": -1.0,
                "buckets": []
            },
            {
                "meter": "m",
                "name": "zero",
                "type": "gauge",
                "labels": {},
                "value": 0.0
            }
        ]
    })
    .to_string();
    let collect = table.begin(id, ControlKind::Collect, 5000).unwrap();
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Metrics,
                &chunk,
                Some(collect)
            )
            .unwrap(),
        Admission::Accepted
    );
    table.seal(collect).unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    assert_eq!(poll_ready(&table, flush).result, Ok(()));
    let requests = collector.wait_for_requests(1, Duration::from_secs(2));
    let metrics = wire_reader::decode_metrics(&requests[0].body).unwrap();
    let list = metrics["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
        .as_array()
        .unwrap();
    let h = &list[0]["histogram"]["dataPoints"][0];
    assert_eq!(h["count"], "3");
    assert_eq!(h["bucketCounts"], json!(["1", "1", "1"]));
    assert_eq!(h["explicitBounds"], json!([1.0, 5.0]));
    assert_eq!(h["sum"], 12.0);
    assert_eq!(list[1]["histogram"]["dataPoints"][0].get("sum"), None);
    assert_eq!(list[2]["gauge"]["dataPoints"][0]["asDouble"], 0.0);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn malformed_log_record_counts_failure_without_breaking_worker() {
    let collector = MockCollector::start(vec![ResponseSpec::protobuf_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                r#"{"timestampMs":1700000000123}"#,
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("good"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result.unwrap_err().code(), ErrorCode::Encoding);
    assert_eq!(completion.stats.logs.failed, 1);
    assert_eq!(completion.stats.logs.sent, 1);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn flush_with_no_items_completes_immediately() {
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        "https://collector.example",
        "http/protobuf",
        "gzip",
        json!({}),
    );
    let flush = table.begin(id, ControlKind::Flush, 100).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result, Ok(()));
    assert_eq!(completion.stats.state, ExporterState::Running);
    let shutdown = table.begin(id, ControlKind::Shutdown, 100).unwrap();
    table.seal(shutdown).unwrap();
    let done = poll_ready(&table, shutdown);
    assert_eq!(done.result, Ok(()));
    assert_eq!(done.stats.state, ExporterState::Closed);
}

#[test]
fn retry_exhaustion_and_non_retryable_statuses() {
    // 504 x3 exhausts three attempts.
    let collector = MockCollector::start(vec![
        ResponseSpec::new(504, "Gateway Timeout", &[("Retry-After", "0")], &[]),
        ResponseSpec::new(504, "Gateway Timeout", &[("Retry-After", "0")], &[]),
        ResponseSpec::new(504, "Gateway Timeout", &[("Retry-After", "0")], &[]),
    ]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("exhaust"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    let err = completion.result.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Http);
    assert_eq!(err.status(), Some(504));
    assert_eq!(completion.stats.logs.retries, 2);
    let requests = collector.wait_for_requests(3, Duration::from_secs(2));
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].body, requests[2].body);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());

    // 400 is terminal after one attempt; body is never parsed/echoed.
    response_scenario(
        ResponseSpec::new(
            400,
            "Bad Request",
            &[("Content-Type", "text/plain")],
            b"CANARY_RESPONSE",
        ),
        "bad-request",
        false,
        ErrorCode::Http,
    );
    response_scenario(
        ResponseSpec::new(
            500,
            "Internal Server Error",
            &[("Content-Type", "text/plain")],
            b"CANARY_RESPONSE",
        ),
        "server-error",
        false,
        ErrorCode::Http,
    );
}

#[test]
fn oversized_declared_success_body_rejected() {
    response_scenario(
        ResponseSpec::new(
            200,
            "OK",
            &[
                ("Content-Type", "application/x-protobuf"),
                ("Content-Length", "70000"),
            ],
            b"",
        ),
        "oversized",
        false,
        ErrorCode::Response,
    );
}

#[test]
fn metric_conflicting_descriptor_and_series_collision_are_counted() {
    let collector = MockCollector::start(vec![ResponseSpec::protobuf_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    let collect = table.begin(id, ControlKind::Collect, 5000).unwrap();
    let chunk = json!({
        "timestampMs": 1_700_000_005_000u64,
        "points": [
            {"meter":"m","name":"n","type":"counter","labels":{"a":"1"},"value":1.0},
            {"meter":"m","name":"n","type":"gauge","labels":{"a":"1"},"value":2.0},
            {"meter":"m","name":"n","type":"counter","labels":{"a":"1"},"value":3.0}
        ]
    })
    .to_string();
    // The chunk is split per point; admission happens per point.
    let admission = table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Metrics,
            &chunk,
            Some(collect),
        )
        .unwrap();
    assert_eq!(admission, Admission::Accepted);
    table.seal(collect).unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result.unwrap_err().code(), ErrorCode::Encoding);
    assert_eq!(completion.stats.metrics.failed, 1);
    assert_eq!(completion.stats.metrics.dropped, 1);
    assert_eq!(completion.stats.metrics.sent, 1);
    let requests = collector.wait_for_requests(1, Duration::from_secs(2));
    let metrics = wire_reader::decode_metrics(&requests[0].body).unwrap();
    let list = metrics["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
        .as_array()
        .unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["sum"]["dataPoints"].as_array().unwrap().len(), 1);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn extreme_depth_size_and_ids_never_produce_requests() {
    let collector = MockCollector::start(vec![ResponseSpec::protobuf_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    let deep = json!({
        "timestampMs": 1,
        "level": "info",
        "message": "deep",
        "fields": {"a":{"b":{"c":{"d":{"e":{"f":{"g":1}}}}}}}
    })
    .to_string();
    let huge_message = json!({
        "timestampMs": 1,
        "level": "info",
        "logger": "l",
        "message": "x".repeat(70 * 1024),
        "fields": {}
    })
    .to_string();
    let zero_trace = json!({
        "name": "bad",
        "traceId": "00000000000000000000000000000000",
        "spanId": "1112131415161718",
        "traceFlags": 1,
        "status": {"code": "unset"},
        "attributes": {},
        "events": [],
        "startMs": 1,
        "endMs": 2
    })
    .to_string();
    for bad in [&deep, &huge_message] {
        assert_eq!(
            table
                .enqueue(id, vaeljs_std::otel::model::Signal::Logs, bad, None)
                .unwrap(),
            Admission::Accepted
        );
    }
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Traces,
                &zero_trace,
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    // A valid record still goes through and only invalid ones count failed.
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("ok"),
            None,
        )
        .unwrap();
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result.unwrap_err().code(), ErrorCode::Encoding);
    assert_eq!(completion.stats.logs.failed, 2);
    assert_eq!(completion.stats.logs.sent, 1);
    assert_eq!(completion.stats.traces.failed, 1);
    let requests = collector.wait_for_requests(1, Duration::from_secs(2));
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].target, "/v1/logs");
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn byte_queue_limit_drops_newest() {
    let (stalled, stall) = ResponseSpec::protobuf_ok().with_stall();
    let collector = MockCollector::start(vec![stalled]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({
            "maxQueueSize": 200,
            "maxBatchSize": 1,
            "scheduleDelayMs": 600000
        }),
    );
    let message = "a".repeat(64 * 1024);
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json(&message),
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    collector.wait_for_requests(1, Duration::from_secs(2));
    let mut dropped = 0u64;
    for _ in 0..140 {
        match table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json(&message),
                None,
            )
            .unwrap()
        {
            Admission::Accepted => {}
            Admission::Dropped { count } => dropped += u64::from(count),
            Admission::PartiallyAccepted { dropped: d, .. } => dropped += u64::from(d),
        }
    }
    assert!(dropped >= 1, "expected byte queue drops");
    let stats = table.stats(id).unwrap();
    assert_eq!(stats.logs.dropped, dropped);
    table.cancel(id).unwrap();
    stall.release();
    table.close_all().unwrap();
}

#[test]
fn flush_timeout_restores_unreported_losses_for_next_cut() {
    let (stalled, stall) = ResponseSpec::protobuf_ok().with_stall();
    let collector = MockCollector::start(vec![stalled, ResponseSpec::protobuf_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({
            "maxQueueSize": 2,
            "maxBatchSize": 1,
            "scheduleDelayMs": 600000
        }),
    );
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json("one"),
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    collector.wait_for_requests(1, Duration::from_secs(2));
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json("two"),
                None
            )
            .unwrap(),
        Admission::Accepted
    );
    assert_eq!(
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json("three"),
                None
            )
            .unwrap(),
        Admission::Dropped { count: 1 }
    );
    let flush = table.begin(id, ControlKind::Flush, 5).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result.unwrap_err().code(), ErrorCode::Timeout);
    stall.release();
    // The second cut must still see the unreported local overflow.
    let flush2 = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush2).unwrap();
    let completion2 = poll_ready(&table, flush2);
    assert_eq!(completion2.result.unwrap_err().code(), ErrorCode::Overflow);
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn table_drop_cancels_and_joins_active_worker() {
    let (stalled, stall) = ResponseSpec::protobuf_ok().with_stall();
    let collector = MockCollector::start(vec![stalled]);
    let started = Instant::now();
    {
        let table = ExporterTable::new();
        let id = prepare_local(
            &table,
            &collector.endpoint_base(),
            "http/protobuf",
            "none",
            json!({"scheduleDelayMs": 600000}),
        );
        table
            .enqueue(
                id,
                vaeljs_std::otel::model::Signal::Logs,
                &log_json("drop"),
                None,
            )
            .unwrap();
        let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
        table.seal(flush).unwrap();
        collector.wait_for_requests(1, Duration::from_secs(2));
        // Table drops without explicit shutdown; it must cancel and join.
    }
    assert!(started.elapsed() < Duration::from_secs(2));
    stall.release();
}

#[test]
fn reused_public_types_are_reexported() {
    // Touch aliases used by engine/host adapters.
    let _ = Reason::Overflow;
    let _ = ErrorCode::Internal;
    let _ = |e: &OtelError| e.message();
}

#[test]
fn concurrent_prepare_never_exceeds_slot_capacity() {
    let table = std::sync::Arc::new(ExporterTable::new());
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(16));
    let mut handles = Vec::new();
    for _ in 0..16 {
        let table = std::sync::Arc::clone(&table);
        let barrier = std::sync::Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            table.prepare(r#"{"endpoint":"https://collector.example"}"#, |_| None)
        }));
    }
    let mut ids = Vec::new();
    let mut unavailable = 0usize;
    for handle in handles {
        match handle.join().unwrap() {
            Ok(prepared) => {
                assert!(prepared.enabled);
                if prepared.id != 0 {
                    ids.push(prepared.id);
                }
            }
            Err(err) => {
                assert_eq!(err.code(), ErrorCode::Unavailable);
                unavailable += 1;
            }
        }
    }
    assert_eq!(ids.len(), 4, "exactly four reservations may succeed");
    assert_eq!(unavailable, 12);
    for id in ids {
        table.cancel(id).unwrap();
    }
}

#[test]
fn released_flush_ticket_is_reclaimed_and_new_flush_succeeds() {
    let collector = MockCollector::start(vec![ResponseSpec::protobuf_ok()]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Logs,
            &log_json("released"),
            None,
        )
        .unwrap();
    let abandoned = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(abandoned).unwrap();
    table.release(abandoned).unwrap();
    assert!(matches!(table.poll(abandoned), Poll::Consumed));
    let flush = table.begin(id, ControlKind::Flush, 5000).unwrap();
    table.seal(flush).unwrap();
    let completion = poll_ready(&table, flush);
    assert_eq!(completion.result, Ok(()));
    let shutdown = table.begin(id, ControlKind::Shutdown, 5000).unwrap();
    table.seal(shutdown).unwrap();
    assert!(poll_ready(&table, shutdown).result.is_ok());
}

#[test]
fn unticketed_metric_ingress_is_rejected() {
    let collector = MockCollector::start(vec![]);
    let table = ExporterTable::new();
    let id = prepare_local(
        &table,
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({"scheduleDelayMs": 600000}),
    );
    let err = table
        .enqueue(
            id,
            vaeljs_std::otel::model::Signal::Metrics,
            &metrics_json(),
            None,
        )
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Config);
    table.cancel(id).unwrap();
}

#[test]
fn custom_headers_are_rejected_on_cleartext_loopback() {
    let collector = MockCollector::start(vec![]);
    let table = ExporterTable::new();
    let options = local_options(
        &collector.endpoint_base(),
        "http/protobuf",
        "none",
        json!({
            "scheduleDelayMs": 600000,
            "headers": {"X-Trace-Token": "SYNTHETIC_SECRET_CANARY_42"},
        }),
    );
    let err = table.prepare(&options, |_| None).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Policy);
    assert!(!format!("{err:?} {err}").contains("SYNTHETIC_SECRET_CANARY_42"));
}
