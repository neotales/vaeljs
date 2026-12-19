    // -------------------------------------------------------------------------
    // node:ffi (native only; enabled by the `node-ffi` Cargo feature)
    // -------------------------------------------------------------------------
    let ffiMod = null;

    {
        const hostFfiOpen = typeof host.ffiOpen === "function" ? host.ffiOpen : null;
        const ffiEnabled = hostFfiOpen !== null;

        if (ffiEnabled) {
            const hostFfiCheckAccess = host.ffiCheckAccess;
            const hostFfiSuffix = host.ffiSuffix;
            const hostFfiClose = host.ffiClose;
            const hostFfiSymbol = host.ffiSymbol;
            const hostFfiCall = host.ffiCall;
            const hostFfiRead = host.ffiRead;
            const hostFfiWrite = host.ffiWrite;
            const hostFfiExportBytes = host.ffiExportBytes;
            const hostFfiToString = host.ffiToString;
            const hostFfiToArrayBuffer = host.ffiToArrayBuffer;
            const hostFfiGetRawPointer = host.ffiGetRawPointer;
            const hostFfiRegisterCallback = host.ffiRegisterCallback;
            const hostFfiUnregisterCallback = host.ffiUnregisterCallback;
            const hostFfiRefCallbackCheck = host.ffiRefCallbackCheck;
            const hostFfiRefCallback = host.ffiRefCallback;
            const hostFfiUnrefCallback = host.ffiUnrefCallback;

            // Captured at bootstrap so later prototype mutation cannot change
            // validation behaviour. This group evaluates lazily (first
            // `node:ffi` import), possibly after user code ran, so the
            // captures must come from the eager core factory deps, never
            // from live properties read here (NFFI-04).
            const bootBufferIsBuffer = typeof _bootBufferIsBuffer === "function"
                ? _bootBufferIsBuffer
                : Buffer.isBuffer;
            const bootArrayJoin = bootProtos.arrayJoinIntrinsic;
            const bootArraySplice = bootProtos.arraySpliceIntrinsic;
            const ffiCharSigned = host.ffiCharSigned !== false;

            // A WeakMap keeps `Object.getOwnPropertyNames(library)` limited to
            // the two documented properties (`path` and `symbols`).
            const libraryState = new makeWeakMap();
            // H4: the finalizer is registered on `state` (not on the
            // `DynamicLibrary` wrapper) with `state` as the unregister
            // token. `state` is kept alive only by the WeakMap entry
            // for the library and by each callable closure
            // (`createCallable(..., state)`); there is deliberately NO
            // strong handle -> state map. When the library AND every
            // extracted callable become unreachable, `state` is
            // collected and the finalizer receives the handle and
            // closes it cleanly (NFFI-09).
            let dynamicLibraryFinalizer = null;
            function registerLibraryFinalizer(state, handle) {
                if (typeof NativeFinalizationRegistry !== "function"
                    || typeof finalizationRegister !== "function") {
                    return;
                }
                if (dynamicLibraryFinalizer === null) {
                    dynamicLibraryFinalizer = new NativeFinalizationRegistry(
                        (closedHandle) => {
                            try {
                                hostFfiClose(closedHandle);
                            } catch (_err) {
                                // Already closed natively; nothing to do.
                            }
                        },
                    );
                }
                finalizationRegister(dynamicLibraryFinalizer, state, handle, state);
            }
            const MAX_FFI_BYTES = 64 * 1024 * 1024;

            const canonicalTypes = objectCreate(null);
            const aliasTypes = objectCreate(null);
            const registerType = (name) => {
                canonicalTypes[name] = name;
            };
            const ffiTypeNames = [
                "void",
                "pointer",
                "buffer",
                "arraybuffer",
                "function",
                "bool",
                "char",
                "string",
                "float",
                "double",
                "int8",
                "uint8",
                "int16",
                "uint16",
                "int32",
                "uint32",
                "int64",
                "uint64",
                "float32",
                "float64",
            ];
            for (let typeIndex = 0; typeIndex < ffiTypeNames.length; typeIndex++) {
                registerType(ffiTypeNames[typeIndex]);
            }
            aliasTypes.ptr = "pointer";
            aliasTypes.str = "string";
            aliasTypes.i8 = "int8";
            aliasTypes.u8 = "uint8";
            aliasTypes.i16 = "int16";
            aliasTypes.u16 = "uint16";
            aliasTypes.i32 = "int32";
            aliasTypes.u32 = "uint32";
            aliasTypes.i64 = "int64";
            aliasTypes.u64 = "uint64";
            aliasTypes.f32 = "float32";
            aliasTypes.f64 = "float64";

            const ffiTypes = objectFreeze({
                __proto__: null,
                VOID: "void",
                POINTER: "pointer",
                BUFFER: "buffer",
                ARRAY_BUFFER: "arraybuffer",
                FUNCTION: "function",
                BOOL: "bool",
                CHAR: "char",
                STRING: "string",
                FLOAT: "float",
                DOUBLE: "double",
                INT_8: "int8",
                UINT_8: "uint8",
                INT_16: "int16",
                UINT_16: "uint16",
                INT_32: "int32",
                UINT_32: "uint32",
                INT_64: "int64",
                UINT_64: "uint64",
                FLOAT_32: "float32",
                FLOAT_64: "float64",
            });

            function invalidArgType(name, expected, value) {
                return makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "${name}" argument must be ${expected}.${formatArgTypeReceived(value)}`,
                );
            }

            function invalidArgValue(message) {
                return makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", message);
            }

            function outOfRange(message) {
                return makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", message);
            }

            function invalidPointer(message) {
                return makeNodeError(makeError, "ERR_FFI_INVALID_POINTER", message);
            }

            function libraryClosed() {
                return makeNodeError(makeError, "ERR_FFI_LIBRARY_CLOSED", "Library is closed");
            }

            function checkAccess() {
                hostFfiCheckAccess();
            }

            function validatePointerArgument(name, value) {
                if (typeof value !== "bigint") {
                    throw invalidArgType(name, "bigint", value);
                }
                if (value < 0n) {
                    throw invalidArgValue(`The "${name}" argument must be a non-negative bigint`);
                }
                return value;
            }

            function validateLength(name, value, bound) {
                if (typeof value !== "number" || !numberIsInteger(value)) {
                    throw invalidArgValue(`The ${name} must be a non-negative integer`);
                }
                if (value < 0) {
                    throw invalidArgValue(`The ${name} must be a non-negative integer`);
                }
                if (bound !== undefined && value > bound) {
                    throw outOfRange(
                        `The ${name} exceeds the ${bound} byte FFI transfer limit`,
                    );
                }
                if (!numberIsFinite(value) || !bootNumberIsSafeInteger(value)) {
                    throw invalidArgValue(`The ${name} must be a non-negative safe integer`);
                }
                return value;
            }

            function validateOffset(value) {
                if (value === undefined) return 0;
                if (
                    typeof value !== "number" ||
                    !numberIsInteger(value) ||
                    value < 0 ||
                    !bootNumberIsSafeInteger(value)
                ) {
                    throw invalidArgValue("The offset must be a non-negative safe integer");
                }
                return value;
            }

            function validateOffsetRequired(name, value) {
                if (value === undefined) {
                    throw invalidArgValue(
                        `The "${name}" argument is required and must be a non-negative integer`,
                    );
                }
                return validateOffset(value);
            }

            function readType(name) {
                if (typeof name !== "string") {
                    throw invalidArgType("type", "string", name);
                }
                if (hasOwn(canonicalTypes, name)) return name;
                if (hasOwn(aliasTypes, name)) return aliasTypes[name];
                throw invalidArgValue(`Unsupported FFI type: ${name}`);
            }

            function parseSignature(signature) {
                if (signature === undefined || signature === null || typeof signature !== "object") {
                    throw invalidArgType("signature", "an object", signature);
                }
                const rawArguments = ownOpt(signature, "arguments");
                let argumentsList;
                if (rawArguments === undefined) {
                    argumentsList = [];
                } else if (arrayIsArray(rawArguments)) {
                    argumentsList = new Array(rawArguments.length);
                    for (let i = 0; i < rawArguments.length; i++) {
                        if (!hasOwn(rawArguments, i)) {
                            throw invalidArgValue(
                                `The "arguments" array must not be sparse (missing index ${i})`,
                            );
                        }
                        const type = readType(rawArguments[i]);
                        if (type === "void") {
                            throw invalidArgValue(
                                "A function argument must not be 'void'; use an empty array for no-argument functions",
                            );
                        }
                        // Define an own data property so an
                        // `Object.prototype[0]` setter cannot intercept it.
                        defineDataProp(argumentsList, i, type);
                    }
                } else {
                    throw invalidArgType("arguments", "an array", rawArguments);
                }
                const rawReturn = ownOpt(signature, "return");
                const returnType = rawReturn === undefined ? "void" : readType(rawReturn);
                return { arguments: argumentsList, return: returnType };
            }

            function signatureKey(parsed) {
                return `${bootArrayJoin(parsed.arguments, ",")}->${parsed.return}`;
            }

            function validateIntegerValue(value, minimum, maximum, label) {
                if (typeof value !== "number" || !numberIsInteger(value)) {
                    throw invalidArgValue(`Value must be ${label}`);
                }
                if (value < minimum || value > maximum) {
                    throw outOfRange(`Value is outside the range of ${label}`);
                }
                return value;
            }

            function validateBigIntValue(value, minimum, maximum, label) {
                if (typeof value === "number") {
                    if (!bootNumberIsSafeInteger(value)) {
                        throw invalidArgValue(`Value must be ${label}`);
                    }
                    value = BigInt(value);
                }
                if (typeof value !== "bigint") {
                    throw invalidArgValue(`Value must be ${label}`);
                }
                if (value < minimum || value > maximum) {
                    throw outOfRange(`Value is outside the range of ${label}`);
                }
                return value;
            }

            function isMemorySource(value) {
                if (isRealArrayBuffer(value)) return true;
                if (typeof isSharedArrayBuffer === "function" && isSharedArrayBuffer(value)) {
                    return true;
                }
                return bootArrayBufferIsView(value);
            }

            function getRawPointer(source) {
                checkAccess();
                if (!isMemorySource(source)) {
                    throw invalidArgType(
                        "source",
                        "a Buffer, ArrayBuffer, SharedArrayBuffer, or ArrayBufferView",
                        source,
                    );
                }
                let target = source;
                if (bootArrayBufferIsView(source)) {
                    const view = readViewSlice(source);
                    if (view === null) {
                        throw invalidArgType(
                            "source",
                            "a Buffer, ArrayBuffer, SharedArrayBuffer, or ArrayBufferView",
                            source,
                        );
                    }
                    target = view;
                }
                const pointer = hostFfiGetRawPointer(target);
                if (typeof pointer !== "bigint") {
                    throw makeNodeError(
                        makeError,
                        "ERR_FFI_INVALID_POINTER",
                        "The native pointer is not available",
                    );
                }
                return pointer;
            }

            function memoryPointerArgument(name, value) {
                if (value === null || value === undefined) return 0n;
                if (typeof value === "bigint") {
                    if (value < 0n) {
                        throw invalidArgValue(`The "${name}" argument must be a non-negative bigint`);
                    }
                    return value;
                }
                // Strings are NOT accepted for pointer-like arguments:
                // the backend cannot pass them as pointers (the `string`
                // type is the way to pass a C string). Validation here
                // matches the backend instead of accepting then failing
                // downstream (NFFI-06).
                if (isMemorySource(value)) return getRawPointer(value);
                throw invalidArgType(
                    name,
                    "a buffer, an ArrayBuffer, or a bigint",
                    value,
                );
            }

            function convertArgument(type, value, index) {
                switch (type) {
                    case "char":
                        // Plain C `char` signedness is platform-defined
                        // (unsigned on Linux AArch64/ARM/RISC-V): the host
                        // reports it and the range follows (NFFI-05).
                        return ffiCharSigned
                            ? validateIntegerValue(value, -128, 127, "an int8")
                            : validateIntegerValue(value, 0, 255, "a uint8");
                    case "int8":
                        return validateIntegerValue(value, -128, 127, "an int8");
                    case "uint8":
                        return validateIntegerValue(value, 0, 255, "a uint8");
                    case "bool":
                        if (typeof value === "boolean") return value ? 1 : 0;
                        return validateIntegerValue(value, 0, 255, "a uint8");
                    case "int16":
                        return validateIntegerValue(value, -32768, 32767, "an int16");
                    case "uint16":
                        return validateIntegerValue(value, 0, 65535, "a uint16");
                    case "int32":
                        return validateIntegerValue(value, -2147483648, 2147483647, "an int32");
                    case "uint32":
                        return validateIntegerValue(value, 0, 4294967295, "a uint32");
                    case "int64":
                        return validateBigIntValue(
                            value,
                            -9223372036854775808n,
                            9223372036854775807n,
                            "an int64",
                        );
                    case "uint64":
                        return validateBigIntValue(
                            value,
                            0n,
                            18446744073709551615n,
                            "a uint64",
                        );
                    case "float":
                    case "float32":
                    case "double":
                    case "float64":
                        if (typeof value !== "number") {
                            throw invalidArgValue(`Value must be a number`);
                        }
                        return value;
                    case "string": {
                        if (typeof value !== "string") {
                            throw invalidArgType(`Argument ${index}`, "string", value);
                        }
                        if (stringIndexOf(value, "\0") !== -1) {
                            throw invalidArgValue(`Argument ${index} must not contain null bytes`);
                        }
                        return value;
                    }
                    case "pointer":
                    case "buffer":
                    case "arraybuffer":
                    case "function":
                        return memoryPointerArgument(`Argument ${index}`, value);
                    default:
                        throw invalidArgValue(`Unsupported FFI type: ${type}`);
                }
            }

            function createCallable(pointer, parsed, name, state) {
                const argumentCount = parsed.arguments.length;
                // One reusable descriptor for every prepared element: the
                // null-prototype object is mutated per index instead of
                // allocating a fresh descriptor per argument per call
                // (NFFI-12). `Object.defineProperty` reads it synchronously,
                // so reuse on this single thread is sound, and defining
                // own data properties still defeats any
                // `Object.prototype[i]` setter.
                const preparedDescriptor = objectCreate(null);
                preparedDescriptor.writable = true;
                preparedDescriptor.enumerable = true;
                preparedDescriptor.configurable = true;
                const invoke = {
                    invoke(...args) {
                        if (state.closed) throw libraryClosed();
                        if (args.length !== argumentCount) {
                            throw invalidArgValue(
                                `Invalid argument count: expected ${argumentCount}, got ${args.length}`,
                            );
                        }
                        const prepared = new Array(argumentCount);
                        for (let i = 0; i < argumentCount; i++) {
                            preparedDescriptor.value = convertArgument(
                                parsed.arguments[i],
                                args[i],
                                i,
                            );
                            objectDefineProperty(prepared, i, preparedDescriptor);
                        }
                        return hostFfiCall(
                            pointer,
                            parsed.arguments,
                            parsed.return,
                            prepared,
                        );
                    },
                }.invoke;
                const nameDescriptor = objectCreate(null);
                nameDescriptor.value = name;
                nameDescriptor.configurable = true;
                objectDefineProperty(invoke, "name", nameDescriptor);
                const lengthDescriptor = objectCreate(null);
                lengthDescriptor.value = argumentCount;
                lengthDescriptor.configurable = true;
                objectDefineProperty(invoke, "length", lengthDescriptor);
                defineDataProp(invoke, "pointer", pointer);
                return invoke;
            }

            function copyNullProto(source) {
                const out = objectCreate(null);
                const keys = objectKeys(source);
                for (let i = 0; i < keys.length; i++) {
                    out[keys[i]] = source[keys[i]];
                }
                return out;
            }

            function nonEnumerable(target, name, value) {
                const descriptor = objectCreate(null);
                descriptor.value = value;
                descriptor.writable = true;
                descriptor.enumerable = false;
                descriptor.configurable = true;
                objectDefineProperty(target, name, descriptor);
            }

            function DynamicLibrary(path) {
                if (new.target === undefined) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_CONSTRUCT_CALL_REQUIRED",
                        "Class constructor DynamicLibrary cannot be invoked without 'new'",
                    );
                }
                if (path !== null && typeof path !== "string") {
                    throw invalidArgType("path", "a string or null", path);
                }
                checkAccess();
                const handle = hostFfiOpen(path);
                const state = {
                    __proto__: null,
                    handle,
                    closed: false,
                    symbols: objectCreate(null),
                    functions: objectCreate(null),
                    signatures: objectCreate(null),
                    callbacks: [],
                };
                defineDataProp(this, "path", path);
                // `symbols` is an accessor: reading it after `close()` must
                // throw ERR_FFI_LIBRARY_CLOSED instead of exposing a stale
                // object.
                const symbolsDescriptor = objectCreate(null);
                symbolsDescriptor.enumerable = true;
                symbolsDescriptor.configurable = true;
                symbolsDescriptor.get = function symbols() {
                    return copyNullProto(requireState(this).symbols);
                };
                objectDefineProperty(this, "symbols", symbolsDescriptor);
                weakMapSet(libraryState, this, state);
                registerLibraryFinalizer(state, handle);
            }

            const libraryPrototype = DynamicLibrary.prototype;

            function requireState(library) {
                const state = libraryState === undefined ? undefined : weakMapGet(libraryState, library);
                if (state === undefined) {
                    throw invalidArgType("this", "a DynamicLibrary", library);
                }
                if (state.closed) throw libraryClosed();
                return state;
            }

            function close() {
                const state = weakMapGet(libraryState, this);
                if (state === undefined) {
                    throw invalidArgType("this", "a DynamicLibrary", this);
                }
                if (state.closed) throw libraryClosed();
                // Mark closed BEFORE unloading (NFFI-02): while `dlclose`
                // runs destructors, re-entrant JS must already observe
                // the library as closed. The native side invalidates
                // owned callbacks before its own `dlclose` as well.
                state.closed = true;
                if (dynamicLibraryFinalizer !== null
                    && typeof finalizationUnregister === "function") {
                    try {
                        finalizationUnregister(dynamicLibraryFinalizer, state);
                    } catch (_err) {}
                }
                try {
                    hostFfiClose(state.handle);
                } finally {
                    state.symbols = objectCreate(null);
                    state.functions = objectCreate(null);
                    state.signatures = objectCreate(null);
                    state.callbacks.length = 0;
                }
                return undefined;
            }

            function getSymbol(name) {
                const state = requireState(this);
                if (typeof name !== "string") {
                    throw invalidArgType("name", "a string", name);
                }
                if (hasOwn(state.symbols, name)) return state.symbols[name];
                const pointer = hostFfiSymbol(state.handle, name);
                state.symbols[name] = pointer;
                return pointer;
            }

            function getSymbols(definitions) {
                const state = requireState(this);
                if (definitions !== undefined) {
                    if (definitions === null || typeof definitions !== "object") {
                        throw invalidArgType("definitions", "an object", definitions);
                    }
                    const names = objectKeys(definitions);
                    for (let i = 0; i < names.length; i++) {
                        const parsed = parseSignature(ownOpt(definitions, names[i]));
                        state.signatures[names[i]] = signatureKey(parsed);
                        reflectApplyIntrinsic(getSymbol, this, [names[i]]);
                    }
                }
                return copyNullProto(state.symbols);
            }

            function getFunction(name, signature) {
                const state = requireState(this);
                if (typeof name !== "string") {
                    throw invalidArgType("name", "a string", name);
                }
                const parsed = parseSignature(signature);
                const key = signatureKey(parsed);
                if (hasOwn(state.functions, name)) {
                    if (state.signatures[name] !== key) {
                        throw invalidArgValue(
                            `Function ${name} was already requested with a different signature`,
                        );
                    }
                    return state.functions[name];
                }
                const pointer = reflectApplyIntrinsic(getSymbol, this, [name]);
                const fn = createCallable(pointer, parsed, name, state);
                state.functions[name] = fn;
                state.signatures[name] = key;
                return fn;
            }

            function toFunction(pointer, signature) {
                const state = requireState(this);
                validatePointerArgument("pointer", pointer);
                if (pointer === 0n) {
                    throw invalidArgValue("Invalid function pointer");
                }
                const parsed = parseSignature(signature);
                return createCallable(pointer, parsed, "toFunction", state);
            }

            function getFunctions(definitions) {
                const state = requireState(this);
                if (definitions !== undefined) {
                    if (definitions === null || typeof definitions !== "object") {
                        throw invalidArgType("definitions", "an object", definitions);
                    }
                    const names = objectKeys(definitions);
                    for (let i = 0; i < names.length; i++) {
                        reflectApplyIntrinsic(getFunction, this, [
                            names[i],
                            ownOpt(definitions, names[i]),
                        ]);
                    }
                }
                return copyNullProto(state.functions);
            }

            function registerCallback(signature, fn) {
                const state = requireState(this);
                checkAccess();
                const parsed = parseSignature(signature);
                if (typeof fn !== "function") {
                    throw invalidArgType("fn", "a function", fn);
                }
                const pointer = hostFfiRegisterCallback(
                    state.handle,
                    parsed.arguments,
                    parsed.return,
                    fn,
                );
                defineDataProp(state.callbacks, state.callbacks.length, pointer);
                return pointer;
            }

            function ownsCallback(state, pointer) {
                for (let i = 0; i < state.callbacks.length; i++) {
                    if (state.callbacks[i] === pointer) return true;
                }
                return false;
            }

            function requireOwnedCallback(state, pointer) {
                if (!ownsCallback(state, pointer)) {
                    throw invalidArgValue("Callback not found");
                }
                return pointer;
            }

            function validateCallbackPointer(pointer) {
                validatePointerArgument("pointer", pointer);
                if (pointer === 0n) {
                    throw invalidArgValue("Invalid callback pointer");
                }
                return pointer;
            }

            function unregisterCallback(pointer) {
                const state = requireState(this);
                checkAccess();
                const value = requireOwnedCallback(
                    state,
                    validateCallbackPointer(pointer),
                );
                hostFfiUnregisterCallback(value);
                for (let i = 0; i < state.callbacks.length; i++) {
                    if (state.callbacks[i] === value) {
                        // Swap-pop (M3): move the last element into the
                        // gap and shrink, via an own data property --
                        // zero `Array[Symbol.species]` dispatch.
                        const lastIndex = state.callbacks.length - 1;
                        if (i !== lastIndex) {
                            defineDataProp(state.callbacks, i, state.callbacks[lastIndex]);
                        }
                        state.callbacks.length -= 1;
                        break;
                    }
                }
                return undefined;
            }

            function refCallback(pointer) {
                const state = requireState(this);
                checkAccess();
                const value = requireOwnedCallback(
                    state,
                    validateCallbackPointer(pointer),
                );
                hostFfiRefCallbackCheck(value);
                hostFfiRefCallback(value);
                return undefined;
            }

            function unrefCallback(pointer) {
                const state = requireState(this);
                checkAccess();
                const value = requireOwnedCallback(
                    state,
                    validateCallbackPointer(pointer),
                );
                hostFfiUnrefCallback(value);
                return undefined;
            }

            // Boot-captured prototype methods for the dlopen/dlclose/
            // dlsym facades (M3): dispatch never reads mutable
            // `handle.close()` / `handle.getSymbol()` properties.
            const dynamicLibraryClose = close;
            const dynamicLibraryGetSymbol = getSymbol;
            const dynamicLibraryGetFunctions = getFunctions;
            nonEnumerable(libraryPrototype, "close", close);
            nonEnumerable(libraryPrototype, Symbol.dispose, close);
            nonEnumerable(libraryPrototype, "getSymbol", getSymbol);
            nonEnumerable(libraryPrototype, "getSymbols", getSymbols);
            nonEnumerable(libraryPrototype, "getFunction", getFunction);
            nonEnumerable(libraryPrototype, "toFunction", toFunction);
            nonEnumerable(libraryPrototype, "getFunctions", getFunctions);
            nonEnumerable(libraryPrototype, "registerCallback", registerCallback);
            nonEnumerable(libraryPrototype, "unregisterCallback", unregisterCallback);
            nonEnumerable(libraryPrototype, "refCallback", refCallback);
            nonEnumerable(libraryPrototype, "unrefCallback", unrefCallback);
            {
                const descriptor = objectCreate(null);
                descriptor.enumerable = false;
                descriptor.configurable = true;
                descriptor.get = function functions() {
                    const state = requireState(this);
                    return copyNullProto(state.functions);
                };
                objectDefineProperty(libraryPrototype, "functions", descriptor);
            }

            function readPrimitive(type, pointer, offset) {
                validatePointerArgument("pointer", pointer);
                return hostFfiRead(pointer, offset, type);
            }

            function writePrimitive(type, pointer, offset, value) {
                validatePointerArgument("pointer", pointer);
                return hostFfiWrite(pointer, offset, type, value);
            }

            const getInt8 = (pointer, offset) => readPrimitive("int8", pointer, validateOffset(offset));
            const getUint8 = (pointer, offset) => readPrimitive("uint8", pointer, validateOffset(offset));
            const getInt16 = (pointer, offset) => readPrimitive("int16", pointer, validateOffset(offset));
            const getUint16 = (pointer, offset) => readPrimitive("uint16", pointer, validateOffset(offset));
            const getInt32 = (pointer, offset) => readPrimitive("int32", pointer, validateOffset(offset));
            const getUint32 = (pointer, offset) => readPrimitive("uint32", pointer, validateOffset(offset));
            const getInt64 = (pointer, offset) => readPrimitive("int64", pointer, validateOffset(offset));
            const getUint64 = (pointer, offset) => readPrimitive("uint64", pointer, validateOffset(offset));
            const getFloat32 = (pointer, offset) => readPrimitive("float32", pointer, validateOffset(offset));
            const getFloat64 = (pointer, offset) => readPrimitive("float64", pointer, validateOffset(offset));

            const setInt8 = (pointer, offset, value) =>
                writePrimitive(
                    "int8",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    validateIntegerValue(value, -128, 127, "an int8"),
                );
            const setUint8 = (pointer, offset, value) =>
                writePrimitive(
                    "uint8",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    validateIntegerValue(value, 0, 255, "a uint8"),
                );
            const setInt16 = (pointer, offset, value) =>
                writePrimitive(
                    "int16",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    validateIntegerValue(value, -32768, 32767, "an int16"),
                );
            const setUint16 = (pointer, offset, value) =>
                writePrimitive(
                    "uint16",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    validateIntegerValue(value, 0, 65535, "a uint16"),
                );
            const setInt32 = (pointer, offset, value) =>
                writePrimitive(
                    "int32",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    validateIntegerValue(value, -2147483648, 2147483647, "an int32"),
                );
            const setUint32 = (pointer, offset, value) =>
                writePrimitive(
                    "uint32",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    validateIntegerValue(value, 0, 4294967295, "a uint32"),
                );
            const setInt64 = (pointer, offset, value) =>
                writePrimitive(
                    "int64",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    validateBigIntValue(value, -9223372036854775808n, 9223372036854775807n, "an int64"),
                );
            const setUint64 = (pointer, offset, value) =>
                writePrimitive(
                    "uint64",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    validateBigIntValue(value, 0n, 18446744073709551615n, "a uint64"),
                );
            const setFloat32 = (pointer, offset, value) => {
                if (typeof value !== "number") throw invalidArgValue("Value must be a number");
                return writePrimitive(
                    "float32",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    value,
                );
            };
            const setFloat64 = (pointer, offset, value) => {
                if (typeof value !== "number") throw invalidArgValue("Value must be a number");
                return writePrimitive(
                    "float64",
                    pointer,
                    validateOffsetRequired("offset", offset),
                    value,
                );
            };

            function exportString(str, data, len, encoding) {
                checkAccess();
                if (typeof str !== "string") throw invalidArgType("string", "a string", str);
                const encodingName =
                    encoding === undefined ? "utf8" : encoding;
                if (typeof encodingName !== "string") {
                    throw invalidArgType("encoding", "a string", encodingName);
                }
                validatePointerArgument("data", data);
                validateLength("len", len);
                const bytes = toBytes(str, encodingName);
                let terminatorSize = 1;
                const lower = stringToLowerCase(encodingName);
                if (
                    lower === "ucs2" ||
                    lower === "ucs-2" ||
                    lower === "utf16le" ||
                    lower === "utf-16le"
                ) {
                    terminatorSize = 2;
                }
                const required = bytes.length + terminatorSize;
                if (len < required) {
                    throw outOfRange(
                        `The value of "len" is out of range. It must be >= ${required}. Received ${len}`,
                    );
                }
                const terminated = new makeUint8Array(required);
                typedArraySet(terminated, bytes);
                hostFfiExportBytes(data, len, terminated);
            }

            function exportBuffer(source, data, len) {
                checkAccess();
                // Brand-check through the bootstrap-captured Buffer predicate
                // and derive the byte length from the engine's internal
                // `byteLength` getter, never from mutable `source.length` or a
                // user-overridable `Buffer.isBuffer`.
                if (!reflectApplyIntrinsic(bootBufferIsBuffer, Buffer, [source])) {
                    throw invalidArgType("buffer", "a Buffer", source);
                }
                validatePointerArgument("data", data);
                validateLength("len", len);
                const view = readViewSlice(source);
                if (view === null) {
                    throw invalidArgType("buffer", "a Buffer", source);
                }
                const byteLength = taByteLengthOf(view);
                if (len < byteLength) {
                    throw outOfRange(
                        `The value of "len" is out of range. It must be >= ${byteLength}. Received ${len}`,
                    );
                }
                hostFfiExportBytes(data, len, view);
            }

            function exportArrayBuffer(source, data, len) {
                checkAccess();
                // `isRealArrayBuffer` also accepts SharedArrayBuffer;
                // exporting one through a plain ArrayBuffer view is not
                // supported, so reject it with the typed error instead of
                // an internal receiver TypeError (NFFI-07).
                if (!isRealArrayBuffer(source)
                    || (typeof isSharedArrayBuffer === "function" && isSharedArrayBuffer(source))) {
                    throw invalidArgType("arrayBuffer", "an ArrayBuffer", source);
                }
                validatePointerArgument("data", data);
                validateLength("len", len);
                const byteLength = abByteLengthOf(source);
                if (len < byteLength) {
                    throw outOfRange(
                        `The value of "len" is out of range. It must be >= ${byteLength}. Received ${len}`,
                    );
                }
                hostFfiExportBytes(data, len, new makeUint8Array(source));
            }

            function exportArrayBufferView(source, data, len) {
                checkAccess();
                if (!bootArrayBufferIsView(source)) {
                    throw invalidArgType("arrayBufferView", "an ArrayBufferView", source);
                }
                validatePointerArgument("data", data);
                validateLength("len", len);
                const view = readViewSlice(source);
                if (view === null) {
                    throw invalidArgType("arrayBufferView", "an ArrayBufferView", source);
                }
                const byteLength = taByteLengthOf(view);
                if (len < byteLength) {
                    throw outOfRange(
                        `The value of "len" is out of range. It must be >= ${byteLength}. Received ${len}`,
                    );
                }
                hostFfiExportBytes(data, len, view);
            }

            function toStringImpl(pointer) {
                checkAccess();
                validatePointerArgument("pointer", pointer);
                return hostFfiToString(pointer, MAX_FFI_BYTES);
            }

            function toArrayBufferImpl(pointer, length, copy) {
                checkAccess();
                validatePointerArgument("pointer", pointer);
                validateLength("length", length, MAX_FFI_BYTES);
                if (copy !== undefined && typeof copy !== "boolean") {
                    throw invalidArgType("copy", "a boolean", copy);
                }
                return hostFfiToArrayBuffer(pointer, length, copy !== false);
            }

            function toBufferImpl(pointer, length, copy) {
                const buffer = toArrayBufferImpl(pointer, length, copy);
                return toBufferView(buffer);
            }

            function toBufferView(arrayBuffer) {
                return new Buffer(arrayBuffer, 0, abByteLengthOf(arrayBuffer));
            }

            const namespace = {
                DynamicLibrary,
                dlopen(path, definitions) {
                    checkAccess();
                    const lib = new DynamicLibrary(path);
                    try {
                        const functions =
                            definitions === undefined
                                ? objectFreeze(objectCreate(null))
                                : reflectApplyIntrinsic(dynamicLibraryGetFunctions, lib, [definitions]);
                        return {
                            lib,
                            functions,
                            [Symbol.dispose]() {
                                reflectApplyIntrinsic(dynamicLibraryClose, lib, []);
                            },
                        };
                    } catch (error) {
                        reflectApplyIntrinsic(dynamicLibraryClose, lib, []);
                        throw error;
                    }
                },
                dlclose(handle) {
                    if (weakMapGet(libraryState, handle) === undefined) {
                        throw invalidArgType("handle", "a DynamicLibrary", handle);
                    }
                    reflectApplyIntrinsic(dynamicLibraryClose, handle, []);
                },
                dlsym(handle, symbol) {
                    if (weakMapGet(libraryState, handle) === undefined) {
                        throw invalidArgType("handle", "a DynamicLibrary", handle);
                    }
                    return reflectApplyIntrinsic(dynamicLibraryGetSymbol, handle, [symbol]);
                },
                exportArrayBuffer,
                exportArrayBufferView,
                exportString,
                exportBuffer,
                getInt8,
                getUint8,
                getInt16,
                getUint16,
                getInt32,
                getUint32,
                getInt64,
                getUint64,
                getFloat32,
                getFloat64,
                getCurrentEventLoop() {
                    throw makeNodeError(
                        makeError,
                        "ERR_NOT_IMPLEMENTED",
                        "node:ffi getCurrentEventLoop() is not supported without libuv",
                    );
                },
                getRawPointer,
                setInt8,
                setUint8,
                setInt16,
                setUint16,
                setInt32,
                setUint32,
                setInt64,
                setUint64,
                setFloat32,
                setFloat64,
                suffix: hostFfiSuffix(),
                toString: toStringImpl,
                toArrayBuffer: toArrayBufferImpl,
                toBuffer: toBufferImpl,
                types: ffiTypes,
            };
            ffiMod = objectFreeze(namespace);
        }
    }
