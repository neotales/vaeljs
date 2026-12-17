import test from "vael:test";
import assert from "vael:assert";
import * as fmt from "vael:fmt";
import * as fmtPrintf from "vael:fmt/printf";
import * as fmtInspect from "vael:fmt/inspect";
import * as fmtStrip from "vael:fmt/strip-ansi-code";
import * as fmtBytes from "vael:fmt/bytes";
import * as fmtDuration from "vael:fmt/duration";
import {
    echo,
    echof,
    errorf,
    inspect,
    print,
    printf,
    setNoColor,
    sprintf,
    stripAnsiCode,
} from "vael:fmt";
import { format as formatBytes } from "vael:fmt/bytes";
import { format as formatDuration } from "vael:fmt/duration";

test("vael:fmt and all 5 subpaths match frozen exports and function identity", async () => {
    const list = Vael.getBuiltInModulesList();
    const specifiers = [
        "vael:fmt",
        "vael:fmt/printf",
        "vael:fmt/inspect",
        "vael:fmt/strip-ansi-code",
        "vael:fmt/bytes",
        "vael:fmt/duration",
    ];
    for (const spec of specifiers) {
        assert.ok(list.includes(spec), `${spec} missing from Vael.getBuiltInModulesList()`);
        assert.ok(!list.includes(spec.slice("vael:".length)), `bare ${spec} listed`);
    }

    const expectedMap = {
        "vael:fmt": {
            ns: fmt,
            dyn: await import("vael:fmt"),
            keys: [
                "echo",
                "echof",
                "eerrorf",
                "eprint",
                "eprintf",
                "errorf",
                "formatBytes",
                "formatDuration",
                "inspect",
                "print",
                "printf",
                "setNoColor",
                "sprintf",
                "stripAnsiCode",
                "write",
                "writeLine",
            ],
        },
        "vael:fmt/printf": {
            ns: fmtPrintf,
            dyn: await import("vael:fmt/printf"),
            keys: [
                "echo",
                "echof",
                "eerrorf",
                "eprint",
                "eprintf",
                "errorf",
                "print",
                "printf",
                "setNoColor",
                "sprintf",
                "write",
                "writeLine",
            ],
        },
        "vael:fmt/inspect": {
            ns: fmtInspect,
            dyn: await import("vael:fmt/inspect"),
            keys: ["inspect", "setNoColor"],
        },
        "vael:fmt/strip-ansi-code": {
            ns: fmtStrip,
            dyn: await import("vael:fmt/strip-ansi-code"),
            keys: ["stripAnsiCode"],
        },
        "vael:fmt/bytes": {
            ns: fmtBytes,
            dyn: await import("vael:fmt/bytes"),
            keys: ["format", "formatBytes"],
        },
        "vael:fmt/duration": {
            ns: fmtDuration,
            dyn: await import("vael:fmt/duration"),
            keys: ["format", "formatDuration"],
        },
    };

    for (const [spec, { ns, dyn, keys }] of Object.entries(expectedMap)) {
        const reg = Vael.getBuiltInModule(spec);
        assert.ok(reg !== undefined && typeof reg === "object", `${spec} registry missing`);
        assert.strictEquals(Vael.getBuiltInModule(spec), reg);
        assert.strictEquals(Object.isFrozen(reg), true, `${spec} registry must be frozen`);
        assert.strictEquals(Object.isExtensible(ns), false, `${spec} namespace must be sealed`);
        assert.ok(ns !== reg, `${spec} namespace must be distinct from registry`);
        assert.strictEquals(dyn, ns, `${spec} dynamic import must match namespace`);
        assert.ok(!("default" in ns), `${spec} must not have a default export`);
        assert.ok(!("default" in reg), `${spec} registry must not have a default export`);
        assert.equals(Object.keys(ns).sort(), keys);
        assert.equals(Object.keys(reg).sort(), keys);
        for (const name of keys) {
            assert.strictEquals(ns[name], reg[name]);
            assert.strictEquals(typeof reg[name], "function");
        }
    }

    // Cross-module identity between vael:fmt and focused subpaths
    assert.strictEquals(sprintf, fmtPrintf.sprintf);
    assert.strictEquals(printf, fmtPrintf.printf);
    assert.strictEquals(print, fmtPrintf.print);
    assert.strictEquals(echo, fmtPrintf.echo);
    assert.strictEquals(echof, fmtPrintf.echof);
    assert.strictEquals(errorf, fmtPrintf.errorf);
    assert.strictEquals(setNoColor, fmtPrintf.setNoColor);
    assert.strictEquals(inspect, fmtInspect.inspect);
    assert.strictEquals(stripAnsiCode, fmtStrip.stripAnsiCode);
    assert.strictEquals(formatBytes, fmtBytes.format);
    assert.strictEquals(formatDuration, fmtDuration.format);
});

test("sprintf supports core POSIX/Go verbs, flags, width, precision, and positionals", () => {
    assert.strictEquals(sprintf("literal %% %s!", "ok"), "literal % ok!");
    assert.strictEquals(sprintf("%s %d %b %o %x %X", "v", 42, 7, 9, 255, 255), "v 42 111 11 ff FF");
    assert.strictEquals(sprintf("%#b %#o %#x %#X", 4, 123, 123, 123), "0b100 0173 0x7b 0X7B");
    assert.strictEquals(sprintf("%x % X", "abc", "xyz"), "616263 78 79 7A");

    assert.strictEquals(sprintf("%f %.2f %F", 4, 3.14159, -4.1), "4.000000 3.14 -4.100000");
    assert.strictEquals(sprintf("%e %E %g %G", 4, 4, 1234.5678e3, -1e-9), "4.000000e+00 4.000000E+00 1.23457e+06 -1E-09");
    assert.strictEquals(sprintf("%t %t %t", true, 0, null), "true false false");
    assert.strictEquals(sprintf("%c %c", 0x31, 0x1f4a9), "1 💩");

    assert.strictEquals(sprintf("%T %T %T", 123, "abc", {}), "number string object");
    assert.strictEquals(sprintf("%j", { a: 1, b: [true, "x"] }), '{"a":1,"b":[true,"x"]}');
    assert.strictEquals(sprintf("%v", { a: 1 }), "[object Object]");
    assert.strictEquals(sprintf("%.10v", { a: 1 }), "[object Ob");
    assert.strictEquals(sprintf("%#v", { a: { b: 1 } }), "{ a: { b: 1 } }");
    assert.strictEquals(sprintf("%#.0v", { a: { b: 1 } }), "{ a: [Object] }");

    // Width, padding, alignment, sign flags, ANSI-aware %s width
    assert.strictEquals(sprintf("%5s|%-5s|%04s", "a", "a", "a"), "    a|a    |000a");
    assert.strictEquals(sprintf("%+5d|%+05d|%-+5d|% d", 7, 7, 7, 7), "   +7|+0007|+7   | 7");
    assert.strictEquals(sprintf("%4s", "\x1b[31mfoo\x1b[39m"), " \x1b[31mfoo\x1b[39m");

    // Dynamic * width/precision and Go 1-based positional arguments
    assert.strictEquals(sprintf("%*.*f", 6, 2, 3.5), "  3.50");
    assert.strictEquals(sprintf("%[2]s %[1]s", "World", "Hello"), "Hello World");
    assert.strictEquals(
        sprintf("dec[%d]=%d hex[%[1]d]=%#x oct[%[1]d]=%#o %s", 1, 255, "Third"),
        "dec[1]=255 hex[1]=0xff oct[1]=0377 Third",
    );
    assert.strictEquals(sprintf("%[2]*.[1]*[3]d", 3, 5, 9), "  009");
    assert.strictEquals(sprintf("%[2]*.[1]*d", 3, 5), "  005");
    assert.strictEquals(sprintf("%<.2f", [1.2345, 0.98765]), "[ 1.23, 0.99 ]");
});

test("sprintf error markers and errorf", () => {
    assert.strictEquals(sprintf("A %h", ""), "A %!(BAD VERB 'h')");
    assert.strictEquals(sprintf("%d %f A", 1), "1 %!(MISSING 'f') A");
    assert.strictEquals(sprintf("A", "x", 2), "A%!(EXTRA ''x'' '2')");
    assert.strictEquals(sprintf("%*.2f", "a", 1.1), "%!(BAD WIDTH 'a')");
    assert.strictEquals(sprintf("%.*f", "a", 1.1), "%!(BAD PREC 'a')");
    assert.strictEquals(sprintf("%[5]f"), "%!(BAD INDEX)");

    const err = errorf("Config %s not found at line %d", "vael.jsonc", 42);
    assert.ok(err instanceof Error);
    assert.strictEquals(err.message, "Config vael.jsonc not found at line 42");
});

test("setNoColor toggles %i / %I output cleanly", () => {
    try {
        setNoColor(true);
        const plain = sprintf("%I", { a: 1, b: "two" });
        assert.strictEquals(plain, "{ a: 1, b: 'two' }");
        assert.ok(!plain.includes("\x1b["));

        const multiline = sprintf("%i", { a: 1 });
        assert.strictEquals(multiline, "{\n  a: 1\n}");

        setNoColor(false);
        const afterCompact = sprintf("%I", { a: 1 });
        assert.strictEquals(stripAnsiCode(afterCompact), "{ a: 1 }");
        const afterMultiline = sprintf("%i", { a: 1 });
        assert.strictEquals(stripAnsiCode(afterMultiline), "{\n  a: 1\n}");
    } finally {
        setNoColor(false);
    }
});

test("inspect formats primitives, collections, special objects, circular refs, and options", () => {
    assert.strictEquals(inspect(undefined), "undefined");
    assert.strictEquals(inspect(null), "null");
    assert.strictEquals(inspect(true), "true");
    assert.strictEquals(inspect(false), "false");
    assert.strictEquals(inspect(42), "42");
    assert.strictEquals(inspect(-0), "-0");
    assert.strictEquals(inspect(NaN), "NaN");
    assert.strictEquals(inspect(Infinity), "Infinity");
    assert.strictEquals(inspect(1n), "1n");
    assert.strictEquals(inspect(Symbol("tag")), "Symbol(tag)");
    assert.strictEquals(inspect("a\n'b"), "'a\\n\\'b'");

    assert.strictEquals(inspect([1, "two", [3]]), "[ 1, 'two', [ 3 ] ]");
    assert.strictEquals(inspect({ a: 1, b: { c: "hi" } }), "{ a: 1, b: { c: 'hi' } }");
    assert.strictEquals(inspect(new Map([["x", 1]])), "Map(1) { 'x' => 1 }");
    assert.strictEquals(inspect(new Set([1, 2])), "Set(2) { 1, 2 }");
    assert.strictEquals(inspect(new Date("2024-01-15T00:00:00.000Z")), "2024-01-15T00:00:00.000Z");
    assert.strictEquals(inspect(/test/gi), "/test/gi");
    assert.strictEquals(inspect(new Error("boom")), "Error: boom");

    const bytes = new Uint8Array([1, 2, 3]);
    const inspectedBytes = inspect(bytes);
    assert.strictEquals(typeof inspectedBytes, "string");
    assert.ok(inspectedBytes.includes("1") && inspectedBytes.includes("2") && inspectedBytes.includes("3"));

    const circular = { name: "root" };
    circular.self = circular;
    const circOut = inspect(circular);
    assert.ok(circOut.includes("[Circular]"));

    assert.strictEquals(inspect({ a: { b: 1 } }, { depth: 0 }), "{ a: [Object] }");
    assert.strictEquals(inspect({ b: 1, a: 2 }, { sorted: true }), "{ a: 2, b: 1 }");
    assert.strictEquals(inspect({ a: 1 }, { colors: false }).includes("\x1b["), false);
    assert.strictEquals(typeof inspect({ a: 1 }, { colors: true }), "string");
    assert.strictEquals(
        inspect({ a: 1, b: 2 }, { compact: false }),
        "{\n  a: 1,\n  b: 2\n}",
    );
    assert.strictEquals(
        inspect({ alpha: "one", beta: "two" }, { compact: true, breakLength: 10 }),
        "{ alpha: 'one', beta: 'two' }",
    );
});

test("stripAnsiCode removes SGR, CSI, and OSC sequences", () => {
    assert.strictEquals(stripAnsiCode(""), "");
    assert.strictEquals(stripAnsiCode("Hello, World!"), "Hello, World!");
    assert.strictEquals(stripAnsiCode("\x1b[31mRed\x1b[0m and \x1b[32mGreen\x1b[0m"), "Red and Green");
    assert.strictEquals(stripAnsiCode("\x1b[1;31mBold Red\x1b[0m"), "Bold Red");
    assert.strictEquals(stripAnsiCode("\x1b[38;5;196m256\x1b[0m"), "256");
    assert.strictEquals(stripAnsiCode("\x1b[38;2;255;0;0mRGB\x1b[0m"), "RGB");
    assert.strictEquals(stripAnsiCode("\x1b[2A\x1b[2JAfter"), "After");
    assert.strictEquals(stripAnsiCode("\x1b]0;Title\x07Done"), "Done");
    assert.strictEquals(stripAnsiCode("\x1b[34m日本語 🎉\x1b[0m"), "日本語 🎉");
});

test("vael:fmt/bytes format handles SI, binary IEC, signed, bits, precision, and validation", () => {
    assert.strictEquals(formatBytes(0), "0 B");
    assert.strictEquals(formatBytes(999), "999 B");
    assert.strictEquals(formatBytes(1000), "1 kB");
    assert.strictEquals(formatBytes(1500000), "1.5 MB");
    assert.strictEquals(formatBytes(1024, { binary: true }), "1 kiB");
    assert.strictEquals(formatBytes(1025, { binary: true }), "1 kiB");
    assert.strictEquals(formatBytes(1025, { bits: true, binary: true }), "1 kibit");
    assert.strictEquals(formatBytes(1001, { bits: true }), "1 kbit");

    assert.strictEquals(formatBytes(-0.4), "-0.4 B");
    assert.strictEquals(formatBytes(-1001), "-1 kB");
    assert.strictEquals(formatBytes(42, { signed: true }), "+42 B");
    assert.strictEquals(formatBytes(-13, { signed: true }), "-13 B");
    assert.strictEquals(formatBytes(0, { signed: true }), " 0 B");

    assert.strictEquals(formatBytes(1900, { maximumFractionDigits: 1 }), "1.9 kB");
    assert.strictEquals(formatBytes(1900, { minimumFractionDigits: 3 }), "1.900 kB");
    assert.strictEquals(
        formatBytes(32768, { minimumFractionDigits: 2, maximumFractionDigits: 3, binary: true }),
        "32.00 kiB",
    );

    for (const bad of [NaN, Infinity, -Infinity, "1", null, true]) {
        assert.throws(() => formatBytes(bad), TypeError);
    }
});

test("vael:fmt/duration format handles narrow, full, digital, ignoreZero, and validation", () => {
    assert.strictEquals(formatDuration(0), "0d 0h 0m 0s 0ms 0µs 0ns");
    assert.strictEquals(formatDuration(0, { ignoreZero: true }), "");
    assert.strictEquals(formatDuration(0, { style: "digital" }), "00:00:00:00:000:000:000");

    assert.strictEquals(formatDuration(1000), "0d 0h 0m 1s 0ms 0µs 0ns");
    assert.strictEquals(formatDuration(1000, { ignoreZero: true }), "1s");
    assert.strictEquals(formatDuration(1000, { style: "full", ignoreZero: true }), "1 second");

    assert.strictEquals(formatDuration(90061001, { ignoreZero: true }), "1d 1h 1m 1s 1ms");
    assert.strictEquals(
        formatDuration(90061001, { style: "full", ignoreZero: true }),
        "1 day, 1 hour, 1 minute, 1 second, 1 millisecond",
    );
    assert.strictEquals(formatDuration(90061001, { style: "digital" }), "01:01:01:01:001:000:000");
    assert.strictEquals(
        formatDuration(90061001, { style: "digital", ignoreZero: true }),
        "01:01:01:01:001",
    );

    assert.strictEquals(formatDuration(-99674, { style: "digital" }), "00:00:01:39:674:000:000");
    assert.strictEquals(formatDuration(16.342, { ignoreZero: true }), "16ms 342µs");

    assert.throws(() => formatDuration(1000, { style: "short" }), TypeError);
    assert.throws(() => formatDuration(1000, { style: "invalid" }), TypeError);
    assert.throws(() => formatDuration("1000"), TypeError);
    assert.throws(() => formatDuration(NaN), RangeError);
    assert.throws(() => formatDuration(Infinity), RangeError);
    assert.throws(() => formatDuration(-Infinity), RangeError);

    // Large finite values must not produce NaNµs / NaNns
    const huge = formatDuration(1e21);
    assert.ok(!huge.includes("NaN"), `unexpected NaN in large duration: ${huge}`);
    assert.ok(huge.endsWith("0µs 0ns"), `unexpected tail in large duration: ${huge}`);
});

test("security & validation regressions: Object.prototype pollution, constructor getter, setNoColor, options", () => {
    // 1. Object.prototype pollution must not alter inspect, bytes.format, duration.format, or %v/%i
    Object.prototype.compact = false;
    Object.prototype.colors = true;
    Object.prototype.bits = true;
    Object.prototype.binary = true;
    Object.prototype.style = "full";
    Object.prototype.ignoreZero = true;
    Object.prototype.getters = true;
    try {
        assert.strictEquals(inspect({ a: 1 }), "{ a: 1 }");
        assert.strictEquals(formatBytes(1000), "1 kB");
        assert.strictEquals(formatDuration(1000), "0d 0h 0m 1s 0ms 0µs 0ns");
        assert.strictEquals(sprintf("%#v", { a: 1 }), "{ a: 1 }");
    } finally {
        delete Object.prototype.compact;
        delete Object.prototype.colors;
        delete Object.prototype.bits;
        delete Object.prototype.binary;
        delete Object.prototype.style;
        delete Object.prototype.ignoreZero;
        delete Object.prototype.getters;
    }

    // 2. constructor getter must not be invoked when getters: false
    let ctorGetterCalled = false;
    const tricky = { x: 1 };
    Object.defineProperty(tricky, "constructor", {
        get() {
            ctorGetterCalled = true;
            return function Evil() {};
        },
        enumerable: false,
    });
    const inspectedTricky = inspect(tricky, { getters: false });
    assert.strictEquals(ctorGetterCalled, false);
    assert.strictEquals(inspectedTricky, "{ x: 1 }");

    // 3. sparse array with polluted Array.prototype must still show <empty>
    const sparse = [, 2];
    Array.prototype[0] = "polluted";
    try {
        assert.strictEquals(inspect(sparse), "[ <1 empty item>, 2 ]");
    } finally {
        delete Array.prototype[0];
    }

    // 4. setNoColor rejects non-booleans
    for (const bad of [0, 1, "true", null, undefined, {}]) {
        assert.throws(() => setNoColor(bad), TypeError);
    }

    // 5. non-plain options rejected with TypeError
    for (const badOpts of [null, [], "x", 42, true]) {
        assert.throws(() => inspect({}, badOpts), TypeError);
        assert.throws(() => formatBytes(100, badOpts), TypeError);
        assert.throws(() => formatDuration(100, badOpts), TypeError);
    }

    // 6. formatBytes rejects invalid fraction digit bounds on default deterministic path
    for (const badFrac of [
        { minimumFractionDigits: -1 },
        { maximumFractionDigits: 21 },
        { minimumFractionDigits: 1.5 },
        { minimumFractionDigits: 3, maximumFractionDigits: 2 },
    ]) {
        assert.throws(() => formatBytes(1500, badFrac), RangeError);
    }
});

test("inspect handles sparse arrays without linear hole scanning", () => {
    const sparse = [];
    sparse.length = 4294967295;
    const started = Date.now();
    const sparseOut = inspect(sparse, { iterableLimit: Infinity });
    const sparsePrintf = sprintf("%I", sparse);
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 2000, `sparse array inspection took ${elapsed}ms`);
    assert.ok(sparseOut.includes("empty item"), `sparse output missing holes: ${sparseOut}`);
    assert.ok(
        sparseOut.includes("more item(s)"),
        `sparse output missing overflow marker: ${sparseOut}`,
    );
    assert.ok(sparsePrintf.length < 100000, "sparse %I output must stay bounded");

    const tail = [];
    tail.length = 4294967295;
    tail[4294967294] = "last";
    const tailStarted = Date.now();
    const tailOut = inspect(tail);
    const tailElapsed = Date.now() - tailStarted;
    assert.ok(tailElapsed < 2000, `sparse tail inspection took ${tailElapsed}ms`);
    assert.strictEquals(tailOut, "[ <100 empty items>, ... 4294967195 more item(s) ]");
});

test("inspect renders small shared references normally and bounds 21-level diamond DAGs", () => {
    const shared = { x: 1 };
    assert.strictEquals(
        inspect({ a: shared, b: shared }),
        "{ a: { x: 1 }, b: { x: 1 } }",
    );
    assert.strictEquals(
        inspect({ a: { x: 1 }, b: { x: 1 } }),
        "{ a: { x: 1 }, b: { x: 1 } }",
    );

    let node = { v: 1 };
    for (let i = 0; i < 21; i++) node = { l: node, r: node };

    setNoColor(true);
    try {
        const started = Date.now();
        const out = inspect(node, { depth: Infinity, iterableLimit: Infinity });
        const printOut = sprintf("%I", node);
        const elapsed = Date.now() - started;
        assert.ok(elapsed < 2000, `21-level diamond DAG took ${elapsed}ms`);
        assert.ok(out.length < 100000, `diamond output too large: ${out.length}`);
        assert.ok(printOut.length < 100000, `%I diamond output too large: ${printOut.length}`);
        assert.ok(out.includes("[Ref]"), "revisited DAG nodes must collapse to [Ref]");
    } finally {
        setNoColor(false);
    }
});

test("inspect and %I/%i bound DAG expansion, depth, and output budgets", () => {
    let node = { v: 1 };
    for (let i = 0; i < 20; i++) node = { l: node, r: node };

    const started = Date.now();
    const out = sprintf("%I", node);
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 1000, `shared DAG formatting took ${elapsed}ms`);
    assert.ok(out.length < 100000, `shared DAG output too large: ${out.length}`);
    assert.ok(out.includes("[Ref]"), "shared reference must be truncated with [Ref]");

    let deep = 0;
    for (let i = 0; i < 2000; i++) deep = [deep];
    const deepOut = inspect(deep, { depth: Infinity });
    assert.strictEquals(typeof deepOut, "string");
    assert.ok(deepOut.length < 100000, "deep inspect output must stay bounded");

    setNoColor(true);
    try {
        const deepPrintf = sprintf("%I", deep);
        assert.ok(deepPrintf.length < 100000, "deep %I output must stay bounded");
        const deepMultiline = sprintf("%i", deep);
        assert.ok(deepMultiline.length < 100000, "deep %i output must stay bounded");
    } finally {
        setNoColor(false);
    }
});

test("unterminated OSC and DCS stripping is linear-time", () => {
    for (const unit of ["\x1b]", "\x1bP"]) {
        const payload = unit.repeat(8192); // 16 KiB of unterminated introducers
        const started = Date.now();
        const stripped = stripAnsiCode(payload);
        const elapsed = Date.now() - started;
        assert.strictEquals(stripped.includes("\x1b"), false);
        assert.strictEquals(stripped.length, 0);
        assert.ok(elapsed < 1000, `unterminated ANSI scan took ${elapsed}ms`);
    }
});

test("printf width and precision are bounded and negative * is handled", () => {
    assert.ok(sprintf("%99999999s", "x").startsWith("%!(BAD WIDTH"));
    assert.ok(sprintf("%*s", 1e8, "x").startsWith("%!(BAD WIDTH"));
    assert.ok(sprintf("%.2000000d", 5).startsWith("%!(BAD PREC"));
    assert.ok(sprintf("%.*f", 5e6, 1.5).startsWith("%!(BAD PREC"));
    assert.ok(sprintf("%.*f", NaN, 1.5).startsWith("%!(BAD PREC"));
    assert.ok(sprintf("%.*f", 1.5, 1.5).startsWith("%!(BAD PREC"));

    assert.strictEquals(sprintf("%.*f", -2, 3.14159), "%!(BAD PREC '-2')");
    assert.strictEquals(sprintf("%.*s", -3, "hello"), "%!(BAD PREC '-3')");
    assert.strictEquals(sprintf("%*s", -3, "hi"), "hi ");
});

test("inspect bounds array index scanning and printf %< sparse arrays", () => {
    const dense = new Array(200_000).fill(1);
    const denseStarted = Date.now();
    const denseOut = inspect(dense);
    const denseElapsed = Date.now() - denseStarted;
    assert.ok(denseElapsed < 500, `dense inspect took ${denseElapsed}ms`);
    assert.ok(denseOut.includes("1"));
    assert.ok(denseOut.includes("more item(s)"));

    const sparse = [];
    sparse.length = 4294967295;
    const sparseStarted = Date.now();
    const sparseOut = inspect(sparse, { iterableLimit: Infinity });
    const sparseElapsed = Date.now() - sparseStarted;
    assert.ok(sparseElapsed < 500, `sparse inspect took ${sparseElapsed}ms`);
    assert.ok(sparseOut.length < 100_000, `sparse output too large: ${sparseOut.length}`);

    const printfStarted = Date.now();
    const sparsePrintf = sprintf("%<.2f", sparse);
    const printfElapsed = Date.now() - printfStarted;
    assert.ok(printfElapsed < 500, `sparse %< took ${printfElapsed}ms`);
    assert.ok(
        sparsePrintf.length < 100_000,
        `sparse %< output too large: ${sparsePrintf.length}`,
    );

    const densePrintf = sprintf("%<.2f", dense);
    assert.ok(densePrintf.length < 200_000, "dense %< output must stay bounded");
    assert.ok(densePrintf.includes("more item(s)"));
});

test("inspect charges output budget before escaping large keys and strings", () => {
    const hugeEscape = '"'.repeat(2 * 1024 * 1024 + 1024);
    const started = Date.now();
    const strOut = inspect(hugeEscape, { colors: false });
    const keyObj = {};
    keyObj[hugeEscape] = 1;
    const keyOut = inspect(keyObj, { colors: false });
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 15000, `huge escaped inspect took ${elapsed}ms`);
    assert.ok(strOut.length <= 2 * 1024 * 1024, `string output too large: ${strOut.length}`);
    assert.ok(keyOut.length <= 2 * 1024 * 1024, `key output too large: ${keyOut.length}`);
});

test("printf %< bounds huge elements and reports accurate omitted counts", () => {
    const huge = sprintf("%<s", ["x".repeat(150_150)]);
    assert.ok(huge.length <= 100_000, `huge %< output too large: ${huge.length}`);
    assert.ok(huge.includes("more item(s)"), `huge %< missing marker: ${huge}`);
    assert.ok(huge.includes("... 1 more item(s)"), `huge %< wrong omitted count: ${huge}`);

    const budgetHit = sprintf("%<s", Array(3).fill("x".repeat(60_000)));
    assert.ok(budgetHit.length <= 100_000, `budget hit %< too large: ${budgetHit.length}`);
    assert.ok(
        budgetHit.includes("... 2 more item(s)"),
        `budget hit %< wrong omitted count: ${budgetHit.slice(-80)}`,
    );
    assert.ok(!budgetHit.includes("... 0 more item(s)"), "must not report zero omitted items");

    const hugeJson = sprintf("%<j", ["y".repeat(150_150)]);
    assert.ok(hugeJson.length <= 100_000, `huge %<j output too large: ${hugeJson.length}`);
    assert.ok(hugeJson.includes("more item(s)"), "huge %<j missing marker");
});

test("inspect marks top-level truncated strings and bounds huge errors and labels", () => {
    const maxChars = 2 * 1024 * 1024;
    const hugeString = "x".repeat(maxChars + 16);
    const strOut = inspect(hugeString, { colors: false });
    assert.ok(strOut.length <= maxChars, `truncated string too large: ${strOut.length}`);
    assert.ok(
        strOut.endsWith("... (truncated)"),
        "truncated top-level string must end with marker",
    );

    const hugeError = new Error("m".repeat(maxChars + 1024));
    hugeError.name = "E".repeat(maxChars + 1024);
    const errStarted = Date.now();
    const errOut = inspect(hugeError, { colors: false });
    const errElapsed = Date.now() - errStarted;
    assert.ok(errElapsed < 5000, `huge Error inspect took ${errElapsed}ms`);
    assert.ok(errOut.length <= maxChars, `huge Error output too large: ${errOut.length}`);
    assert.ok(errOut.endsWith("... (truncated)"), "huge Error output must be marked truncated");

    const Ctor = function Ctor() {};
    Object.defineProperty(Ctor, "name", { value: "C".repeat(maxChars + 1024) });
    const instance = Object.create(Ctor.prototype);
    const ctorStarted = Date.now();
    const ctorOut = inspect(instance, { colors: false });
    const ctorElapsed = Date.now() - ctorStarted;
    assert.ok(ctorElapsed < 5000, `huge constructor label inspect took ${ctorElapsed}ms`);
    assert.ok(ctorOut.length <= maxChars, `huge constructor output too large: ${ctorOut.length}`);
    assert.ok(
        ctorOut.endsWith("... (truncated)"),
        "huge constructor output must be marked truncated",
    );
});

test("printf %<x and %<j bound huge elements before encoding", () => {
    const hugeHex = "ab".repeat(1_000_000);
    const hexStarted = Date.now();
    const hexOut = sprintf("%<x", [hugeHex, "ok"]);
    const hexElapsed = Date.now() - hexStarted;
    assert.ok(hexOut.length <= 100_000, `huge %<x output too large: ${hexOut.length}`);
    assert.ok(hexOut.includes("... 2 more item(s)"), "huge %<x missing accurate marker");
    assert.ok(hexElapsed < 5000, `huge %<x took ${hexElapsed}ms`);

    const hugeUpper = sprintf("%<X", [hugeHex]);
    assert.ok(hugeUpper.length <= 100_000, `huge %<X output too large: ${hugeUpper.length}`);
    assert.ok(hugeUpper.includes("... 1 more item(s)"), "huge %<X missing marker");

    const hugeObject = { data: "y".repeat(1_000_000), extra: { nested: [1, 2, 3] } };
    const jsonStarted = Date.now();
    const jsonOut = sprintf("%<j", [hugeObject, 1]);
    const jsonElapsed = Date.now() - jsonStarted;
    assert.ok(jsonOut.length <= 100_000, `huge %<j output too large: ${jsonOut.length}`);
    assert.ok(jsonOut.includes("... 2 more item(s)"), "huge %<j missing accurate marker");
    assert.ok(jsonElapsed < 5000, `huge %<j took ${jsonElapsed}ms`);

    assert.strictEquals(
        sprintf("%<j", [{ a: 1, b: [true, "x"] }]),
        '[ {"a":1,"b":[true,"x"]} ]',
    );
    assert.strictEquals(sprintf("%<j", [undefined]), "[ undefined ]");
});

test("inspect bounds huge symbol descriptions before building labels", () => {
    const maxChars = 2 * 1024 * 1024;
    const sym = Symbol("s".repeat(maxChars + 1024));
    const started = Date.now();
    const valueOut = inspect(sym, { colors: false });
    const keyObj = {};
    keyObj[sym] = 1;
    const keyOut = inspect(keyObj, { colors: false, showHidden: true });
    const elapsed = Date.now() - started;
    assert.ok(elapsed < 5000, `huge symbol inspect took ${elapsed}ms`);
    assert.ok(valueOut.length <= maxChars, `symbol value too large: ${valueOut.length}`);
    assert.ok(keyOut.length <= maxChars, `symbol key too large: ${keyOut.length}`);
    assert.ok(valueOut.startsWith("Symbol("), "symbol value prefix must be preserved");
    assert.ok(
        valueOut.endsWith("... (truncated)"),
        "huge symbol value must be marked truncated",
    );
    assert.ok(
        keyOut.endsWith("... (truncated)"),
        "huge symbol key must be marked truncated",
    );
});

test("inspect handles non-string Error fields without coercion", () => {
    const err = new Error("message");
    let coerced = false;
    err.message = {
        toString() {
            coerced = true;
            throw new Error("message must not be coerced");
        },
    };
    const out = inspect(err, { colors: false });
    assert.strictEquals(coerced, false);
    assert.ok(out.startsWith("Error: "), `unexpected error output: ${out}`);

    const huge = new Error();
    huge.name = {
        toString() {
            coerced = true;
            return "x";
        },
    };
    huge.message = { nested: "z".repeat(100_000) };
    const started = Date.now();
    const hugeOut = inspect(huge, { colors: false });
    const elapsed = Date.now() - started;
    assert.strictEquals(coerced, false);
    assert.ok(hugeOut.length <= 2 * 1024 * 1024, `huge error output too large: ${hugeOut.length}`);
    assert.ok(elapsed < 5000, `non-string huge error inspect took ${elapsed}ms`);
});

test("printf %<j matches JSON.stringify for boxed primitives and lone surrogates", () => {
    const values = [
        new Number(7),
        new Number(NaN),
        new String("fmt"),
        new String(""),
        new Boolean(false),
        new Boolean(true),
        "\uD800",
        "\uDC00",
        "a\uD800b",
        "\uD83D\uDE00",
    ];
    for (const value of values) {
        assert.strictEquals(
            sprintf("%<j", [value]),
            "[ " + JSON.stringify(value) + " ]",
            "boxed/string JSON parity failed",
        );
    }
    assert.strictEquals(sprintf("%<j", ["\uD800"]), '[ "\\ud800" ]');
    const nested = { value: new Number(7), text: new String("ok"), flag: new Boolean(false) };
    assert.strictEquals(sprintf("%<j", [nested]), "[ " + JSON.stringify(nested) + " ]");
});

test("printf %<j honors overridden boxed primitive coercion and BigInt.prototype.toJSON", () => {
    const num = new Number(1);
    num.valueOf = () => 42;
    assert.strictEquals(sprintf("%<j", [num]), "[ " + JSON.stringify(num) + " ]");
    assert.strictEquals(sprintf("%<j", [num]), "[ 42 ]");

    const str = new String("a");
    str.toString = () => "custom";
    assert.strictEquals(sprintf("%<j", [str]), "[ " + JSON.stringify(str) + " ]");
    assert.strictEquals(sprintf("%<j", [str]), '[ "custom" ]');

    // ToNumber must throw TypeError when a boxed Number's valueOf returns a BigInt.
    const boxedWithBigIntValueOf = new Number(1);
    boxedWithBigIntValueOf.valueOf = () => 1n;
    assert.throws(() => JSON.stringify(boxedWithBigIntValueOf), TypeError);
    assert.throws(() => sprintf("%<j", [boxedWithBigIntValueOf]), TypeError);

    // Boolean uses [[BooleanData]], not an overridden valueOf.
    const bool = new Boolean(false);
    bool.valueOf = () => true;
    assert.strictEquals(sprintf("%<j", [bool]), "[ false ]");

    try {
        BigInt.prototype.toJSON = function () {
            return "big:" + this.toString();
        };
        assert.strictEquals(sprintf("%<j", [1n]), "[ " + JSON.stringify(1n) + " ]");
        assert.strictEquals(sprintf("%<j", [1n]), '[ "big:1" ]');
    } finally {
        delete BigInt.prototype.toJSON;
    }
});

test("printf %<j bounds property visits for omitted getters", () => {
    const target = {};
    let getterCalls = 0;
    for (let i = 0; i < 200_000; i++) {
        Object.defineProperty(target, "k" + i, {
            enumerable: true,
            get() {
                getterCalls++;
                return undefined;
            },
        });
    }
    const started = Date.now();
    const out = sprintf("%<j", [target]);
    const elapsed = Date.now() - started;
    assert.ok(out.length <= 100_000, `getter object output too large: ${out.length}`);
    assert.ok(out.includes("more item(s)"), "getter object output must be marked truncated");
    assert.ok(getterCalls <= 4096, `invoked ${getterCalls} omitted getters`);
    assert.ok(elapsed < 5000, `getter object serialization took ${elapsed}ms`);
});

test("inspect sorts huge symbol keys with bounded descriptions", () => {
    const small = {};
    small[Symbol("b")] = 2;
    small[Symbol("a")] = 1;
    const sortedSmall = inspect(small, { colors: false, showHidden: true, sorted: true });
    assert.ok(
        sortedSmall.indexOf("Symbol(a)") < sortedSmall.indexOf("Symbol(b)"),
        `symbol keys not sorted: ${sortedSmall}`,
    );

    const maxChars = 2 * 1024 * 1024;
    const hugeA = Symbol("a".repeat(maxChars + 1024));
    const hugeB = Symbol("b".repeat(maxChars + 1024));
    const hugeKeys = { [hugeB]: 2, [hugeA]: 1 };
    const started = Date.now();
    const out = inspect(hugeKeys, { colors: false, showHidden: true, sorted: true });
    const elapsed = Date.now() - started;
    assert.ok(out.length <= maxChars, `huge symbol keys output too large: ${out.length}`);
    assert.ok(elapsed < 5000, `huge symbol key sort took ${elapsed}ms`);
});

test("inspect does not coerce non-string Function name or huge BigInt", () => {
    let coerced = false;
    function fn() {}
    Object.defineProperty(fn, "name", {
        value: {
            toString() {
                coerced = true;
                return "label";
            },
        },
    });
    assert.strictEquals(inspect(fn, { colors: false }), "[Function]");
    assert.strictEquals(coerced, false);

    const started = Date.now();
    const bigOut = inspect(1n << 20000n, { colors: false });
    const elapsed = Date.now() - started;
    assert.ok(bigOut.length <= 2 * 1024 * 1024, `huge BigInt output too large: ${bigOut.length}`);
    assert.ok(bigOut.endsWith("... (truncated)"), `huge BigInt not marked truncated: ${bigOut}`);
    assert.ok(elapsed < 5000, `huge BigInt inspect took ${elapsed}ms`);
});
