import test from "vael:test";
import vaelAssert from "vael:assert";
import nodeAssertStrict from "node:assert/strict";
import { Buffer } from "node:buffer";
import * as moduleMod from "node:module";
import process from "node:process";
import * as ffiNs from "node:ffi";
import ffi, {
    DynamicLibrary,
    dlclose,
    dlopen,
    dlsym,
    exportArrayBuffer,
    exportArrayBufferView,
    exportBuffer,
    exportString,
    getCurrentEventLoop,
    getFloat32,
    getFloat64,
    getInt8,
    getInt16,
    getInt32,
    getInt64,
    getRawPointer,
    getUint8,
    getUint16,
    getUint32,
    getUint64,
    setFloat32,
    setFloat64,
    setInt8,
    setInt16,
    setInt32,
    setInt64,
    setUint8,
    setUint16,
    setUint32,
    setUint64,
    suffix,
    toArrayBuffer,
    toBuffer,
    toString,
    types,
} from "node:ffi";

const EXPECTED_EXPORTS = [
    "DynamicLibrary",
    "dlclose",
    "dlopen",
    "dlsym",
    "exportArrayBuffer",
    "exportArrayBufferView",
    "exportBuffer",
    "exportString",
    "getCurrentEventLoop",
    "getFloat32",
    "getFloat64",
    "getInt16",
    "getInt32",
    "getInt64",
    "getInt8",
    "getRawPointer",
    "getUint16",
    "getUint32",
    "getUint64",
    "getUint8",
    "setFloat32",
    "setFloat64",
    "setInt16",
    "setInt32",
    "setInt64",
    "setInt8",
    "setUint16",
    "setUint32",
    "setUint64",
    "setUint8",
    "suffix",
    "toArrayBuffer",
    "toBuffer",
    "toString",
    "types",
];

const CRT_DLL_CANDIDATES = ["ucrtbase.dll", "msvcrt.dll", null];

function openLibc() {
    if (suffix !== "dll") return new DynamicLibrary(null);
    // `new DynamicLibrary(null)` opens the executable on Windows, which does
    // not export the CRT. Use the Universal CRT first, then the legacy CRT.
    for (const candidate of CRT_DLL_CANDIDATES) {
        try {
            const lib = new DynamicLibrary(candidate);
            try {
                lib.getSymbol("strlen");
                return lib;
            } catch {
                lib.close();
            }
        } catch {
            // try the next candidate
        }
    }
    return new DynamicLibrary(null);
}

function dlopenCrt(spec) {
    const candidates = suffix === "dll" ? CRT_DLL_CANDIDATES : [null];
    for (const candidate of candidates) {
        try {
            const opened = dlopen(candidate, spec);
            try {
                opened.lib.getSymbol("strlen");
                return opened;
            } catch {
                opened.lib.close();
            }
        } catch {
            // try the next candidate
        }
    }
    return dlopen(null, spec);
}

function squaredDistance(left, right) {
    const value = left - right;
    return BigInt(value * value);
}

test("node:ffi exposes the exact Node v26 36-key surface and frozen type map", () => {
    nodeAssertStrict.deepEqual(Object.keys(ffi).sort(), EXPECTED_EXPORTS);
    nodeAssertStrict.deepEqual(Object.keys(ffiNs).sort(), [...EXPECTED_EXPORTS, "default"].sort());
    nodeAssertStrict.deepEqual(Object.keys(types).sort(), [
        "ARRAY_BUFFER",
        "BOOL",
        "BUFFER",
        "CHAR",
        "DOUBLE",
        "FLOAT",
        "FLOAT_32",
        "FLOAT_64",
        "FUNCTION",
        "INT_16",
        "INT_32",
        "INT_64",
        "INT_8",
        "POINTER",
        "STRING",
        "UINT_16",
        "UINT_32",
        "UINT_64",
        "UINT_8",
        "VOID",
    ]);
    nodeAssertStrict.equal(Object.keys(types).length, 20);
    nodeAssertStrict.equal(Object.getPrototypeOf(types), null);
    nodeAssertStrict.equal(Object.isFrozen(types), true);
    nodeAssertStrict.equal(types.INT_8, "int8");
    nodeAssertStrict.equal(types.FLOAT_64, "float64");
    nodeAssertStrict.equal(
        suffix,
        process.platform === "win32" ? "dll" : process.platform === "darwin" ? "dylib" : "so",
    );
    nodeAssertStrict.throws(
        () => getCurrentEventLoop(),
        (error) => error.code === "ERR_NOT_IMPLEMENTED",
    );
});

test("DynamicLibrary opens the process namespace and exposes the documented shape", () => {
    const nullLib = new DynamicLibrary(null);
    try {
        nodeAssertStrict.equal(nullLib.path, null);
        nodeAssertStrict.deepEqual(Object.getOwnPropertyNames(nullLib), ["path", "symbols"]);
        nodeAssertStrict.equal(typeof nullLib[Symbol.dispose], "function");
    } finally {
        nullLib.close();
    }
    nodeAssertStrict.deepEqual(
        Object.getOwnPropertyNames(DynamicLibrary.prototype).sort(),
        [
            "close",
            "constructor",
            "functions",
            "getFunction",
            "getFunctions",
            "getSymbol",
            "getSymbols",
            "refCallback",
            "registerCallback",
            "toFunction",
            "unregisterCallback",
            "unrefCallback",
        ].sort(),
    );

    nodeAssertStrict.throws(
        () => DynamicLibrary(null),
        (error) => error.code === "ERR_CONSTRUCT_CALL_REQUIRED" && error instanceof TypeError,
    );
    nodeAssertStrict.throws(
        () => new DynamicLibrary(1),
        (error) => error.code === "ERR_INVALID_ARG_TYPE",
    );
    nodeAssertStrict.throws(
        () => new DynamicLibrary("/definitely/missing/vaeljs-ffi.so"),
        (error) => error.code === "ERR_FFI_CALL_FAILED",
    );

    const lib = openLibc();
    try {
        const strlen = lib.getFunction("strlen", { arguments: ["string"], return: "int32" });
        nodeAssertStrict.equal(strlen("vaeljs"), 6);
        nodeAssertStrict.equal(strlen.length, 1);
        nodeAssertStrict.equal(strlen.name, "strlen");
        nodeAssertStrict.equal(strlen.pointer, lib.getSymbol("strlen"));
        nodeAssertStrict.equal(
            lib.getFunction("strlen", { arguments: ["string"], return: "int32" }),
            strlen,
        );
        nodeAssertStrict.equal(lib.getFunctions().strlen, strlen);
        nodeAssertStrict.equal(lib.functions.strlen, strlen);
        nodeAssertStrict.equal(lib.getSymbols().strlen, strlen.pointer);

        const abs = lib.toFunction(lib.getSymbol("abs"), {
            arguments: ["int32"],
            return: "int32",
        });
        nodeAssertStrict.equal(abs(-7), 7);
        nodeAssertStrict.throws(
            () => lib.toFunction(0n, { arguments: [], return: "void" }),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => lib.getFunction("strlen", { arguments: ["void"], return: "void" }),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => lib.getFunction("strlen", { arguments: ["not-a-type"], return: "void" }),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => lib.getFunction("strlen", { arguments: "string", return: "void" }),
            (error) => error.code === "ERR_INVALID_ARG_TYPE",
        );
        nodeAssertStrict.throws(
            () => lib.getSymbol(1),
            (error) => error.code === "ERR_INVALID_ARG_TYPE",
        );
        nodeAssertStrict.throws(
            () => lib.getSymbol("vaeljs_missing_symbol_xyz"),
            (error) => error.code === "ERR_FFI_CALL_FAILED",
        );
        nodeAssertStrict.throws(
            () => strlen(),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => strlen("a", "b"),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
    } finally {
        lib.close();
    }
    nodeAssertStrict.throws(
        () => lib.close(),
        (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
    );
    nodeAssertStrict.throws(
        () => lib.getSymbol("strlen"),
        (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
    );
});

test("pointer reads, writes, exports, and copies cover every primitive type", () => {
    const lib = openLibc();
    try {
        const buffer = Buffer.alloc(64);
        const pointer = getRawPointer(buffer);

        setInt8(pointer, 0, -7);
        setUint8(pointer, 1, 250);
        setInt16(pointer, 2, -1234);
        setUint16(pointer, 4, 65000);
        setInt32(pointer, 8, -123456);
        setUint32(pointer, 12, 4000000000);
        setInt64(pointer, 16, -9000000000n);
        setUint64(pointer, 24, 18446744073709551615n);
        setFloat32(pointer, 32, 1.5);
        setFloat64(pointer, 40, -2.25);

        nodeAssertStrict.equal(getInt8(pointer, 0), -7);
        nodeAssertStrict.equal(getUint8(pointer, 1), 250);
        nodeAssertStrict.equal(getInt16(pointer, 2), -1234);
        nodeAssertStrict.equal(getUint16(pointer, 4), 65000);
        nodeAssertStrict.equal(getInt32(pointer, 8), -123456);
        nodeAssertStrict.equal(getUint32(pointer, 12), 4000000000);
        nodeAssertStrict.equal(getInt64(pointer, 16), -9000000000n);
        nodeAssertStrict.equal(getUint64(pointer, 24), 18446744073709551615n);
        nodeAssertStrict.equal(getFloat32(pointer, 32), 1.5);
        nodeAssertStrict.equal(getFloat64(pointer, 40), -2.25);

        nodeAssertStrict.throws(
            () => getInt8(0n),
            (error) => error.code === "ERR_FFI_INVALID_POINTER",
        );
        nodeAssertStrict.throws(
            () => getInt8(pointer, -1),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => setInt8(pointer, 0, 128),
            (error) => error.code === "ERR_OUT_OF_RANGE",
        );
        nodeAssertStrict.throws(
            () => setInt8(pointer, 0, 1.5),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => setInt32(pointer, 0),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => setUint64(pointer, 0, -1n),
            (error) => error.code === "ERR_OUT_OF_RANGE",
        );
        nodeAssertStrict.throws(
            () => getInt8("not-a-pointer"),
            (error) => error.code === "ERR_INVALID_ARG_TYPE",
        );

        exportString("hi", pointer, buffer.length);
        nodeAssertStrict.equal(toString(pointer), "hi");
        nodeAssertStrict.equal(toString(0n), null);
        nodeAssertStrict.throws(
            () => exportString("hello", pointer, 2),
            (error) => error.code === "ERR_OUT_OF_RANGE",
        );

        exportBuffer(Buffer.from([9, 8, 7]), pointer, 3);
        nodeAssertStrict.deepEqual(Array.from(buffer.subarray(0, 3)), [9, 8, 7]);
        exportArrayBuffer(new Uint8Array([1, 2, 3]).buffer, pointer, 3);
        nodeAssertStrict.deepEqual(Array.from(buffer.subarray(0, 3)), [1, 2, 3]);
        exportArrayBufferView(new Uint8Array([4, 5, 6]), pointer, 3);
        nodeAssertStrict.deepEqual(Array.from(buffer.subarray(0, 3)), [4, 5, 6]);
        nodeAssertStrict.throws(
            () => exportArrayBuffer(new Uint8Array([1, 2, 3]).buffer, pointer, 2),
            (error) => error.code === "ERR_OUT_OF_RANGE",
        );
        nodeAssertStrict.throws(
            () => exportArrayBufferView(new Uint8Array([1, 2, 3]), pointer, 2),
            (error) => error.code === "ERR_OUT_OF_RANGE",
        );
        nodeAssertStrict.throws(
            () => exportString("x", 0n, 2),
            (error) => error.code === "ERR_FFI_INVALID_POINTER",
        );

        const source = Buffer.from([1, 2, 3, 4]);
        const sourcePointer = getRawPointer(source);
        const copied = toBuffer(sourcePointer, 4);
        nodeAssertStrict.deepEqual(Array.from(copied), [1, 2, 3, 4]);
        source[0] = 9;
        nodeAssertStrict.equal(copied[0], 1);

        const shared = toBuffer(sourcePointer, 4, false);
        nodeAssertStrict.equal(shared[0], 9);
        source[1] = 8;
        nodeAssertStrict.equal(shared[1], 8);

        const sharedArrayBuffer = toArrayBuffer(sourcePointer, 4, false);
        nodeAssertStrict.equal(new Uint8Array(sharedArrayBuffer)[2], 3);
        const copiedArrayBuffer = toArrayBuffer(sourcePointer, 4, true);
        source[2] = 7;
        nodeAssertStrict.equal(new Uint8Array(copiedArrayBuffer)[2], 3);

        nodeAssertStrict.throws(
            () => toBuffer(0n, 4),
            (error) => error.code === "ERR_FFI_INVALID_POINTER",
        );
        nodeAssertStrict.throws(
            () => toBuffer(sourcePointer, -1),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => toBuffer(sourcePointer, 2 ** 31),
            (error) => error.code === "ERR_OUT_OF_RANGE",
        );

        const arrayBuffer = new ArrayBuffer(8);
        nodeAssertStrict.equal(
            getRawPointer(new Uint16Array(arrayBuffer, 2, 2)) - getRawPointer(arrayBuffer),
            2n,
        );
        nodeAssertStrict.equal(
            getRawPointer(new DataView(arrayBuffer, 4, 2)) - getRawPointer(arrayBuffer),
            4n,
        );
        nodeAssertStrict.throws(
            () => getRawPointer({}),
            (error) => error.code === "ERR_INVALID_ARG_TYPE",
        );
    } finally {
        lib.close();
    }
});

test("dlopen, dlsym, dlclose, and Symbol.dispose follow Node semantics", () => {
    // `null` opens the executable itself; it is a valid handle even where it
    // exports no CRT symbols.
    const selfHandle = dlopen(null).lib;
    selfHandle.close();

    const opened = dlopenCrt({
        strlen: { arguments: ["string"], return: "int32" },
    });
    try {
        nodeAssertStrict.equal(opened.lib instanceof DynamicLibrary, true);
        nodeAssertStrict.equal(opened.functions.strlen("xyz"), 3);
        nodeAssertStrict.equal(typeof opened[Symbol.dispose], "function");
    } finally {
        opened[Symbol.dispose]();
    }
    nodeAssertStrict.throws(
        () => opened.lib.getSymbol("strlen"),
        (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
    );

    const handle = dlopenCrt().lib;
    nodeAssertStrict.equal(typeof dlsym(handle, "strlen"), "bigint");
    dlclose(handle);
    nodeAssertStrict.throws(
        () => dlsym(handle, "strlen"),
        (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
    );
});

test("registerCallback, refCallback, and unregisterCallback drive a C qsort comparator", () => {
    const lib = openLibc();
    try {
        const qsort = lib.getFunction("qsort", {
            arguments: ["buffer", "uint64", "uint64", "pointer"],
            return: "void",
        });
        const values = new BigInt64Array([5n, 3n, 1n, 4n, 2n]);
        let calls = 0;
        const callback = lib.registerCallback(
            { arguments: ["pointer", "pointer"], return: "int32" },
            (left, right) => {
                calls++;
                const a = getInt64(left);
                const b = getInt64(right);
                return a < b ? -1 : a > b ? 1 : 0;
            },
        );
        nodeAssertStrict.equal(typeof callback, "bigint");
        lib.refCallback(callback);
        lib.unrefCallback(callback);
        qsort(values, 5n, 8n, callback);
        nodeAssertStrict.deepEqual(Array.from(values), [1n, 2n, 3n, 4n, 5n]);
        nodeAssertStrict.ok(calls > 0);
        lib.unregisterCallback(callback);
        nodeAssertStrict.throws(
            () => lib.unregisterCallback(callback),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => lib.refCallback(callback),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => lib.registerCallback({ arguments: [], return: "void" }, 1),
            (error) => error.code === "ERR_INVALID_ARG_TYPE",
        );
        nodeAssertStrict.throws(
            () => lib.registerCallback({ arguments: ["nope"], return: "void" }, () => {}),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
    } finally {
        lib.close();
    }
});

test("node:ffi is prefix-only and builtinModules excludes the bare name", async () => {
    nodeAssertStrict.equal(moduleMod.isBuiltin("node:ffi"), true);
    nodeAssertStrict.equal(moduleMod.isBuiltin("ffi"), false);
    nodeAssertStrict.equal(moduleMod.builtinModules.includes("node:ffi"), true);
    nodeAssertStrict.equal(moduleMod.builtinModules.includes("ffi"), false);

    let bareLoaded = false;
    try {
        await import("ffi");
        bareLoaded = true;
    } catch {
        // expected
    }
    nodeAssertStrict.equal(bareLoaded, false);

    const repl = await import("node:repl");
    const replModules = repl.default.builtinModules;
    nodeAssertStrict.equal(replModules.includes("ffi"), false);

    try {
        const require = moduleMod.createRequire(import.meta.url);
        nodeAssertStrict.throws(
            () => require("ffi"),
            (error) => error.code === "MODULE_NOT_FOUND" || error.code === "ERR_MODULE_NOT_FOUND",
        );
    } catch (error) {
        // A build without the confined npm CommonJS loader reports
        // ERR_UNSUPPORTED for every createRequire() call; the bare-name guard
        // is still covered by the dynamic import above.
        if (error.code !== "ERR_UNSUPPORTED" && error.code !== "ERR_ACCESS_DENIED") {
            throw error;
        }
    }
});

test("option and signature reading ignores prototype pollution", () => {
    const lib = openLibc();
    try {
        Object.prototype.arguments = ["string"];
        Object.prototype.return = "string";
        try {
            const noArguments = lib.getFunction("abs", { return: "int32" });
            nodeAssertStrict.equal(noArguments.length, 0);
            const strlen = lib.getFunction("strlen", {
                arguments: ["string"],
                return: "int32",
            });
            nodeAssertStrict.equal(strlen("abc"), 3);
        } finally {
            delete Object.prototype.arguments;
            delete Object.prototype.return;
        }
    } finally {
        lib.close();
    }
});

test("a closed library invalidates wrappers and callbacks", () => {
    const lib = openLibc();
    const strlen = lib.getFunction("strlen", { arguments: ["string"], return: "int32" });
    const callback = lib.registerCallback({ arguments: [], return: "int32" }, () => 1);
    lib.close();
    nodeAssertStrict.throws(
        () => strlen("x"),
        (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
    );
    nodeAssertStrict.throws(
        () => lib.unregisterCallback(callback),
        (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
    );
    nodeAssertStrict.throws(
        () => lib.functions,
        (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
    );
});

test("zero-length exports and transfers do not dereference null backing stores", () => {
    const lib = openLibc();
    try {
        const target = Buffer.alloc(4, 0xaa);
        const pointer = getRawPointer(target);
        exportBuffer(Buffer.alloc(0), pointer, 0);
        exportArrayBuffer(new ArrayBuffer(0), pointer, 0);
        exportArrayBufferView(new Uint8Array(0), pointer, 0);
        // Node v26 also accepts a null destination for an empty export.
        exportBuffer(Buffer.alloc(0), 0n, 0);
        exportArrayBuffer(new ArrayBuffer(0), 0n, 0);
        exportArrayBufferView(new Uint8Array(0), 0n, 0);
        exportString("", pointer, 1);
        nodeAssertStrict.deepEqual([...target], [0, 0xaa, 0xaa, 0xaa]);

        nodeAssertStrict.equal(getRawPointer(new ArrayBuffer(0)), 0n);
        nodeAssertStrict.equal(getRawPointer(new Uint8Array(0)), 0n);

        const emptyArrayBuffer = toArrayBuffer(0n, 0);
        nodeAssertStrict.equal(emptyArrayBuffer.byteLength, 0);
        nodeAssertStrict.equal(emptyArrayBuffer instanceof ArrayBuffer, true);
        const emptyBuffer = toBuffer(0n, 0);
        nodeAssertStrict.equal(emptyBuffer.length, 0);
        nodeAssertStrict.equal(Buffer.isBuffer(emptyBuffer), true);
    } finally {
        lib.close();
    }
});

test("exportBuffer checks the internal byteLength and a captured Buffer brand", () => {
    const lib = openLibc();
    try {
        const target = Buffer.alloc(4);
        const pointer = getRawPointer(target);
        const source = Buffer.alloc(64, 0x41);
        Object.defineProperty(source, "length", { value: 0, configurable: true });
        nodeAssertStrict.throws(
            () => exportBuffer(source, pointer, 4),
            (error) => error.code === "ERR_OUT_OF_RANGE",
        );
        nodeAssertStrict.deepEqual([...target], [0, 0, 0, 0]);

        const original = Buffer.isBuffer;
        Buffer.isBuffer = () => true;
        try {
            nodeAssertStrict.throws(
                () => exportBuffer(new Uint8Array(8), pointer, 4),
                (error) => error.code === "ERR_INVALID_ARG_TYPE",
            );
        } finally {
            Buffer.isBuffer = original;
        }
    } finally {
        lib.close();
    }
});

test("callbacks can unregister themselves and close their library safely", () => {
    const lib = openLibc();
    try {
        const qsort = lib.getFunction("qsort", {
            arguments: ["buffer", "uint64", "uint64", "pointer"],
            return: "void",
        });
        let calls = 0;
        let self;
        self = lib.registerCallback(
            { arguments: ["pointer", "pointer"], return: "int32" },
            () => {
                calls++;
                lib.unregisterCallback(self);
                return 0;
            },
        );
        qsort(new Int32Array([2, 1]), 2n, 4n, self);
        nodeAssertStrict.ok(calls >= 1);

        let closedCalls = 0;
        let closer;
        closer = lib.registerCallback(
            { arguments: ["pointer", "pointer"], return: "int32" },
            () => {
                closedCalls++;
                lib.close();
                return 0;
            },
        );
        qsort(new Int32Array([3, 1]), 2n, 4n, closer);
        nodeAssertStrict.ok(closedCalls >= 1);
        nodeAssertStrict.throws(
            () => lib.getSymbol("strlen"),
            (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
        );
    } finally {
        try {
            lib.close();
        } catch {
            // already closed by the callback
        }
    }
});

test("Node v26 argument contracts and callback ownership are enforced", () => {
    const lib = openLibc();
    const other = openLibc();
    try {
        const pointer = getRawPointer(Buffer.alloc(8));
        nodeAssertStrict.throws(
            () => setInt32(pointer, undefined, 9),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => lib.getFunction("strlen", undefined),
            (error) => error.code === "ERR_INVALID_ARG_TYPE",
        );
        nodeAssertStrict.throws(
            () => lib.getFunction("strlen", null),
            (error) => error.code === "ERR_INVALID_ARG_TYPE",
        );
        nodeAssertStrict.throws(
            () => lib.toFunction(lib.getSymbol("strlen"), undefined),
            (error) => error.code === "ERR_INVALID_ARG_TYPE",
        );
        nodeAssertStrict.throws(
            () => lib.getFunction("strlen", { arguments: [, "int32"], return: "int32" }),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );

        const callback = lib.registerCallback({ arguments: [], return: "int32" }, () => 7);
        nodeAssertStrict.throws(
            () => other.unregisterCallback(callback),
            (error) => error.code === "ERR_INVALID_ARG_VALUE" && /Callback not found/.test(error.message),
        );
        nodeAssertStrict.throws(
            () => other.refCallback(callback),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        nodeAssertStrict.throws(
            () => other.unrefCallback(callback),
            (error) => error.code === "ERR_INVALID_ARG_VALUE",
        );
        lib.unregisterCallback(callback);
    } finally {
        lib.close();
        other.close();
    }

    const closed = openLibc();
    closed.close();
    nodeAssertStrict.throws(
        () => closed.symbols,
        (error) => error.code === "ERR_FFI_LIBRARY_CLOSED",
    );
});

test("argument preparation ignores Object.prototype indexed accessors", () => {
    const lib = openLibc();
    try {
        Object.defineProperty(Object.prototype, "0", {
            configurable: true,
            get() {
                return "int32";
            },
            set() {},
        });
        try {
            const abs = lib.getFunction("abs", { arguments: ["int32"], return: "int32" });
            nodeAssertStrict.equal(abs(-5), 5);
            const strlen = lib.getFunction("strlen", {
                arguments: ["string"],
                return: "int32",
            });
            nodeAssertStrict.equal(strlen("abc"), 3);
        } finally {
            delete Object.prototype[0];
        }
    } finally {
        lib.close();
    }
});

// Keep one exported helper referenced so the test file stays a valid module
// even if a future edit removes a case above.
export { squaredDistance };
