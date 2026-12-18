import test from "vael:test";
import assert from "vael:assert";
import {
    ConsoleProvider,
    FileLogger,
    FileProvider,
    JsonProvider,
    Logger,
    MemoryProvider,
    NoopProvider,
    SecretRedactor,
    TelemetryError,
    createFileLogger,
    createJsonLogger,
    createLogFilter,
    createLogger,
    getDefaultProvider,
    getGlobalLogger,
    getLogFilter,
    parseLogFilter,
    resetGlobalLogger,
    resetLogFilter,
    setDefaultProvider,
    setGlobalLogger,
    setLogFilter,
} from "vael:log";
import { formatJson, formatNdjson } from "vael:log/json";
import {
    MemoryTracerProvider,
    Span,
    Tracer,
    extractBaggage,
    formatBaggage,
    formatTraceparent,
    getBaggage,
    getBaggageEntry,
    getTracer,
    injectBaggageHeader,
    parseBaggage,
    setTracerProvider,
    startSpan,
    withBaggage,
    withContext,
    withSpan,
} from "vael:trace";
import { mkdtempSync, mkdirSync, readFileSync, existsSync, symlinkSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function throwsWithCode(fn, code) {
    try {
        fn();
    } catch (err) {
        assert.ok(err instanceof TelemetryError, `expected TelemetryError, got ${err}`);
        assert.strictEquals(err.code, code);
        return;
    }
    throw new Error(`expected throw with code ${code}`);
}

// Fills the native log-file table to the 64-handle cap (the subject
// plus live filler providers), breaks the subject's flush, runs one
// lifecycle method, then proves the OS handle was really released by
// opening a new provider that would otherwise hit the cap.
async function assertHandleReleasedOnFlushFailure(dir, label, makeSubject, kind, expectedMessage) {
    const live = [];
    let subject = null;
    try {
        subject = makeSubject(join(dir, `${label}-subject.log`));
        // Fill every remaining slot up to the 64-handle cap (earlier
        // tests may legitimately hold a handle or two), so the cap is
        // genuinely reached before the failing lifecycle call: the
        // next open must be refused.
        for (let i = 0; i < 64; i += 1) {
            try {
                live.push(new FileProvider({ path: join(dir, `${label}-live-${i}.log`), append: false }));
            } catch (err) {
                assert.ok(err instanceof TelemetryError, `expected TelemetryError, got ${err}`);
                assert.strictEquals(err.code, "VAEL_LOG_FILE_ERROR");
                break;
            }
            assert.ok(i < 63, `${label}: handle table filled within the 64-handle cap`);
        }
        const provider = subject instanceof FileLogger ? subject.provider : subject;
        if (kind === "dispose") {
            Object.defineProperty(provider, "flushSync", {
                value: () => { throw new Error(expectedMessage); },
                configurable: true,
            });
        } else {
            Object.defineProperty(provider, "flush", {
                value: () => Promise.reject(new Error(expectedMessage)),
                configurable: true,
            });
        }
        const invoke = kind === "dispose"
            ? (s) => s[Symbol.dispose]()
            : kind === "asyncDispose"
              ? (s) => s[Symbol.asyncDispose]()
              : (s) => s.shutdown();
        let failure = null;
        let invoked;
        try {
            invoked = invoke(subject);
        } catch (err) {
            failure = err;
        }
        if (failure === null) {
            if (kind !== "dispose") {
                assert.ok(invoked instanceof Promise, `${label}: ${kind} returns a promise`);
            }
            try {
                await invoked;
            } catch (err) {
                failure = err;
            }
        }
        assert.ok(failure !== null, `${label}: ${kind} preserves the flush failure`);
        assert.strictEquals(failure.message, expectedMessage);
        // The freed slot admits a new provider under the 64-handle cap.
        const extra = new FileProvider({ path: join(dir, `${label}-extra.log`), append: false });
        extra.close();
    } finally {
        for (const liveProvider of live) liveProvider.close();
        if (subject && typeof subject.close === "function") subject.close();
    }
}

test("Logger class export, options construction, and brand safety", () => {
    const memory = new MemoryProvider();
    const logger = new Logger({ name: "direct", provider: memory });
    assert.ok(logger instanceof Logger);
    assert.strictEquals(logger.name, "direct");
    logger.info("ready", { ok: true });
    assert.strictEquals(memory.records.length, 1);
    assert.strictEquals(memory.records[0].message, "ready");

    const bare = new Logger();
    assert.strictEquals(bare.name, "vael");

    // Forged receivers fail closed on every branded method.
    assert.throws(() => Logger.prototype.info.call({}), TypeError);
    assert.throws(() => Logger.prototype.isLevelEnabled.call({}, "info"), TypeError);
    assert.throws(() => Logger.prototype.child.call({}, {}), TypeError);
    assert.throws(() => Logger.prototype.withContext.call({}, null), TypeError);
    assert.throws(() => Logger.prototype.withBaggage.call({}, {}), TypeError);
});

test("vael:log variadic interleaved style merges fields and renders inline", () => {
    const memory = new MemoryProvider();
    const log = createLogger({ name: "kids", provider: memory });

    log.info("this kid's shirt is ", { shirt: "blue" }, " and his ", { "shoe color": "green" });
    const record = memory.records[0];
    assert.strictEquals(record.message, "this kid's shirt is blue and his green");
    assert.strictEquals(record.fields.shirt, "blue");
    assert.strictEquals(record.fields["shoe color"], "green");

    log.info("ctx ", { a: 1, b: 2 }, " end");
    assert.strictEquals(memory.records[1].message, "ctx a=1, b=2 end");
    assert.strictEquals(memory.records[1].fields.a, 1);
    assert.strictEquals(memory.records[1].fields.b, 2);

    // Trailing primitives append formatted (redacted) text.
    log.info("count=", 42, " ok");
    assert.strictEquals(memory.records[2].message, "count=42 ok");

    // Secrets never reach the rendered message through variadic objects.
    log.info("pw is ", { password: "hunter2" }, "!");
    const secretRecord = memory.records[3];
    assert.ok(!secretRecord.message.includes("hunter2"));
    assert.ok(secretRecord.message.includes("[REDACTED]"));
    assert.strictEquals(secretRecord.fields.password, "[REDACTED]");

    // Disabled levels short-circuit before any formatting/thunk work.
    const quiet = createLogger({ name: "quiet.kids", provider: new MemoryProvider({ level: "error" }) });
    let evaluated = false;
    quiet.info(() => {
        evaluated = true;
        return ["nope", {}];
    });
    assert.strictEquals(evaluated, false);
});

test("vael:log {placeholder} templates render redacted values only", () => {
    const memory = new MemoryProvider();
    const log = createLogger({ name: "auth.tpl", provider: memory });

    log.info("User {userId} signed in from {ip}", { userId: 42, ip: "10.0.0.1" });
    const record = memory.records[0];
    assert.strictEquals(record.message, "User 42 signed in from 10.0.0.1");
    assert.strictEquals(record.template, "User {userId} signed in from {ip}");
    assert.strictEquals(record.fields.userId, 42);
    assert.strictEquals(record.fields.ip, "10.0.0.1");

    // Sensitive placeholder values render as [REDACTED], never raw.
    log.info("pw={password}", { password: "hunter2" });
    const secret = memory.records[1];
    assert.strictEquals(secret.message, "pw=[REDACTED]");
    assert.strictEquals(secret.template, "pw={password}");
    assert.strictEquals(secret.fields.password, "[REDACTED]");

    // Literal escapes and unknown placeholders stay untouched.
    log.info("{{userId}} {missing} }}", { userId: 42 });
    const escaped = memory.records[2];
    assert.strictEquals(escaped.message, "{userId} {missing} }");
    assert.strictEquals(escaped.template, undefined);
});

test("level and category filters: directive, map, predicate, provider and global", () => {
    const directive = parseLogFilter("info,auth=debug,auth.jwt=trace,http=warn,noisy=off");
    assert.strictEquals(directive.test("auth", "debug"), true);
    assert.strictEquals(directive.test("auth", "trace"), false);
    assert.strictEquals(directive.test("auth.jwt", "trace"), true);
    assert.strictEquals(directive.test("auth.jwt.refresh", "trace"), true);
    assert.strictEquals(directive.test("auth::jwt", "trace"), false); // auth=debug wins (auth.jwt no match)
    assert.strictEquals(directive.test("http", "info"), false);
    assert.strictEquals(directive.test("http", "warn"), true);
    assert.strictEquals(directive.test("noisy", "error"), false);
    assert.strictEquals(directive.test("other", "info"), true);
    assert.strictEquals(directive.test("other", "debug"), false);
    assert.strictEquals(parseLogFilter(directive), directive);
    assert.strictEquals(createLogFilter("trace").test("anything", "trace"), true);

    const memory = new MemoryProvider();
    const log = createLogger({ name: "auth.jwt", provider: memory, filter: directive });
    assert.strictEquals(log.isLevelEnabled("trace"), true);
    const noisy = createLogger({ name: "noisy", provider: memory, filter: directive });
    assert.strictEquals(noisy.isLevelEnabled("error"), false);
    let thunkCalls = 0;
    noisy.error(() => {
        thunkCalls += 1;
        return "hidden";
    });
    assert.strictEquals(thunkCalls, 0, "category-filtered thunk must not run");
    assert.strictEquals(memory.records.length, 0);

    // Map + predicate forms.
    const mapped = createLogger({ name: "auth", provider: memory, filter: { default: "info", auth: "debug" } });
    assert.strictEquals(mapped.isLevelEnabled("debug"), true);
    const predicted = createLogger({
        name: "auth",
        provider: memory,
        filter: (target, level) => target === "auth" && level === "error",
    });
    assert.strictEquals(predicted.isLevelEnabled("warn"), false);
    assert.strictEquals(predicted.isLevelEnabled("error"), true);

    // Provider minLevel/level alias + provider filter participate in gating.
    const warnMemory = new MemoryProvider({ minLevel: "warn" });
    const viaProvider = createLogger({ name: "svc", provider: warnMemory });
    assert.strictEquals(viaProvider.isLevelEnabled("info"), false);
    assert.strictEquals(viaProvider.isLevelEnabled("warn"), true);
    const filteredMemory = new MemoryProvider({ filter: "off" });
    assert.strictEquals(createLogger({ name: "svc", provider: filteredMemory }).isLevelEnabled("error"), false);

    // Global filter applies across loggers and resets cleanly.
    const globalMemory = new MemoryProvider();
    const globalLog = createLogger({ name: "noisy", provider: globalMemory });
    setLogFilter("info,noisy=off");
    assert.ok(getLogFilter() !== null);
    assert.strictEquals(globalLog.isLevelEnabled("error"), false);
    assert.strictEquals(createLogger({ name: "svc", provider: globalMemory }).isLevelEnabled("info"), true);
    resetLogFilter();
    assert.strictEquals(getLogFilter(), null);
    assert.strictEquals(globalLog.isLevelEnabled("error"), true);
});

test("provider flush/dispose lifecycle returns boot-safe promises", async () => {
    const providers = [
        new ConsoleProvider({ destination: () => {} }),
        new MemoryProvider(),
        new NoopProvider(),
        new JsonProvider({ destination: () => {} }),
    ];
    for (const provider of providers) {
        const flushed = provider.flush();
        assert.ok(flushed instanceof Promise);
        await flushed;
        assert.strictEquals(provider.flushSync(), undefined);
        assert.strictEquals(typeof provider[Symbol.dispose], "function");
        assert.strictEquals(typeof provider[Symbol.asyncDispose], "function");
        provider[Symbol.dispose]();
        provider[Symbol.dispose](); // idempotent
        const disposed = provider[Symbol.asyncDispose]();
        assert.ok(disposed instanceof Promise);
        await disposed;
        await provider[Symbol.asyncDispose]();
    }

    const tracerProviders = [];
    // Tracer providers are exercised through MemoryTracerProvider below.
    tracerProviders.push(new MemoryTracerProvider());
    for (const provider of tracerProviders) {
        assert.ok(provider.flush() instanceof Promise);
        await provider.flush();
        assert.strictEquals(provider.flushSync(), undefined);
        provider[Symbol.dispose]();
        await provider[Symbol.asyncDispose]();
    }
});

test("baggage attaches to log records only when enabled, redacted", async () => {
    const memory = new MemoryProvider();
    const plain = createLogger({ name: "bag.plain", provider: memory });
    await withBaggage({ tenant: "acme" }, async () => {
        plain.info("no baggage by default");
    });
    assert.strictEquals(memory.records[0].baggage, undefined);

    const redactor = new SecretRedactor(["s3cr3t-value"]);
    const rich = createLogger({
        name: "bag.rich",
        provider: memory,
        redactor,
        includeBaggage: ["tenant", "note"],
    });
    await withBaggage({ tenant: "acme", note: "uses s3cr3t-value", other: "x" }, async () => {
        rich.info("with baggage");
    });
    const record = memory.records[1];
    assert.strictEquals(record.baggage.tenant, "acme");
    assert.strictEquals(record.baggage.other, undefined);
    assert.ok(record.baggage.note.includes("[REDACTED]"));
    assert.ok(!record.baggage.note.includes("s3cr3t-value"));

    // logger.withBaggage defaults includeBaggage to true on the child.
    const bound = createLogger({ name: "bag.bound", provider: memory }).withBaggage({ tenant: "globex" });
    bound.info("bound baggage");
    assert.strictEquals(memory.records[2].baggage.tenant, "globex");
    bound.withBaggage({ tenant: "no" }, { includeBaggage: false }).info("suppressed");
    assert.strictEquals(memory.records[3].baggage, undefined);

    // Provider-level includeBaggage applies when the logger does not set it.
    const providerMemory = new MemoryProvider({ includeBaggage: true });
    const viaProvider = createLogger({ name: "bag.provider", provider: providerMemory });
    await withBaggage({ tenant: "initech" }, async () => {
        viaProvider.info("provider baggage");
    });
    assert.strictEquals(providerMemory.records[0].baggage.tenant, "initech");
});

test("logger.withContext attaches explicit span/context correlation", () => {
    const memory = new MemoryProvider();
    const log = createLogger({ name: "ctx", provider: memory });
    using span = startSpan("explicit.op");
    log.withContext(span).info("correlated");
    assert.strictEquals(memory.records[0].trace_id, span.context().traceId);
    assert.strictEquals(memory.records[0].span_id, span.context().spanId);

    const plainCtx = {
        traceId: "0102030405060708090a0b0c0d0e0f10",
        spanId: "1112131415161718",
        traceFlags: 1,
    };
    log.withContext(plainCtx).info("plain context");
    assert.strictEquals(memory.records[1].trace_id, plainCtx.traceId);
    assert.throws(() => log.withContext({ nope: true }), TypeError);
});

test("vael:log/json formats compact and pretty records", () => {
    const lines = [];
    const log = createJsonLogger({
        name: "json.svc",
        destination: (line) => lines.push(line),
    });
    log.info("ready", { port: 8080 });
    assert.strictEquals(lines.length, 1);
    assert.ok(lines[0].endsWith("\n"));
    const parsed = JSON.parse(lines[0]);
    assert.strictEquals(parsed.level, "info");
    assert.strictEquals(parsed.target, "json.svc");
    assert.strictEquals(parsed.message, "ready");
    assert.strictEquals(parsed.fields.port, 8080);

    const record = {
        timestamp: new Date().toISOString(),
        level: "warn",
        target: "svc",
        logger: "svc",
        message: "careful {n}",
        fields: { n: 2 },
        template: "careful {n}",
    };
    const compact = formatJson(record);
    assert.ok(!compact.includes("\n"));
    assert.strictEquals(JSON.parse(compact).template, "careful {n}");
    const pretty = formatJson(record, { pretty: true });
    assert.ok(pretty.includes("\n  \"level\": \"warn\""));
    assert.ok(formatNdjson(record).endsWith("\n"));
    assert.strictEquals(JSON.parse(formatNdjson(record)).message, "careful {n}");

    const prettyLines = [];
    const prettyLog = createJsonLogger({
        name: "json.pretty",
        pretty: true,
        destination: (line) => prettyLines.push(line),
    });
    prettyLog.info("ready");
    assert.ok(prettyLines[0].includes("\n"));
    assert.strictEquals(JSON.parse(prettyLines[0]).message, "ready");
});

test("vael:log/file writes bounded NDJSON and refuses symlinks", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-"));
    try {
        const path = join(dir, "app.log");
        const log = createFileLogger({ name: "file.svc", path, format: "ndjson" });
        log.info("ready", { port: 8080 });
        log.info("User {userId} in", { userId: 9 });
        await log.withContext(null).info("plain");
        const lines = readFileSync(path, "utf8").trim().split("\n").map((l) => JSON.parse(l));
        assert.strictEquals(lines.length, 3);
        assert.strictEquals(lines[0].message, "ready");
        assert.strictEquals(lines[0].fields.port, 8080);
        assert.strictEquals(lines[1].message, "User 9 in");
        assert.strictEquals(lines[1].template, "User {userId} in");

        // Dispose-via-using closes the handle and flushes first.
        const scopedPath = join(dir, "scoped.log");
        {
            using provider = new FileProvider({ path: scopedPath });
            createLogger({ name: "file.scoped", provider }).info("scoped hello");
        }
        const scoped = JSON.parse(readFileSync(scopedPath, "utf8").trim());
        assert.strictEquals(scoped.message, "scoped hello");

        // Rotation keeps bounded generations with a symlink-safe chain.
        const rotatePath = join(dir, "rotate.log");
        const rotating = new FileProvider({ path: rotatePath, maxBytes: 1024, maxFiles: 2, append: false });
        const rotateLog = createLogger({ name: "file.rotate", provider: rotating });
        rotateLog.info("a".repeat(600));
        rotateLog.info("b".repeat(600));
        rotateLog.info("c".repeat(600));
        await rotating.flush();
        rotating.close();
        assert.ok(existsSync(rotatePath));
        assert.ok(existsSync(`${rotatePath}.1`));

        // Symlink targets are refused (best-effort where symlinks need privilege).
        const target = join(dir, "real.log");
        writeFileSync(target, "secret\n");
        const link = join(dir, "link.log");
        let linked = false;
        try {
            symlinkSync(target, link);
            linked = true;
        } catch {
            linked = false;
        }
        if (linked) {
            throwsWithCode(() => new FileProvider({ path: link }), "VAEL_LOG_FILE_ERROR");
            assert.strictEquals(readFileSync(target, "utf8"), "secret\n");
        }

        // Invalid rotation bounds fail fast.
        assert.throws(() => new FileProvider({ path: join(dir, "x.log"), maxBytes: 512 }), TypeError);
        assert.throws(() => new FileProvider({ path: join(dir, "y.log"), maxFiles: 21 }), TypeError);
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R3 regression: FileProvider lines stay <=64KiB valid NDJSON under escape/metadata pressure", () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-bound-"));
    try {
        const path = join(dir, "bound.log");
        const provider = new FileProvider({ path, append: false });
        try {
            // 40 KiB metadata alone must not overflow the line bound.
            provider.emit({
                timestamp: "2026-01-01T00:00:00.000Z",
                level: "info",
                target: "x".repeat(40000),
                logger: "y".repeat(40000),
                message: "metadata pressure",
                fields: {},
            });
            // Escape-heavy messages expand up to 2x under JSON encoding.
            provider.emit({
                timestamp: "2026-01-01T00:00:00.000Z",
                level: "info",
                target: "svc",
                logger: "svc",
                message: "\"".repeat(65536),
                fields: {},
            });
            provider.emit({
                timestamp: "2026-01-01T00:00:00.000Z",
                level: "info",
                target: "svc",
                logger: "svc",
                message: "\\".repeat(65536),
                fields: {},
            });
        } finally {
            provider.close();
        }
        const raw = readFileSync(path, "utf8");
        const lines = raw.split("\n");
        assert.strictEquals(lines[lines.length - 1], "", "file ends with newline");
        const encoder = new TextEncoder();
        const records = lines.slice(0, -1).map((line) => {
            assert.ok(
                encoder.encode(`${line}\n`).length <= 65536,
                "every emitted line incl. newline is <= 65536 UTF-8 bytes",
            );
            return JSON.parse(line);
        });
        assert.strictEquals(records.length, 3);
        assert.ok(encoder.encode(records[0].target).length <= 256, "target capped");
        assert.ok(encoder.encode(records[0].logger).length <= 256, "logger capped");
        assert.strictEquals(records[0].message, "metadata pressure");
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R3 regression: dispose closes the file handle even when flush fails", () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-dispose-"));
    try {
        const path = join(dir, "dispose.log");
        const provider = new FileProvider({ path, append: false });
        provider.emit({
            timestamp: "2026-01-01T00:00:00.000Z",
            level: "info",
            target: "svc",
            logger: "svc",
            message: "before dispose",
            fields: {},
        });
        Object.defineProperty(provider, "flushSync", {
            value: () => { throw new Error("flush boom"); },
            configurable: true,
        });
        let flushError = null;
        try {
            provider[Symbol.dispose]();
        } catch (err) {
            flushError = err;
        }
        assert.ok(flushError !== null, "dispose preserves the flush error");
        assert.strictEquals(flushError.message, "flush boom");
        delete provider.flushSync;
        // Handle freed despite the flush failure: emits are dropped.
        provider.emit({
            timestamp: "2026-01-01T00:00:00.000Z",
            level: "info",
            target: "svc",
            logger: "svc",
            message: "after dispose",
            fields: {},
        });
        const content = readFileSync(path, "utf8");
        assert.ok(content.includes("before dispose"));
        assert.ok(!content.includes("after dispose"), "closed provider drops writes");
        provider.close();

        const loggerPath = join(dir, "logger-dispose.log");
        const fileLog = createFileLogger({ name: "dispose.file", path: loggerPath, append: false });
        fileLog.info("before logger dispose");
        Object.defineProperty(fileLog.provider, "flushSync", {
            value: () => { throw new Error("logger flush boom"); },
            configurable: true,
        });
        let loggerError = null;
        try {
            fileLog[Symbol.dispose]();
        } catch (err) {
            loggerError = err;
        }
        assert.ok(loggerError !== null, "FileLogger dispose preserves the flush error");
        assert.strictEquals(loggerError.message, "logger flush boom");
        fileLog.info("after logger dispose");
        assert.ok(!readFileSync(loggerPath, "utf8").includes("after logger dispose"));
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R3 regression: all FileProvider formats stay <=64KiB single-line; json/ndjson parse", () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-formats-"));
    try {
        const encoder = new TextEncoder();
        for (const format of ["ndjson", "json", "pretty"]) {
            const path = join(dir, `${format}.log`);
            const provider = new FileProvider({ path, format, append: false });
            try {
                provider.emit({
                    timestamp: "2026-01-01T00:00:00.000Z",
                    level: "info",
                    target: "x".repeat(40000),
                    logger: "y".repeat(40000),
                    message: "metadata pressure",
                    fields: {},
                });
                provider.emit({
                    timestamp: "2026-01-01T00:00:00.000Z",
                    level: "info",
                    target: "svc",
                    logger: "svc",
                    message: "\"".repeat(65536),
                    fields: {},
                });
                provider.emit({
                    timestamp: "2026-01-01T00:00:00.000Z",
                    level: "info",
                    target: "svc",
                    logger: "svc",
                    message: "\\".repeat(65536),
                    fields: {},
                });
            } finally {
                provider.close();
            }
            const raw = readFileSync(path, "utf8");
            assert.ok(raw.endsWith("\n"), `${format}: file ends with newline`);
            const lines = raw.slice(0, -1).split("\n");
            assert.strictEquals(lines.length, 3, `${format}: exactly one line per record`);
            for (const line of lines) {
                assert.ok(
                    encoder.encode(`${line}\n`).length <= 65536,
                    `${format}: line incl. newline <= 65536 UTF-8 bytes`,
                );
                if (format !== "pretty") {
                    const parsed = JSON.parse(line);
                    assert.ok(typeof parsed.message === "string", `${format}: JSON.parse-able`);
                }
            }
            if (format !== "pretty") {
                const first = JSON.parse(lines[0]);
                assert.ok(encoder.encode(first.target).length <= 256, `${format}: target capped`);
                assert.ok(encoder.encode(first.logger).length <= 256, `${format}: logger capped`);
                assert.strictEquals(first.message, "metadata pressure");
            }
        }
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R3 regression: dispose/asyncDispose/shutdown release the OS handle on flush failure", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-handle-"));
    try {
        for (const kind of ["dispose", "asyncDispose", "shutdown"]) {
            await assertHandleReleasedOnFlushFailure(
                dir,
                `provider-${kind}`,
                (path) => new FileProvider({ path, append: false }),
                kind,
                `flush boom ${kind}`,
            );
            await assertHandleReleasedOnFlushFailure(
                dir,
                `logger-${kind}`,
                (path) => {
                    const log = createFileLogger({ name: "r3.handle", path, append: false });
                    assert.ok(log instanceof FileLogger);
                    assert.strictEquals(typeof log.shutdown, "function");
                    return log;
                },
                kind,
                `flush boom ${kind}`,
            );
        }
        // Happy path: shutdown flushes, closes, and is idempotent.
        const okPath = join(dir, "shutdown-ok.log");
        const okLog = createFileLogger({ name: "r3.shutdown", path: okPath, append: false });
        okLog.info("before shutdown");
        await okLog.shutdown();
        await okLog.shutdown();
        assert.ok(readFileSync(okPath, "utf8").includes("before shutdown"));
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R4 regression: FileProvider/FileLogger shutdown and asyncDispose are species-safe", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-species-"));
    const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    const restoreSpecies = () => {
        if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
        else delete Promise[Symbol.species];
    };
    async function runCase(label, makeSubject, kind, rejectFlush, mode) {
        const live = [];
        let subject = null;
        let poisoned = false;
        const flushErr = new Error(`species flush boom ${label}`);
        try {
            subject = makeSubject(join(dir, `${label}.log`));
            if (subject instanceof FileLogger) subject.info("before species lifecycle");
            else {
                subject.emit({
                    timestamp: "2026-01-01T00:00:00.000Z",
                    level: "info",
                    target: "svc",
                    logger: "svc",
                    message: "before species lifecycle",
                    fields: {},
                });
            }
            // Fill to the 64-handle cap so a leaked subject handle is
            // observable as a refused extra open below.
            for (let i = 0; i < 64; i += 1) {
                try {
                    live.push(new FileProvider({ path: join(dir, `${label}-live-${i}.log`), append: false }));
                } catch (err) {
                    assert.ok(err instanceof TelemetryError, `expected TelemetryError, got ${err}`);
                    assert.strictEquals(err.code, "VAEL_LOG_FILE_ERROR");
                    break;
                }
                assert.ok(i < 63, `${label}: handle table filled within the 64-handle cap`);
            }
            const provider = subject instanceof FileLogger ? subject.provider : subject;
            if (rejectFlush) {
                Object.defineProperty(provider, "flush", {
                    value: () => Promise.reject(flushErr),
                    configurable: true,
                });
            }
            if (mode === "throwing") {
                Object.defineProperty(Promise, Symbol.species, {
                    configurable: true,
                    get() { throw new Error("evil species getter"); },
                });
            } else {
                class HijackPromise extends Promise {
                    constructor(_executor) {
                        super((resolve) => resolve("hijacked"));
                    }
                }
                Object.defineProperty(Promise, Symbol.species, {
                    configurable: true,
                    get: () => HijackPromise,
                });
            }
            poisoned = true;
            const invoke = kind === "shutdown" ? (s) => s.shutdown() : (s) => s[Symbol.asyncDispose]();
            let failure = null;
            let pending = null;
            try {
                pending = invoke(subject);
            } catch (err) {
                failure = err;
            }
            if (failure === null) {
                assert.ok(pending instanceof Promise, `${label}: ${kind} returns a promise`);
                try {
                    await pending;
                } catch (err) {
                    failure = err;
                }
            }
            if (rejectFlush) {
                assert.strictEquals(failure, flushErr, `${label}: ${kind} preserves the exact flush error`);
            } else {
                assert.strictEquals(failure, null, `${label}: ${kind} happy path resolves, got ${failure}`);
            }
            // Still poisoned: the OS handle must already be released,
            // so the freed slot admits a new provider under the cap.
            const extra = new FileProvider({ path: join(dir, `${label}-extra.log`), append: false });
            extra.close();
        } finally {
            if (poisoned) restoreSpecies();
            for (const liveProvider of live) liveProvider.close();
            if (subject && typeof subject.close === "function") subject.close();
            else if (subject && typeof subject.provider?.close === "function") subject.provider.close();
        }
        if (!rejectFlush) {
            assert.ok(readFileSync(join(dir, `${label}.log`), "utf8").includes("before species lifecycle"));
        }
    }
    try {
        let caseIndex = 0;
        for (const kind of ["shutdown", "asyncDispose"]) {
            for (const subjectKind of ["provider", "logger"]) {
                for (const rejectFlush of [false, true]) {
                    const mode = caseIndex % 2 === 0 ? "throwing" : "hijacking";
                    const label = `${subjectKind}-${kind}-${rejectFlush ? "reject" : "ok"}-${mode}`;
                    await runCase(
                        label,
                        (path) => subjectKind === "provider"
                            ? new FileProvider({ path, append: false })
                            : createFileLogger({ name: "r4.species", path, append: false }),
                        kind,
                        rejectFlush,
                        mode,
                    );
                    caseIndex += 1;
                }
            }
        }
    } finally {
        restoreSpecies();
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R5 regression: frozen flush promises are species-safe in shutdown/asyncDispose", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-frozen-"));
    const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    const objThenDesc = Object.getOwnPropertyDescriptor(Object.prototype, "then");
    const restoreSpecies = () => {
        if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
        else delete Promise[Symbol.species];
    };
    const restoreObjThen = () => {
        if (objThenDesc) Object.defineProperty(Object.prototype, "then", objThenDesc);
        else delete Object.prototype.then;
    };
    async function runCase(label, makeSubject, kind, flushMode, poison) {
        const live = [];
        let subject = null;
        let poisoned = false;
        const flushErr = new Error(`frozen flush boom ${label}`);
        try {
            subject = makeSubject(join(dir, `${label}.log`));
            if (subject instanceof FileLogger) subject.info("before frozen lifecycle");
            else {
                subject.emit({
                    timestamp: "2026-01-01T00:00:00.000Z",
                    level: "info",
                    target: "svc",
                    logger: "svc",
                    message: "before frozen lifecycle",
                    fields: {},
                });
            }
            for (let i = 0; i < 64; i += 1) {
                try {
                    live.push(new FileProvider({ path: join(dir, `${label}-live-${i}.log`), append: false }));
                } catch (err) {
                    assert.ok(err instanceof TelemetryError, `expected TelemetryError, got ${err}`);
                    assert.strictEquals(err.code, "VAEL_LOG_FILE_ERROR");
                    break;
                }
                assert.ok(i < 63, `${label}: handle table filled within the 64-handle cap`);
            }
            const provider = subject instanceof FileLogger ? subject.provider : subject;
            if (flushMode === "frozen-reject") {
                Object.defineProperty(provider, "flush", {
                    value: () => Object.freeze(Promise.reject(flushErr)),
                    configurable: true,
                });
            } else if (flushMode === "frozen-resolve") {
                Object.defineProperty(provider, "flush", {
                    value: () => Object.freeze(Promise.resolve()),
                    configurable: true,
                });
            } else {
                // plain: non-thenable flush return (Object.prototype.then poison below)
                Object.defineProperty(provider, "flush", {
                    value: () => ({}),
                    configurable: true,
                });
            }
            if (poison === "throwing") {
                Object.defineProperty(Promise, Symbol.species, {
                    configurable: true,
                    get() { throw new Error("species"); },
                });
            } else if (poison === "hijacking") {
                Object.defineProperty(Promise, Symbol.species, {
                    configurable: true,
                    value: class NeverSettle { constructor() {} },
                });
            } else {
                Object.defineProperty(Object.prototype, "then", {
                    configurable: true,
                    writable: true,
                    value() { throw new Error("proto then"); },
                });
            }
            poisoned = true;
            const invoke = kind === "shutdown" ? (s) => s.shutdown() : (s) => s[Symbol.asyncDispose]();
            let failure = null;
            let pending = null;
            try {
                pending = invoke(subject);
            } catch (err) {
                failure = err;
            }
            if (failure === null) {
                assert.ok(pending instanceof Promise, `${label}: ${kind} returns a promise`);
                try {
                    await pending;
                } catch (err) {
                    failure = err;
                }
            }
            if (flushMode === "frozen-reject") {
                assert.strictEquals(failure, flushErr, `${label}: ${kind} preserves the exact frozen flush error`);
            } else {
                assert.strictEquals(failure, null, `${label}: ${kind} resolves, got ${failure}`);
            }
            // Still poisoned: freed slot admits a new provider under the cap.
            const extra = new FileProvider({ path: join(dir, `${label}-extra.log`), append: false });
            extra.close();
        } finally {
            if (poisoned && poison === "protoThen") restoreObjThen();
            else if (poisoned) restoreSpecies();
            for (const liveProvider of live) liveProvider.close();
            if (subject && typeof subject.close === "function") subject.close();
            else if (subject && typeof subject.provider?.close === "function") subject.provider.close();
        }
    }
    try {
        for (const kind of ["shutdown", "asyncDispose"]) {
            for (const subjectKind of ["provider", "logger"]) {
                for (const flushMode of ["frozen-reject", "frozen-resolve"]) {
                    for (const poison of ["throwing", "hijacking"]) {
                        const label = `${subjectKind}-${kind}-${flushMode}-${poison}`;
                        await runCase(
                            label,
                            (path) => subjectKind === "provider"
                                ? new FileProvider({ path, append: false })
                                : createFileLogger({ name: "r5.frozen", path, append: false }),
                            kind,
                            flushMode,
                            poison,
                        );
                    }
                }
            }
        }
        // Object.prototype.then poison must not break non-thenable returns.
        for (const kind of ["shutdown", "asyncDispose"]) {
            for (const subjectKind of ["provider", "logger"]) {
                const label = `${subjectKind}-${kind}-plain-protoThen`;
                await runCase(
                    label,
                    (path) => subjectKind === "provider"
                        ? new FileProvider({ path, append: false })
                        : createFileLogger({ name: "r5.plain", path, append: false }),
                    kind,
                    "plain",
                    "protoThen",
                );
            }
        }
    } finally {
        restoreSpecies();
        restoreObjThen();
        rmSync(dir, { recursive: true, force: true });
    }
});

test("vael:trace getTracer scope, Span parenting, and startChild", () => {
    const memory = new MemoryTracerProvider();
    setTracerProvider(memory);
    try {
        const tracer = getTracer("checkout", "2.4.1");
        assert.ok(tracer instanceof Tracer);
        assert.strictEquals(tracer.name, "checkout");
        assert.strictEquals(tracer.version, "2.4.1");
        assert.strictEquals(getTracer("checkout", "2.4.1"), tracer);
        assert.throws(() => Tracer.prototype.startSpan.call({ "x": 1 }, "nope"), TypeError);
        assert.throws(() => getTracer(""), TypeError);

        using parent = tracer.startSpan("parent");
        using child = tracer.startSpan("ops1", { parent });
        assert.ok(child instanceof Span);
        assert.strictEquals(child.context().parentSpanId, parent.context().spanId);
        assert.strictEquals(child.context().traceId, parent.context().traceId);
        using grandchild = child.startChild("grandchild");
        assert.strictEquals(grandchild.context().parentSpanId, child.context().spanId);
        child.end();
        grandchild.end();
        parent.end();

        const byName = new Map(memory.spans.map((s) => [s.name, s]));
        assert.strictEquals(byName.get("parent").scope.name, "checkout");
        assert.strictEquals(byName.get("parent").scope.version, "2.4.1");
        assert.strictEquals(byName.get("ops1").scope.name, "checkout");
        assert.strictEquals(byName.get("grandchild").scope.name, "checkout");

        // Default tracer scope.
        using plain = startSpan("plain-op");
        plain.end();
        const plainRecord = memory.spans.find((s) => s.name === "plain-op");
        assert.strictEquals(plainRecord.scope.name, "vael:trace");
        assert.strictEquals(plainRecord.scope.version, undefined);
    } finally {
        setTracerProvider(new MemoryTracerProvider());
    }
});

test("span events validate timestamps; recordException scrubs and flags escapes", async () => {
    const memory = new MemoryTracerProvider();
    setTracerProvider(memory);
    try {
        using span = startSpan("events.op");
        span.addEvent("milestone", { step: 1 }, "2026-01-01T00:00:00.000Z");
        span.addEvent("epoch", {}, 0);
        assert.throws(() => span.addEvent("bad", {}, "not-a-date"), TypeError);
        assert.throws(() => span.addEvent("bad2", {}, new Date("junk")), TypeError);
        assert.throws(() => span.addEvent("bad3", {}, {}), TypeError);

        const err = new Error("kapow https://user:hunter2@db.test/");
        err.code = "E_KAPOW";
        err.stack = "Error: kapow https://user:hunter2@db.test/\n    at run (file.js:1:1)";
        span.recordException(err, { attributes: { "exception.message": "evil", extra: 1 } });
        span.end();
        const record = memory.spans.find((s) => s.name === "events.op");
        const milestone = record.events.find((e) => e.name === "milestone");
        assert.strictEquals(milestone.timestamp, "2026-01-01T00:00:00.000Z");
        assert.strictEquals(record.events.find((e) => e.name === "epoch").timestamp, "1970-01-01T00:00:00.000Z");
        const exception = record.events.find((e) => e.name === "exception");
        assert.strictEquals(exception.attributes["exception.type"], "Error");
        assert.ok(exception.attributes["exception.message"].startsWith("kapow"));
        assert.ok(!exception.attributes["exception.message"].includes("hunter2"));
        assert.ok(!exception.attributes["exception.stacktrace"].includes("hunter2"));
        assert.strictEquals(exception.attributes["error.code"], "E_KAPOW");
        assert.strictEquals(exception.attributes.extra, 1);
        assert.strictEquals(record.status.code, "error");

        // withSpan marks uncaught sync/async escapes automatically.
        const boom = new Error("escaped boom");
        assert.throws(() => withSpan("sync-boom", () => { throw boom; }), /escaped boom/);
        let asyncErr = null;
        try {
            await withSpan("async-boom", async () => { throw boom; });
        } catch (err) {
            asyncErr = err;
        }
        assert.strictEquals(asyncErr, boom);
        const syncRecord = memory.spans.find((s) => s.name === "sync-boom");
        const syncException = syncRecord.events.find((e) => e.name === "exception");
        assert.strictEquals(syncException.attributes["exception.escaped"], true);
        const asyncRecord = memory.spans.find((s) => s.name === "async-boom");
        const asyncException = asyncRecord.events.find((e) => e.name === "exception");
        assert.strictEquals(asyncException.attributes["exception.escaped"], true);

        // setStatus:false preserves status; manual escaped opt-in works.
        using quiet = startSpan("quiet-op");
        quiet.recordException(new Error("hush"), { setStatus: false, escaped: true });
        quiet.end();
        const quietRecord = memory.spans.find((s) => s.name === "quiet-op");
        assert.strictEquals(quietRecord.status.code, "unset");
        const quietException = quietRecord.events.find((e) => e.name === "exception");
        assert.strictEquals(quietException.attributes["exception.escaped"], true);
    } finally {
        setTracerProvider(new MemoryTracerProvider());
    }
});

test("W3C baggage: scoped merge/delete, carriers, bounds, await-safe", async () => {
    await withBaggage({ tenant: "acme", requestId: "r1" }, async () => {
        assert.strictEquals(getBaggageEntry("tenant"), "acme");
        await withBaggage({ tenant: null, extra: "x y,z" }, async () => {
            assert.strictEquals(getBaggageEntry("tenant"), undefined);
            assert.strictEquals(getBaggageEntry("requestId"), "r1");
            assert.strictEquals(getBaggage().extra, "x y,z");
            const formatted = formatBaggage(getBaggage());
            const reparsed = parseBaggage(formatted);
            assert.strictEquals(reparsed.extra, "x y,z");
            assert.strictEquals(reparsed.requestId, "r1");
            assert.strictEquals(reparsed.requestid, undefined);
        });
        assert.strictEquals(getBaggageEntry("tenant"), "acme");
    });

    // Baggage survives nesting inside spans (and vice versa).
    await withSpan("bag.outer", async () => {
        await withBaggage({ tenant: "globex" }, async () => {
            assert.strictEquals(getBaggageEntry("tenant"), "globex");
            assert.ok(startSpan("bag.inner").context());
        });
    });
    await withBaggage({ outer: "1" }, async () => {
        await withSpan("bag.inner-span", async () => {
            assert.strictEquals(getBaggageEntry("outer"), "1");
        });
    });

    // Carriers: extract from objects, inject into objects and pair arrays.
    assert.strictEquals(extractBaggage({ baggage: "tenant=acme" }).tenant, "acme");
    const headers = {};
    injectBaggageHeader(headers, { tenant: "acme" });
    assert.strictEquals(headers.baggage, "tenant=acme");
    const pairs = [];
    injectBaggageHeader(pairs, { a: "1" });
    assert.equals(pairs, [["baggage", "a=1"]]);

    // Control characters are stripped/encoded, entry count bounded.
    const dirty = parseBaggage("a=one\ntwo,good=yes");
    assert.ok(!dirty.a.includes("\n"));
    const many = {};
    for (let i = 0; i < 80; i += 1) many[`k${i}`] = `${i}`;
    const formatted = formatBaggage(many);
    assert.ok(Object.keys(parseBaggage(formatted)).length <= 64);

    // Case is preserved exactly: Foo/foo and requestId/requestid differ.
    const cased = parseBaggage("Foo=upper,foo=lower,requestId=r-1");
    assert.strictEquals(cased.Foo, "upper");
    assert.strictEquals(cased.foo, "lower");
    assert.strictEquals(cased.requestId, "r-1");
    assert.strictEquals(cased.requestid, undefined);
    assert.ok(formatBaggage(cased).includes("Foo=upper"));
    assert.ok(formatBaggage(cased).includes("requestId=r-1"));
    await withBaggage({ Foo: "upper" }, async () => {
        await withBaggage({ foo: "lower" }, async () => {
            assert.strictEquals(getBaggage().Foo, "upper");
            assert.strictEquals(getBaggage().foo, "lower");
            assert.strictEquals(getBaggageEntry("foo"), "lower");
            assert.strictEquals(getBaggageEntry("FOO"), undefined);
        });
    });

    // Baggage is asserted AFTER await across interleaved concurrent
    // scopes, and restored correctly across rejected promises.
    const scopeA = withBaggage({ tenant: "a", requestId: "A" }, async () => {
        await new Promise((resolve) => setTimeout(resolve, 15));
        assert.strictEquals(getBaggageEntry("tenant"), "a");
        assert.strictEquals(getBaggageEntry("requestId"), "A");
        await Promise.resolve();
        return getBaggageEntry("tenant");
    });
    const scopeB = withBaggage({ tenant: "b", requestId: "B" }, async () => {
        await new Promise((resolve) => setTimeout(resolve, 1));
        assert.strictEquals(getBaggageEntry("tenant"), "b");
        assert.strictEquals(getBaggageEntry("requestId"), "B");
        await Promise.resolve();
        return getBaggageEntry("tenant");
    });
    const scopeResults = await Promise.all([scopeA, scopeB]);
    assert.strictEquals(scopeResults[0], "a");
    assert.strictEquals(scopeResults[1], "b");
    await withBaggage({ tenant: "outer" }, async () => {
        let rejected = null;
        try {
            await withBaggage({ tenant: "inner", requestId: "R" }, async () => {
                await Promise.resolve();
                assert.strictEquals(getBaggageEntry("requestId"), "R");
                throw new Error("bag-boom");
            });
        } catch (err) {
            rejected = err;
        }
        assert.strictEquals(rejected && rejected.message, "bag-boom");
        assert.strictEquals(getBaggageEntry("tenant"), "outer");
        assert.strictEquals(getBaggageEntry("requestId"), undefined);
    });

    // withContext preserves baggage and overrides the active context.
    await withBaggage({ tenant: "ctx" }, async () => {
        await withContext(
            { traceId: "0102030405060708090a0b0c0d0e0f10", spanId: "1112131415161718", traceFlags: 1 },
            async () => {
                assert.strictEquals(getBaggageEntry("tenant"), "ctx");
            },
        );
    });
});


test("R2 regression: oversized file records keep valid NDJSON framing", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-oversized-"));
    try {
        const path = join(dir, "big.log");
        {
            using log = createFileLogger({ name: "file.big", path, format: "ndjson" });
            assert.ok(log instanceof FileLogger);
            log.info("x".repeat(200000));
            log.info("normal", { note: "y".repeat(50000) });
            log.info("afterwards");
        }
        const raw = readFileSync(path, "utf8");
        assert.ok(raw.endsWith("\n"));
        const lines = raw.slice(0, -1).split("\n");
        assert.strictEquals(lines.length, 3);
        for (const line of lines) {
            assert.ok(new TextEncoder().encode(line).length <= 64 * 1024, "line within 64 KiB");
            const parsed = JSON.parse(line);
            assert.ok(typeof parsed.message === "string");
        }
        const first = JSON.parse(lines[0]);
        assert.strictEquals(first.__truncated, true);
        assert.strictEquals(JSON.parse(lines[2]).message, "afterwards");
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R2 regression: using FileLogger disposes handles (70 sequential)", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-dispose-"));
    try {
        for (let i = 0; i < 70; i += 1) {
            using log = createFileLogger({ name: "file.seq", path: join(dir, `f${i}.log`) });
            assert.ok(log instanceof FileLogger);
            assert.ok(log.provider instanceof FileProvider);
            assert.strictEquals(typeof log.flush, "function");
            assert.strictEquals(typeof log.flushSync, "function");
            assert.strictEquals(typeof log.close, "function");
            log.info("sequential");
        }
        {
            await using log = createFileLogger({ name: "file.seq", path: join(dir, "async.log") });
            log.info("async dispose");
            await log.flush();
        }
        assert.strictEquals(JSON.parse(readFileSync(join(dir, "f69.log"), "utf8").trim()).message, "sequential");
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R2 regression: rotation failure is clean, flush surfaces VAEL_LOG_FILE_IO", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-rotfail-"));
    try {
        const path = join(dir, "app.log");
        mkdirSync(`${path}.2`);
        const provider = new FileProvider({ path, maxBytes: 1024, maxFiles: 2, append: false });
        const log = createLogger({ name: "file.rotfail", provider });
        log.info("a".repeat(600));
        log.info("b".repeat(600));
        // Neither write panicked the process; the sink is broken and
        // flush reports it as a TelemetryError instead of swallowing.
        throwsWithCode(() => provider.flushSync(), "VAEL_LOG_FILE_IO");
        let flushError = null;
        try {
            await provider.flush();
        } catch (err) {
            flushError = err;
        }
        assert.ok(flushError instanceof TelemetryError);
        assert.strictEquals(flushError.code, "VAEL_LOG_FILE_IO");
        provider.close();
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R2 regression: symlink ancestor directory is refused", () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-linkdir-"));
    try {
        const real = join(dir, "real");
        mkdirSync(real);
        const linkDir = join(dir, "linkdir");
        let linked = false;
        try {
            symlinkSync(real, linkDir, "dir");
            linked = true;
        } catch {
            linked = false;
        }
        if (linked) {
            throwsWithCode(
                () => new FileProvider({ path: join(linkDir, "app.log") }),
                "VAEL_LOG_FILE_ERROR",
            );
            assert.strictEquals(existsSync(join(real, "app.log")), false);
        }
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R2 regression: secret redaction in baggage, variadic args, template, file/json secrets", async () => {
    const memory = new MemoryProvider();
    const rich = createLogger({
        name: "redact.rich",
        provider: memory,
        includeBaggage: true,
    });
    await withBaggage({
        password: "hunter2",
        tenant: "acme",
        note: "https://user:pw123@db.test/?token=abc123",
    }, async () => {
        rich.info("baggage secrets");
    });
    const bag = memory.records[0].baggage;
    assert.strictEquals(bag.password, "[REDACTED]");
    assert.ok(!bag.note.includes("pw123"));
    assert.ok(!bag.note.includes("abc123"));
    assert.ok(bag.note.includes("[REDACTED]"));
    assert.strictEquals(parseBaggage("password=hunter2,tenant=acme").password, "[REDACTED]");

    const log = createLogger({ name: "redact.variadic", provider: memory });
    log.info("arr ", [{ password: "hunter2", url: "https://user:pw@h.test/" }], " obj ", { password: "hunter3" });
    const variadic = memory.records[1];
    assert.ok(!variadic.message.includes("hunter2"));
    assert.ok(!variadic.message.includes("hunter3"));
    assert.ok(!variadic.message.includes("pw@"));
    assert.strictEquals(variadic.fields.password, "[REDACTED]");
    log.info({ password: "hunter4", note: "https://user:pw4@h.test/" }, " tail");
    const objectFirst = memory.records[2];
    assert.ok(!objectFirst.message.includes("hunter4"));
    assert.ok(!objectFirst.message.includes("pw4"));

    const secretMemory = new MemoryProvider({ secrets: ["hunter2"] });
    secretMemory.emit({
        timestamp: new Date().toISOString(),
        level: "info",
        target: "https://user:pw@h.test/",
        logger: "svc hunter2",
        message: "direct hunter2",
        fields: { token: "abc", note: "hunter2" },
        template: "go https://user:secret@h.test/ hunter2",
        baggage: { password: "hunter2", tenant: "acme" },
    });
    const direct = secretMemory.records[0];
    assert.ok(!direct.template.includes("hunter2"));
    assert.ok(!direct.template.includes("secret"));
    assert.ok(!direct.target.includes("pw@"));
    assert.ok(!direct.logger.includes("hunter2"));
    assert.strictEquals(direct.fields.token, "[REDACTED]");
    assert.strictEquals(direct.baggage.password, "[REDACTED]");

    const jsonLines = [];
    const jsonLog = createJsonLogger({
        name: "redact.json",
        destination: (line) => jsonLines.push(line),
        secrets: ["s3cr3t-json"],
    });
    jsonLog.info("uses s3cr3t-json", { note: "s3cr3t-json" });
    assert.ok(!jsonLines[0].includes("s3cr3t-json"));

    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-secrets-"));
    try {
        const path = join(dir, "secrets.log");
        {
            using fileLog = createFileLogger({ name: "redact.file", path, secrets: ["s3cr3t-file"] });
            fileLog.info("uses s3cr3t-file", { note: "s3cr3t-file" });
        }
        assert.ok(!readFileSync(path, "utf8").includes("s3cr3t-file"));
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R2 regression: BigInt fields and C0/C1/bidi controls are sanitized", () => {
    const memory = new MemoryProvider();
    const log = createLogger({ name: "sanitize", provider: memory });
    log.info("big", { n: 123n, nested: { m: 456n }, arr: [789n] });
    assert.strictEquals(memory.records[0].fields.n, "123");
    assert.strictEquals(memory.records[0].fields.nested.m, "456");
    assert.strictEquals(memory.records[0].fields.arr[0], "789");

    const lines = [];
    const jsonLog = createJsonLogger({
        name: "sanitize.json",
        destination: (line) => lines.push(line),
    });
    jsonLog.info("big", { n: 42n });
    assert.strictEquals(JSON.parse(lines[0]).fields.n, "42");

    log.info("a\u0001b\u009bc\u202ed\u2028e\u007ff", { s: "x\u0001y\u009bz\u202ew" });
    const cleaned = memory.records[1];
    assert.strictEquals(cleaned.message, "a b cde f");
    assert.strictEquals(cleaned.fields.s, "x y zw");
    assert.ok(!cleaned.message.includes("\u009b"));
    assert.ok(!cleaned.message.includes("\u202e"));

    const prettyLines = [];
    const pretty = new ConsoleProvider({ format: "pretty", destination: (line) => prettyLines.push(line) });
    pretty.emit({
        timestamp: "2026-01-01T00:00:00.000Z\u2028",
        level: "info",
        target: "svc\u009b",
        logger: "svc",
        message: "m\u202e",
        fields: { k: "v\u0001" },
        trace_id: "abc\u009bdef",
        span_id: "12345678",
    });
    assert.ok(!prettyLines[0].includes("\u009b"));
    assert.ok(!prettyLines[0].includes("\u202e"));
    assert.ok(!prettyLines[0].includes("\u2028"));
    assert.ok(!prettyLines[0].includes("\u0001"));
});

test("R2 regression: recordException keeps core fields under 64 extra attrs", () => {
    const memory = new MemoryTracerProvider();
    setTracerProvider(memory);
    try {
        using span = startSpan("exception.cap");
        const err = new Error("kapow");
        err.stack = "Error: kapow\n    at run (file.js:1:1)";
        err.code = "E_KAPOW_https://user:pw@h.test/";
        const attrs = {};
        for (let i = 0; i < 64; i += 1) attrs[`extra${i}`] = i;
        attrs["exception.type"] = "evil";
        span.recordException(err, { attributes: attrs });
        span.end();
        const record = memory.spans.find((s) => s.name === "exception.cap");
        const exception = record.events.find((e) => e.name === "exception");
        const keys = Object.keys(exception.attributes);
        assert.ok(keys.length <= 64, `exception attrs bounded, got ${keys.length}`);
        assert.strictEquals(exception.attributes["exception.type"], "Error");
        assert.ok(exception.attributes["exception.message"].startsWith("kapow"));
        assert.ok(typeof exception.attributes["exception.stacktrace"] === "string");
        assert.ok(!String(exception.attributes["error.code"]).includes("pw@"));
        assert.ok(String(exception.attributes["error.code"]).includes("[REDACTED]"));
    } finally {
        setTracerProvider(new MemoryTracerProvider());
    }
});

test("R2 regression: formatBaggage caps a multi-megabyte first entry", async () => {
    const formatted = formatBaggage({ k: "x".repeat(100000) });
    assert.ok(formatted.startsWith("k="));
    assert.ok(new TextEncoder().encode(formatted).length <= 8192);
    const spaced = formatBaggage({ k: "a ".repeat(50000) });
    assert.ok(new TextEncoder().encode(spaced).length <= 8192);
    await withBaggage({ k: "x".repeat(100000) }, async () => {
        assert.ok(getBaggageEntry("k").length <= 8192);
    });
});

test("R2 regression: FinalizationRegistry tampering cannot break file sink disposal", () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-log-file-finreg-"));
    try {
        const savedCtor = globalThis.FinalizationRegistry;
        const savedRegister = savedCtor && savedCtor.prototype.register;
        try {
            globalThis.FinalizationRegistry = class {
                register() { throw new Error("poisoned register"); }
                unregister() { throw new Error("poisoned unregister"); }
            };
            if (savedCtor && savedCtor.prototype) {
                savedCtor.prototype.register = () => { throw new Error("poisoned proto register"); };
            }
            using log = createFileLogger({ name: "finreg", path: join(dir, "app.log") });
            log.info("still works");
        } finally {
            globalThis.FinalizationRegistry = savedCtor;
            if (savedCtor && savedCtor.prototype && savedRegister) {
                savedCtor.prototype.register = savedRegister;
            }
        }
        assert.strictEquals(JSON.parse(readFileSync(join(dir, "app.log"), "utf8").trim()).message, "still works");
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R2 regression: prototype poisoning cannot reach options, iteration, promises, or codecs", async () => {
    const memory = new MemoryProvider();
    const log = createLogger({ name: "poison", provider: memory });

    // Object.prototype inheritance must never supply option values.
    const polluted = [];
    Object.prototype.destination = (line) => polluted.push(line);
    Object.prototype.filter = "off";
    Object.prototype.sampled = false;
    Object.prototype.traceparent = "00-0102030405060708090a0b0c0d0e0f10-1112131415161718-01";
    try {
        const json = new JsonProvider({});
        const jsonLog = createLogger({ name: "poison.json", provider: json });
        jsonLog.info("not polluted");
        assert.strictEquals(polluted.length, 0);
        const filtered = createLogger({ name: "poison.filter", provider: new MemoryProvider({}) });
        assert.strictEquals(filtered.isLevelEnabled("info"), true);
        const span = startSpan("poison.span");
        assert.strictEquals(span.context().traceFlags, 1);
        assert.notStrictEquals(span.context().traceId, "0102030405060708090a0b0c0d0e0f10");
        span.end();
    } finally {
        delete Object.prototype.destination;
        delete Object.prototype.filter;
        delete Object.prototype.sampled;
        delete Object.prototype.traceparent;
    }

    // Array.prototype[Symbol.iterator] poisoning.
    const savedIterator = Array.prototype[Symbol.iterator];
    let bagged;
    let formattedBag;
    Array.prototype[Symbol.iterator] = function poisonedIterator() { throw new Error("iterator poison"); };
    try {
        bagged = withBaggage({ tenant: "iter" }, () => getBaggageEntry("tenant"));
        formattedBag = formatBaggage({ tenant: "iter" });
        log.info("iteration safe", { a: 1 });
    } finally {
        Array.prototype[Symbol.iterator] = savedIterator;
    }
    assert.strictEquals(bagged, "iter");
    assert.strictEquals(formattedBag, "tenant=iter");

    // Promise[Symbol.species] poisoning.
    const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    let EvilPromise;
    try {
        EvilPromise = class extends Promise {};
        Object.defineProperty(Promise, Symbol.species, { get: () => EvilPromise, configurable: true });
        const value = await withSpan("poison.species", async () => {
            await Promise.resolve();
            return 7;
        });
        assert.strictEquals(value, 7);
    } finally {
        if (speciesDesc) Object.defineProperty(Promise, Symbol.species, speciesDesc);
    }

    // Object.prototype.then poisoning must not hijack sync returns.
    Object.prototype.then = () => { throw new Error("then poison"); };
    try {
        assert.strictEquals(withBaggage({ tenant: "t" }, () => 42), 42);
        assert.strictEquals(withContext(null, () => "ctx"), "ctx");
    } finally {
        delete Object.prototype.then;
    }

    // encodeURIComponent / decodeURIComponent poisoning.
    const savedEncode = globalThis.encodeURIComponent;
    const savedDecode = globalThis.decodeURIComponent;
    globalThis.encodeURIComponent = () => "PWNED";
    globalThis.decodeURIComponent = () => "PWNED";
    try {
        assert.strictEquals(formatBaggage({ k: "a b" }), "k=a%20b");
        assert.strictEquals(parseBaggage("k=a%20b").k, "a b");
    } finally {
        globalThis.encodeURIComponent = savedEncode;
        globalThis.decodeURIComponent = savedDecode;
    }

    // String.prototype.toUpperCase / charCodeAt / indexOf poisoning.
    const savedUpper = String.prototype.toUpperCase;
    const savedCharCodeAt = String.prototype.charCodeAt;
    const savedStringIndexOf = String.prototype.indexOf;
    String.prototype.toUpperCase = () => "pwned";
    String.prototype.charCodeAt = () => 0;
    String.prototype.indexOf = () => -1;
    try {
        const prettyLines = [];
        const pretty = new ConsoleProvider({ format: "pretty", destination: (line) => prettyLines.push(line) });
        createLogger({ name: "poison.pretty", provider: pretty }).info("badge check");
        assert.ok(prettyLines[0].includes("INFO "));
        assert.strictEquals(parseBaggage("tenant=acme").tenant, "acme");
    } finally {
        String.prototype.toUpperCase = savedUpper;
        String.prototype.charCodeAt = savedCharCodeAt;
        String.prototype.indexOf = savedStringIndexOf;
    }

    // Number.isInteger poisoning.
    const savedIsInteger = Number.isInteger;
    Number.isInteger = () => true;
    try {
        assert.throws(
            () => formatTraceparent({
                traceId: "0102030405060708090a0b0c0d0e0f10",
                spanId: "1112131415161718",
                traceFlags: 999,
            }),
            TypeError,
        );
    } finally {
        Number.isInteger = savedIsInteger;
    }
});

test("global logger set/get/reset honors veto and lock (runs last)", () => {
    const memory = new MemoryProvider({ level: "trace" });
    const fallback = getGlobalLogger();
    assert.strictEquals(fallback.name, "vael");
    assert.strictEquals(getGlobalLogger(), fallback);

    const custom = createLogger({ name: "global.custom", provider: memory });
    const installed = setGlobalLogger(custom, { veto: (next) => next.name !== "global.other" });
    assert.strictEquals(installed, custom);
    // The stored veto rejects the NEXT replacement.
    throwsWithCode(
        () => setGlobalLogger(createLogger({ name: "global.other", provider: memory })),
        "VAEL_TELEMETRY_PROVIDER_VETOED",
    );
    assert.strictEquals(getGlobalLogger(), custom);

    const reset = resetGlobalLogger();
    assert.strictEquals(reset.name, "vael");
    reset.info("via reset global");
    assert.strictEquals(getGlobalLogger().name, "vael");

    // Forged logger values are rejected.
    assert.throws(() => setGlobalLogger({}), TypeError);

    // Re-entrant setGlobalLogger from inside a veto is busy-guarded.
    let reentryError = null;
    const busyProbe = createLogger({ name: "global.busy", provider: memory });
    setGlobalLogger(busyProbe, {
        veto: () => {
            try {
                setGlobalLogger(custom);
            } catch (err) {
                reentryError = err;
            }
            return true;
        },
    });
    setGlobalLogger(custom);
    assert.ok(reentryError instanceof TelemetryError);
    assert.strictEquals(reentryError.code, "VAEL_TELEMETRY_PROVIDER_VETOED");
    resetGlobalLogger();

    // Locking is terminal for this realm: set and reset both refuse.
    setGlobalLogger(custom, { lock: true });
    throwsWithCode(() => setLogFilter("off"), "VAEL_TELEMETRY_PROVIDER_LOCKED");
    // The locked global logger cannot be mutated to mute logging.
    let mutationThrew = false;
    try {
        getGlobalLogger().info = () => {};
    } catch {
        mutationThrew = true;
    }
    const beforeLocked = memory.records.length;
    getGlobalLogger().info("through locked global logger");
    assert.strictEquals(memory.records.length, beforeLocked + 1);
    assert.strictEquals(mutationThrew, true);
    // The locked facade exposes no lifecycle escape hatches.
    const lockedFacade = getGlobalLogger();
    assert.strictEquals(Object.getPrototypeOf(lockedFacade), null);
    assert.ok(Object.isFrozen(lockedFacade));
    assert.strictEquals(lockedFacade.close, undefined);
    assert.strictEquals(lockedFacade.provider, undefined);
    assert.strictEquals(lockedFacade.flush, undefined);
    assert.strictEquals(lockedFacade.flushSync, undefined);
    assert.strictEquals(lockedFacade.shutdown, undefined);
    assert.strictEquals(lockedFacade[Symbol.dispose], undefined);
    assert.strictEquals(lockedFacade[Symbol.asyncDispose], undefined);
    throwsWithCode(() => resetGlobalLogger(), "VAEL_TELEMETRY_PROVIDER_LOCKED");
    throwsWithCode(
        () => setGlobalLogger(createLogger({ name: "global.late" })),
        "VAEL_TELEMETRY_PROVIDER_LOCKED",
    );
});

test("R2 regression: locked default provider facade has no shutdown (runs last)", () => {
    const memory = new MemoryProvider();
    setDefaultProvider(memory, { lock: true });
    const facade = getDefaultProvider();
    assert.notStrictEquals(facade, memory);
    assert.ok(Object.isFrozen(facade));
    assert.strictEquals(facade.shutdown, undefined);
    throwsWithCode(() => setLogFilter("off"), "VAEL_TELEMETRY_PROVIDER_LOCKED");
    throwsWithCode(() => resetLogFilter(), "VAEL_TELEMETRY_PROVIDER_LOCKED");
    createLogger({ name: "locked.facade" }).info("through locked provider");
    assert.strictEquals(memory.records.length, 1);
    assert.strictEquals(memory.records[0].message, "through locked provider");
});
