import { configureOtel } from "vael:otel";
import { createLogger, MemoryProvider, getDefaultProvider, setDefaultProvider } from "vael:log";
import { MemoryTracerProvider, setTracerProvider, withSpan } from "vael:trace";
import { getMeter, MemoryMeterProvider, setMeterProvider } from "vael:metrics";

const cfg = globalThis.__OTEL_E2E_CONFIG || {};
const mode = cfg.mode || "normal";
const base = cfg.base || "";

function logStatsStats(stats) {
    console.log("OTEL_STATS " + JSON.stringify(stats));
}

async function expectReject(promise, code, status) {
    try {
        await promise;
    } catch (error) {
        if (!error || error.code !== code) {
            throw new Error(`expected ${code}, got ${error && error.code}`);
        }
        if (status !== undefined && error.status !== status) {
            throw new Error(`expected status ${status}, got ${error && error.status}`);
        }
        return error;
    }
    throw new Error(`expected rejection with ${code}`);
}

if (mode === "denied") {
    let code = "";
    try {
        configureOtel({ endpoint: (base || "http://127.0.0.1:9") + "/tenant", protocol: "http/json" });
    } catch (error) {
        code = error && error.code;
    }
    if (code !== "VAEL_OTEL_POLICY") {
        throw new Error("loopback denial did not fail policy: " + code);
    }
    console.log("OTEL_DENIED_OK");
} else if (mode === "veto") {
    const memoryLog = new MemoryProvider();
    let vetoCalls = 0;
    setDefaultProvider(memoryLog, {
        veto(candidate) {
            vetoCalls += 1;
            candidate.flush(1000);
            candidate.shutdown(1000);
            return false;
        },
    });
    setTracerProvider(new MemoryTracerProvider());
    setMeterProvider(new MemoryMeterProvider());
    let code = "";
    try {
        configureOtel({
            endpoint: base + "/tenant",
            protocol: "http/json",
            compression: "none",
            allowLoopback: true,
            allowInsecureLoopback: true,
            scheduleDelayMs: 60000,
        });
    } catch (error) {
        code = error && error.code;
    }
    if (code !== "VAEL_TELEMETRY_PROVIDER_VETOED") {
        throw new Error("veto did not reject configure: " + code);
    }
    if (vetoCalls < 1) throw new Error("veto was not invoked");
    if (getDefaultProvider() !== memoryLog) throw new Error("prior provider was replaced");
    console.log("OTEL_VETO_OK");
} else {
    const logProvider = new MemoryProvider();
    setDefaultProvider(logProvider);
    const traceProvider = new MemoryTracerProvider();
    setTracerProvider(traceProvider);
    const meterProvider = new MemoryMeterProvider();
    setMeterProvider(meterProvider);

    const options = {
        allowLoopback: true,
        allowInsecureLoopback: true,
        scheduleDelayMs: 60000,
        maxQueueSize: mode === "metrics-paged" || mode === "metrics-split" ? 1024 : 128,
    };
    if (cfg.useEnv) {
        options.protocol = undefined;
        delete options.protocol;
        options.compression = undefined;
        delete options.compression;
    } else {
        options.endpoint = base + "/tenant";
        options.endpoints = { logs: base + "/exact/logs" };
        options.protocol = cfg.protocol || "http/json";
        options.compression = cfg.compression || "none";
        options.serviceName = "collector-test";
        options.resourceAttributes = {
            "deployment.environment.name": "ci",
            "service.version": "9.9.9",
        };
    }
    const exporter = configureOtel(options);
    if (!exporter.enabled) {
        throw new Error("configured exporter is not enabled");
    }

    const log = createLogger({ name: "collector.app" });
    const emitAll = mode === "normal" || mode === "env" || mode === "retry";
    if (emitAll) {
        const meter = getMeter("collector.meter");
        const counter = meter.counter("items_total", { description: "Items processed", unit: "1" });
        const updown = meter.upDownCounter("queue_depth", { description: "Queue depth", unit: "1" });
        const gauge = meter.gauge("temperature", { description: "Temperature", unit: "Cel" });
        const histogram = meter.histogram("latency_ms", {
            description: "Latency",
            unit: "ms",
            buckets: [1, 5],
        });
        void meter.observableGauge("observed_load", (observer) => {
            observer.record(42, { kind: "cpu" });
        });
        counter.add(2, { result: "ok" });
        counter.add(3, { result: "ok" });
        counter.add(4, { result: "ok" });
        updown.add(3, { queue: "main" });
        updown.add(-5, { queue: "main" });
        gauge.add(21.5, { room: "lab" });
        histogram.record(1, { route: "fast" });
        histogram.record(3, { route: "fast" });
        histogram.record(8, { route: "fast" });
        await withSpan("root", async (rootSpan) => {
            rootSpan.setAttribute("component", "collector");
            rootSpan.setAttribute("password", "SYNTHETIC_SECRET_CANARY_7f3a");
            rootSpan.setAttribute("collision", { $vaelOtelType: "bigint", value: "789" });
            rootSpan.addEvent("root-event", { phase: "start" });
            await withSpan("child", async (childSpan) => {
                childSpan.setAttribute("step", "await");
                await Promise.resolve();
            });
            log.info("cart checked", {
                password: "SYNTHETIC_SECRET_CANARY_7f3a",
                api_key: "SYNTHETIC_KEY_CANARY_9c1e",
                note: "visible",
                count: 2,
                collision: {
                    $vaelOtelType: "bigint",
                    value: "123",
                },
                collisionBytes: {
                    $vaelOtelType: "bytes",
                    value: "AAEC/w==",
                },
                collisionNested: {
                    inner: {
                        $vaelOtelType: "bigint",
                        value: "456",
                    },
                },
            });
        });
        if (logProvider.records.length < 1) throw new Error("prior log provider missed record");
        if (traceProvider.spans.length < 2) throw new Error("prior tracer provider missed spans");
        if (meterProvider.samples.length < 3) throw new Error("prior meter provider missed samples");
    } else {
        log.info("scenario log", { note: "visible" });
    }

    if (mode === "redirect") {
        const error = await expectReject(exporter.flush(5000), "VAEL_OTEL_HTTP", 307);
        if (String(error.message).includes("REDIRECT_TARGET_CANARY")) {
            throw new Error("redirect location leaked");
        }
        console.log("OTEL_REDIRECT_OK");
        exporter[Symbol.dispose]();
    } else if (mode === "partial") {
        const error = await expectReject(exporter.flush(5000), "VAEL_OTEL_PARTIAL");
        if (error.rejected !== 1) throw new Error("partial rejected count mismatch: " + error.rejected);
        if (String(error.message).includes("PARTIAL_MESSAGE_CANARY")) {
            throw new Error("partial message leaked");
        }
        console.log("OTEL_PARTIAL_OK");
        exporter[Symbol.dispose]();
    } else if (mode === "bad-request") {
        const error = await expectReject(exporter.flush(5000), "VAEL_OTEL_HTTP", 400);
        if (String(error.message).includes("COLLECTOR_BODY_CANARY")) {
            throw new Error("collector body leaked");
        }
        console.log("OTEL_HTTP400_OK");
        exporter[Symbol.dispose]();
    } else if (mode === "stalled") {
        await expectReject(exporter.shutdown(120), "VAEL_OTEL_TIMEOUT");
        console.log("OTEL_STALL_OK");
        exporter[Symbol.dispose]();
    } else if (mode === "metrics-paged") {
        const meter = getMeter("paged.meter");
        for (let i = 0; i < 600; i += 1) {
            meter.counter("metric_" + i).add(1);
        }
        let overflowRejections = 0;
        for (let i = 0; i < 3; i += 1) {
            try {
                await exporter.flush(5000);
            } catch (error) {
                if (error && error.code === "VAEL_OTEL_OVERFLOW") overflowRejections += 1;
                else throw error;
            }
        }
        if (overflowRejections < 1) throw new Error("expected truncation overflow signal");
        const stats = exporter.stats();
        logStatsStats(stats);
        if (stats.metrics.sent < 600) {
            throw new Error("paged metric collection did not send all points: " + stats.metrics.sent);
        }
        try { await exporter.shutdown(5000); } catch (error) {
            if (!error || error.code !== "VAEL_OTEL_OVERFLOW") throw error;
        }
        console.log("OTEL_PAGED_OK");
    } else if (mode === "metrics-split") {
        // 16 labels x 256-byte values + 1024-byte description/unit puts a
        // 64-point chunk well over the 256 KiB per-chunk JSON ingress limit,
        // exercising the halving split path in the JS metric collect loop.
        const meter = getMeter("split.meter");
        const total = 120;
        const description = "D".repeat(1024);
        const unit = "U".repeat(1024);
        for (let i = 0; i < total; i += 1) {
            const labels = {};
            for (let l = 0; l < 16; l += 1) {
                labels["label_" + l] = "V".repeat(256);
            }
            meter.counter("split_metric_" + i, { description: description + i, unit }).add(1, labels);
        }
        await exporter.flush(10000);
        const stats = exporter.stats();
        logStatsStats(stats);
        if (stats.metrics.sent < total) {
            throw new Error("metric splitting lost points: " + stats.metrics.sent + " of " + total);
        }
        await exporter.shutdown(15000);
        console.log("OTEL_SPLIT_OK");
    } else if (mode === "repeat-flush") {
        for (let i = 0; i < 200; i += 1) {
            await exporter.flush(5000);
        }
        const stats = exporter.stats();
        logStatsStats(stats);
        if (stats.logs.sent < 1) throw new Error("repeat flush did not send log");
        await exporter.shutdown(5000);
        console.log("OTEL_REPEAT_OK");
    } else {
        await exporter.flush(5000);
        const stats = exporter.stats();
        logStatsStats(stats);
        if (emitAll) {
            if (stats.logs.sent < 1 || stats.traces.sent < 1 || stats.metrics.sent < 1) {
                throw new Error("flush did not send all signals: " + JSON.stringify(stats));
            }
        } else if (stats.logs.sent < 1) {
            throw new Error("flush did not send log");
        }
        await exporter.shutdown(5000);
        const second = exporter.shutdown(5000);
        await second;
        if (exporter.enabled !== false) throw new Error("exporter still enabled after shutdown");
        if (exporter.stats().state !== "closed" && exporter.stats().state !== "disabled") {
            throw new Error("unexpected final state: " + exporter.stats().state);
        }
        console.log("OTEL_COLLECTOR_OK");
    }
}
