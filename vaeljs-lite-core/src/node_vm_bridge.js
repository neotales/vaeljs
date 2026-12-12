// Private guest-realm closure. Snapshot descriptors, not property values, so
// synchronization never invokes a sandbox getter just to enumerate/copy it.
((sandbox, limit) => {
    "use strict";
    const global = globalThis;
    const keys = Reflect.ownKeys;
    const get = Object.getOwnPropertyDescriptor;
    const define = Object.defineProperty;
    const erase = Reflect.deleteProperty;
    const apply = Reflect.apply;
    const same = Object.is;
    const has = Object.hasOwn;
    const entries = Function.call.bind(Map.prototype.entries);
    const put = Function.call.bind(Map.prototype.set);
    const lookup = Function.call.bind(Map.prototype.get);
    const contains = Function.call.bind(Map.prototype.has);
    const remove = Function.call.bind(Map.prototype.delete);
    const next = Function.call.bind(Object.getPrototypeOf(entries(new Map())).next);
    const RangeErrorCtor = RangeError;
    const TypeErrorCtor = TypeError;
    const installed = new Map();
    const baseline = new Map();
    const initial = keys(global);
    for (let i = 0; i < initial.length; i++) put(baseline, initial[i], get(global, initial[i]));

    function tooManyKeys() {
        const error = new RangeErrorCtor("Too many VM sandbox keys");
        define(error, "code", { __proto__: null, value: "ERR_OUT_OF_RANGE" });
        throw error;
    }

    function boundedKeys(object, max) {
        const own = keys(object);
        if (own.length > max) tooManyKeys();
        return own;
    }

    function mapped(desc, from, to) {
        // Null out the prototype: missing descriptor fields must not pick up
        // inherited get/set/value properties from either realm.
        return has(desc, "value") ? {
            __proto__: null, value: desc.value === from ? to : desc.value,
            writable: desc.writable, enumerable: desc.enumerable, configurable: desc.configurable,
        } : {
            __proto__: null, get: desc.get, set: desc.set,
            enumerable: desc.enumerable, configurable: desc.configurable,
        };
    }

    function equal(a, b) {
        return a === b || (a !== undefined && b !== undefined &&
            a.configurable === b.configurable && a.enumerable === b.enumerable &&
            (has(a, "value") ? has(b, "value") && same(a.value, b.value) && a.writable === b.writable
                : !has(b, "value") && a.get === b.get && a.set === b.set));
    }

    function discard(object, key) {
        if (!erase(object, key)) throw new TypeErrorCtor("Conflicting non-configurable VM property");
    }

    function install(key, source) {
        let desc = mapped(source, sandbox, global);
        if (source.configurable) {
            const data = has(source, "value");
            // Stable forwarding functions allow writes from escaped guest
            // callbacks even when they are called outside of runInContext.
            desc = {
                __proto__: null, configurable: true, enumerable: source.enumerable,
                get: data || source.get ? function () {
                    const current = get(sandbox, key);
                    if (current === undefined) return undefined;
                    const value = has(current, "value") ? current.value :
                        current.get && apply(current.get, sandbox, []);
                    return value === sandbox ? global : value;
                } : undefined,
                set: (data ? source.writable : source.set) ? function (value) {
                    if (value === global) value = sandbox;
                    const current = get(sandbox, key);
                    if (current === undefined) return;
                    if (has(current, "value")) define(sandbox, key, { __proto__: null, value });
                    else if (current.set) apply(current.set, sandbox, [value]);
                } : undefined,
            };
        }
        define(global, key, desc);
        put(installed, key, { source, guest: desc });
    }

    function before() {
        const own = boundedKeys(sandbox, limit);
        const iterator = entries(installed);
        for (let item = next(iterator); !item.done; item = next(iterator)) {
            const key = item.value[0];
            if (get(sandbox, key) !== undefined) continue;
            discard(global, key);
            if (contains(baseline, key)) define(global, key, mapped(lookup(baseline, key), global, global));
            remove(installed, key);
        }
        for (let i = 0; i < own.length; i++) {
            const key = own[i];
            const source = get(sandbox, key);
            if (source === undefined) continue;
            const existing = lookup(installed, key);
            if (existing === undefined || !equal(source, existing.source)) install(key, source);
        }
    }

    function after() {
        const own = boundedKeys(global, initial.length + limit);
        const iterator = entries(installed);
        for (let item = next(iterator); !item.done; item = next(iterator)) {
            const key = item.value[0];
            if (get(global, key) !== undefined) continue;
            discard(sandbox, key);
            remove(installed, key);
        }
        let total = 0;
        for (let i = 0; i < own.length; i++) {
            const key = own[i];
            const current = get(global, key);
            const existing = lookup(installed, key);
            if (existing === undefined && contains(baseline, key)) continue;
            if (++total > limit) tooManyKeys();
            if (existing !== undefined && equal(current, existing.guest)) continue;
            const source = mapped(current, global, sandbox);
            define(sandbox, key, source);
            put(installed, key, { source, guest: mapped(current, global, global) });
        }
        boundedKeys(sandbox, limit);
    }

    before();
    return { __proto__: null, before, after };
})
