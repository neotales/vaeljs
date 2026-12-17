function createVaelSlices(host) {
    "use strict";

    const hostIntrinsics =
        host !== null &&
        typeof host === "object" &&
        host.intrinsics !== null &&
        typeof host.intrinsics === "object"
            ? host.intrinsics
            : null;
    function pick(name, fallback) {
        if (hostIntrinsics !== null) {
            const value = hostIntrinsics[name];
            if (value !== undefined) return value;
        }
        return fallback();
    }
    function callBind(fn) {
        return Function.prototype.call.bind(fn);
    }
    const isInteger = pick("numberIsInteger", () => Number.isInteger);
    const makeTypeError = pick("TypeError", () => TypeError);
    const makeRangeError = pick("RangeError", () => RangeError);
    const arrayIsArray = pick("arrayIsArray", () => Array.isArray);
    const getPrototypeOf = pick("getPrototypeOf", () => Object.getPrototypeOf);
    const getOwnPropertyDescriptor = pick(
        "getOwnPropertyDescriptor",
        () => Object.getOwnPropertyDescriptor,
    );
    const objectCreate = pick("objectCreate", () => Object.create);
    const freeze = pick("freeze", () => Object.freeze);
    const defineProperty = pick("defineProperty", () => Object.defineProperty);
    const makeMap = pick("Map", () => Map);
    const mapGet = pick("mapGet", () => callBind(Map.prototype.get));
    const mapSet = pick("mapSet", () => callBind(Map.prototype.set));
    const makeUint8Array = pick("Uint8Array", () => Uint8Array);
    const makeUint32Array = pick("Uint32Array", () => Uint32Array);
    const fromCodePoint = pick("fromCodePoint", () => String.fromCodePoint);
    const codePointAt = pick("codePointAt", () => callBind(String.prototype.codePointAt));
    const mathMin = pick("mathMin", () => Math.min);
    const reflectApply = pick("reflectApply", () => Reflect.apply);
    const arrayJoin = pick("arrayJoin", () => callBind(Array.prototype.join));
    const SymbolCtor = pick("Symbol", () => Symbol);
    const symbolIterator = pick("symbolIterator", () => SymbolCtor.iterator);
    const symbolToStringTag = pick("symbolToStringTag", () => SymbolCtor.toStringTag);

    // The getters live on `%TypedArray%.prototype`. Reading them from the
    // intrinsic prototype avoids a replaced `Symbol.toStringTag` or a
    // shadowed `length` on the target. `typedArrayTag` returns `undefined`
    // for anything that is not a genuine typed array and for a Proxy of one.
    const typedArrayPrototype = pick(
        "typedArrayPrototype",
        () => getPrototypeOf(makeUint8Array.prototype),
    );
    const typedArrayLengthOf = pick("typedArrayLengthOf", () => {
        const descriptor = getOwnPropertyDescriptor(typedArrayPrototype, "length");
        return callBind(descriptor.get);
    });
    const typedArrayBufferOf = pick("typedArrayBufferOf", () => {
        const descriptor = getOwnPropertyDescriptor(typedArrayPrototype, "buffer");
        return callBind(descriptor.get);
    });
    const typedArrayTagOf = pick("typedArrayTagOf", () =>
        pick("taTag", () => {
            const descriptor = getOwnPropertyDescriptor(typedArrayPrototype, symbolToStringTag);
            return callBind(descriptor.get);
        }),
    );

    /** The intrinsic typed-array name, or `undefined` for a non-typed-array. */
    function typedArrayName(value) {
        try {
            return typedArrayTagOf(value);
        } catch {
            return undefined;
        }
    }

    /** Intrinsic constructors for `copy`, keyed by the engine's type name. */
    const typedArrayConstructors = new makeMap();
    function rememberTypedArray(name, constructor) {
        if (typeof constructor === "function") {
            mapSet(typedArrayConstructors, name, constructor);
        }
    }
    function pickTypedArray(name) {
        return pick(name, () => (typeof globalThis === "object" ? globalThis[name] : undefined));
    }
    rememberTypedArray("Int8Array", pickTypedArray("Int8Array"));
    rememberTypedArray("Uint8Array", makeUint8Array);
    rememberTypedArray("Uint8ClampedArray", pickTypedArray("Uint8ClampedArray"));
    rememberTypedArray("Int16Array", pickTypedArray("Int16Array"));
    rememberTypedArray("Uint16Array", pickTypedArray("Uint16Array"));
    rememberTypedArray("Int32Array", pickTypedArray("Int32Array"));
    rememberTypedArray("Uint32Array", pickTypedArray("Uint32Array"));
    rememberTypedArray("Float32Array", pickTypedArray("Float32Array"));
    rememberTypedArray("Float64Array", pickTypedArray("Float64Array"));
    rememberTypedArray("BigInt64Array", pickTypedArray("BigInt64Array"));
    rememberTypedArray("BigUint64Array", pickTypedArray("BigUint64Array"));
    const float16 = pick("Float16Array", () => null);
    if (typeof float16 === "function") {
        rememberTypedArray("Float16Array", float16);
    }

    /** `"Array"` or the typed-array name, or throw `TypeError`. */
    function targetKind(target) {
        let isArray = false;
        try {
            isArray = arrayIsArray(target);
        } catch {
            isArray = false;
        }
        if (isArray) return "Array";
        const name = typedArrayName(target);
        if (name !== undefined) return name;
        throw makeTypeError("slices target must be an Array or a typed array");
    }

    /** The target's current element count. */
    function targetLength(target, kind) {
        if (kind === "Array") {
            const length = target.length;
            if (
                typeof length !== "number" ||
                !isInteger(length) ||
                length < 0 ||
                length > 0xffffffff
            ) {
                throw makeTypeError("slices target has an invalid length");
            }
            return length;
        }
        return typedArrayLengthOf(target);
    }

    /**
     * Resolve a half-open `[start, end)` range against `length`.
     * `undefined` means the default (zero or `length`). Bounds are not
     * clamped and negative indices are not supported.
     */
    function resolveRange(length, start, end) {
        if (start === undefined) start = 0;
        if (end === undefined) end = length;
        if (typeof start !== "number") {
            throw makeTypeError("slice start must be a number");
        }
        if (typeof end !== "number") {
            throw makeTypeError("slice end must be a number");
        }
        if (!isInteger(start)) throw makeRangeError("slice start must be an integer");
        if (!isInteger(end)) throw makeRangeError("slice end must be an integer");
        if (start < 0 || end < 0) {
            throw makeRangeError("slice bounds must not be negative");
        }
        if (start > end) {
            throw makeRangeError("slice start must not be greater than end");
        }
        if (end > length) {
            throw makeRangeError("slice end must not exceed the target length");
        }
        return { start, end, length: end - start };
    }

    /** Require an in-view integer index. */
    function requireIndex(index, length) {
        if (typeof index !== "number") {
            throw makeTypeError("slice index must be a number");
        }
        if (!isInteger(index)) throw makeRangeError("slice index must be an integer");
        if (index < 0 || index >= length) {
            throw makeRangeError("slice index is out of range");
        }
    }

    /**
     * Fixed view state. The public constructors validate; internal nested
     * views copy the already-validated range without re-reading a target
     * that may have shrunk since the parent view was created.
     */
    class SliceState {
        constructor(target, start, end) {
            const kind = targetKind(target);
            const length = targetLength(target, kind);
            const range = resolveRange(length, start, end);
            this.target = target;
            this.kind = kind;
            this.start = range.start;
            this.length = range.length;
        }
    }

    function stateFrom(state, start, length) {
        const next = objectCreate(SliceState.prototype);
        next.target = state.target;
        next.kind = state.kind;
        next.start = start;
        next.length = length;
        return next;
    }

    function viewAt(state, index) {
        requireIndex(index, state.length);
        return state.target[state.start + index];
    }

    const MAX_BULK_SLICE_LEN = 1 << 24;

    function requireBulkArraySpan(state) {
        if (state.kind === "Array" && state.length > MAX_BULK_SLICE_LEN) {
            throw makeRangeError(
                "slices bulk operation exceeds the maximum length of " +
                    MAX_BULK_SLICE_LEN +
                    " elements",
            );
        }
    }

    function viewSet(state, index, value) {
        requireIndex(index, state.length);
        if (state.kind !== "Array") {
            const constructor = mapGet(typedArrayConstructors, state.kind);
            if (constructor === undefined) {
                throw makeTypeError(
                    `slices cannot write an unsupported typed array: ${state.kind}`,
                );
            }
            // Coerce through a one-element scratch typed array of the same kind
            // so native ToNumber/ToBigInt semantics (including cross-kind
            // TypeErrors and valueOf side effects) run before the live-length
            // check. Writing the target directly would either skip coercion on
            // a detached view or duplicate conversion rules incorrectly.
            const scratch = new constructor(1);
            scratch[0] = value;
            const coerced = scratch[0];
            if (state.start + index >= typedArrayLengthOf(state.target)) {
                throw makeRangeError("slices view no longer fits its typed array");
            }
            state.target[state.start + index] = coerced;
            return;
        }
        state.target[state.start + index] = value;
    }

    function viewIndexOf(state, value) {
        requireBulkArraySpan(state);
        for (let i = 0; i < state.length; i++) {
            if (state.target[state.start + i] === value) return i;
        }
        return -1;
    }

    function viewIncludes(state, value) {
        requireBulkArraySpan(state);
        for (let i = 0; i < state.length; i++) {
            const item = state.target[state.start + i];
            // SameValueZero, like Array.prototype.includes: NaN is found.
            if (item === value || (item !== item && value !== value)) return true;
        }
        return false;
    }

    function viewIterator(state) {
        let index = 0;
        return {
            [symbolIterator]() {
                return this;
            },
            next() {
                if (index < state.length) {
                    const value = state.target[state.start + index];
                    index += 1;
                    return { done: false, value };
                }
                return { done: true, value: undefined };
            },
        };
    }

    function arrayCopy(state) {
        requireBulkArraySpan(state);
        const targetLength = state.target.length;
        if (state.start + state.length > targetLength) {
            throw makeRangeError("slices view no longer fits its Array");
        }
        const out = [];
        for (let i = 0; i < state.length; i++) {
            const descriptor = objectCreate(null);
            descriptor.value = state.target[state.start + i];
            descriptor.writable = true;
            descriptor.enumerable = true;
            descriptor.configurable = true;
            defineProperty(out, i, descriptor);
        }
        return out;
    }

    function typedArrayCopy(state) {
        const constructor = mapGet(typedArrayConstructors, state.kind);
        if (constructor === undefined) {
            throw makeTypeError(
                `slices cannot copy an unsupported typed array: ${state.kind}`,
            );
        }
        // Check the fixed range as a whole, including an empty range. An
        // empty view at offset 0 still fits a detached (zero-length)
        // target; an empty view at a nonzero offset no longer does.
        if (state.start + state.length > typedArrayLengthOf(state.target)) {
            throw makeRangeError("slices view no longer fits its typed array");
        }
        const out = new constructor(state.length);
        for (let i = 0; i < state.length; i++) {
            out[i] = state.target[state.start + i];
        }
        return out;
    }

    function viewCopy(state) {
        return state.kind === "Array" ? arrayCopy(state) : typedArrayCopy(state);
    }

    // The token lets `slice` create an already-validated nested view. It is
    // private to this block and cannot be produced by user code.
    const VIEW_STATE = SymbolCtor("sliceViewState");

    // Brand checks installed by each class's static block using the private
    // `#state` field, so forged `Object.create(proto)` objects and custom
    // `Symbol.hasInstance` overrides cannot pass `isSlice`.
    let isSliceBrand;
    let isReadOnlySliceBrand;
    let isCharSliceBrand;
    let isReadOnlyCharSliceBrand;

    /**
     * A mutable live view over an Array or typed array.
     *
     * Construction, `slice`, `at`, `set`, `indexOf`, `includes`, and
     * iteration do not copy. `copy` is the only snapshot operation.
     */
    class Slice {
        #state;

        static {
            isSliceBrand = (value) => #state in value;
        }

        /**
         * No index properties: use `at(index)`; `length` is a getter, not an
         * own data property. Method names mirror Array/TypedArray but negative
         * indices, out-of-range bounds, holes, and `set(index, value)` throw or
         * behave differently; see the class documentation.
         */
        get [symbolToStringTag]() {
            return "Slice";
        }

        /**
         * Create a mutable view of `target` over `[start, end)`.
         *
         * @param {Array|TypedArray} target the live target
         * @param {number} [start=0] first element index, inclusive
         * @param {number} [end=target.length] last element index, exclusive
         * @throws {TypeError} when the target is not an Array or genuine
         * typed array, or a bound is not a number.
         * @throws {RangeError} when a bound is not an integer, is negative,
         * is reversed, or exceeds the target length.
         */
        constructor(target, start = 0, end = undefined) {
            if (target === VIEW_STATE) {
                this.#state = start;
                return;
            }
            this.#state = new SliceState(target, start, end);
        }

        /** Number of elements in the view; fixed at construction. */
        get length() {
            return this.#state.length;
        }

        /** Whether the view is empty. */
        get isEmpty() {
            return this.#state.length === 0;
        }

        /**
         * Read the element at view index `index`.
         *
         * @throws {TypeError} when `index` is not a number.
         * @throws {RangeError} when `index` is not an integer or is outside
         * the view.
         */
        at(index) {
            return viewAt(this.#state, index);
        }

        /**
         * Write the element at view index `index` through to the target.
         *
         * @returns {this} the view, for chaining
         * @throws {TypeError} when `index` is not a number; also whatever the
         * target throws, such as `TypeError` for a frozen Array element or a
         * BigInt element assigned a number.
         * @throws {RangeError} when `index` is not an integer or is outside
         * the view.
         */
        set(index, value) {
            viewSet(this.#state, index, value);
            return this;
        }

        /**
         * Create a nested mutable view. `start` and `end` are relative to
         * this view, and the result aliases the same target range. The
         * nested view keeps its bounds even if the target shrinks later.
         *
         * @throws {TypeError} when a bound is not a number.
         * @throws {RangeError} when a bound is not an integer, is negative,
         * is reversed, or exceeds this view's length.
         */
        slice(start = 0, end = undefined) {
            const range = resolveRange(this.#state.length, start, end);
            return new Slice(
                VIEW_STATE,
                stateFrom(this.#state, this.#state.start + range.start, range.length),
            );
        }

        /**
         * Copy the current range into a new plain Array (for an Array
         * target) or a new intrinsic typed array of the same type. The copy
         * never aliases and never consults `Symbol.species`. Array holes
         * copied as properties become `undefined` own elements.
         *
         * @throws {RangeError} when a typed-array target no longer covers
         * the view (for example after its buffer was detached or shrunk).
         */
        copy() {
            return viewCopy(this.#state);
        }

        /** Alias of `copy()` for snapshot parity with the character views. */
        toArray() {
            return viewCopy(this.#state);
        }

        /** First view index whose element is strictly equal to `value`, or `-1`. */
        indexOf(value) {
            return viewIndexOf(this.#state, value);
        }

        /** Whether any element is `value` under SameValueZero (`NaN` matches). */
        includes(value) {
            return viewIncludes(this.#state, value);
        }

        /** Iterate the current elements in view order. */
        [symbolIterator]() {
            return viewIterator(this.#state);
        }
    }

    /**
     * A read-only live view over an Array or typed array. It has the same
     * reads and snapshot behaviour as `Slice`, without `set`. Reads still
     * observe writes made through another view or the target.
     */
    class ReadOnlySlice {
        #state;

        static {
            isReadOnlySliceBrand = (value) => #state in value;
        }

        /** No index properties: use `at(index)`. */
        get [symbolToStringTag]() {
            return "ReadOnlySlice";
        }

        /**
         * Create a read-only view of `target` over `[start, end)`.
         *
         * @throws {TypeError} when the target is not an Array or genuine
         * typed array, or a bound is not a number.
         * @throws {RangeError} when a bound is not an integer, is negative,
         * is reversed, or exceeds the target length.
         */
        constructor(target, start = 0, end = undefined) {
            if (target === VIEW_STATE) {
                this.#state = start;
                return;
            }
            this.#state = new SliceState(target, start, end);
        }

        /** Number of elements in the view; fixed at construction. */
        get length() {
            return this.#state.length;
        }

        /** Whether the view is empty. */
        get isEmpty() {
            return this.#state.length === 0;
        }

        /** Read the element at view index `index`. */
        at(index) {
            return viewAt(this.#state, index);
        }

        /** Create a nested read-only view over the same target range. */
        slice(start = 0, end = undefined) {
            const range = resolveRange(this.#state.length, start, end);
            return new ReadOnlySlice(
                VIEW_STATE,
                stateFrom(this.#state, this.#state.start + range.start, range.length),
            );
        }

        /** Copy the current range; see `Slice.prototype.copy`. */
        copy() {
            return viewCopy(this.#state);
        }

        /** Alias of `copy()` for snapshot parity with the character views. */
        toArray() {
            return viewCopy(this.#state);
        }

        /** First view index whose element is strictly equal to `value`, or `-1`. */
        indexOf(value) {
            return viewIndexOf(this.#state, value);
        }

        /** Whether any element is `value` under SameValueZero (`NaN` matches). */
        includes(value) {
            return viewIncludes(this.#state, value);
        }

        /** Iterate the current elements in view order. */
        [symbolIterator]() {
            return viewIterator(this.#state);
        }
    }

    /** A Unicode scalar value: 0 through 0x10FFFF, excluding surrogates. */
    function isScalar(value) {
        return (
            isInteger(value) &&
            value >= 0 &&
            value <= 0x10ffff &&
            (value < 0xd800 || value > 0xdfff)
        );
    }

    /** Fixed state for a `CharSlice` over a caller-owned `Uint32Array`. */
    class CharState {
        constructor(buffer, start, end) {
            if (typedArrayName(buffer) !== "Uint32Array") {
                throw makeTypeError("CharSlice buffer must be a Uint32Array");
            }
            const length = typedArrayLengthOf(buffer);
            const range = resolveRange(length, start, end);
            this.buffer = buffer;
            this.start = range.start;
            this.length = range.length;
        }
    }

    function charStateFrom(state, start, length) {
        const next = objectCreate(CharState.prototype);
        next.buffer = state.buffer;
        next.start = start;
        next.length = length;
        return next;
    }

    function charRequireBounds(state) {
        // Match `typedArrayCopy`: validate the fixed range even when it is
        // empty. An empty view at offset 0 still fits a detached buffer.
        if (state.start + state.length > typedArrayLengthOf(state.buffer)) {
            throw makeRangeError("character slice no longer fits its buffer");
        }
    }

    function charAt(state, index) {
        requireIndex(index, state.length);
        return state.buffer[state.start + index];
    }

    function charSet(state, index, value) {
        requireIndex(index, state.length);
        if (typeof value !== "number") {
            throw makeTypeError("character slice value must be a number");
        }
        if (!isInteger(value)) {
            throw makeRangeError("character slice value must be an integer");
        }
        if (value < 0 || value > 0x10ffff) {
            throw makeRangeError("character slice value is outside the Unicode range");
        }
        if (state.start + index >= typedArrayLengthOf(state.buffer)) {
            throw makeRangeError("character slice no longer fits its buffer");
        }
        state.buffer[state.start + index] = value;
    }

    function charToString(state) {
        charRequireBounds(state);
        let result = "";
        for (let offset = 0; offset < state.length; offset += 4096) {
            const size = mathMin(4096, state.length - offset);
            // A Uint32Array is an integer-indexed exotic object, so filling it
            // cannot invoke an Array.prototype/Object.prototype accessor.
            const chunk = new makeUint32Array(size);
            for (let i = 0; i < size; i++) {
                const value = state.buffer[state.start + offset + i];
                if (value > 0x10ffff) {
                    throw makeRangeError(
                        "character slice contains a value outside the Unicode range",
                    );
                }
                chunk[i] = value;
            }
            result += reflectApply(fromCodePoint, null, chunk);
        }
        return result;
    }

    function charToArray(state) {
        charRequireBounds(state);
        const out = new makeUint32Array(state.length);
        for (let i = 0; i < state.length; i++) {
            out[i] = state.buffer[state.start + i];
        }
        return out;
    }

    function charApplyCase(state, mapper) {
        charRequireBounds(state);
        for (let i = 0; i < state.length; i++) {
            const index = state.start + i;
            const value = state.buffer[index];
            // `chars.toUpper`/`toLower` reject surrogates and invalid
            // values; leave those unchanged so a buffer that came from a
            // JS string, including a lone surrogate, roundtrips.
            if (isScalar(value)) state.buffer[index] = mapper(value);
        }
    }

    function charIterator(state) {
        let index = 0;
        return {
            [symbolIterator]() {
                return this;
            },
            next() {
                if (index < state.length) {
                    const value = state.buffer[state.start + index];
                    index += 1;
                    return { done: false, value };
                }
                return { done: true, value: undefined };
            },
        };
    }

    /** One `Uint32Array` of code points, with surrogate pairs combined. */
    function codePointsFromString(text) {
        if (typeof text !== "string") {
            throw makeTypeError("text must be a string");
        }
        const length = text.length;
        const buffer = new makeUint32Array(length);
        let count = 0;
        for (let i = 0; i < length; ) {
            const value = codePointAt(text, i);
            buffer[count] = value;
            count += 1;
            i += value > 0xffff ? 2 : 1;
        }
        if (count === length) return buffer;
        // Astral text needs fewer code points than UTF-16 code units. Copy
        // into an exactly sized buffer so the discarded tail is collectable;
        // avoid `subarray`/`.buffer` species and prototype getters.
        const exact = new makeUint32Array(count);
        for (let i = 0; i < count; i++) exact[i] = buffer[i];
        return exact;
    }

    const CHAR_STATE = SymbolCtor("charSliceState");
    if (
        host === null ||
        typeof host !== "object" ||
        typeof host.toUpper !== "function" ||
        typeof host.toLower !== "function"
    ) {
        throw new makeTypeError(
            "vael:slices host requires chars toUpper and toLower functions",
        );
    }
    const charToUpper = host.toUpper;
    const charToLower = host.toLower;

    /**
     * A mutable live view over Unicode code points in a caller-owned
     * `Uint32Array`.
     *
     * `fromString` allocates one exactly sized code point buffer and a view.
     * `toString` allocates the result string and bounded chunk temporaries,
     * not a string per code point. `slice` allocates only a view/state object
     * and no character buffer. `toUpper`/`toLower` allocate no new character
     * buffer and pay one native `vael:chars` call per scalar code point. JS
     * strings are immutable, so no operation aliases string storage.
     */
    class CharSlice {
        #state;

        static {
            isCharSliceBrand = (value) => #state in value;
        }

        /** No index properties: use `at(index)`. */
        get [symbolToStringTag]() {
            return "CharSlice";
        }

        /**
         * Create a mutable character view over `buffer[start..end)`.
         *
         * @param {Uint32Array} buffer a caller-owned code point buffer
         * @throws {TypeError} when `buffer` is not a genuine `Uint32Array`
         * or a bound is not a number.
         * @throws {RangeError} when a bound is not an integer, is negative,
         * is reversed, or exceeds the buffer length.
         */
        constructor(buffer, start = 0, end = undefined) {
            if (buffer === CHAR_STATE) {
                this.#state = start;
                return;
            }
            this.#state = new CharState(buffer, start, end);
        }

        /**
         * Convert a string to a mutable character view. Allocates one new
         * code point buffer and a view over it; surrogate pairs become one
         * code point, while a lone surrogate stays one code unit. Astral
         * text uses a shorter view over the same allocation, not a copy.
         */
        static fromString(text) {
            return new CharSlice(codePointsFromString(text));
        }

        /** Number of code points in the view; fixed at construction. */
        get length() {
            return this.#state.length;
        }

        /** Whether the view is empty. */
        get isEmpty() {
            return this.#state.length === 0;
        }

        /** Read the code point at view index `index`. */
        at(index) {
            return charAt(this.#state, index);
        }

        /**
         * Write a code point through to the buffer.
         *
         * @returns {this} the view, for chaining
         * @throws {TypeError} when the index or value is not a number.
         * @throws {RangeError} when the index is not an integer or is
         * outside the view, or the value is not a Unicode code point.
         */
        set(index, value) {
            charSet(this.#state, index, value);
            return this;
        }

        /** Create a nested mutable view over the same buffer range. */
        slice(start = 0, end = undefined) {
            const range = resolveRange(this.#state.length, start, end);
            return new CharSlice(
                CHAR_STATE,
                charStateFrom(this.#state, this.#state.start + range.start, range.length),
            );
        }

        /**
         * Apply the Unicode 16.0 simple uppercase mapping in place. Expanding
         * mappings (`ß` -> `SS`), Greek final sigma context, Turkish dotted-I,
         * and lone surrogates are left unchanged. Use
         * `toString().toUpperCase()` for full string mappings. This is one
         * native call per code point and allocates no new character buffer.
         *
         * @returns {this} the view, for chaining
         */
        toUpper() {
            charApplyCase(this.#state, charToUpper);
            return this;
        }

        /**
         * Alias of `toUpper` that states the simple-mapping semantics in the
         * method name.
         *
         * @returns {this} the view, for chaining
         */
        applySimpleUpper() {
            charApplyCase(this.#state, charToUpper);
            return this;
        }

        /**
         * Apply the Unicode 16.0 simple lowercase mapping in place; see
         * `toUpper`.
         *
         * @returns {this} the view, for chaining
         */
        toLower() {
            charApplyCase(this.#state, charToLower);
            return this;
        }

        /** Alias of `toLower` that states the simple-mapping semantics. */
        applySimpleLower() {
            charApplyCase(this.#state, charToLower);
            return this;
        }

        /**
         * Build a new string. Allocates the result and bounded chunk
         * temporaries, not a string per code point.
         */
        toString() {
            return charToString(this.#state);
        }

        /** Copy the range into a new `Uint32Array` that does not alias. */
        toArray() {
            return charToArray(this.#state);
        }

        /** Snapshot alias of `toArray()`. */
        copy() {
            return charToArray(this.#state);
        }

        /** First view index whose code point is strictly equal to `value`, or `-1`. */
        indexOf(value) {
            charRequireBounds(this.#state);
            for (let i = 0; i < this.#state.length; i++) {
                if (this.#state.buffer[this.#state.start + i] === value) return i;
            }
            return -1;
        }

        /** Whether any code point is `value` under SameValueZero. */
        includes(value) {
            charRequireBounds(this.#state);
            for (let i = 0; i < this.#state.length; i++) {
                const item = this.#state.buffer[this.#state.start + i];
                if (item === value || (item !== item && value !== value)) return true;
            }
            return false;
        }

        /** Iterate code points in view order. */
        [symbolIterator]() {
            return charIterator(this.#state);
        }
    }

    /**
     * A read-only live view over Unicode code points in a caller-owned
     * `Uint32Array`. It has no in-place transforms; make a mutable
     * `CharSlice` over the same buffer to transform it.
     */
    class ReadOnlyCharSlice {
        #state;

        static {
            isReadOnlyCharSliceBrand = (value) => #state in value;
        }

        /** No index properties: use `at(index)`. */
        get [symbolToStringTag]() {
            return "ReadOnlyCharSlice";
        }

        /**
         * Create a read-only character view over `buffer[start..end)`.
         *
         * @throws {TypeError} when `buffer` is not a genuine `Uint32Array`
         * or a bound is not a number.
         * @throws {RangeError} when a bound is not an integer, is negative,
         * is reversed, or exceeds the buffer length.
         */
        constructor(buffer, start = 0, end = undefined) {
            if (buffer === CHAR_STATE) {
                this.#state = start;
                return;
            }
            this.#state = new CharState(buffer, start, end);
        }

        /**
         * Convert a string to a read-only character view; allocates one
         * code point buffer and a view over it.
         */
        static fromString(text) {
            return new ReadOnlyCharSlice(codePointsFromString(text));
        }

        /** Number of code points in the view; fixed at construction. */
        get length() {
            return this.#state.length;
        }

        /** Whether the view is empty. */
        get isEmpty() {
            return this.#state.length === 0;
        }

        /** Read the code point at view index `index`. */
        at(index) {
            return charAt(this.#state, index);
        }

        /** Create a nested read-only view over the same buffer range. */
        slice(start = 0, end = undefined) {
            const range = resolveRange(this.#state.length, start, end);
            return new ReadOnlyCharSlice(
                CHAR_STATE,
                charStateFrom(this.#state, this.#state.start + range.start, range.length),
            );
        }

        /**
         * Build a new string. Allocates the result and bounded chunk
         * temporaries, not a string per code point.
         */
        toString() {
            return charToString(this.#state);
        }

        /** Copy the range into a new `Uint32Array` that does not alias. */
        toArray() {
            return charToArray(this.#state);
        }

        /** Snapshot alias of `toArray()`. */
        copy() {
            return charToArray(this.#state);
        }

        /** First view index whose code point is strictly equal to `value`, or `-1`. */
        indexOf(value) {
            charRequireBounds(this.#state);
            for (let i = 0; i < this.#state.length; i++) {
                if (this.#state.buffer[this.#state.start + i] === value) return i;
            }
            return -1;
        }

        /** Whether any code point is `value` under SameValueZero. */
        includes(value) {
            charRequireBounds(this.#state);
            for (let i = 0; i < this.#state.length; i++) {
                const item = this.#state.buffer[this.#state.start + i];
                if (item === value || (item !== item && value !== value)) return true;
            }
            return false;
        }

        /** Iterate code points in view order. */
        [symbolIterator]() {
            return charIterator(this.#state);
        }
    }

    /**
     * Create a mutable live view over an Array or typed array.
     *
     * @param {Array|TypedArray} target the live target
     * @param {number} [start=0] first element index, inclusive
     * @param {number} [end=target.length] last element index, exclusive
     */
    function slice(target, start = 0, end = undefined) {
        return new Slice(target, start, end);
    }

    /** Create a read-only live view over an Array or typed array. */
    function readonlySlice(target, start = 0, end = undefined) {
        return new ReadOnlySlice(target, start, end);
    }

    /**
     * Create a mutable live view over a `Uint32Array` of code points, or from
     * a string (allocating a code-point buffer, like `CharSlice.fromString`).
     */
    function charSlice(buffer, start = 0, end = undefined) {
        if (typeof buffer === "string") {
            return new CharSlice(codePointsFromString(buffer), start, end);
        }
        return new CharSlice(buffer, start, end);
    }

    /**
     * Create a read-only live view over a `Uint32Array` of code points, or
     * from a string (allocating a code-point buffer).
     */
    function readonlyCharSlice(buffer, start = 0, end = undefined) {
        if (typeof buffer === "string") {
            return new ReadOnlyCharSlice(codePointsFromString(buffer), start, end);
        }
        return new ReadOnlyCharSlice(buffer, start, end);
    }

    /** True when `value` is any of the four slice view classes. */
    function isSlice(value) {
        try {
            return (
                isSliceBrand(value) ||
                isReadOnlySliceBrand(value) ||
                isCharSliceBrand(value) ||
                isReadOnlyCharSliceBrand(value)
            );
        } catch {
            return false;
        }
    }

    freeze(Slice.prototype);
    freeze(ReadOnlySlice.prototype);
    freeze(CharSlice.prototype);
    freeze(ReadOnlyCharSlice.prototype);

    return freeze({
        CharSlice,
        ReadOnlyCharSlice,
        ReadOnlySlice,
        Slice,
        charSlice,
        isSlice,
        readonlyCharSlice,
        readonlySlice,
        slice,
    });
}
