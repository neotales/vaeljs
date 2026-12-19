import test from "vael:test";
import assert from "node:assert/strict";
import urlMod, {
    URL,
    domainToASCII,
    domainToUnicode,
    urlToHttpOptions,
} from "node:url";
import utilMod, { aborted, parseEnv } from "node:util";
import processMod, {
    emitWarning,
    setSourceMapsEnabled,
    sourceMapsEnabled as initialSourceMapsEnabled,
} from "node:process";
import childProcessMod, { exec, execSync } from "node:child_process";
import eventsDefault, { EventEmitter } from "node:events";
import streamDefault, { Stream } from "node:stream";
import moduleDefault, {
    Module,
    _cache as moduleCache,
    _extensions as moduleExtensions,
    _findPath as moduleFindPath,
    _nodeModulePaths as moduleNodeModulePaths,
    _resolveFilename as moduleResolveFilename,
    builtinModules,
    createRequire,
    globalPaths,
    isBuiltin,
    syncBuiltinESMExports,
    wrap as wrapModule,
    wrapper as moduleWrapper,
} from "node:module";
import bufferMod, { Buffer, SlowBuffer } from "node:buffer";
import constantsMod from "node:constants";
import fsMod from "node:fs";
import osMod from "node:os";
import cryptoMod from "node:crypto";
import zlibMod from "node:zlib";

test("node:util parseEnv never reads inherited numeric string properties", () => {
    for (const proto of [String.prototype, Object.prototype]) {
        const previous = Object.getOwnPropertyDescriptor(proto, "6");
        let hits = 0;
        let empty;
        let parsed;
        try {
            Object.defineProperty(proto, "6", {
                configurable: true,
                get() { hits += 1; return " "; },
            });
            empty = parseEnv("export");
            parsed = parseEnv("A=1\nexport");
        } finally {
            if (previous) Object.defineProperty(proto, "6", previous);
            else delete proto[6];
        }
        assert.equal(hits, 0);
        assert.deepEqual(Object.keys(empty), []);
        assert.equal(parsed.A, "1");
    }
});

test("node:util parseEnv never dispatches guest Symbol.replace hooks", () => {
    const stringDesc = Object.getOwnPropertyDescriptor(String.prototype, Symbol.replace);
    const regexpDesc = Object.getOwnPropertyDescriptor(RegExp.prototype, Symbol.replace);
    let hits = 0;
    let parsed;
    let quoted;
    try {
        const poison = { configurable: true, value() { hits += 1; throw new Error("guest replace"); } };
        Object.defineProperty(String.prototype, Symbol.replace, poison);
        Object.defineProperty(RegExp.prototype, Symbol.replace, poison);
        parsed = parseEnv("A=one\\ntwo\r\nX=one\rY=two");
        quoted = parseEnv('A="one\\ntwo"\r\nX=one\rY=two');
    } finally {
        if (stringDesc) Object.defineProperty(String.prototype, Symbol.replace, stringDesc);
        else delete String.prototype[Symbol.replace];
        Object.defineProperty(RegExp.prototype, Symbol.replace, regexpDesc);
    }
    assert.equal(hits, 0);
    assert.equal(parsed.A, "one\\ntwo");
    assert.equal(parsed.X, "oneY=two");
    assert.equal(quoted.A, "one\ntwo");
    assert.equal(quoted.X, "oneY=two");
});

test("node:url domainToASCII and domainToUnicode handle IDNA, IPv4/IPv6, coercion, and invalid inputs", () => {
    assert.equal(urlMod.domainToASCII, domainToASCII);
    assert.equal(urlMod.domainToUnicode, domainToUnicode);
    assert.equal(urlMod.urlToHttpOptions, urlToHttpOptions);

    assert.throws(() => domainToASCII(), (err) => err instanceof TypeError && err.code === "ERR_MISSING_ARGS");
    assert.throws(() => domainToUnicode(), (err) => err instanceof TypeError && err.code === "ERR_MISSING_ARGS");

    assert.equal(domainToASCII(""), "");
    assert.equal(domainToUnicode(""), "");
    assert.equal(domainToASCII("español.com"), "xn--espaol-zwa.com");
    assert.equal(domainToUnicode("español.com"), "español.com");
    assert.equal(domainToASCII("Bücher.example"), "xn--bcher-kva.example");
    assert.equal(domainToUnicode("Bücher.example"), "bücher.example");
    assert.equal(domainToUnicode("xn--bcher-kva.example"), "bücher.example");
    assert.equal(domainToASCII("faß.de"), "xn--fa-hia.de");
    assert.equal(domainToUnicode("faß.de"), "faß.de");
    assert.equal(domainToUnicode("xn--zca.de"), "ß.de");
    assert.equal(domainToASCII("127.0.0.1"), "127.0.0.1");
    assert.equal(domainToASCII("123"), "0.0.0.123");
    assert.equal(domainToASCII("[2001:db8::1]"), "[2001:db8::1]");
    assert.equal(domainToUnicode("[2001:db8::1]"), "[2001:db8::1]");
    assert.equal(domainToASCII("::1"), "");
    assert.equal(domainToASCII("bad domain!"), "");
    assert.equal(domainToUnicode("bad domain!"), "");
    assert.equal(domainToASCII("a/b"), "a");
    assert.equal(domainToASCII("a/b\0"), "a");
    assert.equal(domainToUnicode("a/b\0"), "a");
    assert.equal(domainToASCII("a?b\0"), "a");
    assert.equal(domainToUnicode("a#b\0"), "a");
    assert.equal(domainToASCII("a\\b\0"), "a");
    assert.equal(domainToASCII("español.com/x\0"), "xn--espaol-zwa.com");
    assert.equal(domainToUnicode("español.com/x\0"), "español.com");
    assert.equal(domainToASCII("a\0b"), "");
    assert.equal(domainToUnicode("a\0b"), "");
    assert.equal(domainToASCII("a\0/b"), "");
    assert.equal(domainToUnicode("a\0/b"), "");
    assert.equal(domainToASCII("a:80"), "");
    assert.equal(domainToASCII("u@a.com"), "");
    assert.equal(domainToASCII(123), "0.0.0.123");
    assert.equal(domainToASCII(null), "null");
    assert.equal(domainToASCII(undefined), "undefined");
    assert.equal(domainToASCII({}), "");
});

test("node:url urlToHttpOptions matches Node semantics for auth, port, path, and IPv6", () => {
    for (const bad of [null, undefined, "https://example.com"]) {
        assert.throws(() => urlToHttpOptions(bad), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    }

    const full = urlToHttpOptions(new URL("https://%E4%B8%AD:%E6%96%87@example.com:8443/p/a?x=1#h"));
    // Node's `urlToHttpOptions` returns a null-prototype object; strict
    // deep-equal also compares prototypes, so spread into a plain object.
    assert.deepEqual({ ...full }, {
        protocol: "https:",
        hostname: "example.com",
        hash: "#h",
        search: "?x=1",
        pathname: "/p/a",
        path: "/p/a?x=1",
        href: "https://%E4%B8%AD:%E6%96%87@example.com:8443/p/a?x=1#h",
        port: 8443,
        auth: "中:文",
    });

    const userOnly = urlToHttpOptions(new URL("https://alice@example.com/"));
    assert.equal(userOnly.auth, "alice:");
    assert.equal("port" in userOnly, false);

    const passOnly = urlToHttpOptions(new URL("https://:secret@example.com/"));
    assert.equal(passOnly.auth, ":secret");

    const ipv6 = urlToHttpOptions(new URL("http://[2001:db8::1]:8080/api"));
    assert.equal(ipv6.hostname, "2001:db8::1");
    assert.equal(ipv6.port, 8080);
    assert.equal("auth" in ipv6, false);

    // Copies own enumerable string and symbol properties (including safe own
    // `__proto__` data property), strips IPv6 brackets only when both `[` and
    // `]` wrap the hostname, and uses bootstrap-captured `decodeURIComponent`.
    const extended = new URL("https://bob:s%40cret@example.com/path?k=v#frag");
    const customSym = Symbol("customOpt");
    extended.method = "POST";
    extended.headers = { "x-test": "1" };
    extended[customSym] = "sym-value";
    Object.defineProperty(extended, "__proto__", {
        value: "own-proto-data",
        enumerable: true,
        configurable: true,
        writable: true,
    });
    const origDecode = globalThis.decodeURIComponent;
    globalThis.decodeURIComponent = () => {
        throw new Error("poisoned global decodeURIComponent");
    };
    let extOpts;
    try {
        extOpts = urlToHttpOptions(extended);
    } finally {
        globalThis.decodeURIComponent = origDecode;
    }
    assert.equal(extOpts.method, "POST");
    assert.deepEqual(extOpts.headers, { "x-test": "1" });
    assert.equal(extOpts[customSym], "sym-value");
    assert.equal(Object.getPrototypeOf(extOpts), null);
    assert.equal(Object.prototype.hasOwnProperty.call(extOpts, "__proto__"), true);
    assert.equal(extOpts.__proto__, "own-proto-data");
    assert.equal(extOpts.auth, "bob:s@cret");

    const oddBrackets = urlToHttpOptions({
        protocol: "http:",
        hostname: "[unclosed",
        pathname: "/",
        search: "",
        hash: "",
        href: "http://example.com/",
        port: "",
    });
    assert.equal(oddBrackets.hostname, "[unclosed");
});

test("node:constants and module constants objects inherit Object.prototype with hasOwnProperty", () => {
    for (const obj of [constantsMod, fsMod.constants, cryptoMod.constants, zlibMod.constants]) {
        assert.equal(Object.getPrototypeOf(obj), Object.prototype);
        assert.equal(typeof obj.hasOwnProperty, "function");
        // NCONST-13: `O_SYMLINK` legitimately exists on darwin, so only
        // assert the stated intent (an inherited `hasOwnProperty`).
    }
    // Node v26 os.constants (and its groups) are null-prototype objects.
    assert.equal(Object.getPrototypeOf(osMod.constants), null);
    assert.equal(Object.prototype.hasOwnProperty.call(osMod.constants, "O_SYMLINK"), false);
    assert.equal(constantsMod.hasOwnProperty("ENOENT"), true);
    assert.equal(fsMod.constants.hasOwnProperty("F_OK"), true);
    assert.equal(Object.isFrozen(constantsMod), true);
    assert.equal(Object.isFrozen(fsMod.constants), true);
});

test("node:module Module class, extensions, _findPath, _resolveFilename, and default parity", () => {
    assert.equal(moduleDefault, Module);
    assert.equal(Module.Module, Module);
    assert.equal(Module.builtinModules, builtinModules);
    assert.equal(Module.isBuiltin, isBuiltin);
    assert.equal(Module.createRequire, createRequire);
    assert.equal(Module.syncBuiltinESMExports, syncBuiltinESMExports);
    // Batch 7B-1 C4: named ESM `_cache` is intentionally an inert empty
    // null-prototype object, distinct from the trusted-local-caller-gated
    // `Module._cache` view.
    assert.equal(typeof Module._cache, "object");
    assert.equal(Object.getPrototypeOf(moduleCache), null);
    assert.notEqual(Module._cache, moduleCache);
    assert.deepEqual(Object.keys(moduleCache), []);
    assert.equal(Module._extensions, moduleExtensions);
    assert.equal(Module._findPath, moduleFindPath);
    assert.equal(Module._nodeModulePaths, moduleNodeModulePaths);
    assert.equal(Module._resolveFilename, moduleResolveFilename);
    assert.equal(Module.globalPaths, globalPaths);
    assert.equal(Module.wrap, wrapModule);
    assert.equal(Module.wrapper, moduleWrapper);
    assert.equal(processMod.getBuiltinModule("node:module"), Module);

    assert.equal(typeof Module._extensions[".js"], "function");
    assert.equal(typeof Module._extensions[".json"], "function");
    assert.equal(typeof Module._extensions[".node"], "function");
    assert.equal(typeof Module.prototype.require, "function");
    assert.equal(typeof Module.prototype._compile, "function");
    assert.equal(Module.prototype._compile.length, 3);
    assert.equal(Module._findPath("fs", []), false);
    assert.equal(Module._resolveFilename("node:fs"), "node:fs");
    assert.equal(Module._resolveFilename("fs"), "fs");
    assert.throws(() => Module._resolveFilename("definitely-missing-module-xyz"), (err) => err.code === "MODULE_NOT_FOUND");
    assert.equal(wrapModule("x"), "(function (exports, require, module, __filename, __dirname) { x\n});");

    const inst = new Module("fake-id");
    assert.equal(inst.id, "fake-id");
    assert.throws(() => inst._compile("1", "x.js"), (err) => err.code === "ERR_UNSUPPORTED");
    assert.throws(() => inst.require("fs"), (err) => err.code === "ERR_UNSUPPORTED");
});

test("node:util aborted resolves on already-aborted and later-aborted signals and validates args", async () => {
    assert.equal(utilMod.aborted, aborted);

    for (const bad of [null, undefined, {}, new EventTarget()]) {
        await assert.rejects(() => aborted(bad, {}), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    }

    const acAlready = new AbortController();
    acAlready.abort();
    for (const args of [
        [acAlready.signal],
        [acAlready.signal, null],
        [acAlready.signal, undefined],
        [acAlready.signal, 1],
        [acAlready.signal, "x"],
        [acAlready.signal, true],
    ]) {
        await assert.rejects(() => aborted(...args), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    }
    assert.equal(await aborted(acAlready.signal, { resource: 1 }), undefined);
    assert.equal(await aborted(acAlready.signal, () => {}), undefined);

    const acLater = new AbortController();
    const acLaterResource = { keepAlive: true };
    let settled = false;
    const p = aborted(acLater.signal, acLaterResource).then(() => {
        settled = true;
    });
    await Promise.resolve();
    assert.equal(settled, false);
    acLater.abort();
    await p;
    assert.equal(settled, true);
    assert.equal(acLaterResource.keepAlive, true);

    // Weak resource tracking: collecting `resource` before abort unregisters the
    // abort listener via FinalizationRegistry and leaves the promise pending.
    const acGc = new AbortController();
    const origRemove = acGc.signal.removeEventListener;
    let removedByGc = 0;
    acGc.signal.removeEventListener = function wrappedRemove(type, listener, options) {
        removedByGc += 1;
        return origRemove.call(this, type, listener, options);
    };
    let gcSettled = false;
    const gcPromise = (() => {
        let resource = { dropped: true };
        const promise = aborted(acGc.signal, resource).then(() => {
            gcSettled = true;
        });
        resource = null;
        return promise;
    })();
    void gcPromise;
    // Drive a major GC reliably: Uint8Array backing stores live off-heap
    // in V8's ArrayBuffer allocator (so they do not reliably push JS
    // old-space over its mark-compact threshold) and tiny objects stay in
    // the nursery (minor scavenges never finalize promoted
    // WeakRef/FinalizationRegistry targets). Instead churn a 4-slot ring
    // of true on-heap strings + boxed objects: each round retains ~4,000
    // distinct ~1 KiB JS strings in `ring[round % 4]` across a macrotask
    // yield, so they survive minor GC, promote into old space, and turn
    // over ~16-32 MiB of old space every 4 rounds until cleanup runs.
    const pad = "x".repeat(1024);
    const ring = new Array(4);
    for (let round = 0; round < 80 && removedByGc === 0; round += 1) {
        const batch = new Array(4_000);
        for (let i = 0; i < batch.length; i += 1) {
            const s = String("gc-" + round + "-" + i + "-" + pad);
            // Force flattening on V8 so `s` is a true ~1 KiB on-heap
            // allocation rather than a shallow cons string sharing `pad`.
            void s.charCodeAt(s.length - 1);
            batch[i] = { i, s };
        }
        ring[round % 4] = batch;
        await new Promise((r) => setTimeout(r, 2));
    }
    ring.length = 0;
    assert.equal(removedByGc, 1);
    acGc.abort();
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 5));
    assert.equal(gcSettled, false);

    // Signal-first path unregisters cleanly when aborted while resource is held.
    const acSigFirst = new AbortController();
    const origSigFirstRemove = acSigFirst.signal.removeEventListener;
    let sigFirstRemoved = 0;
    acSigFirst.signal.removeEventListener = function wrappedRemove(type, listener, options) {
        sigFirstRemoved += 1;
        return origSigFirstRemove.call(this, type, listener, options);
    };
    const liveResource = { live: true };
    const pSigFirst = aborted(acSigFirst.signal, liveResource);
    acSigFirst.abort();
    await pSigFirst;
    assert.equal(sigFirstRemoved >= 1, true);
    assert.equal(liveResource.live, true);
});

test("node:process sourceMapsEnabled and setSourceMapsEnabled validate and toggle state", () => {
    assert.equal(initialSourceMapsEnabled, false);
    assert.equal(processMod.sourceMapsEnabled, false);
    const desc = Object.getOwnPropertyDescriptor(processMod, "sourceMapsEnabled");
    assert.equal(typeof desc.get, "function");
    assert.equal(desc.set, undefined);
    assert.equal(desc.enumerable, true);
    assert.equal(desc.configurable, true);

    try {
        setSourceMapsEnabled(true);
        assert.equal(processMod.sourceMapsEnabled, true);
        setSourceMapsEnabled(false);
        assert.equal(processMod.sourceMapsEnabled, false);
    } finally {
        setSourceMapsEnabled(false);
    }

    for (const bad of [1, "true", null, undefined, {}]) {
        assert.throws(() => setSourceMapsEnabled(bad), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    }
});

test("node:events and node:stream default exports match EventEmitter and Stream", () => {
    assert.equal(eventsDefault, EventEmitter);
    assert.equal(streamDefault, Stream);
    class SubEmitter extends eventsDefault {}
    const s = new SubEmitter();
    assert.equal(s instanceof EventEmitter, true);
});

test("node:buffer SlowBuffer shares Buffer.prototype and allocates cleanly", () => {
    assert.equal(bufferMod.SlowBuffer, SlowBuffer);
    assert.equal(SlowBuffer.prototype, Buffer.prototype);
    const a = new SlowBuffer(4);
    const b = SlowBuffer(4);
    assert.equal(a instanceof Buffer, true);
    assert.equal(a instanceof SlowBuffer, true);
    assert.equal(b instanceof Buffer, true);
    assert.equal(a.length, 4);
    assert.equal(SlowBuffer().length, 0);
    assert.equal(SlowBuffer(NaN).length, 0);
    assert.throws(() => SlowBuffer(-1), RangeError);

    Buffer.prototype.testMarkerProp = 42;
    const origAllocUnsafeSlow = Buffer.allocUnsafeSlow;
    try {
        assert.equal(SlowBuffer.prototype.testMarkerProp, 42);
        Buffer.allocUnsafeSlow = () => {
            throw new Error("tampered allocUnsafeSlow");
        };
        assert.equal(new SlowBuffer(3).length, 3);
    } finally {
        Buffer.allocUnsafeSlow = origAllocUnsafeSlow;
        delete Buffer.prototype.testMarkerProp;
    }
});

test("node:process emitWarning emits warning event and writes stderr and validates args", async () => {
    assert.equal(processMod.emitWarning, emitWarning);

    for (const bad of [123, null, undefined, {}]) {
        assert.throws(() => emitWarning(bad), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    }
    assert.throws(() => emitWarning("x", null), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    assert.throws(() => emitWarning("x", { type: 123 }), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    assert.throws(() => emitWarning("x", { code: 123 }), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    assert.throws(() => emitWarning("x", "Warn", 123), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");

    const received = [];
    const listenerStderr = [];
    const origWrite = processMod.stderr.write;
    const onWarning = (w) => received.push(w);
    processMod.stderr.write = (chunk) => {
        listenerStderr.push(String(chunk));
        return true;
    };
    processMod.on("warning", onWarning);
    try {
        emitWarning("first warning");
        emitWarning("second warning", "CustomWarning", "WARN_01");
        emitWarning("third warning", { type: "OptWarning", code: "WARN_02", detail: "more details" });
        const customErr = new TypeError("err warning");
        customErr.name = "TypeWarn";
        customErr.code = "WARN_03";
        emitWarning(customErr);
        await Promise.resolve();
        await Promise.resolve();
    } finally {
        processMod.removeListener("warning", onWarning);
        processMod.stderr.write = origWrite;
    }

    assert.equal(received.length, 4);
    assert.equal(listenerStderr.length, 4);
    assert.equal(received[0].name, "Warning");
    assert.equal(received[0].message, "first warning");
    assert.equal(listenerStderr[0].includes("Warning: first warning"), true);
    assert.equal(received[1].name, "CustomWarning");
    assert.equal(received[1].code, "WARN_01");
    assert.equal(listenerStderr[1].includes("[WARN_01] CustomWarning: second warning"), true);
    assert.equal(received[2].name, "OptWarning");
    assert.equal(received[2].code, "WARN_02");
    assert.equal(received[2].detail, "more details");
    assert.equal(listenerStderr[2].includes("more details"), true);
    assert.equal(received[3].name, "TypeWarn");
    assert.equal(received[3].code, "WARN_03");
    assert.equal(listenerStderr[3].includes("[WARN_03] TypeWarn: err warning"), true);

    // Without warning listeners, formatted output still writes to process.stderr.
    const written = [];
    processMod.stderr.write = (chunk) => {
        written.push(String(chunk));
        return true;
    };
    try {
        emitWarning("stderr fallback", { type: "FallbackWarn", code: "FB_1", detail: "detail line" });
        await Promise.resolve();
        await Promise.resolve();
    } finally {
        processMod.stderr.write = origWrite;
    }
    assert.equal(written.length, 1);
    assert.equal(written[0].includes("[FB_1] FallbackWarn: stderr fallback"), true);
    assert.equal(written[0].includes("detail line"), true);
});

test("node:util parseEnv parses dotenv format into a null-prototype object", () => {
    assert.equal(utilMod.parseEnv, parseEnv);
    for (const bad of [null, undefined, 123, {}]) {
        assert.throws(() => parseEnv(bad), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    }
    const parsed = parseEnv([
        "# comment",
        "SIMPLE=hello",
        "EMPTY=",
        "SPACED = world ",
        "export EXPORTED=yes",
        "export\tEX2=two # inline comment",
        'DQ="line1\\nline2"',
        "SQ='raw\\n$kept # hash'",
        "BT=`back\\n${tick} # hash`",
        'ML="first\nsecond"',
        "NO_SPACE_HASH=a#b",
        "A=1",
        "A=2",
    ].join("\n"));
    assert.equal(Object.getPrototypeOf(parsed), null);
    assert.equal(parsed.SIMPLE, "hello");
    assert.equal(parsed.EMPTY, "");
    assert.equal(parsed.SPACED, "world");
    assert.equal(parsed.EXPORTED, "yes");
    assert.equal(parsed.EX2, "two");
    assert.equal(parsed.DQ, "line1\nline2");
    assert.equal(parsed.SQ, "raw\\n$kept # hash");
    assert.equal(parsed.BT, "back\\n${tick} # hash");
    assert.equal(parsed.ML, "first\nsecond");
    assert.equal(parsed.NO_SPACE_HASH, "a");
    assert.equal(parsed.A, "2");

    // Node v26 strips CR globally before line splitting/value unquoting.
    assert.equal(parseEnv("X=one\rY=two").X, "oneY=two");
    assert.deepEqual(Object.assign({}, parseEnv("X=one\r\nY=two")), { X: "one", Y: "two" });
    assert.equal(parseEnv('X="one\r\ntwo"').X, "one\ntwo");
    assert.equal(parseEnv("X='one\rtwo'").X, "onetwo");

    // O(n) scaling on malformed lines and unclosed quotes (no quadratic scan).
    const startMs = Date.now();
    const malformed = `${"not an assignment\n".repeat(50_000)}GOOD=ok\n`;
    const unclosed = `${'K="unclosed\n'.repeat(20_000)}OK=yes\n`;
    const parsedMalformed = parseEnv(malformed);
    const parsedUnclosed = parseEnv(unclosed);
    const elapsedMs = Date.now() - startMs;
    assert.equal(parsedMalformed.GOOD, "ok");
    assert.equal(parsedUnclosed.OK, "yes");
    assert.equal(elapsedMs < 15_000, true, `parseEnv scaling took ${elapsedMs}ms`);
});

test("node:child_process exec and execSync enforce validation and fail closed without shell", () => {
    assert.equal(childProcessMod.exec, exec);
    assert.equal(childProcessMod.execSync, execSync);

    assert.throws(() => execSync(123), TypeError);
    assert.throws(() => exec(123), TypeError);
    assert.throws(() => exec("echo hi", "not-fn-or-opts"), TypeError);
    assert.throws(() => exec("echo hi", {}, "not-fn"), TypeError);
    assert.throws(() => execSync("echo hi", []), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    assert.throws(() => exec("echo hi", []), (err) => err instanceof TypeError && err.code === "ERR_INVALID_ARG_TYPE");
    assert.throws(() => execSync("echo hi", { maxBuffer: 64 * 1024 * 1024 + 1 }), RangeError);
    assert.throws(() => exec("echo hi", { maxBuffer: 64 * 1024 * 1024 + 1 }), RangeError);
    assert.throws(() => execSync("echo hi"), (err) => err.code === "ERR_UNSUPPORTED");
    assert.throws(() => exec("echo hi", () => {}), (err) => err.code === "ERR_UNSUPPORTED");
    assert.throws(() => exec("echo hi"), (err) => err.code === "ERR_UNSUPPORTED");
});
