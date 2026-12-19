// Audit Batch 7B-1 regression tests: node:module / vaeljs-napi (NMOD-01..23)
// and node:ffi (NFFI-01..14) on both engines (vjs = V8, vjs-lite = QuickJS).
//
// Native/CJS-behavior cases run in subprocesses (fresh flags such as
// --allow-native / --local-cjs-root cannot be applied to this test
// process). NMOD-22 (bare blocked-builtin names) is covered by Rust
// runtime tests in vaeljs-core / vaeljs-lite-core; NFFI-03's type-level
// guarantee is covered by the vaeljs-ffi native suite.
import test from "vael:test";
import nodeAssertStrict from "node:assert/strict";
import { spawnSync } from "node:child_process";
import * as fsSync from "node:fs";
import * as osSync from "node:os";
import * as pathSync from "node:path";
import process from "node:process";
import * as moduleNs from "node:module";
import { pathToFileURL } from "node:url";
import {
    Module,
    SourceMap,
    _load,
    _pathCache,
    _preloadModules,
    _resolveLookupPaths,
    constants,
    enableCompileCache,
    findPackageJSON,
    findSourceMap,
    flushCompileCache,
    getCompileCacheDir,
    getSourceMapsSupport,
    register,
    registerHooks,
    runMain,
    setSourceMapsSupport,
    stripTypeScriptTypes,
    syncBuiltinESMExports,
} from "node:module";
import fsDefault, { readFileSync as namedReadFileSync } from "node:fs";
import {
    DynamicLibrary,
    exportArrayBuffer,
    exportString,
    getCurrentEventLoop,
    toString as ffiToString,
} from "node:ffi";

const isLite = globalThis.Vael && globalThis.Vael.engine === "vael-lite";
const isLinux = process.platform === "linux";

// R1 reviewer: never silently skip a missing `cc`. Normal CI lanes must
// fail loudly in `compileAddon`/the NFFI-01/02 body when `cc` is absent.
// The ONLY exception is the explicit opt-in `VAELJS_ALPINE_MINIMAL_SMOKE=1`,
// set only by release.yml's clean-room Alpine container (only
// libgcc/libstdc++, intentionally no C compiler). Probe `cc` ONLY in that
// mode, at module load, and register cc-requiring tests via the explicit
// registration-time skip (`test.skip(name, fn, { skip })`, cf.
// audit_batch_6a1's IPv6 case) instead of silently returning `ok`.
// NMOD-01 needs `cc` only when it actually reaches `compileAddon`: on a
// vjs built without `native-addons` it returns earlier via the
// ERR_NATIVE_NOT_BUILT path and needs no compiler, so probe that too.
const minimalAlpineSmoke = process.env.VAELJS_ALPINE_MINIMAL_SMOKE === "1";
let ccUnavailableInMinimalSmoke = false;
if (minimalAlpineSmoke) {
    const ccProbe = spawnSync("cc", ["--version"], { encoding: "utf8", timeout: 120000 });
    ccUnavailableInMinimalSmoke = ccProbe.error?.code === "ENOENT";
}
let nmodNeedsCc = false;
if (isLinux) {
    if (isLite) {
        nmodNeedsCc = true;
    } else {
        try {
            process.dlopen({ exports: {} }, "/nonexistent/addon.node");
            nmodNeedsCc = false;
        } catch (err) {
            nmodNeedsCc = err.code !== "ERR_NATIVE_NOT_BUILT";
        }
    }
}
const ccSkipOptions = { skip: "cc unavailable in minimal Alpine runtime smoke container" };
const registerNmodTest =
    ccUnavailableInMinimalSmoke && nmodNeedsCc ? test.skip : test;
const nmodSkipOptions = ccUnavailableInMinimalSmoke && nmodNeedsCc ? ccSkipOptions : undefined;
const registerNffiCcTest =
    ccUnavailableInMinimalSmoke && isLinux ? test.skip : test;
const nffiCcSkipOptions =
    ccUnavailableInMinimalSmoke && isLinux ? ccSkipOptions : undefined;
// R2 L1 also compiles via `compileAddon`, but only on non-lite Linux with
// native addons built (its body returns early otherwise).
const r2l1NeedsCc = isLinux && !isLite && nmodNeedsCc;
const registerR2L1Test = ccUnavailableInMinimalSmoke && r2l1NeedsCc ? test.skip : test;
const r2l1SkipOptions = ccUnavailableInMinimalSmoke && r2l1NeedsCc ? ccSkipOptions : undefined;

function tempRoot(label) {
    return fsSync.mkdtempSync(pathSync.join(osSync.tmpdir(), `vael-7b1-${label}-`));
}

function runChild(args, label) {
    const result = spawnSync(process.execPath, args, { encoding: "utf8", timeout: 120000 });
    nodeAssertStrict.equal(
        result.status,
        0,
        `${label} child failed (status ${result.status}):\n${result.stdout}\n${result.stderr}`,
    );
    return result.stdout;
}

function writeFile(root, rel, content) {
    const target = pathSync.join(root, rel);
    fsSync.mkdirSync(pathSync.dirname(target), { recursive: true });
    fsSync.writeFileSync(target, content);
    return target;
}

// On Windows, `new DynamicLibrary(null)` / `dlopen(null, ...)` opens
// the process `.exe`, which does not export CRT functions (`strlen`,
// `abs`, `qsort`, `malloc`, `free`). Mirror node_ffi_parity.test.js:
// probe the Universal CRT, then the legacy CRT, checking `strlen`.
function crtLibPath() {
    if (process.platform !== "win32") return null;
    for (const candidate of ["ucrtbase.dll", "msvcrt.dll"]) {
        try {
            const probe = new DynamicLibrary(candidate);
            try {
                probe.getSymbol("strlen");
                probe.close();
                return candidate;
            } catch {
                probe.close();
            }
        } catch {
            // try the next candidate
        }
    }
    return null;
}

// ---------------------------------------------------------------------------
// NMOD-09: node:module surface additions
// ---------------------------------------------------------------------------

test("NMOD-09 stripTypeScriptTypes strips, validates, and maps errors", () => {
    const out = stripTypeScriptTypes("const x: number = 1;");
    nodeAssertStrict.equal(out, "const x         = 1;");
    nodeAssertStrict.equal(
        stripTypeScriptTypes("const x: number = 1;", { sourceUrl: "test.ts" }),
        "const x         = 1;\n\n//# sourceURL=test.ts",
    );
    nodeAssertStrict.throws(() => stripTypeScriptTypes(123), { code: "ERR_INVALID_ARG_TYPE" });
    nodeAssertStrict.throws(() => stripTypeScriptTypes("1", { mode: "transform" }), {
        code: "ERR_INVALID_ARG_VALUE",
    });
    nodeAssertStrict.throws(() => stripTypeScriptTypes("enum E { A }"), {
        code: "ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX",
    });
    nodeAssertStrict.throws(() => stripTypeScriptTypes("const x: = 1;"), {
        code: "ERR_INVALID_TYPESCRIPT_SYNTAX",
    });
});

test("NMOD-09 compile cache lifecycle and constants", () => {
    nodeAssertStrict.equal(getCompileCacheDir(), undefined);
    nodeAssertStrict.equal(constants.compileCacheStatus.ENABLED, 1);
    nodeAssertStrict.equal(constants.compileCacheStatus.ALREADY_ENABLED, 2);
    nodeAssertStrict.equal(Object.isFrozen(constants), true);
    const root = tempRoot("ccache");
    try {
        const first = enableCompileCache(root);
        nodeAssertStrict.equal(first.status, 1);
        const dir = getCompileCacheDir();
        nodeAssertStrict.equal(typeof dir, "string");
        nodeAssertStrict.ok(dir.startsWith(pathSync.resolve(root)));
        const second = enableCompileCache(root);
        nodeAssertStrict.equal(second.status, 2);
        nodeAssertStrict.equal(second.directory, dir);
        nodeAssertStrict.equal(flushCompileCache(), undefined);
        nodeAssertStrict.equal(getCompileCacheDir(), dir);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
    nodeAssertStrict.throws(() => enableCompileCache(123), { code: "ERR_INVALID_ARG_TYPE" });
});

test("NMOD-09 source-map support state and SourceMap class", () => {
    nodeAssertStrict.equal(findSourceMap("anything.js"), undefined);
    nodeAssertStrict.equal(findSourceMap(123), undefined);
    const before = getSourceMapsSupport();
    nodeAssertStrict.equal(typeof before.enabled, "boolean");
    nodeAssertStrict.equal(before.nodeModules, false);
    nodeAssertStrict.equal(before.generatedCode, false);
    nodeAssertStrict.throws(() => setSourceMapsSupport("yes"), {
        code: "ERR_INVALID_ARG_TYPE",
    });
    setSourceMapsSupport(!before.enabled);
    nodeAssertStrict.equal(getSourceMapsSupport().enabled, !before.enabled);
    setSourceMapsSupport(before.enabled);

    const map = new SourceMap({
        version: 3,
        file: "x.js",
        sources: ["x.ts"],
        names: ["foo"],
        mappings: "AAAAA",
        sourceRoot: "",
    });
    nodeAssertStrict.equal(map.payload.sources[0], "x.ts");
    nodeAssertStrict.deepEqual(map.findEntry(0, 0), {
        generatedLine: 0,
        generatedColumn: 0,
        originalSource: "x.ts",
        originalLine: 0,
        originalColumn: 0,
        name: "foo",
    });
    nodeAssertStrict.deepEqual(map.findOrigin(1, 1), {
        name: "foo",
        fileName: "x.ts",
        lineNumber: 1,
        columnNumber: 1,
    });
    nodeAssertStrict.deepEqual(map.findOrigin(0, 0), {});
    nodeAssertStrict.throws(() => SourceMap({}), { code: undefined });
    nodeAssertStrict.throws(() => new SourceMap(123), { code: "ERR_INVALID_ARG_TYPE" });
});

test("NMOD-07 register/registerHooks and NMOD-09 stubs fail loudly", () => {
    nodeAssertStrict.equal(typeof register, "function");
    nodeAssertStrict.equal(typeof registerHooks, "function");
    nodeAssertStrict.equal(typeof runMain, "function");
    nodeAssertStrict.throws(() => register("./hooks.mjs", import.meta.url), {
        code: "ERR_NOT_IMPLEMENTED",
    });
    nodeAssertStrict.throws(() => registerHooks({ resolve: () => ({}) }), {
        code: "ERR_NOT_IMPLEMENTED",
    });
    nodeAssertStrict.throws(() => runMain(), { code: "ERR_NOT_IMPLEMENTED" });
    nodeAssertStrict.throws(() => _preloadModules([]), { code: "ERR_NOT_IMPLEMENTED" });
    nodeAssertStrict.equal(moduleNs._initPaths(), undefined);
    nodeAssertStrict.equal(typeof _pathCache, "object");
    nodeAssertStrict.equal(typeof _load("node:path").join, "function");
    nodeAssertStrict.throws(() => _load("./missing.js", null, false), {
        code: "MODULE_NOT_FOUND",
    });
});

test("NMOD-09 _resolveLookupPaths shapes", () => {
    nodeAssertStrict.equal(_resolveLookupPaths("fs", null), null);
    nodeAssertStrict.equal(_resolveLookupPaths("node:fs", null), null);
    nodeAssertStrict.deepEqual(_resolveLookupPaths("./x.js", null), ["."]);
    nodeAssertStrict.deepEqual(_resolveLookupPaths("../x.js", null), ["."]);
    const bare = _resolveLookupPaths("lodash", null);
    nodeAssertStrict.ok(Array.isArray(bare) && bare.length > 0);
    nodeAssertStrict.ok(bare.every((entry) => typeof entry === "string"));
});

// ---------------------------------------------------------------------------
// NMOD-06 / NMOD-17 / NMOD-23: findPackageJSON
// ---------------------------------------------------------------------------

test("NMOD-06 findPackageJSON matches Node v26 semantics", () => {
    const root = tempRoot("fpj");
    try {
        writeFile(root, "tree/package.json", '{"name":"root-pkg"}');
        writeFile(root, "tree/sub/package.json", '{"name":"sub-pkg"}');
        writeFile(root, "tree/sub/deep/f.js", "export const x = 1;\n");
        const entry = writeFile(root, "entry.mjs", "export {};\n");
        const entryUrl = new URL(`file://${entry}`);
        const fileUrl = new URL(`file://${pathSync.join(root, "tree/sub/deep/f.js")}`);
        const subDir = pathSync.join(root, "tree/sub");

        nodeAssertStrict.equal(
            findPackageJSON(fileUrl),
            pathSync.join(root, "tree/sub/package.json"),
        );
        // Directory target without trailing slash walks from its dirname.
        nodeAssertStrict.equal(
            findPackageJSON("./tree/sub", entryUrl),
            pathSync.join(root, "tree/package.json"),
        );
        nodeAssertStrict.equal(
            findPackageJSON("./tree/sub/deep/f.js", entryUrl),
            pathSync.join(root, "tree/sub/package.json"),
        );
        // Trailing slash treats the target as a directory.
        nodeAssertStrict.equal(
            findPackageJSON("./tree/sub/", entryUrl),
            pathSync.join(root, "tree/sub/package.json"),
        );
        nodeAssertStrict.throws(() => findPackageJSON("./tree/sub/nope.js", entryUrl), {
            code: "ERR_MODULE_NOT_FOUND",
        });
        nodeAssertStrict.throws(() => findPackageJSON("pkg", "./sub"), {
            code: "ERR_INVALID_URL",
        });
        nodeAssertStrict.throws(() => findPackageJSON("./tree/sub"), {
            code: "ERR_UNSUPPORTED_RESOLVE_REQUEST",
        });
        nodeAssertStrict.throws(() => findPackageJSON(""), {
            code: "ERR_UNSUPPORTED_RESOLVE_REQUEST",
        });
        nodeAssertStrict.throws(() => findPackageJSON("", entryUrl), {
            code: "ERR_MODULE_NOT_FOUND",
        });
        nodeAssertStrict.throws(() => findPackageJSON("missing-pkg", entryUrl), {
            code: "ERR_MODULE_NOT_FOUND",
        });
        nodeAssertStrict.throws(() => findPackageJSON(entryUrl, 123), {
            code: "ERR_INVALID_ARG_TYPE",
        });
        nodeAssertStrict.throws(() => findPackageJSON(123, entryUrl), {
            code: "ERR_MODULE_NOT_FOUND",
        });
        // Absolute path with a URL base resolves as a path.
        nodeAssertStrict.equal(
            findPackageJSON(subDir, entryUrl),
            pathSync.join(root, "tree/package.json"),
        );
        // Bare package found through node_modules.
        writeFile(root, "tree/sub/deep/node_modules/root-pkg/package.json", '{"name":"root-pkg"}');
        nodeAssertStrict.equal(
            findPackageJSON("root-pkg", fileUrl),
            pathSync.join(root, "tree/sub/deep/node_modules/root-pkg/package.json"),
        );
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

test("NMOD-06 findPackageJSON accepts absolute path and file: URL string bases (Windows drive regression)", () => {
    const root = tempRoot("fpj-win");
    try {
        writeFile(root, "tree/package.json", '{"name":"root-pkg"}');
        writeFile(root, "tree/sub/package.json", '{"name":"sub-pkg"}');
        writeFile(root, "tree/sub/deep/f.js", "export {};\n");
        const entry = pathSync.join(root, "tree/sub/deep/f.js");
        const expected = pathSync.join(root, "tree/sub/package.json");
        // Absolute native path base: on Windows `new URL(base)` would
        // succeed with a single-letter drive scheme (`c:`), so an
        // absolute path must be recognised before URL parsing.
        nodeAssertStrict.equal(findPackageJSON(".", entry), expected);
        // `file:` URL string and URL-object bases resolve identically.
        nodeAssertStrict.equal(findPackageJSON(".", pathToFileURL(entry).href), expected);
        nodeAssertStrict.equal(findPackageJSON(".", pathToFileURL(entry)), expected);
        // Non-file URLs and relative bases are still rejected.
        nodeAssertStrict.throws(() => findPackageJSON(".", "https://example.com/a.js"), {
            code: "ERR_INVALID_URL",
        });
        nodeAssertStrict.throws(() => findPackageJSON(".", "./relative/entry.js"), {
            code: "ERR_INVALID_URL",
        });
        nodeAssertStrict.throws(() => findPackageJSON(".", "relative/entry.js"), {
            code: "ERR_INVALID_URL",
        });
        if (process.platform === "win32") {
            // A trailing backslash marks the target as a directory,
            // like a trailing forward slash.
            const subDir = pathSync.join(root, "tree/sub");
            nodeAssertStrict.equal(findPackageJSON(subDir + "\\", entry), expected);
            nodeAssertStrict.equal(findPackageJSON(subDir + "/", entry), expected);
        }
        if (process.platform !== "win32") {
            // POSIX: a trailing backslash is a literal filename
            // character, not a separator (Node v26), so the walk
            // starts at the dirname (the parent), not at `dir\`.
            const dirWithBackslash = pathSync.join(root, "tree", "dir\\");
            fsSync.mkdirSync(dirWithBackslash, { recursive: true });
            fsSync.writeFileSync(
                pathSync.join(dirWithBackslash, "package.json"),
                '{"name":"backslash-pkg"}',
            );
            const base = entry;
            nodeAssertStrict.equal(
                findPackageJSON(dirWithBackslash, base),
                pathSync.join(root, "tree/package.json"),
            );
        }
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

test("NMOD-23 findPackageJSON ignores poisoned String.prototype methods", () => {
    const root = tempRoot("fpj23");
    try {
        writeFile(root, "pkg/package.json", '{"name":"p"}');
        writeFile(root, "pkg/f.js", "export {};\n");
        const target = pathSync.join(root, "pkg/f.js");
        const url = new URL(`file://${target}`);
        const savedStartsWith = String.prototype.startsWith;
        const savedIndexOf = String.prototype.indexOf;
        const savedSlice = String.prototype.slice;
        try {
            String.prototype.startsWith = () => {
                throw new Error("poisoned startsWith");
            };
            String.prototype.indexOf = () => {
                throw new Error("poisoned indexOf");
            };
            String.prototype.slice = () => {
                throw new Error("poisoned slice");
            };
            nodeAssertStrict.equal(
                findPackageJSON(url),
                pathSync.join(root, "pkg/package.json"),
            );
            nodeAssertStrict.equal(
                findPackageJSON("./pkg/f.js", new URL(`file://${pathSync.join(root, "entry.mjs")}`)),
                pathSync.join(root, "pkg/package.json"),
            );
        } finally {
            String.prototype.startsWith = savedStartsWith;
            String.prototype.indexOf = savedIndexOf;
            String.prototype.slice = savedSlice;
        }
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

// ---------------------------------------------------------------------------
// NMOD-05: syncBuiltinESMExports
// ---------------------------------------------------------------------------

test("NMOD-05 syncBuiltinESMExports propagates CJS patches to ESM bindings", () => {
    const original = fsDefault.readFileSync;
    try {
        fsDefault.readFileSync = () => "PATCHED";
        syncBuiltinESMExports();
        nodeAssertStrict.equal(namedReadFileSync("/nope"), "PATCHED");
    } finally {
        fsDefault.readFileSync = original;
        syncBuiltinESMExports();
    }
    nodeAssertStrict.equal(moduleNs.Module.syncBuiltinESMExports, syncBuiltinESMExports);
});

// ---------------------------------------------------------------------------
// CJS subprocess cases: NMOD-02, NMOD-04 (createRequire), NMOD-12, NMOD-13,
// NMOD-15, NMOD-16, NMOD-21
// ---------------------------------------------------------------------------

function cjsFixtureRoot(label) {
    const root = tempRoot(label);
    writeFile(root, "lib.cjs", "globalThis.__loads = (globalThis.__loads || 0) + 1;\nmodule.exports = { value: 42, loads: globalThis.__loads };\n");
    writeFile(root, "main.cjs", `
const { createRequire, Module } = require("node:module");
const out = [];
// NMOD-04: createRequire from inside a confined CJS module.
try {
  const local = createRequire(__filename);
  out.push("cjs-createRequire:" + local("./lib.cjs").value);
} catch (e) { out.push("cjs-createRequire-throw:" + e.code); }
// NMOD-12: resolve spelling + paths.
out.push("resolve-fs:" + require.resolve("fs"));
out.push("resolve-node-fs:" + require.resolve("node:fs"));
out.push("paths-fs:" + JSON.stringify(require.resolve.paths("fs")));
out.push("paths-lib:" + JSON.stringify(require.resolve.paths("./lib.cjs")));
try { require.resolve.paths(123); out.push("paths-123:ok"); }
catch (e) { out.push("paths-123:" + e.code); }
// NMOD-13: Module._cache is the local require.cache.
out.push("cache-same:" + (Module._cache === require.cache));
out.push("cache-has-lib:" + Object.keys(Module._cache).some((k) => k.endsWith("lib.cjs")));
// NMOD-02/21: delete evicts; reload re-evaluates the changed file.
const first = require("./lib.cjs");
delete require.cache[require.resolve("./lib.cjs")];
const second = require("./lib.cjs");
out.push("reload-fresh:" + (second.loads === first.loads + 1));
// NMOD-16: many createRequire calls from one site keep working.
let gateOk = 0;
for (let i = 0; i < 200; i++) {
  if (createRequire(__filename)("./lib.cjs").value === 42) gateOk++;
}
out.push("gate-loop:" + gateOk);
console.log(out.join("\\n"));
`);
    writeFile(root, "entry.mjs", `
import { createRequire } from "node:module";
const req = createRequire(import.meta.url);
console.log("esm-lib:" + req("./lib.cjs").value);
console.log("resolve-fs:" + req.resolve("fs"));
// NMOD-15: nonexistent and directory anchors.
try {
  const r = createRequire(new URL("./does-not-exist.mjs", import.meta.url));
  console.log("nonexist-anchor:" + r("./lib.cjs").value);
} catch (e) { console.log("nonexist-anchor-throw:" + e.code); }
try {
  const r = createRequire(new URL(".", import.meta.url));
  console.log("dir-anchor:" + r("./lib.cjs").value);
} catch (e) { console.log("dir-anchor-throw:" + e.code); }
req("./main.cjs");
`);
    return root;
}

test("NMOD-02/04/12/13/15/16/21 confined CJS behaviors (subprocess)", () => {
    const root = cjsFixtureRoot("cjs");
    try {
        const out = runChild(
            ["--local-cjs-root", root, pathSync.join(root, "entry.mjs")],
            "cjs-entry",
        );
        nodeAssertStrict.match(out, /esm-lib:42/);
        nodeAssertStrict.match(out, /resolve-fs:fs/);
        nodeAssertStrict.match(out, /nonexist-anchor:42/);
        nodeAssertStrict.match(out, /dir-anchor:42/);
        nodeAssertStrict.match(out, /cjs-createRequire:42/);
        nodeAssertStrict.match(out, /resolve-node-fs:node:fs/);
        nodeAssertStrict.match(out, /paths-fs:null/);
        nodeAssertStrict.match(out, /paths-lib:\["[^"]*"\]/);
        nodeAssertStrict.match(out, /paths-123:ERR_INVALID_ARG_TYPE/);
        nodeAssertStrict.match(out, /cache-same:true/);
        nodeAssertStrict.match(out, /cache-has-lib:true/);
        nodeAssertStrict.match(out, /reload-fresh:true/);
        nodeAssertStrict.match(out, /gate-loop:200/);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

// ---------------------------------------------------------------------------
// Native addon subprocess: NMOD-01, NMOD-03, NMOD-04 (native), NMOD-08,
// NMOD-10, NMOD-11, NMOD-14, NMOD-19, NMOD-20
// ---------------------------------------------------------------------------

const ADDON_H = `
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_callback_info__ *napi_callback_info;
typedef struct napi_threadsafe_function__ *napi_threadsafe_function;
typedef napi_value (*napi_callback)(napi_env, napi_callback_info);
typedef void (*napi_finalize)(napi_env, void *, void *);
typedef void (*napi_threadsafe_function_call_js)(napi_env, napi_value, void *, void *);
int napi_get_cb_info(napi_env, napi_callback_info, size_t *, napi_value *, napi_value *, void **);
int napi_get_new_target(napi_env, napi_callback_info, napi_value *);
int napi_create_int32(napi_env, int32_t, napi_value *);
int napi_get_value_int32(napi_env, napi_value, int32_t *);
int napi_get_value_uint32(napi_env, napi_value, uint32_t *);
int napi_get_value_int64(napi_env, napi_value, int64_t *);
int napi_create_string_utf8(napi_env, const char *, size_t, napi_value *);
int napi_create_array_with_length(napi_env, size_t, napi_value *);
int napi_create_symbol(napi_env, napi_value, napi_value *);
int napi_create_error(napi_env, napi_value, napi_value, napi_value *);
int napi_create_function(napi_env, const char *, size_t, napi_callback, void *, napi_value *);
int napi_create_external(napi_env, void *, napi_finalize, void *, napi_value *);
int napi_create_threadsafe_function(napi_env, napi_value, napi_value, napi_value, size_t, size_t, void *, napi_finalize, void *, napi_threadsafe_function_call_js, napi_threadsafe_function *);
int napi_unref_threadsafe_function(napi_env, napi_threadsafe_function);
typedef struct { const char *utf8name; napi_value name; napi_callback method, getter, setter; napi_value value; int attributes; void *data; } napi_property_descriptor;
int napi_define_properties(napi_env, napi_value, size_t, const napi_property_descriptor *);
#define M(n, cb) { n, NULL, cb, NULL, NULL, NULL, 1, NULL }
`;

const ADDON_C = `
#include "napi.h"
#include <stdlib.h>
static napi_value integer(napi_env env, int x) { napi_value v; napi_create_int32(env, x, &v); return v; }
static napi_value hello(napi_env env, napi_callback_info info) { (void)info; napi_value v; napi_create_string_utf8(env, "hello-native", (size_t)-1, &v); return v; }
static napi_value probe_int32(napi_env env, napi_callback_info info) {
  napi_value arg; size_t argc = 1; napi_get_cb_info(env, info, &argc, &arg, NULL, NULL);
  int32_t out = -777; int st = napi_get_value_int32(env, arg, &out);
  return integer(env, st * 100000 + (out + 777));
}
static napi_value probe_uint32(napi_env env, napi_callback_info info) {
  napi_value arg; size_t argc = 1; napi_get_cb_info(env, info, &argc, &arg, NULL, NULL);
  uint32_t out = 999; int st = napi_get_value_uint32(env, arg, &out);
  return integer(env, st * 100000 + (int32_t)out);
}
static napi_value probe_new_target(napi_env env, napi_callback_info info) {
  napi_value t = NULL; int st = napi_get_new_target(env, info, &t);
  return integer(env, st * 10 + (t != NULL));
}
static napi_value probe_array_len(napi_env env, napi_callback_info info) {
  napi_value arg, array; size_t argc = 1; napi_get_cb_info(env, info, &argc, &arg, NULL, NULL);
  int64_t want = 0; napi_get_value_int64(env, arg, &want);
  int st = napi_create_array_with_length(env, (size_t)want, &array);
  if (st != 0) return integer(env, st);
  return array;
}
static napi_value probe_symbol(napi_env env, napi_callback_info info) {
  napi_value arg, out = NULL; size_t argc = 1; napi_get_cb_info(env, info, &argc, &arg, NULL, NULL);
  int st = napi_create_symbol(env, arg, &out);
  return integer(env, st * 10 + (out != NULL));
}
static napi_value probe_error_code(napi_env env, napi_callback_info info) {
  napi_value args[2], out = NULL; size_t argc = 2; napi_get_cb_info(env, info, &argc, args, NULL, NULL);
  int st = napi_create_error(env, args[0], args[1], &out);
  return integer(env, st * 10 + (out != NULL));
}
static napi_value one(napi_env env, napi_callback_info info) { (void)info; return integer(env, 1); }
static napi_value make_fn(napi_env env, napi_callback_info info) {
  (void)info; napi_value fn; napi_create_function(env, "churn", (size_t)-1, one, NULL, &fn); return fn;
}
static napi_value make_external(napi_env env, napi_callback_info info) {
  (void)info; napi_value v; napi_create_external(env, NULL, NULL, NULL, &v); return v;
}
// NMOD-19 / C1: create a TSFN, unref it from the event loop, but never
// release its producer. The shutdown drain clears the JS resources
// (V8 handles / JS fn) WITHOUT consuming the live producer's token
// (that would double-free / UAF the final release); the small Queue
// struct may remain until process exit and the process exits cleanly.
static void abandon_consume(napi_env env, napi_value cb, void *ctx, void *data) { (void)env; (void)cb; (void)ctx; (void)data; }
static napi_value abandon_tsfn(napi_env env, napi_callback_info info) {
  (void)info; napi_value name; napi_create_string_utf8(env, "abandoned", (size_t)-1, &name);
  napi_threadsafe_function fn = NULL;
  int st = napi_create_threadsafe_function(env, NULL, NULL, name, 1, 1, NULL, NULL, NULL, abandon_consume, &fn);
  if (st == 0) { int ust = napi_unref_threadsafe_function(env, fn); if (ust != 0) return integer(env, 1000 + ust); }
  return integer(env, st);
}
napi_value napi_register_module_v1(napi_env env, napi_value exports) {
  const napi_property_descriptor methods[] = {
    M("hello", hello), M("probeInt32", probe_int32), M("probeUint32", probe_uint32),
    M("probeNewTarget", probe_new_target), M("probeArrayLen", probe_array_len),
    M("probeSymbol", probe_symbol), M("probeErrorCode", probe_error_code),
    M("makeFn", make_fn), M("makeExternal", make_external), M("abandonTsfn", abandon_tsfn),
  };
  napi_define_properties(env, exports, sizeof(methods) / sizeof(methods[0]), methods);
  return exports;
}
`;

function compileAddon(root) {
    writeFile(root, "napi.h", ADDON_H);
    writeFile(root, "addon.c", ADDON_C);
    const outPath = pathSync.join(root, "addon.node");
    const ccArgs = isLinux
        ? ["-std=c11", "-fPIC", "-shared", pathSync.join(root, "addon.c"), "-o", outPath]
        : ["-std=c11", "-fPIC", "-shared", pathSync.join(root, "addon.c"), "-o", outPath];
    const result = spawnSync("cc", ccArgs, { encoding: "utf8", timeout: 120000 });
    // Fail loudly on any `cc` problem (including ENOENT) outside the
    // minimal-Alpine registration-time skip above: never silently skip.
    nodeAssertStrict.equal(
        result.status,
        0,
        `cc failed: ${result.stderr ?? ""} ${result.error?.message ?? ""}`,
    );
    return outPath;
}

registerNmodTest("NMOD-01/03/04/08/10/11/14/19/20 native addon behavior (subprocess)", () => {
    if (!isLinux) {
        // The embedded probe compiles with cc -shared; other platforms
        // exercise the same napi paths through the vaeljs-napi Rust
        // fixture suite instead.
        return;
    }
    const root = tempRoot("native");
    try {
        // A `vjs` binary built without the `native-addons` feature (the
        // plain `mbx build -p vaeljs --bin vjs` flavor) must fail closed
        // at the CLI gate instead of loading anything. Probe via dlopen:
        // feature-off builds throw ERR_NATIVE_NOT_BUILT even though the
        // JS `process.dlopen` shim exists on every flavor.
        let nativeBuilt = true;
        if (!isLite) {
            try {
                process.dlopen({ exports: {} }, "/nonexistent/addon.node");
                nativeBuilt = false;
            } catch (err) {
                nativeBuilt = err.code !== "ERR_NATIVE_NOT_BUILT";
            }
        }
        if (!isLite && !nativeBuilt) {
            const entry = writeFile(root, "entry.mjs", "export {};\n");
            const result = spawnSync(
                process.execPath,
                ["--allow-native", "--local-cjs-root", root, entry],
                { encoding: "utf8", timeout: 60000 },
            );
            nodeAssertStrict.notEqual(result.status, 0);
            nodeAssertStrict.match(
                `${result.stdout}\n${result.stderr}`,
                /ERR_NATIVE_NOT_BUILT/,
            );
            return;
        }
        const addonPath = compileAddon(root);
        writeFile(root, "esm.mjs", `
import { createRequire, Module } from "node:module";
import process from "node:process";
import path from "node:path";
const addonAbs = ${JSON.stringify(addonPath)};
const brokenAbs = path.join(path.dirname(addonAbs), "broken.node");
const req = createRequire(import.meta.url);
const m = req("./addon.node");
console.log("hello:" + m.hello());
let calls = 0;
const coercible = { valueOf() { calls++; return 7; } };
console.log("i32-str:" + m.probeInt32("123"));
console.log("i32-obj:" + m.probeInt32(coercible));
console.log("i32-true:" + m.probeInt32(true));
console.log("u32-str:" + m.probeUint32("123"));
console.log("valueOf:" + calls);
console.log("newtarget:" + m.probeNewTarget());
console.log("symbol-num:" + m.probeSymbol(123));
console.log("symbol-str:" + m.probeSymbol("desc"));
console.log("errcode-num:" + m.probeErrorCode(123, "msg"));
console.log("errcode-str:" + m.probeErrorCode("E_X", "msg"));
console.log("arr3:" + m.probeArrayLen(3).length);
console.log("arrbig:" + m.probeArrayLen(2150000000).length);
for (let i = 0; i < 300; i++) { if (m.makeFn()() !== 1) throw new Error("churn fn broken"); m.makeExternal(); }
console.log("churn:ok");
// NMOD-20: a failed load must not pin; fix the file and retry succeeds.
import fs from "node:fs";
fs.writeFileSync(brokenAbs, "not an addon");
try { req("./broken.node"); console.log("broken:loaded"); }
catch (e) { console.log("broken-throw:" + e.code); }
fs.copyFileSync(addonAbs, brokenAbs);
try { console.log("retry:" + req("./broken.node").hello()); }
catch (e) { console.log("retry-throw:" + e.code); }
// NMOD-14: dlopen flags accepted (number) / rejected (non-number).
const modObj = { exports: {} };
try {
  process.dlopen(modObj, addonAbs, 2);
  console.log("dlopen-flags-path:" + modObj.exports.hello());
} catch (e) { console.log("dlopen-flags-path:" + e.code); }
try {
  process.dlopen({ exports: {} }, addonAbs, "x");
  console.log("dlopen-flags-str:loaded");
} catch (e) { console.log("dlopen-flags-str:" + e.code); }
// NMOD-19: abandoned TSFN must not hang or crash shutdown.
console.log("abandon:" + m.abandonTsfn());
void Module;
`);
        writeFile(root, "fromcjs.cjs", `
const out = [];
try { out.push("require:" + require("./addon.node").hello()); }
catch (e) { out.push("require-throw:" + e.code); }
try {
  const { createRequire } = require("node:module");
  out.push("createRequire:" + createRequire(__filename)("./addon.node").hello());
} catch (e) { out.push("createRequire-throw:" + e.code); }
try {
  const p = require("node:process");
  const mod = { exports: {} };
  p.dlopen(mod, require("node:path").join(__dirname, "addon.node"), 2);
  out.push("dlopen:" + mod.exports.hello());
} catch (e) { out.push("dlopen-throw:" + e.code); }
console.log(out.join("\\n"));
`);
        writeFile(root, "entry.mjs", `
import { createRequire } from "node:module";
createRequire(import.meta.url)("./fromcjs.cjs");
`);
        const flags = isLite
            ? ["--local-cjs-root", root]
            : ["--allow-native", "--local-cjs-root", root];
        // On Lite the ESM entry's uncaught addon require throws
        // ERR_NATIVE_UNSUPPORTED_ENGINE by design; the CJS entry below
        // asserts that fail-closed behavior with caught errors.
        const esmOut = isLite
            ? ""
            : runChild([...flags, pathSync.join(root, "esm.mjs")], "native-esm");
        if (!isLite) {
            nodeAssertStrict.match(esmOut, /hello:hello-native/);
            nodeAssertStrict.match(esmOut, /i32-str:600000/);
            nodeAssertStrict.match(esmOut, /i32-obj:600000/);
            nodeAssertStrict.match(esmOut, /i32-true:600000/);
            nodeAssertStrict.match(esmOut, /u32-str:600999/);
            nodeAssertStrict.match(esmOut, /valueOf:0/);
            nodeAssertStrict.match(esmOut, /newtarget:0/);
            nodeAssertStrict.match(esmOut, /symbol-num:30/);
            nodeAssertStrict.match(esmOut, /symbol-str:1/);
            nodeAssertStrict.match(esmOut, /errcode-num:30/);
            nodeAssertStrict.match(esmOut, /errcode-str:1/);
            nodeAssertStrict.match(esmOut, /arr3:3/);
            nodeAssertStrict.match(esmOut, /arrbig:2150000000/);
            nodeAssertStrict.match(esmOut, /churn:ok/);
            nodeAssertStrict.match(esmOut, /broken-throw:ERR_NATIVE_LOAD/);
            nodeAssertStrict.match(esmOut, /retry:hello-native/);
            nodeAssertStrict.match(esmOut, /dlopen-flags-path:hello-native/);
            nodeAssertStrict.match(esmOut, /dlopen-flags-str:ERR_INVALID_ARG_TYPE/);
            nodeAssertStrict.match(esmOut, /abandon:0/);
        }
        const cjsOut = runChild([...flags, pathSync.join(root, "entry.mjs")], "native-cjs");
        if (!isLite) {
            nodeAssertStrict.match(cjsOut, /require:hello-native/);
            nodeAssertStrict.match(cjsOut, /createRequire:hello-native/);
            nodeAssertStrict.match(cjsOut, /dlopen:hello-native/);
        } else {
            nodeAssertStrict.match(cjsOut, /require-throw:ERR_NATIVE_UNSUPPORTED_ENGINE/);
        }
        void addonPath;
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
}, nmodSkipOptions);

// ---------------------------------------------------------------------------
// NFFI cases
// ---------------------------------------------------------------------------

test("NFFI-08 bool callback returns coerce identically (qsort comparator)", () => {
    if (!isLinux) return;
    const lib = new DynamicLibrary(crtLibPath());
    try {
        const qsort = lib.getFunction("qsort", {
            arguments: ["pointer", "uint64", "uint64", "function"],
            return: "void",
        });
        // A constant comparator's permutation is libc-specific (glibc
        // mergesort vs musl smoothsort), so do not hardcode the order:
        // compute the reference permutation from `() => true` on this
        // libc and require every truthy return to match it exactly.
        const runQsort = (retVal) => {
            const cmp = lib.registerCallback(
                { arguments: ["pointer", "pointer"], return: "bool" },
                () => retVal,
            );
            const arr = new Int32Array([3, 1, 2]);
            try {
                qsort(arr, 3n, 4n, cmp);
            } finally {
                lib.unregisterCallback(cmp);
            }
            return [...arr];
        };
        const truthyPermutation = runQsort(true);
        for (const retVal of ["x", 1n, {}]) {
            nodeAssertStrict.deepEqual(
                runQsort(retVal),
                truthyPermutation,
                `bool callback return ${String(retVal)} must coerce like true`,
            );
        }
        // Falsy returns leave the array untouched on both libcs.
        nodeAssertStrict.deepEqual(runQsort(false), [3, 1, 2]);
        nodeAssertStrict.deepEqual(runQsort(""), [3, 1, 2]);
        nodeAssertStrict.notDeepEqual(truthyPermutation, [3, 1, 2]);
    } finally {
        lib.close();
    }
});

test("NFFI-06/07/14 facade contracts: pointer strings, SAB export, aliases", () => {
    const lib = new DynamicLibrary(crtLibPath());
    try {
        const strlen = lib.getFunction("strlen", { arguments: ["pointer"], return: "uint64" });
        nodeAssertStrict.throws(() => strlen("hello"), { code: "ERR_INVALID_ARG_TYPE" });
        nodeAssertStrict.equal(strlen(new Uint8Array([104, 101, 108, 108, 111, 0])), 5n);
        // Alias type names work at runtime (NFFI-14 declarations).
        const abs = lib.getFunction("abs", { arguments: ["i32"], return: "i32" });
        nodeAssertStrict.equal(abs(-5), 5);
    } finally {
        lib.close();
    }
    let sabCode;
    try {
        exportArrayBuffer(new SharedArrayBuffer(8), 0n, 8);
    } catch (err) {
        sabCode = err.code;
        nodeAssertStrict.ok(err instanceof TypeError);
    }
    nodeAssertStrict.equal(sabCode, "ERR_INVALID_ARG_TYPE");
    nodeAssertStrict.throws(() => getCurrentEventLoop(), { code: "ERR_NOT_IMPLEMENTED" });
});

test("NFFI-05 char argument range follows platform signedness", () => {
    const unsigned =
        process.platform === "linux" &&
        ["arm64", "arm", "riscv64", "riscv32"].includes(process.arch);
    const lib = new DynamicLibrary(crtLibPath());
    try {
        const tolower = lib.getFunction("tolower", {
            arguments: ["char"],
            return: "char",
        });
        if (unsigned) {
            nodeAssertStrict.equal(tolower(200), 200);
        } else {
            nodeAssertStrict.throws(() => tolower(200), { code: "ERR_OUT_OF_RANGE" });
            nodeAssertStrict.equal(tolower(-56), -56);
        }
    } finally {
        lib.close();
    }
});

test("NFFI-10 callback pooling: lifetime registrations beyond the old cap", () => {
    const lib = new DynamicLibrary(crtLibPath());
    try {
        for (let i = 0; i < 4500; i++) {
            const cb = lib.registerCallback(
                { arguments: [], return: "int32" },
                () => 7,
            );
            lib.unregisterCallback(cb);
        }
        // Still fully functional afterwards.
        const qsort = lib.getFunction("qsort", {
            arguments: ["pointer", "uint64", "uint64", "function"],
            return: "void",
        });
        const cmp = lib.registerCallback(
            { arguments: ["pointer", "pointer"], return: "int32" },
            (a, b) => {
                const buf = new Int32Array(1);
                void buf;
                return 0;
            },
        );
        const arr = new Int32Array([2, 1]);
        qsort(arr, 2n, 4n, cmp);
        lib.unregisterCallback(cmp);
    } finally {
        lib.close();
    }
});

test("NFFI-13 toString round-trips a long C string via malloc", () => {
    if (!isLinux) return;
    const lib = new DynamicLibrary(crtLibPath());
    try {
        const malloc = lib.getFunction("malloc", { arguments: ["uint64"], return: "pointer" });
        const freeFn = lib.getFunction("free", { arguments: ["pointer"], return: "void" });
        const long = "x".repeat(100000);
        const ptr = malloc(BigInt(long.length + 1));
        nodeAssertStrict.notEqual(ptr, 0n);
        try {
            exportString(long, ptr, long.length + 1, "utf8");
            nodeAssertStrict.equal(ffiToString(ptr), long);
        } finally {
            freeFn(ptr);
        }
    } finally {
        lib.close();
    }
});

test("NFFI-12 Object.prototype indexed setters are not consulted per call", () => {
    const lib = new DynamicLibrary(crtLibPath());
    let setterCalls = 0;
    try {
        Object.defineProperty(Object.prototype, "0", {
            configurable: true,
            set() {
                setterCalls++;
            },
        });
        try {
            const abs = lib.getFunction("abs", { arguments: ["int32"], return: "int32" });
            nodeAssertStrict.equal(abs(-9), 9);
            nodeAssertStrict.equal(setterCalls, 0);
        } finally {
            delete Object.prototype[0];
        }
    } finally {
        lib.close();
    }
});

test("NFFI-04 lazy ffi intrinsics immune to pre-import poisoning (subprocess)", () => {
    const root = tempRoot("ffi04");
    try {
        const crtPath = crtLibPath();
        const script = writeFile(root, "poison.mjs", `
import { Buffer } from "node:buffer";
Buffer.isBuffer = () => { throw new Error("poisoned isBuffer"); };
Array.prototype.join = () => "poisoned";
Array.prototype.splice = () => { throw new Error("poisoned splice"); };
const { DynamicLibrary, exportBuffer } = await import("node:ffi");
const lib = new DynamicLibrary(${JSON.stringify(crtPath)});
try {
  // Brand check uses the boot capture: a plain Uint8Array is not a Buffer.
  let rejected = false;
  try { exportBuffer(new Uint8Array(4), 0n, 4); } catch (e) { rejected = e.code === "ERR_INVALID_ARG_TYPE"; }
  console.log("brand:" + rejected);
  // Signature keys use the boot-captured join: a different signature for
  // the same name must still be rejected instead of colliding.
  const a = lib.getFunction("abs", { arguments: ["int32"], return: "int32" });
  let conflict = false;
  try { lib.getFunction("abs", { arguments: ["int64"], return: "int32" }); }
  catch (e) { conflict = e.code === "ERR_INVALID_ARG_VALUE"; }
  console.log("sigconflict:" + conflict + ":" + a(-3));
} finally { lib.close(); }
`);
        const out = runChild([script], "ffi04-poison");
        nodeAssertStrict.match(out, /brand:true/);
        nodeAssertStrict.match(out, /sigconflict:true:3/);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

registerNffiCcTest("NFFI-01/02 destructor re-entry cannot panic or invoke dead callbacks (subprocess)", () => {
    if (!isLinux) return;
    const root = tempRoot("ffi01");
    try {
        writeFile(root, "evil.c", `
#include <stddef.h>
static void (*cb)(void) = NULL;
__attribute__((constructor)) static void init(void) {}
__attribute__((destructor)) static void fini(void) { if (cb) cb(); }
void vjs_set_cb(void (*fn)(void)) { cb = fn; }
int vjs_answer(void) { return 42; }
`);
        const libPath = pathSync.join(root, "evil.so");
        const cc = spawnSync("cc", ["-std=c11", "-fPIC", "-shared", pathSync.join(root, "evil.c"), "-o", libPath], {
            encoding: "utf8",
            timeout: 120000,
        });
        // Fail loudly on any `cc` problem (including ENOENT) outside the
        // minimal-Alpine registration-time skip above: never silently skip.
        nodeAssertStrict.equal(
            cc.status,
            0,
            `cc failed: ${cc.stderr ?? ""} ${cc.error?.message ?? ""}`,
        );
        const script = writeFile(root, "main.mjs", `
import { DynamicLibrary } from "node:ffi";
const lib = new DynamicLibrary(${JSON.stringify(libPath)});
let invoked = 0;
let reentryError = null;
const cb = lib.registerCallback({ arguments: [], return: "void" }, () => {
  invoked++;
  try { lib.getSymbol("vjs_answer"); } catch (e) { reentryError = e.code; }
});
const setCb = lib.getFunction("vjs_set_cb", { arguments: ["function"], return: "void" });
setCb(cb);
const answer = lib.getFunction("vjs_answer", { arguments: [], return: "int32" });
console.log("answer:" + answer());
lib.close();
console.log("invoked:" + invoked);
console.log("reentry:" + reentryError);
console.log("done");
`);
        const out = runChild([script], "ffi01-destructor");
        // Callbacks are invalidated before dlclose, so the destructor's
        // retained closure is dead (never invoked) and nothing panics.
        nodeAssertStrict.match(out, /invoked:0/);
        nodeAssertStrict.match(out, /done/);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
}, nffiCcSkipOptions);

test("NFFI-09 Symbol.dispose closes the library", () => {
    const lib = new DynamicLibrary(crtLibPath());
    const dispose = lib[Symbol.dispose];
    nodeAssertStrict.equal(typeof dispose, "function");
    dispose.call(lib);
    nodeAssertStrict.throws(() => lib.getSymbol("strlen"), { code: "ERR_FFI_LIBRARY_CLOSED" });
});

// ---------------------------------------------------------------------------
// R2 remediation regressions (C1-C4, H1-H4, M1-M3, L1/L3, Rev#5)
// ---------------------------------------------------------------------------

test("R2 Rev#5 SourceMap.findOrigin searches generated positions", () => {
    const map = new SourceMap({
        version: 3,
        file: "x.js",
        sources: ["a"],
        names: [],
        mappings: "AASA;AATA",
        sourceRoot: "",
    });
    nodeAssertStrict.deepEqual(map.findOrigin(1, 1), {
        fileName: "a",
        lineNumber: 10,
        columnNumber: 1,
    });
    nodeAssertStrict.deepEqual(map.findOrigin(2, 1), {
        fileName: "a",
        lineNumber: 1,
        columnNumber: 1,
    });
});

test("R2 M2 findPackageJSON revalidates cached hits and never caches misses", () => {
    const root = tempRoot("fpj-r2");
    try {
        writeFile(root, "tree/package.json", '{"name":"root-pkg"}');
        writeFile(root, "tree/sub/f.js", "export {};\n");
        const fileUrl = new URL(`file://${pathSync.join(root, "tree/sub/f.js")}`);
        const found = pathSync.join(root, "tree/package.json");
        nodeAssertStrict.equal(findPackageJSON(fileUrl), found);
        // Deleting the cached manifest is observed immediately.
        fsSync.rmSync(found);
        nodeAssertStrict.equal(findPackageJSON(fileUrl), undefined);
        // The negative result was not cached across walked dirs.
        writeFile(root, "tree/package.json", '{"name":"root-pkg-2"}');
        nodeAssertStrict.equal(findPackageJSON(fileUrl), found);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

test("R2 C3/C4 confined vm caller cannot use createRequire or Module._cache (subprocess)", () => {
    const root = tempRoot("r2c34");
    try {
        writeFile(root, "lib.cjs", "module.exports = { value: 42 };\n");
        writeFile(
            root,
            "entry.mjs",
            `
import { createRequire, Module } from "node:module";
import vm from "node:vm";
const req = createRequire(import.meta.url);
req("./lib.cjs");
const trustedKeys = Object.keys(Module._cache);
console.log("trusted-keys:" + trustedKeys.length);
console.log("trusted-same:" + (Module._cache === req.cache));
globalThis.__anchor = req.resolve("./lib.cjs");
globalThis.require = req;
try {
  new vm.Script(\`
    const { createRequire, Module } = require("node:module");
    globalThis.__cacheKeys = Object.keys(Module._cache).length;
    globalThis.__cacheHasRequire = Object.values(Module._cache).some((v) => v && typeof v.require === "function");
    try { createRequire(globalThis.__anchor); globalThis.__cr = "allowed"; }
    catch (e) { globalThis.__cr = "throw:" + e.code; }
  \`).runInThisContext();
} catch (e) {
  console.log("vm-throw:" + e.code);
}
console.log("vm-cache-keys:" + globalThis.__cacheKeys);
console.log("vm-cache-has-require:" + globalThis.__cacheHasRequire);
console.log("vm-createRequire:" + globalThis.__cr);
`,
        );
        const out = runChild(["--local-cjs-root", root, pathSync.join(root, "entry.mjs")], "r2c34-vm");
        nodeAssertStrict.match(out, /trusted-keys:[1-9]/);
        nodeAssertStrict.match(out, /trusted-same:true/);
        nodeAssertStrict.match(out, /vm-cache-keys:0/);
        nodeAssertStrict.match(out, /vm-cache-has-require:false/);
        nodeAssertStrict.match(out, /vm-createRequire:throw:ERR_UNSUPPORTED/);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

test("R2 H4 extracted callable keeps working after the library value is dropped", () => {
    let abs;
    {
        const lib = new DynamicLibrary(crtLibPath());
        abs = lib.getFunction("abs", { arguments: ["int32"], return: "int32" });
    }
    // The library wrapper is unreachable here; `state` stays alive via
    // the callable closure, so the finalizer (registered on `state`)
    // must not have prematurely dlclosed the handle.
    nodeAssertStrict.equal(abs(-4), 4);
});

test("R2 M3 ffi dlclose/dlsym use boot-captured methods despite poisoning (subprocess)", () => {
    const root = tempRoot("r2m3");
    try {
        const crtPath = crtLibPath();
        const script = writeFile(
            root,
            "main.mjs",
            `
import { DynamicLibrary, dlclose, dlsym } from "node:ffi";
const lib = new DynamicLibrary(${JSON.stringify(crtPath)});
DynamicLibrary.prototype.close = () => { throw new Error("poisoned close"); };
DynamicLibrary.prototype.getSymbol = () => { throw new Error("poisoned getSymbol"); };
console.log("dlsym-ok:" + (dlsym(lib, "strlen") > 0n));
try { dlclose({ close() { throw new Error("fake close"); } }); console.log("fake:closed"); }
catch (e) { console.log("fake-throw:" + e.code); }
dlclose(lib);
console.log("dlclose-ok:true");
// unregisterCallback must not dispatch Array.prototype.splice (species).
const lib2 = new DynamicLibrary(${JSON.stringify(crtPath)});
try {
  const cb = lib2.registerCallback({ arguments: [], return: "int32" }, () => 7);
  Array.prototype.splice = () => { throw new Error("poisoned splice"); };
  lib2.unregisterCallback(cb);
  console.log("unregister-ok:true");
} finally {
  dlclose(lib2);
}
`,
        );
        const out = runChild([script], "r2m3-poison");
        nodeAssertStrict.match(out, /dlsym-ok:true/);
        nodeAssertStrict.match(out, /fake-throw:ERR_INVALID_ARG_TYPE/);
        nodeAssertStrict.match(out, /dlclose-ok:true/);
        nodeAssertStrict.match(out, /unregister-ok:true/);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

test("R2 M1 syncBuiltinESMExports ignores poisoned Array.prototype.slice/push (subprocess)", () => {
    const root = tempRoot("r2m1");
    try {
        const script = writeFile(
            root,
            "main.mjs",
            `
import fsDefault, { readFileSync as namedReadFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
const savedSlice = Array.prototype.slice;
const savedPush = Array.prototype.push;
Array.prototype.slice = () => { throw new Error("poisoned slice"); };
Array.prototype.push = () => { throw new Error("poisoned push"); };
const original = fsDefault.readFileSync;
try {
  fsDefault.readFileSync = () => "PATCHED2";
  syncBuiltinESMExports();
  console.log("sync:" + namedReadFileSync("/nope"));
} finally {
  Array.prototype.slice = savedSlice;
  Array.prototype.push = savedPush;
  fsDefault.readFileSync = original;
  syncBuiltinESMExports();
}
`,
        );
        const out = runChild([script], "r2m1-sync");
        nodeAssertStrict.match(out, /sync:PATCHED2/);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

registerR2L1Test("R2 L1 relative local-cjs-root still authorizes native CJS loads (subprocess)", () => {
    if (!isLinux || isLite) return;
    const root = tempRoot("r2l1");
    try {
        let nativeBuilt = true;
        try {
            process.dlopen({ exports: {} }, "/nonexistent/addon.node");
            nativeBuilt = false;
        } catch (err) {
            nativeBuilt = err.code !== "ERR_NATIVE_NOT_BUILT";
        }
        if (!nativeBuilt) return;
        const addonPath = compileAddon(root);
        writeFile(
            root,
            "entry.mjs",
            `
import { createRequire } from "node:module";
const req = createRequire(import.meta.url);
console.log("hello:" + req("./addon.node").hello());
`,
        );
        const result = spawnSync(
            process.execPath,
            ["--allow-native", "--local-cjs-root", ".", pathSync.join(root, "entry.mjs")],
            { encoding: "utf8", timeout: 120000, cwd: root },
        );
        nodeAssertStrict.equal(
            result.status,
            0,
            `L1 child failed: ${result.stdout}\n${result.stderr}`,
        );
        nodeAssertStrict.match(result.stdout, /hello:hello-native/);
        void addonPath;
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
}, r2l1SkipOptions);

// ---------------------------------------------------------------------------
// R3 final polish regressions (C4 sync bypass, M2 closer shadow, SourceMap)
// ---------------------------------------------------------------------------

test("R3 C4 syncBuiltinESMExports never leaks _cache into the ESM binding (subprocess)", () => {
    const root = tempRoot("r3c4");
    try {
        writeFile(root, "lib.cjs", "module.exports = { value: 42 };\n");
        writeFile(
            root,
            "entry.mjs",
            `
import { _cache, Module, createRequire, syncBuiltinESMExports } from "node:module";
const req = createRequire(import.meta.url);
req("./lib.cjs");
console.log("esm-cache-before:" + Object.keys(_cache).length);
syncBuiltinESMExports();
console.log("esm-cache-after:" + Object.keys(_cache).length);
console.log("module-cache-keys:" + Object.keys(Module._cache).length);
console.log("module-cache-has-lib:" + Object.keys(Module._cache).some((k) => k.endsWith("lib.cjs")));
console.log("module-cache-same-req:" + (Module._cache === req.cache));
`,
        );
        const out = runChild(["--local-cjs-root", root, pathSync.join(root, "entry.mjs")], "r3c4-sync-cache");
        // The ESM named binding stays inert before and after a sync
        // from this trusted local caller.
        nodeAssertStrict.match(out, /esm-cache-before:0/);
        nodeAssertStrict.match(out, /esm-cache-after:0/);
        // Only the guarded Module._cache getter exposes the local
        // cache, and only to this trusted local caller.
        nodeAssertStrict.match(out, /module-cache-keys:[1-9]/);
        nodeAssertStrict.match(out, /module-cache-has-lib:true/);
        nodeAssertStrict.match(out, /module-cache-same-req:true/);
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

test("R3 M2 findPackageJSON observes a closer manifest created after an ancestor hit", () => {
    const root = tempRoot("r3m2rel");
    try {
        writeFile(root, "tree/package.json", '{"name":"root-pkg"}');
        writeFile(root, "tree/sub/deep/f.js", "export {};\n");
        const fileUrl = new URL(`file://${pathSync.join(root, "tree/sub/deep/f.js")}`);
        nodeAssertStrict.equal(
            findPackageJSON(fileUrl),
            pathSync.join(root, "tree/package.json"),
        );
        // A closer manifest in an intermediate directory must shadow
        // the cached ancestor hit immediately.
        writeFile(root, "tree/sub/package.json", '{"name":"sub-pkg"}');
        nodeAssertStrict.equal(
            findPackageJSON(fileUrl),
            pathSync.join(root, "tree/sub/package.json"),
        );
        writeFile(root, "tree/sub/deep/package.json", '{"name":"deep-pkg"}');
        nodeAssertStrict.equal(
            findPackageJSON(fileUrl),
            pathSync.join(root, "tree/sub/deep/package.json"),
        );
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

test("R3 M2 bare findPackageJSON observes a closer node_modules manifest after an ancestor hit", () => {
    const root = tempRoot("r3m2bare");
    try {
        writeFile(root, "tree/node_modules/pkg/package.json", '{"name":"pkg"}');
        writeFile(root, "tree/sub/deep/f.js", "export {};\n");
        const fileUrl = new URL(`file://${pathSync.join(root, "tree/sub/deep/f.js")}`);
        nodeAssertStrict.equal(
            findPackageJSON("pkg", fileUrl),
            pathSync.join(root, "tree/node_modules/pkg/package.json"),
        );
        // A closer node_modules/pkg must shadow the cached ancestor
        // hit immediately.
        writeFile(root, "tree/sub/node_modules/pkg/package.json", '{"name":"pkg"}');
        nodeAssertStrict.equal(
            findPackageJSON("pkg", fileUrl),
            pathSync.join(root, "tree/sub/node_modules/pkg/package.json"),
        );
        writeFile(root, "tree/sub/deep/node_modules/pkg/package.json", '{"name":"pkg"}');
        nodeAssertStrict.equal(
            findPackageJSON("pkg", fileUrl),
            pathSync.join(root, "tree/sub/deep/node_modules/pkg/package.json"),
        );
    } finally {
        fsSync.rmSync(root, { recursive: true, force: true });
    }
});

test("R3 SourceMap _decoded caching works across repeated findEntry/findOrigin calls", () => {
    const map = new SourceMap({
        version: 3,
        file: "x.js",
        sources: ["x.ts"],
        names: ["foo"],
        mappings: "AAAAA",
        sourceRoot: "",
    });
    const entry = {
        generatedLine: 0,
        generatedColumn: 0,
        originalSource: "x.ts",
        originalLine: 0,
        originalColumn: 0,
        name: "foo",
    };
    const origin = {
        name: "foo",
        fileName: "x.ts",
        lineNumber: 1,
        columnNumber: 1,
    };
    // First calls populate the `_decoded` cache (strict-mode writable
    // assignment); second calls read it back.
    nodeAssertStrict.deepEqual(map.findEntry(0, 0), entry);
    nodeAssertStrict.deepEqual(map.findOrigin(1, 1), origin);
    nodeAssertStrict.deepEqual(map.findEntry(0, 0), entry);
    nodeAssertStrict.deepEqual(map.findOrigin(1, 1), origin);
});
