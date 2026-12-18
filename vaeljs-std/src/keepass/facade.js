// The `vael:keepass` built-in module factory. Evaluated inside `vael.js` for
// V8 and spliced into the QuickJS registry object with the same host call
// surface. The host validates every argument again; this facade only checks
// arity and turns the host's JSON envelope into a throw or a value.
//
// Credentials never live in this facade: `new Database(path, credentials)`,
// `open`, and `openFile` hand the credential object straight to the Rust host,
// which retains a `CredentialInput` in its handle table (zeroized on close /
// dispose / GC). Explicit credentials passed to `save` / `saveAs` / `toBytes`
// override the retained ones for that call and, on success, become the new
// retained credentials; a failed call leaves the retained ones untouched.
function createVaelKeepass(deps) {
    "use strict";

    const call = deps.call;
    const toBytes = deps.toBytes;
    const toBytesSync = deps.toBytesSync;
    const saveAs = deps.saveAs;
    const saveBound = deps.saveBound;
    const openHandle = deps.openHandle;
    const open = deps.open;
    const openFile = deps.openFile;
    const revealAttachment = deps.revealAttachment;
    const makeError = typeof deps.makeError === "function" ? deps.makeError : Error;
    const makeTypeError = typeof deps.makeTypeError === "function" ? deps.makeTypeError : TypeError;
    const FinalizationRegistryCtor =
        typeof deps.FinalizationRegistry === "function" ? deps.FinalizationRegistry : undefined;
    const symbolDispose = typeof deps.symbolDispose === "symbol" ? deps.symbolDispose : undefined;
    const symbolAsyncDispose =
        typeof deps.symbolAsyncDispose === "symbol" ? deps.symbolAsyncDispose : undefined;
    // Optional `vael:results` bridge. Hosts pass `getResultsModule` (a
    // bootstrap closure returning the genuine module or null), a `results`
    // object, or `makeOk`/`makeFail`. Without any of them (an embedder that
    // compiled `vael:keepass` without `vael:results`), `try*` falls back to a
    // frozen null-prototype `{ ok, failed, value }` / `{ ok, failed, error }`.
    const getResultsModule = typeof deps.getResultsModule === "function" ? deps.getResultsModule : null;
    const directResults =
        deps.results !== null && typeof deps.results === "object" ? deps.results : null;
    const makeOkDirect = typeof deps.makeOk === "function" ? deps.makeOk : null;
    const makeFailDirect = typeof deps.makeFail === "function" ? deps.makeFail : null;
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
    // Bootstrap-captured own-property and prototype intrinsics. Reading the
    // host outcome envelope through these (never ordinary prototype-chain
    // lookups) keeps `Object.prototype.{name,value,limit,reason}` poisoning
    // from forging or suppressing fields.
    const hasOwn = typeof deps.hasOwn === "function" ? deps.hasOwn : Object.hasOwn;
    const setPrototypeOf =
        typeof deps.objectSetPrototypeOf === "function"
            ? deps.objectSetPrototypeOf
            : Object.setPrototypeOf;
    const WeakSetCtor =
        typeof deps.WeakSet === "function"
            ? deps.WeakSet
            : typeof deps.makeWeakSet === "function"
              ? deps.makeWeakSet
              : WeakSet;
    const weakSetAdd =
        typeof deps.weakSetAdd === "function"
            ? deps.weakSetAdd
            : Function.prototype.call.bind(WeakSetCtor.prototype.add);
    const weakSetHas =
        typeof deps.weakSetHas === "function"
            ? deps.weakSetHas
            : Function.prototype.call.bind(WeakSetCtor.prototype.has);
    const symbolHasInstance =
        typeof deps.symbolHasInstance === "symbol" ? deps.symbolHasInstance : Symbol.hasInstance;
    const ArrayCtor = typeof deps.Array === "function" ? deps.Array : Array;

    function defineOwn(target, key, value, enumerable, writable, configurable = true) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = configurable;
        defineProperty(target, key, desc);
    }

    // Brand set for genuine `KeePassError` instances. Detection goes
    // through this set (and the non-configurable `Symbol.hasInstance`
    // below), never through the mutable `Error[Symbol.hasInstance]`
    // chain, so poisoning either direction cannot spoof or suppress it.
    const keepassErrorBrand = new WeakSetCtor();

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
            weakSetAdd(keepassErrorBrand, this);
        }
    }
    defineOwn(
        KeePassError,
        symbolHasInstance,
        function hasInstance(instance) {
            if (
                instance === null ||
                (typeof instance !== "object" && typeof instance !== "function")
            ) {
                return false;
            }
            return weakSetHas(keepassErrorBrand, instance) === true;
        },
        false,
        false,
        false,
    );
    freeze(KeePassError.prototype);
    freeze(KeePassError);

    /** Reads an own field only; prototype-chain values are never visible. */
    function ownValue(object, key) {
        if (object === null || typeof object !== "object") return undefined;
        return hasOwn(object, key) ? object[key] : undefined;
    }

    /** Nulls the envelope's prototype so no lookup can reach `Object.prototype`. */
    function nullOutPrototype(parsed) {
        if (parsed !== null && typeof parsed === "object") setPrototypeOf(parsed, null);
        return parsed;
    }

    function throwOutcome(parsed) {
        if (ownValue(parsed, "name") === "TypeError") {
            throw new makeTypeError(ownValue(parsed, "message"));
        }
        throw new KeePassError(
            ownValue(parsed, "code"),
            ownValue(parsed, "message"),
            ownValue(parsed, "limit"),
            ownValue(parsed, "reason"),
        );
    }

    function decode(outcome) {
        const parsed = nullOutPrototype(
            typeof outcome === "string" ? parseJson(outcome) : outcome,
        );
        if (ownValue(parsed, "ok") !== true) throwOutcome(parsed);
        return ownValue(parsed, "value");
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

    function isKeePassError(error) {
        if (
            error === null ||
            (typeof error !== "object" && typeof error !== "function")
        ) {
            return false;
        }
        return weakSetHas(keepassErrorBrand, error) === true;
    }

    // Eagerly resolve `vael:results` now, at module initialization, and
    // cache its `ok`/`fail` constructors. Resolving lazily on every
    // `try*` call would let guest code poison `Function.prototype.call`,
    // `Object.defineProperty`, or `WeakSet` after import and break (or
    // hijack) Result construction; the cached references cannot be.
    const eagerResultsModule = (() => {
        try {
            const mod = getResultsModule ? getResultsModule() : directResults;
            return mod !== null && typeof mod === "object" ? mod : null;
        } catch {
            return null;
        }
    })();
    const eagerOkFn =
        makeOkDirect ||
        (eagerResultsModule && typeof eagerResultsModule.ok === "function"
            ? eagerResultsModule.ok
            : null);
    const eagerFailFn =
        makeFailDirect ||
        (eagerResultsModule && typeof eagerResultsModule.fail === "function"
            ? eagerResultsModule.fail
            : null);

    function fallbackTuple(first, second) {
        // `defineOwn` (Object.defineProperty), never indexed assignment:
        // a poisoned `Array.prototype[0]`/`[1]` setter must not run.
        const tuple = new ArrayCtor(2);
        defineOwn(tuple, 0, first, true, false, false);
        defineOwn(tuple, 1, second, true, false, false);
        return freeze(tuple);
    }

    // Frozen null-prototype fallback implementing the `vael:results`
    // surface this module relies on (`ok`/`failed`/`status`/`value`/
    // `error`/`tuple`/`isOk()`/`isFail()`/`valueOrThrow()`/`valueOr()`),
    // used only when an embedder compiled `vael:keepass` without
    // `vael:results` (`vael:results` is feature-gated in both hosts).
    function fallbackOk(value) {
        const out = objectCreate(null);
        defineOwn(out, "ok", true, false, false, false);
        defineOwn(out, "failed", false, false, false, false);
        defineOwn(out, "status", "ok", false, false, false);
        defineOwn(out, "value", value, false, false, false);
        defineOwn(out, "error", undefined, false, false, false);
        defineOwn(out, "tuple", fallbackTuple(null, value), false, false, false);
        defineOwn(out, "isOk", function isOk() { return true; }, false, false, false);
        defineOwn(out, "isFail", function isFail() { return false; }, false, false, false);
        defineOwn(out, "valueOrThrow", function valueOrThrow() { return value; }, false, false, false);
        defineOwn(out, "valueOr", function valueOr() { return value; }, false, false, false);
        defineOwn(out, "then", undefined, false, false, false);
        return freeze(out);
    }

    function fallbackFail(error) {
        const out = objectCreate(null);
        defineOwn(out, "ok", false, false, false, false);
        defineOwn(out, "failed", true, false, false, false);
        defineOwn(out, "status", "error", false, false, false);
        defineOwn(out, "error", error, false, false, false);
        // Match genuine `Fail`: reading `.value` throws the stored error.
        const valueDesc = objectCreate(null);
        valueDesc.get = function getValue() {
            throw error;
        };
        valueDesc.enumerable = false;
        valueDesc.configurable = false;
        defineProperty(out, "value", valueDesc);
        defineOwn(out, "tuple", fallbackTuple(error, undefined), false, false, false);
        defineOwn(out, "isOk", function isOk() { return false; }, false, false, false);
        defineOwn(out, "isFail", function isFail() { return true; }, false, false, false);
        defineOwn(
            out,
            "valueOrThrow",
            function valueOrThrow() {
                throw error;
            },
            false,
            false,
            false,
        );
        defineOwn(
            out,
            "valueOr",
            function valueOr(fallback) {
                return typeof fallback === "function" ? fallback(error) : fallback;
            },
            false,
            false,
            false,
        );
        defineOwn(out, "then", undefined, false, false, false);
        return freeze(out);
    }

    /** Genuine `vael:results` `Ok` when available, else the frozen fallback. */
    function makeOk(value) {
        if (eagerOkFn) {
            try {
                return eagerOkFn(value);
            } catch {
                // Fall through to the plain-object Result.
            }
        }
        return fallbackOk(value);
    }

    /** Genuine `vael:results` `Fail` when available, else the frozen fallback. */
    function makeFail(error) {
        if (eagerFailFn) {
            try {
                return eagerFailFn(error);
            } catch {
                // Fall through to the plain-object Result.
            }
        }
        return fallbackFail(error);
    }

    function guardBytes(bytes) {
        // Prevent Promise resolution (Get(bytes, "then")) from walking up to Object.prototype.then.
        defineOwn(bytes, "then", undefined, false, false, false);
        return bytes;
    }

    function closeDatabase(receiver) {
        const id = requireHandle(receiver);
        if (id === 0) return;
        const outcome = call(id, "close", []);
        const parsed = nullOutPrototype(
            typeof outcome === "string" ? parseJson(outcome) : outcome,
        );
        weakMapDelete(vaultIds, receiver);
        if (databaseRegistry && registryUnregister) registryUnregister(databaseRegistry, receiver);
        if (ownValue(parsed, "ok") !== true) throwOutcome(parsed);
    }

    /**
     * A KeePass database handle.
     *
     * `new Database()` / `new Database(createOptions)` creates an immediately
     * open empty vault. `new Database(pathOrBytes, credentials, openOptions?)`
     * creates a pending (unopened) handle; call `open()` / `openSync()` (or
     * the `try*` forms) to open it. Credentials are retained only inside the
     * Rust handle table, never on this object.
     */
    class Database {
        constructor() {
            let handle;
            if (arguments.length >= 1 && arguments[0] === kConstruct) {
                if (arguments.length !== 2) {
                    throw new makeTypeError("Database is not constructable");
                }
                handle = arguments[1];
            } else {
                arity(arguments.length, 0, 3, "Database");
                if (arguments.length <= 1) {
                    handle = invoke(0, "create", [arguments[0]]);
                } else {
                    const kind = typeof arguments[0] === "string" ? "file" : "bytes";
                    handle = invoke(0, "createPending", [
                        kind,
                        arguments[0],
                        arguments[1],
                        arguments[2],
                    ]);
                }
            }
            weakMapSet(knownDatabases, this, true);
            weakMapSet(vaultIds, this, handle);
            // Register every handle (including pending ones holding retained
            // credentials) for FinalizationRegistry wipe on GC. Helpers that
            // construct via the token must not track again.
            track(this);
        }

        get closed() {
            return requireHandle(this) === 0;
        }

        get opened() {
            const id = requireHandle(this);
            if (id === 0) return false;
            try {
                return invoke(id, "isOpened", []) === true;
            } catch (error) {
                if (isKeePassError(error)) return false;
                throw error;
            }
        }

        close() {
            closeDatabase(this);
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

        open() {
            arity(arguments.length, 0, 0, "open");
            return wrapPromise(openHandle(requireHandle(this)), decode);
        }

        openSync() {
            arity(arguments.length, 0, 0, "openSync");
            invokeHandle(requireHandle(this), "openPending", []);
        }

        tryOpen() {
            arity(arguments.length, 0, 0, "tryOpen");
            return wrapTryPromise(openHandle(requireHandle(this)), decode);
        }

        tryOpenSync() {
            arity(arguments.length, 0, 0, "tryOpenSync");
            const id = requireHandle(this);
            return trySync(() => invokeHandle(id, "openPending", []));
        }

        save(credentials, options) {
            arity(arguments.length, 0, 2, "save");
            return wrapPromise(saveBound(requireHandle(this), credentials, options), decode);
        }

        saveSync(credentials, options) {
            arity(arguments.length, 0, 2, "saveSync");
            invokeHandle(requireHandle(this), "saveBoundSync", [credentials, options]);
        }

        trySave(credentials, options) {
            arity(arguments.length, 0, 2, "trySave");
            return wrapTryPromise(saveBound(requireHandle(this), credentials, options), decode);
        }

        trySaveSync(credentials, options) {
            arity(arguments.length, 0, 2, "trySaveSync");
            const id = requireHandle(this);
            return trySync(() => invokeHandle(id, "saveBoundSync", [credentials, options]));
        }

        saveAs(path, credentials, options) {
            arity(arguments.length, 1, 3, "saveAs");
            return wrapPromise(saveAs(requireHandle(this), path, credentials, options), decode);
        }

        saveAsSync(path, credentials, options) {
            arity(arguments.length, 1, 3, "saveAsSync");
            invokeHandle(requireHandle(this), "saveAsSync", [path, credentials, options]);
        }

        trySaveAs(path, credentials, options) {
            arity(arguments.length, 1, 3, "trySaveAs");
            return wrapTryPromise(saveAs(requireHandle(this), path, credentials, options), decode);
        }

        trySaveAsSync(path, credentials, options) {
            arity(arguments.length, 1, 3, "trySaveAsSync");
            const id = requireHandle(this);
            return trySync(() => invokeHandle(id, "saveAsSync", [path, credentials, options]));
        }

        toBytes(credentials, options) {
            arity(arguments.length, 0, 2, "toBytes");
            return wrapPromise(toBytes(requireHandle(this), credentials, options), (outcome) =>
                guardBytes(decode(outcome)),
            );
        }

        toBytesSync(credentials, options) {
            arity(arguments.length, 0, 2, "toBytesSync");
            return guardBytes(decode(toBytesSync(requireHandle(this), credentials, options)));
        }

        tryToBytes(credentials, options) {
            arity(arguments.length, 0, 2, "tryToBytes");
            return wrapTryPromise(toBytes(requireHandle(this), credentials, options), (outcome) =>
                guardBytes(decode(outcome)),
            );
        }

        tryToBytesSync(credentials, options) {
            arity(arguments.length, 0, 2, "tryToBytesSync");
            const id = requireHandle(this);
            return trySync(() =>
                guardBytes(decode(toBytesSync(id, credentials, options))),
            );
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
            return guardBytes(decode(revealAttachment(requireHandle(this), uuid, name)));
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
    if (symbolAsyncDispose) {
        defineOwn(
            Database.prototype,
            symbolAsyncDispose,
            function asyncDispose() {
                closeDatabase(this);
                return new PromiseCtor((resolve) => {
                    resolve(undefined);
                });
            },
            false,
            true,
        );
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

    function trySync(operation) {
        try {
            return makeOk(operation());
        } catch (error) {
            if (isKeePassError(error)) return makeFail(error);
            throw error;
        }
    }

    // Single-level bridge for `try*`: the Ok/Fail wrapping happens in
    // the one handler attached to the host promise, so no intermediate
    // derived promise exists whose `Promise[Symbol.species]` or
    // `Promise.prototype.constructor` a poisoned realm could consult.
    // The host promise's own `constructor` is shadowed (as in
    // `wrapPromise`) so the bootstrap `promiseThen` short-circuits
    // `SpeciesConstructor` to the intrinsic `%Promise%`.
    function wrapTryPromise(hostPromise, transform) {
        return new PromiseCtor((resolve, reject) => {
            const settleOk = (value) => {
                let result;
                try {
                    result = makeOk(value);
                } catch (error) {
                    reject(error);
                    return;
                }
                resolve(result);
            };
            const settleError = (error) => {
                if (isKeePassError(error)) {
                    let result;
                    try {
                        result = makeFail(error);
                    } catch (failError) {
                        reject(failError);
                        return;
                    }
                    resolve(result);
                    return;
                }
                reject(error);
            };
            if (typeof hostPromise === "string") {
                let value;
                try {
                    value = transform(hostPromise);
                } catch (error) {
                    settleError(error);
                    return;
                }
                settleOk(value);
                return;
            }
            defineOwn(hostPromise, "constructor", undefined, false, false, false);
            promiseThen(
                hostPromise,
                (outcome) => {
                    let value;
                    try {
                        value = transform(outcome);
                    } catch (error) {
                        settleError(error);
                        return;
                    }
                    settleOk(value);
                },
                settleError,
            );
        });
    }

    function wrapDatabasePromise(hostPromise) {
        return wrapPromise(hostPromise, (outcome) =>
            new Database(kConstruct, decode(outcome)),
        );
    }

    function create(options) {
        arity(arguments.length, 0, 1, "create");
        const handle = invoke(0, "create", [options]);
        return new Database(kConstruct, handle);
    }

    function openBytes(bytes, credentials, options) {
        arity(arguments.length, 2, 3, "open");
        return wrapDatabasePromise(open(bytes, credentials, options));
    }

    function openBytesSync(bytes, credentials, options) {
        arity(arguments.length, 2, 3, "openSync");
        return new Database(
            kConstruct,
            decode(call(0, "open", [bytes, credentials, options])),
        );
    }

    function openFilePath(path, credentials, options) {
        arity(arguments.length, 2, 3, "openFile");
        return wrapDatabasePromise(openFile(path, credentials, options));
    }

    function openFilePathSync(path, credentials, options) {
        arity(arguments.length, 2, 3, "openFileSync");
        return new Database(
            kConstruct,
            decode(call(0, "openFile", [path, credentials, options])),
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
