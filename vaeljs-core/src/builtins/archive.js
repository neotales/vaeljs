// The `vael:archive` built-in module factory, evaluated inside `vael.js` only
// when the `vael-archive` Cargo feature is enabled.
// codeql[js/useless-expression]
(function createVaelArchive(deps) {
    "use strict";

    const ops = deps.ops;
    const opDetectFormat = ops.op_vael_archive_detect_format;
    const opPackBytesSync = ops.op_vael_archive_pack_bytes_sync;
    const opUnpackBytesSync = ops.op_vael_archive_unpack_bytes_sync;
    const opListSync = ops.op_vael_archive_list_sync;
    const opList = ops.op_vael_archive_list;
    const opReadEntrySync = ops.op_vael_archive_read_entry_sync;
    const opReadEntry = ops.op_vael_archive_read_entry;
    const opExtractSync = ops.op_vael_archive_extract_sync;
    const opExtract = ops.op_vael_archive_extract;
    const opCreateSync = ops.op_vael_archive_create_sync;
    const opCreate = ops.op_vael_archive_create;

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    /**
     * Error thrown by `vael:archive` operations for invalid formats, malformed
     * archives, traversal/symlink violations, unsupported entry types,
     * duplicate entries, resource limits, compression bombs, missing entries,
     * existing destinations, or I/O failures.
     */
    class ArchiveError extends makeError {
        constructor(code, message) {
            super(message);
            defineOwn(this, "name", "ArchiveError", false, true);
            defineOwn(this, "code", code, true, false);
        }
    }
    freeze(ArchiveError.prototype);
    freeze(ArchiveError);

    function throwArchive(outcome) {
        if (outcome.name === "TypeError") {
            throw new makeTypeError(outcome.message);
        }
        if (outcome.name === "RangeError") {
            throw new makeRangeError(outcome.message);
        }
        throw new ArchiveError(outcome.code, outcome.message);
    }

    function unwrapArchive(outcome) {
        if (!outcome.ok) throwArchive(outcome);
        return outcome.value;
    }

    function detectFormat(pathOrBytes) {
        if (arguments.length !== 1) {
            throw new makeTypeError("detectFormat takes exactly one argument");
        }
        return unwrapArchive(opDetectFormat(pathOrBytes));
    }

    function packBytesSync(entries, options) {
        if (arguments.length !== 2) {
            throw new makeTypeError("packBytesSync takes exactly two arguments");
        }
        return unwrapArchive(opPackBytesSync(entries, options));
    }

    function unpackBytesSync(archiveBytes, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("unpackBytesSync takes one or two arguments");
        }
        return unwrapArchive(opUnpackBytesSync(archiveBytes, options));
    }

    function listSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("listSync takes one or two arguments");
        }
        return unwrapArchive(opListSync(path, options));
    }

    async function list(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("list takes one or two arguments");
        }
        return unwrapArchive(await opList(path, options));
    }

    function readEntrySync(path, entryPath, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("readEntrySync takes two or three arguments");
        }
        return unwrapArchive(opReadEntrySync(path, entryPath, options));
    }

    async function readEntry(path, entryPath, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("readEntry takes two or three arguments");
        }
        return unwrapArchive(await opReadEntry(path, entryPath, options));
    }

    function extractSync(archivePath, destDir, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("extractSync takes two or three arguments");
        }
        return unwrapArchive(opExtractSync(archivePath, destDir, options));
    }

    async function extract(archivePath, destDir, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("extract takes two or three arguments");
        }
        return unwrapArchive(await opExtract(archivePath, destDir, options));
    }

    function createSync(destPath, sources, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("createSync takes two or three arguments");
        }
        return unwrapArchive(opCreateSync(destPath, sources, options));
    }

    async function create(destPath, sources, options) {
        if (arguments.length < 2 || arguments.length > 3) {
            throw new makeTypeError("create takes two or three arguments");
        }
        return unwrapArchive(await opCreate(destPath, sources, options));
    }

    return freeze({
        ArchiveError,
        create,
        createSync,
        detectFormat,
        extract,
        extractSync,
        list,
        listSync,
        packBytesSync,
        readEntry,
        readEntrySync,
        unpackBytesSync,
    });
})
