    // Route at the shared host boundary: callbacks, promises, streams and
    // filtered cp all use these hooks. A reserved path never reaches a disk op.
    const hasNpmFs = hasOwn(host, "fsIsNpmPath") && typeof host.fsIsNpmPath === "function";
    const isNpmFsPath = hasNpmFs ? host.fsIsNpmPath : () => false;
    const npmFsError = (code, message) => makeNodeError(makeError, code, message);
    const npmFsReadOnly = () => {
        throw npmFsError("EROFS", "npm package filesystem is read-only");
    };
    function guardNpmMutation(path) {
        if (isNpmFsPath(path)) npmFsReadOnly();
    }
    const { fsMod, fsPromisesMod, toFsPath } = ((host) => {
    const BigIntCtor = bootProtos.NativeBigInt;

    function shieldFsResult(value) {
        // Promise resolution reads `then` even on plain host result objects.
        objectDefineProperty(value, "then", {
            __proto__: null, value: undefined, writable: true, configurable: true,
        });
        return value;
    }

    // Virtual descriptors are outside the native host table. Issuance is
    // monotonic so a closed snapshot still routes to the async EBADF path.
    const firstVirtualFd = 0x100000000;
    let nextVirtualFd = firstVirtualFd;
    if (hasNpmFs) {
        const asPromise = async (fn, args) => reflectApplyIntrinsic(fn, undefined, args);
        function route(name, virtual, virtualAsync = null) {
            const syncName = `fs${name}Sync`;
            const asyncName = `fs${name}Async`;
            const sync = host[syncName];
            const asyncOp = host[asyncName];
            host[syncName] = (...args) => reflectApplyIntrinsic(
                isNpmFsPath(args[0]) ? virtual : sync, undefined, args,
            );
            // Async readFile selects its own native hook to unwrap the
            // private snapshot without awaiting a guest-visible byte view.
            if (typeof asyncOp === "function" && virtualAsync !== false) {
                const runVirtual = virtualAsync === null
                    ? (args) => asPromise(virtual, args)
                    : (args) => reflectApplyIntrinsic(virtualAsync, undefined, args);
                host[asyncName] = (...args) => isNpmFsPath(args[0])
                    ? runVirtual(args)
                    : reflectApplyIntrinsic(asyncOp, undefined, args);
            }
        }
        const stat = (meta) => ({
            __proto__: null,
            size: meta.size ?? 0,
            isFile: meta.size !== null,
            isDirectory: meta.size === null,
            isSymbolicLink: false,
            mode: meta.size === null ? 0o40555 : 0o100444,
        });
        // `meta.path` is the canonical slash-separated tail below the
        // virtual root. Resolve it as a plain path (never re-parse it as
        // a URL, so `#`/`?`/`%`/spaces in segments stay literal): POSIX
        // yields `/__vael_npm__/<path>`, and on Windows the rooted path
        // gains the current drive, matching `npm_url_to_virtual_path`
        // (`std::path::absolute` through the current drive, NURL-20) and
        // therefore `fileURLToPath` of the originating `npm://` URL.
        // Capture the separator at factory initialization (before user
        // code runs): `pathMod` is user-mutable, and `pathMod.resolve`
        // consults mutable `process.cwd()`, so neither may be consulted
        // here. On Windows the OS cwd is read via the host boundary
        // (`host.processCwd()`), never `process.cwd()`.
        const virtualPathSep = pathMod.sep;
        const isWinVirtualPath = virtualPathSep === "\\";
        const canonical = (meta) => {
            if (!isWinVirtualPath) return `/__vael_npm__/${meta.path}`;
            let drive = "";
            try {
                const hostCwd = host.processCwd();
                if (typeof hostCwd === "string" && hostCwd.length >= 2
                    && bootProtos.stringCharCodeAt(hostCwd, 1) === 58) {
                    const first = bootProtos.stringCharCodeAt(hostCwd, 0);
                    if ((first >= 65 && first <= 90) || (first >= 97 && first <= 122)) {
                        drive = stringSlice(hostCwd, 0, 2);
                    }
                }
            } catch {
                drive = "";
            }
            const tail = stringReplaceAll(meta.path, "/", "\\");
            return drive === "" ? `\\__vael_npm__\\${tail}` : `${drive}\\__vael_npm__\\${tail}`;
        };
        function list(path, recursive) {
            const base = canonical(host.fsNpmStat(path));
            const entries = host.fsNpmReaddir(path, recursive);
            for (let i = 0; i < entries.length; i++) {
                const { path: relative, directory } = entries[i];
                const slash = bootProtos.stringLastIndexOfIntrinsic(relative, "/");
                entries[i] = {
                    __proto__: null,
                    name: stringSlice(relative, slash + 1),
                    relativePath: relative,
                    parentPath: slash < 0 ? base : `${base}${virtualPathSep}${isWinVirtualPath ? stringReplaceAll(stringSlice(relative, 0, slash), "/", "\\") : stringSlice(relative, 0, slash)}`,
                    isFile: !directory,
                    isDirectory: directory,
                    isSymbolicLink: false,
                };
            }
            return entries;
        }
        route("ReadFile", host.fsNpmRead, false);
        route("Stat", (path) => stat(host.fsNpmStat(path)));
        route("Exists", (path) => {
            try {
                host.fsNpmStat(path);
                return true;
            } catch (error) {
                if (error.code === "ENOENT" || error.code === "ENOTDIR") return false;
                throw error;
            }
        });
        route("Realpath", (path) => canonical(host.fsNpmStat(path)));
        route("Access", (path, mode) => {
            if ((mode & ~7) !== 0) throw npmFsError("EINVAL", "invalid access mode flags");
            const meta = host.fsNpmStat(path);
            if ((mode & 2) || ((mode & 1) && meta.size !== null)) {
                throw npmFsError("EACCES", "npm virtual path does not allow requested access");
            }
        });
        route("Readdir", (path) => list(path, false), async (path) => shieldFsResult(list(path, false)));
        route("ReaddirRecursive", (path) => list(path, true), async (path) => shieldFsResult(list(path, true)));
        route("Readlink", (path) => {
            host.fsNpmStat(path);
            throw npmFsError("EINVAL", "npm virtual path is not a symlink");
        });
        const mutators = ["WriteFile", "Utimes", "Mkdir", "Rm", "Unlink", "Mkdtemp",
            "Truncate", "Chmod", "Chown", "Lchmod", "Lchown", "Lutimes"];
        for (let i = 0; i < mutators.length; i++) {
            const name = mutators[i];
            if (typeof host[`fs${name}Sync`] === "function") route(name, npmFsReadOnly);
        }
        const pairOps = ["Rename", "CopyFile", "Cp", "Symlink", "Link"];
        const suffixes = ["Sync", "Async"];
        for (let i = 0; i < pairOps.length; i++) {
            for (let j = 0; j < suffixes.length; j++) {
                const name = `fs${pairOps[i]}${suffixes[j]}`;
                const original = host[name];
                if (typeof original !== "function") continue;
                host[name] = (...args) => {
                    if (isNpmFsPath(args[1]) || isNpmFsPath(args[0])) {
                        if (j === 1) return asPromise(npmFsReadOnly, []);
                        npmFsReadOnly();
                    }
                    return reflectApplyIntrinsic(original, undefined, args);
                };
            }
        }
        const watch = host.fsWatch;
        if (typeof watch === "function") {
            host.fsWatch = (path, options, callback) => {
                if (isNpmFsPath(path)) throw npmFsError("ENOSYS", "cannot watch an npm virtual path");
                return watch(path, options, callback);
            };
        }

        let openBytes = 0;
        let openCount = 0;
        const openFiles = new Map();
        function reserveFile(path, flags) {
            if (flags !== "r" && flags !== "rs" && flags !== "sr" && flags !== 0) npmFsReadOnly();
            const meta = host.fsNpmStat(path);
            if (meta.size === null) throw npmFsError("EISDIR", "npm virtual path is a directory");
            if (openCount >= 256 || openBytes + meta.size > MAX_FS_READ_BYTES) {
                throw npmFsError("EMFILE", "npm virtual descriptor budget exceeded");
            }
            openBytes += meta.size;
            openCount++;
            return meta;
        }
        function releaseFile(meta) {
            openBytes -= meta.size;
            openCount--;
        }
        function installFile(meta, bytes) {
            if (taByteLengthOf(bytes) !== meta.size) {
                throw npmFsError("EIO", "npm virtual snapshot size differs from pinned metadata");
            }
            const fd = nextVirtualFd++;
            bootProtos.mapSetIntrinsic(openFiles, fd, { __proto__: null, bytes, meta, position: 0 });
            return fd;
        }
        route("Open", (path, flags) => {
            const meta = reserveFile(path, flags);
            try {
                return installFile(meta, host.fsNpmRead(path));
            } catch (error) {
                releaseFile(meta);
                throw error;
            }
        }, async (path, flags) => {
            const meta = reserveFile(path, flags);
            try {
                const promise = host.fsNpmReadAsync(path);
                objectDefineProperty(promise, "constructor", { __proto__: null, value: bootProtos.NativePromise });
                const snapshot = await promise;
                return installFile(meta, snapshot.bytes);
            } catch (error) {
                releaseFile(meta);
                throw error;
            }
        });
        function routeFd(name, virtual) {
            const syncName = `fs${name}Sync`;
            const asyncName = `fs${name}Async`;
            const sync = host[syncName];
            const asyncOp = host[asyncName];
            const run = (args) => {
                const fd = args[0];
                const entry = bootProtos.mapGetIntrinsic(openFiles, fd);
                if (entry === undefined) throw npmFsError("EBADF", "invalid npm virtual descriptor");
                return virtual(entry, fd, args[1], args[2], args[3]);
            };
            if (typeof sync === "function") {
                host[syncName] = (...args) => args[0] >= firstVirtualFd
                    ? run(args)
                    : reflectApplyIntrinsic(sync, undefined, args);
            }
            if (typeof asyncOp === "function") {
                host[asyncName] = (...args) => args[0] >= firstVirtualFd
                    ? asPromise(run, [args])
                    : reflectApplyIntrinsic(asyncOp, undefined, args);
            }
        }
        routeFd("Read", (entry, _fd, target, position, bigPosition) => {
            // An offset too large to represent exactly as a Number is past
            // the end of any npm snapshot.
            const start = bigPosition === undefined ? position ?? entry.position : +bigPosition;
            const count = Math.max(0, Math.min(taByteLengthOf(target), entry.meta.size - start));
            if (count === 0) return 0;
            const source = new makeUint8Array(taBufferOf(entry.bytes), taByteOffsetOf(entry.bytes) + start, count);
            typedArraySet(target, source);
            if (position === null && bigPosition === undefined) entry.position += count;
            return count;
        });
        routeFd("Fstat", (entry) => stat(entry.meta));
        routeFd("Close", (entry, fd) => {
            bootProtos.mapDeleteIntrinsic(openFiles, fd);
            releaseFile(entry.meta);
        });
        routeFd("Fsync", () => {});
        routeFd("Fdatasync", () => {});
        routeFd("Write", npmFsReadOnly);
        routeFd("Ftruncate", npmFsReadOnly);
        routeFd("Fchmod", npmFsReadOnly);
    }

    function isUint8ArrayPath(value) {
        if (value instanceof makeUint8Array) return true;
        try {
            return taTagOf(value) === "Uint8Array";
        } catch {
            return false;
        }
    }

    function rejectNulPath(path) {
        if (typeof path === "string" && path.indexOf("\0") !== -1) {
            throw makeNodeError(makeError, "EINVAL", "path must not contain a NUL byte");
        }
    }

    function toFsPath(pathLike) {
        if (typeof pathLike === "string") {
            rejectNulPath(pathLike);
            return pathLike;
        }
        if (pathLike instanceof URL) {
            return host.urlFileToPath(pathLike.href);
        }
        if (isUint8ArrayPath(pathLike)) {
            let backing = null;
            try {
                backing = taBufferOf(pathLike);
            } catch {
                backing = null;
            }
            if (backing !== null && isSharedArrayBuffer(backing)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"path\" argument must not be a SharedArrayBuffer view",
                );
            }
            // Fail closed before encode. `bufferEncode` replaces invalid UTF-8
            // with U+FFFD, and a C-string encode could also stop at NUL.
            if (!host.bufferIsUtf8(pathLike)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_VALUE",
                    "path buffer contains invalid UTF-8 bytes",
                );
            }
            const byteLength = pathLike.byteLength;
            for (let i = 0; i < byteLength; i++) {
                if (pathLike[i] === 0) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_VALUE",
                        "path must not contain a NUL byte",
                    );
                }
            }
            const decoded = host.bufferEncode(pathLike, "utf8");
            if (typeof decoded !== "string") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"path\" argument must be a string, URL, Buffer, or Uint8Array",
                );
            }
            rejectNulPath(decoded);
            return decoded;
        }
        if (pathLike !== null && typeof pathLike === "object") {
            let tag;
            try {
                tag = taTagOf(pathLike);
            } catch {
                tag = undefined;
            }
            if (tag !== undefined) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"path\" argument must be a string, URL, Buffer, or Uint8Array",
                );
            }
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            "The \"path\" argument must be a string, URL, Buffer, or Uint8Array",
        );
    }

    // -------------------------------------------------------------------------
    // node:fs & node:fs/promises
    // -------------------------------------------------------------------------
    function readEncodingOption(options) {
        if (options === undefined || options === null) return null;
        if (typeof options === "string") return normalizeEncoding(options);
        if (typeof options === "object") {
            const rawEnc = ownOpt(options, "encoding");
            return rawEnc === undefined || rawEnc === null
                ? null
                : normalizeEncoding(rawEnc);
        }
        throw new makeTypeError("options must be a string or an object");
    }

    function writeOptions(options, defaultAppend) {
        if (options === undefined || options === null) {
            return { encoding: "utf8", append: defaultAppend, mode: 0o666 };
        }
        if (typeof options === "string") {
            return { encoding: normalizeEncoding(options), append: defaultAppend, mode: 0o666 };
        }
        if (typeof options === "object") {
            const rawEnc = ownOpt(options, "encoding");
            const encoding = rawEnc === undefined || rawEnc === null
                ? "utf8"
                : normalizeEncoding(rawEnc);
            const append = defaultAppend || ownOpt(options, "flag") === "a";
            const mode = parseModeArg(ownOpt(options, "mode"), 0o666);
            return { encoding, append, mode };
        }
        throw new makeTypeError("options must be a string or an object");
    }

    function parseFd(fd) {
        if (typeof fd !== "number" || !numberIsInteger(fd) || fd < 0) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fd must be a non-negative integer");
        }
        return fd;
    }

    function parseOpenFlagsArg(flags) {
        if (flags === undefined || flags === null) return "r";
        if (typeof flags === "string" || (typeof flags === "number" && numberIsInteger(flags) && flags >= 0)) {
            return flags;
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "flags must be a string or non-negative integer");
    }

    function parseOctalMode(text) {
        const invalid = () => makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "mode must be a valid octal string");
        if (text.length === 0) throw invalid();
        let mode = 0;
        for (let index = 0; index < text.length; index++) {
            const digit = text[index];
            if (digit < "0" || digit > "7") throw invalid();
            mode = mode * 8 + (digit - "0");
        }
        return mode;
    }

    function parseModeArg(mode, fallback) {
        if (mode === undefined || mode === null) {
            if (fallback !== undefined) return fallback;
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "mode must be a number or octal string");
        }
        if (typeof mode === "string") mode = parseOctalMode(mode);
        if (typeof mode !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "mode must be a number or octal string");
        }
        if (!numberIsInteger(mode) || mode < 0 || mode > 0xffffffff) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "mode must be an unsigned 32-bit integer");
        }
        return mode;
    }

    function mkdirOptions(options) {
        if (options !== null && typeof options === "object") {
            // Like other FS options, own reads may invoke accessors or proxy traps.
            return {
                recursive: !!ownOpt(options, "recursive"),
                mode: parseModeArg(ownOpt(options, "mode"), 0o777),
            };
        }
        return { recursive: false, mode: parseModeArg(options, 0o777) };
    }

    function parsePositionArg(pos) {
        if (pos === undefined || pos === null) return null;
        return validateNonNegInt(pos, "position");
    }

    function parseReadBufferArgs(buffer, offsetOrOpts, length, position) {
        const view = readViewSlice(buffer);
        if (view === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffer must be an ArrayBufferView");
        }
        let off = 0;
        let len;
        let pos = null;
        if (offsetOrOpts !== undefined && offsetOrOpts !== null && typeof offsetOrOpts === "object") {
            off = ownOpt(offsetOrOpts, "offset") ?? 0;
            len = ownOpt(offsetOrOpts, "length");
            pos = parsePositionArg(ownOpt(offsetOrOpts, "position"));
        } else {
            if (offsetOrOpts !== undefined && offsetOrOpts !== null) off = offsetOrOpts;
            len = length;
            pos = parsePositionArg(position);
        }
        validateNonNegInt(off, "offset");
        if (off > view.byteLength) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "offset is out of range");
        }
        const resolvedLen = len === undefined || len === null ? view.byteLength - off : validateNonNegInt(len, "length");
        if (off + resolvedLen > view.byteLength) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "length extends beyond buffer");
        }
        return { slice: typedArraySubarray(view, off, off + resolvedLen), position: pos };
    }

    function parseWriteBufferArgs(dataOrBuf, offsetOrPos, lengthOrEnc, position) {
        if (typeof dataOrBuf === "string") {
            const pos = parsePositionArg(offsetOrPos);
            const enc = lengthOrEnc === undefined || lengthOrEnc === null ? "utf8" : lengthOrEnc;
            const bytes = host.bufferDecode(dataOrBuf, normalizeEncoding(enc));
            return { slice: bytes, position: pos, isString: true };
        }
        const view = readViewSlice(dataOrBuf);
        if (view === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffer must be a string or ArrayBufferView");
        }
        const off = offsetOrPos === undefined || offsetOrPos === null ? 0 : validateNonNegInt(offsetOrPos, "offset");
        if (off > view.byteLength) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "offset is out of range");
        }
        const resolvedLen = lengthOrEnc === undefined || lengthOrEnc === null
            ? view.byteLength - off
            : validateNonNegInt(lengthOrEnc, "length");
        if (off + resolvedLen > view.byteLength) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "length extends beyond buffer");
        }
        return {
            slice: typedArraySubarray(view, off, off + resolvedLen),
            position: parsePositionArg(position),
            isString: false,
        };
    }

    function fsOptions(options) {
        if (options === undefined || options === null) return { __proto__: null };
        if (typeof options === "object" && !arrayIsArray(options)) return options;
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
    }

    function validateFstatOptions(options) {
        if (ownOpt(fsOptions(options), "bigint") === true) {
            throw makeNodeError(makeTypeError, "ERR_NOT_IMPLEMENTED", "BigInt fstat results are not supported");
        }
    }

    function readlinkEncoding(options) {
        const enc = typeof options === "string" ? options : ownOpt(fsOptions(options), "encoding");
        return enc === "buffer" ? enc : fsTextEncoding(enc);
    }

    function fsTextEncoding(encoding) {
        if (encoding != null && typeof encoding !== "string") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "encoding must be a string");
        }
        if (encoding != null) {
            try {
                return normalizeEncoding(encoding);
            } catch {
                throw makeNodeError(makeTypeError, "ERR_UNKNOWN_ENCODING", "unsupported encoding");
            }
        }
        return "utf8";
    }

    function formatReadlinkTarget(target, enc) {
        if (enc === "utf8") return target;
        const bytes = host.bufferDecode(target, "utf8");
        if (enc === "buffer") return toBuffer(bytes);
        return host.bufferEncode(bytes, enc);
    }

    function normalizeCpOptions(options) {
        options = fsOptions(options);
        const filter = ownOpt(options, "filter");
        if (filter !== undefined && typeof filter !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.filter must be a function");
        }
        const force = ownOpt(options, "force");
        return {
            nativeOpts: {
                __proto__: null,
                recursive: Boolean(ownOpt(options, "recursive")),
                force: force === undefined ? true : Boolean(force),
                errorOnExist: Boolean(ownOpt(options, "errorOnExist")),
                dereference: Boolean(ownOpt(options, "dereference")),
                verbatimSymlinks: Boolean(ownOpt(options, "verbatimSymlinks")),
            },
            filter: filter ?? null,
        };
    }

    function validateCpCallbackOptions(options) {
        // The existing sync/promise APIs coerce flags. The callback API checks
        // their types before starting work, and consumes each own option once.
        options = fsOptions(options);
        const flags = ["recursive", "force", "errorOnExist", "dereference", "verbatimSymlinks"];
        const validated = { __proto__: null, filter: ownOpt(options, "filter") };
        for (let i = 0; i < flags.length; i++) {
            const name = flags[i];
            const value = ownOpt(options, name);
            if (value !== undefined && typeof value !== "boolean") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `options.${name} must be a boolean`);
            }
            validated[name] = value;
        }
        return normalizeCpOptions(validated);
    }

    class Stats {
        constructor(raw) {
            defineDataProp(this, "size", ownOpt(raw, "size") ?? 0);
            defineDataProp(this, "mode", ownOpt(raw, "mode") ?? 0);
            defineDataProp(this, "uid", ownOpt(raw, "uid") ?? 0);
            defineDataProp(this, "gid", ownOpt(raw, "gid") ?? 0);
            defineDataProp(this, "dev", ownOpt(raw, "dev") ?? 0);
            defineDataProp(this, "ino", ownOpt(raw, "ino") ?? 0);
            defineDataProp(this, "nlink", ownOpt(raw, "nlink") ?? 0);
            defineDataProp(this, "rdev", ownOpt(raw, "rdev") ?? 0);
            defineDataProp(this, "blksize", ownOpt(raw, "blksize") ?? 0);
            defineDataProp(this, "blocks", ownOpt(raw, "blocks") ?? 0);
            const times = ["atime", "mtime", "ctime", "birthtime"];
            for (let i = 0; i < times.length; i++) {
                const key = times[i];
                const ms = ownOpt(raw, `${key}Ms`) ?? 0;
                defineDataProp(this, `${key}Ms`, ms);
                defineDataProp(this, key, new Date(ms));
            }
            const kinds = ["isFile", "isDirectory", "isSymbolicLink", "isFIFO", "isSocket", "isBlockDevice", "isCharacterDevice"];
            for (let i = 0; i < kinds.length; i++) {
                const key = kinds[i];
                defineDataProp(this, `_${key}`, Boolean(ownOpt(raw, key)));
            }
        }
        isFile() { return this._isFile; }
        isDirectory() { return this._isDirectory; }
        isSymbolicLink() { return this._isSymbolicLink; }
        isFIFO() { return this._isFIFO; }
        isSocket() { return this._isSocket; }
        isBlockDevice() { return this._isBlockDevice; }
        isCharacterDevice() { return this._isCharacterDevice; }
    }

    shieldFsResult(Stats.prototype);

    class Dirent {
        constructor(raw, parentPath) {
            this.name = raw.name;
            this.parentPath = raw.parentPath ?? parentPath;
            // Node 22 aliases `dirent.path` to `parentPath`.
            this.path = this.parentPath;
            this._isFile = Boolean(raw.isFile);
            this._isDirectory = Boolean(raw.isDirectory);
            this._isSymbolicLink = Boolean(raw.isSymbolicLink);
        }
        isFile() { return this._isFile; }
        isDirectory() { return this._isDirectory; }
        isSymbolicLink() { return this._isSymbolicLink; }
    }

    function readdirFlags(options) {
        const obj = options && typeof options === "object" ? options : null;
        return {
            withFileTypes: Boolean(obj && ownOpt(obj, "withFileTypes")),
            recursive: Boolean(obj && ownOpt(obj, "recursive")),
        };
    }

    function mapReaddirEntries(entries, resolved, flags) {
        if (flags.recursive) {
            return flags.withFileTypes
                ? entries.map((e) => new Dirent(e, e.parentPath ?? resolved))
                : entries.map((e) => e.relativePath);
        }
        return flags.withFileTypes
            ? entries.map((e) => new Dirent(e, resolved))
            : entries.map((e) => e.name);
    }

    function parseTimeLike(value, name) {
        if (value instanceof Date) {
            const ms = value.getTime();
            if (!numberIsFinite(ms)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a valid Date`);
            }
            return ms / 1000;
        }
        if (typeof value === "number") {
            if (!numberIsFinite(value)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a finite number`);
            }
            return value;
        }
        if (typeof value === "string") {
            if (value.length === 0) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `${name} must be a numeric string`);
            }
            const parsed = Number(value);
            if (!numberIsFinite(parsed)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a finite numeric string`);
            }
            return parsed;
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            `${name} must be a Date, finite number, or numeric string`,
        );
    }

    const fsConstants = Object.freeze({
        F_OK: 0,
        R_OK: 4,
        W_OK: 2,
        X_OK: 1,
        COPYFILE_EXCL: 1,
        COPYFILE_FICLONE: 2,
        COPYFILE_FICLONE_FORCE: 4,
    });

    const MAX_CP_DEPTH = 64;
    const MAX_CP_ENTRIES = 100000;
    const MAX_FS_READ_BYTES = 64 * 1024 * 1024;

    function validateCpStep(state, depth) {
        if (depth > MAX_CP_DEPTH) {
            throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cp exceeded maximum directory depth");
        }
        state.entries += 1;
        if (state.entries > MAX_CP_ENTRIES) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `cp exceeded maximum entry count (${MAX_CP_ENTRIES})`);
        }
    }

    function isSameOrDescendantPath(srcCanon, destResolved) {
        const isWin = osMeta.platform === "win32";
        const s = isWin ? srcCanon.toLowerCase() : srcCanon;
        const d = isWin ? destResolved.toLowerCase() : destResolved;
        if (d === s) return true;
        const prefix = s.endsWith(pathMod.sep) ? s : s + pathMod.sep;
        return d.startsWith(prefix);
    }

    function assertCpCopyableType(st) {
        if (!st.isFile && !st.isDirectory && !st.isSymbolicLink) {
            throw makeNodeError(makeError, "EINVAL", "cp only supports regular files, directories, and symbolic links");
        }
    }

    function lstatMaybeSync(p) {
        try {
            return host.fsStatSync(p, false);
        } catch (err) {
            if (err && err.code === "ENOENT") return null;
            throw err;
        }
    }

    function resolveCpDescendantSync(p) {
        let probe = pathMod.resolve(p);
        const tail = [];
        while (true) {
            if (lstatMaybeSync(probe) !== null) {
                let resolved = host.fsRealpathSync(probe);
                for (let i = tail.length - 1; i >= 0; i--) {
                    resolved = pathMod.join(resolved, tail[i]);
                }
                return resolved;
            }
            const parent = pathMod.dirname(probe);
            if (parent === probe) return probe;
            tail.push(pathMod.basename(probe));
            probe = parent;
        }
    }

    function checkCpPreflightSync(src, dest, nativeOpts) {
        const st = nativeOpts.dereference ? host.fsStatSync(src, true) : host.fsStatSync(src, false);
        if (st.isDirectory) {
            if (!nativeOpts.recursive) {
                throw makeNodeError(makeError, "EISDIR", "cannot copy a directory without recursive: true");
            }
            const srcCanon = host.fsRealpathSync(src);
            const destResolved = resolveCpDescendantSync(dest);
            if (isSameOrDescendantPath(srcCanon, destResolved)) {
                throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cannot copy a directory into itself or its own descendant");
            }
        } else {
            const destMeta = lstatMaybeSync(dest);
            if (destMeta !== null && !destMeta.isSymbolicLink) {
                const srcCanon = host.fsRealpathSync(src);
                const destCanon = host.fsRealpathSync(dest);
                if (srcCanon === destCanon) {
                    throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cannot copy an entry onto itself");
                }
            }
        }
        return st;
    }

    function cpSyncWithFilter(src, dest, nativeOpts, filter, state, depth) {
        validateCpStep(state, depth);
        const shouldCopy = filter(src, dest);
        if (typeof shouldCopy !== "boolean") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_RETURN_VALUE", "filter must return a boolean for synchronous copy");
        }
        if (!shouldCopy) return;
        // The filter may change what either path resolves to. Recheck before
        // mutating this entry; this is not an atomic filesystem guard.
        const st = checkCpPreflightSync(src, dest, nativeOpts);
        if (st.isDirectory) {
            let canonDir = null;
            if (nativeOpts.dereference) {
                canonDir = host.fsRealpathSync(src);
                if (state.activeDirs.has(canonDir)) {
                    throw makeNodeError(makeError, "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY", "cp detected a directory symlink cycle");
                }
                state.activeDirs.add(canonDir);
            }
            try {
                const destMeta = lstatMaybeSync(dest);
                if (destMeta !== null) {
                    if (!destMeta.isDirectory) {
                        if (!nativeOpts.force) {
                            if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", "destination already exists");
                            return;
                        }
                        host.fsUnlinkSync(dest);
                        host.fsMkdirSync(dest, false, 0o777);
                    }
                } else {
                    host.fsMkdirSync(dest, true, 0o777);
                }
                const entries = host.fsReaddirSync(src);
                for (let i = 0; i < entries.length; i++) {
                    const name = entries[i].name;
                    cpSyncWithFilter(pathMod.join(src, name), pathMod.join(dest, name), nativeOpts, filter, state, depth + 1);
                }
            } finally {
                if (canonDir !== null) state.activeDirs.delete(canonDir);
            }
            return;
        }
        if (st.isSymbolicLink && !nativeOpts.dereference) {
            const target = host.fsReadlinkSync(src);
            const destMeta = lstatMaybeSync(dest);
            if (destMeta !== null) {
                if (!nativeOpts.force) {
                    if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", "destination already exists");
                    return;
                }
                host.fsUnlinkSync(dest);
            }
            let symType = "file";
            try {
                if (host.fsStatSync(src, true).isDirectory) symType = "dir";
            } catch {
                symType = "file";
            }
            host.fsSymlinkSync(target, dest, symType);
            return;
        }
        assertCpCopyableType(st);
        const destMeta = lstatMaybeSync(dest);
        if (!nativeOpts.force && destMeta !== null) {
            if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", "destination already exists");
            return;
        }
        host.fsCopyFileSync(src, dest, nativeOpts.force);
    }

    const MAX_RMDIR_RETRIES = 31;
    const MAX_RMDIR_RETRY_DELAY_MS = 1000;

    function parseRmdirOptions(options) {
        if (options === undefined || options === null) {
            return { recursive: false, maxRetries: 0, retryDelay: 100 };
        }
        if (typeof options !== "object" || arrayIsArray(options)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"options\" argument must be of type object");
        }
        const recursive = Boolean(ownOpt(options, "recursive"));
        let maxRetries = ownOpt(options, "maxRetries");
        if (maxRetries === undefined || maxRetries === null) maxRetries = 0;
        if (typeof maxRetries !== "number" || !numberIsInteger(maxRetries) || maxRetries < 0 || maxRetries > MAX_RMDIR_RETRIES) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxRetries must be an integer in 0..=31");
        }
        let retryDelay = ownOpt(options, "retryDelay");
        if (retryDelay === undefined || retryDelay === null) retryDelay = 100;
        if (typeof retryDelay !== "number" || !numberIsInteger(retryDelay) || retryDelay < 0 || retryDelay > MAX_RMDIR_RETRY_DELAY_MS) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "retryDelay must be an integer in 0..=1000");
        }
        return { recursive, maxRetries, retryDelay };
    }

    function isRetryableRmdir(err) {
        const code = err && err.code;
        return code === "EBUSY" || code === "EMFILE" || code === "ENFILE" || code === "ENOTEMPTY" || code === "EPERM";
    }

    function delayRmdirRetry(ms) {
        if (ms <= 0) return Promise.resolve();
        // timersMod is assigned later in this factory when node:timers exists.
        if (typeof timersMod !== "undefined" && timersMod && typeof timersMod.setTimeout === "function") {
            return new Promise((resolve) => {
                timersMod.setTimeout(resolve, ms);
            });
        }
        return Promise.reject(makeNodeError(
            makeError,
            "ERR_NOT_IMPLEMENTED",
            "rmdir retryDelay requires node:timers",
        ));
    }

    function assertRmdirDirectory(stat) {
        if (!stat || !stat.isDirectory) {
            throw makeNodeError(makeError, "ENOTDIR", "not a directory, rmdir");
        }
    }

    function rmdirOnceSync(resolved, recursive) {
        const stat = host.fsStatSync(resolved, false);
        assertRmdirDirectory(stat);
        host.fsRmSync(resolved, recursive, false);
    }

    function rmdirSyncImpl(path, options) {
        const resolved = toFsPath(path);
        guardNpmMutation(resolved);
        const opts = parseRmdirOptions(options);
        // Sync retryDelay is not a sleep. The isolate has no sync yield, so
        // retries run immediately instead of busy-spinning. Async rmdir waits
        // on node:timers when that module is available.
        const attempts = opts.recursive ? opts.maxRetries + 1 : 1;
        let lastErr;
        for (let i = 0; i < attempts; i++) {
            try {
                rmdirOnceSync(resolved, opts.recursive);
                return;
            } catch (err) {
                lastErr = err;
                if (!opts.recursive || !isRetryableRmdir(err) || i + 1 >= attempts) {
                    throw err;
                }
            }
        }
        throw lastErr;
    }

    async function rmdirOnceAsync(resolved, recursive) {
        const stat = await host.fsStatAsync(resolved, false);
        assertRmdirDirectory(stat);
        await host.fsRmAsync(resolved, recursive, false);
    }

    async function rmdirAsyncImpl(path, options) {
        const resolved = toFsPath(path);
        guardNpmMutation(resolved);
        const opts = parseRmdirOptions(options);
        const attempts = opts.recursive ? opts.maxRetries + 1 : 1;
        let lastErr;
        for (let i = 0; i < attempts; i++) {
            try {
                await rmdirOnceAsync(resolved, opts.recursive);
                return;
            } catch (err) {
                lastErr = err;
                if (!opts.recursive || !isRetryableRmdir(err) || i + 1 >= attempts) {
                    throw err;
                }
                await delayRmdirRetry(opts.retryDelay);
            }
        }
        throw lastErr;
    }

    const fsSyncFields = {
        readFileSync(path, options) {
            const enc = readEncodingOption(options);
            const bytes = host.fsReadFileSync(toFsPath(path));
            return enc === null ? toBuffer(bytes) : host.bufferEncode(bytes, enc);
        },
        writeFileSync(path, data, options) {
            const opts = writeOptions(options, false);
            host.fsWriteFileSync(toFsPath(path), toBytes(data, opts.encoding), opts.append, opts.mode);
        },
        appendFileSync(path, data, options) {
            const opts = writeOptions(options, true);
            host.fsWriteFileSync(toFsPath(path), toBytes(data, opts.encoding), opts.append, opts.mode);
        },
        existsSync(path) {
            return host.fsExistsSync(toFsPath(path));
        },
        statSync(path) {
            return new Stats(host.fsStatSync(toFsPath(path), true));
        },
        lstatSync(path) {
            return new Stats(host.fsStatSync(toFsPath(path), false));
        },
        readdirSync(path, options) {
            const resolved = toFsPath(path);
            const flags = readdirFlags(options);
            const entries = flags.recursive
                ? host.fsReaddirRecursiveSync(resolved)
                : host.fsReaddirSync(resolved);
            return mapReaddirEntries(entries, resolved, flags);
        },
        utimesSync(path, atime, mtime) {
            host.fsUtimesSync(toFsPath(path), parseTimeLike(atime, "atime"), parseTimeLike(mtime, "mtime"));
        },
        mkdirSync(path, options) {
            const { recursive, mode } = mkdirOptions(options);
            host.fsMkdirSync(toFsPath(path), recursive, mode);
        },
        rmSync(path, options) {
            const recursive = Boolean(options && typeof options === "object" && ownOpt(options, "recursive"));
            const force = Boolean(options && typeof options === "object" && ownOpt(options, "force"));
            host.fsRmSync(toFsPath(path), recursive, force);
        },
        rmdirSync(path, options) {
            rmdirSyncImpl(path, options);
        },
        unlinkSync(path) {
            host.fsUnlinkSync(toFsPath(path));
        },
        renameSync(oldPath, newPath) {
            host.fsRenameSync(toFsPath(oldPath), toFsPath(newPath));
        },
        copyFileSync(src, dest, mode = 0) {
            const overwrite = (Number(mode) & fsConstants.COPYFILE_EXCL) === 0;
            host.fsCopyFileSync(toFsPath(src), toFsPath(dest), overwrite);
        },
        realpathSync(path) {
            return host.fsRealpathSync(toFsPath(path));
        },
        mkdtempSync(prefix) {
            return host.fsMkdtempSync(assertString(prefix, "prefix"));
        },
        openSync(path, flags, mode) {
            return host.fsOpenSync(toFsPath(path), parseOpenFlagsArg(flags), parseModeArg(mode, 0o666));
        },
        readSync(fd, buffer, offsetOrOpts, length, position) {
            const parsed = parseReadBufferArgs(buffer, offsetOrOpts, length, position);
            return host.fsReadSync(parseFd(fd), parsed.slice, parsed.position);
        },
        writeSync(fd, data, offsetOrPos, lengthOrEnc, position) {
            const parsed = parseWriteBufferArgs(data, offsetOrPos, lengthOrEnc, position);
            return host.fsWriteSync(parseFd(fd), parsed.slice, parsed.position);
        },
        closeSync(fd) {
            host.fsCloseSync(parseFd(fd));
        },
        fstatSync(fd, options) {
            const parsed = parseFd(fd);
            validateFstatOptions(options);
            return new Stats(host.fsFstatSync(parsed));
        },
        fsyncSync(fd) {
            host.fsFsyncSync(parseFd(fd));
        },
        ftruncateSync(fd, len = 0) {
            host.fsFtruncateSync(parseFd(fd), validateNonNegInt(len ?? 0, "len"));
        },
        truncateSync(path, len = 0) {
            host.fsTruncateSync(toFsPath(path), validateNonNegInt(len ?? 0, "len"));
        },
        accessSync(path, mode = fsConstants.F_OK) {
            host.fsAccessSync(toFsPath(path), parseModeArg(mode, fsConstants.F_OK));
        },
        symlinkSync(target, path, type) {
            host.fsSymlinkSync(
                toFsPath(target),
                toFsPath(path),
                type === undefined || type === null ? undefined : assertString(type, "type"),
            );
        },
        readlinkSync(path, options) {
            const resolved = toFsPath(path);
            const encoding = readlinkEncoding(options);
            return formatReadlinkTarget(host.fsReadlinkSync(resolved), encoding);
        },
        chmodSync(path, mode) {
            host.fsChmodSync(toFsPath(path), parseModeArg(mode));
        },
        cpSync(src, dest, options) {
            const srcPath = toFsPath(src);
            const destPath = toFsPath(dest);
            cpResolvedSync(srcPath, destPath, normalizeCpOptions(options));
        },
        constants: fsConstants,
        Dirent,
    };

    function cpResolvedSync(src, dest, { nativeOpts, filter }) {
        guardNpmMutation(src);
        guardNpmMutation(dest);
        if (filter === null) return host.fsCpSync(src, dest, nativeOpts);
        checkCpPreflightSync(src, dest, nativeOpts);
        cpSyncWithFilter(src, dest, nativeOpts, filter, { __proto__: null, entries: 0, activeDirs: new Set() }, 0);
    }

    let fsPromisesMod;
    let cpResolvedAsync;
    if (hasFsPromises) {
        class FileHandle {
            _fd;
            _closed = false;
            constructor(fd) { this._fd = fd; }
            get fd() {
                return this._fd;
            }
            _ensureOpen() {
                if (this._closed) {
                    throw makeNodeError(makeError, "EBADF", "file closed");
                }
            }
            async read(buffer, offset, length, position) {
                this._ensureOpen();
                const parsed = parseReadBufferArgs(buffer, offset, length, position);
                const bytesRead = await host.fsReadAsync(this._fd, parsed.slice, parsed.position);
                return { bytesRead, buffer };
            }
            async write(data, offsetOrPos, lengthOrEnc, position) {
                this._ensureOpen();
                const parsed = parseWriteBufferArgs(data, offsetOrPos, lengthOrEnc, position);
                const bytesWritten = await host.fsWriteAsync(this._fd, parsed.slice, parsed.position);
                return { bytesWritten, buffer: data };
            }
            async readFile(options) {
                this._ensureOpen();
                const enc = readEncodingOption(options);
                const chunks = [];
                let total = 0;
                const chunkBuf = new makeUint8Array(65536);
                while (true) {
                    const n = await host.fsReadAsync(this._fd, chunkBuf, null);
                    if (n === 0) break;
                    if (total + n > MAX_FS_READ_BYTES) {
                        throw makeNodeError(
                            makeRangeError,
                            "ERR_OUT_OF_RANGE",
                            `File size exceeds maximum read limit (${MAX_FS_READ_BYTES} bytes)`,
                        );
                    }
                    const copy = chunkBuf.slice(0, n);
                    chunks.push(copy);
                    total += n;
                }
                const out = new makeUint8Array(total);
                let pos = 0;
                for (let i = 0; i < chunks.length; i++) {
                    typedArraySet(out, chunks[i], pos);
                    pos += chunks[i].length;
                }
                return enc === null ? toBuffer(out) : host.bufferEncode(out, enc);
            }
            async writeFile(data, options) {
                this._ensureOpen();
                const opts = writeOptions(options, false);
                const bytes = toBytes(data, opts.encoding);
                let offset = 0;
                while (offset < bytes.length) {
                    const n = await host.fsWriteAsync(this._fd, typedArraySubarray(bytes, offset), null);
                    if (n === 0) break;
                    offset += n;
                }
            }
            async appendFile(data, options) {
                await this.writeFile(data, options);
            }
            async stat() {
                this._ensureOpen();
                return new Stats(await host.fsFstatAsync(this._fd));
            }
            async sync() {
                this._ensureOpen();
                await host.fsFsyncAsync(this._fd);
            }
            async datasync() {
                this._ensureOpen();
                if (typeof host.fsFdatasyncAsync === "function") {
                    await host.fsFdatasyncAsync(this._fd);
                } else {
                    await host.fsFsyncAsync(this._fd);
                }
            }
            async truncate(len = 0) {
                this._ensureOpen();
                await host.fsFtruncateAsync(this._fd, validateNonNegInt(len ?? 0, "len"));
            }
            async chmod(mode) {
                this._ensureOpen();
                await host.fsFchmodAsync(this._fd, parseModeArg(mode));
            }
            async close() {
                if (this._closed) return;
                this._closed = true;
                await host.fsCloseAsync(this._fd);
            }
            async [Symbol.asyncDispose]() {
                await this.close();
            }
        }

        async function lstatMaybeAsync(p) {
            try {
                return await host.fsStatAsync(p, false);
            } catch (err) {
                if (err && err.code === "ENOENT") return null;
                throw err;
            }
        }

        async function resolveCpDescendantAsync(p) {
            let probe = pathMod.resolve(p);
            const tail = [];
            while (true) {
                if ((await lstatMaybeAsync(probe)) !== null) {
                    let resolved = await host.fsRealpathAsync(probe);
                    for (let i = tail.length - 1; i >= 0; i--) {
                        resolved = pathMod.join(resolved, tail[i]);
                    }
                    return resolved;
                }
                const parent = pathMod.dirname(probe);
                if (parent === probe) return probe;
                tail.push(pathMod.basename(probe));
                probe = parent;
            }
        }

        async function checkCpPreflightAsync(src, dest, nativeOpts) {
            const st = nativeOpts.dereference ? await host.fsStatAsync(src, true) : await host.fsStatAsync(src, false);
            if (st.isDirectory) {
                if (!nativeOpts.recursive) {
                    throw makeNodeError(makeError, "EISDIR", "cannot copy a directory without recursive: true");
                }
                const srcCanon = await host.fsRealpathAsync(src);
                const destResolved = await resolveCpDescendantAsync(dest);
                if (isSameOrDescendantPath(srcCanon, destResolved)) {
                    throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cannot copy a directory into itself or its own descendant");
                }
            } else {
                const destMeta = await lstatMaybeAsync(dest);
                if (destMeta !== null && !destMeta.isSymbolicLink) {
                    const srcCanon = await host.fsRealpathAsync(src);
                    const destCanon = await host.fsRealpathAsync(dest);
                    if (srcCanon === destCanon) {
                        throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cannot copy an entry onto itself");
                    }
                }
            }
            // This is a private record, already shielded by the host.
            return st;
        }

        async function cpAsyncWithFilter(src, dest, nativeOpts, filter, state, depth) {
            validateCpStep(state, depth);
            if (!(await filter(src, dest))) return;
            const st = await checkCpPreflightAsync(src, dest, nativeOpts);
            if (st.isDirectory) {
                let canonDir = null;
                if (nativeOpts.dereference) {
                    canonDir = await host.fsRealpathAsync(src);
                    if (state.activeDirs.has(canonDir)) {
                        throw makeNodeError(makeError, "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY", "cp detected a directory symlink cycle");
                    }
                    state.activeDirs.add(canonDir);
                }
                try {
                    const destMeta = await lstatMaybeAsync(dest);
                    if (destMeta !== null) {
                        if (!destMeta.isDirectory) {
                            if (!nativeOpts.force) {
                                if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", "destination already exists");
                                return;
                            }
                            await host.fsUnlinkAsync(dest);
                            await host.fsMkdirAsync(dest, false, 0o777);
                        }
                    } else {
                        await host.fsMkdirAsync(dest, true, 0o777);
                    }
                    const entries = await host.fsReaddirAsync(src);
                    for (let i = 0; i < entries.length; i++) {
                        const name = entries[i].name;
                        await cpAsyncWithFilter(pathMod.join(src, name), pathMod.join(dest, name), nativeOpts, filter, state, depth + 1);
                    }
                } finally {
                    if (canonDir !== null) state.activeDirs.delete(canonDir);
                }
                return;
            }
            if (st.isSymbolicLink && !nativeOpts.dereference) {
                const target = await host.fsReadlinkAsync(src);
                const destMeta = await lstatMaybeAsync(dest);
                if (destMeta !== null) {
                    if (!nativeOpts.force) {
                        if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", "destination already exists");
                        return;
                    }
                    await host.fsUnlinkAsync(dest);
                }
                let symType = "file";
                try {
                    if ((await host.fsStatAsync(src, true)).isDirectory) symType = "dir";
                } catch {
                    symType = "file";
                }
                await host.fsSymlinkAsync(target, dest, symType);
                return;
            }
            assertCpCopyableType(st);
            const destMeta = await lstatMaybeAsync(dest);
            if (!nativeOpts.force && destMeta !== null) {
                if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", "destination already exists");
                return;
            }
            await host.fsCopyFileAsync(src, dest, nativeOpts.force);
        }

        function parseWatchOptions(options) {
            let persistent = true;
            let recursive = false;
            let encoding = "utf8";
            let signal = null;
            if (typeof options === "string") {
                encoding = options === "buffer" ? "buffer" : normalizeEncoding(options);
            } else if (options !== undefined && options !== null) {
                if (typeof options !== "object") {
                    throw new makeTypeError("options must be a string or an object");
                }
                if (ownOpt(options, "persistent") !== undefined) persistent = Boolean(ownOpt(options, "persistent"));
                if (ownOpt(options, "recursive") !== undefined) recursive = Boolean(ownOpt(options, "recursive"));
                const rawEnc = ownOpt(options, "encoding");
                if (rawEnc !== undefined && rawEnc !== null) {
                    encoding = rawEnc === "buffer" ? "buffer" : normalizeEncoding(rawEnc);
                }
                signal = ownOpt(options, "signal") ?? null;
            }
            return { persistent, recursive, encoding, signal };
        }

        // A FileHandle is not a thenable. Do not let async open's return
        // consult Object.prototype.then after taking ownership of the fd.
        objectDefineProperty(FileHandle.prototype, "then", {
            __proto__: null, value: undefined, writable: true, configurable: true,
        });

        cpResolvedAsync = async (src, dest, { nativeOpts, filter }) => {
            guardNpmMutation(src);
            guardNpmMutation(dest);
            if (filter === null) {
                await host.fsCpAsync(src, dest, nativeOpts);
            } else {
                await checkCpPreflightAsync(src, dest, nativeOpts);
                await cpAsyncWithFilter(src, dest, nativeOpts, filter, { __proto__: null, entries: 0, activeDirs: new Set() }, 0);
            }
        };

        fsPromisesMod = Object.freeze({
            async readFile(path, options) {
                const enc = readEncodingOption(options);
                const filename = toFsPath(path);
                const bytes = isNpmFsPath(filename)
                    ? (await host.fsNpmReadAsync(filename)).bytes
                    : await host.fsReadFileAsync(filename);
                return enc === null ? toBuffer(bytes) : host.bufferEncode(bytes, enc);
            },
            async writeFile(path, data, options) {
                const opts = writeOptions(options, false);
                await host.fsWriteFileAsync(toFsPath(path), toBytes(data, opts.encoding), opts.append, opts.mode);
            },
            async appendFile(path, data, options) {
                const opts = writeOptions(options, true);
                await host.fsWriteFileAsync(toFsPath(path), toBytes(data, opts.encoding), opts.append, opts.mode);
            },
            async stat(path) {
                return new Stats(await host.fsStatAsync(toFsPath(path), true));
            },
            async lstat(path) {
                return new Stats(await host.fsStatAsync(toFsPath(path), false));
            },
            async readdir(path, options) {
                const resolved = toFsPath(path);
                const flags = readdirFlags(options);
                const entries = flags.recursive
                    ? await host.fsReaddirRecursiveAsync(resolved)
                    : await host.fsReaddirAsync(resolved);
                return shieldFsResult(mapReaddirEntries(entries, resolved, flags));
            },
            async utimes(path, atime, mtime) {
                await host.fsUtimesAsync(
                    toFsPath(path),
                    parseTimeLike(atime, "atime"),
                    parseTimeLike(mtime, "mtime"),
                );
            },
            async mkdir(path, options) {
                const { recursive, mode } = mkdirOptions(options);
                await host.fsMkdirAsync(toFsPath(path), recursive, mode);
            },
            async rm(path, options) {
                const recursive = Boolean(options && typeof options === "object" && ownOpt(options, "recursive"));
                const force = Boolean(options && typeof options === "object" && ownOpt(options, "force"));
                await host.fsRmAsync(toFsPath(path), recursive, force);
            },
            async rmdir(path, options) {
                await rmdirAsyncImpl(path, options);
            },
            async unlink(path) {
                await host.fsUnlinkAsync(toFsPath(path));
            },
            async rename(oldPath, newPath) {
                await host.fsRenameAsync(toFsPath(oldPath), toFsPath(newPath));
            },
            async copyFile(src, dest, mode = 0) {
                const overwrite = (Number(mode) & fsConstants.COPYFILE_EXCL) === 0;
                await host.fsCopyFileAsync(toFsPath(src), toFsPath(dest), overwrite);
            },
            async realpath(path) {
                return await host.fsRealpathAsync(toFsPath(path));
            },
            async mkdtemp(prefix) {
                return await host.fsMkdtempAsync(assertString(prefix, "prefix"));
            },
            async open(path, flags, mode) {
                const promise = host.fsOpenAsync(toFsPath(path), parseOpenFlagsArg(flags), parseModeArg(mode, 0o666));
                // Await the native promise directly, without looking up an
                // inherited constructor or assimilating it through a guest .then.
                objectDefineProperty(promise, "constructor", { __proto__: null, value: bootProtos.NativePromise });
                const fd = await promise;
                return new FileHandle(fd);
            },
            async access(path, mode = fsConstants.F_OK) {
                await host.fsAccessAsync(toFsPath(path), parseModeArg(mode, fsConstants.F_OK));
            },
            async symlink(target, path, type) {
                await host.fsSymlinkAsync(
                    toFsPath(target),
                    toFsPath(path),
                    type === undefined || type === null ? undefined : assertString(type, "type"),
                );
            },
            async readlink(path, options) {
                const resolved = toFsPath(path);
                const encoding = readlinkEncoding(options);
                return formatReadlinkTarget(await host.fsReadlinkAsync(resolved), encoding);
            },
            async chmod(path, mode) {
                await host.fsChmodAsync(toFsPath(path), parseModeArg(mode));
            },
            async cp(src, dest, options) {
                await cpResolvedAsync(toFsPath(src), toFsPath(dest), normalizeCpOptions(options));
            },
            async truncate(path, len = 0) {
                await host.fsTruncateAsync(toFsPath(path), validateNonNegInt(len ?? 0, "len"));
            },
            watch(filename, options) {
                const targetPath = toFsPath(filename);
                const opts = parseWatchOptions(options);
                const queue = [];
                const waiters = [];
                let closed = false;
                let watcherId = null;

                const settle = (err, item) => {
                    if (waiters.length > 0) {
                        const w = waiters.shift();
                        if (err) w.reject(err);
                        else w.resolve(item);
                    } else {
                        queue.push(err ? { err } : { item });
                    }
                };

                const closeWatcher = () => {
                    if (closed) return;
                    closed = true;
                    if (watcherId !== null) {
                        host.fsWatchClose(watcherId);
                        watcherId = null;
                    }
                    while (waiters.length > 0) {
                        waiters.shift().resolve({ value: undefined, done: true });
                    }
                };

                if (opts.signal && opts.signal.aborted) {
                    const err = opts.signal.reason !== undefined
                        ? opts.signal.reason
                        : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                    return {
                        async next() { throw err; },
                        async return() { return { value: undefined, done: true }; },
                        [Symbol.asyncIterator]() { return this; },
                    };
                }

                watcherId = host.fsWatch(targetPath, { persistent: opts.persistent, recursive: opts.recursive }, (eventType, changedFile, err) => {
                    if (closed) return;
                    if (err) {
                        settle(err, null);
                        closeWatcher();
                        return;
                    }
                    let formattedName = changedFile ?? null;
                    if (formattedName !== null && opts.encoding !== "utf8") {
                        const bytes = host.bufferDecode(formattedName, "utf8");
                        formattedName = opts.encoding === "buffer" ? toBuffer(bytes) : host.bufferEncode(bytes, opts.encoding);
                    }
                    settle(null, { value: { eventType, filename: formattedName }, done: false });
                });

                if (opts.signal && typeof opts.signal.addEventListener === "function") {
                    opts.signal.addEventListener("abort", () => {
                        const err = opts.signal.reason !== undefined
                            ? opts.signal.reason
                            : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                        settle(err, null);
                        closeWatcher();
                    }, { once: true });
                }

                return {
                    next() {
                        if (queue.length > 0) {
                            const entry = queue.shift();
                            return entry.err ? Promise.reject(entry.err) : Promise.resolve(entry.item);
                        }
                        if (closed) return Promise.resolve({ value: undefined, done: true });
                        return new Promise((resolve, reject) => waiters.push({ resolve, reject }));
                    },
                    return() {
                        closeWatcher();
                        return Promise.resolve({ value: undefined, done: true });
                    },
                    [Symbol.asyncIterator]() { return this; },
                };
            },
            constants: fsConstants,
        });
        fsSyncFields.promises = fsPromisesMod;

        let ReadStreamCtor = null;
        let WriteStreamCtor = null;
        let FsWatcherCtor = null;

        const getStreamBindings = typeof __vaelGetStreamBindings === "function"
            ? __vaelGetStreamBindings
            : () => ({ Readable, Writable, kReadableState });

        function defineFsStreamField(stream, key, value) {
            const desc = getOwnPropertyDescriptor(stream, key);
            if (desc !== undefined && !hasOwn(desc, "get") && !hasOwn(desc, "set") && desc.writable === true) {
                objectDefineProperty(stream, key, { __proto__: null, value });
                return;
            }
            objectDefineProperty(stream, key, {
                __proto__: null,
                value,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }

        function defineFsStreamFields(stream, fields) {
            const keys = objectKeys(fields);
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                defineFsStreamField(stream, key, fields[key]);
            }
        }

        function clearFailedFsStreamPending(stream) {
            // A locked field must not mask the open error or prevent destroy.
            try { defineFsStreamField(stream, "pending", false); } catch {}
        }

        function claimFsStreamFd(stream, fd, ctorCompleted) {
            let claimed = false;
            try {
                if (!ctorCompleted) return false;
                defineFsStreamField(stream, "pending", false);
                if (stream._closed || stream.destroyed) return false;
                defineFsStreamField(stream, "_fd", fd);
                claimed = true;
                return true;
            } finally {
                if (!claimed) {
                    // No stream owns this fd and it has no pending I/O.
                    try { host.fsCloseSync(fd); } catch {}
                }
            }
        }

        function getFsStreamFdForClose(stream) {
            // A failed handoff may leave an accessor in place, not an owned fd.
            const descriptor = getOwnPropertyDescriptor(stream, "_fd");
            return descriptor ? ownOpt(descriptor, "value") ?? null : null;
        }

        function getReadStreamCtor() {
            if (ReadStreamCtor !== null) return ReadStreamCtor;
            const { Readable, kReadableState } = getStreamBindings();
            ReadStreamCtor = class ReadStream extends Readable {
                constructor(path, options) {
                    const opts = typeof options === "string"
                        ? { encoding: options }
                        : (options && typeof options === "object" ? options : {});
                    super({
                        highWaterMark: ownOpt(opts, "highWaterMark") ?? 65536,
                        encoding: ownOpt(opts, "encoding") ?? null,
                        autoDestroy: ownOpt(opts, "autoClose") !== false,
                        emitClose: ownOpt(opts, "emitClose") !== false,
                    });
                    const flags = ownOpt(opts, "flags") ?? "r";
                    const mode = ownOpt(opts, "mode") ?? 0o666;
                    const autoClose = ownOpt(opts, "autoClose") !== false;
                    const emitClose = ownOpt(opts, "emitClose") !== false;
                    const start = ownOpt(opts, "start");
                    const end = ownOpt(opts, "end") ?? Infinity;
                    const fd = ownOpt(opts, "fd") ?? null;
                    defineFsStreamFields(this, {
                        path,
                        bytesRead: 0,
                        _flags: flags,
                        _mode: mode,
                        _autoClose: autoClose,
                        _emitClose: emitClose,
                        _start: start,
                        _end: end,
                        _pos: start !== undefined ? start : null,
                        _fd: fd,
                        _ownsFd: fd === null || autoClose,
                        pending: fd === null,
                        _closed: false,
                        _closeEmitted: false,
                        _readInFlight: false,
                        _readPending: false,
                        _readPendingSize: 0,
                        _eof: false,
                        _reading: false,
                        _readSize: 0,
                    });
                    // Keep the base stream's live `destroyed` accessor.
                    if (fd === null) {
                        let ctorCompleted = false;
                        const opened = startFsOpen(toFsPath(path), parseOpenFlagsArg(this._flags), parseModeArg(this._mode, 0o666));
                        const ready = thenFsPromise(opened, (fd) => {
                            if (!claimFsStreamFd(this, fd, ctorCompleted)) return;
                            this.emit("open", fd);
                            this.emit("ready");
                            if (this._reading) {
                                this._reading = false;
                                this._doRead(this._readSize || 65536);
                            }
                        });
                        thenFsPromise(ready, undefined, (err) => {
                            if (!ctorCompleted) return;
                            clearFailedFsStreamPending(this);
                            this.destroy(err);
                        });
                        ctorCompleted = true;
                    } else {
                        scheduleMicrotask(() => {
                            if (!this._closed && !this.destroyed) {
                                this.emit("open", this._fd);
                                this.emit("ready");
                            }
                        });
                    }
                }
                _read(size) {
                    if (this._closed || this.destroyed || this._eof) return;
                    if (this._fd === null) {
                        this._reading = true;
                        this._readSize = size;
                        return;
                    }
                    this._reading = false;
                    this._doRead(size);
                }
                _doRead(size) {
                    if (this._closed || this.destroyed || this._fd === null || this._eof) return;
                    if (this._readInFlight) {
                        this._readPending = true;
                        this._readPendingSize = size;
                        return;
                    }
                    let toRead = size;
                    if (this._end !== Infinity) {
                        const curPos = this._pos ?? this.bytesRead;
                        const remaining = this._end - curPos + 1;
                        if (remaining <= 0) {
                            this._eof = true;
                            this.push(null);
                            return;
                        }
                        if (toRead > remaining) toRead = remaining;
                    }
                    this._readInFlight = true;
                    const buf = Buffer.allocUnsafe(toRead);
                    host.fsReadAsync(this._fd, buf, this._pos)
                        .then((n) => {
                            if (this._closed || this.destroyed) {
                                this._readInFlight = false;
                                this._readPending = false;
                                return;
                            }
                            if (n === 0) {
                                this._eof = true;
                                this._readInFlight = false;
                                this._readPending = false;
                                this.push(null);
                                return;
                            }
                            this.bytesRead += n;
                            if (this._pos !== null) this._pos += n;
                            this._readInFlight = false;
                            this.push(buf.subarray(0, n));
                            if (this._readPending && !this._closed && !this.destroyed && !this._eof) {
                                const nextSize = this._readPendingSize || size;
                                this._readPending = false;
                                scheduleMicrotask(() => {
                                    if (!this._closed && !this.destroyed && !this._eof) {
                                        this._doRead(nextSize);
                                    }
                                });
                            } else {
                                this._readPending = false;
                            }
                        })
                        .catch((err) => {
                            this._readInFlight = false;
                            this._readPending = false;
                            this.destroy(err);
                        });
                }
                close(cb) {
                    if (this._closed) {
                        if (typeof cb === "function") scheduleMicrotask(() => cb(null));
                        return;
                    }
                    this._closed = true;
                    const finish = (err) => {
                        if (this._emitClose && !this._closeEmitted) {
                            this._closeEmitted = true;
                            if (this[kReadableState]) this[kReadableState].closed = true;
                            this.emit("close");
                        }
                        if (typeof cb === "function") cb(err ?? null);
                    };
                    const fd = this._ownsFd ? getFsStreamFdForClose(this) : null;
                    if (fd !== null) {
                        this._fd = null;
                        host.fsCloseAsync(fd).then(() => finish(null), (err) => finish(err));
                    } else {
                        scheduleMicrotask(() => finish(null));
                    }
                }
                _destroy(err, cb) {
                    if (this._autoClose && !this._closed) {
                        this.close((closeErr) => cb(err || closeErr));
                    } else {
                        cb(err);
                    }
                }
            };
            return ReadStreamCtor;
        }

        function getWriteStreamCtor() {
            if (WriteStreamCtor !== null) return WriteStreamCtor;
            const { Writable } = getStreamBindings();
            WriteStreamCtor = class WriteStream extends Writable {
                constructor(path, options) {
                    const opts = typeof options === "string"
                        ? { encoding: options }
                        : (options && typeof options === "object" ? options : {});
                    super({
                        highWaterMark: ownOpt(opts, "highWaterMark") ?? 16384,
                        defaultEncoding: ownOpt(opts, "encoding") ?? "utf8",
                        autoDestroy: ownOpt(opts, "autoClose") !== false,
                        emitClose: ownOpt(opts, "emitClose") !== false,
                    });
                    const flags = ownOpt(opts, "flags") ?? "w";
                    const mode = ownOpt(opts, "mode") ?? 0o666;
                    const autoClose = ownOpt(opts, "autoClose") !== false;
                    const emitClose = ownOpt(opts, "emitClose") !== false;
                    const flush = Boolean(ownOpt(opts, "flush"));
                    const pos = ownOpt(opts, "start") ?? null;
                    const fd = ownOpt(opts, "fd") ?? null;
                    defineFsStreamFields(this, {
                        path,
                        bytesWritten: 0,
                        _flags: flags,
                        _mode: mode,
                        _autoClose: autoClose,
                        _emitClose: emitClose,
                        _flush: flush,
                        _pos: pos,
                        _fd: fd,
                        _ownsFd: fd === null,
                        pending: fd === null,
                        _closed: false,
                        _closeEmitted: false,
                        _openError: null,
                        _openPromise: undefined,
                    });
                    if (fd === null) {
                        let ctorCompleted = false;
                        const opened = startFsOpen(toFsPath(path), parseOpenFlagsArg(this._flags), parseModeArg(this._mode, 0o666));
                        const ready = thenFsPromise(opened, (fd) => {
                            if (!claimFsStreamFd(this, fd, ctorCompleted)) return null;
                            this.emit("open", fd);
                            this.emit("ready");
                            return fd;
                        });
                        this._openPromise = thenFsPromise(ready, undefined, (err) => {
                            if (!ctorCompleted) return null;
                            clearFailedFsStreamPending(this);
                            this._openError = err;
                            this.destroy(err);
                            return null;
                        });
                        ctorCompleted = true;
                    } else {
                        this._openPromise = Promise.resolve(this._fd);
                        scheduleMicrotask(() => {
                            if (!this._closed && !this.destroyed) {
                                this.emit("open", this._fd);
                                this.emit("ready");
                            }
                        });
                    }
                }
                _write(chunk, encoding, callback) {
                    const bytes = toBytes(chunk, encoding);
                    this._openPromise
                        .then(async (fd) => {
                            if (fd === null || this._closed || this.destroyed) {
                                callback(this._openError || null);
                                return;
                            }
                            let off = 0;
                            while (off < bytes.length) {
                                const n = await host.fsWriteAsync(fd, typedArraySubarray(bytes, off), this._pos);
                                if (n === 0) break;
                                off += n;
                                this.bytesWritten += n;
                                if (this._pos !== null) this._pos += n;
                            }
                            callback(null);
                        })
                        .catch((err) => callback(err));
                }
                _final(callback) {
                    this._openPromise
                        .then(async (fd) => {
                            if (fd === null) {
                                callback(this._openError || null);
                                return;
                            }
                            if (this._flush && !this._closed) await host.fsFsyncAsync(fd);
                            callback(null);
                        })
                        .catch((err) => callback(err));
                }
                close(cb) {
                    if (this._closed) {
                        if (typeof cb === "function") scheduleMicrotask(() => cb(null));
                        return;
                    }
                    this._closed = true;
                    const finish = (err) => {
                        if (this._emitClose && !this._closeEmitted) {
                            this._closeEmitted = true;
                            if (this._writableState) this._writableState.closed = true;
                            this.emit("close");
                        }
                        if (typeof cb === "function") cb(err ?? null);
                    };
                    const fd = this._ownsFd ? getFsStreamFdForClose(this) : null;
                    if (fd !== null) {
                        this._fd = null;
                        host.fsCloseAsync(fd).then(() => finish(null), (err) => finish(err));
                    } else {
                        scheduleMicrotask(() => finish(null));
                    }
                }
                _destroy(err, cb) {
                    if (this._autoClose && !this._closed) {
                        this.close((closeErr) => cb(err || closeErr));
                    } else {
                        cb(err);
                    }
                }
            };
            return WriteStreamCtor;
        }

        function getFsWatcherCtor() {
            if (FsWatcherCtor !== null) return FsWatcherCtor;
            FsWatcherCtor = class FSWatcher extends EventEmitter {
                constructor(filename, options, listener) {
                    super();
                    const opts = parseWatchOptions(options);
                    this._closed = false;
                    if (typeof listener === "function") {
                        this.on("change", listener);
                    }
                    if (opts.signal && opts.signal.aborted) {
                        this._watcherId = null;
                        scheduleMicrotask(() => {
                            const err = opts.signal.reason !== undefined
                                ? opts.signal.reason
                                : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                            this.emit("error", err);
                            this.close();
                        });
                        return;
                    }
                    this._watcherId = host.fsWatch(
                        toFsPath(filename),
                        { persistent: opts.persistent, recursive: opts.recursive },
                        (eventType, changedFile, err) => {
                            if (this._closed) return;
                            if (err) {
                                this.emit("error", err);
                                return;
                            }
                            let formatted = changedFile ?? null;
                            if (formatted !== null && opts.encoding !== "utf8") {
                                const bytes = host.bufferDecode(formatted, "utf8");
                                formatted = opts.encoding === "buffer"
                                    ? toBuffer(bytes)
                                    : host.bufferEncode(bytes, opts.encoding);
                            }
                            this.emit("change", eventType, formatted);
                        },
                    );
                    if (opts.signal && typeof opts.signal.addEventListener === "function") {
                        opts.signal.addEventListener("abort", () => {
                            const err = opts.signal.reason !== undefined
                                ? opts.signal.reason
                                : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                            this.emit("error", err);
                            this.close();
                        }, { once: true });
                    }
                }
                close() {
                    if (this._closed) return;
                    this._closed = true;
                    if (this._watcherId !== null) {
                        host.fsWatchClose(this._watcherId);
                        this._watcherId = null;
                    }
                    this.emit("close");
                }
                ref() {
                    if (!this._closed && this._watcherId !== null && typeof host.fsWatchRef === "function") {
                        host.fsWatchRef(this._watcherId);
                    }
                    return this;
                }
                unref() {
                    if (!this._closed && this._watcherId !== null && typeof host.fsWatchUnref === "function") {
                        host.fsWatchUnref(this._watcherId);
                    }
                    return this;
                }
            };
            return FsWatcherCtor;
        }

        fsSyncFields.createReadStream = function createReadStream(path, options) {
            const Ctor = getReadStreamCtor();
            return new Ctor(path, options);
        };
        fsSyncFields.createWriteStream = function createWriteStream(path, options) {
            const Ctor = getWriteStreamCtor();
            return new Ctor(path, options);
        };
        fsSyncFields.watch = function watch(filename, optionsOrListener, maybeListener) {
            let options = optionsOrListener;
            let listener = maybeListener;
            if (typeof optionsOrListener === "function") {
                listener = optionsOrListener;
                options = undefined;
            }
            const Ctor = getFsWatcherCtor();
            return new Ctor(filename, options, listener);
        };
    }

    function requireFsCallback(callback) {
        if (typeof callback !== "function") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"callback\" argument must be of type function",
            );
        }
    }

    function deliverFsCallback(callback, passValue, err, value, failed) {
        if (failed) callback(err);
        else if (passValue) callback(null, value);
        else callback(null);
    }

    function shieldFsPromise(promise) {
        // These promises are fresh and private. An own constructor bypasses
        // mutable Promise.prototype.constructor and Symbol.species.
        objectDefineProperty(promise, "constructor", { __proto__: null, value: undefined });
        return promise;
    }

    function thenFsPromise(promise, onReady, onError) {
        return bootPromiseThen(
            shieldFsPromise(promise),
            bindAsyncContinuation(onReady),
            bindAsyncContinuation(onError),
        );
    }

    function startFsOpen(path, flags, mode) {
        try {
            return host.fsOpenAsync(path, flags, mode);
        } catch (err) {
            return bootPromiseReject(err);
        }
    }

    // In the lazy factory, queueMicrotask is the boot-captured dependency.
    const fsQueueMicrotask = typeof queueMicrotask === "function" ? queueMicrotask : null;
    const fsCallbackTick = fsQueueMicrotask ? null : shieldFsPromise(bootPromiseResolve());

    function scheduleFsCallback(fn) {
        const wrapped = bindAsyncContinuation(fn);
        if (fsQueueMicrotask) fsQueueMicrotask(wrapped);
        else bootPromiseThen(fsCallbackTick, wrapped);
    }

    function dispatchFsCallback(callback, passValue, syncFn, promiseFn) {
        requireFsCallback(callback);
        // Callback exceptions belong to the delivery job, not to the FS op.
        if (hasFsPromises) {
            const onReady = (val) => scheduleMicrotask(() => deliverFsCallback(callback, passValue, null, val, false));
            const onError = (err) => scheduleMicrotask(() => callback(err));
            let promise;
            try {
                promise = promiseFn();
            } catch (err) {
                onError(err);
                return;
            }
            promise.then(onReady, onError);
            return;
        }
        scheduleMicrotask(() => {
            let value;
            let err;
            let failed = false;
            try {
                value = syncFn();
            } catch (caught) {
                failed = true;
                err = caught;
            }
            deliverFsCallback(callback, passValue, err, value, failed);
        });
    }

    function shiftOptional(middle, callback) {
        if (typeof middle === "function") {
            return { middle: undefined, callback: middle };
        }
        return { middle, callback };
    }

    function resolveCallbackPath(callback, path) {
        requireFsCallback(callback);
        return toFsPath(path);
    }

    fsSyncFields.readFile = function readFile(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.readFileSync(resolved, shifted.middle),
            () => fsPromisesMod.readFile(resolved, shifted.middle),
        );
    };
    fsSyncFields.writeFile = function writeFile(path, data, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.writeFileSync(resolved, data, shifted.middle),
            () => fsPromisesMod.writeFile(resolved, data, shifted.middle),
        );
    };
    fsSyncFields.appendFile = function appendFile(path, data, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.appendFileSync(resolved, data, shifted.middle),
            () => fsPromisesMod.appendFile(resolved, data, shifted.middle),
        );
    };
    fsSyncFields.stat = function stat(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.statSync(resolved),
            () => fsPromisesMod.stat(resolved),
        );
    };
    fsSyncFields.lstat = function lstat(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.lstatSync(resolved),
            () => fsPromisesMod.lstat(resolved),
        );
    };
    fsSyncFields.mkdir = function mkdir(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        // `mkdirSync` returns undefined, so success is `callback(null)` with
        // `arguments.length === 1` even when `recursive` is true.
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.mkdirSync(resolved, shifted.middle),
            () => fsPromisesMod.mkdir(resolved, shifted.middle),
        );
    };
    fsSyncFields.open = function open(path, flags, mode, callback) {
        if (typeof flags === "function") {
            callback = flags;
            flags = undefined;
            mode = undefined;
        } else if (typeof mode === "function") {
            callback = mode;
            mode = undefined;
        }
        const resolved = resolveCallbackPath(callback, path);
        const parsedFlags = parseOpenFlagsArg(flags);
        const parsedMode = parseModeArg(mode, 0o666);
        if (!hasFsPromises) {
            scheduleFsCallback(() => {
                let fd;
                try {
                    fd = host.fsOpenSync(resolved, parsedFlags, parsedMode);
                } catch (err) {
                    callback(err);
                    return;
                }
                callback(null, fd);
            });
            return;
        }
        thenFsPromise(startFsOpen(resolved, parsedFlags, parsedMode), (fd) => {
            try {
                scheduleFsCallback(() => callback(null, fd));
            } catch (err) {
                host.fsCloseSync(fd);
                throw err;
            }
        }, (err) => scheduleFsCallback(() => callback(err)));
    };

    // Dispatch parsed arguments only. Keep user callbacks out of host promise
    // reactions so an exception from a callback is never reported as I/O failure.
    function dispatchFsOperation(syncOp, asyncOp, onReady, onError) {
        if (hasFsPromises) {
            let pending;
            try {
                pending = asyncOp();
            } catch (err) {
                scheduleFsCallback(() => onError(err));
                return;
            }
            thenFsPromise(pending,
                (value) => scheduleFsCallback(() => onReady(value)),
                (err) => scheduleFsCallback(() => onError(err)));
            return;
        }
        scheduleFsCallback(() => {
            let value;
            try {
                value = syncOp();
            } catch (err) {
                onError(err);
                return;
            }
            onReady(value);
        });
    }

    function dispatchFsResult(callback, syncOp, asyncOp, format) {
        dispatchFsOperation(syncOp, asyncOp, (value) => {
            if (format === undefined) {
                callback(null);
                return;
            }
            let result;
            try {
                result = format(value);
            } catch (err) {
                callback(err);
                return;
            }
            callback(null, result);
        }, (err) => callback(err));
    }

    function callbackFd(fd) {
        if (typeof fd !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fd must be a number");
        }
        const issuedVirtual = fd >= firstVirtualFd && fd < nextVirtualFd;
        if (!bootNumberIsSafeInteger(fd) || fd < 0 || (fd > 0x7fffffff && !issuedVirtual)) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "fd is out of range");
        }
        return fd;
    }

    function fsInteger(value, name, min, max) {
        if (typeof value !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `${name} must be a number`);
        }
        if (!bootNumberIsSafeInteger(value) || value < min || value > max) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} is out of range`);
        }
        return value;
    }

    function callbackPosition(value, length, allowBigInt) {
        if (value === undefined || value === null || value === -1) return null;
        if (allowBigInt && typeof value === "bigint") {
            if (value === -1n) return null;
            const max = hasFsPromises ? 0x7fff_ffff_ffff_ffffn : 0x1f_ffff_ffff_ffffn;
            const span = length > 0 ? BigIntCtor(length) : 0n;
            if (value < 0n || value > max || value + span > 0x7fff_ffff_ffff_ffffn) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "position is out of range");
            }
            return value;
        }
        return fsInteger(value, "position", 0, 0x1f_ffff_ffff_ffff);
    }

    function callbackView(buffer) {
        const view = readViewSlice(buffer);
        if (view === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffer must be an ArrayBufferView");
        }
        return view;
    }

    function callbackWriteSlice(buffer, offset, length) {
        const view = callbackView(buffer);
        const size = taByteLengthOf(view);
        const start = fsInteger(offset ?? 0, "offset", 0, size);
        const count = fsInteger(length ?? size - start, "length", 0, size - start);
        // Do not consult the caller's view properties or TypedArray species.
        return new makeUint8Array(taBufferOf(view), taByteOffsetOf(view) + start, count);
    }

    fsSyncFields.read = function read(fd, buffer, offset, length, position, callback) {
        fd = callbackFd(fd);
        const useOptions = arguments.length <= 4;
        if (useOptions) {
            let options;
            if (arguments.length === 4) {
                callback = length;
                options = fsOptions(offset);
            } else if (arguments.length === 3) {
                callback = offset;
                if (!bootArrayBufferIsView(buffer)) {
                    options = fsOptions(buffer);
                    buffer = ownOpt(options, "buffer");
                    if (buffer === undefined) buffer = new Buffer(16384);
                }
            } else {
                callback = buffer;
                buffer = new Buffer(16384);
            }
            offset = options === undefined ? undefined : ownOpt(options, "offset");
            length = options === undefined ? undefined : ownOpt(options, "length");
            position = options === undefined ? undefined : ownOpt(options, "position");
        }
        const view = callbackView(buffer);
        requireFsCallback(callback);
        const start = fsInteger(offset ?? 0, "offset", 0, 0x1f_ffff_ffff_ffff);
        const byteLength = taByteLengthOf(view);
        // Node applies ToInt32 to length. Only the options overloads supply
        // a default before coercion; null still becomes zero.
        const size = (useOptions && length === undefined ? byteLength - start : length) | 0;
        const pos = callbackPosition(position, size, true);
        if (size === 0) {
            scheduleFsCallback(() => callback(null, 0, buffer));
            return;
        }
        if (byteLength === 0) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "buffer is empty and cannot be written");
        }
        fsInteger(size, "length", 0, byteLength - start);
        const slice = new makeUint8Array(taBufferOf(view), taByteOffsetOf(view) + start, size);
        // The host must not write directly into shared memory. Stage the
        // read in private bytes, then copy just the bytes read on this thread.
        const shared = isSharedArrayBuffer(taBufferOf(slice));
        const target = shared ? new makeUint8Array(size) : slice;
        // The bridge carries BigInt offsets as decimal text, never as f64.
        const big = typeof pos === "bigint";
        dispatchFsOperation(
            () => host.fsReadSync(fd, target, big ? bootProtos.NativeNumber(pos) : pos),
            () => host.fsReadAsync(fd, target, big ? null : pos, big ? `${pos}` : undefined),
            (count) => {
                if (shared) typedArraySet(slice, new makeUint8Array(taBufferOf(target), 0, count));
                callback(null, count, buffer);
            },
            (err) => callback(err, 0, buffer),
        );
    };

    fsSyncFields.write = function write(fd, data, offset, length, position, callback) {
        fd = callbackFd(fd);
        const argc = arguments.length;
        if (argc === 5) {
            callback = position;
            position = undefined;
        } else if (argc === 4) {
            callback = length;
            length = undefined;
        } else if (argc <= 3) {
            callback = offset;
            offset = undefined;
        }
        requireFsCallback(callback);
        let bytes;
        let pos;
        if (typeof data === "string") {
            pos = callbackPosition(offset, 0, false);
            bytes = host.bufferDecode(data, fsTextEncoding(length));
        } else {
            if (argc === 4 && offset !== null && typeof offset === "object") {
                const options = fsOptions(offset);
                offset = ownOpt(options, "offset");
                length = ownOpt(options, "length");
                position = ownOpt(options, "position");
            }
            bytes = callbackWriteSlice(data, offset, length);
            pos = callbackPosition(position, 0, false);
            if (isSharedArrayBuffer(taBufferOf(bytes))) {
                const snapshot = new makeUint8Array(taByteLengthOf(bytes));
                typedArraySet(snapshot, bytes);
                bytes = snapshot;
            }
        }
        dispatchFsOperation(
            () => host.fsWriteSync(fd, bytes, pos),
            () => host.fsWriteAsync(fd, bytes, pos),
            (count) => callback(null, count, data),
            (err) => callback(err, 0, data),
        );
    };

    function promisifyFsTransfer(operation, countKey) {
        const custom = (...args) => new Promise((resolve, reject) => {
            operation(...args, (err, count, buffer) => {
                if (err !== null) {
                    reject(err);
                    return;
                }
                const result = { [countKey]: count, buffer };
                // Prevent inherited `then` from intercepting resolution without
                // changing the public object's prototype or its own keys.
                objectDefineProperty(result, "then", { __proto__: null, value: undefined, configurable: true });
                resolve(result);
                delete result.then;
            });
        });
        objectDefineProperty(operation, Symbol.for("nodejs.util.promisify.custom"), {
            __proto__: null, value: custom, configurable: true,
        });
    }

    promisifyFsTransfer(fsSyncFields.read, "bytesRead");
    promisifyFsTransfer(fsSyncFields.write, "bytesWritten");

    function defaultCloseCallback(err) {
        if (err !== null) throw err;
    }

    fsSyncFields.close = function close(fd, callback = defaultCloseCallback) {
        requireFsCallback(callback);
        fd = callbackFd(fd);
        dispatchFsResult(callback, () => host.fsCloseSync(fd), () => host.fsCloseAsync(fd));
    };
    fsSyncFields.fstat = function fstat(fd, options, callback) {
        const shifted = shiftOptional(options, callback);
        requireFsCallback(shifted.callback);
        fd = callbackFd(fd);
        validateFstatOptions(shifted.middle);
        dispatchFsResult(shifted.callback, () => host.fsFstatSync(fd), () => host.fsFstatAsync(fd), (raw) => new Stats(raw));
    };
    fsSyncFields.fsync = function fsync(fd, callback) {
        requireFsCallback(callback);
        fd = callbackFd(fd);
        dispatchFsResult(callback, () => host.fsFsyncSync(fd), () => host.fsFsyncAsync(fd));
    };
    function truncateLength(value) {
        return Math.max(0, fsInteger(value === undefined ? 0 : value, "len", -0x1f_ffff_ffff_ffff, 0x1f_ffff_ffff_ffff));
    }
    fsSyncFields.ftruncate = function ftruncate(fd, len, callback) {
        const shifted = shiftOptional(len, callback);
        requireFsCallback(shifted.callback);
        fd = callbackFd(fd);
        const size = truncateLength(shifted.middle);
        dispatchFsResult(shifted.callback, () => host.fsFtruncateSync(fd, size), () => host.fsFtruncateAsync(fd, size));
    };
    fsSyncFields.truncate = function truncate(path, len, callback) {
        const shifted = shiftOptional(len, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        const size = truncateLength(shifted.middle);
        dispatchFsResult(shifted.callback, () => host.fsTruncateSync(resolved, size), () => host.fsTruncateAsync(resolved, size));
    };
    fsSyncFields.symlink = function symlink(target, path, type, callback) {
        const shifted = shiftOptional(type, callback);
        const resolvedPath = resolveCallbackPath(shifted.callback, path);
        const resolvedTarget = toFsPath(target);
        const kind = shifted.middle ?? undefined;
        if (kind !== undefined && kind !== "dir" && kind !== "file" && kind !== "junction") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "type must be 'dir', 'file', or 'junction'");
        }
        dispatchFsResult(shifted.callback,
            () => host.fsSymlinkSync(resolvedTarget, resolvedPath, kind),
            () => host.fsSymlinkAsync(resolvedTarget, resolvedPath, kind));
    };
    fsSyncFields.readlink = function readlink(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        const encoding = readlinkEncoding(shifted.middle);
        dispatchFsResult(shifted.callback, () => host.fsReadlinkSync(resolved), () => host.fsReadlinkAsync(resolved),
            (target) => formatReadlinkTarget(target, encoding));
    };
    fsSyncFields.chmod = function chmod(path, mode, callback) {
        const resolved = resolveCallbackPath(callback, path);
        const parsedMode = parseModeArg(mode);
        dispatchFsResult(callback, () => host.fsChmodSync(resolved, parsedMode), () => host.fsChmodAsync(resolved, parsedMode));
    };
    fsSyncFields.cp = function cp(src, dest, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolvedSrc = resolveCallbackPath(shifted.callback, src);
        const resolvedDest = toFsPath(dest);
        const parsed = validateCpCallbackOptions(shifted.middle);
        dispatchFsResult(shifted.callback,
            () => cpResolvedSync(resolvedSrc, resolvedDest, parsed),
            () => cpResolvedAsync(resolvedSrc, resolvedDest, parsed));
    };

    fsSyncFields.readdir = function readdir(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.readdirSync(resolved, shifted.middle),
            () => fsPromisesMod.readdir(resolved, shifted.middle),
        );
    };
    fsSyncFields.access = function access(path, mode, callback) {
        const shifted = shiftOptional(mode, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.accessSync(resolved, shifted.middle),
            () => fsPromisesMod.access(resolved, shifted.middle),
        );
    };
    fsSyncFields.mkdtemp = function mkdtemp(prefix, options, callback) {
        const shifted = shiftOptional(options, callback);
        requireFsCallback(shifted.callback);
        const resolved = assertString(prefix, "prefix");
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.mkdtempSync(resolved),
            () => fsPromisesMod.mkdtemp(resolved),
        );
    };
    fsSyncFields.rm = function rm(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.rmSync(resolved, shifted.middle),
            () => fsPromisesMod.rm(resolved, shifted.middle),
        );
    };
    fsSyncFields.rmdir = function rmdir(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.rmdirSync(resolved, shifted.middle),
            () => fsPromisesMod.rmdir(resolved, shifted.middle),
        );
    };
    fsSyncFields.unlink = function unlink(path, callback) {
        const resolved = resolveCallbackPath(callback, path);
        dispatchFsCallback(
            callback,
            false,
            () => fsSyncFields.unlinkSync(resolved),
            () => fsPromisesMod.unlink(resolved),
        );
    };
    fsSyncFields.rename = function rename(oldPath, newPath, callback) {
        requireFsCallback(callback);
        const resolvedOld = toFsPath(oldPath);
        const resolvedNew = toFsPath(newPath);
        dispatchFsCallback(
            callback,
            false,
            () => fsSyncFields.renameSync(resolvedOld, resolvedNew),
            () => fsPromisesMod.rename(resolvedOld, resolvedNew),
        );
    };
    fsSyncFields.copyFile = function copyFile(src, dest, mode, callback) {
        const shifted = shiftOptional(mode, callback);
        requireFsCallback(shifted.callback);
        const resolvedSrc = toFsPath(src);
        const resolvedDest = toFsPath(dest);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.copyFileSync(resolvedSrc, resolvedDest, shifted.middle ?? 0),
            () => fsPromisesMod.copyFile(resolvedSrc, resolvedDest, shifted.middle ?? 0),
        );
    };
    fsSyncFields.realpath = function realpath(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.realpathSync(resolved),
            () => fsPromisesMod.realpath(resolved),
        );
    };
    fsSyncFields.utimes = function utimes(path, atime, mtime, callback) {
        requireFsCallback(callback);
        const atimeSec = parseTimeLike(atime, "atime");
        const mtimeSec = parseTimeLike(mtime, "mtime");
        const resolved = toFsPath(path);
        dispatchFsCallback(
            callback,
            false,
            () => host.fsUtimesSync(resolved, atimeSec, mtimeSec),
            () => host.fsUtimesAsync(resolved, atimeSec, mtimeSec),
        );
    };

    // Node's `require("node:fs")` object is extensible: `graceful-fs` and
    // `fs-extra` attach symbols and patch `ReadStream`/`WriteStream` on it.
    // The closures above stay private to this factory; only the facade object
    // is mutable, matching Node.
    return { fsMod: fsSyncFields, fsPromisesMod, toFsPath };
    })(hasNpmFs ? { __proto__: null, ...host } : host);
