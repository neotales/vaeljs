import test from "vael:test";
import assert from "vael:assert";
import * as chars from "vael:chars";
import * as strings from "vael:strings";
import * as slices from "vael:slices";
import * as path from "vael:path";
import * as fmt from "vael:fmt";
import {
    inspect,
    setNoColor,
    sprintf,
    errorf,
    eprintf,
    eprint,
    eerrorf,
    formatBytes,
    formatDuration,
    write,
    writeLine,
    stripAnsiCode,
} from "vael:fmt";
import * as fmtInspect from "vael:fmt/inspect";
import * as fmtBytes from "vael:fmt/bytes";
import * as fmtDuration from "vael:fmt/duration";
import * as ansi from "vael:ansi";
import {
    bg,
    dim,
    bold,
    bold as ansiBold,
    eraseLines,
    fg,
    hex,
    hyperlink,
    isColorEnabled,
    red,
    reset,
    rgb,
    setColorLevel,
    setTitle,
    stripAnsi,
    truncate,
    visibleWidth,
    wrap,
    detectColorLevel,
    ColorLevel,
} from "vael:ansi";
import { platform } from "vael:os";

const TIMING_SCALE = (Vael.engine === "vael-lite" && platform === "windows") ? 6 : 1;

test("chars audit: alias, metadata, simple-mapping documentation, total predicates", () => {
    assert.strictEquals(chars.isPunct(0x21), true);
    assert.strictEquals(chars.isPunct(0x24), false);
    assert.strictEquals(chars.isPunc(0x21), true);
    assert.strictEquals(typeof chars.isPunct, "function");
    const names = Object.keys(chars).sort();
    for (const name of names) {
        assert.strictEquals(chars[name].name, name, `${name} name`);
        assert.strictEquals(chars[name].length, 1, `${name} length`);
    }
    assert.strictEquals(chars.toUpper(0x1f80), 0x1f80);
    assert.strictEquals(chars.toLower(0x0130), 0x0130);
    assert.strictEquals(chars.isLetter("A"), false);
});

test("strings audit: asciiOnly, normalization, normalization docs, bounded search, trim", () => {
    assert.strictEquals(strings.equalFold("\u017f", "s"), true);
    assert.strictEquals(strings.equalFold("\u017f", "s", { asciiOnly: true }), false);
    assert.strictEquals(strings.equalFold("stop", "STOP", { asciiOnly: true }), true);
    assert.strictEquals(strings.startsWithFold("\u017ftop", "stop"), true);
    assert.strictEquals(
        strings.startsWithFold("\u017ftop", "stop", { asciiOnly: true }),
        false,
    );
    assert.strictEquals(strings.endsWithFold("top\u017f", "tops"), true);
    assert.strictEquals(
        strings.endsWithFold("top\u017f", "tops", { asciiOnly: true }),
        false,
    );
    assert.throws(() => strings.equalFold("a", "a", 1), TypeError);
    assert.throws(() => strings.equalFold("a", "a", { asciiOnly: 1 }), TypeError);
    assert.strictEquals(strings.equalFold("é", "e\u0301"), false);
    assert.strictEquals(strings.equalFold("é".normalize("NFC"), "e\u0301".normalize("NFC")), true);

    // Huge needle with a tiny haystack must return -1 quickly, not allocate
    // proportional to the needle's native scratch arrays.
    const hugeNeedle = "a".repeat(200_000);
    assert.strictEquals(strings.indexOfFold("x", hugeNeedle), -1);
    assert.strictEquals(strings.lastIndexOfFold("x", hugeNeedle), -1);
    assert.strictEquals(strings.startsWithFold("a".repeat(200_000), "zz"), false);
    assert.strictEquals(strings.endsWithFold("a".repeat(200_000), "zz"), false);
    assert.strictEquals(strings.equalFold("a".repeat(200_000), "zz"), false);

    assert.strictEquals(strings.trim("ab"), "ab");
    assert.strictEquals(strings.trim("xyhelloyx", "xy"), "hello");
    assert.strictEquals(strings.trim("hello", ""), "hello");
    assert.strictEquals(strings.trim("...hello...", "."), "hello");
    assert.strictEquals(strings.trimStart("///a", "/"), "a");
    assert.strictEquals(strings.trimEnd("a///", "/"), "a");
});

test("slices audit: pollution hardening, frozen prototypes, copy validation, iterators, string charSlice", () => {
    const originalZero = Object.getOwnPropertyDescriptor(Array.prototype, "0");
    let setterCalls = 0;
    Object.defineProperty(Array.prototype, "0", {
        configurable: true,
        get() {
            return "POISON";
        },
        set(_value) {
            setterCalls++;
        },
    });
    try {
        const copied = slices.slice([7, 8]).copy();
        assert.strictEquals(copied[0], 7);
        assert.strictEquals(Object.prototype.hasOwnProperty.call(copied, "0"), true);
        assert.strictEquals(slices.CharSlice.fromString("ab").toString(), "ab");
    } finally {
        if (originalZero) Object.defineProperty(Array.prototype, "0", originalZero);
        else delete Array.prototype[0];
    }
    assert.strictEquals(setterCalls, 0);

    assert.strictEquals(Object.isFrozen(slices.Slice.prototype), true);
    assert.strictEquals(Object.isFrozen(slices.ReadOnlySlice.prototype), true);
    assert.strictEquals(Object.isFrozen(slices.CharSlice.prototype), true);
    assert.strictEquals(Object.isFrozen(slices.ReadOnlyCharSlice.prototype), true);

    const readonlyTarget = Object.freeze([1, 2, 3]);
    const roView = slices.readonlySlice(readonlyTarget, 1, 3);
    assert.equals(roView.copy(), [2, 3]);

    if (typeof Float16Array === "function") {
        const f16 = new Float16Array([1.5, 2.5]);
        const copy = slices.slice(f16).copy();
        assert.strictEquals(copy instanceof Float16Array, true);
    }

    const shrinking = [0, 1, 2, 3];
    const shrinkView = slices.slice(shrinking, 1, 4);
    shrinking.length = 1;
    assert.throws(() => shrinkView.copy(), RangeError);

    assert.strictEquals([...slices.slice([1, 2, 3])[Symbol.iterator]()].join(","), "1,2,3");
    assert.strictEquals(
        [...slices.CharSlice.fromString("ab")[Symbol.iterator]()].join(","),
        "97,98",
    );

    assert.strictEquals(Object.prototype.toString.call(slices.slice([1])), "[object Slice]");
    assert.strictEquals(
        Object.prototype.toString.call(slices.readonlySlice([1])),
        "[object ReadOnlySlice]",
    );
    assert.strictEquals(
        Object.prototype.toString.call(slices.CharSlice.fromString("a")),
        "[object CharSlice]",
    );
    assert.strictEquals(
        Object.prototype.toString.call(slices.ReadOnlyCharSlice.fromString("a")),
        "[object ReadOnlyCharSlice]",
    );

    assert.strictEquals(slices.isSlice(slices.slice([1])), true);
    assert.strictEquals(slices.isSlice(slices.readonlySlice([1])), true);
    assert.strictEquals(slices.isSlice(slices.CharSlice.fromString("a")), true);
    assert.strictEquals(slices.isSlice(slices.ReadOnlyCharSlice.fromString("a")), true);
    assert.strictEquals(slices.isSlice([1]), false);

    assert.strictEquals(slices.charSlice("abc").toString(), "abc");
    assert.strictEquals(slices.charSlice("abc", 1, 3).toString(), "bc");
    assert.strictEquals(slices.readonlyCharSlice("abc").toString(), "abc");

    const cs = slices.CharSlice.fromString("abc");
    assert.strictEquals(cs.indexOf(98), 1);
    assert.strictEquals(cs.indexOf(999), -1);
    assert.strictEquals(cs.includes(99), true);
    assert.strictEquals(cs.copy().length, 3);
    assert.strictEquals(cs.applySimpleUpper().toString(), "ABC");

    assert.strictEquals(
        slices.CharSlice.fromString("straße").applySimpleUpper().toString(),
        "STRAßE",
    );
    assert.strictEquals(slices.CharSlice.fromString("ΟΔΟΣ").applySimpleLower().toString(), "οδοσ");
    assert.strictEquals(slices.CharSlice.fromString("İ").applySimpleLower().toString(), "İ");

    if (typeof ArrayBuffer.prototype.transfer === "function") {
        const bytes = new Uint32Array([65, 66]);
        const view = slices.slice(bytes);
        bytes.buffer.transfer();
        assert.throws(() => view.set(0, 90), RangeError);
        const charBacking = new Uint32Array([65]);
        const charView = slices.charSlice(charBacking);
        charBacking.buffer.transfer();
        assert.throws(() => charView.toString(), RangeError);
    }
});

test("path audit: UNC roots, immutable separator pattern, aliases, common cap, linear normalize", () => {
    assert.strictEquals(
        path.win32.normalize("\\\\?\\UNC\\server\\share\\..\\other\\f"),
        "\\\\?\\UNC\\server\\share\\other\\f",
    );
    assert.strictEquals(
        path.win32.join("\\\\?\\UNC\\server\\share", "..\\other\\f"),
        "\\\\?\\UNC\\server\\share\\other\\f",
    );
    assert.strictEquals(
        path.win32.join("\\\\server\\share", "..", "other"),
        "\\\\server\\share\\other",
    );

    assert.strictEquals(path.posix.SEPARATOR, "/");
    assert.strictEquals(path.posix.DELIMITER, ":");
    assert.strictEquals(path.win32.SEPARATOR, "\\");
    assert.strictEquals(path.win32.DELIMITER, ";");
    assert.strictEquals(path.sep, path.SEPARATOR);
    assert.strictEquals(path.delimiter, path.DELIMITER);
    assert.ok(path.posix.SEPARATOR_PATTERN instanceof RegExp);
    assert.ok(path.win32.SEPARATOR_PATTERN instanceof RegExp);
    assert.strictEquals(path.posix.SEPARATOR_PATTERN.test("a//b"), true);
    assert.strictEquals(path.win32.SEPARATOR_PATTERN.test("a\\\\b"), true);

    const originalSource = path.SEPARATOR_PATTERN.source;
    const firstPattern = path.SEPARATOR_PATTERN;
    assert.strictEquals(firstPattern instanceof RegExp, true);
    assert.strictEquals("a//b".replace(firstPattern, "/"), "a/b");
    assert.equals("a//b".split(path.SEPARATOR_PATTERN), ["a", "b"]);
    assert.strictEquals("a//b".search(path.SEPARATOR_PATTERN), 1);
    assert.ok("a//b".match(path.SEPARATOR_PATTERN) !== null);
    firstPattern.lastIndex = 99;
    firstPattern.compile("(a+)+$");
    assert.strictEquals(path.SEPARATOR_PATTERN.source, originalSource);
    const registry = Vael.getBuiltInModule("vael:path");
    const registryPatternA = registry.SEPARATOR_PATTERN;
    const registryPatternB = registry.SEPARATOR_PATTERN;
    assert.ok(registryPatternA !== registryPatternB);
    registryPatternA.compile("(a+)+$");
    registryPatternA.lastIndex = 99;
    assert.strictEquals(registryPatternB.source, originalSource);
    assert.strictEquals(registry.SEPARATOR_PATTERN.source, originalSource);
    assert.strictEquals(path.posix.SEPARATOR_PATTERN.source, "\\/+");

    const bigProxy = new Proxy(["/a"], {
        get(target, key, receiver) {
            if (key === "length") return 0xffffffff;
            return Reflect.get(target, key, receiver);
        },
    });
    assert.throws(() => path.posix.common(bigProxy), RangeError);

    const heavy = "/a".repeat(50_000) + "/b/..".repeat(50_000);
    const started = Date.now();
    const normalized = path.posix.normalize(heavy);
    const elapsed = Date.now() - started;
    assert.strictEquals(normalized, "/a".repeat(50_000));
    assert.ok(elapsed < 2000 * TIMING_SCALE, `..-heavy normalize took ${elapsed}ms`);
});

test("batch 1A R2 audit: R2 scanner, bidi, SGR, slices, path and strings fixes", async () => {
    // C1 OSC/DCS introducer off-by-one and cancellation.
    assert.strictEquals(stripAnsiCode("\x9d\x07X"), "X");
    assert.strictEquals(stripAnsiCode("\x90\x9cX"), "X");
    assert.strictEquals(stripAnsi("\x9d0;title\x18X"), "X");
    assert.strictEquals(stripAnsi("\x90qdata\x1aX"), "X");
    assert.strictEquals(stripAnsi("\x1b[3\x07mX"), "X");
    assert.strictEquals(
        wrap("ab\x1b]0;hello\nworld\x07cd", 80),
        "ab\x1b]0;hello\nworld\x07cd",
    );

    // Bare C1 and C0 policy, U+061C bidi controls.
    assert.strictEquals(stripAnsi("\x80\x9d0;t\x07x\x9f\x81"), "x");
    assert.strictEquals(stripAnsi("\n\t\r\b\x7f"), "\n\t\r\b\x7f");
    assert.strictEquals(stripAnsi("\x00\x07\x1f"), "");
    const bidiLink = hyperlink("a\u061cb\u200ec", "https://ok.example");
    assert.strictEquals(bidiLink.includes("\u061c"), false);
    assert.strictEquals(bidiLink.includes("\u200e"), false);

    // %s precision closes active SGR and OSC 8.
    const clippedSgr = sprintf("%.3s", "\x1b[31mabcdef");
    assert.strictEquals(stripAnsiCode(clippedSgr), "abc");
    assert.ok(clippedSgr.includes("\x1b[0m"), "clipped SGR must close");
    const clippedLink = sprintf("%.2s", hyperlink("abcdef", "https://x.example"));
    assert.ok(clippedLink.includes("\x1b]8;;\x1b\\"), "clipped OSC 8 must close");

    // C1 SGR replayed across wrapped lines and bounded SGR state output.
    const c1Wrapped = wrap("\x9b31mabcdef\x9b39m", 3).split("\n");
    assert.strictEquals(c1Wrapped.length, 2);
    assert.ok(c1Wrapped[0].includes("abc") && c1Wrapped[1].includes("def"));
    assert.ok(c1Wrapped[1].includes("\x1b[31m"));
    const sgrBomb = "\x1b[1m".repeat(20000) + "x".repeat(20000);
    const bombStarted = Date.now();
    const bombOut = wrap(sgrBomb, 80);
    const bombElapsed = Date.now() - bombStarted;
    assert.ok(bombOut.length < 8 * 20000 + 100000, "wrap SGR output amplified");
    assert.ok(bombElapsed < 2000 * TIMING_SCALE, `wrap SGR bomb took ${bombElapsed}ms`);

    // Reentrant getters on inspect array elements/prototypes and option objects.
    let arrayGetterCalls = 0;
    const accessorArray = [0];
    Object.defineProperty(accessorArray, 0, {
        enumerable: true,
        get() {
            arrayGetterCalls++;
            return "ran";
        },
    });
    assert.strictEquals(inspect(accessorArray, { colors: false, getters: false }), "[ [Getter] ]");
    assert.strictEquals(arrayGetterCalls, 0);

    const originalProtoValue = Object.getOwnPropertyDescriptor(Object.prototype, "value");
    Object.defineProperty(Object.prototype, "value", {
        configurable: true,
        get() {
            throw new Error("inherited descriptor value trap");
        },
    });
    try {
        assert.strictEquals(inspect({ a: 1 }, { colors: false }), "{ a: 1 }");
    } finally {
        if (originalProtoValue) Object.defineProperty(Object.prototype, "value", originalProtoValue);
        else delete Object.prototype.value;
    }

    const proxyOptions = new Proxy(
        { bold: true, fg: "red" },
        {
            get() {
                throw new Error("proxy get trap ran");
            },
        },
    );
    assert.strictEquals(
        ansi.style("x", proxyOptions),
        "\x1b[1m\x1b[31mx\x1b[39m\x1b[22m",
    );
    const proxyPathObject = new Proxy(
        { dir: "a", base: "b" },
        {
            get() {
                throw new Error("proxy get trap ran");
            },
        },
    );
    assert.strictEquals(path.posix.format(proxyPathObject), "a/b");

    // Typed-array set coerces before live-length validation.
    if (typeof ArrayBuffer.prototype.transfer === "function") {
        const rawBuffer = new ArrayBuffer(4);
        const typed = new Uint8Array(rawBuffer);
        const typedView = slices.slice(typed, 0, 1);
        assert.throws(
            () =>
                typedView.set(0, {
                    valueOf() {
                        rawBuffer.transfer();
                        return 7;
                    },
                }),
            RangeError,
        );
    }

    // Bulk operations on sparse/huge arrays are bounded; view creation is O(1).
    const hugeSparse = [];
    hugeSparse.length = 0xffffffff;
    const hugeView = slices.slice(hugeSparse);
    assert.strictEquals(hugeView.length, 0xffffffff);
    assert.strictEquals(hugeView.at(0), undefined);
    assert.throws(() => hugeView.copy(), RangeError);
    assert.throws(() => hugeView.toArray(), RangeError);
    assert.throws(() => hugeView.indexOf(1), RangeError);
    assert.throws(() => hugeView.includes(1), RangeError);

    // Namespaced UNC roots are not split at dots in the share name.
    for (const prefix of ["\\\\?\\", "\\\\.\\"]) {
        const rootPath = prefix + "UNC\\server\\share.name";
        assert.strictEquals(
            path.win32.normalize(rootPath),
            rootPath + "\\",
        );
        assert.equals(path.win32.parse(rootPath), {
            root: rootPath + "\\",
            dir: rootPath,
            base: "",
            ext: "",
            name: "",
        });
        assert.strictEquals(path.win32.dirname(rootPath), rootPath);
        assert.strictEquals(path.win32.basename(rootPath), "");
        assert.strictEquals(path.win32.extname(rootPath), "");
        const child = rootPath + "\\file.txt";
        assert.equals(path.win32.parse(child), {
            root: rootPath + "\\",
            dir: rootPath,
            base: "file.txt",
            ext: ".txt",
            name: "file",
        });
        assert.strictEquals(path.win32.dirname(child), rootPath);
        assert.strictEquals(path.win32.basename(child), "file.txt");
        assert.strictEquals(path.win32.extname(child), ".txt");
    }

    // Unified asciiOnly semantics on both engines.
    assert.strictEquals(strings.equalFold("\u017f", "s", { asciiOnly: undefined }), true);
    assert.strictEquals(
        strings.equalFold("\u017f", "s", Object.create({ asciiOnly: true })),
        true,
    );
    assert.throws(() => strings.equalFold("a", "a", { asciiOnly: 1 }), TypeError);
});

test("fmt audit: sanitization, C1, ANSI precision, printf verbs/markers, inspect hardening", () => {
    // FMT-09 / ANSI-20: 8-bit C1 and unterminated sequences are sanitized, and
    // fmt and ansi scanners agree.
    assert.strictEquals(stripAnsiCode("\x9d0;title\x07x"), "x");
    assert.strictEquals(stripAnsiCode("\x90qdata\x9c"), "");
    assert.strictEquals(stripAnsiCode("\x9fpayload\x9c"), "");
    assert.strictEquals(stripAnsiCode("\x1b[31"), "31");
    assert.strictEquals(stripAnsiCode("\x1b]0;evil"), "0;evil");
    assert.strictEquals(stripAnsiCode("\x1b"), "");
    assert.strictEquals(stripAnsi("\x1b[31"), "31");
    assert.strictEquals(stripAnsi("\x1b"), "");
    const corpus = [
        "\x1b[31mred\x1b[0m",
        "\x1b]8;;https://x\x1b\\label\x1b]8;;\x1b\\",
        "\x9d0;t\x07a",
        "\x1b[31",
        "plain",
    ];
    for (const item of corpus) {
        assert.strictEquals(stripAnsiCode(item), stripAnsi(item), "scanner parity");
    }

    // FMT-09 / FMT-20: inspect escapes C1 and never invokes throwing tag getters.
    const inspected = inspect("\x9b2J", { colors: false });
    assert.strictEquals(inspected.includes("\x9b"), false);
    let tagRuns = 0;
    const tagged = {
        get [Symbol.toStringTag]() {
            tagRuns++;
            throw new Error("tag-ran");
        },
        a: 1,
    };
    assert.strictEquals(inspect(tagged, { colors: false }), "{ a: 1 }");
    assert.strictEquals(tagRuns, 0);
    const throwingError = new Error("x");
    Object.defineProperty(throwingError, "message", {
        get() {
            throw new Error("boom-getter");
        },
    });
    const errOut = inspect(throwingError, { colors: false });
    assert.ok(errOut.includes("[Getter]"), `error getter not rendered: ${errOut}`);
    const throwingProxy = new Proxy(
        { a: 1 },
        {
            ownKeys() {
                throw new Error("ownKeys-ran");
            },
        },
    );
    assert.ok(inspect(throwingProxy, { colors: false }).includes("[Thrown]"));

    // FMT-11: deterministic locale-independent key ordering.
    assert.strictEquals(
        inspect({ Z: 1, a: 2, B: 3, "é": 4, _x: 5 }, { sorted: true, colors: false }),
        "{ B: 3, Z: 1, _x: 5, a: 2, 'é': 4 }",
    );

    // FMT-13: options are validated.
    assert.throws(() => inspect([1, 2, 3], { iterableLimit: "abc" }), TypeError);
    assert.throws(() => inspect([1, 2, 3], { iterableLimit: -1 }), RangeError);
    assert.throws(() => inspect([1, 2, 3], { iterableLimit: null }), TypeError);
    assert.throws(() => inspect({ a: 1 }, { depth: "abc" }), TypeError);
    assert.throws(() => inspect({ a: 1 }, { strAbbreviateSize: "abc" }), TypeError);
    assert.strictEquals(inspect({ a: 1 }, { iterableLimit: 0 }), "{ ... more item(s) }");

    // FMT-14: numeric verbs reject mismatched types with markers and support BigInt.
    assert.strictEquals(sprintf("%d", 3.7), "%!d(float64=3.7)");
    assert.strictEquals(sprintf("%c", "a"), "%!c(string=a)");
    assert.strictEquals(sprintf("%x", 1.5), "%!x(float64=1.5)");
    assert.strictEquals(sprintf("%x", NaN), "%!x(float64=NaN)");
    assert.strictEquals(sprintf("%d", 1n), "1");
    assert.strictEquals(sprintf("%x", 255n), "ff");
    assert.strictEquals(sprintf("%#x", 255n), "0xff");
    assert.strictEquals(sprintf("%x", true), "%!x(bool=true)");
    assert.strictEquals(sprintf("%b", 2.5), "%!b(float64=2.5)");
    assert.strictEquals(sprintf("%f", "x"), "%!f(string=x)");
    assert.strictEquals(sprintf("%e", 1n), "%!e(bigint=1n)");
    assert.ok(!sprintf("%d", Symbol()).includes("TypeError"));

    // FMT-15/FMT-16: Go-style markers, width on %v/%j, literal % and NOVERB.
    assert.strictEquals(sprintf("%10v", "hi"), "        hi");
    assert.strictEquals(sprintf("%10j", 5), "         5");
    assert.strictEquals(sprintf("%j", 1n), "%!j(bigint)");
    const circular = {};
    circular.self = circular;
    assert.strictEquals(sprintf("%j", circular), "%!j(circular)");
    assert.strictEquals(sprintf("%5%"), "%");
    assert.strictEquals(sprintf("abc%"), "abc%!(NOVERB)");
    assert.strictEquals(sprintf("abc%5"), "abc%!(NOVERB)");

    // FMT-17: %s precision operates on visible text, not escape bytes.
    assert.strictEquals(
        stripAnsiCode(sprintf("%.5s", "\x1b[31mhello\x1b[0m")),
        "hello",
    );
    assert.ok(sprintf("[%5s]", "\x1b[31").startsWith("[   "));

    // FMT-12/FMT-23/FMT-22/FMT-10.
    assert.strictEquals(
        formatDuration(999.99999999, { ignoreZero: true }),
        "1s",
    );
    assert.ok(formatDuration(0, { style: "digital", ignoreZero: true }).length > 0);
    assert.strictEquals(formatBytes(999.9), "1 kB");
    assert.strictEquals(formatBytes(1e-7), "0.0000001 B");
    assert.strictEquals(formatBytes(1337, { locale: "de-DE" }), "1,34 kB");
    assert.strictEquals(formatBytes(1337, { locale: ["de-DE", "en-US"] }), "1,34 kB");
    assert.throws(() => formatBytes(1337, { locale: "not a tag" }), RangeError);

    // FMT-25: typed arrays render as typed array summaries.
    assert.strictEquals(
        inspect(new Uint8Array([1, 2, 3]), { colors: false }),
        "Uint8Array(3) [ 1, 2, 3 ]",
    );

    // FMT-27/FMT-28/FMT-30/FMT-29 API additions and identity.
    assert.strictEquals(formatBytes(1000), fmtBytes.formatBytes(1000));
    assert.strictEquals(formatDuration(1000), fmtDuration.formatDuration(1000));
    assert.strictEquals(fmt.formatBytes, formatBytes);
    assert.strictEquals(fmt.formatDuration, formatDuration);
    assert.strictEquals(fmtInspect.setNoColor, setNoColor);
    assert.strictEquals(typeof eprintf, "function");
    assert.strictEquals(typeof eprint, "function");
    assert.strictEquals(typeof eerrorf, "function");
    assert.strictEquals(typeof write, "function");
    assert.strictEquals(typeof writeLine, "function");
    try {
        setNoColor(true);
        assert.strictEquals(sprintf("%I", { a: 1 }), "{ a: 1 }");
        setNoColor(false);
        assert.strictEquals(stripAnsiCode(sprintf("%I", { a: 1 })), "{ a: 1 }");
    } finally {
        setNoColor(false);
    }
    const err = errorf("message %d", 1);
    assert.strictEquals(err.message, "message 1");
    assert.ok(typeof err.stack !== "string" || !err.stack.split("\n")[1]?.includes("errorf ("));
});

test("fmt audit: bounded collection iteration and large-string inspect performance", () => {
    const bigSet = new Set();
    for (let i = 0; i < 200_000; i++) bigSet.add(i);
    const started = Date.now();
    const setOut = inspect(bigSet, { iterableLimit: 3, colors: false });
    const setElapsed = Date.now() - started;
    assert.ok(setOut.includes("more item(s)"));
    assert.ok(setElapsed < 500 * TIMING_SCALE, `Set inspection with limit took ${setElapsed}ms`);

    const bigMap = new Map();
    for (let i = 0; i < 200_000; i++) bigMap.set(i, i);
    const mapStarted = Date.now();
    const mapOut = inspect(bigMap, { iterableLimit: 3, colors: false });
    const mapElapsed = Date.now() - mapStarted;
    assert.ok(mapOut.includes("more item(s)"));
    assert.ok(mapElapsed < 500 * TIMING_SCALE, `Map inspection with limit took ${mapElapsed}ms`);

    const text = "a".repeat(500_000);
    const stringStarted = Date.now();
    const textOut = inspect(text, { colors: false });
    const stringElapsed = Date.now() - stringStarted;
    assert.strictEquals(textOut.length, 500_002);
    assert.ok(stringElapsed < 2000 * TIMING_SCALE, `string inspect took ${stringElapsed}ms`);
});

test("ansi audit: nesting, OSC 8 truncate/wrap, grapheme width, hyperlink label, color override", () => {
    // ANSI-04: dim/bold share close code 22 and must not leak.
    assert.strictEquals(
        dim(bold("x") + "y"),
        "\x1b[2m\x1b[1mx\x1b[22m\x1b[2my\x1b[22m",
    );
    assert.strictEquals(
        bold(dim("x") + "y"),
        "\x1b[1m\x1b[2mx\x1b[22m\x1b[1my\x1b[22m",
    );

    // ANSI-05: truncate closes OSC 8 hyperlinks.
    const link = hyperlink("abcdefghij", "https://example.com/x");
    const cut = truncate(link, 4);
    assert.ok(cut.includes("\x1b]8;;\x1b\\"), `OSC 8 not closed: ${JSON.stringify(cut)}`);
    assert.ok(visibleWidth(cut) <= 4);

    // ANSI-06: wrap closes and re-opens OSC 8 around line breaks.
    const wrappedLink = wrap(hyperlink("abc def ghi", "https://example.com/x"), 3);
    const lines = wrappedLink.split("\n");
    assert.strictEquals(lines.length >= 2, true);
    for (const line of lines) {
        assert.ok(line.includes("\x1b]8;;https://example.com/x"), `missing link open: ${line}`);
        assert.ok(line.includes("\x1b]8;;\x1b\\"), `missing link close: ${line}`);
    }

    // ANSI-07: grapheme cluster widths and hard-wrap boundaries.
    assert.strictEquals(visibleWidth("👨‍👩‍👧"), 2);
    assert.strictEquals(visibleWidth("👍🏽"), 2);
    assert.strictEquals(visibleWidth("1️⃣"), 2);
    assert.strictEquals(visibleWidth("🀄"), 2);
    assert.strictEquals(wrap("👍🏽", 1, { hard: true }), "👍🏽");
    assert.strictEquals(wrap("👨‍👩‍👧", 2, { hard: true }), "👨‍👩‍👧");
    assert.strictEquals(truncate("👍🏽abcd", 4), "👍🏽a…");
    assert.strictEquals(truncate("👍🏽x", 2), "…");

    // ANSI-03: hyperlink sanitizes the label by default, rawLabel opt-out.
    const dirty = hyperlink("a\x1b]8;;http://evil\x1b\\b", "https://ok.example");
    assert.ok(dirty.includes("\x1b]8;;https://ok.example"));
    assert.strictEquals(dirty.split("\x1b]8;;http://evil").length, 1);
    const raw = hyperlink("styled", "https://ok.example", undefined, { rawLabel: true });
    assert.ok(raw.includes("styled"));

    // ANSI-11: wide ellipsis in a narrow slot clips input rather than emptying it.
    assert.strictEquals(truncate("abcdef", 1, { ellipsis: "字" }), "a");

    // ANSI-10: negative eraseLines matches the declaration.
    assert.throws(() => eraseLines(-1), RangeError);
    assert.throws(() => eraseLines(2.5), RangeError);

    // ANSI-15: bidi/format controls are stripped from titles.
    const title = setTitle("a\u202eb\u200bc\ufeff");
    assert.strictEquals(title.includes("\u202e"), false);
    assert.strictEquals(title.includes("\u200b"), false);
    assert.strictEquals(title.includes("\ufeff"), false);

    // ANSI-16: color level override is cached and resettable.
    try {
        setColorLevel(ColorLevel.BASIC);
        assert.strictEquals(detectColorLevel(), 1);
        assert.strictEquals(isColorEnabled(), true);
        setColorLevel(ColorLevel.NONE);
        assert.strictEquals(detectColorLevel(), 0);
        assert.strictEquals(isColorEnabled(), false);
        assert.throws(() => setColorLevel(9), RangeError);
        assert.throws(() => setColorLevel("1"), TypeError);
    } finally {
        setColorLevel(undefined);
    }
    assert.ok(detectColorLevel() >= 0 && detectColorLevel() <= 3);

    // ANSI-18: options-bag and color helpers.
    assert.strictEquals(fg("red", "x"), "\x1b[31mx\x1b[39m");
    assert.strictEquals(bg("blue", "x"), "\x1b[44mx\x1b[49m");
    assert.strictEquals(rgb({ r: 255, g: 0, b: 170 }, "x"), "\x1b[38;2;255;0;170mx\x1b[39m");
    assert.strictEquals(hex("#f0a", "x"), "\x1b[38;2;255;0;170mx\x1b[39m");

    // ANSI-19: wrap breaks long words by default.
    assert.equals(wrap("abcdefghij", 4).split("\n"), ["abcd", "efgh", "ij"]);
    assert.strictEquals(wrap("abcdefghij", 4, { hard: false }), "abcdefghij");

    // ANSI-08: large single-line wrap is linear-ish and bounded.
    const n = (Vael.engine === "vael-lite" && platform === "windows") ? 50_000 : 200_000;
    const longLine = "a".repeat(n);
    const started = Date.now();
    const wrapped = wrap(longLine, 80);
    const elapsed = Date.now() - started;
    assert.ok(wrapped.length > longLine.length);
    assert.ok(elapsed < 10000, `wrap ${n} took ${elapsed}ms`);
});

test("batch 1A R3 audit: SGR extended state, OSC 8 terminators, grapheme boundaries, bounded replay, path roots, strings getters", () => {
    // Colon and semicolon underline-color parameters never alias blink/bold.
    const underlineWrap = wrap("\x1b[58;5;1mabcdef", 3).split("\n");
    assert.strictEquals(underlineWrap.length, 2);
    assert.ok(underlineWrap[1].includes("58;5;1"), "underline color not replayed");
    assert.strictEquals(underlineWrap[1].includes("\x1b[1m"), false);
    assert.strictEquals(underlineWrap[1].includes("\x1b[5m"), false);

    const colonRgb = wrap("\x1b[38:2::255:0:0mabcdef", 3).split("\n");
    assert.ok(colonRgb[1].includes("38;2;255;0;0"), "colon RGB not tracked");

    // Embedded C0 inside SGR is ignored by parsing like the scanner.
    const embeddedC0 = sprintf("%.2s", "\x1b[31\x07mabcdef");
    assert.strictEquals(stripAnsiCode(embeddedC0), "ab");
    assert.ok(embeddedC0.includes("\x1b[0m"), "embedded-C0 SGR must close");

    // Unknown non-reset SGR always closes on clipping and wrapping.
    const unknownClip = sprintf("%.2s", "\x1b[21mabcdef");
    assert.ok(unknownClip.includes("\x1b[0m"), "unknown SGR must close on %s clip");
    const unknownWrap = wrap("\x1b[21mabcdef", 3);
    assert.ok(unknownWrap.includes("\x1b[0m"), "unknown SGR must close on wrap");

    // Aborted OSC 8 (CAN/SUB/new ESC/EOF) must not open hyperlink state.
    for (const aborted of [
        "\x1b]8;;https://x\x18",
        "\x1b]8;;https://x\x1a",
        "\x1b]8;;https://x\x1b[31m",
        "\x1b]8;;https://x",
    ]) {
        const out = wrap(aborted + "abcdef", 3);
        assert.strictEquals(
            out.includes("\x1b]8;;\x1b\\"),
            false,
            "aborted OSC 8 opened hyperlink state",
        );
    }

    // Grapheme clusters stop at control boundaries (LF, CR, ESC, C0/C1).
    assert.strictEquals(wrap("a\u200d\x1b[31mb", 80).includes("\x1b[31m"), true);
    assert.strictEquals(wrap("a\u200d\nb", 80).split("\n").length, 2);
    assert.strictEquals(wrap("a\u200d\x80b", 80).includes("\x80"), true);

    // A 3,000-char OSC 8 URI + 3,000-char label at width 1 stays linear.
    const longUri = "https://example.test/" + "u".repeat(3000);
    const longLabel = "a".repeat(3000);
    const longLink = hyperlink(longLabel, longUri);
    const started = Date.now();
    const longWrapped = wrap(longLink, 1);
    const elapsed = Date.now() - started;
    assert.ok(longWrapped.length < 30000, `long OSC 8 wrap too large: ${longWrapped.length}`);
    assert.ok(longWrapped.split(longUri).length - 1 <= 1, "long OSC 8 URI replayed");
    assert.ok(elapsed < 2000 * TIMING_SCALE, `long OSC 8 wrap took ${elapsed}ms`);

    // Incomplete namespaced UNC roots throw PATH_WINDOWS_ROOT in basename/extname.
    for (const fn of [path.win32.basename, path.win32.extname]) {
        let caught;
        try {
            fn("\\\\?\\UNC\\server");
        } catch (error) {
            caught = error;
        }
        assert.ok(caught !== undefined, "incomplete namespaced UNC root did not throw");
        assert.strictEquals(caught.code, "PATH_WINDOWS_ROOT");
    }

    // A throwing own asciiOnly getter propagates its original exception.
    const throwingOptions = {};
    Object.defineProperty(throwingOptions, "asciiOnly", {
        get() {
            throw new RangeError("asciiOnly getter");
        },
    });
    let getterError;
    try {
        strings.equalFold("a", "A", throwingOptions);
    } catch (error) {
        getterError = error;
    }
    assert.ok(getterError instanceof RangeError, "throwing asciiOnly getter was masked");
    assert.strictEquals(getterError.message, "asciiOnly getter");
});

test("batch 1A R4 audit: SGR validation, aborted control prefixes, wrap streaming, BigInt, RegExp/Error, roots, slice brands, numeric setters", () => {
    // Extended-color components must stay integers in 0..=255 and never
    // synthesize invalid CSI parameters (such as scientific notation).
    const badRgb = wrap("\x1b[38;2;256;0;0mabcdef", 3).split("\n");
    assert.strictEquals(badRgb[1].includes("256"), false);
    assert.ok(badRgb[1].includes("\x1b[0m"), "invalid RGB must close on wrap");
    const badPalette = wrap("\x1b[38;5;300mabcdef", 3).split("\n");
    assert.strictEquals(badPalette[1].includes("300"), false);
    assert.ok(badPalette[1].includes("\x1b[0m"), "invalid palette must close on wrap");
    const hugeColor = wrap("\x1b[38;5;999999999999999999999mabcdef", 3);
    assert.strictEquals(hugeColor.includes("e+"), false);
    assert.ok(hugeColor.includes("\x1b[0m"), "huge parameter must close on wrap");

    // Underline sub-styles are preserved and cleared by 4:0 / 24 / 0.
    const styledUnderline = wrap("\x1b[4:3mabcdef", 3).split("\n");
    assert.ok(styledUnderline[1].includes("\x1b[4:3m"), "4:3 underline not replayed");
    const clearedUnderline = wrap("\x1b[4:3m\x1b[4:0mabcdef", 3).split("\n");
    assert.strictEquals(clearedUnderline[1].includes("4:"), false);

    // Aborted OSC/DCS prefixes are dropped instead of copied to output.
    assert.strictEquals(wrap("\x1b]0;aborted\x18rest", 80), "rest");
    assert.strictEquals(
        wrap("\x1b]0;aborted\x1b[31mrest\x1b[0m", 80),
        "\x1b[31mrest\x1b[0m",
    );
    assert.strictEquals(truncate("\x1b]0;aborted\x18abcdef", 3), "ab…");
    assert.strictEquals(
        stripAnsiCode(sprintf("%.3s", "\x1b]0;aborted\x18abcdef")),
        "abc",
    );

    // Streaming wrap preserves newline semantics with low intermediate heap.
    const manyNewlines = wrap("\n".repeat(100_000), 1);
    assert.strictEquals(manyNewlines.length, 100_000);
    assert.throws(() => wrap("x".repeat(4 * 1024 * 1024 + 1), 1), RangeError);

    // BigInt digit fit accounts for sign/prefix before conversion.
    assert.strictEquals(sprintf("%+d", 123n), "+123");
    assert.strictEquals(sprintf("%#x", 255n), "0xff");
    const wrongVerbBigInt = sprintf("%e", 1n << 100_000n);
    assert.ok(wrongVerbBigInt.startsWith("%!e(bigint="), "bigint marker shape");

    // RegExp renders from captured internal-slot accessors, not own/prototype
    // `.source`/`.flags` getters.
    const re = /ab+c/gi;
    let regexpGetterRuns = 0;
    Object.defineProperty(re, "source", {
        configurable: true,
        get() {
            regexpGetterRuns++;
            throw new Error("source getter must not run");
        },
    });
    Object.defineProperty(re, "flags", {
        configurable: true,
        get() {
            regexpGetterRuns++;
            throw new Error("flags getter must not run");
        },
    });
    assert.strictEquals(inspect(re, { colors: false }), "/ab+c/gi");
    assert.strictEquals(regexpGetterRuns, 0);
    // Error.isError verifies brand, so Error.prototype descendants are ordinary.
    assert.strictEquals(
        inspect(Object.create(Error.prototype), { colors: false }).startsWith("Error: "),
        false,
    );

    // Namespaced drive roots are root-only for basename.
    assert.strictEquals(path.win32.basename("\\\\?\\C:"), "");
    assert.strictEquals(path.win32.basename("\\\\.\\C:"), "");

    // Private-field brand checks reject forged prototypes and primitives.
    assert.strictEquals(slices.isSlice(Object.create(slices.Slice.prototype)), false);
    assert.strictEquals(slices.isSlice(Object.create(slices.ReadOnlySlice.prototype)), false);
    assert.strictEquals(slices.isSlice(Object.create(slices.CharSlice.prototype)), false);
    assert.strictEquals(
        slices.isSlice(Object.create(slices.ReadOnlyCharSlice.prototype)),
        false,
    );
    assert.strictEquals(slices.isSlice(null), false);
    assert.strictEquals(slices.isSlice(42), false);

    // Array.prototype numeric setters must not intercept internal fresh lists.
    const originalZero = Object.getOwnPropertyDescriptor(Array.prototype, "0");
    Object.defineProperty(Array.prototype, "0", {
        configurable: true,
        get() {
            return undefined;
        },
        set() {
            throw new Error("Array.prototype[0] setter ran");
        },
    });
    try {
        assert.strictEquals(path.posix.normalize("/a//b/../c"), "/a/c");
        assert.strictEquals(path.posix.join("a", "b"), "a/b");
        assert.strictEquals(path.win32.normalize("C:\\a\\..\\b"), "C:\\b");
        assert.strictEquals(path.posix.relative("/a/b/c", "/a/d"), "../../d");
        assert.strictEquals(wrap("abcdef", 3), "abc\ndef");
        assert.strictEquals(
            stripAnsiCode(wrap("\x1b[31mabcdef\x1b[0m", 3)),
            "abc\ndef",
        );
        assert.strictEquals(truncate("abcdef", 4), "abc…");
        assert.ok(sprintf("%.3s", "\x1b[31mabcdef\x1b[0m").includes("\x1b[0m"));
        assert.strictEquals(ansi.style("x", { bold: true }), "\x1b[1mx\x1b[22m");
        assert.strictEquals(strings.trim("xyhelloyx", "xy"), "hello");
        assert.strictEquals(slices.slice([1, 2]).copy().join(","), "1,2");
        assert.strictEquals(inspect({ a: 1 }, { colors: false }), "{ a: 1 }");
        assert.strictEquals(inspect("a'b", { colors: false }), "'a\\'b'");
        assert.strictEquals(sprintf("%j", { a: 1 }), '{"a":1}');
        assert.strictEquals(sprintf("%<j", [1]), "[ 1 ]");
        assert.strictEquals(formatDuration(1234, { ignoreZero: true }), "1s 234ms");
        assert.strictEquals(
            formatDuration(1000, { style: "digital", ignoreZero: true }),
            "00:00:00:01",
        );
        assert.strictEquals(stripAnsiCode(sprintf("%I", { a: 1 })), "{ a: 1 }");
    } finally {
        if (originalZero) Object.defineProperty(Array.prototype, "0", originalZero);
        else delete Array.prototype[0];
    }
});

test("batch 1A R5 audit: SGR empty components, truncate aborted prefixes, wrap streaming, printf budgets, inspect catch isolation, basename roots, BigInt precision", () => {
    // Empty extended-color components are not numeric defaults.
    const emptyPalette = wrap("\x1b[38;5;mabcdef", 3);
    assert.strictEquals(emptyPalette.includes("38;5;0m"), false);
    assert.ok(emptyPalette.includes("\x1b[0m"), "empty palette index must close on wrap");
    const emptyRgb = wrap("\x1b[38;2;1;;3mabcdef", 3);
    assert.strictEquals(emptyRgb.includes("38;2;1;0;3"), false);
    assert.ok(emptyRgb.includes("\x1b[0m"), "empty RGB component must close on wrap");
    const emptyColon = wrap("\x1b[38:5:mabcdef", 3);
    assert.strictEquals(emptyColon.includes("38;5;0"), false);
    assert.ok(emptyColon.includes("\x1b[0m"), "empty colon palette index must close");

    // truncate removes aborted control-string prefixes even when text fits.
    assert.strictEquals(truncate("\x1b]0;aborted\x18abc", 10), "abc");
    assert.strictEquals(truncate("\x1bPaborted\x18abc", 10), "abc");
    assert.strictEquals(truncate("plain", 10), "plain");

    // Streaming wrap keeps O(1) working set for separator-heavy paragraphs.
    const streamed = wrap("a ".repeat(1_000_000), 2);
    assert.strictEquals(streamed.length, 2_000_000);
    assert.ok(streamed.startsWith("a\na\n"), "streamed wrap content mismatch");

    // Wrong-verb and width/precision diagnostics stay bounded.
    const hugeSymbol = Symbol("s".repeat(200_000));
    const largeBigInt = 1n << 1_000_000n;
    const limitedBigInt = sprintf("%<e", [largeBigInt]);
    assert.ok(limitedBigInt.includes("bigint too large"));
    assert.ok(limitedBigInt.length <= 100_000);
    const limitedBigIntString = sprintf("%<s", [largeBigInt]);
    assert.ok(limitedBigIntString.length <= 100_000);
    assert.ok(limitedBigIntString.includes("more item(s)"));
    let giantBigInt = null;
    try {
        giantBigInt = 1n << 20_000_000n;
    } catch {
        giantBigInt = null;
    }
    if (giantBigInt !== null) {
        assert.throws(() => sprintf("%s", giantBigInt), RangeError);
        assert.throws(() => sprintf("%v", giantBigInt), RangeError);
        assert.throws(() => sprintf("%d", giantBigInt), RangeError);
        const badWidthBig = sprintf("%*s", giantBigInt, "x");
        assert.ok(badWidthBig.startsWith("%!(BAD WIDTH '"));
        assert.ok(badWidthBig.includes("<bigint too large>"));
        assert.ok(badWidthBig.length < 100);
        const wrongBig = sprintf("%e", giantBigInt);
        assert.ok(wrongBig.includes("bigint too large"));
        assert.ok(wrongBig.length < 100);
    }
    const badPrecSymbol = sprintf("%.*f", hugeSymbol, 1.5);
    assert.ok(badPrecSymbol.startsWith("%!(BAD PREC 'Symbol("));
    assert.ok(badPrecSymbol.length <= 200_100);
    const limitedSymbol = sprintf("%<s", [hugeSymbol]);
    assert.ok(limitedSymbol.length <= 100_000);
    assert.ok(limitedSymbol.includes("more item(s)"));
    assert.strictEquals(sprintf("%.3s", Symbol("abcdef")), "Sym");
    assert.strictEquals(sprintf("%.8s", Symbol("abcdef")), "Symbol(a");

    // inspect's exception catch never accesses properties or coerces thrown values.
    let reentered = 0;
    const hostileThrown = {
        get message() {
            reentered++;
            throw new Error("message getter ran");
        },
        toString() {
            reentered++;
            return "coerced";
        },
        valueOf() {
            reentered++;
            return 1;
        },
    };
    const hostileProxy = new Proxy(
        { a: 1 },
        {
            ownKeys() {
                throw hostileThrown;
            },
        },
    );
    assert.strictEquals(inspect(hostileProxy, { colors: false }), "[Thrown]");
    assert.strictEquals(reentered, 0);
    const stringProxy = new Proxy(
        { a: 1 },
        {
            ownKeys() {
                throw "boom";
            },
        },
    );
    assert.strictEquals(inspect(stringProxy, { colors: false }), "[Thrown: boom]");

    // Namespaced drive basename starts at the root end, matching parse().base.
    for (const [input, expected] of [
        ["\\\\?\\C:", ""],
        ["\\\\?\\C:\\", ""],
        ["\\\\?\\C:foo", "foo"],
        ["\\\\.\\C:", ""],
        ["\\\\.\\C:\\", ""],
        ["\\\\.\\C:foo", "foo"],
    ]) {
        assert.strictEquals(path.win32.basename(input), expected, input);
        assert.strictEquals(path.win32.parse(input).base, expected, input + " parse");
    }

    // Integer precision zero-pads BigInt integer verbs like Number verbs.
    assert.strictEquals(sprintf("%.4d", 12n), "0012");
    assert.strictEquals(sprintf("%.4x", 0xffn), "00ff");
    assert.strictEquals(sprintf("%.0d", 0n), "");
    assert.strictEquals(sprintf("%.0x", 0n), "");
    assert.strictEquals(sprintf("%#.4o", 9n), "0011");
    assert.strictEquals(sprintf("%#.0x", 0n), "");
    assert.strictEquals(sprintf("%<.4d", [12n]), "[ 0012 ]");
});

test("batch 1A R6 audit: inspect budgets, diagnostics coercion, limited truncation, ESC splices, wrap runs", () => {
    // Diagnostics check the remaining budget before coercing the argument.
    const maxOut = 4 * 1024 * 1024;
    const fill = "x".repeat(maxOut);
    let coerced = 0;
    const poison = {
        toString() {
            coerced++;
            return "COERCED";
        },
    };
    assert.throws(() => sprintf(fill + "%*d", poison, 1), RangeError);
    assert.throws(() => sprintf(fill + "%.*d", poison, 1), RangeError);
    assert.throws(() => sprintf(fill + "%x", poison), RangeError);
    assert.strictEquals(coerced, 0, "diagnostics must not coerce with no budget");
    const shortFill = "x".repeat(maxOut - 32);
    const budgetedInspect = sprintf(shortFill + "%#v", { big: "y".repeat(5000) });
    assert.ok(budgetedInspect.length <= maxOut);
    assert.ok(budgetedInspect.endsWith("... (truncated)"));

    // Limited %<s falls back to the array truncation marker instead of throwing
    // when closing ANSI state pushes the precision-limited item past budget.
    const ansiHeavy = "\x1b[31m" + "x".repeat(99_942);
    assert.strictEquals(sprintf("%<.99950s", [ansiHeavy]), "[ ... 1 more item(s) ]");

    // Limited integer verbs share exact sign/prefix/precision accounting with
    // direct formatting and truncate instead of throwing.
    const expectedTrunc = "[ ... 1 more item(s) ]";
    assert.strictEquals(sprintf("%<.99950d", [-1n]), expectedTrunc);
    assert.strictEquals(sprintf("%<.99950x", [-1n]), expectedTrunc);
    assert.strictEquals(sprintf("%<.99950X", [-1n]), expectedTrunc);
    assert.strictEquals(sprintf("%<.99950o", [-1n]), expectedTrunc);
    assert.strictEquals(sprintf("%<.99950b", [-1n]), expectedTrunc);
    assert.strictEquals(sprintf("%<.99950x", [-1]), expectedTrunc);
    assert.strictEquals(sprintf("%<.0d", [0n]), "[  ]");
    assert.strictEquals(sprintf("%<.0x", [0n]), "[  ]");
    assert.strictEquals(sprintf("%<+.0d", [0n]), "[ + ]");
    assert.strictEquals(sprintf("%<#.0o", [0n]), "[  ]");

    // Dropping an aborted control string in no-clip truncate must never splice
    // a preceding unmatched ESC with following text into a new sequence.
    const spliced = truncate("\x1b\x1b]0;aborted\x18[31mred", 80);
    assert.strictEquals(spliced, "[31mred");
    assert.strictEquals(spliced.includes("\x1b[31m"), false);
    assert.strictEquals(truncate("\x1b[\x1b]0;aborted\x18[31mred", 80), "[31mred");
    assert.strictEquals(truncate("\x1b[31\x1b]0;aborted\x18mred", 80), "31mred");
    assert.strictEquals(
        truncate("\x1b]0;aborted\x18\x1b[31mred", 80),
        "\x1b[31mred",
    );

    // wrap still replays styled runs correctly after releasing consumed lists.
    assert.strictEquals(wrap("ab   cd", 80), "ab   cd");
    assert.strictEquals(
        wrap("\x1b[31mab\x1b[0m  \x1b[32mcd\x1b[0m", 80),
        "\x1b[31mab\x1b[0m  \x1b[32mcd\x1b[0m",
    );
});

test("batch 1A R7 audit: linear aborted-prefix trimming, sharp octal BigInt prefix, shared width in %<s", () => {
    // dropAbortedControlStrings is strict O(N) with many unmatched ESCs.
    const escFlood = "\x1b".repeat(100_000);
    const truncStarted = Date.now();
    const trimmed = truncate(escFlood + "\x1b]0;aborted\x18tail", 80);
    const truncElapsed = Date.now() - truncStarted;
    assert.strictEquals(trimmed, "tail");
    assert.ok(truncElapsed < 1000 * TIMING_SCALE, `unmatched ESC flood truncate took ${truncElapsed}ms`);
    assert.strictEquals(truncate(escFlood, 80), "");
    assert.strictEquals(truncate("\x1b[31\x1b[32mred", 80), "31\x1b[32mred");

    // Sharp octal BigInt precision supplies the leading zero, matching Number.
    assert.strictEquals(sprintf("%#.3o", 1n), "001");
    assert.strictEquals(sprintf("%#.3o", 1), "001");
    const paddedOctal = sprintf("%<#.99950o", [1n]);
    assert.strictEquals(paddedOctal.length, 99954);
    assert.ok(paddedOctal.startsWith("[ 000"), "sharp octal BigInt precision lost");
    assert.ok(paddedOctal.endsWith("1 ]"), "sharp octal BigInt output truncated");

    // fmtStringLimited must not leak ANSI overhead into later array items.
    assert.strictEquals(
        sprintf("%<5s", ["\x1b[31ma\x1b[0m", "b"]),
        "[     \x1b[31ma\x1b[0m,     b ]",
    );
});

