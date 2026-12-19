// The Lite runtime can be built without the `timers` feature. Its harness opts
// out by setting this flag before evaluating the probe. Every other runtime is
// expected to install the timer globals.
const timersAvailable = globalThis.__vaelNodeGlobalsTimers !== false;
const TIMER_NAMES = [
    "setTimeout",
    "clearTimeout",
    "setInterval",
    "clearInterval",
    "setImmediate",
    "clearImmediate",
];
if (!timersAvailable) {
    for (const name of TIMER_NAMES) {
        if (globalThis[name] !== undefined) {
            throw new Error(`globalThis.${name} must be undefined without timers`);
        }
    }
}
const NAMES = [
    "global",
    "process",
    "Buffer",
    "Blob",
    "atob",
    "btoa",
    ...(timersAvailable ? TIMER_NAMES : []),
    "URL",
    "URLSearchParams",
    "URLPattern",
    "TextEncoder",
    "TextDecoder",
    "crypto",
    "performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "ReadableStream",
    "ReadableStreamBYOBRequest",
    "ReadableStreamDefaultController",
    "ReadableStreamDefaultReader",
    "WritableStream",
    "WritableStreamDefaultController",
    "WritableStreamDefaultWriter",
    "TransformStream",
    "TransformStreamDefaultController",
    "ByteLengthQueuingStrategy",
    "CountQueuingStrategy",
    "DOMException",
    "Event",
    "CustomEvent",
    "EventTarget",
    "AbortSignal",
    "AbortController",
    "File",
    "FormData",
    "Headers",
    "Request",
    "Response",
    "fetch",
    "Crypto",
    "SubtleCrypto",
    "CryptoKey",
    "structuredClone",
    "WebSocket",
];

for (const name of NAMES) {
    if (globalThis[name] === undefined) {
        throw new Error(`missing globalThis.${name}`);
    }
}
if (globalThis.global !== globalThis) {
    throw new Error("globalThis.global !== globalThis");
}

const bufferNs = await import("node:buffer");
const processNs = await import("node:process");
const urlNs = await import("node:url");
const utilNs = await import("node:util");
const cryptoNs = await import("node:crypto");
const timersNs = timersAvailable ? await import("node:timers") : undefined;
const perfNs = await import("node:perf_hooks");
const webNs = await import("node:stream/web");

if (globalThis.Buffer !== bufferNs.Buffer) throw new Error("Buffer identity");
if (globalThis.Blob !== bufferNs.Blob) throw new Error("Blob identity");
if (globalThis.atob !== bufferNs.atob) throw new Error("atob identity");
if (globalThis.btoa !== bufferNs.btoa) throw new Error("btoa identity");
if (globalThis.process !== processNs.default) throw new Error("process identity");
if (globalThis.URL !== urlNs.URL) throw new Error("URL identity");
if (globalThis.URLSearchParams !== urlNs.URLSearchParams) throw new Error("URLSearchParams identity");
if (globalThis.URLPattern !== urlNs.URLPattern) throw new Error("URLPattern identity");
if (globalThis.TextEncoder !== utilNs.TextEncoder) throw new Error("TextEncoder identity");
if (globalThis.TextDecoder !== utilNs.TextDecoder) throw new Error("TextDecoder identity");
if (globalThis.crypto !== cryptoNs.webcrypto) throw new Error("crypto identity");
if (!(globalThis.crypto instanceof globalThis.Crypto)) throw new Error("crypto instanceof Crypto");
if (!(globalThis.crypto.subtle instanceof globalThis.SubtleCrypto)) throw new Error("subtle instanceof SubtleCrypto");
if (typeof globalThis.crypto.getRandomValues !== "function") throw new Error("crypto.getRandomValues");
if (typeof globalThis.crypto.randomUUID !== "function") throw new Error("crypto.randomUUID");
if (globalThis.crypto.subtle === undefined || globalThis.crypto.subtle === null) {
    throw new Error("crypto.subtle");
}
if (timersAvailable) {
    if (globalThis.setTimeout !== timersNs.setTimeout) throw new Error("setTimeout identity");
    if (globalThis.clearTimeout !== timersNs.clearTimeout) throw new Error("clearTimeout identity");
    if (globalThis.setInterval !== timersNs.setInterval) throw new Error("setInterval identity");
    if (globalThis.clearInterval !== timersNs.clearInterval) throw new Error("clearInterval identity");
    if (globalThis.setImmediate !== timersNs.setImmediate) throw new Error("setImmediate identity");
    if (globalThis.clearImmediate !== timersNs.clearImmediate) throw new Error("clearImmediate identity");
}
if (globalThis.performance !== perfNs.performance) throw new Error("performance identity");
if (globalThis.PerformanceEntry !== perfNs.PerformanceEntry) throw new Error("PerformanceEntry identity");
if (globalThis.ReadableStream !== webNs.ReadableStream) throw new Error("ReadableStream identity");
if (globalThis.ReadableStreamBYOBRequest !== webNs.ReadableStreamBYOBRequest) throw new Error("ReadableStreamBYOBRequest identity");

const enumerable = new Set([
    "global",
    "atob",
    "btoa",
    "setTimeout",
    "clearTimeout",
    "setInterval",
    "clearInterval",
    "setImmediate",
    "clearImmediate",
    "crypto",
    "performance",
    "fetch",
    "structuredClone",
]);
const accessorWithSet = new Set(["process", "Buffer", "performance"]);
const accessorGetterOnly = new Set(["crypto"]);
for (const name of NAMES) {
    const desc = Object.getOwnPropertyDescriptor(globalThis, name);
    if (desc === undefined) {
        throw new Error(`missing descriptor for ${name}`);
    }
    if (accessorWithSet.has(name) || accessorGetterOnly.has(name)) {
        if (typeof desc.get !== "function" || desc.configurable !== true || desc.writable !== undefined) {
            throw new Error(`${name} accessor descriptor`);
        }
        if (accessorWithSet.has(name) && typeof desc.set !== "function") {
            throw new Error(`${name} setter`);
        }
        if (accessorGetterOnly.has(name) && desc.set !== undefined) {
            throw new Error(`${name} must not have a setter`);
        }
    } else if (desc.writable !== true || desc.configurable !== true) {
        throw new Error(`${name} is not writable and configurable`);
    }
    if (desc.enumerable !== enumerable.has(name)) {
        throw new Error(`${name} enumerability ${desc.enumerable}`);
    }
}

let cryptoAssignThrew = false;
try {
    globalThis.crypto = 1;
} catch (err) {
    cryptoAssignThrew = err instanceof TypeError;
}
if (!cryptoAssignThrew) throw new Error("assigning crypto must throw TypeError");
if (globalThis.crypto !== cryptoNs.webcrypto) throw new Error("crypto assignment changed the value");

for (const leaked of ["installNodeGlobals", "defineGlobal", "nodeModules", "kAbortConstruct"]) {
    if (Object.prototype.hasOwnProperty.call(globalThis, leaked)) {
        throw new Error(`helper leaked: ${leaked}`);
    }
}

const bytes = new Uint8Array(8);
if (globalThis.crypto.getRandomValues(bytes) !== bytes) throw new Error("getRandomValues return");
if (!/^[0-9a-f-]{36}$/i.test(globalThis.crypto.randomUUID())) throw new Error("randomUUID");

const target = new EventTarget();
let calls = 0;
target.addEventListener("ping", () => {
    calls += 1;
}, { once: true });
if (target.dispatchEvent(new Event("ping")) !== true) throw new Error("dispatchEvent return");
target.dispatchEvent(new Event("ping"));
if (calls !== 1) throw new Error(`once failed: ${calls}`);

let handled = 0;
target.addEventListener("obj", { handleEvent() { handled += 1; } });
target.dispatchEvent(new Event("obj"));
if (handled !== 1) throw new Error("handleEvent");

const signalled = new AbortController();
let signalCalls = 0;
target.addEventListener("sig", () => {
    signalCalls += 1;
}, { signal: signalled.signal });
signalled.abort();
target.dispatchEvent(new Event("sig"));
if (signalCalls !== 0) throw new Error("signal listener was not removed");

const coerced = new Event("x", { bubbles: 1, cancelable: 1, composed: 1 });
if (coerced.bubbles !== true || coerced.cancelable !== true || coerced.composed !== true) {
    throw new Error(`EventInit ToBoolean ${coerced.bubbles}/${coerced.cancelable}/${coerced.composed}`);
}

const custom = new CustomEvent("detail", { detail: 7, cancelable: true });
if (custom.detail !== 7) throw new Error("CustomEvent detail");
if (custom.preventDefault() !== undefined) throw new Error("preventDefault return");
if (custom.defaultPrevented !== true) throw new Error("defaultPrevented");
if (custom.composedPath().length !== 0) throw new Error("composedPath before dispatch");
target.dispatchEvent(custom);
if (custom.target !== target) throw new Error("event target");
if (custom.composedPath()[0] !== target) throw new Error("composedPath");
if (custom.isTrusted !== false) throw new Error("isTrusted");

let threw = false;
try {
    target.dispatchEvent({ type: "nope" });
} catch (err) {
    threw = err instanceof TypeError;
}
if (!threw) throw new Error("dispatchEvent must reject non-Event");

const cap = new EventTarget();
let capped = false;
try {
    for (let i = 0; i < 1100; i++) {
        cap.addEventListener("e", () => {});
    }
} catch (err) {
    capped = err instanceof TypeError;
}
if (!capped) throw new Error("listener cap was not enforced");

const controller = new AbortController();
if (controller.signal.aborted) throw new Error("fresh signal aborted");
let onabort = 0;
controller.signal.onabort = () => {
    onabort += 1;
};
controller.abort();
if (!controller.signal.aborted) throw new Error("abort did not set aborted");
if (controller.signal.reason === undefined) throw new Error("missing abort reason");
if (controller.signal.reason.name !== "AbortError") throw new Error("abort reason name");
if (onabort !== 1) throw new Error("onabort was not called");
let second = 0;
controller.signal.addEventListener("abort", () => {
    second += 1;
});
controller.abort("again");
if (second !== 0) throw new Error("second abort must be a no-op");
if (controller.signal.reason.name !== "AbortError") throw new Error("reason changed");

let thrown = false;
try {
    controller.signal.throwIfAborted();
} catch (err) {
    thrown = err === controller.signal.reason;
}
if (!thrown) throw new Error("throwIfAborted");

const already = AbortSignal.abort("nope");
if (!already.aborted || already.reason !== "nope") throw new Error("AbortSignal.abort");

const pending = new AbortController();
const anySignal = AbortSignal.any([pending.signal, already]);
if (!anySignal.aborted || anySignal.reason !== "nope") throw new Error("AbortSignal.any");

if (!timersAvailable) {
    let timeoutThrew = false;
    try {
        AbortSignal.timeout(15);
    } catch (err) {
        timeoutThrew = err instanceof TypeError;
    }
    if (!timeoutThrew) throw new Error("AbortSignal.timeout must require timers");
} else {
    const timed = AbortSignal.timeout(15);
    await new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error("timeout did not abort")), 2000);
        timed.addEventListener("abort", () => {
            clearTimeout(timer);
            resolve();
        });
    });
    if (!timed.aborted || timed.reason.name !== "TimeoutError") throw new Error("AbortSignal.timeout");
}

const { addAbortListener, once } = await import("node:events");
const interop = new AbortController();
let heard = 0;
const sub = addAbortListener(interop.signal, () => {
    heard += 1;
});
interop.abort();
if (heard !== 1) throw new Error("addAbortListener");
sub[Symbol.dispose]();

const onceTarget = new EventTarget();
const pendingOnce = once(onceTarget, "ready");
onceTarget.dispatchEvent(new Event("ready"));
const onceResult = await pendingOnce;
if (!Array.isArray(onceResult) || onceResult[0].type !== "ready") {
    throw new Error("node:events once EventTarget interop");
}

const dom = new DOMException("boom", "AbortError");
if (typeof dom.message !== "string" || !dom.message.includes("boom")) {
    throw new Error("DOMException message");
}
if (dom.name !== "AbortError" || dom.code !== 20) {
    throw new Error(`DOMException name/code ${dom.name}/${dom.code}`);
}
if (DOMException.ABORT_ERR !== 20) {
    throw new Error(`DOMException.ABORT_ERR ${DOMException.ABORT_ERR}`);
}
if (new DOMException("x", "NotFoundError").code !== 8) {
    throw new Error("NotFoundError code");
}

const isolate = new EventTarget();
let firstListener = 0;
let secondListener = 0;
isolate.addEventListener("boom", () => {
    firstListener += 1;
    throw new Error("listener boom");
});
isolate.addEventListener("boom", () => {
    secondListener += 1;
});
let dispatchThrew = false;
try {
    if (isolate.dispatchEvent(new Event("boom")) !== true) {
        throw new Error("dispatchEvent return after throwing listener");
    }
} catch (_err) {
    dispatchThrew = true;
}
if (dispatchThrew) throw new Error("dispatchEvent let a listener exception escape");
if (firstListener !== 1 || secondListener !== 1) {
    throw new Error(`listener isolation ${firstListener}/${secondListener}`);
}

const abortCtl = new AbortController();
const followed = AbortSignal.any([abortCtl.signal]);
const removedTarget = new EventTarget();
let removedCalls = 0;
let abortCalls = 0;
let siblingCalls = 0;
removedTarget.addEventListener("keep", () => {
    removedCalls += 1;
}, { signal: abortCtl.signal });
abortCtl.signal.addEventListener("abort", () => {
    abortCalls += 1;
    throw new Error("abort listener boom");
});
abortCtl.signal.addEventListener("abort", () => {
    siblingCalls += 1;
});
let abortThrew = false;
try {
    abortCtl.abort();
} catch (_err) {
    abortThrew = true;
}
if (abortThrew) throw new Error("abort() threw");
if (!abortCtl.signal.aborted) throw new Error("signal not aborted");
if (!followed.aborted) throw new Error("AbortSignal.any did not abort");
if (abortCalls !== 1 || siblingCalls !== 1) {
    throw new Error(`abort listeners ${abortCalls}/${siblingCalls}`);
}
removedTarget.dispatchEvent(new Event("keep"));
if (removedCalls !== 0) throw new Error("signal listener was not removed after throwing abort");

const stopped = new AbortController();
const stoppedAny = AbortSignal.any([stopped.signal]);
const stoppedTarget = new EventTarget();
let stoppedCalls = 0;
stoppedTarget.addEventListener("gone", () => {
    stoppedCalls += 1;
}, { signal: stopped.signal });
stopped.signal.addEventListener("abort", (event) => {
    event.stopImmediatePropagation();
});
stopped.abort();
if (!stoppedAny.aborted) throw new Error("stopImmediatePropagation blocked AbortSignal.any");
stoppedTarget.dispatchEvent(new Event("gone"));
if (stoppedCalls !== 0) throw new Error("stopImmediatePropagation blocked signal removal");

const onabortCtl = new AbortController();
let onabortFnCalls = 0;
const onabortFn = () => {
    onabortFnCalls += 1;
};
onabortCtl.signal.addEventListener("abort", onabortFn);
onabortCtl.signal.onabort = onabortFn;
onabortCtl.signal.onabort = null;
onabortCtl.abort();
if (onabortFnCalls !== 1) {
    throw new Error(`onabort cleared addEventListener listener: ${onabortFnCalls}`);
}

if (typeof globalThis.Deno !== "undefined") throw new Error("Deno leaked into user code");
const argv = globalThis.Deno ? globalThis.Deno.args : process.argv;
if (!Array.isArray(argv) || typeof argv.indexOf !== "function") throw new Error("chalk argv branch");
if (argv.indexOf("--definitely-absent-flag") !== -1) throw new Error("unexpected flag");

const clonedDate = structuredClone(new Date(0));
if (!(clonedDate instanceof Date) || clonedDate.getTime() !== 0) throw new Error("structuredClone Date");
const cycle = { n: 1 };
cycle.self = cycle;
const clonedCycle = structuredClone(cycle);
if (clonedCycle.self !== clonedCycle || clonedCycle.n !== 1) throw new Error("structuredClone cycle");
const map = new Map([["a", 1]]);
const set = new Set([1n, "x"]);
const clonedMap = structuredClone(map);
const clonedSet = structuredClone(set);
if (clonedMap.get("a") !== 1 || !clonedSet.has(1n)) throw new Error("structuredClone Map/Set");
const cloneSrc = new Uint8Array([1, 2, 3]);
const clonedBytes = structuredClone(cloneSrc);
if (!(clonedBytes instanceof Uint8Array) || clonedBytes[2] !== 3 || clonedBytes === cloneSrc) {
    throw new Error("structuredClone typed array");
}
let cloneThrew = false;
try {
    structuredClone(() => {});
} catch (err) {
    cloneThrew = err instanceof DOMException && err.name === "DataCloneError" && err.code === 25;
}
if (!cloneThrew) throw new Error("structuredClone function");
const buf = new ArrayBuffer(4);
const bufView = new Uint8Array(buf);
bufView[0] = 9;
bufView[3] = 4;
if (typeof ArrayBuffer.prototype.transfer === "function") {
    const moved = structuredClone(buf, { transfer: [buf] });
    if (!(moved instanceof ArrayBuffer) || moved.byteLength !== 4) throw new Error("structuredClone transfer");
    if (buf.byteLength !== 0) throw new Error("structuredClone transfer did not detach source");
    const viewBuf = new ArrayBuffer(4);
    const srcView = new Uint8Array(viewBuf);
    srcView[0] = 9;
    srcView[3] = 4;
    const clonedView = structuredClone(srcView, { transfer: [viewBuf] });
    if (!(clonedView instanceof Uint8Array) || clonedView[0] !== 9 || clonedView[3] !== 4) {
        throw new Error("structuredClone view over transferred buffer");
    }
    if (viewBuf.byteLength !== 0) throw new Error("structuredClone view transfer did not detach source");
    if (clonedView.buffer === viewBuf || clonedView.buffer.byteLength !== 4) {
        throw new Error("structuredClone view was not rebound onto the transferred buffer");
    }
} else {
    let missingTransfer = false;
    const untouched = new ArrayBuffer(4);
    try {
        structuredClone(untouched, { transfer: [untouched] });
    } catch (err) {
        missingTransfer = err instanceof DOMException && err.name === "DataCloneError";
    }
    if (!missingTransfer || untouched.byteLength !== 4) {
        throw new Error("structuredClone copied instead of rejecting a missing transfer");
    }
}
const failBuf = new ArrayBuffer(4);
new Uint8Array(failBuf)[0] = 1;
let failCloneThrew = false;
try {
    structuredClone({ fn() {}, buf: failBuf }, { transfer: [failBuf] });
} catch (err) {
    failCloneThrew = err instanceof DOMException && err.name === "DataCloneError";
}
if (!failCloneThrew) throw new Error("structuredClone failed clone");
if (failBuf.byteLength !== 4) throw new Error("structuredClone detached buffer after a failed clone");
const protoValue = { evil: true };
const protoSrc = {};
Object.defineProperty(protoSrc, "__proto__", {
    value: protoValue,
    writable: true,
    enumerable: true,
    configurable: true,
});
protoSrc.ok = 1;
const protoClone = structuredClone(protoSrc);
if (Object.getPrototypeOf(protoClone) !== Object.prototype) {
    throw new Error("structuredClone mutated prototype via __proto__");
}
const protoDesc = Object.getOwnPropertyDescriptor(protoClone, "__proto__");
if (!protoDesc || !Object.prototype.hasOwnProperty.call(protoDesc, "value") || protoDesc.value.evil !== true) {
    throw new Error("structuredClone dropped own __proto__");
}
let dupThrew = false;
try {
    const again = new ArrayBuffer(2);
    structuredClone(again, { transfer: [again, again] });
} catch (err) {
    dupThrew = err instanceof DOMException && err.name === "DataCloneError";
}
if (!dupThrew) throw new Error("structuredClone duplicate transfer");
