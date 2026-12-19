    // QuickJS wire format 1: a versioned stream of tagged values and raw
    // fields. Strings use UTF-16 to preserve lone surrogates. Reference ids
    // are implicit, assigned in encounter order before visiting children.
    //
    // Limits (NV8-14): 32 MiB output cap, depth 512, 1,048,576 references,
    // array length 4,194,304. All container state is read through
    // boot-captured intrinsics (NV8-01/NV8-02), never through overridable
    // guest accessors, iterators, or prototype methods.
    function createLiteCloneClasses() {
        const cap = 32 * 1024 * 1024;
        const maxDepth = 512;
        const maxReferences = 1048576;
        const maxArrayLength = 4194304;
        const defaultViews = Symbol();
        const viewNames = ["Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array",
            "Uint16Array", "Int32Array", "Uint32Array", "Float32Array", "Float64Array",
            "BigInt64Array", "BigUint64Array", "Float16Array", "DataView", "Buffer"];
        // Null-prototype twin for index-driven lookup: an out-of-range
        // byte can never walk (possibly guest-polluted) Array.prototype.
        const viewNamesByIndex = {
            __proto__: null,
            0: "Int8Array", 1: "Uint8Array", 2: "Uint8ClampedArray", 3: "Int16Array",
            4: "Uint16Array", 5: "Int32Array", 6: "Uint32Array", 7: "Float32Array",
            8: "Float64Array", 9: "BigInt64Array", 10: "BigUint64Array",
            11: "Float16Array", 12: "DataView", 13: "Buffer", length: 14,
        };
        const tag = {
            undefined: 0, null: 1, false: 2, true: 3, number: 4, bigint: 5, string: 6,
            reference: 7, object: 8, array: 9, date: 10, regexp: 11, map: 12, set: 13,
            buffer: 14, view: 15, error: 16, transferred: 17, viewBytes: 18,
            boxedNumber: 19, boxedString: 20, boxedBoolean: 21, boxedBigInt: 22,
        };
        // Boot-captured intrinsics (NV8-01, NV8-02). This factory runs at
        // bootstrap, before guest code can tamper with prototypes.
        const bufferFrom = Buffer.from;
        const bufferIsBuffer = Buffer.isBuffer;
        const dvSetUint16 = fnCallBind(DataView.prototype.setUint16);
        const dvGetUint16 = fnCallBind(DataView.prototype.getUint16);
        const dvSetFloat64 = fnCallBind(DataView.prototype.setFloat64);
        const dvGetFloat64 = fnCallBind(DataView.prototype.getFloat64);
        const bigintToString = fnCallBind(BigInt.prototype.toString);
        const dvSetUint32 = fnCallBind(DataView.prototype.setUint32);
        const NumberCtor = Number;
        const StringCtor = stringCoerce;
        const BooleanCtor = Boolean;
        const ObjectCtor = bootProtos.globalObject.Object;
        const hostUtf16Encode = typeof host.v8Utf16Encode === "function" ? host.v8Utf16Encode : null;
        const hostIsProxy = typeof host.v8IsProxy === "function"
            ? host.v8IsProxy
            : (typeof host.isProxy === "function" ? host.isProxy : null);
        // R3 H5: trap-free native predicates (QuickJS class checks on
        // Lite). A genuine Promise is rejected even with a throwing
        // `constructor` getter; a forged `@@toStringTag: "Module"`
        // plain object is NOT a module namespace and serializes as a
        // plain object, while a genuine namespace is rejected.
        const hostIsPromise = typeof host.v8IsPromise === "function" ? host.v8IsPromise : null;
        const hostIsModuleNamespace = typeof host.v8IsModuleNamespace === "function"
            ? host.v8IsModuleNamespace : null;
        const regExpProto = bootProtos.NativeRegExp.prototype;
        const isLittleEndian = new makeUint8Array(new bootProtos.typedArrayCtors.Uint16Array([0x1234]).buffer)[0] === 0x34;
        const mapGetIntrinsic = bootProtos.mapGetIntrinsic;
        const mapSetIntrinsic = bootProtos.mapSetIntrinsic;
        const mapHasIntrinsic = bootProtos.mapHasIntrinsic;
        const mapClearIntrinsic = fnCallBind(Map.prototype.clear);
        const dvGetUint32 = fnCallBind(DataView.prototype.getUint32);
        const setAddIntrinsic = bootProtos.setAddIntrinsic;
        // R2 M3/H5: boot-captured primordials and brand-check intrinsics.
        // Captured here (factory time) so guest tampering with globals,
        // prototypes, Math, or Symbol.hasInstance cannot redirect them.
        const mathMin = Math.min;
        const mathMax = Math.max;
        const mathFloor = Math.floor;
        const nativeMapCtor = bootProtos.NativeMap;
        const nativeDataViewCtor = bootProtos.NativeDataView;
        const nativeArrayCtor = bootProtos.NativeArray;
        const nativeDateCtor = bootProtos.NativeDate;
        const nativeBigIntCtor = bootProtos.NativeBigInt;
        const uint16ArrayCtor = bootProtos.typedArrayCtors.Uint16Array;
        const dvGetUint8 = fnCallBind(DataView.prototype.getUint8);
        const regExpTestIntrinsic = fnCallBind(RegExp.prototype.test);
        const digitPattern = /^-?[0-9a-f]+$/;
        const weakMapHasBrand = fnCallBind(WeakMap.prototype.has);
        const weakSetHasBrand = fnCallBind(WeakSet.prototype.has);
        // NOTE: factory-scope `Symbol` is the boot facade (its
        // `.prototype` is undefined on Lite), so brand intrinsics come
        // from deps/bootProtos captures instead of global lookups.
        const weakRefDerefBrand = typeof weakRefDeref === "function" ? weakRefDeref : null;
        const finalizationUnregisterBrand = typeof finalizationUnregister === "function"
            ? finalizationUnregister
            : null;
        const symbolValueOfBrand = typeof bootProtos.symbolValueOfIntrinsic === "function"
            ? bootProtos.symbolValueOfIntrinsic
            : null;
        const brandProbeKey = {};
        function hasBrand(brandFn, value, extra) {
            try {
                brandFn(value, extra);
                return true;
            } catch {
                return false;
            }
        }
        function isErrorBrand(value) {
            // Prototype-chain walk against the captured Error.prototype:
            // never consults (possibly tampered) @@hasInstance.
            try {
                const errorProto = bootProtos.NativeError.prototype;
                let current = value;
                for (let i = 0; i < 16; i += 1) {
                    current = getPrototypeOf(current);
                    if (current === null || current === undefined) return false;
                    if (current === errorProto) return true;
                }
                return false;
            } catch {
                return false;
            }
        }
        function indexOfViewName(type) {
            for (let i = 0; i < viewNames.length; i += 1) {
                if (viewNames[i] === type) return i;
            }
            return -1;
        }
        function dataDescriptor(value) {
            const desc = objectCreate(null);
            desc.value = value;
            desc.writable = true;
            desc.enumerable = false;
            desc.configurable = true;
            return desc;
        }
        function oversized() {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Invalid or oversized VaelJS clone data");
        }
        function invalidData() {
            throw new makeError("Unable to deserialize cloned data.");
        }
        function invalidVersion() {
            throw new makeError("Unable to deserialize cloned data due to invalid or unsupported version.");
        }
        function cloneValueError() {
            throw new makeError("Value could not be cloned.");
        }
        function invalidArgType(message) {
            return makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", message);
        }
        function bufferByteLengthOf(buffer) {
            try {
                return abByteLengthOf(buffer);
            } catch {
                try {
                    return sabByteLengthOf(buffer);
                } catch {
                    invalidData();
                }
            }
        }
        function checkArrayKey(key, length) {
            const index = +key;
            if (key === "length" || (index >= length && index < 0xffffffff
                && (index >>> 0) === index && stringCoerce(index) === key)) invalidData();
        }
        const bytesOf = (value) => {
            // NV8-16: SAB-backed views are accepted here; every consumer
            // copies the bytes synchronously (typed-array set / snapshot),
            // matching Node's copy semantics for serialize/deserialize.
            const bytes = readViewSlice(value);
            if (bytes === null) {
                throw invalidArgType("buffer must be a TypedArray or a DataView");
            }
            return bytes;
        };
        function regExpFlagsOf(value) {
            const getters = bootProtos.regExpFlagGetters;
            const letters = "dgimsuvy";
            let result = "";
            for (let i = 0; i < getters.length; i += 1) {
                if (getters[i] && getters[i](value)) result += letters[i];
            }
            return result;
        }

        class Serializer {
            #bytes = new makeUint8Array(256);
            #length = 0;
            #seen = new nativeMapCtor();
            #transfers = new nativeMapCtor();
            #transferByBuffer = new nativeMapCtor();
            #writing = false;
            #defaultViews;
            #dvCache = null;
            #dvBuffer = null;

            constructor(mode) { this.#defaultViews = mode === defaultViews; }
            #dataView() {
                const backing = taBufferOf(this.#bytes);
                if (this.#dvBuffer !== backing) {
                    this.#dvBuffer = backing;
                    this.#dvCache = new nativeDataViewCtor(backing);
                }
                return this.#dvCache;
            }
            #reserve(size) {
                const offset = this.#length;
                const end = offset + size;
                if (end > cap) oversized();
                if (end > this.#bytes.length) {
                    const next = new makeUint8Array(mathMin(cap, mathMax(end, this.#bytes.length * 2)));
                    typedArraySet(next, this.#bytes);
                    this.#bytes = next;
                }
                this.#length = end;
                return offset;
            }
            #byte(value) {
                // Reserving can replace the backing array; take its offset
                // before evaluating the assignment's receiver.
                const offset = this.#reserve(1);
                this.#bytes[offset] = value;
            }
            #string(value) {
                this.writeUint32(value.length);
                const offset = this.#reserve(value.length * 2);
                if (value.length >= 64 && hostUtf16Encode !== null) {
                    // NV8-04: bulk UTF-16LE encode in the native host op.
                    typedArraySet(this.#bytes, hostUtf16Encode(value), offset);
                    return;
                }
                const data = this.#dataView();
                for (let i = 0; i < value.length; i++) {
                    dvSetUint16(data, offset + 2 * i, bootStringCharCodeAt(value, i), true);
                }
            }
            writeHeader() { this.writeUint32(0x014c4a56); }
            writeUint32(value) {
                const offset = this.#reserve(4);
                dvSetUint32(this.#dataView(), offset, value, true);
            }
            writeUint64(hi, lo) { this.writeUint32(hi); this.writeUint32(lo); }
            writeDouble(value) {
                const offset = this.#reserve(8);
                dvSetFloat64(this.#dataView(), offset, value, true);
            }
            writeRawBytes(value) {
                const bytes = bytesOf(value);
                const offset = this.#reserve(taByteLengthOf(bytes));
                typedArraySet(this.#bytes, bytes, offset);
            }
            transferArrayBuffer(id, buffer) {
                if (!isRealArrayBuffer(buffer) || isSharedArrayBuffer(buffer)) {
                    throw invalidArgType("arrayBuffer must be an ArrayBuffer");
                }
                const key = id >>> 0;
                mapSetIntrinsic(this.#transfers, key, buffer);
                if (!mapHasIntrinsic(this.#transferByBuffer, buffer)) {
                    mapSetIntrinsic(this.#transferByBuffer, buffer, key);
                }
            }
            releaseBuffer() {
                if (this.#writing) oversized();
                const result = bufferFrom(taBufferOf(this.#bytes), 0, this.#length);
                this.#bytes = new makeUint8Array(256);
                this.#length = 0;
                mapClearIntrinsic(this.#seen);
                // NV8-09: do not retain transferred buffers across releases.
                mapClearIntrinsic(this.#transfers);
                mapClearIntrinsic(this.#transferByBuffer);
                this.#dvCache = null;
                this.#dvBuffer = null;
                return result;
            }
            writeValue(value) {
                if (this.#writing) oversized();
                this.#writing = true;
                // NV8-19: remember the stream position and reference
                // count so a failed write rolls back only its own
                // partial output; earlier writes (and their object
                // identities) stay intact, matching Node.
                const startLength = this.#length;
                const startReferences = bootProtos.mapSizeGet(this.#seen);
                try {
                    this.#value(value, 0);
                    return true;
                } catch (error) {
                    // R2 L3: zero the failed partial bytes so they are
                    // unreachable via a later releaseBuffer().buffer.
                    for (let i = startLength; i < this.#length; i += 1) {
                        this.#bytes[i] = 0;
                    }
                    this.#length = startLength;
                    const iter = bootProtos.mapEntriesIntrinsic(this.#seen);
                    const stale = objectCreate(null);
                    let staleLen = 0;
                    for (;;) {
                        const step = bootProtos.mapIterProtoNext(iter);
                        if (step.done) break;
                        if (step.value[1] >= startReferences) stale[staleLen++] = step.value[0];
                    }
                    for (let i = 0; i < staleLen; i += 1) {
                        bootProtos.mapDeleteIntrinsic(this.#seen, stale[i]);
                    }
                    throw error;
                } finally {
                    this.#writing = false;
                }
            }
            #value(rootValue, rootDepth) {
                // Iterative work stack (NV8-14): nested objects must
                // not consume one JS (and C) stack frame per level —
                // on macOS/Windows debug QuickJS builds 200 nested
                // objects overflow the 1 MiB C stack before the depth
                // cap is reached. Containers are driven by explicit
                // continuation frames (kind 1 object/array key, 2 map,
                // 3 set, 4 error); wire order and reference encounter
                // order are unchanged from the recursive form.
                const stack = objectCreate(null);
                let sp = 0;
                stack[sp++] = { __proto__: null, kind: 0, value: rootValue, depth: rootDepth };
                while (sp > 0) {
                    const task = stack[--sp];
                    delete stack[sp];
                    if (task.kind === 1) {
                        if (task.index < task.keys.length) {
                            const key = task.keys[task.index];
                            task.index += 1;
                            if (task.arrayLength !== undefined) checkArrayKey(key, task.arrayLength);
                            this.#string(key);
                            stack[sp++] = task;
                            stack[sp++] = { __proto__: null, kind: 0, value: task.value[key], depth: task.depth + 1 };
                        }
                        continue;
                    }
                    if (task.kind === 2) {
                        const step = bootProtos.mapIterProtoNext(task.iter);
                        if (step.done) {
                            if (task.count !== task.size) cloneValueError();
                            continue;
                        }
                        if (task.count >= task.size) cloneValueError();
                        task.count += 1;
                        stack[sp++] = task;
                        stack[sp++] = { __proto__: null, kind: 0, value: step.value[1], depth: task.depth + 1 };
                        stack[sp++] = { __proto__: null, kind: 0, value: step.value[0], depth: task.depth + 1 };
                        continue;
                    }
                    if (task.kind === 3) {
                        const step = bootProtos.setIterProtoNext(task.iter);
                        if (step.done) {
                            if (task.count !== task.size) cloneValueError();
                            continue;
                        }
                        if (task.count >= task.size) cloneValueError();
                        task.count += 1;
                        stack[sp++] = task;
                        stack[sp++] = { __proto__: null, kind: 0, value: step.value, depth: task.depth + 1 };
                        continue;
                    }
                    if (task.kind === 4) {
                        if (task.stage === 0) {
                            task.stage = 1;
                            stack[sp++] = task;
                            const stackValue = typeof task.value.stack === "string" ? task.value.stack : undefined;
                            stack[sp++] = { __proto__: null, kind: 0, value: stackValue, depth: task.depth + 1 };
                        } else {
                            stack[sp++] = { __proto__: null, kind: 0, value: task.value.cause, depth: task.depth + 1 };
                        }
                        continue;
                    }
                    const value = task.value;
                    const depth = task.depth;
                    if (depth > maxDepth) oversized();
                    if (value === null) { this.#byte(tag.null); continue; }
                    switch (typeof value) {
                        case "undefined": this.#byte(tag.undefined); continue;
                        case "boolean": this.#byte(value ? tag.true : tag.false); continue;
                        case "number": this.#byte(tag.number); this.writeDouble(value); continue;
                        case "bigint": this.#byte(tag.bigint); this.#string(bigintToString(value, 16)); continue;
                        case "string": this.#byte(tag.string); this.#string(value); continue;
                        case "object": break;
                        default: cloneValueError();
                    }
                    // NV8-03: proxies are rejected before any trap can run.
                    if (hostIsProxy !== null && hostIsProxy(value)) cloneValueError();
                    const existing = mapGetIntrinsic(this.#seen, value);
                    if (existing !== undefined) {
                        this.#byte(tag.reference); this.writeUint32(existing); continue;
                    }
                    if (bootProtos.mapSizeGet(this.#seen) >= maxReferences) oversized();
                    mapSetIntrinsic(this.#seen, value, bootProtos.mapSizeGet(this.#seen));
                    let arrayLength;
                    // R2 H5: genuine internal-slot brand checks. The old
                    // Object.prototype.toString dispatch read guest
                    // @@toStringTag (throwing getters broke legitimate Maps,
                    // and forged tags smuggled Promises/WeakMaps/etc. past
                    // the cloneability check as plain objects). Brand probes
                    // use captured intrinsic methods that throw on objects
                    // lacking the internal slot and never consult the tag.
                    if (isSharedArrayBuffer(value)) cloneValueError();
                    // R3 H5: native trap-free predicates; no `.then` brand
                    // probe (SpeciesConstructor / child promises) at all.
                    if (hostIsPromise !== null && hostIsPromise(value)) cloneValueError();
                    if (hasBrand(weakMapHasBrand, value, brandProbeKey)) cloneValueError();
                    if (hasBrand(weakSetHasBrand, value, brandProbeKey)) cloneValueError();
                    if (weakRefDerefBrand !== null && hasBrand(weakRefDerefBrand, value)) cloneValueError();
                    if (finalizationUnregisterBrand !== null
                        && hasBrand(finalizationUnregisterBrand, value, brandProbeKey)) cloneValueError();
                    if (hasBrand(symbolValueOfBrand, value)) cloneValueError();
                    if (hostIsModuleNamespace !== null && hostIsModuleNamespace(value)) cloneValueError();
                    let dateTime;
                    let isDateBrand = false;
                    try { dateTime = bootProtos.dateGetTimeIntrinsic(value); isDateBrand = true; } catch { dateTime = undefined; }
                    let regexpSource = null;
                    // R3 M3: RegExp.prototype itself must not serialize as
                    // a RegExp (its source getter returns "(?:)").
                    if (value !== regExpProto) {
                        try { regexpSource = bootProtos.regExpSourceGet(value); } catch { regexpSource = null; }
                    }
                    let mapSize = -1;
                    try { mapSize = bootProtos.mapSizeGet(value); } catch { mapSize = -1; }
                    let setSize = -1;
                    try { setSize = bootProtos.setSizeGet(value); } catch { setSize = -1; }
                    if (arrayIsArray(value)) {
                        arrayLength = value.length;
                        if (!bootNumberIsSafeInteger(arrayLength) || arrayLength < 0 || arrayLength > maxArrayLength) oversized();
                        this.#byte(tag.array); this.writeUint32(arrayLength);
                    } else if (isDateBrand) {
                        this.#byte(tag.date); this.writeDouble(dateTime); continue;
                    } else if (regexpSource !== null) {
                        this.#byte(tag.regexp);
                        this.#string(regexpSource);
                        this.#string(regExpFlagsOf(value));
                        continue;
                    } else if (mapSize >= 0) {
                        // NV8-01: internal size + intrinsic entries iterator,
                        // bounded to the captured size. The kind-2 frame
                        // advances it one entry at a time.
                        this.#byte(tag.map); this.writeUint32(mapSize);
                        stack[sp++] = {
                            __proto__: null,
                            kind: 2,
                            iter: bootProtos.mapEntriesIntrinsic(value),
                            count: 0,
                            size: mapSize,
                            depth,
                        };
                        continue;
                    } else if (setSize >= 0) {
                        this.#byte(tag.set); this.writeUint32(setSize);
                        stack[sp++] = {
                            __proto__: null,
                            kind: 3,
                            iter: bootProtos.setValuesIntrinsic(value),
                            count: 0,
                            size: setSize,
                            depth,
                        };
                        continue;
                    } else if (isRealArrayBuffer(value)) {
                        // NV8-07: O(1) reverse transfer lookup.
                        const transferId = mapGetIntrinsic(this.#transferByBuffer, value);
                        if (transferId !== undefined) {
                            this.#byte(tag.transferred); this.writeUint32(transferId); continue;
                        }
                        const bytes = new makeUint8Array(value);
                        this.#byte(tag.buffer); this.writeUint32(bytes.length); this.writeRawBytes(bytes);
                        continue;
                    } else if (bootArrayBufferIsView(value)) {
                        const type = bufferIsBuffer(value) ? "Buffer" : taTagOf(value) ?? "DataView";
                        const dataView = type === "DataView";
                        const index = indexOfViewName(type);
                        if (index < 0) cloneValueError();
                        const length = dataView ? dvByteLengthOf(value) : taByteLengthOf(value);
                        if (this.#defaultViews) {
                            // Like Node's DefaultSerializer, never include bytes
                            // outside the visible view (e.g. pooled Buffer data).
                            this.#byte(tag.viewBytes); this.#byte(index);
                            this.writeUint32(length);
                            this.writeRawBytes(value);
                        } else {
                            this.#byte(tag.view); this.#byte(index);
                            this.writeUint32(dataView ? dvByteOffsetOf(value) : taByteOffsetOf(value));
                            this.writeUint32(length);
                            stack[sp++] = {
                                __proto__: null,
                                kind: 0,
                                value: dataView ? dvBufferOf(value) : taBufferOf(value),
                                depth: depth + 1,
                            };
                        }
                        continue;
                    } else if (isErrorBrand(value)) {
                        this.#byte(tag.error); this.#string(stringCoerce(value.name)); this.#string(stringCoerce(value.message));
                        stack[sp++] = { __proto__: null, kind: 4, value, depth, stage: 0 };
                        continue;
                    } else {
                        // NV8-13: boxed primitives via captured valueOf brand
                        // probes (throwing valueOf = not that boxed type).
                        try {
                            const prim = bootProtos.numberValueOfIntrinsic(value);
                            this.#byte(tag.boxedNumber); this.writeDouble(prim); continue;
                        } catch { /* not a boxed Number */ }
                        try {
                            const prim = bootProtos.stringValueOfIntrinsic(value);
                            this.#byte(tag.boxedString); this.#string(prim); continue;
                        } catch { /* not a boxed String */ }
                        try {
                            const prim = bootProtos.booleanValueOfIntrinsic(value);
                            this.#byte(tag.boxedBoolean); this.writeUint32(prim ? 1 : 0); continue;
                        } catch { /* not a boxed Boolean */ }
                        try {
                            const prim = bootProtos.bigintValueOfIntrinsic(value);
                            this.#byte(tag.boxedBigInt); this.#string(bigintToString(prim, 16)); continue;
                        } catch { /* not a boxed BigInt */ }
                        // NV8-12: any remaining object (class instances,
                        // null-prototype, cross-realm) clones as a plain bag
                        // of own enumerable string-keyed properties.
                        this.#byte(tag.object);
                    }
                    const keys = objectKeys(value);
                    this.writeUint32(keys.length);
                    stack[sp++] = { __proto__: null, kind: 1, keys, index: 0, value, depth, arrayLength };
                }
            }
        }

        function createView(name, buffer, offset, length) {
            if (!isRealArrayBuffer(buffer)
                || !numberIsInteger(offset) || !numberIsInteger(length)
                || offset < 0 || length < 0
                || offset + length > bufferByteLengthOf(buffer)) invalidData();
            if (name === "Buffer") return bufferFrom(buffer, offset, length);
            if (name === "DataView") return new nativeDataViewCtor(buffer, offset, length);
            const Ctor = bootProtos.typedArrayCtors[name];
            if (!Ctor || offset % Ctor.BYTES_PER_ELEMENT !== 0 || length % Ctor.BYTES_PER_ELEMENT !== 0) invalidData();
            return new Ctor(buffer, offset, length / Ctor.BYTES_PER_ELEMENT);
        }

        class Deserializer {
            #data;
            #offset = 0;
            #version = 0;
            #seen = objectCreate(null);
            #seenLen = 0;
            #transfers = new nativeMapCtor();
            constructor(buffer) {
                const bytes = bytesOf(buffer);
                const length = taByteLengthOf(bytes);
                if (length > cap) oversized();
                // Snapshot the whole input (NV8-09, retained deliberately):
                // the deserializer must not observe later mutations of a
                // caller-held or SAB-backed buffer (TOCTOU safety).
                const snapshot = new makeUint8Array(length);
                typedArraySet(snapshot, bytes);
                this.#data = new nativeDataViewCtor(taBufferOf(snapshot));
            }
            #take(size, fail) {
                const offset = this.#offset;
                if (!numberIsInteger(size) || size < 0 || size > dvByteLengthOf(this.#data) - offset) {
                    if (fail) fail();
                    invalidData();
                }
                this.#offset += size;
                return offset;
            }
            #byte() { return dvGetUint8(this.#data, this.#take(1)); }
            #count(minimumBytes) {
                const count = this.readUint32();
                if (count > mathFloor((dvByteLengthOf(this.#data) - this.#offset) / minimumBytes)) invalidData();
                return count;
            }
            #string() {
                const length = this.#count(2);
                const start = this.#take(2 * length);
                if (length === 0) return "";
                // NV8-04: bulk decode through a Uint16Array copy and
                // batched String.fromCharCode, no per-unit DataView reads.
                const units = new uint16ArrayCtor(length);
                const unitBytes = new makeUint8Array(taBufferOf(units));
                typedArraySet(unitBytes, new makeUint8Array(dvBufferOf(this.#data), start, length * 2));
                if (!isLittleEndian) {
                    for (let i = 0; i < unitBytes.length; i += 2) {
                        const tmp = unitBytes[i];
                        unitBytes[i] = unitBytes[i + 1];
                        unitBytes[i + 1] = tmp;
                    }
                }
                let result = "";
                for (let i = 0; i < length; i += 8192) {
                    const end = mathMin(i + 8192, length);
                    const batch = i === 0 && end === length
                        ? units
                        : new uint16ArrayCtor(taBufferOf(units), i * 2, end - i);
                    result += reflectApplyIntrinsic(stringFromCharCode, null, batch);
                }
                return result;
            }
            #readBacking(length) {
                const result = new makeUint8Array(length);
                typedArraySet(result, new makeUint8Array(dvBufferOf(this.#data), this.#take(length), length));
                return taBufferOf(result);
            }
            readHeader() {
                if (this.readUint32() !== 0x014c4a56) invalidVersion();
                this.#version = 1;
                return true;
            }
            getWireFormatVersion() { return this.#version; }
            readUint32() {
                return dvGetUint32(this.#data, this.#take(4, () => { throw new makeError("ReadUint32() failed"); }), true);
            }
            readUint64() {
                const offset = this.#take(8, () => { throw new makeError("ReadUint64() failed"); });
                return [dvGetUint32(this.#data, offset, true), dvGetUint32(this.#data, offset + 4, true)];
            }
            readDouble() {
                return dvGetFloat64(this.#data, this.#take(8, () => { throw new makeError("ReadDouble() failed"); }), true);
            }
            readRawBytes(length) {
                const offset = this.#take(length, () => { throw new makeError("ReadRawBytes() failed"); });
                // R2 H5: return a fresh copied Buffer; never a zero-copy
                // view aliasing this.#data.buffer (mutation would corrupt
                // the deserializer's remaining input).
                const copy = new makeUint8Array(length);
                typedArraySet(copy, new makeUint8Array(dvBufferOf(this.#data), offset, length));
                return bufferFrom(taBufferOf(copy), 0, length);
            }
            transferArrayBuffer(id, buffer) {
                if (!isRealArrayBuffer(buffer)) {
                    throw invalidArgType("arrayBuffer must be an ArrayBuffer or SharedArrayBuffer");
                }
                mapSetIntrinsic(this.#transfers, id >>> 0, buffer);
            }
            readValue() { return this.#value(0); }
            #value(rootDepth) {
                // Iterative counterpart of the serializer's work stack
                // (NV8-14): containers are created and registered in
                // #seen before their children are read (so cyclic
                // references resolve exactly as in the recursive form),
                // then explicit frames collect each child as it
                // completes: obj/array defineDataProp per key, map pairs
                // key-then-value, set adds, error defines stack/cause,
                // view creates the view once its buffer has decoded.
                // Depth is still enforced per read at maxDepth.
                const stack = objectCreate(null);
                let sp = 0;
                let depth = rootDepth;
                let completed;
                let reading = true;
                const advance = (frame) => {
                    if (frame.kind === "obj") {
                        if (frame.index >= frame.count) return false;
                        frame.key = this.#string();
                        if (frame.arrayLength !== undefined) checkArrayKey(frame.key, frame.arrayLength);
                        frame.index += 1;
                        depth = frame.depth + 1;
                        return true;
                    }
                    if (frame.kind === "map") {
                        if (frame.stage === 0 && frame.index >= frame.count) return false;
                        depth = frame.depth + 1;
                        return true;
                    }
                    if (frame.kind === "set") {
                        if (frame.index >= frame.count) return false;
                        depth = frame.depth + 1;
                        return true;
                    }
                    depth = frame.depth + 1;
                    return true;
                };
                while (true) {
                    if (!reading) {
                        if (sp === 0) return completed;
                        const frame = stack[sp - 1];
                        if (frame.kind === "obj") {
                            defineDataProp(frame.result, frame.key, completed);
                            if (advance(frame)) { reading = true; continue; }
                            delete stack[--sp];
                            completed = frame.result;
                            continue;
                        }
                        if (frame.kind === "map") {
                            if (frame.stage === 0) {
                                frame.key = completed;
                                frame.stage = 1;
                                depth = frame.depth + 1;
                                reading = true;
                                continue;
                            }
                            mapSetIntrinsic(frame.result, frame.key, completed);
                            frame.key = undefined;
                            frame.stage = 0;
                            frame.index += 1;
                            if (advance(frame)) { reading = true; continue; }
                            delete stack[--sp];
                            completed = frame.result;
                            continue;
                        }
                        if (frame.kind === "set") {
                            setAddIntrinsic(frame.result, completed);
                            frame.index += 1;
                            if (advance(frame)) { reading = true; continue; }
                            delete stack[--sp];
                            completed = frame.result;
                            continue;
                        }
                        if (frame.kind === "error") {
                            if (frame.stage === 0) {
                                if (completed !== undefined) {
                                    objectDefineProperty(frame.result, "stack", dataDescriptor(completed));
                                }
                                frame.stage = 1;
                                depth = frame.depth + 1;
                                reading = true;
                                continue;
                            }
                            if (completed !== undefined) {
                                objectDefineProperty(frame.result, "cause", dataDescriptor(completed));
                            }
                            delete stack[--sp];
                            completed = frame.result;
                            continue;
                        }
                        // view frame: buffer child just completed.
                        const viewResult = createView(frame.name, completed, frame.offset, frame.length);
                        this.#seen[frame.id] = viewResult;
                        completed = viewResult;
                        delete stack[--sp];
                        continue;
                    }
                    if (depth > maxDepth) oversized();
                    const type = this.#byte();
                    switch (type) {
                        case tag.undefined: completed = undefined; reading = false; continue;
                        case tag.null: completed = null; reading = false; continue;
                        case tag.false: completed = false; reading = false; continue;
                        case tag.true: completed = true; reading = false; continue;
                        case tag.number: completed = this.readDouble(); reading = false; continue;
                        case tag.string: completed = this.#string(); reading = false; continue;
                        case tag.bigint: {
                            const digits = this.#string();
                            if (!regExpTestIntrinsic(digitPattern, digits)) invalidData();
                            completed = digits[0] === "-" ? -nativeBigIntCtor("0x" + stringSlice(digits, 1)) : nativeBigIntCtor("0x" + digits);
                            reading = false;
                            continue;
                        }
                        case tag.reference: {
                            const refId = this.readUint32();
                            if (!(refId >= 0 && refId < this.#seenLen) || this.#seen[refId] === undefined) invalidData();
                            completed = this.#seen[refId];
                            reading = false;
                            continue;
                        }
                        case tag.boxedNumber: completed = this.#boxed(depth, new NumberCtor(this.readDouble())); reading = false; continue;
                        case tag.boxedString: completed = this.#boxed(depth, new StringCtor(this.#string())); reading = false; continue;
                        case tag.boxedBoolean: {
                            const flag = this.readUint32();
                            if (flag > 1) invalidData();
                            completed = this.#boxed(depth, new BooleanCtor(flag === 1));
                            reading = false;
                            continue;
                        }
                        case tag.boxedBigInt: {
                            const digits = this.#string();
                            if (!regExpTestIntrinsic(digitPattern, digits)) invalidData();
                            const prim = digits[0] === "-" ? -nativeBigIntCtor("0x" + stringSlice(digits, 1)) : nativeBigIntCtor("0x" + digits);
                            completed = this.#boxed(depth, ObjectCtor(prim));
                            reading = false;
                            continue;
                        }
                    }
                    if (this.#seenLen >= maxReferences) oversized();
                    const id = this.#seenLen;
                    this.#seenLen += 1;
                    const save = (value) => (this.#seen[id] = value);
                    switch (type) {
                        case tag.object:
                        case tag.array: {
                            const length = type === tag.array ? this.readUint32() : undefined;
                            if (length > maxArrayLength) oversized();
                            const result = save(length === undefined ? {} : new nativeArrayCtor(length));
                            const count = this.#count(5);
                            const frame = { __proto__: null, kind: "obj", result, count, index: 0, arrayLength: length, depth, key: undefined };
                            stack[sp++] = frame;
                            if (advance(frame)) {
                                reading = true;
                            } else {
                                delete stack[--sp];
                                completed = result;
                                reading = false;
                            }
                            continue;
                        }
                        case tag.date: completed = save(new nativeDateCtor(this.readDouble())); reading = false; continue;
                        case tag.regexp: completed = save(new bootProtos.NativeRegExp(this.#string(), this.#string())); reading = false; continue;
                        case tag.map: {
                            const result = save(new bootProtos.NativeMap());
                            const count = this.#count(2);
                            const frame = { __proto__: null, kind: "map", result, count, index: 0, stage: 0, key: undefined, depth };
                            stack[sp++] = frame;
                            if (advance(frame)) {
                                reading = true;
                            } else {
                                delete stack[--sp];
                                completed = result;
                                reading = false;
                            }
                            continue;
                        }
                        case tag.set: {
                            const result = save(new bootProtos.NativeSet());
                            const count = this.#count(1);
                            const frame = { __proto__: null, kind: "set", result, count, index: 0, depth };
                            stack[sp++] = frame;
                            if (advance(frame)) {
                                reading = true;
                            } else {
                                delete stack[--sp];
                                completed = result;
                                reading = false;
                            }
                            continue;
                        }
                        case tag.buffer: completed = save(this.#readBacking(this.#count(1))); reading = false; continue;
                        case tag.transferred: {
                            const buffer = mapGetIntrinsic(this.#transfers, this.readUint32());
                            if (buffer === undefined) invalidData();
                            completed = save(buffer);
                            reading = false;
                            continue;
                        }
                        case tag.view: {
                            const viewIdx = this.#byte();
                            if (!(viewIdx >= 0 && viewIdx < viewNamesByIndex.length)) invalidData();
                            const name = viewNamesByIndex[viewIdx];
                            const offset = this.readUint32();
                            const length = this.readUint32();
                            stack[sp++] = { __proto__: null, kind: "view", id, name, offset, length, depth };
                            depth = depth + 1;
                            reading = true;
                            continue;
                        }
                        case tag.viewBytes: {
                            const viewIdx = this.#byte();
                            if (!(viewIdx >= 0 && viewIdx < viewNamesByIndex.length)) invalidData();
                            const name = viewNamesByIndex[viewIdx];
                            const length = this.#count(1);
                            completed = save(createView(name, this.#readBacking(length), 0, length));
                            reading = false;
                            continue;
                        }
                        case tag.error: {
                            const name = this.#string();
                            const Ctor = bootProtos.cloneErrorCtors[name] ?? makeError;
                            const result = save(new Ctor(this.#string()));
                            stack[sp++] = { __proto__: null, kind: "error", result, stage: 0, depth };
                            depth = depth + 1;
                            reading = true;
                            continue;
                        }
                        default: invalidData();
                    }
                }
            }
            // Registers a boxed primitive in the reference table (NV8-13).
            // Boxed values cannot participate in cycles through children
            // (they have no cloned children), so a plain save suffices;
            // the wrapper keeps the switch above table-driven.
            #boxed(_depth, value) {
                if (this.#seenLen >= maxReferences) oversized();
                this.#seen[this.#seenLen++] = value;
                return value;
            }
        }
        class DefaultSerializer extends Serializer {
            constructor() { super(defaultViews); }
        }
        class DefaultDeserializer extends Deserializer {}
        return { Serializer, Deserializer, DefaultSerializer, DefaultDeserializer };
    }
