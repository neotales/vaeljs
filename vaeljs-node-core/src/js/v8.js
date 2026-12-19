    // -------------------------------------------------------------------------
    // node:v8
    // -------------------------------------------------------------------------
    // V8 uses its native wire format, emitted at wire version 15 so Node
    // v26 deserializers can read VaelJS output for the common tag set.
    // Lite uses a bounded, engine-local codec (see v8_clone.js).
    function createV8Module() {
        // Boot-captured intrinsics (NV8-02): guest code runs after this
        // factory, so capturing Buffer.from here makes serialization
        // immune to later `Buffer.from = ...` reassignment.
        const bufferFrom = Buffer.from;
        // R3 M3: factory-time captures (this factory runs at bootstrap,
        // before guest code) for the numeric coercion/finiteness checks
        // below; the shared deps do not scope these names into this
        // module factory on both engines.
        const numberCoerce = Number;
        const numberIsFinite = Number.isFinite;
        const MAX_SERIALIZED_BYTES = 32 * 1024 * 1024;
        function bufferFromBytes(bytes) {
            // Zero-copy wrap of the exact-sized backing store returned by
            // the native op (NV8-09): Buffer.from(buffer, offset, length)
            // shares memory instead of copying the whole payload. Geometry
            // comes from boot-captured typed-array accessors, never from
            // overridable prototype getters (R2 M3).
            return bufferFrom(taBufferOf(bytes), taByteOffsetOf(bytes), taByteLengthOf(bytes));
        }
        function notImplemented(name) {
            throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", name + " is not implemented");
        }
        function invalidArgType(message) {
            return makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", message);
        }
        function oversizedError() {
            return makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                "Serialized value exceeds the 32 MiB limit",
            );
        }
        function emptyHeapStatistics() {
            return {
                total_heap_size: 0,
                total_heap_size_executable: 0,
                total_physical_size: 0,
                total_available_size: 0,
                used_heap_size: 0,
                heap_size_limit: 0,
                malloced_memory: 0,
                peak_malloced_memory: 0,
                does_zap_garbage: 0,
                number_of_native_contexts: 0,
                number_of_detached_contexts: 0,
                total_global_handles_size: 0,
                used_global_handles_size: 0,
                external_memory: 0,
            };
        }

        const startupSnapshot = Object.freeze({
            isBuildingSnapshot() {
                return false;
            },
            addSerializeCallback(callback) {
                if (typeof callback !== "function") {
                    throw invalidArgType("callback must be a function");
                }
                // NV8-17: Node throws when not building a snapshot.
                throw makeNodeError(
                    makeError,
                    "ERR_NOT_BUILDING_SNAPSHOT",
                    "Operation cannot be invoked when not building startup snapshot",
                );
            },
            addDeserializeCallback(callback) {
                if (typeof callback !== "function") {
                    throw invalidArgType("callback must be a function");
                }
                throw makeNodeError(
                    makeError,
                    "ERR_NOT_BUILDING_SNAPSHOT",
                    "Operation cannot be invoked when not building startup snapshot",
                );
            },
            setDeserializeMainFunction(callback) {
                if (typeof callback !== "function") {
                    throw invalidArgType("callback must be a function");
                }
                throw makeNodeError(
                    makeError,
                    "ERR_NOT_BUILDING_SNAPSHOT",
                    "Operation cannot be invoked when not building startup snapshot",
                );
            },
        });

        function viewBytes(value) {
            // NV8-16: SharedArrayBuffer-backed views are accepted for
            // copy-only paths (serialize, writeRawBytes, deserialize
            // input snapshot), matching Node. The native reader copies
            // its input at construction and Lite snapshots in its
            // constructor, so no shared-memory TOCTOU window remains.
            const bytes = readViewSlice(value);
            if (bytes === null) {
                throw invalidArgType("buffer must be a TypedArray or a DataView");
            }
            return bytes;
        }

        function preflightOversize(value) {
            // NV8-08: cheap top-level upper bounds rejected before the
            // native serializer allocates the serialized form.
            try {
                if (typeof value === "string") return value.length > MAX_SERIALIZED_BYTES;
                if (value === null || typeof value !== "object") return false;
                if (isRealArrayBuffer(value) && !isSharedArrayBuffer(value)) {
                    return abByteLengthOf(value) > MAX_SERIALIZED_BYTES;
                }
                if (bootArrayBufferIsView(value)) {
                    let length;
                    try {
                        length = dvByteLengthOf(value);
                    } catch {
                        length = taByteLengthOf(value);
                    }
                    return length > MAX_SERIALIZED_BYTES;
                }
                if (arrayIsArray(value)) return value.length > MAX_SERIALIZED_BYTES;
            } catch {
                return false;
            }
            try {
                if (bootProtos.mapSizeGet(value) > MAX_SERIALIZED_BYTES) return true;
            } catch {
                // Not a Map.
            }
            try {
                if (bootProtos.setSizeGet(value) > MAX_SERIALIZED_BYTES) return true;
            } catch {
                // Not a Set (or a hostile size getter): let the native
                // serializer be the arbiter.
            }
            return false;
        }

        function nativeClasses() {
            const bufferPrototype = Buffer.prototype;
            const defaultViews = Symbol();
            class Serializer {
                #handle;
                constructor(mode) { this.#handle = host.v8Writer(bufferPrototype, mode === defaultViews); }
                #op(action, value, first = 0, second = 0) {
                    return host.v8Clone(this.#handle, action, value, first, second);
                }
                writeHeader() { this.#op("header"); }
                writeValue(value) {
                    if (preflightOversize(value)) throw oversizedError();
                    return this.#op("value", value);
                }
                releaseBuffer() { return bufferFromBytes(this.#op("release")); }
                transferArrayBuffer(id, arrayBuffer) {
                    if (!isRealArrayBuffer(arrayBuffer) || isSharedArrayBuffer(arrayBuffer)) {
                        throw invalidArgType("arrayBuffer must be an ArrayBuffer");
                    }
                    this.#op("transfer", arrayBuffer, id >>> 0);
                }
                writeUint32(value) { this.#op("uint32", undefined, value >>> 0); }
                writeUint64(hi, lo) { this.#op("uint64", undefined, hi >>> 0, lo >>> 0); }
                writeDouble(value) { this.#op("double", undefined, numberCoerce(value)); }
                writeRawBytes(bytes) { this.#op("bytes", viewBytes(bytes)); }
            }
            class DefaultSerializer extends Serializer {
                constructor() { super(defaultViews); }
            }
            class Deserializer {
                #handle;
                constructor(buffer) { this.#handle = host.v8Reader(viewBytes(buffer), bufferPrototype); }
                #op(action, value, first = 0) { return host.v8Clone(this.#handle, action, value, first, 0); }
                readHeader() { return this.#op("header"); }
                readValue() { return this.#op("value"); }
                transferArrayBuffer(id, arrayBuffer) {
                    if (!isRealArrayBuffer(arrayBuffer)) {
                        throw invalidArgType("arrayBuffer must be an ArrayBuffer or SharedArrayBuffer");
                    }
                    this.#op("transfer", arrayBuffer, id >>> 0);
                }
                getWireFormatVersion() { return this.#op("version"); }
                readUint32() { return this.#op("uint32"); }
                readUint64() { return this.#op("uint64"); }
                readDouble() { return this.#op("double"); }
                readRawBytes(length) {
                    if (!bootNumberIsSafeInteger(length) || length < 0) {
                        throw new makeError("ReadRawBytes() failed");
                    }
                    return bufferFromBytes(this.#op("bytes", undefined, length));
                }
            }
            class DefaultDeserializer extends Deserializer {}
            return { Serializer, Deserializer, DefaultSerializer, DefaultDeserializer };
        }
        const classes = typeof host.v8Writer === "function" ? nativeClasses() : createLiteCloneClasses();
        const { Serializer, Deserializer } = classes;
        const DefaultSerializer = classes.DefaultSerializer ?? Serializer;
        const DefaultDeserializer = classes.DefaultDeserializer ?? Deserializer;

        function getHeapStatisticsImpl() {
            return { ...emptyHeapStatistics(), ...host.v8Heap?.() };
        }

        class GCProfiler {}
        const promiseHooks = {
            createHook(hooks) {
                void hooks;
                return {
                    enable() { return this; },
                    disable() { return this; },
                };
            },
            onInit() {},
            onBefore() {},
            onAfter() {},
            onSettled() {},
        };

        // NV8-20: Node's module object is extensible; do not freeze it.
        return {
            startupSnapshot,
            Serializer,
            Deserializer,
            DefaultSerializer,
            DefaultDeserializer,
            GCProfiler,
            promiseHooks,
            cachedDataVersionTag() {
                return 0;
            },
            getHeapStatistics() {
                return getHeapStatisticsImpl();
            },
            getHeapSpaceStatistics() {
                return host.v8Spaces?.() ?? [];
            },
            getHeapCodeStatistics() {
                return {
                    code_and_metadata_size: 0,
                    bytecode_and_metadata_size: 0,
                    external_script_source_size: 0,
                    cpu_profiler_metadata_size: 0,
                    ...host.v8Code?.(),
                };
            },
            getCppHeapStatistics() {
                const heap = getHeapStatisticsImpl();
                return {
                    committed_size_bytes: heap.total_heap_size,
                    resident_size_bytes: heap.total_heap_size,
                    used_size_bytes: heap.used_heap_size,
                    space_statistics: [],
                    type_names: [],
                    detail_level: "detailed",
                };
            },
            getHeapSnapshot() {
                notImplemented("v8.getHeapSnapshot");
            },
            writeHeapSnapshot() {
                notImplemented("v8.writeHeapSnapshot");
            },
            queryObjects(constructor) {
                if (typeof constructor !== "function") {
                    throw invalidArgType('The "constructor" argument must be of type function');
                }
                notImplemented("v8.queryObjects");
            },
            setHeapSnapshotNearHeapLimit(limit) {
                if (typeof limit !== "number") {
                    throw invalidArgType('The "limit" argument must be of type number');
                }
                if (!numberIsFinite(limit) || limit < 0) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", 'The "limit" argument must be a non-negative number');
                }
            },
            setHeapProfileNearHeapLimit(limit, callback) {
                if (typeof limit !== "number") {
                    throw invalidArgType('The "limit" argument must be of type number');
                }
                if (callback !== undefined && typeof callback !== "function") {
                    throw invalidArgType('The "callback" argument must be of type function');
                }
            },
            startCpuProfile(options) {
                if (options !== undefined && (options === null || typeof options !== "object")) {
                    throw invalidArgType('The "options" argument must be of type object');
                }
                notImplemented("v8.startCpuProfile");
            },
            startHeapProfile() {
                notImplemented("v8.startHeapProfile");
            },
            isStringOneByteRepresentation(content) {
                if (typeof content !== "string") {
                    throw invalidArgType('The "content" argument must be of type string');
                }
                for (let i = 0; i < content.length; i += 1) {
                    if (bootStringCharCodeAt(content, i) > 0xff) return false;
                }
                return true;
            },
            setFlagsFromString(flags) {
                if (typeof flags !== "string") {
                    throw invalidArgType("flags must be a string");
                }
            },
            takeCoverage() {},
            stopCoverage() {},
            serialize(value) {
                const writer = new DefaultSerializer();
                writer.writeHeader();
                writer.writeValue(value);
                return writer.releaseBuffer();
            },
            deserialize(buffer) {
                const reader = new DefaultDeserializer(buffer);
                reader.readHeader();
                return reader.readValue();
            },
        };
    }

    const v8Mod = createV8Module();
