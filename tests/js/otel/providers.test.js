import test from "vael:test";
import assert from "vael:assert";
import * as otel from "vael:otel";
import { OtelError, createOtlpExporter, configureOtel, flush, shutdown, OtlpLogProvider, OtlpTracerProvider } from "vael:otel";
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

test("veto candidates are inert and rejected vetoes discard reservations", async () => {
    const memoryLog = new MemoryProvider();
    setDefaultProvider(memoryLog);
    setTracerProvider(new MemoryTracerProvider());
    setMeterProvider(new MemoryMeterProvider());
    let vetoCalls = 0;
    let candidateFlushReturned = false;
    setDefaultProvider(memoryLog, {
        veto(candidate, current) {
            if (candidate && candidate.name !== "composite") return true;
            vetoCalls += 1;
            if (current !== memoryLog) throw new Error("unexpected previous provider");
            // Candidate lifecycle hooks must not invoke native work while inert.
            const flushed = candidate.flush(1000);
            const shut = candidate.shutdown(1000);
            if (!flushed || typeof flushed.then !== "function" || !shut || typeof shut.then !== "function") {
                throw new Error("inert lifecycle hooks must still return promises");
            }
            candidateFlushReturned = true;
            return false;
        },
    });
    for (let i = 0; i < 6; i += 1) {
        let code = "";
        try {
            configureOtel({
                endpoint: "http://127.0.0.1:9/tenant",
                protocol: "http/json",
                compression: "none",
                allowLoopback: true,
                allowInsecureLoopback: true,
                scheduleDelayMs: 60000,
            });
        } catch (error) {
            code = error && error.code;
        }
        assert.strictEquals(code, "VAEL_TELEMETRY_PROVIDER_VETOED");
    }
    assert.ok(vetoCalls >= 6, "veto ran for every rejected attempt");
    assert.ok(candidateFlushReturned, "candidate lifecycle hooks were inert");
    assert.ok(getDefaultProvider() === memoryLog, "prior provider retained after vetoes");
    resetDefaultProvider();
});

test("reentrant configure during veto is denied and approval still commits", async () => {
    const memoryLog = new MemoryProvider();
    setDefaultProvider(memoryLog, {
        veto() {
            let nested = "";
            try {
                configureOtel({ disabled: true });
            } catch (error) {
                nested = error && error.code;
            }
            assert.strictEquals(nested, "VAEL_TELEMETRY_PROVIDER_VETOED");
            return true;
        },
    });
    setTracerProvider(new MemoryTracerProvider());
    setMeterProvider(new MemoryMeterProvider());
    const exporter = configureOtel({
        endpoint: "http://127.0.0.1:9/tenant",
        protocol: "http/json",
        compression: "none",
        allowLoopback: true,
        allowInsecureLoopback: true,
        scheduleDelayMs: 60000,
    });
    assert.ok(exporter.enabled, "approved configure committed");
    const outcome = await exporter.shutdown(1000).then(() => "ok", (error) => error && error.code);
    assert.ok(outcome === "ok" || outcome === "VAEL_OTEL_NETWORK" || outcome === "VAEL_OTEL_TIMEOUT", String(outcome));
    resetDefaultProvider();
});

test("provider ingress rejects proxies and accessors without executing guest code", () => {
    let touched = false;
    const exporter = createOtlpExporter({
        endpoint: "http://127.0.0.1:9/tenant",
        protocol: "http/json",
        compression: "none",
        allowLoopback: true,
        allowInsecureLoopback: true,
        scheduleDelayMs: 60000,
    });
    try {
        const provider = new OtlpLogProvider(exporter);
        const message = {
            toString() { touched = true; return "coerced"; },
        };
        const logRecord = {
            timestamp: new Date().toISOString(),
            level: "info",
            target: "tamper.check",
            logger: "tamper.check",
            message,
            fields: {},
        };
        provider.emit(logRecord);
        assert.strictEquals(touched, false);

        const proxied = new Proxy(logRecord, {
            get(target, key) { touched = true; return target[key]; },
            getOwnPropertyDescriptor(target, key) { touched = true; return Object.getOwnPropertyDescriptor(target, key); },
        });
        provider.emit(proxied);
        assert.strictEquals(touched, false);

        const provider2 = new OtlpTracerProvider(exporter);
        const status = Object.create({
            get code() { touched = true; return "ok"; },
        });
        const now = new Date().toISOString();
        provider2.onEnd({
            name: "bad",
            kind: "internal",
            traceId: "0102030405060708090a0b0c0d0e0f10",
            spanId: "1112131415161718",
            traceFlags: 1,
            attributes: {},
            events: [],
            status,
            startTime: now,
            endTime: now,
            durationMs: 0,
        });
        assert.strictEquals(touched, false);

        const events = [];
        Object.defineProperty(events, "0", {
            get() { touched = true; return { name: "evil", timestamp: now }; },
            enumerable: true,
            configurable: true,
        });
        events.length = 1;
        provider2.onEnd({
            name: "bad-event",
            kind: "internal",
            traceId: "0102030405060708090a0b0c0d0e0f10",
            spanId: "1112131415161718",
            traceFlags: 1,
            attributes: {},
            events,
            status: { code: "unset" },
            startTime: now,
            endTime: now,
            durationMs: 0,
        });
        assert.strictEquals(touched, false);
    } finally {
        exporter[Symbol.dispose]();
    }
});

test("configureOtel veto receives frozen inert candidate providers", () => {
    const memoryLog = new MemoryProvider();
    const traceProvider = new MemoryTracerProvider();
    const meterProvider = new MemoryMeterProvider();
    setTracerProvider(traceProvider);
    setMeterProvider(meterProvider);
    const seen = { log: false, trace: false, meter: false };
    const checkFrozen = (candidate, kind) => {
        if (!candidate || candidate.name !== "composite") return;
        assert.ok(Object.isFrozen(candidate), `${kind} candidate must be frozen before veto`);
        try {
            Object.defineProperty(candidate, "name", {
                configurable: true,
                get() { return "hijacked"; },
            });
        } catch { /* frozen candidates reject redefinition */ }
        assert.strictEquals(candidate.name, "composite", `${kind} candidate stayed immutable`);
        seen[kind] = true;
    };
    setDefaultProvider(memoryLog, {
        veto(candidate) {
            checkFrozen(candidate, "log");
            return true;
        },
    });
    setTracerProvider(traceProvider, {
        veto(candidate) {
            checkFrozen(candidate, "trace");
            return true;
        },
    });
    let denyMeter = true;
    setMeterProvider(meterProvider, {
        veto(candidate) {
            checkFrozen(candidate, "meter");
            if (denyMeter) {
                denyMeter = false;
                return false;
            }
            return true;
        },
    });
    let code = "";
    try {
        configureOtel({
            endpoint: "http://127.0.0.1:9/tenant",
            protocol: "http/json",
            compression: "none",
            allowLoopback: true,
            allowInsecureLoopback: true,
            scheduleDelayMs: 60000,
        });
    } catch (error) {
        code = error && error.code;
    }
    assert.strictEquals(code, "VAEL_TELEMETRY_PROVIDER_VETOED");
    assert.ok(seen.log && seen.trace && seen.meter, "all three veto candidates were frozen");
    assert.ok(getDefaultProvider() === memoryLog, "vetoed configure kept prior provider");
    resetDefaultProvider();
    setTracerProvider(new MemoryTracerProvider());
    setMeterProvider(new MemoryMeterProvider());
});

test("poisoned Array.prototype[0] and Map.prototype.set never interfere with otel lifecycle", async () => {
    const memoryLog = new MemoryProvider();
    setDefaultProvider(memoryLog);
    setTracerProvider(new MemoryTracerProvider());
    setMeterProvider(new MemoryMeterProvider());
    const arrayDesc = Object.getOwnPropertyDescriptor(Array.prototype, "0");
    const mapDesc = Object.getOwnPropertyDescriptor(Map.prototype, "set");
    const originalMapSet = Map.prototype.set;
    let interference = 0;
    const poison = () => {
        Object.defineProperty(Array.prototype, "0", {
            configurable: true,
            enumerable: false,
            get() { return undefined; },
            set(value) {
                interference += 1;
                Object.defineProperty(this, "0", {
                    value, writable: true, enumerable: true, configurable: true,
                });
            },
        });
        Object.defineProperty(Map.prototype, "set", {
            configurable: true,
            enumerable: false,
            writable: true,
            value: function poisonedMapSet() {
                interference += 1;
                return Reflect.apply(originalMapSet, this, arguments);
            },
        });
    };
    const unpoison = () => {
        if (arrayDesc) Object.defineProperty(Array.prototype, "0", arrayDesc);
        else delete Array.prototype[0];
        if (mapDesc) Object.defineProperty(Map.prototype, "set", mapDesc);
        else Map.prototype.set = originalMapSet;
    };
    let flushPromise = null;
    let shutdownPromise = null;
    try {
        poison();
        const exporter = configureOtel({
            endpoint: "http://127.0.0.1:9/tenant",
            protocol: "http/json",
            compression: "none",
            allowLoopback: true,
            allowInsecureLoopback: true,
            scheduleDelayMs: 60000,
        });
        flushPromise = exporter.flush(500);
        unpoison();
        await flushPromise.then(() => "ok", (error) => error && error.code);
        poison();
        shutdownPromise = exporter.shutdown(500);
        unpoison();
        await shutdownPromise.then(() => "ok", (error) => error && error.code);
    } finally {
        unpoison();
    }
    assert.strictEquals(interference, 0, "prototype poison must never be consulted");
    resetDefaultProvider();
    setTracerProvider(new MemoryTracerProvider());
    setMeterProvider(new MemoryMeterProvider());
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
