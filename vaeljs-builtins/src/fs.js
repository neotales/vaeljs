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
    const NativeMap = Map;
    const NativeString = String;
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
        copy: ["overwrite", "preserveTimestamps"], copyFile: ["overwrite"], move: ["overwrite"],
        mkdir: ["recursive", "mode"], rm: ["recursive"], mktemp: ["dir", "prefix", "suffix"],
        mkdtemp: ["dir", "prefix", "suffix"], symlink: ["type"],
        open: ["read", "write", "append", "truncate", "create", "createNew", "mode"],
        readFile: ["maxBytes", "signal"], readTextFile: ["maxBytes", "signal"],
        writeFile: ["append", "create", "createNew", "mode", "signal", "maxBytes"],
        writeTextFile: ["append", "create", "createNew", "mode", "signal", "maxBytes"],
        writeFileAtomic: ["sync", "overwrite", "mode", "signal"],
    };
    Object.setPrototypeOf(schemas, null);
    const twoPaths = new Set(["copy", "copyFile", "move", "link", "ensureLink", "ensureSymlink", "symlink", "rename"]);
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
        let required = setHas(twoPaths, op) || setHas(writeOps, op) || op === "chmod" ? 2 : op === "chown" || op === "utime" ? 3 : 1;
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
        if (op === "utime") { request.atime = time(args[1]); request.mtime = time(args[2]); }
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
        if (includes(["copy", "copyFile", "move"], op) && opts.overwrite === undefined) opts.overwrite = false;
        if (op === "copy" && opts.preserveTimestamps === undefined) opts.preserveTimestamps = false;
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
        // to settle. While reading, wake only the current read, then detach.
        async function dispatch(run) {
            if (signal === undefined) return run();
            const unsubscribe = host.subscribe(signal, observe);
            try { check(); return await run(); }
            finally { unsubscribe(); }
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
        if (op === "read" || op === "write") {
            arity(args, 1);
            let data = bytes(args[0], false);
            if (byteLength(data) > 1048576) throw failure("TOO_LARGE");
            if (op === "write") data = bytes(data);
            return op === "read" ? { data, length: byteLength(data) } : { data };
        }
        if (op === "truncate") { arity(args, 0, 1); return { len: args[0] === undefined ? 0 : integer(args[0]) }; }
        if (op === "utime") { arity(args, 2); return { atime: time(args[0]), mtime: time(args[1]) }; }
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
        return value;
    }
    function resource(receiver, op, args, sync, internal = false) {
        const direction = op === "read" ? "reading" : op === "write" ? "writing" : null;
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
            finally { s.busy = false; }
        })();
        if (op === "read") s.activeRead = promiseThen(active, undefined, () => {});
        return active;
    }
    const filePrototype = create(null);
    for (const op of ["read", "write", "stat", "sync", "syncData", "truncate", "utime", "lock", "unlock"]) {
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
    function* walkEffects(root, opts, prune, budget = { count: 0 }, missing = false, initialMeta) {
        const maxDepth = opts.maxDepth ?? 64;
        const canonicalize = opts.followSymlinks && opts.canonicalize !== false;
        const visited = new NativeSet();
        const emitted = new NativeSet();
        const emittedDirs = new NativeSet();
        // Glob matching retains its lexical paths; walk preserves native traversal.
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
                const hardDepth = current.depth === 64 && maxDepth > 64;
                const descend = entry.isDirectory && (current.depth < minimum(maxDepth, 64) || hardDepth);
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
                // A symlink in an ancestor can give the same directory two display paths.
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
                if (hardDepth) {
                    // A zero-cap acquisition probes for a first child without
                    // materializing descendants beyond the safety depth.
                    yield* directory(current.lookup, 0);
                    continue;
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
        const walk = walkEffects({ path: search, lookup: search, nativeLookup: false }, record({ ...opts, maxDepth: Infinity, includeSymlinks: true }), prune, { count: search === root ? 0 : 1 }, true, exists);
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
        async function advance(method) {
            if (done) return record({ value: undefined, done: true });
            let step = generatorStep(effects, method);
            for (;;) {
                if (step.done) { done = true; return record({ value: step.value, done: true }); }
                if (own(step.value, "entry")) return record({ value: step.value.entry, done: false });
                try { step = generatorNext(effects, await callAsync(step.value[0], step.value[1], null)); }
                catch (error) { step = generatorThrow(effects, error); }
            }
        }
        function enqueue(method) {
            const result = promiseThen(queue, () => advance(method));
            queue = promiseThen(result, undefined, () => {});
            return result;
        }
        return {
            next() { return enqueue("next"); },
            return() { return enqueue("return"); },
            [asyncIteratorSymbol]() { return this; },
        };
    }
    const api = { AlreadyExistsError, NotFoundError, SubdirectoryMoveError, WalkError };
    const operations = [
        "chmod", "chown", "copy", "copyFile", "create", "emptyDir", "ensureDir", "ensureFile",
        "ensureLink", "ensureSymlink", "isdir", "isfile", "link", "lstat", "mkdir", "mkdtemp",
        "mktemp", "move", "open", "readFile", "readTextFile", "readlink", "realpath", "rename",
        "rm", "stat", "symlink", "truncate", "utime", "writeFile", "writeFileAtomic", "writeTextFile",
    ];
    for (const op of operations) {
        api[op] = function (...args) { return invokeAsync(op, args); };
        api[op + "Sync"] = function (...args) { return invokeSync(op, args); };
    }
    for (const [name, factory] of [["readdir", readdirEffects], ["walk", walkStart], ["expandGlob", globStart]]) {
        api[name] = function (...args) { return asyncIterator(factory(args)); };
        api[name + "Sync"] = function (...args) { return syncIterator(factory(args)); };
    }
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
