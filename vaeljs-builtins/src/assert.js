function createVaelAssert(host) {
    "use strict";

    // `assert` is a small assertion surface inspired by Node's `assert/strict`
    // and Deno's `@std/assert`. It is an independent implementation informed by
    // the NeoLiteJS `neo:assert` module; it does not claim compatibility with
    // either and exports no aliases. In particular there is no `assertEquals`,
    // `deepEqual`, or `strictEqual`: structural equality is `equals` and
    // identity is `strictEquals`.
    //
    // `equals` is strict structural equality. Prototypes must match, own
    // enumerable string and symbol properties are compared, arrays also compare
    // length, and Dates, RegExps, Maps, Sets, ArrayBuffers, DataViews, typed
    // arrays, boxed primitives, and Errors compare their internal state as well
    // as own properties. Maps and Sets are compared without regard to iteration
    // order; functions and genuine native Promises, WeakMaps, WeakSets, and
    // WeakRefs compare by identity. `NaN` equals `NaN`, `-0` differs from `0`,
    // and cycles are handled. `strictEquals` is exactly `Object.is`: it never
    // compares two distinct objects structurally.
    //
    // `throws` and `doesNotThrow` take synchronous callbacks. A callback that
    // returns a genuine native Promise (its internal slot, not merely
    // `Promise.prototype`) is a `TypeError` that points at `rejects` or
    // `doesNotReject`, rather than a pass based on work that has not run.
    // `rejects` and `doesNotReject` return Promises and handle a synchronous
    // throw and a returned thenable, reading `then` once.
    //
    // Capture the intrinsics used by comparison, callback checks, and
    // reporting. Code in the same realm can replace these globals later; that
    // does not change whether an assertion passes or make the formatter throw.
    // This is not isolation from code that replaced them before this script ran.
    const makeTypeError = TypeError;
    const NativeArray = Array;
    const makeRegExp = RegExp;
    const makeUint8Array = Uint8Array;
    const defineProperty = Object.defineProperty;
    const freeze = Object.freeze;
    const objectKeys = Object.keys;
    const arrayIsArray = Array.isArray;
    const regexpExec = Function.prototype.call.bind(RegExp.prototype.exec);
    const stringSlice = Function.prototype.call.bind(String.prototype.slice);
    const objectIs = Object.is;
    const getOwnPropertySymbols = Object.getOwnPropertySymbols;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const getPrototypeOf = Object.getPrototypeOf;
    const objectToString = Function.prototype.call.bind(Object.prototype.toString);
    const NativeAggregateError =
        typeof AggregateError === "function" ? AggregateError : null;
    const propertyIsEnumerable = Object.prototype.propertyIsEnumerable;
    const hasOwnProperty = Object.prototype.hasOwnProperty;
    const stringify = JSON.stringify;
    const mathMin = Math.min;
    const arrayJoin = Function.prototype.call.bind(Array.prototype.join);
    const arrayBufferIsView = ArrayBuffer.isView;
    const NativeMap = Map;
    const NativeSet = Set;
    const NativeDate = Date;
    const NativeRegExp = RegExp;
    const NativeError = Error;
    const NativeBoolean = Boolean;
    const NativeNumber = Number;
    const NativeString = String;
    const NativeBigInt = typeof BigInt === "function" ? BigInt : null;
    const NativeSymbol = Symbol;
    const NativeArrayBuffer = ArrayBuffer;
    const NativeSharedArrayBuffer =
        typeof SharedArrayBuffer === "function" ? SharedArrayBuffer : null;
    const NativePromise = Promise;
    const NativeWeakMap = WeakMap;
    const NativeWeakSet = WeakSet;
    const NativeWeakRef = typeof WeakRef === "function" ? WeakRef : null;
    const NativeDataView = typeof DataView === "function" ? DataView : null;
    const weakMapHas = NativeWeakMap.prototype.has;
    const weakSetHas = NativeWeakSet.prototype.has;
    const weakRefDeref = NativeWeakRef ? NativeWeakRef.prototype.deref : null;

    if (
        !host ||
        typeof host.isNativePromise !== "function" ||
        typeof host.observePromise !== "function"
    ) {
        throw new makeTypeError(
            "vael:assert host requires isNativePromise and observePromise hooks",
        );
    }

    // `Function.prototype.call` is captured once so a later replacement cannot
    // change an equality result or make a guard call the wrong function.
    const uncurry = Function.prototype.call.bind(Function.prototype.call);
    const arraySort = Function.prototype.call.bind(Array.prototype.sort);
    const functionHasInstance = Function.prototype[Symbol.hasInstance];

    const dateGetTime = NativeDate.prototype.getTime;
    const dateToISOString = NativeDate.prototype.toISOString;
    const regexpSource = getOwnPropertyDescriptor(NativeRegExp.prototype, "source").get;
    function regexpSlotGetter(name) {
        const descriptor = getOwnPropertyDescriptor(NativeRegExp.prototype, name);
        return descriptor !== undefined && typeof descriptor.get === "function"
            ? descriptor.get
            : null;
    }
    const regexpHasIndices = regexpSlotGetter("hasIndices");
    const regexpGlobal = regexpSlotGetter("global");
    const regexpIgnoreCase = regexpSlotGetter("ignoreCase");
    const regexpMultiline = regexpSlotGetter("multiline");
    const regexpDotAll = regexpSlotGetter("dotAll");
    const regexpUnicode = regexpSlotGetter("unicode");
    const regexpUnicodeSets = regexpSlotGetter("unicodeSets");
    const regexpSticky = regexpSlotGetter("sticky");
    function readRegExpFlags(value) {
        let flags = "";
        if (regexpHasIndices !== null && uncurry(regexpHasIndices, value)) flags += "d";
        if (regexpGlobal !== null && uncurry(regexpGlobal, value)) flags += "g";
        if (regexpIgnoreCase !== null && uncurry(regexpIgnoreCase, value)) flags += "i";
        if (regexpMultiline !== null && uncurry(regexpMultiline, value)) flags += "m";
        if (regexpDotAll !== null && uncurry(regexpDotAll, value)) flags += "s";
        if (regexpUnicode !== null && uncurry(regexpUnicode, value)) flags += "u";
        if (regexpUnicodeSets !== null && uncurry(regexpUnicodeSets, value)) flags += "v";
        if (regexpSticky !== null && uncurry(regexpSticky, value)) flags += "y";
        return flags;
    }
    const mapSize = getOwnPropertyDescriptor(NativeMap.prototype, "size").get;
    const mapForEach = NativeMap.prototype.forEach;
    const mapEntries = NativeMap.prototype.entries;
    const mapIteratorNext = getPrototypeOf(new NativeMap().entries()).next;
    const mapDelete = NativeMap.prototype.delete;
    const setSize = getOwnPropertyDescriptor(NativeSet.prototype, "size").get;
    const setForEach = NativeSet.prototype.forEach;
    const setValues = NativeSet.prototype.values;
    const setIteratorNext = getPrototypeOf(new NativeSet().values()).next;
    const setDelete = NativeSet.prototype.delete;
    const setPrototypeHas = NativeSet.prototype.has;
    const setPrototypeAdd = NativeSet.prototype.add;
    const booleanValueOf = NativeBoolean.prototype.valueOf;
    const numberValueOf = NativeNumber.prototype.valueOf;
    const stringValueOf = NativeString.prototype.valueOf;
    const bigintValueOf = NativeBigInt ? NativeBigInt.prototype.valueOf : null;
    const symbolValueOf = NativeSymbol.prototype.valueOf;
    const arrayBufferByteLength = getOwnPropertyDescriptor(
        NativeArrayBuffer.prototype,
        "byteLength",
    ).get;
    const sharedArrayBufferByteLength = NativeSharedArrayBuffer
        ? getOwnPropertyDescriptor(NativeSharedArrayBuffer.prototype, "byteLength").get
        : null;
    const dataViewBuffer = NativeDataView
        ? getOwnPropertyDescriptor(NativeDataView.prototype, "buffer").get
        : null;
    const dataViewByteOffset = NativeDataView
        ? getOwnPropertyDescriptor(NativeDataView.prototype, "byteOffset").get
        : null;
    const dataViewByteLength = NativeDataView
        ? getOwnPropertyDescriptor(NativeDataView.prototype, "byteLength").get
        : null;
    const TypedArrayPrototype = getPrototypeOf(makeUint8Array.prototype);
    const typedArrayTag = getOwnPropertyDescriptor(
        TypedArrayPrototype,
        NativeSymbol.toStringTag,
    ).get;
    const typedArrayLength = getOwnPropertyDescriptor(TypedArrayPrototype, "length").get;

    // Engine-backed checks look at the internal Promise slot. They do not read
    // `then`, consult a Symbol.hasInstance, or run a proxy trap, so an object
    // that merely inherits from Promise.prototype is not a Promise.
    const coreIsPromise = host.isNativePromise;
    const observePromiseOp = host.observePromise;
    // Status and sentinel values are symbols. They are primitives, so native
    // Promise resolution never reads an inherited `Object.prototype.then` from
    // one, and they are never exposed to caller code.
    const NOT_THENABLE = NativeSymbol("assert.not-thenable");
    const OBSERVE_PENDING = NativeSymbol("assert.pending");
    const OBSERVE_FULFILLED = NativeSymbol("assert.fulfilled");
    const OBSERVE_REJECTED = NativeSymbol("assert.rejected");
    const OBSERVE_FAILED = NativeSymbol("assert.inspection-failed");
    const captureStackTrace = NativeError.captureStackTrace;

    const MAX_TEXT = 400;
    const MAX_ITEMS = 50;
    const MAX_DEPTH = 8;
    const MAX_NAME = 64;
    const MAX_COMPARE_DEPTH = 200;
    const MAX_FORMAT_CHARS = 16384;
    const MAX_FORMAT_NODES = 2048;
    const MAX_MESSAGE = 32768;
    const INDEX_KEY = /^(0|[1-9][0-9]*)$/;
    const IDENTIFIER_KEY = /^[A-Za-z_$][A-Za-z0-9_$]*$/;

    // Create an own public field with the attributes plain assignment would
    // give it. An inherited setter for the field name must not run, and the
    // descriptor must not inherit Object.prototype.get or .set.
    function defineField(object, key, value) {
        defineProperty(object, key, {
            __proto__: null,
            value,
            enumerable: true,
            configurable: true,
            writable: true,
        });
    }

    // Create own index properties rather than assigning through an inherited
    // setter on Array.prototype.
    function defineIndex(array, index, value) {
        defineField(array, index, value);
    }

    function append(array, value) {
        defineIndex(array, array.length, value);
    }

    function contains(array, value) {
        for (let index = 0; index < array.length; index += 1) {
            if (array[index] === value) return true;
        }
        return false;
    }

    function safeHas(obj, key) {
        try {
            return key in obj;
        } catch {
            return false;
        }
    }

    let errorModule = null;
    try {
        const vael =
            typeof globalThis === "object" && globalThis !== null
                ? globalThis.Vael
                : undefined;
        if (vael && typeof vael.getBuiltInModule === "function") {
            errorModule = vael.getBuiltInModule("vael:error");
        }
    } catch {
        errorModule = null;
    }
    const TaggedErrorFactory =
        errorModule && typeof errorModule.TaggedError === "function"
            ? errorModule.TaggedError
            : null;
    const AssertionErrorBase =
        TaggedErrorFactory !== null
            ? TaggedErrorFactory("AssertionError", { code: "VAEL_ASSERT" })
            : NativeError;

    /**
     * Thrown when an assertion fails.
     *
     * Accepts both `new AssertionError(message, options)` and Node-style
     * `new AssertionError({ message, operator, actual, expected })`.
     */
    class AssertionError extends AssertionErrorBase {
        constructor(message, options) {
            if (
                isObjectLike(message) &&
                options === undefined &&
                (safeHas(message, "operator") ||
                    safeHas(message, "actual") ||
                    safeHas(message, "expected") ||
                    safeHas(message, "message"))
            ) {
                options = message;
                let msg = undefined;
                try {
                    if (typeof options.message === "string") msg = options.message;
                } catch {
                    msg = undefined;
                }
                message = msg;
            }
            const details =
                options !== null && typeof options === "object" ? options : {};
            const rawOperator = safeHas(details, "operator")
                ? details.operator
                : undefined;
            const operator =
                rawOperator === undefined ? "assert" : NativeString(rawOperator);
            const hasActual = safeHas(details, "actual");
            const hasExpected = safeHas(details, "expected");
            const msg = message === undefined ? "" : NativeString(message);
            if (TaggedErrorFactory !== null) {
                const props = {
                    __proto__: null,
                    message: msg,
                    code: "VAEL_ASSERT",
                    operator,
                };
                if (hasActual) props.actual = details.actual;
                if (hasExpected) props.expected = details.expected;
                super(props);
            } else {
                super(message);
                // Own data properties: an inherited setter for a field name must
                // not replace this error or drop its code. The code is
                // vaeljs-specific; it is not Node's `ERR_ASSERTION`.
                defineField(this, "name", "AssertionError");
                defineField(this, "code", "VAEL_ASSERT");
                defineField(this, "operator", operator);
                if (hasActual) defineField(this, "actual", details.actual);
                if (hasExpected) defineField(this, "expected", details.expected);
                if (typeof captureStackTrace === "function") {
                    captureStackTrace(this, AssertionError);
                }
            }
        }
    }
    freeze(AssertionError.prototype);

    function checkMessage(message) {
        if (message !== undefined && typeof message !== "string") {
            throw new makeTypeError("message must be a string");
        }
    }

    function checkArity(args, name, minimum, maximum) {
        if (args.length < minimum || args.length > maximum) {
            const expected =
                minimum === maximum ? NativeString(minimum) : `${minimum} to ${maximum}`;
            throw new makeTypeError(
                `${name} expects ${expected} argument${maximum === 1 ? "" : "s"}, got ${args.length}`,
            );
        }
    }

    function checkCallback(callback) {
        if (typeof callback !== "function") {
            throw new makeTypeError("callback must be a function");
        }
    }

    function isObjectLike(value) {
        return value !== null && (typeof value === "object" || typeof value === "function");
    }

    // OrdinaryHasInstance, called directly so a caller's own Symbol.hasInstance
    // hook cannot turn a wrong error class into a pass.
    function hasBrand(value, constructor) {
        try {
            return uncurry(functionHasInstance, constructor, value);
        } catch {
            return false;
        }
    }

    // A genuine native Promise check backed by the engine's internal slot. It
    // does not read a property, consult the prototype chain, or run a proxy
    // trap, so `Object.create(Promise.prototype)` is not a Promise.
    function isNativePromise(value) {
        return coreIsPromise(value);
    }

    /**
     * Observe a genuine native Promise without trusting its `then`.
     *
     * The host's internal Promise observation attaches the handlers without
     * reading an own or inherited `then` and without creating a derived promise
     * through `Symbol.species`. If the host declines the observation, the
     * result is `OBSERVE_FAILED` instead of a fulfillment or rejection. The
     * wrapper promise always resolves with `undefined`; it never resolves with
     * an object that a polluted `Object.prototype.then` could assimilate.
     */
    function observePromise(promise) {
        const observation = {
            status: OBSERVE_PENDING,
            value: undefined,
            error: undefined,
        };
        observation.promise = new NativePromise(function (resolve) {
            try {
                observePromiseOp(
                    promise,
                    function (value) {
                        observation.status = OBSERVE_FULFILLED;
                        observation.value = value;
                        resolve(undefined);
                    },
                    function (reason) {
                        observation.status = OBSERVE_REJECTED;
                        observation.value = reason;
                        resolve(undefined);
                    },
                );
            } catch (error) {
                observation.status = OBSERVE_FAILED;
                observation.error = error;
                resolve(undefined);
            }
        });
        return observation;
    }

    /**
     * Assimilate a non-native thenable by reading `then` exactly once.
     *
     * Native `resolve`/`reject` are passed to `then`, so nested thenables and
     * rejection handling follow ordinary Promise resolution. A plain value
     * resolves with the non-thenable `NOT_THENABLE` symbol, which cannot pick
     * up an inherited `Object.prototype.then`.
     */
    function assimilateThenable(value) {
        return new NativePromise(function (resolve, reject) {
            if (!isObjectLike(value)) {
                resolve(NOT_THENABLE);
                return;
            }
            let then;
            try {
                then = value.then;
            } catch (error) {
                reject(error);
                return;
            }
            if (typeof then !== "function") {
                resolve(NOT_THENABLE);
                return;
            }
            try {
                uncurry(then, value, resolve, reject);
            } catch (error) {
                reject(error);
            }
        });
    }

    // Consume a native Promise that a synchronous assertion is refusing, so a
    // later rejection is reported as handled rather than as a second failure.
    // The same host-backed observer avoids a user `then` and `Symbol.species`.
    function settlePromise(promise) {
        try {
            observePromiseOp(promise, function () {}, function () {});
        } catch {
            // The TypeError from the synchronous guard is still the useful
            // result if the host declines the observation.
        }
    }

    function capMessage(text) {
        const value = NativeString(text);
        if (value.length <= MAX_MESSAGE) return value;
        return (
            stringSlice(value, 0, MAX_MESSAGE) +
            `... (${value.length - MAX_MESSAGE} more characters)`
        );
    }

    function withMessage(message, detail) {
        return message === undefined
            ? capMessage(detail)
            : capMessage(`${message}: ${detail}`);
    }

    function truncate(text) {
        const value = NativeString(text);
        if (value.length <= MAX_TEXT) return value;
        return (
            stringSlice(value, 0, MAX_TEXT) +
            `... (${value.length - MAX_TEXT} more characters)`
        );
    }

    function quote(text) {
        return stringify(truncate(text));
    }

    function formatKey(key, symbolIds) {
        if (typeof key === "symbol") {
            const description = NativeString(key);
            if (symbolIds !== undefined) {
                let id = mapGet(symbolIds, key);
                if (id === undefined) {
                    id = uncurry(mapSize, symbolIds) + 1;
                    mapSet(symbolIds, key, id);
                }
                return `[${description}#${id}]`;
            }
            return `[${description}]`;
        }
        if (regexpExec(INDEX_KEY, key) !== null) return `[${key}]`;
        return regexpExec(IDENTIFIER_KEY, key) !== null ? `.${key}` : `[${quote(key)}]`;
    }

    /** Own enumerable string and symbol keys, in property order. */
    function ownKeys(value) {
        const keys = objectKeys(value);
        const symbols = getOwnPropertySymbols(value);
        for (let index = 0; index < symbols.length; index += 1) {
            if (uncurry(propertyIsEnumerable, value, symbols[index])) {
                append(keys, symbols[index]);
            }
        }
        return keys;
    }

    function constructorName(value) {
        const prototype = getPrototypeOf(value);
        if (prototype === null) return "null-prototype";
        let constructor;
        try {
            constructor = prototype.constructor;
        } catch {
            return "";
        }
        const name = constructor && typeof constructor.name === "string" ? constructor.name : "";
        if (name === "Object" || name.length === 0) return "";
        return name.length <= MAX_NAME ? name : `${stringSlice(name, 0, MAX_NAME)}...`;
    }

    function safeMessage(error) {
        try {
            if (error && typeof error.message === "string") return error.message;
            return NativeString(error);
        } catch {
            return "unprintable error";
        }
    }

    const brandDummy = {};
    function tryBrand1(method, value) {
        try {
            uncurry(method, value);
            return true;
        } catch {
            return false;
        }
    }
    function tryBrand2(method, value) {
        try {
            uncurry(method, value, brandDummy);
            return true;
        } catch {
            return false;
        }
    }
    function isDateBrand(value) {
        return tryBrand1(dateGetTime, value);
    }
    function isRegExpBrand(value) {
        return tryBrand1(regexpSource, value);
    }
    function isMapBrand(value) {
        return tryBrand1(mapSize, value);
    }
    function isSetBrand(value) {
        return tryBrand1(setSize, value);
    }
    function isArrayBufferBrand(value) {
        return tryBrand1(arrayBufferByteLength, value);
    }
    function isSharedArrayBufferBrand(value) {
        return (
            sharedArrayBufferByteLength !== null &&
            tryBrand1(sharedArrayBufferByteLength, value)
        );
    }
    function isDataViewBrand(value) {
        return dataViewByteLength !== null && tryBrand1(dataViewByteLength, value);
    }
    function isBoxedBooleanBrand(value) {
        return tryBrand1(booleanValueOf, value);
    }
    function isBoxedNumberBrand(value) {
        return tryBrand1(numberValueOf, value);
    }
    function isBoxedStringBrand(value) {
        return tryBrand1(stringValueOf, value);
    }
    function isBoxedBigIntBrand(value) {
        return bigintValueOf !== null && tryBrand1(bigintValueOf, value);
    }
    function isBoxedSymbolBrand(value) {
        return tryBrand1(symbolValueOf, value);
    }
    function isErrorBrand(value) {
        try {
            return objectToString(value) === "[object Error]";
        } catch {
            return false;
        }
    }
    function isWeakMapBrand(value) {
        return tryBrand2(weakMapHas, value);
    }
    function isWeakSetBrand(value) {
        return tryBrand2(weakSetHas, value);
    }
    function isWeakRefBrand(value) {
        return weakRefDeref !== null && tryBrand1(weakRefDeref, value);
    }

    function makeReadRecord(kind, value, own) {
        return { __proto__: null, kind, value, own };
    }

    function normalizeReadKey(key) {
        return typeof key === "symbol" ? key : NativeString(key);
    }

    function storeReadRecord(reads, obj, key, record) {
        if (reads === undefined || !isObjectLike(obj)) return;
        const cacheKey = normalizeReadKey(key);
        let perObject = weakenMapGet(reads, obj);
        if (perObject === undefined) {
            perObject = new NativeMap();
            weakenMapSet(reads, obj, perObject);
        }
        mapSet(perObject, cacheKey, record);
    }

    function readOwnRecord(reads, obj, key) {
        const cacheKey = normalizeReadKey(key);
        if (!isObjectLike(obj)) {
            return makeReadRecord("missing", undefined, false);
        }
        let perObject;
        if (reads !== undefined) {
            perObject = weakenMapGet(reads, obj);
            if (perObject !== undefined && mapHas(perObject, cacheKey)) {
                const cached = mapGet(perObject, cacheKey);
                if (cached.own) return cached;
                return makeReadRecord("missing", undefined, false);
            }
        }
        let record;
        try {
            if (!uncurry(hasOwnProperty, obj, cacheKey)) {
                record = makeReadRecord("missing", undefined, false);
            } else {
                record = makeReadRecord("value", obj[cacheKey], true);
            }
        } catch (error) {
            record = makeReadRecord("threw", error, true);
        }
        storeReadRecord(reads, obj, cacheKey, record);
        return record;
    }

    function readPropertyRecord(reads, obj, key) {
        const cacheKey = normalizeReadKey(key);
        let perObject;
        if (reads !== undefined && isObjectLike(obj)) {
            perObject = weakenMapGet(reads, obj);
            if (perObject !== undefined && mapHas(perObject, cacheKey)) {
                const cached = mapGet(perObject, cacheKey);
                if (cached.kind !== "missing") return cached;
            }
        }
        let own = false;
        if (isObjectLike(obj)) {
            try {
                own = uncurry(hasOwnProperty, obj, cacheKey);
            } catch {
                own = false;
            }
        }
        let record;
        try {
            record = makeReadRecord("value", obj[cacheKey], own);
        } catch (error) {
            record = makeReadRecord("threw", error, own);
        }
        storeReadRecord(reads, obj, cacheKey, record);
        return record;
    }

    function readPropertyValue(reads, obj, key) {
        const record = readPropertyRecord(reads, obj, key);
        if (record.kind === "threw") throw record.value;
        return record.value;
    }

    function extraOwnPropsSuffix(value, childDepth, seen) {
        let keys;
        try {
            keys = ownKeys(value);
        } catch {
            return "";
        }
        const budget = seen !== undefined ? seen.budget : undefined;
        const reads = budget !== undefined ? budget.reads : undefined;
        const extras = [];
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            if (typeof key === "string" && regexpExec(INDEX_KEY, key) !== null) continue;
            let text;
            try {
                const record = readOwnRecord(reads, value, key);
                if (record.kind === "threw") throw record.value;
                const child = record.kind === "value" ? record.value : undefined;
                text = `${formatKey(key)}: ${formatValue(child, childDepth, seen)}`;
            } catch (error) {
                text = `${formatKey(key)}: [threw ${truncate(safeMessage(error))}]`;
            }
            append(extras, text);
            if (extras.length >= 10) break;
        }
        if (extras.length === 0) return "";
        return ` { ${arrayJoin(extras, ", ")} }`;
    }

    function formatObject(value, depth, seen) {
        const budget = seen !== undefined ? seen.budget : undefined;
        const reads = budget !== undefined ? budget.reads : undefined;
        const symbolIds =
            budget !== undefined
                ? (budget.symbolIds ||
                  (budget.symbolIds = new NativeMap()))
                : undefined;
        if (arrayIsArray(value)) {
            const parts = [];
            const length = mathMin(value.length, MAX_ITEMS);
            for (let index = 0; index < length; index += 1) {
                if (!uncurry(hasOwnProperty, value, index)) {
                    append(parts, "<empty>");
                } else {
                    const record = readOwnRecord(reads, value, index);
                    if (record.kind === "threw") throw record.value;
                    const child = record.kind === "value" ? record.value : undefined;
                    append(parts, formatValue(child, depth + 1, seen));
                }
            }
            if (value.length > MAX_ITEMS) {
                append(parts, `... (${value.length - MAX_ITEMS} more items)`);
            }
            return `[${arrayJoin(parts, ", ")}]${extraOwnPropsSuffix(value, depth + 1, seen)}`;
        }

        if (isDateBrand(value)) {
            const time = uncurry(dateGetTime, value);
            return time === time ? `Date(${uncurry(dateToISOString, value)})` : "Invalid Date";
        }
        if (isRegExpBrand(value)) {
            return `/${uncurry(regexpSource, value)}/${readRegExpFlags(value)}`;
        }
        if (isMapBrand(value)) {
            const parts = [];
            let count = 0;
            const iterator = uncurry(mapEntries, value);
            while (count < MAX_ITEMS) {
                const step = uncurry(mapIteratorNext, iterator);
                if (!step || step.done) break;
                const entry = step.value;
                count += 1;
                append(
                    parts,
                    `${formatValue(entry[0], depth + 1, seen)} => ${formatValue(
                        entry[1],
                        depth + 1,
                        seen,
                    )}`,
                );
            }
            const size = uncurry(mapSize, value);
            if (size > MAX_ITEMS) append(parts, `... (${size - MAX_ITEMS} more items)`);
            return `Map(${size}) {${parts.length ? ` ${arrayJoin(parts, ", ")} ` : ""}}`;
        }
        if (isSetBrand(value)) {
            const parts = [];
            let count = 0;
            const iterator = uncurry(setValues, value);
            while (count < MAX_ITEMS) {
                const step = uncurry(setIteratorNext, iterator);
                if (!step || step.done) break;
                count += 1;
                append(parts, formatValue(step.value, depth + 1, seen));
            }
            const size = uncurry(setSize, value);
            if (size > MAX_ITEMS) append(parts, `... (${size - MAX_ITEMS} more items)`);
            return `Set(${size}) {${parts.length ? ` ${arrayJoin(parts, ", ")} ` : ""}}`;
        }
        if (isArrayBufferBrand(value)) {
            return `ArrayBuffer(${uncurry(arrayBufferByteLength, value)})`;
        }
        if (isSharedArrayBufferBrand(value)) {
            return `SharedArrayBuffer(${uncurry(sharedArrayBufferByteLength, value)})`;
        }
        if (isDataViewBrand(value)) {
            return `DataView(${uncurry(dataViewByteLength, value)})`;
        }
        if (arrayBufferIsView(value)) {
            const tag = uncurry(typedArrayTag, value);
            const length = uncurry(typedArrayLength, value);
            const parts = [];
            const count = mathMin(length, MAX_ITEMS);
            for (let index = 0; index < count; index += 1) {
                append(parts, formatValue(value[index], depth + 1, seen));
            }
            if (length > MAX_ITEMS) append(parts, `... (${length - MAX_ITEMS} more items)`);
            return `${tag}(${length}) [${arrayJoin(parts, ", ")}]${extraOwnPropsSuffix(value, depth + 1, seen)}`;
        }
        if (isErrorBrand(value)) {
            let name = "Error";
            let message = "<message unreadable>";
            try {
                const record = readPropertyRecord(reads, value, "name");
                if (record.kind === "threw") throw record.value;
                if (typeof record.value === "string" && record.value) name = record.value;
            } catch {
                // Keep the fallback name.
            }
            try {
                const record = readPropertyRecord(reads, value, "message");
                if (record.kind === "threw") throw record.value;
                message = truncate(record.value);
            } catch {
                // Keep the fallback message.
            }
            return `${name}: ${message}`;
        }
        if (isBoxedBooleanBrand(value)) {
            return `[Boolean: ${formatValue(uncurry(booleanValueOf, value), depth + 1, seen)}]`;
        }
        if (isBoxedNumberBrand(value)) {
            return `[Number: ${formatValue(uncurry(numberValueOf, value), depth + 1, seen)}]`;
        }
        if (isBoxedStringBrand(value)) {
            return `[String: ${formatValue(uncurry(stringValueOf, value), depth + 1, seen)}]`;
        }
        if (isBoxedBigIntBrand(value)) {
            return `[BigInt: ${formatValue(uncurry(bigintValueOf, value), depth + 1, seen)}]`;
        }
        if (isBoxedSymbolBrand(value)) {
            return `[Symbol: ${formatValue(uncurry(symbolValueOf, value), depth + 1, seen)}]`;
        }
        if (isNativePromise(value)) return "Promise { <state unknown> }";
        if (isWeakMapBrand(value)) return "WeakMap { <items unknown> }";
        if (isWeakSetBrand(value)) return "WeakSet { <items unknown> }";
        if (isWeakRefBrand(value)) return "WeakRef { <target unknown> }";

        const name = constructorName(value);
        const keys = ownKeys(value);
        const parts = [];
        for (let index = 0; index < keys.length && index < MAX_ITEMS; index += 1) {
            const key = keys[index];
            let text;
            try {
                const record = readOwnRecord(reads, value, key);
                if (record.kind === "threw") throw record.value;
                const child = record.kind === "value" ? record.value : undefined;
                text = `${formatKey(key, symbolIds)}: ${formatValue(child, depth + 1, seen)}`;
            } catch (error) {
                text = `${formatKey(key, symbolIds)}: [threw ${truncate(safeMessage(error))}]`;
            }
            append(parts, text);
        }
        if (keys.length > MAX_ITEMS) {
            append(parts, `... (${keys.length - MAX_ITEMS} more properties)`);
        }
        return `${name ? `${name} ` : ""}{${parts.length ? ` ${arrayJoin(parts, ", ")} ` : ""}}`;
    }

    /**
     * Best-effort value formatting for assertion messages. Getters are invoked,
     * cycles print as `[Circular]`, and output is truncated by depth, item
     * count, and total text length. This never throws: a hostile accessor or a
     * mutated prototype yields a fallback string, so the assertion still
     * reports its failure.
     */
    function formatValue(value, depth, seen) {
        const path = seen || [];
        if (path.budget === undefined) {
            path.budget = {
                __proto__: null,
                nodes: 0,
                chars: 0,
                reads: path.reads,
            };
        }
        const budget = path.budget;
        if (budget.nodes >= MAX_FORMAT_NODES || budget.chars >= MAX_FORMAT_CHARS) {
            return "…";
        }
        budget.nodes += 1;
        try {
            let result = formatValueUnsafe(value, depth, path);
            if (typeof result !== "string") result = NativeString(result);
            const level = depth || 0;
            if (budget.chars >= MAX_FORMAT_CHARS) {
                if (level === 0) {
                    return stringSlice(result, 0, MAX_FORMAT_CHARS) + "…";
                }
                return "…";
            }
            const remaining = MAX_FORMAT_CHARS - budget.chars;
            if (result.length > remaining) {
                budget.chars = MAX_FORMAT_CHARS;
                return stringSlice(result, 0, remaining) + "…";
            }
            budget.chars += result.length;
            return result;
        } catch {
            return "[unprintable value]";
        }
    }

    function formatValueUnsafe(value, depth, seen) {
        const level = depth || 0;
        const path = seen || [];
        if (value === null) return "null";
        const kind = typeof value;
        if (kind === "string") return quote(value);
        if (kind === "number") return objectIs(value, -0) ? "-0" : NativeString(value);
        if (kind === "bigint") return `${NativeString(value)}n`;
        if (kind === "boolean" || kind === "undefined") return NativeString(value);
        if (kind === "symbol") return NativeString(value);
        if (kind === "function") {
            let name;
            try {
                name = value.name;
            } catch {
                name = "";
            }
            return typeof name === "string" && name
                ? `[Function: ${truncate(name)}]`
                : "[Function (anonymous)]";
        }
        if (contains(path, value)) return "[Circular]";
        if (level >= MAX_DEPTH) return arrayIsArray(value) ? "[Array]" : "[Object]";
        append(path, value);
        try {
            return formatObject(value, level, path);
        } catch (error) {
            return `[uninspectable: ${truncate(safeMessage(error))}]`;
        } finally {
            path.length -= 1;
        }
    }

    function mismatch(path, reason, actual, expected) {
        return { path, reason, actual, expected };
    }

    function markPair(seen, actual, expected) {
        let entry = weakenMapGet(seen.map, actual);
        if (entry === undefined) {
            const set = new NativeSet();
            setAdd(set, expected);
            weakenMapSet(seen.map, actual, set);
            append(seen.log, actual);
            append(seen.log, expected);
            return false;
        }
        if (setHas(entry, expected)) return true;
        setAdd(entry, expected);
        append(seen.log, actual);
        append(seen.log, expected);
        return false;
    }

    const mapGet = Function.prototype.call.bind(NativeMap.prototype.get);
    const mapSet = Function.prototype.call.bind(NativeMap.prototype.set);
    const mapHas = Function.prototype.call.bind(NativeMap.prototype.has);
    const setAdd = Function.prototype.call.bind(NativeSet.prototype.add);
    const setHas = Function.prototype.call.bind(NativeSet.prototype.has);
    const weakenMapGet = Function.prototype.call.bind(NativeWeakMap.prototype.get);
    const weakenMapSet = Function.prototype.call.bind(NativeWeakMap.prototype.set);
    const weakenMapDelete = Function.prototype.call.bind(NativeWeakMap.prototype.delete);

    function rollback(seen, mark) {
        while (seen.log.length > mark) {
            const expected = seen.log[seen.log.length - 1];
            const actual = seen.log[seen.log.length - 2];
            seen.log.length -= 2;
            const entry = weakenMapGet(seen.map, actual);
            if (entry !== undefined) {
                uncurry(setDelete, entry, expected);
                if (uncurry(setSize, entry) === 0) {
                    weakenMapDelete(seen.map, actual);
                }
            }
        }
    }

    const DEPTH_LIMIT_REASON = "values are nested too deeply to compare";

    function isDepthMismatch(diff) {
        return diff !== null && diff.reason === DEPTH_LIMIT_REASON;
    }

    function kindOf(value) {
        if (arrayIsArray(value)) return "array";
        if (arrayBufferIsView(value)) {
            return isDataViewBrand(value) ? "dataview" : "typedarray";
        }
        if (isDateBrand(value)) return "date";
        if (isRegExpBrand(value)) return "regexp";
        if (isMapBrand(value)) return "map";
        if (isSetBrand(value)) return "set";
        if (isArrayBufferBrand(value)) return "arraybuffer";
        if (isSharedArrayBufferBrand(value)) return "sharedarraybuffer";
        if (isBoxedBooleanBrand(value)) return "boolean";
        if (isBoxedNumberBrand(value)) return "number";
        if (isBoxedStringBrand(value)) return "string";
        if (isBoxedBigIntBrand(value)) return "bigint";
        if (isBoxedSymbolBrand(value)) return "symbol";
        if (isErrorBrand(value)) return "error";
        if (isNativePromise(value)) return "promise";
        if (isWeakMapBrand(value)) return "weakmap";
        if (isWeakSetBrand(value)) return "weakset";
        if (isWeakRefBrand(value)) return "weakref";
        return "object";
    }

    function bytesEqual(actual, expected) {
        if (actual.length !== expected.length) return false;
        for (let index = 0; index < actual.length; index += 1) {
            if (actual[index] !== expected[index]) return false;
        }
        return true;
    }

    function bufferBytes(value, length, byteOffset) {
        return new makeUint8Array(value, byteOffset || 0, length);
    }

    function hashPrimitive(value) {
        const kind = typeof value;
        if (value === null) return "null";
        if (kind === "string") {
            if (value.length <= 64) return `s:${value.length}:${value}`;
            return `s:${value.length}:${stringSlice(value, 0, 64)}`;
        }
        if (kind === "number") {
            if (value !== value) return "n:NaN";
            return objectIs(value, -0) ? "n:-0" : `n:${NativeString(value)}`;
        }
        if (kind === "bigint") return `i:${NativeString(value)}`;
        if (kind === "boolean") return value ? "b:1" : "b:0";
        if (kind === "undefined") return "u";
        return "";
    }

    const MAX_HASH_ENTRIES = 256;

    function conservativeHashKey(value) {
        const kind = kindOf(value);
        if (kind === "array") return "arr:deep";
        if (kind === "map") return "map:deep";
        if (kind === "set") return "set:deep";
        if (kind === "object") return "obj:deep";
        return `${kind}:deep`;
    }

    function structuralHash(value, depth, seen, ctx) {
        const state = { __proto__: null, conservative: false };
        const result = structuralHashValue(value, depth, seen, ctx, state);
        if (state.conservative && isObjectLike(value) && typeof value !== "function") {
            try {
                return conservativeHashKey(value);
            } catch {
                return "deep";
            }
        }
        return result;
    }

    function structuralHashValue(value, depth, seen, ctx, state) {
        if (isObjectLike(value) && typeof value !== "function") {
            if (setHas(seen, value)) {
                state.conservative = true;
                return "cyc";
            }
            if (depth <= 0) {
                state.conservative = true;
                return "deep";
            }
            setAdd(seen, value);
            try {
                return structuralHashObject(value, depth, seen, ctx, state);
            } catch {
                return "?";
            } finally {
                uncurry(setDelete, seen, value);
            }
        }
        try {
            return structuralHashObject(value, depth, seen, ctx, state);
        } catch {
            return "?";
        }
    }

    function structuralHashObject(value, depth, seen, ctx, state) {
            if (!isObjectLike(value)) {
                if (typeof value === "symbol") {
                    let id = mapGet(ctx.symbols, value);
                    if (id === undefined) {
                        id = ctx.symbolCount + 1;
                        ctx.symbolCount = id;
                        mapSet(ctx.symbols, value, id);
                    }
                    return `y:${id}`;
                }
                return hashPrimitive(value);
            }
            if (typeof value === "function") {
                let id = weakenMapGet(ctx.functions, value);
                if (id === undefined) {
                    id = ctx.functionCount + 1;
                    ctx.functionCount = id;
                    weakenMapSet(ctx.functions, value, id);
                }
                return `f:${id}`;
            }
            let result;
            const kind = kindOf(value);
            if (kind === "array") {
                let length = 0;
                try {
                    length = value.length;
                } catch {
                    length = 0;
                }
                const keys = ownKeys(value);
                const parts = [];
                const limit = mathMin(length, 8);
                for (let i = 0; i < limit; i += 1) {
                    if (!uncurry(propertyIsEnumerable, value, i)) continue;
                    const record = readOwnRecord(ctx.reads, value, i);
                    if (record.kind === "value") {
                        append(
                            parts,
                            structuralHashValue(record.value, depth - 1, seen, ctx, state),
                        );
                    } else {
                        append(parts, record.kind);
                    }
                }
                append(parts, `len:${length}`);
                append(parts, `k:${keys.length}`);
                result = `a:[${arrayJoin(parts, ",")}]`;
            } else if (kind === "date") {
                result = `d:${NativeString(uncurry(dateGetTime, value))}`;
            } else if (kind === "regexp") {
                result = `r:${uncurry(regexpSource, value)}/${readRegExpFlags(value)}:${NativeString(value.lastIndex)}`;
            } else if (kind === "map") {
                const size = uncurry(mapSize, value);
                if (size > MAX_HASH_ENTRIES) {
                    result = `m:${size}`;
                } else {
                    const parts = [];
                    let count = 0;
                    const iterator = uncurry(mapEntries, value);
                    while (count < size) {
                        const step = uncurry(mapIteratorNext, iterator);
                        if (!step || step.done) break;
                        count += 1;
                        const entry = step.value;
                        append(
                            parts,
                            structuralHashValue(entry[0], depth - 1, seen, ctx, state) +
                                "=>" +
                                structuralHashValue(entry[1], depth - 1, seen, ctx, state),
                        );
                    }
                    arraySort(parts);
                    result = `m:${size}:[${arrayJoin(parts, ",")}]`;
                }
            } else if (kind === "set") {
                const size = uncurry(setSize, value);
                if (size > MAX_HASH_ENTRIES) {
                    result = `t:${size}`;
                } else {
                    const parts = [];
                    let count = 0;
                    const iterator = uncurry(setValues, value);
                    while (count < size) {
                        const step = uncurry(setIteratorNext, iterator);
                        if (!step || step.done) break;
                        count += 1;
                        append(
                            parts,
                            structuralHashValue(step.value, depth - 1, seen, ctx, state),
                        );
                    }
                    arraySort(parts);
                    result = `t:${size}:[${arrayJoin(parts, ",")}]`;
                }
            } else if (kind === "error") {
                const nameRecord = readPropertyRecord(ctx.reads, value, "name");
                const messageRecord = readPropertyRecord(ctx.reads, value, "message");
                const codeRecord = readPropertyRecord(ctx.reads, value, "code");
                const causeRecord = readPropertyRecord(ctx.reads, value, "cause");
                const recordText = (record) =>
                    record.kind === "value" ? NativeString(record.value) : record.kind;
                let errorText =
                    `e:${recordText(nameRecord)}:` +
                    `${recordText(messageRecord)}:` +
                    `${recordText(codeRecord)}`;
                if (causeRecord.kind === "value" && causeRecord.value !== undefined) {
                    errorText +=
                        ":c:" +
                        structuralHashValue(
                            causeRecord.value,
                            depth - 1,
                            seen,
                            ctx,
                            state,
                        );
                }
                const isAggregate =
                    NativeAggregateError !== null &&
                    hasBrand(value, NativeAggregateError);
                if (isAggregate) {
                    const errorsRecord = readPropertyRecord(ctx.reads, value, "errors");
                    if (errorsRecord.kind === "value" && arrayIsArray(errorsRecord.value)) {
                        const errors = errorsRecord.value;
                        const parts = [];
                        const limit = mathMin(errors.length, 8);
                        for (let i = 0; i < limit; i += 1) {
                            const record = readOwnRecord(ctx.reads, errors, i);
                            if (record.kind === "threw") {
                                append(parts, record.kind);
                            } else {
                                append(
                                    parts,
                                    structuralHashValue(
                                        record.kind === "value"
                                            ? record.value
                                            : undefined,
                                        depth - 1,
                                        seen,
                                        ctx,
                                        state,
                                    ),
                                );
                            }
                        }
                        errorText += `:errs:${errors.length}:[${arrayJoin(parts, ",")}]`;
                    }
                }
                result = errorText;
            } else if (kind === "typedarray" || kind === "dataview") {
                let tag = "";
                try {
                    tag = uncurry(typedArrayTag, value);
                } catch {
                    tag = kind;
                }
                let length = 0;
                try {
                    length =
                        kind === "dataview"
                            ? uncurry(dataViewByteLength, value)
                            : uncurry(typedArrayLength, value);
                } catch {
                    length = 0;
                }
                const parts = [];
                if (kind === "typedarray") {
                    const limit = mathMin(length, 8);
                    for (let i = 0; i < limit; i += 1) {
                        append(parts, NativeString(value[i]));
                    }
                }
                result = `v:${tag}:${length}:[${arrayJoin(parts, ",")}]`;
            } else if (
                kind === "arraybuffer" ||
                kind === "sharedarraybuffer"
            ) {
                result =
                    `b:${kind}:` +
                    (kind === "arraybuffer"
                        ? uncurry(arrayBufferByteLength, value)
                        : uncurry(sharedArrayBufferByteLength, value));
            } else if (
                kind === "boolean" ||
                kind === "number" ||
                kind === "string" ||
                kind === "bigint" ||
                kind === "symbol"
            ) {
                const method =
                    kind === "boolean"
                        ? booleanValueOf
                        : kind === "number"
                          ? numberValueOf
                          : kind === "string"
                            ? stringValueOf
                            : kind === "bigint"
                              ? bigintValueOf
                              : symbolValueOf;
                result = `x:${kind}:${hashPrimitive(uncurry(method, value))}`;
            } else if (kind !== "object") {
                result = `k:${kind}`;
            } else {
                const keys = ownKeys(value);
                const parts = [];
                for (let i = 0; i < keys.length; i += 1) {
                    const key = keys[i];
                    const keyText =
                        typeof key === "symbol"
                            ? structuralHashValue(key, depth - 1, seen, ctx, state)
                            : NativeString(key);
                    const record = readOwnRecord(ctx.reads, value, key);
                    let child;
                    if (record.kind === "value") {
                        child = structuralHashValue(
                            record.value,
                            depth - 1,
                            seen,
                            ctx,
                            state,
                        );
                    } else {
                        child = record.kind;
                    }
                    append(parts, `${keyText}:${child}`);
                }
                arraySort(parts);
                result = `o:${keys.length}:[${arrayJoin(parts, ",")}]`;
            }
            return result;
    }

    function makeHashContext(reads) {
        return {
            __proto__: null,
            symbols: new NativeMap(),
            symbolCount: 0,
            functions: new NativeWeakMap(),
            functionCount: 0,
            reads,
        };
    }

    function collectMapEntries(map) {
        const out = [];
        const iterator = uncurry(mapEntries, map);
        while (true) {
            const step = uncurry(mapIteratorNext, iterator);
            if (!step || step.done) break;
            const entry = step.value;
            const pair = [entry[0], entry[1]];
            append(out, pair);
        }
        return out;
    }

    function collectSetValues(set) {
        const out = [];
        const iterator = uncurry(setValues, set);
        while (true) {
            const step = uncurry(setIteratorNext, iterator);
            if (!step || step.done) break;
            append(out, step.value);
        }
        return out;
    }

    const FRAME_COMPARE = 1;
    const FRAME_SEQ = 2;
    const FRAME_PROPS = 3;
    const FRAME_MATCH = 4;
    const FRAME_TRIAL = 5;
    const FRAME_ELEMENTS = 6;

    function pushStack(stack, frame) {
        defineIndex(stack, stack.length, frame);
    }

    function makeCompareTask(actual, expected, path, depth) {
        return {
            __proto__: null,
            actual,
            expected,
            path,
            depth,
        };
    }

    function processProps(frame, stack, seen) {
        if (!frame.ready) {
            try {
                frame.actualKeys = ownKeys(frame.actual);
                frame.expectedKeys = ownKeys(frame.expected);
            } catch {
                return mismatch(
                    frame.path,
                    "own properties could not be read",
                    frame.actual,
                    frame.expected,
                );
            }
            frame.ready = true;
            if (frame.actualKeys.length !== frame.expectedKeys.length) {
                let extraActual = "";
                let extraExpected = "";
                for (let index = 0; index < frame.actualKeys.length; index += 1) {
                    const key = frame.actualKeys[index];
                    try {
                        if (!uncurry(propertyIsEnumerable, frame.expected, key)) {
                            if (extraActual.length > 0) extraActual += ", ";
                            extraActual += formatKey(key);
                        }
                    } catch {
                        // Ignore unreadable expected keys.
                    }
                }
                for (let index = 0; index < frame.expectedKeys.length; index += 1) {
                    const key = frame.expectedKeys[index];
                    try {
                        if (!uncurry(propertyIsEnumerable, frame.actual, key)) {
                            if (extraExpected.length > 0) extraExpected += ", ";
                            extraExpected += formatKey(key);
                        }
                    } catch {
                        // Ignore unreadable actual keys.
                    }
                }
                let detail =
                    `own enumerable properties differ: actual has ${frame.actualKeys.length}, expected has ${frame.expectedKeys.length}`;
                if (extraActual.length > 0) detail += ` (actual has extra ${extraActual})`;
                if (extraExpected.length > 0) detail += ` (expected has extra ${extraExpected})`;
                return mismatch(frame.path, detail, frame.actual, frame.expected);
            }
        }
        const actualKeys = frame.actualKeys;
        while (frame.index < actualKeys.length) {
            const key = actualKeys[frame.index];
            const childPath = `${frame.path}${formatKey(key)}`;
            let present;
            try {
                present = uncurry(propertyIsEnumerable, frame.expected, key);
            } catch {
                return mismatch(
                    childPath,
                    "own properties could not be read",
                    frame.actual,
                    frame.expected,
                );
            }
            if (!present) {
                return mismatch(
                    childPath,
                    `property ${formatKey(key)} is missing`,
                    frame.actual,
                    frame.expected,
                );
            }
            const actualRecord = readOwnRecord(seen.reads, frame.actual, key);
            const expectedRecord = readOwnRecord(seen.reads, frame.expected, key);
            if (
                actualRecord.kind === "threw" ||
                expectedRecord.kind === "threw"
            ) {
                return mismatch(
                    childPath,
                    "a property could not be read",
                    frame.actual,
                    frame.expected,
                );
            }
            const actualValue =
                actualRecord.kind === "value" ? actualRecord.value : undefined;
            const expectedValue =
                expectedRecord.kind === "value" ? expectedRecord.value : undefined;
            frame.index += 1;
            pushStack(stack, frame);
            pushStack(
                stack,
                {
                    __proto__: null,
                    type: FRAME_COMPARE,
                    actual: actualValue,
                    expected: expectedValue,
                    path: childPath,
                    depth: frame.depth + 1,
                },
            );
            return null;
        }
        return null;
    }

    function processElements(frame, stack, seen) {
        if (frame.index >= frame.length) return null;
        const index = frame.index;
        const childPath = `${frame.path}[${index}]`;
        const actualRecord = readOwnRecord(seen.reads, frame.actual, index);
        const expectedRecord = readOwnRecord(seen.reads, frame.expected, index);
        if (actualRecord.kind === "threw" || expectedRecord.kind === "threw") {
            return mismatch(
                childPath,
                "a property could not be read",
                frame.actual,
                frame.expected,
            );
        }
        const actualValue =
            actualRecord.kind === "value" ? actualRecord.value : undefined;
        const expectedValue =
            expectedRecord.kind === "value" ? expectedRecord.value : undefined;
        frame.index += 1;
        pushStack(stack, frame);
        pushStack(
            stack,
            {
                __proto__: null,
                type: FRAME_COMPARE,
                actual: actualValue,
                expected: expectedValue,
                path: childPath,
                depth: frame.depth + 1,
            },
        );
        return null;
    }

    function processMatch(frame, stack, seen) {
        const kind = frame.kind;
        const differReason = kind === "map" ? "Map entries differ" : "Set values differ";
        while (true) {
            if (frame.trialOutcome !== undefined) {
                if (frame.trialOutcome === "success") {
                    defineIndex(frame.used, frame.trialIndex, true);
                    frame.ai += 1;
                    frame.bi = 0;
                    frame.activeBucket = null;
                    frame.sawDepth = null;
                } else {
                    frame.bi += 1;
                }
                frame.trialOutcome = undefined;
            }
            if (frame.mode === "primitive") {
                if (frame.ai >= frame.actualEntries.length) return null;
                if (kind === "map") {
                    const entry = frame.actualEntries[frame.ai];
                    const key = entry[0];
                    if (isObjectLike(key) || !mapHas(frame.expectedLookup, key)) {
                        return mismatch(
                            frame.path,
                            differReason,
                            frame.actual,
                            frame.expected,
                        );
                    }
                    const expectedValue = mapGet(frame.expectedLookup, key);
                    frame.ai += 1;
                    pushStack(stack, frame);
                    pushStack(
                        stack,
                        {
                            __proto__: null,
                            type: FRAME_COMPARE,
                            actual: entry[1],
                            expected: expectedValue,
                            path: `${frame.path}<Map value>`,
                            depth: frame.depth + 1,
                        },
                    );
                    return null;
                }
                while (frame.ai < frame.actualEntries.length) {
                    const value = frame.actualEntries[frame.ai];
                    if (!setHas(frame.expectedSet, value)) {
                        return mismatch(
                            frame.path,
                            differReason,
                            frame.actual,
                            frame.expected,
                        );
                    }
                    frame.ai += 1;
                }
                return null;
            }
            if (frame.ai >= frame.actualEntries.length) return null;
            const current = frame.actualEntries[frame.ai];
            if (frame.activeBucket === null) {
                const bucketKey =
                    kind === "map"
                        ? structuralHash(
                              current[0],
                              3,
                              new NativeSet(),
                              frame.hashCtx,
                          )
                        : structuralHash(
                              current,
                              3,
                              new NativeSet(),
                              frame.hashCtx,
                          );
                const bucket = mapGet(frame.buckets, bucketKey);
                if (bucket === undefined) {
                    return mismatch(
                        frame.path,
                        differReason,
                        frame.actual,
                        frame.expected,
                    );
                }
                frame.activeBucket = bucket;
                frame.bi = 0;
                frame.sawDepth = null;
            }
            const bucket = frame.activeBucket;
            let candidateIndex = -1;
            while (frame.bi < bucket.length) {
                const index = bucket[frame.bi];
                if (frame.used[index] !== true) {
                    candidateIndex = index;
                    break;
                }
                frame.bi += 1;
            }
            if (candidateIndex === -1) {
                if (frame.sawDepth !== null) return frame.sawDepth;
                return mismatch(
                    frame.path,
                    differReason,
                    frame.actual,
                    frame.expected,
                );
            }
            frame.trialIndex = candidateIndex;
            const tasks = [];
            if (kind === "map") {
                const expectedEntry = frame.expectedEntries[candidateIndex];
                append(
                    tasks,
                    makeCompareTask(
                        current[0],
                        expectedEntry[0],
                        `${frame.path}<Map key>`,
                        frame.depth + 1,
                    ),
                );
                append(
                    tasks,
                    makeCompareTask(
                        current[1],
                        expectedEntry[1],
                        `${frame.path}<Map value>`,
                        frame.depth + 1,
                    ),
                );
            } else {
                append(
                    tasks,
                    makeCompareTask(
                        current,
                        frame.expectedEntries[candidateIndex],
                        `${frame.path}<Set value>`,
                        frame.depth + 1,
                    ),
                );
            }
            frame.trialOutcome = undefined;
            pushStack(stack, frame);
            pushStack(
                stack,
                {
                    __proto__: null,
                    type: FRAME_TRIAL,
                    kind: "candidate",
                    matcher: frame,
                    mark: seen.log.length,
                },
            );
            pushStack(
                stack,
                {
                    __proto__: null,
                    type: FRAME_SEQ,
                    tasks,
                    index: 0,
                },
            );
            return null;
        }
    }

    function processCompare(frame, stack, seen) {
        const actual = frame.actual;
        const expected = frame.expected;
        const path = frame.path;
        const depth = frame.depth || 0;
        if (objectIs(actual, expected)) return null;
        const actualObject = isObjectLike(actual);
        const expectedObject = isObjectLike(expected);
        if (!actualObject || !expectedObject) {
            return actualObject !== expectedObject
                ? mismatch(
                      path,
                      "an object and a primitive are never equal",
                      actual,
                      expected,
                  )
                : mismatch(path, "values differ", actual, expected);
        }
        if (depth > MAX_COMPARE_DEPTH) {
            return mismatch(path, DEPTH_LIMIT_REASON, actual, expected);
        }
        if (typeof actual === "function" || typeof expected === "function") {
            return mismatch(
                path,
                "functions are compared by identity",
                actual,
                expected,
            );
        }
        if (markPair(seen, actual, expected)) return null;
        let actualPrototype;
        let expectedPrototype;
        try {
            actualPrototype = getPrototypeOf(actual);
            expectedPrototype = getPrototypeOf(expected);
        } catch {
            return mismatch(
                path,
                "a prototype could not be read",
                actual,
                expected,
            );
        }
        if (actualPrototype !== expectedPrototype) {
            return mismatch(path, "prototypes differ", actual, expected);
        }
        let actualKind;
        let expectedKind;
        try {
            actualKind = kindOf(actual);
            expectedKind = kindOf(expected);
        } catch {
            return mismatch(
                path,
                "a value could not be inspected",
                actual,
                expected,
            );
        }
        if (actualKind !== expectedKind) {
            return mismatch(
                path,
                `values are different kinds (${actualKind} and ${expectedKind})`,
                actual,
                expected,
            );
        }
        const propsFrame = {
            __proto__: null,
            type: FRAME_PROPS,
            actual,
            expected,
            path,
            depth,
            ready: false,
            actualKeys: null,
            expectedKeys: null,
            index: 0,
        };
        try {
            if (actualKind === "array") {
                if (actual.length !== expected.length) {
                    return mismatch(
                        path,
                        "array lengths differ",
                        actual,
                        expected,
                    );
                }
            } else if (actualKind === "date") {
                if (
                    !objectIs(
                        uncurry(dateGetTime, actual),
                        uncurry(dateGetTime, expected),
                    )
                ) {
                    return mismatch(path, "dates differ", actual, expected);
                }
            } else if (actualKind === "regexp") {
                if (
                    uncurry(regexpSource, actual) !==
                        uncurry(regexpSource, expected) ||
                    readRegExpFlags(actual) !==
                        readRegExpFlags(expected) ||
                    !objectIs(actual.lastIndex, expected.lastIndex)
                ) {
                    return mismatch(
                        path,
                        "regular expressions differ",
                        actual,
                        expected,
                    );
                }
            } else if (actualKind === "map") {
                const actualSize = uncurry(mapSize, actual);
                if (actualSize !== uncurry(mapSize, expected)) {
                    return mismatch(
                        path,
                        "Map sizes differ",
                        actual,
                        expected,
                    );
                }
                const expectedEntries = collectMapEntries(expected);
                let allPrimitiveKeys = true;
                for (let index = 0; index < expectedEntries.length; index += 1) {
                    if (isObjectLike(expectedEntries[index][0])) {
                        allPrimitiveKeys = false;
                        break;
                    }
                }
                const actualEntries = collectMapEntries(actual);
                if (allPrimitiveKeys) {
                    const expectedLookup = new NativeMap();
                    for (let index = 0; index < expectedEntries.length; index += 1) {
                        mapSet(
                            expectedLookup,
                            expectedEntries[index][0],
                            expectedEntries[index][1],
                        );
                    }
                    pushStack(stack, propsFrame);
                    pushStack(
                        stack,
                        {
                            __proto__: null,
                            type: FRAME_MATCH,
                            kind: "map",
                            mode: "primitive",
                            actual,
                            expected,
                            path,
                            depth,
                            actualEntries,
                            expectedLookup,
                            ai: 0,
                            trialOutcome: undefined,
                        },
                    );
                    return null;
                }
                const used = new NativeArray(expectedEntries.length);
                const buckets = new NativeMap();
                const hashCtx = makeHashContext(seen.reads);
                for (let index = 0; index < expectedEntries.length; index += 1) {
                    defineIndex(used, index, false);
                    const bucketKey = structuralHash(
                        expectedEntries[index][0],
                        3,
                        new NativeSet(),
                        hashCtx,
                    );
                    let bucket = mapGet(buckets, bucketKey);
                    if (bucket === undefined) {
                        bucket = [];
                        mapSet(buckets, bucketKey, bucket);
                    }
                    append(bucket, index);
                }
                pushStack(stack, propsFrame);
                pushStack(
                    stack,
                    {
                        __proto__: null,
                        type: FRAME_MATCH,
                        kind: "map",
                        mode: "bucket",
                        actual,
                        expected,
                        path,
                        depth,
                        actualEntries,
                        expectedEntries,
                        used,
                        buckets,
                        hashCtx,
                        ai: 0,
                        bi: 0,
                        activeBucket: null,
                        sawDepth: null,
                        trialOutcome: undefined,
                    },
                );
                return null;
            } else if (actualKind === "set") {
                const actualSize = uncurry(setSize, actual);
                if (actualSize !== uncurry(setSize, expected)) {
                    return mismatch(
                        path,
                        "Set sizes differ",
                        actual,
                        expected,
                    );
                }
                const expectedValues = collectSetValues(expected);
                let allPrimitiveValues = true;
                for (let index = 0; index < expectedValues.length; index += 1) {
                    if (isObjectLike(expectedValues[index])) {
                        allPrimitiveValues = false;
                        break;
                    }
                }
                const actualValues = collectSetValues(actual);
                if (allPrimitiveValues) {
                    const expectedSet = new NativeSet();
                    for (let index = 0; index < expectedValues.length; index += 1) {
                        setAdd(expectedSet, expectedValues[index]);
                    }
                    pushStack(stack, propsFrame);
                    pushStack(
                        stack,
                        {
                            __proto__: null,
                            type: FRAME_MATCH,
                            kind: "set",
                            mode: "primitive",
                            actual,
                            expected,
                            path,
                            depth,
                            actualEntries: actualValues,
                            expectedSet,
                            ai: 0,
                            trialOutcome: undefined,
                        },
                    );
                    return null;
                }
                const used = new NativeArray(expectedValues.length);
                const buckets = new NativeMap();
                const hashCtx = makeHashContext(seen.reads);
                for (let index = 0; index < expectedValues.length; index += 1) {
                    defineIndex(used, index, false);
                    const bucketKey = structuralHash(
                        expectedValues[index],
                        3,
                        new NativeSet(),
                        hashCtx,
                    );
                    let bucket = mapGet(buckets, bucketKey);
                    if (bucket === undefined) {
                        bucket = [];
                        mapSet(buckets, bucketKey, bucket);
                    }
                    append(bucket, index);
                }
                pushStack(stack, propsFrame);
                pushStack(
                    stack,
                    {
                        __proto__: null,
                        type: FRAME_MATCH,
                        kind: "set",
                        mode: "bucket",
                        actual,
                        expected,
                        path,
                        depth,
                        actualEntries: actualValues,
                        expectedEntries: expectedValues,
                        used,
                        buckets,
                        hashCtx,
                        ai: 0,
                        bi: 0,
                        activeBucket: null,
                        sawDepth: null,
                        trialOutcome: undefined,
                    },
                );
                return null;
            } else if (
                actualKind === "arraybuffer" ||
                actualKind === "sharedarraybuffer"
            ) {
                const actualLength =
                    actualKind === "arraybuffer"
                        ? uncurry(arrayBufferByteLength, actual)
                        : uncurry(sharedArrayBufferByteLength, actual);
                const expectedLength =
                    actualKind === "arraybuffer"
                        ? uncurry(arrayBufferByteLength, expected)
                        : uncurry(sharedArrayBufferByteLength, expected);
                if (actualLength !== expectedLength) {
                    return mismatch(
                        path,
                        "buffer byte lengths differ",
                        actual,
                        expected,
                    );
                }
                if (
                    !bytesEqual(
                        bufferBytes(actual, actualLength),
                        bufferBytes(expected, expectedLength),
                    )
                ) {
                    return mismatch(
                        path,
                        "buffer bytes differ",
                        actual,
                        expected,
                    );
                }
            } else if (actualKind === "dataview") {
                const actualLength = uncurry(dataViewByteLength, actual);
                const expectedLength = uncurry(dataViewByteLength, expected);
                if (actualLength !== expectedLength) {
                    return mismatch(
                        path,
                        "DataView byte lengths differ",
                        actual,
                        expected,
                    );
                }
                const actualBytes = bufferBytes(
                    uncurry(dataViewBuffer, actual),
                    actualLength,
                    uncurry(dataViewByteOffset, actual),
                );
                const expectedBytes = bufferBytes(
                    uncurry(dataViewBuffer, expected),
                    expectedLength,
                    uncurry(dataViewByteOffset, expected),
                );
                if (!bytesEqual(actualBytes, expectedBytes)) {
                    return mismatch(
                        path,
                        "DataView bytes differ",
                        actual,
                        expected,
                    );
                }
            } else if (actualKind === "typedarray") {
                if (
                    uncurry(typedArrayTag, actual) !==
                    uncurry(typedArrayTag, expected)
                ) {
                    return mismatch(
                        path,
                        "typed array types differ",
                        actual,
                        expected,
                    );
                }
                const actualLength = uncurry(typedArrayLength, actual);
                if (actualLength !== uncurry(typedArrayLength, expected)) {
                    return mismatch(
                        path,
                        "typed array lengths differ",
                        actual,
                        expected,
                    );
                }
                pushStack(stack, propsFrame);
                if (actualLength > 0) {
                    pushStack(
                        stack,
                        {
                            __proto__: null,
                            type: FRAME_ELEMENTS,
                            actual,
                            expected,
                            length: actualLength,
                            index: 0,
                            path,
                            depth,
                        },
                    );
                }
                return null;
            } else if (
                actualKind === "boolean" ||
                actualKind === "number" ||
                actualKind === "string" ||
                actualKind === "bigint" ||
                actualKind === "symbol"
            ) {
                const valueOf =
                    actualKind === "boolean"
                        ? booleanValueOf
                        : actualKind === "number"
                          ? numberValueOf
                          : actualKind === "string"
                            ? stringValueOf
                            : actualKind === "bigint"
                              ? bigintValueOf
                              : symbolValueOf;
                if (
                    !objectIs(
                        uncurry(valueOf, actual),
                        uncurry(valueOf, expected),
                    )
                ) {
                    return mismatch(
                        path,
                        "boxed primitive values differ",
                        actual,
                        expected,
                    );
                }
            } else if (actualKind === "error") {
                const actualName = readPropertyValue(seen.reads, actual, "name");
                const expectedName = readPropertyValue(seen.reads, expected, "name");
                const actualMessage = readPropertyValue(seen.reads, actual, "message");
                const expectedMessage = readPropertyValue(seen.reads, expected, "message");
                const actualCode = readPropertyValue(seen.reads, actual, "code");
                const expectedCode = readPropertyValue(seen.reads, expected, "code");
                if (actualName !== expectedName) {
                    return mismatch(
                        path,
                        "error names differ",
                        actual,
                        expected,
                    );
                }
                if (actualMessage !== expectedMessage) {
                    return mismatch(
                        path,
                        "error messages differ",
                        actual,
                        expected,
                    );
                }
                if (actualCode !== expectedCode) {
                    return mismatch(
                        path,
                        "error codes differ",
                        actual,
                        expected,
                    );
                }
                let actualHasCause = false;
                let expectedHasCause = false;
                try {
                    actualHasCause = safeHas(actual, "cause");
                    expectedHasCause = safeHas(expected, "cause");
                } catch {
                    actualHasCause = false;
                    expectedHasCause = false;
                }
                const actualIsAggregate =
                    NativeAggregateError !== null &&
                    hasBrand(actual, NativeAggregateError);
                const expectedIsAggregate =
                    NativeAggregateError !== null &&
                    hasBrand(expected, NativeAggregateError);
                let errorsFrame = null;
                if (actualIsAggregate && expectedIsAggregate) {
                    const actualErrors = readPropertyValue(seen.reads, actual, "errors");
                    const expectedErrors = readPropertyValue(seen.reads, expected, "errors");
                    const actualHasErrorsArray = arrayIsArray(actualErrors);
                    const expectedHasErrorsArray = arrayIsArray(expectedErrors);
                    if (actualHasErrorsArray !== expectedHasErrorsArray) {
                        return mismatch(
                            path,
                            "error aggregate shapes differ",
                            actual,
                            expected,
                        );
                    }
                    if (actualHasErrorsArray && expectedHasErrorsArray) {
                        if (actualErrors.length !== expectedErrors.length) {
                            return mismatch(
                                path,
                                "error aggregate lengths differ",
                                actual,
                                expected,
                            );
                        }
                        errorsFrame = {
                            __proto__: null,
                            type: FRAME_ELEMENTS,
                            actual: actualErrors,
                            expected: expectedErrors,
                            length: actualErrors.length,
                            index: 0,
                            path: `${path}.errors`,
                            depth,
                        };
                    }
                }
                pushStack(stack, propsFrame);
                if (errorsFrame !== null && errorsFrame.length > 0) {
                    pushStack(stack, errorsFrame);
                }
                if (actualHasCause || expectedHasCause) {
                    const actualCause = actualHasCause
                        ? readPropertyValue(seen.reads, actual, "cause")
                        : undefined;
                    const expectedCause = expectedHasCause
                        ? readPropertyValue(seen.reads, expected, "cause")
                        : undefined;
                    pushStack(
                        stack,
                        {
                            __proto__: null,
                            type: FRAME_COMPARE,
                            actual: actualCause,
                            expected: expectedCause,
                            path: `${path}.cause`,
                            depth: depth + 1,
                        },
                    );
                }
                return null;
            } else if (
                actualKind === "promise" ||
                actualKind === "weakmap" ||
                actualKind === "weakset" ||
                actualKind === "weakref"
            ) {
                return mismatch(
                    path,
                    "Promise, WeakMap, WeakSet, and WeakRef values are compared by identity",
                    actual,
                    expected,
                );
            }
            pushStack(stack, propsFrame);
            return null;
        } catch {
            return mismatch(
                path,
                `a ${actualKind} value could not be inspected`,
                actual,
                expected,
            );
        }
    }

    /**
     * Return the first structural difference, or `null` when the values are
     * deeply equal. `path` is a readable location in `actual`.
     *
     * The comparison runs on an explicit heap stack so nesting depth is bounded
     * by `MAX_COMPARE_DEPTH` rather than the engine call stack.
     */
    function findMismatch(actual, expected, path, seen, depth = 0) {
        const stack = [];
        pushStack(
            stack,
            {
                __proto__: null,
                type: FRAME_COMPARE,
                actual,
                expected,
                path,
                depth: depth || 0,
            },
        );
        let failure = null;
        while (true) {
            if (failure !== null) {
                let handled = false;
                while (stack.length > 0) {
                    const top = stack[stack.length - 1];
                    if (top.type === FRAME_TRIAL) {
                        stack.length -= 1;
                        const matcher = top.matcher;
                        rollback(seen, top.mark);
                        if (failure.reason === DEPTH_LIMIT_REASON) {
                            matcher.sawDepth = failure;
                        }
                        matcher.trialOutcome = "fail";
                        failure = null;
                        handled = true;
                        break;
                    }
                    stack.length -= 1;
                }
                if (!handled) return failure;
                continue;
            }
            if (stack.length === 0) return null;
            const frame = stack[stack.length - 1];
            stack.length -= 1;
            if (frame.type === FRAME_COMPARE) {
                failure = processCompare(frame, stack, seen);
            } else if (frame.type === FRAME_SEQ) {
                if (frame.index < frame.tasks.length) {
                    const task = frame.tasks[frame.index];
                    frame.index += 1;
                    pushStack(stack, frame);
                    pushStack(
                        stack,
                        {
                            __proto__: null,
                            type: FRAME_COMPARE,
                            actual: task.actual,
                            expected: task.expected,
                            path: task.path,
                            depth: task.depth,
                        },
                    );
                }
            } else if (frame.type === FRAME_PROPS) {
                failure = processProps(frame, stack, seen);
            } else if (frame.type === FRAME_ELEMENTS) {
                failure = processElements(frame, stack, seen);
            } else if (frame.type === FRAME_MATCH) {
                failure = processMatch(frame, stack, seen);
            } else if (frame.type === FRAME_TRIAL) {
                frame.matcher.trialOutcome = "success";
            }
        }
    }

    function describeMismatch(difference, reads) {
        const actualPath = [];
        const expectedPath = [];
        if (reads !== undefined) {
            actualPath.reads = reads;
            expectedPath.reads = reads;
        }
        return (
            `values are not equal: ${difference.reason} at ${difference.path}` +
            `\nactual: ${formatValue(difference.actual, 0, actualPath)}` +
            `\nexpected: ${formatValue(difference.expected, 0, expectedPath)}`
        );
    }

    function formatBrief(value) {
        if (!isObjectLike(value)) return formatValue(value);
        if (arrayIsArray(value)) {
            let length = 0;
            try {
                length = value.length;
            } catch {
                length = 0;
            }
            return `[Array(${length})]`;
        }
        if (typeof value === "function") {
            let name;
            try {
                name = value.name;
            } catch {
                name = "";
            }
            return typeof name === "string" && name ? `[Function: ${truncate(name)}]` : "[Function]";
        }
        let count = 0;
        try {
            count = ownKeys(value).length;
        } catch {
            count = 0;
        }
        const name = constructorName(value);
        return `[${name || "Object"}: ${count} own properties]`;
    }

    function regexpText(regexp) {
        return `/${uncurry(regexpSource, regexp)}/${readRegExpFlags(regexp)}`;
    }

    function checkExpected(expected, callerName) {
        if (expected === undefined || expected === null) return;
        if (isRegExpBrand(expected)) {
            try {
                uncurry(regexpSource, expected);
                readRegExpFlags(expected);
            } catch {
                throw new makeTypeError(
                    `${callerName} expected must be a real RegExp, an error constructor, or omitted`,
                );
            }
            return;
        }
        if (typeof expected === "string") {
            throw new makeTypeError(
                `${callerName} expected must be an error constructor, a RegExp, or omitted; pass the message as the third argument`,
            );
        }
        if (typeof expected === "function") {
            let prototype;
            try {
                prototype = expected.prototype;
            } catch {
                prototype = undefined;
            }
            if (prototype !== null && typeof prototype === "object") return;
            throw new makeTypeError(
                `${callerName} expected must be an error constructor, a RegExp, or omitted (validator predicates are not supported)`,
            );
        }
        throw new makeTypeError(
            `${callerName} expected must be an error constructor, a RegExp, or omitted (object matchers are not supported)`,
        );
    }

    function checkThrown(thrown, expected, message, operator) {
        if (expected === undefined || expected === null) return thrown;
        if (isRegExpBrand(expected)) {
            const matcher = makeRegExp(uncurry(regexpSource, expected), readRegExpFlags(expected));
            let text;
            try {
                text = isErrorBrand(thrown)
                    ? NativeString(thrown.message)
                    : NativeString(thrown);
            } catch {
                text = "<unprintable thrown value>";
            }
            if (regexpExec(matcher, text) === null) {
                const MAX_THROWN_MATCH = 8192;
                const displayText =
                    text.length > MAX_THROWN_MATCH
                        ? stringSlice(text, 0, MAX_THROWN_MATCH) + "...[truncated]"
                        : text;
                throw new AssertionError(
                    withMessage(
                        message,
                        `expected the thrown message to match ${regexpText(expected)}, ` +
                            `but it was ${formatValue(displayText)}`,
                    ),
                    { actual: text, expected, operator },
                );
            }
            return thrown;
        }
        if (!hasBrand(thrown, expected)) {
            const name =
                typeof expected.name === "string" && expected.name
                    ? expected.name
                    : "the expected error";
            throw new AssertionError(
                withMessage(
                    message,
                    `expected the function to throw an instance of ${name}, ` +
                        `but it threw ${formatValue(thrown)}`,
                ),
                { actual: thrown, expected, operator },
            );
        }
        return thrown;
    }

    /**
     * Throw unless `value` is truthy.
     *
     * @param {unknown} value
     * @param {string} [message]
     * @throws {TypeError} when `message` is not a string or the argument count is wrong.
     * @throws {AssertionError} when `value` is falsy.
     */
    function assert(value, message) {
        checkArity(arguments, "assert", 1, 2);
        checkMessage(message);
        if (value) return;
        throw new AssertionError(
            withMessage(message, `expected a truthy value, got ${formatValue(value)}`),
            { actual: value, expected: true, operator: "assert" },
        );
    }

    /**
     * Throw unless the values are structurally equal.
     *
     * Equality is strict structural equality, not `==`: prototypes must match,
     * `NaN` equals `NaN`, `-0` differs from `0`, objects are compared by their
     * own enumerable properties and their built-in state, and cycles are
     * handled. See the module header for the complete rules.
     *
     * @param {unknown} actual
     * @param {unknown} expected
     * @param {string} [message]
     * @throws {TypeError} when `message` is not a string or the argument count is wrong.
     * @throws {AssertionError} when the values are not structurally equal.
     */
    function equals(actual, expected, message) {
        checkArity(arguments, "assert.equals", 2, 3);
        checkMessage(message);
        const seen = {
            map: new NativeWeakMap(),
            log: [],
            reads: new NativeWeakMap(),
        };
        const difference = findMismatch(actual, expected, "$", seen);
        if (difference === null) return;
        throw new AssertionError(withMessage(message, describeMismatch(difference, seen.reads)), {
            actual,
            expected,
            operator: "equals",
        });
    }

    /**
     * Throw when the values are structurally equal.
     *
     * @param {unknown} actual
     * @param {unknown} expected
     * @param {string} [message]
     * @throws {TypeError} when `message` is not a string or the argument count is wrong.
     * @throws {AssertionError} when the values are structurally equal, or when
     * comparison stops at the depth cap and cannot prove they differ.
     */
    function notEquals(actual, expected, message) {
        checkArity(arguments, "assert.notEquals", 2, 3);
        checkMessage(message);
        const seen = {
            map: new NativeWeakMap(),
            log: [],
            reads: new NativeWeakMap(),
        };
        const difference = findMismatch(actual, expected, "$", seen);
        if (difference !== null && difference.reason === DEPTH_LIMIT_REASON) {
            throw new AssertionError(withMessage(message, describeMismatch(difference, seen.reads)), {
                actual,
                expected,
                operator: "notEquals",
            });
        }
        if (difference !== null) return;
        throw new AssertionError(
            withMessage(
                message,
                `expected values to differ, but both are ${formatValue(actual, 0, (() => { const p = []; p.reads = seen.reads; return p; })())}`,
            ),
            { actual, expected, operator: "notEquals" },
        );
    }

    /**
     * Throw unless the values are the same value under `Object.is`.
     *
     * This is identity, not structural equality: two distinct objects are
     * never equal, `NaN` equals `NaN`, and `-0` differs from `0`.
     *
     * @param {unknown} actual
     * @param {unknown} expected
     * @param {string} [message]
     * @throws {TypeError} when `message` is not a string or the argument count is wrong.
     * @throws {AssertionError} when `Object.is(actual, expected)` is false.
     */
    function strictEquals(actual, expected, message) {
        checkArity(arguments, "assert.strictEquals", 2, 3);
        checkMessage(message);
        if (objectIs(actual, expected)) return;
        throw new AssertionError(
            withMessage(
                message,
                "expected values to be identical under Object.is" +
                    `\nactual: ${formatBrief(actual)}` +
                    `\nexpected: ${formatBrief(expected)}`,
            ),
            { actual, expected, operator: "strictEquals" },
        );
    }

    /**
     * Throw when the values are the same value under `Object.is`.
     *
     * @param {unknown} actual
     * @param {unknown} expected
     * @param {string} [message]
     * @throws {TypeError} when `message` is not a string or the argument count is wrong.
     * @throws {AssertionError} when `Object.is(actual, expected)` is true.
     */
    function notStrictEquals(actual, expected, message) {
        checkArity(arguments, "assert.notStrictEquals", 2, 3);
        checkMessage(message);
        if (!objectIs(actual, expected)) return;
        throw new AssertionError(
            withMessage(
                message,
                `expected values to differ under Object.is, but both are ${formatBrief(actual)}`,
            ),
            { actual, expected, operator: "notStrictEquals" },
        );
    }

    /**
     * Throw an `AssertionError` unconditionally.
     *
     * @param {string} [message]
     * @throws {TypeError} when `message` is not a string or the argument count is wrong.
     * @throws {AssertionError} always.
     */
    function fail(message) {
        checkArity(arguments, "assert.fail", 0, 1);
        checkMessage(message);
        throw new AssertionError(message === undefined ? "failed" : message, {
            operator: "fail",
        });
    }

    /**
     * Throw unless calling `callback` throws. Returns the thrown value.
     *
     * `expected` is an error constructor checked with the intrinsic
     * `instanceof`, a `RegExp` tested against the thrown error's message (or
     * the string form of a non-Error value), or omitted to accept any throw. A
     * string second argument is a `TypeError`, not a message; pass the message
     * third. The callback must be synchronous: a native Promise return is a
     * `TypeError` that points at `rejects`.
     *
     * @param {() => unknown} callback
     * @param {Function|RegExp|null} [expected]
     * @param {string} [message]
     * @throws {TypeError} for a bad argument or a Promise-returning callback.
     * @throws {AssertionError} when the callback does not throw or throws the wrong value.
     */
    function throws(callback, expected, message) {
        checkArity(arguments, "assert.throws", 1, 3);
        checkMessage(message);
        checkCallback(callback);
        checkExpected(expected, "assert.throws");
        let didThrow = false;
        let thrown;
        let returned;
        try {
            returned = callback();
        } catch (error) {
            didThrow = true;
            thrown = error;
        }
        if (!didThrow) {
            if (isNativePromise(returned)) {
                settlePromise(returned);
                throw new makeTypeError(
                    "assert.throws expects a synchronous function; " +
                        "use assert.rejects for a Promise-returning function",
                );
            }
            throw new AssertionError(
                withMessage(
                    message,
                    `expected the function to throw, but it returned ${formatValue(returned)}`,
                ),
                { actual: returned, operator: "throws" },
            );
        }
        return checkThrown(thrown, expected, message, "throws");
    }

    /**
     * Throw when calling `callback` throws, and otherwise return its result.
     *
     * The callback must be synchronous: a genuine native Promise return is a
     * `TypeError` that points at `doesNotReject`. The check uses the engine's
     * internal Promise slot, so an object that merely inherits from
     * `Promise.prototype` is reported as an ordinary return.
     *
     * @param {() => unknown} callback
     * @param {string} [message]
     * @throws {TypeError} for a bad argument or a Promise-returning callback.
     * @throws {AssertionError} when the callback throws.
     */
    function doesNotThrow(callback, message) {
        checkArity(arguments, "assert.doesNotThrow", 1, 2);
        checkMessage(message);
        checkCallback(callback);
        let returned;
        try {
            returned = callback();
        } catch (error) {
            throw new AssertionError(
                withMessage(
                    message,
                    `expected the function not to throw, but it threw ${formatValue(error)}`,
                ),
                { actual: error, operator: "doesNotThrow" },
            );
        }
        if (isNativePromise(returned)) {
            settlePromise(returned);
            throw new makeTypeError(
                "assert.doesNotThrow expects a synchronous function; " +
                    "use assert.doesNotReject for a Promise-returning function",
            );
        }
        return returned;
    }

    /**
     * Resolve with the rejection reason once `callback` rejects; reject with an
     * `AssertionError` when it fulfils.
     *
     * A synchronous throw is treated as a rejection. `expected` has the same
     * meaning as in `throws`. The returned Promise rejects for invalid
     * arguments. The callback's return value must be a genuine native Promise
     * or a thenable. A thenable is assimilated by reading `then` once and
     * calling it once. A throwing `then` accessor or a throwing `then` call is
     * treated as the target's rejection and checked against `expected`; it
     * therefore normally resolves with that error when `expected` is omitted
     * or matches, and throws `AssertionError` only when the check fails. A
     * non-thenable return is an `AssertionError`.
     *
     * A non-thenable rejection reason is returned as the Promise value. Because
     * this is an async function, a thenable or Promise reason is assimilated by
     * native Promise resolution, so the returned Promise can instead fulfil
     * with that reason's value or reject with its rejection. The assertion has
     * already passed when the target rejected.
     *
     * @param {() => unknown} callback
     * @param {Function|RegExp|null} [expected]
     * @param {string} [message]
     * @returns {Promise<unknown>} the rejection reason, subject to native
     * Promise assimilation when the reason is a thenable.
     */
    async function rejects(callback, expected, message) {
        checkArity(arguments, "assert.rejects", 1, 3);
        checkMessage(message);
        checkCallback(callback);
        checkExpected(expected, "assert.rejects");
        let result;
        try {
            result = callback();
        } catch (error) {
            return checkThrown(error, expected, message, "rejects");
        }
        if (isNativePromise(result)) {
            const observation = observePromise(result);
            try {
                await observation.promise;
            } catch (error) {
                throw new AssertionError(
                    withMessage(
                        message,
                        `could not inspect the Promise: ${formatValue(error)}`,
                    ),
                    { actual: error, operator: "rejects" },
                );
            }
            if (observation.status === OBSERVE_REJECTED) {
                return checkThrown(observation.value, expected, message, "rejects");
            }
            if (observation.status !== OBSERVE_FULFILLED) {
                const detail =
                    observation.status === OBSERVE_FAILED
                        ? `: ${formatValue(observation.error)}`
                        : "";
                throw new AssertionError(
                    withMessage(message, `could not inspect the Promise${detail}`),
                    { actual: observation.error, operator: "rejects" },
                );
            }
            throw new AssertionError(
                withMessage(
                    message,
                    "expected the Promise to reject, " +
                        `but it fulfilled with ${formatValue(observation.value)}`,
                ),
                { actual: observation.value, operator: "rejects" },
            );
        }
        let value;
        try {
            value = await assimilateThenable(result);
        } catch (error) {
            return checkThrown(error, expected, message, "rejects");
        }
        if (value === NOT_THENABLE) {
            throw new AssertionError(
                withMessage(
                    message,
                    "expected the function to return a Promise, " +
                        `but it returned ${formatValue(result)}`,
                ),
                { actual: result, operator: "rejects" },
            );
        }
        throw new AssertionError(
            withMessage(
                message,
                `expected the Promise to reject, but it fulfilled with ${formatValue(value)}`,
            ),
            { actual: value, operator: "rejects" },
        );
    }

    /**
     * Resolve with the fulfilment value once `callback` fulfils; reject with an
     * `AssertionError` when it throws or rejects.
     *
     * The callback's return value must be a genuine native Promise or a
     * thenable, assimilated exactly once as in `rejects`.
     *
     * @param {() => unknown} callback
     * @param {string} [message]
     * @returns {Promise<unknown>} the fulfilment value.
     */
    async function doesNotReject(callback, message) {
        checkArity(arguments, "assert.doesNotReject", 1, 2);
        checkMessage(message);
        checkCallback(callback);
        let result;
        try {
            result = callback();
        } catch (error) {
            throw new AssertionError(
                withMessage(
                    message,
                    "expected the function not to throw or reject, " +
                        `but it threw ${formatValue(error)}`,
                ),
                { actual: error, operator: "doesNotReject" },
            );
        }
        if (isNativePromise(result)) {
            const observation = observePromise(result);
            try {
                await observation.promise;
            } catch (error) {
                throw new AssertionError(
                    withMessage(
                        message,
                        `could not inspect the Promise: ${formatValue(error)}`,
                    ),
                    { actual: error, operator: "doesNotReject" },
                );
            }
            if (observation.status === OBSERVE_REJECTED) {
                throw new AssertionError(
                    withMessage(
                        message,
                        "expected the Promise not to reject, " +
                            `but it rejected with ${formatValue(observation.value)}`,
                    ),
                    { actual: observation.value, operator: "doesNotReject" },
                );
            }
            if (observation.status !== OBSERVE_FULFILLED) {
                const detail =
                    observation.status === OBSERVE_FAILED
                        ? `: ${formatValue(observation.error)}`
                        : "";
                throw new AssertionError(
                    withMessage(message, `could not inspect the Promise${detail}`),
                    { actual: observation.error, operator: "doesNotReject" },
                );
            }
            return observation.value;
        }
        let value;
        try {
            value = await assimilateThenable(result);
        } catch (error) {
            throw new AssertionError(
                withMessage(
                    message,
                    `expected the Promise not to reject, but it rejected with ${formatValue(error)}`,
                ),
                { actual: error, operator: "doesNotReject" },
            );
        }
        if (value === NOT_THENABLE) {
            throw new AssertionError(
                withMessage(
                    message,
                    "expected the function to return a Promise, " +
                        `but it returned ${formatValue(result)}`,
                ),
                { actual: result, operator: "doesNotReject" },
            );
        }
        return value;
    }

    // The module object is the callable `assert` itself. Its own properties are
    // the named assertions, and the module namespace re-exports the same
    // function objects. `ok` is the callable itself, as in Node's assert.
    defineField(assert, "AssertionError", AssertionError);
    defineField(assert, "ok", assert);
    defineField(assert, "equals", equals);
    defineField(assert, "notEquals", notEquals);
    defineField(assert, "strictEquals", strictEquals);
    defineField(assert, "notStrictEquals", notStrictEquals);
    defineField(assert, "fail", fail);
    defineField(assert, "throws", throws);
    defineField(assert, "doesNotThrow", doesNotThrow);
    defineField(assert, "rejects", rejects);
    defineField(assert, "doesNotReject", doesNotReject);
    freeze(assert);
    return assert;
}
