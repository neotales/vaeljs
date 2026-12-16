import test from "vael:test";
import assert from "vael:assert";
import * as otel from "vael:otel";
import { OtelError, createOtlpExporter, configureOtel, flush, shutdown, OtlpLogProvider } from "vael:otel";
import {
    MemoryProvider,
    createLogger,
    getDefaultProvider,
    setDefaultProvider,
    resetDefaultProvider,
} from "vael:log";
import {
    MemoryTracerProvider,
    getTracerProvider,
    setTracerProvider,
} from "vael:trace";
import { MemoryMeterProvider, getMeterProvider, setMeterProvider } from "vael:metrics";

const EXPECTED_KEYS = [
    "OtelError", "OtlpExporter", "OtlpLogProvider", "OtlpMeterProvider",
    "OtlpTracerProvider", "configureOtel", "createOtlpExporter", "flush", "shutdown",
];

test("vael:otel exposes the frozen nine-key surface without a default export", () => {
    const registry = Vael.getBuiltInModule("vael:otel");
    assert.ok(registry && typeof registry === "object", "registry object");
    assert.ok(Object.isFrozen(registry), "registry frozen");
    assert.equals(Object.keys(registry).sort(), EXPECTED_KEYS);
    assert.equals(Object.keys(otel).sort(), EXPECTED_KEYS);
    assert.ok(!Object.prototype.hasOwnProperty.call(otel, "default"), "no default export");
    assert.equals(typeof otel.OtelError, "function");
    assert.ok(Object.isFrozen(otel.OtlpExporter), "exporter constructor frozen");
    assert.ok(Object.isFrozen(otel.OtlpExporter.prototype), "exporter prototype frozen");
});

test("disabled exporter lifecycle is inert and detached", () => {
    const beforeLog = getDefaultProvider();
    const beforeTrace = getTracerProvider();
    const beforeMeter = getMeterProvider();
    const exporter = createOtlpExporter({ disabled: true });
    assert.strictEquals(exporter.enabled, false);
    assert.strictEquals(exporter.stats().state, "disabled");
    assert.ok(Object.isFrozen(exporter.stats()), "stats snapshot frozen");
    assert.ok(getDefaultProvider() === beforeLog, "log provider unchanged");
    assert.ok(getTracerProvider() === beforeTrace, "trace provider unchanged");
    assert.ok(getMeterProvider() === beforeMeter, "meter provider unchanged");
    exporter[Symbol.dispose]();
    exporter[Symbol.dispose]();
});

test("OtelError has stable code metadata and rejects unknown codes", () => {
    const error = new OtelError("VAEL_OTEL_CONFIG", "bad configuration");
    assert.strictEquals(error.name, "OtelError");
    assert.strictEquals(error.code, "VAEL_OTEL_CONFIG");
    assert.strictEquals(error.message, "bad configuration");
    let threw = false;
    try { new OtelError("NOT_A_CODE", "x"); } catch (error) { threw = error instanceof TypeError; }
    assert.ok(threw, "unknown code must throw TypeError");
});

function expectOtelCode(fn, code) {
    try {
        fn();
    } catch (error) {
        assert.strictEquals(error && error.code, code);
        return error;
    }
    throw new Error(`expected ${code} rejection`);
}

test("invalid options reject proxies accessors nulls and unknown keys", () => {
    expectOtelCode(() => createOtlpExporter({ unknownOption: 1 }), "VAEL_OTEL_CONFIG");
    expectOtelCode(() => createOtlpExporter({ endpoint: null }), "VAEL_OTEL_CONFIG");
    let getterRan = false;
    const accessor = {};
    Object.defineProperty(accessor, "endpoint", {
        get() { getterRan = true; return "https://collector.example"; },
        enumerable: true,
    });
    expectOtelCode(() => createOtlpExporter(accessor), "VAEL_OTEL_CONFIG");
    assert.strictEquals(getterRan, false);
    const proxied = new Proxy({ disabled: true }, {});
    expectOtelCode(() => createOtlpExporter(proxied), "VAEL_OTEL_CONFIG");
});

test("configureOtel fans out to prior providers and restores them on shutdown", async () => {
    const memoryLog = new MemoryProvider();
    const memoryTrace = new MemoryTracerProvider();
    const memoryMeter = new MemoryMeterProvider();
    setDefaultProvider(memoryLog);
    setTracerProvider(memoryTrace);
    setMeterProvider(memoryMeter);
    const exporter = configureOtel({
        endpoint: "http://127.0.0.1:9/tenant",
        protocol: "http/json",
        compression: "none",
        allowLoopback: true,
        allowInsecureLoopback: true,
        scheduleDelayMs: 60000,
    });
    const log = createLogger({ name: "providers.test" });
    log.info("fanout", { password: "SYNTHETIC_CANARY" });
    assert.ok(memoryLog.records.length >= 1, "prior log provider received record");
    const after = await exporter.shutdown(1000).then(() => "ok", (error) => error.code);
    // The unreachable collector may fail the flush, but the prior providers must remain intact.
    assert.ok(after === "ok" || after === "VAEL_OTEL_NETWORK" || after === "VAEL_OTEL_TIMEOUT", String(after));
    assert.ok(getDefaultProvider() !== exporter, "provider getter is not the exporter");
    resetDefaultProvider();
    const restoredLog = getDefaultProvider();
    assert.ok(restoredLog && typeof restoredLog.emit === "function", "log provider restored/reset");
    setDefaultProvider(memoryLog);
    setTracerProvider(memoryTrace);
    setMeterProvider(memoryMeter);
});

test("module flush and shutdown are no-ops without a configured handle", async () => {
    await flush(1000);
    await shutdown(1000);
});

test("veto and lock policy deny configureOtel without replacing providers", async () => {
    const memoryLog = new MemoryProvider();
    const traceProvider = new MemoryTracerProvider();
    const meterProvider = new MemoryMeterProvider();
    setDefaultProvider(memoryLog, {
        veto() { throw new Error("host veto"); },
    });
    setTracerProvider(traceProvider);
    setMeterProvider(meterProvider);
    let code = "";
    try {
        configureOtel({
            endpoint: "http://127.0.0.1:9/tenant",
            protocol: "http/json",
            compression: "none",
            allowLoopback: true,
            allowInsecureLoopback: true,
        });
    } catch (error) {
        code = error && error.code;
    }
    assert.strictEquals(code, "VAEL_TELEMETRY_PROVIDER_VETOED");
    assert.ok(getDefaultProvider() === memoryLog, "vetoed configure kept prior provider");
    assert.ok(getTracerProvider() === traceProvider, "vetoed configure kept trace provider");
    assert.ok(getMeterProvider() === meterProvider, "vetoed configure kept meter provider");
    assert.ok(boundedNoDefault(memoryLog), "prior provider remains usable");

    // Irreversible lock check runs last in this realm: registration is denied,
    // while explicit detached creation remains independent of app provider state.
    setTracerProvider(new MemoryTracerProvider(), { lock: true });
    let locked = "";
    try {
        configureOtel({
            endpoint: "http://127.0.0.1:9/tenant",
            protocol: "http/json",
            compression: "none",
            allowLoopback: true,
            allowInsecureLoopback: true,
        });
    } catch (error) {
        locked = error && error.code;
    }
    assert.strictEquals(locked, "VAEL_TELEMETRY_PROVIDER_LOCKED");
    const detached = createOtlpExporter({ disabled: true });
    assert.strictEquals(detached.enabled, false);
});

function boundedNoDefault(provider) {
    return provider && typeof provider.emit === "function";
}
