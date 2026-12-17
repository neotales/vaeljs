import test from "vael:test";
import assert from "vael:assert";
import {
    ConsoleProvider,
    LogLevel,
    MemoryProvider,
    NoopProvider,
    SecretRedactor,
    TelemetryError,
    createLogger,
    defineLogProvider,
    getDefaultProvider,
    resetDefaultProvider,
    setDefaultProvider,
} from "vael:log";
import {
    ConsoleTracerProvider,
    MemoryTracerProvider,
    activeContext,
    defineTracerProvider,
    disableAutoInstrumentation,
    enableAutoInstrumentation,
    extractTraceContext,
    formatTraceparent,
    getActiveSpan,
    getTracerProvider,
    injectTraceHeaders,
    parseTraceparent,
    parseTracestate,
    setTracerProvider,
    startSpan,
    withSpan,
} from "vael:trace";
import {
    ConsoleMeterProvider,
    MemoryMeterProvider,
    createMeter,
    defineMeterProvider,
    getMeter,
    getMeterProvider,
    renderConsoleSummary,
    renderPrometheus,
    setMeterProvider,
    snapshotMetrics,
} from "vael:metrics";
import * as logModule from "vael:log";
import * as traceModule from "vael:trace";
import * as metricsModule from "vael:metrics";

const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function sortedKeys(obj) {
    return Object.keys(obj).sort();
}

test("telemetry modules are listed, importable, and frozen", () => {
    const list = Vael.getBuiltInModulesList();
    for (const specifier of ["vael:log", "vael:trace", "vael:metrics"]) {
        assert.ok(list.includes(specifier), `${specifier} missing from ${JSON.stringify(list)}`);
        const mod = Vael.getBuiltInModule(specifier);
        assert.ok(mod && typeof mod === "object", `${specifier} registry object`);
        assert.ok(Object.isFrozen(mod), `${specifier} namespace frozen`);
    }
    assert.equals(sortedKeys(logModule), [
        "ConsoleProvider", "LogLevel", "MemoryProvider", "NoopProvider",
        "SecretRedactor", "TelemetryError", "createLogger", "defineLogProvider",
        "getDefaultProvider", "resetDefaultProvider", "setDefaultProvider",
    ]);
    assert.equals(sortedKeys(traceModule), [
        "ConsoleTracerProvider", "MemoryTracerProvider", "NoopTracerProvider",
        "activeContext", "defineTracerProvider", "disableAutoInstrumentation",
        "enableAutoInstrumentation", "extractTraceContext", "formatTraceparent",
        "getActiveSpan", "getTracerProvider", "injectTraceHeaders",
        "parseTraceparent", "parseTracestate", "setTracerProvider", "startSpan",
        "withSpan",
    ]);
    assert.equals(sortedKeys(metricsModule), [
        "ConsoleMeterProvider", "MemoryMeterProvider", "NoopMeterProvider",
        "createMeter", "defineMeterProvider", "getMeter", "getMeterProvider",
        "renderConsoleSummary", "renderPrometheus", "setMeterProvider",
        "snapshotMetrics",
    ]);
    assert.strictEquals(LogLevel.TRACE, "trace");
    assert.strictEquals(LogLevel.SILENT, "silent");
    assert.ok(Object.isFrozen(LogLevel));
    // vael:console untouched.
    assert.strictEquals(typeof globalThis.console.log, "function");
    assert.ok(Vael.getBuiltInModulesList().includes("vael:console"));
});

test("vael:log levels, lazy thunk fast-path, child dynamic bindings", () => {
    const provider = new MemoryProvider({ level: "info" });
    const log = createLogger({
        name: "test.levels",
        provider,
        bindings: { app: "telemetry-test", lazy: () => "bound" },
    });
    assert.strictEquals(log.isLevelEnabled("debug"), false);
    assert.strictEquals(log.isLevelEnabled("info"), true);
    assert.strictEquals(log.isLevelEnabled("error"), true);

    let thunkCalls = 0;
    log.debug(() => {
        thunkCalls += 1;
        return ["should not appear", {}];
    });
    assert.strictEquals(thunkCalls, 0, "disabled-level thunk must not be called");
    assert.strictEquals(provider.records.length, 0);

    const child = log.child({ tenant: "acme" });
    child.info("session issued", { method: "passkey" });
    assert.strictEquals(provider.records.length, 1);
    const record = provider.records[0];
    assert.strictEquals(record.level, "info");
    assert.strictEquals(record.target, "test.levels");
    assert.strictEquals(record.message, "session issued");
    assert.strictEquals(record.fields.app, "telemetry-test");
    assert.strictEquals(record.fields.lazy, "bound");
    assert.strictEquals(record.fields.tenant, "acme");
    assert.strictEquals(record.fields.method, "passkey");
    assert.ok(record.timestamp.endsWith("Z") && record.timestamp.includes("T"));

    log.info(() => ["thunk message", { via: "thunk" }]);
    assert.strictEquals(provider.records[1].message, "thunk message");
    assert.strictEquals(provider.records[1].fields.via, "thunk");
});

test("vael:log redaction: keys, allowlist, URLs, registered secrets, bounds", () => {
    const redactor = new SecretRedactor(["s3cr3t-value-long", "s3cr3t"]);
    const provider = new MemoryProvider({ redactor });
    const log = createLogger({ name: "test.redact", provider });
    assert.strictEquals(redactor.redact("prefix s3cr3t-value-long suffix"), "prefix [REDACTED] suffix");

    log.info("connect https://user:hunter2@db.test/?token=abc123&ok=1 using s3cr3t-value-long", {
        password: "pwned",
        Authorization: "Bearer xyz",
        api_key: "key-123",
        nested: { secret: "shh", keep: "yes" },
        list: [{ token: "t1" }, "plain"],
        max_tokens: 128,
        token_type: "Bearer",
        prompt_tokens: 9,
        note: "contains s3cr3t-value-long",
    });
    const fields = provider.records[0].fields;
    assert.strictEquals(fields.password, "[REDACTED]");
    assert.strictEquals(fields.Authorization, "[REDACTED]");
    assert.strictEquals(fields.api_key, "[REDACTED]");
    assert.strictEquals(fields.nested.secret, "[REDACTED]");
    assert.strictEquals(fields.nested.keep, "yes");
    assert.strictEquals(fields.list[0].token, "[REDACTED]");
    assert.strictEquals(fields.list[1], "plain");
    assert.strictEquals(fields.max_tokens, 128, "allowlisted token-budget key preserved");
    assert.strictEquals(fields.token_type, "Bearer");
    assert.strictEquals(fields.prompt_tokens, 9);
    const message = provider.records[0].message;
    assert.ok(!message.includes("hunter2"), "URL userinfo scrubbed");
    assert.ok(!message.includes("abc123"), "URL query secret scrubbed");
    assert.ok(message.includes("ok=1"), "non-secret query preserved");
    assert.ok(message.includes("[REDACTED]"));
    assert.ok(!message.includes("s3cr3t-value-long"), "registered secret absent from emitted message");
    assert.ok(!JSON.stringify(fields).includes("s3cr3t-value-long"), "registered secret absent from emitted fields");
    // The registered secret under a NON-sensitive key must be redacted too:
    // absence alone would prove nothing if no field ever carried it.
    assert.ok(fields.note.includes("[REDACTED]"), `secret under non-sensitive key redacted, got ${JSON.stringify(fields.note)}`);
    assert.ok(!fields.note.includes("s3cr3t-value-long"), "original secret absent from emitted note field");
    assert.ok(fields.note.startsWith("contains "), "non-secret field text preserved around redaction");

    const big = createLogger({ name: "test.bounds", provider });
    const many = {};
    for (let i = 0; i < 80; i += 1) many[`k${i}`] = i;
    big.info("x".repeat(70 * 1024), { long: "y".repeat(20 * 1024), ...many });
    const bounded = provider.records[1];
    assert.ok(bounded.message.endsWith("...[truncated]"));
    assert.ok(Object.keys(bounded.fields).length <= 64);
    assert.ok(bounded.fields.long.endsWith("...[truncated]"));
    assert.strictEquals(bounded.fields.__truncated_attrs, true);

    // Regression: a short key that literally ends with the truncation marker
    // was never truncated and must survive verbatim (no suffix stripping).
    const markerLog = createLogger({ name: "test.markerkey", provider });
    markerLog.info("marker", { "abc...[truncated]": 42, abc: 7 });
    const markerFields = provider.records[provider.records.length - 1].fields;
    assert.strictEquals(markerFields["abc...[truncated]"], 42, "literal truncation-marker key preserved exactly");
    assert.strictEquals(markerFields.abc, 7, "distinct marker-adjacent key not collided/overwritten");
});

test("vael:log ConsoleProvider NDJSON and pretty formats with ANSI stripping", () => {
    const lines = [];
    const json = new ConsoleProvider({
        format: "json",
        level: "trace",
        destination: (line) => lines.push(line),
    });
    const jsonLog = createLogger({ name: "test.console", provider: json });
    jsonLog.warn("careful", { attempts: 2 });
    assert.strictEquals(lines.length, 1);
    assert.ok(lines[0].endsWith("\n") && !lines[0].slice(0, -1).includes("\n"));
    const parsed = JSON.parse(lines[0]);
    assert.strictEquals(parsed.level, "warn");
    assert.strictEquals(parsed.target, "test.console");
    assert.strictEquals(parsed.message, "careful");
    assert.strictEquals(parsed.fields.attempts, 2);
    assert.ok(typeof parsed.timestamp === "string");

    const prettyLines = [];
    const pretty = new ConsoleProvider({
        format: "pretty",
        level: "trace",
        destination: (line) => prettyLines.push(line),
    });
    const prettyLog = createLogger({ name: "test.pretty", provider: pretty });
    prettyLog.error("\u001b[31mboom\u001b[0m\ninjected", { trace: "\u001b[2Jevil\r\nx" });
    assert.strictEquals(prettyLines.length, 1);
    assert.ok(prettyLines[0].includes("ERROR"));
    assert.ok(prettyLines[0].includes("boom"));
    assert.ok(!prettyLines[0].includes("\u001b"), "ANSI escapes stripped from untrusted values");
    assert.ok(!prettyLines[0].includes("\r"));
    assert.ok(prettyLines[0].includes("trace="));

    const splitLines = [];
    const split = new ConsoleProvider({
        format: "json",
        level: "trace",
        destination: "split",
    });
    // split routes through the host print sink; verify via a custom writer object instead.
    const writerProvider = new ConsoleProvider({
        format: "json",
        level: "trace",
        destination: { write: (line) => splitLines.push(line) },
    });
    createLogger({ name: "test.writer", provider: writerProvider }).info("via writer");
    assert.strictEquals(splitLines.length, 1);
    assert.ok(splitLines[0].includes("via writer"));
    assert.ok(split instanceof ConsoleProvider);
});

test("vael:log custom JS provider, defineLogProvider, default provider swap", () => {
    const seen = [];
    const custom = {
        name: "community",
        level: "debug",
        emit(record) { seen.push(record); },
    };
    const log = createLogger({ name: "test.custom", provider: custom });
    log.debug("hello community");
    assert.strictEquals(seen.length, 1);
    assert.strictEquals(seen[0].message, "hello community");

    const defined = defineLogProvider({ emit: (r) => seen.push(r) });
    setDefaultProvider(defined);
    assert.strictEquals(getDefaultProvider(), defined);
    createLogger({ name: "test.default" }).info("via default");
    assert.strictEquals(seen.length, 2);

    const memory = new MemoryProvider();
    setDefaultProvider(memory);
    assert.strictEquals(getDefaultProvider(), memory);
    resetDefaultProvider();
    assert.ok(getDefaultProvider() instanceof ConsoleProvider);
    assert.ok(new NoopProvider() instanceof NoopProvider);
});

test("vael:trace W3C traceparent/tracestate vectors", () => {
    const ok = parseTraceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-01");
    assert.strictEquals(ok.traceId, "4bf92f3577b34da6a3ce929d0e0e4736");
    assert.strictEquals(ok.spanId, "b7ad6b7169203331");
    assert.strictEquals(ok.traceFlags, 1);
    assert.strictEquals(ok.sampled, true);
    assert.strictEquals(formatTraceparent(ok), "00-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-01");

    const invalid = [
        "ff-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-01",
        "01-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-01",
        "00-4BF92F3577B34DA6A3CE929D0E0E4736-b7ad6b7169203331-01",
        "00-00000000000000000000000000000000-b7ad6b7169203331-01",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-0g",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-01-extra",
        "",
        "garbage",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-01\u0000",
    ];
    for (const header of invalid) {
        assert.strictEquals(parseTraceparent(header), null, `must reject ${JSON.stringify(header)}`);
    }
    assert.strictEquals(parseTraceparent(undefined), null);

    assert.strictEquals(parseTracestate("vendor=value").vendor, "value");
    assert.strictEquals(parseTracestate("a=1,b=2").b, "2");
    assert.strictEquals(parseTracestate("A=1"), null);
    assert.strictEquals(parseTracestate("a=1,a=2"), null);
    assert.strictEquals(parseTracestate(""), null);
    assert.strictEquals(parseTracestate(undefined), null);
    assert.strictEquals(parseTracestate("k=" + "v".repeat(600)), null);
    const manyPairs = Array.from({ length: 33 }, (_, i) => `k${i}=v`).join(",");
    assert.strictEquals(parseTracestate(manyPairs), null);

    const extracted = extractTraceContext({
        Traceparent: "00-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-01",
        tracestate: "vendor=value",
    });
    assert.strictEquals(extracted.traceId, "4bf92f3577b34da6a3ce929d0e0e4736");
    assert.strictEquals(extracted.tracestate.vendor, "value");
    assert.strictEquals(extractTraceContext({}), null);
    assert.strictEquals(extractTraceContext({ traceparent: "bad" }), null);
});

test("vael:trace withSpan isolation across Promise.all and error capture", async () => {
    const memory = new MemoryTracerProvider();
    setTracerProvider(memory);
    assert.strictEquals(activeContext(), null);
    assert.strictEquals(getActiveSpan(), null);

    const capture = async (label, ms) => {
        const before = formatTraceparent(activeContext());
        await delay(ms);
        const during = formatTraceparent(activeContext());
        return { label, before, during };
    };
    const [a, b] = await Promise.all([
        withSpan("branch-a", async () => capture("a", 12)),
        withSpan("branch-b", async () => capture("b", 1)),
    ]);
    assert.strictEquals(a.before, a.during, "branch a must not bleed");
    assert.strictEquals(b.before, b.during, "branch b must not bleed");
    assert.ok(a.before !== b.before, "branches have distinct spans");
    assert.ok(a.before.slice(3, 35) !== b.before.slice(3, 35), "distinct trace ids");
    assert.strictEquals(activeContext(), null, "context restored after Promise.all");

    const names = memory.spans.map((s) => s.name).sort();
    assert.equals(names, ["branch-a", "branch-b"]);

    let thrown = null;
    try {
        await withSpan("explode", async () => {
            await delay(1);
            throw new Error("kaboom");
        });
    } catch (error) {
        thrown = error;
    }
    assert.ok(thrown && thrown.message === "kaboom");
    const failed = memory.spans.find((s) => s.name === "explode");
    assert.ok(failed, "failed span recorded");
    assert.strictEquals(failed.status.code, "error");
    assert.ok(failed.events.some((e) => e.name === "exception"));

    const syncResult = withSpan("sync-span", (span) => {
        span.setAttribute("answer", 42);
        span.setAttributes({ ok: true });
        span.addEvent("checkpoint");
        return activeContext().traceId;
    });
    assert.ok(/^[0-9a-f]{32}$/.test(syncResult));
    const syncSpan = memory.spans.find((s) => s.name === "sync-span");
    assert.strictEquals(syncSpan.attributes.answer, 42);
    assert.strictEquals(syncSpan.events[0].name, "checkpoint");
});

test("vael:trace startSpan, Symbol.dispose, and log correlation", async () => {
    const memory = new MemoryTracerProvider();
    setTracerProvider(memory);
    const logMemory = new MemoryProvider();
    const log = createLogger({ name: "test.correlated", provider: logMemory });

    let disposedName = null;
    {
        using span = startSpan("dispose-me", { attributes: { phase: "parse" } });
        assert.strictEquals(getActiveSpan(), null, "using does not bind async context");
        disposedName = span.context().spanId;
        span.setStatus({ code: "ok" });
    }
    const disposed = memory.spans.find((s) => s.name === "dispose-me");
    assert.ok(disposed, "Symbol.dispose ended the span");
    assert.strictEquals(disposed.spanId, disposedName);
    assert.strictEquals(disposed.status.code, "ok");
    assert.ok(/^[0-9a-f]{16}$/.test(disposed.spanId));

    await withSpan("correlated", async () => {
        const ctx = activeContext();
        assert.ok(ctx && /^[0-9a-f]{32}$/.test(ctx.traceId));
        log.info("inside span");
        await delay(1);
        log.info("still inside span");
        const headers = injectTraceHeaders({});
        assert.strictEquals(
            headers.traceparent,
            formatTraceparent({ traceId: ctx.traceId, spanId: ctx.spanId, traceFlags: ctx.traceFlags }),
        );
    });
    assert.strictEquals(logMemory.records.length, 2);
    for (const record of logMemory.records) {
        assert.ok(/^[0-9a-f]{32}$/.test(record.trace_id));
        assert.ok(/^[0-9a-f]{16}$/.test(record.span_id));
        assert.strictEquals(record.trace_flags, 1);
    }
    assert.strictEquals(logMemory.records[0].trace_id, logMemory.records[1].trace_id);
    assert.strictEquals(logMemory.records[0].span_id, logMemory.records[1].span_id);

    const parent = parseTraceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-b7ad6b7169203331-01");
    const child = startSpan("child", { parent });
    assert.strictEquals(child.context().traceId, parent.traceId);
    assert.strictEquals(child.context().parentSpanId, parent.spanId);
    child.end();
    child.end(); // idempotent
    assert.strictEquals(memory.spans.filter((s) => s.name === "child").length, 1);
});

test("vael:trace custom JS tracer provider and console provider", () => {
    const ended = [];
    const started = [];
    setTracerProvider(defineTracerProvider({
        onStart: (r) => started.push(r),
        onEnd: (r) => ended.push(r),
    }));
    const value = withSpan("custom", () => 7);
    assert.strictEquals(value, 7);
    assert.strictEquals(started.length, 1);
    assert.strictEquals(ended.length, 1);
    assert.strictEquals(ended[0].name, "custom");

    const plain = { onEnd: (r) => ended.push(r) };
    setTracerProvider(plain);
    assert.strictEquals(getTracerProvider(), plain);
    withSpan("plain", () => {});
    assert.strictEquals(ended.length, 2);

    const lines = [];
    setTracerProvider(new ConsoleTracerProvider({ destination: (l) => lines.push(l) }));
    withSpan("console-span", () => {});
    assert.strictEquals(lines.length, 1);
    assert.ok(lines[0].includes("console-span"));
    assert.ok(lines[0].includes("trace_id"));
});

test("vael:metrics instruments, snapshot, prometheus, console summary", () => {
    const provider = new MemoryMeterProvider();
    setMeterProvider(provider);
    assert.strictEquals(getMeterProvider(), provider);
    const meter = createMeter("telemetry.test");
    const requests = meter.counter("test_requests_total", { description: "Requests" });
    requests.add(2, { method: "GET", status: "2xx" });
    requests.add(1, { method: "GET", status: "2xx" });
    requests.add(1, { method: "POST" });
    const gauge = meter.gauge("test_queue_depth");
    gauge.record(7, { queue: "main" });
    gauge.record(3, { queue: "main" });
    const upDown = meter.upDownCounter("test_inflight");
    upDown.add(5);
    upDown.add(-2);
    const latency = meter.histogram("test_latency_seconds", { buckets: [0.1, 0.5, 1] });
    latency.record(0.05, { route: "/a" });
    latency.record(0.7, { route: "/a" });
    const temperature = meter.observableGauge("test_temperature", (observer) => {
        observer.record(21, { room: "lab" });
    });

    const snapshot = snapshotMetrics();
    const byName = new Map(snapshot.instruments.map((i) => [i.name, i]));
    assert.strictEquals(byName.get("test_requests_total").series.length, 2);
    const getSeries = byName.get("test_requests_total").series.find((s) => s.labels.status === "2xx");
    assert.strictEquals(getSeries.value, 3);
    assert.strictEquals(byName.get("test_queue_depth").series[0].value, 3);
    assert.strictEquals(byName.get("test_inflight").series[0].value, 3);
    const hist = byName.get("test_latency_seconds").series[0];
    assert.strictEquals(hist.count, 2);
    assert.strictEquals(hist.buckets.find((b) => b.bound === 0.1).count, 1);
    assert.strictEquals(hist.buckets.find((b) => b.bound === 1).count, 2);
    assert.strictEquals(byName.get("test_temperature").series[0].value, 21);

    // Bound instrument.
    const bound = requests.bind({ method: "PUT" });
    bound.add(4);
    const afterBound = snapshotMetrics().instruments.find((i) => i.name === "test_requests_total");
    assert.ok(afterBound.series.some((s) => s.labels.method === "PUT" && s.value === 4));

    const prom = renderPrometheus();
    assert.ok(prom.includes("# TYPE test_requests_total counter"));
    assert.ok(prom.includes('test_requests_total{method="GET",status="2xx"} 3'));
    assert.ok(prom.includes('test_latency_seconds_bucket{le="0.5",route="/a"} 1'));
    assert.ok(prom.includes('test_latency_seconds_count{route="/a"} 2'));
    assert.ok(prom.includes('test_temperature{room="lab"} 21'));

    const pretty = renderConsoleSummary();
    assert.ok(pretty.includes("test_requests_total"));
    assert.ok(pretty.includes("metrics_summary"));
    const json = renderConsoleSummary(undefined, { format: "json" });
    const parsed = JSON.parse(json);
    assert.strictEquals(parsed.kind, "metrics_summary");
    assert.ok(Array.isArray(parsed.instruments));

    assert.ok(provider.samples.length >= 8, "custom provider observed samples");
    assert.ok(new ConsoleMeterProvider() instanceof ConsoleMeterProvider);
    assert.strictEquals(getMeter("telemetry.test"), getMeter("telemetry.test"));
});

test("vael:metrics CardinalityGuard folds overflow series", () => {
    const meter = getMeter("telemetry.cardinality");
    const counter = meter.counter("cardinality_total");
    // 4 labels -> up to 16 combinations; drive 600 distinct series past the 512 cap.
    for (let i = 0; i < 600; i += 1) {
        counter.add(1, { idx: String(i) });
    }
    counter.add(1, { idx: "0" });
    const snapshot = snapshotMetrics();
    const instrument = snapshot.instruments.find((i) => i.name === "cardinality_total");
    assert.ok(instrument.series.length <= 512, `series capped, got ${instrument.series.length}`);
    const overflow = instrument.series.find((s) => s.labels.__overflow === "true");
    assert.ok(overflow, "overflow folded into __overflow series");
    assert.ok(overflow.value >= 88, `overflow counted the rest, got ${overflow.value}`);
    assert.strictEquals(instrument.series.find((s) => s.labels.idx === "0").value, 2);
    assert.ok(snapshot.overflow.cardinality >= 88);
    const prom = renderPrometheus();
    assert.ok(prom.includes("vaelx_telemetry_metric_cardinality_overflow_total"));
    assert.ok(prom.includes('cardinality_total{__overflow="true"}'));
});

test("vael:metrics custom JS meter provider", () => {
    const samples = [];
    setMeterProvider(defineMeterProvider({ onRecord: (s) => samples.push(s) }));
    const meter = getMeter("telemetry.custom");
    meter.counter("custom_total").add(1, { route: "/x" });
    assert.strictEquals(samples.length, 1);
    assert.strictEquals(samples[0].name, "custom_total");
    assert.strictEquals(samples[0].labels.route, "/x");
    setMeterProvider(new MemoryMeterProvider());
});

test("prototype pollution resilience across telemetry inputs", () => {
    const provider = new MemoryProvider();
    const log = createLogger({ name: "test.pollution", provider });
    const payload = JSON.parse('{"__proto__": {"polluted": true}, "safe": 1}');
    log.info("payload", payload);
    assert.strictEquals({}.polluted, undefined);
    assert.strictEquals(Object.prototype.polluted, undefined);
    assert.strictEquals(provider.records[0].fields.safe, 1);
    assert.strictEquals(Object.hasOwn(provider.records[0].fields, "__proto__"), false);

    const meter = getMeter("telemetry.pollution");
    const counter = meter.counter("pollution_total");
    counter.add(1, JSON.parse('{"__proto__": "x", "ok": "1"}'));
    assert.strictEquals({}.polluted, undefined);
    const snapshot = snapshotMetrics();
    const instrument = snapshot.instruments.find((i) => i.name === "pollution_total");
    const series = instrument.series[instrument.series.length - 1];
    assert.strictEquals(series.labels.ok, "1");
    assert.strictEquals(Object.hasOwn(series.labels, "__proto__"), false);

    const span = startSpan("pollution-span", { attributes: payload });
    span.end();
    assert.strictEquals({}.polluted, undefined);
});

test("vael:fetch auto-instrumentation: enable-before-import, async child span, header propagation allowlist", async () => {
    const http = await import("node:http");
    const seenHeaders = [];
    const server = http.createServer((req, res) => {
        seenHeaders.push({ url: req.url, headers: req.headers });
        res.statusCode = 200;
        res.setHeader("Content-Type", "text/plain");
        res.end("ok");
    });
    await new Promise((resolve) => server.listen(0, resolve));
    const port = server.address().port;
    const allowedOrigin = `http://127.0.0.1:${port}`;
    const deniedOrigin = `http://localhost:${port}`;
    try {
        const memory = new MemoryTracerProvider();
        setTracerProvider(memory);
        // Enable BEFORE any explicit node:diagnostics_channel import in this
        // file: the private vael:fetch hook must work without it.
        const handle = enableAutoInstrumentation({
            channels: ["vael:fetch"],
            propagateTo: [allowedOrigin],
        });
        assert.strictEquals(handle.enabled, true, "instrumentation enabled before diagnostics_channel import");
        const { fetch } = await import("vael:fetch");

        let parentSpanId = null;
        let parentTraceId = null;
        await withSpan("fetch-parent", async () => {
            parentSpanId = activeContext().spanId;
            parentTraceId = activeContext().traceId;
            const res = await fetch(`${allowedOrigin}/allowed?token=topsecretvalue`, {
                allowPrivateIps: true,
            });
            assert.strictEquals(res.status, 200);
            assert.strictEquals(await res.text(), "ok");
            assert.strictEquals(activeContext().spanId, parentSpanId, "parent context restored after async fetch");
        });

        const deniedRes = await fetch(`${deniedOrigin}/denied`, { allowPrivateIps: true });
        assert.strictEquals(deniedRes.status, 200);

        assert.strictEquals(seenHeaders.length, 2, `server saw both fetches, got ${seenHeaders.length}`);
        const allowedReq = seenHeaders.find((h) => h.url.startsWith("/allowed"));
        const deniedReq = seenHeaders.find((h) => h.url.startsWith("/denied"));
        assert.ok(allowedReq && deniedReq, "both paths captured");
        const traceparent = allowedReq.headers.traceparent;
        assert.ok(traceparent, "allowlisted origin received traceparent header");
        const parsed = parseTraceparent(traceparent);
        assert.ok(parsed, `injected traceparent parses: ${traceparent}`);
        assert.strictEquals(parsed.traceId, parentTraceId, "child span shares parent trace id across async fetch");
        assert.ok(parsed.spanId !== parentSpanId, "injected header carries the CHILD span id");
        assert.strictEquals(deniedReq.headers.traceparent, undefined, "non-allowlisted origin received NO traceparent header");

        const child = memory.spans.find((s) => s.name === "vael:fetch" && s.spanId === parsed.spanId);
        assert.ok(child, "child fetch span recorded with the injected span id");
        assert.strictEquals(child.parentSpanId, parentSpanId, "child span bound under async parent context");
        assert.strictEquals(child.kind, "client");
        assert.ok(!String(child.attributes.url).includes("topsecretvalue"), "span URL scrubbed of query secret");
        const deniedChild = memory.spans.find((s) => s.name === "vael:fetch" && s.parentSpanId === undefined);
        assert.ok(deniedChild, "non-allowlisted fetch still spans (without propagation)");

        const hist = snapshotMetrics().instruments.find((i) => i.name === "vael_auto_duration_seconds");
        assert.ok(hist && hist.series.length >= 1, "duration histogram recorded in vael:metrics");

        assert.strictEquals(disableAutoInstrumentation(), true);
        // Only now import diagnostics_channel explicitly: it was never needed.
        const dc = await import("node:diagnostics_channel");
        assert.ok(dc && typeof dc.TracingChannel === "function");
    } finally {
        if (typeof server.closeAllConnections === "function") server.closeAllConnections();
        await new Promise((resolve) => server.close(() => resolve()));
    }
});

test("node:diagnostics_channel TracingChannel auto-instrumentation", async () => {
    const memory = new MemoryTracerProvider();
    setTracerProvider(memory);
    let dc = null;
    try {
        dc = await import("node:diagnostics_channel");
    } catch {
        dc = null;
    }
    assert.ok(dc && typeof dc.TracingChannel === "function", "diagnostics_channel available");
    const handle = enableAutoInstrumentation({ channels: ["vael:fetch"] });
    assert.strictEquals(handle.enabled, true);
    const channel = new dc.TracingChannel("vael:fetch");
    await channel.tracePromise(async () => {
        await delay(1);
        return "done";
    }, {});
    const auto = memory.spans.find((s) => s.name === "vael:fetch");
    assert.ok(auto, `auto-instrumentation span recorded, got ${JSON.stringify(memory.spans.map((s) => s.name))}`);
    assert.strictEquals(auto.kind, "client");
    assert.strictEquals(disableAutoInstrumentation(), true);
});

test("vael:log depth-6 nested secret and 32KB multibyte UTF-8 truncation", () => {
    const redactor = new SecretRedactor(["depth-secret-value"]);
    const provider = new MemoryProvider({ redactor });
    const log = createLogger({ name: "test.depth", provider });
    log.info("nested depth-secret-value", {
        l1: { l2: { l3: { l4: { l5: { l6: { password: "depth-secret-value", note: "depth-secret-value" } } } } } },
    });
    const record = provider.records[0];
    const serialized = JSON.stringify(record.fields) + record.message;
    assert.ok(!serialized.includes("depth-secret-value"), "secret beyond depth limit must not leak");
    assert.ok(!serialized.includes("password"), "over-depth subtree replaced inertly");

    log.info("utf8", { v: "é".repeat(16000) });
    const utf8Field = provider.records[1].fields.v;
    assert.ok(utf8Field.endsWith("...[truncated]"), "32KB multibyte value truncated");
    assert.ok(utf8Field.length < 16000, "truncated by UTF-8 bytes, not UTF-16 units");
    if (typeof TextEncoder === "function") {
        assert.ok(new TextEncoder().encode(utf8Field).length <= 16 * 1024, "UTF-8 bytes within 16 KiB");
    }
});

test("vael:log 64KB scheme-like string scrubs in linear time", () => {
    const provider = new MemoryProvider();
    const log = createLogger({ name: "test.perf", provider });
    const hostile = "a".repeat(60000) + "://" + "b".repeat(4000) + "?token=abc";
    const started = Date.now();
    log.info(hostile, { url: hostile });
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 2000, `scrubbing finished quickly, took ${elapsed}ms`);
    const record = provider.records[0];
    assert.ok(!record.message.includes("token=abc"), "hostile query secret scrubbed");
    assert.ok(record.fields.url.endsWith("...[truncated]"), "oversized field truncated");
});

test("vael:metrics series keys are unambiguous (no a=b collision)", () => {
    const meter = getMeter("telemetry.serieskey");
    const counter = meter.counter("serieskey_total");
    counter.add(1, { a: "b=c" });
    counter.add(2, { "a=b": "c" });
    const instrument = snapshotMetrics().instruments.find((i) => i.name === "serieskey_total");
    assert.strictEquals(instrument.series.length, 2, "distinct label sets must not merge");
    assert.ok(instrument.series.some((s) => s.value === 1));
    assert.ok(instrument.series.some((s) => s.value === 2));
    // User-supplied __overflow sentinel is reserved and rejected as a label.
    counter.add(3, { __overflow: "true", keep: "1" });
    const after = snapshotMetrics().instruments.find((i) => i.name === "serieskey_total");
    const userSeries = after.series.find((s) => s.labels.keep === "1");
    assert.ok(userSeries && !("__overflow" in userSeries.labels), "__overflow label reserved");
});

test("vael:trace tracestate grammar and inject validation", () => {
    assert.strictEquals(parseTracestate("a=b=c"), null, "'=' inside value rejected");
    const withEmpty = parseTracestate(",a=1,,b=2,");
    assert.ok(withEmpty && withEmpty.a === "1" && withEmpty.b === "2", "empty members allowed");
    const headers = {};
    injectTraceHeaders(headers, {
        traceId: "4bf92f3577b34da6a3ce929d0e0e4736",
        spanId: "b7ad6b7169203331",
        traceFlags: 1,
        tracestate: "bad=va=lue",
    });
    assert.ok(headers.traceparent, "valid traceparent injected");
    assert.strictEquals(headers.tracestate, undefined, "invalid tracestate not injected");
    const badParent = startSpan("bad-parent-span", {
        parent: { traceId: "zzzz", spanId: "b7ad6b7169203331" },
    });
    assert.ok(/^[0-9a-f]{32}$/.test(badParent.context().traceId), "invalid object parent ignored");
    badParent.end();
});

test("vael:trace span attribute and event caps", () => {
    const memory = new MemoryTracerProvider();
    setTracerProvider(memory);
    const span = startSpan("caps-span");
    for (let i = 0; i < 200; i += 1) span.setAttribute(`k${i}`, i);
    for (let i = 0; i < 200; i += 1) span.addEvent(`e${i}`);
    span.end();
    const record = memory.spans.find((s_) => s_.name === "caps-span");
    assert.ok(Object.keys(record.attributes).length <= 64, "span attributes capped at 64");
    assert.strictEquals(record.attributes.__truncated_attrs, true);
    assert.ok(record.events.length <= 64, "span events capped at 64");
});

test("vael:trace imported before node:async_hooks does not leak ALS after run", async () => {
    // Module scope already imported vael:trace. That load order used to
    // register ALS promise hooks without an isActive predicate, so every
    // later promise looked active and the restore reaction re-entered the
    // settled store into unrelated continuations.
    let asyncHooks = null;
    try {
        asyncHooks = await import("node:async_hooks");
    } catch {
        asyncHooks = null;
    }
    assert.ok(asyncHooks && typeof asyncHooks.AsyncLocalStorage === "function", "async_hooks available");
    const als = new asyncHooks.AsyncLocalStorage();
    let seen = null;
    await als.run("x", async () => {
        seen = als.getStore();
    });
    assert.strictEquals(seen, "x", "store visible inside run");
    assert.strictEquals(als.getStore(), undefined, "store cleared when run returns");
    await Promise.resolve();
    assert.strictEquals(als.getStore(), undefined, "store does not leak into a later microtask");
});

test("node:async_hooks AsyncLocalStorage coexists with vael:trace spans", async () => {
    let asyncHooks = null;
    try {
        asyncHooks = await import("node:async_hooks");
    } catch {
        asyncHooks = null;
    }
    assert.ok(asyncHooks && typeof asyncHooks.AsyncLocalStorage === "function", "async_hooks available");
    const memory = new MemoryTracerProvider();
    setTracerProvider(memory);
    const als = new asyncHooks.AsyncLocalStorage();
    await als.run("als-value", async () => {
        await withSpan("als-spanned", async () => {
            await delay(1);
            assert.strictEquals(als.getStore(), "als-value", "ALS store survives inside span");
            assert.ok(activeContext(), "span context active inside ALS");
        });
        assert.strictEquals(als.getStore(), "als-value");
    });
    assert.ok(memory.spans.some((s) => s.name === "als-spanned"), "span recorded alongside ALS");
});

test("AsyncLocalStorage run/exit preserve return identity and do not read then", async () => {
    const asyncHooks = await import("node:async_hooks");
    const als = new asyncHooks.AsyncLocalStorage();
    const p = Promise.resolve(1);
    assert.strictEquals(als.run(1, () => p), p, "run returns the exact promise");
    assert.strictEquals(als.exit(() => p), p, "exit returns the exact promise");

    let called = 0;
    const thenable = {
        get then() {
            called += 1;
            return (resolve) => resolve(42);
        },
    };
    assert.strictEquals(als.run(1, () => thenable), thenable, "run returns the thenable unchanged");
    assert.strictEquals(als.exit(() => thenable), thenable, "exit returns the thenable unchanged");
    assert.strictEquals(called, 0, "run/exit must not invoke a then getter");
});

test("await als.run does not leak the store and overlapping restores unwind", async () => {
    const asyncHooks = await import("node:async_hooks");
    const als = new asyncHooks.AsyncLocalStorage();
    await als.run("x", async () => {
        await delay(1);
        assert.strictEquals(als.getStore(), "x", "inner await keeps the run store");
    });
    assert.strictEquals(als.getStore(), undefined, "store cleared immediately after await als.run");
    await Promise.resolve();
    assert.strictEquals(als.getStore(), undefined, "store stays clear after a later microtask");

    await Promise.all([
        als.run("a", async () => {
            await delay(5);
            assert.strictEquals(als.getStore(), "a", "overlapping run a keeps its store");
        }),
        als.run("b", async () => {
            await delay(5);
            assert.strictEquals(als.getStore(), "b", "overlapping run b keeps its store");
        }),
    ]);
    assert.strictEquals(als.getStore(), undefined, "overlapping runs do not leak");
    await Promise.resolve();
    assert.strictEquals(als.getStore(), undefined, "no leak after overlapping runs settle");
});

test("live Map.prototype.size does not observe the AsyncLocalStorage context map", async () => {
    const asyncHooks = await import("node:async_hooks");
    const als = new asyncHooks.AsyncLocalStorage();
    const orig = Object.getOwnPropertyDescriptor(Map.prototype, "size");
    assert.ok(orig && typeof orig.get === "function", "Map size getter present");
    const seen = [];
    Object.defineProperty(Map.prototype, "size", {
        configurable: true,
        enumerable: false,
        get() {
            seen.push(this);
            return orig.get.call(this);
        },
    });
    try {
        await als.run("secret-store", async () => {
            await delay(1);
            assert.strictEquals(als.getStore(), "secret-store");
        });
        await Promise.resolve();
    } finally {
        Object.defineProperty(Map.prototype, "size", orig);
    }
    let leaked = false;
    for (let i = 0; i < seen.length; i += 1) {
        try {
            if (seen[i] && typeof seen[i].get === "function" && seen[i].get(als) === "secret-store") {
                leaked = true;
            }
        } catch {
            // Not the internal ALS map.
        }
    }
    assert.strictEquals(leaked, false, "live Map.prototype.size must not observe the ALS context map");
});

test("nested als.run and als.exit rebind unwind without leaking the store", async () => {
    const asyncHooks = await import("node:async_hooks");
    const als = new asyncHooks.AsyncLocalStorage();

    let nestedSeen = null;
    const nested = als.run("outer", () => als.run("inner", async () => {
        nestedSeen = als.getStore();
        await Promise.resolve();
        assert.strictEquals(als.getStore(), "inner", "nested inner await keeps its store");
        return als.getStore();
    }));
    assert.strictEquals(await nested, "inner");
    assert.strictEquals(nestedSeen, "inner");
    assert.strictEquals(als.getStore(), undefined, "nested run does not leak inner after await");
    await Promise.resolve();
    assert.strictEquals(als.getStore(), undefined, "nested run stays clear after a later microtask");

    let exitInnerSeen = null;
    await als.run("outer", async () => {
        const exited = als.exit(() => als.run("inner", async () => {
            exitInnerSeen = als.getStore();
            await Promise.resolve();
            assert.strictEquals(als.getStore(), "inner", "exit-then-run inner await keeps its store");
            return als.getStore();
        }));
        assert.strictEquals(await exited, "inner");
        assert.strictEquals(als.getStore(), "outer", "active rebind after inactive rebind restores outer");
    });
    assert.strictEquals(exitInnerSeen, "inner");
    assert.strictEquals(als.getStore(), undefined, "exit-then-run does not leak after outer returns");
    await Promise.resolve();
    assert.strictEquals(als.getStore(), undefined, "exit-then-run stays clear after a later microtask");

    const exitedOuter = als.exit(() => als.run("inner", async () => {
        await Promise.resolve();
        return als.getStore();
    }));
    assert.strictEquals(await exitedOuter, "inner");
    assert.strictEquals(als.getStore(), undefined, "exit wrapping run does not leak inner");
    await Promise.resolve();
    assert.strictEquals(als.getStore(), undefined);

    let exitSeen = null;
    await als.run("outer", () => als.exit(async () => {
        exitSeen = als.getStore();
        await Promise.resolve();
        assert.strictEquals(als.getStore(), undefined, "exit callback stays outside the outer store");
        return "exited";
    }));
    assert.strictEquals(exitSeen, undefined);
    assert.strictEquals(als.getStore(), undefined, "run-then-exit does not leak outer");
    await Promise.resolve();
    assert.strictEquals(als.getStore(), undefined, "run-then-exit stays clear after a later microtask");
});

test("provider lock and veto enforcement (must run last)", () => {
    // Veto: a predicate returning false rejects set AND reset.
    const first = new MemoryProvider();
    let vetoAllows = false;
    setDefaultProvider(first, { veto: () => vetoAllows });
    let vetoError = null;
    try {
        setDefaultProvider(new MemoryProvider());
    } catch (error) {
        vetoError = error;
    }
    assert.ok(vetoError instanceof TelemetryError, `expected TelemetryError, got ${vetoError}`);
    assert.strictEquals(vetoError.code, "VAEL_TELEMETRY_PROVIDER_VETOED");
    assert.strictEquals(getDefaultProvider(), first);
    let resetVetoError = null;
    try {
        resetDefaultProvider();
    } catch (error) {
        resetVetoError = error;
    }
    assert.ok(resetVetoError instanceof TelemetryError, "reset must consult the veto predicate");
    assert.strictEquals(resetVetoError.code, "VAEL_TELEMETRY_PROVIDER_VETOED");
    assert.strictEquals(getDefaultProvider(), first);
    vetoAllows = true;
    resetDefaultProvider();

    // Lock: once locked, neither set nor reset is allowed, and the getter
    // returns a frozen facade that cannot silence the captured dispatch.
    const lockedProvider = new MemoryProvider();
    setDefaultProvider(lockedProvider, { lock: true });
    let lockError = null;
    try {
        setDefaultProvider(new MemoryProvider());
    } catch (error) {
        lockError = error;
    }
    assert.ok(lockError instanceof TelemetryError);
    assert.strictEquals(lockError.code, "VAEL_TELEMETRY_PROVIDER_LOCKED");
    let resetError = null;
    try {
        resetDefaultProvider();
    } catch (error) {
        resetError = error;
    }
    assert.ok(resetError instanceof TelemetryError);
    assert.strictEquals(resetError.code, "VAEL_TELEMETRY_PROVIDER_LOCKED");
    const facade = getDefaultProvider();
    assert.ok(facade !== lockedProvider, "locked getter returns a facade, not the live provider");
    assert.ok(Object.isFrozen(facade), "locked facade is frozen");
    try { facade.emit = () => {}; } catch { /* frozen facade rejects mutation */ }
    createLogger({ name: "test.locked" }).info("through locked facade");
    assert.strictEquals(lockedProvider.records.length, 1, "captured dispatch still delivers");
    assert.strictEquals(lockedProvider.records[0].message, "through locked facade");
});
