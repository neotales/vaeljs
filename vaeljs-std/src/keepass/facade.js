// The `vael:keepass` built-in module factory. Evaluated inside `vael.js` for
// V8 and spliced into the QuickJS registry object with the same host call
// surface. The host validates every argument again; this facade only checks
// arity and turns the host's JSON envelope into a throw or a value.
function createVaelKeepass(deps) {
    "use strict";

    const call = deps.call;
    const save = deps.save;
    const saveSync = deps.saveSync;
    const saveFile = deps.saveFile;
    const saveFileSync = deps.saveFileSync;
    const open = deps.open;
    const openFile = deps.openFile;
    const revealAttachment = deps.revealAttachment;
    const makeError = Error;
    const makeTypeError = TypeError;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const parseJson = JSON.parse;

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
     * Error thrown by `vael:keepass` operations.
     */
    class KeePassError extends makeError {
        constructor(code, message, limit, reason) {
            super(message);
            defineOwn(this, "name", "KeePassError", false, true);
            defineOwn(this, "code", code, true, false);
            if (limit !== undefined) defineOwn(this, "limit", limit, true, false);
            if (reason !== undefined) defineOwn(this, "reason", reason, true, false);
        }
    }
    freeze(KeePassError.prototype);
    freeze(KeePassError);

    function throwOutcome(parsed) {
        if (parsed.name === "TypeError") throw new makeTypeError(parsed.message);
        throw new KeePassError(
            parsed.code,
            parsed.message,
            parsed.limit,
            parsed.reason,
        );
    }

    function decode(outcome) {
        const parsed = typeof outcome === "string" ? parseJson(outcome) : outcome;
        if (!parsed.ok) throwOutcome(parsed);
        return parsed.value;
    }

    function invoke(handle, method, args) {
        return decode(call(handle, method, args));
    }

    function invokeHandle(handle, method, args) {
        if (handle === 0) {
            throw new KeePassError("VAEL_KEEPASS_CLOSED", "KDBX database is closed");
        }
        return invoke(handle, method, args);
    }

    function arity(actual, min, max, name) {
        if (actual < min || actual > max) {
            throw new makeTypeError(
                max === min
                    ? `${name} takes exactly ${min} argument(s)`
                    : `${name} takes ${min} to ${max} arguments`,
            );
        }
    }

    const HANDLE = Symbol("vael.keepass.handle");

    /**
     * A KeePass database handle. Not constructable from JavaScript.
     */
    class Database {
        constructor(token, handle) {
            if (token !== HANDLE) {
                throw new makeTypeError("Database is not constructable");
            }
            defineOwn(this, HANDLE, handle, false, true);
        }

        get closed() {
            return this[HANDLE] === 0;
        }

        close() {
            if (this[HANDLE] === 0) return;
            try {
                invokeHandle(this[HANDLE], "close", []);
            } finally {
                this[HANDLE] = 0;
            }
        }

        toString() {
            return `KeePassDatabase { closed: ${this.closed}, name: ${JSON.stringify(this.#name())}, entries: ${this.#entryCount()} }`;
        }

        toJSON() {
            return { closed: this.closed, name: this.#name(), entries: this.#entryCount() };
        }

        #name() {
            if (this.closed) return "";
            try {
                return invoke(this[HANDLE], "meta", []).name;
            } catch {
                return "";
            }
        }

        #entryCount() {
            if (this.closed) return 0;
            try {
                return invoke(this[HANDLE], "entryCount", []);
            } catch {
                return 0;
            }
        }

        meta() {
            arity(arguments.length, 0, 0, "meta");
            return invokeHandle(this[HANDLE], "meta", []);
        }

        save(credentials, options) {
            arity(arguments.length, 1, 2, "save");
            return save(this[HANDLE], credentials, options).then(decode);
        }

        saveSync(credentials, options) {
            arity(arguments.length, 1, 2, "saveSync");
            return decode(saveSync(this[HANDLE], credentials, options));
        }

        saveFile(path, credentials, options) {
            arity(arguments.length, 2, 3, "saveFile");
            return saveFile(this[HANDLE], path, credentials, options).then(decode);
        }

        saveFileSync(path, credentials, options) {
            arity(arguments.length, 2, 3, "saveFileSync");
            return decode(saveFileSync(this[HANDLE], path, credentials, options));
        }

        rootGroup() {
            arity(arguments.length, 0, 0, "rootGroup");
            return invokeHandle(this[HANDLE], "rootGroup", []);
        }

        findEntryByPath(path, query) {
            arity(arguments.length, 1, 2, "findEntryByPath");
            return invokeHandle(this[HANDLE], "findEntryByPath", [path, query]);
        }

        findGroupByPath(path, query) {
            arity(arguments.length, 1, 2, "findGroupByPath");
            return invokeHandle(this[HANDLE], "findGroupByPath", [path, query]);
        }

        findByUuid(uuid) {
            arity(arguments.length, 1, 1, "findByUuid");
            return invokeHandle(this[HANDLE], "findByUuid", [uuid]);
        }

        listEntries(options) {
            arity(arguments.length, 0, 1, "listEntries");
            return invokeHandle(this[HANDLE], "listEntries", [options]);
        }

        listGroups(options) {
            arity(arguments.length, 0, 1, "listGroups");
            return invokeHandle(this[HANDLE], "listGroups", [options]);
        }

        search(query, options) {
            arity(arguments.length, 1, 2, "search");
            return invokeHandle(this[HANDLE], "search", [query, options]);
        }

        createGroup(parentUuid, input) {
            arity(arguments.length, 2, 2, "createGroup");
            return invokeHandle(this[HANDLE], "createGroup", [parentUuid, input]);
        }

        renameGroup(uuid, name) {
            arity(arguments.length, 2, 2, "renameGroup");
            return invokeHandle(this[HANDLE], "renameGroup", [uuid, name]);
        }

        createEntry(groupUuid, input) {
            arity(arguments.length, 2, 2, "createEntry");
            return invokeHandle(this[HANDLE], "createEntry", [groupUuid, input]);
        }

        updateEntry(uuid, patch) {
            arity(arguments.length, 2, 2, "updateEntry");
            return invokeHandle(this[HANDLE], "updateEntry", [uuid, patch]);
        }

        setField(uuid, field) {
            arity(arguments.length, 2, 2, "setField");
            return invokeHandle(this[HANDLE], "setField", [uuid, field]);
        }

        removeField(uuid, key) {
            arity(arguments.length, 2, 2, "removeField");
            return invokeHandle(this[HANDLE], "removeField", [uuid, key]);
        }

        setAttachment(uuid, name, data, options) {
            arity(arguments.length, 3, 4, "setAttachment");
            return invokeHandle(this[HANDLE], "setAttachment", [uuid, name, data, options]);
        }

        removeAttachment(uuid, name) {
            arity(arguments.length, 2, 2, "removeAttachment");
            return invokeHandle(this[HANDLE], "removeAttachment", [uuid, name]);
        }

        revealPassword(uuid) {
            arity(arguments.length, 1, 1, "revealPassword");
            return invokeHandle(this[HANDLE], "revealPassword", [uuid]);
        }

        revealField(uuid, key) {
            arity(arguments.length, 2, 2, "revealField");
            return invokeHandle(this[HANDLE], "revealField", [uuid, key]);
        }

        revealAttachment(uuid, name) {
            arity(arguments.length, 2, 2, "revealAttachment");
            return decode(revealAttachment(this[HANDLE], uuid, name));
        }

        history(uuid) {
            arity(arguments.length, 1, 1, "history");
            return invokeHandle(this[HANDLE], "history", [uuid]);
        }

        restoreHistory(uuid, index) {
            arity(arguments.length, 2, 2, "restoreHistory");
            return invokeHandle(this[HANDLE], "restoreHistory", [uuid, index]);
        }

        totp(uuid, timestamp) {
            arity(arguments.length, 1, 2, "totp");
            return invokeHandle(this[HANDLE], "totp", [uuid, timestamp]);
        }

        setOtp(uuid, uri) {
            arity(arguments.length, 2, 2, "setOtp");
            return invokeHandle(this[HANDLE], "setOtp", [uuid, uri]);
        }

        setOtpParams(uuid, params) {
            arity(arguments.length, 2, 2, "setOtpParams");
            return invokeHandle(this[HANDLE], "setOtpParams", [uuid, params]);
        }

        clearOtp(uuid) {
            arity(arguments.length, 1, 1, "clearOtp");
            return invokeHandle(this[HANDLE], "clearOtp", [uuid]);
        }

        move(uuid, newParentUuid) {
            arity(arguments.length, 2, 2, "move");
            return invokeHandle(this[HANDLE], "move", [uuid, newParentUuid]);
        }

        deleteEntry(uuid, options) {
            arity(arguments.length, 1, 2, "deleteEntry");
            return invokeHandle(this[HANDLE], "deleteEntry", [uuid, options]);
        }

        deleteGroup(uuid, options) {
            arity(arguments.length, 1, 2, "deleteGroup");
            return invokeHandle(this[HANDLE], "deleteGroup", [uuid, options]);
        }

        emptyRecycleBin() {
            arity(arguments.length, 0, 0, "emptyRecycleBin");
            return invokeHandle(this[HANDLE], "emptyRecycleBin", []);
        }

        merge(other, strategy) {
            arity(arguments.length, 2, 2, "merge");
            if (!(other instanceof Database)) {
                throw new makeTypeError("merge requires a Database");
            }
            return invokeHandle(this[HANDLE], "merge", [other[HANDLE], strategy]);
        }
    }
    defineOwn(Database.prototype, Symbol.toStringTag, "KeePassDatabase", false, false);
    freeze(Database.prototype);
    freeze(Database);

    function create(options) {
        arity(arguments.length, 0, 1, "create");
        const handle = invoke(0, "create", [options]);
        return new Database(HANDLE, handle);
    }

    function openBytes(bytes, credentials, options) {
        arity(arguments.length, 2, 3, "open");
        return open(bytes, credentials, options).then(
            (outcome) => new Database(HANDLE, decode(outcome)),
        );
    }

    function openBytesSync(bytes, credentials, options) {
        arity(arguments.length, 2, 3, "openSync");
        return new Database(HANDLE, decode(call(0, "open", [bytes, credentials, options])));
    }

    function openFilePath(path, credentials, options) {
        arity(arguments.length, 2, 3, "openFile");
        return openFile(path, credentials, options).then(
            (outcome) => new Database(HANDLE, decode(outcome)),
        );
    }

    function openFilePathSync(path, credentials, options) {
        arity(arguments.length, 2, 3, "openFileSync");
        return new Database(HANDLE, decode(call(0, "openFile", [path, credentials, options])));
    }

    function parseOtpUri(uri) {
        arity(arguments.length, 1, 1, "parseOtpUri");
        return invoke(0, "parseOtpUri", [uri]);
    }

    function totpCode(params, timestamp) {
        arity(arguments.length, 1, 2, "totp");
        return invoke(0, "totp", [params, timestamp]);
    }

    function hotpCode(params) {
        arity(arguments.length, 1, 1, "hotp");
        return invoke(0, "hotp", [params]);
    }

    function verifyTotpCode(code, params, timestamp, window) {
        arity(arguments.length, 2, 4, "verifyTotp");
        return invoke(0, "verifyTotp", [code, params, timestamp, window]);
    }

    function verifyHotpCode(code, params, lookahead) {
        arity(arguments.length, 2, 3, "verifyHotp");
        return invoke(0, "verifyHotp", [code, params, lookahead]);
    }

    return freeze({
        KeePassError,
        create,
        open: openBytes,
        openSync: openBytesSync,
        openFile: openFilePath,
        openFileSync: openFilePathSync,
        parseOtpUri,
        totp: totpCode,
        hotp: hotpCode,
        verifyTotp: verifyTotpCode,
        verifyHotp: verifyHotpCode,
        Database,
    });
}
