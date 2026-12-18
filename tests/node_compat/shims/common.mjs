/**
 * Strictly ESM, zero-global-leak Node `test/common` compatibility shim for VaelJS.
 *
 * Implements Node's `test/common` helpers (`mustCall`, `mustCallAtLeast`,
 * `mustNotCall`, `mustSucceed`, `expectsError`, `platformTimeout`, `isWindows`,
 * `isLinux`, `isMacOS`, `isDumbTerminal`, `hasCrypto`, `tmpdir`, `skip`,
 * `verifyMustCalls`, `allowGlobals`, `printSkipMessage`, plus helpers used by
 * curated upstream `test/parallel/*` suites) without mutating `globalThis`.
 */

import assert from "vael:assert";
import * as childProcess from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";

const hostPlatform = os.platform();

export const isWindows = hostPlatform === "windows" || hostPlatform === "win32";
export const isLinux = hostPlatform === "linux";
export const isMacOS = hostPlatform === "darwin";
export const isIBMi = false;
export const isDumbTerminal = process.env.TERM === "dumb";
export const hasCrypto = typeof crypto.createHash === "function";
export const hasIntl = typeof Intl === "object" && Intl !== null;
export const enoughTestMem = true;
export const localhostIPv4 = "127.0.0.1";
export const localhostIPv6 = "::1";
export const PIPE = process.platform === "win32" ? "\\\\.\\pipe\\vael-node-compat" : "/tmp/vael-node-compat.sock";
export const hasIPv4 = true;
export const hasIPv6 = true;
export const isFreeBSD = hostPlatform === "freebsd";
export const isAIX = hostPlatform === "aix";
export const isSunOS = hostPlatform === "sunos";
export const escapePOSIXShell = (value) => `'${String(value).replaceAll("'", "'\\''")}'`;
export const skipIf = (condition, message) => { if (condition) skip(message); };

const mustCallChecks = [];
let hasExitHook = false;
let verifiedOnExit = false;

function noop() {}

/**
 * Scale `ms` for slower platforms/CI environments.
 *
 * @param {number} ms Base timeout in milliseconds.
 * @returns {number} Scaled timeout in milliseconds.
 */
export function platformTimeout(ms) {
    return ms;
}

/**
 * Wrap `fn` and require it to be invoked exactly `exact` times before exit.
 *
 * @template {Function} T
 * @param {T} [fn] Optional callback function.
 * @param {number} [exact=1] Exact expected invocation count.
 * @returns {T} Wrapped callback tracking invocation count.
 */
export function mustCall(fn = noop, exact = 1) {
    if (typeof fn === "number") {
        exact = fn;
        fn = noop;
    }
    if (typeof fn !== "function") {
        throw new TypeError("fn must be a function");
    }
    if (!Number.isInteger(exact) || exact < 0) {
        throw new RangeError("exact must be a non-negative integer");
    }
    const entry = {
        actual: 0,
        expected: exact,
        minimum: false,
        name: fn.name || "<anonymous>",
        stack: new Error("mustCall registered here").stack,
    };
    mustCallChecks.push(entry);

    return function wrappedMustCall(...args) {
        entry.actual++;
        return fn.apply(this, args);
    };
}

/**
 * Wrap `fn` and require it to be invoked at least `minimum` times before exit.
 *
 * @template {Function} T
 * @param {T} [fn] Optional callback function.
 * @param {number} [minimum=1] Minimum expected invocation count.
 * @returns {T} Wrapped callback tracking invocation count.
 */
export function mustCallAtLeast(fn = noop, minimum = 1) {
    if (typeof fn === "number") {
        minimum = fn;
        fn = noop;
    }
    if (typeof fn !== "function") {
        throw new TypeError("fn must be a function");
    }
    if (!Number.isInteger(minimum) || minimum < 1) {
        throw new RangeError("minimum must be a positive integer");
    }
    const entry = {
        actual: 0,
        expected: minimum,
        minimum: true,
        name: fn.name || "<anonymous>",
        stack: new Error("mustCallAtLeast registered here").stack,
    };
    mustCallChecks.push(entry);

    return function wrappedMustCallAtLeast(...args) {
        entry.actual++;
        return fn.apply(this, args);
    };
}

/**
 * Return a function that fails immediately if called.
 *
 * @param {string} [msg] Optional failure context message.
 * @returns {Function} Guard function that throws if invoked.
 */
export function mustNotCall(msg) {
    const label = msg ? `: ${msg}` : "";
    const created = new Error().stack;
    return function wrappedMustNotCall(...args) {
        const err = new assert.AssertionError(
            `function should not have been called${label} (args: ${args.length})`,
            { operator: "mustNotCall" },
        );
        if (created) {
            err.cause = created;
        }
        throw err;
    };
}

/**
 * Wrap a Node-style `(err, ...results)` callback, asserting `!err` and
 * enforcing `mustCall` invocation count `exact`.
 *
 * @param {Function} [fn] Callback invoked with `(...results)` when `err` is falsy.
 * @param {number} [exact=1] Exact expected invocation count.
 * @returns {Function} Node-style `(err, ...results)` callback.
 */
export function mustSucceed(fn = noop, exact = 1) {
    return mustCall(function wrappedMustSucceed(err, ...args) {
        if (err !== null && err !== undefined) {
            throw err;
        }
        return fn.apply(this, args);
    }, exact);
}

function matchesErrorValidator(err, validator) {
    if (validator === undefined || validator === null) {
        return err instanceof Error;
    }
    if (typeof validator === "function") {
        if (validator.prototype instanceof Error || validator === Error) {
            return err instanceof validator;
        }
        return Boolean(validator(err));
    }
    if (validator instanceof RegExp) {
        return validator.test(String(err && err.message ? err.message : err));
    }
    if (typeof validator === "object") {
        if ("code" in validator && err?.code !== validator.code) {
            return false;
        }
        if ("name" in validator && err?.name !== validator.name) {
            return false;
        }
        if ("message" in validator) {
            const msg = String(err?.message ?? "");
            if (validator.message instanceof RegExp) {
                if (!validator.message.test(msg)) return false;
            } else if (msg !== validator.message) {
                return false;
            }
        }
        return true;
    }
    return false;
}

/**
 * Create an error-listener callback (tracked by `mustCall`) validating `err`
 * against a `{ code, name, message }` descriptor, `RegExp`, constructor, or
 * predicate. If called as `expectsError(fn, validator)` with two arguments where
 * `fn` is a thunk, invokes `fn` synchronously and asserts the thrown error.
 *
 * @param {Function | RegExp | object} validator Error expectation or thunk.
 * @param {number | RegExp | object | Function} [exactOrValidator=1] Repeat count or validator when `validator` is a thunk.
 * @returns {Function | unknown} Error callback or caught error.
 */
export function expectsError(validator, exactOrValidator = 1) {
    if (
        typeof validator === "function" &&
        validator.prototype === undefined &&
        typeof exactOrValidator !== "number"
    ) {
        let caught;
        let threw = false;
        try {
            validator();
        } catch (err) {
            threw = true;
            caught = err;
        }
        assert.ok(threw, "Expected function to throw");
        assert.ok(
            matchesErrorValidator(caught, exactOrValidator),
            `Error ${caught} did not match expectation`,
        );
        return caught;
    }

    const exact = typeof exactOrValidator === "number" ? exactOrValidator : 1;
    return mustCall(function wrappedExpectsError(err) {
        assert.ok(err !== null && err !== undefined, "Expected an error argument");
        assert.ok(
            matchesErrorValidator(err, validator),
            `Unexpected error: name=${err?.name} code=${err?.code} message=${err?.message}`,
        );
    }, exact);
}

/**
 * Verify all `mustCall` / `mustCallAtLeast` expectations recorded so far.
 *
 * When `process.on('exit', ...)` is available, `runVerify` runs automatically
 * on process exit (so async callbacks scheduled after top-level execution are
 * not checked prematurely); explicit `verifyMustCalls()` calls check immediately
 * when no `exit` hook is supported or when `options.force` is `true`.
 *
 * @param {{ force?: boolean }} [options] Optional `{ force }` flag.
 * @returns {void}
 */
export function verifyMustCalls(options = {}) {
    if (hasExitHook && !options.force) {
        return;
    }
    runMustCallVerification(true);
}

function runMustCallVerification(rethrow) {
    if (verifiedOnExit) return;
    verifiedOnExit = true;

    const failures = [];
    for (const check of mustCallChecks) {
        const failed = check.minimum
            ? check.actual < check.expected
            : check.actual !== check.expected;
        if (failed) {
            const cmp = check.minimum ? `at least ${check.expected}` : `${check.expected}`;
            failures.push(
                `Mismatched ${check.name} function calls. Expected ${cmp}, actual ${check.actual}.\n${check.stack ?? ""}`,
            );
        }
    }
    if (failures.length > 0) {
        process.exitCode = 1;
        const msg = failures.join("\n");
        console.error(msg);
        if (rethrow) {
            throw new assert.AssertionError(msg, { operator: "verifyMustCalls" });
        }
    }
}

if (typeof process.on === "function") {
    hasExitHook = true;
    process.on("exit", () => {
        runMustCallVerification(false);
    });
}

/**
 * Print a structured skip marker and terminate cleanly with exit code `0`.
 *
 * @param {string} msg Human-readable skip reason.
 * @returns {never}
 */
export function skip(msg) {
    console.log(`SKIP: ${msg}`);
    process.exit(0);
}

/**
 * Print a TAP-compatible skip notice without exiting.
 *
 * @param {string} msg Human-readable skip notice.
 */
export function printSkipMessage(msg) {
    console.log(`1..0 # Skipped: ${msg}`);
}

/**
 * No-op global allowlist hook for Node `test/common` compatibility.
 * VaelJS enforces zero ambient globals, so no globals are ever mutated.
 *
 * @param {...string} _names Allowed global names.
 */
export function allowGlobals(..._names) {}

/**
 * Format Node-style `ERR_INVALID_ARG_TYPE` suffix for `input`.
 *
 * @param {unknown} input Invalid argument value.
 * @returns {string} Suffix matching Node's `invalidArgTypeHelper`.
 */
export function invalidArgTypeHelper(input) {
    if (input == null) {
        return ` Received ${input}`;
    }
    if (typeof input === "function") {
        return ` Received function ${input.name || ""}`;
    }
    if (typeof input === "bigint") {
        return ` Received type bigint (${String(input)}n)`;
    }
    if (typeof input === "object") {
        const tag = input.constructor?.name;
        if (tag) {
            return ` Received an instance of ${tag}`;
        }
    }
    if (typeof input === "string") {
        return ` Received type string ('${input}')`;
    }
    return ` Received type ${typeof input} (${String(input)})`;
}

/**
 * Yield TypedArray and DataView views sharing `buf.buffer`, matching Node's
 * `test/common/index.js` `getArrayBufferViews` helper.
 *
 * @param {Uint8Array} buf Source buffer/view.
 * @returns {ArrayBufferView[]} Array of views over the same bytes.
 */
export function getArrayBufferViews(buf) {
    const { buffer, byteOffset, byteLength } = buf;
    const out = [];
    const arrayBufferViews = [
        Int8Array,
        Uint8Array,
        Uint8ClampedArray,
        Int16Array,
        Uint16Array,
        Int32Array,
        Uint32Array,
        Float32Array,
        Float64Array,
        BigInt64Array,
        BigUint64Array,
        DataView,
    ];
    for (const type of arrayBufferViews) {
        const { BYTES_PER_ELEMENT = 1 } = type;
        if (byteLength % BYTES_PER_ELEMENT === 0) {
            out.push(new type(buffer, byteOffset, byteLength / BYTES_PER_ELEMENT));
        }
    }
    return out;
}

/**
 * Expand a buffer/view into every compatible view plus its underlying
 * `ArrayBuffer`, matching Node's `test/common/index.js` `getBufferSources`.
 *
 * @param {Uint8Array} buf Source buffer/view.
 * @returns {Array<ArrayBufferView | ArrayBuffer>} Views and the backing buffer.
 */
export function getBufferSources(buf) {
    return [...getArrayBufferViews(buf), new Uint8Array(buf).buffer];
}

/**
 * Recursively freeze `obj` to assert callers do not mutate option objects.
 *
 * @template T
 * @param {T} obj Object to freeze.
 * @returns {T} The same deeply frozen object.
 */
export function mustNotMutateObjectDeep(obj) {
    if (obj !== null && (typeof obj === "object" || typeof obj === "function")) {
        Object.freeze(obj);
        for (const key of Object.keys(obj)) {
            mustNotMutateObjectDeep(obj[key]);
        }
    }
    return obj;
}

/**
 * Compatibility stub for Node's `common.expectWarning`.
 */
export function expectWarning() {}

/**
 * Promisified child execution helper mirroring Node's `common.spawnPromisified`.
 *
 * @param {string} execPath Executable path.
 * @param {string[]} [args=[]] Argument list.
 * @param {object} [options={}] Child process options.
 * @returns {Promise<{ code: number | null, signal: string | null, stdout: string, stderr: string }>}
 */
export async function spawnPromisified(execPath, args = [], options = {}) {
    const res = childProcess.spawnSync(execPath, args, {
        encoding: "utf8",
        ...options,
    });
    return {
        code: res.status,
        signal: res.signal ?? null,
        stdout: String(res.stdout ?? ""),
        stderr: String(res.stderr ?? ""),
    };
}

/**
 * Return `true` if creating symlinks in `tmpdir` succeeds on this host.
 *
 * @returns {boolean} Whether symlinks are supported.
 */
export function canCreateSymLink() {
    if (!isWindows) return true;
    return typeof fs.symlinkSync === "function";
}

let activeTmpDir = null;

/** Base directory for shim-created temporary files, contained by the runner. */
function tempRoot() {
    return process.env.VAEL_COMPAT_TMPDIR || process.env.TMPDIR || os.tmpdir();
}

function ensureTmpDir() {
    if (activeTmpDir === null) {
        activeTmpDir = fs.mkdtempSync(path.join(tempRoot(), "vael-node-compat-"));
    } else if (!fs.existsSync(activeTmpDir)) {
        fs.mkdirSync(activeTmpDir, { recursive: true });
    }
    return activeTmpDir;
}

/**
 * Isolated per-test temporary directory helper mirroring Node's `test/common/tmpdir`.
 */
export const tmpdir = {
    get path() {
        return ensureTmpDir();
    },
    refresh() {
        if (activeTmpDir === null) {
            activeTmpDir = fs.mkdtempSync(path.join(tempRoot(), "vael-node-compat-"));
        } else {
            if (fs.existsSync(activeTmpDir)) {
                fs.rmSync(activeTmpDir, { recursive: true, force: true });
            }
            fs.mkdirSync(activeTmpDir, { recursive: true });
        }
        return activeTmpDir;
    },
    resolve(...paths) {
        return path.resolve(ensureTmpDir(), ...paths);
    },
    fileURL(...paths) {
        return pathToFileURL(path.resolve(ensureTmpDir(), ...paths));
    },
    hasEnoughSpace() {
        return true;
    },
};
