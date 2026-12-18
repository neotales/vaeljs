// Bootstrap-owned promise-hook carrier. Engines evaluate this once, before any
// guest script, and pass the result only into internal factories and the native
// promise-hook callback. Intrinsics are captured here, not in lazy factories:
// guest code can replace `Object.freeze` and `queueMicrotask` before the first
// import, but not before this script. The trusted-registry WeakSet is closed
// over: guest code cannot forge membership, and nothing here is published on
// globalThis.
(() => {
    "use strict";
    const objectFreeze = Object.freeze;
    const objectCreate = Object.create;
    const bootQueueMicrotask = typeof globalThis.queueMicrotask === "function"
        ? globalThis.queueMicrotask
        : null;
    const bootResolvedPromise = Promise.resolve();
    const bootPromiseThen = Function.prototype.call.bind(Promise.prototype.then);
    const add = Function.prototype.call.bind(WeakSet.prototype.add);
    const has = Function.prototype.call.bind(WeakSet.prototype.has);
    const trusted = new WeakSet();
    // Null-prototype indexed list. Drain must not touch `Array.prototype`
    // (`push` / `slice`), which guest code can replace before `adopt`.
    let pending = objectCreate(null);
    let pendingLen = 0;
    let registry = null;

    function isTrusted(value) {
        try {
            return value !== null && typeof value === "object" && has(trusted, value) === true;
        } catch {
            return false;
        }
    }

    function enqueue(capture, restore, isActive, resolve) {
        if (typeof capture !== "function" || typeof restore !== "function") return;
        if (registry !== null && isTrusted(registry)) {
            registry.register(capture, restore, isActive, resolve);
            return;
        }
        const entry = objectCreate(null);
        entry.capture = capture;
        entry.restore = restore;
        entry.isActive = isActive;
        entry.resolve = resolve;
        pending[pendingLen] = entry;
        pendingLen += 1;
    }

    function adopt(next) {
        if (registry !== null) return isTrusted(registry) ? registry : null;
        if (next === null || typeof next !== "object" || typeof next.register !== "function") return null;
        // Freeze with the bootstrap intrinsic before the object can become
        // trusted. A guest-replaced `Object.freeze` in a lazy factory must
        // never see this registry.
        let frozen;
        try {
            frozen = objectFreeze(next);
        } catch {
            return null;
        }
        if (frozen === null || typeof frozen !== "object") return null;
        try {
            add(trusted, frozen);
        } catch {
            return null;
        }
        registry = frozen;
        const queued = pending;
        const count = pendingLen;
        pending = objectCreate(null);
        pendingLen = 0;
        for (let i = 0; i < count; i += 1) {
            const entry = queued[i];
            try {
                frozen.register(entry.capture, entry.restore, entry.isActive, entry.resolve);
            } catch {
                // A failing subscriber must not block the others.
            }
        }
        return frozen;
    }

    function get() {
        return isTrusted(registry) ? registry : null;
    }

    // Schedules `fn` with the bootstrap `queueMicrotask`, or the bootstrap
    // `Promise.prototype.then` when that global was absent at startup.
    function scheduleMicrotask(fn) {
        if (bootQueueMicrotask !== null) {
            bootQueueMicrotask(fn);
            return;
        }
        bootPromiseThen(bootResolvedPromise, fn);
    }

    return objectFreeze({
        __proto__: null,
        get,
        adopt,
        enqueue,
        isTrusted,
        freeze: objectFreeze,
        scheduleMicrotask,
    });
})()
