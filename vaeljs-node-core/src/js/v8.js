    // -------------------------------------------------------------------------
    // node:v8
    // -------------------------------------------------------------------------
    // Named factory so the declaration is not a discarded expression (CodeQL
    // js/useless-expression). Heap counters are honest zeros: this runtime does
    // not expose a V8 heap sampler. Raw V8 wire serialize/deserialize throws
    // `ERR_NOT_IMPLEMENTED`. `startupSnapshot.isBuildingSnapshot()` is false and
    // `setFlagsFromString()` is a no-op so snapshot-gated packages take the
    // normal path.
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

        class Serializer {
            writeHeader() {}
            writeValue(_value) {
                notImplemented("v8.Serializer.writeValue");
            }
            releaseBuffer() {
                return new Uint8Array(0);
            }
            transferArrayBuffer(_id, _arrayBuffer) {}
            writeUint32(_value) {}
            writeUint64(_hi, _lo) {}
            writeDouble(_value) {}
            writeRawBytes(_bytes) {}
        }

        class Deserializer {
            readHeader() {
                return true;
            }
            readValue() {
                notImplemented("v8.Deserializer.readValue");
            }
            transferArrayBuffer(_id, _arrayBuffer) {}
            getWireFormatVersion() {
                return 0;
            }
            readUint32() {
                return 0;
            }
            readUint64() {
                return [0, 0];
            }
            readDouble() {
                return 0;
            }
            readRawBytes(_length) {
                return new Uint8Array(0);
            }
        }

        return Object.freeze({
            startupSnapshot,
            Serializer,
            Deserializer,
            cachedDataVersionTag() {
                return 0;
            },
            getHeapStatistics() {
                return emptyHeapStatistics();
            },
            getHeapSpaceStatistics() {
                return [];
            },
            getHeapCodeStatistics() {
                return {
                    code_and_metadata_size: 0,
                    bytecode_and_metadata_size: 0,
                    external_script_source_size: 0,
                    cpu_profiler_metadata_size: 0,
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
            serialize(_value) {
                notImplemented("v8.serialize");
            },
            deserialize(_buffer) {
                notImplemented("v8.deserialize");
            },
        });
    }

    const v8Mod = createV8Module();
