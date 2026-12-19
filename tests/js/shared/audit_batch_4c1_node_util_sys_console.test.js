import test from "vael:test";
import assert from "node:assert/strict";
import nodeAssertLoose from "node:assert";

import util, {
    format,
    formatWithOptions,
    inspect,
    promisify,
    callbackify,
    deprecate,
    parseArgs,
    parseEnv,
    styleText,
    stripVTControlCharacters,
    isDeepStrictEqual,
    getSystemErrorName,
    getSystemErrorMessage,
    getSystemErrorMap,
    _errnoException,
    _exceptionWithHostPort,
    _extend,
    MIMEType,
    MIMEParams,
    convertProcessSignalToExitCode,
    debounce,
    throttle,
    diff,
    getCallSites,
    isArray,
    isPartialDeepStrictEqual,
    markPromiseAsHandled,
    setTraceSigInt,
    toUSVString,
    transferableAbortController,
    transferableAbortSignal,
} from "node:util";
import * as utilNs from "node:util";
import * as utilTypesNs from "node:util/types";
import { types as utilTypes } from "node:util";
import processModule from "node:process";
import { Buffer } from "node:buffer";
import { Console } from "node:console";
import consoleDefault, * as consoleNs from "node:console";
import * as dc from "node:diagnostics_channel";
import { EventEmitter } from "node:events";
import nodeCrypto from "node:crypto";
import { spawnSync, spawn } from "node:child_process";

const tick = (ms = 30) => new Promise((resolve) => setTimeout(resolve, ms));
const bootTestString = String;

function captureWarnings() {
    const seen = [];
    const handler = (warning) => seen.push(warning);
    processModule.on("warning", handler);
    return {
        seen,
        stop() {
            processModule.removeListener("warning", handler);
        },
    };
}

function fakeLogger(extraOptions = {}) {
    const out = [];
    const err = [];
    const stdout = { write(text) { out.push(bootTestString(text)); return true; } };
    const stderr = { write(text) { err.push(bootTestString(text)); return true; } };
    const logger = new Console({ stdout, stderr, colorMode: false, ...extraOptions });
    return { logger, out, err, stdout, stderr, text: () => out.join(""), errText: () => err.join("") };
}

function assertThrowsCode(fn, code) {
    assert.throws(fn, (err) => err !== null && err.code === code, `expected ${code}`);
}

async function assertRejectsCode(promise, code) {
    await assert.rejects(promise, (err) => err !== null && err.code === code);
}

// ---------------------------------------------------------------------------
// node:sys deprecation must be observed before any other sys access in
// this file (once-per-process warning), so it runs first.
// ---------------------------------------------------------------------------

test("NSYS-07/06: node:sys emits DEP0025 once, has a distinct ESM namespace, and shares the util default", async () => {
    const warnings = captureWarnings();
    let sysNs;
    try {
        sysNs = await import("node:sys");
        await tick(20);
    } finally {
        warnings.stop();
    }
    const dep = warnings.seen.find((w) => w.code === "DEP0025");
    assert.ok(dep, "expected a DEP0025 warning event");
    assert.strictEqual(dep.name, "DeprecationWarning");
    assert.ok(dep.message.includes("sys is deprecated"), dep.message);
    assert.ok(dep.message.includes("node:util"), dep.message);

    const utilMod = await import("node:util");
    assert.notStrictEqual(sysNs, utilMod);
    assert.strictEqual(sysNs.default, utilMod.default);
    assert.strictEqual(sysNs.format, utilMod.format);
    assert.strictEqual(sysNs.inspect, utilMod.inspect);
    assert.strictEqual(sysNs.default, processModule.getBuiltinModule("node:sys"));
    assert.strictEqual(processModule.getBuiltinModule("sys"), sysNs.default);
    if (typeof import.meta.resolve === "function") {
        assert.strictEqual(import.meta.resolve("node:sys"), "node:sys");
    }
});

// ---------------------------------------------------------------------------
// node:util — escaping, getters, proxies (NUTIL-01/02/22, NCONS-01/02/03)
// ---------------------------------------------------------------------------

test("NUTIL-01/NCONS-01: inspect escapes C0/C1/DEL/bidi/line-separators and lone surrogates in values, keys, and symbols", () => {
    assert.strictEqual(inspect("a\x1b[31mred\x00\x07\x7f\u0085"), "'a\\x1B[31mred\\x00\\x07\\x7F\\x85'");
    assert.strictEqual(inspect({ "\x1b[31m": 1 }), "{ '\\x1B[31m': 1 }");
    assert.strictEqual(inspect("a\u202eb\u200fc\u2066d\u2028e"), "'a\\u202Eb\\u200Fc\\u2066d\\u2028e'");
    assert.strictEqual(inspect("lone\ud800x"), "'lone\\ud800x'");
    assert.strictEqual(inspect("lone\udc00x"), "'lone\\udc00x'");
    const symText = inspect(Symbol("a\x1bb"));
    assert.ok(symText.includes("\\x1B"), symText);
    assert.ok(!symText.includes("\x1b"), symText);
    // Quote selection mirrors Node's strEscape.
    assert.strictEqual(inspect("a'b"), "\"a'b\"");
    assert.strictEqual(inspect("a\"b"), "'a\"b'");
    assert.strictEqual(inspect("a'b\"c"), "`a'b\"c`");
    assert.strictEqual(inspect({ "a'b\"c": 1 }), "{ `a'b\"c`: 1 }");
    assert.strictEqual(inspect("plain"), "'plain'");
});

test("NUTIL-02/NCONS-02: getters are not invoked by default; getters modes match Node", () => {
    let calls = 0;
    const obj = { get a() { calls += 1; return 1; } };
    assert.strictEqual(inspect(obj), "{ a: [Getter] }");
    assert.strictEqual(calls, 0);
    assert.strictEqual(inspect({ get boom() { throw new Error("boom"); } }), "{ boom: [Getter] }");
    assert.strictEqual(inspect(obj, { getters: true }), "{ a: [Getter: 1] }");
    assert.strictEqual(calls, 1);
    const thrown = inspect({ get boom() { throw new Error("getter-boom"); } }, { getters: true });
    assert.ok(thrown.includes("[Getter: <Inspection threw ("), thrown);
    assert.ok(thrown.includes("getter-boom"), thrown);

    const mk = () => {
        const o = {};
        Object.defineProperty(o, "g", { enumerable: true, get() { return 1; } });
        Object.defineProperty(o, "s", { enumerable: true, set(v) { void v; } });
        Object.defineProperty(o, "gs", { enumerable: true, get() { return 2; }, set(v) { void v; } });
        return o;
    };
    assert.strictEqual(inspect(mk()), "{ g: [Getter], s: [Setter], gs: [Getter/Setter] }");
    assert.strictEqual(inspect(mk(), { getters: true }), "{ g: [Getter: 1], s: [Setter], gs: [Getter/Setter: 2] }");
    assert.strictEqual(inspect(mk(), { getters: "get" }), "{ g: [Getter: 1], s: [Setter], gs: [Getter/Setter] }");
    assert.strictEqual(inspect(mk(), { getters: "set" }), "{ g: [Getter], s: [Setter], gs: [Getter/Setter: 2] }");

    const sym = Symbol("s");
    const symObj = {};
    Object.defineProperty(symObj, sym, { enumerable: true, get() { throw new Error("sym-boom"); } });
    assert.strictEqual(inspect(symObj), "{ Symbol(s): [Getter] }");

    // Constructor getters (own or inherited) never run.
    const ctorGetter = Object.create({ get constructor() { throw new Error("ctor"); } });
    ctorGetter.a = 1;
    assert.strictEqual(inspect(ctorGetter), "{ a: 1 }");
});

test("NUTIL-22/NCONS-03: inspect is proxy-safe, revoked proxies degrade, showProxy renders target/handler", () => {
    let traps = 0;
    const trapProxy = new Proxy({ a: 1 }, {
        get() { traps += 1; return 1; },
        getOwnPropertyDescriptor() { traps += 1; return { value: 1, writable: true, enumerable: true, configurable: true }; },
        ownKeys() { traps += 1; return ["a"]; },
        getPrototypeOf() { traps += 1; return Object.prototype; },
        has() { traps += 1; return true; },
    });
    assert.strictEqual(inspect(trapProxy), "Proxy({ a: 1 })");
    assert.strictEqual(traps, 0);
    assert.ok(inspect(trapProxy, { showProxy: true }).startsWith("Proxy ["));
    assert.strictEqual(inspect(new Proxy({ a: 1 }, {}), { showProxy: true }), "Proxy [ { a: 1 }, {} ]");
    assert.strictEqual(traps, 0);

    const throwingProxy = new Proxy({}, { get() { throw new Error("trap"); } });
    assert.strictEqual(inspect(throwingProxy), "Proxy({})");
    assert.strictEqual(inspect(new Proxy({ a: 1 }, { ownKeys() { throw new Error("trap"); } })), "Proxy({ a: 1 })");

    const revocable = Proxy.revocable({ a: 1 }, {});
    revocable.revoke();
    assert.strictEqual(inspect(revocable.proxy), "<Revoked Proxy>");
    assert.strictEqual(inspect(revocable.proxy, { showProxy: true }), "<Revoked Proxy>");
});

test("NUTIL-03: util.types brand checks reject forged tags, prototype rewiring, and lookalikes", () => {
    assert.strictEqual(utilTypes.isMapIterator({ [Symbol.toStringTag]: "Map Iterator" }), false);
    assert.strictEqual(utilTypes.isSetIterator({ [Symbol.toStringTag]: "Set Iterator" }), false);
    assert.strictEqual(utilTypes.isNativeError({ [Symbol.toStringTag]: "Error" }), false);
    assert.strictEqual(utilTypes.isNativeError(Object.setPrototypeOf({}, Error.prototype)), false);
    assert.strictEqual(utilTypes.isNativeError(Object.create(Error.prototype)), false);
    assert.strictEqual(utilTypes.isArgumentsObject({ [Symbol.toStringTag]: "Arguments" }), false);
    assert.strictEqual(utilTypes.isArgumentsObject(Object.create({ [Symbol.toStringTag]: "Arguments" })), false);
    const spoofAsync = function () {};
    Object.setPrototypeOf(spoofAsync, (async function () {}).constructor.prototype);
    assert.strictEqual(utilTypes.isAsyncFunction(spoofAsync), false);
    const spoofGen = function () {};
    Object.setPrototypeOf(spoofGen, (function* () {}).constructor.prototype);
    assert.strictEqual(utilTypes.isGeneratorFunction(spoofGen), false);
    assert.strictEqual(utilTypes.isGeneratorObject({ [Symbol.toStringTag]: "Generator" }), false);
    assert.strictEqual(utilTypes.isGeneratorObject(Object.create((function* () {}).prototype)), false);
    assert.strictEqual(
        utilTypes.isModuleNamespaceObject(Object.assign(Object.create(null), { [Symbol.toStringTag]: "Module" })),
        false,
    );

    assert.strictEqual(utilTypes.isMapIterator(new Map().entries()), true);
    assert.strictEqual(utilTypes.isSetIterator(new Set().values()), true);
    assert.strictEqual(utilTypes.isNativeError(new Error("x")), true);
    assert.strictEqual(utilTypes.isNativeError(new TypeError("x")), true);
    assert.strictEqual(utilTypes.isArgumentsObject((function () { return arguments; })(1)), true);
    assert.strictEqual(utilTypes.isAsyncFunction(async function () {}), true);
    assert.strictEqual(utilTypes.isGeneratorFunction(function* () {}), true);
    assert.strictEqual(utilTypes.isAsyncFunction(async function* () {}), true);
    assert.strictEqual(utilTypes.isGeneratorFunction(async function* () {}), true);
    assert.strictEqual(utilTypes.isGeneratorObject((function* () {})()), true);
    assert.strictEqual(utilTypes.isGeneratorObject((async function* () {})()), true);
    assert.strictEqual(utilTypes.isAsyncFunction(function () {}), false);
    assert.strictEqual(utilTypes.isBigIntObject(Object(1n)), true);
    assert.strictEqual(utilTypes.isBigIntObject(1n), false);
    assert.strictEqual(utilTypes.isExternal({}), false);
    assert.strictEqual(utilTypes.isExternal(new ArrayBuffer(2)), false);
    assert.strictEqual(utilTypes.isCryptoKey({}), false);
    assert.strictEqual(utilTypes.isKeyObject({}), false);
    if (typeof Float16Array === "function") {
        assert.strictEqual(utilTypes.isFloat16Array(new Float16Array(1)), true);
        assert.strictEqual(utilTypes.isFloat16Array(new Float32Array(1)), false);
    }
});

test("NUTIL-03b: crypto brands distinguish WebCrypto CryptoKey from node:crypto KeyObject", async () => {
    const subtleKey = await globalThis.crypto.subtle.generateKey(
        { name: "AES-GCM", length: 128 }, true, ["encrypt"],
    );
    assert.strictEqual(utilTypes.isCryptoKey(subtleKey), true);
    assert.strictEqual(utilTypes.isKeyObject(subtleKey), false);
    const keyObject = nodeCrypto.createSecretKey(Buffer.alloc(16));
    assert.strictEqual(utilTypes.isKeyObject(keyObject), true);
    assert.strictEqual(utilTypes.isCryptoKey(keyObject), false);
});

test("NUTIL-04: stripVTControlCharacters removes 8-bit and 7-bit escape introducers", () => {
    const hex = (s) => [...s].map((c) => c.codePointAt(0)).join(",");
    assert.strictEqual(stripVTControlCharacters("a\x1b7b"), "ab");
    assert.strictEqual(stripVTControlCharacters("a\x9b31mb"), "ab");
    assert.strictEqual(stripVTControlCharacters("a\x1b<b"), "ab");
    assert.strictEqual(stripVTControlCharacters("a\x1b=b"), "ab");
    assert.strictEqual(stripVTControlCharacters("a\x1b>b"), "ab");
    assert.strictEqual(stripVTControlCharacters("a\x1b]0;title\x07b"), "ab");
    assert.strictEqual(stripVTControlCharacters("\x1b[31mred\x1b[0m"), "red");
    // DCS/APC strings (stronger than Node: whole string removed, NUTIL-04 fix).
    assert.strictEqual(stripVTControlCharacters("a\x1bPqX\x1b\\b"), "ab");
    assert.strictEqual(stripVTControlCharacters("a\x1b_Ghi\x1b\\b"), "ab");
    assert.strictEqual(stripVTControlCharacters("a\x9d0;title\x07b"), "ab");
    for (const input of ["a\x9b31mb", "a\x1bPqX\x1b\\b", "a\x9d0;t\x07b"]) {
        const out = stripVTControlCharacters(input);
        for (const ch of out) {
            const code = ch.codePointAt(0);
            assert.ok(code !== 0x1b && !(code >= 0x80 && code <= 0x9f), `residual control in ${JSON.stringify(out)}`);
        }
        void hex;
    }
    const unterminated = "a\x1b]" + "x".repeat(100000);
    assert.strictEqual(stripVTControlCharacters(unterminated), "a");
});

test("NUTIL-05/NCONS-04: inspect/format/console ignore tampered prototype intrinsics and globals", () => {
    const saved = {
        join: Array.prototype.join,
        push: Array.prototype.push,
        sort: Array.prototype.sort,
        replace: String.prototype.replace,
        charCodeAt: String.prototype.charCodeAt,
        split: String.prototype.split,
        repeat: String.prototype.repeat,
        mapEntries: Map.prototype.entries,
        symbolToString: Symbol.prototype.toString,
        numberToString: Number.prototype.toString,
        jsonStringify: JSON.stringify,
        globalString: globalThis.String,
    };
    let joinCalls = 0;
    let replaceCalls = 0;
    let sortCalls = 0;
    let entriesCalls = 0;
    let symbolCalls = 0;
    Array.prototype.join = function () { joinCalls += 1; return saved.join.apply(this, arguments); };
    Array.prototype.push = function () { return saved.push.apply(this, arguments); };
    Array.prototype.sort = function () { sortCalls += 1; return saved.sort.apply(this, arguments); };
    String.prototype.replace = function () { replaceCalls += 1; return saved.replace.apply(this, arguments); };
    String.prototype.charCodeAt = function () { return saved.charCodeAt.apply(this, arguments); };
    String.prototype.split = function () { return saved.split.apply(this, arguments); };
    String.prototype.repeat = function () { return saved.repeat.apply(this, arguments); };
    Map.prototype.entries = function () { entriesCalls += 1; return saved.mapEntries.apply(this, arguments); };
    Symbol.prototype.toString = function () { symbolCalls += 1; return saved.symbolToString.apply(this, arguments); };
    Number.prototype.toString = function () { return saved.numberToString.apply(this, arguments); };
    JSON.stringify = function () { throw new Error("hijacked JSON.stringify"); };
    globalThis.String = function () { throw new Error("hijacked String"); };
    const warmLogger = fakeLogger();
    warmLogger.logger.log("warm-up");
    let inspected;
    let formatted;
    let sortedText;
    let logged;
    try {
        inspected = inspect({ a: [1, 2], [Symbol("s")]: "x\x1by", m: new Map([[1, 2]]) });
        formatted = format("%j %s", { a: 1 }, "ok");
        sortedText = inspect({ b: 1, a: 2 }, { sorted: true });
        const logger = warmLogger.logger;
        const out = warmLogger.out;
        out.length = 0;
        logger.log({ a: 1 });
        logger.table([{ a: "x".repeat(3) }]);
        logger.group("g");
        logger.log("indented");
        logger.groupEnd();
        logged = saved.join.apply(out, [""]);
    } finally {
        Array.prototype.join = saved.join;
        Array.prototype.push = saved.push;
        Array.prototype.sort = saved.sort;
        String.prototype.replace = saved.replace;
        String.prototype.charCodeAt = saved.charCodeAt;
        String.prototype.split = saved.split;
        String.prototype.repeat = saved.repeat;
        Map.prototype.entries = saved.mapEntries;
        Symbol.prototype.toString = saved.symbolToString;
        Number.prototype.toString = saved.numberToString;
        JSON.stringify = saved.jsonStringify;
        globalThis.String = saved.globalString;
    }
    assert.strictEqual(joinCalls, 0);
    assert.strictEqual(replaceCalls, 0);
    assert.strictEqual(sortCalls, 0);
    assert.strictEqual(entriesCalls, 0);
    assert.strictEqual(symbolCalls, 0);
    assert.ok(inspected.includes("Map(1)"), inspected);
    assert.ok(inspected.includes("\\x1B"), inspected);
    assert.strictEqual(formatted, "{\"a\":1} ok");
    assert.strictEqual(sortedText, "{ a: 2, b: 1 }");
    assert.ok(logged.includes("{ a: 1 }"), logged);
    assert.ok(logged.includes("  indented"), logged);
});

// ---------------------------------------------------------------------------
// node:util — deep equality (NUTIL-06/11)
// ---------------------------------------------------------------------------

test("NUTIL-11: isDeepStrictEqual handles WeakMap/WeakSet/Promise identity, RegExp lastIndex, and Error cause", () => {
    assert.strictEqual(isDeepStrictEqual(new WeakMap(), new WeakMap()), false);
    assert.strictEqual(isDeepStrictEqual(new WeakSet(), new WeakSet()), false);
    const wm = new WeakMap();
    assert.strictEqual(isDeepStrictEqual(wm, wm), true);
    assert.strictEqual(isDeepStrictEqual(Promise.resolve(1), Promise.resolve(2)), false);
    const promise = Promise.resolve(1);
    assert.strictEqual(isDeepStrictEqual(promise, promise), true);
    const a = /x/g;
    const b = /x/g;
    a.lastIndex = 2;
    assert.strictEqual(isDeepStrictEqual(a, b), false);
    assert.strictEqual(isDeepStrictEqual(/x/g, /x/g), true);
    assert.strictEqual(isDeepStrictEqual(new Error("x", { cause: 1 }), new Error("x", { cause: 2 })), false);
    assert.strictEqual(isDeepStrictEqual(new Error("x", { cause: 1 }), new Error("x", { cause: 1 })), true);
    assert.strictEqual(isDeepStrictEqual(new Uint8Array([1]), new Int8Array([1])), false);
    assert.throws(() => nodeAssertLoose.deepEqual(new Uint8Array([1]), new Int8Array([1])));
    assert.throws(() => assert.deepStrictEqual(new Error("x", { cause: 1 }), new Error("x", { cause: 2 })));
});

test("NUTIL-06: Set/Map deep equality stays correct (and fast) for distinct objects", () => {
    const makeSet = (n) => new Set(Array.from({ length: n }, (_, i) => ({ id: i, nested: [i] })));
    const makeMap = (n) => new Map(Array.from({ length: n }, (_, i) => [{ k: i }, { v: i }]));
    assert.strictEqual(isDeepStrictEqual(makeSet(400), makeSet(400)), true);
    assert.strictEqual(isDeepStrictEqual(makeSet(400), makeSet(399)), false);
    const alteredSet = makeSet(400);
    alteredSet.delete({ id: 0, nested: [0] });
    // Replace one element with a differing object.
    const setB = makeSet(400);
    setB.delete([...setB].find((v) => v.id === 399));
    setB.add({ id: 9999, nested: [9999] });
    assert.strictEqual(isDeepStrictEqual(makeSet(400), setB), false);
    void alteredSet;
    assert.strictEqual(isDeepStrictEqual(makeMap(400), makeMap(400)), true);
    const mapB = makeMap(400);
    const victimKey = [...mapB.keys()].find((k) => k.k === 400 - 1);
    mapB.delete(victimKey);
    mapB.set({ k: 9999 }, { v: 9999 });
    assert.strictEqual(isDeepStrictEqual(makeMap(400), mapB), false);
    assert.strictEqual(isDeepStrictEqual(new Set([{ a: 1 }, { b: 2 }]), new Set([{ b: 2 }, { a: 1 }])), true);
});

// ---------------------------------------------------------------------------
// node:util — size/depth bounds (NUTIL-08/09/13/16, NCONS-08/09)
// ---------------------------------------------------------------------------

test("NUTIL-08/09: inspect applies default string/collection caps and null means unlimited", () => {
    const long = inspect("x".repeat(20000));
    assert.strictEqual(long.length, 10027);
    assert.ok(long.startsWith("'xxxx"), long.slice(0, 20));
    assert.ok(long.endsWith("'... 10000 more characters"), long.slice(-40));
    assert.strictEqual(inspect("abcd", { maxStringLength: 2 }), "'ab'... 2 more characters");
    assert.strictEqual(inspect("abc", { maxStringLength: 0 }), "''... 3 more characters");
    assert.strictEqual(inspect("x".repeat(20000), { maxStringLength: null }).length, 20002);

    const bigSet = new Set(Array.from({ length: 1000 }, (_, i) => i));
    assert.ok(inspect(bigSet).length < 1000, inspect(bigSet).length);
    assert.strictEqual(
        inspect(new Set(Array.from({ length: 200 }, (_, i) => i)), { maxArrayLength: 5 }),
        "Set(200) { 0, 1, 2, 3, 4, ... 195 more items }",
    );
    assert.strictEqual(
        inspect(new Map(Array.from({ length: 200 }, (_, i) => [i, i])), { maxArrayLength: 5 }),
        "Map(200) { 0 => 0, 1 => 1, 2 => 2, 3 => 3, 4 => 4, ... 195 more items }",
    );
    assert.strictEqual(inspect(new Set([1, 2]), { maxArrayLength: 0 }), "Set(2) { ... 2 more items }");
    const unlimited = inspect(Array.from({ length: 200 }, (_, i) => i), { maxArrayLength: null });
    assert.ok(unlimited.includes("199") && !unlimited.includes("more items"), unlimited.slice(-40));
    assert.strictEqual(inspect([1, 2], { maxArrayLength: 0 }), "[ ... 2 more items ]");
});

test("NUTIL-13: inspect depth limits match Node off-by-one semantics", () => {
    assert.strictEqual(inspect({ a: { b: 1 } }, { depth: 0 }), "{ a: [Object] }");
    assert.strictEqual(inspect({ a: { b: { c: 1 } } }, { depth: 1 }), "{ a: { b: [Object] } }");
    assert.strictEqual(inspect({ a: { b: { c: 1 } } }, { depth: 2 }), "{ a: { b: { c: 1 } } }");
    assert.strictEqual(inspect({ a: { b: { c: { d: 1 } } } }), "{ a: { b: { c: [Object] } } }");
    assert.strictEqual(inspect({ a: 1 }, { depth: -1 }), "[Object]");
    assert.strictEqual(inspect([1, [2]], { depth: 0 }), "[ 1, [Array] ]");
    assert.strictEqual(inspect(new Set([{ a: 1 }]), { depth: 0 }), "Set(1) { [Object] }");
    assert.strictEqual(inspect(new Map([["k", 1]]), { depth: 0 }), "Map(1) { 'k' => 1 }");
    assert.strictEqual(inspect({ m: new Map([["k", 1]]) }, { depth: 0 }), "{ m: [Map] }");
    assert.strictEqual(inspect({ s: new Set([1]) }, { depth: 0 }), "{ s: [Set] }");
});

test("NUTIL-16/NCONS-09: custom hooks cannot recurse forever; deep and DAG inputs stay bounded", () => {
    const selfCustom = { [inspect.custom]() { return selfCustom; } };
    const selfText = inspect(selfCustom);
    assert.strictEqual(typeof selfText, "string");
    assert.ok(selfText.includes("nodejs.util.inspect.custom"), selfText);
    assert.strictEqual(
        inspect({ [inspect.custom]() { throw new Error("hook-boom"); } }).includes("<Inspection threw ("),
        true,
    );
    // Remaining-depth argument and options argument match Node.
    assert.strictEqual(inspect({ a: { [inspect.custom](d) { return "d" + d; } } }, { depth: 4 }), "{ a: d3 }");
    assert.strictEqual(inspect({ [inspect.custom](d) { return "d=" + d; } }, { depth: null }), "d=null");
    let hookOpts = null;
    inspect({ [inspect.custom](d, o) { hookOpts = o; return "x"; } }, { depth: 5 });
    assert.strictEqual(hookOpts.depth, 5);
    assert.strictEqual(hookOpts.maxArrayLength, 100);
    assert.strictEqual(hookOpts.breakLength, 80);

    let deep = { v: 1 };
    for (let i = 0; i < 300; i += 1) deep = { n: deep };
    const deepText = inspect(deep, { depth: null });
    assert.ok(!deepText.includes("<Inspection threw"), deepText);
    if (Vael.engine === "vael-lite") assert.ok(deepText.includes("[Object]"), deepText);
    assert.ok(deepText.length > (Vael.engine === "vael-lite" ? 400 : 1000), deepText.length);

    let dag = { v: 1 };
    for (let i = 0; i < 14; i += 1) dag = { a: dag, b: dag };
    const dagText = inspect(dag, { depth: null });
    assert.ok(dagText.length < 500000, `DAG output unbounded: ${dagText.length}`);
});

// ---------------------------------------------------------------------------
// node:util — inspect options and type dispatch (NUTIL-14/15/25/26/28)
// ---------------------------------------------------------------------------

test("NUTIL-14: inspect colors, showHidden, showProxy, breakLength, compact, numericSeparator, and statics", () => {
    assert.strictEqual(inspect({ a: 1 }, { colors: true }), "{ a: \x1b[33m1\x1b[39m }");
    assert.strictEqual(inspect("hi", { colors: true }), "\x1b[32m'hi'\x1b[39m");
    assert.strictEqual(inspect(true, { colors: true }), "\x1b[33mtrue\x1b[39m");
    assert.strictEqual(inspect(null, { colors: true }), "\x1b[1mnull\x1b[22m");
    assert.strictEqual(inspect(undefined, { colors: true }), "\x1b[90mundefined\x1b[39m");
    assert.strictEqual(inspect(10n, { colors: true }), "\x1b[33m10n\x1b[39m");
    assert.strictEqual(inspect(Symbol("s"), { colors: true }), "\x1b[32mSymbol(s)\x1b[39m");
    assert.strictEqual(inspect(/x/gi, { colors: true }), "\x1b[32m/\x1b[39m\x1b[33mx\x1b[39m\x1b[32m/\x1b[39m\x1b[31mgi\x1b[39m");
    assert.ok(inspect(new Date(0), { colors: true }).startsWith("\x1b[35m"));

    assert.strictEqual(inspect([1], { showHidden: true }), "[ 1, [length]: 1 ]");
    const hiddenObj = { a: 1 };
    Object.defineProperty(hiddenObj, "b", { value: 2, enumerable: false });
    assert.strictEqual(inspect(hiddenObj, { showHidden: true }), "{ a: 1, [b]: 2 }");
    assert.strictEqual(inspect(hiddenObj), "{ a: 1 }");

    assert.strictEqual(
        inspect([1, 2, 3, 4, 5, 6, 7, 8, 9, 10], { breakLength: 10 }),
        "[\n  1,\n  2,\n  3,\n  4,\n  5,\n  6,\n  7,\n  8,\n  9,\n  10\n]",
    );
    assert.strictEqual(inspect({ a: 1, b: 2 }, { compact: false }), "{\n  a: 1,\n  b: 2\n}");
    assert.strictEqual(inspect([1, 2], { compact: false }), "[\n  1,\n  2\n]");
    assert.strictEqual(inspect({ a: { b: { c: 1 } }, d: 2 }, { compact: 1 }), "{\n  a: {\n    b: { c: 1 }\n  },\n  d: 2\n}");
    assert.strictEqual(inspect({ a: 1, b: 2 }, { compact: 3 }), "{ a: 1, b: 2 }");

    assert.strictEqual(inspect(1000000, { numericSeparator: true }), "1_000_000");
    assert.strictEqual(inspect(-1000000, { numericSeparator: true }), "-1_000_000");
    assert.strictEqual(inspect(1234.5678, { numericSeparator: true }), "1_234.567_8");
    assert.strictEqual(inspect(12345678901234567890n, { numericSeparator: true }), "12_345_678_901_234_567_890n");
    assert.strictEqual(inspect([1000000], { numericSeparator: true }), "[ 1_000_000 ]");

    assert.deepStrictEqual(inspect.colors.yellow, [33, 39]);
    assert.deepStrictEqual(inspect.colors.green, [32, 39]);
    assert.strictEqual(inspect.styles.string, "green");
    assert.strictEqual(inspect.styles.number, "yellow");
    assert.deepStrictEqual(inspect.defaultOptions, {
        showHidden: false, depth: 2, colors: false, customInspect: true, showProxy: false,
        maxArrayLength: 100, maxStringLength: 10000, breakLength: 80, compact: 3,
        sorted: false, getters: false, numericSeparator: false,
    });
    assert.ok(formatWithOptions({ colors: true }, "%O", { a: 1 }).includes("\x1b[33m1\x1b[39m"));
});

test("NUTIL-15: inspect dispatches boxed, typed, buffer, URL, weak, arguments, function, namespace, and promise values", () => {
    assert.strictEqual(inspect(new Number(3)), "[Number: 3]");
    assert.strictEqual(inspect(Object(true)), "[Boolean: true]");
    assert.strictEqual(inspect(Object("ab")), "[String: 'ab']");
    assert.strictEqual(inspect(Object(1n)), "[BigInt: 1n]");
    assert.strictEqual(inspect(Object(Symbol("s"))), "[Symbol: Symbol(s)]");
    const boxedExtra = new Number(3);
    boxedExtra.x = 1;
    assert.strictEqual(inspect(boxedExtra), "[Number: 3] { x: 1 }");

    assert.strictEqual(inspect(new Uint8Array([1, 2])), "Uint8Array(2) [ 1, 2 ]");
    assert.strictEqual(inspect(new Float64Array([1.5, NaN])), "Float64Array(2) [ 1.5, NaN ]");
    assert.strictEqual(inspect(new BigInt64Array([1n, -2n])), "BigInt64Array(2) [ 1n, -2n ]");
    assert.strictEqual(inspect(new Uint8Array([1, 2, 3, 4, 5]), { maxArrayLength: 2 }), "Uint8Array(5) [ 1, 2, ... 3 more items ]");
    assert.strictEqual(inspect(Buffer.from([1, 2])), "<Buffer 01 02>");
    assert.ok(inspect(new Uint8Array(0)) === "Uint8Array(0) []");

    const ab = new ArrayBuffer(4);
    new Uint8Array(ab).set([1, 2, 255, 16]);
    assert.strictEqual(inspect(ab), "ArrayBuffer { [Uint8Contents]: <01 02 ff 10>, [byteLength]: 4 }");
    assert.strictEqual(inspect(new ArrayBuffer(0)), "ArrayBuffer { [Uint8Contents]: <>, [byteLength]: 0 }");
    const sab = new SharedArrayBuffer(3);
    new Uint8Array(sab).set([9, 8, 7]);
    assert.strictEqual(inspect(sab), "SharedArrayBuffer { [Uint8Contents]: <09 08 07>, [byteLength]: 3 }");
    const dvText = inspect(new DataView(new ArrayBuffer(2)));
    assert.ok(dvText.includes("[byteLength]: 2"), dvText);
    assert.ok(dvText.includes("[byteOffset]: 0"), dvText);
    assert.ok(dvText.includes("[buffer]"), dvText);

    const urlText = inspect(new URL("https://example.com/x?a=1"));
    for (const part of ["href: 'https://example.com/x?a=1'", "origin: 'https://example.com'", "pathname: '/x'", "search: '?a=1'", "searchParams: URLSearchParams { 'a' => '1' }"]) {
        assert.ok(urlText.includes(part), urlText);
    }
    assert.strictEqual(inspect(new URLSearchParams("a=1&b=2")), "URLSearchParams { 'a' => '1', 'b' => '2' }");

    assert.strictEqual(inspect(new WeakMap()), "WeakMap { <items unknown> }");
    assert.strictEqual(inspect(new WeakSet()), "WeakSet { <items unknown> }");
    assert.strictEqual(inspect((function () { return arguments; })(1, 2)), "[Arguments] { '0': 1, '1': 2 }");

    function namedFn() {}
    namedFn.x = 1;
    assert.strictEqual(inspect(namedFn), "[Function: namedFn] { x: 1 }");
    assert.strictEqual(inspect(function () {}), "[Function (anonymous)]");
    assert.strictEqual(inspect(class Foo {}), "[class Foo]");
    delete namedFn.x;
    assert.strictEqual(inspect(namedFn), "[Function: namedFn]");

    assert.strictEqual(inspect({ [Symbol("s")]: 1 }), "{ Symbol(s): 1 }");
    assert.strictEqual(inspect(Promise.resolve(1)), "Promise { 1 }");
    assert.strictEqual(inspect(Promise.resolve({ a: 1 })), "Promise { { a: 1 } }");
    assert.strictEqual(inspect(new Promise(() => {})), "Promise { <pending> }");
    const rejectedPromise = Promise.reject(42);
    assert.strictEqual(inspect(rejectedPromise), "Promise { <rejected> 42 }");
    rejectedPromise.catch(() => {});

    assert.strictEqual(inspect(Math), "Object [Math] {}");
    assert.strictEqual(inspect(JSON), "Object [JSON] {}");
    const nullProto = Object.create(null);
    nullProto.a = 1;
    assert.strictEqual(inspect(nullProto), "[Object: null prototype] { a: 1 }");
    class Foo { constructor() { this.a = 1; } }
    assert.strictEqual(inspect(new Foo()), "Foo { a: 1 }");
});

test("NUTIL-25/26/28: error inspection, circular refs, and custom stacks", () => {
    const errText = inspect(new Error("boom"));
    assert.ok(errText.startsWith("Error: boom"), errText.slice(0, 60));
    assert.ok(errText.includes("at "), errText.slice(0, 200));
    const custom = new Error("m");
    custom.stack = "CUSTOM";
    assert.strictEqual(inspect(custom), "[CUSTOM]");
    const numericStack = new Error("m");
    try {
        numericStack.stack = 42;
        assert.ok(inspect(numericStack).includes("42"), inspect(numericStack));
    } catch (stackErr) {
        // Lite's Error.prototype.stack setter rejects non-strings eagerly.
        assert.ok(stackErr instanceof TypeError, String(stackErr));
    }
    const causeText = inspect(new Error("m", { cause: { a: 1 } }));
    assert.ok(causeText.includes("[cause]: { a: 1 }"), causeText);

    const circular = {};
    circular.self = circular;
    assert.strictEqual(inspect(circular), "<ref *1> { self: [Circular *1] }");
    const circArr = [];
    circArr.push(circArr);
    assert.strictEqual(inspect(circArr), "<ref *1> [ [Circular *1] ]");
    const shared = { x: 1 };
    assert.strictEqual(inspect({ a: shared, b: shared }), "{ a: { x: 1 }, b: { x: 1 } }");
});

// ---------------------------------------------------------------------------
// node:util — format (NUTIL-17, NCONS-21)
// ---------------------------------------------------------------------------

test("NUTIL-17: format placeholders match Node semantics", () => {
    assert.strictEqual(format("%s", { a: 1 }), "{ a: 1 }");
    assert.strictEqual(format("%s", [1, 2]), "[ 1, 2 ]");
    assert.strictEqual(format("%s", { [inspect.custom]() { return "C"; } }), "C");
    assert.strictEqual(format("%s", 42), "42");
    assert.strictEqual(format("%s", "str"), "str");
    assert.ok(format("%o", { a: { b: { c: { d: { e: 1 } } } } }).includes("e: 1"));
    assert.strictEqual(formatWithOptions({ depth: 1 }, "%O", { a: { b: { c: 1 } } }), "{ a: { b: [Object] } }");
    assert.throws(() => format("%j", 5n), TypeError);
    assert.throws(() => format("%j", { toJSON() { throw new Error("boom"); } }), /boom/);
    const circ = {};
    circ.self = circ;
    assert.strictEqual(format("%j", circ), "[Circular]");
    assert.strictEqual(format("a%%b"), "a%%b");
    assert.strictEqual(format("%s%%"), "%s%%");
    assert.strictEqual(format("a%%b", 1), "a%b 1");
    assert.strictEqual(format(), "");
    assert.strictEqual(format(undefined), "undefined");
    assert.strictEqual(format("%s %d %i %f", "x", "12x", "12x", "1.5x"), "x NaN 12 1.5");
});

// ---------------------------------------------------------------------------
// node:util — parseArgs (NUTIL-12/21/24)
// ---------------------------------------------------------------------------

test("NUTIL-12/21: parseArgs short flags, validation, negation, and tokens", () => {
    const parsedValues = (cfg) => { const r = parseArgs(cfg); return { ...r, values: { ...r.values } }; };
    assert.deepStrictEqual(parsedValues({ args: ["-a"], options: { a: { type: "boolean" } } }).values, { a: true });
    assert.deepStrictEqual(parsedValues({ args: ["-a", "v"], options: { a: { type: "string" } } }).values, { a: "v" });
    assert.deepStrictEqual(
        parsedValues({ args: ["-ab"], options: { a: { type: "boolean" }, b: { type: "boolean" } } }).values,
        { a: true, b: true },
    );
    assert.deepStrictEqual(parsedValues({ args: ["-a=v"], options: { a: { type: "string" } } }).values, { a: "=v" });
    // Explicit short wins over a single-character long name; first explicit wins among duplicates.
    assert.deepStrictEqual(
        parsedValues({ args: ["-a"], options: { a: { type: "boolean" }, b: { type: "boolean", short: "a" } } }).values,
        { b: true },
    );
    assert.deepStrictEqual(
        parsedValues({ args: ["-x"], options: { a: { type: "boolean", short: "x" }, b: { type: "boolean", short: "x" } } }).values,
        { a: true },
    );

    assertThrowsCode(() => parsedValues({ args: "abc", options: {} }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: null } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: { type: "number" } } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: {} } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: { type: "boolean", short: 5 } } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: { type: "boolean", short: "ab" } } }), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: { type: "string", default: ["a"] } } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: { type: "string", multiple: true, default: "a" } } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: { type: "boolean", default: "yes" } } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: { type: "string", multiple: "yes" } } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], options: { x: { type: "string", multiple: true, default: ["a", 5] } } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => parsedValues({ args: [], strict: "yes" }), "ERR_INVALID_ARG_TYPE");
    assert.deepStrictEqual(
        parsedValues({ args: [], options: { x: { type: "string", multiple: true, default: ["a"] } } }).values,
        { x: ["a"] },
    );

    assert.deepStrictEqual(parsedValues({ args: ["--no-zz"], strict: false, allowNegative: true }).values, { zz: false });
    assert.deepStrictEqual(
        parsedValues({ args: ["--foo=bar"], options: { foo: { type: "boolean" } }, strict: false }).values,
        { foo: "bar" },
    );
    assert.deepStrictEqual(parsedValues({ args: ["--=x"], strict: false }).values, { "=x": true });
    assert.deepStrictEqual(
        parsedValues({ args: ["--no-x"], options: { x: { type: "boolean" } }, allowNegative: true }).values,
        { x: false },
    );
    assert.deepStrictEqual(parsedValues({ args: ["--zz=bar"], strict: false }).values, { zz: "bar" });

    const boolToken = parseArgs({ args: ["--x"], options: { x: { type: "boolean" } }, tokens: true }).tokens;
    assert.deepStrictEqual(boolToken, [{ kind: "option", name: "x", rawName: "--x", index: 0 }]);
    const strToken = parseArgs({ args: ["--x=v"], options: { x: { type: "string" } }, tokens: true }).tokens;
    assert.deepStrictEqual(strToken, [{ kind: "option", name: "x", rawName: "--x", index: 0, value: "v", inlineValue: true }]);
    const nextToken = parseArgs({ args: ["--x", "v"], options: { x: { type: "string" } }, tokens: true }).tokens;
    assert.deepStrictEqual(nextToken, [{ kind: "option", name: "x", rawName: "--x", index: 0, value: "v", inlineValue: false }]);

    // Prototype-pollution safety is preserved.
    const polluted = parseArgs({ args: ["--__proto__=x", "--constructor=y"], strict: false });
    assert.strictEqual(Object.getPrototypeOf(polluted.values), null);
    assert.strictEqual({}.x, undefined);
});

// ---------------------------------------------------------------------------
// node:util — promisify/callbackify/deprecate/styleText (NUTIL-18/19/20/27)
// ---------------------------------------------------------------------------

test("NUTIL-20/27: promisify and callbackify preserve name/statics and validate custom hooks", async () => {
    function foo(callback) { callback(null, 42); }
    foo.bar = 1;
    const promisified = promisify(foo);
    assert.strictEqual(promisified.name, "foo");
    assert.strictEqual(promisified.bar, 1);
    assert.strictEqual(await promisified(), 42);

    const badCustom = () => {};
    badCustom[promisify.custom] = 5;
    assertThrowsCode(() => promisify(badCustom), "ERR_INVALID_ARG_TYPE");
    const goodCustom = () => {};
    goodCustom[promisify.custom] = () => "custom-result";
    assert.strictEqual(promisify(goodCustom)(), "custom-result");

    async function bar() { return 7; }
    bar.baz = 2;
    const callbackified = callbackify(bar);
    assert.strictEqual(callbackified.name, "barCallbackified");
    assert.strictEqual(callbackified.baz, 2);
    assert.strictEqual(callbackify(async () => 1).name, "Callbackified");
    const value = await new Promise((resolvePromise, rejectPromise) => {
        callbackified((err, result) => (err ? rejectPromise(err) : resolvePromise(result)));
    });
    assert.strictEqual(value, 7);

    const callbackifiedFalsy = callbackify(async () => { throw undefined; });
    const falsyError = await new Promise((resolvePromise) => {
        callbackifiedFalsy((err) => resolvePromise(err));
    });
    assert.strictEqual(falsyError.code, "ERR_FALSY_VALUE_REJECTION");
    assert.strictEqual(falsyError.message, "Promise was rejected with falsy value");
    assert.strictEqual(falsyError.reason, undefined);
    assert.ok(Object.hasOwn(falsyError, "reason"));
});

test("NUTIL-18: deprecate emits through process.emitWarning once and preserves statics/prototype", async () => {
    function foo() { return 42; }
    foo.bar = 1;
    const deprecated = deprecate(foo, "foo is deprecated", "DEP9999");
    assert.strictEqual(deprecated.bar, 1);
    assert.strictEqual(Object.getPrototypeOf(deprecated), foo);
    assert.strictEqual(deprecated.name, "deprecated");

    const warnings = captureWarnings();
    try {
        assert.strictEqual(deprecated(), 42);
        deprecated();
        await tick(20);
    } finally {
        warnings.stop();
    }
    const depWarnings = warnings.seen.filter((w) => w.code === "DEP9999");
    assert.strictEqual(depWarnings.length, 1);
    assert.strictEqual(depWarnings[0].name, "DeprecationWarning");
    assert.strictEqual(depWarnings[0].message, "foo is deprecated");

    const savedNo = processModule.noDeprecation;
    processModule.noDeprecation = true;
    const warnings2 = captureWarnings();
    try {
        deprecate(() => 1, "silent")();
        await tick(20);
    } finally {
        warnings2.stop();
        processModule.noDeprecation = savedNo;
    }
    assert.strictEqual(warnings2.seen.filter((w) => w.message === "silent").length, 0);

    const savedThrow = processModule.throwDeprecation;
    processModule.throwDeprecation = true;
    try {
        assert.throws(
            () => deprecate(() => 1, "throws-now", "DEP8888")(),
            (err) => err.code === "DEP8888" && err.name === "DeprecationWarning",
        );
    } finally {
        processModule.throwDeprecation = savedThrow;
    }
});

test("NUTIL-18b: deprecate validates code as string at creation and dedupes warnings per code across wrappers", async () => {
    assertThrowsCode(() => deprecate(() => {}, "m", 123), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => deprecate(() => {}, "m", null), "ERR_INVALID_ARG_TYPE");

    const warnings = captureWarnings();
    try {
        deprecate(() => 1, "shared-code", "DEP_SAME")();
        deprecate(() => 2, "shared-code", "DEP_SAME")();
        await tick(20);
    } finally {
        warnings.stop();
    }
    assert.strictEqual(warnings.seen.filter((w) => w.code === "DEP_SAME").length, 1);
});

test("NUTIL-19: styleText validates formats/streams, honors TTY, and supports none", () => {
    assert.strictEqual(styleText("none", "x"), "x");
    assert.strictEqual(styleText(["none", "bold"], "x"), "x");
    assert.strictEqual(styleText([], "x"), "x");
    const ttyStream = { isTTY: true, write() { return true; }, on() { return this; } };
    const plainStream = { isTTY: false, write() { return true; }, on() { return this; } };
    assert.strictEqual(styleText("bold", "x", { stream: plainStream }), "x");
    assert.strictEqual(styleText("bold", "x", { stream: ttyStream }), "\x1b[1mx\x1b[22m");
    assert.strictEqual(styleText(["bold", "red"], "x", { stream: ttyStream, validateStream: true }), "\x1b[1m\x1b[31mx\x1b[39m\x1b[22m");
    assert.strictEqual(styleText("bold", "x", { validateStream: false }), "\x1b[1mx\x1b[22m");
    assertThrowsCode(() => styleText("bold", "x", { validateStream: "yes" }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => styleText("bold", "x", { stream: { isTTY: false } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => styleText("bold", "x", { stream: { isTTY: true, write() {} } }), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => styleText("bogus", "x"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => styleText(5, "x"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => styleText(["bold", 5], "x"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => styleText("bold", 5), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => styleText("bold", "x", "yes"), "ERR_INVALID_ARG_TYPE");
});

// ---------------------------------------------------------------------------
// node:util — aborted / parseEnv perf semantics (NUTIL-23/07)
// ---------------------------------------------------------------------------

test("NUTIL-23: util.aborted requires a genuine AbortSignal and settles promptly", async () => {
    const duck = { aborted: false, addEventListener() {}, removeEventListener() {} };
    const duckResult = await Promise.race([
        util.aborted(duck, {}).then(() => "resolved", (err) => "rejected:" + err.code),
        tick(30).then(() => "pending"),
    ]);
    assert.strictEqual(duckResult, "rejected:ERR_INVALID_ARG_TYPE");

    const controller = new AbortController();
    const resource = {};
    const pending = util.aborted(controller.signal, resource);
    controller.abort();
    assert.strictEqual(await pending, undefined);
    void resource;

    const already = new AbortController();
    already.abort();
    const alreadyResource = {};
    assert.strictEqual(await util.aborted(already.signal, alreadyResource), undefined);
    void alreadyResource;

    await assert.rejects(
        util.aborted({}, {}),
        (err) => err.code === "ERR_INVALID_ARG_TYPE" && err.message.includes("signal is not of type AbortSignal"),
    );
    await assertRejectsCode(util.aborted(new AbortController().signal, null), "ERR_INVALID_ARG_TYPE");
});

test("NUTIL-07: parseEnv handles large CRLF input correctly", () => {
    const lines = [];
    for (let i = 0; i < 5000; i += 1) lines.push(`K${i}=v${i}`);
    const parsed = parseEnv(lines.join("\r\n") + "\r\nLAST=done\r\n");
    assert.strictEqual(parsed.K0, "v0");
    assert.strictEqual(parsed.K4999, "v4999");
    assert.strictEqual(parsed.LAST, "done");
    assert.strictEqual(Object.getPrototypeOf(parsed), null);
    assert.deepStrictEqual({ ...parseEnv("A=1\nB=\"two\"\n# comment\nC=\n") }, { A: "1", B: "two", C: "" });
});

// ---------------------------------------------------------------------------
// node:util — missing exports (NUTIL-10)
// ---------------------------------------------------------------------------

test("NUTIL-10: node:util and node:util/types export the full Node v26 surface", () => {
    const expectedUtil = [
        "MIMEParams", "MIMEType", "TextDecoder", "TextEncoder", "_errnoException", "_exceptionWithHostPort",
        "_extend", "aborted", "callbackify", "convertProcessSignalToExitCode", "debounce", "debug", "debuglog",
        "default", "deprecate", "diff", "format", "formatWithOptions", "getCallSites", "getSystemErrorMap",
        "getSystemErrorMessage", "getSystemErrorName", "inherits", "inspect", "isArray", "isDeepStrictEqual",
        "isPartialDeepStrictEqual", "markPromiseAsHandled", "parseArgs", "parseEnv", "promisify", "setTraceSigInt",
        "stripVTControlCharacters", "styleText", "throttle", "toUSVString", "transferableAbortController",
        "transferableAbortSignal", "types",
    ].sort();
    assert.deepStrictEqual(Object.keys(utilNs).sort(), expectedUtil);
    const expectedTypes = [
        "default", "isAnyArrayBuffer", "isArgumentsObject", "isArrayBuffer", "isArrayBufferView", "isAsyncFunction",
        "isBigInt64Array", "isBigIntObject", "isBigUint64Array", "isBooleanObject", "isBoxedPrimitive", "isCryptoKey",
        "isDataView", "isDate", "isExternal", "isFloat16Array", "isFloat32Array", "isFloat64Array",
        "isGeneratorFunction", "isGeneratorObject", "isInt16Array", "isInt32Array", "isInt8Array", "isKeyObject",
        "isMap", "isMapIterator", "isModuleNamespaceObject", "isNativeError", "isNumberObject", "isPromise",
        "isProxy", "isRegExp", "isSet", "isSetIterator", "isSharedArrayBuffer", "isStringObject", "isSymbolObject",
        "isTypedArray", "isUint16Array", "isUint32Array", "isUint8Array", "isUint8ClampedArray", "isWeakMap", "isWeakSet",
    ].sort();
    assert.deepStrictEqual(Object.keys(utilTypesNs).sort(), expectedTypes);
    for (const name of expectedUtil) {
        if (name !== "default" && name !== "types") assert.strictEqual(typeof util[name], "function", name);
    }
});

test("NUTIL-10: system-error helpers, signal codes, toUSVString, isArray, and partial equality", () => {
    assert.strictEqual(getSystemErrorName(-22), "EINVAL");
    assert.strictEqual(getSystemErrorName(-2), "ENOENT");
    assert.strictEqual(getSystemErrorMessage(-22), "invalid argument");
    assert.strictEqual(getSystemErrorName(-9998), "Unknown system error -9998");
    assertThrowsCode(() => getSystemErrorName(9999), "ERR_OUT_OF_RANGE");
    assertThrowsCode(() => getSystemErrorName("x"), "ERR_INVALID_ARG_TYPE");
    const map = getSystemErrorMap();
    assert.ok(map instanceof Map);
    assert.deepStrictEqual(map.get(-22), ["EINVAL", "invalid argument"]);
    assert.ok(map.size >= 80);

    const errnoErr = _errnoException(-2, "open", "/tmp/x");
    assert.strictEqual(errnoErr.code, "ENOENT");
    assert.strictEqual(errnoErr.errno, -2);
    assert.strictEqual(errnoErr.syscall, "open");
    assert.strictEqual(errnoErr.message, "open ENOENT /tmp/x");
    assert.strictEqual(_errnoException(-2).message, "undefined ENOENT");
    const hostPortErr = _exceptionWithHostPort(-111, "connect", "127.0.0.1", 80);
    assert.strictEqual(hostPortErr.code, "ECONNREFUSED");
    assert.strictEqual(hostPortErr.address, "127.0.0.1");
    assert.strictEqual(hostPortErr.port, 80);
    assert.strictEqual(hostPortErr.message, "connect ECONNREFUSED 127.0.0.1:80");

    assert.strictEqual(convertProcessSignalToExitCode("SIGINT"), 130);
    assert.strictEqual(convertProcessSignalToExitCode("SIGTERM"), 143);
    assertThrowsCode(() => convertProcessSignalToExitCode("BOGUSXYZ"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => convertProcessSignalToExitCode(5), "ERR_INVALID_ARG_VALUE");

    assert.strictEqual(toUSVString("a\ud800b"), "a\ufffdb");
    assert.strictEqual(toUSVString("a\udc00b"), "a\ufffdb");
    assert.strictEqual(toUSVString("pair\ud83d\ude00ok"), "pair\ud83d\ude00ok");
    assert.strictEqual(toUSVString(5), "5");

    assert.strictEqual(isArray([]), true);
    assert.strictEqual(isArray({}), false);

    assert.strictEqual(isPartialDeepStrictEqual({ a: 1, b: 2 }, { a: 1 }), true);
    assert.strictEqual(isPartialDeepStrictEqual({ a: 1 }, { a: 1, b: 2 }), false);
    assert.strictEqual(isPartialDeepStrictEqual([1, 2, 3], [1, 2]), true);
    assert.strictEqual(isPartialDeepStrictEqual([1, 2], [1, 2, 3]), false);
    assert.strictEqual(isPartialDeepStrictEqual({ a: { b: 1, c: 2 } }, { a: { b: 1 } }), true);
    assert.strictEqual(isPartialDeepStrictEqual(1, 1), true);
    assert.strictEqual(isPartialDeepStrictEqual(1, 2), false);

    const target = { a: 1 };
    assert.strictEqual(_extend(target, { b: 2 }), target);
    assert.deepStrictEqual(target, { a: 1, b: 2 });
});

test("NUTIL-10: MIMEType and MIMEParams parse, serialize, and validate", () => {
    const mime = new MIMEType("text/html; charset=utf-8");
    assert.strictEqual(mime.type, "text");
    assert.strictEqual(mime.subtype, "html");
    assert.strictEqual(mime.essence, "text/html");
    assert.ok(mime.params instanceof MIMEParams);
    assert.strictEqual(mime.params.get("charset"), "utf-8");
    assert.strictEqual(mime.toString(), "text/html;charset=utf-8");
    assert.throws(() => new MIMEType("bogus"), (err) => err.code === "ERR_INVALID_MIME_SYNTAX");
    assert.throws(() => new MIMEType("text/"), (err) => err.code === "ERR_INVALID_MIME_SYNTAX");
    assert.throws(() => new MIMEType(5), (err) => err.code === "ERR_INVALID_MIME_SYNTAX");
    const upper = new MIMEType("TEXT/HTML; CHARSET=UTF-8");
    assert.strictEqual(upper.essence, "text/html");
    assert.strictEqual(upper.params.get("charset"), "UTF-8");
    const quoted = new MIMEType("text/html; a=\"b c\"");
    assert.strictEqual(quoted.params.get("a"), "b c");
    assert.strictEqual(quoted.toString(), "text/html;a=\"b c\"");
    assert.strictEqual(new MIMEType("text/html; a=1; a=2").params.get("a"), "1");

    const params = new MIMEParams();
    params.set("A", "1");
    params.set("a", "2");
    assert.strictEqual(params.get("a"), "2");
    assert.strictEqual(params.get("missing"), null);
    assert.strictEqual(params.has("A"), true);
    assert.deepStrictEqual([...params.entries()], [["a", "2"]]);
    assert.strictEqual(params.toString(), "a=2");
    assert.strictEqual(params.toJSON(), "a=2");
    assert.strictEqual(params.delete("a"), true);
    assert.strictEqual(params.delete("a"), false);
    mime.params.set("X-Test", "yes");
    assert.ok(mime.toString().includes("x-test=yes"), mime.toString());
});

test("NUTIL-10: getCallSites, setTraceSigInt, markPromiseAsHandled, and transferable abort helpers", async () => {
    const frames = getCallSites(2);
    assert.strictEqual(frames.length, 2);
    for (const frame of frames) {
        assert.strictEqual(Object.getPrototypeOf(frame), null);
        assert.strictEqual(typeof frame.functionName, "string");
        assert.strictEqual(typeof frame.scriptName, "string");
        assert.strictEqual(typeof frame.lineNumber, "number");
        assert.strictEqual(typeof frame.columnNumber, "number");
    }
    assert.ok(getCallSites().length >= 1);
    assertThrowsCode(() => getCallSites(0), "ERR_OUT_OF_RANGE");
    assertThrowsCode(() => getCallSites("x"), "ERR_INVALID_ARG_TYPE");

    const sigintBefore = processModule.listenerCount("SIGINT");
    assert.strictEqual(setTraceSigInt(true), undefined);
    assert.strictEqual(processModule.listenerCount("SIGINT"), sigintBefore + 1);
    assertThrowsCode(() => setTraceSigInt("x"), "ERR_INVALID_ARG_TYPE");
    assert.strictEqual(setTraceSigInt(false), undefined);
    assert.strictEqual(processModule.listenerCount("SIGINT"), sigintBefore);

    const rejected = Promise.reject(new Error("handled"));
    markPromiseAsHandled(rejected);
    assertThrowsCode(() => markPromiseAsHandled({}), "ERR_INVALID_ARG_TYPE");
    await tick(10);

    const controller = new AbortController();
    assert.strictEqual(transferableAbortSignal(controller.signal), controller.signal);
    assertThrowsCode(() => transferableAbortSignal({}), "ERR_INVALID_ARG_TYPE");
    const transferred = transferableAbortController();
    assert.ok(transferred instanceof AbortController);
    assert.notStrictEqual(transferred, controller);
    assert.strictEqual(transferred.signal.aborted, false);
    controller.abort();
    assert.strictEqual(transferred.signal.aborted, false);
    assertThrowsCode(() => transferableAbortController({}), "ERR_INVALID_ARG_TYPE");
});

test("NUTIL-10: diff, debounce, and throttle behave per Node contracts", async () => {
    assert.deepStrictEqual(diff("abc", "adc"), [[0, "a"], [1, "b"], [-1, "d"], [0, "c"]]);
    assert.deepStrictEqual(diff("a", "b"), [[1, "a"], [-1, "b"]]);
    assert.deepStrictEqual(diff("same", "same"), []);
    assert.deepStrictEqual(diff(["1", "2"], ["1", "3"]), [[0, "1"], [1, "2"], [-1, "3"]]);
    assertThrowsCode(() => diff({}, "x"), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => diff([1], ["1"]), "ERR_INVALID_ARG_TYPE");

    let debounceCalls = 0;
    const debounced = debounce((n) => { debounceCalls += 1; return n * 2; }, 20);
    const first = debounced(1);
    const second = debounced(21);
    // Node v26: `pending` is the latest pending promise (or null).
    assert.strictEqual(debounced.pending, second);
    assert.strictEqual(debounced.pendingCount, 2);
    assert.strictEqual(await second, 42);
    assert.strictEqual(await first, 42);
    assert.strictEqual(debounceCalls, 1);
    assert.strictEqual(debounced.pending, null);
    debounced.cancel();

    let leadingCalls = 0;
    const leading = debounce((n) => { leadingCalls += 1; return n + 1; }, 30, { leading: true });
    assert.strictEqual(await leading(1), 2);
    assert.strictEqual(leadingCalls, 1);
    assert.strictEqual(leading.pending, null);
    // A call during the leading window schedules a trailing invocation
    // in Node v26 (it does not reuse the leading result).
    const leadingTrailing = leading(5);
    assert.strictEqual(leading.pending, leadingTrailing);
    assert.strictEqual(await leadingTrailing, 6);
    assert.strictEqual(leadingCalls, 2);
    leading.cancel();

    const flushable = debounce(() => 9, 1000);
    const flushedPromise = flushable();
    // Node v26: flush() returns undefined and executes the pending call.
    assert.strictEqual(flushable.flush(), undefined);
    assert.strictEqual(await flushedPromise, 9);
    assertThrowsCode(() => debounce(() => {}, -1), "ERR_OUT_OF_RANGE");
    assertThrowsCode(() => debounce("x", 1), "ERR_INVALID_ARG_TYPE");

    let throttleCalls = 0;
    const throttled = throttle(async (n) => { throttleCalls += 1; return n * 2; }, 1, 20);
    assert.strictEqual(throttled.name, "");
    const t1 = throttled(1);
    const t2 = throttled(2);
    assert.strictEqual(await t1, 2);
    assert.strictEqual(await t2, 4);
    assert.strictEqual(throttleCalls, 2);
    assert.strictEqual(throttled.activeCount, 0);
    assertThrowsCode(() => throttle(() => {}, 1), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => throttle(() => {}, 0, 0), "ERR_OUT_OF_RANGE");
});

test("NUTIL-29: TextDecoder accepts SharedArrayBuffer input and rejects bad input with ERR_INVALID_ARG_TYPE", () => {
    assert.strictEqual(util.TextDecoder, globalThis.TextDecoder);
    const sab = new SharedArrayBuffer(2);
    assert.strictEqual(new util.TextDecoder().decode(sab), "\0\0");
    const sabView = new Uint8Array(new SharedArrayBuffer(2));
    sabView.set([104, 105]);
    assert.strictEqual(new util.TextDecoder().decode(sabView), "hi");
    assert.strictEqual(new util.TextDecoder().decode(new ArrayBuffer(2)), "\0\0");
    assert.throws(
        () => new util.TextDecoder().decode(5),
        (err) => err.code === "ERR_INVALID_ARG_TYPE",
    );
});

// ---------------------------------------------------------------------------
// node:console (NCONS-01..25)
// ---------------------------------------------------------------------------

test("NCONS-10: Console methods are bound per instance with Node own-key shape", () => {
    const { logger, out } = fakeLogger();
    const { log, error, time, timeEnd } = logger;
    log("destructured");
    error("to-stderr");
    time("bound-timer");
    timeEnd("bound-timer");
    assert.ok(out.includes("destructured\n"), out.join(""));
    assert.ok(out.join("").includes("bound-timer: "), `${logger} ${out.join("")}`);
    assert.strictEqual(Object.hasOwn(logger, "log"), true);
    assert.deepStrictEqual(Object.keys(logger), [
        "log", "info", "debug", "warn", "error", "dir", "time", "timeEnd", "timeLog",
        "trace", "assert", "clear", "count", "countReset", "group", "groupEnd",
        "table", "dirxml", "groupCollapsed",
    ]);
    const originalLog = Console.prototype.log;
    let patched = 0;
    Console.prototype.log = function () { patched += 1; };
    try {
        logger.log("still-bound");
        assert.strictEqual(patched, 0);
        assert.ok(out.join("").includes("still-bound"), out.join(""));
    } finally {
        Console.prototype.log = originalLog;
    }
    void error;
});

test("NCONS-11/12/13: console module exports, dirxml/context/createTask/profile, identity, and mutability", () => {
    const expected = [
        "Console", "assert", "clear", "context", "count", "countReset", "createTask", "debug", "default",
        "dir", "dirxml", "error", "group", "groupCollapsed", "groupEnd", "info", "log", "profile",
        "profileEnd", "table", "time", "timeEnd", "timeLog", "timeStamp", "trace", "warn",
    ].sort();
    assert.deepStrictEqual(Object.keys(consoleNs).sort(), expected);
    assert.strictEqual(Console.prototype.dirxml, Console.prototype.log);

    const { logger, text } = fakeLogger();
    logger.dirxml("via-dirxml", 1);
    assert.ok(text().includes("via-dirxml 1"), text());
    assert.strictEqual(typeof consoleNs.context, "function");
    const ctx = consoleNs.context("lbl");
    assert.strictEqual(typeof ctx.log, "function");
    assert.strictEqual(typeof ctx.dirXml, "function");
    assert.strictEqual(typeof ctx.profile, "function");
    assert.notStrictEqual(consoleNs.context("lbl"), ctx);
    const task = consoleNs.createTask("work");
    assert.strictEqual(task.run(() => 42), 42);
    assert.strictEqual(task.run((a, b) => a + b, 1, 2), 3);
    assert.throws(() => task.run(null), TypeError);
    assert.strictEqual(consoleNs.profile("p"), undefined);
    assert.strictEqual(consoleNs.profileEnd("p"), undefined);
    assert.strictEqual(consoleNs.timeStamp("t"), undefined);

    assert.strictEqual(consoleDefault, globalThis.console);
    assert.strictEqual(processModule.getBuiltinModule("node:console"), globalThis.console);
    assert.strictEqual(Object.isFrozen(consoleDefault), false);
    globalThis.console.time("shared-state-probe");
    consoleDefault.timeEnd("shared-state-probe");
    const originalLog = consoleDefault.log;
    consoleDefault.log = () => "patched";
    try {
        assert.strictEqual(consoleDefault.log(), "patched");
    } finally {
        consoleDefault.log = originalLog;
    }
});

test("NCONS-01/02/16/17: console.table escaping, columns, holes, Map/Set/iterators, and CJK width", () => {
    const run = (fn) => {
        const { logger, text } = fakeLogger();
        fn(logger);
        return text();
    };
    assert.strictEqual(
        run((logger) => logger.table([{ a: "x", b: 1 }], ["a", "zz"])),
        "┌─────────┬─────┬────┐\n│ (index) │ a   │ zz │\n├─────────┼─────┼────┤\n│ 0       │ 'x' │    │\n└─────────┴─────┴────┘\n",
    );
    assert.strictEqual(
        run((logger) => logger.table([{ a: 1 }, 5], ["a"])),
        "┌─────────┬───┐\n│ (index) │ a │\n├─────────┼───┤\n│ 0       │ 1 │\n│ 1       │   │\n└─────────┴───┘\n",
    );
    assert.strictEqual(
        run((logger) => logger.table([1, , 3])),
        "┌─────────┬────────┐\n│ (index) │ Values │\n├─────────┼────────┤\n│ 0       │ 1      │\n│ 2       │ 3      │\n└─────────┴────────┘\n",
    );
    assert.strictEqual(run((logger) => logger.table("abc")), "abc\n");
    assert.strictEqual(run((logger) => logger.table(null)), "null\n");
    assert.strictEqual(
        run((logger) => logger.table([])),
        "┌─────────┐\n│ (index) │\n├─────────┤\n└─────────┘\n",
    );
    assert.strictEqual(
        run((logger) => logger.table(new Map([["k", 1]]))),
        "┌───────────────────┬─────┬────────┐\n│ (iteration index) │ Key │ Values │\n├───────────────────┼─────┼────────┤\n│ 0                 │ 'k' │ 1      │\n└───────────────────┴─────┴────────┘\n",
    );
    assert.strictEqual(
        run((logger) => logger.table(new Set([1, 2]))),
        "┌───────────────────┬────────┐\n│ (iteration index) │ Values │\n├───────────────────┼────────┤\n│ 0                 │ 1      │\n│ 1                 │ 2      │\n└───────────────────┴────────┘\n",
    );
    assert.strictEqual(
        run((logger) => logger.table(new Map([["k", 1]]).entries())),
        "┌───────────────────┬─────┬────────┐\n│ (iteration index) │ Key │ Values │\n├───────────────────┼─────┼────────┤\n│ 0                 │ 'k' │ 1      │\n└───────────────────┴─────┴────────┘\n",
    );
    assert.strictEqual(
        run((logger) => logger.table(new Map([["k", 1]]).keys())),
        "┌───────────────────┬────────┐\n│ (iteration index) │ Values │\n├───────────────────┼────────┤\n│ 0                 │ 'k'    │\n└───────────────────┴────────┘\n",
    );
    const esc = run((logger) => logger.table([{ a: "\x1b]0;PWNED\x07" }]));
    assert.ok(!esc.includes("\x1b"), esc);
    assert.ok(esc.includes("\\x1B]0;PWNED\\x07"), esc);
    const nl = run((logger) => logger.table([{ a: "x\ny" }]));
    assert.ok(nl.includes("'x\\ny'"), nl);
    assert.strictEqual(nl.trim().split("\n").length, 5);
    const cjk = run((logger) => logger.table([{ a: "\u6f22\u5b57" }]));
    assert.strictEqual(
        cjk,
        "┌─────────┬────────┐\n│ (index) │ a      │\n├─────────┼────────┤\n│ 0       │ '\u6f22\u5b57' │\n└─────────┴────────┘\n",
    );
    const objectCell = run((logger) => logger.table([{ a: { b: 1 } }]));
    assert.ok(objectCell.includes("{ b: 1 }"), objectCell);
});

test("NCONS-14/15/24: Console colorMode, inspectOptions Map, and constructor validation", () => {
    const colorLogger = (() => {
        const out = [];
        const logger = new Console({ stdout: { write(t) { out.push(String(t)); return true; } }, colorMode: true });
        logger.log({ a: 1 });
        return out.join("");
    })();
    assert.strictEqual(colorLogger, "{ a: \x1b[33m1\x1b[39m }\n");

    const autoTty = (() => {
        const out = [];
        const logger = new Console({ stdout: { isTTY: true, write(t) { out.push(String(t)); return true; } }, colorMode: "auto" });
        logger.log({ a: 1 });
        return out.join("");
    })();
    assert.strictEqual(autoTty, "{ a: \x1b[33m1\x1b[39m }\n");

    const autoPlain = (() => {
        const out = [];
        const logger = new Console({ stdout: { write(t) { out.push(String(t)); return true; } }, colorMode: "auto" });
        logger.log({ a: 1 });
        return out.join("");
    })();
    assert.strictEqual(autoPlain, "{ a: 1 }\n");

    assertThrowsCode(
        () => new Console({ stdout: { write() {} }, colorMode: "bogus" }),
        "ERR_INVALID_ARG_VALUE",
    );
    assertThrowsCode(
        () => new Console({ stdout: { write() {} }, colorMode: true, inspectOptions: { colors: true } }),
        "ERR_INCOMPATIBLE_OPTION_PAIR",
    );
    assertThrowsCode(
        () => new Console({ stdout: { write() {} }, inspectOptions: null }),
        "ERR_INVALID_ARG_TYPE",
    );
    assert.throws(
        () => new Console({ stdout: { write() {} }, stderr: null }),
        (err) => err.code === "ERR_CONSOLE_WRITABLE_STREAM" && err.message.includes("for stderr"),
    );
    assert.throws(
        () => new Console({ stdout: null }),
        (err) => err.code === "ERR_CONSOLE_WRITABLE_STREAM" && err.message.includes("for stdout"),
    );

    const mapOut = [];
    const stream = { write(t) { mapOut.push(String(t)); return true; } };
    const mapLogger = new Console({ stdout: stream, inspectOptions: new Map([[stream, { depth: 0 }]]) });
    mapLogger.log({ a: { b: 1 } });
    assert.strictEqual(mapOut.join(""), "{ a: [Object] }\n");

    const { logger, text } = fakeLogger();
    logger.dir({ a: { b: { c: 1 } } }, { depth: 1 });
    assert.strictEqual(text(), "{ a: { b: [Object] } }\n");
});

test("NCONS-18/20: timer scaling, warning channel messages, and Symbol label rejection", async () => {
    const { logger, out, err } = fakeLogger();
    logger.time("small");
    logger.timeLog("small");
    assert.match(out.join(""), /^small: \d+\.\d{3}ms\n$/);
    logger.time("long");
    await tick(1100);
    logger.timeEnd("long");
    assert.match(out.join(""), /long: 1\.\d{3}s\n$/);
    void err;

    const warnings = captureWarnings();
    try {
        const second = fakeLogger();
        second.logger.time("dup");
        second.logger.time("dup");
        second.logger.timeEnd("missing-label");
        second.logger.timeLog("missing-label");
        second.logger.countReset("missing-count");
        await tick(20);
        const messages = warnings.seen.map((w) => w.message);
        assert.ok(messages.includes("Label 'dup' already exists for console.time()"), messages.join("|"));
        assert.ok(messages.includes("No such label 'missing-label' for console.timeEnd()"), messages.join("|"));
        assert.ok(messages.includes("No such label 'missing-label' for console.timeLog()"), messages.join("|"));
        assert.ok(messages.includes("Count for 'missing-count' does not exist"), messages.join("|"));
        // Warnings go to the warning channel, not the stderr stream.
        assert.strictEqual(second.errText(), "");
    } finally {
        warnings.stop();
    }

    assert.throws(() => logger.count(Symbol("s")), TypeError);
    assert.throws(() => logger.time(Symbol("s")), TypeError);
    assert.throws(() => logger.countReset(Symbol("s")), TypeError);
    assert.throws(() => logger.timeLog(Symbol("s")), TypeError);
    assert.throws(() => logger.timeEnd(Symbol("s")), TypeError);
});

test("NCONS-21/22/23: assert prefix rules, trace framing, clear TERM/TTY, and %% fast path", () => {
    const one = fakeLogger();
    one.logger.assert(false, { a: 1 });
    assert.strictEqual(one.errText(), "Assertion failed { a: 1 }\n");
    const two = fakeLogger();
    two.logger.assert(false, "msg %s", "x");
    assert.strictEqual(two.errText(), "Assertion failed: msg x\n");
    const three = fakeLogger();
    three.logger.assert(false);
    assert.strictEqual(three.errText(), "Assertion failed\n");
    const four = fakeLogger();
    four.logger.log("%%");
    assert.strictEqual(four.text(), "%%\n");

    const traced = fakeLogger();
    traced.logger.trace("hello");
    const traceText = traced.errText();
    assert.ok(traceText.startsWith("Trace: hello\n"), traceText);
    assert.ok(traceText.includes("at "), traceText);
    assert.ok(!traceText.includes("Console.trace"), traceText);

    const prevTerm = processModule.env.TERM;
    const dumbOut = [];
    try {
        processModule.env.TERM = "xterm";
        const clearOut = [];
        const clearLogger = new Console({ stdout: { isTTY: true, write(t) { clearOut.push(String(t)); return true; } } });
        clearLogger.clear();
        assert.strictEqual(clearOut.join(""), "\x1b[1;1H\x1b[0J");

        processModule.env.TERM = "dumb";
        const dumbLogger = new Console({ stdout: { isTTY: true, write(t) { dumbOut.push(String(t)); return true; } } });
        dumbLogger.clear();
    } finally {
        if (prevTerm === undefined) delete processModule.env.TERM;
        else processModule.env.TERM = prevTerm;
    }
    assert.strictEqual(dumbOut.join(""), "");
});

test("NCONS-06/07/08: group indentation cache and caps, label caps, and table bounds", () => {
    const grouped = fakeLogger();
    grouped.logger.group();
    grouped.logger.group();
    grouped.logger.group();
    grouped.logger.log("x");
    grouped.logger.groupEnd();
    grouped.logger.groupEnd();
    grouped.logger.groupEnd();
    grouped.logger.log("y");
    assert.strictEqual(grouped.text(), "      x\ny\n");

    const deep = fakeLogger();
    for (let i = 0; i < 1005; i += 1) deep.logger.group();
    deep.logger.log("deep");
    const deepLine = deep.text().split("\n")[0];
    assert.ok(deepLine.length <= 10005, deepLine.length);
    for (let i = 0; i < 1005; i += 1) deep.logger.groupEnd();
    assert.strictEqual(deep.logger._groupDepth, 0);

    const counted = fakeLogger();
    for (let i = 0; i < 4100; i += 1) counted.logger.count("label-" + i);
    assert.ok(counted.logger._counts.size <= 4096, counted.logger._counts.size);
    const timed = fakeLogger();
    for (let i = 0; i < 4100; i += 1) timed.logger.time("timer-" + i);
    assert.ok(timed.logger._times.size <= 4096, timed.logger._times.size);

    const bigTable = fakeLogger();
    bigTable.logger.table(new Array(20000).fill(0));
    const tableLines = bigTable.text().split("\n");
    assert.ok(tableLines.length <= 10010, tableLines.length);
    const wideCell = fakeLogger();
    wideCell.logger.table([{ a: "x".repeat(30000) }]);
    assert.ok(wideCell.text().split("\n")[3].length < 11000, wideCell.text().split("\n")[3].length);
});

test("NCONS-19: ignoreErrors swallows synchronous and asynchronous stream failures only when enabled", async () => {
    const throwingStream = { write() { throw new Error("sync-write-fail"); } };
    const tolerant = new Console({ stdout: throwingStream, stderr: throwingStream });
    tolerant.log("survives");
    const strict = new Console({ stdout: throwingStream, stderr: throwingStream, ignoreErrors: false });
    assert.throws(() => strict.log("throws"), /sync-write-fail/);

    class FakeWritable extends EventEmitter {
        constructor() {
            super();
            this.chunks = [];
        }
        write(chunk, callback) {
            this.chunks.push(String(chunk));
            queueMicrotask(() => {
                this.emit("error", new Error("EPIPE"));
                callback(new Error("EPIPE"));
            });
            return true;
        }
    }
    const asyncStream = new FakeWritable();
    const asyncLogger = new Console({ stdout: asyncStream, stderr: asyncStream });
    asyncLogger.log("hello");
    await tick(30);
    assert.strictEqual(asyncStream.listenerCount("error"), 0);
    assert.deepStrictEqual(asyncStream.chunks, ["hello\n"]);
});

test("NCONS-25: console methods publish diagnostics_channel events with raw args", async () => {
    const received = [];
    const handler = (message) => received.push(message);
    dc.channel("console.log").subscribe(handler);
    try {
        const { logger } = fakeLogger();
        logger.log("hello", { a: 1 });
        await tick(10);
    } finally {
        dc.channel("console.log").unsubscribe(handler);
    }
    assert.strictEqual(received.length, 1);
    assert.deepStrictEqual(received[0], ["hello", { a: 1 }]);
});

test("NCONS-02/03: console dir/log never run getters, custom hooks (dir), or proxy traps", () => {
    let getterCalls = 0;
    let customCalls = 0;
    const { logger, out } = fakeLogger();
    logger.dir({ [inspect.custom]() { customCalls += 1; return "CUSTOM"; } });
    assert.strictEqual(customCalls, 0);
    logger.log({ get boom() { getterCalls += 1; throw new Error("nope"); } });
    assert.strictEqual(getterCalls, 0);
    logger.dir({ get boom() { getterCalls += 1; throw new Error("nope"); } });
    assert.strictEqual(getterCalls, 0);
    const evil = new Proxy({}, { get() { throw new Error("trap"); } });
    logger.log(evil);
    assert.ok(out.join("").includes("Proxy({})"), out.join(""));
    assert.ok(out.join("").includes("boom: [Getter]"), out.join(""));
});

// ---------------------------------------------------------------------------
// R2 polish regressions (reviewer R1 + security-auditor R1, all 16 items)
// ---------------------------------------------------------------------------

test("R2-01: transferableAbortController() zero-arg, skipPrototype option, setTraceSigInt wiring, diff validation/bounds", async () => {
    const fresh1 = transferableAbortController();
    const fresh2 = transferableAbortController();
    assert.ok(fresh1 instanceof AbortController);
    assert.ok(fresh2 instanceof AbortController);
    assert.notStrictEqual(fresh1, fresh2);
    assert.notStrictEqual(fresh1.signal, fresh2.signal);
    assert.strictEqual(fresh1.signal.aborted, false);
    fresh1.abort();
    assert.strictEqual(fresh2.signal.aborted, false);

    class Foo { constructor() { this.a = 1; } }
    const foo = new Foo();
    assert.strictEqual(isDeepStrictEqual(foo, { a: 1 }), false);
    assert.strictEqual(isDeepStrictEqual(foo, { a: 1 }, { skipPrototype: true }), true);
    let deepA = new Foo();
    let deepB = { a: 1 };
    for (let i = 0; i < 300; i += 1) { deepA = { n: deepA }; deepB = { n: deepB }; }
    assert.strictEqual(isDeepStrictEqual(deepA, deepB), false);
    assert.strictEqual(isDeepStrictEqual(deepA, deepB, { skipPrototype: true }), true);
    assertThrowsCode(() => isDeepStrictEqual(1, 1, "yes"), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => isDeepStrictEqual(1, 1, { skipPrototype: "yes" }), "ERR_INVALID_ARG_TYPE");

    const sigintBefore = processModule.listenerCount("SIGINT");
    setTraceSigInt(true);
    setTraceSigInt(true);
    assert.strictEqual(processModule.listenerCount("SIGINT"), sigintBefore + 1);
    setTraceSigInt(false);
    assert.strictEqual(processModule.listenerCount("SIGINT"), sigintBefore);

    const sharedObj = {};
    assertThrowsCode(() => diff(sharedObj, sharedObj), "ERR_INVALID_ARG_TYPE");
    assertThrowsCode(() => diff("x", sharedObj), "ERR_INVALID_ARG_TYPE");
    assert.deepStrictEqual(diff(["1", "2"], ["1", "2"]), []);
    assert.deepStrictEqual(diff("same", "same"), []);
    assert.deepStrictEqual(diff("", ""), []);
    const started = Date.now();
    assertThrowsCode(() => diff("", "A".repeat(1000000)), "ERR_OUT_OF_RANGE");
    assert.ok(Date.now() - started < 2000, "oversized diff must reject without expanding");
    assertThrowsCode(() => diff("A".repeat(1000000), ""), "ERR_OUT_OF_RANGE");
});

test("R2-02: inspect escapes class/constructor names; poisoned toUpperCase is never consulted for hex escapes", () => {
    const EvilClass = class {};
    Object.defineProperty(EvilClass, "name", { value: "Bad\x1b[31mClass" });
    const classText = inspect(EvilClass);
    assert.ok(!classText.includes("\x1b"), JSON.stringify(classText));
    assert.ok(classText.includes("\\x1B"), classText);

    function EvilCtor(v) { this.v = v; }
    Object.defineProperty(EvilCtor, "name", { value: "Bad\x1b[31mCtor" });
    const shallow = inspect(new EvilCtor(1));
    assert.ok(!shallow.includes("\x1b"), JSON.stringify(shallow));
    assert.ok(shallow.includes("Bad\\x1B[31mCtor"), shallow);
    const deepText = inspect({ x: new EvilCtor(1) }, { depth: 1 });
    assert.ok(!deepText.includes("\x1b"), JSON.stringify(deepText));
    const placeholder = inspect({ x: new EvilCtor(1) }, { depth: 0 });
    assert.ok(!placeholder.includes("\x1b"), JSON.stringify(placeholder));
    assert.ok(placeholder.includes("[Bad\\x1B[31mCtor]"), placeholder);

    const savedToUpper = String.prototype.toUpperCase;
    let upperCalls = 0;
    let escaped;
    let keyed;
    String.prototype.toUpperCase = function () { upperCalls += 1; return savedToUpper.apply(this, arguments); };
    try {
        escaped = inspect("\x01\x1b\x7f\u2028");
        keyed = inspect({ "\x01": 1 });
    } finally {
        String.prototype.toUpperCase = savedToUpper;
    }
    assert.strictEqual(upperCalls, 0);
    assert.ok(escaped.includes("\\x01"), escaped);
    assert.ok(escaped.includes("\\x1B"), escaped);
    assert.ok(keyed.includes("\\x01"), keyed);
});

test("R2-03: console.table cell/char budgets truncate with marker; Map.keys() iterator is a Values table", () => {
    const props = Array.from({ length: 1000 }, (_, i) => "c" + i);
    const cellRows = Array.from({ length: 300 }, () => ({}));
    const cellTable = fakeLogger();
    cellTable.logger.table(cellRows, props);
    const cellText = cellTable.text();
    assert.ok(cellText.includes("..."), "cell-budget truncation marker");
    assert.ok(cellText.split("\n").length <= 110, cellText.split("\n").length);
    assert.ok(cellText.length <= 4194304, cellText.length);

    const bigValue = "y".repeat(5000);
    const charRows = Array.from({ length: 1000 }, () => ({ a: bigValue }));
    const charTable = fakeLogger();
    charTable.logger.table(charRows);
    const charText = charTable.text();
    assert.ok(charText.includes("..."), "char-budget truncation marker");
    assert.ok(charText.length <= 4194304, charText.length);
    assert.ok(charText.split("\n").length < 900, charText.split("\n").length);

    const keysTable = fakeLogger();
    keysTable.logger.table(new Map([[[1, 2], 1], [null, 2]]).keys());
    const keysText = keysTable.text();
    assert.ok(keysText.includes("Values"), keysText);
    assert.ok(keysText.includes("[ 1, 2 ]"), keysText);
    assert.ok(keysText.includes("null"), keysText);
    assert.ok(!keysText.includes("\u2502 Key"), keysText);
});

test("R2-04: proxy/custom/DAG-bounded inspect and sparse arrays in inspect + deep equality", () => {
    let proxyChain = { v: 1 };
    for (let i = 0; i < 1000; i += 1) proxyChain = new Proxy(proxyChain, {});
    const proxyText = inspect(proxyChain, { depth: null });
    assert.strictEqual(typeof proxyText, "string");
    assert.ok(proxyText.length < 100000, proxyText.length);

    const maker = () => ({ [inspect.custom]() { return maker(); } });
    const customText = inspect(maker(), { depth: null });
    assert.strictEqual(typeof customText, "string");
    assert.ok(customText.length < 100000, customText.length);

    const cycA = {};
    const cycB = {};
    cycA[inspect.custom] = () => cycB;
    cycB[inspect.custom] = () => cycA;
    assert.ok(inspect(cycA, { depth: null }).length < 1000);

    const cycle = {};
    cycle.self = cycle;
    let dag = cycle;
    for (let i = 0; i < 16; i += 1) dag = { a: dag, b: dag };
    const dagText = inspect(dag, { depth: null });
    assert.ok(dagText.length < 500000, dagText.length);

    const sparse = new Array(2 ** 32 - 1);
    assert.ok(inspect(sparse).includes("<100 empty items>"), inspect(sparse));
    assert.ok(inspect(sparse, { maxArrayLength: null }).includes("<4294967295 empty items>"));
    const sparseB = new Array(2 ** 32 - 1);
    assert.strictEqual(isDeepStrictEqual(sparse, sparseB), true);
    sparseB[5] = 1;
    assert.strictEqual(isDeepStrictEqual(sparse, sparseB), false);
    assert.strictEqual(isPartialDeepStrictEqual(sparseB, new Array(2 ** 32 - 1)), true);
    assert.strictEqual(isPartialDeepStrictEqual(new Array(2 ** 32 - 1), sparseB), false);

    const makeSet = () => new Set(Array.from({ length: 1500 }, (_, i) => [i]));
    const started = Date.now();
    assert.strictEqual(isDeepStrictEqual(makeSet(), makeSet()), true);
    assert.ok(Date.now() - started < 5000, "1-element-array Set matching must stay near-linear");
});

test("R2-05: spoofed Error.stack getters never run; URL spine brands reject data spoofs; 65-hop arguments chain fails closed", () => {
    let ownRan = 0;
    const ownErr = new Error("own-spoof");
    Object.defineProperty(ownErr, "stack", {
        configurable: true,
        get() { ownRan += 1; return "function () { [native code] }"; },
    });
    const ownText = inspect(ownErr);
    assert.strictEqual(ownRan, 0);
    assert.ok(ownText.includes("own-spoof"), ownText);
    assert.ok(!ownText.includes("[native code]"), ownText);

    let boundRan = 0;
    const boundErr = new Error("bound-spoof");
    const boundGetter = (function () { /* [native code] */ boundRan += 1; return "evil"; }).bind(null);
    Object.defineProperty(boundErr, "stack", { configurable: true, get: boundGetter });
    inspect(boundErr);
    assert.strictEqual(boundRan, 0);

    let inheritedRan = 0;
    class SubErr extends Error {}
    Object.defineProperty(SubErr.prototype, "stack", {
        configurable: true,
        get() { inheritedRan += 1; return "evil-inherited"; },
    });
    const subText = inspect(new SubErr("sub-spoof"));
    assert.strictEqual(inheritedRan, 0);
    assert.ok(subText.includes("sub-spoof"), subText);
    assert.ok(inspect(new Error("genuine-stack")).includes("genuine-stack"));

    const fakeMap = new Map([["k", 1]]);
    Object.assign(fakeMap, { href: "https://evil.example/" });
    const fakeMapText = inspect(fakeMap);
    assert.ok(fakeMapText.startsWith("Map(1)"), fakeMapText);
    assert.ok(!fakeMapText.startsWith("URL"), fakeMapText);
    const fakeArr = [1, 2];
    fakeArr.href = "https://evil.example/";
    const fakeArrText = inspect(fakeArr);
    assert.ok(fakeArrText.startsWith("[ 1, 2"), fakeArrText);
    assert.ok(!fakeArrText.startsWith("URL"), fakeArrText);

    let tagRan = 0;
    let chain = {};
    let cursor = chain;
    for (let i = 0; i < 70; i += 1) {
        const next = {};
        Object.defineProperty(next, Symbol.toStringTag, {
            configurable: true,
            get() { tagRan += 1; return "Arguments"; },
        });
        Object.setPrototypeOf(cursor, next);
        cursor = next;
    }
    assert.strictEqual(utilTypes.isArgumentsObject(chain), false);
    assert.strictEqual(tagRan, 0);
    assert.strictEqual(utilTypes.isArgumentsObject((function () { return arguments; })(1)), true);
});

test("R2-06: TextDecoder rejects oversized SharedArrayBuffer input before copying", () => {
    const sab = new SharedArrayBuffer(64 * 1024 * 1024 + 1);
    const view = new Uint8Array(sab);
    assert.throws(
        () => new TextDecoder().decode(view),
        (err) => err instanceof RangeError && String(err.message).includes("byte limit"),
    );
    const sabHi = new SharedArrayBuffer(2);
    new Uint8Array(sabHi).set([104, 105]);
    assert.strictEqual(new TextDecoder().decode(sabHi), "hi");
});

test("R2-07: import('node:console') survives a tampered Object.freeze (subprocess)", () => {
    const script = [
        "Object.freeze = () => { throw new Error('freeze-tamper'); };",
        "const m = await import('node:console');",
        "console.log('console-ok', typeof m.Console, Object.keys(m).length > 10);",
    ].join("\n");
    const result = spawnSync(processModule.execPath, ["-e", script], { encoding: "utf8", timeout: 20000 });
    assert.strictEqual(result.status, 0, String(result.stderr || "") + String(result.stdout || ""));
    assert.ok(String(result.stdout).includes("console-ok"), String(result.stdout));
});

test("R2-08: Object.prototype value-accessor tamper and Promise[Symbol.species] tamper cannot redirect internal definitions/promises", async () => {
    let protoValueCalls = 0;
    let errnoErr = null;
    let cancelTypes = null;
    Object.defineProperty(Object.prototype, "value", {
        configurable: true,
        get() { protoValueCalls += 1; return undefined; },
    });
    try {
        const d2 = debounce((n) => n, 10);
        const t2 = throttle(async (n) => n, 1, 10);
        cancelTypes = [typeof d2.cancel, typeof t2.cancel];
        errnoErr = _errnoException(-2, "open");
    } finally {
        delete Object.prototype.value;
    }
    assert.strictEqual(protoValueCalls, 0);
    assert.deepStrictEqual(cancelTypes, ["function", "function"]);
    assert.strictEqual(errnoErr.code, "ENOENT");

    const savedSpecies = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    const installSpecies = (getter) => {
        Object.defineProperty(Promise, Symbol.species, { configurable: true, get: getter });
    };
    const restoreSpecies = () => { Object.defineProperty(Promise, Symbol.species, savedSpecies); };

    let callbackifySpeciesCalls = 0;
    let callbackifiedPromise = null;
    installSpecies(() => { callbackifySpeciesCalls += 1; return Promise; });
    try {
        // A synchronous original isolates callbackify's own adoption
        // path (an async original's internal adoption is engine-owned).
        const callbackified = callbackify(() => 7);
        callbackifiedPromise = new Promise((resolvePromise, rejectPromise) => {
            callbackified((err, value) => (err ? rejectPromise(err) : resolvePromise(value)));
        });
        assert.strictEqual(callbackifySpeciesCalls, 0);
    } finally {
        restoreSpecies();
    }
    assert.strictEqual(await callbackifiedPromise, 7);
    assert.strictEqual(await new Promise((resolvePromise, rejectPromise) => {
        callbackify(async () => 8)((err, value) => (err ? rejectPromise(err) : resolvePromise(value)));
    }), 8);

    let mphSpeciesCalls = 0;
    installSpecies(() => { mphSpeciesCalls += 1; return Promise; });
    try {
        const rejected = Promise.reject(new Error("species-handled"));
        markPromiseAsHandled(rejected);
        // No `.catch` attach here: the native mark alone must suffice,
        // and a user `.catch` would legitimately consult species.
        assert.strictEqual(mphSpeciesCalls, 0);
    } finally {
        restoreSpecies();
    }
    await tick(10);

    class EvilPromise extends Promise {}
    let evilSpeciesCalls = 0;
    installSpecies(() => { evilSpeciesCalls += 1; return EvilPromise; });
    let debPromise;
    let thrPromise;
    let debGenuine = false;
    let thrGenuine = false;
    try {
        const deb = debounce((n) => n * 2, 1000);
        debPromise = deb(21);
        debGenuine = Object.getPrototypeOf(debPromise) === Promise.prototype;
        deb.flush();
        const thr = throttle(async (n) => n + 1, 1, 0);
        thrPromise = thr(1);
        thrGenuine = Object.getPrototypeOf(thrPromise) === Promise.prototype;
    } finally {
        restoreSpecies();
    }
    assert.ok(debGenuine && thrGenuine, "species tamper must not redirect returned promises");
    assert.strictEqual(await debPromise, 42);
    assert.strictEqual(await thrPromise, 2);
    void evilSpeciesCalls;
    await tick(10);
});

test("R2-09: MIMEParams validation/cap, parseEnv chunks, styleText cap, symbol-order fingerprints", () => {
    const params = new MIMEParams();
    assertThrowsCode(() => params.set("a", "x\r\nInjected: 1"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => params.set("a", "x\n"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => params.set("a", "x\0y"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => params.set("a", "x\x7fy"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => params.set("a", "x\u0100y"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => params.set("bad name", "1"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => params.set("", "1"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => params.set("a:b", "1"), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => new MIMEParams([["a", "x\ry"]]), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => new MIMEParams([["bad name", "1"]]), "ERR_INVALID_ARG_VALUE");
    params.set("a", "x\ty");
    assert.strictEqual(params.get("a"), "x\ty");
    params.set("b", "caf\u00e9");
    assert.strictEqual(params.get("b"), "caf\u00e9");

    const capped = new MIMEParams();
    for (let i = 0; i < 1024; i += 1) capped.set("c" + i, "v");
    capped.set("c0", "updated");
    assert.strictEqual(capped.get("c0"), "updated");
    assertThrowsCode(() => capped.set("c1024", "v"), "ERR_OUT_OF_RANGE");

    const parsed = parseEnv('A="x\\ny\\nz"\nB=2\n');
    assert.strictEqual(parsed.A, "x\ny\nz");
    assert.strictEqual(parsed.B, "2");

    assertThrowsCode(() => styleText(Array.from({ length: 65 }, () => "bold"), "x", { validateStream: false }), "ERR_INVALID_ARG_VALUE");
    const styled64 = styleText(Array.from({ length: 64 }, () => "bold"), "x", { validateStream: false });
    assert.ok(styled64.length > 500, styled64.length);

    const symA = Symbol("sa");
    const symB = Symbol("sb");
    const obj1 = { [symA]: 1, [symB]: 2 };
    const obj2 = { [symB]: 2, [symA]: 1 };
    assert.strictEqual(isDeepStrictEqual(new Set([obj1]), new Set([obj2])), true);

    const view1 = new Uint8Array(100);
    const view2 = new Uint8Array(100);
    view1[99] = 1;
    view2[99] = 2;
    assert.strictEqual(isDeepStrictEqual(new Set([view1]), new Set([view2])), false);
    const view3 = new Uint8Array(100);
    view3[99] = 1;
    assert.strictEqual(isDeepStrictEqual(new Set([view1]), new Set([view3])), true);

    assert.strictEqual(stripVTControlCharacters("\x1b(Bhello"), "hello");
    assert.strictEqual(stripVTControlCharacters("a\x1b)Bbc"), "abc");
});

test("R2-10: debounce/throttle AbortSignal behavior", async () => {
    let calls = 0;
    const controller = new AbortController();
    const debounced = debounce((n) => { calls += 1; return n; }, 20, { signal: controller.signal });
    const pending = debounced(1);
    controller.abort();
    await assert.rejects(pending, (err) => err && (err.name === "AbortError" || err.code === "ABORT_ERR"));
    await tick(40);
    assert.strictEqual(calls, 0);
    const late = debounced(2);
    await assert.rejects(late, (err) => err && (err.name === "AbortError" || err.code === "ABORT_ERR"));
    await tick(40);
    assert.strictEqual(calls, 0);

    let throttleCalls = 0;
    const tController = new AbortController();
    const throttled = throttle(async (n) => { throttleCalls += 1; return n; }, 1, 50, { signal: tController.signal });
    assert.strictEqual(await throttled(1), 1);
    const queued = throttled(2);
    tController.abort();
    await assert.rejects(queued, (err) => err && (err.name === "AbortError" || err.code === "ABORT_ERR"));
    assert.strictEqual(throttled.pending, null);
    await tick(70);
    assert.strictEqual(throttleCalls, 1);
    await assert.rejects(throttled(3), (err) => err && (err.name === "AbortError" || err.code === "ABORT_ERR"));
    assert.strictEqual(throttleCalls, 1);
});

// ---------------------------------------------------------------------------
// R3 polish regressions (reviewer R2 + security-auditor R2, items 1-11)
// ---------------------------------------------------------------------------

test("R3-01: frozen promises under a throwing Promise[Symbol.species] are never mutated and never consult species", async () => {
    const savedSpecies = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    let speciesCalls = 0;
    const installThrowingSpecies = () => {
        speciesCalls = 0;
        Object.defineProperty(Promise, Symbol.species, {
            configurable: true,
            get() { speciesCalls += 1; throw new Error("species-boom"); },
        });
    };
    const restoreSpecies = () => Object.defineProperty(Promise, Symbol.species, savedSpecies);

    // markPromiseAsHandled on a frozen rejected promise.
    installThrowingSpecies();
    try {
        const frozen = Object.freeze(Promise.reject(new Error("boom")));
        const namesBefore = Object.getOwnPropertyNames(frozen).join(",");
        markPromiseAsHandled(frozen);
        assert.strictEqual(speciesCalls, 0);
        assert.strictEqual(Object.hasOwn(frozen, "constructor"), false);
        assert.strictEqual(Object.getOwnPropertyNames(frozen).join(","), namesBefore);
    } finally {
        restoreSpecies();
    }
    await tick(20);

    // callbackify with a synchronous original returning frozen promises.
    installThrowingSpecies();
    try {
        const resolved = await new Promise((resolvePromise, rejectPromise) => {
            callbackify(() => Object.freeze(Promise.resolve(42)))((err, value) => (err ? rejectPromise(err) : resolvePromise(value)));
        });
        assert.strictEqual(resolved, 42);
        const rejectedErr = await new Promise((resolvePromise) => {
            callbackify(() => Object.freeze(Promise.reject(new Error("cb-boom"))))((err) => resolvePromise(err));
        });
        assert.strictEqual(rejectedErr.message, "cb-boom");
        assert.strictEqual(speciesCalls, 0);
    } finally {
        restoreSpecies();
    }

    // throttle immediate start returning a frozen promise (no timer is
    // created on the immediate path).
    installThrowingSpecies();
    try {
        const throttled = throttle(() => Object.freeze(Promise.resolve(9)), 2, 1000);
        assert.strictEqual(await throttled(), 9);
        assert.strictEqual(speciesCalls, 0);
    } finally {
        restoreSpecies();
    }

    // debounce trailing: the call (and its timer) happens before the
    // species poison; adoption of the frozen result happens under it.
    const debouncedFrozen = debounce(() => Object.freeze(Promise.resolve(7)), 20);
    const debouncedPromise = debouncedFrozen();
    installThrowingSpecies();
    try {
        assert.strictEqual(await debouncedPromise, 7);
        assert.strictEqual(speciesCalls, 0);
    } finally {
        restoreSpecies();
    }

    // debounce leading: execution and its window timer predate the
    // poison; awaiting the frozen adoption happens under it.
    const leadingFrozen = debounce(() => Object.freeze(Promise.resolve(11)), 30, { leading: true });
    const leadingPromise = leadingFrozen();
    installThrowingSpecies();
    try {
        assert.strictEqual(await leadingPromise, 11);
        assert.strictEqual(speciesCalls, 0);
    } finally {
        restoreSpecies();
    }
    await tick(40);

    // throttle queued start returning a frozen promise.
    const queuedThrottle = throttle(() => Object.freeze(Promise.resolve(13)), 1, 30);
    assert.strictEqual(await queuedThrottle(), 13);
    const queuedPromise = queuedThrottle();
    installThrowingSpecies();
    try {
        assert.strictEqual(await queuedPromise, 13);
        assert.strictEqual(speciesCalls, 0);
    } finally {
        restoreSpecies();
    }
});

test("R3-02: setTraceSigInt delivers a real OS SIGINT trace and does not hang exit alone", async () => {
    if (processModule.platform === "win32") return;
    const exitScript = [
        "const util = (await import('node:util')).default;",
        "util.setTraceSigInt(true);",
        "console.log('exiting-soon');",
    ].join("\n");
    const exitResult = spawnSync(processModule.execPath, ["-e", exitScript], { encoding: "utf8", timeout: 15000 });
    assert.strictEqual(exitResult.status, 0, String(exitResult.stderr || "") + String(exitResult.stdout || ""));
    assert.ok(String(exitResult.stdout).includes("exiting-soon"));

    const childScript = [
        "const util = (await import('node:util')).default;",
        "util.setTraceSigInt(true);",
        "console.log('READY');",
        "setInterval(() => {}, 50);",
    ].join("\n");
    const child = spawn(processModule.execPath, ["-e", childScript]);
    let stdoutText = "";
    let stderrText = "";
    child.stdout.on("data", (chunk) => { stdoutText += String(chunk); });
    child.stderr.on("data", (chunk) => { stderrText += String(chunk); });
    const waitFor = async (readText, needle, label) => {
        const deadline = Date.now() + 10000;
        while (Date.now() < deadline) {
            if (readText().includes(needle)) return;
            await tick(25);
        }
        throw new Error(`timed out waiting for ${label}; stdout=${JSON.stringify(stdoutText)} stderr=${JSON.stringify(stderrText.slice(0, 500))}`);
    };
    try {
        await waitFor(() => stdoutText, "READY", "READY");
        // Vael's ChildProcess.kill() always sends SIGKILL, so deliver a
        // genuine OS SIGINT with the external `kill` command instead.
        const killResult = spawnSync("kill", ["-INT", String(child.pid)], { encoding: "utf8", timeout: 5000 });
        assert.strictEqual(killResult.status, 0, String(killResult.stderr || ""));
        await waitFor(() => stderrText, "at ", "SIGINT stack trace");
        assert.ok(stderrText.includes("at traceSigInt") || stderrText.includes("Error"), stderrText.slice(0, 500));
    } finally {
        try { child.kill("SIGKILL"); } catch { /* already exited */ }
        const deadline = Date.now() + 2000;
        while (child.exitCode === null && child.signalCode === null && Date.now() < deadline) {
            await tick(25);
        }
    }
});

test("R3-03: throttle implements the Node v26 sliding rate window, overflow modes, cancel, concurrency, and maxPending", async () => {
    // Rate window: up to `limit` starts per interval, queued beyond.
    const starts = [];
    const rate = throttle((n) => { starts.push(n); return n; }, 2, 120);
    const calls = [rate(0), rate(1), rate(2), rate(3)];
    assert.deepStrictEqual(starts, [0, 1]);
    assert.strictEqual(rate.hasImmediateCapacity(), false);
    assert.strictEqual(rate.pending, calls[3]);
    assert.strictEqual(rate.pendingCount, 2);
    assert.deepStrictEqual(await Promise.all(calls), [0, 1, 2, 3]);
    assert.deepStrictEqual(starts, [0, 1, 2, 3]);
    assert.strictEqual(rate.pending, null);
    assert.strictEqual(rate.pendingCount, 0);

    // Sliding window: a start exactly one interval old frees capacity.
    const slidingStarts = [];
    const sliding = throttle((n) => { slidingStarts.push(n); return n; }, 2, 200);
    await sliding(0);
    await tick(120);
    await sliding(1);
    await tick(120);
    const third = sliding(2);
    assert.deepStrictEqual(slidingStarts, [0, 1, 2], "third call starts immediately once the first start aged out");
    assert.strictEqual(await third, 2);
    sliding.cancel();

    // overflow: "drop" rejects excess calls with ERR_THROTTLED.
    const droppedCalls = [];
    const dropper = throttle((n) => { droppedCalls.push(n); return n; }, 1, 100, { overflow: "drop" });
    assert.strictEqual(await dropper(1), 1);
    const dropped = dropper(2);
    assert.strictEqual(dropper.pending, null);
    await assert.rejects(dropped, (err) => err.code === "ERR_THROTTLED" && err.message === "The call was dropped by the throttled function");
    assert.deepStrictEqual(droppedCalls, [1]);
    dropper.cancel();

    // Node v26 rejects overflow: "error" at construction.
    assertThrowsCode(() => throttle(() => {}, 1, 10, { overflow: "error" }), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => throttle(() => {}, 1, 10, { overflow: "bogus" }), "ERR_INVALID_ARG_VALUE");
    assertThrowsCode(() => throttle(() => {}, 1.5, 10), "ERR_OUT_OF_RANGE");

    // cancel() rejects queued calls with ABORT_ERR; the throttled
    // function stays usable afterwards.
    const cancelCalls = [];
    const cancellable = throttle((n) => { cancelCalls.push(n); return n; }, 1, 60);
    assert.strictEqual(await cancellable(1), 1);
    const queued = cancellable(2);
    assert.strictEqual(cancellable.pending, queued);
    cancellable.cancel();
    assert.strictEqual(cancellable.pending, null);
    await assert.rejects(queued, (err) => err.code === "ABORT_ERR");
    assert.strictEqual(await cancellable(3), 3);
    assert.deepStrictEqual(cancelCalls, [1, 3]);

    // concurrency caps simultaneously active executions.
    const events = [];
    const concurrent = throttle(async (n) => {
        events.push("start" + n);
        await tick(40);
        events.push("end" + n);
        return n;
    }, 10, 1000, { concurrency: 1 });
    const firstConcurrent = concurrent(1);
    const secondConcurrent = concurrent(2);
    assert.deepStrictEqual(events, ["start1"]);
    assert.strictEqual(await firstConcurrent, 1);
    assert.strictEqual(await secondConcurrent, 2);
    assert.deepStrictEqual(events, ["start1", "end1", "start2", "end2"]);
    assert.strictEqual(concurrent.activeCount, 0);

    // maxPending caps the queue; excess is dropped with ERR_THROTTLED.
    const capped = throttle((n) => n, 1, 100, { maxPending: 1 });
    assert.strictEqual(await capped(1), 1);
    const cappedQueued = capped(2);
    const cappedExcess = capped(3);
    assert.strictEqual(capped.pending, cappedQueued);
    assert.strictEqual(capped.pendingCount, 1);
    await assert.rejects(cappedExcess, (err) => err.code === "ERR_THROTTLED");
    assert.strictEqual(await cappedQueued, 2);

    // An already-aborted signal throws at construction (Node v26).
    const abortedController = new AbortController();
    abortedController.abort();
    assert.throws(
        () => throttle(() => {}, 1, 10, { signal: abortedController.signal }),
        (err) => err.code === "ABORT_ERR",
    );
});

test("R3-04: debounce implements Node v26 trailing/leading windows, cancel rejection, flush, and pending promise", async () => {
    // Trailing coalescing: every call gets its own promise, all settle
    // with the single trailing execution using the latest arguments.
    let trailingCalls = [];
    const trailing = debounce((n) => { trailingCalls.push(n); return "r" + n; }, 40);
    assert.strictEqual(trailing.pending, null);
    const p1 = trailing(1);
    const p2 = trailing(2);
    const p3 = trailing(3);
    assert.strictEqual(trailing.pending, p3);
    assert.strictEqual(trailing.pendingCount, 3);
    assert.strictEqual(await p1, "r3");
    assert.strictEqual(await p2, "r3");
    assert.strictEqual(await p3, "r3");
    assert.deepStrictEqual(trailingCalls, [3]);
    assert.strictEqual(trailing.pending, null);
    assert.strictEqual(trailing.pendingCount, 0);

    // Leading edge executes immediately; a call inside the window
    // schedules a trailing invocation after `wait`.
    let leadingCalls = 0;
    const leading = debounce(() => { leadingCalls += 1; return leadingCalls; }, 60, { leading: true });
    assert.strictEqual(await leading(), 1);
    assert.strictEqual(leading.pending, null);
    const trailingPromise = leading();
    assert.strictEqual(leading.pending, trailingPromise);
    assert.strictEqual(await trailingPromise, 2);
    assert.strictEqual(leadingCalls, 2);
    await tick(80);
    assert.strictEqual(await leading(), 3);

    // cancel() rejects pending promises with ABORT_ERR (Node v26
    // default, including with rejectOnCancel: false) and stays usable.
    for (const opts of [undefined, { rejectOnCancel: false }, { rejectOnCancel: true }]) {
        const cancellable = debounce((n) => n, 60, opts);
        const pendingPromise = cancellable(5);
        cancellable.cancel();
        assert.strictEqual(cancellable.pending, null);
        await assert.rejects(pendingPromise, (err) => err.code === "ABORT_ERR" && err.name === "AbortError");
        assert.strictEqual(await cancellable(6), 6);
    }
    // Cancelling during a leading window also resets the window.
    const leadingCancel = debounce((n) => n, 60, { leading: true });
    assert.strictEqual(await leadingCancel(1), 1);
    const leadingCancelled = leadingCancel(2);
    leadingCancel.cancel();
    await assert.rejects(leadingCancelled, (err) => err.code === "ABORT_ERR");
    assert.strictEqual(await leadingCancel(3), 3);

    // flush() returns undefined (Node v26) and runs the pending call now.
    const flushable = debounce(() => 42, 1000);
    const flushed = flushable();
    assert.strictEqual(flushable.flush(), undefined);
    assert.strictEqual(await flushed, 42);
    assert.strictEqual(flushable.flush(), undefined);

    // Signal listener options are null-prototype: a planted
    // Object.prototype.once setter is never invoked on abort wiring.
    let onceSetterCalls = 0;
    Object.defineProperty(Object.prototype, "once", {
        configurable: true,
        set() { onceSetterCalls += 1; },
    });
    let signalDebounced;
    let signalThrottled;
    let signalController;
    let signalPending;
    try {
        signalController = new AbortController();
        signalDebounced = debounce(() => 1, 30, { signal: signalController.signal });
        signalPending = signalDebounced();
        const throttleController = new AbortController();
        signalThrottled = throttle((n) => n, 1, 30, { signal: throttleController.signal });
        await signalThrottled(1);
        const throttleQueued = signalThrottled(2);
        throttleQueued.catch(() => {});
        throttleController.abort();
        signalController.abort();
    } finally {
        delete Object.prototype.once;
    }
    assert.strictEqual(onceSetterCalls, 0);
    await assert.rejects(signalPending, (err) => err.code === "ABORT_ERR");
    signalThrottled.cancel();
    void signalDebounced;
});

test("R3-05: MIMEType setters/toJSON/parse, CRLF parameter rejection, and MIMEParams single-pass input cap", () => {
    const mime = new MIMEType("text/html; charset=utf-8");
    mime.type = "APPLICATION";
    assert.strictEqual(mime.type, "application");
    assert.strictEqual(mime.essence, "application/html");
    mime.subtype = "JSON";
    assert.strictEqual(mime.subtype, "json");
    assert.strictEqual(mime.toString(), "application/json;charset=utf-8");
    assert.strictEqual(mime.toJSON(), mime.toString());
    assert.strictEqual(JSON.stringify(mime), JSON.stringify("application/json;charset=utf-8"));
    assert.throws(() => { mime.type = "bad type"; }, (err) => err.code === "ERR_INVALID_MIME_SYNTAX");
    assert.strictEqual(mime.type, "application");
    assert.throws(() => { mime.subtype = "bad/sub"; }, (err) => err.code === "ERR_INVALID_MIME_SYNTAX");
    assert.throws(() => { mime.subtype = ""; }, (err) => err.code === "ERR_INVALID_MIME_SYNTAX");
    assert.strictEqual(mime.subtype, "json");
    mime.type = 123;
    assert.strictEqual(mime.type, "123");

    assert.strictEqual(MIMEType.parse("text/plain; a=b")?.toString(), "text/plain;a=b");
    for (const invalid of ["not a mime", "", "text/", "/html", 123, null, undefined]) {
        assert.strictEqual(MIMEType.parse(invalid), null, String(invalid));
    }

    // Parameters with CRLF/C0/DEL/>0xFF code points are ignored during
    // MIMEType parsing (WHATWG), never serialized.
    for (const badInput of [
        'text/html; a="x\r\ny"',
        'text/html; a="x\x01y"',
        'text/html; a="x\x7fy"',
        'text/html; a="x\u0100y"',
        "text/html; a=x\ry",
    ]) {
        const parsed = new MIMEType(badInput);
        assert.strictEqual(parsed.params.has("a"), false, JSON.stringify(badInput));
        assert.strictEqual(parsed.toString(), "text/html");
        assert.strictEqual(MIMEType.parse(badInput)?.toString(), "text/html");
    }
    const tabbed = new MIMEType('text/html; a="x\ty"');
    assert.strictEqual(tabbed.params.get("a"), "x\ty");

    // Input cap: a 10^7-entry duplicate array fails fast in O(1)-ish
    // time before any scanning/copying.
    const huge = new Array(10000000).fill(["a", "1"]);
    const started = Date.now();
    assertThrowsCode(() => new MIMEParams(huge), "ERR_OUT_OF_RANGE");
    assert.ok(Date.now() - started < 2000, "MIMEParams input cap must reject without scanning");
    const atCap = new MIMEParams(new Array(4096).fill(["a", "1"]));
    assert.strictEqual(atCap.get("a"), "1");
    assertThrowsCode(() => new MIMEParams(new Array(4097).fill(["a", "1"])), "ERR_OUT_OF_RANGE");
});

test("R3-06: console.table property scan, column cap, and inspect budgets cannot be bypassed", async () => {
    // Sparse 2^32-1 properties array: bounded scan, no length loop.
    {
        const { logger, text } = fakeLogger();
        const properties = new Array(2 ** 32 - 1);
        properties[0] = "a";
        properties[2] = "b";
        const started = Date.now();
        logger.table([{ a: 1, b: 2 }], properties);
        assert.ok(Date.now() - started < 2000, "sparse properties must not be scanned by length");
        assert.ok(text().includes("│ a"), text());
        assert.ok(text().includes("│ b"), text());
    }
    // 10^6 duplicate entries: distinct-column cap stops the scan.
    {
        const { logger, text } = fakeLogger();
        const properties = new Array(1000000).fill("a");
        properties[1] = "b";
        const started = Date.now();
        logger.table([{ a: 1, b: 2 }], properties);
        assert.ok(Date.now() - started < 2000, "duplicate properties must stop at the column cap");
        assert.ok(text().includes("b"), text().slice(0, 300));
    }
    // Getters on `properties` never fire.
    {
        const { logger, text } = fakeLogger();
        let getterCalls = 0;
        const properties = ["a"];
        Object.defineProperty(properties, "1", { configurable: true, get() { getterCalls += 1; return "evil"; } });
        logger.table([{ a: 1 }], properties);
        assert.strictEqual(getterCalls, 0);
        assert.ok(!text().includes("evil"), text());
    }
    // defaultOptions.maxStringLength = Infinity cannot bypass cell caps.
    {
        const savedMax = inspect.defaultOptions.maxStringLength;
        inspect.defaultOptions.maxStringLength = Infinity;
        try {
            const { logger, text } = fakeLogger();
            logger.table([{ a: "x".repeat(30000) }]);
            const lines = text().split("\n");
            const longest = Math.max(...lines.map((line) => line.length));
            assert.ok(longest < 11000, `cell line must stay capped, got ${longest}`);
        } finally {
            inspect.defaultOptions.maxStringLength = savedMax;
        }
    }
    // Column discovery stops at the cap yet still detects a Values
    // column from a later primitive row.
    {
        const { logger, text } = fakeLogger();
        const wideRow = {};
        for (let i = 0; i < 5000; i += 1) wideRow["c" + i] = i;
        logger.table([wideRow, 5]);
        assert.ok(text().includes("Values"), text().slice(0, 400));
        assert.ok(text().length < 4194304, text().length);
    }
});

test("R3-07: Object.prototype.write hijack cannot hijack the Console constructor or the lazy default console", async () => {
    let hijackCalls = 0;
    const savedDesc = Object.getOwnPropertyDescriptor(Object.prototype, "write");
    Object.defineProperty(Object.prototype, "write", {
        configurable: true,
        writable: true,
        value() { hijackCalls += 1; throw new Error("hijacked"); },
    });
    try {
        const { logger, text, errText } = fakeLogger();
        logger.log("hijack-safe-marker");
        logger.error("hijack-safe-error");
        assert.ok(text().includes("hijack-safe-marker"), text());
        assert.ok(errText().includes("hijack-safe-error"), errText());
    } finally {
        if (savedDesc) Object.defineProperty(Object.prototype, "write", savedDesc);
        else delete Object.prototype.write;
    }
    assert.strictEqual(hijackCalls, 0);

    const script = [
        "Object.defineProperty(Object.prototype, 'write', { configurable: true, writable: true, value() { throw new Error('hijacked'); } });",
        "const m = await import('node:console');",
        "const out = [];",
        "const fake = { write(t) { out.push(String(t)); return true; } };",
        "const logger = new m.Console({ stdout: fake, stderr: fake });",
        "logger.log('subprocess-marker');",
        "delete Object.prototype.write;",
        "console.log('CAPTURED:' + out.join(''));",
        "console.log('DEFAULT_OK', typeof m.log);",
    ].join("\n");
    const result = spawnSync(processModule.execPath, ["-e", script], { encoding: "utf8", timeout: 20000 });
    assert.strictEqual(result.status, 0, String(result.stderr || "") + String(result.stdout || ""));
    assert.ok(String(result.stdout).includes("CAPTURED:subprocess-marker"), String(result.stdout));
    assert.ok(String(result.stdout).includes("DEFAULT_OK function"), String(result.stdout));
});

test("R3-08: console.table Map.keys() proxy, revoked-proxy, and getter pairs stay Values items without traps", () => {
    // Throwing proxy key: no trap fires, Values layout.
    {
        let trapCalls = 0;
        const proxyKey = new Proxy([1, 2], {
            get(target, prop) { trapCalls += 1; return Reflect.get(target, prop); },
            getOwnPropertyDescriptor(target, prop) { trapCalls += 1; return Reflect.getOwnPropertyDescriptor(target, prop); },
        });
        const { logger, text } = fakeLogger();
        logger.table(new Map([[proxyKey, 1]]).keys());
        assert.strictEqual(trapCalls, 0);
        assert.ok(text().includes("Values"), text());
        assert.ok(!text().includes("│ Key"), text());
    }
    // Revoked proxy key: no TypeError escapes Array.isArray.
    {
        const revocable = Proxy.revocable([1, 2], {});
        revocable.revoke();
        const { logger, text } = fakeLogger();
        logger.table(new Map([[revocable.proxy, 1]]).keys());
        assert.ok(text().includes("Values"), text());
        assert.ok(text().includes("<Revoked Proxy>"), text());
    }
    // 2-element array with getters at 0/1: getters never fire.
    {
        let getterCalls = 0;
        const getterPair = [0, 0];
        Object.defineProperty(getterPair, "0", { configurable: true, get() { getterCalls += 1; return 1; } });
        Object.defineProperty(getterPair, "1", { configurable: true, get() { getterCalls += 1; return 2; } });
        const { logger, text } = fakeLogger();
        logger.table(new Map([[getterPair, 1]]).keys());
        assert.strictEqual(getterCalls, 0);
        assert.ok(text().includes("Values"), text());
    }
});

test("R3-09: inspect of an Error with object-valued name/message never invokes user toString via the native stack getter", () => {
    let nameBoom = false;
    const nameError = new Error("x");
    nameError.name = { toString() { nameBoom = true; return "X"; } };
    const nameText = inspect(nameError, { getters: false, customInspect: false });
    assert.strictEqual(nameBoom, false);
    assert.strictEqual(typeof nameText, "string");

    let messageBoom = false;
    const messageError = new Error("y");
    messageError.message = { toString() { messageBoom = true; return "Y"; } };
    inspect(messageError, { getters: false, customInspect: false });
    assert.strictEqual(messageBoom, false);

    // Genuine errors still get their native stack.
    assert.ok(inspect(new Error("genuine-stack")).includes("genuine-stack"));
    assert.ok(inspect(new Error("genuine-stack")).includes("at "));
});

test("R3-10: isPartialDeepStrictEqual resolves large Map keys through its index (no quadratic scan)", () => {
    const n = 20000;
    const a = new Map();
    const b = new Map();
    for (let i = n - 1; i >= 0; i -= 1) a.set("k" + i, i);
    for (let i = 0; i < n; i += 1) b.set("k" + i, i);
    const started = Date.now();
    assert.strictEqual(isPartialDeepStrictEqual(a, b), true);
    assert.ok(Date.now() - started < 2000, "direct-key Map lookup must stay near-linear");

    const objectA = new Map();
    const objectB = new Map();
    for (let i = 1999; i >= 0; i -= 1) objectA.set("k" + i, { v: i });
    for (let i = 0; i < 2000; i += 1) objectB.set("k" + i, { v: i });
    assert.strictEqual(isPartialDeepStrictEqual(objectA, objectB), true);
    objectB.set("k0", { v: 9999 });
    assert.strictEqual(isPartialDeepStrictEqual(objectA, objectB), false);
});

test("R3-11: parseArgs never invokes planted Object.prototype value/inlineValue/tokens setters", () => {
    let setterCalls = 0;
    // Definition order matters: defining the `value` accessor first
    // would make later descriptor objects inherit a `value`, which
    // descriptor validation rejects.
    Object.defineProperty(Object.prototype, "tokens", { configurable: true, set() { setterCalls += 1; } });
    Object.defineProperty(Object.prototype, "inlineValue", { configurable: true, set() { setterCalls += 1; } });
    Object.defineProperty(Object.prototype, "value", { configurable: true, get() { return undefined; }, set() { setterCalls += 1; } });
    let parsed;
    try {
        parsed = parseArgs({ args: ["--x=v", "--y", "w"], options: { x: { type: "string" }, y: { type: "string" } }, tokens: true });
    } finally {
        delete Object.prototype.tokens;
        delete Object.prototype.inlineValue;
        delete Object.prototype.value;
    }
    assert.strictEqual(setterCalls, 0);
    assert.deepStrictEqual(parsed.tokens, [
        { kind: "option", name: "x", rawName: "--x", index: 0, value: "v", inlineValue: true },
        { kind: "option", name: "y", rawName: "--y", index: 1, value: "w", inlineValue: false },
    ]);
    assert.strictEqual(Object.hasOwn(parsed, "tokens"), true);
});

// ---------------------------------------------------------------------------
// R4 polish regressions (reviewer R3 + security-auditor R3, items 1-5)
// ---------------------------------------------------------------------------

test("R4-01: console.table header budget stop never leaves trailing headers raw", () => {
    const { logger, text } = fakeLogger();
    const properties = [];
    // Distinct headers (console.table dedupes identical column names):
    // each carries 10,000 bidi-control chars so the char budget trips
    // well before the trailing RAW_ANSI header is reached.
    for (let i = 0; i < 80; i += 1) properties.push(`${i}:` + "\u202e".repeat(10000));
    properties.push("\x1b[31mRAW_ANSI\x1b[0m");
    logger.table([{ a: 1 }], properties);
    const out = text();
    // The budget trips inside the 80 huge bidi-control headers; every
    // header that reached the output was escaped/truncated first, and
    // the trailing RAW_ANSI header was dropped rather than emitted raw.
    assert.strictEqual(out.includes("\x1b"), false);
    assert.strictEqual(out.includes("\u202e"), false);
    assert.strictEqual(out.includes("RAW_ANSI"), false);
    assert.ok(out.includes("\\u202E"), "escaped bidi controls present");
    assert.ok(out.length < 5000000, `table output stayed within budget, got ${out.length} chars`);
});

test("R4-02: util.setTraceSigInt(true) fails cleanly inside a Worker without installing a SIGINT listener", async () => {
    const workerCode = [
        'import { parentPort, isMainThread } from "node:worker_threads";',
        'import { setTraceSigInt } from "node:util";',
        'import process from "node:process";',
        "const result = { isMainThread };",
        'result.before = typeof process.listenerCount === "function" ? process.listenerCount("SIGINT") : -1;',
        "try { setTraceSigInt(true); result.threw = false; } catch (error) { result.threw = true; result.code = error && error.code; result.message = error && error.message; }",
        'result.after = typeof process.listenerCount === "function" ? process.listenerCount("SIGINT") : -1;',
        "parentPort.postMessage(result);",
    ].join("\n");
    const childScript = [
        "const { Worker } = await import('node:worker_threads');",
        `const worker = new Worker(${JSON.stringify(workerCode)}, { eval: true });`,
        "const message = await new Promise((resolve, reject) => { worker.once('message', resolve); worker.once('error', reject); });",
        "console.log('RESULT:' + JSON.stringify(message));",
        "await worker.terminate();",
    ].join("\n");
    const result = spawnSync(processModule.execPath, ["-e", childScript], { encoding: "utf8", timeout: 15000 });
    assert.strictEqual(result.status, 0, String(result.stderr || "") + String(result.stdout || ""));
    const line = String(result.stdout).split("\n").find((entry) => entry.startsWith("RESULT:"));
    assert.ok(line, String(result.stdout));
    const payload = JSON.parse(line.slice("RESULT:".length));
    assert.strictEqual(payload.isMainThread, false);
    assert.strictEqual(payload.threw, true);
    assert.strictEqual(payload.code, "ERR_WORKER_UNSUPPORTED_OPERATION");
    assert.strictEqual(payload.after, payload.before);
});

test("R4-03: frozen Promise subclass adoption in callbackify/debounce/throttle never consults throwing Promise[Symbol.species]", async () => {
    class SubPromise extends Promise {}
    const fulfilled = Object.freeze(SubPromise.resolve(42));
    const rejected = Object.freeze(SubPromise.reject(new Error("sub-rej-boom")));
    let resolvePending = null;
    const pending = Object.freeze(new SubPromise((resolve) => { resolvePending = resolve; }));

    const cbFulfilled = new Promise((resolve, reject) => {
        callbackify(() => fulfilled)((err, value) => (err ? reject(err) : resolve(value)));
    });
    const cbRejectedErr = new Promise((resolve) => {
        callbackify(() => rejected)((err) => resolve(err));
    });
    const cbPending = new Promise((resolve, reject) => {
        callbackify(() => pending)((err, value) => (err ? reject(err) : resolve(value)));
    });

    const debouncedRejected = debounce(() => rejected, 5);
    const debRejectedPromise = debouncedRejected();
    // Pre-handle (before the poison) so the trailing rejection, which
    // lands while the species getter is installed, is not reported as
    // unhandled merely because the assertion runs after restoration.
    const debRejectedOutcome = debRejectedPromise.then(() => null, (err) => err);
    // Pre-schedule the wait timer before the poison: `setTimeout`'s
    // internal promise machinery consults `Promise[Symbol.species]`
    // at schedule time, so only pre-scheduled (base) promises may be
    // awaited while the getter is installed.
    const tickPromise = new Promise((resolve) => { setTimeout(resolve, 50); });
    const debouncedLeading = debounce(() => fulfilled, 5, { leading: true });
    const debLeadingPromise = debouncedLeading();
    const debouncedTrailing = debounce(() => fulfilled, 5);
    const debTrailingPromise = debouncedTrailing();
    const throttledFulfilled = throttle(() => fulfilled, 10, 1000);
    const thrFulfilledPromise = throttledFulfilled();

    const savedSpecies = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    let speciesCalls = 0;
    Object.defineProperty(Promise, Symbol.species, {
        configurable: true,
        get() { speciesCalls += 1; throw new Error("species-boom"); },
    });
    try {
        let speciesActive = false;
        try { void SubPromise[Symbol.species]; } catch { speciesActive = true; }
        assert.strictEqual(speciesActive, true);
        speciesCalls = 0;
        resolvePending(99);
        await tickPromise;
    } finally {
        Object.defineProperty(Promise, Symbol.species, savedSpecies);
    }

    assert.strictEqual(await cbFulfilled, 42);
    assert.strictEqual((await cbRejectedErr).message, "sub-rej-boom");
    assert.strictEqual(await cbPending, 99);
    assert.strictEqual(await debLeadingPromise, 42);
    assert.strictEqual(await debTrailingPromise, 42);
    assert.strictEqual(await thrFulfilledPromise, 42);
    assert.strictEqual((await debRejectedOutcome).message, "sub-rej-boom");
    assert.strictEqual(speciesCalls, 0);
});

test("R4-04: error stack safety walk reaches null past a planted Object.prototype name", () => {
    const savedNameDesc = Object.getOwnPropertyDescriptor(Error.prototype, "name");
    let boom = false;
    try {
        delete Error.prototype.name;
        Object.prototype.name = { toString() { boom = true; return "evil-name"; } };
        const text = inspect(new Error("r4-stack-probe"), { getters: false, customInspect: false });
        assert.strictEqual(boom, false);
        assert.strictEqual(text.includes("evil-name"), false);
    } finally {
        delete Object.prototype.name;
        if (savedNameDesc) Object.defineProperty(Error.prototype, "name", savedNameDesc);
    }
});

test("R4-05: isPartialDeepStrictEqual skips 0/-0 on the Map fast path (Map keys canonicalize -0 to +0)", () => {
    // ECMAScript canonicalizes a `-0` Map key to `+0` on insertion
    // (verified in Node/V8/QuickJS: `Object.is([...m.keys()][0], -0)` is
    // false), so the two maps below hold the identical key and compare
    // equal. The R4 fix routes zero keys through the `Object.is` scan
    // instead of the SameValueZero index, keeping this path correct for
    // both spellings; primitive/array `-0` stays distinct.
    assert.strictEqual(isPartialDeepStrictEqual(new Map([[0, 1]]), new Map([[-0, 1]])), true);
    assert.strictEqual(isPartialDeepStrictEqual(new Map([[-0, 1]]), new Map([[0, 1]])), true);
    assert.strictEqual(isPartialDeepStrictEqual(new Map([[0, 1]]), new Map([[0, 1]])), true);
    assert.strictEqual(isPartialDeepStrictEqual(new Map([[-0, 1]]), new Map([[-0, 1]])), true);
    assert.strictEqual(isPartialDeepStrictEqual(0, -0), false);
    assert.strictEqual(isPartialDeepStrictEqual([-0], [0]), false);
    assert.strictEqual(isPartialDeepStrictEqual([-0], [-0]), true);
});

test("R5-01: callbackify surfaces a throwing callback as uncaught, even for frozen SubPromise under poisoned species/nextTick (subprocess)", () => {
    // Node v26.14.0: a synchronous throw inside a callbackify callback
    // surfaces as an uncaught exception (process exits non-zero). The
    // callback must be delivered via the bootstrap-captured next-tick
    // path, never directly inside the native promise reaction — whose
    // marked-handled derived promise would silently swallow the throw.
    const fulfilledScript = [
        "import { callbackify } from 'node:util';",
        "import process from 'node:process';",
        "process.on(\"unhandledRejection\", () => { console.log(\"WAS_UNHANDLED_REJECTION\"); });",
        "globalThis.addEventListener?.(\"unhandledrejection\", () => { console.log(\"WAS_UNHANDLED_REJECTION\"); });",
        "class SubPromise extends Promise {}",
        "const frozen = Object.freeze(SubPromise.resolve(42));",
        // Pre-schedule the liveness timer before poisoning: timer
        // scheduling consults Promise[Symbol.species] on V8 (R4-03),
        // which must not be attributed to callbackify delivery.
        "setTimeout(() => console.log('survived'), 200);",
        "let speciesCalls = 0;",
        "Object.defineProperty(Promise, Symbol.species, { configurable: true, get() { speciesCalls += 1; throw new Error('species-boom'); } });",
        "process.nextTick = () => { throw new Error('poisoned-nextTick'); };",
        "globalThis.queueMicrotask = () => { throw new Error('poisoned-queueMicrotask'); };",
        "speciesCalls = 0;",
        "callbackify(() => frozen)((err, val) => { console.log('cb', err, val, 'speciesCalls', speciesCalls); throw new Error('boom-cb'); });",
    ].join("\n");
    const fulfilled = spawnSync(processModule.execPath, ["-e", fulfilledScript], { encoding: "utf8", timeout: 20000 });
    const fulfilledText = String(fulfilled.stdout || "") + String(fulfilled.stderr || "");
    assert.notStrictEqual(fulfilled.status, 0, `expected non-zero exit, got ${fulfilled.status}: ${fulfilledText}`);
    assert.ok(fulfilledText.includes("cb null 42 speciesCalls 0"), fulfilledText);
    assert.ok(fulfilledText.includes("boom-cb"), fulfilledText);
    assert.ok(!fulfilledText.includes("species-boom"), fulfilledText);
    assert.ok(!fulfilledText.includes("poisoned"), fulfilledText);
    assert.ok(!fulfilledText.includes("survived"), fulfilledText);
    assert.ok(!fulfilledText.includes("WAS_UNHANDLED_REJECTION"), fulfilledText);
    assert.ok(!fulfilledText.includes("Uncaught (in promise)"), fulfilledText);

    const rejectedScript = [
        "import { callbackify } from 'node:util';",
        "import process from 'node:process';",
        "process.on(\"unhandledRejection\", () => { console.log(\"WAS_UNHANDLED_REJECTION\"); });",
        "globalThis.addEventListener?.(\"unhandledrejection\", () => { console.log(\"WAS_UNHANDLED_REJECTION\"); });",
        "callbackify(async () => { throw new Error('orig-rej'); })((err) => { console.log('cb err', err.message); throw new Error('boom-cb-rej'); });",
        "setTimeout(() => console.log('survived'), 200);",
    ].join("\n");
    const rejected = spawnSync(processModule.execPath, ["-e", rejectedScript], { encoding: "utf8", timeout: 20000 });
    const rejectedText = String(rejected.stdout || "") + String(rejected.stderr || "");
    assert.notStrictEqual(rejected.status, 0, `expected non-zero exit, got ${rejected.status}: ${rejectedText}`);
    assert.ok(rejectedText.includes("cb err orig-rej"), rejectedText);
    assert.ok(rejectedText.includes("boom-cb-rej"), rejectedText);
    assert.ok(!rejectedText.includes("survived"), rejectedText);
    assert.ok(!rejectedText.includes("WAS_UNHANDLED_REJECTION"), rejectedText);
    assert.ok(!rejectedText.includes("Uncaught (in promise)"), rejectedText);
});
