// codeql[js/useless-expression]
(function createVaelArchive(host) {
    "use strict";

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeString = String;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const objectCreate = Object.create;
    const callBind = Function.prototype.call.bind(Function.prototype.bind);
    const fnCallBind = (fn) => callBind(Function.prototype.call, fn);
    const hasOwn = fnCallBind(Object.prototype.hasOwnProperty);

    const hostDetectFormat = host.detectFormat;
    const hostPackBytesSync = host.packBytesSync;
    const hostUnpackBytesSync = host.unpackBytesSync;
    const hostListSync = host.listSync;
    const hostList = host.list;
    const hostReadEntrySync = host.readEntrySync;
    const hostReadEntry = host.readEntry;
    const hostExtractSync = host.extractSync;
    const hostExtract = host.extract;
    const hostCreateSync = host.createSync;
    const hostCreate = host.create;

    function defineOwn(target, key, value, enumerable = true, writable = true) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = true;
        defineProperty(target, key, desc);
    }

    class ArchiveError extends makeError {
        constructor(code = "VAEL_ARCHIVE_IO", message = "") {
            super(message === undefined ? "" : makeString(message));
            defineOwn(this, "name", "ArchiveError", false, true);
            defineOwn(
                this,
                "code",
                code === undefined ? "VAEL_ARCHIVE_IO" : makeString(code),
                true,
                false,
            );
        }
    }
    freeze(ArchiveError.prototype);
    freeze(ArchiveError);

    function unwrapResult(res) {
        if (!res || !hasOwn(res, "ok") || !res.ok) {
            const code = res && hasOwn(res, "code") ? res.code : "VAEL_ARCHIVE_IO";
            const message = res && hasOwn(res, "message") ? res.message : "";
            throw new ArchiveError(code, message);
        }
        return res.value;
    }

    function detectFormat(pathOrBytes) {
        if (arguments.length !== 1) {
            throw new makeTypeError("detectFormat takes exactly one argument");
        }
        return hostDetectFormat(pathOrBytes);
    }

    function packBytesSync(entries, options) {
        if (arguments.length !== 2) {
            throw new makeTypeError("packBytesSync takes exactly two arguments");
        }
        return unwrapResult(hostPackBytesSync(entries, options));
    }

    function unpackBytesSync(bytes, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("unpackBytesSync takes one or two arguments");
        }
        return unwrapResult(hostUnpackBytesSync(bytes, options));
    }

    function listSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("listSync takes one or two arguments");
        }
        return unwrapResult(hostListSync(path, options));
    }

    async function list(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("list takes one or two arguments");
        }
        return unwrapResult(await hostList(path, options));
    }

    function readEntrySync(path, entryPath, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("readEntrySync takes two or three arguments");
        }
        return unwrapResult(hostReadEntrySync(path, entryPath, options));
    }

    async function readEntry(path, entryPath, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("readEntry takes two or three arguments");
        }
        return unwrapResult(await hostReadEntry(path, entryPath, options));
    }

    function extractSync(archivePath, destDir, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("extractSync takes two or three arguments");
        }
        return unwrapResult(hostExtractSync(archivePath, destDir, options));
    }

    async function extract(archivePath, destDir, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("extract takes two or three arguments");
        }
        return unwrapResult(await hostExtract(archivePath, destDir, options));
    }

    function createSync(destPath, sources, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("createSync takes two or three arguments");
        }
        return unwrapResult(hostCreateSync(destPath, sources, options));
    }

    async function create(destPath, sources, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("create takes two or three arguments");
        }
        return unwrapResult(await hostCreate(destPath, sources, options));
    }

    const mod = objectCreate(null);
    defineOwn(mod, "ArchiveError", ArchiveError, true, false);
    defineOwn(mod, "create", create, true, false);
    defineOwn(mod, "createSync", createSync, true, false);
    defineOwn(mod, "detectFormat", detectFormat, true, false);
    defineOwn(mod, "extract", extract, true, false);
    defineOwn(mod, "extractSync", extractSync, true, false);
    defineOwn(mod, "list", list, true, false);
    defineOwn(mod, "listSync", listSync, true, false);
    defineOwn(mod, "packBytesSync", packBytesSync, true, false);
    defineOwn(mod, "readEntry", readEntry, true, false);
    defineOwn(mod, "readEntrySync", readEntrySync, true, false);
    defineOwn(mod, "unpackBytesSync", unpackBytesSync, true, false);
    return freeze(mod);
});
