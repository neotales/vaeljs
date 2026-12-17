function installFs(host) {
    "use strict";

    // Bootstrap before user code. Host functions are trusted intrinsics, never
    // obtained by reflecting on a caller-supplied object.
    const freeze = Object.freeze;
    const create = Object.create;
    const descriptor = Object.getOwnPropertyDescriptor;
    const prototype = Object.getPrototypeOf;
    const keys = Reflect.ownKeys;
    const objectPrototype = Object.prototype;
    const own = Object.hasOwn;
    const defineProperty = Object.defineProperty;
    const defineProperties = Object.defineProperties;
    const setPrototype = Object.setPrototypeOf;
    const apply = Reflect.apply;
    const NativeError = Error;
    const NativeTypeError = TypeError;
    const NativeRangeError = RangeError;
    const NativeDate = Date;
    const NativeRegExp = RegExp;
    const NativePromise = Promise;
    const NativeSet = Set;
    const NativeWeakSet = WeakSet;
    const NativeMap = Map;
    const NativeString = String;
    const jsonParse = JSON.parse;
    const jsonStringify = JSON.stringify;
    const minimum = Math.min;
    const absolute = Math.abs;
    const promiseThen = Function.prototype.call.bind(Promise.prototype.then);
    const promiseResolve = Promise.resolve.bind(Promise);
    const dateTime = Function.prototype.call.bind(Date.prototype.getTime);
    const regexSource = Function.prototype.call.bind(descriptor(RegExp.prototype, "source").get);
    const regexExec = Function.prototype.call.bind(RegExp.prototype.exec);
    const arrayIsArray = Array.isArray;
    const safeInteger = Number.isSafeInteger;
    const finite = Number.isFinite;
    const Uint8 = Uint8Array;
    const typedArrayByteLength = descriptor(prototype(Uint8.prototype), "byteLength").get;
    const arrayBufferIsView = ArrayBuffer.isView;
    function byteLength(view) { return apply(typedArrayByteLength, view, []); }
    const nativeSubarray = Function.prototype.call.bind(Uint8Array.prototype.subarray);
    const byteSet = Function.prototype.call.bind(Uint8Array.prototype.set);
    const weakHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const weakDelete = Function.prototype.call.bind(WeakSet.prototype.delete);
    const weakGet = Function.prototype.call.bind(WeakMap.prototype.get);
    const weakSet = Function.prototype.call.bind(WeakMap.prototype.set);
    const setHas = Function.prototype.call.bind(Set.prototype.has);
    const setAdd = Function.prototype.call.bind(Set.prototype.add);
    const setClear = Function.prototype.call.bind(Set.prototype.clear);
    const mapSet = Function.prototype.call.bind(Map.prototype.set);
    const mapValues = Function.prototype.call.bind(Map.prototype.values);
    const mapIteratorNext = Function.prototype.call.bind(prototype(new Map().values()).next);
    const includes = Function.prototype.call.bind(Array.prototype.includes);
    const push = Function.prototype.call.bind(Array.prototype.push);
    const pop = Function.prototype.call.bind(Array.prototype.pop);
    const sort = Function.prototype.call.bind(Array.prototype.sort);
    const arraySome = Function.prototype.call.bind(Array.prototype.some);
    const arrayMap = Function.prototype.call.bind(Array.prototype.map);
    const arrayJoin = Function.prototype.call.bind(Array.prototype.join);
    const objectToString = Function.prototype.call.bind(Object.prototype.toString);
    const numberValueOf = Function.prototype.call.bind(Number.prototype.valueOf);
    const booleanValueOf = Function.prototype.call.bind(Boolean.prototype.valueOf);
    const stringSlice = Function.prototype.call.bind(String.prototype.slice);
    const stringIncludes = Function.prototype.call.bind(String.prototype.includes);
    const charCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
    const lower = Function.prototype.call.bind(String.prototype.toLowerCase);
    const startsWith = Function.prototype.call.bind(String.prototype.startsWith);
    const endsWith = Function.prototype.call.bind(String.prototype.endsWith);
    const generator = prototype(prototype((function* () {})()));
    const generatorNext = Function.prototype.call.bind(generator.next);
    const generatorThrow = Function.prototype.call.bind(generator.throw);
    const generatorReturn = Function.prototype.call.bind(generator.return);
    const iteratorSymbol = Symbol.iterator;
    const asyncIteratorSymbol = Symbol.asyncIterator;
    const NativeFinalizationRegistry = typeof FinalizationRegistry === "function" ? FinalizationRegistry : undefined;
    const decodeUri = decodeURIComponent;
    function record(value) { return setPrototype(value, null); }
    function list() { return record([]); }
    function regexTest(pattern, value) { return regexExec(pattern, value) !== null; }
    function generatorStep(iterator, method, value) {
        if (method === "return") return generatorReturn(iterator, value);
        if (method === "throw") return generatorThrow(iterator, value);
        return generatorNext(iterator, value);
    }
    const regexGetters = [];
    for (const [name, flag] of [
        ["hasIndices", "d"], ["global", "g"], ["ignoreCase", "i"], ["multiline", "m"],
        ["dotAll", "s"], ["unicode", "u"], ["unicodeSets", "v"], ["sticky", "y"],
    ]) {
        const d = descriptor(NativeRegExp.prototype, name);
        if (d) regexGetters.push([d.get, flag]);
    }
    const notFound = new WeakSet();
    const alreadyExists = new WeakSet();
    const walkErrors = new WeakSet();
    const files = new WeakMap();
    const requiredHooks = [
        "isProxy", "urlParts", "signalState", "subscribe", "bytes",
        "streamReader", "encode", "decode", "sync", "async", "resourceSync",
        "resourceAsync", "registerResource",
    ];
    for (const key of requiredHooks) {
        if (typeof host[key] !== "function") throw new NativeTypeError("Invalid fs host hook");
    }
    if (typeof host.isWindows !== "boolean" || typeof host.ReadableStream !== "function" ||
        typeof host.WritableStream !== "function" || typeof host.disposeSymbol !== "symbol" || !host.path) {
        throw new NativeTypeError("Invalid fs host intrinsics");
    }
    for (const key of ["resolve", "normalize", "stripTrailing", "basename", "join", "isAbsolute", "parse"]) {
        if (typeof host.path[key] !== "function") throw new NativeTypeError("Invalid fs path intrinsic");
    }
    const isProxy = host.isProxy;
    const isOrdinaryObject = host.isOrdinaryObject;
    const pathOps = host.path;
    const Readable = host.ReadableStream;
    const Writable = host.WritableStream;
    const dispose = host.disposeSymbol;
    const asyncDispose = typeof host.asyncDisposeSymbol === "symbol" ? host.asyncDisposeSymbol : null;

    function object(value) {
        return value !== null && (typeof value === "object" || typeof value === "function");
    }
    function safeCode(value) {
        if (!object(value) || isProxy(value)) return undefined;
        const d = descriptor(value, "code");
        return d && own(d, "value") && typeof d.value === "string" ? d.value : undefined;
    }
    function arity(args, min, max = min) {
        if (args.length < min || args.length > max) throw new NativeTypeError("Invalid argument count");
    }
    function dataError(error, name, code, cause, hasCause) {
        function field(key, value, enumerable) {
            const d = create(null);
            d.value = value; d.writable = true; d.enumerable = enumerable; d.configurable = true;
            defineProperty(error, key, d);
        }
        field("name", name, false); field("code", code, true);
        if (hasCause) field("cause", cause, false);
        return error;
    }
    class NotFoundError extends NativeError {
        constructor(message, innerError) {
            arity(arguments, 1, 2);
            if (typeof message !== "string") throw new NativeTypeError("Expected message");
            super(message);
            dataError(this, "NotFoundError", "VAEL_FS_NOT_FOUND", innerError, arguments.length > 1);
            weakAdd(notFound, this);
        }
    }
    class AlreadyExistsError extends NativeError {
        constructor(message, innerError) {
            arity(arguments, 1, 2);
            if (typeof message !== "string") throw new NativeTypeError("Expected message");
            super(message);
            dataError(this, "AlreadyExistsError", "VAEL_FS_ALREADY_EXISTS", innerError, arguments.length > 1);
            weakAdd(alreadyExists, this);
        }
    }
    class SubdirectoryMoveError extends NativeError {
        constructor(src, dest) {
            arity(arguments, 2);
            path(src); path(dest);
            super("Cannot move a directory into itself");
            dataError(this, "SubdirectoryMoveError", "VAEL_FS_INVALID_ARGUMENT");
        }
    }
    const codes = new Set([
        "ABORTED", "ALREADY_EXISTS", "BAD_RESOURCE", "DIRECTORY_NOT_EMPTY",
        "INVALID_ARGUMENT", "INVALID_PATH", "INVALID_UTF8", "IO", "IS_A_DIRECTORY",
        "NOT_A_DIRECTORY", "NOT_FOUND", "PERMISSION_DENIED", "TOO_LARGE", "UNSUPPORTED",
    ].map(code => "VAEL_FS_" + code));
    class WalkError extends NativeError {
        constructor(cause, root) {
            arity(arguments, 2);
            if (typeof root !== "string") throw new NativeTypeError("Expected root");
            super("Filesystem traversal failed");
            const code = safeCode(cause);
            dataError(this, "WalkError", setHas(codes, code) ? code : "VAEL_FS_IO", cause, true);
            const d = create(null);
            d.value = root; d.writable = true; d.enumerable = true; d.configurable = true;
            defineProperty(this, "root", d);
            weakAdd(walkErrors, this);
        }
    }
    function failure(code) {
        if (code === "NOT_FOUND") return new NotFoundError("Filesystem entry not found");
        if (code === "ALREADY_EXISTS") return new AlreadyExistsError("Filesystem entry already exists");
        return dataError(new NativeError("Filesystem operation failed"), "Error", "VAEL_FS_" + code);
    }
    function hostError(error) {
        const code = safeCode(error);
        if (code === "VAEL_FS_NOT_FOUND" && !weakHas(notFound, error)) return new NotFoundError("Filesystem entry not found");
        if (code === "VAEL_FS_ALREADY_EXISTS" && !weakHas(alreadyExists, error)) return new AlreadyExistsError("Filesystem entry already exists");
        // Host exceptions must already be path-redacted. Do not stringify them.
        return error;
    }
    function isNotFoundError(error) {
        if (!object(error) || isProxy(error)) return false;
        const code = safeCode(error);
        return weakHas(notFound, error) || code === "VAEL_FS_NOT_FOUND" || code === "ENOENT";
    }
    function isAlreadyExistsError(error) {
        if (!object(error) || isProxy(error)) return false;
        const code = safeCode(error);
        return weakHas(alreadyExists, error) || code === "VAEL_FS_ALREADY_EXISTS" || code === "EEXIST";
    }
    function isPermissionDeniedError(error) {
        const code = safeCode(error);
        return code === "VAEL_FS_PERMISSION_DENIED" || code === "EACCES" || code === "EPERM";
    }
    function text(value, code = "INVALID_UTF8") {
        if (typeof value !== "string") throw new NativeTypeError("Expected string");
        for (let i = 0; i < value.length; i++) {
            const c = charCodeAt(value, i);
            if (c >= 0xd800 && c <= 0xdbff) {
                const next = charCodeAt(value, ++i);
                if (!(next >= 0xdc00 && next <= 0xdfff)) throw failure(code);
            } else if (c >= 0xdc00 && c <= 0xdfff) throw failure(code);
        }
        return value;
    }
    function encodeBounded(value, limit) {
        text(value);
        let length = 0;
        for (let i = 0; i < value.length; i++) {
            const code = charCodeAt(value, i);
            if (code < 0x80) length++;
            else if (code < 0x800) length += 2;
            else if (code >= 0xd800 && code <= 0xdbff) { length += 4; i++; }
            else length += 3;
            if (length > limit) throw failure("TOO_LARGE");
        }
        return host.encode(value);
    }
    function path(value) {
        if (typeof value !== "string") {
            if (!object(value) || isProxy(value)) throw new NativeTypeError("Expected path");
            const parts = host.urlParts(value);
            if (parts === null) throw new NativeTypeError("Expected path");
            if (parts.protocol !== "file:" || parts.username || parts.password || parts.port ||
                parts.search || parts.hash || !includes(["", "localhost"], lower(parts.hostname)) ||
                regexTest(/%2f|%5c/i, parts.pathname)) throw failure("INVALID_PATH");
            try { value = decodeUri(parts.pathname); }
            catch { throw failure("INVALID_PATH"); }
            for (let start = 0, i = 0; i <= value.length; i++) {
                if (i === value.length || value[i] === "/" || value[i] === "\\") {
                    if (stringSlice(value, start, i) === "..") throw failure("INVALID_PATH");
                    start = i + 1;
                }
            }
            if (host.isWindows && regexTest(/^\/[a-z]:/i, value)) value = stringSlice(value, 1);
        }
        text(value, "INVALID_PATH");
        if (!value || stringIncludes(value, "\0")) throw failure("INVALID_PATH");
        return value;
    }
    function integer(value, max = 9007199254740991) {
        if (typeof value !== "number") throw new NativeTypeError("Expected number");
        if (!safeInteger(value) || value < 0 || value > max) throw new NativeRangeError("Number out of range");
        return value;
    }
    function boolean(value) {
        if (typeof value !== "boolean") throw new NativeTypeError("Expected boolean");
        return value;
    }
    function time(value) {
        if (typeof value !== "number") {
            if (!object(value) || isProxy(value)) throw new NativeTypeError("Expected time");
            value = dateTime(value) / 1000;
        }
        if (!finite(value) || absolute(value) > 1e11) throw new NativeRangeError("Time out of range");
        return value;
    }
    function array(value, convert) {
        if (isProxy(value) || !arrayIsArray(value)) throw new NativeTypeError("Expected array");
        const result = list();
        const length = descriptor(value, "length").value;
        for (let i = 0; i < length; i++) {
            const d = descriptor(value, NativeString(i));
            if (!d || !own(d, "value")) throw new NativeTypeError("Expected array data");
            push(result, convert(d.value));
        }
        return freeze(result);
    }
    function regex(value) {
        if (!object(value) || isProxy(value)) throw new NativeTypeError("Expected RegExp");
        // flags getter is generic; snapshot individual intrinsic brand getters.
        const source = regexSource(value);
        let flags = "";
        for (let i = 0; i < regexGetters.length; i++) {
            if (apply(regexGetters[i][0], value, [])) flags += regexGetters[i][1];
        }
        return new NativeRegExp(source, flags);
    }
    const boolKeys = new Set(("append create createNew sync overwrite preserveTimestamps recursive read write truncate " +
        "includeFiles includeDirs includeSymlinks followSymlinks canonicalize includeDirs extended globstar caseInsensitive cbreak").split(" "));
    function options(value, allowed) {
        const result = create(null);
        if (value === undefined) return result;
        if (!object(value) || typeof value !== "object" || isProxy(value) ||
            (isOrdinaryObject && !apply(isOrdinaryObject, host, [value])) ||
            arrayIsArray(value) || arrayBufferIsView(value) ||
            (prototype(value) !== objectPrototype && prototype(value) !== null)) {
            throw new NativeTypeError("Expected plain options");
        }
        const names = keys(value);
        for (let i = 0; i < names.length; i++) {
            const key = names[i];
            if (typeof key !== "string" || !includes(allowed, key)) throw new NativeTypeError("Unknown option");
            const d = descriptor(value, key);
            if (!own(d, "value") || !d.enumerable) throw new NativeTypeError("Expected enumerable option data");
            const v = d.value;
            if (v === undefined) continue;
            if (setHas(boolKeys, key)) result[key] = boolean(v);
            else if (key === "mode") result[key] = integer(v, 0o7777);
            else if (key === "maxBytes") result[key] = integer(v);
            else if (key === "maxDepth") result[key] = v === Infinity ? v : integer(v);
            else if (key === "signal") {
                if (!object(v) || isProxy(v) || host.signalState(v) === null) throw new NativeTypeError("Expected AbortSignal");
                result[key] = v;
            } else if (key === "match" || key === "skip") result[key] = array(v, regex);
            else if (key === "exts") result[key] = array(v, item => text(item, "INVALID_PATH"));
            else if (key === "exclude") result[key] = array(v, item => {
                if (typeof item !== "string") throw new NativeTypeError("Expected exclude pattern");
                return path(item);
            });
            else if (key === "root" || key === "dir") {
                if (typeof v !== "string") throw new NativeTypeError("Expected directory string");
                result[key] = path(v);
            } else if (key === "type") {
                if (!includes(["file", "dir", "junction"], v)) throw new NativeTypeError("Invalid symlink type");
                result[key] = v;
            } else {
                text(v, "INVALID_PATH");
                if (regexTest(/[/\\\0]/, v)) throw failure("INVALID_PATH");
                result[key] = v;
            }
        }
        return result;
    }
    function bytes(value, copy = true) {
        // Hook must reject detached, shared, resizable, OOB and proxy views.
        const view = host.bytes(value, false);
        if (copy && byteLength(view) > 33554432) throw failure("TOO_LARGE");
        return copy ? host.bytes(view, true) : view;
    }
    function subarray(value, start, end) {
        const alias = bytes(value, false);
        // TypedArray#subarray is species-sensitive even when captured. Shadow
        // constructor on the fresh private alias, never on a caller's view.
        const d = create(null);
        d.value = undefined;
        defineProperty(alias, "constructor", d);
        return nativeSubarray(alias, start, end);
    }
    function info(dto) {
        const result = create(null);
        const names = [
            "isFile", "isDirectory", "isSymlink", "size", "dev", "ino", "mode",
            "nlink", "uid", "gid", "rdev", "blksize", "blocks", "isBlockDevice",
            "isCharDevice", "isFifo", "isSocket", "modifiedMs", "readonly",
        ];
        for (let i = 0; i < names.length; i++) result[names[i]] = dto[names[i]] === undefined ? null : dto[names[i]];
        const times = [["mtime", dto.modifiedMs], ["atime", dto.accessedMs], ["birthtime", dto.createdMs]];
        for (let i = 0; i < times.length; i++) {
            const name = times[i][0], ms = times[i][1];
            result[name] = typeof ms === "number" && finite(ms) && absolute(ms) <= 8.64e15 ? new NativeDate(ms) : null;
        }
        return freeze(result);
    }
    function dirEntry(dto, entryPath) {
        const result = record({ name: dto.name, isFile: dto.isFile, isDirectory: dto.isDirectory, isSymlink: dto.isSymlink });
        if (entryPath !== undefined) result.path = entryPath;
        return freeze(result);
    }
    function compare(a, b) {
        // Scalar-value order equals lexicographic UTF-8 order for valid strings.
        let i = 0, j = 0;
        while (i < a.length && j < b.length) {
            let left = charCodeAt(a, i++), right = charCodeAt(b, j++);
            if (left >= 0xd800 && left <= 0xdbff) left = 0x10000 + (left - 0xd800) * 1024 + charCodeAt(a, i++) - 0xdc00;
            if (right >= 0xd800 && right <= 0xdbff) right = 0x10000 + (right - 0xd800) * 1024 + charCodeAt(b, j++) - 0xdc00;
            if (left !== right) return left - right;
        }
        return (a.length - i) - (b.length - j);
    }
    function callSync(op, request) {
        try { return host.sync(op, request); } catch (error) { throw hostError(error); }
    }
    async function callAsync(op, request, cancel) {
        try { return await host.async(op, request, cancel); } catch (error) { throw hostError(error); }
    }
    const schemas = {
        cp: ["overwrite", "preserveTimestamps"], copyFile: ["overwrite"], move: ["overwrite"],
        mkdir: ["recursive", "mode"], rm: ["recursive"], mktemp: ["dir", "prefix", "suffix"],
        mkdtemp: ["dir", "prefix", "suffix"], symlink: ["type"],
        open: ["read", "write", "append", "truncate", "create", "createNew", "mode"],
        readFile: ["maxBytes", "signal"], readTextFile: ["maxBytes", "signal"],
        writeFile: ["append", "create", "createNew", "mode", "signal", "maxBytes"],
        writeTextFile: ["append", "create", "createNew", "mode", "signal", "maxBytes"],
        writeFileAtomic: ["sync", "overwrite", "mode", "signal"],
    };
    Object.setPrototypeOf(schemas, null);
    const twoPaths = new Set(["cp", "copyFile", "move", "link", "ensureLink", "ensureSymlink", "symlink", "rename"]);
    const writeOps = new Set(["writeFile", "writeTextFile", "writeFileAtomic"]);
    function anchorNativePath(raw) {
        if (!host.isWindows) {
            if (startsWith(raw, "/")) return raw;
            const cwd = callSync("cwd", {});
            return cwd + (endsWith(cwd, "/") ? "" : "/") + raw;
        }
        // Never resolve the caller suffix: symlink/.. belongs to the kernel.
        if (regexTest(/^(?:[/\\]{2}|[a-z]:[/\\])/i, raw)) return raw;
        const cwd = callSync("cwd", {});
        if (regexTest(/^[a-z]:/i, raw)) {
            const drive = stringSlice(raw, 0, 2);
            const base = lower(stringSlice(cwd, 0, 2)) === lower(drive) ? cwd : drive;
            return base + (regexTest(/[/\\]$/, base) ? "" : "\\") + stringSlice(raw, 2);
        }
        if (regexTest(/^[/\\]/, raw)) return pathOps.parse(cwd).root + stringSlice(raw, 1);
        return cwd + (regexTest(/[/\\]$/, cwd) ? "" : "\\") + raw;
    }
    function prepare(op, args, sync) {
        const request = create(null);
        const schema = schemas[op];
        let required = setHas(twoPaths, op) || setHas(writeOps, op) || op === "chmod" ? 2 : op === "chown" || op === "utimes" ? 3 : 1;
        if (op === "mktemp" || op === "mkdtemp") required = 0;
        const hasOptional = !!schema || op === "truncate";
        arity(args, required, required + (hasOptional ? 1 : 0));
        if (required > 0) {
            request.path = path(args[0]);
            // Validate raw terminal syntax before anchoring.
            const terminalDot = regexTest(host.isWindows ? /[/\\]\.[/\\]*$/ : /\/\.\/*$/, request.path);
            if ((op === "lstat" || op === "rm" || op === "writeFileAtomic") && terminalDot) throw failure("INVALID_PATH");
            if (op === "writeFileAtomic" &&
                (request.path === "." || regexTest(host.isWindows ? /[/\\]$/ : /\/$/, request.path))) throw failure("INVALID_PATH");
            if (op === "lstat" || op === "rm") {
                request.path = pathOps.stripTrailing(request.path);
            }
        }
        if (setHas(twoPaths, op)) {
            request.to = path(args[1]);
        }
        if (op === "chmod") request.mode = integer(args[1], 0o7777);
        if (op === "chown") {
            request.uid = args[1] === null ? null : integer(args[1], 0xfffffffe);
            request.gid = args[2] === null ? null : integer(args[2], 0xfffffffe);
        }
        if (op === "utimes") { request.atime = time(args[1]); request.mtime = time(args[2]); }
        if (op === "truncate") request.len = args[1] === undefined ? 0 : integer(args[1]);
        request.options = schema ? options(args[required], schema) : create(null);
        const opts = request.options;
        if (sync && opts.signal !== undefined) throw failure("INVALID_ARGUMENT");
        if (setHas(writeOps, op)) {
            request.data = args[1];
            const textual = op === "writeTextFile" || (op === "writeFileAtomic" && typeof args[1] === "string");
            if (textual && typeof args[1] === "string") request.data = encodeBounded(args[1], minimum(33554432, opts.maxBytes ?? Infinity));
            else if (op !== "writeFileAtomic" && !sync && object(args[1]) && !isProxy(args[1])) {
                // streamReader(..., false) brands without acquiring a lock.
                if (host.streamReader(args[1], false) !== null) request.stream = args[1];
                else {
                    if (op === "writeTextFile") throw new NativeTypeError("Expected text or text stream");
                    request.data = bytes(args[1]);
                }
            } else request.data = bytes(args[1]);
            if (op === "writeTextFile" && !request.stream && typeof args[1] !== "string") throw new NativeTypeError("Expected text");
            if (!request.stream && opts.maxBytes !== undefined && byteLength(request.data) > opts.maxBytes) throw failure("TOO_LARGE");
            if (op !== "writeFileAtomic") {
                if (opts.append === undefined) opts.append = false;
                if (opts.create === undefined) opts.create = true;
                if (opts.createNew === undefined) opts.createNew = false;
                if (opts.append && opts.createNew) throw failure("INVALID_ARGUMENT");
            }
            if (op === "writeFileAtomic") {
                if (opts.sync === undefined) opts.sync = true;
                if (opts.overwrite === undefined) opts.overwrite = true;
            }
        }
        if (includes(["cp", "copyFile", "move"], op) && opts.overwrite === undefined) opts.overwrite = false;
        if (op === "cp" && opts.preserveTimestamps === undefined) opts.preserveTimestamps = false;
        if (op === "mkdir" || op === "rm") { if (opts.recursive === undefined) opts.recursive = false; }
        if (op === "open") {
            if (opts.read === undefined) opts.read = true;
            const fields = ["write", "append", "truncate", "create", "createNew"];
            for (let i = 0; i < fields.length; i++) {
                const key = fields[i];
                if (opts[key] === undefined) opts[key] = false;
            }
            if ((!opts.read && !opts.write && !opts.append) || (opts.truncate && !opts.write) ||
                ((opts.create || opts.createNew) && !opts.write && !opts.append) ||
                (opts.append && (opts.truncate || opts.createNew))) throw failure("INVALID_ARGUMENT");
        }
        if (op === "create") {
            request.options.read = false; request.options.write = true;
            request.options.create = true; request.options.truncate = true;
        }
        return request;
    }
    function result(op, value, request) {
        if (op === "stat" || op === "lstat") return info(value);
        if (op === "open" || op === "create") return file(value, request.options);
        if (op === "readTextFile") return host.decode(value);
        return value;
    }
    function cancellation(signal) {
        const token = record({ aborted: false });
        let cause;
        const observe = () => {
            const state = host.signalState(signal);
            if (state.aborted && !token.aborted) {
                cause = state.reason;
                token.aborted = true;
            }
        };
        const check = () => {
            if (signal !== undefined) observe();
            if (token.aborted) throw dataError(new NativeError("Filesystem operation aborted"), "AbortError", "VAEL_FS_ABORTED", cause, true);
        };
        // While native work is outstanding, update its token but wait for it
        // to settle. A native abort is rethrown with the signal reason. While
        // reading, wake only the current read, then detach.
        async function dispatch(run) {
            if (signal === undefined) return run();
            const unsubscribe = host.subscribe(signal, observe);
            try {
                check();
                return await run();
            } catch (error) {
                // `safeCode` refuses proxies, so a Proxy rejection cannot run
                // descriptor traps on the way to the abort rewrite.
                if (safeCode(error) === "VAEL_FS_ABORTED") {
                    observe();
                    if (token.aborted) {
                        throw dataError(new NativeError("Filesystem operation aborted"), "AbortError", "VAEL_FS_ABORTED", cause, true);
                    }
                }
                throw error;
            } finally {
                unsubscribe();
            }
        }
        async function read(reader) {
            if (signal === undefined) return reader.read();
            let unsubscribe;
            try {
                return await new NativePromise((resolve, reject) => {
                    unsubscribe = host.subscribe(signal, () => {
                        try { check(); } catch (error) { reject(error); }
                    });
                    check();
                    promiseThen(promiseResolve(reader.read()), resolve, reject);
                });
            } finally { if (unsubscribe) unsubscribe(); }
        }
        return { token, check, dispatch, read };
    }
    async function streamWrite(op, request, cancel) {
        cancel.check();
        const reader = host.streamReader(request.stream, true);
        let token;
        let pending = "";
        let total = 0;
        let failed = true;
        let primary;
        try {
            token = await cancel.dispatch(() => callAsync("open", {
                path: request.path,
                options: record({ ...request.options, read: false, write: true, truncate: !request.options.append }),
            }, cancel.token));
            for (;;) {
                cancel.check();
                const chunk = await cancel.read(reader);
                cancel.check();
                if (chunk.done) {
                    if (pending) throw failure("INVALID_UTF8");
                    break;
                }
                let data;
                if (op === "writeTextFile") {
                    if (typeof chunk.value !== "string") throw new NativeTypeError("Expected text stream chunk");
                    let value = pending + chunk.value;
                    pending = "";
                    const last = charCodeAt(value, value.length - 1);
                    if (last >= 0xd800 && last <= 0xdbff) { pending = stringSlice(value, -1); value = stringSlice(value, 0, -1); }
                    data = encodeBounded(value, minimum(1048576, (request.options.maxBytes ?? Infinity) - total));
                } else data = bytes(chunk.value, false);
                const length = byteLength(data);
                if (length > 1048576 || total + length > (request.options.maxBytes ?? Infinity)) throw failure("TOO_LARGE");
                total += length;
                for (let offset = 0; offset < length;) {
                    cancel.check();
                    const slice = subarray(data, offset, minimum(offset + 65536, length));
                    const count = await cancel.dispatch(() => host.resourceAsync(token, "write", { data: bytes(slice) }, cancel.token));
                    if (!safeInteger(count) || count <= 0 || count > byteLength(slice)) throw failure("IO");
                    offset += count;
                }
            }
            cancel.check();
            failed = false;
        } catch (error) {
            primary = hostError(error);
            throw primary;
        } finally {
            let cleanupError;
            if (failed) {
                try { promiseThen(promiseResolve(reader.cancel(primary)), undefined, () => {}); } catch { /* cleanup cannot mask failure */ }
            }
            try { reader.releaseLock(); } catch (error) { cleanupError = error; }
            if (token !== undefined) {
                try { host.resourceSync(token, "close", {}); } catch (error) { cleanupError ??= hostError(error); }
            }
            if (!failed && cleanupError) throw cleanupError;
        }
    }
    function invokeSync(op, args) {
        const request = prepare(op, args, true);
        return result(op, callSync(op, request), request);
    }
    async function invokeAsync(op, args) {
        // Async function body executes validation/snapshot immediately at call.
        const request = prepare(op, args, false);
        const cancel = cancellation(request.options.signal);
        cancel.check();
        if (request.path !== undefined && op !== "symlink" && op !== "ensureSymlink") request.path = anchorNativePath(request.path);
        if (request.to !== undefined) request.to = anchorNativePath(request.to);
        if (request.options.dir !== undefined) request.options.dir = anchorNativePath(request.options.dir);
        const value = request.stream ? await streamWrite(op, request, cancel) :
            await cancel.dispatch(() => callAsync(op, request, cancel.token));
        cancel.check();
        return result(op, value, request);
    }

    function state(receiver, direction, internal = false) {
        const s = weakGet(files, receiver);
        if (!s || s.closed || s.busy || (!internal && direction && s[direction])) throw failure("BAD_RESOURCE");
        if (direction === "reading" && !s.read) throw failure("BAD_RESOURCE");
        if (direction === "writing" && !s.write) throw failure("BAD_RESOURCE");
        return s;
    }
    function resourceRequest(op, args) {
        if (op === "read" || op === "write" || op === "readAt") {
            arity(args, op === "readAt" ? 2 : 1);
            let data = bytes(args[0], false);
            if (byteLength(data) > 1048576) throw failure("TOO_LARGE");
            if (op === "write") data = bytes(data);
            if (op === "read") return { data, length: byteLength(data) };
            if (op === "readAt") return { data, length: byteLength(data), position: integer(args[1]) };
            return { data };
        }
        if (op === "seek") { arity(args, 1); return { position: integer(args[0]) }; }
        if (op === "truncate") { arity(args, 0, 1); return { len: args[0] === undefined ? 0 : integer(args[0]) }; }
        if (op === "utimes") { arity(args, 2); return { atime: time(args[0]), mtime: time(args[1]) }; }
        if (op === "lock") { arity(args, 0, 1); return { exclusive: args[0] === undefined ? true : boolean(args[0]) }; }
        arity(args, 0);
        return {};
    }
    function resourceResult(op, value, request, target) {
        if (op === "stat") return info(value);
        if (op === "read") {
            // Owned host bytes return to engine thread, never a borrowed pointer.
            const current = bytes(target, false);
            if (byteLength(current) !== request.length) throw new NativeTypeError("Read buffer changed");
            if (value === null) return request.length === 0 ? 0 : null;
            if (byteLength(value) > byteLength(current)) throw failure("IO");
            byteSet(current, value);
            return byteLength(value);
        }
        if (op === "readAt") {
            const current = bytes(target, false);
            if (byteLength(current) !== request.length) throw new NativeTypeError("Read buffer changed");
            if (value === null) return 0;
            if (byteLength(value) > byteLength(current)) throw failure("IO");
            byteSet(current, value);
            return byteLength(value);
        }
        return value;
    }
    function resource(receiver, op, args, sync, internal = false) {
        const direction = op === "read" || op === "readAt" ? "reading" : op === "write" ? "writing" : null;
        const s = state(receiver, direction, internal);
        const request = resourceRequest(op, args);
        s.busy = true;
        if (sync) {
            try {
                return resourceResult(op, host.resourceSync(s.token, op, request), request, args[0]);
            } catch (error) { throw hostError(error); }
            finally { s.busy = false; }
        }
        const active = (async () => {
            try {
                return resourceResult(op, await host.resourceAsync(s.token, op, request, null), request, args[0]);
            } catch (error) { throw hostError(error); }
            finally { s.busy = false; if (s.active === active) s.active = undefined; }
        })();
        s.active = active;
        if (op === "read" || op === "readAt") s.activeRead = promiseThen(active, undefined, () => {});
        return active;
    }
    function readAllSync(receiver) {
        const chunks = list();
        let total = 0;
        for (;;) {
            const chunk = new Uint8(65536);
            const n = resource(receiver, "read", [chunk], true);
            if (n === null || n === 0) break;
            if (!safeInteger(n) || n < 0 || n > byteLength(chunk)) throw failure("IO");
            total += n;
            if (total > 33554432) throw failure("TOO_LARGE");
            push(chunks, subarray(chunk, 0, n));
        }
        const out = new Uint8(total);
        let offset = 0;
        for (let i = 0; i < chunks.length; i++) {
            const piece = chunks[i];
            const view = nativeSubarray(out, offset, offset + byteLength(piece));
            byteSet(view, piece);
            offset += byteLength(piece);
        }
        return out;
    }
    async function readAllAsync(receiver) {
        const chunks = list();
        let total = 0;
        for (;;) {
            const chunk = new Uint8(65536);
            const n = await resource(receiver, "read", [chunk], false);
            if (n === null || n === 0) break;
            if (!safeInteger(n) || n < 0 || n > byteLength(chunk)) throw failure("IO");
            total += n;
            if (total > 33554432) throw failure("TOO_LARGE");
            push(chunks, subarray(chunk, 0, n));
        }
        const out = new Uint8(total);
        let offset = 0;
        for (let i = 0; i < chunks.length; i++) {
            const piece = chunks[i];
            const view = nativeSubarray(out, offset, offset + byteLength(piece));
            byteSet(view, piece);
            offset += byteLength(piece);
        }
        return out;
    }
    async function asyncDisposeFile() {
        const initial = weakGet(files, this);
        if (!initial) throw failure("BAD_RESOURCE");
        for (;;) {
            const s = weakGet(files, this);
            if (!s || s.closed) return;
            if (s.active) {
                const active = s.active;
                try { await active; } catch { /* disposal waits for settlement */ }
                continue;
            }
            if (s.busy) throw failure("BAD_RESOURCE");
            close.call(this);
            return;
        }
    }
    const filePrototype = create(null);
    for (const op of ["read", "write", "readAt", "seek", "stat", "sync", "syncData", "truncate", "utimes", "lock", "unlock"]) {
        defineProperty(filePrototype, op, { value: async function (...args) {
            return resource(this, op, args, false);
        } });
        defineProperty(filePrototype, op + "Sync", { value: function (...args) {
            return resource(this, op, args, true);
        } });
    }
    function close() {
        arity(arguments, 0);
        const s = weakGet(files, this);
        if (!s || s.busy) throw failure("BAD_RESOURCE");
        if (s.closed) return;
        host.resourceSync(s.token, "close", {});
        s.closed = true;
        for (let i = 0; i < s.controllers.length; i++) {
            const controller = s.controllers[i];
            try { controller.error(failure("BAD_RESOURCE")); } catch { /* already terminal */ }
        }
    }
    defineProperties(filePrototype, {
        close: { value: close },
        readAll: { value: function (...args) { arity(args, 0); return readAllAsync(this); } },
        readAllSync: { value: function (...args) { arity(args, 0); return readAllSync(this); } },
        isTerminal: { value: function (...args) { return resource(this, "isTerminal", args, true); } },
        setRaw: { value: function (mode, opts) {
            state(this); arity(arguments, 1, 2); boolean(mode); options(opts, ["cbreak"]);
            throw failure("UNSUPPORTED");
        } },
        readable: { get: function () {
            const s = state(this, "reading", true);
            if (!s.readable) {
                s.reading = true;
                const receiver = this;
                s.readable = new Readable(record({
                    start(controller) { push(s.controllers, controller); },
                    async pull(controller) {
                        try {
                            const buffer = new Uint8(65536);
                            const n = await resource(receiver, "read", [buffer], false, true);
                            if (n === null) { s.reading = false; controller.close(); }
                            else controller.enqueue(subarray(buffer, 0, n));
                        } catch (error) { s.reading = false; controller.error(error); }
                    },
                    async cancel() {
                        // Native stream machinery waits for an active pull before
                        // releasing its direction; this Promise observes that lease.
                        if (s.activeRead) await s.activeRead;
                        s.reading = false;
                    },
                }), record({ highWaterMark: 0 }));
            }
            return s.readable;
        } },
        writable: { get: function () {
            const s = state(this, "writing", true);
            if (!s.writable) {
                s.writing = true;
                const receiver = this;
                s.writable = new Writable(record({
                    start(controller) { push(s.controllers, controller); },
                    async write(value) {
                        try {
                            const data = bytes(value);
                            for (let offset = 0; offset < byteLength(data);) {
                                const n = await resource(receiver, "write", [subarray(data, offset, minimum(offset + 65536, byteLength(data)))], false, true);
                                if (n <= 0) throw failure("IO");
                                offset += n;
                            }
                        } catch (error) { s.writing = false; throw error; }
                    },
                    close() { s.writing = false; },
                    abort() { s.writing = false; },
                }), record({}));
            }
            return s.writable;
        } },
    });
    if (typeof dispose === "symbol") defineProperty(filePrototype, dispose, { value: close });
    if (asyncDispose !== null) defineProperty(filePrototype, asyncDispose, { value: asyncDisposeFile });
    freeze(filePrototype);
    function file(token, opts) {
        const receiver = create(filePrototype);
        weakSet(files, receiver, record({
            token, closed: false, busy: false, read: opts.read !== false,
            write: !!(opts.write || opts.append), reading: false, writing: false, controllers: list(),
            readable: undefined, writable: undefined, activeRead: undefined,
        }));
        // Native finalizer registration must not strongly retain receiver.
        try { host.registerResource(receiver, token); }
        catch (error) {
            try { host.resourceSync(token, "close", {}); } catch { /* preserve first error */ }
            throw error;
        }
        return receiver;
    }

    function* directory(pathname, limit) {
        let cursor;
        let primary;
        const result = list();
        try {
            cursor = yield ["directoryOpen", { path: pathname, limit }];
            for (;;) {
                const batch = yield ["directoryRead", { cursor, limit: minimum(256, limit - result.length) }];
                if (!batch.length) break;
                if (batch.length > 256 || result.length + batch.length > limit) throw failure("TOO_LARGE");
                for (let i = 0; i < batch.length; i++) push(result, dirEntry(batch[i]));
            }
        } catch (error) { primary = error; throw error; }
        finally {
            if (cursor !== undefined) {
                try { yield ["directoryClose", { cursor }]; }
                catch (error) { if (primary === undefined) throw error; }
            }
        }
        sort(result, (a, b) => compare(a.name, b.name));
        return result;
    }
    // Effect generators share traversal policy without sync disk I/O in async
    // functions. Drivers collect active work and execute finally on return().
    function* readdirEffects(args) {
        arity(args, 1);
        const pathname = path(args[0]);
        const entries = yield* directory(pathname, 65536);
        for (let i = 0; i < entries.length; i++) yield { entry: entries[i] };
    }
    const walkKeys = ["maxDepth", "includeFiles", "includeDirs", "includeSymlinks", "followSymlinks", "canonicalize", "exts", "match", "skip"];
    function matchesRegex(list, value) {
        return arraySome(list, r => { r.lastIndex = 0; return regexExec(r, value) !== null; });
    }
    function hasParentSegment(pathname) {
        return regexTest(host.isWindows ? /(?:^(?:[a-z]:)?|[/\\])\.\.(?:$|[/\\])/i : /(?:^|\/)\.\.(?:$|\/)/, pathname);
    }
    function appendLookupChild(parent, name) {
        if (regexTest(host.isWindows ? /[/\\]$/ : /\/$/, parent)) return parent + name;
        return parent + (host.isWindows ? "\\" : "/") + name;
    }
    function toSlashSeparators(value) {
        if (!host.isWindows) return value;
        let out = "";
        let part = 0;
        for (let i = 0; i < value.length; i++) {
            if (charCodeAt(value, i) === 92) {
                out += stringSlice(value, part, i) + "/";
                part = i + 1;
            }
        }
        return part === 0 ? value : out + stringSlice(value, part);
    }
    function fromSlashSeparators(value) {
        if (!host.isWindows) return value;
        let out = "";
        let part = 0;
        for (let i = 0; i < value.length; i++) {
            if (charCodeAt(value, i) === 47) {
                out += stringSlice(value, part, i) + "\\";
                part = i + 1;
            }
        }
        return part === 0 ? value : out + stringSlice(value, part);
    }
    function mappedNativePath(baseLookup, baseDisplay, rawPath, preserveParents) {
        const sep = host.isWindows ? "\\" : "/";
        const base = toSlashSeparators(baseLookup);
        const raw = toSlashSeparators(rawPath);
        if (raw === base) return baseDisplay;
        const prefix = endsWith(base, "/") ? base : base + "/";
        if (!startsWith(raw, prefix)) return undefined;
        const suffixSlash = stringSlice(raw, prefix.length);
        if (preserveParents) {
            const suffix = host.isWindows ? fromSlashSeparators(suffixSlash) : suffixSlash;
            return endsWith(baseDisplay, sep) ? baseDisplay + suffix : baseDisplay + sep + suffix;
        }
        return pathOps.join(baseDisplay, suffixSlash);
    }
    function* legacyWalkEffects(root, opts, prune, budget = { count: 0 }, missing = false, initialMeta) {
        const maxDepth = minimum(opts.maxDepth ?? 64, 64);
        const canonicalize = opts.followSymlinks && opts.canonicalize !== false;
        const visited = new NativeSet();
        const emitted = new NativeSet();
        const emittedDirs = new NativeSet();
        const preserveParents = root.nativeLookup && hasParentSegment(root.path);
        const stack = record([{ path: root.path, lookup: root.lookup, depth: 0, canonicalPath: undefined }]);
        try {
            if (++budget.count > 65536) throw failure("TOO_LARGE");
            while (stack.length) {
                const current = pop(stack);
                let meta;
                try {
                    if (current.depth === 0 && initialMeta !== undefined) meta = initialMeta;
                    else meta = yield ["lstat", { path: current.lookup, options: {} }];
                }
                catch (error) { if (missing && isNotFoundError(error)) continue; throw error; }
                const canonicalLink = meta.isSymlink && canonicalize;
                let emittedPath = current.canonicalPath ?? current.path;
                if (meta.isSymlink && opts.followSymlinks) {
                    try { meta = yield ["stat", { path: current.lookup, options: {} }]; }
                    catch (error) { if (missing && isNotFoundError(error)) continue; throw error; }
                    if (canonicalLink) emittedPath = yield ["realpath", { path: current.lookup, options: {} }];
                }
                const entry = dirEntry({
                    name: pathOps.basename(emittedPath) || emittedPath,
                    isFile: meta.isFile, isDirectory: meta.isDirectory, isSymlink: meta.isSymlink,
                }, emittedPath);
                if ((opts.skip && matchesRegex(opts.skip, emittedPath)) || (prune && prune(entry, current.path))) continue;
                const descend = entry.isDirectory && current.depth < maxDepth;
                let dirIdentity;
                if (entry.isDirectory && opts.followSymlinks && (canonicalize || descend)) {
                    const d = descriptor(meta, "identity");
                    dirIdentity = d && own(d, "value") ? d.value : undefined;
                    if (typeof dirIdentity !== "string" || !dirIdentity) {
                        dirIdentity = canonicalLink ? emittedPath : yield ["realpath", { path: current.lookup, options: {} }];
                    }
                    if (typeof dirIdentity !== "string" || !dirIdentity) throw failure("UNSUPPORTED");
                }
                const include = entry.isDirectory ? opts.includeDirs !== false : entry.isSymlink ? opts.includeSymlinks !== false : opts.includeFiles !== false;
                const extension = !opts.exts || arraySome(opts.exts, ext => endsWith(emittedPath, startsWith(ext, ".") ? ext : "." + ext));
                const match = !opts.match || matchesRegex(opts.match, emittedPath);
                const duplicateCanonical = canonicalize &&
                    (setHas(emitted, emittedPath) || (entry.isDirectory && setHas(emittedDirs, dirIdentity)));
                if (include && extension && match && !duplicateCanonical) {
                    setAdd(emitted, emittedPath);
                    if (canonicalize && entry.isDirectory) setAdd(emittedDirs, dirIdentity);
                    yield { entry, logicalPath: current.path };
                }
                if (!descend) continue;
                if (opts.followSymlinks) {
                    if (setHas(visited, dirIdentity)) continue;
                    setAdd(visited, dirIdentity);
                }
                let children;
                try { children = yield* directory(current.lookup, 65536 - budget.count); }
                catch (error) { if (missing && isNotFoundError(error)) continue; throw error; }
                budget.count += children.length;
                for (let i = children.length - 1; i >= 0; i--) {
                    const name = children[i].name;
                    const display = preserveParents ? appendLookupChild(current.path, name) : pathOps.join(current.path, name);
                    push(stack, {
                        path: display,
                        lookup: root.nativeLookup ? appendLookupChild(current.lookup, name) : display,
                        depth: current.depth + 1,
                        canonicalPath: emittedPath === current.path ? undefined : pathOps.join(emittedPath, name),
                    });
                }
            }
        } catch (error) {
            if (weakHas(walkErrors, error)) throw error;
            throw new WalkError(hostError(error), root.path);
        } finally { stack.length = 0; setClear(visited); setClear(emitted); setClear(emittedDirs); }
    }
    function* walkEffects(root, opts, prune, budget = { count: 0 }, missing = false, initialMeta) {
        const maxDepth = minimum(opts.maxDepth ?? 64, 64);
        let nativeCursor;
        try {
            nativeCursor = yield ["walkOpen", { path: root.lookup ?? root.path, options: record({
                maxDepth,
                followSymlinks: !!opts.followSymlinks,
                canonicalize: !!opts.followSymlinks && opts.canonicalize !== false,
                includeFiles: opts.includeFiles !== false,
                // Directories are always visited so skip/glob can prune before
                // descent. Output filtering happens after that decision.
                includeDirs: true,
                includeSymlinks: opts.includeSymlinks !== false,
            }) }];
        } catch (error) {
            const message = error && error.message ? String(error.message) : "";
            if (message.includes("Unexpected operation") || message.includes("unknown operation")) {
                yield* legacyWalkEffects(root, record({ ...opts, maxDepth }), prune, budget, missing, initialMeta);
                return;
            }
            throw error;
        }
        if (typeof nativeCursor !== "number") {
            yield* legacyWalkEffects(root, record({ ...opts, maxDepth }), prune, budget, missing, initialMeta);
            return;
        }
        const cursor = nativeCursor;
        const followSymlinks = !!opts.followSymlinks;
        const canonicalize = followSymlinks && opts.canonicalize !== false;
        const baseLookup = root.lookup ?? root.path;
        const baseDisplay = root.path;
        const preserveParents = !!root.nativeLookup && hasParentSegment(baseDisplay);
        let primary;
        let closeFailed = false;
        try {
            for (;;) {
                let batch;
                try { batch = yield ["walkRead", { cursor, limit: 256 }]; }
                catch (error) {
                    if (missing && isNotFoundError(error)) break;
                    throw error;
                }
                if (!batch.length) break;
                if (batch.length > 256) throw failure("TOO_LARGE");
                budget.count += batch.length;
                if (budget.count > 65536) throw failure("TOO_LARGE");
                for (let i = 0; i < batch.length; i++) {
                    const item = batch[i];
                    const rawPath = item.path;
                    const mapped = mappedNativePath(baseLookup, baseDisplay, rawPath, preserveParents);
                    const outPath = mapped === undefined ? rawPath : mapped;
                    const entry = dirEntry({
                        name: pathOps.basename(outPath) || outPath,
                        isFile: item.isFile,
                        isDirectory: item.isDirectory,
                        isSymlink: item.isSymlink,
                    }, outPath);
                    if ((opts.skip && matchesRegex(opts.skip, outPath)) || (prune && prune(entry, outPath))) {
                        if (entry.isDirectory) {
                            // The native cursor stops after each directory so
                            // walkSkip can prune before descent. Do not also
                            // suppress later aliases by a prefix scan.
                            yield ["walkSkip", { cursor, path: rawPath }];
                        }
                        continue;
                    }
                    const include = entry.isDirectory
                        ? opts.includeDirs !== false
                        : entry.isSymlink
                            ? opts.includeSymlinks !== false
                            : opts.includeFiles !== false;
                    const extension = !opts.exts || arraySome(opts.exts, ext =>
                        endsWith(outPath, startsWith(ext, ".") ? ext : "." + ext));
                    const match = !opts.match || matchesRegex(opts.match, outPath);
                    if (include && extension && match) yield { entry, logicalPath: outPath };
                }
            }
        } catch (error) {
            primary = weakHas(walkErrors, error) ? error : new WalkError(hostError(error), root.path);
            throw primary;
        } finally {
            if (cursor !== undefined) {
                try { yield ["walkClose", { cursor }]; }
                catch (error) {
                    closeFailed = true;
                    if (primary === undefined) primary = hostError(error);
                }
            }
        }
        if (closeFailed || primary !== undefined) throw primary;
    }
    function* walkStart(args) {
        arity(args, 1, 2);
        const raw = path(args[0]);
        const opts = options(args[1], walkKeys);
        let lookup, meta;
        try {
            // Anchor once, but let the backend interpret or reject parent segments.
            lookup = anchorNativePath(raw);
            meta = yield ["lstat", { path: lookup, options: {} }];
        }
        catch (error) { throw new WalkError(hostError(error), raw); }
        const display = hasParentSegment(raw) ? pathOps.stripTrailing(raw) : pathOps.normalize(raw);
        yield* walkEffects({ path: display, lookup, nativeLookup: true }, opts, undefined, undefined, false, meta);
    }
    const compileGlob = createFsGlob(failure, host.encode, host.isWindows);
    function* globStart(args) {
        arity(args, 1, 2);
        let pattern = path(args[0]);
        const opts = options(args[1], ["root", "exclude", "includeDirs", "followSymlinks", "canonicalize", "extended", "globstar", "caseInsensitive"]);
        const root = pathOps.isAbsolute(pattern) ? pathOps.parse(pattern).root : pathOps.resolve(opts.root ?? callSync("cwd", {}));
        function absolutePattern(value) {
            if (pathOps.isAbsolute(value)) return value;
            const trailing = regexTest(host.isWindows ? /[/\\]$/ : /\/$/, value);
            const resolved = pathOps.resolve(root, value);
            return trailing ? resolved + (host.isWindows ? "\\" : "/") : resolved;
        }
        pattern = absolutePattern(pattern);
        const budget = { work: 0 };
        const matcher = compileGlob(pattern, opts, budget, true);
        const excludes = arrayMap(opts.exclude ?? [], value => compileGlob(absolutePattern(value), opts, budget, true));
        const prune = (entry, logicalPath) => arraySome(excludes, test => test(logicalPath, entry.isDirectory)) ||
            (entry.isDirectory && !matcher.canDescend(logicalPath) && !matcher(logicalPath, true));
        const results = new NativeMap();
        // Search from the literal prefix, not the volume root. Never interpret
        // escaped punctuation as a filesystem name before the matcher sees it.
        // A case-insensitive literal prefix cannot safely be looked up by its
        // spelling on a case-sensitive backend. Match it while enumerating.
        const search = opts.caseInsensitive ? root : matcher.root || root;
        let rootMeta;
        try { rootMeta = yield ["stat", { path: root, options: {} }]; }
        catch (error) { if (isNotFoundError(error)) return; throw new WalkError(hostError(error), root); }
        if (!rootMeta.isDirectory) throw new WalkError(failure("NOT_A_DIRECTORY"), root);
        let exists;
        try {
            if (search === root) exists = rootMeta;
            else exists = yield ["lstat", { path: search, options: {} }];
        }
        catch (error) { if (isNotFoundError(error)) return; throw new WalkError(hostError(error), search); }
        if (!exists.isDirectory && !(exists.isSymlink && opts.followSymlinks) && search !== matcher.literal) {
            throw new WalkError(failure("NOT_A_DIRECTORY"), search);
        }
        const walk = walkEffects({ path: search, lookup: search, nativeLookup: false }, record({ ...opts, maxDepth: 64, includeSymlinks: true }), prune, { count: search === root ? 0 : 1 }, true, exists);
        let step = generatorNext(walk);
        try {
            while (!step.done) {
                if (own(step.value, "entry")) {
                    const entry = step.value.entry;
                    if ((!entry.isDirectory || opts.includeDirs !== false) && matcher(step.value.logicalPath, entry.isDirectory)) mapSet(results, entry.path, entry);
                    step = generatorNext(walk);
                } else {
                    let response;
                    try { response = yield step.value; }
                    catch (error) { step = generatorThrow(walk, error); continue; }
                    step = generatorNext(walk, response);
                }
            }
        } finally { if (!step.done) yield* finish(walk); }
        const sorted = list();
        const values = mapValues(results);
        for (let step = mapIteratorNext(values); !step.done; step = mapIteratorNext(values)) push(sorted, step.value);
        sort(sorted, (a, b) => compare(a.path, b.path));
        for (let i = 0; i < sorted.length; i++) yield { entry: sorted[i] };
    }
    function* finish(iterator) {
        let step = generatorReturn(iterator);
        while (!step.done) step = generatorNext(iterator, yield step.value);
    }
    function syncIterator(effects) {
        let done = false;
        function advance(method, value) {
            if (done) return record({ value: undefined, done: true });
            let step = generatorStep(effects, method, value);
            for (;;) {
                if (step.done) { done = true; return record({ value: step.value, done: true }); }
                if (own(step.value, "entry")) return record({ value: step.value.entry, done: false });
                try { step = generatorNext(effects, callSync(step.value[0], step.value[1])); }
                catch (error) { step = generatorThrow(effects, error); }
            }
        }
        return {
            next() { return advance("next"); },
            return() { return advance("return"); },
            [iteratorSymbol]() { return this; },
        };
    }
    function asyncIterator(effects) {
        let done = false;
        let queue = promiseResolve();
        const held = record({ cursor: 0, open: false });
        async function advance(method) {
            if (done) return record({ value: undefined, done: true });
            let step = generatorStep(effects, method);
            for (;;) {
                if (step.done) { done = true; return record({ value: step.value, done: true }); }
                if (own(step.value, "entry")) return record({ value: step.value.entry, done: false });
                const op = step.value[0];
                try {
                    const response = await callAsync(op, step.value[1], null);
                    if (op === "walkOpen" && typeof response === "number") {
                        held.cursor = response;
                        held.open = true;
                    } else if (op === "walkClose") {
                        held.open = false;
                    }
                    step = generatorNext(effects, response);
                }
                catch (error) { step = generatorThrow(effects, error); }
            }
        }
        function enqueue(method) {
            const result = promiseThen(queue, () => advance(method));
            queue = promiseThen(result, undefined, () => {});
            return result;
        }
        const iterator = record({
            next() { return enqueue("next"); },
            return() { return enqueue("return"); },
            [asyncIteratorSymbol]() { return this; },
        });
        if (walkFinalizers) walkFinalizers.register(iterator, held);
        return iterator;
    }
    const walkFinalizers = NativeFinalizationRegistry ? new NativeFinalizationRegistry((token) => {
        if (!token.open || !token.cursor) return;
        try { callSync("walkClose", record({ cursor: token.cursor })); }
        catch { /* abandoned cursor close is best-effort */ return; }
        token.open = false;
    }) : null;
    const api = { AlreadyExistsError, NotFoundError, SubdirectoryMoveError, WalkError };
    const operations = [
        "chmod", "chown", "copyFile", "cp", "create", "emptyDir", "ensureDir", "ensureFile",
        "ensureLink", "ensureSymlink", "isDir", "isFile", "link", "lstat", "mkdir", "mkdtemp",
        "mktemp", "move", "open", "readFile", "readTextFile", "readlink", "realpath", "rename",
        "rm", "stat", "symlink", "truncate", "utimes", "writeFile", "writeFileAtomic", "writeTextFile",
    ];
    for (const op of operations) {
        api[op] = function (...args) { return invokeAsync(op, args); };
        api[op + "Sync"] = function (...args) { return invokeSync(op, args); };
    }
    for (const [name, factory] of [["readdir", readdirEffects], ["walk", walkStart], ["expandGlob", globStart]]) {
        api[name] = function (...args) { return asyncIterator(factory(args)); };
        api[name + "Sync"] = function (...args) { return syncIterator(factory(args)); };
    }
    const MAX_TEXT_LINES = 1000000;
    function splitLines(text) {
        if (text.length === 0) return freeze(list());
        let count = 1;
        for (let i = 0; i < text.length; i++) {
            if (charCodeAt(text, i) === 10) count++;
        }
        if (charCodeAt(text, text.length - 1) === 10) count--;
        if (count > MAX_TEXT_LINES) {
            throw dataError(new NativeRangeError("text exceeds 1000000 lines"), "RangeError", "VAEL_FS_TOO_LARGE");
        }
        const lines = list();
        let start = 0;
        for (let i = 0; i <= text.length; i++) {
            if (i === text.length || charCodeAt(text, i) === 10) {
                let end = i;
                if (end > start && charCodeAt(text, end - 1) === 13) end--;
                push(lines, stringSlice(text, start, end));
                start = i + 1;
            }
        }
        if (text.length > 0 && charCodeAt(text, text.length - 1) === 10) pop(lines);
        return lines;
    }
    function readTextFileLinesSync(...args) {
        return freeze(splitLines(invokeSync("readTextFile", args)));
    }
    function frozenDescriptor(value, enumerable) {
        return record({
            value, enumerable, writable: false, configurable: false,
        });
    }
    const MAX_TEXT_BYTES = 32 * 1024 * 1024;
    function boundedReadOptions(options) {
        if (options === undefined) return record({ maxBytes: MAX_TEXT_BYTES });
        const copy = record({ ...options });
        const requested = copy.maxBytes;
        copy.maxBytes = requested === undefined ? MAX_TEXT_BYTES : minimum(requested, MAX_TEXT_BYTES);
        return copy;
    }
    function nextLine(text, index) {
        if (index > text.length) return record({ done: true });
        if (index === text.length) return record({ done: true });
        let end = index;
        while (end < text.length && charCodeAt(text, end) !== 10) end++;
        if (end === text.length && text.length > 0 && charCodeAt(text, text.length - 1) === 10 && index === text.length) {
            return record({ done: true });
        }
        let lineEnd = end;
        if (lineEnd > index && charCodeAt(text, lineEnd - 1) === 13) lineEnd--;
        if (end === text.length && index === end && text.length > 0 && charCodeAt(text, text.length - 1) === 10) {
            return record({ done: true });
        }
        const value = stringSlice(text, index, lineEnd);
        const next = end < text.length ? end + 1 : text.length + 1;
        if (end === text.length - 1 && charCodeAt(text, end) === 10 && next > text.length && lineEnd === end && index === end) {
            return record({ done: true, next });
        }
        return record({ value, next, done: false });
    }
    // Returns an async iterator directly so `for await` does not need `await`.
    // The read starts on the first next(), not at iterator creation.
    function readTextFileLines(path, options) {
        let text = "";
        let index = 0;
        let loaded = false;
        let closed = false;
        let started = false;
        let textPromise;
        const iterator = record({});
        const doneResult = () => {
            releaseText();
            index = 0;
            return record({ value: undefined, done: true });
        };
        const produce = () => {
            if (closed) return doneResult();
            if (text.length > MAX_TEXT_BYTES) throw failure("TOO_LARGE");
            const step = nextLine(text, index);
            if (step.done) {
                closed = true;
                return doneResult();
            }
            index = step.next;
            return record({ value: step.value, done: false });
        };
        function releaseText() {
            text = null;
            textPromise = null;
        }
        function startRead() {
            if (started) return textPromise;
            // Copy options before marking the iterator started. A throw here
            // must leave a later next() able to retry.
            const readOptions = boundedReadOptions(options);
            started = true;
            textPromise = invokeAsync("readTextFile", [path, readOptions]);
            return textPromise;
        }
        defineProperty(iterator, asyncIteratorSymbol, frozenDescriptor(function () { return this; }, false));
        defineProperty(iterator, "next", frozenDescriptor(function () {
            if (closed) return promiseResolve(doneResult());
            if (loaded) return promiseResolve(produce());
            const pending = startRead();
            return promiseThen(pending, full => {
                textPromise = null;
                if (closed) {
                    text = null;
                    return doneResult();
                }
                loaded = true;
                text = full;
                return produce();
            }, error => {
                textPromise = null;
                text = null;
                // A rejected read is terminal. Later next() must resolve done
                // and must not pass the cleared promise to promiseThen.
                if (closed) return doneResult();
                closed = true;
                throw error;
            });
        }, true));
        defineProperty(iterator, "return", frozenDescriptor(function () {
            closed = true;
            index = 0;
            const pending = textPromise;
            releaseText();
            if (started && pending) {
                promiseThen(pending, () => { releaseText(); }, () => { releaseText(); });
            }
            return promiseResolve(record({ value: undefined, done: true }));
        }, true));
        return iterator;
    }
    function readJson(path, options) {
        const promise = invokeAsync("readTextFile", [path, boundedReadOptions(options)]);
        return promiseThen(promise, text => {
            if (text.length > MAX_TEXT_BYTES) throw failure("TOO_LARGE");
            return jsonParse(text);
        });
    }
    function readJsonSync(path, options) {
        const text = invokeSync("readTextFile", [path, boundedReadOptions(options)]);
        if (text.length > MAX_TEXT_BYTES) throw failure("TOO_LARGE");
        return jsonParse(text);
    }
    const MAX_WRITE_JSON_BYTES = 32 * 1024 * 1024;
    const MAX_JSON_DEPTH = 64;
    const MAX_JSON_NODES = 100000;
    const JSON_HEX = "0123456789abcdef";
    function jsonHex4(code) {
        return JSON_HEX[(code >> 12) & 15] + JSON_HEX[(code >> 8) & 15] + JSON_HEX[(code >> 4) & 15] + JSON_HEX[code & 15];
    }
    function jsonGap(space) {
        if (typeof space === "number") {
            if (!finite(space) || space <= 0) return "";
            const count = minimum(10, space | 0);
            return stringSlice("          ", 0, count);
        }
        if (typeof space === "string") return space.length > 10 ? stringSlice(space, 0, 10) : space;
        return "";
    }
    function jsonEmit(chunks, budget, text) {
        let bytes = 0;
        for (let i = 0; i < text.length; i++) {
            const code = charCodeAt(text, i);
            if (code < 0x80) bytes += 1;
            else if (code < 0x800) bytes += 2;
            else if (code >= 0xD800 && code <= 0xDBFF && i + 1 < text.length) {
                const next = charCodeAt(text, i + 1);
                if (next >= 0xDC00 && next <= 0xDFFF) { bytes += 4; i++; continue; }
                bytes += 3;
            } else bytes += 3;
            if (budget.bytes + bytes > MAX_WRITE_JSON_BYTES) throw failure("TOO_LARGE");
        }
        budget.bytes += bytes;
        push(chunks, text);
    }
    function jsonString(chunks, budget, value) {
        jsonEmit(chunks, budget, "\"");
        let start = 0;
        for (let i = 0; i < value.length; i++) {
            const code = charCodeAt(value, i);
            let escape = "";
            if (code === 0x22) escape = "\\\"";
            else if (code === 0x5c) escape = "\\\\";
            else if (code === 0x08) escape = "\\b";
            else if (code === 0x09) escape = "\\t";
            else if (code === 0x0a) escape = "\\n";
            else if (code === 0x0c) escape = "\\f";
            else if (code === 0x0d) escape = "\\r";
            else if (code < 0x20) escape = "\\u00" + jsonHex4(code).slice(2);
            else if (code >= 0xD800 && code <= 0xDFFF) {
                const next = i + 1 < value.length ? charCodeAt(value, i + 1) : 0;
                // A valid pair is one supplementary character. Consume both
                // units here so the low surrogate is not escaped as unpaired.
                if (code <= 0xDBFF && next >= 0xDC00 && next <= 0xDFFF) {
                    i += 1;
                    continue;
                }
                escape = "\\u" + jsonHex4(code);
            }
            if (escape) {
                if (i > start) jsonEmit(chunks, budget, stringSlice(value, start, i));
                jsonEmit(chunks, budget, escape);
                start = i + 1;
            }
        }
        if (start < value.length) jsonEmit(chunks, budget, stringSlice(value, start));
        jsonEmit(chunks, budget, "\"");
    }
    function jsonPrepare(value, key) {
        if (value !== null && (typeof value === "object" || typeof value === "function")) {
            const method = value.toJSON;
            if (typeof method === "function") value = apply(method, value, [key]);
        }
        if (value !== null && typeof value === "object") {
            const brand = apply(objectToString, value, []);
            if (brand === "[object Number]") value = apply(numberValueOf, value, []);
            else if (brand === "[object String]") value = NativeString(value);
            else if (brand === "[object Boolean]") value = apply(booleanValueOf, value, []);
        }
        return value;
    }
    function jsonText(value, space) {
        const gap = jsonGap(space);
        const chunks = list();
        const budget = { bytes: 0, nodes: 0 };
        const stack = new NativeWeakSet();
        function indent(level) {
            if (!gap) return;
            jsonEmit(chunks, budget, "\n");
            for (let i = 0; i < level; i++) jsonEmit(chunks, budget, gap);
        }
        function chargeNode() {
            if (budget.nodes >= MAX_JSON_NODES) throw failure("TOO_LARGE");
            budget.nodes++;
        }
        function write(node, key, depth) {
            if (depth > MAX_JSON_DEPTH || budget.nodes >= MAX_JSON_NODES) throw failure("TOO_LARGE");
            budget.nodes++;
            if (node === null) { jsonEmit(chunks, budget, "null"); return; }
            const kind = typeof node;
            if (kind === "string") { jsonString(chunks, budget, node); return; }
            if (kind === "number") {
                jsonEmit(chunks, budget, finite(node) ? NativeString(node) : "null");
                return;
            }
            if (kind === "boolean") { jsonEmit(chunks, budget, node ? "true" : "false"); return; }
            if (kind === "bigint") throw new NativeTypeError("Do not know how to serialize a BigInt");
            if (kind === "undefined" || kind === "function" || kind === "symbol") {
                throw new NativeTypeError("JSON value is not serializable");
            }
            if (kind !== "object") throw new NativeTypeError("JSON value is not serializable");
            if (weakHas(stack, node)) throw new NativeTypeError("JSON value is not serializable");
            weakAdd(stack, node);
            if (arrayIsArray(node)) {
                jsonEmit(chunks, budget, "[");
                const length = node.length;
                let emitted = 0;
                for (let i = 0; i < length; i++) {
                    if (emitted && !gap) jsonEmit(chunks, budget, ",");
                    if (gap && emitted) jsonEmit(chunks, budget, ",");
                    if (gap) indent(depth + 1);
                    const prepared = jsonPrepare(node[i], NativeString(i));
                    const childKind = typeof prepared;
                    if (prepared === undefined || childKind === "function" || childKind === "symbol") {
                        // Holes still cost a step, or a sparse array can do
                        // unbounded work under the byte cap.
                        chargeNode();
                        jsonEmit(chunks, budget, "null");
                    } else {
                        write(prepared, NativeString(i), depth + 1);
                    }
                    emitted++;
                }
                if (gap && emitted) indent(depth);
                jsonEmit(chunks, budget, "]");
            } else {
                jsonEmit(chunks, budget, "{");
                const names = keys(node);
                // Charge every own key, including symbols and non-enumerable
                // names, before the loop can skip them.
                if (budget.nodes + names.length > MAX_JSON_NODES) throw failure("TOO_LARGE");
                budget.nodes += names.length;
                let emitted = 0;
                for (let i = 0; i < names.length; i++) {
                    const name = names[i];
                    if (typeof name !== "string") continue;
                    const descriptorOf = descriptor(node, name);
                    if (!descriptorOf || !descriptorOf.enumerable) continue;
                    const child = node[name];
                    const prepared = jsonPrepare(child, name);
                    const childKind = typeof prepared;
                    if (prepared === undefined || childKind === "function" || childKind === "symbol") {
                        // Omitted values are still visits.
                        chargeNode();
                        continue;
                    }
                    if (emitted) jsonEmit(chunks, budget, ",");
                    if (gap) indent(depth + 1);
                    jsonString(chunks, budget, name);
                    jsonEmit(chunks, budget, gap ? ": " : ":");
                    write(prepared, name, depth + 1);
                    emitted++;
                }
                if (gap && emitted) indent(depth);
                jsonEmit(chunks, budget, "}");
            }
            weakDelete(stack, node);
        }
        try { write(jsonPrepare(value, ""), "", 0); }
        catch (error) {
            if (error instanceof NativeTypeError && error.message === "JSON value is not serializable" && (value === undefined || typeof value === "function" || typeof value === "symbol")) {
                throw error;
            }
            throw error;
        }
        if (!chunks.length) throw new NativeTypeError("JSON value is not serializable");
        return arrayJoin(chunks, "");
    }
    function writeJson(path, value, options) {
        const text = jsonText(value);
        return options === undefined
            ? invokeAsync("writeFileAtomic", [path, text])
            : invokeAsync("writeFileAtomic", [path, text, options]);
    }
    function writeJsonSync(path, value, options) {
        const text = jsonText(value);
        return options === undefined
            ? invokeSync("writeFileAtomic", [path, text])
            : invokeSync("writeFileAtomic", [path, text, options]);
    }
    api.readTextFileLines = readTextFileLines;
    api.readTextFileLinesSync = readTextFileLinesSync;
    api.readJson = readJson;
    api.readJsonSync = readJsonSync;
    api.writeJson = writeJson;
    api.writeJsonSync = writeJsonSync;
    api.isNotFoundError = isNotFoundError;
    api.isAlreadyExistsError = isAlreadyExistsError;
    api.isPermissionDeniedError = isPermissionDeniedError;
    for (const name of ["cwd", "uid", "gid", "umask"]) api[name] = function (...args) {
        arity(args, 0, name === "umask" ? 1 : 0);
        return callSync(name, name === "umask" && args[0] !== undefined ? { mask: integer(args[0], 0o777) } : {});
    };
    const ordered = {};
    for (const name of Object.keys(api).sort()) defineProperty(ordered, name, {
        value: api[name], enumerable: true, writable: false, configurable: false,
    });
    // Each private generator has its own prototype. Pin the protocol there so
    // yield* never consults a polluted shared GeneratorPrototype.
    for (const factory of [directory, readdirEffects, walkEffects, walkStart, globStart, finish]) {
        defineProperties(factory.prototype, {
            next: { value: generator.next }, throw: { value: generator.throw },
            return: { value: generator.return },
            [iteratorSymbol]: { value: function () { return this; } },
        });
        freeze(factory.prototype);
    }
    return freeze(ordered);
}
