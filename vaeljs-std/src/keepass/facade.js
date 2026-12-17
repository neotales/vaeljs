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
    const makeError = typeof deps.makeError === "function" ? deps.makeError : Error;
    const makeTypeError = typeof deps.makeTypeError === "function" ? deps.makeTypeError : TypeError;
    const FinalizationRegistryCtor =
        typeof deps.FinalizationRegistry === "function" ? deps.FinalizationRegistry : undefined;
    const symbolDispose = typeof deps.symbolDispose === "symbol" ? deps.symbolDispose : undefined;
    // Prefer bootstrap-captured intrinsics so a later mutation of
    // `Function.prototype` or `FinalizationRegistry.prototype` cannot hijack
    // cleanup. Fall back only when an older host bag omitted them.
    const functionCall =
        typeof deps.functionCall === "function" ? deps.functionCall : Function.prototype.call;
    const registryRegister =
        typeof deps.registryRegister === "function"
            ? deps.registryRegister
            : FinalizationRegistryCtor
              ? functionCall.bind(FinalizationRegistryCtor.prototype.register)
              : null;
    const registryUnregister =
        typeof deps.registryUnregister === "function"
            ? deps.registryUnregister
            : FinalizationRegistryCtor
              ? functionCall.bind(FinalizationRegistryCtor.prototype.unregister)
              : null;
    const freeze = typeof deps.objectFreeze === "function" ? deps.objectFreeze : Object.freeze;
    const defineProperty =
        typeof deps.objectDefineProperty === "function"
            ? deps.objectDefineProperty
            : Object.defineProperty;
    const objectCreate =
        typeof deps.objectCreate === "function" ? deps.objectCreate : Object.create;
    const makeWeakMap = typeof deps.WeakMap === "function" ? deps.WeakMap : WeakMap;
    const weakMapGet =
        typeof deps.weakMapGet === "function"
            ? deps.weakMapGet
            : Function.prototype.call.bind(makeWeakMap.prototype.get);
    const weakMapSet =
        typeof deps.weakMapSet === "function"
            ? deps.weakMapSet
            : Function.prototype.call.bind(makeWeakMap.prototype.set);
    const weakMapDelete =
        typeof deps.weakMapDelete === "function"
            ? deps.weakMapDelete
            : Function.prototype.call.bind(makeWeakMap.prototype.delete);
    const PromiseCtor = typeof deps.Promise === "function" ? deps.Promise : Promise;
    const promiseThen =
        typeof deps.promiseThen === "function"
            ? deps.promiseThen
            : Function.prototype.call.bind(PromiseCtor.prototype.then);
    const toStringTag =
        typeof deps.symbolToStringTag === "symbol" ? deps.symbolToStringTag : Symbol.toStringTag;
    const parseJson = typeof deps.jsonParse === "function" ? deps.jsonParse : JSON.parse;
    const stringifyJson =
        typeof deps.jsonStringify === "function" ? deps.jsonStringify : JSON.stringify;

    function defineOwn(target, key, value, enumerable, writable, configurable = true) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = configurable;
        defineProperty(target, key, desc);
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

    const kConstruct = objectCreate(null);
    const knownDatabases = new makeWeakMap();
    const vaultIds = new makeWeakMap();
    const databaseRegistry = FinalizationRegistryCtor
        ? new FinalizationRegistryCtor((id) => {
              try {
                  call(id, "close", []);
              } catch {
                  // The isolate may already be tearing the handle table down.
              }
          })
        : null;

    function track(database) {
        if (databaseRegistry && registryRegister) {
            const id = weakMapGet(vaultIds, database);
            if (id) {
                try {
                    registryRegister(databaseRegistry, database, id, database);
                } catch (error) {
                    try {
                        call(id, "close", []);
                    } catch {
                        // The native handle must not survive a failed registration.
                    }
                    throw error;
                }
            }
        }
        return database;
    }

    function requireHandle(receiver) {
        if (
            receiver === null ||
            typeof receiver !== "object" ||
            weakMapGet(knownDatabases, receiver) !== true
        ) {
            throw new makeTypeError("invalid KeePass database handle");
        }
        const handle = weakMapGet(vaultIds, receiver);
        return handle === undefined ? 0 : handle;
    }

    /**
     * A KeePass database handle. Not constructable from JavaScript.
     */
    class Database {
        constructor(token, handle) {
            if (token !== kConstruct) {
                throw new makeTypeError("Database is not constructable");
            }
            weakMapSet(knownDatabases, this, true);
            weakMapSet(vaultIds, this, handle);
        }

        get closed() {
            return requireHandle(this) === 0;
        }

        close() {
            const id = requireHandle(this);
            if (id === 0) return;
            const outcome = call(id, "close", []);
            const parsed = typeof outcome === "string" ? parseJson(outcome) : outcome;
            weakMapDelete(vaultIds, this);
            if (databaseRegistry && registryUnregister) registryUnregister(databaseRegistry, this);
            if (!parsed.ok) throwOutcome(parsed);
        }

        toString() {
            const id = requireHandle(this);
            return `KeePassDatabase { closed: ${id === 0}, name: ${stringifyJson(this.#name(id))}, entries: ${this.#entryCount(id)} }`;
        }

        toJSON() {
            const id = requireHandle(this);
            return { closed: id === 0, name: this.#name(id), entries: this.#entryCount(id) };
        }

        #name(id) {
            if (id === 0) return "";
            try {
                return invoke(id, "meta", []).name;
            } catch {
                return "";
            }
        }

        #entryCount(id) {
            if (id === 0) return 0;
            try {
                return invoke(id, "entryCount", []);
            } catch {
                return 0;
            }
        }

        meta() {
            arity(arguments.length, 0, 0, "meta");
            return invokeHandle(requireHandle(this), "meta", []);
        }

        save(credentials, options) {
            arity(arguments.length, 1, 2, "save");
            return wrapPromise(save(requireHandle(this), credentials, options), (outcome) => {
                const bytes = decode(outcome);
                // Prevent Promise resolution (Get(bytes, "then")) from walking up to Object.prototype.then.
                defineOwn(bytes, "then", undefined, false, false, false);
                return bytes;
            });
        }

        saveSync(credentials, options) {
            arity(arguments.length, 1, 2, "saveSync");
            return decode(saveSync(requireHandle(this), credentials, options));
        }

        saveFile(path, credentials, options) {
            arity(arguments.length, 2, 3, "saveFile");
            return wrapPromise(saveFile(requireHandle(this), path, credentials, options), decode);
        }

        saveFileSync(path, credentials, options) {
            arity(arguments.length, 2, 3, "saveFileSync");
            return decode(saveFileSync(requireHandle(this), path, credentials, options));
        }

        rootGroup() {
            arity(arguments.length, 0, 0, "rootGroup");
            return invokeHandle(requireHandle(this), "rootGroup", []);
        }

        findEntryByPath(path, query) {
            arity(arguments.length, 1, 2, "findEntryByPath");
            return invokeHandle(requireHandle(this), "findEntryByPath", [path, query]);
        }

        findGroupByPath(path, query) {
            arity(arguments.length, 1, 2, "findGroupByPath");
            return invokeHandle(requireHandle(this), "findGroupByPath", [path, query]);
        }

        findByUuid(uuid) {
            arity(arguments.length, 1, 1, "findByUuid");
            return invokeHandle(requireHandle(this), "findByUuid", [uuid]);
        }

        listEntries(options) {
            arity(arguments.length, 0, 1, "listEntries");
            return invokeHandle(requireHandle(this), "listEntries", [options]);
        }

        listGroups(options) {
            arity(arguments.length, 0, 1, "listGroups");
            return invokeHandle(requireHandle(this), "listGroups", [options]);
        }

        search(query, options) {
            arity(arguments.length, 1, 2, "search");
            return invokeHandle(requireHandle(this), "search", [query, options]);
        }

        createGroup(parentUuid, input) {
            arity(arguments.length, 2, 2, "createGroup");
            return invokeHandle(requireHandle(this), "createGroup", [parentUuid, input]);
        }

        renameGroup(uuid, name) {
            arity(arguments.length, 2, 2, "renameGroup");
            return invokeHandle(requireHandle(this), "renameGroup", [uuid, name]);
        }

        createEntry(groupUuid, input) {
            arity(arguments.length, 2, 2, "createEntry");
            return invokeHandle(requireHandle(this), "createEntry", [groupUuid, input]);
        }

        updateEntry(uuid, patch) {
            arity(arguments.length, 2, 2, "updateEntry");
            return invokeHandle(requireHandle(this), "updateEntry", [uuid, patch]);
        }

        setField(uuid, field) {
            arity(arguments.length, 2, 2, "setField");
            return invokeHandle(requireHandle(this), "setField", [uuid, field]);
        }

        removeField(uuid, key) {
            arity(arguments.length, 2, 2, "removeField");
            return invokeHandle(requireHandle(this), "removeField", [uuid, key]);
        }

        setAttachment(uuid, name, data, options) {
            arity(arguments.length, 3, 4, "setAttachment");
            return invokeHandle(requireHandle(this), "setAttachment", [uuid, name, data, options]);
        }

        removeAttachment(uuid, name) {
            arity(arguments.length, 2, 2, "removeAttachment");
            return invokeHandle(requireHandle(this), "removeAttachment", [uuid, name]);
        }

        revealPassword(uuid) {
            arity(arguments.length, 1, 1, "revealPassword");
            return invokeHandle(requireHandle(this), "revealPassword", [uuid]);
        }

        revealField(uuid, key) {
            arity(arguments.length, 2, 2, "revealField");
            return invokeHandle(requireHandle(this), "revealField", [uuid, key]);
        }

        revealAttachment(uuid, name) {
            arity(arguments.length, 2, 2, "revealAttachment");
            return decode(revealAttachment(requireHandle(this), uuid, name));
        }

        history(uuid) {
            arity(arguments.length, 1, 1, "history");
            return invokeHandle(requireHandle(this), "history", [uuid]);
        }

        restoreHistory(uuid, index) {
            arity(arguments.length, 2, 2, "restoreHistory");
            return invokeHandle(requireHandle(this), "restoreHistory", [uuid, index]);
        }

        totp(uuid, timestamp) {
            arity(arguments.length, 1, 2, "totp");
            return invokeHandle(requireHandle(this), "totp", [uuid, timestamp]);
        }

        setOtp(uuid, uri) {
            arity(arguments.length, 2, 2, "setOtp");
            return invokeHandle(requireHandle(this), "setOtp", [uuid, uri]);
        }

        setOtpParams(uuid, params) {
            arity(arguments.length, 2, 2, "setOtpParams");
            return invokeHandle(requireHandle(this), "setOtpParams", [uuid, params]);
        }

        clearOtp(uuid) {
            arity(arguments.length, 1, 1, "clearOtp");
            return invokeHandle(requireHandle(this), "clearOtp", [uuid]);
        }

        move(uuid, newParentUuid) {
            arity(arguments.length, 2, 2, "move");
            return invokeHandle(requireHandle(this), "move", [uuid, newParentUuid]);
        }

        deleteEntry(uuid, options) {
            arity(arguments.length, 1, 2, "deleteEntry");
            return invokeHandle(requireHandle(this), "deleteEntry", [uuid, options]);
        }

        deleteGroup(uuid, options) {
            arity(arguments.length, 1, 2, "deleteGroup");
            return invokeHandle(requireHandle(this), "deleteGroup", [uuid, options]);
        }

        emptyRecycleBin() {
            arity(arguments.length, 0, 0, "emptyRecycleBin");
            return invokeHandle(requireHandle(this), "emptyRecycleBin", []);
        }

        merge(other, strategy) {
            arity(arguments.length, 2, 2, "merge");
            const id = requireHandle(this);
            if (
                other === null ||
                typeof other !== "object" ||
                weakMapGet(knownDatabases, other) !== true
            ) {
                throw new makeTypeError("merge requires a Database");
            }
            const otherHandle = weakMapGet(vaultIds, other);
            return invokeHandle(id, "merge", [
                otherHandle === undefined ? 0 : otherHandle,
                strategy,
            ]);
        }
    }
    defineOwn(Database.prototype, toStringTag, "KeePassDatabase", false, false);
    // Prevent Promise resolution (Get(db, "then")) from walking up to Object.prototype.then.
    defineOwn(Database.prototype, "then", undefined, false, false, false);
    if (symbolDispose) {
        defineOwn(Database.prototype, symbolDispose, Database.prototype.close, false, true);
    }
    freeze(Database.prototype);
    freeze(Database);

    // Bridge host promises into a pristine bootstrap Promise without consulting
    // mutable Promise[Symbol.species] or returning payloads through derived promises.
    function wrapPromise(hostPromise, transform) {
        return new PromiseCtor((resolve, reject) => {
            if (typeof hostPromise === "string") {
                try {
                    resolve(transform(hostPromise));
                } catch (err) {
                    reject(err);
                }
                return;
            }
            // Short-circuit SpeciesConstructor(hostPromise, %Promise%) at Step 2 so
            // promiseThen never reads mutable Promise[Symbol.species].
            defineOwn(hostPromise, "constructor", undefined, false, false, false);
            promiseThen(
                hostPromise,
                (outcome) => {
                    let value;
                    try {
                        value = transform(outcome);
                    } catch (err) {
                        reject(err);
                        return;
                    }
                    resolve(value);
                },
                (err) => {
                    reject(err);
                },
            );
        });
    }

    function wrapDatabasePromise(hostPromise) {
        return wrapPromise(hostPromise, (outcome) =>
            track(new Database(kConstruct, decode(outcome))),
        );
    }

    function create(options) {
        arity(arguments.length, 0, 1, "create");
        const handle = invoke(0, "create", [options]);
        return track(new Database(kConstruct, handle));
    }

    function openBytes(bytes, credentials, options) {
        arity(arguments.length, 2, 3, "open");
        return wrapDatabasePromise(open(bytes, credentials, options));
    }

    function openBytesSync(bytes, credentials, options) {
        arity(arguments.length, 2, 3, "openSync");
        return track(
            new Database(kConstruct, decode(call(0, "open", [bytes, credentials, options]))),
        );
    }

    function openFilePath(path, credentials, options) {
        arity(arguments.length, 2, 3, "openFile");
        return wrapDatabasePromise(openFile(path, credentials, options));
    }

    function openFilePathSync(path, credentials, options) {
        arity(arguments.length, 2, 3, "openFileSync");
        return track(
            new Database(
                kConstruct,
                decode(call(0, "openFile", [path, credentials, options])),
            ),
        );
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
