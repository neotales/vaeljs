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
    // The call site below passes `host` as an unconditional
    // `{ __proto__: null, ...host }` copy: the engine bag is frozen
    // (both V8 and Lite), but this group wraps `host.fs*` entries in
    // place (npm routing, permission gates, fd gates), and object
    // spread (CopyDataProperties) never consults
    // `Array.prototype[Symbol.iterator]` — unlike a `for...of` copy,
    // which guest code could empty by poisoning that iterator before
    // the first lazy `import("node:fs")`, skipping every gate wrap.
    const BigIntCtor = bootProtos.NativeBigInt;
    // Boot-captured path helpers: glob/cp must not consult the mutable
    // `pathMod` object at call time (SEC-L14).
    const pathSep = pathMod.sep;
    const pathResolve = pathMod.resolve;
    const pathJoin = pathMod.join;
    const pathDirname = pathMod.dirname;
    const pathBasename = pathMod.basename;
    const pathIsAbsolute = pathMod.isAbsolute;

    function shieldFsResult(value) {
        // Promise resolution reads `then` even on plain host result objects.
        objectDefineProperty(value, "then", {
            __proto__: null, value: undefined, writable: true, configurable: true,
        });
        return value;
    }

    // Boot-captured primordials (SEC-L7): generator driving, Array
    // map/join, Date brand check, and the Blob/TextDecoder
    // constructors are captured once at factory init so later
    // prototype/global pollution cannot redirect fs internals.
    const generatorNext = bootProtos.generatorNext;
    const generatorThrow = bootProtos.generatorThrow;
    const generatorReturn = bootProtos.generatorReturn;
    const arrayMapIntrinsic = bootProtos.arrayMapIntrinsic;
    const arrayJoinIntrinsic = bootProtos.arrayJoinIntrinsic;
    const dateGetTimeIntrinsic = bootProtos.dateGetTimeIntrinsic;
    const NativeBlobCtor = bootProtos.NativeBlob !== null && bootProtos.NativeBlob !== undefined
        ? bootProtos.NativeBlob
        : (typeof Blob === "function" ? Blob : null);
    let NativeTextDecoderCtor = bootProtos.NativeTextDecoder !== null
        && bootProtos.NativeTextDecoder !== undefined
        ? bootProtos.NativeTextDecoder
        : (typeof TextDecoder === "function" ? TextDecoder : null);

    // Virtual descriptors are outside the native host table. Issuance is
    // monotonic so a closed snapshot still routes to the async EBADF path.
    const firstVirtualFd = 0x100000000;
    // The npm virtual-FS snapshot budget stays at 64 MiB even though the
    // native read cap now matches Node's 2 GiB bound (NFS-18): virtual
    // snapshots are fully materialized by the loader.
    const virtualMaxBytes = 64 * 1024 * 1024;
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
        // SEC-M12: statfs on a virtual path must never reach the host
        // libc::statvfs / GetDiskFreeSpaceExW implementations.
        route("Statfs", (path) => {
            host.fsNpmStat(path);
            throw npmFsError("ENOSYS", "statfs is not supported on npm virtual paths");
        });
        const mutators = ["WriteFile", "Utimes", "Mkdir", "Rm", "Unlink", "Mkdtemp", "Mkstemp",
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
            if (openCount >= 256 || openBytes + meta.size > virtualMaxBytes) {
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
        routeFd("Fchown", npmFsReadOnly);
        routeFd("Futimes", npmFsReadOnly);
    }

    // Runtime permission gate: every host filesystem entry is wrapped so
    // the Rust engine (`host.fsPermissionGate`) authorizes the verb on the
    // resolved path before any I/O is delegated. The host bag is private
    // to this factory closure, so guest code cannot skip or replace the
    // wrappers, and internal callers (promises, streams, cp) all funnel
    // through the wrapped host properties. On the sealed `allow_all`
    // fast path the Rust gate returns immediately.
    const fsPermissionGate = typeof host.fsPermissionGate === "function" ? host.fsPermissionGate : null;
    function gateFsPath(path, verb, namespace, followLeafAllowed) {
        if (fsPermissionGate === null) return;
        let gatedPath = path;
        if (typeof gatedPath !== "string") {
            // Non-string paths (URL/Buffer/Uint8Array) are converted
            // through the same trusted converter the public impls use;
            // a conversion failure falls through to the host op's own
            // type error instead of silently skipping the gate.
            try {
                gatedPath = toFsPath(gatedPath);
            } catch {
                return;
            }
        }
        reflectApplyIntrinsic(fsPermissionGate, undefined, [
            gatedPath,
            verb,
            namespace === undefined ? (isNpmFsPath(gatedPath) ? "npm" : "host") : namespace,
            followLeafAllowed === true,
        ]);
    }
    // Coerces a non-string path argument (URL/Buffer/Uint8Array) to the
    // exact string the gate authorizes, so the host op receives the
    // coerced `pathStr` rather than the raw guest object. Conversion
    // failures keep the raw value so the host op reports its own type
    // error instead of silently skipping the gate.
    function coerceGatePath(value) {
        if (typeof value === "string") return value;
        try {
            return toFsPath(value);
        } catch {
            return value;
        }
    }
    function wrapFsGate1(name, verbs, namespace) {
        const original = host[name];
        if (typeof original !== "function") return;
        host[name] = (...args) => {
            // `lstat` reaches the stat host op with follow=false: the leaf
            // itself is not followed, so the Rust resolver allows a
            // symlink leaf (ancestors are still checked).
            const followLeaf = (name === "fsStatSync" || name === "fsStatAsync") && args[1] === false;
            const pathStr = coerceGatePath(args[0]);
            args[0] = pathStr;
            for (let i = 0; i < verbs.length; i++) gateFsPath(pathStr, verbs[i], namespace, followLeaf);
            return reflectApplyIntrinsic(original, undefined, args);
        };
    }
    function wrapFsGate2(name, checks) {
        const original = host[name];
        if (typeof original !== "function") return;
        host[name] = (...args) => {
            for (let i = 0; i < checks.length; i++) {
                const pathIndex = checks[i][0];
                const pathStr = coerceGatePath(args[pathIndex]);
                args[pathIndex] = pathStr;
                gateFsPath(pathStr, checks[i][1]);
            }
            // `copyFile` overwriting the destination also requires the
            // remove verb on it (the impl passes an overwrite boolean;
            // a numeric mode without COPYFILE_EXCL means overwrite too).
            if (name === "fsCopyFileSync" || name === "fsCopyFileAsync") {
                const ow = args[2];
                if (ow === true
                    || (typeof ow === "number" && (ow & fsConstants.COPYFILE_EXCL) === 0)) {
                    gateFsPath(args[1], "remove");
                }
            }
            return reflectApplyIntrinsic(original, undefined, args);
        };
    }
    function gateFsOpen(path, flags) {
        let needRead = false;
        let needWrite = false;
        if (typeof flags === "string") {
            if (flags === "") {
                // Empty/unknown flags fail closed: gate both verbs (the
                // host op will reject the flag itself afterwards).
                needRead = true;
                needWrite = true;
            } else {
                if (stringIndexOf(flags, "r") !== -1 || stringIndexOf(flags, "+") !== -1) needRead = true;
                if (stringIndexOf(flags, "w") !== -1 || stringIndexOf(flags, "a") !== -1
                    || stringIndexOf(flags, "x") !== -1 || stringIndexOf(flags, "+") !== -1) needWrite = true;
                if (!needRead && !needWrite) {
                    needRead = true;
                    needWrite = true;
                }
            }
        } else if (typeof flags === "number") {
            const constants = fsConstants;
            // Access mode is the low two bits: O_RDONLY (0) needs only
            // read, O_WRONLY (1) only write, O_RDWR (2) both. Node does
            // not publish O_ACCMODE, so mask with the literal 3.
            const mode = flags & 3;
            if (mode === 0) needRead = true;
            else if (mode === 1) needWrite = true;
            else { needRead = true; needWrite = true; }
            if ((flags & constants.O_CREAT) !== 0 || (flags & constants.O_TRUNC) !== 0
                || (flags & constants.O_APPEND) !== 0) needWrite = true;
        } else {
            needRead = true;
            needWrite = true;
        }
        if (needRead) gateFsPath(path, "read");
        if (needWrite) gateFsPath(path, "write");
    }
    if (fsPermissionGate !== null) {
        const singlePathGates = [
            ["ReadFile", ["read"]],
            ["Exists", ["read"]],
            ["Stat", ["read"]],
            ["Readdir", ["list"]],
            ["ReaddirRecursive", ["list"]],
            ["Realpath", ["read"]],
            ["Access", ["read"]],
            ["Readlink", ["read"]],
            ["Statfs", ["read"]],
            ["Mkdir", ["write"]],
            ["Mkdtemp", ["write"]],
            ["Mkstemp", ["write"]],
            ["WriteFile", ["write"]],
            ["Rm", ["remove"]],
            ["Unlink", ["remove"]],
            ["Truncate", ["write", "metadata"]],
            ["Utimes", ["metadata"]],
            ["Chmod", ["metadata"]],
            ["Lchmod", ["metadata"]],
            ["Chown", ["metadata"]],
            ["Lchown", ["metadata"]],
            ["Lutimes", ["metadata"]],
        ];
        for (let i = 0; i < singlePathGates.length; i++) {
            wrapFsGate1(`fs${singlePathGates[i][0]}Sync`, singlePathGates[i][1]);
            wrapFsGate1(`fs${singlePathGates[i][0]}Async`, singlePathGates[i][1]);
        }
        const twoPathGates = [
            ["Rename", [[0, "read"], [0, "remove"], [1, "write"], [1, "remove"]]],
            ["CopyFile", [[0, "read"], [1, "write"]]],
            ["Cp", [[0, "read"], [1, "write"]]],
            ["Link", [[0, "read"], [1, "link"]]],
            ["Symlink", [[1, "link"]]],
        ];
        for (let i = 0; i < twoPathGates.length; i++) {
            wrapFsGate2(`fs${twoPathGates[i][0]}Sync`, twoPathGates[i][1]);
            wrapFsGate2(`fs${twoPathGates[i][0]}Async`, twoPathGates[i][1]);
        }
        const openSuffixes = ["Sync", "Async"];
        for (let i = 0; i < openSuffixes.length; i++) {
            const suffix = openSuffixes[i];
            const openName = `fsOpen${suffix}`;
            const originalOpen = host[openName];
            if (typeof originalOpen === "function") {
                host[openName] = (...args) => {
                    const pathStr = coerceGatePath(args[0]);
                    args[0] = pathStr;
                    gateFsOpen(pathStr, args[1]);
                    return reflectApplyIntrinsic(originalOpen, undefined, args);
                };
            }
        }
        wrapFsGate1("fsWatch", ["watch"]);
        wrapFsGate1("fsNpmRead", ["read"], "npm");
        wrapFsGate1("fsNpmReadAsync", ["read"], "npm");
        wrapFsGate1("fsNpmStat", ["read"], "npm");
        wrapFsGate1("fsNpmReaddir", ["list"], "npm");
    }
    // Retained-descriptor gate: fd operations recheck the descriptor's
    // tagged authorized path in Rust on every operation (close excluded).
    // Virtual (npm snapshot) descriptors are handled by the routing
    // wrappers above and never reach the host fd gate.
    const fsPermissionGateFd = typeof host.fsPermissionGateFd === "function" ? host.fsPermissionGateFd : null;
    function wrapFsGateFd(name, verb) {
        const original = host[name];
        if (typeof original !== "function" || fsPermissionGateFd === null) return;
        host[name] = (...args) => {
            const fd = args[0];
            if (typeof fd === "number" && fd >= 0 && fd < firstVirtualFd) {
                reflectApplyIntrinsic(fsPermissionGateFd, undefined, [fd, verb]);
            }
            return reflectApplyIntrinsic(original, undefined, args);
        };
    }
    if (fsPermissionGateFd !== null) {
        const fdSuffixes = ["Sync", "Async"];
        for (let i = 0; i < fdSuffixes.length; i++) {
            const suffix = fdSuffixes[i];
            wrapFsGateFd(`fsRead${suffix}`, "read");
            wrapFsGateFd(`fsWrite${suffix}`, "write");
            wrapFsGateFd(`fsFstat${suffix}`, "read");
            wrapFsGateFd(`fsFtruncate${suffix}`, "truncate");
            wrapFsGateFd(`fsFchmod${suffix}`, "metadata");
            wrapFsGateFd(`fsFchown${suffix}`, "metadata");
            wrapFsGateFd(`fsFutimes${suffix}`, "metadata");
        }
    }

    function isUint8ArrayPath(value) {
        // Pristine internal-slot tag only: never `instanceof`, whose
        // `Symbol.hasInstance` lookup can be polluted (SEC-R2-2).
        try {
            return taTagOf(value) === "Uint8Array";
        } catch {
            return false;
        }
    }

    function rejectNulPath(path) {
        if (typeof path === "string" && stringIndexOf(path, "\0") !== -1) {
            throw makeNodeError(makeError, "EINVAL", "path must not contain a NUL byte");
        }
    }

    // Reads `key` from `obj` only when the property is found strictly
    // below `Object.prototype` (own property, or on a prototype in the
    // chain before `Object.prototype`); polluted `Object.prototype`
    // properties such as `Object.prototype[Symbol.toStringTag] = "URL"`
    // or `Object.prototype.href` are never consulted (SEC-R2-2).
    function belowObjectProtoValue(obj, key) {
        let current = obj;
        for (let depth = 0; depth < 64; depth++) {
            if (current === null || current === undefined || current === Object.prototype) {
                return undefined;
            }
            let desc;
            try {
                desc = getOwnPropertyDescriptor(current, key);
            } catch {
                return undefined;
            }
            if (desc !== undefined) {
                if (hasOwn(desc, "value")) return desc.value;
                if (typeof desc.get === "function") {
                    try {
                        return reflectApplyIntrinsic(desc.get, obj, []);
                    } catch {
                        return undefined;
                    }
                }
                return undefined;
            }
            try {
                current = getPrototypeOf(current);
            } catch {
                return undefined;
            }
        }
        return undefined;
    }

    function toFsPath(pathLike) {
        if (typeof pathLike === "string") {
            rejectNulPath(pathLike);
            return pathLike;
        }
        // SEC-H3: byte paths are classified BEFORE any URL-like object
        // handling, so polluting `Object.prototype` with
        // `{ protocol: "file:", href: ... }` can never redirect a
        // Buffer/Uint8Array path.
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
            // NFS-34: NUL is checked once, on the decoded string below;
            // Rust `validate_path` re-checks at the host boundary.
            const decoded = host.bufferEncode(pathLike, "utf8");
            if (typeof decoded !== "string") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"path\" argument must be a string, URL, Buffer, or Uint8Array",
                );
            }
            if (stringIndexOf(decoded, "\0") !== -1) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_VALUE",
                    "path must not contain a NUL byte",
                );
            }
            return decoded;
        }
        if (pathLike !== null && typeof pathLike === "object") {
            // Pristine URL brand check: the boot-captured
            // `URL.prototype.href`/`protocol` getters throw for any
            // non-URL receiver. This consults no mutable
            // `Symbol.hasInstance` and no prototype-chain property
            // (SEC-R2-2).
            if (typeof bootUrlHrefGet === "function" && typeof bootUrlProtocolGet === "function") {
                let href;
                let branded = true;
                try {
                    href = bootUrlHrefGet(pathLike);
                } catch {
                    branded = false;
                }
                if (branded) {
                    try {
                        // Brand check only: the protocol value is unused;
                        // the host converter validates the scheme itself.
                        bootUrlProtocolGet(pathLike);
                    } catch {
                        branded = false;
                    }
                }
                if (branded && typeof href === "string") {
                    // Any branded URL (file:, npm:, ...) goes through the
                    // host converter, which handles each scheme and
                    // rejects unsupported ones itself.
                    return host.urlFileToPath(href);
                }
            }
            // Plain `PathInput` objects require OWN protocol/href: values
            // inherited from a polluted `Object.prototype` are never
            // trusted (SEC-H3).
            const ownProtocol = ownOpt(pathLike, "protocol");
            const ownHref = ownOpt(pathLike, "href");
            if (ownProtocol === "file:" && typeof ownHref === "string") {
                return host.urlFileToPath(ownHref);
            }
            // Cross-realm `file:` URLs fail the brand check above;
            // recognise them by @@toStringTag/href/protocol found only
            // on the object itself or on prototypes strictly below
            // `Object.prototype` — never properties planted on
            // `Object.prototype` (SEC-R2-2).
            if (belowObjectProtoValue(pathLike, Symbol.toStringTag) === "URL") {
                const href = belowObjectProtoValue(pathLike, "href");
                const protocol = belowObjectProtoValue(pathLike, "protocol");
                if (typeof href === "string" && protocol === "file:") {
                    return host.urlFileToPath(href);
                }
            }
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

    // Node's `kMaxLength` bound for a single in-memory payload (NFS-18).
    // `fs.writeFile` streams from the caller's buffer, so it must not stop
    // at the shared 64 MiB `toBytes` hardening cap used by other modules.
    const MAX_FS_WRITE_BYTES = 2147483647;

    function fsToBytes(input, encoding) {
        let bytes;
        if (typeof input === "string") {
            bytes = host.bufferDecode(input, normalizeEncoding(encoding, "utf8"));
        } else {
            const view = readViewSlice(input);
            if (view !== null) {
                bytes = view;
            } else if (isRealArrayBuffer(input)) {
                bytes = new makeUint8Array(input);
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "data must be a string, TypedArray, DataView, or ArrayBuffer",
                );
            }
        }
        if (taByteLengthOf(bytes) > MAX_FS_WRITE_BYTES) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `data exceeds maximum length of ${MAX_FS_WRITE_BYTES} bytes`,
            );
        }
        return bytes;
    }

    function readSignalOption(options) {
        if (options === undefined || options === null || typeof options !== "object") return null;
        const signal = ownOpt(options, "signal");
        return signal === undefined || signal === null ? null : signal;
    }

    function abortErrorFor(signal) {
        let reason;
        try {
            reason = signal.reason;
        } catch {
            reason = undefined;
        }
        if (reason !== undefined) return reason;
        const err = makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
        objectDefineProperty(err, "name", { __proto__: null, value: "AbortError", configurable: true });
        return err;
    }

    function assertNotAborted(signal) {
        if (signal !== null && signal.aborted) throw abortErrorFor(signal);
    }

    // NFS-31: race an async host operation against an `AbortSignal`. The
    // host operation cannot be cancelled mid-flight, but its result is
    // discarded and the caller observes the abort immediately.
    function raceAbort(signal, promise) {
        if (signal === null || typeof signal.addEventListener !== "function") return promise;
        assertNotAborted(signal);
        return new bootProtos.NativePromise((resolve, reject) => {
            const onAbort = () => reject(abortErrorFor(signal));
            signal.addEventListener("abort", onAbort, { once: true });
            bootPromiseThen(
                promise,
                (value) => {
                    signal.removeEventListener("abort", onAbort);
                    resolve(value);
                },
                (err) => {
                    signal.removeEventListener("abort", onAbort);
                    reject(err);
                },
            );
        });
    }

    // Parse a Node open flag (string or numeric platform bitmask) into the
    // decomposed creation semantics the host write path needs (NFS-16).
    // Numeric flags decode through the platform `fs.constants` table so
    // `O_CREAT|O_WRONLY` means the same thing on every OS (NFS-02/27).
    function parseWriteFlag(flag, defaultAppend) {
        const fallback = defaultAppend ? "a" : "w";
        if (flag === undefined || flag === null) flag = fallback;
        if (typeof flag === "number") {
            if (!numberIsInteger(flag) || flag < 0 || bootNumberIsNaN(flag)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "flag must be a string or non-negative integer");
            }
            if (flag > 0xffffffff) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "flag must be an unsigned 32-bit integer");
            }
            if ((flag & ~OPEN_FLAG_KNOWN_MASK) !== 0) {
                throw makeNodeError(makeError, "EINVAL", "unrecognized file open flag bits");
            }
            const accmode = flag & 3;
            return {
                flag,
                create: (flag & fsConstants.O_CREAT) !== 0,
                createNew: (flag & fsConstants.O_CREAT) !== 0 && (flag & fsConstants.O_EXCL) !== 0,
                truncate: (flag & fsConstants.O_TRUNC) !== 0,
                append: (flag & fsConstants.O_APPEND) !== 0,
                readable: accmode === 0 || accmode === 2,
                writable: accmode !== 0,
                openFlags: flag & OPEN_FLAG_FORWARD_MASK,
            };
        }
        if (typeof flag !== "string") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "flag must be a string or non-negative integer");
        }
        switch (flag) {
            case "r":
            case "rs":
            case "sr":
                return { flag, create: false, createNew: false, truncate: false, append: false, readable: true, writable: false, openFlags: flag === "r" ? 0 : openFlagBit("O_SYNC") };
            case "r+":
                return { flag, create: false, createNew: false, truncate: false, append: false, readable: true, writable: true, openFlags: 0 };
            case "w":
                return { flag, create: true, createNew: false, truncate: true, append: false, readable: false, writable: true, openFlags: 0 };
            case "wx":
            case "xw":
                return { flag, create: true, createNew: true, truncate: true, append: false, readable: false, writable: true, openFlags: 0 };
            case "w+":
                return { flag, create: true, createNew: false, truncate: true, append: false, readable: true, writable: true, openFlags: 0 };
            case "wx+":
            case "xw+":
                return { flag, create: true, createNew: true, truncate: true, append: false, readable: true, writable: true, openFlags: 0 };
            case "a":
                return { flag, create: true, createNew: false, truncate: false, append: true, readable: false, writable: true, openFlags: 0 };
            case "as":
            case "sa":
                return { flag, create: true, createNew: false, truncate: false, append: true, readable: false, writable: true, openFlags: openFlagBit("O_SYNC") };
            case "ax":
            case "xa":
                return { flag, create: true, createNew: true, truncate: false, append: true, readable: false, writable: true, openFlags: 0 };
            case "a+":
                return { flag, create: true, createNew: false, truncate: false, append: true, readable: true, writable: true, openFlags: 0 };
            case "ax+":
            case "xa+":
                return { flag, create: true, createNew: true, truncate: false, append: true, readable: true, writable: true, openFlags: 0 };
            default:
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `Invalid value "${flag}" for options.flag`);
        }
    }

    function writeOptions(options, defaultAppend) {
        if (options === undefined || options === null) {
            const parsed = parseWriteFlag(undefined, defaultAppend);
            return { encoding: "utf8", mode: 0o666, signal: null, ...parsed };
        }
        if (typeof options === "string") {
            const parsed = parseWriteFlag(undefined, defaultAppend);
            return { encoding: normalizeEncoding(options), mode: 0o666, signal: null, ...parsed };
        }
        if (typeof options === "object") {
            const rawEnc = ownOpt(options, "encoding");
            const encoding = rawEnc === undefined || rawEnc === null
                ? "utf8"
                : normalizeEncoding(rawEnc);
            const mode = parseModeArg(ownOpt(options, "mode"), 0o666);
            const parsed = parseWriteFlag(ownOpt(options, "flag"), defaultAppend);
            return { encoding, mode, signal: readSignalOption(options), ...parsed };
        }
        throw new makeTypeError("options must be a string or an object");
    }

    function parseReadFileOptions(options) {
        if (options === undefined || options === null) {
            return { encoding: null, flag: undefined, mode: 0o666, signal: null };
        }
        if (typeof options === "string") {
            return { encoding: normalizeEncoding(options), flag: undefined, mode: 0o666, signal: null };
        }
        if (typeof options === "object") {
            const rawEnc = ownOpt(options, "encoding");
            return {
                encoding: rawEnc === undefined || rawEnc === null ? null : normalizeEncoding(rawEnc),
                flag: ownOpt(options, "flag"),
                mode: parseModeArg(ownOpt(options, "mode"), 0o666),
                signal: readSignalOption(options),
            };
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
        if (typeof flags === "string") return flags;
        if (typeof flags === "number" && !bootNumberIsNaN(flags) && numberIsInteger(flags) && flags >= 0) {
            if (flags > 0xffffffff) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "flags must be an unsigned 32-bit integer");
            }
            if ((flags & ~OPEN_FLAG_KNOWN_MASK) !== 0) {
                throw makeNodeError(makeError, "EINVAL", "unrecognized file open flag bits");
            }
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
        // NFS-28: `FileHandle.read/write` accept bigint positions, mirroring
        // the callback API's `callbackPosition`. The bigint is forwarded
        // to the host as a decimal string, never through an f64.
        if (typeof pos === "bigint") {
            if (pos === -1n) return null;
            if (pos < 0n || pos > 0x7fff_ffff_ffff_ffffn) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "position is out of range");
            }
            return pos;
        }
        return validateNonNegInt(pos, "position");
    }

    function bigPositionArg(position) {
        return typeof position === "bigint" ? `${position}` : undefined;
    }

    function hostPositionArg(position) {
        return typeof position === "bigint" ? null : position;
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

    // NFS-20: `stat`/`lstat`/`fstat` share one options shape. `bigint` is
    // truthiness-coerced (as in Node); `throwIfNoEntry` defaults to true
    // and, when false, a missing entry yields `undefined` instead of
    // throwing `ENOENT`/`ENOTDIR`.
    function parseStatOptions(options) {
        const opts = fsOptions(options);
        const throwIfNoEntry = ownOpt(opts, "throwIfNoEntry");
        return {
            bigint: Boolean(ownOpt(opts, "bigint")),
            throwIfNoEntry: throwIfNoEntry === undefined ? true : Boolean(throwIfNoEntry),
        };
    }

    function isNoEntryError(err) {
        return err !== null && err !== undefined
            && (err.code === "ENOENT" || err.code === "ENOTDIR");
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
                preserveTimestamps: Boolean(ownOpt(options, "preserveTimestamps")),
            },
            filter: filter ?? null,
        };
    }

    function validateCpCallbackOptions(options) {
        // The existing sync/promise APIs coerce flags. The callback API checks
        // their types before starting work, and consumes each own option once.
        options = fsOptions(options);
        const flags = ["recursive", "force", "errorOnExist", "dereference", "verbatimSymlinks", "preserveTimestamps"];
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
        constructor(raw, bigint = false) {
            // NFS-20: with `{ bigint: true }` every numeric field (and the
            // `*Ms`/`*Ns` time fields) is a BigInt, matching Node's
            // `BigIntStats`; the Date fields stay Dates.
            const num = (key) => {
                const value = ownOpt(raw, key) ?? 0;
                return bigint ? BigIntCtor(value) : value;
            };
            // Node's property order: dev, mode, nlink, uid, gid, rdev,
            // blksize, ino, size, blocks, then the time fields.
            defineDataProp(this, "dev", num("dev"));
            defineDataProp(this, "mode", num("mode"));
            defineDataProp(this, "nlink", num("nlink"));
            defineDataProp(this, "uid", num("uid"));
            defineDataProp(this, "gid", num("gid"));
            defineDataProp(this, "rdev", num("rdev"));
            defineDataProp(this, "blksize", num("blksize"));
            defineDataProp(this, "ino", num("ino"));
            defineDataProp(this, "size", num("size"));
            defineDataProp(this, "blocks", num("blocks"));
            const times = ["atime", "mtime", "ctime", "birthtime"];
            for (let i = 0; i < times.length; i++) {
                const key = times[i];
                const ms = ownOpt(raw, `${key}Ms`) ?? 0;
                if (bigint) {
                    defineDataProp(this, `${key}Ms`, BigIntCtor(mathTrunc(ms)));
                    const nsRaw = ownOpt(raw, `${key}Ns`);
                    const ns = nsRaw !== undefined && nsRaw !== null
                        ? BigIntCtor(nsRaw)
                        : BigIntCtor(mathTrunc(ms)) * 1000000n;
                    defineDataProp(this, `${key}Ns`, ns);
                } else {
                    defineDataProp(this, `${key}Ms`, ms);
                }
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
            defineDataProp(this, "name", raw.name);
            defineDataProp(this, "parentPath", raw.parentPath ?? parentPath);
            // Node 22 aliases `dirent.path` to `parentPath`.
            defineDataProp(this, "path", this.parentPath);
            defineDataProp(this, "_isFile", Boolean(raw.isFile));
            defineDataProp(this, "_isDirectory", Boolean(raw.isDirectory));
            defineDataProp(this, "_isSymbolicLink", Boolean(raw.isSymbolicLink));
        }
        isFile() { return this._isFile; }
        isDirectory() { return this._isDirectory; }
        isSymbolicLink() { return this._isSymbolicLink; }
    }

    function readdirFlags(options) {
        const obj = options && typeof options === "object" ? options : null;
        // NFS-26: honour `encoding` (including `"buffer"`) instead of
        // silently returning strings for every option.
        let encoding = "utf8";
        if (obj !== null) {
            const rawEnc = ownOpt(obj, "encoding");
            if (rawEnc !== undefined && rawEnc !== null) {
                encoding = rawEnc === "buffer" ? "buffer" : fsTextEncoding(rawEnc);
            }
        }
        return {
            withFileTypes: Boolean(obj && ownOpt(obj, "withFileTypes")),
            recursive: Boolean(obj && ownOpt(obj, "recursive")),
            encoding,
        };
    }

    function encodeReaddirName(name, encoding) {
        if (encoding === "utf8" || typeof name !== "string") return name;
        const bytes = host.bufferDecode(name, "utf8");
        return encoding === "buffer" ? toBuffer(bytes) : host.bufferEncode(bytes, encoding);
    }

    function mapReaddirEntries(entries, resolved, flags) {
        const toDirent = (e, parent) => {
            const dirent = new Dirent(e, parent);
            if (flags.encoding !== "utf8") {
                defineDataProp(dirent, "name", encodeReaddirName(e.name, flags.encoding));
            }
            return dirent;
        };
        if (flags.recursive) {
            return flags.withFileTypes
                ? arrayMapIntrinsic(entries, (e) => toDirent(e, e.parentPath ?? resolved))
                : arrayMapIntrinsic(entries, (e) => encodeReaddirName(e.relativePath, flags.encoding));
        }
        return flags.withFileTypes
            ? arrayMapIntrinsic(entries, (e) => toDirent(e, resolved))
            : arrayMapIntrinsic(entries, (e) => encodeReaddirName(e.name, flags.encoding));
    }

    function parseTimeLike(value, name) {
        // Brand-checked via the boot-captured `Date.prototype.getTime`
        // (SEC-L7): throws for every non-Date receiver, so no mutable
        // `instanceof`/`Symbol.hasInstance` or instance `getTime`
        // override is consulted.
        let dateMs;
        try {
            dateMs = dateGetTimeIntrinsic(value);
        } catch {
            dateMs = undefined;
        }
        if (dateMs !== undefined) {
            if (!numberIsFinite(dateMs)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a valid Date`);
            }
            return dateMs / 1000;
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

    // NFS-27/NCONST-05: the full platform table (O_*, S_IF*, S_IRWX*,
    // UV_DIRENT_*, UV_FS_*), shared with `node:constants` through
    // `vaelMakeFsConstants` so the two surfaces cannot drift apart.
    const hostOpenFlags = (() => {
        try {
            return host !== null && host !== undefined && typeof host.fsOpenConstants === "function"
                ? host.fsOpenConstants()
                : null;
        } catch {
            return null;
        }
    })();
    const fsConstants = Object.freeze(vaelMakeFsConstants(osMeta.platform, hostOpenFlags));

    function openFlagBit(name) {
        if (hostOpenFlags !== null && hostOpenFlags !== undefined && typeof hostOpenFlags === "object") {
            const v = ownOpt(hostOpenFlags, name);
            if (typeof v === "number") return v;
        }
        const c = fsConstants[name];
        return typeof c === "number" ? c : 0;
    }

    // Forwardable extra bits (target-exact from the host table when
    // present) and the full recognized mask for numeric flags (SEC-H4).
    const OPEN_FLAG_FORWARD_MASK = openFlagBit("O_NOFOLLOW") | openFlagBit("O_DIRECTORY")
        | openFlagBit("O_NONBLOCK") | openFlagBit("O_SYNC") | openFlagBit("O_DSYNC")
        | openFlagBit("O_CLOEXEC") | openFlagBit("O_NOCTTY") | openFlagBit("O_DIRECT")
        | openFlagBit("O_NOATIME");
    const OPEN_FLAG_KNOWN_MASK = 3 | fsConstants.O_CREAT | fsConstants.O_EXCL
        | fsConstants.O_TRUNC | fsConstants.O_APPEND | OPEN_FLAG_FORWARD_MASK;

    const MAX_CP_DEPTH = 64;
    const MAX_CP_ENTRIES = 100000;
    // Node's `kMaxLength` bound (NFS-18), not the former 64 MiB cap.
    const MAX_FS_READ_BYTES = 2147483647;

    function validateCpStep(state, depth) {
        if (depth > MAX_CP_DEPTH) {
            throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cp exceeded maximum directory depth");
        }
        state.entries += 1;
        if (state.entries > MAX_CP_ENTRIES) {
            // Match the native walker's TooLarge -> ERR_FS_FILE_TOO_LARGE
            // mapping so filtered and unfiltered `cp` report the same code
            // for the same condition (NFS-21).
            throw makeNodeError(makeRangeError, "ERR_FS_FILE_TOO_LARGE", `cp exceeded maximum entry count (${MAX_CP_ENTRIES})`);
        }
    }

    function isSameOrDescendantPath(srcCanon, destResolved) {
        const isWin = osMeta.platform === "win32";
        const s = isWin ? stringToLowerCase(srcCanon) : srcCanon;
        const d = isWin ? stringToLowerCase(destResolved) : destResolved;
        if (d === s) return true;
        const prefix = stringEndsWith(s, pathSep) ? s : s + pathSep;
        return stringStartsWith(d, prefix);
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
        let probe = pathResolve(p);
        const tail = [];
        while (true) {
            if (lstatMaybeSync(probe) !== null) {
                let resolved = host.fsRealpathSync(probe);
                for (let i = tail.length - 1; i >= 0; i--) {
                    resolved = pathJoin(resolved, tail[i]);
                }
                return resolved;
            }
            const parent = pathDirname(probe);
            if (parent === probe) return probe;
            tail.push(pathBasename(probe));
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

    // The filtered JS walk must match the native walker's symlink and
    // timestamp semantics (NFS-21/NFS-22): relative targets are absolutized
    // unless `verbatimSymlinks`, and `preserveTimestamps` copies the source
    // entry's times onto the destination.
    function cpSymlinkTarget(rawTarget, src, nativeOpts) {
        if (!nativeOpts.verbatimSymlinks && !pathIsAbsolute(rawTarget)) {
            return pathResolve(pathDirname(src), rawTarget);
        }
        return rawTarget;
    }

    function applyCpTimestampsSync(srcMeta, dest, isSymlink) {
        const atime = (ownOpt(srcMeta, "atimeMs") ?? 0) / 1000;
        const mtime = (ownOpt(srcMeta, "mtimeMs") ?? 0) / 1000;
        if (isSymlink) {
            if (typeof host.fsLutimesSync === "function") host.fsLutimesSync(dest, atime, mtime);
        } else {
            host.fsUtimesSync(dest, atime, mtime);
        }
    }

    function cpActiveHas(state, value) {
        for (let i = 0; i < state.activeDirs.length; i++) {
            if (state.activeDirs[i] === value) return true;
        }
        return false;
    }

    function cpActiveAdd(state, value) {
        state.activeDirs.push(value);
    }

    function cpActiveRemove(state, value) {
        for (let i = state.activeDirs.length - 1; i >= 0; i--) {
            if (state.activeDirs[i] === value) state.activeDirs.splice(i, 1);
        }
    }

    // Timestamps for a copied directory go through a pinned
    // O_NOFOLLOW fd where supported, so a swapped destination symlink
    // can never redirect futimes into its target (SEC-M8).
    function applyCpDirTimestampsSync(srcMeta, dest) {
        const atime = (ownOpt(srcMeta, "atimeMs") ?? 0) / 1000;
        const mtime = (ownOpt(srcMeta, "mtimeMs") ?? 0) / 1000;
        if (osMeta.platform !== "win32"
            && fsConstants.O_DIRECTORY !== undefined && fsConstants.O_NOFOLLOW !== undefined) {
            try {
                const fd = host.fsOpenSync(dest, fsConstants.O_RDONLY | fsConstants.O_DIRECTORY | fsConstants.O_NOFOLLOW, 0);
                try {
                    host.fsFutimesSync(fd, atime, mtime);
                    return;
                } finally {
                    try { host.fsCloseSync(fd); } catch {}
                }
            } catch (err) {
                // A symlink loop / non-directory / invalid value is a
                // hard failure: never fall back to the symlink-following
                // path-based utimes (SEC-R2-4).
                if (err !== null && err !== undefined
                    && (err.code === "ELOOP" || err.code === "ENOTDIR" || err.code === "EINVAL")) {
                    throw err;
                }
                // Fall through to the path-based helper.
            }
        }
        applyCpTimestampsSync(srcMeta, dest, false);
    }

    async function applyCpDirTimestampsAsync(srcMeta, dest) {
        const atime = (ownOpt(srcMeta, "atimeMs") ?? 0) / 1000;
        const mtime = (ownOpt(srcMeta, "mtimeMs") ?? 0) / 1000;
        if (osMeta.platform !== "win32"
            && fsConstants.O_DIRECTORY !== undefined && fsConstants.O_NOFOLLOW !== undefined) {
            try {
                const fd = await host.fsOpenAsync(dest, fsConstants.O_RDONLY | fsConstants.O_DIRECTORY | fsConstants.O_NOFOLLOW, 0);
                try {
                    await host.fsFutimesAsync(fd, atime, mtime);
                    return;
                } finally {
                    try { await host.fsCloseAsync(fd); } catch {}
                }
            } catch (err) {
                if (err !== null && err !== undefined
                    && (err.code === "ELOOP" || err.code === "ENOTDIR" || err.code === "EINVAL")) {
                    throw err;
                }
                // Fall through to the path-based utimes below.
            }
        }
        await host.fsUtimesAsync(dest, atime, mtime);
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
                if (cpActiveHas(state, canonDir)) {
                    throw makeNodeError(makeError, "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY", "cp detected a directory symlink cycle");
                }
                cpActiveAdd(state, canonDir);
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
                    cpSyncWithFilter(pathJoin(src, name), pathJoin(dest, name), nativeOpts, filter, state, depth + 1);
                }
                if (nativeOpts.preserveTimestamps) applyCpDirTimestampsSync(st, dest);
            } finally {
                if (canonDir !== null) cpActiveRemove(state, canonDir);
            }
            return;
        }
        if (st.isSymbolicLink && !nativeOpts.dereference) {
            const target = cpSymlinkTarget(host.fsReadlinkSync(src), src, nativeOpts);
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
            if (nativeOpts.preserveTimestamps) applyCpTimestampsSync(st, dest, true);
            return;
        }
        assertCpCopyableType(st);
        const destMeta = lstatMaybeSync(dest);
        if (!nativeOpts.force && destMeta !== null) {
            if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", "destination already exists");
            return;
        }
        if (!nativeOpts.dereference && osMeta.platform !== "win32" && fsConstants.O_NOFOLLOW !== undefined) {
            if (destMeta !== null && destMeta.isSymbolicLink) host.fsUnlinkSync(dest);
            const srcFd = host.fsOpenSync(src, fsConstants.O_RDONLY | fsConstants.O_NOFOLLOW, 0);
            try {
                if (!host.fsFstatSync(srcFd).isFile) {
                    throw makeNodeError(makeError, "EINVAL", "cp source changed during copy");
                }
                const dstFlags = fsConstants.O_WRONLY | fsConstants.O_CREAT
                    | (nativeOpts.force ? fsConstants.O_TRUNC : fsConstants.O_EXCL)
                    | fsConstants.O_NOFOLLOW;
                const dstFd = host.fsOpenSync(dest, dstFlags, 0o666);
                try {
                    const buf = new makeUint8Array(65536);
                    while (true) {
                        const n = host.fsReadSync(srcFd, buf, null);
                        if (n === 0) break;
                        let off = 0;
                        while (off < n) {
                            const w = host.fsWriteSync(dstFd, uint8ViewSlice(buf, off, n), null);
                            if (w === 0) throw makeNodeError(makeError, "EIO", "EIO: input/output error, write");
                            off += w;
                        }
                    }
                    if (nativeOpts.preserveTimestamps) {
                        const atime = (ownOpt(st, "atimeMs") ?? 0) / 1000;
                        const mtime = (ownOpt(st, "mtimeMs") ?? 0) / 1000;
                        host.fsFutimesSync(dstFd, atime, mtime);
                    }
                } finally {
                    try { host.fsCloseSync(dstFd); } catch {}
                }
            } finally {
                try { host.fsCloseSync(srcFd); } catch {}
            }
            return;
        }
        host.fsCopyFileSync(src, dest, nativeOpts.force);
        if (nativeOpts.preserveTimestamps) applyCpTimestampsSync(st, dest, false);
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
        if (ms <= 0) return bootPromiseResolve();
        // timersMod is assigned later in this factory when node:timers exists.
        if (typeof timersMod !== "undefined" && timersMod && typeof timersMod.setTimeout === "function") {
            return new bootProtos.NativePromise((resolve) => {
                timersMod.setTimeout(resolve, ms);
            });
        }
        return bootPromiseReject(makeNodeError(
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

    // `readFile` with an explicit open flag goes through open/read/close
    // so flag semantics match Node exactly (NFS-16): `"wx"` creates the
    // file (then fails to read it back), `"w"` truncates/creates, and a
    // write-only flag surfaces `EBADF` from the read.
    function readFileWithFlagSync(resolved, flag, mode) {
        const fd = host.fsOpenSync(resolved, parseOpenFlagsArg(flag), mode);
        try {
            const chunks = [];
            let total = 0;
            const chunkBuf = new makeUint8Array(65536);
            while (true) {
                const n = host.fsReadSync(fd, chunkBuf, null);
                if (n === 0) break;
                if (total + n > MAX_FS_READ_BYTES) {
                    throw makeNodeError(makeRangeError, "ERR_FS_FILE_TOO_LARGE", `File size exceeds maximum read limit (${MAX_FS_READ_BYTES} bytes)`);
                }
                chunks.push(uint8ViewSlice(chunkBuf, 0, n));
                total += n;
            }
            const out = new makeUint8Array(total);
            let pos = 0;
            for (let i = 0; i < chunks.length; i++) {
                typedArraySet(out, chunks[i], pos);
                pos += chunks[i].length;
            }
            return out;
        } finally {
            try { host.fsCloseSync(fd); } catch {}
        }
    }

    function writeFileWithOptionsSync(resolved, data, opts) {
        assertNotAborted(opts.signal);
        if (!opts.writable) {
            // Opening with a read-only flag succeeds (creating the file
            // when `O_CREAT` was given); the write itself then fails.
            const fd = host.fsOpenSync(resolved, parseOpenFlagsArg(opts.flag), opts.mode);
            try { host.fsCloseSync(fd); } catch {}
            throw makeNodeError(makeError, "EBADF", "EBADF: bad file descriptor, write");
        }
        host.fsWriteFileSync(
            resolved,
            fsToBytes(data, opts.encoding),
            opts.append,
            opts.mode,
            { __proto__: null, create: opts.create, createNew: opts.createNew, truncate: opts.truncate, openFlags: opts.openFlags ?? 0 },
        );
    }

    function statSyncImpl(path, options, follow) {
        const parsed = parseStatOptions(options);
        try {
            return new Stats(host.fsStatSync(toFsPath(path), follow), parsed.bigint);
        } catch (err) {
            if (!parsed.throwIfNoEntry && isNoEntryError(err)) return undefined;
            throw err;
        }
    }

    class StatFs {
        constructor(raw) {
            const fields = ["type", "bsize", "frsize", "blocks", "bfree", "bavail", "files", "ffree"];
            for (let i = 0; i < fields.length; i++) {
                defineDataProp(this, fields[i], ownOpt(raw, fields[i]) ?? 0);
            }
        }
    }

    // SEC-L5: promise resolution must never consult an inherited
    // `Object.prototype.then` for statfs results (mirrors Stats).
    shieldFsResult(StatFs.prototype);

    // `Dir` (NFS-23): a snapshot-backed directory cursor. Entries are
    // materialized at open time through the same readdir host ops, so
    // `readSync`/`read` never re-scan the directory.
    class Dir {
        constructor(path, entries, encoding) {
            this.path = path;
            this._entries = entries;
            this._index = 0;
            this._encoding = encoding ?? "utf8";
            // Remember whether `Read` on the directory was granted at
            // open time: later reads recheck it only in that case, so a
            // post-open revocation throws instead of leaking entries.
            this._readGranted = false;
            if (fsPermissionGate !== null) {
                try {
                    gateFsPath(path, "read");
                    this._readGranted = true;
                } catch {
                    this._readGranted = false;
                }
            }
        }
        readSync() {
            if (this._entries === null) return null;
            while (this._index < this._entries.length) {
                // Recheck the authorized directory on every read so a
                // revocation after open denies subsequent entries.
                if (fsPermissionGate !== null) {
                    gateFsPath(this.path, "list");
                    if (this._readGranted) gateFsPath(this.path, "read");
                }
                const entry = this._entries[this._index++];
                // Per-entry filter: a child denied after open is skipped,
                // never disclosed from the materialized snapshot.
                if (fsPermissionGate !== null) {
                    let visible = true;
                    try {
                        // Directory entries require `list`; file entries
                        // require `read` (the parent directory's `list`
                        // was already rechecked above).
                        const childPath = pathJoin(this.path, entry.name);
                        if (entry.isDirectory) {
                            gateFsPath(childPath, "list");
                        } else {
                            gateFsPath(childPath, "read");
                        }
                    } catch {
                        visible = false;
                    }
                    if (!visible) continue;
                }
                const dirent = new Dirent(entry, entry.parentPath ?? this.path);
                if (this._encoding !== "utf8") {
                    defineDataProp(dirent, "name", encodeReaddirName(entry.name, this._encoding));
                }
                return dirent;
            }
            return null;
        }
        read(callback) {
            // Permission (and any other) failures from readSync are
            // delivered on the async channel: `callback(err)` for the
            // callback form, a rejected Promise for the Promise form.
            // Only `readSync()` throws synchronously.
            let entry;
            try {
                entry = this.readSync();
            } catch (err) {
                if (typeof callback === "function") {
                    scheduleMicrotask(() => callback(err));
                    return undefined;
                }
                return bootPromiseReject(err);
            }
            if (typeof callback === "function") {
                scheduleMicrotask(() => callback(null, entry));
                return undefined;
            }
            return bootPromiseResolve(entry);
        }
        async next() {
            const entry = this.readSync();
            return entry === null
                ? { value: undefined, done: true }
                : { value: entry, done: false };
        }
        [Symbol.asyncIterator]() { return this; }
        closeSync() {
            this._entries = null;
            this._index = 0;
        }
        async close() { this.closeSync(); }
    }

    function dirEncodingOption(options) {
        if (options === undefined || options === null || typeof options !== "object") return "utf8";
        const rawEnc = ownOpt(options, "encoding");
        if (rawEnc === undefined || rawEnc === null) return "utf8";
        return rawEnc === "buffer" ? "buffer" : fsTextEncoding(rawEnc);
    }

    function opendirSyncImpl(path, options) {
        const resolved = toFsPath(path);
        const encoding = dirEncodingOption(options);
        return new Dir(resolved, host.fsReaddirSync(resolved), encoding);
    }

    // SEC-H5: linear-time DP glob matcher (no `new RegExp` compilation,
    // so pathological patterns cannot cause catastrophic backtracking).
    // Supports `*`, `**`, `?`, `[...]` (invalid ranges degrade to
    // literal characters, never SyntaxError), and bounded brace
    // expansion `{a,b}` with caps on pattern length (4096), nesting
    // depth (8), and expanded branches (64).
    const GLOB_MAX_PATTERN_LENGTH = 4096;
    const GLOB_MAX_BRACE_DEPTH = 8;
    const GLOB_MAX_EXPANSIONS = 64;
    const globIsWindows = osMeta.platform === "win32";

    function globTooLarge(what) {
        return makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `glob pattern exceeds ${what} limit`);
    }

    function globNormalizeSeparators(value) {
        if (!globIsWindows) return value;
        let out = "";
        for (let i = 0; i < value.length; i++) {
            out += value[i] === "\\" ? "/" : value[i];
        }
        return out;
    }

    // Finds the first expandable (multi-alternative) brace group in a
    // fragment, skipping escapes and character classes. Single-
    // alternative groups are literals and are skipped over.
    function findGlobBraceGroup(fragment) {
        let i = 0;
        while (i < fragment.length) {
            const ch = fragment[i];
            if (ch === "\\" && !globIsWindows && i + 1 < fragment.length) {
                i += 2;
                continue;
            }
            if (ch === "[") {
                i++;
                if (fragment[i] === "!" || fragment[i] === "^") i++;
                if (fragment[i] === "]") i++;
                while (i < fragment.length && fragment[i] !== "]") i++;
                if (i < fragment.length) i++;
                continue;
            }
            if (ch === "{") {
                let depth = 1;
                let j = i + 1;
                let inClass = false;
                while (j < fragment.length && depth > 0) {
                    const cj = fragment[j];
                    if (cj === "\\" && !globIsWindows && j + 1 < fragment.length) {
                        j += 2;
                        continue;
                    }
                    if (inClass) {
                        if (cj === "]") inClass = false;
                        j++;
                        continue;
                    }
                    if (cj === "[") inClass = true;
                    else if (cj === "{") depth++;
                    else if (cj === "}") depth--;
                    j++;
                }
                if (depth !== 0) return null;
                const innerStart = i + 1;
                const innerEnd = j - 1;
                const alts = [];
                let altStart = innerStart;
                let nest = 0;
                let cls = false;
                for (let k = innerStart; k < innerEnd; k++) {
                    const ck = fragment[k];
                    if (ck === "\\" && !globIsWindows && k + 1 < innerEnd) {
                        k++;
                        continue;
                    }
                    if (cls) {
                        if (ck === "]") cls = false;
                        continue;
                    }
                    if (ck === "[") cls = true;
                    else if (ck === "{") nest++;
                    else if (ck === "}") nest--;
                    else if (ck === "," && nest === 0) {
                        alts.push(stringSlice(fragment, altStart, k));
                        altStart = k + 1;
                    }
                }
                alts.push(stringSlice(fragment, altStart, innerEnd));
                if (alts.length > 1) {
                    return { start: i, end: j, alts };
                }
                i = j;
                continue;
            }
            i++;
        }
        return null;
    }

    function expandGlobBraces(pattern) {
        if (pattern.length > GLOB_MAX_PATTERN_LENGTH) throw globTooLarge("pattern length");
        function rec(fragment, depth) {
            if (fragment.length > GLOB_MAX_PATTERN_LENGTH) throw globTooLarge("pattern length");
            const group = findGlobBraceGroup(fragment);
            if (group === null) return [fragment];
            if (depth + 1 > GLOB_MAX_BRACE_DEPTH) throw globTooLarge("brace nesting depth");
            const prefix = stringSlice(fragment, 0, group.start);
            const suffix = stringSlice(fragment, group.end);
            const suffixExpanded = rec(suffix, depth + 1);
            const out = [];
            for (let a = 0; a < group.alts.length; a++) {
                const altExpanded = rec(group.alts[a], depth + 1);
                for (let e = 0; e < altExpanded.length; e++) {
                    for (let t = 0; t < suffixExpanded.length; t++) {
                        out.push(prefix + altExpanded[e] + suffixExpanded[t]);
                        if (out.length > GLOB_MAX_EXPANSIONS) throw globTooLarge("brace expansion count");
                    }
                }
            }
            return out;
        }
        return rec(pattern, 0);
    }

    // Parses a `[...]` class starting at `start`. Returns null when the
    // class is unterminated (the `[` is then a literal). Invalid ranges
    // (`z-a`) degrade to the three literal characters.
    function parseGlobClass(pattern, start) {
        let j = start + 1;
        let neg = false;
        if (pattern[j] === "!" || pattern[j] === "^") {
            neg = true;
            j++;
        }
        const chars = objectCreate(null);
        const ranges = [];
        let first = true;
        let closed = false;
        while (j < pattern.length) {
            const c = pattern[j];
            if (c === "]" && !first) {
                closed = true;
                break;
            }
            first = false;
            let lo;
            if (c === "\\" && !globIsWindows && j + 1 < pattern.length) {
                lo = pattern[j + 1];
                j += 2;
            } else {
                lo = c;
                j++;
            }
            if (pattern[j] === "-" && j + 1 < pattern.length && pattern[j + 1] !== "]") {
                let hi = pattern[j + 1];
                let consumed = 2;
                if (hi === "\\" && !globIsWindows && j + 2 < pattern.length) {
                    hi = pattern[j + 2];
                    consumed = 3;
                }
                if (lo <= hi) {
                    ranges.push([lo, hi]);
                } else {
                    chars[lo] = true;
                    chars["-"] = true;
                    chars[hi] = true;
                }
                j += consumed;
            } else {
                chars[lo] = true;
            }
        }
        if (!closed) return null;
        return { token: { k: "class", neg, chars, ranges }, next: j + 1 };
    }

    function tokenizeGlob(pattern) {
        const tokens = [];
        let i = 0;
        while (i < pattern.length) {
            const ch = pattern[i];
            if (ch === "\\" && !globIsWindows && i + 1 < pattern.length) {
                tokens.push({ k: "lit", ch: pattern[i + 1] });
                i += 2;
            } else if (ch === "*") {
                if (pattern[i + 1] === "*") {
                    if (pattern[i + 2] === "/") {
                        tokens.push({ k: "ss/" });
                        i += 3;
                    } else {
                        tokens.push({ k: "ss" });
                        i += 2;
                    }
                } else {
                    tokens.push({ k: "*" });
                    i += 1;
                }
            } else if (ch === "?") {
                tokens.push({ k: "?" });
                i += 1;
            } else if (ch === "[") {
                const parsed = parseGlobClass(pattern, i);
                if (parsed === null) {
                    tokens.push({ k: "lit", ch: "[" });
                    i += 1;
                } else {
                    tokens.push(parsed.token);
                    i = parsed.next;
                }
            } else {
                tokens.push({ k: "lit", ch });
                i += 1;
            }
        }
        return tokens;
    }

    function globClassMatches(token, ch) {
        if (ch === "/") return false;
        let inside = token.chars[ch] === true;
        if (!inside) {
            for (let i = 0; i < token.ranges.length; i++) {
                if (ch >= token.ranges[i][0] && ch <= token.ranges[i][1]) {
                    inside = true;
                    break;
                }
            }
        }
        return token.neg ? !inside : inside;
    }

    // Iterative two-row DP: O(tokens × candidate) time, O(candidate)
    // space, no recursion and no backtracking blowup.
    function globMatchTokens(tokens, candidate) {
        const s = candidate;
        const S = s.length;
        let next = [];
        let curr = [];
        for (let i = 0; i <= S; i++) {
            next[i] = false;
            curr[i] = false;
        }
        next[S] = true;
        for (let ti = tokens.length - 1; ti >= 0; ti--) {
            const tok = tokens[ti];
            let segReach = false;
            for (let si = S; si >= 0; si--) {
                let res;
                if (tok.k === "ss/") {
                    if (si < S && s[si] === "/") segReach = curr[si + 1] === true;
                    res = next[si] === true || segReach;
                } else if (tok.k === "ss") {
                    res = next[si] === true || (si < S && curr[si + 1] === true);
                } else if (tok.k === "*") {
                    res = next[si] === true || (si < S && s[si] !== "/" && curr[si + 1] === true);
                } else if (tok.k === "?") {
                    res = si < S && s[si] !== "/" && next[si + 1] === true;
                } else if (tok.k === "class") {
                    res = si < S && globClassMatches(tok, s[si]) && next[si + 1] === true;
                } else {
                    res = si < S && s[si] === tok.ch && next[si + 1] === true;
                }
                curr[si] = res;
            }
            const tmp = next;
            next = curr;
            curr = tmp;
            for (let i = 0; i <= S; i++) curr[i] = false;
        }
        return next[0] === true;
    }

    function compileGlobPattern(pattern) {
        const normalized = globNormalizeSeparators(pattern);
        const expanded = expandGlobBraces(normalized);
        const compiled = [];
        for (let i = 0; i < expanded.length; i++) {
            compiled.push({ tokens: tokenizeGlob(expanded[i]), text: expanded[i] });
        }
        return compiled;
    }

    // A pattern segment is "dot-aware" when it can explicitly match a
    // leading dot: it begins with a literal `.` (or an escaped `\.`), or
    // with a non-negated character class that matches `.` (REV-R2-3).
    function globSegmentDotAware(segment) {
        if (segment.length === 0) return false;
        if (segment[0] === ".") return true;
        if (!globIsWindows && segment[0] === "\\" && segment[1] === ".") return true;
        if (segment[0] === "[") {
            const parsed = parseGlobClass(segment, 0);
            if (parsed !== null && !parsed.token.neg && globClassMatches(parsed.token, ".")) {
                return true;
            }
        }
        return false;
    }

    // Segment-level dot rule (Node v26): a wildcard segment must not
    // match a candidate segment beginning with `.`, and `**` must not
    // *consume* a dot segment (a later dot-aware segment still can).
    // Memoised DP over pattern/candidate segments keeps this linear.
    function globDotRuleAllows(patternText, candidate) {
        const patSegs = splitGlobSegments(patternText);
        const candSegs = splitGlobSegments(candidate);
        if (candSegs.length === 1 && candSegs[0] === "."
            && patSegs.length === 1 && patSegs[0] === "**") {
            return true;
        }
        const memo = objectCreate(null);
        const segTokens = [];
        for (let i = 0; i < patSegs.length; i++) segTokens.push(tokenizeGlob(patSegs[i]));
        function rec(pi, ci) {
            const key = pi + ":" + ci;
            const cached = memo[key];
            if (cached !== undefined) return cached;
            let result;
            if (pi >= patSegs.length) {
                result = ci >= candSegs.length;
            } else if (patSegs[pi] === "**") {
                result = rec(pi + 1, ci)
                    || (ci < candSegs.length && candSegs[ci][0] !== "." && rec(pi, ci + 1));
            } else if (ci >= candSegs.length) {
                result = false;
            } else if (patSegs[pi] === "") {
                result = candSegs[ci] === "" && rec(pi + 1, ci + 1);
            } else if (candSegs[ci][0] === "." && !globSegmentDotAware(patSegs[pi])) {
                result = false;
            } else {
                result = globMatchTokens(segTokens[pi], candSegs[ci]) && rec(pi + 1, ci + 1);
            }
            memo[key] = result;
            return result;
        }
        return rec(0, 0);
    }

    function globMatches(compiled, candidate) {
        const normalized = globNormalizeSeparators(candidate);
        for (let i = 0; i < compiled.length; i++) {
            const branch = compiled[i];
            if (globDotRuleAllows(branch.text, normalized)
                && globMatchTokens(branch.tokens, normalized)) return true;
        }
        return false;
    }

    // REV-3: `options.exclude` is a glob-pattern array or a predicate
    // (receiving a Dirent with `withFileTypes`, else the path string).
    function parseGlobExclude(optionsObj) {
        const raw = ownOpt(optionsObj, "exclude");
        if (raw === undefined || raw === null) return null;
        if (typeof raw === "function") return { fn: raw, fns: null, patterns: null };
        if (arrayIsArray(raw)) {
            const patterns = [];
            const fns = [];
            for (let i = 0; i < raw.length; i++) {
                if (typeof raw[i] === "function") fns.push(raw[i]);
                else patterns.push(compileGlobPattern(toFsPath(raw[i])));
            }
            return { fn: null, fns, patterns };
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.exclude must be an array of glob patterns or a function");
    }

    function globIsExcluded(exclude, candidate, entryValue) {
        if (exclude === null) return false;
        if (exclude.fn !== null && Boolean(exclude.fn(entryValue))) return true;
        if (exclude.fns !== null) {
            for (let i = 0; i < exclude.fns.length; i++) {
                if (Boolean(exclude.fns[i](entryValue))) return true;
            }
        }
        if (exclude.patterns !== null) {
            for (let i = 0; i < exclude.patterns.length; i++) {
                if (globMatches(exclude.patterns[i], candidate)) return true;
            }
        }
        return false;
    }

    function globSegmentHasMeta(segment) {
        for (let i = 0; i < segment.length; i++) {
            const ch = segment[i];
            if (ch === "*" || ch === "!" || ch === "?" || ch === "[" || ch === "{") return true;
        }
        return false;
    }

    function splitGlobSegments(pattern) {
        const segments = [];
        let current = "";
        for (let i = 0; i < pattern.length; i++) {
            const ch = pattern[i];
            if (ch === "/" || ch === "\\") {
                segments.push(current);
                current = "";
            } else {
                current += ch;
            }
        }
        segments.push(current);
        return segments;
    }

    const GLOB_MAX_VISITED_ENTRIES = 65536;
    const GLOB_MAX_WALK_DEPTH = 64;

    // Private IO-request marker (SEC-M3): a module-private symbol on
    // null-prototype request objects, checked via own-property, so
    // `Object.prototype.__globIo = true` pollution can never hijack
    // `withFileTypes` Dirent results.
    const kGlobIo = Symbol("globIo");

    function globIoRequest(kind, path) {
        return { __proto__: null, [kGlobIo]: true, kind, path };
    }

    function isGlobIoRequest(value) {
        return value !== null && typeof value === "object"
            && hasOwn(value, kGlobIo) && value[kGlobIo] === true;
    }

    // Collapse consecutive `**` segments (SEC-M3): `**/**/**` is
    // semantically one `**`, and uncollapsed repeats amplify the
    // walk combinatorially on empty subdirectory trees.
    function collapseGlobSegments(segments) {
        // Strip `""` and non-final `"."` BEFORE collapsing consecutive
        // `"**"` (SEC-R4-M1): `"**/./**/./**/x"` must collapse to
        // `["**", "x"]`, not amplify as `C(depth+k, k)`.
        const stripped = [];
        for (let i = 0; i < segments.length; i++) {
            const seg = segments[i];
            if (seg === "") continue;
            if (seg === "." && i < segments.length - 1) continue;
            stripped.push(seg);
        }
        const out = [];
        for (let i = 0; i < stripped.length; i++) {
            const seg = stripped[i];
            if (seg === "**" && out.length > 0 && out[out.length - 1] === "**") continue;
            out.push(seg);
        }
        return out;
    }

    function globCandidateParent(candidate) {
        if (candidate === "") return "..";
        if (candidate === pathSep || candidate === "/") return candidate;
        let cut = -1;
        for (let i = candidate.length - 1; i >= 0; i--) {
            const ch = candidate[i];
            if (ch === pathSep || ch === "/") { cut = i; break; }
        }
        if (cut === -1) {
            return candidate === ".." ? ".." + pathSep + ".." : "";
        }
        if (cut === 0) return pathSep;
        return stringSlice(candidate, 0, cut);
    }

    function globCandidateJoin(candidate, name) {
        if (name === ".") return candidate;
        if (name === "..") return globCandidateParent(candidate);
        if (candidate === "") return name;
        return pathJoin(candidate, name);
    }

    // Segment-bounded glob walker (REV-R2-4): directories are read only
    // as deep as the pattern requires (`*.txt` reads only the root,
    // `a/*.txt` reads only `a/`); only `**` recurses, under visited-entry
    // and depth caps. `exclude` is tested against every directory
    // (string candidate, or a `Dirent` with `withFileTypes`) BEFORE
    // descending into it, static-prefix directories included (REV-R2-2).
    // The walker is a generator yielding IO requests
    // (`{ [kGlobIo], kind, path }`) and matched values; the sync driver
    // answers with sync host ops and the async driver with
    // `host.fsReaddirAsync`/`fsStatAsync`, so `fsp.glob` performs no I/O
    // and no validation until the first `next()` (REV-R2-6).
    function* globWalkGen(patterns, options) {
        const opts = options && typeof options === "object" ? options : {};
        const cwdOption = ownOpt(opts, "cwd");
        const cwd = cwdOption !== undefined && cwdOption !== null
            ? pathResolve(toFsPath(cwdOption))
            : pathResolve(".");
        const withFileTypes = Boolean(ownOpt(opts, "withFileTypes"));
        const exclude = parseGlobExclude(opts);
        const list = arrayIsArray(patterns) ? patterns : [patterns];
        const seen = objectCreate(null);
        let visited = 0;

        function makeResult(candidate, entry) {
            if (withFileTypes && entry) {
                const dirent = new Dirent({
                    __proto__: null,
                    name: entry.name,
                    isFile: entry.isFile,
                    isDirectory: entry.isDirectory,
                    isSymbolicLink: entry.isSymbolicLink,
                }, entry.parentPath);
                defineDataProp(dirent, "path", candidate);
                return dirent;
            }
            return candidate;
        }

        function* emitResult(candidate, entry) {
            if (seen[candidate] === true) return;
            seen[candidate] = true;
            yield makeResult(candidate, entry);
        }

        function statEntry(name, raw, parentAbs) {
            return {
                __proto__: null,
                name,
                isFile: Boolean(ownOpt(raw, "isFile")),
                isDirectory: Boolean(ownOpt(raw, "isDirectory")),
                isSymbolicLink: Boolean(ownOpt(raw, "isSymbolicLink")),
                parentPath: parentAbs,
            };
        }

        function hostEntry(entry, fallbackParent) {
            return {
                __proto__: null,
                name: ownOpt(entry, "name"),
                isFile: Boolean(ownOpt(entry, "isFile")),
                isDirectory: Boolean(ownOpt(entry, "isDirectory")),
                isSymbolicLink: Boolean(ownOpt(entry, "isSymbolicLink")),
                parentPath: ownOpt(entry, "parentPath") ?? fallbackParent,
            };
        }

        function countVisited() {
            visited++;
            if (visited > GLOB_MAX_VISITED_ENTRIES) throw globTooLarge("visited entries");
        }

        function* walk(absPath, candidate, segments, idx, depth) {
            if (idx >= segments.length) {
                countVisited();
                try {
                    yield globIoRequest("lstat", absPath);
                } catch {
                    return;
                }
                const cand = candidate === "" ? "." : candidate;
                if (!globIsExcluded(exclude, cand, makeResult(cand, null))) {
                    yield* emitResult(cand, null);
                }
                return;
            }
            const seg = segments[idx];
            const isLast = idx === segments.length - 1;
            if (seg === "") {
                yield* walk(absPath, candidate, segments, idx + 1, depth);
                return;
            }
            if (seg === ".") {
                if (isLast) {
                    let raw;
                    countVisited();
                    try {
                        raw = yield globIoRequest("lstat", absPath);
                    } catch {
                        return;
                    }
                    const cand = candidate === "" ? "." : candidate;
                    const entry = statEntry(".", raw, pathDirname(absPath));
                    if (!globIsExcluded(exclude, cand, makeResult(cand, entry))) {
                        yield* emitResult(cand, entry);
                    }
                    return;
                }
                yield* walk(absPath, candidate, segments, idx + 1, depth);
                return;
            }
            if (seg === ".." || !globSegmentHasMeta(seg)) {
                const targetAbs = seg === ".." ? pathDirname(absPath) : pathJoin(absPath, seg);
                const targetCand = globCandidateJoin(candidate, seg);
                let raw;
                countVisited();
                try {
                    raw = yield globIoRequest("lstat", targetAbs);
                } catch {
                    return;
                }
                const entry = statEntry(seg, raw, pathDirname(targetAbs));
                if (globIsExcluded(exclude, targetCand, makeResult(targetCand, entry))) return;
                if (isLast) {
                    yield* emitResult(targetCand, entry);
                    return;
                }
                let descend = raw;
                if (Boolean(ownOpt(raw, "isSymbolicLink"))) {
                    countVisited();
                    try {
                        descend = yield globIoRequest("stat", targetAbs);
                    } catch {
                        return;
                    }
                }
                if (!Boolean(ownOpt(descend, "isDirectory"))) return;
                yield* walk(targetAbs, targetCand, segments, idx + 1, depth);
                return;
            }
            if (seg === "**") {
                // Zero segments: the rest of the pattern applies here.
                yield* walk(absPath, candidate, segments, idx + 1, depth);
                let entries;
                countVisited();
                try {
                    entries = yield globIoRequest("readdir", absPath);
                } catch {
                    // Per-directory EACCES/ENOENT/ENOTDIR never drops
                    // sibling or root matches already collected.
                    return;
                }
                for (let i = 0; i < entries.length; i++) {
                    countVisited();
                    const entry = hostEntry(entries[i], absPath);
                    const name = entry.name;
                    if (typeof name !== "string" || name === "" || name[0] === ".") continue;
                    const eAbs = pathJoin(absPath, name);
                    const eCand = globCandidateJoin(candidate, name);
                    if (globIsExcluded(exclude, eCand, makeResult(eCand, entry))) continue;
                    if (isLast) yield* emitResult(eCand, entry);
                    if (entry.isDirectory && !entry.isSymbolicLink && depth < GLOB_MAX_WALK_DEPTH) {
                        yield* walk(eAbs, eCand, segments, idx, depth + 1);
                    }
                }
                return;
            }
            // Ordinary wildcard segment: read ONLY this directory.
            let entries;
            countVisited();
            try {
                entries = yield globIoRequest("readdir", absPath);
            } catch {
                return;
            }
            const segTokens = tokenizeGlob(seg);
            const dotAware = globSegmentDotAware(seg);
            for (let i = 0; i < entries.length; i++) {
                countVisited();
                const entry = hostEntry(entries[i], absPath);
                const name = entry.name;
                if (typeof name !== "string" || name === "") continue;
                if (name[0] === "." && !dotAware) continue;
                if (!globMatchTokens(segTokens, name)) continue;
                const eAbs = pathJoin(absPath, name);
                const eCand = globCandidateJoin(candidate, name);
                if (globIsExcluded(exclude, eCand, makeResult(eCand, entry))) continue;
                if (isLast) {
                    yield* emitResult(eCand, entry);
                } else if (entry.isDirectory && !entry.isSymbolicLink) {
                    yield* walk(eAbs, eCand, segments, idx + 1, depth);
                }
            }
        }

        for (let p = 0; p < list.length; p++) {
            const pattern = toFsPath(list[p]);
            if (pattern === "") continue;
            const branches = expandGlobBraces(globNormalizeSeparators(pattern));
            for (let b = 0; b < branches.length; b++) {
                const branchText = branches[b];
                const absolute = pathIsAbsolute(branchText);
                const segments = collapseGlobSegments(splitGlobSegments(branchText));
                let startAbs;
                let startCand;
                let startIdx = 0;
                if (absolute) {
                    if (globIsWindows && segments.length > 0
                        && segments[0].length === 2 && segments[0][1] === ":") {
                        startAbs = segments[0] + pathSep;
                        startCand = startAbs;
                        startIdx = 1;
                    } else {
                        startAbs = pathSep;
                        startCand = pathSep;
                    }
                } else {
                    startAbs = cwd;
                    startCand = "";
                }
                yield* walk(startAbs, startCand, segments, startIdx, 0);
            }
        }
    }

    function globRunIoSync(req) {
        if (req.kind === "readdir") return host.fsReaddirSync(req.path);
        if (req.kind === "lstat") return host.fsStatSync(req.path, false);
        return host.fsStatSync(req.path, true);
    }

    async function globRunIoAsync(req) {
        if (req.kind === "readdir") return await host.fsReaddirAsync(req.path);
        if (req.kind === "lstat") return await host.fsStatAsync(req.path, false);
        return await host.fsStatAsync(req.path, true);
    }

    function globSyncImpl(patterns, options) {
        const gen = globWalkGen(patterns, options);
        const results = [];
        let feed = null;
        while (true) {
            const step = feed === null
                ? generatorNext(gen)
                : (feed.threw ? generatorThrow(gen, feed.error) : generatorNext(gen, feed.value));
            feed = null;
            if (step.done) break;
            const y = step.value;
            if (isGlobIoRequest(y)) {
                try {
                    feed = { value: globRunIoSync(y) };
                } catch (err) {
                    feed = { threw: true, error: err };
                }
            } else {
                results.push(y);
            }
        }
        return results;
    }

    function makeGlobAsyncIterator(patterns, options) {
        const gen = globWalkGen(patterns, options);
        let feed = null;
        let finished = false;
        const pull = async () => {
            if (finished) return { value: undefined, done: true };
            while (true) {
                let step;
                try {
                    step = feed === null
                        ? generatorNext(gen)
                        : (feed.threw ? generatorThrow(gen, feed.error) : generatorNext(gen, feed.value));
                } catch (err) {
                    finished = true;
                    throw err;
                }
                feed = null;
                if (step.done) {
                    finished = true;
                    return { value: undefined, done: true };
                }
                const y = step.value;
                if (isGlobIoRequest(y)) {
                    try {
                        feed = { value: await globRunIoAsync(y) };
                    } catch (err) {
                        feed = { threw: true, error: err };
                    }
                    continue;
                }
                return { value: y, done: false };
            }
        };
        // Serialize concurrent next()/return()/throw() calls on a
        // tail-promise queue (REV-2): `Promise.all([it.next(),
        // it.next()])` must execute sequentially instead of racing
        // the shared generator state (Node v26.14.0 parity).
        let tail = bootPromiseResolve(undefined);
        const enqueue = (operation) => {
            const result = bootPromiseThen(tail, operation, operation);
            tail = bootPromiseThen(result, () => {}, () => {});
            return result;
        };
        return {
            [Symbol.asyncIterator]() { return this; },
            next() { return enqueue(() => pull()); },
            return() {
                return enqueue(async () => {
                    finished = true;
                    try { generatorReturn(gen, undefined); } catch {}
                    return { value: undefined, done: true };
                });
            },
            throw(err) {
                return enqueue(async () => {
                    finished = true;
                    try { generatorThrow(gen, err); } catch (thrown) { throw thrown; }
                    return { value: undefined, done: true };
                });
            },
        };
    }

    async function globAsyncCollectImpl(patterns, options) {
        const out = [];
        for await (const entry of makeGlobAsyncIterator(patterns, options)) out.push(entry);
        return out;
    }

    function ownerIdArg(value, name) {
        if (value === undefined || value === null || value === -1) return undefined;
        return validateNonNegInt(value, name);
    }

    // One record per watched path: repeated `watchFile` calls for the
    // same path return the exact same `StatWatcher` instance sharing a
    // single interval timer (Node v26 parity, SEC-R2-7).
    const watchFileRegistry = [];
    // SEC-L15: bound distinct watched paths (multiple listeners on an
    // already-watched path stay allowed); beyond the cap, EMFILE is
    // thrown directly (never emitted as an unhandled "error").
    const MAX_WATCH_FILE_PATHS = 256;
    const MAX_WATCH_FILE_LISTENERS = 1024;

    class StatWatcher extends EventEmitter {
        constructor() {
            super();
            this._timer = null;
            this._statRecord = null;
        }
        unref() {
            if (this._timer !== null && typeof this._timer.unref === "function") this._timer.unref();
            return this;
        }
        ref() {
            if (this._timer !== null && typeof this._timer.refresh === "function") this._timer.refresh();
            return this;
        }
        stop() {
            const record = this._statRecord;
            if (record === null || record === undefined || record.stopped) return;
            record.stopped = true;
            record.active = false;
            if (record.timer !== null && typeof timersMod !== "undefined" && timersMod !== null
                && typeof timersMod.clearInterval === "function") {
                timersMod.clearInterval(record.timer);
            }
            record.timer = null;
            this._timer = null;
            // Removal is by record identity; `record.path` was
            // normalized via `pathResolve` at creation (REV-1).
            for (let i = watchFileRegistry.length - 1; i >= 0; i--) {
                if (watchFileRegistry[i] === record) bootProtos.arraySpliceIntrinsic(watchFileRegistry, i, 1);
            }
            record.listeners.length = 0;
            try { this.emit("stop"); } catch {}
            this.removeAllListeners("change");
        }
    }

    function watchFileImpl(path, options, listener) {
        let opts = options;
        let callback = listener;
        if (typeof opts === "function") {
            callback = opts;
            opts = undefined;
        }
        if (typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "listener must be a function");
        }
        // REV-1: normalize the registry key so `watchFile("foo")`
        // and `watchFile("./foo")` return the same StatWatcher.
        const resolved = pathResolve(toFsPath(path));
        const optionsObj = opts && typeof opts === "object" ? opts : {};
        const interval = ownOpt(optionsObj, "interval") ?? 5007;
        if (typeof interval !== "number" || !numberIsInteger(interval) || interval < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "interval must be a non-negative integer");
        }
        const bigint = Boolean(ownOpt(optionsObj, "bigint"));
        const persistent = ownOpt(optionsObj, "persistent") !== false;
        if (typeof timersMod === "undefined" || timersMod === null || typeof timersMod.setInterval !== "function") {
            throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "watchFile requires node:timers");
        }
        for (let i = 0; i < watchFileRegistry.length; i++) {
            const existing = watchFileRegistry[i];
            if (existing.path === resolved && !existing.stopped) {
                if (existing.watcher.listenerCount("change") >= MAX_WATCH_FILE_LISTENERS) {
                    throw makeNodeError(makeError, "EMFILE", "EMFILE: too many watchFile listeners");
                }
                attachStatWatcherListener(existing, callback);
                if (existing.prevRaw === null) {
                    scheduleStatWatcherInitial(existing, callback);
                }
                return existing.watcher;
            }
        }
        if (watchFileRegistry.length >= MAX_WATCH_FILE_PATHS) {
            throw makeNodeError(makeError, "EMFILE", "EMFILE: too many watchFile watchers");
        }
        const watcher = new StatWatcher();
        // Only a genuinely missing file (`ENOENT`/`ENOTDIR`) becomes a
        // zeroed missing-file snapshot. Any other failure — notably a
        // permission denial (`ERR_ACCESS_DENIED` from a revoked or
        // out-of-scope read grant) — propagates instead of being
        // silently converted into fake missing-file stats that keep
        // polling forever.
        const snapshot = () => {
            try {
                return host.fsStatSync(resolved, true);
            } catch (err) {
                const code = err !== null && err !== undefined ? err.code : undefined;
                if (code === "ENOENT" || code === "ENOTDIR") return null;
                throw err;
            }
        };
        const record = {
            __proto__: null,
            path: resolved,
            watcher,
            timer: null,
            active: true,
            stopped: false,
            bigint,
            prevRaw: snapshot(),
            listeners: [],
            snapshot,
        };
        watcher._statRecord = record;
        const comparable = (raw) => raw === null ? "" : arrayJoinIntrinsic([
            ownOpt(raw, "size"), ownOpt(raw, "mode"), ownOpt(raw, "mtimeMs"),
            ownOpt(raw, "ctimeMs"), ownOpt(raw, "ino"), ownOpt(raw, "dev"), ownOpt(raw, "nlink"),
        ], "|");
        record.timer = timersMod.setInterval(() => {
            if (!record.active || record.stopped) return;
            let currRaw;
            try {
                currRaw = snapshot();
            } catch (err) {
                // Denied (or otherwise un-stat-able) mid-watch: stop the
                // watcher outright — cancelling the interval and
                // unregistering it — and surface the error instead of
                // emitting zeroed stats or polling on.
                watcher.stop();
                try { watcher.emit("error", err); } catch {}
                return;
            }
            const changed = comparable(currRaw) !== comparable(record.prevRaw);
            if (changed) {
                const curr = new Stats(currRaw ?? {}, record.bigint);
                const prev = new Stats(record.prevRaw ?? {}, record.bigint);
                record.prevRaw = currRaw;
                try {
                    watcher.emit("change", curr, prev);
                } catch (err) {
                    try { watcher.emit("error", err); } catch {}
                }
            }
        }, Math.max(interval, 1));
        watcher._timer = record.timer;
        if (!persistent && watcher._timer !== null && typeof watcher._timer.unref === "function") {
            watcher._timer.unref();
        }
        bootProtos.arrayPushIntrinsic(watchFileRegistry, record);
        attachStatWatcherListener(record, callback);
        // REV-5 (Node v26.14.0): an existing unchanged file gets NO
        // initial callback; a non-existent file reports one
        // (zeroStat, zeroStat) callback.
        if (record.prevRaw === null) {
            scheduleStatWatcherInitial(record, callback);
        }
        return watcher;
    }

    function attachStatWatcherListener(record, callback) {
        const watcher = record.watcher;
        const wrapped = (curr, prev) => {
            try {
                callback(curr, prev);
            } catch (err) {
                try { watcher.emit("error", err); } catch {}
            }
        };
        record.listeners.push({ __proto__: null, listener: callback, wrapped });
        watcher.on("change", wrapped);
    }

    function scheduleStatWatcherInitial(record, callback) {
        scheduleMicrotask(() => {
            if (!record.active || record.stopped || record.prevRaw !== null) return;
            const watcher = record.watcher;
            const stats = new Stats({}, record.bigint);
            try {
                callback(stats, stats);
            } catch (err) {
                try { watcher.emit("error", err); } catch {}
            }
        });
    }

    function unwatchFileImpl(path, listener) {
        // REV-1: same normalized key as `watchFileImpl`.
        const resolved = pathResolve(toFsPath(path));
        let record = null;
        for (let i = 0; i < watchFileRegistry.length; i++) {
            if (watchFileRegistry[i].path === resolved) { record = watchFileRegistry[i]; break; }
        }
        if (record === null) return;
        const watcher = record.watcher;
        if (listener === undefined) {
            watcher.stop();
            watcher.removeAllListeners();
            return;
        }
        for (let i = record.listeners.length - 1; i >= 0; i--) {
            if (record.listeners[i].listener === listener) {
                watcher.removeListener("change", record.listeners[i].wrapped);
                bootProtos.arraySpliceIntrinsic(record.listeners, i, 1);
            }
        }
        // Also honour listeners attached directly via `watcher.on(...)`.
        watcher.removeListener("change", listener);
        if (watcher.listenerCount("change") === 0) {
            watcher.stop();
        }
    }

    function mkstempSyncImpl(prefix) {
        const base = assertString(prefix, "prefix");
        if (host === null || host === undefined || typeof host.fsMkstempSync !== "function") {
            throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "mkstemp is not available on this host");
        }
        const res = host.fsMkstempSync(base);
        return { path: res.path, fd: res.fd };
    }

    function openAsBlobSyncImpl(path, options) {
        const opts = options && typeof options === "object" ? options : {};
        const bytes = host.fsReadFileSync(toFsPath(path));
        const start = ownOpt(opts, "start") ?? 0;
        const end = ownOpt(opts, "end") ?? bytes.byteLength;
        const slice = uint8ViewSlice(bytes, start, end);
        const type = ownOpt(opts, "type") ?? "";
        return new NativeBlobCtor([slice], { type: assertString(type, "type") });
    }

    // Private local implementations shared by the sync facade methods
    // and the callback APIs, so callbacks never dispatch through the
    // mutable `fsSyncFields`/`fsPromisesMod` objects (SEC-R2-9).
    function readFileSyncImpl(path, options) {
        const opts = parseReadFileOptions(options);
        assertNotAborted(opts.signal);
        const resolved = toFsPath(path);
        const bytes = opts.flag !== undefined && opts.flag !== null && !isNpmFsPath(resolved)
            ? readFileWithFlagSync(resolved, opts.flag, opts.mode)
            : host.fsReadFileSync(resolved);
        return opts.encoding === null ? toBuffer(bytes) : host.bufferEncode(bytes, opts.encoding);
    }

    function writeFileSyncImpl(path, data, options) {
        writeFileWithOptionsSync(toFsPath(path), data, writeOptions(options, false));
    }

    function appendFileSyncImpl(path, data, options) {
        writeFileWithOptionsSync(toFsPath(path), data, writeOptions(options, true));
    }

    function mkdirSyncImpl(path, options) {
        const { recursive, mode } = mkdirOptions(options);
        host.fsMkdirSync(toFsPath(path), recursive, mode);
    }

    function readdirSyncImpl(path, options) {
        const resolved = toFsPath(path);
        const flags = readdirFlags(options);
        const entries = flags.recursive
            ? host.fsReaddirRecursiveSync(resolved)
            : host.fsReaddirSync(resolved);
        return mapReaddirEntries(entries, resolved, flags);
    }

    function accessSyncImpl(path, mode) {
        host.fsAccessSync(toFsPath(path), parseModeArg(mode, fsConstants.F_OK));
    }

    function mkdtempSyncImpl(prefix) {
        return host.fsMkdtempSync(assertString(prefix, "prefix"));
    }

    function rmSyncImpl(path, options) {
        const recursive = Boolean(options && typeof options === "object" && ownOpt(options, "recursive"));
        const force = Boolean(options && typeof options === "object" && ownOpt(options, "force"));
        host.fsRmSync(toFsPath(path), recursive, force);
    }

    function unlinkSyncImpl(path) {
        host.fsUnlinkSync(toFsPath(path));
    }

    function renameSyncImpl(oldPath, newPath) {
        host.fsRenameSync(toFsPath(oldPath), toFsPath(newPath));
    }

    function copyFileSyncImpl(src, dest, mode) {
        const overwrite = (Number(mode ?? 0) & fsConstants.COPYFILE_EXCL) === 0;
        host.fsCopyFileSync(toFsPath(src), toFsPath(dest), overwrite);
    }

    function realpathSyncImpl(path) {
        return host.fsRealpathSync(toFsPath(path));
    }

    function existsSyncImpl(path) {
        // NFS-25: `existsSync` never throws.
        try {
            return host.fsExistsSync(toFsPath(path));
        } catch {
            return false;
        }
    }

    const fsSyncFields = {
        readFileSync(path, options) {
            return readFileSyncImpl(path, options);
        },
        writeFileSync(path, data, options) {
            writeFileSyncImpl(path, data, options);
        },
        appendFileSync(path, data, options) {
            appendFileSyncImpl(path, data, options);
        },
        existsSync(path) {
            return existsSyncImpl(path);
        },
        statSync(path, options) {
            return statSyncImpl(path, options, true);
        },
        lstatSync(path, options) {
            return statSyncImpl(path, options, false);
        },
        readdirSync(path, options) {
            return readdirSyncImpl(path, options);
        },
        utimesSync(path, atime, mtime) {
            host.fsUtimesSync(toFsPath(path), parseTimeLike(atime, "atime"), parseTimeLike(mtime, "mtime"));
        },
        mkdirSync(path, options) {
            mkdirSyncImpl(path, options);
        },
        rmSync(path, options) {
            rmSyncImpl(path, options);
        },
        rmdirSync(path, options) {
            rmdirSyncImpl(path, options);
        },
        unlinkSync(path) {
            unlinkSyncImpl(path);
        },
        renameSync(oldPath, newPath) {
            renameSyncImpl(oldPath, newPath);
        },
        copyFileSync(src, dest, mode = 0) {
            copyFileSyncImpl(src, dest, mode);
        },
        realpathSync(path) {
            return realpathSyncImpl(path);
        },
        mkdtempSync(prefix) {
            return mkdtempSyncImpl(prefix);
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
        readvSync(fd, buffers, position) {
            if (!arrayIsArray(buffers)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffers must be an array of ArrayBufferViews");
            }
            let pos = parsePositionArg(position);
            let total = 0;
            for (let i = 0; i < buffers.length; i++) {
                const view = readViewSlice(buffers[i]);
                if (view === null) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffers must be an array of ArrayBufferViews");
                }
                if (view.byteLength === 0) continue;
                const n = host.fsReadSync(parseFd(fd), view, typeof pos === "bigint" ? bootProtos.NativeNumber(pos) : pos);
                total += n;
                if (typeof pos === "bigint") pos += BigIntCtor(n);
                else if (pos !== null) pos += n;
                if (n < view.byteLength) break;
            }
            return total;
        },
        writevSync(fd, buffers, position) {
            if (!arrayIsArray(buffers)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffers must be an array of strings or ArrayBufferViews");
            }
            let pos = parsePositionArg(position);
            let total = 0;
            for (let i = 0; i < buffers.length; i++) {
                const bytes = fsToBytes(buffers[i], "utf8");
                if (bytes.byteLength === 0) continue;
                const n = host.fsWriteSync(parseFd(fd), bytes, typeof pos === "bigint" ? bootProtos.NativeNumber(pos) : pos);
                if (n === 0) throw makeNodeError(makeError, "EIO", "EIO: input/output error, write");
                total += n;
                if (typeof pos === "bigint") pos += BigIntCtor(n);
                else if (pos !== null) pos += n;
                if (n < bytes.byteLength) break;
            }
            return total;
        },
        closeSync(fd) {
            host.fsCloseSync(parseFd(fd));
        },
        fstatSync(fd, options) {
            const parsed = parseFd(fd);
            return new Stats(host.fsFstatSync(parsed), parseStatOptions(options).bigint);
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
            accessSyncImpl(path, mode);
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
        chownSync(path, uid, gid) {
            host.fsChownSync(toFsPath(path), ownerIdArg(uid, "uid"), ownerIdArg(gid, "gid"));
        },
        lchownSync(path, uid, gid) {
            host.fsLchownSync(toFsPath(path), ownerIdArg(uid, "uid"), ownerIdArg(gid, "gid"));
        },
        fchownSync(fd, uid, gid) {
            host.fsFchownSync(parseFd(fd), ownerIdArg(uid, "uid"), ownerIdArg(gid, "gid"));
        },
        lchmodSync(path, mode) {
            host.fsLchmodSync(toFsPath(path), parseModeArg(mode));
        },
        lutimesSync(path, atime, mtime) {
            host.fsLutimesSync(toFsPath(path), parseTimeLike(atime, "atime"), parseTimeLike(mtime, "mtime"));
        },
        futimesSync(fd, atime, mtime) {
            host.fsFutimesSync(parseFd(fd), parseTimeLike(atime, "atime"), parseTimeLike(mtime, "mtime"));
        },
        fdatasyncSync(fd) {
            host.fsFdatasyncSync(parseFd(fd));
        },
        fchmodSync(fd, mode) {
            host.fsFchmodSync(parseFd(fd), parseModeArg(mode));
        },
        linkSync(existingPath, newPath) {
            host.fsLinkSync(toFsPath(existingPath), toFsPath(newPath));
        },
        statfsSync(path) {
            return new StatFs(host.fsStatfsSync(toFsPath(path)));
        },
        opendirSync(path, options) {
            return opendirSyncImpl(path, options);
        },
        globSync(pattern, options) {
            return globSyncImpl(pattern, options);
        },
        openAsBlobSync(path, options) {
            return openAsBlobSyncImpl(path, options);
        },
        openAsBlob(path, options) {
            return bootPromiseResolve(openAsBlobSyncImpl(path, options));
        },
        mkstempSync(prefix) {
            return mkstempSyncImpl(prefix);
        },
        mkdtempDisposableSync(prefix) {
            const created = host.fsMkdtempSync(assertString(prefix, "prefix"));
            const remove = () => { host.fsRmSync(created, true, true); };
            const disposable = { __proto__: null, path: created, remove };
            objectDefineProperty(disposable, Symbol.dispose, {
                __proto__: null,
                value: () => { remove(); },
                configurable: true,
            });
            return disposable;
        },
        watchFile(path, options, listener) {
            return watchFileImpl(path, options, listener);
        },
        unwatchFile(path, listener) {
            unwatchFileImpl(path, listener);
        },
        Dir,
        StatWatcher,
        Stats,
        StatFs,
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
        cpSyncWithFilter(src, dest, nativeOpts, filter, { __proto__: null, entries: 0, activeDirs: [] }, 0);
    }

    let fsPromisesMod;
    let cpResolvedAsync;
    // Private async implementations assigned inside the promises block;
    // callback APIs dispatch to these locals, never to methods on the
    // mutable `fsPromisesMod` facade (SEC-R2-9).
    let readFileAsyncImpl = null;
    let writeFileAsyncImpl = null;
    let appendFileAsyncImpl = null;
    let statAsyncImpl = null;
    let mkdirAsyncImpl = null;
    let readdirAsyncImpl = null;
    let unlinkAsyncImpl = null;
    let renameAsyncImpl = null;
    let copyFileAsyncImpl = null;
    let realpathAsyncImpl = null;
    let accessAsyncImpl = null;
    let mkdtempAsyncImpl = null;
    let rmAsyncImpl = null;
    let opendirAsyncImpl = null;
    if (hasFsPromises) {
        // NFS-10: an unclosed FileHandle must not leak its descriptor for
        // the isolate's lifetime. The registry callback receives only the
        // held token (never the handle), and closes the fd synchronously
        // through the same routed host boundary used by `closeSync`.
        const fileHandleRegistry = typeof NativeFinalizationRegistry === "function"
            ? new NativeFinalizationRegistry((held) => {
                if (!held.closed) {
                    try { host.fsCloseSync(held.fd); } catch {}
                }
            })
            : null;

        class FileHandle {
            _fd;
            _closed = false;
            _finalizerToken = null;
            constructor(fd) {
                this._fd = fd;
                if (fileHandleRegistry !== null && finalizationRegister !== null) {
                    const held = { __proto__: null, fd, closed: false };
                    this._finalizerToken = held;
                    try {
                        finalizationRegister(fileHandleRegistry, this, held, held);
                    } catch {
                        this._finalizerToken = null;
                    }
                }
            }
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
                const bytesRead = await host.fsReadAsync(
                    this._fd, parsed.slice, hostPositionArg(parsed.position), bigPositionArg(parsed.position),
                );
                return { bytesRead, buffer };
            }
            async write(data, offsetOrPos, lengthOrEnc, position) {
                this._ensureOpen();
                const parsed = parseWriteBufferArgs(data, offsetOrPos, lengthOrEnc, position);
                const bytesWritten = await host.fsWriteAsync(
                    this._fd, parsed.slice, hostPositionArg(parsed.position), bigPositionArg(parsed.position),
                );
                return { bytesWritten, buffer: data };
            }
            async readv(buffers, position) {
                this._ensureOpen();
                if (!arrayIsArray(buffers)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffers must be an array of ArrayBufferViews");
                }
                const parsedPosition = parsePositionArg(position);
                let bytesRead = 0;
                let pos = parsedPosition;
                for (let i = 0; i < buffers.length; i++) {
                    const view = readViewSlice(buffers[i]);
                    if (view === null) {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffers must be an array of ArrayBufferViews");
                    }
                    if (view.byteLength === 0) continue;
                    const n = await host.fsReadAsync(
                        this._fd, view, hostPositionArg(pos), bigPositionArg(pos),
                    );
                    bytesRead += n;
                    if (typeof pos === "bigint") pos += BigIntCtor(n);
                    else if (pos !== null) pos += n;
                    if (n < view.byteLength) break;
                }
                return { bytesRead, buffers };
            }
            async writev(buffers, position, encoding) {
                this._ensureOpen();
                if (!arrayIsArray(buffers)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffers must be an array of strings or ArrayBufferViews");
                }
                const parsedPosition = parsePositionArg(position);
                let bytesWritten = 0;
                let pos = parsedPosition;
                for (let i = 0; i < buffers.length; i++) {
                    const bytes = fsToBytes(buffers[i], normalizeEncoding(encoding ?? "utf8"));
                    if (bytes.byteLength === 0) continue;
                    const n = await host.fsWriteAsync(
                        this._fd, bytes, hostPositionArg(pos), bigPositionArg(pos),
                    );
                    if (n === 0) {
                        throw makeNodeError(makeError, "EIO", "EIO: input/output error, write");
                    }
                    bytesWritten += n;
                    if (typeof pos === "bigint") pos += BigIntCtor(n);
                    else if (pos !== null) pos += n;
                    if (n < bytes.byteLength) break;
                }
                return { bytesWritten, buffers };
            }
            async readFile(options) {
                this._ensureOpen();
                const enc = readEncodingOption(options);
                // NFS-07: size the result once from `fstat` and read into
                // successive subarrays instead of copying every chunk
                // twice. Files that grow past the snapshot (or lack a
                // usable size, e.g. pipes) fall back to chunked reads for
                // the remainder, and a shrinking file is truncated to the
                // bytes actually read.
                const rawStat = await host.fsFstatAsync(this._fd);
                const size = ownOpt(rawStat, "size") ?? 0;
                let out = null;
                let parts = null;
                let total = 0;
                if (ownOpt(rawStat, "isFile") && size <= MAX_FS_READ_BYTES) {
                    out = new makeUint8Array(size);
                    let pos = 0;
                    while (pos < size) {
                        const n = await host.fsReadAsync(this._fd, typedArraySubarray(out, pos), null);
                        if (n === 0) break;
                        pos += n;
                    }
                    total = pos;
                    if (pos === size) {
                        // Probe for growth past the fstat snapshot.
                        const probe = new makeUint8Array(1);
                        const extra = await host.fsReadAsync(this._fd, probe, null);
                        if (extra > 0) {
                            parts = [out, uint8ViewSlice(probe, 0, extra)];
                            total = size + extra;
                            const chunkBuf = new makeUint8Array(65536);
                            while (true) {
                                const n = await host.fsReadAsync(this._fd, chunkBuf, null);
                                if (n === 0) break;
                                if (total + n > MAX_FS_READ_BYTES) {
                                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `File size exceeds maximum read limit (${MAX_FS_READ_BYTES} bytes)`);
                                }
                                parts.push(uint8ViewSlice(chunkBuf, 0, n));
                                total += n;
                            }
                        }
                    }
                } else {
                    parts = [];
                    const chunkBuf = new makeUint8Array(65536);
                    while (true) {
                        const n = await host.fsReadAsync(this._fd, chunkBuf, null);
                        if (n === 0) break;
                        if (total + n > MAX_FS_READ_BYTES) {
                            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `File size exceeds maximum read limit (${MAX_FS_READ_BYTES} bytes)`);
                        }
                        parts.push(uint8ViewSlice(chunkBuf, 0, n));
                        total += n;
                    }
                }
                let bytes;
                if (parts === null) {
                    bytes = total === out.length ? out : typedArraySubarray(out, 0, total);
                } else {
                    bytes = new makeUint8Array(total);
                    let pos = 0;
                    for (let i = 0; i < parts.length; i++) {
                        typedArraySet(bytes, parts[i], pos);
                        pos += parts[i].length;
                    }
                }
                return enc === null ? toBuffer(bytes) : host.bufferEncode(bytes, enc);
            }
            async writeFile(data, options) {
                this._ensureOpen();
                const opts = writeOptions(options, false);
                assertNotAborted(opts.signal);
                const bytes = fsToBytes(data, opts.encoding);
                let offset = 0;
                while (offset < bytes.length) {
                    const n = await host.fsWriteAsync(this._fd, typedArraySubarray(bytes, offset), null);
                    if (n === 0) {
                        // NFS-15: a zero-byte write with data remaining is
                        // an I/O error, never silent success.
                        throw makeNodeError(makeError, "EIO", "EIO: input/output error, write");
                    }
                    offset += n;
                }
            }
            async appendFile(data, options) {
                await this.writeFile(data, options);
            }
            async stat(options) {
                this._ensureOpen();
                return new Stats(await host.fsFstatAsync(this._fd), parseStatOptions(options).bigint);
            }
            async chown(uid, gid) {
                this._ensureOpen();
                if (typeof host.fsFchownAsync !== "function") {
                    throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "fchown is not available on this platform");
                }
                await host.fsFchownAsync(this._fd, ownerIdArg(uid, "uid"), ownerIdArg(gid, "gid"));
            }
            async utimes(atime, mtime) {
                this._ensureOpen();
                if (typeof host.fsFutimesAsync !== "function") {
                    throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "futimes is not available on this platform");
                }
                await host.fsFutimesAsync(this._fd, parseTimeLike(atime, "atime"), parseTimeLike(mtime, "mtime"));
            }
            createReadStream(options) {
                this._ensureOpen();
                const Ctor = getReadStreamCtor();
                const base = typeof options === "string" ? { encoding: options } : (options ?? {});
                return new Ctor(null, { ...base, fd: this._fd, autoClose: false });
            }
            createWriteStream(options) {
                this._ensureOpen();
                const Ctor = getWriteStreamCtor();
                const base = typeof options === "string" ? { encoding: options } : (options ?? {});
                return new Ctor(null, { ...base, fd: this._fd, autoClose: false });
            }
            readableWebStream(options) {
                this._ensureOpen();
                const handle = this;
                const opts = options && typeof options === "object" ? options : {};
                const encoding = ownOpt(opts, "encoding") ?? null;
                const limit = ownOpt(opts, "highWaterMark") ?? 65536;
                const buffer = new makeUint8Array(limit);
                let position = ownOpt(opts, "start") ?? null;
                const end = ownOpt(opts, "end") ?? Infinity;
                return new ReadableStream({
                    async pull(controller) {
                        if (position !== null && position > end) {
                            controller.close();
                            return;
                        }
                        const { bytesRead } = await handle.read(buffer, 0, buffer.length, position);
                        if (bytesRead === 0) {
                            controller.close();
                            return;
                        }
                        if (position !== null) position += bytesRead;
                        const chunk = uint8ViewSlice(buffer, 0, bytesRead);
                        if (encoding === null) controller.enqueue(chunk);
                        else controller.enqueue(host.bufferEncode(chunk, normalizeEncoding(encoding)));
                    },
                    cancel() {},
                });
            }
            readLines(options) {
                this._ensureOpen();
                const handle = this;
                const buffer = new makeUint8Array(16384);
                let position = 0;
                let rest = "";
                let done = false;
                if (NativeTextDecoderCtor === null && typeof TextDecoder === "function") {
                    NativeTextDecoderCtor = TextDecoder;
                }
                const decoder = NativeTextDecoderCtor !== null ? new NativeTextDecoderCtor() : null;
                return {
                    [Symbol.asyncIterator]() { return this; },
                    async next() {
                        while (!done) {
                            const newline = stringIndexOf(rest, "\n");
                            if (newline >= 0) {
                                let line = stringSlice(rest, 0, newline);
                                if (stringEndsWith(line, "\r")) line = stringSlice(line, 0, -1);
                                rest = stringSlice(rest, newline + 1);
                                return { value: line, done: false };
                            }
                            const { bytesRead } = await handle.read(buffer, 0, buffer.length, position);
                            if (bytesRead === 0) {
                                done = true;
                                if (rest.length > 0) {
                                    const line = rest;
                                    rest = "";
                                    return { value: line, done: false };
                                }
                                return { value: undefined, done: true };
                            }
                            position += bytesRead;
                            const chunk = uint8ViewSlice(buffer, 0, bytesRead);
                            rest += decoder !== null
                                ? decoder.decode(chunk, { stream: true })
                                : host.bufferEncode(chunk, "utf8");
                        }
                        return { value: undefined, done: true };
                    },
                    async return() {
                        done = true;
                        return { value: undefined, done: true };
                    },
                };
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
                // Unregister synchronously BEFORE the async close so no
                // post-close finalizer race can double-close (SEC-L14).
                const token = this._finalizerToken;
                this._finalizerToken = null;
                if (fileHandleRegistry !== null && token !== null
                    && typeof finalizationUnregister === "function") {
                    token.closed = true;
                    try {
                        finalizationUnregister(fileHandleRegistry, token);
                    } catch {}
                }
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
            let probe = pathResolve(p);
            const tail = [];
            while (true) {
                if ((await lstatMaybeAsync(probe)) !== null) {
                    let resolved = await host.fsRealpathAsync(probe);
                    for (let i = tail.length - 1; i >= 0; i--) {
                        resolved = pathJoin(resolved, tail[i]);
                    }
                    return resolved;
                }
                const parent = pathDirname(probe);
                if (parent === probe) return probe;
                tail.push(pathBasename(probe));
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

        async function applyCpTimestampsAsync(srcMeta, dest, isSymlink) {
            const atime = (ownOpt(srcMeta, "atimeMs") ?? 0) / 1000;
            const mtime = (ownOpt(srcMeta, "mtimeMs") ?? 0) / 1000;
            if (isSymlink) {
                if (typeof host.fsLutimesAsync === "function") await host.fsLutimesAsync(dest, atime, mtime);
            } else {
                await host.fsUtimesAsync(dest, atime, mtime);
            }
        }

        async function cpAsyncWithFilter(src, dest, nativeOpts, filter, state, depth) {
            validateCpStep(state, depth);
            // NFS-35: the async walk applies the same boolean contract as
            // the synchronous walk instead of coercing truthiness.
            const shouldCopy = await filter(src, dest);
            if (typeof shouldCopy !== "boolean") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_RETURN_VALUE", "filter must return a boolean for asynchronous copy");
            }
            if (!shouldCopy) return;
            const st = await checkCpPreflightAsync(src, dest, nativeOpts);
            if (st.isDirectory) {
                let canonDir = null;
                if (nativeOpts.dereference) {
                    canonDir = await host.fsRealpathAsync(src);
                    if (cpActiveHas(state, canonDir)) {
                        throw makeNodeError(makeError, "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY", "cp detected a directory symlink cycle");
                    }
                    cpActiveAdd(state, canonDir);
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
                        await cpAsyncWithFilter(pathJoin(src, name), pathJoin(dest, name), nativeOpts, filter, state, depth + 1);
                    }
                    if (nativeOpts.preserveTimestamps) await applyCpDirTimestampsAsync(st, dest);
                } finally {
                    if (canonDir !== null) cpActiveRemove(state, canonDir);
                }
                return;
            }
            if (st.isSymbolicLink && !nativeOpts.dereference) {
                const target = cpSymlinkTarget(await host.fsReadlinkAsync(src), src, nativeOpts);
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
                if (nativeOpts.preserveTimestamps) await applyCpTimestampsAsync(st, dest, true);
                return;
            }
            assertCpCopyableType(st);
            const destMeta = await lstatMaybeAsync(dest);
            if (!nativeOpts.force && destMeta !== null) {
                if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", "destination already exists");
                return;
            }
            if (!nativeOpts.dereference && osMeta.platform !== "win32" && fsConstants.O_NOFOLLOW !== undefined) {
                if (destMeta !== null && destMeta.isSymbolicLink) await host.fsUnlinkAsync(dest);
                const srcFd = await host.fsOpenAsync(src, fsConstants.O_RDONLY | fsConstants.O_NOFOLLOW, 0);
                try {
                    if (!(await host.fsFstatAsync(srcFd)).isFile) {
                        throw makeNodeError(makeError, "EINVAL", "cp source changed during copy");
                    }
                    const dstFlags = fsConstants.O_WRONLY | fsConstants.O_CREAT
                        | (nativeOpts.force ? fsConstants.O_TRUNC : fsConstants.O_EXCL)
                        | fsConstants.O_NOFOLLOW;
                    const dstFd = await host.fsOpenAsync(dest, dstFlags, 0o666);
                    try {
                        const buf = new makeUint8Array(65536);
                        while (true) {
                            const n = await host.fsReadAsync(srcFd, buf, null);
                            if (n === 0) break;
                            let off = 0;
                            while (off < n) {
                                const w = await host.fsWriteAsync(dstFd, uint8ViewSlice(buf, off, n), null);
                                if (w === 0) throw makeNodeError(makeError, "EIO", "EIO: input/output error, write");
                                off += w;
                            }
                        }
                        if (nativeOpts.preserveTimestamps) {
                            const atime = (ownOpt(st, "atimeMs") ?? 0) / 1000;
                            const mtime = (ownOpt(st, "mtimeMs") ?? 0) / 1000;
                            await host.fsFutimesAsync(dstFd, atime, mtime);
                        }
                    } finally {
                        try { await host.fsCloseAsync(dstFd); } catch {}
                    }
                } finally {
                    try { await host.fsCloseAsync(srcFd); } catch {}
                }
                return;
            }
            await host.fsCopyFileAsync(src, dest, nativeOpts.force);
            if (nativeOpts.preserveTimestamps) await applyCpTimestampsAsync(st, dest, false);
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
                const persistentRaw = ownOpt(options, "persistent");
                if (persistentRaw !== undefined) persistent = Boolean(persistentRaw);
                const recursiveRaw = ownOpt(options, "recursive");
                if (recursiveRaw !== undefined) recursive = Boolean(recursiveRaw);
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
                await cpAsyncWithFilter(src, dest, nativeOpts, filter, { __proto__: null, entries: 0, activeDirs: [] }, 0);
            }
        };

        // NFS-14: bound concurrent `promises.readFile` staging. Reads
        // beyond the lane limit queue instead of each allocating up to
        // the 2 GiB cap simultaneously; the slot transfers to the next
        // waiter so the active count never exceeds the limit.
        let readFileActive = 0;
        const readFileWaiters = [];
        const MAX_CONCURRENT_READ_FILES = 16;
        async function acquireReadFileSlot() {
            if (readFileActive < MAX_CONCURRENT_READ_FILES) {
                readFileActive++;
                return;
            }
            await new bootProtos.NativePromise((resolve) => { bootProtos.arrayPushIntrinsic(readFileWaiters, resolve); });
            // Slot was transferred by the releaser; count stays the same.
        }
        function releaseReadFileSlot() {
            const next = bootProtos.arrayShiftIntrinsic(readFileWaiters);
            if (next) next();
            else readFileActive--;
        }

        async function readFileWithFlagAsync(resolved, flag, mode, signal) {
            // SEC-M4: catch aborts that fired while queued in
            // `acquireReadFileSlot()` before opening anything.
            assertNotAborted(signal);
            const openPromise = host.fsOpenAsync(resolved, parseOpenFlagsArg(flag), mode);
            // If the signal aborts while the open is still in flight,
            // `raceAbort` rejects immediately but the native open still
            // completes; close that late fd instead of leaking it.
            let abortFired = false;
            const onAbort = () => { abortFired = true; };
            const hasSignal = signal !== null && signal !== undefined
                && typeof signal.addEventListener === "function";
            if (hasSignal) {
                try { signal.addEventListener("abort", onAbort, { once: true }); } catch {}
            }
            bootPromiseThen(openPromise, (lateFd) => {
                if (hasSignal && typeof signal.removeEventListener === "function") {
                    try { signal.removeEventListener("abort", onAbort); } catch {}
                }
                if (abortFired || (hasSignal && signal.aborted)) {
                    try {
                        bootPromiseThen(host.fsCloseAsync(lateFd), undefined, () => {});
                    } catch {}
                }
            }, () => {
                if (hasSignal && typeof signal.removeEventListener === "function") {
                    try { signal.removeEventListener("abort", onAbort); } catch {}
                }
            });
            const fd = await raceAbort(signal, openPromise);
            try {
                const chunks = [];
                let total = 0;
                const chunkBuf = new makeUint8Array(65536);
                while (true) {
                    assertNotAborted(signal);
                    const n = await raceAbort(signal, host.fsReadAsync(fd, chunkBuf, null));
                    if (n === 0) break;
                    if (total + n > MAX_FS_READ_BYTES) {
                        throw makeNodeError(makeRangeError, "ERR_FS_FILE_TOO_LARGE", `File size exceeds maximum read limit (${MAX_FS_READ_BYTES} bytes)`);
                    }
                    chunks.push(uint8ViewSlice(chunkBuf, 0, n));
                    total += n;
                }
                const out = new makeUint8Array(total);
                let pos = 0;
                for (let i = 0; i < chunks.length; i++) {
                    typedArraySet(out, chunks[i], pos);
                    pos += chunks[i].length;
                }
                return out;
            } finally {
                try { await host.fsCloseAsync(fd); } catch {}
            }
        }

        async function writeFileWithOptionsAsync(resolved, data, opts) {
            assertNotAborted(opts.signal);
            if (!opts.writable) {
                const fd = await host.fsOpenAsync(resolved, parseOpenFlagsArg(opts.flag), opts.mode);
                try { await host.fsCloseAsync(fd); } catch {}
                throw makeNodeError(makeError, "EBADF", "EBADF: bad file descriptor, write");
            }
            await raceAbort(opts.signal, host.fsWriteFileAsync(
                resolved,
                fsToBytes(data, opts.encoding),
                opts.append,
                opts.mode,
                { __proto__: null, create: opts.create, createNew: opts.createNew, truncate: opts.truncate, openFlags: opts.openFlags ?? 0 },
            ));
        }

        readFileAsyncImpl = async function readFileAsyncImpl(path, options) {
            const opts = parseReadFileOptions(options);
            assertNotAborted(opts.signal);
            const filename = toFsPath(path);
            await acquireReadFileSlot();
            try {
                let bytes;
                if (opts.flag !== undefined && opts.flag !== null && !isNpmFsPath(filename)) {
                    bytes = await readFileWithFlagAsync(filename, opts.flag, opts.mode, opts.signal);
                } else if (isNpmFsPath(filename)) {
                    bytes = (await raceAbort(opts.signal, host.fsNpmReadAsync(filename))).bytes;
                } else {
                    bytes = await raceAbort(opts.signal, host.fsReadFileAsync(filename));
                }
                return opts.encoding === null ? toBuffer(bytes) : host.bufferEncode(bytes, opts.encoding);
            } finally {
                releaseReadFileSlot();
            }
        };
        writeFileAsyncImpl = async function writeFileAsyncImpl(path, data, options) {
            await writeFileWithOptionsAsync(toFsPath(path), data, writeOptions(options, false));
        };
        appendFileAsyncImpl = async function appendFileAsyncImpl(path, data, options) {
            await writeFileWithOptionsAsync(toFsPath(path), data, writeOptions(options, true));
        };
        statAsyncImpl = async function statAsyncImpl(path, options, follow) {
            const parsed = parseStatOptions(options);
            try {
                return new Stats(await host.fsStatAsync(toFsPath(path), follow), parsed.bigint);
            } catch (err) {
                if (!parsed.throwIfNoEntry && isNoEntryError(err)) return undefined;
                throw err;
            }
        };
        mkdirAsyncImpl = async function mkdirAsyncImpl(path, options) {
            const { recursive, mode } = mkdirOptions(options);
            await host.fsMkdirAsync(toFsPath(path), recursive, mode);
        };
        readdirAsyncImpl = async function readdirAsyncImpl(path, options) {
            const resolved = toFsPath(path);
            const flags = readdirFlags(options);
            const entries = flags.recursive
                ? await host.fsReaddirRecursiveAsync(resolved)
                : await host.fsReaddirAsync(resolved);
            return shieldFsResult(mapReaddirEntries(entries, resolved, flags));
        };
        unlinkAsyncImpl = async function unlinkAsyncImpl(path) {
            await host.fsUnlinkAsync(toFsPath(path));
        };
        renameAsyncImpl = async function renameAsyncImpl(oldPath, newPath) {
            await host.fsRenameAsync(toFsPath(oldPath), toFsPath(newPath));
        };
        copyFileAsyncImpl = async function copyFileAsyncImpl(src, dest, mode) {
            const overwrite = (Number(mode ?? 0) & fsConstants.COPYFILE_EXCL) === 0;
            await host.fsCopyFileAsync(toFsPath(src), toFsPath(dest), overwrite);
        };
        realpathAsyncImpl = async function realpathAsyncImpl(path) {
            return await host.fsRealpathAsync(toFsPath(path));
        };
        accessAsyncImpl = async function accessAsyncImpl(path, mode) {
            await host.fsAccessAsync(toFsPath(path), parseModeArg(mode, fsConstants.F_OK));
        };
        mkdtempAsyncImpl = async function mkdtempAsyncImpl(prefix) {
            return await host.fsMkdtempAsync(assertString(prefix, "prefix"));
        };
        rmAsyncImpl = async function rmAsyncImpl(path, options) {
            const recursive = Boolean(options && typeof options === "object" && ownOpt(options, "recursive"));
            const force = Boolean(options && typeof options === "object" && ownOpt(options, "force"));
            await host.fsRmAsync(toFsPath(path), recursive, force);
        };
        opendirAsyncImpl = async function opendirAsyncImpl(path, options) {
            const resolved = toFsPath(path);
            const encoding = dirEncodingOption(options);
            return new Dir(resolved, await host.fsReaddirAsync(resolved), encoding);
        };

        // NFS-29: `fs.promises` stays extensible like Node's (mocking and
        // instrumentation libraries replace methods on it); only the
        // module namespace shape is fixed by the export lists.
        fsPromisesMod = {
            async readFile(path, options) {
                return readFileAsyncImpl(path, options);
            },
            async writeFile(path, data, options) {
                return writeFileAsyncImpl(path, data, options);
            },
            async appendFile(path, data, options) {
                return appendFileAsyncImpl(path, data, options);
            },
            async stat(path, options) {
                return statAsyncImpl(path, options, true);
            },
            async lstat(path, options) {
                return statAsyncImpl(path, options, false);
            },
            async readdir(path, options) {
                return readdirAsyncImpl(path, options);
            },
            async utimes(path, atime, mtime) {
                await host.fsUtimesAsync(
                    toFsPath(path),
                    parseTimeLike(atime, "atime"),
                    parseTimeLike(mtime, "mtime"),
                );
            },
            async mkdir(path, options) {
                return mkdirAsyncImpl(path, options);
            },
            async rm(path, options) {
                return rmAsyncImpl(path, options);
            },
            async rmdir(path, options) {
                await rmdirAsyncImpl(path, options);
            },
            async unlink(path) {
                return unlinkAsyncImpl(path);
            },
            async rename(oldPath, newPath) {
                return renameAsyncImpl(oldPath, newPath);
            },
            async copyFile(src, dest, mode = 0) {
                return copyFileAsyncImpl(src, dest, mode);
            },
            async realpath(path) {
                return realpathAsyncImpl(path);
            },
            async mkdtemp(prefix) {
                return mkdtempAsyncImpl(prefix);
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
                return accessAsyncImpl(path, mode);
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
            async chown(path, uid, gid) {
                await host.fsChownAsync(toFsPath(path), ownerIdArg(uid, "uid"), ownerIdArg(gid, "gid"));
            },
            async lchown(path, uid, gid) {
                await host.fsLchownAsync(toFsPath(path), ownerIdArg(uid, "uid"), ownerIdArg(gid, "gid"));
            },
            async lchmod(path, mode) {
                await host.fsLchmodAsync(toFsPath(path), parseModeArg(mode));
            },
            async lutimes(path, atime, mtime) {
                await host.fsLutimesAsync(
                    toFsPath(path),
                    parseTimeLike(atime, "atime"),
                    parseTimeLike(mtime, "mtime"),
                );
            },
            async link(existingPath, newPath) {
                await host.fsLinkAsync(toFsPath(existingPath), toFsPath(newPath));
            },
            async statfs(path) {
                return new StatFs(await host.fsStatfsAsync(toFsPath(path)));
            },
            async opendir(path, options) {
                return opendirAsyncImpl(path, options);
            },
            glob(pattern, options) {
                // Lazy async iterator: no validation and no FS I/O at
                // call time; both are deferred into `next()` (REV-R2-6).
                return makeGlobAsyncIterator(pattern, options);
            },
            async mkdtempDisposable(prefix) {
                const created = await host.fsMkdtempAsync(assertString(prefix, "prefix"));
                const remove = async () => { await host.fsRmAsync(created, true, true); };
                const disposable = { __proto__: null, path: created, remove };
                objectDefineProperty(disposable, Symbol.asyncDispose, {
                    __proto__: null,
                    value: () => remove(),
                    configurable: true,
                });
                return disposable;
            },
            async mkstemp(prefix) {
                const base = assertString(prefix, "prefix");
                if (host !== null && host !== undefined && typeof host.fsMkstempAsync === "function") {
                    const res = await host.fsMkstempAsync(base);
                    // SEC-L5: own `then: undefined` so promise
                    // resolution never consults a polluted
                    // `Object.prototype.then`.
                    return shieldFsResult({ path: res.path, handle: new FileHandle(res.fd) });
                }
                const res = mkstempSyncImpl(base);
                return shieldFsResult({ path: res.path, handle: new FileHandle(res.fd) });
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

                // NFS-12: keep the abort listener so `closeWatcher` can
                // detach it; `{ once: true }` alone leaks the closure on
                // long-lived signals when the watch closes normally.
                let abortListener = null;
                const closeWatcher = () => {
                    if (closed) return;
                    closed = true;
                    if (abortListener !== null && opts.signal
                        && typeof opts.signal.removeEventListener === "function") {
                        try { opts.signal.removeEventListener("abort", abortListener); } catch {}
                        abortListener = null;
                    }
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
                    abortListener = () => {
                        const err = opts.signal.reason !== undefined
                            ? opts.signal.reason
                            : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                        settle(err, null);
                        closeWatcher();
                    };
                    opts.signal.addEventListener("abort", abortListener, { once: true });
                }

                return {
                    next() {
                        if (queue.length > 0) {
                            const entry = queue.shift();
                            return entry.err ? bootPromiseReject(entry.err) : bootPromiseResolve(entry.item);
                        }
                        if (closed) return bootPromiseResolve({ value: undefined, done: true });
                        return new bootProtos.NativePromise((resolve, reject) => waiters.push({ resolve, reject }));
                    },
                    return() {
                        closeWatcher();
                        return bootPromiseResolve({ value: undefined, done: true });
                    },
                    [Symbol.asyncIterator]() { return this; },
                };
            },
            constants: fsConstants,
        };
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
                        // NFS-11: match ReadStream/Node — a supplied `fd`
                        // is closed on stream close when `autoClose` holds.
                        _ownsFd: fd === null || autoClose,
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
                        this._openPromise = bootPromiseResolve(this._fd);
                        scheduleMicrotask(() => {
                            if (!this._closed && !this.destroyed) {
                                this.emit("open", this._fd);
                                this.emit("ready");
                            }
                        });
                    }
                }
                _write(chunk, encoding, callback) {
                    const bytes = fsToBytes(chunk, encoding);
                    this._openPromise
                        .then(async (fd) => {
                            if (fd === null || this._closed || this.destroyed) {
                                callback(this._openError || null);
                                return;
                            }
                            let off = 0;
                            while (off < bytes.length) {
                                const n = await host.fsWriteAsync(fd, typedArraySubarray(bytes, off), this._pos);
                                if (n === 0) {
                                    // NFS-15: never silently drop the rest
                                    // of the chunk after a partial write.
                                    callback(makeNodeError(makeError, "EIO", "EIO: input/output error, write"));
                                    return;
                                }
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

        // NFS-13: a dropped FSWatcher must release its native watcher slot
        // instead of leaking it until the 64-watcher cap turns the leak
        // into EMFILE for unrelated code.
        const fsWatcherRegistry = typeof NativeFinalizationRegistry === "function"
            ? new NativeFinalizationRegistry((held) => {
                if (!held.closed) {
                    // GC of a dropped watcher also drops its abort
                    // listener from the (possibly long-lived) signal.
                    if (held.signal !== null && held.signal !== undefined
                        && held.abortListener !== null && held.abortListener !== undefined
                        && typeof held.signal.removeEventListener === "function") {
                        try { held.signal.removeEventListener("abort", held.abortListener); } catch {}
                    }
                    try { host.fsWatchClose(held.id); } catch {}
                }
            })
            : null;

        // Top-level helpers for `FSWatcher` callbacks: neither captures
        // the constructor's lexical `this` parameter — the watcher is
        // reached only through the weak reference (SEC-R2-6).
        function makeFsWatcherOnEvent(weakSelf, stateBox, opts) {
            return function onFsWatcherEvent(eventType, changedFile, err) {
                const self = weakSelf !== null ? weakRefDeref(weakSelf) : stateBox.fallbackSelf;
                if (self === undefined || self === null) {
                    if (stateBox.watcherId !== null && stateBox.watcherId !== undefined) {
                        try { host.fsWatchClose(stateBox.watcherId); } catch {}
                    }
                    return;
                }
                if (self._closed) return;
                if (err) {
                    // Terminal error: full close cleanup first.
                    self._closed = true;
                    const failedId = self._watcherId;
                    self._watcherId = null;
                    if (self._abortListener !== null && opts.signal
                        && typeof opts.signal.removeEventListener === "function") {
                        try { opts.signal.removeEventListener("abort", self._abortListener); } catch {}
                        self._abortListener = null;
                    }
                    if (self._finalizerToken !== null && self._finalizerToken !== undefined) {
                        self._finalizerToken.closed = true;
                        if (fsWatcherRegistry !== null && typeof finalizationUnregister === "function") {
                            try { finalizationUnregister(fsWatcherRegistry, self._finalizerToken); } catch {}
                        }
                        self._finalizerToken = null;
                    }
                    if (failedId !== null && failedId !== undefined) {
                        try { host.fsWatchClose(failedId); } catch {}
                    }
                    self.emit("error", err);
                    return;
                }
                let formatted = changedFile ?? null;
                if (formatted !== null && opts.encoding !== "utf8") {
                    const bytes = host.bufferDecode(formatted, "utf8");
                    formatted = opts.encoding === "buffer"
                        ? toBuffer(bytes)
                        : host.bufferEncode(bytes, opts.encoding);
                }
                self.emit("change", eventType, formatted);
            };
        }

        function makeFsWatcherAbortListener(weakSelf, stateBox, opts) {
            return function onFsWatcherAbort() {
                let self;
                if (weakSelf !== null) {
                    self = weakRefDeref(weakSelf);
                } else {
                    self = stateBox.fallbackSelf;
                }
                if (self === undefined || self === null) return;
                const err = opts.signal.reason !== undefined
                    ? opts.signal.reason
                    : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                // SEC-L6: close first so an unhandled "error" emit
                // throw cannot skip releasing the native watcher.
                self.close();
                self.emit("error", err);
            };
        }

        function getFsWatcherCtor() {
            if (FsWatcherCtor !== null) return FsWatcherCtor;
            FsWatcherCtor = class FSWatcher extends EventEmitter {
                constructor(filename, options, listener) {
                    super();
                    const opts = parseWatchOptions(options);
                    this._closed = false;
                    this._watcherId = null;
                    this._abortListener = null;
                    this._finalizerToken = null;
                    this._watchOptions = opts;
                    if (typeof listener === "function") {
                        this.on("change", listener);
                    }
                    if (opts.signal && opts.signal.aborted) {
                        const selfRef = this;
                        scheduleMicrotask(() => {
                            const err = opts.signal.reason !== undefined
                                ? opts.signal.reason
                                : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                            selfRef.emit("error", err);
                            selfRef.close();
                        });
                        return;
                    }
                    // Hold only a weak reference from the native callback:
                    // a dropped watcher must stay GC-reclaimable so the
                    // finalizer releases its native slot (SEC-M11).
                    const weakSelf = NativeWeakRef !== undefined && weakRefDeref !== null
                        ? new NativeWeakRef(this)
                        : null;
                    const stateBox = {
                        __proto__: null,
                        watcherId: null,
                        fallbackSelf: weakSelf === null ? this : null,
                    };
                    const onEvent = makeFsWatcherOnEvent(weakSelf, stateBox, opts);
                    const watcherIdLocal = host.fsWatch(
                        toFsPath(filename),
                        { persistent: opts.persistent, recursive: opts.recursive },
                        onEvent,
                    );
                    stateBox.watcherId = watcherIdLocal;
                    this._watcherId = watcherIdLocal;
                    let held = null;
                    if (fsWatcherRegistry !== null && finalizationRegister !== null && this._watcherId !== null) {
                        held = {
                            __proto__: null,
                            id: this._watcherId,
                            closed: false,
                            signal: opts.signal ?? null,
                            abortListener: null,
                        };
                        this._finalizerToken = held;
                        try {
                            finalizationRegister(fsWatcherRegistry, this, held, held);
                        } catch {
                            this._finalizerToken = null;
                            held = null;
                        }
                    }
                    if (opts.signal && typeof opts.signal.addEventListener === "function") {
                        const abortListener = makeFsWatcherAbortListener(weakSelf, stateBox, opts);
                        this._abortListener = abortListener;
                        if (held !== null) held.abortListener = abortListener;
                        try {
                            opts.signal.addEventListener("abort", abortListener, { once: true });
                        } catch (err) {
                            // No native watcher slot may leak when the
                            // signal refuses the listener registration.
                            this._abortListener = null;
                            this._watcherId = null;
                            stateBox.watcherId = null;
                            if (held !== null) {
                                held.abortListener = null;
                                held.closed = true;
                                this._finalizerToken = null;
                                if (typeof finalizationUnregister === "function") {
                                    try { finalizationUnregister(fsWatcherRegistry, held); } catch {}
                                }
                            }
                            try { host.fsWatchClose(watcherIdLocal); } catch {}
                            throw err;
                        }
                    }
                }
                close() {
                    if (this._closed) return;
                    this._closed = true;
                    const opts = this._watchOptions;
                    if (this._abortListener !== null && opts && opts.signal
                        && typeof opts.signal.removeEventListener === "function") {
                        try { opts.signal.removeEventListener("abort", this._abortListener); } catch {}
                        this._abortListener = null;
                    }
                    if (this._watcherId !== null) {
                        host.fsWatchClose(this._watcherId);
                        this._watcherId = null;
                    }
                    if (fsWatcherRegistry !== null && this._finalizerToken !== null
                        && typeof finalizationUnregister === "function") {
                        this._finalizerToken.closed = true;
                        try { finalizationUnregister(fsWatcherRegistry, this._finalizerToken); } catch {}
                        this._finalizerToken = null;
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
        // NFS-23: attach the lazily-created constructors to the facade so
        // `fs.ReadStream`/`instanceof` checks work like Node.
        fsSyncFields.ReadStream = getReadStreamCtor();
        fsSyncFields.FileReadStream = fsSyncFields.ReadStream;
        fsSyncFields.WriteStream = getWriteStreamCtor();
        fsSyncFields.FileWriteStream = fsSyncFields.WriteStream;
        fsSyncFields.FSWatcher = getFsWatcherCtor();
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
            bootPromiseThen(promise, onReady, onError);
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
            () => readFileSyncImpl(resolved, shifted.middle),
            () => readFileAsyncImpl(resolved, shifted.middle),
        );
    };
    fsSyncFields.writeFile = function writeFile(path, data, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => writeFileSyncImpl(resolved, data, shifted.middle),
            () => writeFileAsyncImpl(resolved, data, shifted.middle),
        );
    };
    fsSyncFields.appendFile = function appendFile(path, data, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => appendFileSyncImpl(resolved, data, shifted.middle),
            () => appendFileAsyncImpl(resolved, data, shifted.middle),
        );
    };
    fsSyncFields.stat = function stat(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => statSyncImpl(resolved, shifted.middle, true),
            () => statAsyncImpl(resolved, shifted.middle, true),
        );
    };
    fsSyncFields.lstat = function lstat(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => statSyncImpl(resolved, shifted.middle, false),
            () => statAsyncImpl(resolved, shifted.middle, false),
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
            () => mkdirSyncImpl(resolved, shifted.middle),
            () => mkdirAsyncImpl(resolved, shifted.middle),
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
        const custom = (...args) => new bootProtos.NativePromise((resolve, reject) => {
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
        const statOptions = parseStatOptions(shifted.middle);
        dispatchFsResult(shifted.callback, () => host.fsFstatSync(fd), () => host.fsFstatAsync(fd), (raw) => new Stats(raw, statOptions.bigint));
    };
    fsSyncFields.fsync = function fsync(fd, callback) {
        requireFsCallback(callback);
        fd = callbackFd(fd);
        dispatchFsResult(callback, () => host.fsFsyncSync(fd), () => host.fsFsyncAsync(fd));
    };
    fsSyncFields.fdatasync = function fdatasync(fd, callback) {
        requireFsCallback(callback);
        fd = callbackFd(fd);
        dispatchFsResult(
            callback,
            () => host.fsFdatasyncSync(fd),
            () => (typeof host.fsFdatasyncAsync === "function" ? host.fsFdatasyncAsync(fd) : host.fsFsyncAsync(fd)),
        );
    };
    fsSyncFields.fchmod = function fchmod(fd, mode, callback) {
        requireFsCallback(callback);
        fd = callbackFd(fd);
        const parsedMode = parseModeArg(mode);
        dispatchFsResult(callback, () => host.fsFchmodSync(fd, parsedMode), () => host.fsFchmodAsync(fd, parsedMode));
    };
    fsSyncFields.fchown = function fchown(fd, uid, gid, callback) {
        requireFsCallback(callback);
        fd = callbackFd(fd);
        const parsedUid = ownerIdArg(uid, "uid");
        const parsedGid = ownerIdArg(gid, "gid");
        dispatchFsResult(
            callback,
            () => host.fsFchownSync(fd, parsedUid, parsedGid),
            () => host.fsFchownAsync(fd, parsedUid, parsedGid),
        );
    };
    fsSyncFields.futimes = function futimes(fd, atime, mtime, callback) {
        requireFsCallback(callback);
        fd = callbackFd(fd);
        const atimeSec = parseTimeLike(atime, "atime");
        const mtimeSec = parseTimeLike(mtime, "mtime");
        dispatchFsResult(
            callback,
            () => host.fsFutimesSync(fd, atimeSec, mtimeSec),
            () => host.fsFutimesAsync(fd, atimeSec, mtimeSec),
        );
    };
    fsSyncFields.chown = function chown(path, uid, gid, callback) {
        const resolved = resolveCallbackPath(callback, path);
        const parsedUid = ownerIdArg(uid, "uid");
        const parsedGid = ownerIdArg(gid, "gid");
        dispatchFsResult(
            callback,
            () => host.fsChownSync(resolved, parsedUid, parsedGid),
            () => host.fsChownAsync(resolved, parsedUid, parsedGid),
        );
    };
    fsSyncFields.lchown = function lchown(path, uid, gid, callback) {
        const resolved = resolveCallbackPath(callback, path);
        const parsedUid = ownerIdArg(uid, "uid");
        const parsedGid = ownerIdArg(gid, "gid");
        dispatchFsResult(
            callback,
            () => host.fsLchownSync(resolved, parsedUid, parsedGid),
            () => host.fsLchownAsync(resolved, parsedUid, parsedGid),
        );
    };
    fsSyncFields.lchmod = function lchmod(path, mode, callback) {
        const resolved = resolveCallbackPath(callback, path);
        const parsedMode = parseModeArg(mode);
        dispatchFsResult(
            callback,
            () => host.fsLchmodSync(resolved, parsedMode),
            () => host.fsLchmodAsync(resolved, parsedMode),
        );
    };
    fsSyncFields.lutimes = function lutimes(path, atime, mtime, callback) {
        requireFsCallback(callback);
        const atimeSec = parseTimeLike(atime, "atime");
        const mtimeSec = parseTimeLike(mtime, "mtime");
        const resolved = toFsPath(path);
        dispatchFsResult(
            callback,
            () => host.fsLutimesSync(resolved, atimeSec, mtimeSec),
            () => host.fsLutimesAsync(resolved, atimeSec, mtimeSec),
        );
    };
    fsSyncFields.link = function link(existingPath, newPath, callback) {
        requireFsCallback(callback);
        const resolvedExisting = toFsPath(existingPath);
        const resolvedNew = toFsPath(newPath);
        dispatchFsResult(
            callback,
            () => host.fsLinkSync(resolvedExisting, resolvedNew),
            () => host.fsLinkAsync(resolvedExisting, resolvedNew),
        );
    };
    fsSyncFields.statfs = function statfs(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        requireFsCallback(shifted.callback);
        const resolved = toFsPath(path);
        dispatchFsResult(
            shifted.callback,
            () => host.fsStatfsSync(resolved),
            () => host.fsStatfsAsync(resolved),
            (raw) => new StatFs(raw),
        );
    };
    fsSyncFields.opendir = function opendir(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => opendirSyncImpl(resolved, shifted.middle),
            () => opendirAsyncImpl(resolved, shifted.middle),
        );
    };
    fsSyncFields.glob = function glob(pattern, options, callback) {
        const shifted = shiftOptional(options, callback);
        requireFsCallback(shifted.callback);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => globSyncImpl(pattern, shifted.middle),
            () => globAsyncCollectImpl(pattern, shifted.middle),
        );
    };
    fsSyncFields.exists = function exists(path, callback) {
        requireFsCallback(callback);
        scheduleFsCallback(() => {
            let value;
            try {
                value = existsSyncImpl(path);
            } catch {
                value = false;
            }
            callback(null, value);
        });
    };
    fsSyncFields.readv = function readv(fd, buffers, position, callback) {
        fd = callbackFd(fd);
        const shifted = shiftOptional(position, callback);
        requireFsCallback(shifted.callback);
        const parsedPosition = parsePositionArg(shifted.middle);
        dispatchFsOperation(
            () => {
                let total = 0;
                let pos = parsedPosition;
                for (let i = 0; i < buffers.length; i++) {
                    const view = callbackView(buffers[i]);
                    if (view.byteLength === 0) continue;
                    const n = host.fsReadSync(fd, view, typeof pos === "bigint" ? bootProtos.NativeNumber(pos) : pos);
                    total += n;
                    if (typeof pos === "bigint") pos += BigIntCtor(n);
                    else if (pos !== null) pos += n;
                    if (n < view.byteLength) break;
                }
                return total;
            },
            async () => {
                let total = 0;
                let pos = parsedPosition;
                for (let i = 0; i < buffers.length; i++) {
                    const view = callbackView(buffers[i]);
                    if (view.byteLength === 0) continue;
                    const n = await host.fsReadAsync(fd, view, hostPositionArg(pos), bigPositionArg(pos));
                    total += n;
                    if (typeof pos === "bigint") pos += BigIntCtor(n);
                    else if (pos !== null) pos += n;
                    if (n < view.byteLength) break;
                }
                return total;
            },
            (total) => shifted.callback(null, total, buffers),
            (err) => shifted.callback(err, 0, buffers),
        );
    };
    fsSyncFields.writev = function writev(fd, buffers, position, callback) {
        fd = callbackFd(fd);
        const shifted = shiftOptional(position, callback);
        requireFsCallback(shifted.callback);
        const parsedPosition = parsePositionArg(shifted.middle);
        const encode = (buf) => fsToBytes(buf, "utf8");
        dispatchFsOperation(
            () => {
                let total = 0;
                let pos = parsedPosition;
                for (let i = 0; i < buffers.length; i++) {
                    const bytes = encode(buffers[i]);
                    if (bytes.byteLength === 0) continue;
                    const n = host.fsWriteSync(fd, bytes, typeof pos === "bigint" ? bootProtos.NativeNumber(pos) : pos);
                    total += n;
                    if (typeof pos === "bigint") pos += BigIntCtor(n);
                    else if (pos !== null) pos += n;
                    if (n < bytes.byteLength) break;
                }
                return total;
            },
            async () => {
                let total = 0;
                let pos = parsedPosition;
                for (let i = 0; i < buffers.length; i++) {
                    const bytes = encode(buffers[i]);
                    if (bytes.byteLength === 0) continue;
                    const n = await host.fsWriteAsync(fd, bytes, hostPositionArg(pos), bigPositionArg(pos));
                    total += n;
                    if (typeof pos === "bigint") pos += BigIntCtor(n);
                    else if (pos !== null) pos += n;
                    if (n < bytes.byteLength) break;
                }
                return total;
            },
            (total) => shifted.callback(null, total, buffers),
            (err) => shifted.callback(err, 0, buffers),
        );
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
            () => readdirSyncImpl(resolved, shifted.middle),
            () => readdirAsyncImpl(resolved, shifted.middle),
        );
    };
    fsSyncFields.access = function access(path, mode, callback) {
        const shifted = shiftOptional(mode, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => accessSyncImpl(resolved, shifted.middle),
            () => accessAsyncImpl(resolved, shifted.middle),
        );
    };
    fsSyncFields.mkdtemp = function mkdtemp(prefix, options, callback) {
        const shifted = shiftOptional(options, callback);
        requireFsCallback(shifted.callback);
        const resolved = assertString(prefix, "prefix");
        dispatchFsCallback(
            shifted.callback,
            true,
            () => mkdtempSyncImpl(resolved),
            () => mkdtempAsyncImpl(resolved),
        );
    };
    fsSyncFields.rm = function rm(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => rmSyncImpl(resolved, shifted.middle),
            () => rmAsyncImpl(resolved, shifted.middle),
        );
    };
    fsSyncFields.rmdir = function rmdir(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => rmdirSyncImpl(resolved, shifted.middle),
            () => rmdirAsyncImpl(resolved, shifted.middle),
        );
    };
    fsSyncFields.mkstemp = function mkstemp(prefix, callback) {
        requireFsCallback(callback);
        scheduleFsCallback(() => {
            let res;
            try {
                res = mkstempSyncImpl(assertString(prefix, "prefix"));
            } catch (err) {
                callback(err);
                return;
            }
            callback(null, res);
        });
    };
    fsSyncFields.unlink = function unlink(path, callback) {
        const resolved = resolveCallbackPath(callback, path);
        dispatchFsCallback(
            callback,
            false,
            () => unlinkSyncImpl(resolved),
            () => unlinkAsyncImpl(resolved),
        );
    };
    fsSyncFields.rename = function rename(oldPath, newPath, callback) {
        requireFsCallback(callback);
        const resolvedOld = toFsPath(oldPath);
        const resolvedNew = toFsPath(newPath);
        dispatchFsCallback(
            callback,
            false,
            () => renameSyncImpl(resolvedOld, resolvedNew),
            () => renameAsyncImpl(resolvedOld, resolvedNew),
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
            () => copyFileSyncImpl(resolvedSrc, resolvedDest, shifted.middle ?? 0),
            () => copyFileAsyncImpl(resolvedSrc, resolvedDest, shifted.middle ?? 0),
        );
    };
    fsSyncFields.realpath = function realpath(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => realpathSyncImpl(resolved),
            () => realpathAsyncImpl(resolved),
        );
    };
    // Node exposes the synchronous implementations as `.native` on both
    // entry points (`jest-resolve`/`graceful-fs` probe them). Installed with
    // `defineDataProp` so a polluted `Function.prototype` setter named
    // `native` cannot intercept the write.
    defineDataProp(fsSyncFields.realpathSync, "native", fsSyncFields.realpathSync);
    defineDataProp(fsSyncFields.realpath, "native", fsSyncFields.realpath);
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
    })({ __proto__: null, ...host });
