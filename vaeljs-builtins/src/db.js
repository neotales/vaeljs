function installVaelDb(host) {
    "use strict";

    if (!host || typeof host !== "object") {
        throw new TypeError("vael:db host must be an object");
    }

    const dbOps =
        host.ops !== null && typeof host.ops === "object" ? host.ops : host;
    // R9: async native ops are captured raw here and re-exported
    // below as guarded wrappers (`callNativeOp`, after `pinPromise`)
    // under the familiar `op*` names, so every call site keeps the
    // prescribed `pinPromise(op* (...))` shape. The synchronous ops
    // (`isProxy`, `query_to_sql`) dispatch no promise and stay raw.
    const rawOpOpen = dbOps.op_vael_db_open;
    const rawOpOpenSqlite = dbOps.op_vael_db_open_sqlite;
    const rawOpExecute = dbOps.op_vael_db_execute;
    const rawOpQuery = dbOps.op_vael_db_query;
    const rawOpQueryOne = dbOps.op_vael_db_query_one;
    const rawOpClose = dbOps.op_vael_db_close;
    // R13: synchronous (non-Promise) close fallback, mirroring
    // `rawOpTxAbortSync` below: drops/initiates native pool cleanup
    // immediately with ZERO JS Promises created, so `db.close()` and
    // GC finalizers still close the pool when a locked Promise
    // descriptor makes guarded async dispatch fail closed.
    const rawOpCloseSync = dbOps.op_vael_db_close_sync;
    const rawOpTxBegin = dbOps.op_vael_db_tx_begin;
    const rawOpTxExecute = dbOps.op_vael_db_tx_execute;
    const rawOpTxQuery = dbOps.op_vael_db_tx_query;
    const rawOpTxQueryOne = dbOps.op_vael_db_tx_query_one;
    const rawOpTxCommit = dbOps.op_vael_db_tx_commit;
    const rawOpTxRollback = dbOps.op_vael_db_tx_rollback;
    // R12: synchronous (non-Promise) tx-abort cleanup fallback. When a
    // poisoned non-configurable Promise descriptor makes
    // `callNativeOp(opTxRollback, ...)` fail closed BEFORE dispatch,
    // `opTxAbortSync(txId)` drops the native tx handle synchronously
    // (ZERO JS Promise created), triggering immediate native actor
    // rollback + connection release so no transaction can strand.
    const rawOpTxAbortSync = dbOps.op_vael_db_tx_abort_sync;
    const rawOpTxSavepoint = dbOps.op_vael_db_tx_savepoint;
    const opIsProxy =
        typeof host.isProxy === "function"
            ? host.isProxy
            : dbOps.op_vael_db_is_proxy;
    const opQueryToSql = dbOps.op_vael_db_query_to_sql;
    // Shared synchronous Rust SQL compiler used by vanilla-JS custom
    // providers: compiles builder ASTs / sql fragments / raw portable
    // SQL for any dialect into { sql, params } with the exact native
    // safety rules. Absent only for embedders with a reduced host bag;
    // AST compilation then falls back to opQueryToSql.
    const rawOpCompile = dbOps.op_vael_db_compile;
    const rawOpQueryExecute = dbOps.op_vael_db_query_execute;
    const rawOpQueryAll = dbOps.op_vael_db_query_all;
    const rawOpQueryFirst = dbOps.op_vael_db_query_first;
    const rawOpQueryStrictOne = dbOps.op_vael_db_query_strict_one;
    const rawOpQueryOneCardinality = dbOps.op_vael_db_query_one_cardinality;
    const rawOpQueryExists = dbOps.op_vael_db_query_exists;
    const registerHandle =
        typeof host.registerHandle === "function" ? host.registerHandle : null;
    const registerFinalizer =
        typeof host.registerFinalizer === "function" ? host.registerFinalizer : null;
    const unregisterFinalizer =
        typeof host.unregisterFinalizer === "function" ? host.unregisterFinalizer : null;
    // Optional host-supplied FinalizationRegistry registration for
    // vanilla-JS custom Database handles: the callback held by the
    // registry unregisters the JS-side custom target when the handle
    // is garbage-collected without an explicit close().
    const registerCustomFinalizer =
        typeof host.registerCustomFinalizer === "function" ? host.registerCustomFinalizer : null;
    const unregisterCustomFinalizer =
        typeof host.unregisterCustomFinalizer === "function"
            ? host.unregisterCustomFinalizer
            : null;

    const dbError = Error;
    const dbTypeError = TypeError;
    const dbFreeze = typeof host.objectFreeze === "function" ? host.objectFreeze : Object.freeze;
    const dbCreate =
        typeof host.bootObjectCreate === "function" ? host.bootObjectCreate : Object.create;
    // Bootstrap-captured Number/String constructors (host bags pass
    // the pre-user-code captures; fallbacks capture the globals once
    // at install instead of consulting them at every call site).
    const dbNumberCtor = typeof host.bootNumber === "function" ? host.bootNumber : Number;
    const dbStringCtorBoot = typeof host.bootString === "function" ? host.bootString : String;
    // Bootstrap-captured intrinsics (R6): the host bags (V8 `vaelEnv`
    // in `vael.js`/`builtins.rs`, Lite `boot` intrinsics in
    // `vael.rs`/`db.rs`) capture every intrinsic below BEFORE user
    // code runs, so same-realm code that replaces globals or
    // prototype hooks before the first dynamic import of `vael:db`
    // cannot affect this module. Host fields win; the fallbacks are
    // only for embedders that do not supply them, and they derive
    // from the captured constructors captured just above.
    const dbDefineProperty =
        typeof host.bootObjectDefineProperty === "function"
            ? host.bootObjectDefineProperty
            : Object.defineProperty;
    // R14: bootstrap-captured `Object.hasOwn` wins over the mutable
    // global, so a replacement installed before the first dynamic
    // import of `vael:db` cannot corrupt descriptor inspection or
    // dispatch-time comparison. The fallback is only for embedders
    // that do not supply the host bag field.
    const dbHasOwn =
        typeof host.bootObjectHasOwn === "function" ? host.bootObjectHasOwn : Object.hasOwn;
    // R10: bootstrap-captured `Object.keys` wins over the mutable
    // global, so a replacement installed before the first dynamic
    // import of `vael:db` cannot blind the 16 MiB pre-copy bound
    // (which reads named-parameter keys through this capture only).
    // R12: reflective own-keys enumeration is intentionally NOT captured or used
    // for typed-parameter validation — branded wrappers are
    // recognized in O(1) via the private `WeakSet` below and every
    // unbranded value rejects immediately, so no unbounded (or any)
    // key array is ever allocated on the typed-parameter path.
    const dbKeys =
        typeof host.bootObjectKeys === "function" ? host.bootObjectKeys : Object.keys;
    const dbGetOwnPropDesc =
        typeof host.bootObjectGetOwnPropertyDescriptor === "function"
            ? host.bootObjectGetOwnPropertyDescriptor
            : Object.getOwnPropertyDescriptor;
    const dbGetOwnPropertyDescriptor = dbGetOwnPropDesc;
    const dbGetProto =
        typeof host.bootObjectGetPrototypeOf === "function"
            ? host.bootObjectGetPrototypeOf
            : Object.getPrototypeOf;
    // R4: bootstrap-captured safe-integer check only; never read it
    // off the live Number constructor at lazy-import time (user code
    // may have replaced that property before the first import). The
    // embedder fallback is a pure arithmetic check.
    const dbIsSafeInteger =
        typeof host.bootNumberIsSafeInteger === "function"
            ? host.bootNumberIsSafeInteger
            : (value) =>
                  typeof value === "number" &&
                  value >= -9007199254740991 &&
                  value <= 9007199254740991 &&
                  value % 1 === 0;
    // Captured intrinsics (prototype-poisoning hardening): internal query
    // construction must never dispatch through a (possibly poisoned)
    // Array.prototype / String.prototype / Object.prototype hook.
    const dbReflectApply =
        typeof host.bootReflectApply === "function" ? host.bootReflectApply : Reflect.apply;
    // Bootstrap-captured Promise constructor: the transaction FIFO
    // mutex (`makeTxScope`/`enqueueTxOp`) constructs waiter promises
    // ONLY through this captured constructor and never reads any
    // mutable Promise statics/prototype hooks itself.
    const dbPromise = typeof host.bootPromise === "function" ? host.bootPromise : Promise;
    // R9: pin an own `constructor: dbPromise` data property on an
    // internal awaited promise BEFORE it is awaited, so the await's
    // `PromiseResolve(%Promise%, p)` reads the own property
    // (`dbPromise === %Promise%`) and returns `p` directly, WITHOUT
    // consulting a (possibly already-active, throwing)
    // `Promise.prototype.constructor` getter, `Promise.prototype.then`,
    // or `Symbol.species`. This matters at every internal await whose
    // operand is a native/internal operation promise: the native
    // command has already been submitted by the time the operand
    // evaluates, so a poisoned getter consulted by a plain `await`
    // would reject the operation AFTER submission (stranding the tx
    // scope pump / losing the submitted write's acknowledgement).
    // A frozen or already-pinned promise makes the define throw;
    // that is swallowed and the plain await is the fallback.
    function pinPromise(p) {
        if (p && (typeof p === "object" || typeof p === "function")) {
            try {
                dbDefineProperty(p, "constructor", {
                    __proto__: null,
                    value: dbPromise,
                    writable: false,
                    enumerable: false,
                    configurable: false,
                });
            } catch {
                // Frozen / already pinned: fall back to the plain await.
            }
        }
        return p;
    }
    // R9 native-dispatch guard (V8): a deno_core async op stub
    // synchronously chains `.catch` on a FRESH promise inside
    // `setPromise` during the op call itself — before the returned
    // promise exists for `pinPromise` to pin — and that chaining
    // consults `Promise.prototype.constructor`. An already-active
    // throwing getter there would therefore reject the operation
    // after the Rust command was already submitted, no matter how
    // the returned promise is pinned. `callNativeOp` closes that
    // window narrowly: when the current `Promise.prototype`
    // `constructor` descriptor differs from the bootstrap-captured
    // one (supplied by the host BEFORE user code ran; see
    // `vael.js`/`builtins.rs` and Lite `vael.rs`/`db.rs`), it
    // temporarily restores the bootstrap descriptor for the
    // synchronous dispatch only and reinstalls the user's exact
    // descriptor immediately afterwards. The normal (untainted)
    // path is a single descriptor read and comparison.
    // R10 fail-closed: if the current descriptor differs from the
    // bootstrap descriptor AND is non-configurable, the poisoned
    // descriptor cannot be temporarily restored, so `callNativeOp`
    // throws BEFORE invoking the native op — no native mutation is
    // ever submitted without a reliable acknowledgement path.
    // R12: `Promise[Symbol.species]` is guarded IDENTICALLY — the
    // `.catch` chaining inside synchronous dispatch also performs
    // `SpeciesConstructor`, which reads `Promise[Symbol.species]`,
    // so a poisoned species getter would reject the op after
    // submission exactly like a poisoned prototype constructor.
    // Both descriptors are inspected BEFORE dispatch: if either
    // differs from its bootstrap descriptor and is non-configurable,
    // fail closed with INTERNAL before invoking the native op;
    // otherwise whichever changed is temporarily restored to its
    // bootstrap descriptor for the synchronous dispatch only and
    // the exact prior descriptor is reinstalled in `finally`.
    const dbPromiseProto =
        dbPromise !== null &&
        dbPromise !== undefined &&
        (typeof dbPromise === "function" || typeof dbPromise === "object")
            ? dbPromise.prototype
            : null;
    function normalizePromiseCtorDesc(desc) {
        if (desc === null || desc === undefined || typeof desc !== "object") return null;
        if (dbHasOwn(desc, "value")) {
            return {
                __proto__: null,
                value: desc.value,
                writable: desc.writable === true,
                enumerable: desc.enumerable === true,
                configurable: desc.configurable === true,
            };
        }
        return {
            __proto__: null,
            get: desc.get,
            set: desc.set,
            enumerable: desc.enumerable === true,
            configurable: desc.configurable === true,
        };
    }
    function promiseCtorDescEquals(desc, bootDesc) {
        const normalized = normalizePromiseCtorDesc(desc);
        if (normalized === null || bootDesc === null || bootDesc === undefined) {
            return false;
        }
        if (dbHasOwn(normalized, "value") || dbHasOwn(bootDesc, "value")) {
            return (
                dbHasOwn(normalized, "value") &&
                dbHasOwn(bootDesc, "value") &&
                normalized.value === bootDesc.value &&
                normalized.writable === bootDesc.writable &&
                normalized.enumerable === bootDesc.enumerable &&
                normalized.configurable === bootDesc.configurable
            );
        }
        return (
            normalized.get === bootDesc.get &&
            normalized.set === bootDesc.set &&
            normalized.enumerable === bootDesc.enumerable &&
            normalized.configurable === bootDesc.configurable
        );
    }
    const bootPromisePrototypeConstructorDesc = normalizePromiseCtorDesc(
        host.bootPromisePrototypeConstructorDesc !== null &&
            typeof host.bootPromisePrototypeConstructorDesc === "object"
            ? host.bootPromisePrototypeConstructorDesc
            : dbPromiseProto !== null && dbPromiseProto !== undefined
              ? dbGetOwnPropertyDescriptor(dbPromiseProto, "constructor")
              : undefined,
    );
    // R12: bootstrap-captured `Promise[Symbol.species]` descriptor
    // (V8 `vael.js` -> `vaelEnv` -> `builtins.rs`
    // `bootPromiseSpeciesDesc`; Lite `vael.rs` -> `db.rs`), guarded
    // exactly like the prototype constructor descriptor above.
    // R13: the actual well-known symbol is likewise bootstrap-captured
    // as `bootSymbolSpecies` (same host paths); `callNativeOp` NEVER
    // reads the mutable global `Symbol.species` at dispatch time, so
    // replacing `globalThis.Symbol` cannot redirect the guard to a
    // fake species key. The fallback reads `Symbol.species` once at
    // install time only, for embedders that supply no host bag.
    const bootSymbolSpecies =
        typeof host.bootSymbolSpecies === "symbol"
            ? host.bootSymbolSpecies
            : Symbol.species;
    const bootPromiseSpeciesDesc = normalizePromiseCtorDesc(
        host.bootPromiseSpeciesDesc !== null &&
            typeof host.bootPromiseSpeciesDesc === "object"
            ? host.bootPromiseSpeciesDesc
            : dbPromise !== null &&
                dbPromise !== undefined &&
                (typeof dbPromise === "function" || typeof dbPromise === "object")
              ? dbGetOwnPropertyDescriptor(dbPromise, bootSymbolSpecies)
              : undefined,
    );
    function callNativeOp(op, args) {
        if (
            typeof op !== "function" ||
            dbPromiseProto === null ||
            dbPromiseProto === undefined ||
            dbPromise === null ||
            dbPromise === undefined ||
            (typeof dbPromise !== "function" && typeof dbPromise !== "object") ||
            bootPromisePrototypeConstructorDesc === null ||
            bootPromiseSpeciesDesc === null ||
            typeof bootSymbolSpecies !== "symbol"
        ) {
            return pinPromise(dbReflectApply(op, undefined, args));
        }
        let curCtor;
        let curSpecies;
        let ctorChanged;
        let speciesChanged;
        let ctorRestoreDesc;
        let speciesRestoreDesc;
        // R15 sentinel: deliberate guard failures are recorded here
        // and recognized by identity in the catch below (ZERO
        // `instanceof` / `Symbol.hasInstance` lookup, which user code
        // could spoof or make throw).
        let guardFailure = null;
        // R14 fail-closed inspection block: descriptor lookup,
        // normalization/comparison (`promiseCtorDescEquals` /
        // `normalizePromiseCtorDesc`, which read descriptor fields
        // through the bootstrap-captured `dbHasOwn`), the
        // non-configurable checks, and restore-descriptor
        // normalization ALL run inside this one try, before any
        // native op dispatch. Any inspection failure (including a
        // hostile descriptor object whose field reads throw) fails
        // closed with INTERNAL instead of falling through to an
        // unguarded dispatch; the two deliberate non-configurable
        // DbErrors pass through unchanged.
        try {
            curCtor = dbGetOwnPropertyDescriptor(dbPromiseProto, "constructor");
            curSpecies = dbGetOwnPropertyDescriptor(dbPromise, bootSymbolSpecies);
            ctorChanged = !(
                curCtor !== undefined &&
                curCtor !== null &&
                promiseCtorDescEquals(curCtor, bootPromisePrototypeConstructorDesc)
            );
            speciesChanged = !(
                curSpecies !== undefined &&
                curSpecies !== null &&
                promiseCtorDescEquals(curSpecies, bootPromiseSpeciesDesc)
            );
            if (
                ctorChanged &&
                curCtor !== undefined &&
                curCtor !== null &&
                curCtor.configurable === false
            ) {
                guardFailure = new DbError(
                    "INTERNAL",
                    "Promise.prototype.constructor has been modified and is non-configurable",
                );
                throw guardFailure;
            }
            if (
                speciesChanged &&
                curSpecies !== undefined &&
                curSpecies !== null &&
                curSpecies.configurable === false
            ) {
                guardFailure = new DbError(
                    "INTERNAL",
                    "Promise[Symbol.species] has been modified and is non-configurable",
                );
                throw guardFailure;
            }
            ctorRestoreDesc = ctorChanged ? normalizePromiseCtorDesc(curCtor) : undefined;
            speciesRestoreDesc = speciesChanged ? normalizePromiseCtorDesc(curSpecies) : undefined;
        } catch (inspectError) {
            if (inspectError === guardFailure) throw inspectError;
            throw new DbError(
                "INTERNAL",
                "failed to inspect Promise constructor descriptors",
            );
        }
        if (!ctorChanged && !speciesChanged) {
            return pinPromise(dbReflectApply(op, undefined, args));
        }
        // Temporarily install bootstrap descriptors for whichever
        // changed, for the synchronous dispatch only. A failure here
        // throws BEFORE the native op is invoked, so the op is never
        // submitted unguarded; any descriptor already installed is
        // restored before the failure propagates. Species is installed
        // first so its rollback arm is reachable when the constructor
        // install then fails. The constructor install is second, so no
        // rollback arm is needed for it: if it throws, its descriptor was
        // never installed, and if it succeeds the try block exits cleanly.
        let speciesInstalled = false;
        try {
            if (speciesChanged) {
                dbDefineProperty(dbPromise, bootSymbolSpecies, bootPromiseSpeciesDesc);
                speciesInstalled = true;
            }
            if (ctorChanged) {
                dbDefineProperty(dbPromiseProto, "constructor", bootPromisePrototypeConstructorDesc);
            }
        } catch (installError) {
            if (speciesInstalled) {
                try {
                    if (speciesRestoreDesc === null) {
                        delete dbPromise[bootSymbolSpecies];
                    } else {
                        dbDefineProperty(dbPromise, bootSymbolSpecies, speciesRestoreDesc);
                    }
                } catch {
                    // Preserve the install failure below.
                }
            }
            throw installError;
        }
        try {
            // Pin the returned promise immediately, BEFORE the
            // finally block restores the user's descriptors.
            return pinPromise(dbReflectApply(op, undefined, args));
        } finally {
            // R13: restore each descriptor in its OWN try block, so a
            // failure restoring one never skips restoring the other.
            if (speciesChanged) {
                try {
                    if (speciesRestoreDesc === null) {
                        delete dbPromise[bootSymbolSpecies];
                    } else {
                        dbDefineProperty(dbPromise, bootSymbolSpecies, speciesRestoreDesc);
                    }
                } catch {}
            }
            if (ctorChanged) {
                try {
                    if (ctorRestoreDesc === null) {
                        delete dbPromiseProto.constructor;
                    } else {
                        dbDefineProperty(dbPromiseProto, "constructor", ctorRestoreDesc);
                    }
                } catch {}
            }
        }
    }
    // R11: caller callbacks (`transaction(fn)` / savepoint bodies)
    // are invoked DIRECTLY at their call sites (`await fn(tx)` /
    // `await fn(sp)`) with 100% ordinary ECMAScript semantics. No
    // global `Promise.prototype.constructor` descriptor is ever
    // swapped across caller callback code or across an `await` of
    // it, and the callback's return value is never pinned. The
    // synchronous-only swap inside `callNativeOp` above stays
    // strictly within native-op dispatch; it never spans user code.
    const opOpen = (...args) => callNativeOp(rawOpOpen, args);
    const opOpenSqlite = (...args) => callNativeOp(rawOpOpenSqlite, args);
    // Custom-provider dispatch: handles opened from vanilla-JS providers
    // carry synthetic negative ids registered in `customTargetsById`
    // (declared below). Every builder/runner terminal funnels through
    // these wrappers with the target id, so checking the registry here
    // routes custom handles to the provider (after Rust compilation)
    // while native handles keep the exact guarded native dispatch.
    const opExecute = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customRawExecute(rec, args[1], args[2], args[3]) : callNativeOp(rawOpExecute, args);
    };
    const opQuery = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customRawQuery(rec, args[1], args[2], args[3]) : callNativeOp(rawOpQuery, args);
    };
    const opQueryOne = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customRawQueryOne(rec, args[1], args[2], args[3]) : callNativeOp(rawOpQueryOne, args);
    };
    const opClose = (...args) => callNativeOp(rawOpClose, args);
    const opTxBegin = (...args) => callNativeOp(rawOpTxBegin, args);
    const opTxExecute = (...args) => callNativeOp(rawOpTxExecute, args);
    const opTxQuery = (...args) => callNativeOp(rawOpTxQuery, args);
    const opTxQueryOne = (...args) => callNativeOp(rawOpTxQueryOne, args);
    const opTxCommit = (...args) => callNativeOp(rawOpTxCommit, args);
    const opTxRollback = (...args) => callNativeOp(rawOpTxRollback, args);
    const opTxSavepoint = (...args) => callNativeOp(rawOpTxSavepoint, args);
    const opQueryExecute = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customAstExecute(rec, args[2], args[3], args[4]) : callNativeOp(rawOpQueryExecute, args);
    };
    const opQueryAll = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customAstQuery(rec, args[2], args[3], args[4]) : callNativeOp(rawOpQueryAll, args);
    };
    const opQueryFirst = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customAstFirst(rec, args[2], args[3], args[4]) : callNativeOp(rawOpQueryFirst, args);
    };
    const opQueryStrictOne = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customAstStrictOne(rec, args[2], args[3], args[4]) : callNativeOp(rawOpQueryStrictOne, args);
    };
    const opQueryOneCardinality = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customAstOneCardinality(rec, args[2], args[3], args[4]) : callNativeOp(rawOpQueryOneCardinality, args);
    };
    const opQueryExists = (...args) => {
        const rec = getCustomTarget(args[0]);
        return rec !== null ? customAstExists(rec, args[2], args[3], args[4]) : callNativeOp(rawOpQueryExists, args);
    };
    // R12: synchronous tx abort fallback. `rawOpTxAbortSync` is a
    // tiny native op that merely removes the tx handle (dropping
    // its sender and triggering immediate native actor rollback +
    // connection release) and returns a boolean — it creates ZERO
    // JS promises and never goes through `callNativeOp`, so it
    // works even when a locked (non-configurable) Promise
    // descriptor makes every guarded async dispatch fail closed.
    function abortTxSync(txId) {
        if (typeof rawOpTxAbortSync !== "function") return;
        try {
            dbReflectApply(rawOpTxAbortSync, undefined, [txId]);
        } catch {
            // Best-effort cleanup: the caller's original error wins.
        }
    }
    // R13: synchronous close fallback. Calls the native sync close
    // op DIRECTLY via the captured `Reflect.apply` — never through
    // `callNativeOp`, never creating a JS Promise — and reports
    // whether a native handle was present and removed.
    function abortCloseSync(id) {
        if (typeof rawOpCloseSync !== "function") return false;
        try {
            return dbReflectApply(rawOpCloseSync, undefined, [id]) === true;
        } catch {
            return false;
        }
    }
    // Transaction rollback cleanup used by EVERY rollback path
    // (`transaction()` error catch, pending-savepoint rollback,
    // poisoned rollback, commit-failure rollback, chunked-insert
    // pool rollback): the guarded async rollback is attempted
    // first; if it fails (e.g. `callNativeOp` fail-closed on a
    // locked Promise descriptor installed after `BEGIN`, before
    // the native op could even be submitted) the synchronous
    // abort fallback guarantees the native tx + connection are
    // rolled back and released immediately, never stranded.
    async function rollbackTx(txId) {
        try {
            // R13: unwrap INSIDE the try, so a native rollback that
            // resolves `{ ok: false, ... }` (instead of throwing)
            // also enters `catch` and runs the sync abort fallback.
            unwrap(await pinPromise(opTxRollback(txId)));
        } catch {
            abortTxSync(txId);
        }
    }
    // R10: expose the guarded dispatch ONLY on the host-supplied
    // private bridge object (a nested object the hosts' shallow bag
    // freeze leaves mutable), never on the public `vael:db`
    // exports below. The host factories (V8 `builtins.rs`, Lite
    // `db.rs`) read these two fields after this installer runs and
    // pass them into the private `vael:db/migrate` host bag, so
    // `db_migrate.js` wraps every native op with
    // `pinPromise(callNativeOp(...))` exactly like `db.js` does.
    if (host.dbInternalBridge !== null && typeof host.dbInternalBridge === "object") {
        try {
            host.dbInternalBridge.callNativeOp = callNativeOp;
            host.dbInternalBridge.pinPromise = pinPromise;
            // Private bridge for `vael:db/migrate` (never public
            // `vael:db` exports): detect and open custom-provider
            // configs so migrate targets given as a custom `DbConfig`
            // open through the exact same provider path as handles.
            host.dbInternalBridge.isCustomDbConfig = (config) => isCustomProviderConfig(config);
            host.dbInternalBridge.openDbConfig = (config) => open(config);
            // Executor for a custom transaction handle, letting the
            // migrate runner execute dialect-compiled ledger SQL
            // inside `transaction()` without re-compiling through the
            // raw path. Returns null for non-custom handles.
            host.dbInternalBridge.getCustomExecutor = (handle) => {
                const brand = getBrand(handle);
                if (brand === undefined || brand.kind !== "tx_handle") return null;
                const rec = getCustomTarget(brand.target.id);
                if (rec === null) return null;
                return {
                    __proto__: null,
                    dialect: rec.dialect,
                    runQuery: (sql, params, opts) => customRunQuery(rec, sql, params, opts),
                    runExecute: (sql, params, opts) => customRunExecute(rec, sql, params, opts),
                };
            };
        } catch {
            // A frozen bridge supplied by an embedder: the migrate
            // installer falls back to plain dispatch.
        }
    }
    // Captured typed-value intrinsics for deep parameter snapshots
    // (see `snapshotParamValue`): genuine-instance checks use ONLY
    // the raw internal-slot getters captured at bootstrap
    // (`%TypedArray%` tag/buffer/byteOffset/byteLength getters,
    // `Uint8Array.prototype.set`, `Date.prototype.getTime`) applied
    // via the captured `Reflect.apply` — never `instanceof` and
    // never a `Symbol.toStringTag` property lookup, both of which
    // are spoofable / getter-dispatching.
    const dbUint8Array =
        typeof host.bootUint8Array === "function" ? host.bootUint8Array : Uint8Array;
    const dbDate = typeof host.bootDate === "function" ? host.bootDate : Date;
    const dbDateGetTime =
        typeof host.bootDateGetTime === "function"
            ? host.bootDateGetTime
            : dbDate.prototype.getTime;
    // R7: `Object.getPrototypeOf(Uint8Array.prototype)` is looked up
    // ONLY in the fallback branch, when at least one bootstrap
    // typed-array getter is missing. When the host captured all four
    // getters at bootstrap (V8 `vaelEnv`, Lite `boot` bag), this
    // module never calls `getPrototypeOf` here at all, so a poisoned
    // `Object.getPrototypeOf` installed before the first dynamic
    // import cannot affect the derivation (there is none).
    const dbBootHasAllTaGetters =
        typeof host.bootTypedArrayToStringTagGet === "function" &&
        typeof host.bootTypedArrayBufferGet === "function" &&
        typeof host.bootTypedArrayByteOffsetGet === "function" &&
        typeof host.bootTypedArrayByteLengthGet === "function";
    const dbTypedArrayProto = dbBootHasAllTaGetters
        ? null
        : dbGetProto(dbUint8Array.prototype);
    // Fallback derivations run ONLY when the host did not supply the
    // bootstrap getter (the ternary branches are lazy), so a host
    // that captured everything at bootstrap never touches a mutable
    // global here.
    function bootTaGetter(key) {
        const desc = dbGetOwnPropDesc(dbTypedArrayProto, key);
        return desc !== undefined && desc !== null ? desc.get : undefined;
    }
    const dbTypedArrayToStringTagGet =
        typeof host.bootTypedArrayToStringTagGet === "function"
            ? host.bootTypedArrayToStringTagGet
            : bootTaGetter(Symbol.toStringTag);
    const dbTypedArrayByteLengthGet =
        typeof host.bootTypedArrayByteLengthGet === "function"
            ? host.bootTypedArrayByteLengthGet
            : bootTaGetter("byteLength");
    const dbUint8Set =
        typeof host.bootUint8Set === "function"
            ? host.bootUint8Set
            : dbUint8Array.prototype.set;
    const dbArrayPop = Array.prototype.pop;
    const dbArrayJoin = Array.prototype.join;
    const dbStringSlice = String.prototype.slice;
    // R9: bootstrap-captured `String.prototype.charCodeAt` (raw,
    // unbound) supplied by the host (`vaelEnv` on V8, Lite `boot` bag)
    // BEFORE user code runs, so a same-realm replacement installed
    // before the first dynamic import of `vael:db` cannot corrupt
    // `assertValidSavepointName`'s unpaired-surrogate detection. The
    // fallback is only for embedders that do not supply it.
    const dbStringCharCodeAt =
        typeof host.bootStringCharCodeAt === "function"
            ? host.bootStringCharCodeAt
            : String.prototype.charCodeAt;
    const dbStringToLowerCase = String.prototype.toLowerCase;
    const dbStringCtor = dbStringCtorBoot;
    const dbObjectProto = Object.prototype;
    // R14: bootstrap-captured `Array.isArray` (`host.bootArrayIsArray`,
    // captured before user code ran) wins over the mutable global, so
    // (`Array.isArray = () => false` installed before the first dynamic
    // import of `vael:db`) cannot blind positional/array recognition
    // or the aggregate bind-byte preflight in `snapshotParamsInput`.
    // The fallback is only for embedders that do not supply it.
    const dbIsArray =
        typeof host.bootArrayIsArray === "function" ? host.bootArrayIsArray : Array.isArray;
    const dbJsonStringify = JSON.stringify;
    const dbMap = Map;
    const dbSet = Set;
    const dbWeakMap = typeof host.WeakMap === "function" ? host.WeakMap : WeakMap;
    const dbWeakMapGet =
        typeof host.weakMapGet === "function"
            ? host.weakMapGet
            : Function.prototype.call.bind(WeakMap.prototype.get);
    const dbWeakMapSet =
        typeof host.weakMapSet === "function"
            ? host.weakMapSet
            : Function.prototype.call.bind(WeakMap.prototype.set);
    // R11: bootstrap-captured `WeakSet` intrinsics (host `vaelEnv` /
    // Lite `boot` bag, captured BEFORE user code runs) backing the
    // private `brandedTypedParams` set: genuine `param.*` wrappers
    // (`sql.uuid`/`sql.date`/`sql.timestamp`/`sql.timestampTz`/
    // `sql.decimal`/`sql.json`, plus internal snapshot rebuilds of
    // branded wrappers) are recognized in O(1) with zero key
    // enumeration, and membership cannot be forged by user code.
    const dbWeakSet =
        typeof host.WeakSet === "function" ? host.WeakSet : WeakSet;
    const dbWeakSetAdd =
        typeof host.weakSetAdd === "function"
            ? host.weakSetAdd
            : Function.prototype.call.bind(WeakSet.prototype.add);
    const dbWeakSetHas =
        typeof host.weakSetHas === "function"
            ? host.weakSetHas
            : Function.prototype.call.bind(WeakSet.prototype.has);
    const dbAsyncDispose =
        typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null;

    const dbBrandMap = new dbWeakMap();
    const brandedTypedParams = new dbWeakSet();
    // Every DbError constructed by this module is branded here so
    // provider-error sanitization can recognize genuine DbErrors in
    // O(1) without trusting `instanceof` or a spoofable `name`.
    const brandedDbErrors = new dbWeakSet();
    // Vanilla-JS custom provider state: synthetic negative target ids
    // (native resource ids are non-negative, so the two namespaces can
    // never collide), the id -> executor registry consulted by the op
    // wrappers above, and the bounded name -> provider registry.
    const customTargetsById = dbCreate(null);
    let nextCustomTargetId = -1;
    const customProviderRegistry = dbCreate(null);
    const customProviderNames = [];
    const MAX_CUSTOM_PROVIDERS = 64;
    const BUILTIN_DRIVER_NAMES = dbFreeze({
        __proto__: null,
        sqlite: true,
        postgres: true,
        mysql: true,
        mariadb: true,
        mssql: true,
        // Reserved aliases: never available as custom provider names,
        // and rejected by the native config parser as unrecognized
        // drivers rather than silently routed to a custom provider.
        postgresql: true,
        pg: true,
        sqlserver: true,
        sqlite3: true,
    });
    const DB_DIALECT_NAMES = dbFreeze({
        __proto__: null,
        sqlite: true,
        postgres: true,
        mysql: true,
        mariadb: true,
        mssql: true,
    });
    function markBrandedTypedParam(value) {
        try {
            dbWeakSetAdd(brandedTypedParams, value);
        } catch {
            // Non-object already filtered by callers; never fail a
            // construction over brand bookkeeping.
        }
        return value;
    }
    const MAX_JS_COMPILE_DEPTH = 512;
    // Mirrors `MAX_DB_PARAMS` in vaeljs-core/vaeljs-lite-core: enforced
    // in JS *before* positional/named parameters are copied (see
    // `snapshotParamsInput`), so 4,097+ params reject without the
    // allocation/copy ever happening.
    const MAX_SQL_PARAMS = 4096;

    /**
     * Sanitized database error with a stable screaming-snake-case `code`.
     */
    class DbError extends dbError {
        constructor(code, message, databaseKind, reason, constraintKind) {
            super(message);
            try {
                dbWeakSetAdd(brandedDbErrors, this);
            } catch {
                // Brand bookkeeping must never fail construction.
            }
            dbDefineProperty(this, "name", {
                __proto__: null,
                value: "DbError",
                writable: true,
                enumerable: false,
                configurable: true,
            });
            dbDefineProperty(this, "code", {
                __proto__: null,
                value: code,
                writable: true,
                enumerable: true,
                configurable: true,
            });
            if (typeof databaseKind === "string") {
                dbDefineProperty(this, "databaseKind", {
                    __proto__: null,
                    value: databaseKind,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
            if (typeof reason === "string") {
                dbDefineProperty(this, "reason", {
                    __proto__: null,
                    value: reason,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
            if (typeof constraintKind === "string") {
                dbDefineProperty(this, "constraintKind", {
                    __proto__: null,
                    value: constraintKind,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
        }
    }

    function unwrap(outcome) {
        if (outcome.ok) return outcome;
        throw new DbError(
            outcome.code,
            outcome.message,
            outcome.databaseKind,
            outcome.reason,
            outcome.constraintKind,
        );
    }

    function setBrand(obj, meta) {
        dbWeakMapSet(dbBrandMap, obj, meta);
        return obj;
    }

    function getBrand(val) {
        if (val === null || typeof val !== "object" || opIsProxy(val)) return undefined;
        return dbWeakMapGet(dbBrandMap, val);
    }

    function getKind(val) {
        const b = getBrand(val);
        return b === undefined ? null : b.kind;
    }

    function isPlainObject(val) {
        if (val === null || typeof val !== "object" || opIsProxy(val) || dbIsArray(val)) {
            return false;
        }
        const proto = dbGetProto(val);
        return proto === null || proto === dbObjectProto;
    }

    // R12 O(1) branded typed-parameter recognition: ONLY genuine
    // `param.*` wrappers (`sql.uuid`/`sql.date`/`sql.timestamp`/
    // `sql.timestampTz`/`sql.decimal`/`sql.json`, frozen at
    // construction with exact known schema keys, plus internal
    // snapshot rebuilds of branded wrappers) are members of the
    // private `brandedTypedParams` `WeakSet`. Membership is a
    // single O(1) `WeakSet` probe — zero key-array or
    // property-table allocation, and no property of the candidate
    // value is ever read (accessor `__vaelDbKind` forgeries are
    // rejected without the getter firing).
    function isBrandedTypedParam(value) {
        if (
            value === null ||
            (typeof value !== "object" && typeof value !== "function") ||
            opIsProxy(value)
        ) {
            return false;
        }
        try {
            return dbWeakSetHas(brandedTypedParams, value) === true;
        } catch {
            return false;
        }
    }

    // R12 strict typed-wrapper schema read WITHOUT any own-keys
    // enumeration. Probes ONLY the three schema
    // keys (`__vaelDbKind`/`type`/`value`) by descriptor — O(1) —
    // requiring each present key to be an enumerable data
    // property. Callers invoke this ONLY for `WeakSet`-branded
    // wrappers (frozen at construction with exactly these keys);
    // every unbranded value is rejected before this runs, so no
    // native own-key count op is needed anywhere.
    function readTypedParamSchemaDescs(value) {
        const descs = [
            dbGetOwnPropDesc(value, "__vaelDbKind"),
            dbGetOwnPropDesc(value, "type"),
            dbGetOwnPropDesc(value, "value"),
        ];
        for (let i = 0; i < descs.length; i++) {
            const desc = descs[i];
            if (desc === undefined || desc === null) continue;
            if (desc.enumerable !== true || !dbHasOwn(desc, "value")) {
                throw new DbError(
                    "INVALID_PARAM",
                    "typed parameter contains an unknown property",
                );
            }
        }
        return descs;
    }

    function isPlainArray(val) {
        // R15: proxy check FIRST — `Array.isArray` on a revoked proxy
        // throws a raw TypeError; `opIsProxy` (native, trap-free)
        // rejects proxies (revoked or not) before it can run.
        return !opIsProxy(val) && dbIsArray(val);
    }

    function readOwnProp(obj, key, errMsg) {
        if (!dbHasOwn(obj, key)) return undefined;
        const desc = dbGetOwnPropDesc(obj, key);
        if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        return desc.value;
    }

    function readOwnDataEntries(obj, errMsg) {
        if (!isPlainObject(obj)) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        const keys = dbKeys(obj);
        const entries = new Array(keys.length);
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            const desc = dbGetOwnPropDesc(obj, key);
            if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
                throw new DbError("INVALID_PARAM", errMsg);
            }
            setArrayIndex(entries, i, [key, desc.value]);
        }
        return entries;
    }

    function readDenseArrayElement(arr, idx, errMsg) {
        const desc = dbGetOwnPropDesc(arr, idx);
        if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        return desc.value;
    }

    function readDenseArray(arr, errMsg) {
        if (!isPlainArray(arr)) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        const out = new Array(arr.length);
        for (let i = 0; i < arr.length; i++) {
            setArrayIndex(out, i, readDenseArrayElement(arr, i, errMsg));
        }
        return out;
    }

    function readOwnRowValue(row, colName) {
        if (row === null || typeof row !== "object" || !dbHasOwn(row, colName)) {
            throw new DbError(
                "INVALID_PARAM",
                "requested column or alias is not present in query result",
            );
        }
        const desc = dbGetOwnPropDesc(row, colName);
        if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
            throw new DbError("INVALID_PARAM", "invalid query result property");
        }
        return desc.value;
    }

    function pushChain(prev, value) {
        return dbFreeze({ __proto__: null, prev, value });
    }

    function arrayPush(arr, value) {
        // Never dispatch through `[[Set]]` (captured `Array.prototype.push`
        // still performs OrdinarySet on the index, which an inherited
        // numeric setter on `Array.prototype`/`Object.prototype` could
        // intercept). Define the own index directly instead; this also
        // updates `length` for an append at `arr.length` (see setArrayIndex,
        // hoisted below).
        setArrayIndex(arr, arr.length, value);
        return arr.length;
    }

    function arrayPop(arr) {
        return dbReflectApply(dbArrayPop, arr, []);
    }

    function arrayJoin(arr, separator) {
        return dbReflectApply(dbArrayJoin, arr, [separator]);
    }

    function stringSlice(str, start, end) {
        return end === undefined
            ? dbReflectApply(dbStringSlice, str, [start])
            : dbReflectApply(dbStringSlice, str, [start, end]);
    }

    function stringToLowerCase(str) {
        return dbReflectApply(dbStringToLowerCase, str, []);
    }

    // Indexed writes on internal arrays go through the captured
    // `Object.defineProperty` so a poisoned `Array.prototype` index setter
    // or `Symbol.iterator` can never intercept query predicates/parameters.
    function setArrayIndex(arr, index, value) {
        dbDefineProperty(arr, dbStringCtor(index), {
            __proto__: null,
            value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
    }

    function escapeQuotedIdent(name) {
        let out = '"';
        for (let i = 0; i < name.length; i++) {
            const ch = name[i];
            out += ch === '"' ? '""' : ch;
        }
        return out + '"';
    }

    function flattenChain(node) {
        let len = 0;
        let cur = node;
        while (cur !== null) {
            len++;
            cur = cur.prev;
        }
        const out = new Array(len);
        cur = node;
        for (let i = len - 1; i >= 0; i--) {
            setArrayIndex(out, i, cur.value);
            cur = cur.prev;
        }
        return out;
    }

    function normalizeTableRef(t) {
        if (typeof t === "string") {
            return dbFreeze({ __proto__: null, name: t });
        }
        const brand = getBrand(t);
        if (brand !== undefined && brand.kind === "table") {
            return brand.ast;
        }
        if (!isPlainObject(t)) {
            throw new DbError("INVALID_PARAM", "table must be a string or table reference");
        }
        const entries = readOwnDataEntries(t, "table reference must be a plain object");
        let name;
        let schema;
        let as;
        for (let i = 0; i < entries.length; i++) {
            const k = entries[i][0];
            const v = entries[i][1];
            if (k === "name") {
                if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table.name must be a string");
                name = v;
            } else if (k === "schema") {
                if (v !== undefined) {
                    if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table.schema must be a string");
                    schema = v;
                }
            } else if (k === "as") {
                if (v !== undefined) {
                    if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table.as must be a string");
                    as = v;
                }
            } else {
                throw new DbError("INVALID_PARAM", "table reference contains an unknown property");
            }
        }
        if (typeof name !== "string") {
            throw new DbError("INVALID_PARAM", "table reference requires a string name");
        }
        const out = { __proto__: null, name };
        if (schema !== undefined) out.schema = schema;
        if (as !== undefined) out.as = as;
        return dbFreeze(out);
    }

    function table(name, opts) {
        if (typeof name !== "string") {
            throw new DbError("INVALID_PARAM", "table name must be a string");
        }
        let schema;
        let as;
        if (opts !== undefined) {
            const entries = readOwnDataEntries(opts, "table options must be a plain object");
            for (let i = 0; i < entries.length; i++) {
                const k = entries[i][0];
                const v = entries[i][1];
                if (k === "schema") {
                    if (v !== undefined) {
                        if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table schema must be a string");
                        schema = v;
                    }
                } else if (k === "as") {
                    if (v !== undefined) {
                        if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table alias must be a string");
                        as = v;
                    }
                } else {
                    throw new DbError("INVALID_PARAM", "table options contain an unknown field");
                }
            }
        }
        const ast = { __proto__: null, name };
        if (schema !== undefined) ast.schema = schema;
        if (as !== undefined) ast.as = as;
        dbFreeze(ast);
        const out = { __proto__: null, name };
        if (schema !== undefined) out.schema = schema;
        if (as !== undefined) out.as = as;
        return setBrand(dbFreeze(out), dbFreeze({ __proto__: null, kind: "table", ast }));
    }

    function col(tableOrColumn, column) {
        if (column === undefined) {
            if (typeof tableOrColumn !== "string") {
                throw new DbError("INVALID_PARAM", "column name must be a string");
            }
            const out = dbFreeze({ __proto__: null, column: tableOrColumn });
            return setBrand(
                out,
                dbFreeze({ __proto__: null, kind: "column", table: undefined, column: tableOrColumn }),
            );
        }
        if (typeof tableOrColumn !== "string" || typeof column !== "string") {
            throw new DbError("INVALID_PARAM", "table and column names must be strings");
        }
        const out = dbFreeze({ __proto__: null, table: tableOrColumn, column });
        return setBrand(
            out,
            dbFreeze({ __proto__: null, kind: "column", table: tableOrColumn, column }),
        );
    }

    function makeExpr(recipe) {
        const obj = dbFreeze({ __proto__: null });
        return setBrand(obj, dbFreeze({ __proto__: null, kind: "expr", recipe }));
    }

    function toColumnExprRecipe(item) {
        if (typeof item === "string") {
            return dbFreeze({ __proto__: null, tag: "col", table: undefined, column: item });
        }
        const brand = getBrand(item);
        if (brand !== undefined) {
            if (brand.kind === "column") {
                return dbFreeze({ __proto__: null, tag: "col", table: brand.table, column: brand.column });
            }
            if (brand.kind === "expr") {
                return brand.recipe;
            }
            if (brand.kind === "sql_fragment") {
                return dbFreeze({ __proto__: null, tag: "sql_fragment", fragBrand: brand });
            }
        }
        throw new DbError("INVALID_PARAM", "expected column name, column ref, or expression");
    }

    function toValueExprRecipe(val) {
        const brand = getBrand(val);
        if (brand !== undefined) {
            if (brand.kind === "column") {
                return dbFreeze({ __proto__: null, tag: "col", table: brand.table, column: brand.column });
            }
            if (brand.kind === "expr") {
                return brand.recipe;
            }
            if (brand.kind === "sql_fragment") {
                return dbFreeze({ __proto__: null, tag: "sql_fragment", fragBrand: brand });
            }
        }
        // Snapshot mutable values (Uint8Array/Date/typed wrappers)
        // synchronously at recipe-binding time — where()/values()/
        // set()/having()/inList()/between()/func() args all funnel
        // through here — so mutating a caller buffer after binding
        // (or after calling a tx terminal) cannot change what a
        // queued builder execution binds.
        return dbFreeze({ __proto__: null, tag: "val", value: snapshotParamValue(val, 0) });
    }

    function emitFragmentSegments(fragBrand, targetParams, previewOut) {
        const segments = [];
        const stack = [[fragBrand.parts, 0]];
        while (stack.length > 0) {
            const frame = stack[stack.length - 1];
            const parts = frame[0];
            const idx = frame[1];
            if (idx >= parts.length) {
                arrayPop(stack);
                continue;
            }
            setArrayIndex(frame, 1, idx + 1);
            const part = parts[idx];
            if (part.kind === "frag") {
                arrayPush(stack, [part.fragBrand.parts, 0]);
                continue;
            }
            if (part.kind === "text") {
                arrayPush(segments, dbFreeze({ __proto__: null, kind: "text", text: part.text }));
                if (previewOut !== null) arrayPush(previewOut, part.text);
            } else if (part.kind === "ident") {
                const seg = { __proto__: null, kind: "ident", column: part.column };
                if (part.table !== undefined) seg.table = part.table;
                arrayPush(segments, dbFreeze(seg));
                if (previewOut !== null) {
                    arrayPush(previewOut,
                        part.table !== undefined
                            ? escapeQuotedIdent(part.table) + "." + escapeQuotedIdent(part.column)
                            : escapeQuotedIdent(part.column),
                    );
                }
            } else if (part.kind === "param") {
                const pIdx = targetParams.length;
                arrayPush(targetParams, part.value);
                arrayPush(segments, dbFreeze({ __proto__: null, kind: "param", index: pIdx }));
                if (previewOut !== null) arrayPush(previewOut, "?");
            } else if (part.kind === "raw") {
                const rawParams = part.rawParams;
                const paramIndices = new Array(rawParams.length);
                for (let j = 0; j < rawParams.length; j++) {
                    setArrayIndex(paramIndices, j, targetParams.length);
                    arrayPush(targetParams, rawParams[j]);
                }
                arrayPush(segments,
                    dbFreeze({
                        __proto__: null,
                        kind: "raw",
                        sql: part.sql,
                        paramIndices: dbFreeze(paramIndices),
                    }),
                );
                if (previewOut !== null) arrayPush(previewOut, part.sql);
            }
        }
        return dbFreeze(segments);
    }

    function compileFragment(fragBrand) {
        if (fragBrand.compiled !== null) {
            return fragBrand.compiled;
        }
        const params = [];
        const segments = emitFragmentSegments(fragBrand, params, null);
        // R14 defense in depth: preflight the COMPLETE compiled
        // parameter list (exact UTF-8 string bytes and binary bytes,
        // occurrence-inclusive) against the aggregate bind budget
        // before the compiled store is cached or handed to any
        // dispatch (`.params`, `toSql`, bound runners). Fragment
        // construction already enforces this bound; this check makes
        // every compile/dispatch path fail cleanly even if a brand
        // somehow reached compilation without it.
        assertStatementBindBudget(params);
        fragBrand.compiled = dbFreeze({
            __proto__: null,
            segments,
            params: dbFreeze(params),
        });
        return fragBrand.compiled;
    }

    function computeFragmentPreviewSql(fragBrand) {
        if (fragBrand.previewSql !== null) {
            return fragBrand.previewSql;
        }
        const previewOut = [];
        const stack = [[fragBrand.parts, 0]];
        while (stack.length > 0) {
            const frame = stack[stack.length - 1];
            const parts = frame[0];
            const idx = frame[1];
            if (idx >= parts.length) {
                arrayPop(stack);
                continue;
            }
            setArrayIndex(frame, 1, idx + 1);
            const part = parts[idx];
            if (part.kind === "frag") {
                arrayPush(stack, [part.fragBrand.parts, 0]);
            } else if (part.kind === "text") {
                arrayPush(previewOut, part.text);
            } else if (part.kind === "ident") {
                arrayPush(previewOut,
                    part.table !== undefined ? escapeQuotedIdent(part.table) + "." + escapeQuotedIdent(part.column) : escapeQuotedIdent(part.column),
                );
            } else if (part.kind === "param") {
                arrayPush(previewOut, "?");
            } else if (part.kind === "raw") {
                arrayPush(previewOut, part.sql);
            }
        }
        fragBrand.previewSql = arrayJoin(previewOut, "");
        return fragBrand.previewSql;
    }

    function compileRecipe(recipe, params, depth) {
        if (depth > MAX_JS_COMPILE_DEPTH) {
            throw new DbError(
                "INVALID_PARAM",
                "query AST exceeds maximum nesting depth",
                "InvalidArgument",
                "ExpressionTooDeep",
            );
        }
        switch (recipe.tag) {
            case "col": {
                const out = { __proto__: null, kind: "col", column: recipe.column };
                if (recipe.table !== undefined) out.table = recipe.table;
                return dbFreeze(out);
            }
            case "val": {
                const index = params.length;
                arrayPush(params, recipe.value);
                return dbFreeze({ __proto__: null, kind: "param", index });
            }
            case "null":
                return dbFreeze({ __proto__: null, kind: "null" });
            case "wildcard":
                return dbFreeze({ __proto__: null, kind: "wildcard" });
            case "excluded":
                return dbFreeze({ __proto__: null, kind: "excluded", column: recipe.column });
            case "binary":
                return dbFreeze({
                    __proto__: null,
                    kind: "binary",
                    op: recipe.op,
                    left: compileRecipe(recipe.left, params, depth + 1),
                    right: compileRecipe(recipe.right, params, depth + 1),
                });
            case "nary": {
                const src = recipe.items;
                const items = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    setArrayIndex(items, i, compileRecipe(src[i], params, depth + 1));
                }
                return dbFreeze({ __proto__: null, kind: recipe.kind, items: dbFreeze(items) });
            }
            case "unary":
                return dbFreeze({
                    __proto__: null,
                    kind: recipe.kind,
                    expr: compileRecipe(recipe.expr, params, depth + 1),
                });
            case "in": {
                const expr = compileRecipe(recipe.expr, params, depth + 1);
                const src = recipe.list;
                const list = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    setArrayIndex(list, i, compileRecipe(src[i], params, depth + 1));
                }
                return dbFreeze({
                    __proto__: null,
                    kind: recipe.negated ? "notIn" : "in",
                    expr,
                    list: dbFreeze(list),
                });
            }
            case "inSubquery": {
                const expr = compileRecipe(recipe.expr, params, depth + 1);
                const query = recipe.subBrand.compileInto(params);
                return dbFreeze({
                    __proto__: null,
                    kind: recipe.negated ? "notInSubquery" : "inSubquery",
                    expr,
                    query,
                });
            }
            case "between":
                return dbFreeze({
                    __proto__: null,
                    kind: "between",
                    expr: compileRecipe(recipe.expr, params, depth + 1),
                    low: compileRecipe(recipe.low, params, depth + 1),
                    high: compileRecipe(recipe.high, params, depth + 1),
                    negated: recipe.negated,
                });
            case "func": {
                const src = recipe.args;
                const args = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    setArrayIndex(args, i, compileRecipe(src[i], params, depth + 1));
                }
                return dbFreeze({
                    __proto__: null,
                    kind: "func",
                    name: recipe.name,
                    args: dbFreeze(args),
                    distinct: recipe.distinct,
                });
            }
            case "case": {
                const src = recipe.arms;
                const whenThen = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    const arm = src[i];
                    setArrayIndex(
                        whenThen,
                        i,
                        dbFreeze({
                            __proto__: null,
                            when: compileRecipe(arm[0], params, depth + 1),
                            then: compileRecipe(arm[1], params, depth + 1),
                        }),
                    );
                }
                const out = { __proto__: null, kind: "case", whenThen: dbFreeze(whenThen) };
                if (recipe.elseRecipe !== undefined) {
                    out.elseExpr = compileRecipe(recipe.elseRecipe, params, depth + 1);
                }
                return dbFreeze(out);
            }
            case "subquery":
                return dbFreeze({
                    __proto__: null,
                    kind: "subquery",
                    query: recipe.subBrand.compileInto(params),
                });
            case "exists":
                return dbFreeze({
                    __proto__: null,
                    kind: "exists",
                    query: recipe.subBrand.compileInto(params),
                });
            case "sql_fragment": {
                const segments = emitFragmentSegments(recipe.fragBrand, params, null);
                return dbFreeze({ __proto__: null, kind: "sql_fragment", segments });
            }
            case "byDialect": {
                const overrides = new Array(recipe.overrides.length);
                const out = { __proto__: null, kind: "byDialect", overrides: null };
                if (recipe.defaultRecipe !== undefined) {
                    out.default = compileRecipe(recipe.defaultRecipe, params, depth + 1);
                }
                for (let i = 0; i < recipe.overrides.length; i++) {
                    const dialectName = recipe.overrides[i][0];
                    const exprRecipe = recipe.overrides[i][1];
                    setArrayIndex(
                        overrides,
                        i,
                        dbFreeze({
                            __proto__: null,
                            dialect: dialectName,
                            expr: compileRecipe(exprRecipe, params, depth + 1),
                        }),
                    );
                }
                out.overrides = dbFreeze(overrides);
                return dbFreeze(out);
            }
            default:
                throw new DbError("INVALID_PARAM", "unknown expression recipe");
        }
    }

    function makeFuncExpr(name, args, distinct) {
        if (typeof name !== "string") {
            throw new DbError("INVALID_PARAM", "SQL function name must be a string");
        }
        const compiledArgs = new Array(args.length);
        const isCount = name.toUpperCase() === "COUNT";
        for (let i = 0; i < args.length; i++) {
            const arg = args[i];
            if (isCount && arg === "*") {
                setArrayIndex(compiledArgs, i, dbFreeze({ __proto__: null, tag: "wildcard" }));
            } else {
                setArrayIndex(compiledArgs, i, toValueExprRecipe(arg));
            }
        }
        return makeExpr(
            dbFreeze({ __proto__: null, tag: "func", name, args: dbFreeze(compiledArgs), distinct }),
        );
    }

    function func(name, ...args) {
        return makeFuncExpr(name, args, false);
    }

    dbDefineProperty(func, "distinct", {
        __proto__: null,
        value: (name, ...args) => makeFuncExpr(name, args, true),
        enumerable: true,
        writable: false,
        configurable: false,
    });

    // Hard ceiling on the unfolded part count of a fragment
    // (occurrence-inclusive: every nested-fragment occurrence is
    // counted, so the traversal `emitFragmentSegments` performs at
    // compile time is bounded by this number too).
    const MAX_FRAGMENT_PARTS = 16384;

    // Ceiling on the total expanded binary parameter bytes of a
    // fragment (R8): summed occurrence-inclusively over the whole
    // fragment DAG (a shared 1 MiB blob fragment composed 17 times
    // expands to 17 MiB), so composing the same blob across many
    // fragment copies cannot amplify memory on `.params` reads or
    // execution. Mirrored in the `SqlFragment` JSDoc bounds. R14:
    // string parameters contribute their exact UTF-8 byte length to
    // this same occurrence-inclusive total (see
    // `fragmentParamBlobBytes`), so a repeated shared large string
    // cannot bypass the ceiling either.
    const MAX_FRAGMENT_BLOB_BYTES = 16 * 1024 * 1024;

    // R13 aggregate bind byte budget: the same existing 16 MiB cap,
    // applied to a whole positional/named parameter bind (and to
    // each single binary/string parameter) BEFORE any payload copy
    // is allocated. Repeated references to one shared large
    // `Uint8Array`/string therefore fail fast at the aggregate
    // budget instead of multiplying heap copies.
    const MAX_BIND_BYTES = MAX_FRAGMENT_BLOB_BYTES;

    // Byte length of a genuine `Uint8Array` via ONLY the
    // bootstrap-captured internal-slot getters (no copy, no
    // prototype/getter dispatch), or `null` for any other value.
    function genuineUint8ByteLength(value) {
        if (value === null || typeof value !== "object" || opIsProxy(value)) return null;
        let tag;
        try {
            tag = dbReflectApply(dbTypedArrayToStringTagGet, value, []);
        } catch {
            return null;
        }
        if (tag !== "Uint8Array") return null;
        try {
            const len = dbReflectApply(dbTypedArrayByteLengthGet, value, []);
            return typeof len === "number" && len >= 0 ? len : null;
        } catch {
            return null;
        }
    }

    // Exact UTF-8 byte length of a string, stopping as soon as the
    // count exceeds `cap` (lone surrogates count as 3 bytes, matching
    // replacement-character encoding). Copies nothing.
    function utf8ByteLengthCapped(str, cap) {
        // R15 O(1) precheck BEFORE any character access: every UTF-16
        // code unit yields at least 1 UTF-8 byte (surrogate pair:
        // 2 units -> 4 bytes; lone surrogate: 3 bytes), so
        // `str.length > cap` proves the byte length exceeds `cap`.
        // `str.length` is an O(1) header read — it never flattens a
        // rope/cons string, unlike `charCodeAt` in the scan below.
        // Returning the lower bound still exceeds `cap`, so every
        // caller's over-limit check fires unchanged.
        if (str.length > cap) return str.length;
        let bytes = 0;
        for (let i = 0; i < str.length; i++) {
            const code = dbReflectApply(dbStringCharCodeAt, str, [i]);
            if (code < 0x80) {
                bytes += 1;
            } else if (code < 0x800) {
                bytes += 2;
            } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < str.length) {
                const next = dbReflectApply(dbStringCharCodeAt, str, [i + 1]);
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    i++;
                } else {
                    bytes += 3;
                }
            } else {
                bytes += 3;
            }
            if (bytes > cap) return bytes;
        }
        return bytes;
    }

    // Pre-copy byte contribution of one parameter value: genuine
    // `Uint8Array` byte length, exact UTF-8 length for strings, and
    // (recursively, for genuine branded typed wrappers only) the
    // payload contribution. Everything else contributes 0 here and
    // is accepted/rejected by `snapshotParamValue` itself.
    function paramValueByteLength(value, depth, cap) {
        // R15: `cap` is the REMAINING aggregate budget, so a string
        // whose UTF-16 length alone exceeds what is left rejects in
        // O(1) (see `utf8ByteLengthCapped`) without scanning/flattening.
        const remaining = cap === undefined ? MAX_BIND_BYTES : cap;
        if (typeof value === "string") {
            return utf8ByteLengthCapped(value, remaining);
        }
        if (value === null || typeof value !== "object") return 0;
        const uint8Len = genuineUint8ByteLength(value);
        if (uint8Len !== null) return uint8Len;
        if (depth > 8) return 0;
        if (!isBrandedTypedParam(value)) return 0;
        const valueDesc = readTypedParamSchemaDescs(value)[2];
        if (valueDesc === undefined) return 0;
        return paramValueByteLength(valueDesc.value, depth + 1, remaining);
    }

    // R15 statement-wide bind budget: sum the COMPLETE compiled
    // parameter list (occurrence-inclusive, exact UTF-8/binary bytes)
    // against the single 16 MiB budget, charging each parameter
    // against the REMAINING budget so an over-budget string rejects
    // in O(1). Called by every query-builder `buildAstAndParams`
    // before the statement is handed to any native dispatch (and by
    // `compileFragment`, which shares this exact loop).
    function assertStatementBindBudget(params) {
        let aggregateBytes = 0;
        for (let i = 0; i < params.length; i++) {
            aggregateBytes += paramValueByteLength(
                params[i],
                0,
                MAX_BIND_BYTES - aggregateBytes,
            );
            if (aggregateBytes > MAX_BIND_BYTES) {
                throw new DbError(
                    "INVALID_PARAM",
                    "aggregate parameter bytes exceed aggregate bind byte limit",
                );
            }
        }
    }

    // Bind byte length contributed by one direct parameter value:
    // a string contributes its exact UTF-8 byte length (R14:
    // counted, capped at the remaining aggregate budget, so
    // repeating one shared large string through `sql` interpolations
    // or `sql.raw` params hits the aggregate 16 MiB budget at
    // fragment construction — before any native copy — exactly like
    // repeated binary payloads); a genuine `Uint8Array` contributes
    // its `byteLength` (read via the bootstrap-captured
    // internal-slot getter only, mirroring `snapshotParamValue`); a
    // typed-parameter wrapper contributes the byte length of its
    // payload (recursively, so `sql.uuid(bytes)` and string payloads
    // count); everything else contributes 0.
    // Unbranded values contribute 0 here and are rejected
    // immediately by `snapshotParamValue` right after this
    // pre-copy measurement, so no mutable unsupported object is
    // ever retained.
    function fragmentParamBlobBytes(value, depth, cap) {
        if (typeof value === "string") {
            return utf8ByteLengthCapped(
                value,
                cap === undefined ? MAX_FRAGMENT_BLOB_BYTES : cap,
            );
        }
        if (value === null || typeof value !== "object") return 0;
        let tag;
        try {
            tag = dbReflectApply(dbTypedArrayToStringTagGet, value, []);
        } catch {
            tag = undefined;
        }
        if (tag === "Uint8Array") {
            const len = dbReflectApply(dbTypedArrayByteLengthGet, value, []);
            return typeof len === "number" && len > 0 ? len : 0;
        }
        if (depth > 8) return 0;
        // R12: ONLY genuine `param.*` wrappers (private `WeakSet`
        // membership, O(1), zero property reads) contribute nested
        // payload bytes; every unbranded value contributes 0 here
        // and is rejected by `snapshotParamValue` immediately
        // after the pre-copy measurement in
        // `appendFragmentPart`/`sql.raw`. `Object.keys` is never
        // consulted on this path, so poisoning it before the first
        // import cannot hide blob bytes from the 16 MiB cap.
        if (!isBrandedTypedParam(value)) return 0;
        const valueDesc = readTypedParamSchemaDescs(value)[2];
        if (valueDesc === undefined) return 0;
        return fragmentParamBlobBytes(valueDesc.value, depth + 1, cap);
    }

    // O(1)-per-direct-part cached counts (R7): each child fragment
    // brand carries its own `paramCount`/`expandedPartCount`
    // computed at its construction, so summing the DIRECT parts
    // here never re-walks nested fragments. Repeated DAG doubling
    // (`f = sql`${f}${f}``) therefore rejects in O(1) per level as
    // soon as either bound is exceeded, instead of taking
    // exponential time walking the unfolded tree (the previous
    // recursive walk could not reject zero-parameter DAGs at all —
    // no parameter total ever grew — and visited 2^n nodes).
    // Enforced at construction time, before the fragment is frozen
    // or any later compile copies its parameter arrays.
    function computeFragmentCounts(parts) {
        let paramCount = 0;
        let expandedPartCount = 0;
        // R8: O(1) per direct part -- child fragments contribute
        // their cached `expandedBlobBytes` exactly like their cached
        // parameter/part counts, so DAG doubling rejects here as
        // soon as the expanded binary total exceeds the ceiling.
        let expandedBlobBytes = 0;
        for (let i = 0; i < parts.length; i++) {
            const part = parts[i];
            if (part.kind === "frag") {
                paramCount += part.fragBrand.paramCount;
                expandedPartCount += 1 + part.fragBrand.expandedPartCount;
                expandedBlobBytes += part.fragBrand.expandedBlobBytes;
            } else if (part.kind === "param") {
                paramCount += 1;
                expandedPartCount += 1;
                expandedBlobBytes += fragmentParamBlobBytes(
                    part.value,
                    0,
                    MAX_FRAGMENT_BLOB_BYTES - expandedBlobBytes,
                );
            } else if (part.kind === "raw") {
                paramCount += part.rawParams.length;
                expandedPartCount += 1;
                for (let j = 0; j < part.rawParams.length; j++) {
                    expandedBlobBytes += fragmentParamBlobBytes(
                        part.rawParams[j],
                        0,
                        MAX_FRAGMENT_BLOB_BYTES - expandedBlobBytes,
                    );
                }
            } else {
                // text / ident leaf parts.
                expandedPartCount += 1;
            }
            if (paramCount > MAX_SQL_PARAMS) {
                throw new DbError("INVALID_PARAM", "sql fragment parameter count exceeds limit");
            }
            if (expandedPartCount > MAX_FRAGMENT_PARTS) {
                throw new DbError("INVALID_PARAM", "sql fragment part count exceeds limit");
            }
            if (expandedBlobBytes > MAX_FRAGMENT_BLOB_BYTES) {
                throw new DbError(
                    "INVALID_PARAM",
                    "sql fragment expanded binary parameter bytes exceeds limit",
                );
            }
        }
        return { __proto__: null, paramCount, expandedPartCount, expandedBlobBytes };
    }

    function makeSqlFragment(parts) {
        const counts = computeFragmentCounts(parts);
        const fragBrand = {
            __proto__: null,
            kind: "sql_fragment",
            parts: dbFreeze(parts),
            compiled: null,
            previewSql: null,
            paramCount: counts.paramCount,
            expandedPartCount: counts.expandedPartCount,
            expandedBlobBytes: counts.expandedBlobBytes,
        };
        const frag = {
            __proto__: null,
            toSql(dialect) {
                if (typeof dialect !== "string") {
                    throw new DbError(
                        "INVALID_PARAM",
                        "dialect is required when calling toSql() on a standalone sql fragment",
                    );
                }
                const compiled = compileFragment(fragBrand);
                const ast = { __proto__: null, kind: "sql_fragment", segments: compiled.segments };
                return unwrap(opQueryToSql(dialect, ast, compiled.params)).value;
            },
        };
        dbDefineProperty(frag, "sql", {
            __proto__: null,
            get: () => computeFragmentPreviewSql(fragBrand),
            enumerable: true,
            configurable: false,
        });
        dbDefineProperty(frag, "params", {
            __proto__: null,
            // R7: every read returns freshly snapshotted/detached
            // values in a fresh frozen array. The compiled internal
            // parameter store (`compileFragment(...).params`, used by
            // the bound runner at execute time) is never handed out,
            // so mutating a preview value such as
            // `frag.params[0][0] = 0xff` after submitting
            // `tx.execute(frag)` cannot alter the bytes the runner
            // binds. Immutable scalars pass through
            // `snapshotParamValue` unchanged; mutable
            // Uint8Array/Date/typed-param values are cloned.
            get: () => {
                const src = compileFragment(fragBrand).params;
                const out = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    setArrayIndex(out, i, snapshotParamValue(src[i], 0));
                }
                return dbFreeze(out);
            },
            enumerable: true,
            configurable: false,
        });
        return setBrand(dbFreeze(frag), fragBrand);
    }

    // R9 incremental fragment-bound tracker: `sql`, `sql.join`, and
    // `sql.raw` accumulate these counters part-by-part and check them
    // BEFORE snapshotting (copying) each new interpolation, so an
    // over-limit fragment rejects without allocating a single byte of
    // the copy that would exceed the bound (e.g. a second 16 MiB
    // `Uint8Array` interpolation throws before its copy is made).
    // `computeFragmentCounts` remains the final safety net at
    // `makeSqlFragment` time (it copies nothing: it only reads cached
    // child-fragment counts and `byteLength`s).
    function makeFragmentTracker() {
        return { __proto__: null, expandedBlobBytes: 0, expandedPartCount: 0, paramCount: 0 };
    }

    function checkFragmentTracker(tracker) {
        if (tracker.paramCount > MAX_SQL_PARAMS) {
            throw new DbError("INVALID_PARAM", "sql fragment parameter count exceeds limit");
        }
        if (tracker.expandedPartCount > MAX_FRAGMENT_PARTS) {
            throw new DbError("INVALID_PARAM", "sql fragment part count exceeds limit");
        }
        if (tracker.expandedBlobBytes > MAX_FRAGMENT_BLOB_BYTES) {
            throw new DbError(
                "INVALID_PARAM",
                "sql fragment expanded binary parameter bytes exceeds limit",
            );
        }
    }

    function appendFragmentPart(parts, val, tracker) {
        const brand = getBrand(val);
        if (brand !== undefined) {
            if (brand.kind === "sql_fragment") {
                if (tracker !== undefined && tracker !== null) {
                    tracker.paramCount += brand.paramCount;
                    tracker.expandedPartCount += 1 + brand.expandedPartCount;
                    tracker.expandedBlobBytes += brand.expandedBlobBytes || 0;
                    checkFragmentTracker(tracker);
                }
                arrayPush(parts, dbFreeze({ __proto__: null, kind: "frag", fragBrand: brand }));
                return;
            }
            if (brand.kind === "column") {
                if (tracker !== undefined && tracker !== null) {
                    tracker.expandedPartCount += 1;
                    checkFragmentTracker(tracker);
                }
                arrayPush(parts,
                    dbFreeze({
                        __proto__: null,
                        kind: "ident",
                        table: brand.table,
                        column: brand.column,
                    }),
                );
                return;
            }
            if (brand.kind === "table") {
                if (tracker !== undefined && tracker !== null) {
                    // 1 ident part, plus " AS " text + alias ident when
                    // the table reference carries an alias.
                    tracker.expandedPartCount += brand.ast.as !== undefined ? 3 : 1;
                    checkFragmentTracker(tracker);
                }
                arrayPush(parts,
                    dbFreeze({
                        __proto__: null,
                        kind: "ident",
                        table: brand.ast.schema,
                        column: brand.ast.name,
                    }),
                );
                if (brand.ast.as !== undefined) {
                    // Preserve the alias (DB-17): silently dropping `as` here
                    // would turn `FROM users AS u` into invalid `u.col` SQL.
                    arrayPush(parts, dbFreeze({ __proto__: null, kind: "text", text: " AS " }));
                    arrayPush(parts,
                        dbFreeze({
                            __proto__: null,
                            kind: "ident",
                            table: undefined,
                            column: brand.ast.as,
                        }),
                    );
                }
                return;
            }
        }
        if (tracker !== undefined && tracker !== null) {
            // R9 pre-copy bound: measure this interpolation FIRST and
            // throw immediately if it would exceed the 16 MiB expanded
            // blob ceiling (or the param/part ceilings) — BEFORE
            // `snapshotParamValue` allocates its copy below.
            tracker.expandedBlobBytes += fragmentParamBlobBytes(
                val,
                0,
                MAX_FRAGMENT_BLOB_BYTES - tracker.expandedBlobBytes,
            );
            tracker.paramCount += 1;
            tracker.expandedPartCount += 1;
            checkFragmentTracker(tracker);
        }
        // Snapshot mutable interpolations at fragment construction
        // time: mutating a caller Uint8Array/Date after building the
        // fragment (but before executing it) must not change its
        // bound parameters.
        arrayPush(parts, dbFreeze({ __proto__: null, kind: "param", value: snapshotParamValue(val, 0) }));
    }

    function sql(strings, ...values) {
        if (!isPlainArray(strings) || strings.length === 0) {
            throw new DbError("INVALID_PARAM", "sql must be called as a tagged template literal");
        }
        if (values.length > MAX_SQL_PARAMS) {
            throw new DbError("INVALID_PARAM", "sql fragment parameter count exceeds limit");
        }
        const parts = [];
        // R9: incremental pre-copy bounds (see `appendFragmentPart`).
        const tracker = makeFragmentTracker();
        for (let i = 0; i < strings.length; i++) {
            const text = readDenseArrayElement(
                strings,
                i,
                "sql template strings must be a dense string array",
            );
            if (typeof text !== "string") {
                throw new DbError("INVALID_PARAM", "sql template strings must be strings");
            }
            if (text.length > 0) {
                tracker.expandedPartCount += 1;
                checkFragmentTracker(tracker);
                arrayPush(parts, dbFreeze({ __proto__: null, kind: "text", text }));
            }
            if (i < values.length) {
                appendFragmentPart(parts, values[i], tracker);
            }
        }
        return makeSqlFragment(parts);
    }

    function makeTypedParam(type, value) {
        // R13 pre-copy validation: measure the payload's byte length
        // BEFORE `snapshotParamValue` allocates its copy below.
        // A `uuid` binary payload must be exactly 16 bytes; any
        // binary/string payload over the aggregate bind cap rejects
        // here without a fresh `Uint8Array` ever being allocated.
        const payloadByteLen = genuineUint8ByteLength(value);
        if (payloadByteLen !== null) {
            if (type === "uuid" && payloadByteLen !== 16) {
                throw new DbError(
                    "INVALID_PARAM",
                    "uuid parameter must be exactly 16 bytes",
                );
            }
            if (payloadByteLen > MAX_BIND_BYTES) {
                throw new DbError(
                    "INVALID_PARAM",
                    "binary parameter byte length exceeds limit",
                );
            }
        } else if (
            typeof value === "string" &&
            utf8ByteLengthCapped(value, MAX_BIND_BYTES) > MAX_BIND_BYTES
        ) {
            throw new DbError(
                "INVALID_PARAM",
                "string parameter byte length exceeds limit",
            );
        }
        const obj = dbFreeze({
            __proto__: null,
            __vaelDbKind: "typed_param",
            type,
            // Snapshot the (possibly mutable) payload now — e.g. a
            // `Date` the caller mutates after `sql.date(d)` must not
            // change the typed value built here. Depth 1 marks
            // typed-payload context: a genuine `Date` payload is
            // cloned here (a bare `Date` parameter at depth 0 is
            // rejected, exactly as the native bind rejected it).
            value: snapshotParamValue(value, 1),
        });
        // R11: track every genuine `param.*` wrapper in the private
        // `WeakSet` at construction (frozen above with exactly the
        // schema keys), so recognition later is O(1) membership
        // with zero key enumeration.
        markBrandedTypedParam(obj);
        return setBrand(obj, dbFreeze({ __proto__: null, kind: "typed_param" }));
    }

    dbDefineProperty(sql, "ident", {
        __proto__: null,
        value: (name) => {
            if (typeof name !== "string") {
                throw new DbError("INVALID_PARAM", "sql.ident name must be a string");
            }
            return col(name);
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "col", {
        __proto__: null,
        value: (tableName, colName) => col(tableName, colName),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "raw", {
        __proto__: null,
        value: (text, rawParams) => {
            if (typeof text !== "string") {
                throw new DbError("INVALID_PARAM", "sql.raw text must be a string");
            }
            if (
                rawParams !== undefined &&
                !opIsProxy(rawParams) &&
                dbIsArray(rawParams) &&
                rawParams.length > MAX_SQL_PARAMS
            ) {
                throw new DbError("INVALID_PARAM", "sql fragment parameter count exceeds limit");
            }
            let params;
            if (rawParams === undefined) {
                params = dbFreeze([]);
            } else {
                const raw = readDenseArray(rawParams, "sql.raw params must be a dense data array");
                const snapped = new Array(raw.length);
                // R9 incremental pre-copy bound: measure each raw
                // param BEFORE snapshotting it, throwing immediately
                // if the running expanded blob total would exceed
                // 16 MiB — before that param's copy is allocated. The
                // single `raw` part itself counts as one expanded part.
                const tracker = makeFragmentTracker();
                tracker.expandedPartCount += 1;
                for (let i = 0; i < raw.length; i++) {
                    tracker.expandedBlobBytes += fragmentParamBlobBytes(
                        raw[i],
                        0,
                        MAX_FRAGMENT_BLOB_BYTES - tracker.expandedBlobBytes,
                    );
                    tracker.paramCount += 1;
                    checkFragmentTracker(tracker);
                    setArrayIndex(snapped, i, snapshotParamValue(raw[i], 0));
                }
                params = dbFreeze(snapped);
            }
            return makeSqlFragment([
                dbFreeze({
                    __proto__: null,
                    kind: "raw",
                    sql: text,
                    rawParams: params,
                }),
            ]);
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "join", {
        __proto__: null,
        value: (parts, separator = ", ") => {
            if (!opIsProxy(parts) && dbIsArray(parts) && parts.length > MAX_SQL_PARAMS) {
                throw new DbError("INVALID_PARAM", "sql fragment parameter count exceeds limit");
            }
            const rawParts = readDenseArray(parts, "sql.join parts must be a dense data array");
            if (typeof separator !== "string") {
                throw new DbError("INVALID_PARAM", "sql.join separator must be a string");
            }
            const outParts = [];
            // R9: incremental pre-copy bounds flow through
            // `appendFragmentPart` (child fragments contribute their
            // cached totals; direct params are measured before copying).
            const tracker = makeFragmentTracker();
            for (let i = 0; i < rawParts.length; i++) {
                if (i > 0 && separator.length > 0) {
                    tracker.expandedPartCount += 1;
                    checkFragmentTracker(tracker);
                    arrayPush(outParts, dbFreeze({ __proto__: null, kind: "text", text: separator }));
                }
                appendFragmentPart(outParts, rawParts[i], tracker);
            }
            return makeSqlFragment(outParts);
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "uuid", {
        __proto__: null,
        value: (v) => makeTypedParam("uuid", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "date", {
        __proto__: null,
        value: (v) => makeTypedParam("date", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "timestamp", {
        __proto__: null,
        value: (v) => makeTypedParam("timestamp", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "timestampTz", {
        __proto__: null,
        value: (v) => makeTypedParam("timestampTz", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "decimal", {
        __proto__: null,
        value: (v) => makeTypedParam("decimal", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "json", {
        __proto__: null,
        value: (v) => {
            if (v === undefined) {
                throw new DbError("INVALID_PARAM", "sql.json value cannot be undefined");
            }
            let encoded;
            try {
                encoded = dbJsonStringify(v);
            } catch {
                throw new DbError("INVALID_PARAM", "sql.json value could not be serialized");
            }
            if (typeof encoded !== "string") {
                throw new DbError("INVALID_PARAM", "sql.json value could not be serialized");
            }
            return makeTypedParam("json", encoded);
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });

    function mapCompareOp(op) {
        switch (op) {
            case "=":
            case "==":
            case "eq":
                return "eq";
            case "!=":
            case "<>":
            case "ne":
                return "ne";
            case "<":
            case "lt":
                return "lt";
            case "<=":
            case "le":
            case "lte":
                return "lte";
            case ">":
            case "gt":
                return "gt";
            case ">=":
            case "ge":
            case "gte":
                return "gte";
            case "like":
                return "like";
            case "notLike":
                return "notLike";
            case "ilike":
            case "iLike":
                return "ilike";
            case "notIlike":
            case "notILike":
                return "notIlike";
            default:
                throw new DbError("INVALID_PARAM", "unsupported comparison operator");
        }
    }

    function makeBinaryRecipe(op, lhs, rhs, lhsIsColumn = true, rhsIsColumn = false) {
        if (!rhsIsColumn && rhs === null && (op === "eq" || op === "ne")) {
            // `col = NULL` is UNKNOWN for every row (DB-08); a literal null
            // operand to eq/ne means IS [NOT] NULL, matching set()/whereNull().
            return dbFreeze({
                __proto__: null,
                tag: "unary",
                kind: op === "eq" ? "isNull" : "isNotNull",
                expr: lhsIsColumn ? toColumnExprRecipe(lhs) : toValueExprRecipe(lhs),
            });
        }
        return dbFreeze({
            __proto__: null,
            tag: "binary",
            op,
            left: lhsIsColumn ? toColumnExprRecipe(lhs) : toValueExprRecipe(lhs),
            right: rhsIsColumn ? toColumnExprRecipe(rhs) : toValueExprRecipe(rhs),
        });
    }

    function makeNaryRecipe(kind, predicates) {
        const items = new Array(predicates.length);
        for (let i = 0; i < predicates.length; i++) {
            setArrayIndex(items, i, toColumnExprRecipe(predicates[i]));
        }
        return dbFreeze({ __proto__: null, tag: "nary", kind, items: dbFreeze(items) });
    }

    function makeInRecipe(lhs, valuesOrSubquery, negated) {
        const expr = toColumnExprRecipe(lhs);
        const brand = getBrand(valuesOrSubquery);
        if (brand !== undefined && brand.kind === "select_builder") {
            return dbFreeze({
                __proto__: null,
                tag: "inSubquery",
                expr,
                subBrand: brand,
                negated,
            });
        }
        const rawVals = readDenseArray(
            valuesOrSubquery,
            "inList values must be a dense data array or SelectBuilder",
        );
        const list = new Array(rawVals.length);
        for (let i = 0; i < rawVals.length; i++) {
            setArrayIndex(list, i, toValueExprRecipe(rawVals[i]));
        }
        return dbFreeze({
            __proto__: null,
            tag: "in",
            expr,
            list: dbFreeze(list),
            negated,
        });
    }

    const exprBuilder = dbFreeze({
        __proto__: null,
        col: (a, b) => {
            const c = col(a, b);
            const brand = getBrand(c);
            return makeExpr(
                dbFreeze({ __proto__: null, tag: "col", table: brand.table, column: brand.column }),
            );
        },
        lit: (v) => makeExpr(dbFreeze({ __proto__: null, tag: "val", value: snapshotParamValue(v, 0) })),
        val: (v) => makeExpr(dbFreeze({ __proto__: null, tag: "val", value: snapshotParamValue(v, 0) })),
        null: () => makeExpr(dbFreeze({ __proto__: null, tag: "null" })),
        excluded: (column) => {
            if (typeof column !== "string") {
                throw new DbError("INVALID_PARAM", "excluded column must be a string");
            }
            return makeExpr(dbFreeze({ __proto__: null, tag: "excluded", column }));
        },
        eq: (lhs, rhs) => makeExpr(makeBinaryRecipe("eq", lhs, rhs)),
        ne: (lhs, rhs) => makeExpr(makeBinaryRecipe("ne", lhs, rhs)),
        lt: (lhs, rhs) => makeExpr(makeBinaryRecipe("lt", lhs, rhs)),
        lte: (lhs, rhs) => makeExpr(makeBinaryRecipe("lte", lhs, rhs)),
        le: (lhs, rhs) => makeExpr(makeBinaryRecipe("lte", lhs, rhs)),
        gt: (lhs, rhs) => makeExpr(makeBinaryRecipe("gt", lhs, rhs)),
        gte: (lhs, rhs) => makeExpr(makeBinaryRecipe("gte", lhs, rhs)),
        ge: (lhs, rhs) => makeExpr(makeBinaryRecipe("gte", lhs, rhs)),
        like: (lhs, pattern) => makeExpr(makeBinaryRecipe("like", lhs, pattern)),
        notLike: (lhs, pattern) => makeExpr(makeBinaryRecipe("notLike", lhs, pattern)),
        iLike: (lhs, pattern) => makeExpr(makeBinaryRecipe("ilike", lhs, pattern)),
        ilike: (lhs, pattern) => makeExpr(makeBinaryRecipe("ilike", lhs, pattern)),
        notILike: (lhs, pattern) => makeExpr(makeBinaryRecipe("notIlike", lhs, pattern)),
        notIlike: (lhs, pattern) => makeExpr(makeBinaryRecipe("notIlike", lhs, pattern)),
        inList: (lhs, values) => makeExpr(makeInRecipe(lhs, values, false)),
        in: (lhs, values) => makeExpr(makeInRecipe(lhs, values, false)),
        notInList: (lhs, values) => makeExpr(makeInRecipe(lhs, values, true)),
        notIn: (lhs, values) => makeExpr(makeInRecipe(lhs, values, true)),
        isNull: (lhs) =>
            makeExpr(dbFreeze({ __proto__: null, tag: "unary", kind: "isNull", expr: toColumnExprRecipe(lhs) })),
        isNotNull: (lhs) =>
            makeExpr(
                dbFreeze({ __proto__: null, tag: "unary", kind: "isNotNull", expr: toColumnExprRecipe(lhs) }),
            ),
        between: (lhs, low, high) =>
            makeExpr(
                dbFreeze({
                    __proto__: null,
                    tag: "between",
                    expr: toColumnExprRecipe(lhs),
                    low: toValueExprRecipe(low),
                    high: toValueExprRecipe(high),
                    negated: false,
                }),
            ),
        notBetween: (lhs, low, high) =>
            makeExpr(
                dbFreeze({
                    __proto__: null,
                    tag: "between",
                    expr: toColumnExprRecipe(lhs),
                    low: toValueExprRecipe(low),
                    high: toValueExprRecipe(high),
                    negated: true,
                }),
            ),
        and: (...predicates) => makeExpr(makeNaryRecipe("and", predicates)),
        or: (...predicates) => makeExpr(makeNaryRecipe("or", predicates)),
        not: (predicate) =>
            makeExpr(
                dbFreeze({ __proto__: null, tag: "unary", kind: "not", expr: toColumnExprRecipe(predicate) }),
            ),
        add: (lhs, rhs) => makeExpr(makeBinaryRecipe("add", lhs, rhs, false)),
        sub: (lhs, rhs) => makeExpr(makeBinaryRecipe("sub", lhs, rhs, false)),
        mul: (lhs, rhs) => makeExpr(makeBinaryRecipe("mul", lhs, rhs, false)),
        div: (lhs, rhs) => makeExpr(makeBinaryRecipe("div", lhs, rhs, false)),
        neg: (exprVal) =>
            makeExpr(dbFreeze({ __proto__: null, tag: "unary", kind: "neg", expr: toValueExprRecipe(exprVal) })),
        func: (name, ...args) => makeFuncExpr(name, args, false),
        countAll: () => func("COUNT", "*"),
        count: (exprVal) => (exprVal === undefined ? func("COUNT", "*") : func("COUNT", exprVal)),
        sum: (exprVal) => func("SUM", exprVal),
        avg: (exprVal) => func("AVG", exprVal),
        min: (exprVal) => func("MIN", exprVal),
        max: (exprVal) => func("MAX", exprVal),
        coalesce: (...args) => makeFuncExpr("COALESCE", args, false),
        caseWhen: (arms, elseVal) => {
            const rawArms = readDenseArray(arms, "caseWhen arms must be a dense array");
            const compiledArms = new Array(rawArms.length);
            for (let i = 0; i < rawArms.length; i++) {
                const arm = rawArms[i];
                let w;
                let t;
                if (isPlainArray(arm) && arm.length === 2) {
                    w = readDenseArrayElement(arm, 0, "caseWhen arm must be a dense [when, then]");
                    t = readDenseArrayElement(arm, 1, "caseWhen arm must be a dense [when, then]");
                } else if (isPlainObject(arm)) {
                    if (!dbHasOwn(arm, "when") || !dbHasOwn(arm, "then")) {
                        throw new DbError("INVALID_PARAM", "caseWhen arm requires when and then");
                    }
                    w = readOwnProp(arm, "when", "caseWhen arm requires when");
                    t = readOwnProp(arm, "then", "caseWhen arm requires then");
                } else {
                    throw new DbError("INVALID_PARAM", "caseWhen arm must be [when, then] or { when, then }");
                }
                setArrayIndex(compiledArms, i, [toColumnExprRecipe(w), toValueExprRecipe(t)]);
            }
            const recipe = { __proto__: null, tag: "case", arms: dbFreeze(compiledArms) };
            if (elseVal !== undefined) {
                recipe.elseRecipe = toValueExprRecipe(elseVal);
            }
            return makeExpr(dbFreeze(recipe));
        },
        exists: (subqueryBuilder) => {
            const subBrand = getBrand(subqueryBuilder);
            if (subBrand === undefined || subBrand.kind !== "select_builder") {
                throw new DbError("INVALID_PARAM", "exists() requires a SelectBuilder");
            }
            return makeExpr(dbFreeze({ __proto__: null, tag: "exists", subBrand }));
        },
        subquery: (subqueryBuilder) => {
            const subBrand = getBrand(subqueryBuilder);
            if (subBrand === undefined || subBrand.kind !== "select_builder") {
                throw new DbError("INVALID_PARAM", "subquery() requires a SelectBuilder");
            }
            return makeExpr(dbFreeze({ __proto__: null, tag: "subquery", subBrand }));
        },
        raw: (fragmentOrSql, rawParams) => {
            const existing = getBrand(fragmentOrSql);
            const frag =
                existing !== undefined && existing.kind === "sql_fragment"
                    ? fragmentOrSql
                    : sql.raw(fragmentOrSql, rawParams);
            return makeExpr(
                dbFreeze({ __proto__: null, tag: "sql_fragment", fragBrand: getBrand(frag) }),
            );
        },
        byDialect: (defaultExpr, overridesObj) => {
            const recipe = { __proto__: null, tag: "byDialect", overrides: dbFreeze([]) };
            if (defaultExpr !== undefined && defaultExpr !== null) {
                recipe.defaultRecipe = toValueExprRecipe(defaultExpr);
            }
            if (overridesObj !== undefined) {
                const entries = readOwnDataEntries(
                    overridesObj,
                    "byDialect overrides must be a plain object",
                );
                const overrides = new Array(entries.length);
                for (let i = 0; i < entries.length; i++) {
                    setArrayIndex(overrides, i, [entries[i][0], toValueExprRecipe(entries[i][1])]);
                }
                recipe.overrides = dbFreeze(overrides);
            }
            return makeExpr(dbFreeze(recipe));
        },
    });

    function resolvePredicateRecipe(args) {
        if (args.length === 1) {
            const arg = args[0];
            if (typeof arg === "function") {
                return toColumnExprRecipe(arg(exprBuilder));
            }
            const k = getKind(arg);
            if (k === "expr" || k === "sql_fragment" || k === "column") {
                return toColumnExprRecipe(arg);
            }
            if (isPlainObject(arg)) {
                const entries = readOwnDataEntries(arg, "where criteria must be a plain object");
                const items = [];
                for (let i = 0; i < entries.length; i++) {
                    const colName = entries[i][0];
                    const val = entries[i][1];
                    if (val === undefined) continue;
                    arrayPush(items, makeBinaryRecipe("eq", colName, val));
                }
                if (items.length === 0) return null;
                if (items.length === 1) return items[0];
                return dbFreeze({ __proto__: null, tag: "nary", kind: "and", items: dbFreeze(items) });
            }
            throw new DbError("INVALID_PARAM", "invalid where predicate");
        }
        if (args.length === 2) {
            return makeBinaryRecipe("eq", args[0], args[1]);
        }
        if (args.length === 3) {
            return makeBinaryRecipe(mapCompareOp(args[1]), args[0], args[2]);
        }
        throw new DbError("INVALID_PARAM", "invalid where() arguments");
    }

    function resolveGroupRecipe(fn) {
        if (typeof fn !== "function") {
            throw new dbTypeError("whereGroup callback must be a function");
        }
        const result = fn(exprBuilder);
        const brand = getBrand(result);
        if (brand === undefined || brand.kind !== "expr") {
            throw new DbError(
                "INVALID_PARAM",
                "whereGroup callback must return an eb expression (for example eb.and(...) or eb.eq(...))",
            );
        }
        return brand.recipe;
    }

    function normalizeStreamOptions(opts) {
        if (opts === undefined || opts === null) return 500;
        const entries = readOwnDataEntries(opts, "stream options must be a plain object");
        let batch = 500;
        for (let i = 0; i < entries.length; i++) {
            const k = entries[i][0];
            const v = entries[i][1];
            if (v === undefined) continue;
            if (k !== "batch") {
                throw new DbError("INVALID_PARAM", "stream options contain an unknown field");
            }
            if (!dbIsSafeInteger(v) || v < 1 || v > 100000) {
                throw new DbError(
                    "INVALID_PARAM",
                    "stream batch must be an integer between 1 and 100000",
                );
            }
            batch = v;
        }
        return batch;
    }

    const MUTATION_VERBS = new dbSet([
        "insert",
        "update",
        "delete",
        "replace",
        "create",
        "drop",
        "alter",
        "truncate",
        "grant",
        "revoke",
        "merge",
        "call",
        "pragma",
        "vacuum",
    ]);

    function fragmentIsMutation(fragBrand, dialect) {
        // Bracket-quoted identifiers (`[name]`) exist only on SQLite and
        // MSSQL. On every other dialect `[`/`]` are ordinary punctuation
        // (e.g. PostgreSQL array subscripting `arr[1][2]`), so they must
        // never enter bracket-quote mode: otherwise the closing paren of
        // a CTE body after a subscript is swallowed and a following
        // mutation verb (`WITH c AS (SELECT arr[1][2] FROM t) DELETE ...`)
        // is missed.
        const bracketQuoting = dialect === "sqlite" || dialect === "mssql";
        // DB-14: run(fragment) fetches rows, so a mutation fragment would
        // execute its write but silently lose rowsAffected. Classify the
        // leading verb (including WITH ... <verb>) and reject mutations so
        // callers use execute(), which reports rowsAffected.
        //
        // R2: walk ALL text/raw segments (not just up to the first
        // interpolated identifier/parameter). Interpolated identifiers and
        // parameters are opaque `#` tokens, string literals and comments
        // are skipped with state carried across segment boundaries, and
        // parenthesized CTE bodies are depth-tracked by the parser below --
        // so `WITH ${sql.ident("x")} AS (SELECT 1) UPDATE ...` is detected.
        const compiled = compileFragment(fragBrand);
        const tokens = [];
        let quote = null;
        let bracketQuote = false;
        let lineComment = false;
        let blockComment = false;
        function scanText(text) {
            for (let i = 0; i < text.length; i++) {
                const ch = text[i];
                if (lineComment) {
                    if (ch === "\n") lineComment = false;
                    continue;
                }
                if (blockComment) {
                    if (ch === "*" && text[i + 1] === "/") {
                        blockComment = false;
                        i++;
                    }
                    continue;
                }
                if (bracketQuote) {
                    // SQLite/MSSQL bracket-quoted identifier: `]]` is an
                    // escaped `]`; parentheses inside must not count
                    // toward CTE paren depth.
                    if (ch === "]") {
                        if (text[i + 1] === "]") {
                            i++;
                            continue;
                        }
                        bracketQuote = false;
                    }
                    continue;
                }
                if (quote !== null) {
                    if (ch === quote) {
                        if (text[i + 1] === quote) {
                            i++;
                            continue;
                        }
                        quote = null;
                    }
                    continue;
                }
                if (ch === "-" && text[i + 1] === "-") {
                    lineComment = true;
                    i++;
                } else if (ch === "/" && text[i + 1] === "*") {
                    blockComment = true;
                    i++;
                } else if (ch === "[" && bracketQuoting) {
                    bracketQuote = true;
                    arrayPush(tokens, "#");
                } else if (ch === "'" || ch === '"' || ch === "`") {
                    quote = ch;
                    arrayPush(tokens, "#");
                } else if (ch === "(" || ch === ")" || ch === ",") {
                    arrayPush(tokens, ch);
                } else if ((ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || ch === "_") {
                    let end = i + 1;
                    while (end < text.length) {
                        const c = text[end];
                        if (
                            (c >= "a" && c <= "z") ||
                            (c >= "A" && c <= "Z") ||
                            (c >= "0" && c <= "9") ||
                            c === "_" ||
                            c === "$"
                        ) {
                            end++;
                        } else break;
                    }
                    arrayPush(tokens, stringToLowerCase(stringSlice(text, i, end)));
                    i = end - 1;
                }
            }
        }
        for (let si = 0; si < compiled.segments.length; si++) {
            const seg = compiled.segments[si];
            if (seg.kind === "text") {
                scanText(seg.text);
            } else if (seg.kind === "raw") {
                scanText(seg.sql);
            } else if (quote === null && !bracketQuote && !lineComment && !blockComment) {
                // Interpolated identifier/parameter outside any literal.
                arrayPush(tokens, "#");
            }
        }
        let idx = 0;
        while (tokens[idx] === "(") idx++;
        if (idx >= tokens.length) return false;
        if (tokens[idx] !== "with") return MUTATION_VERBS.has(tokens[idx]);
        idx++;
        if (tokens[idx] === "recursive") idx++;
        for (;;) {
            idx++; // CTE name
            if (tokens[idx] === "(") {
                let depth = 0;
                while (idx < tokens.length) {
                    if (tokens[idx] === "(") depth++;
                    else if (tokens[idx] === ")") {
                        depth--;
                        if (depth === 0) {
                            idx++;
                            break;
                        }
                    }
                    idx++;
                }
            }
            if (tokens[idx] === "as") idx++;
            if (tokens[idx] === "materialized") idx++;
            else if (tokens[idx] === "not") idx += 2;
            if (tokens[idx] === "(") {
                let depth = 0;
                while (idx < tokens.length) {
                    if (tokens[idx] === "(") {
                        depth++;
                    } else if (tokens[idx] === ")") {
                        depth--;
                        if (depth === 0) {
                            idx++;
                            break;
                        }
                    }
                    idx++;
                }
            }
            if (tokens[idx] === ",") {
                idx++;
                continue;
            }
            break;
        }
        return idx < tokens.length && MUTATION_VERBS.has(tokens[idx]);
    }

    function buildWhereAst(whereChain, params) {
        if (whereChain === null) return null;
        const entries = flattenChain(whereChain);
        let current = null;
        let groupKind = null;
        let groupItems = null;
        for (let i = 0; i < entries.length; i++) {
            const entry = entries[i];
            if (entry.pred === null) continue;
            const compiled = compileRecipe(entry.pred, params, 0);
            if (current === null && groupItems === null) {
                current = compiled;
            } else if (groupItems === null) {
                groupKind = entry.mode;
                groupItems = [current, compiled];
                current = null;
            } else if (groupKind === entry.mode) {
                arrayPush(groupItems, compiled);
            } else {
                current = dbFreeze({
                    __proto__: null,
                    kind: groupKind,
                    items: dbFreeze(groupItems),
                });
                groupKind = entry.mode;
                groupItems = [current, compiled];
                current = null;
            }
        }
        if (groupItems !== null) {
            return dbFreeze({
                __proto__: null,
                kind: groupKind,
                items: dbFreeze(groupItems),
            });
        }
        return current;
    }

    function normalizeOptions(opts) {
        if (opts === undefined || opts === null) return undefined;
        const entries = readOwnDataEntries(opts, "query options must be a plain object");
        const out = { __proto__: null };
        for (let i = 0; i < entries.length; i++) {
            const k = entries[i][0];
            const v = entries[i][1];
            if (v === undefined) continue;
            if (k === "unusedParams") {
                if (v !== "error" && v !== "ignore") {
                    throw new DbError(
                        "INVALID_PARAM",
                        'query options.unusedParams must be "error" or "ignore"',
                    );
                }
                out[k] = v;
                continue;
            }
            if (k !== "maxRows" && k !== "maxBytes" && k !== "timeoutMs") {
                throw new DbError("INVALID_PARAM", "query options contain an unknown field");
            }
            out[k] = v;
        }
        return dbFreeze(out);
    }

    function mergeOptions(baseOpts, overrideOpts) {
        const normOverride = normalizeOptions(overrideOpts);
        if (baseOpts === undefined) return normOverride;
        if (normOverride === undefined) return baseOpts;
        const merged = { __proto__: null };
        if (dbHasOwn(baseOpts, "maxRows")) merged.maxRows = baseOpts.maxRows;
        if (dbHasOwn(baseOpts, "maxBytes")) merged.maxBytes = baseOpts.maxBytes;
        if (dbHasOwn(baseOpts, "timeoutMs")) merged.timeoutMs = baseOpts.timeoutMs;
        if (dbHasOwn(baseOpts, "unusedParams")) merged.unusedParams = baseOpts.unusedParams;
        if (dbHasOwn(normOverride, "maxRows")) merged.maxRows = normOverride.maxRows;
        if (dbHasOwn(normOverride, "maxBytes")) merged.maxBytes = normOverride.maxBytes;
        if (dbHasOwn(normOverride, "timeoutMs")) merged.timeoutMs = normOverride.timeoutMs;
        if (dbHasOwn(normOverride, "unusedParams")) merged.unusedParams = normOverride.unusedParams;
        return dbFreeze(merged);
    }

    // Deep-snapshot one mutable parameter value. ONLY these values
    // are accepted: null, boolean, number, bigint, string
    // (immutable, passed through), genuine `Uint8Array` (internal-
    // slot check -> deep copy), or a genuine branded typed
    // parameter (`isBrandedTypedParam`: private `WeakSet`
    // membership, O(1) -> rebuild a frozen branded snapshot
    // copying ONLY its `value` payload recursively). EVERY other
    // value — `undefined` (rejected, never normalized, exactly as
    // the pre-existing bad-parameter tests require), symbols,
    // functions, arrays, proxies, bare `Date` at depth 0, and
    // every unbranded object including forged
    // `{ __vaelDbKind: "typed_param", ... }` wrappers (plain,
    // accessor-kind, or extra-property) — rejects IMMEDIATELY
    // with `DbError("INVALID_PARAM", ...)` here, at snapshot /
    // fragment construction time, so no mutable unsupported
    // object is ever retained by reference. `depth > 0` marks
    // typed-parameter payload context (`makeTypedParam` calls
    // with depth 1; branded rebuilds recurse at depth+1): there
    // a genuine `Date` payload (`sql.date`/`sql.timestamp`) is
    // cloned via the captured `Date`/`getTime`.
    function snapshotParamValue(value, depth) {
        if (value === null) return value;
        const valueType = typeof value;
        if (valueType === "string") {
            // R13: an over-cap string rejects on its exact UTF-8 byte
            // length before any downstream copy/bind of its bytes.
            if (utf8ByteLengthCapped(value, MAX_BIND_BYTES) > MAX_BIND_BYTES) {
                throw new DbError(
                    "INVALID_PARAM",
                    "string parameter byte length exceeds limit",
                );
            }
            return value;
        }
        if (
            valueType === "boolean" ||
            valueType === "number" ||
            valueType === "bigint"
        ) {
            return value;
        }
        if (valueType !== "object" || opIsProxy(value)) {
            throw new DbError(
                "INVALID_PARAM",
                "parameter values must be null, boolean, finite number, bigint, string, Uint8Array, or typed parameter",
            );
        }
        // Genuine-`Uint8Array` check via ONLY the bootstrap-captured
        // `%TypedArray%` `Symbol.toStringTag` getter (internal slot):
        // it returns `"Uint8Array"` solely for genuine instances
        // (cross-realm safe, zero prototype/getter dispatch, spoofed
        // own `Symbol.toStringTag`/`Symbol.iterator` ignored, and
        // `undefined` for non-typed-array spoofs).
        let tag;
        try {
            tag = dbReflectApply(dbTypedArrayToStringTagGet, value, []);
        } catch {
            tag = undefined;
        }
        if (tag === "Uint8Array") {
            // R7: snapshot by calling the captured
            // `Uint8Array.prototype.set` DIRECTLY on the genuine
            // source view. Both operands are genuine TypedArrays,
            // so `SetTypedArrayFromTypedArray` uses internal slots
            // ONLY (zero prototype/iterator lookups) and explicitly
            // throws a `TypeError` for detached or out-of-bounds
            // resizable-`ArrayBuffer` views. Reconstructing
            // `new dbUint8Array(buf, off, len)` instead would be
            // WRONG for those views: on V8 an out-of-bounds view
            // reports `byteOffset === 0`/`byteLength === 0`, silently
            // turning an invalid view into an empty blob. The
            // `TypeError` is deliberately NOT caught: it propagates
            // (a synchronous throw at binding time, a rejection from
            // async tx terminals) instead of falling through to a
            // native bind of an empty/detached value.
            const len = dbReflectApply(dbTypedArrayByteLengthGet, value, []);
            // R13: reject an over-cap binary payload on its measured
            // byte length BEFORE allocating/copying the fresh copy.
            if (len > MAX_BIND_BYTES) {
                throw new DbError(
                    "INVALID_PARAM",
                    "binary parameter byte length exceeds limit",
                );
            }
            const copy = new dbUint8Array(len);
            dbReflectApply(dbUint8Set, copy, [value]);
            return copy;
        }
        // Genuine-`Date` brand check via ONLY the captured
        // `Date.prototype.getTime` internal-slot brand check: it
        // throws for every non-Date (including tag spoofs). A
        // genuine Date is a supported value ONLY as a typed-
        // parameter payload (depth > 0); a bare Date parameter is
        // rejected here exactly as the native bind rejected it.
        let dateTime;
        let isDate = false;
        try {
            dateTime = dbReflectApply(dbDateGetTime, value, []);
            isDate = true;
        } catch {
            // Not a genuine Date: fall through to wrapper handling.
        }
        if (isDate) {
            if (depth > 0) return new dbDate(dateTime);
            throw new DbError(
                "INVALID_PARAM",
                "parameter values must be null, boolean, finite number, bigint, string, Uint8Array, or typed parameter (use sql.date(...) for Date values)",
            );
        }
        if (depth > 8) {
            throw new DbError("INVALID_PARAM", "typed parameter nesting exceeds limit");
        }
        // Typed-parameter wrappers ONLY when genuinely branded:
        // private `WeakSet` membership (O(1), no property reads).
        // The wrapper (and its payload, via recursion) is rebuilt
        // in a fresh frozen null-prototype object, so mutating
        // the caller's wrapper or its mutable payload after the
        // call cannot affect the queued bound value. Every other
        // object rejects here, immediately, before any copy.
        if (!isBrandedTypedParam(value)) {
            throw new DbError(
                "INVALID_PARAM",
                "typed parameter must be created via sql.uuid, sql.date, sql.timestamp, sql.timestampTz, sql.decimal, or sql.json",
            );
        }
        if (!isPlainObject(value)) {
            throw new DbError("INVALID_PARAM", "typed parameter must be a plain object");
        }
        // O(1) strict schema read (see
        // `readTypedParamSchemaDescs`): three descriptor probes
        // only, zero enumeration. Only `value` is recursed into.
        const schemaDescs = readTypedParamSchemaDescs(value);
        // R13 defense in depth: a branded `uuid` wrapper whose binary
        // payload is not exactly 16 bytes rejects BEFORE the payload
        // recursion below copies it (`makeTypedParam` enforces the
        // same constraint at construction).
        if (
            schemaDescs[1] !== undefined &&
            schemaDescs[1].value === "uuid" &&
            schemaDescs[2] !== undefined
        ) {
            const payloadLen = genuineUint8ByteLength(schemaDescs[2].value);
            if (payloadLen !== null && payloadLen !== 16) {
                throw new DbError(
                    "INVALID_PARAM",
                    "uuid parameter must be exactly 16 bytes",
                );
            }
        }
        const out = dbCreate(null);
        const schemaKeys = ["__vaelDbKind", "type", "value"];
        for (let i = 0; i < schemaKeys.length; i++) {
            const desc = schemaDescs[i];
            if (desc === undefined) continue;
            dbDefineProperty(out, schemaKeys[i], {
                __proto__: null,
                value:
                    i === 2
                        ? snapshotParamValue(desc.value, depth + 1)
                        : desc.value,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        const frozen = dbFreeze(out);
        // A snapshot rebuilt from a BRANDED wrapper is itself a
        // genuine wrapper (fresh frozen null-prototype object
        // with exactly the validated schema keys and a detached
        // payload), so track it in the `WeakSet` too — later
        // re-snapshots (fragment previews, execution binds) then
        // hit the O(1) fast path.
        markBrandedTypedParam(frozen);
        return frozen;
    }

    // Synchronously snapshot caller-owned `params` (positional array or
    // named plain object) at call time, before any queueing: a caller
    // that mutates/reuses the array or object (or a mutable parameter
    // value inside it) after the call must not change what an
    // already-queued transaction operation executes. Copies go through
    // own-data descriptors into fresh containers, so inherited
    // prototype getters/setters cannot interfere either. The
    // `MAX_SQL_PARAMS` cap is enforced BEFORE any positional array or
    // named object is allocated/copied. Anything else
    // (non-array/non-plain-object containers such as strings,
    // numbers, Maps/Sets, Dates, or class instances) rejects here
    // with a validation `DbError` (R14) instead of passing through
    // to the underlying op; only undefined/null pass through.
    function snapshotParamsInput(params) {
        if (params === undefined || params === null) return params;
        // R15: reject proxies (incl. revoked) BEFORE `dbIsArray`,
        // which throws a raw TypeError on a revoked proxy.
        if (opIsProxy(params)) {
            throw new DbError("INVALID_PARAM", "parameters must not be a Proxy");
        }
        if (dbIsArray(params)) {
            if (!opIsProxy(params)) {
                const len = params.length;
                if (typeof len === "number" && len > MAX_SQL_PARAMS) {
                    throw new DbError("INVALID_PARAM", "positional parameter count exceeds limit");
                }
            }
            const raw = readDenseArray(params, "positional parameters must be a dense data array");
            // R13 aggregate pre-copy bound: measure every parameter's
            // byte contribution FIRST (shared references count once
            // per occurrence, by measured length, copying nothing);
            // an over-budget bind throws before ANY payload copy.
            let aggregateBytes = 0;
            for (let i = 0; i < raw.length; i++) {
                aggregateBytes += paramValueByteLength(raw[i], 0, MAX_BIND_BYTES - aggregateBytes);
                if (aggregateBytes > MAX_BIND_BYTES) {
                    throw new DbError(
                        "INVALID_PARAM",
                        "aggregate parameter bytes exceed aggregate bind byte limit",
                    );
                }
            }
            const out = new Array(raw.length);
            for (let i = 0; i < raw.length; i++) {
                setArrayIndex(out, i, snapshotParamValue(raw[i], 0));
            }
            return out;
        }
        if (isPlainObject(params)) {
            const keys = dbKeys(params);
            if (keys.length > MAX_SQL_PARAMS) {
                throw new DbError("INVALID_PARAM", "named parameter count exceeds limit");
            }
            // R13 aggregate pre-copy bound for named binds: collect
            // the raw values first, measure the aggregate byte
            // contribution copying nothing, and only then snapshot.
            const namedEntries = new Array(keys.length);
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                const desc = dbGetOwnPropDesc(params, key);
                if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
                    throw new DbError("INVALID_PARAM", "named parameters must be a plain object");
                }
                setArrayIndex(namedEntries, i, [key, desc.value]);
            }
            let aggregateBytes = 0;
            for (let i = 0; i < namedEntries.length; i++) {
                aggregateBytes += paramValueByteLength(namedEntries[i][1], 0, MAX_BIND_BYTES - aggregateBytes);
                if (aggregateBytes > MAX_BIND_BYTES) {
                    throw new DbError(
                        "INVALID_PARAM",
                        "aggregate parameter bytes exceed aggregate bind byte limit",
                    );
                }
            }
            const out = dbCreate(null);
            for (let i = 0; i < namedEntries.length; i++) {
                dbDefineProperty(out, namedEntries[i][0], {
                    __proto__: null,
                    value: snapshotParamValue(namedEntries[i][1], 0),
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
            return out;
        }
        // R14: unrecognized non-array/non-plain-object containers
        // (strings, numbers, Maps/Sets, Dates, class instances,
        // functions, ...) reject cleanly here with a validation
        // DbError instead of passing through to the native op.
        throw new DbError(
            "INVALID_PARAM",
            "parameters must be undefined, null, an array, or a plain object",
        );
    }

    function parseReturningNodes(args) {
        if (args.length === 1 && opIsProxy(args[0])) {
            throw new DbError("INVALID_PARAM", "returning list must not be a Proxy");
        }
        const list =
            args.length === 1 && dbIsArray(args[0])
                ? readDenseArray(args[0], "returning list must be a dense data array")
                : args;
        const items = new Array(list.length);
        for (let i = 0; i < list.length; i++) {
            setArrayIndex(items, i, dbFreeze({ __proto__: null, kind: "expr", recipe: toColumnExprRecipe(list[i]) }));
        }
        return items;
    }

    function compileReturningAst(itemNodes, params) {
        if (itemNodes.length === 0) return dbFreeze([]);
        const out = new Array(itemNodes.length);
        for (let i = 0; i < itemNodes.length; i++) {
            const node = itemNodes[i];
            if (node.kind === "star") {
                setArrayIndex(out, i, dbFreeze({ __proto__: null, kind: "star" }));
            } else {
                setArrayIndex(
                    out,
                    i,
                    dbFreeze({
                        __proto__: null,
                        kind: "expr",
                        expr: compileRecipe(node.recipe, params, 0),
                    }),
                );
            }
        }
        return dbFreeze(out);
    }

    // --- Transaction operation queue (R3, scoped in R4) -----------------
    // Each tx handle owns a scope: operations on that handle
    // serialize FIFO on the scope's mutex. A public `tx.savepoint(fn)` holds the
    // parent scope's slot for the whole savepoint duration, while the
    // child `sp` handle gets a fresh child scope -- so operations on `sp`
    // (including nested `sp.savepoint(...)`) never deadlock against the
    // held parent slot, concurrent operations on the parent handle queue
    // BEHIND the savepoint instead of interleaving into it (and being
    // rolled back by a failing savepoint), and a chunked insert holds its
    // slot for the whole implicit-savepoint duration so a concurrent
    // sibling waits until that savepoint commits or rolls back.
    // Array-backed async FIFO mutex (R6). The previous chained-tail
    // design could leave a waiter suspended forever on a scope whose
    // slot holder was itself waiting on a queued operation behind
    // that slot (a cycle through an unawaited nested savepoint), with
    // no way to settle the suspended caller. Here each scope tracks
    // its waiters explicitly, so `abortScope` can reject every
    // suspended caller IMMEDIATELY — even while the slot holder is
    // blocked — and cascades to nested child scopes. Waiter promises
    // are constructed ONLY through the bootstrap-captured `dbPromise`
    // constructor; no mutable Promise statics or prototype hooks are
    // read anywhere in this machinery.
    function makeTxScope() {
        // `accepting` rejects NEW submissions at call time (submit-time
        // `ensureAccepting`); `closed` rejects already-queued
        // operations when they finally run (`ensureOpen` re-check in
        // queued closures, plus the re-check inside `enqueueTxOp`).
        // In the normal savepoint-child flow `closed` is set only
        // after the scope has been drained, so already-queued child
        // operations still complete during the drain that precedes
        // RELEASE/ROLLBACK TO; `abortScope` is the only path that
        // sets it early, and it simultaneously rejects every waiter.
        // `pendingChildSavepoints` counts public savepoints
        // SUBMITTED on this scope that have not settled yet (R7:
        // incremented synchronously in `savepoint()` before the
        // savepoint is queued, decremented in its `finally`), and
        // `childScopes` lists their scopes so aborts cascade down.
        // `abortedByAncestor` (R7) is set by `abortScope` on every
        // scope it visits: an inner savepoint whose child scope was
        // aborted by an ancestor rollback/release must SKIP its own
        // native RELEASE / ROLLBACK TO, because the ancestor already
        // owns (and performed) that LIFO cleanup.
        // `activeLeafOp` (R8) is the single currently-executing
        // NON-savepoint native operation promise on this scope (a
        // leaf execute/query/queryOne or one chunk step), set by the
        // pump for leaf waiters and around chunk steps, and cleared
        // when that operation settles. It is NEVER set around nested
        // savepoint bodies: an ancestor that aborts this scope awaits
        // it before its ROLLBACK TO so an already-started native
        // write completes (and is rolled back) instead of landing
        // after the rollback.
        return {
            __proto__: null,
            running: false,
            waiters: [],
            accepting: true,
            closed: false,
            pendingChildSavepoints: 0,
            childScopes: [],
            abortedByAncestor: false,
            abortError: null,
            activeLeafOp: null,
        };
    }

    function removeArrayItem(arr, item) {
        for (let i = 0; i < arr.length; i++) {
            if (arr[i] === item) {
                for (let j = i; j < arr.length - 1; j++) {
                    setArrayIndex(arr, j, arr[j + 1]);
                }
                arrayPop(arr);
                return;
            }
        }
    }

    function registerChildScope(parentScope, childScope) {
        setArrayIndex(parentScope.childScopes, parentScope.childScopes.length, childScope);
    }

    function unregisterChildScope(parentScope, childScope) {
        removeArrayItem(parentScope.childScopes, childScope);
    }

    // Abort a scope: stop accepting new work, mark it closed, mark
    // it (and, cascading, every nested child scope)
    // `abortedByAncestor`, and reject every NON-STARTED waiter right
    // now (its queued closure never runs). A started waiter has
    // already been popped by `pumpScope` and settles through the
    // pump when its operation finishes, so it is never rejected
    // twice. The pump itself is unaffected: it finds the drained
    // waiter list on its next iteration and resets `running`.
    function abortScope(scope, err) {
        if (scope === undefined || scope === null) return;
        scope.accepting = false;
        scope.closed = true;
        scope.abortedByAncestor = true;
        scope.abortError = err;
        const waiters = scope.waiters;
        scope.waiters = [];
        for (let i = 0; i < waiters.length; i++) {
            const waiter = waiters[i];
            if (
                waiter !== undefined &&
                waiter !== null &&
                !waiter.settled &&
                !waiter.started
            ) {
                waiter.settled = true;
                waiter.reject(err);
            }
        }
        const children = scope.childScopes;
        for (let i = 0; i < children.length; i++) {
            abortScope(children[i], err);
        }
    }

    // R8: wait for every already-started leaf native operation on
    // `scope` and its registered descendant scopes to settle. The
    // ancestor that aborted the scope calls this BEFORE its native
    // ROLLBACK TO / RELEASE (or direct rollback): the leaf command
    // was submitted to the actor before the rollback command, so
    // awaiting the leaf here lets the actor execute it first and
    // the rollback then removes it cleanly -- instead of the leaf
    // landing after the rollback as a late write outside the
    // savepoint. Leaf promises are native-only (savepoint bodies
    // are never tracked, see `makeTxScope`), `abortScope` has
    // already rejected every not-yet-started waiter, and the
    // chunked-insert loop re-checks the aborted flags before every
    // chunk, so a tracked leaf always settles promptly here (the
    // current chunk finishes, the loop throws, the composite
    // unwinds skipping its own cleanup). A leaf's own outcome
    // belongs to its waiter, so every rejection is swallowed here.
    async function awaitActiveLeafOps(scope) {
        if (scope === undefined || scope === null) return;
        const ops = [];
        const stack = [scope];
        while (stack.length > 0) {
            const current = arrayPop(stack);
            if (current.activeLeafOp !== null && current.activeLeafOp !== undefined) {
                arrayPush(ops, current.activeLeafOp);
            }
            const children = current.childScopes;
            for (let i = 0; i < children.length; i++) {
                arrayPush(stack, children[i]);
            }
        }
        for (let i = 0; i < ops.length; i++) {
            try {
                await pinPromise(ops[i]);
            } catch {
                // Leaf outcome belongs to its own waiter.
            }
        }
    }

    // R7: the scope owns its execution loop. `scope.running` is set
    // and cleared ONLY inside `pumpScope`, never transferred across
    // a caller's `await`: a caller whose own continuation throws
    // (e.g. on a poisoned `Promise.prototype.constructor`/`then`
    // consulted while resuming) can therefore never leave
    // `scope.running` stuck `true` with the queue stranded behind
    // it. The pump pops the next waiter FIFO, marks it started (so
    // `abortScope` will not reject it), awaits its operation, and
    // settles that waiter's promise itself.
    async function pumpScope(scope) {
        scope.running = true;
        try {
            for (;;) {
                if (scope.waiters.length === 0) break;
                const item = scope.waiters[0];
                removeArrayItem(scope.waiters, item);
                if (item === undefined || item === null || item.settled) {
                    continue;
                }
                item.started = true;
                try {
                    // Re-check inside the queued operation, before
                    // running it: a scope closed (drained/aborted)
                    // while this waiter was queued must fail closed
                    // here instead of running its native op.
                    if (scope.closed === true) {
                        throw new DbError("CLOSED", "database transaction is closed");
                    }
                    // R8/R9: every `item.fn` passed to `enqueueTxOp`
                    // in this module is an internal `async` function
                    // returning a fresh native `%Promise%`. Pin it via
                    // `pinPromise(item.fn())` BEFORE awaiting it: the
                    // pinned own `constructor: dbPromise` makes the
                    // await's `PromiseResolve` return `p` directly,
                    // WITHOUT consulting a (possibly user-poisoned,
                    // throwing) `Promise.prototype.constructor`
                    // getter, `Promise.prototype.then`, or
                    // `Symbol.species` — even when that getter is
                    // already active at submission time. The drain
                    // sentinel (`() => {}`) returns `undefined` and
                    // `pinPromise` passes it through untouched.
                    const p = pinPromise(item.fn());
                    // R8: leaf waiters (enqueueOp terminals/chunk
                    // steps) publish their in-flight promise as the
                    // scope's `activeLeafOp`; savepoint bodies,
                    // finalizers, and the drain sentinel never do,
                    // so an ancestor abort can await this scope's
                    // started native write without deadlocking on a
                    // nested savepoint callback.
                    const isLeaf = item.isLeaf === true;
                    if (isLeaf) {
                        scope.activeLeafOp = p;
                    }
                    try {
                        const res = await pinPromise(p);
                        item.settled = true;
                        item.resolve(res);
                    } catch (err) {
                        item.settled = true;
                        item.reject(err);
                    } finally {
                        if (isLeaf && scope.activeLeafOp === p) {
                            scope.activeLeafOp = null;
                        }
                    }
                } catch (err) {
                    item.settled = true;
                    item.reject(err);
                }
            }
        } finally {
            scope.running = false;
        }
    }

    function enqueueTxOp(scope, fn, isLeaf) {
        if (scope.closed === true) {
            return new dbPromise((resolve, reject) => {
                reject(new DbError("CLOSED", "database transaction is closed"));
            });
        }
        // Append via `setArrayIndex` only — never through a
        // dispatchable array-mutator hook. The returned promise is
        // constructed ONLY through the bootstrap-captured
        // `dbPromise`; the pump (started here if idle) settles it.
        // `isLeaf` (R8) marks a non-savepoint native operation so
        // the pump publishes it as `scope.activeLeafOp`; savepoint
        // bodies, finalizers, and the drain sentinel pass no flag.
        return new dbPromise((resolve, reject) => {
            setArrayIndex(scope.waiters, scope.waiters.length, {
                __proto__: null,
                fn,
                isLeaf: isLeaf === true,
                resolve,
                reject,
                settled: false,
                started: false,
            });
            if (!scope.running) {
                pumpScope(scope);
            }
        });
    }

    // Submit-time open check: tx targets expose `ensureAccepting`
    // (scope-accepting + closed + poisoned); pool targets only have
    // `ensureOpen`.
    function submitEnsureOpen(target) {
        if (target && typeof target.ensureAccepting === "function") {
            target.ensureAccepting();
        } else if (target) {
            target.ensureOpen();
        }
    }

    function runOnTarget(target, fn) {
        if (target && target.isTx && typeof target.enqueueOp === "function") {
            return target.enqueueOp(fn);
        }
        return fn();
    }

    // Wrap a builder/runner's terminal methods so tx-bound operations
    // serialize on the tx queue. Applied before freezing; methods are
    // closure-based (no `this`), and `Reflect.apply` avoids the iterator
    // protocol on the rest-args array. Non-terminal chaining methods and
    // the streaming generator (whose per-batch `all()` is wrapped on the
    // derived builder) are intentionally left alone, as are pool targets.
    function wrapBuilderTxOps(target, builder, names) {
        if (!target || !target.isTx) return builder;
        for (let i = 0; i < names.length; i++) {
            const name = names[i];
            const orig = builder[name];
            if (typeof orig !== "function") continue;
            // Define (never assign) the wrapped method so a setter
            // installed on the builder's prototype for this name cannot
            // intercept the wrap.
            dbDefineProperty(builder, name, {
                __proto__: null,
                // Submit-time check first (rejects late calls on a
                // drained/closed savepoint child at call time); the
                // queued closure re-checks `ensureOpen` before the
                // native op via `enqueueOp`/`requireBoundTarget`.
                value: async (...args) => {
                    submitEnsureOpen(target);
                    return await pinPromise(runOnTarget(target, () => dbReflectApply(orig, undefined, args)));
                },
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        return builder;
    }

    function requireBoundTarget(target) {
        if (!target) {
            throw new DbError(
                "CLOSED",
                "query builder is not bound to an open database or transaction",
            );
        }
        target.ensureOpen();
        return target;
    }

    function resolveDialectForToSql(target, dialect) {
        if (dialect !== undefined) {
            if (typeof dialect !== "string") {
                throw new DbError("INVALID_PARAM", "dialect must be a string");
            }
            return dialect;
        }
        if (target) {
            return target.dialect;
        }
        throw new DbError(
            "INVALID_PARAM",
            "dialect is required when calling toSql() on an unbound query",
        );
    }

    function buildSelectColAst(colArg) {
        if (typeof colArg === "string") {
            return dbFreeze({ __proto__: null, kind: "col", column: colArg });
        }
        const brand = getBrand(colArg);
        if (brand !== undefined && brand.kind === "column") {
            const out = { __proto__: null, kind: "col", column: brand.column };
            if (brand.table !== undefined) out.table = brand.table;
            return dbFreeze(out);
        }
        throw new DbError("INVALID_PARAM", "column argument must be a column name or col()");
    }

    function makeSelectBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                cteChain: state.cteChain,
                distinct: state.distinct,
                hasExplicitSelect: state.hasExplicitSelect,
                itemChain: state.itemChain,
                from: state.from,
                joinChain: state.joinChain,
                whereChain: state.whereChain,
                groupByChain: state.groupByChain,
                havingChain: state.havingChain,
                orderByChain: state.orderByChain,
                limit: state.limit,
                offset: state.offset,
                lock: state.lock,
                setOpChain: state.setOpChain,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeSelectBuilder(target, dbFreeze(nextState));
        }

        function compileInto(params, overrideItems, overrideLimit) {
            const cteNodes = flattenChain(state.cteChain);
            const ctes = new Array(cteNodes.length);
            for (let i = 0; i < cteNodes.length; i++) {
                const c = cteNodes[i];
                setArrayIndex(
                    ctes,
                    i,
                    dbFreeze({
                        __proto__: null,
                        name: c.name,
                        recursive: c.recursive,
                        query: c.subBrand.compileInto(params),
                    }),
                );
            }

            let items;
            if (overrideItems !== undefined) {
                items = overrideItems;
            } else if (state.hasExplicitSelect) {
                const itemNodes = flattenChain(state.itemChain);
                items = new Array(itemNodes.length);
                for (let i = 0; i < itemNodes.length; i++) {
                    const n = itemNodes[i];
                    if (n.kind === "star") {
                        setArrayIndex(items, i, dbFreeze({ __proto__: null, kind: "star" }));
                    } else if (n.kind === "tableStar") {
                        setArrayIndex(items, i, dbFreeze({ __proto__: null, kind: "tableStar", table: n.table }));
                    } else {
                        const compiled = {
                            __proto__: null,
                            kind: "expr",
                            expr: compileRecipe(n.recipe, params, 0),
                        };
                        if (n.alias !== undefined) compiled.alias = n.alias;
                        setArrayIndex(items, i, dbFreeze(compiled));
                    }
                }
                items = dbFreeze(items);
            } else {
                items = dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]);
            }

            const joinNodes = flattenChain(state.joinChain);
            const joins = new Array(joinNodes.length);
            for (let i = 0; i < joinNodes.length; i++) {
                const j = joinNodes[i];
                const joinAst = { __proto__: null, kind: j.kind, table: j.table };
                if (j.onRecipe !== undefined) {
                    joinAst.on = compileRecipe(j.onRecipe, params, 0);
                }
                setArrayIndex(joins, i, dbFreeze(joinAst));
            }

            const whereAst = buildWhereAst(state.whereChain, params);

            const gbNodes = flattenChain(state.groupByChain);
            const groupBy = new Array(gbNodes.length);
            for (let i = 0; i < gbNodes.length; i++) {
                setArrayIndex(groupBy, i, compileRecipe(gbNodes[i], params, 0));
            }

            const havingAst = buildWhereAst(state.havingChain, params);

            const obNodes = flattenChain(state.orderByChain);
            const orderBy = new Array(obNodes.length);
            for (let i = 0; i < obNodes.length; i++) {
                const ob = obNodes[i];
                const obAst = {
                    __proto__: null,
                    expr: compileRecipe(ob.exprRecipe, params, 0),
                    dir: ob.dir,
                };
                if (ob.nulls !== undefined) obAst.nulls = ob.nulls;
                setArrayIndex(orderBy, i, dbFreeze(obAst));
            }

            const setOpNodes = flattenChain(state.setOpChain);
            const setOps = new Array(setOpNodes.length);
            for (let i = 0; i < setOpNodes.length; i++) {
                const so = setOpNodes[i];
                setArrayIndex(
                    setOps,
                    i,
                    dbFreeze({
                        __proto__: null,
                        op: so.op,
                        query: so.subBrand.compileInto(params),
                    }),
                );
            }

            const ast = {
                __proto__: null,
                kind: "select",
                ctes: dbFreeze(ctes),
                distinct: state.distinct,
                items,
                joins: dbFreeze(joins),
                groupBy: dbFreeze(groupBy),
                orderBy: dbFreeze(orderBy),
                setOps: dbFreeze(setOps),
            };
            if (state.from !== null) ast.from = state.from;
            if (whereAst !== null) ast.where = whereAst;
            if (havingAst !== null) ast.having = havingAst;
            const limit = overrideLimit !== undefined ? overrideLimit : state.limit;
            if (limit !== undefined) ast.limit = limit;
            if (state.offset !== undefined) ast.offset = state.offset;
            if (state.lock !== undefined) ast.lock = state.lock;
            return dbFreeze(ast);
        }

        function buildAstAndParams(overrideItems, overrideLimit) {
            const params = [];
            const ast = compileInto(params, overrideItems, overrideLimit);
            // R15: one shared statement-wide budget across every
            // fragment/value compiled into this statement (CTEs,
            // subqueries and set-ops share this same `params` list).
            assertStatementBindBudget(params);
            return { __proto__: null, ast, params: dbFreeze(params) };
        }

        function addJoin(joinKind, tbl, onArgs) {
            const tableAst = normalizeTableRef(tbl);
            let onRecipe;
            if (joinKind !== "cross") {
                if (onArgs.length === 1) {
                    const onArg = onArgs[0];
                    onRecipe =
                        typeof onArg === "function"
                            ? toColumnExprRecipe(onArg(exprBuilder))
                            : toColumnExprRecipe(onArg);
                } else if (onArgs.length === 2) {
                    onRecipe = makeBinaryRecipe("eq", onArgs[0], onArgs[1], true, true);
                } else {
                    throw new DbError("INVALID_PARAM", "join requires an ON predicate");
                }
            } else if (onArgs.length > 0) {
                throw new DbError("INVALID_PARAM", "crossJoin does not accept an ON predicate");
            }
            return cloneWith({
                joinChain: pushChain(
                    state.joinChain,
                    dbFreeze({ __proto__: null, kind: joinKind, table: tableAst, onRecipe }),
                ),
            });
        }

        function addWhere(mode, args) {
            const pred = resolvePredicateRecipe(args);
            if (pred === null) return builder;
            return cloneWith({
                whereChain: pushChain(state.whereChain, dbFreeze({ __proto__: null, mode, pred })),
            });
        }

        function addSimpleWhere(expr, mode = "and") {
            const pred = getBrand(expr).recipe;
            return cloneWith({
                whereChain: pushChain(
                    state.whereChain,
                    dbFreeze({ __proto__: null, mode, pred }),
                ),
            });
        }

        function addGroupWhere(mode, fn) {
            return addSimpleWhere(makeExpr(resolveGroupRecipe(fn)), mode);
        }

        function extractSingleColName(colArg) {
            if (typeof colArg === "string") return colArg;
            const brand = getBrand(colArg);
            if (brand !== undefined && brand.kind === "column") return brand.column;
            throw new DbError("INVALID_PARAM", "column argument must be a column name or col()");
        }

        function addWith(name, cteQuery, recursive) {
            if (typeof name !== "string") {
                throw new DbError("INVALID_PARAM", "CTE name must be a string");
            }
            const subBrand = getBrand(cteQuery);
            if (subBrand === undefined || subBrand.kind !== "select_builder") {
                throw new DbError("INVALID_PARAM", "CTE query must be a SelectBuilder");
            }
            return cloneWith({
                cteChain: pushChain(
                    state.cteChain,
                    dbFreeze({ __proto__: null, name, recursive, subBrand }),
                ),
            });
        }

        function addSetOp(op, other) {
            const subBrand = getBrand(other);
            if (subBrand === undefined || subBrand.kind !== "select_builder") {
                throw new DbError("INVALID_PARAM", `${op}() requires a SelectBuilder`);
            }
            return cloneWith({
                setOpChain: pushChain(
                    state.setOpChain,
                    dbFreeze({ __proto__: null, op, subBrand }),
                ),
            });
        }

        const builder = {
            __proto__: null,
            from(tbl) {
                return cloneWith({ from: normalizeTableRef(tbl) });
            },
            with(name, cteQuery) {
                return addWith(name, cteQuery, false);
            },
            withRecursive(name, cteQuery) {
                return addWith(name, cteQuery, true);
            },
            distinct() {
                return cloneWith({ distinct: true });
            },
            select(...args) {
                let chain = state.hasExplicitSelect ? state.itemChain : null;
                if (args.length === 1 && opIsProxy(args[0])) {
                    throw new DbError("INVALID_PARAM", "select columns must not be a Proxy");
                }
                if (args.length === 1 && dbIsArray(args[0])) {
                    const arr = readDenseArray(args[0], "select columns must be a dense data array");
                    for (let i = 0; i < arr.length; i++) {
                        chain = pushChain(
                            chain,
                            dbFreeze({ __proto__: null, kind: "expr", recipe: toColumnExprRecipe(arr[i]) }),
                        );
                    }
                } else if (
                    args.length === 1 &&
                    isPlainObject(args[0]) &&
                    getKind(args[0]) === null
                ) {
                    const entries = readOwnDataEntries(
                        args[0],
                        "select projection map must be a plain object",
                    );
                    for (let i = 0; i < entries.length; i++) {
                        const alias = entries[i][0];
                        const exprVal = entries[i][1];
                        chain = pushChain(
                            chain,
                            dbFreeze({
                                __proto__: null,
                                kind: "expr",
                                recipe: toColumnExprRecipe(exprVal),
                                alias,
                            }),
                        );
                    }
                } else {
                    for (let i = 0; i < args.length; i++) {
                        chain = pushChain(
                            chain,
                            dbFreeze({ __proto__: null, kind: "expr", recipe: toColumnExprRecipe(args[i]) }),
                        );
                    }
                }
                return cloneWith({
                    hasExplicitSelect: true,
                    itemChain: chain,
                });
            },
            selectAll() {
                const chain = state.hasExplicitSelect ? state.itemChain : null;
                return cloneWith({
                    hasExplicitSelect: true,
                    itemChain: pushChain(chain, dbFreeze({ __proto__: null, kind: "star" })),
                });
            },
            selectTableAll(tbl) {
                if (typeof tbl !== "string") {
                    throw new DbError("INVALID_PARAM", "selectTableAll requires a table name string");
                }
                const chain = state.hasExplicitSelect ? state.itemChain : null;
                return cloneWith({
                    hasExplicitSelect: true,
                    itemChain: pushChain(
                        chain,
                        dbFreeze({ __proto__: null, kind: "tableStar", table: tbl }),
                    ),
                });
            },
            where(...args) {
                return addWhere("and", args);
            },
            orWhere(...args) {
                return addWhere("or", args);
            },
            whereGroup(fn) {
                return addGroupWhere("and", fn);
            },
            orWhereGroup(fn) {
                return addGroupWhere("or", fn);
            },
            whereIn(column, values) {
                return addSimpleWhere(exprBuilder.inList(column, values));
            },
            whereNotIn(column, values) {
                return addSimpleWhere(exprBuilder.notInList(column, values));
            },
            whereNull(column) {
                return addSimpleWhere(exprBuilder.isNull(column));
            },
            whereNotNull(column) {
                return addSimpleWhere(exprBuilder.isNotNull(column));
            },
            whereBetween(column, low, high) {
                return addSimpleWhere(exprBuilder.between(column, low, high));
            },
            whereNotBetween(column, low, high) {
                return addSimpleWhere(exprBuilder.notBetween(column, low, high));
            },
            whereLike(column, pattern) {
                return addSimpleWhere(exprBuilder.like(column, pattern));
            },
            whereILike(column, pattern) {
                return addSimpleWhere(exprBuilder.iLike(column, pattern));
            },
            whereExists(subquery) {
                return addSimpleWhere(exprBuilder.exists(subquery));
            },
            when(condition, fn) {
                if (typeof fn !== "function") {
                    throw new dbTypeError("when() callback must be a function");
                }
                return condition ? fn(builder) : builder;
            },
            join(tbl, ...onArgs) {
                return addJoin("inner", tbl, onArgs);
            },
            innerJoin(tbl, ...onArgs) {
                return addJoin("inner", tbl, onArgs);
            },
            leftJoin(tbl, ...onArgs) {
                return addJoin("left", tbl, onArgs);
            },
            rightJoin(tbl, ...onArgs) {
                return addJoin("right", tbl, onArgs);
            },
            fullJoin(tbl, ...onArgs) {
                return addJoin("full", tbl, onArgs);
            },
            crossJoin(tbl, ...onArgs) {
                return addJoin("cross", tbl, onArgs);
            },
            groupBy(...args) {
                if (args.length === 1 && opIsProxy(args[0])) {
                    throw new DbError("INVALID_PARAM", "groupBy list must not be a Proxy");
                }
                const list =
                    args.length === 1 && dbIsArray(args[0])
                        ? readDenseArray(args[0], "groupBy list must be a dense data array")
                        : args;
                let chain = state.groupByChain;
                for (let i = 0; i < list.length; i++) {
                    chain = pushChain(chain, toColumnExprRecipe(list[i]));
                }
                return cloneWith({ groupByChain: chain });
            },
            having(...args) {
                const pred = resolvePredicateRecipe(args);
                if (pred === null) return builder;
                return cloneWith({
                    havingChain: pushChain(
                        state.havingChain,
                        dbFreeze({ __proto__: null, mode: "and", pred }),
                    ),
                });
            },
            orderBy(column, dirOrOpts, maybeOpts) {
                const exprRecipe = toColumnExprRecipe(column);
                let dir = "asc";
                let nulls;
                if (typeof dirOrOpts === "string") {
                    dir = dirOrOpts;
                    if (maybeOpts !== undefined) {
                        const entries = readOwnDataEntries(
                            maybeOpts,
                            "orderBy options must be plain object",
                        );
                        for (let i = 0; i < entries.length; i++) {
                            const k = entries[i][0];
                            const v = entries[i][1];
                            if (k === "nulls" && v !== undefined) nulls = v;
                            else if (v !== undefined) {
                                throw new DbError("INVALID_PARAM", "unknown orderBy option");
                            }
                        }
                    }
                } else if (dirOrOpts !== undefined) {
                    const entries = readOwnDataEntries(dirOrOpts, "orderBy options must be plain object");
                    for (let i = 0; i < entries.length; i++) {
                        const k = entries[i][0];
                        const v = entries[i][1];
                        if (k === "dir" && v !== undefined) dir = v;
                        else if (k === "nulls" && v !== undefined) nulls = v;
                        else if (v !== undefined) {
                            throw new DbError("INVALID_PARAM", "unknown orderBy option");
                        }
                    }
                }
                const node = { __proto__: null, exprRecipe, dir };
                if (nulls !== undefined) node.nulls = nulls;
                return cloneWith({
                    orderByChain: pushChain(state.orderByChain, dbFreeze(node)),
                });
            },
            orderAsc(column, opts) {
                return builder.orderBy(column, "asc", opts);
            },
            orderDesc(column, opts) {
                return builder.orderBy(column, "desc", opts);
            },
            limit(count) {
                return cloneWith({ limit: count });
            },
            offset(count) {
                return cloneWith({ offset: count });
            },
            page(limitCount, offsetCount) {
                return cloneWith({ limit: limitCount, offset: offsetCount });
            },
            forUpdate(mode) {
                let lock = "forUpdate";
                if (mode === "skipLocked") lock = "skipLocked";
                else if (mode === "nowait") lock = "nowait";
                else if (mode !== undefined && mode !== "update") {
                    throw new DbError("INVALID_PARAM", "forUpdate mode must be update, skipLocked, or nowait");
                }
                return cloneWith({ lock });
            },
            forShare() {
                return cloneWith({ lock: "forShare" });
            },
            union(other) {
                return addSetOp("union", other);
            },
            unionAll(other) {
                return addSetOp("unionAll", other);
            },
            intersect(other) {
                return addSetOp("intersect", other);
            },
            except(other) {
                return addSetOp("except", other);
            },
            options(opts) {
                return cloneWith({ options: mergeOptions(state.options, opts) });
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = buildAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async all() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryAll(t.id, t.isTx, ast, params, state.options))).value;
            },
            async first() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryFirst(t.id, t.isTx, ast, params, state.options))).value;
            },
            async one() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryStrictOne(t.id, t.isTx, ast, params, state.options))).value;
            },
            async value(column) {
                const t = requireBoundTarget(target);
                const colName = extractSingleColName(column);
                const effLimit = state.limit === 0 ? 0 : 1;
                const useSingleColProjection =
                    !state.hasExplicitSelect && state.setOpChain === null && !state.distinct;
                const overrideItems = useSingleColProjection
                    ? dbFreeze([
                          dbFreeze({ __proto__: null, kind: "expr", expr: buildSelectColAst(column) }),
                      ])
                    : undefined;
                const { ast, params } = buildAstAndParams(overrideItems, effLimit);
                const row = unwrap(await pinPromise(opQueryFirst(t.id, t.isTx, ast, params, state.options))).value;
                return row === null ? null : readOwnRowValue(row, colName);
            },
            async pluck(column) {
                const t = requireBoundTarget(target);
                const colName = extractSingleColName(column);
                const useSingleColProjection =
                    !state.hasExplicitSelect && state.setOpChain === null && !state.distinct;
                const overrideItems = useSingleColProjection
                    ? dbFreeze([
                          dbFreeze({ __proto__: null, kind: "expr", expr: buildSelectColAst(column) }),
                      ])
                    : undefined;
                const { ast, params } = buildAstAndParams(overrideItems, undefined);
                const rows = unwrap(await pinPromise(opQueryAll(t.id, t.isTx, ast, params, state.options))).value;
                const out = new Array(rows.length);
                for (let i = 0; i < rows.length; i++) {
                    const row = readDenseArrayElement(rows, i, "invalid query result row");
                    setArrayIndex(out, i, readOwnRowValue(row, colName));
                }
                return out;
            },
            async exists() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryExists(t.id, t.isTx, ast, params, state.options))).value;
            },
            async count() {
                const t = requireBoundTarget(target);
                if (
                    state.hasExplicitSelect ||
                    state.distinct ||
                    state.cteChain !== null ||
                    state.groupByChain !== null ||
                    state.havingChain !== null ||
                    state.orderByChain !== null ||
                    state.setOpChain !== null ||
                    state.limit !== undefined ||
                    state.offset !== undefined ||
                    state.lock !== undefined
                ) {
                    throw new DbError(
                        "INVALID_PARAM",
                        "count() cannot be combined with explicit projection, distinct, CTEs, groupBy, having, orderBy, setOps, limit, offset, or lock",
                    );
                }
                const countItem = dbFreeze({
                    __proto__: null,
                    kind: "expr",
                    expr: dbFreeze({
                        __proto__: null,
                        kind: "func",
                        name: "COUNT",
                        args: dbFreeze([dbFreeze({ __proto__: null, kind: "wildcard" })]),
                        distinct: false,
                    }),
                    alias: "count",
                });
                const { ast, params } = buildAstAndParams(dbFreeze([countItem]), undefined);
                const row = unwrap(
                    await pinPromise(opQueryStrictOne(t.id, t.isTx, ast, params, state.options)),
                ).value;
                return readOwnRowValue(row, "count");
            },
            async *stream(streamOpts) {
                const batch = normalizeStreamOptions(streamOpts);
                const startOffset = state.offset === undefined ? 0 : state.offset;
                if (!dbIsSafeInteger(startOffset) || startOffset < 0) {
                    throw new DbError("INVALID_PARAM", "offset must be a non-negative integer");
                }
                if (
                    state.limit !== undefined &&
                    (!dbIsSafeInteger(state.limit) || state.limit < 0)
                ) {
                    throw new DbError("INVALID_PARAM", "limit must be a non-negative integer");
                }
                let cappedMaxRows = null;
                if (state.options !== undefined && dbHasOwn(state.options, "maxRows")) {
                    const maxRows = state.options.maxRows;
                    // Validate the full 1..=100000 range upfront, before the
                    // limit(0) early return below can skip every fetch (and
                    // with it the Rust-side option validation).
                    if (!dbIsSafeInteger(maxRows) || maxRows < 1 || maxRows > 100000) {
                        throw new DbError(
                            "INVALID_PARAM",
                            "maxRows must be a positive integer between 1 and 100000",
                        );
                    }
                    cappedMaxRows = maxRows;
                }
                let offset = startOffset;
                let yielded = 0;
                for (;;) {
                    const remaining =
                        state.limit === undefined ? batch : state.limit - yielded;
                    if (remaining <= 0) return;
                    let batchSize = remaining < batch ? remaining : batch;
                    if (cappedMaxRows !== null && cappedMaxRows < batchSize) {
                        batchSize = cappedMaxRows;
                    }
                    let chunk = builder.limit(batchSize).offset(offset);
                    if (cappedMaxRows === null) {
                        chunk = chunk.options({ maxRows: batchSize });
                    }
                    const rows = await pinPromise(chunk.all());
                    for (let i = 0; i < rows.length; i++) {
                        yield readDenseArrayElement(rows, i, "invalid query result row");
                    }
                    yielded += rows.length;
                    offset += rows.length;
                    if (rows.length < batchSize) return;
                }
            },
        };
        wrapBuilderTxOps(target, builder, [
            "all",
            "first",
            "one",
            "value",
            "pluck",
            "exists",
            "count",
        ]);
        const frozenBuilder = dbFreeze(builder);
        return setBrand(
            frozenBuilder,
            dbFreeze({
                __proto__: null,
                kind: "select_builder",
                compileInto: (params) => compileInto(params, undefined, undefined),
                toSubquery: () => buildAstAndParams(undefined, undefined),
                toAstParams: () => buildAstAndParams(undefined, undefined),
                bind: (nextTarget) => makeSelectBuilder(nextTarget, state),
                getOptions: () => state.options,
            }),
        );
    }

    function initialSelectState(tbl) {
        return dbFreeze({
            __proto__: null,
            cteChain: null,
            distinct: false,
            hasExplicitSelect: false,
            itemChain: null,
            from: tbl === undefined ? null : normalizeTableRef(tbl),
            joinChain: null,
            whereChain: null,
            groupByChain: null,
            havingChain: null,
            orderByChain: null,
            limit: undefined,
            offset: undefined,
            lock: undefined,
            setOpChain: null,
            options: undefined,
        });
    }

    function makeInsertBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                columns: state.columns,
                colSet: state.colSet,
                rowChunks: state.rowChunks,
                onConflict: state.onConflict,
                returningNodes: state.returningNodes,
                options: state.options,
                chunkSize: state.chunkSize,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeInsertBuilder(target, dbFreeze(nextState));
        }

        function insertCellRecipe(val) {
            if (val === null) {
                return dbFreeze({ __proto__: null, tag: "null" });
            }
            return toValueExprRecipe(val);
        }

        const INSERT_CELL_BUDGET = 2048;

        function totalInsertRows() {
            const chunks = flattenChain(state.rowChunks);
            let total = 0;
            for (let c = 0; c < chunks.length; c++) {
                total += chunks[c].length;
            }
            return total;
        }

        function rowsPerStatement() {
            const cols = state.columns.length > 0 ? state.columns.length : 1;
            if (cols > INSERT_CELL_BUDGET) {
                throw new DbError(
                    "INVALID_PARAM",
                    `single insert row of ${cols} columns exceeds the per-statement cell limit of ${INSERT_CELL_BUDGET}; split the row across statements`,
                    undefined,
                    "InsertArityLimit",
                );
            }
            let byCells = 1;
            while ((byCells + 1) * cols <= INSERT_CELL_BUDGET) byCells++;
            if (state.chunkSize === undefined) return byCells;
            return state.chunkSize < byCells ? state.chunkSize : byCells;
        }

        function buildAstAndParams() {
            const totalRows = totalInsertRows();
            const cols = state.columns.length > 0 ? state.columns.length : 1;
            if (state.chunkSize === undefined && totalRows * cols > INSERT_CELL_BUDGET) {
                throw new DbError(
                    "INVALID_PARAM",
                    `insert of ${totalRows} rows x ${cols} columns exceeds the single-statement limit; pass { chunk: <rows> } to values() to split into multiple statements`,
                    undefined,
                    "InsertArityLimit",
                );
            }
            if (state.chunkSize !== undefined && totalRows > rowsPerStatement()) {
                throw new DbError(
                    "INVALID_PARAM",
                    "chunked insert would require multiple statements; only execute() supports chunking (toSql/all/first/one render a single statement)",
                    undefined,
                    "InsertArityLimit",
                );
            }
            return buildAstAndParamsSlice(0, totalRows);
        }

        function buildAstAndParamsSlice(startRow, endRow) {
            const params = [];
            const chunks = flattenChain(state.rowChunks);
            const rows = [];
            let globalIdx = 0;
            for (let c = 0; c < chunks.length; c++) {
                const chunk = chunks[c];
                for (let r = 0; r < chunk.length; r++) {
                    if (globalIdx >= startRow && globalIdx < endRow) {
                        const rowRecipes = chunk[r];
                        const compiledRow = new Array(rowRecipes.length);
                        for (let k = 0; k < rowRecipes.length; k++) {
                            setArrayIndex(compiledRow, k, compileRecipe(rowRecipes[k], params, 0));
                        }
                        arrayPush(rows, dbFreeze(compiledRow));
                    }
                    globalIdx++;
                }
            }

            let onConflictAst;
            if (state.onConflict !== null) {
                const oc = state.onConflict;
                if (oc.mode === "ignore") {
                    onConflictAst = dbFreeze({ __proto__: null, mode: "ignore", target: oc.target });
                } else if (oc.mode === "insertIgnore") {
                    onConflictAst = dbFreeze({ __proto__: null, mode: "insertIgnore" });
                } else if (oc.mode === "update") {
                    const out = {
                        __proto__: null,
                        mode: "update",
                        target: oc.target,
                        columns: oc.columns,
                    };
                    if (oc.setEntries !== undefined) {
                        const setAst = dbCreate(null);
                        for (let i = 0; i < oc.setEntries.length; i++) {
                            const colName = oc.setEntries[i][0];
                            const valRecipe = oc.setEntries[i][1];
                            setAst[colName] = compileRecipe(valRecipe, params, 0);
                        }
                        out.set = dbFreeze(setAst);
                    }
                    onConflictAst = dbFreeze(out);
                } else if (oc.mode === "onDuplicateKeyUpdate") {
                    const out = { __proto__: null, mode: "onDuplicateKeyUpdate" };
                    if (oc.columns !== undefined) out.columns = oc.columns;
                    if (oc.setEntries !== undefined) {
                        const setAst = dbCreate(null);
                        for (let i = 0; i < oc.setEntries.length; i++) {
                            const colName = oc.setEntries[i][0];
                            const valRecipe = oc.setEntries[i][1];
                            setAst[colName] = compileRecipe(valRecipe, params, 0);
                        }
                        out.set = dbFreeze(setAst);
                    }
                    onConflictAst = dbFreeze(out);
                }
            }

            const returning = compileReturningAst(state.returningNodes, params);
            const ast = {
                __proto__: null,
                kind: "insert",
                table: state.table,
                columns: state.columns,
                rows: dbFreeze(rows),
                returning,
            };
            if (onConflictAst !== undefined) ast.onConflict = onConflictAst;
            // R15: single statement-wide budget for this slice.
            assertStatementBindBudget(params);
            return { __proto__: null, ast: dbFreeze(ast), params: dbFreeze(params) };
        }

        const builder = {
            __proto__: null,
            values(rowOrRows, opts) {
                if (opIsProxy(rowOrRows)) {
                    throw new DbError("INVALID_PARAM", "insert row must be a plain object or array");
                }
                let chunkSize = state.chunkSize;
                if (opts !== undefined) {
                    const optEntries = readOwnDataEntries(
                        opts,
                        "insert values options must be a plain object",
                    );
                    for (let i = 0; i < optEntries.length; i++) {
                        const k = optEntries[i][0];
                        const v = optEntries[i][1];
                        if (v === undefined) continue;
                        if (k !== "chunk") {
                            throw new DbError(
                                "INVALID_PARAM",
                                "insert values options contain an unknown field",
                            );
                        }
                        if (!dbIsSafeInteger(v) || v < 1 || v > 100000) {
                            throw new DbError(
                                "INVALID_PARAM",
                                "values chunk must be an integer between 1 and 100000",
                            );
                        }
                        chunkSize = v;
                    }
                }
                const inputRows = dbIsArray(rowOrRows)
                    ? readDenseArray(rowOrRows, "insert rows must be a dense data array")
                    : [rowOrRows];
                if (inputRows.length === 0) {
                    throw new DbError(
                        "INVALID_PARAM",
                        "insert values() requires at least one row",
                        "InvalidArgument",
                        "InsertArityMismatch",
                    );
                }
                let columns = state.columns;
                let colSet = state.colSet;
                const chunk = new Array(inputRows.length);

                for (let r = 0; r < inputRows.length; r++) {
                    const rowObj = inputRows[r];
                    const entries = readOwnDataEntries(
                        rowObj,
                        "insert row must be a plain object",
                    );
                    const rowMap = new dbMap();
                    const rowCols = [];
                    for (let e = 0; e < entries.length; e++) {
                        const k = entries[e][0];
                        const v = entries[e][1];
                        if (v === undefined) continue;
                        rowMap.set(k, v);
                        arrayPush(rowCols, k);
                    }
                    if (rowCols.length === 0) {
                        throw new DbError(
                            "INVALID_PARAM",
                            "insert row must define at least one non-undefined column",
                            "InvalidArgument",
                            "InsertArityMismatch",
                        );
                    }
                    if (columns.length === 0) {
                        columns = dbFreeze(rowCols);
                        colSet = new dbSet(columns);
                    } else {
                        if (rowCols.length !== columns.length) {
                            throw new DbError(
                                "INVALID_PARAM",
                                "multi-row insert columns do not match",
                                "InvalidArgument",
                                "InsertArityMismatch",
                            );
                        }
                        for (let c = 0; c < rowCols.length; c++) {
                            if (!colSet.has(rowCols[c])) {
                                throw new DbError(
                                    "INVALID_PARAM",
                                    "multi-row insert columns do not match",
                                    "InvalidArgument",
                                    "InsertArityMismatch",
                                );
                            }
                        }
                    }
                    const compiledRow = new Array(columns.length);
                    for (let c = 0; c < columns.length; c++) {
                        setArrayIndex(compiledRow, c, insertCellRecipe(rowMap.get(columns[c])));
                    }
                    setArrayIndex(chunk, r, dbFreeze(compiledRow));
                }

                return cloneWith({
                    columns,
                    colSet,
                    rowChunks: pushChain(state.rowChunks, dbFreeze(chunk)),
                    chunkSize,
                });
            },
            upsert(conflictTarget, updateColumns) {
                return builder.onConflict(conflictTarget, {
                    action: "update",
                    columns: updateColumns,
                });
            },
            onConflict(conflictTarget, config) {
                const rawTargets = readDenseArray(
                    conflictTarget,
                    "conflictTarget must be an array of column names",
                );
                for (let i = 0; i < rawTargets.length; i++) {
                    if (typeof rawTargets[i] !== "string") {
                        throw new DbError("INVALID_PARAM", "conflictTarget column must be a string");
                    }
                }
                const targetCols = dbFreeze(rawTargets);
                const cfgEntries = readOwnDataEntries(
                    config,
                    "onConflict config must be a plain object",
                );
                let action;
                let updateCols;
                let setObj;
                for (let i = 0; i < cfgEntries.length; i++) {
                    const k = cfgEntries[i][0];
                    const v = cfgEntries[i][1];
                    if (k === "action") action = v;
                    else if (k === "columns") updateCols = v;
                    else if (k === "set") setObj = v;
                    else throw new DbError("INVALID_PARAM", "unknown onConflict config property");
                }
                if (action === "ignore") {
                    return cloneWith({
                        onConflict: dbFreeze({
                            __proto__: null,
                            mode: "ignore",
                            target: targetCols,
                        }),
                    });
                }
                if (action === "update") {
                    let colsOut = dbFreeze([]);
                    if (updateCols !== undefined) {
                        const rawCols = readDenseArray(updateCols, "onConflict columns must be an array");
                        for (let i = 0; i < rawCols.length; i++) {
                            if (typeof rawCols[i] !== "string") {
                                throw new DbError("INVALID_PARAM", "onConflict column must be a string");
                            }
                        }
                        colsOut = dbFreeze(rawCols);
                    }
                    const oc = {
                        __proto__: null,
                        mode: "update",
                        target: targetCols,
                        columns: colsOut,
                    };
                    if (setObj !== undefined) {
                        const setEntries = readOwnDataEntries(
                            setObj,
                            "onConflict.set must be a plain object",
                        );
                        const saved = [];
                        for (let i = 0; i < setEntries.length; i++) {
                            const colName = setEntries[i][0];
                            const val = setEntries[i][1];
                            if (val === undefined) continue;
                            arrayPush(saved, [colName, insertCellRecipe(val)]);
                        }
                        oc.setEntries = dbFreeze(saved);
                    }
                    return cloneWith({ onConflict: dbFreeze(oc) });
                }
                throw new DbError("INVALID_PARAM", "onConflict action must be ignore or update");
            },
            insertIgnore() {
                return cloneWith({
                    onConflict: dbFreeze({ __proto__: null, mode: "insertIgnore" }),
                });
            },
            onDuplicateKeyUpdate(assignments) {
                const oc = { __proto__: null, mode: "onDuplicateKeyUpdate" };
                if (isPlainArray(assignments)) {
                    const cols = readDenseArray(
                        assignments,
                        "onDuplicateKeyUpdate column must be a string",
                    );
                    for (let i = 0; i < cols.length; i++) {
                        if (typeof cols[i] !== "string") {
                            throw new DbError("INVALID_PARAM", "onDuplicateKeyUpdate column must be a string");
                        }
                    }
                    oc.columns = dbFreeze(cols);
                } else {
                    const entries = readOwnDataEntries(
                        assignments,
                        "onDuplicateKeyUpdate assignments must be a plain object or column array",
                    );
                    const saved = [];
                    for (let i = 0; i < entries.length; i++) {
                        const colName = entries[i][0];
                        const val = entries[i][1];
                        if (val === undefined) continue;
                        arrayPush(saved, [colName, insertCellRecipe(val)]);
                    }
                    oc.setEntries = dbFreeze(saved);
                }
                return cloneWith({ onConflict: dbFreeze(oc) });
            },
            returning(...args) {
                return cloneWith({
                    returningNodes: dbFreeze(parseReturningNodes(args)),
                });
            },
            returningAll() {
                return cloneWith({
                    returningNodes: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: mergeOptions(state.options, opts) });
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = buildAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async execute() {
                const t = requireBoundTarget(target);
                const totalRows = totalInsertRows();
                const perStatement = rowsPerStatement();
                if (state.chunkSize === undefined || totalRows <= perStatement) {
                    const { ast, params } = buildAstAndParams();
                    return unwrap(await pinPromise(opQueryExecute(t.id, t.isTx, ast, params, state.options))).value;
                }
                if (state.returningNodes.length > 0) {
                    throw new DbError(
                        "INVALID_PARAM",
                        "chunked insert execute() does not support returning(); remove returning() or insert in chunks manually",
                        undefined,
                        "InsertArityLimit",
                    );
                }
                const execSlice = async (execId, execIsTx, startRow, endRow, leafScope) => {
                    const { ast, params } = buildAstAndParamsSlice(startRow, endRow);
                    // R8: publish this single chunk step as the leaf
                    // scope's `activeLeafOp` while its native op is
                    // in flight, so an ancestor aborting the scope
                    // awaits this step before ROLLBACK TO (the step
                    // is then rolled back cleanly) instead of the
                    // step landing after the rollback.
                    const opPromise = pinPromise(opQueryExecute(
                        execId,
                        execIsTx,
                        ast,
                        params,
                        state.options,
                    ));
                    const trackScope =
                        leafScope !== undefined && leafScope !== null
                            ? leafScope
                            : t.isTx && t.scope !== undefined
                              ? t.scope
                              : null;
                    if (trackScope !== null) {
                        trackScope.activeLeafOp = opPromise;
                    }
                    try {
                        const out = unwrap(await pinPromise(opPromise)).value;
                        const affected = out.rowsAffected;
                        return typeof affected === "bigint" ? dbNumberCtor(affected) : affected;
                    } finally {
                        if (trackScope !== null && trackScope.activeLeafOp === opPromise) {
                            trackScope.activeLeafOp = null;
                        }
                    }
                };
                let totalAffected = 0;
                const customChunkRec = !t.isTx ? getCustomTarget(t.id) : null;
                if (customChunkRec !== null && customChunkRec.methods) {
                    // Custom pool: run the chunk loop inside one provider
                    // transaction (or sequentially when the provider has
                    // no transaction support) instead of native tx ops.
                    const runCustomChunks = async (execId) => {
                        let affected = 0;
                        for (let s = 0; s < totalRows; s += perStatement) {
                            affected += await pinPromise(execSlice(
                                execId,
                                execId !== t.id,
                                s,
                                s + perStatement < totalRows ? s + perStatement : totalRows,
                                null,
                            ));
                        }
                        return affected;
                    };
                    if (
                        customChunkRec.methods.transaction !== null ||
                        customChunkRec.methods.begin !== null
                    ) {
                        totalAffected = await runCustomTransaction(
                            customChunkRec.methods,
                            customChunkRec.ensureUsable,
                            t.dialect,
                            async (tx) => {
                                const txBrand = getBrand(tx);
                                const txTargetId =
                                    txBrand !== undefined && txBrand.kind === "tx_handle"
                                        ? txBrand.target.id
                                        : t.id;
                                return await runCustomChunks(txTargetId);
                            },
                            undefined,
                        );
                    } else {
                        totalAffected = await pinPromise(runCustomChunks(t.id));
                    }
                    return dbFreeze({ __proto__: null, rowsAffected: totalAffected });
                }
                if (t.isTx) {
                    const runChunks = async (chunkSp) => {
                        // The inline (or public) savepoint body passes
                        // its child handle as the callback argument;
                        // its internal brand carries the chunk scope.
                        // Fall back to this handle's own scope when
                        // runChunks is invoked directly.
                        let chunkScope = null;
                        const chunkBrand =
                            chunkSp !== undefined && chunkSp !== null
                                ? getBrand(chunkSp)
                                : undefined;
                        if (
                            chunkBrand !== undefined &&
                            chunkBrand !== null &&
                            chunkBrand.kind === "tx_handle"
                        ) {
                            chunkScope = chunkBrand.scope;
                        }
                        if (chunkScope === null || chunkScope === undefined) {
                            chunkScope = t.scope !== undefined ? t.scope : null;
                        }
                        let affected = 0;
                        for (let s = 0; s < totalRows; s += perStatement) {
                            // R8: re-check BEFORE EVERY chunk step. An
                            // ancestor abort (outer savepoint cleanup
                            // or transaction finalization) may have
                            // landed while the previous chunk was in
                            // flight: throw its abort/closed error
                            // immediately so no further chunk is ever
                            // submitted after the abort -- chunks
                            // submitted after the ancestor's
                            // ROLLBACK TO would write outside the
                            // rolled-back savepoint and survive.
                            const abortScopeRef =
                                chunkScope !== null &&
                                (chunkScope.closed === true ||
                                    chunkScope.abortedByAncestor === true)
                                    ? chunkScope
                                    : t.scope !== undefined &&
                                        t.scope !== null &&
                                        (t.scope.closed === true ||
                                            t.scope.abortedByAncestor === true)
                                      ? t.scope
                                      : null;
                            if (
                                abortScopeRef !== null ||
                                (typeof t.checkClosed === "function" && t.checkClosed())
                            ) {
                                throw abortScopeRef !== null &&
                                    abortScopeRef.abortError !== null &&
                                    abortScopeRef.abortError !== undefined
                                    ? abortScopeRef.abortError
                                    : new DbError(
                                          "CLOSED",
                                          "database transaction is closed",
                                      );
                            }
                            affected += await pinPromise(execSlice(
                                t.id,
                                true,
                                s,
                                s + perStatement < totalRows ? s + perStatement : totalRows,
                                chunkScope,
                            ));
                        }
                        return affected;
                    };
                    // R2: inside a caller-owned transaction, wrap the chunk
                    // loop in a savepoint so a later chunk failure (caught
                    // by the caller) rolls back earlier chunks atomically
                    // instead of leaving a partial insert to commit.
                    if (typeof t.savepointInline === "function") {
                        // This execute() already holds the tx scope slot
                        // (wrapBuilderTxOps), so run the implicit
                        // savepoint inline instead of re-queueing on the
                        // same scope, which would deadlock.
                        totalAffected = await pinPromise(t.savepointInline("__vael_chunk_insert", runChunks));
                    } else if (typeof t.savepoint === "function") {
                        totalAffected = await pinPromise(t.savepoint("__vael_chunk_insert", runChunks));
                    } else {
                        totalAffected = await pinPromise(runChunks());
                    }
                    return dbFreeze({ __proto__: null, rowsAffected: totalAffected });
                }
                // Pool target: run all chunk statements in one transaction so
                // a failure leaves no partial insert behind (DB-03).
                const beginOutcome = unwrap(await pinPromise(opTxBegin(t.id)));
                const txId = beginOutcome.id;
                try {
                    for (let s = 0; s < totalRows; s += perStatement) {
                        totalAffected += await pinPromise(execSlice(
                            txId,
                            true,
                            s,
                            s + perStatement < totalRows ? s + perStatement : totalRows,
                        ));
                    }
                } catch (error) {
                    try {
                        await rollbackTx(txId);
                    } catch {
                        // Preserve the chunk execution error.
                    }
                    throw error;
                }
                // R13: a failed commit (throw or `{ ok: false }`)
                // must roll back before surfacing, exactly like
                // `transaction()` — otherwise the chunk tx and its
                // pooled connection/write lock strand.
                try {
                    unwrap(await pinPromise(opTxCommit(txId)));
                } catch (commitErr) {
                    // R14: the rollback itself is pinned (never
                    // resolved through mutable Promise hooks) and
                    // wrapped so a rollback failure can NEVER mask
                    // the original commit error.
                    try {
                        await pinPromise(rollbackTx(txId));
                    } catch {
                        // Preserve the original commitErr below.
                    }
                    throw commitErr;
                }
                return dbFreeze({ __proto__: null, rowsAffected: totalAffected });
            },
            async all() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryAll(t.id, t.isTx, ast, params, state.options))).value;
            },
            async first() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryFirst(t.id, t.isTx, ast, params, state.options))).value;
            },
            async one() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryStrictOne(t.id, t.isTx, ast, params, state.options))).value;
            },
        };
        wrapBuilderTxOps(target, builder, ["execute", "all", "first", "one"]);
        const frozenBuilder = dbFreeze(builder);
        return setBrand(
            frozenBuilder,
            dbFreeze({
                __proto__: null,
                kind: "insert_builder",
                hasReturning: () => state.returningNodes.length > 0,
                toAstParams: buildAstAndParams,
                bind: (nextTarget) => makeInsertBuilder(nextTarget, state),
                getOptions: () => state.options,
            }),
        );
    }

    function initialInsertState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            columns: dbFreeze([]),
            colSet: null,
            rowChunks: null,
            onConflict: null,
            returningNodes: dbFreeze([]),
            options: undefined,
            chunkSize: undefined,
        });
    }

    function makeUpdateBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                assignChain: state.assignChain,
                whereChain: state.whereChain,
                unfiltered: state.unfiltered,
                returningNodes: state.returningNodes,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeUpdateBuilder(target, dbFreeze(nextState));
        }

        function buildAstAndParams() {
            const params = [];
            const assignNodes = flattenChain(state.assignChain);
            const assignments = new Array(assignNodes.length);
            for (let i = 0; i < assignNodes.length; i++) {
                const a = assignNodes[i];
                setArrayIndex(
                    assignments,
                    i,
                    dbFreeze({
                        __proto__: null,
                        column: a.column,
                        value: compileRecipe(a.valueRecipe, params, 0),
                    }),
                );
            }
            const whereAst = buildWhereAst(state.whereChain, params);
            const returning = compileReturningAst(state.returningNodes, params);
            const ast = {
                __proto__: null,
                kind: "update",
                table: state.table,
                assignments: dbFreeze(assignments),
                unfiltered: state.unfiltered,
                returning,
            };
            if (whereAst !== null) ast.where = whereAst;
            // R15: single statement-wide budget for this statement.
            assertStatementBindBudget(params);
            return { __proto__: null, ast: dbFreeze(ast), params: dbFreeze(params) };
        }

        function addWhere(mode, args) {
            const pred = resolvePredicateRecipe(args);
            if (pred === null) return builder;
            return cloneWith({
                whereChain: pushChain(state.whereChain, dbFreeze({ __proto__: null, mode, pred })),
            });
        }

        function addSimpleWhere(expr, mode = "and") {
            const pred = getBrand(expr).recipe;
            return cloneWith({
                whereChain: pushChain(
                    state.whereChain,
                    dbFreeze({ __proto__: null, mode, pred }),
                ),
            });
        }

        function addGroupWhere(mode, fn) {
            return addSimpleWhere(makeExpr(resolveGroupRecipe(fn)), mode);
        }

        const builder = {
            __proto__: null,
            set(colOrObj, maybeVal) {
                let chain = state.assignChain;
                if (typeof colOrObj === "string") {
                    if (maybeVal === undefined) {
                        return builder;
                    }
                    const valueRecipe =
                        maybeVal === null
                            ? dbFreeze({ __proto__: null, tag: "null" })
                            : toValueExprRecipe(maybeVal);
                    chain = pushChain(
                        chain,
                        dbFreeze({ __proto__: null, column: colOrObj, valueRecipe }),
                    );
                } else {
                    const entries = readOwnDataEntries(
                        colOrObj,
                        "update set() requires a column name or plain object",
                    );
                    for (let i = 0; i < entries.length; i++) {
                        const colName = entries[i][0];
                        const val = entries[i][1];
                        if (val === undefined) continue;
                        const valueRecipe =
                            val === null
                                ? dbFreeze({ __proto__: null, tag: "null" })
                                : toValueExprRecipe(val);
                        chain = pushChain(
                            chain,
                            dbFreeze({ __proto__: null, column: colName, valueRecipe }),
                        );
                    }
                }
                return cloneWith({ assignChain: chain });
            },
            where(...args) {
                return addWhere("and", args);
            },
            orWhere(...args) {
                return addWhere("or", args);
            },
            whereGroup(fn) {
                return addGroupWhere("and", fn);
            },
            orWhereGroup(fn) {
                return addGroupWhere("or", fn);
            },
            whereIn(column, values) {
                return addSimpleWhere(exprBuilder.inList(column, values));
            },
            whereNotIn(column, values) {
                return addSimpleWhere(exprBuilder.notInList(column, values));
            },
            whereNull(column) {
                return addSimpleWhere(exprBuilder.isNull(column));
            },
            whereNotNull(column) {
                return addSimpleWhere(exprBuilder.isNotNull(column));
            },
            whereBetween(column, low, high) {
                return addSimpleWhere(exprBuilder.between(column, low, high));
            },
            whereLike(column, pattern) {
                return addSimpleWhere(exprBuilder.like(column, pattern));
            },
            whereILike(column, pattern) {
                return addSimpleWhere(exprBuilder.iLike(column, pattern));
            },
            when(condition, fn) {
                if (typeof fn !== "function") {
                    throw new dbTypeError("when() callback must be a function");
                }
                return condition ? fn(builder) : builder;
            },
            unfiltered() {
                return cloneWith({ unfiltered: true });
            },
            returning(...args) {
                return cloneWith({
                    returningNodes: dbFreeze(parseReturningNodes(args)),
                });
            },
            returningAll() {
                return cloneWith({
                    returningNodes: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: mergeOptions(state.options, opts) });
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = buildAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async execute() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryExecute(t.id, t.isTx, ast, params, state.options))).value;
            },
            async all() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryAll(t.id, t.isTx, ast, params, state.options))).value;
            },
            async first() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryFirst(t.id, t.isTx, ast, params, state.options))).value;
            },
            async one() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryStrictOne(t.id, t.isTx, ast, params, state.options))).value;
            },
        };
        wrapBuilderTxOps(target, builder, ["execute", "all", "first", "one"]);
        const frozenBuilder = dbFreeze(builder);
        return setBrand(
            frozenBuilder,
            dbFreeze({
                __proto__: null,
                kind: "update_builder",
                hasReturning: () => state.returningNodes.length > 0,
                toAstParams: buildAstAndParams,
                bind: (nextTarget) => makeUpdateBuilder(nextTarget, state),
                getOptions: () => state.options,
            }),
        );
    }

    function initialUpdateState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            assignChain: null,
            whereChain: null,
            unfiltered: false,
            returningNodes: dbFreeze([]),
            options: undefined,
        });
    }

    function makeDeleteBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                whereChain: state.whereChain,
                unfiltered: state.unfiltered,
                returningNodes: state.returningNodes,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeDeleteBuilder(target, dbFreeze(nextState));
        }

        function buildAstAndParams() {
            const params = [];
            const whereAst = buildWhereAst(state.whereChain, params);
            const returning = compileReturningAst(state.returningNodes, params);
            const ast = {
                __proto__: null,
                kind: "delete",
                table: state.table,
                unfiltered: state.unfiltered,
                returning,
            };
            if (whereAst !== null) ast.where = whereAst;
            // R15: single statement-wide budget for this statement.
            assertStatementBindBudget(params);
            return { __proto__: null, ast: dbFreeze(ast), params: dbFreeze(params) };
        }

        function addWhere(mode, args) {
            const pred = resolvePredicateRecipe(args);
            if (pred === null) return builder;
            return cloneWith({
                whereChain: pushChain(state.whereChain, dbFreeze({ __proto__: null, mode, pred })),
            });
        }

        function addSimpleWhere(expr, mode = "and") {
            const pred = getBrand(expr).recipe;
            return cloneWith({
                whereChain: pushChain(
                    state.whereChain,
                    dbFreeze({ __proto__: null, mode, pred }),
                ),
            });
        }

        function addGroupWhere(mode, fn) {
            return addSimpleWhere(makeExpr(resolveGroupRecipe(fn)), mode);
        }

        const builder = {
            __proto__: null,
            where(...args) {
                return addWhere("and", args);
            },
            orWhere(...args) {
                return addWhere("or", args);
            },
            whereGroup(fn) {
                return addGroupWhere("and", fn);
            },
            orWhereGroup(fn) {
                return addGroupWhere("or", fn);
            },
            whereIn(column, values) {
                return addSimpleWhere(exprBuilder.inList(column, values));
            },
            whereNotIn(column, values) {
                return addSimpleWhere(exprBuilder.notInList(column, values));
            },
            whereNull(column) {
                return addSimpleWhere(exprBuilder.isNull(column));
            },
            whereNotNull(column) {
                return addSimpleWhere(exprBuilder.isNotNull(column));
            },
            whereBetween(column, low, high) {
                return addSimpleWhere(exprBuilder.between(column, low, high));
            },
            whereLike(column, pattern) {
                return addSimpleWhere(exprBuilder.like(column, pattern));
            },
            whereILike(column, pattern) {
                return addSimpleWhere(exprBuilder.iLike(column, pattern));
            },
            when(condition, fn) {
                if (typeof fn !== "function") {
                    throw new dbTypeError("when() callback must be a function");
                }
                return condition ? fn(builder) : builder;
            },
            unfiltered() {
                return cloneWith({ unfiltered: true });
            },
            returning(...args) {
                return cloneWith({
                    returningNodes: dbFreeze(parseReturningNodes(args)),
                });
            },
            returningAll() {
                return cloneWith({
                    returningNodes: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: mergeOptions(state.options, opts) });
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = buildAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async execute() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryExecute(t.id, t.isTx, ast, params, state.options))).value;
            },
            async all() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryAll(t.id, t.isTx, ast, params, state.options))).value;
            },
            async first() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryFirst(t.id, t.isTx, ast, params, state.options))).value;
            },
            async one() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await pinPromise(opQueryStrictOne(t.id, t.isTx, ast, params, state.options))).value;
            },
        };
        wrapBuilderTxOps(target, builder, ["execute", "all", "first", "one"]);
        const frozenBuilder = dbFreeze(builder);
        return setBrand(
            frozenBuilder,
            dbFreeze({
                __proto__: null,
                kind: "delete_builder",
                hasReturning: () => state.returningNodes.length > 0,
                toAstParams: buildAstAndParams,
                bind: (nextTarget) => makeDeleteBuilder(nextTarget, state),
                getOptions: () => state.options,
            }),
        );
    }

    function initialDeleteState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            whereChain: null,
            unfiltered: false,
            returningNodes: dbFreeze([]),
            options: undefined,
        });
    }

    function makeBoundSqlRunner(target, fragBrand, opts) {
        function compiledAstAndParams() {
            const compiled = compileFragment(fragBrand);
            return {
                __proto__: null,
                ast: dbFreeze({ __proto__: null, kind: "sql_fragment", segments: compiled.segments }),
                params: compiled.params,
            };
        }
        const runner = {
            __proto__: null,
            options(nextOpts) {
                return makeBoundSqlRunner(target, fragBrand, mergeOptions(opts, nextOpts));
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = compiledAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async execute() {
                target.ensureOpen();
                const { ast, params } = compiledAstAndParams();
                return unwrap(await pinPromise(opQueryExecute(target.id, target.isTx, ast, params, opts))).value;
            },
            async all() {
                target.ensureOpen();
                const { ast, params } = compiledAstAndParams();
                return unwrap(await pinPromise(opQueryAll(target.id, target.isTx, ast, params, opts))).value;
            },
            async first() {
                target.ensureOpen();
                const { ast, params } = compiledAstAndParams();
                return unwrap(await pinPromise(opQueryFirst(target.id, target.isTx, ast, params, opts))).value;
            },
            async one() {
                target.ensureOpen();
                const { ast, params } = compiledAstAndParams();
                return unwrap(await pinPromise(opQueryStrictOne(target.id, target.isTx, ast, params, opts))).value;
            },
            async *stream(streamOpts) {
                // A raw fragment cannot be portably paged with LIMIT/OFFSET
                // injection, so this iterates one bounded fetch in batches.
                // Raise maxRows via .options({ maxRows }) for larger results;
                // prefer a SelectBuilder.stream() for true paged streaming.
                const batch = normalizeStreamOptions(streamOpts);
                const rows = await pinPromise(runner.all());
                for (let start = 0; start < rows.length; start += batch) {
                    const end = start + batch < rows.length ? start + batch : rows.length;
                    for (let i = start; i < end; i++) {
                        yield readDenseArrayElement(rows, i, "invalid query result row");
                    }
                }
            },
        };
        wrapBuilderTxOps(target, runner, ["execute", "all", "first", "one"]);
        return dbFreeze(runner);
    }

    function select(tbl) {
        return makeSelectBuilder(null, initialSelectState(tbl));
    }

    function insertInto(tbl) {
        return makeInsertBuilder(null, initialInsertState(tbl));
    }

    function update(tbl) {
        return makeUpdateBuilder(null, initialUpdateState(tbl));
    }

    function deleteFrom(tbl) {
        return makeDeleteBuilder(null, initialDeleteState(tbl));
    }

    function attachAsyncDispose(handle, closeFn) {
        if (dbAsyncDispose !== null) {
            dbDefineProperty(handle, dbAsyncDispose, {
                __proto__: null,
                value: closeFn,
                enumerable: false,
                writable: false,
                configurable: false,
            });
        }
        return dbFreeze(handle);
    }

    function addHandleBuilderMethods(handleObj, target, rawExecOp, rawQueryOp, rawQueryOneOp) {
        function executeBoundBuilder(brand, opts) {
            const bound = brand.bind(target);
            const eff = opts !== undefined ? bound.options(opts) : bound;
            if (brand.kind === "select_builder") return eff.all();
            if (brand.hasReturning()) return eff.all();
            return eff.execute();
        }

        handleObj.dialect = target.dialect;

        handleObj.from = (tbl) => makeSelectBuilder(target, initialSelectState(tbl));
        handleObj.insertInto = (tbl) => makeInsertBuilder(target, initialInsertState(tbl));
        handleObj.update = (tbl) => makeUpdateBuilder(target, initialUpdateState(tbl));
        handleObj.deleteFrom = (tbl) => makeDeleteBuilder(target, initialDeleteState(tbl));

        handleObj.sql = (strings, ...values) => {
            submitEnsureOpen(target);
            const callArgs = [];
            arrayPush(callArgs, strings);
            for (let i = 0; i < values.length; i++) {
                arrayPush(callArgs, values[i]);
            }
            const frag = dbReflectApply(sql, undefined, callArgs);
            return makeBoundSqlRunner(target, getBrand(frag), undefined);
        };

        handleObj.run = async (queryOrFrag, opts) => {
            submitEnsureOpen(target);
            const brand = getBrand(queryOrFrag);
            if (brand !== undefined) {
                if (
                    brand.kind === "select_builder" ||
                    brand.kind === "insert_builder" ||
                    brand.kind === "update_builder" ||
                    brand.kind === "delete_builder"
                ) {
                    return await pinPromise(executeBoundBuilder(brand, opts));
                }
                if (brand.kind === "sql_fragment") {
                    if (fragmentIsMutation(brand, target.dialect)) {
                        throw new DbError(
                            "INVALID_PARAM",
                            "run() cannot report rowsAffected for a mutation sql fragment; use execute() for writes",
                        );
                    }
                    return await pinPromise(makeBoundSqlRunner(target, brand, normalizeOptions(opts)).all());
                }
            }
            throw new DbError("INVALID_PARAM", "run() requires a query builder or sql fragment");
        };

        handleObj.execute = async (sqlOrQuery, paramsOrOpts, maybeOpts) => {
            submitEnsureOpen(target);
            const brand = getBrand(sqlOrQuery);
            if (brand !== undefined) {
                if (brand.kind === "sql_fragment") {
                    return await pinPromise(makeBoundSqlRunner(
                        target,
                        brand,
                        normalizeOptions(paramsOrOpts),
                    ).execute());
                }
                if (
                    brand.kind === "insert_builder" ||
                    brand.kind === "update_builder" ||
                    brand.kind === "delete_builder"
                ) {
                    const bound = brand.bind(target);
                    return await pinPromise((paramsOrOpts !== undefined ? bound.options(paramsOrOpts) : bound).execute());
                }
                if (brand.kind === "select_builder") {
                    throw new DbError("INVALID_PARAM", "execute() cannot be called on a SelectBuilder");
                }
            }
            if (typeof sqlOrQuery !== "string") {
                throw new dbTypeError("sql must be a string, sql fragment, or mutation builder");
            }
            // Snapshot params/options synchronously at call time, before
            // queueing, so post-call caller mutation cannot change what
            // this operation executes.
            const snapParams = snapshotParamsInput(paramsOrOpts);
            const snapOpts = normalizeOptions(maybeOpts);
            return await pinPromise(runOnTarget(target, async () => {
                // Queued re-check: the handle may have closed (tx
                // finalized, savepoint child drained) while this
                // operation waited in the queue.
                target.ensureOpen();
                return unwrap(await pinPromise(rawExecOp(target.id, sqlOrQuery, snapParams, snapOpts))).value;
            }));
        };

        handleObj.query = async (sqlOrQuery, paramsOrOpts, maybeOpts) => {
            submitEnsureOpen(target);
            const brand = getBrand(sqlOrQuery);
            if (brand !== undefined) {
                if (brand.kind === "sql_fragment") {
                    return await pinPromise(makeBoundSqlRunner(
                        target,
                        brand,
                        normalizeOptions(paramsOrOpts),
                    ).all());
                }
                if (
                    brand.kind === "select_builder" ||
                    brand.kind === "insert_builder" ||
                    brand.kind === "update_builder" ||
                    brand.kind === "delete_builder"
                ) {
                    const bound = brand.bind(target);
                    return await pinPromise((paramsOrOpts !== undefined ? bound.options(paramsOrOpts) : bound).all());
                }
            }
            if (typeof sqlOrQuery !== "string") {
                throw new dbTypeError("sql must be a string, sql fragment, or query builder");
            }
            const snapParams = snapshotParamsInput(paramsOrOpts);
            const snapOpts = normalizeOptions(maybeOpts);
            return await pinPromise(runOnTarget(target, async () => {
                target.ensureOpen();
                return unwrap(await pinPromise(rawQueryOp(target.id, sqlOrQuery, snapParams, snapOpts))).value;
            }));
        };

        handleObj.queryOne = async (sqlOrQuery, paramsOrOpts, maybeOpts) => {
            submitEnsureOpen(target);
            const brand = getBrand(sqlOrQuery);
            if (brand !== undefined) {
                if (brand.kind === "sql_fragment") {
                    const compiled = compileFragment(brand);
                    const ast = dbFreeze({
                        __proto__: null,
                        kind: "sql_fragment",
                        segments: compiled.segments,
                    });
                    const snapOpts = normalizeOptions(paramsOrOpts);
                    return await pinPromise(runOnTarget(target, async () => {
                        target.ensureOpen();
                        return unwrap(
                            await pinPromise(opQueryOneCardinality(
                                target.id,
                                target.isTx,
                                ast,
                                compiled.params,
                                snapOpts,
                            )),
                        ).value;
                    }));
                }
                if (
                    brand.kind === "select_builder" ||
                    brand.kind === "insert_builder" ||
                    brand.kind === "update_builder" ||
                    brand.kind === "delete_builder"
                ) {
                    const sub = brand.toAstParams();
                    const effOpts = mergeOptions(brand.getOptions(), paramsOrOpts);
                    return await pinPromise(runOnTarget(target, async () => {
                        target.ensureOpen();
                        return unwrap(
                            await pinPromise(opQueryOneCardinality(
                                target.id,
                                target.isTx,
                                sub.ast,
                                sub.params,
                                effOpts,
                            )),
                        ).value;
                    }));
                }
            }
            if (typeof sqlOrQuery !== "string") {
                throw new dbTypeError("sql must be a string, sql fragment, or query builder");
            }
            const snapParams = snapshotParamsInput(paramsOrOpts);
            const snapOpts = normalizeOptions(maybeOpts);
            return await pinPromise(runOnTarget(target, async () => {
                target.ensureOpen();
                return unwrap(await pinPromise(rawQueryOneOp(target.id, sqlOrQuery, snapParams, snapOpts))).value;
            }));
        };
    }

    function makeTxDatabase(txId, isClosed, dialect, txState, scope) {
        let activeSavepoint = false;
        if (txState !== undefined && txState !== null && txState.activeSavepoints === undefined) {
            txState.activeSavepoints = 0;
        }
        // This handle's serialization scope. Savepoint children receive a
        // fresh child scope (see `runSavepointBody`), so their operations
        // serialize among themselves without waiting on the slot the
        // parent scope's savepoint operation is holding.
        const txScope =
            scope !== undefined && scope !== null ? scope : makeTxScope();

        // Queued-runtime open check: `isClosed()` covers the parent
        // handle (root `txClosed`, or an ancestor savepoint child's
        // drained `closed` flag), and this scope's own `closed` flag is
        // set only after the scope drains. It deliberately does NOT
        // consult `accepting`: operations queued before a savepoint
        // callback returned must still run (and settle) during the
        // drain that precedes RELEASE/ROLLBACK TO. Called at submit
        // time by builder terminals (via `requireBoundTarget`, which
        // is the queued runtime for tx-bound builders) and re-checked
        // inside every queued operation closure before its native op.
        function ensureOpen() {
            if (isClosed() || txScope.closed === true) {
                throw new DbError("CLOSED", "database transaction is closed");
            }
            if (txState.poisoned) {
                throw new DbError(
                    "SQL",
                    "transaction is poisoned after a failed savepoint operation",
                    undefined,
                    "TransactionPoisoned",
                );
            }
        }

        // Submit-time open check: like `ensureOpen`, plus this scope
        // must still be accepting new work. Savepoint children stop
        // accepting the moment their callback settles, so late calls
        // on a captured child handle reject immediately instead of
        // enqueueing behind the drain.
        function ensureAccepting() {
            ensureOpen();
            if (txScope.accepting === false) {
                throw new DbError("CLOSED", "database transaction is closed");
            }
        }

        // Retention holder: builders/runners bound to this target keep the
        // (registered) handle object reachable through target -> holder.
        const handleHolder = { __proto__: null, handle: null };
        const target = dbFreeze({
            __proto__: null,
            id: txId,
            isTx: true,
            dialect,
            ensureOpen,
            ensureAccepting,
            // Internal-only (R8): the chunked-insert loop consults
            // this handle scope's `closed`/`abortedByAncestor` flags
            // (and the `checkClosed` capture below, which is the
            // `isClosed()`/`txClosed` side) before EVERY chunk step.
            scope: txScope,
            checkClosed: () => isClosed(),
            savepoint,
            savepointInline: (name, fn) => runSavepointBody(name, fn),
            handleHolder,
            // Every queued tx operation (string execute/query/queryOne
            // via `runOnTarget`, and builder terminals via
            // `wrapBuilderTxOps`) funnels through here: re-check the
            // queued-runtime open state inside the queued closure,
            // right before the operation's native op runs. Leaf
            // flag (R8): the pump publishes this operation's promise
            // as `txScope.activeLeafOp` while it runs.
            enqueueOp:
                txState !== undefined && txState !== null
                    ? (fn) =>
                          enqueueTxOp(
                              txScope,
                              async () => {
                                  ensureOpen();
                                  return await pinPromise(fn());
                              },
                              true,
                          )
                    : undefined,
        });

        // R7: user savepoint names are validated exactly as the
        // native `Ident` rules validated them before (non-empty,
        // <= 128 UTF-8 bytes, no NUL/ASCII control bytes), because
        // the native savepoint identifier allocated below
        // (`__vael_sp_<n>`) no longer embeds the user name for the
        // Rust layer to validate. Mirrors the previous Rust-side
        // error shape (DATABASE / InvalidArgument / InvalidIdentifier).
        function assertValidSavepointName(name) {
            let bytes = 0;
            for (let i = 0; i < name.length; i++) {
                const code = dbReflectApply(dbStringCharCodeAt, name, [i]);
                if (code === 0 || code < 0x20 || code === 0x7f) {
                    throw new DbError(
                        "DATABASE",
                        "savepoint name must be a valid identifier",
                        "InvalidArgument",
                        "InvalidIdentifier",
                    );
                }
                if (code < 0x80) {
                    bytes += 1;
                } else if (code < 0x800) {
                    bytes += 2;
                } else if (code >= 0xd800 && code <= 0xdbff) {
                    // High surrogate: only a following low surrogate
                    // forms one 4-byte scalar. A lone high surrogate
                    // has no valid UTF-8 encoding, so reject it
                    // instead of counting a replacement character.
                    const next =
                        i + 1 < name.length
                            ? dbReflectApply(dbStringCharCodeAt, name, [i + 1])
                            : -1;
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        bytes += 4;
                        i++;
                    } else {
                        throw new DbError(
                            "INVALID_PARAM",
                            "savepoint name contains an unpaired UTF-16 surrogate",
                        );
                    }
                } else if (code >= 0xdc00 && code <= 0xdfff) {
                    // Unpaired low surrogate (a paired one is
                    // consumed with its high surrogate above).
                    throw new DbError(
                        "INVALID_PARAM",
                        "savepoint name contains an unpaired UTF-16 surrogate",
                    );
                } else {
                    bytes += 3;
                }
                if (bytes > 128) {
                    throw new DbError(
                        "DATABASE",
                        "savepoint name must be a valid identifier",
                        "InvalidArgument",
                        "InvalidIdentifier",
                    );
                }
            }
            if (bytes === 0) {
                throw new DbError(
                    "DATABASE",
                    "savepoint name must be a valid identifier",
                    "InvalidArgument",
                    "InvalidIdentifier",
                );
            }
        }

        // R7: unique native savepoint identifier per invocation, so
        // duplicate USER savepoint names can never collide on any
        // backend (SQLite/Postgres/MySQL savepoint stacks shadow by
        // name; an inner RELEASE/ROLLBACK TO would otherwise --
        // after an ancestor rollback removed the stack -- address
        // the wrong savepoint, or none). `__vael_sp_<n>` is a
        // strictly valid SQL identifier on every dialect.
        function allocateNativeSavepointName() {
            if (txState === undefined || txState === null) return null;
            if (txState.nextSpId === undefined) txState.nextSpId = 0;
            txState.nextSpId++;
            return "__vael_sp_" + txState.nextSpId;
        }

        // Savepoint body: runs an already-acquired scope slot (the public
        // `savepoint` acquires it via `enqueueTxOp`; the internal chunked
        // insert reuses the slot its queue-wrapped `execute()` already
        // holds). The child `sp` handle gets a fresh child scope, so
        // operations on `sp` -- including nested `sp.savepoint(...)` --
        // serialize on the child scope and never wait on this slot.
        // `nativeName`/`pendingCounted` (R7): the public `savepoint()`
        // allocates the unique native name and counts the pending
        // child savepoint on the parent scope AT SUBMISSION TIME,
        // before queueing; the inline chunked-insert path passes
        // neither and is counted/allocated here instead.
        async function runSavepointBody(name, fn, nativeName, pendingCounted, pendingState) {
            if (txState !== undefined && txState !== null) {
                txState.activeSavepoints = (txState.activeSavepoints || 0) + 1;
            }
            const childScope = makeTxScope();
            // Track this savepoint on its parent scope: registering
            // the child scope lets an abort of the parent cascade
            // down to it — and to the nested savepoint's own waiters
            // — instead of deadlocking. The pending counter itself
            // is incremented at submission time by `savepoint()`
            // (R7), so a savepoint still QUEUED behind a child-scope
            // operation is already visible to the check below; only
            // the inline path counts here.
            const parentScope = txScope;
            const countedHere = pendingCounted !== true;
            if (countedHere) {
                parentScope.pendingChildSavepoints =
                    (parentScope.pendingChildSavepoints || 0) + 1;
            }
            const spName =
                nativeName !== undefined && nativeName !== null
                    ? nativeName
                    : (allocateNativeSavepointName() ?? name);
            registerChildScope(parentScope, childScope);
            // R10: publish this child scope and the idempotent
            // pending-counter decrement to the public `savepoint()`
            // wrapper through the shared `pendingState`. The body
            // decrements synchronously right after RELEASE /
            // ROLLBACK TO settles (below, while this scope is still
            // registered), and the wrapper's `finally` reuses the
            // same guard so the counters can never drop twice — nor
            // survive into the microtask gap between this body's
            // return and the wrapper's resume, where an outer
            // finalization snapshot would see a stale pending count.
            if (pendingState !== undefined && pendingState !== null) {
                pendingState.childScope = childScope;
            }
            let localPendingDecremented = false;
            function decrementPendingOnce() {
                if (
                    pendingState !== undefined &&
                    pendingState !== null &&
                    typeof pendingState.decrementPendingOnce === "function"
                ) {
                    pendingState.decrementPendingOnce();
                    return;
                }
                if (localPendingDecremented) return;
                localPendingDecremented = true;
                if (countedHere && parentScope.pendingChildSavepoints > 0) {
                    parentScope.pendingChildSavepoints--;
                }
            }
            try {
                // Queued-runtime re-check before the native ENTER: if
                // the parent handle closed while this savepoint waited
                // in the queue, fail closed instead of issuing a native
                // savepoint op on a dead transaction.
                ensureOpen();
                unwrap(await pinPromise(opTxSavepoint(txId, "enter", spName)));
                const sp = makeTxDatabase(
                    txId,
                    () => childScope.closed === true || isClosed(),
                    dialect,
                    txState,
                    childScope,
                );
                let result;
                let fnError;
                let fnThrew = false;
                try {
                    // R11: NEVER pinPromise a caller callback's return
                    // value — it may be an ordinary object, function,
                    // proxy, or caller-owned promise, and defining an
                    // own property on it would mutate caller state.
                    // `pinPromise` stays on implementation-owned
                    // promises (native `op*` and `enqueueTxOp`). The
                    // callback is invoked DIRECTLY with ordinary
                    // ECMAScript semantics: no global
                    // `Promise.prototype.constructor` descriptor is
                    // ever swapped across caller code or this await.
                    result = await fn(sp);
                } catch (error) {
                    fnThrew = true;
                    fnError = error;
                }
                // The callback settled (returned OR threw). Stop
                // accepting NEW child operations at submit time, then
                // drain every already-queued child operation to
                // settlement BEFORE RELEASE / ROLLBACK TO, so a
                // fire-and-forget `childTx.execute(...)` the callback
                // started but did not await completes inside this
                // savepoint: released on success, rolled back cleanly
                // on failure, never leaking outside it. Only after the
                // drain is the child marked closed for queued-op
                // re-checks (`ensureOpen`) as well.
                childScope.accepting = false;
                // R7: capture ancestor-abort BEFORE this body's own
                // finalization abort below sets the flag itself. If
                // an ancestor already owns the rollback+release,
                // this savepoint must skip its native cleanup.
                const abortedByAncestorAtSettle =
                    childScope.abortedByAncestor === true;
                if ((childScope.pendingChildSavepoints || 0) > 0) {
                    // An unawaited nested savepoint is still open
                    // inside this child scope and may be suspended on
                    // a queued operation behind this scope's slot —
                    // draining via `enqueueTxOp(childScope, ...)`
                    // would deadlock against it. Abort the child
                    // scope instead: every suspended waiter (the
                    // nested savepoint's parent-handle call included)
                    // rejects immediately and cascades to the nested
                    // child scope, unwinding the cycle. Roll back to
                    // this savepoint directly, then surface
                    // SavepointsPending (or the callback's own error
                    // when the callback itself threw).
                    const savepointsPendingErr = new DbError(
                        "SQL",
                        "cannot release savepoint while nested savepoints are still active; release all savepoints before releasing this one",
                        undefined,
                        "SavepointsPending",
                    );
                    abortScope(childScope, savepointsPendingErr);
                    if (!abortedByAncestorAtSettle) {
                        // R8 single-owner cleanup across `await`: the
                        // abort above is THIS body's own, so an
                        // ancestor abort landing later is detected by
                        // `abortError` changing away from
                        // `savepointsPendingErr` (a cascading ancestor
                        // `abortScope` overwrites it). Re-check that
                        // before ROLLBACK TO, await any started leaf
                        // op so it completes (and is rolled back)
                        // before ROLLBACK TO runs, and re-check AGAIN
                        // after the rollback await before RELEASE: if
                        // an ancestor intervened it already rolled
                        // back and released this savepoint (LIFO), so
                        // issuing RELEASE now would fail -- and must
                        // not poison the transaction either.
                        const ancestorAbortedAfterSelfAbort = () =>
                            childScope.abortError !== savepointsPendingErr;
                        await pinPromise(awaitActiveLeafOps(childScope));
                        if (!ancestorAbortedAfterSelfAbort()) {
                            try {
                                unwrap(await pinPromise(opTxSavepoint(txId, "rollback", spName)));
                                if (!ancestorAbortedAfterSelfAbort()) {
                                    unwrap(await pinPromise(opTxSavepoint(txId, "release", spName)));
                                }
                            } catch {
                                if (
                                    !ancestorAbortedAfterSelfAbort() &&
                                    txState !== undefined &&
                                    txState !== null
                                ) {
                                    txState.poisoned = true;
                                }
                            }
                        }
                    }
                    // R10: the native ROLLBACK TO / RELEASE above has
                    // settled (or was skipped because an ancestor owns
                    // it) — drop the pending counters NOW, while this
                    // child scope is still registered, before yielding
                    // to any outer waiter.
                    decrementPendingOnce();
                    if (fnThrew) throw fnError;
                    throw savepointsPendingErr;
                }
                try {
                    await pinPromise(enqueueTxOp(childScope, () => {}));
                } catch {
                    // Preserve the callback outcome either way (an
                    // aborted scope rejects the drain immediately).
                }
                childScope.closed = true;
                // R7: re-check after the drain (an ancestor abort
                // may have landed while draining). When aborted by
                // an ancestor, SKIP the native rollback/release:
                // the ancestor's rollback+release already removed
                // this savepoint (LIFO), and issuing RELEASE /
                // ROLLBACK TO for it now would fail and poison the
                // transaction.
                const abortedByAncestorNow =
                    childScope.abortedByAncestor === true;
                if (fnThrew) {
                    if (!abortedByAncestorNow) {
                        // R8: check `abortedByAncestor` before
                        // ROLLBACK TO (above) AND again immediately
                        // after its `await`, before RELEASE -- an
                        // ancestor abort may land while the rollback
                        // is in flight, in which case the ancestor
                        // already owns (and performs) the release.
                        // The same re-check in the catch keeps a
                        // savepoint the ancestor already removed from
                        // poisoning the transaction.
                        try {
                            unwrap(await pinPromise(opTxSavepoint(txId, "rollback", spName)));
                            if (childScope.abortedByAncestor !== true) {
                                unwrap(await pinPromise(opTxSavepoint(txId, "release", spName)));
                            }
                        } catch {
                            if (
                                childScope.abortedByAncestor !== true &&
                                txState !== undefined &&
                                txState !== null
                            ) {
                                txState.poisoned = true;
                            }
                        }
                    }
                    // R10: ROLLBACK TO / RELEASE has settled above —
                    // decrement synchronously while still registered,
                    // before throwing to the outer waiter.
                    decrementPendingOnce();
                    throw fnError;
                }
                if (abortedByAncestorNow) {
                    // The callback returned normally, but an
                    // ancestor already rolled this savepoint back
                    // (and, for a root-tx abort, the whole
                    // transaction): surface the abort error instead
                    // of resolving with a result whose writes are
                    // gone. This preserves the pinned R6 behavior
                    // for orphaned savepoints settling after an
                    // ancestor rollback.
                    decrementPendingOnce();
                    throw (
                        childScope.abortError ??
                        new DbError(
                            "SQL",
                            "cannot release savepoint while nested savepoints are still active; release all savepoints before releasing this one",
                            undefined,
                            "SavepointsPending",
                        )
                    );
                }
                try {
                    unwrap(await pinPromise(opTxSavepoint(txId, "release", spName)));
                    // R10: RELEASE has settled — decrement the pending
                    // counters synchronously HERE, while this body
                    // still holds `childScope` registered and before
                    // returning/yielding to the outer waiter, so root
                    // finalization can never observe a stale pending
                    // count for this finished savepoint.
                    decrementPendingOnce();
                } catch (releaseErr) {
                    // R8: if an ancestor abort landed while this
                    // RELEASE was in flight, the ancestor already
                    // rolled back and released this savepoint
                    // cleanly -- do not poison the transaction for
                    // the resulting missing-savepoint failure.
                    if (
                        childScope.abortedByAncestor !== true &&
                        txState !== undefined &&
                        txState !== null
                    ) {
                        txState.poisoned = true;
                    }
                    decrementPendingOnce();
                    throw releaseErr;
                }
                // R9: re-check AFTER the RELEASE await: an ancestor
                // abort may have landed while RELEASE was in flight
                // (the ancestor rolled this savepoint back and owns
                // its cleanup). A savepoint aborted by an ancestor
                // must NEVER resolve with success here, even though
                // the native RELEASE itself succeeded.
                if (childScope.abortedByAncestor === true) throw childScope.abortError;
                return result;
            } finally {
                childScope.accepting = false;
                childScope.closed = true;
                // R10: idempotent backstop — the explicit
                // `decrementPendingOnce()` calls right after each
                // RELEASE / ROLLBACK TO settle above already dropped
                // the counters while this scope was registered; this
                // covers early throws (e.g. ENTER failure). For the
                // public path the shared guard is also consulted by
                // `savepoint()`'s wrapper `finally`, which still owns
                // the decrement when this body never started because
                // its waiter was rejected by `abortScope`.
                decrementPendingOnce();
                unregisterChildScope(parentScope, childScope);
                if (txState !== undefined && txState !== null && txState.activeSavepoints > 0) {
                    txState.activeSavepoints--;
                }
            }
        }

        async function savepoint(name, fn) {
            ensureAccepting();
            if (typeof name !== "string") {
                throw new DbError(
                    "INVALID_PARAM",
                    "savepoint name must be a string",
                    "InvalidArgument",
                    "InvalidIdentifier",
                );
            }
            if (typeof fn !== "function") {
                throw new dbTypeError("savepoint callback must be a function");
            }
            if (activeSavepoint) {
                throw new DbError(
                    "SQL",
                    "concurrent savepoints on the same transaction handle are not supported",
                );
            }
            assertValidSavepointName(name);
            activeSavepoint = true;
            // R7: count this savepoint on its parent scope
            // IMMEDIATELY, at submission time and BEFORE queueing
            // onto the scope, and allocate its unique native name
            // here too. A savepoint queued behind a child-scope
            // operation that is still running is therefore already
            // visible to the outer savepoint body's pending check
            // when the outer callback returns, instead of only
            // becoming visible once the queued body finally starts.
            // Both counters are dropped exactly once through the
            // shared `decrementPendingOnce()` below: the savepoint
            // body calls it synchronously right after RELEASE /
            // ROLLBACK TO settles (R10, closing the
            // unregister-to-settle microtask race), and the wrapper
            // `finally` calls it as the backstop for when the body
            // never started because its waiter was rejected by
            // `abortScope`.
            txScope.pendingChildSavepoints =
                (txScope.pendingChildSavepoints || 0) + 1;
            if (txState !== undefined && txState !== null) {
                // Counted synchronously at call time (and decremented when
                // the savepoint settles) so transaction finalization can
                // tell a still-pending PUBLIC savepoint at callback-return
                // time apart from transient internal savepoints (chunked
                // inserts), which must not trip SavepointsPending.
                txState.pendingPublicSavepoints =
                    (txState.pendingPublicSavepoints || 0) + 1;
            }
            const nativeName = allocateNativeSavepointName();
            // R10: shared state between this wrapper and the body.
            // The body publishes its `childScope` here and calls
            // `decrementPendingOnce()` right after RELEASE /
            // ROLLBACK TO settles; the wrapper's `finally` consults
            // the same guard, so each counter drops exactly once.
            const pendingState = {
                __proto__: null,
                childScope: null,
                decremented: false,
            };
            const decrementPendingOnce = () => {
                if (pendingState.decremented) return;
                pendingState.decremented = true;
                if (txScope.pendingChildSavepoints > 0) {
                    txScope.pendingChildSavepoints--;
                }
                if (
                    txState !== undefined &&
                    txState !== null &&
                    txState.pendingPublicSavepoints > 0
                ) {
                    txState.pendingPublicSavepoints--;
                }
            };
            pendingState.decrementPendingOnce = decrementPendingOnce;
            try {
                // Hold this handle scope's slot for the whole savepoint:
                // queued behind any prior operations on this handle, and
                // blocking later operations on this handle (enqueued
                // behind the slot) until RELEASE / ROLLBACK TO completes,
                // so a concurrent parent-handle write can never interleave
                // into the child savepoint or be rolled back by it.
                const res = await pinPromise(enqueueTxOp(txScope, () =>
                    runSavepointBody(name, fn, nativeName, true, pendingState),
                ));
                // R10: re-check AFTER the await resumes, before the
                // caller sees success. An ancestor abort may have
                // landed in the microtask gap between the body's
                // RELEASE settle and this resume (the body already
                // dropped the pending counters and unregistered, so
                // its own post-RELEASE check cannot see a later abort;
                // `isClosed()` is the root `txClosed` check for a
                // root-tx handle). A savepoint aborted by an ancestor
                // — or on a now-closed transaction — must ALWAYS
                // reject here instead of resolving with success.
                const childScope = pendingState.childScope;
                const txClosed = isClosed();
                if (
                    (childScope !== undefined &&
                        childScope !== null &&
                        childScope.abortedByAncestor === true) ||
                    txClosed
                ) {
                    throw (
                        (childScope !== undefined && childScope !== null
                            ? childScope.abortError
                            : null) ||
                        new DbError("CLOSED", "database transaction is closed")
                    );
                }
                return res;
            } finally {
                activeSavepoint = false;
                decrementPendingOnce();
            }
        }

        async function transaction() {
            ensureOpen();
            throw new DbError("SQL", "nested transactions are not supported");
        }

        async function close() {
            ensureOpen();
            throw new DbError("SQL", "cannot close a transaction handle directly");
        }

        const handle = {
            __proto__: null,
            savepoint,
            transaction,
            close,
        };
        addHandleBuilderMethods(handle, target, opTxExecute, opTxQuery, opTxQueryOne);
        const frozenTxHandle = attachAsyncDispose(handle, async () => {});
        handleHolder.handle = frozenTxHandle;
        // Internal brand (R8): lets the chunked-insert loop recover
        // the inline savepoint's child scope from the `sp` handle
        // `runSavepointBody` passes to its callback, so each chunk
        // step is tracked as that child scope's `activeLeafOp`
        // without exposing the scope on the public handle shape.
        return setBrand(
            frozenTxHandle,
            dbFreeze({ __proto__: null, kind: "tx_handle", scope: txScope, target }),
        );
    }

    // --- Vanilla-JS custom database providers ---------------------------
    // Providers defined with `defineDbProvider` run entirely in JS, but
    // every statement they receive is compiled by the shared Rust
    // `op_vael_db_compile` for the provider's dialect, so custom
    // providers inherit the fluent builders, `sql` fragments, dialect
    // placeholder numbering, and all native safety guards unchanged.

    function getCustomTarget(id) {
        if (typeof id !== "number" || id >= 0) return null;
        const rec = customTargetsById[dbStringCtor(id)];
        return rec === undefined ? null : rec;
    }

    function registerCustomTarget(rec) {
        const id = nextCustomTargetId;
        nextCustomTargetId--;
        rec.id = id;
        dbDefineProperty(customTargetsById, dbStringCtor(id), {
            __proto__: null,
            value: rec,
            writable: true,
            enumerable: false,
            configurable: true,
        });
        return id;
    }

    function unregisterCustomTarget(rec) {
        try {
            delete customTargetsById[dbStringCtor(rec.id)];
        } catch {
            // Best-effort registry cleanup.
        }
    }

    function unregisterCustomTargetId(id) {
        try {
            delete customTargetsById[dbStringCtor(id)];
        } catch {
            // Best-effort registry cleanup.
        }
    }

    function assertCustomSavepointName(name) {
        let valid = name.length >= 1 && name.length <= 128;
        if (valid) {
            for (let i = 0; i < name.length; i++) {
                const code = dbReflectApply(dbStringCharCodeAt, name, [i]);
                const isAlpha = (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
                const isDigit = code >= 48 && code <= 57;
                if (i === 0) {
                    if (!isAlpha && code !== 95) valid = false;
                } else if (!isAlpha && !isDigit && code !== 95) {
                    valid = false;
                }
                if (!valid) break;
            }
        }
        if (!valid) {
            throw new DbError(
                "DATABASE",
                "savepoint name must be a valid identifier",
                "InvalidArgument",
                "InvalidIdentifier",
            );
        }
    }

    function compileAstForCustom(dialect, ast, params, mode) {
        if (typeof rawOpCompile === "function") {
            const input = dbFreeze({
                __proto__: null,
                kind: "ast",
                dialect,
                ast,
                params,
                mode: mode === undefined ? "query" : mode,
            });
            return unwrap(dbReflectApply(rawOpCompile, undefined, [input])).value;
        }
        return unwrap(opQueryToSql(dialect, ast, params)).value;
    }

    function compileRawForCustom(dialect, sql, params, opts) {
        if (typeof rawOpCompile !== "function") {
            throw new DbError(
                "DATABASE",
                "custom database provider compilation is unavailable",
                "Unsupported",
            );
        }
        const allowUnusedParams =
            opts !== undefined &&
            opts !== null &&
            dbHasOwn(opts, "unusedParams") &&
            opts.unusedParams === "ignore";
        const input = {
            __proto__: null,
            kind: "raw",
            dialect,
            sql,
            params: params === undefined ? null : params,
            allowUnusedParams,
        };
        return unwrap(dbReflectApply(rawOpCompile, undefined, [input])).value;
    }

    function wrapProviderError(err) {
        // Genuine DbErrors constructed by this module (branded in the
        // constructor) propagate untouched; forged lookalikes
        // (`err instanceof Error` with a spoofed name/code, or even a
        // crafted DbError-prototype object) are sanitized like any
        // other provider failure, never trusted.
        if (
            err !== null &&
            (typeof err === "object" || typeof err === "function") &&
            !opIsProxy(err)
        ) {
            try {
                if (dbWeakSetHas(brandedDbErrors, err) === true) return err;
            } catch {
                // Fall through to the sanitized generic error.
            }
        }
        return new DbError("DATABASE", "custom database provider operation failed");
    }

    function normalizeCustomQueryOptions(opts) {
        const out = {
            __proto__: null,
            maxRows: 1000,
            maxBytes: 1048576,
            timeoutMs: undefined,
            unusedParams: undefined,
        };
        if (opts === undefined || opts === null) return out;
        if (dbHasOwn(opts, "maxRows")) {
            const v = opts.maxRows;
            if (!dbIsSafeInteger(v) || v < 1 || v > 100000) {
                throw new DbError(
                    "INVALID_PARAM",
                    "maxRows must be an integer between 1 and 100000",
                );
            }
            out.maxRows = v;
        }
        if (dbHasOwn(opts, "maxBytes")) {
            const v = opts.maxBytes;
            if (!dbIsSafeInteger(v) || v < 1 || v > 33554432) {
                throw new DbError(
                    "INVALID_PARAM",
                    "maxBytes must be an integer between 1 and 33554432",
                );
            }
            out.maxBytes = v;
        }
        if (dbHasOwn(opts, "timeoutMs")) {
            const v = opts.timeoutMs;
            if (!dbIsSafeInteger(v) || v < 1 || v > 300000) {
                throw new DbError(
                    "INVALID_PARAM",
                    "timeoutMs must be an integer between 1 and 300000",
                );
            }
            out.timeoutMs = v;
        }
        if (dbHasOwn(opts, "unusedParams")) {
            const v = opts.unusedParams;
            if (v !== "error" && v !== "ignore") {
                throw new DbError(
                    "INVALID_PARAM",
                    'query options.unusedParams must be "error" or "ignore"',
                );
            }
            out.unusedParams = v;
        }
        return out;
    }

    function providerOpts(norm) {
        const out = { __proto__: null, maxRows: norm.maxRows, maxBytes: norm.maxBytes };
        if (norm.timeoutMs !== undefined) out.timeoutMs = norm.timeoutMs;
        if (norm.unusedParams !== undefined) out.unusedParams = norm.unusedParams;
        return out;
    }

    const MAX_ROW_NODES = 65536;

    // Single-pass plain-data clone of one custom-provider row value
    // with the row budget charged DURING cloning: cumulative UTF-8
    // bytes (strings and keys, counted with the capped UTF-8 counter —
    // never UTF-16 `.length` heuristics) and cumulative node count are
    // enforced before each allocation, ancestors-stack cycle detection
    // uses `setArrayIndex` (never spread), genuine `Uint8Array`/`Date`
    // payloads are recognized through the captured internal-slot
    // getters BEFORE any copy, and every non-plain object (Map, Set,
    // RegExp, class instances, proxies, functions, symbols) rejects
    // cleanly instead of silently becoming `{}`. No post-hoc byte
    // recount exists, so spoofed `byteLength` properties or nested
    // BigInts can never bypass `maxBytes`.
    function cloneRowValueWithBudget(value, budget) {
        const ancestors = [];
        function charge(bytes) {
            budget.bytes += bytes;
            if (budget.bytes > budget.maxBytes) throw rowLimitExceeded();
        }
        function cloneValue(current, depth) {
            budget.nodes += 1;
            if (budget.nodes > MAX_ROW_NODES) throw rowLimitExceeded();
            if (current === null) return null;
            const currentType = typeof current;
            if (currentType === "string") {
                charge(utf8ByteLengthCapped(current, budget.maxBytes - budget.bytes));
                return current;
            }
            if (currentType === "number") {
                charge(8);
                return current;
            }
            if (currentType === "boolean") {
                charge(1);
                return current;
            }
            if (currentType === "bigint") {
                charge(16);
                return current;
            }
            if (currentType !== "object" || opIsProxy(current)) {
                throw new DbError("DATABASE", "custom provider returned an invalid row value");
            }
            const uint8Len = genuineUint8ByteLength(current);
            if (uint8Len !== null) {
                // Budget first: an over-budget payload rejects before
                // any copy is allocated.
                charge(uint8Len);
                const copy = new dbUint8Array(uint8Len);
                try {
                    dbReflectApply(dbUint8Set, copy, [current]);
                } catch {
                    throw new DbError(
                        "DATABASE",
                        "custom provider returned an invalid row value",
                    );
                }
                return copy;
            }
            let dateTime;
            let isDate = false;
            try {
                dateTime = dbReflectApply(dbDateGetTime, current, []);
                isDate = true;
            } catch {
                // Not a genuine Date: fall through to plain-data rules.
            }
            if (isDate) {
                charge(16);
                return new dbDate(dateTime);
            }
            if (depth > 16) {
                throw new DbError("DATABASE", "custom provider returned an invalid row value");
            }
            for (let i = 0; i < ancestors.length; i++) {
                if (ancestors[i] === current) {
                    throw new DbError(
                        "DATABASE",
                        "custom provider returned an invalid row value",
                    );
                }
            }
            if (dbIsArray(current)) {
                const len = current.length;
                if (len > MAX_ROW_NODES - budget.nodes) throw rowLimitExceeded();
                const out = new Array(len);
                setArrayIndex(ancestors, ancestors.length, current);
                try {
                    for (let i = 0; i < len; i++) {
                        const desc = dbGetOwnPropDesc(current, dbStringCtor(i));
                        if (!desc || !dbHasOwn(desc, "value")) {
                            throw new DbError(
                                "DATABASE",
                                "custom provider returned an invalid row value",
                            );
                        }
                        setArrayIndex(out, i, cloneValue(desc.value, depth + 1));
                    }
                } finally {
                    arrayPop(ancestors);
                }
                return out;
            }
            if (!isPlainObject(current)) {
                throw new DbError("DATABASE", "custom provider returned an invalid row value");
            }
            const keys = dbKeys(current);
            if (keys.length > MAX_ROW_NODES - budget.nodes) throw rowLimitExceeded();
            const out = {};
            setArrayIndex(ancestors, ancestors.length, current);
            try {
                for (let i = 0; i < keys.length; i++) {
                    const key = keys[i];
                    charge(utf8ByteLengthCapped(key, budget.maxBytes - budget.bytes));
                    const desc = dbGetOwnPropDesc(current, key);
                    if (!desc || !dbHasOwn(desc, "value")) {
                        throw new DbError(
                            "DATABASE",
                            "custom provider returned an invalid row value",
                        );
                    }
                    // defineProperty (never [[Set]]) so a "__proto__"
                    // column becomes a plain own data property, never a
                    // prototype write.
                    dbDefineProperty(out, key, {
                        __proto__: null,
                        value: cloneValue(desc.value, depth + 1),
                        writable: true,
                        enumerable: true,
                        configurable: true,
                    });
                }
            } finally {
                arrayPop(ancestors);
            }
            return out;
        }
        return cloneValue(value, 0);
    }

    function rowLimitExceeded() {
        return new DbError(
            "DATABASE",
            "query result exceeds maxRows or maxBytes limits",
            "Overflow",
            "RowLimitExceeded",
        );
    }

    function normalizeCustomRows(result, norm) {
        let rawRows;
        // Proxy checks come BEFORE every `dbIsArray`: calling it (or
        // any property read) on a Proxy would fire traps, and on a
        // revoked Proxy it throws a raw TypeError instead of the
        // sanitized DbError below.
        if (
            result !== null &&
            typeof result === "object" &&
            !opIsProxy(result) &&
            dbIsArray(result)
        ) {
            rawRows = result;
        } else if (result !== null && typeof result === "object" && !opIsProxy(result)) {
            const desc = dbGetOwnPropDesc(result, "rows");
            if (
                !desc ||
                !dbHasOwn(desc, "value") ||
                opIsProxy(desc.value) ||
                !dbIsArray(desc.value)
            ) {
                throw new DbError("DATABASE", "custom provider returned an invalid query result");
            }
            rawRows = desc.value;
        } else {
            throw new DbError("DATABASE", "custom provider returned an invalid query result");
        }
        if (rawRows.length > norm.maxRows) throw rowLimitExceeded();
        const budget = {
            __proto__: null,
            maxBytes: norm.maxBytes,
            bytes: 0,
            nodes: 0,
        };
        const out = new Array(rawRows.length);
        for (let i = 0; i < rawRows.length; i++) {
            const desc = dbGetOwnPropDesc(rawRows, dbStringCtor(i));
            if (!desc || !dbHasOwn(desc, "value")) {
                throw new DbError("DATABASE", "custom provider returned an invalid row");
            }
            // A top-level row must be a plain column record: a
            // Uint8Array/Date/class instance returned *as* the row
            // (rather than as a field value) is invalid, even though
            // those types clone fine as nested field values.
            if (!isPlainObject(desc.value)) {
                throw new DbError("DATABASE", "custom provider returned an invalid row");
            }
            const cloned = cloneRowValueWithBudget(desc.value, budget);
            if (cloned === null || typeof cloned !== "object" || dbIsArray(cloned)) {
                throw new DbError("DATABASE", "custom provider returned an invalid row");
            }
            setArrayIndex(out, i, cloned);
        }
        return out;
    }

    function normalizeCustomExecute(result) {
        if (result === null || typeof result !== "object" || opIsProxy(result)) {
            throw new DbError("DATABASE", "custom provider returned an invalid execute result");
        }
        const desc = dbGetOwnPropDesc(result, "rowsAffected");
        if (!desc || !dbHasOwn(desc, "value")) {
            throw new DbError("DATABASE", "custom provider returned an invalid execute result");
        }
        let rowsAffected = desc.value;
        if (typeof rowsAffected === "bigint") {
            if (rowsAffected > 9007199254740991n || rowsAffected < 0n) {
                throw new DbError("DATABASE", "custom provider returned an invalid execute result");
            }
            rowsAffected = dbNumberCtor(rowsAffected);
        }
        if (!dbIsSafeInteger(rowsAffected) || rowsAffected < 0) {
            throw new DbError("DATABASE", "custom provider returned an invalid execute result");
        }
        const out = {};
        dbDefineProperty(out, "rowsAffected", {
            __proto__: null,
            value: rowsAffected,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        return dbFreeze(out);
    }

    async function customRunQuery(rec, sql, params, opts) {
        rec.ensureUsable();
        const norm = normalizeCustomQueryOptions(opts);
        let result;
        try {
            result = await pinPromise(rec.queryFn(sql, params, providerOpts(norm)));
        } catch (err) {
            throw wrapProviderError(err);
        }
        return normalizeCustomRows(result, norm);
    }

    async function customRunQueryCapped(rec, sql, params, opts, rowCap) {
        rec.ensureUsable();
        const norm = normalizeCustomQueryOptions(opts);
        // Honor the caller's normalized budgets strictly: maxBytes is
        // never widened, and maxRows is clamped to the cardinality the
        // caller actually asked for (1 for first/exists, 2 for one).
        const capped = {
            __proto__: null,
            maxRows: rowCap === undefined ? norm.maxRows : norm.maxRows < rowCap ? norm.maxRows : rowCap,
            maxBytes: norm.maxBytes,
            timeoutMs: norm.timeoutMs,
            unusedParams: norm.unusedParams,
        };
        let result;
        try {
            result = await pinPromise(rec.queryFn(sql, params, providerOpts(capped)));
        } catch (err) {
            throw wrapProviderError(err);
        }
        return normalizeCustomRows(result, capped);
    }

    async function customRunExecute(rec, sql, params, opts) {
        rec.ensureUsable();
        const norm = normalizeCustomQueryOptions(opts);
        let result;
        try {
            result = await pinPromise(rec.executeFn(sql, params, providerOpts(norm)));
        } catch (err) {
            throw wrapProviderError(err);
        }
        return normalizeCustomExecute(result);
    }

    async function customAstQuery(rec, ast, params, opts) {
        const compiled = compileAstForCustom(rec.dialect, ast, params);
        const rows = await customRunQuery(rec, compiled.sql, compiled.params, opts);
        return { ok: true, value: rows };
    }

    async function customAstExecute(rec, ast, params, opts) {
        const compiled = compileAstForCustom(rec.dialect, ast, params);
        const result = await customRunExecute(rec, compiled.sql, compiled.params, opts);
        return { ok: true, value: result };
    }

    async function customAstFirst(rec, ast, params, opts) {
        const compiled = compileAstForCustom(rec.dialect, ast, params, "first");
        const rows = await customRunQueryCapped(rec, compiled.sql, compiled.params, opts, 1);
        return { ok: true, value: rows.length > 0 ? rows[0] : null };
    }

    async function customAstStrictOne(rec, ast, params, opts) {
        const compiled = compileAstForCustom(rec.dialect, ast, params, "one");
        const rows = await customRunQueryCapped(rec, compiled.sql, compiled.params, opts, 2);
        if (rows.length === 0) {
            throw new DbError("CARDINALITY", "expected exactly one row, got none", "NoRows");
        }
        if (rows.length > 1) {
            throw new DbError("CARDINALITY", "expected exactly one row, got more than one", "TooManyRows");
        }
        return { ok: true, value: rows[0] };
    }

    async function customAstOneCardinality(rec, ast, params, opts) {
        const compiled = compileAstForCustom(rec.dialect, ast, params, "one");
        const rows = await customRunQueryCapped(rec, compiled.sql, compiled.params, opts, 2);
        if (rows.length > 1) {
            throw new DbError("CARDINALITY", "expected at most one row, got more than one", "TooManyRows");
        }
        return { ok: true, value: rows.length > 0 ? rows[0] : null };
    }

    async function customAstExists(rec, ast, params, opts) {
        const compiled = compileAstForCustom(rec.dialect, ast, params, "exists");
        const rows = await customRunQueryCapped(rec, compiled.sql, compiled.params, opts, 1);
        return { ok: true, value: rows.length > 0 };
    }

    async function customRawQuery(rec, sql, params, opts) {
        const compiled = compileRawForCustom(rec.dialect, sql, params, opts);
        const rows = await customRunQuery(rec, compiled.sql, compiled.params, opts);
        return { ok: true, value: rows };
    }

    async function customRawExecute(rec, sql, params, opts) {
        const compiled = compileRawForCustom(rec.dialect, sql, params, opts);
        const result = await customRunExecute(rec, compiled.sql, compiled.params, opts);
        return { ok: true, value: result };
    }

    async function customRawQueryOne(rec, sql, params, opts) {
        const compiled = compileRawForCustom(rec.dialect, sql, params, opts);
        const rows = await customRunQueryCapped(rec, compiled.sql, compiled.params, opts, 2);
        if (rows.length > 1) {
            throw new DbError("CARDINALITY", "expected at most one row, got more than one", "TooManyRows");
        }
        return { ok: true, value: rows.length > 0 ? rows[0] : null };
    }

    function snapshotProviderMethod(conn, name) {
        let cur = conn;
        // The prototype walk stops BEFORE `Object.prototype`: methods
        // inherited from there (including a poisoned
        // `Object.prototype.transaction`) are never provider methods.
        // A Proxy anywhere on the chain — or a Proxy method value —
        // rejects as present-but-invalid instead of firing traps.
        for (
            let depth = 0;
            depth < 12 && cur !== null && cur !== undefined && cur !== dbObjectProto;
            depth++
        ) {
            if (opIsProxy(cur)) return { present: true, fn: null };
            const desc = dbGetOwnPropDesc(cur, name);
            if (desc !== undefined && desc !== null) {
                if (!dbHasOwn(desc, "value")) return { present: true, fn: null };
                if (opIsProxy(desc.value)) return { present: true, fn: null };
                return {
                    present: true,
                    fn: typeof desc.value === "function" ? desc.value : null,
                };
            }
            cur = dbGetProto(cur);
        }
        return { present: false, fn: null };
    }

    function snapshotProviderConnection(conn, label) {
        if (conn === null || typeof conn !== "object" || opIsProxy(conn)) {
            throw new DbError("CONFIG", `${label} must return a connection object`);
        }
        const queryM = snapshotProviderMethod(conn, "query");
        const executeM = snapshotProviderMethod(conn, "execute");
        if (queryM.fn === null || executeM.fn === null) {
            throw new DbError("CONFIG", `${label} connection must provide query() and execute()`);
        }
        const optional = dbCreate(null);
        const optionalNames = [
            "transaction",
            "begin",
            "batch",
            "close",
            "commit",
            "rollback",
            "savepoint",
            "releaseSavepoint",
            "rollbackToSavepoint",
        ];
        for (let i = 0; i < optionalNames.length; i++) {
            const name = optionalNames[i];
            const m = snapshotProviderMethod(conn, name);
            if (m.present && m.fn === null) {
                throw new DbError("CONFIG", `${label} connection method ${name} must be a function`);
            }
            dbDefineProperty(optional, name, {
                __proto__: null,
                value: m.fn,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        const wrap2 = (fn) => (a, b) => dbReflectApply(fn, conn, [a, b]);
        const wrap1 = (fn) => (a) => dbReflectApply(fn, conn, [a]);
        const wrap0 = (fn) => () => dbReflectApply(fn, conn, []);
        const out = {
            __proto__: null,
            conn,
            query: (sql, params, opts) => dbReflectApply(queryM.fn, conn, [sql, params, opts]),
            execute: (sql, params, opts) => dbReflectApply(executeM.fn, conn, [sql, params, opts]),
            transaction: optional.transaction !== null ? wrap2(optional.transaction) : null,
            begin: optional.begin !== null ? wrap1(optional.begin) : null,
            batch: optional.batch !== null ? wrap1(optional.batch) : null,
            close: optional.close !== null ? wrap0(optional.close) : null,
            commit: optional.commit !== null ? wrap0(optional.commit) : null,
            rollback: optional.rollback !== null ? wrap0(optional.rollback) : null,
            savepoint: optional.savepoint !== null ? wrap1(optional.savepoint) : null,
            savepointArity: optional.savepoint !== null ? optional.savepoint.length : 0,
            savepointWithCallback:
                optional.savepoint !== null && optional.savepoint.length >= 2
                    ? (name, cb) => dbReflectApply(optional.savepoint, conn, [name, cb])
                    : null,
            releaseSavepoint: optional.releaseSavepoint !== null ? wrap1(optional.releaseSavepoint) : null,
            rollbackToSavepoint: optional.rollbackToSavepoint !== null ? wrap1(optional.rollbackToSavepoint) : null,
        };
        return out;
    }

    function readConfigDataField(obj, key) {
        if (!dbHasOwn(obj, key)) return undefined;
        const desc = dbGetOwnPropDesc(obj, key);
        if (!desc || !dbHasOwn(desc, "value")) {
            throw new DbError("CONFIG", "configuration field must be a data property");
        }
        return desc.value;
    }

    const MAX_OPTIONS_NODES = 256;
    const MAX_OPTIONS_BYTES = 16384;
    const MAX_OPTIONS_DEPTH = 16;
    // Built-in driver configs are converted to JSON in Rust with a
    // total nesting depth budget (config -> options -> ...), so the
    // built-in options walker is stricter than the custom-provider one.
    const MAX_BUILTIN_OPTIONS_DEPTH = 3;

    // Single-pass plain-data options clone/validate with cumulative
    // budgets charged DURING the walk: node count, UTF-8 bytes
    // (strings and keys via the capped counter, never `.length`), and
    // depth. Ancestors are tracked with `setArrayIndex` (never spread,
    // so a DAG counts every occurrence against the budgets). Proxies,
    // accessors, BigInt, functions, symbols, and non-plain objects
    // reject cleanly — no `JSON.stringify`, so no `toJSON()` hook or
    // getter ever fires.
    function cloneOptionsValueWithBudget(value, budget, ancestors, depth) {
        budget.nodes += 1;
        if (budget.nodes > budget.maxNodes) {
            throw new DbError("CONFIG", "options exceeds the maximum number of fields");
        }
        if (depth > budget.maxDepth) {
            throw new DbError("CONFIG", "options nesting exceeds limit");
        }
        if (value === null) return null;
        const valueType = typeof value;
        if (valueType === "string") {
            budget.bytes += utf8ByteLengthCapped(value, budget.maxBytes - budget.bytes);
            if (budget.bytes > budget.maxBytes) {
                throw new DbError("CONFIG", "options exceeds the maximum size");
            }
            return value;
        }
        if (valueType === "number" || valueType === "boolean") {
            budget.bytes += 16;
            if (budget.bytes > budget.maxBytes) {
                throw new DbError("CONFIG", "options exceeds the maximum size");
            }
            return value;
        }
        if (valueType === "undefined") return undefined;
        if (valueType !== "object" || opIsProxy(value)) {
            throw new DbError("CONFIG", "options must contain only plain data");
        }
        for (let i = 0; i < ancestors.length; i++) {
            if (ancestors[i] === value) {
                throw new DbError("CONFIG", "options must not contain cycles");
            }
        }
        if (dbIsArray(value)) {
            const len = value.length;
            if (len > budget.maxNodes - budget.nodes) {
                throw new DbError("CONFIG", "options exceeds the maximum number of fields");
            }
            const out = new Array(len);
            setArrayIndex(ancestors, ancestors.length, value);
            try {
                for (let i = 0; i < len; i++) {
                    const desc = dbGetOwnPropDesc(value, dbStringCtor(i));
                    if (!desc || !dbHasOwn(desc, "value")) {
                        throw new DbError(
                            "CONFIG",
                            "options array entries must be data properties",
                        );
                    }
                    setArrayIndex(
                        out,
                        i,
                        cloneOptionsValueWithBudget(desc.value, budget, ancestors, depth + 1),
                    );
                }
            } finally {
                arrayPop(ancestors);
            }
            return out;
        }
        if (!isPlainObject(value)) {
            throw new DbError("CONFIG", "options must contain only plain data");
        }
        const keys = dbKeys(value);
        if (keys.length > budget.maxNodes - budget.nodes) {
            throw new DbError("CONFIG", "options exceeds the maximum number of fields");
        }
        const out = dbCreate(null);
        setArrayIndex(ancestors, ancestors.length, value);
        try {
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                budget.bytes += utf8ByteLengthCapped(key, budget.maxBytes - budget.bytes);
                if (budget.bytes > budget.maxBytes) {
                    throw new DbError("CONFIG", "options exceeds the maximum size");
                }
                const desc = dbGetOwnPropDesc(value, key);
                if (!desc || !dbHasOwn(desc, "value")) {
                    throw new DbError("CONFIG", "options fields must be data properties");
                }
                dbDefineProperty(out, key, {
                    __proto__: null,
                    value: cloneOptionsValueWithBudget(
                        desc.value,
                        budget,
                        ancestors,
                        depth + 1,
                    ),
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
        } finally {
            arrayPop(ancestors);
        }
        return out;
    }

    function validateAndCloneOptions(optionsVal) {
        if (optionsVal === undefined) return dbCreate(null);
        if (opIsProxy(optionsVal) || !isPlainObject(optionsVal)) {
            throw new DbError("CONFIG", "options must be a plain object");
        }
        const keys = dbKeys(optionsVal);
        if (keys.length > 64) {
            throw new DbError("CONFIG", "options exceeds the maximum number of fields");
        }
        const budget = {
            __proto__: null,
            nodes: 0,
            bytes: 0,
            maxNodes: MAX_OPTIONS_NODES,
            maxBytes: MAX_OPTIONS_BYTES,
            maxDepth: MAX_OPTIONS_DEPTH,
        };
        return cloneOptionsValueWithBudget(optionsVal, budget, [], 0);
    }

    function validateBuiltinConfigOptions(config) {
        if (!dbHasOwn(config, "options")) return;
        const optionsVal = readConfigDataField(config, "options");
        if (optionsVal === undefined) return;
        if (opIsProxy(optionsVal) || !isPlainObject(optionsVal)) {
            throw new DbError("CONFIG", "options must be a plain object");
        }
        const keys = dbKeys(optionsVal);
        if (keys.length > 64) {
            throw new DbError("CONFIG", "options exceeds the maximum number of fields");
        }
        const budget = {
            __proto__: null,
            nodes: 0,
            bytes: 0,
            maxNodes: MAX_OPTIONS_NODES,
            maxBytes: MAX_OPTIONS_BYTES,
            maxDepth: MAX_BUILTIN_OPTIONS_DEPTH,
        };
        cloneOptionsValueWithBudget(optionsVal, budget, [], 0);
    }

    function isValidProviderName(name) {
        if (typeof name !== "string") return false;
        if (name.length < 1 || name.length > 64) return false;
        for (let i = 0; i < name.length; i++) {
            const code = dbReflectApply(dbStringCharCodeAt, name, [i]);
            const isLower = code >= 97 && code <= 122;
            const isDigit = code >= 48 && code <= 57;
            if (i === 0) {
                if (!isLower) return false;
            } else if (!isLower && !isDigit && code !== 46 && code !== 95 && code !== 45) {
                return false;
            }
        }
        return true;
    }

    function defineDbProvider(spec) {
        if (spec === null || typeof spec !== "object" || opIsProxy(spec) || !isPlainObject(spec)) {
            throw new DbError("CONFIG", "provider spec must be a plain object");
        }
        const keys = dbKeys(spec);
        let name;
        let dialect = "sqlite";
        let openFn;
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            if (key !== "name" && key !== "dialect" && key !== "open") {
                throw new DbError("CONFIG", "provider spec contains an unknown field");
            }
            const desc = dbGetOwnPropDesc(spec, key);
            if (!desc || !dbHasOwn(desc, "value")) {
                throw new DbError("CONFIG", "provider spec fields must be data properties");
            }
            if (key === "name") name = desc.value;
            else if (key === "dialect") dialect = desc.value;
            else openFn = desc.value;
        }
        if (!isValidProviderName(name)) {
            throw new DbError(
                "CONFIG",
                "provider name must be a lowercase slug matching [a-z][a-z0-9._-]{0,63}",
            );
        }
        if (BUILTIN_DRIVER_NAMES[name] === true) {
            throw new DbError("CONFIG", "provider name collides with a built-in driver name");
        }
        if (typeof dialect !== "string" || DB_DIALECT_NAMES[dialect] !== true) {
            throw new DbError("CONFIG", "provider dialect is not recognized");
        }
        if (typeof openFn !== "function" || opIsProxy(openFn)) {
            throw new DbError("CONFIG", "provider open must be a function");
        }
        const provider = {
            __proto__: null,
            name,
            dialect,
            open: openFn,
        };
        dbFreeze(provider);
        return setBrand(
            provider,
            dbFreeze({ __proto__: null, kind: "db_provider", name, dialect, openFn, provider }),
        );
    }

    function providerMetaFrom(value) {
        const brand = getBrand(value);
        if (brand !== undefined && brand.kind === "db_provider") return brand;
        if (value !== null && typeof value === "object" && isPlainObject(value)) {
            const provider = defineDbProvider(value);
            return getBrand(provider);
        }
        throw new DbError("CONFIG", "expected a provider returned by defineDbProvider or a provider spec");
    }

    function registerDbProvider(providerOrSpec, opts) {
        const meta = providerMetaFrom(providerOrSpec);
        let replace = false;
        if (opts !== undefined) {
            if (opts === null || typeof opts !== "object" || opIsProxy(opts) || !isPlainObject(opts)) {
                throw new DbError("CONFIG", "register options must be a plain object");
            }
            const entries = readOwnDataEntries(opts, "register options must be a plain object");
            for (let i = 0; i < entries.length; i++) {
                if (entries[i][0] !== "replace") {
                    throw new DbError("CONFIG", "register options contain an unknown field");
                }
                if (typeof entries[i][1] !== "boolean") {
                    throw new DbError("CONFIG", "register option replace must be a boolean");
                }
                replace = entries[i][1];
            }
        }
        const existing = customProviderRegistry[meta.name];
        if (existing !== undefined && !replace) {
            throw new DbError("CONFIG", "a provider with this name is already registered");
        }
        if (existing === undefined && customProviderNames.length >= MAX_CUSTOM_PROVIDERS) {
            throw new DbError("CONFIG", "custom provider registry limit exceeded");
        }
        if (existing === undefined) {
            arrayPush(customProviderNames, meta.name);
        }
        dbDefineProperty(customProviderRegistry, meta.name, {
            __proto__: null,
            value: meta,
            writable: true,
            enumerable: false,
            configurable: true,
        });
        return meta.provider;
    }

    function unregisterDbProvider(name) {
        if (typeof name !== "string") return false;
        if (customProviderRegistry[name] === undefined) return false;
        delete customProviderRegistry[name];
        removeArrayItem(customProviderNames, name);
        return true;
    }

    function listDbProviders() {
        const out = new Array(customProviderNames.length);
        for (let i = 0; i < customProviderNames.length; i++) {
            setArrayIndex(out, i, customProviderNames[i]);
        }
        return dbFreeze(out);
    }

    function isCustomProviderConfig(config) {
        if (config === null || typeof config !== "object" || opIsProxy(config) || dbIsArray(config)) {
            return false;
        }
        if (dbHasOwn(config, "provider")) return true;
        if (dbHasOwn(config, "driver")) {
            const desc = dbGetOwnPropDesc(config, "driver");
            if (desc && dbHasOwn(desc, "value")) {
                const driver = desc.value;
                if (typeof driver === "string" && BUILTIN_DRIVER_NAMES[driver] !== true) {
                    return true;
                }
            }
        }
        return false;
    }

    async function openCustomDatabase(meta, config) {
        if (!isPlainObject(config)) {
            throw new DbError("CONFIG", "configuration must be a plain object");
        }
        if (dbHasOwn(config, "driver") && dbHasOwn(config, "provider")) {
            throw new DbError(
                "CONFIG",
                "configuration must not specify both driver and provider",
            );
        }
        const configKeys = dbKeys(config);
        for (let i = 0; i < configKeys.length; i++) {
            const key = configKeys[i];
            if (key !== "driver" && key !== "provider" && key !== "options") {
                throw new DbError("CONFIG", "configuration contains an unknown field");
            }
        }
        const optionsVal = dbHasOwn(config, "options")
            ? readConfigDataField(config, "options")
            : undefined;
        const options = validateAndCloneOptions(optionsVal);
        const providerConfig = dbFreeze({
            __proto__: null,
            driver: meta.name,
            dialect: meta.dialect,
            options: dbFreeze(options),
        });
        let connRaw;
        try {
            connRaw = await dbReflectApply(meta.openFn, undefined, [providerConfig]);
        } catch (err) {
            throw wrapProviderError(err);
        }
        const methods = snapshotProviderConnection(connRaw, "custom provider open()");
        return makeCustomDatabase(meta, methods);
    }

    function cloneTransactionOptions(opts) {
        if (opts === undefined) return undefined;
        return validateAndCloneOptions(opts);
    }

    function makeCustomTxHandle(txMethods, dialect, isClosedFn, poolEnsureUsable, state) {
        const myState =
            state !== undefined && state !== null
                ? state
                : { __proto__: null, closed: false, pendingPublicSavepoints: 0 };
        if (myState.pendingPublicSavepoints === undefined) myState.pendingPublicSavepoints = 0;
        function ensureUsable() {
            if (myState.closed || isClosedFn()) {
                throw new DbError("CLOSED", "database transaction is closed");
            }
            if (typeof poolEnsureUsable === "function") poolEnsureUsable();
        }
        const rec = {
            __proto__: null,
            id: 0,
            dialect,
            queryFn: txMethods.query,
            executeFn: txMethods.execute,
            ensureUsable,
            methods: txMethods,
        };
        const txId = registerCustomTarget(rec);
        const handleHolder = { __proto__: null, handle: null };
        const target = dbFreeze({
            __proto__: null,
            id: txId,
            isTx: true,
            dialect,
            ensureOpen: ensureUsable,
            ensureAccepting: ensureUsable,
            // Chunked pool inserts inside this transaction consult
            // `target.savepoint` to wrap their chunk loop in an
            // implicit savepoint (matching the native tx target).
            savepoint: (spName, spFn) => savepoint(spName, spFn),
            handleHolder,
        });

        async function savepoint(name, fn) {
            ensureUsable();
            if (typeof name !== "string") {
                throw new DbError(
                    "INVALID_PARAM",
                    "savepoint name must be a string",
                    "InvalidArgument",
                    "InvalidIdentifier",
                );
            }
            if (typeof fn !== "function") {
                throw new dbTypeError("savepoint callback must be a function");
            }
            assertCustomSavepointName(name);
            // Track pending public savepoints on this handle's state,
            // matching the native Tx accounting.
            myState.pendingPublicSavepoints = (myState.pendingPublicSavepoints || 0) + 1;
            try {
            // Callback-style savepoint (e.g. a transaction connection
            // backed by a native `tx.savepoint(name, fn)` handle):
            // delegate enter/release/rollback-to to the provider's own
            // savepoint machinery instead of raw SAVEPOINT SQL, which
            // transactional drivers commonly reject.
            if (
                txMethods.savepointWithCallback !== null &&
                txMethods.releaseSavepoint === null &&
                txMethods.rollbackToSavepoint === null
            ) {
                let callbackResult;
                let callbackError = null;
                let callbackThrew = false;
                const childState = { __proto__: null, closed: false };
                try {
                    await txMethods.savepointWithCallback(name, async (childConn) => {
                        const childMethods = snapshotProviderConnection(
                            childConn,
                            "custom provider savepoint()",
                        );
                        const childHandle = makeCustomTxHandle(
                            childMethods,
                            dialect,
                            () => myState.closed || isClosedFn(),
                            poolEnsureUsable,
                            childState,
                        );
                        try {
                            callbackResult = await fn(childHandle);
                            // An unawaited nested savepoint is still
                            // pending on this child: releasing the
                            // outer savepoint now would commit it with
                            // the nested savepoint dangling. Throwing
                            // here makes the provider roll back to the
                            // outer savepoint instead of releasing it.
                            if ((childState.pendingPublicSavepoints || 0) > 0) {
                                throw new DbError(
                                    "SQL",
                                    "cannot commit transaction while nested savepoint is still pending",
                                    undefined,
                                    "SavepointsPending",
                                );
                            }
                        } catch (callbackErr) {
                            callbackThrew = true;
                            callbackError = callbackErr;
                            throw callbackErr;
                        } finally {
                            childState.closed = true;
                            const childBrand = getBrand(childHandle);
                            if (childBrand !== undefined && childBrand.kind === "tx_handle") {
                                unregisterCustomTargetId(childBrand.target.id);
                            }
                        }
                    });
                } catch (err) {
                    if (callbackThrew) throw callbackError;
                    throw wrapProviderError(err);
                }
                return callbackResult;
            }
            const quoted = escapeQuotedIdent(name);
            // MSSQL savepoint dialect: `SAVE TRANSACTION <sp>` /
            // `ROLLBACK TRANSACTION <sp>`, and no RELEASE statement
            // exists there (a committed savepoint simply dissolves
            // with the transaction). sqlite/postgres/mysql/mariadb
            // keep SAVEPOINT / ROLLBACK TO SAVEPOINT / RELEASE SAVEPOINT.
            const spEnter =
                dialect === "mssql" ? `SAVE TRANSACTION ${quoted}` : `SAVEPOINT ${quoted}`;
            const spRollbackTo =
                dialect === "mssql"
                    ? `ROLLBACK TRANSACTION ${quoted}`
                    : `ROLLBACK TO SAVEPOINT ${quoted}`;
            const spRelease = dialect === "mssql" ? null : `RELEASE SAVEPOINT ${quoted}`;
            try {
                if (txMethods.savepoint !== null) {
                    await txMethods.savepoint(name);
                } else {
                    await customRunExecute(rec, spEnter, [], undefined);
                }
            } catch (err) {
                throw wrapProviderError(err);
            }
            const childState = { __proto__: null, closed: false };
            const child = makeCustomTxHandle(
                txMethods,
                dialect,
                () => myState.closed || isClosedFn(),
                poolEnsureUsable,
                childState,
            );
            let result;
            try {
                result = await fn(child);
                // An unawaited nested savepoint is still pending on
                // this child: releasing the outer savepoint would
                // silently commit over it. Throwing routes through
                // the rollback-to-savepoint path below instead.
                if ((childState.pendingPublicSavepoints || 0) > 0) {
                    throw new DbError(
                        "SQL",
                        "cannot commit transaction while nested savepoint is still pending",
                        undefined,
                        "SavepointsPending",
                    );
                }
            } catch (callbackError) {
                try {
                    if (txMethods.rollbackToSavepoint !== null) {
                        await txMethods.rollbackToSavepoint(name);
                    } else {
                        await customRunExecute(rec, spRollbackTo, [], undefined);
                    }
                } catch {
                    // Preserve the callback error below.
                }
                try {
                    if (txMethods.releaseSavepoint !== null) {
                        await txMethods.releaseSavepoint(name);
                    } else if (spRelease !== null) {
                        await customRunExecute(rec, spRelease, [], undefined);
                    }
                } catch {
                    // Preserve the callback error below.
                }
                childState.closed = true;
                const childBrand = getBrand(child);
                if (childBrand !== undefined && childBrand.kind === "tx_handle") {
                    unregisterCustomTargetId(childBrand.target.id);
                }
                throw callbackError;
            }
            try {
                if (txMethods.releaseSavepoint !== null) {
                    await txMethods.releaseSavepoint(name);
                } else if (spRelease !== null) {
                    await customRunExecute(rec, spRelease, [], undefined);
                }
            } catch (err) {
                childState.closed = true;
                const childBrand = getBrand(child);
                if (childBrand !== undefined && childBrand.kind === "tx_handle") {
                    unregisterCustomTargetId(childBrand.target.id);
                }
                throw wrapProviderError(err);
            }
            childState.closed = true;
            const childBrand = getBrand(child);
            if (childBrand !== undefined && childBrand.kind === "tx_handle") {
                unregisterCustomTargetId(childBrand.target.id);
            }
            return result;
            } finally {
                if (myState.pendingPublicSavepoints > 0) myState.pendingPublicSavepoints--;
            }
        }

        async function transaction() {
            ensureUsable();
            throw new DbError("SQL", "nested transactions are not supported");
        }

        async function close() {
            ensureUsable();
            throw new DbError("SQL", "cannot close a transaction handle directly");
        }

        const handle = {
            __proto__: null,
            savepoint,
            transaction,
            close,
        };
        addHandleBuilderMethods(handle, target, opExecute, opQuery, opQueryOne);
        const frozenHandle = attachAsyncDispose(handle, async () => {});
        handleHolder.handle = frozenHandle;
        // The enclosing transaction flips its `isClosedFn` (and
        // savepoint bodies flip their own state) to close this handle;
        // the caller unregisters the target rec at finalization.
        return setBrand(
            frozenHandle,
            dbFreeze({ __proto__: null, kind: "tx_handle", scope: null, target }),
        );
    }

    // Best-effort cleanup of a provider transaction connection whose
    // validation failed: prefer the snapshotted rollback()/close(),
    // otherwise a raw own/prototype lookup (stopping before
    // `Object.prototype`, proxy-safe) for rollback()/close()/
    // [Symbol.asyncDispose](). Cleanup errors are swallowed; the
    // validation error is what propagates.
    async function cleanupProviderTxRaw(connRaw, txMethods) {
        let cleanupFn = null;
        if (txMethods !== null && txMethods !== undefined) {
            if (txMethods.rollback !== null) cleanupFn = txMethods.rollback;
            else if (txMethods.close !== null) cleanupFn = txMethods.close;
        }
        if (cleanupFn === null && connRaw !== null && typeof connRaw === "object") {
            const rawNames = ["rollback", "close"];
            for (let n = 0; n < rawNames.length && cleanupFn === null; n++) {
                const methodName = rawNames[n];
                let cur = connRaw;
                for (
                    let depth = 0;
                    depth < 12 && cur !== null && cur !== undefined && cur !== dbObjectProto;
                    depth++
                ) {
                    if (opIsProxy(cur)) break;
                    const desc = dbGetOwnPropDesc(cur, methodName);
                    if (desc !== undefined && desc !== null) {
                        if (
                            dbHasOwn(desc, "value") &&
                            typeof desc.value === "function" &&
                            !opIsProxy(desc.value)
                        ) {
                            const rawFn = desc.value;
                            cleanupFn = () => dbReflectApply(rawFn, connRaw, []);
                        }
                        break;
                    }
                    cur = dbGetProto(cur);
                }
            }
            if (cleanupFn === null && dbAsyncDispose !== null) {
                let cur = connRaw;
                for (
                    let depth = 0;
                    depth < 12 && cur !== null && cur !== undefined && cur !== dbObjectProto;
                    depth++
                ) {
                    if (opIsProxy(cur)) break;
                    const desc = dbGetOwnPropDesc(cur, dbAsyncDispose);
                    if (desc !== undefined && desc !== null) {
                        if (
                            dbHasOwn(desc, "value") &&
                            typeof desc.value === "function" &&
                            !opIsProxy(desc.value)
                        ) {
                            const rawFn = desc.value;
                            cleanupFn = () => dbReflectApply(rawFn, connRaw, []);
                        }
                        break;
                    }
                    cur = dbGetProto(cur);
                }
            }
        }
        if (cleanupFn !== null) {
            try {
                await cleanupFn();
            } catch {
                // Cleanup is best-effort; the validation error stands.
            }
        }
    }

    async function runCustomTransaction(poolMethods, poolEnsureUsable, dialect, fn, opts) {
        if (typeof fn !== "function") {
            throw new dbTypeError("transaction callback must be a function");
        }
        const txOpts = cloneTransactionOptions(opts);
        if (poolMethods.transaction !== null) {
            let callbackError = null;
            let callbackThrew = false;
            try {
                return await poolMethods.transaction(async (txConnRaw) => {
                    const txMethods = snapshotProviderConnection(
                        txConnRaw,
                        "custom provider transaction()",
                    );
                    let txClosed = false;
                    // Shared state: the root handle's savepoints count
                    // pending public savepoints here, and the commit
                    // check below (like native Tx) rejects while > 0.
                    const txState = {
                        __proto__: null,
                        closed: false,
                        pendingPublicSavepoints: 0,
                    };
                    const txHandle = makeCustomTxHandle(
                        txMethods,
                        dialect,
                        () => txClosed || txState.closed,
                        poolEnsureUsable,
                        txState,
                    );
                    try {
                        const txResult = await fn(txHandle);
                        if ((txState.pendingPublicSavepoints || 0) > 0) {
                            // Throwing inside the provider transaction
                            // callback rolls the whole transaction back.
                            throw new DbError(
                                "SQL",
                                "cannot commit transaction while nested savepoint is still pending",
                                undefined,
                                "SavepointsPending",
                            );
                        }
                        return txResult;
                    } catch (err) {
                        callbackThrew = true;
                        callbackError = err;
                        throw err;
                    } finally {
                        txClosed = true;
                        txState.closed = true;
                        const txBrand = getBrand(txHandle);
                        if (txBrand !== undefined && txBrand.kind === "tx_handle") {
                            unregisterCustomTargetId(txBrand.target.id);
                        }
                    }
                }, txOpts);
            } catch (err) {
                if (callbackThrew) throw callbackError;
                throw wrapProviderError(err);
            }
        }
        if (poolMethods.begin !== null) {
            let txConnRaw;
            try {
                txConnRaw = await poolMethods.begin(txOpts);
            } catch (err) {
                throw wrapProviderError(err);
            }
            let txMethods;
            try {
                txMethods = snapshotProviderConnection(txConnRaw, "custom provider begin()");
            } catch (validationError) {
                await cleanupProviderTxRaw(txConnRaw, null);
                throw validationError;
            }
            if (txMethods.commit === null || txMethods.rollback === null) {
                const validationError = new DbError(
                    "CONFIG",
                    "custom provider begin() connection must provide commit() and rollback()",
                );
                await cleanupProviderTxRaw(txConnRaw, txMethods);
                throw validationError;
            }
            let txClosed = false;
            const txState = {
                __proto__: null,
                closed: false,
                pendingPublicSavepoints: 0,
            };
            const txHandle = makeCustomTxHandle(
                txMethods,
                dialect,
                () => txClosed || txState.closed,
                poolEnsureUsable,
                txState,
            );
            const finishTxHandle = () => {
                const txBrand = getBrand(txHandle);
                if (txBrand !== undefined && txBrand.kind === "tx_handle") {
                    unregisterCustomTargetId(txBrand.target.id);
                }
            };
            let result;
            try {
                result = await fn(txHandle);
            } catch (err) {
                txClosed = true;
                txState.closed = true;
                finishTxHandle();
                try {
                    await txMethods.rollback();
                } catch {
                    // Preserve the callback error.
                }
                throw err;
            }
            if ((txState.pendingPublicSavepoints || 0) > 0) {
                txClosed = true;
                txState.closed = true;
                finishTxHandle();
                try {
                    await txMethods.rollback();
                } catch {
                    // Preserve the SavepointsPending error below.
                }
                throw new DbError(
                    "SQL",
                    "cannot commit transaction while nested savepoint is still pending",
                    undefined,
                    "SavepointsPending",
                );
            }
            txClosed = true;
            txState.closed = true;
            finishTxHandle();
            try {
                await txMethods.commit();
            } catch (err) {
                try {
                    await txMethods.rollback();
                } catch {
                    // Preserve the commit error.
                }
                throw wrapProviderError(err);
            }
            return result;
        }
        throw new DbError(
            "DATABASE",
            "custom database provider does not support transactions",
            "Unsupported",
        );
    }

    function makeCustomDatabase(meta, methods) {
        let closed = false;
        let closePromise = null;
        let customFinalizerToken = null;

        function ensureOpen() {
            if (closed || closePromise !== null) {
                throw new DbError("CLOSED", "database handle is closed");
            }
        }

        const rec = {
            __proto__: null,
            id: 0,
            dialect: meta.dialect,
            queryFn: methods.query,
            executeFn: methods.execute,
            ensureUsable: ensureOpen,
            methods,
        };
        const customId = registerCustomTarget(rec);
        const handleHolder = { __proto__: null, handle: null };
        const target = dbFreeze({
            __proto__: null,
            id: customId,
            isTx: false,
            dialect: meta.dialect,
            ensureOpen,
            handleHolder,
        });

        async function transaction(fn, opts) {
            ensureOpen();
            return await runCustomTransaction(methods, ensureOpen, meta.dialect, fn, opts);
        }

        async function close() {
            if (closed) return;
            if (closePromise !== null) {
                // R5: pin like native `makeDatabase.close()` so a
                // poisoned `Promise.prototype.constructor` getter
                // cannot abort a concurrent close.
                await pinPromise(closePromise);
                return;
            }
            const thisClosePromise = (async () => {
                try {
                    if (methods.close !== null) {
                        await pinPromise(methods.close());
                    }
                } catch (err) {
                    throw wrapProviderError(err);
                } finally {
                    closed = true;
                    unregisterCustomTarget(rec);
                    if (customFinalizerToken !== null) {
                        const finalizerToken = customFinalizerToken;
                        customFinalizerToken = null;
                        if (unregisterCustomFinalizer !== null) {
                            try {
                                unregisterCustomFinalizer(finalizerToken);
                            } catch {
                                // Finalizer bookkeeping must never block close.
                            }
                        }
                    }
                }
            })();
            closePromise = thisClosePromise;
            try {
                await pinPromise(thisClosePromise);
            } catch (err) {
                closePromise = null;
                throw err;
            }
        }

        const handle = {
            __proto__: null,
            transaction,
            close,
        };
        addHandleBuilderMethods(handle, target, opExecute, opQuery, opQueryOne);
        const frozenHandle = attachAsyncDispose(handle, close);
        if (registerHandle !== null) {
            registerHandle(frozenHandle, {
                __proto__: null,
                id: customId,
                isClosed: () => closed || closePromise !== null,
                ensurePoolUsable: () => ensureOpen(),
                isCustom: true,
                dialect: meta.dialect,
                providerName: meta.name,
                runQuery: (sql, params, opts) => customRunQuery(rec, sql, params, opts),
                runExecute: (sql, params, opts) => customRunExecute(rec, sql, params, opts),
                batch: methods.batch,
                hasTransaction:
                    methods.transaction !== null || methods.begin !== null,
            });
        }
        if (registerCustomFinalizer !== null) {
            try {
                customFinalizerToken = registerCustomFinalizer(frozenHandle, () =>
                    unregisterCustomTargetId(customId),
                );
            } catch {
                customFinalizerToken = null;
            }
        }
        handleHolder.handle = frozenHandle;
        return frozenHandle;
    }

    function makeDatabase(id, dialect, maxConnections) {
        let closed = false;
        let closePromise = null;
        let finalizerToken = null;
        let activeTxCount = 0;
        const singleConnection = maxConnections === 1;

        function ensureOpen() {
            // R13: an in-flight close is already closed to new work,
            // exactly as when `closed` was set synchronously at
            // `close()` entry; `closed` itself is now only set once
            // the native handle is actually closed.
            if (closed || closePromise !== null) {
                throw new DbError("CLOSED", "database handle is closed");
            }
            if (singleConnection && activeTxCount > 0) {
                // A single-connection pool's only session is held by the active
                // transaction; a pool-level call from inside (or while) that
                // transaction would wait on itself forever. Reject fast and
                // point at the tx handle instead of deadlocking (DB-06).
                throw new DbError(
                    "SQL",
                    "database pool connection is held by an active transaction on this handle; use the tx handle inside the transaction callback",
                    undefined,
                    "ReentrantPoolAccess",
                );
            }
        }

        // Retention holder: every builder/runner bound to this target
        // captures `target`, so target -> holder -> frozenHandle keeps the
        // FinalizationRegistry-registered handle alive (and the pool
        // unfinalized) while any bound builder/runner is reachable.
        const handleHolder = { __proto__: null, handle: null };
        const target = dbFreeze({
            __proto__: null,
            id,
            isTx: false,
            dialect,
            ensureOpen,
            handleHolder,
        });

        async function transaction(fn) {
            ensureOpen();
            if (typeof fn !== "function") {
                throw new dbTypeError("transaction callback must be a function");
            }
            activeTxCount++;
            try {
                const beginOutcome = unwrap(await pinPromise(opTxBegin(id)));
                const txId = beginOutcome.id;
                const txDialect = beginOutcome.dialect || dialect;
                let txClosed = false;
                const txState = {
                    __proto__: null,
                    poisoned: false,
                    activeSavepoints: 0,
                    nextSpId: 0,
                };
                const rootScope = makeTxScope();
                const tx = makeTxDatabase(txId, () => txClosed, txDialect, txState, rootScope);
                let result;
                try {
                    // R11: NEVER pinPromise a caller callback's return
                    // value (see `runSavepointBody`): the caller may
                    // return a plain object, function, proxy, or its
                    // own promise, and `pinPromise` must stay strictly
                    // on implementation-owned promises. Invoke the
                    // callback DIRECTLY (`await fn(tx)`) with ordinary
                    // semantics — never swap the global
                    // `Promise.prototype.constructor` descriptor
                    // across caller code or this await.
                    result = await fn(tx);
                } catch (error) {
                    if ((txState.pendingPublicSavepoints || 0) > 0) {
                        // A public savepoint is still pending and holds
                        // the root scope slot — it may be awaiting a
                        // queued parent-handle call that can only run
                        // after that slot frees, so a queued rollback
                        // would deadlock finalization forever. Abort
                        // the root scope first: every suspended waiter
                        // (the blocked parent-handle call above all)
                        // rejects immediately and the abort cascades
                        // into the pending savepoint's child scope.
                        // Then close and roll back DIRECTLY (bypassing
                        // the scope queue) so the original callback
                        // error surfaces immediately.
                        abortScope(
                            rootScope,
                            new DbError("CLOSED", "database transaction is closed"),
                        );
                        txClosed = true;
                        // R8: let any already-started leaf native op
                        // on the root/descendant scopes settle BEFORE
                        // the direct rollback, so it is rolled back
                        // cleanly instead of landing after it.
                        await pinPromise(awaitActiveLeafOps(rootScope));
                        try {
                            await rollbackTx(txId);
                        } catch {
                            // Preserve the original callback error.
                        }
                    } else {
                        try {
                            // Roll back only after every queued operation on
                            // the root scope has settled, so finalization can
                            // never overtake (or race) an in-flight write. The
                            // handle closes when the queued finalizer runs,
                            // not at callback exit, so already-queued
                            // operations still pass `ensureOpen`.
                            await pinPromise(enqueueTxOp(rootScope, async () => {
                                txClosed = true;
                                await rollbackTx(txId);
                            }));
                        } catch {
                            // Preserve the original callback error.
                        }
                    }
                    throw error;
                }
                // Snapshot pending-savepoint state at callback return: a
                // fire-and-forget savepoint that is still active now must
                // reject the commit as SavepointsPending. Reject
                // IMMEDIATELY, before enqueueing onto the root scope:
                // the pending savepoint holds that scope's slot and may
                // be awaiting a queued parent-handle call, so a queued
                // finalizer could deadlock commit/finalization forever.
                // Roll back directly instead; queued operations
                // re-check the closed state before any native op.
                const savepointsPendingAtReturn =
                    (txState.pendingPublicSavepoints || 0) > 0;
                if (savepointsPendingAtReturn) {
                    // SavepointsPending takes priority over TransactionPoisoned
                    // here: a savepoint is STILL pending at callback
                    // return (`pendingPublicSavepoints > 0`; its
                    // wrapper decrements that counter in `finally`
                    // when it settles, so a savepoint that already
                    // finished and poisoned the tx reads 0 and takes
                    // the poisoned path in the queued finalizer
                    // below). Abort the root scope first — this
                    // settles the blocked parent-handle waiter AND
                    // cascades into the orphaned savepoint's child
                    // scope, so both promises reject instead of
                    // dangling — then roll back directly, bypassing
                    // the still-held root slot. The abort error and
                    // the thrown error are the same instance.
                    const savepointsPendingErr = new DbError(
                        "SQL",
                        "cannot commit transaction while savepoints are still active; release all savepoints before committing",
                        undefined,
                        "SavepointsPending",
                    );
                    abortScope(rootScope, savepointsPendingErr);
                    txClosed = true;
                    // R8: await started leaf ops (root + descendants)
                    // before the direct rollback, as above.
                    await pinPromise(awaitActiveLeafOps(rootScope));
                    try {
                        await rollbackTx(txId);
                    } catch {
                        // Preserve the SavepointsPending error below.
                    }
                    throw savepointsPendingErr;
                }
                await pinPromise(enqueueTxOp(rootScope, async () => {
                    txClosed = true;
                    // Still-pending savepoints outrank poison here too
                    // (a finished-and-poisoned savepoint has already
                    // decremented `pendingPublicSavepoints` to 0 in
                    // its wrapper `finally`, so it takes the poisoned
                    // branch below).
                    if (
                        savepointsPendingAtReturn ||
                        (txState.pendingPublicSavepoints || 0) > 0
                    ) {
                        try {
                            await rollbackTx(txId);
                        } catch {
                            // Preserve the pending-savepoint error below.
                        }
                        throw new DbError(
                            "SQL",
                            "cannot commit transaction while savepoints are still active; release all savepoints before committing",
                            undefined,
                            "SavepointsPending",
                        );
                    }
                    if (txState.poisoned) {
                        try {
                            await rollbackTx(txId);
                        } catch {
                            // Preserve poisoned error.
                        }
                        throw new DbError(
                            "SQL",
                            "transaction is poisoned after a failed savepoint operation",
                            undefined,
                            "TransactionPoisoned",
                        );
                    }
                    try {
                        unwrap(await pinPromise(opTxCommit(txId)));
                    } catch (commitError) {
                        // Native SavepointsPending keeps the tx handle/actor
                        // alive; roll back here so the actor cannot leak, then
                        // surface the original commit error (reason preserved).
                        try {
                            await rollbackTx(txId);
                        } catch {
                            // Preserve the commit error.
                        }
                        throw commitError;
                    }
                }));
                return result;
            } finally {
                activeTxCount--;
            }
        }

        // R13: the finalizer is unregistered ONLY once the native
        // handle is actually closed (async success or the sync
        // fallback below) — never before native close succeeds, so a
        // failed close cannot strand an open pool with no finalizer.
        function unregisterFinalizerOnce() {
            if (finalizerToken === null || finalizerToken === undefined) return;
            const token = finalizerToken;
            finalizerToken = null;
            if (unregisterFinalizer !== null) {
                try {
                    unregisterFinalizer(token);
                } catch {
                    // Finalizer bookkeeping must never block explicit close.
                }
            }
        }

        async function close() {
            if (closed) return;
            // R14: concurrent close() callers await the pinned
            // in-flight promise instead of returning/adopting it
            // through mutable Promise hooks.
            if (closePromise !== null) {
                await pinPromise(closePromise);
                return;
            }
            const thisClosePromise = (async () => {
                try {
                    unwrap(await pinPromise(opClose(id)));
                } catch (closeErr) {
                    // R13 resilient close: the guarded async dispatch
                    // failed (e.g. a locked non-configurable Promise
                    // descriptor blocked it before the native op was
                    // submitted). Close the native handle
                    // synchronously — ZERO JS Promises — then mark
                    // closed + unregister the finalizer and PRESERVE
                    // the original error for this first caller.
                    // Subsequent `close()` calls see `closed` and
                    // resolve without retrying the closed handle.
                    if (abortCloseSync(id)) {
                        closed = true;
                        unregisterFinalizerOnce();
                    }
                    throw closeErr;
                }
                closed = true;
                unregisterFinalizerOnce();
            })();
            closePromise = thisClosePromise;
            try {
                await pinPromise(thisClosePromise);
            } catch (closeErr) {
                // Never leave a settled-rejected promise cached: if
                // the sync fallback closed the handle, `closed` makes
                // later calls resolve without retrying it; if it did
                // not, a later `close()` retries cleanly instead of
                // returning a permanently rejected promise. While this
                // attempt was in flight `closePromise` could not have
                // been replaced (concurrent callers await the cached
                // promise instead of starting a new attempt), so the
                // cache still holds this attempt's promise here.
                closePromise = null;
                throw closeErr;
            }
        }

        const handle = {
            __proto__: null,
            transaction,
            close,
        };
        addHandleBuilderMethods(handle, target, opExecute, opQuery, opQueryOne);
        const frozenHandle = attachAsyncDispose(handle, close);
        if (registerHandle !== null) {
            registerHandle(frozenHandle, {
                id,
                isClosed: () => closed || closePromise !== null,
                ensurePoolUsable: () => ensureOpen(),
            });
        }
        if (registerFinalizer !== null) {
            // The host returns a dedicated OBJECT unregister token (a
            // numeric id is not a legal FinalizationRegistry token and
            // would throw). Registration failures are loud, not swallowed.
            // Holding the token in `close()` does not pin `frozenHandle`:
            // when the caller drops the handle, `close` is dropped too.
            finalizerToken = registerFinalizer(frozenHandle, id);
        }
        handleHolder.handle = frozenHandle;
        return frozenHandle;
    }

    async function open(config) {
        if (config !== null && typeof config === "object" && !opIsProxy(config) && !dbIsArray(config)) {
            if (dbHasOwn(config, "provider")) {
                const meta = providerMetaFrom(readConfigDataField(config, "provider"));
                return await openCustomDatabase(meta, config);
            }
            if (dbHasOwn(config, "driver")) {
                const driver = readConfigDataField(config, "driver");
                if (typeof driver === "string" && BUILTIN_DRIVER_NAMES[driver] !== true) {
                    const meta = customProviderRegistry[driver];
                    if (meta !== undefined) {
                        return await openCustomDatabase(meta, config);
                    }
                    // Unregistered non-built-in driver: fall through to
                    // the native path, which rejects with CONFIG.
                }
            }
            validateBuiltinConfigOptions(config);
        }
        const outcome = unwrap(await pinPromise(opOpen(config)));
        return makeDatabase(outcome.id, outcome.dialect, outcome.maxConnections);
    }

    async function openSqlite(database) {
        const target = database === undefined ? ":memory:" : database;
        if (typeof target !== "string") {
            throw new DbError("CONFIG", "database must be a string");
        }
        const outcome = unwrap(await pinPromise(opOpenSqlite(target)));
        return makeDatabase(outcome.id, outcome.dialect, outcome.maxConnections);
    }

    return dbFreeze({
        DbError,
        open,
        openSqlite,
        sql,
        table,
        col,
        func,
        select,
        insertInto,
        update,
        deleteFrom,
        defineDbProvider,
        registerDbProvider,
        unregisterDbProvider,
        listDbProviders,
    });
}
