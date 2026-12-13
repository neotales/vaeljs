    // -------------------------------------------------------------------------
    // node:v8
    // -------------------------------------------------------------------------
    // V8 uses its native wire format. Lite uses a bounded, engine-local codec.
    function createV8Module() {
        function notImplemented(name) {
            throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", name + " is not implemented");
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
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
            },
            addDeserializeCallback(callback) {
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
            },
            setDeserializeMainFunction(callback) {
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
            },
        });

        function viewBytes(value) {
            const bytes = readViewSlice(value);
            if (bytes === null || isSharedArrayBuffer(taBufferOf(bytes))) {
                throw new TypeError("Expected a non-shared ArrayBuffer view");
            }
            return bytes;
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
                writeValue(value) { return this.#op("value", value); }
                releaseBuffer() { return Buffer.from(this.#op("release")); }
                transferArrayBuffer(id, arrayBuffer) { this.#op("transfer", arrayBuffer, id >>> 0); }
                writeUint32(value) { this.#op("uint32", undefined, value >>> 0); }
                writeUint64(hi, lo) { this.#op("uint64", undefined, hi >>> 0, lo >>> 0); }
                writeDouble(value) { this.#op("double", undefined, Number(value)); }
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
                transferArrayBuffer(id, arrayBuffer) { this.#op("transfer", arrayBuffer, id >>> 0); }
                getWireFormatVersion() { return this.#op("version"); }
                readUint32() { return this.#op("uint32"); }
                readUint64() { return this.#op("uint64"); }
                readDouble() { return this.#op("double"); }
                readRawBytes(length) {
                    if (!bootNumberIsSafeInteger(length) || length < 0) throw new RangeError("Invalid byte length");
                    return Buffer.from(this.#op("bytes", undefined, length));
                }
            }
            class DefaultDeserializer extends Deserializer {}
            return { Serializer, Deserializer, DefaultSerializer, DefaultDeserializer };
        }
        const classes = typeof host.v8Writer === "function" ? nativeClasses() : createLiteCloneClasses();
        const { Serializer, Deserializer } = classes;
        const DefaultSerializer = classes.DefaultSerializer ?? Serializer;
        const DefaultDeserializer = classes.DefaultDeserializer ?? Deserializer;

        return Object.freeze({
            startupSnapshot,
            Serializer,
            Deserializer,
            DefaultSerializer,
            DefaultDeserializer,
            cachedDataVersionTag() {
                return 0;
            },
            getHeapStatistics() {
                return { ...emptyHeapStatistics(), ...host.v8Heap?.() };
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
            getHeapSnapshot() {
                notImplemented("v8.getHeapSnapshot");
            },
            setFlagsFromString(flags) {
                if (typeof flags !== "string") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "flags must be a string");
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
        });
    }

    const v8Mod = createV8Module();
