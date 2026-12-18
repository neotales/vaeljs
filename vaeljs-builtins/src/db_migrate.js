function installVaelDbMigrate(host) {
    "use strict";

    if (!host || typeof host !== "object") {
        throw new TypeError("vael:db/migrate host must be an object");
    }

    const ops =
        host.ops !== null && typeof host.ops === "object" ? host.ops : host;
    const opIsProxy =
        typeof host.isProxy === "function"
            ? host.isProxy
            : ops.op_vael_db_is_proxy;
    const opLoad = ops.op_vael_db_migrate_load;
    const opPrepare = ops.op_vael_db_migrate_prepare;
    const opBaseline = ops.op_vael_db_migrate_baseline;
    const opStatus = ops.op_vael_db_migrate_status;
    const opPlan = ops.op_vael_db_migrate_plan;
    const opUp = ops.op_vael_db_migrate_up;
    const opDown = ops.op_vael_db_migrate_down;
    const opVerify = ops.op_vael_db_migrate_verify;
    const opReconcile = ops.op_vael_db_migrate_reconcile;
    const opFlatten = ops.op_vael_db_migrate_flatten;

    const DbError = host.DbError;
    const getHandle = host.getHandle;
    // Private bridge shared with `vael:db` (never a public export):
    // custom-provider config detection/opening and transaction
    // executors for vanilla-JS providers. Embedder bags that omit it
    // fall back to native-only migration targets.
    const dbBridge =
        host.dbInternalBridge !== null && typeof host.dbInternalBridge === "object"
            ? host.dbInternalBridge
            : null;
    const bridgeIsCustomDbConfig =
        typeof host.isCustomDbConfig === "function"
            ? host.isCustomDbConfig
            : dbBridge !== null && typeof dbBridge.isCustomDbConfig === "function"
              ? dbBridge.isCustomDbConfig
              : null;
    const bridgeOpenDbConfig =
        typeof host.openDbConfig === "function"
            ? host.openDbConfig
            : dbBridge !== null && typeof dbBridge.openDbConfig === "function"
              ? dbBridge.openDbConfig
              : null;
    const bridgeGetCustomExecutor =
        dbBridge !== null && typeof dbBridge.getCustomExecutor === "function"
            ? dbBridge.getCustomExecutor
            : null;
    // R10: guarded native dispatch shared with `vael:db` over the
    // private host bridge (never a public `vael:db` export): every
    // native op below is invoked via
    // `pinPromise(callNativeOp(op, args))`, so a poisoned
    // `Promise.prototype.constructor` cannot strand a submitted
    // migration op, and a non-configurable poison fails closed
    // BEFORE the op is invoked. Embedders that construct this host
    // bag directly without the bridge fall back to plain dispatch.
    const callNativeOp =
        typeof host.callNativeOp === "function"
            ? host.callNativeOp
            : dbBridge !== null && typeof dbBridge.callNativeOp === "function"
              ? dbBridge.callNativeOp
              : (op, args) => Reflect.apply(op, undefined, args);
    const pinPromise =
        typeof host.pinPromise === "function"
            ? host.pinPromise
            : dbBridge !== null && typeof dbBridge.pinPromise === "function"
              ? dbBridge.pinPromise
              : (p) => p;
    const dbFreeze = typeof host.objectFreeze === "function" ? host.objectFreeze : Object.freeze;
    // R14: bootstrap-captured intrinsics win over the mutable
    // globals (`bootObjectHasOwn`/`bootArrayIsArray` are captured
    // before user code ran; `objectHasOwn` is the legacy host field
    // name and is still honored for embedders).
    const dbIsArray =
        typeof host.bootArrayIsArray === "function" ? host.bootArrayIsArray : Array.isArray;
    const dbHasOwn =
        typeof host.bootObjectHasOwn === "function"
            ? host.bootObjectHasOwn
            : typeof host.objectHasOwn === "function"
              ? host.objectHasOwn
              : Object.hasOwn;
    const dbGetProto =
        typeof host.bootObjectGetPrototypeOf === "function"
            ? host.bootObjectGetPrototypeOf
            : (obj) => Object.getPrototypeOf(obj);
    const dbKeys =
        typeof host.bootObjectKeys === "function" ? host.bootObjectKeys : Object.keys;
    const dbGetOwnPropDesc =
        typeof host.bootObjectGetOwnPropertyDescriptor === "function"
            ? host.bootObjectGetOwnPropertyDescriptor
            : (obj, key) => Object.getOwnPropertyDescriptor(obj, key);
    const dbObjectProto = Object.prototype;
    // Bootstrap-captured intrinsics (host `vaelEnv` / Lite `boot` bag,
    // captured before user code ran): every string/array operation in
    // the custom migration runner goes through these captures or
    // explicit index loops, never through a live prototype hook a
    // poisoned `String.prototype.charCodeAt` / `Array.prototype.join`
    // / `Array.prototype.map` could intercept.
    const bootStringCharCodeAt =
        typeof host.bootStringCharCodeAt === "function"
            ? host.bootStringCharCodeAt
            : String.prototype.charCodeAt;
    const bootReflectApply =
        typeof host.bootReflectApply === "function" ? host.bootReflectApply : Reflect.apply;
    // Bootstrap-captured Number/String/BigInt constructors and
    // Object.create (host bags pass the pre-user-code captures; the
    // fallbacks capture the globals once at install so later call
    // sites never consult a possibly-poisoned live global).
    const migrateNumberCtor =
        typeof host.bootNumber === "function" ? host.bootNumber : Number;
    const migrateStringCtor =
        typeof host.bootString === "function" ? host.bootString : String;
    const migrateBigIntCtor =
        typeof host.bootBigInt === "function"
            ? host.bootBigInt
            : typeof BigInt === "function"
              ? BigInt
              : undefined;
    const dbCreate =
        typeof host.bootObjectCreate === "function" ? host.bootObjectCreate : Object.create;
    const migratePromiseCtor =
        typeof host.bootPromise === "function" ? host.bootPromise : Promise;
    const migrateDateNow =
        typeof host.bootDateNow === "function" ? host.bootDateNow : Date.now;
    // R4: only the bootstrap-captured timer pair is ever used. The
    // mutable live global timer functions are never consulted (a
    // poisoned or replaced global installed before the first lazy
    // import must not affect lock waits), and a timerless runtime
    // (no `timers` feature) fails closed instead of hanging.
    const migrateSetTimeout =
        typeof host.bootSetTimeout === "function" ? host.bootSetTimeout : null;
    const migrateClearTimeout =
        typeof host.bootClearTimeout === "function" ? host.bootClearTimeout : null;
    // R4: bootstrap-captured safe-integer check and random source
    // (captured before user code ran by the V8/Lite hosts). Never
    // read them off the live constructor/Math objects at
    // lazy-import time: user code may have replaced both properties
    // before this module was first imported. The embedder fallback
    // is a pure arithmetic check that reads no mutable global.
    const bootNumberIsSafeInteger =
        typeof host.bootNumberIsSafeInteger === "function"
            ? host.bootNumberIsSafeInteger
            : (value) =>
                  typeof value === "number" &&
                  value >= -9007199254740991 &&
                  value <= 9007199254740991 &&
                  value % 1 === 0;
    const bootMathRandom =
        typeof host.bootMathRandom === "function" ? host.bootMathRandom : null;
    // R4: bootstrap WeakMap pair for per-target lock keys (see
    // `migrationLockTargets` below). Host bags pass the pre-user-code
    // captures; without them targets fall back to the shared key.
    const migrateWeakMapGet =
        typeof host.weakMapGet === "function" ? host.weakMapGet : null;
    const migrateWeakMapSet =
        typeof host.weakMapSet === "function" ? host.weakMapSet : null;
    const dbDefineProperty =
        typeof host.bootObjectDefineProperty === "function"
            ? host.bootObjectDefineProperty
            : Object.defineProperty;

    function stringCharCodeAt(str, index) {
        return bootReflectApply(bootStringCharCodeAt, str, [index]);
    }

    function setArrayIndexMigrate(arr, index, value) {
        dbDefineProperty(arr, "" + index, {
            __proto__: null,
            value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
    }

    function pushItem(arr, value) {
        setArrayIndexMigrate(arr, arr.length, value);
        return arr.length;
    }

    function listIncludes(arr, value) {
        for (let i = 0; i < arr.length; i++) {
            if (arr[i] === value) return true;
        }
        return false;
    }

    function stringContainsNul(str) {
        for (let i = 0; i < str.length; i++) {
            if (stringCharCodeAt(str, i) === 0) return true;
        }
        return false;
    }

    function defineDataProp(obj, key, value) {
        dbDefineProperty(obj, key, {
            __proto__: null,
            value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
    }

    // Null-prototype version -> definition lookup. Replaces `Map`
    // so a poisoned `Map.prototype.get/set` (or the live global
    // `Map`) cannot corrupt drift/plan/status lookups; iteration is
    // always by explicit index, never the array iterator.
    function versionLookup(defs) {
        const lookup = dbCreate(null);
        for (let i = 0; i < defs.length; i++) {
            const def = defs[i];
            defineDataProp(lookup, migrateStringCtor(def.version), def);
        }
        return lookup;
    }

    function lookupVersion(lookup, version) {
        const key = migrateStringCtor(version);
        return dbHasOwn(lookup, key) ? lookup[key] : undefined;
    }

    // Shallow copy of a plain object's own data properties onto a
    // fresh null-prototype object, then apply overrides. Replaces
    // object spread (which walks prototypes/hooks at call time).
    function copyWithOverrides(source, overrides) {
        const out = dbCreate(null);
        const keys = dbKeys(source);
        for (let i = 0; i < keys.length; i++) {
            const desc = dbGetOwnPropDesc(source, keys[i]);
            if (desc && dbHasOwn(desc, "value")) {
                defineDataProp(out, keys[i], desc.value);
            }
        }
        const overrideKeys = dbKeys(overrides);
        for (let i = 0; i < overrideKeys.length; i++) {
            defineDataProp(out, overrideKeys[i], overrides[overrideKeys[i]]);
        }
        return out;
    }

    function sleepMs(ms) {
        // R4: never the captured Promise resolve static (a poisoned
        // static could throw or return a fake) and never the live
        // global timer. Timerless builds resolve immediately through
        // the captured constructor; callers bound their retry count.
        return new migratePromiseCtor((resolve) => {
            if (migrateSetTimeout === null) {
                resolve();
                return;
            }
            migrateSetTimeout(resolve, ms);
        });
    }

    function migrateError(outcome) {
        // Forward reason/constraintKind exactly like vael:db (DB-11).
        return new DbError(
            outcome.code,
            outcome.message,
            outcome.databaseKind,
            outcome.reason,
            outcome.constraintKind,
        );
    }

    function unwrap(outcome) {
        if (outcome.ok) {
            return outcome.value;
        }
        throw migrateError(outcome);
    }

    function encodeTarget(target) {
        if (typeof target === "string") {
            return { __proto__: null, kind: "dsn", dsn: target };
        }
        if (target !== null && typeof target === "object" && !opIsProxy(target) && !dbIsArray(target)) {
            const meta = getHandle(target);
            if (meta !== undefined) {
                if (meta.isClosed()) {
                    throw new DbError("CLOSED", "database handle is closed");
                }
                if (typeof meta.ensurePoolUsable === "function") {
                    // Single-connection pools: awaiting migrate.* inside a
                    // transaction callback on the same handle would wait on
                    // the transaction's own session forever. Fail fast with
                    // the pool's re-entrancy error instead of deadlocking.
                    meta.ensurePoolUsable();
                }
                return { __proto__: null, kind: "handle", id: meta.id };
            }
            if (dbHasOwn(target, "dialect") || dbHasOwn(target, "close")) {
                // DB-12: a structural {dialect, close} lookalike is not a
                // registered Database handle. Name the accepted forms instead
                // of falling through to a misleading config-validation error.
                throw new DbError(
                    "INVALID_PARAM",
                    "migration target must be a Database handle returned by vael:db open()/openSqlite(), a DbConfig object, or a DSN string; structural { dialect, close } objects are not accepted",
                );
            }
            return { __proto__: null, kind: "config", config: target };
        }
        throw new DbError(
            "INVALID_PARAM",
            "migration target must be a Database handle, DbConfig object, or DSN string",
        );
    }

    // --- Custom (vanilla-JS provider) migration runner -------------------
    // Native targets keep the exact Rust ledger ops above. Custom
    // provider targets instead run the same deterministic semantics in
    // JS: migrations are loaded/bound/hashed/batch-split by the Rust
    // `op_vael_db_migrate_prepare` op, and the `_vael_migrations`
    // ledger (history + `<table>_modules` meta) is read and written
    // through the custom `Database` handle, inside its transaction
    // when the provider supports one.

    function classifyTarget(target) {
        if (typeof target === "string") return { __proto__: null, type: "native" };
        if (
            target !== null &&
            typeof target === "object" &&
            !opIsProxy(target) &&
            !dbIsArray(target)
        ) {
            const meta = typeof getHandle === "function" ? getHandle(target) : undefined;
            if (meta !== undefined && meta !== null && typeof meta === "object") {
                if (typeof meta.isClosed === "function" && meta.isClosed()) {
                    throw new DbError("CLOSED", "database handle is closed");
                }
                if (meta.isCustom === true) {
                    return { __proto__: null, type: "custom-handle", handle: target, meta };
                }
                return { __proto__: null, type: "native" };
            }
            if (bridgeIsCustomDbConfig !== null && bridgeIsCustomDbConfig(target)) {
                return { __proto__: null, type: "custom-config", config: target };
            }
            return { __proto__: null, type: "native" };
        }
        return { __proto__: null, type: "native" };
    }

    async function resolveCustomTarget(classified) {
        if (classified.type === "custom-handle") {
            if (typeof classified.meta.ensurePoolUsable === "function") {
                classified.meta.ensurePoolUsable();
            }
            return {
                __proto__: null,
                handle: classified.handle,
                meta: classified.meta,
                owned: false,
            };
        }
        if (bridgeOpenDbConfig === null) {
            throw new DbError(
                "DATABASE",
                "custom provider migration targets are unavailable in this runtime",
                "Unsupported",
            );
        }
        // R5: pin like every other internal await here so a poisoned
        // `Promise.prototype.constructor` getter cannot strand the
        // freshly opened owned handle.
        const handle = await pinPromise(bridgeOpenDbConfig(classified.config));
        const meta = typeof getHandle === "function" ? getHandle(handle) : undefined;
        if (meta === undefined || meta === null || meta.isCustom !== true) {
            throw new DbError(
                "CONFIG",
                "custom provider config did not produce a custom Database handle",
            );
        }
        return { __proto__: null, handle, meta, owned: true };
    }

    async function closeOwnedTarget(resolved) {
        if (resolved.owned) {
            await pinPromise(resolved.handle.close());
        }
    }

    // R4: executor wrappers pin every returned promise at this
    // chokepoint, so every `await exec.query/execute(...)` in the
    // ledger and lock paths is safe under a throwing
    // `Promise.prototype.constructor` getter without per-site pins.
    function poolExec(resolved) {
        const meta = resolved.meta;
        const handle = resolved.handle;
        return {
            __proto__: null,
            query:
                typeof meta.runQuery === "function"
                    ? (sql, params) => pinPromise(meta.runQuery(sql, params, undefined))
                    : (sql, params) => pinPromise(handle.query(sql, params)),
            execute:
                typeof meta.runExecute === "function"
                    ? (sql, params) => pinPromise(meta.runExecute(sql, params, undefined))
                    : (sql, params) => pinPromise(handle.execute(sql, params)),
        };
    }

    function txExec(txHandle) {
        if (bridgeGetCustomExecutor !== null) {
            const executor = bridgeGetCustomExecutor(txHandle);
            if (
                executor !== null &&
                typeof executor.runQuery === "function" &&
                typeof executor.runExecute === "function"
            ) {
                return {
                    __proto__: null,
                    query: (sql, params) => pinPromise(executor.runQuery(sql, params, undefined)),
                    execute: (sql, params) =>
                        pinPromise(executor.runExecute(sql, params, undefined)),
                };
            }
        }
        return {
            __proto__: null,
            query: (sql, params) => pinPromise(txHandle.query(sql, params)),
            execute: (sql, params) => pinPromise(txHandle.execute(sql, params)),
        };
    }

    async function withCustomTx(resolved, fn) {
        if (
            resolved.meta.hasTransaction === true &&
            typeof resolved.handle.transaction === "function"
        ) {
            return await pinPromise(
                resolved.handle.transaction(async (tx) => {
                    return await fn(txExec(tx));
                }),
            );
        }
        return await fn(poolExec(resolved));
    }

    // --- Cross-runner custom migration lock ----------------------------
    // Mutating custom operations (up/down/reconcile/flatten) serialize
    // on two levels: an in-process per-target FIFO mutex (same
    // runtime, same handle/config object) and a database-backed lock
    // row in `<table>_lock` (module PK + owner + lease expiry), so
    // independent runners/processes against the same database also
    // serialize. Waiters poll until `lockTimeoutMs` elapses and then
    // fail with MIGRATION_LOCK_TIMEOUT; the holder always releases
    // both levels in a `finally`.
    const migrationLockEntries = dbCreate(null);
    // R4: per-target ids live in a bootstrap-captured WeakMap
    // (`host.bootWeakMap` + `weakMapGet`/`weakMapSet`), never in a
    // strong array: handles/configs used once as migration targets
    // stay garbage-collectable (zero strong-reference leak). Embedder
    // bags without the WeakMap pair fall back to the shared key.
    const migrationLockTargets =
        typeof host.bootWeakMap === "function" &&
        migrateWeakMapGet !== null &&
        migrateWeakMapSet !== null
            ? new host.bootWeakMap()
            : null;
    let nextMigrationLockTargetId = 1;
    let migrationLockCounter = 0;

    function migrationLockTargetId(targetObj) {
        if (migrationLockTargets === null) return 0;
        const existing = migrateWeakMapGet(migrationLockTargets, targetObj);
        if (existing !== undefined) return existing;
        const id = nextMigrationLockTargetId;
        nextMigrationLockTargetId += 1;
        migrateWeakMapSet(migrationLockTargets, targetObj, id);
        return id;
    }

    function pruneIdleMigrationLockEntry(key, entry) {
        // R4: drop idle mutex entries so distinct one-off targets
        // cannot grow `migrationLockEntries` without bound.
        if (
            !entry.held &&
            entry.queue.length === 0 &&
            dbHasOwn(migrationLockEntries, key) &&
            migrationLockEntries[key] === entry
        ) {
            delete migrationLockEntries[key];
        }
    }

    function migrationLockKey(classified, common) {
        const targetObj =
            classified.type === "custom-handle" ? classified.handle : classified.config;
        let base = "shared";
        if (
            targetObj !== null &&
            (typeof targetObj === "object" || typeof targetObj === "function") &&
            !opIsProxy(targetObj)
        ) {
            base = "t" + migrationLockTargetId(targetObj);
        }
        return base + ":" + common.table + ":" + common.module;
    }

    function makeMutexRelease(entry, key) {
        let released = false;
        return () => {
            if (released) return;
            released = true;
            while (entry.queueHead < entry.queue.length) {
                const waiter = entry.queue[entry.queueHead];
                entry.queueHead += 1;
                if (!waiter.settled) {
                    waiter.resolve(makeMutexRelease(entry, key));
                    return;
                }
            }
            entry.queue = [];
            entry.queueHead = 0;
            entry.held = false;
            pruneIdleMigrationLockEntry(key, entry);
        };
    }

    function cancelMigrationTimer(timerId) {
        if (timerId === null || timerId === undefined) return;
        if (migrateClearTimeout === null) return;
        try {
            migrateClearTimeout(timerId);
        } catch {
            // Best-effort: a throwing timer backend must never break
            // lock release or waiter settlement.
        }
    }

    function acquireInProcessMigrationLock(key, timeoutMs) {
        return new migratePromiseCtor((resolve, reject) => {
            let entry = dbHasOwn(migrationLockEntries, key)
                ? migrationLockEntries[key]
                : undefined;
            if (entry === undefined) {
                entry = { __proto__: null, held: false, queue: [], queueHead: 0 };
                defineDataProp(migrationLockEntries, key, entry);
            }
            if (!entry.held && entry.queueHead >= entry.queue.length) {
                entry.held = true;
                entry.queue = [];
                entry.queueHead = 0;
                resolve(makeMutexRelease(entry, key));
                return;
            }
            // R4 timerless fail-closed: without a bootstrap timer a
            // contended waiter could never be woken by timeout, so
            // reject immediately instead of hanging indefinitely.
            if (migrateSetTimeout === null) {
                reject(
                    new DbError(
                        "MIGRATION_LOCK_TIMEOUT",
                        "timed out waiting for migration lock",
                    ),
                );
                return;
            }
            let timerId = null;
            const waiter = { __proto__: null, settled: false, resolve: null };
            waiter.resolve = (release) => {
                if (waiter.settled) return;
                waiter.settled = true;
                // R4: cancel the timeout timer as soon as the waiter
                // wins, so a contended winner never pins the event
                // loop open for the full timeout or leaks timer slots.
                const pendingTimer = timerId;
                timerId = null;
                cancelMigrationTimer(pendingTimer);
                resolve(release);
            };
            // R4: schedule BEFORE pushing the waiter, and mark the
            // waiter settled if scheduling throws synchronously, so
            // a dead waiter can never be queued to deadlock the mutex.
            try {
                timerId = migrateSetTimeout(() => {
                    if (waiter.settled) return;
                    waiter.settled = true;
                    timerId = null;
                    reject(
                        new DbError(
                            "MIGRATION_LOCK_TIMEOUT",
                            "timed out waiting for migration lock",
                        ),
                    );
                }, timeoutMs);
            } catch (err) {
                waiter.settled = true;
                reject(err);
                return;
            }
            if (!waiter.settled) {
                pushItem(entry.queue, waiter);
            }
        });
    }

    function newMigrationLockOwner() {
        migrationLockCounter += 1;
        let randomPart = "0";
        // R4: only the bootstrap-captured random source; never the
        // live (possibly poisoned/replaced) Math random here.
        if (bootMathRandom !== null) {
            try {
                randomPart = migrateStringCtor(bootMathRandom());
            } catch {
                randomPart = "0";
            }
        }
        return (
            migrateStringCtor(migrateDateNow()) +
            "-" +
            migrateStringCtor(migrationLockCounter) +
            "-" +
            randomPart
        );
    }

    function migrationLockTableName(common) {
        return common.table + "_lock";
    }

    function migrationLockDdl(dialect, names, common) {
        const lockTable = qualifiedLedgerTable(dialect, names, migrationLockTableName(common));
        const q = (name) => quoteIdent(dialect, name);
        if (dialect === "mssql") {
            return `CREATE TABLE ${lockTable} ([module] nvarchar(255) NOT NULL PRIMARY KEY, [lock_owner] nvarchar(255) NOT NULL, [lock_expires_at] bigint NOT NULL)`;
        }
        if (dialect === "mysql" || dialect === "mariadb") {
            return `CREATE TABLE IF NOT EXISTS ${lockTable} (${q("module")} VARCHAR(255) NOT NULL PRIMARY KEY, ${q("lock_owner")} VARCHAR(255) NOT NULL, ${q("lock_expires_at")} BIGINT NOT NULL)`;
        }
        if (dialect === "postgres") {
            return `CREATE TABLE IF NOT EXISTS ${lockTable} (${q("module")} TEXT NOT NULL PRIMARY KEY, ${q("lock_owner")} TEXT NOT NULL, ${q("lock_expires_at")} BIGINT NOT NULL)`;
        }
        return `CREATE TABLE IF NOT EXISTS ${lockTable} (${q("module")} TEXT NOT NULL PRIMARY KEY, ${q("lock_owner")} TEXT NOT NULL, ${q("lock_expires_at")} INTEGER NOT NULL)`;
    }

    async function ensureMigrationLockTable(exec, dialect, common) {
        const names = ledgerNames(dialect, common);
        const ddl = migrationLockDdl(dialect, names, common);
        if (dialect === "mssql") {
            const schema = names.schema === undefined ? "dbo" : names.schema;
            const rows = await exec.query(
                `SELECT 1 FROM sys.tables WHERE name=${ledgerPlaceholder(dialect, 0)} AND schema_id = SCHEMA_ID(${ledgerPlaceholder(dialect, 1)})`,
                [migrationLockTableName(common), schema],
            );
            if (rows.length === 0) {
                try {
                    await exec.execute(ddl, []);
                } catch {
                    // Another runner created the lock table first.
                }
            }
            return;
        }
        await exec.execute(ddl, []);
    }

    function lockExpiresValue(value) {
        if (typeof value === "string") {
            const parsed = migrateNumberCtor(value);
            return bootNumberIsSafeInteger(parsed) ? parsed : 0;
        }
        try {
            return ledgerValueInt(value);
        } catch {
            return 0;
        }
    }

    function migrationLockRowsAffected(result) {
        if (result === null || result === undefined) return undefined;
        const affected = result.rowsAffected;
        return typeof affected === "bigint" ? migrateNumberCtor(affected) : affected;
    }

    async function acquireDbMigrationLock(exec, dialect, common, deadline, owner, lock) {
        await pinPromise(ensureMigrationLockTable(exec, dialect, common));
        const names = ledgerNames(dialect, common);
        const lockTable = qualifiedLedgerTable(
            dialect,
            names,
            migrationLockTableName(common),
        );
        const q = (name) => quoteIdent(dialect, name);
        const leaseMs = common.lockTimeoutMs > 30000 ? common.lockTimeoutMs : 30000;
        const selectLockSql = `SELECT ${q("lock_owner")} AS lock_owner, ${q("lock_expires_at")} AS lock_expires_at FROM ${lockTable} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 0)}`;
        let timerlessPolls = 0;
        for (;;) {
            const now = migrateDateNow();
            const rows = await exec.query(selectLockSql, [common.module]);
            if (rows.length === 0) {
                let insertError = null;
                let inserted = false;
                try {
                    await exec.execute(
                        `INSERT INTO ${lockTable} (${q("module")},${q("lock_owner")},${q("lock_expires_at")}) VALUES (${placeholderList(dialect, 3)})`,
                        [common.module, owner, now + leaseMs],
                    );
                    inserted = true;
                } catch (err) {
                    insertError = err;
                }
                if (inserted) {
                    if (lock) lock.lastExpiresAt = now + leaseMs;
                    return leaseMs;
                }
                // R4: distinguish a genuine unique-key conflict (a
                // concurrent runner inserted the row between our
                // SELECT and INSERT, so a probe SELECT sees it and we
                // poll) from a permanent INSERT failure (read-only,
                // auth, missing table after ensure, ...): if the
                // probe fails or still sees no row, propagate the
                // real INSERT error immediately instead of spinning
                // until MIGRATION_LOCK_TIMEOUT.
                let probeRows;
                try {
                    probeRows = await exec.query(selectLockSql, [common.module]);
                } catch {
                    throw insertError;
                }
                if (probeRows === null || probeRows === undefined || probeRows.length === 0) {
                    throw insertError;
                }
            } else {
                const row = rows[0];
                const rowOwner = row.lock_owner === undefined ? null : row.lock_owner;
                const expires = lockExpiresValue(row.lock_expires_at);
                if (rowOwner === owner) {
                    if (lock) lock.lastExpiresAt = expires;
                    return leaseMs;
                }
                if (expires <= now) {
                    let updated = null;
                    try {
                        // R5 atomic CAS: the takeover UPDATE also
                        // requires the row's expiry to STILL be
                        // expired at `now` (the instant observed by
                        // the SELECT above). If the holder renewed
                        // between SELECT and UPDATE, its fresh expiry
                        // is > `now`, so this matches 0 rows and the
                        // freshly-renewed lease is never stolen.
                        if (rowOwner === null) {
                            updated = await exec.execute(
                                `UPDATE ${lockTable} SET ${q("lock_owner")}=${ledgerPlaceholder(dialect, 0)}, ${q("lock_expires_at")}=${ledgerPlaceholder(dialect, 1)} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 2)} AND ${q("lock_owner")} IS NULL AND ${q("lock_expires_at")} <= ${ledgerPlaceholder(dialect, 3)}`,
                                [owner, now + leaseMs, common.module, now],
                            );
                        } else {
                            updated = await exec.execute(
                                `UPDATE ${lockTable} SET ${q("lock_owner")}=${ledgerPlaceholder(dialect, 0)}, ${q("lock_expires_at")}=${ledgerPlaceholder(dialect, 1)} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 2)} AND ${q("lock_owner")}=${ledgerPlaceholder(dialect, 3)} AND ${q("lock_expires_at")} <= ${ledgerPlaceholder(dialect, 4)}`,
                                [owner, now + leaseMs, common.module, rowOwner, now],
                            );
                        }
                    } catch {
                        updated = null;
                    }
                    if (updated !== null && migrationLockRowsAffected(updated) === 1) {
                        if (lock) lock.lastExpiresAt = now + leaseMs;
                        return leaseMs;
                    }
                }
            }
            const remaining = deadline - migrateDateNow();
            if (remaining <= 0) {
                throw new DbError(
                    "MIGRATION_LOCK_TIMEOUT",
                    "timed out waiting for migration lock",
                );
            }
            if (migrateSetTimeout === null) {
                // R4 timerless: `sleepMs` resolves immediately, so
                // bound the poll count and fail closed with a timeout
                // instead of spinning unbounded.
                timerlessPolls += 1;
                if (timerlessPolls > 1000) {
                    throw new DbError(
                        "MIGRATION_LOCK_TIMEOUT",
                        "timed out waiting for migration lock",
                    );
                }
            }
            await pinPromise(sleepMs(remaining < 25 ? remaining : 25));
        }
    }

    async function renewDbMigrationLock(exec, dialect, common, lock) {
        // R4 lease renewal/fencing: extend the lease only while the
        // row still carries our owner token. `rowsAffected !== 1`
        // means the lease expired and was taken over (or the row
        // vanished): fail closed as MIGRATION_LOCK_LOST so callers
        // abort BEFORE mutating the ledger for the next step.
        // R6: expiry is strictly monotonic (`lastExpiresAt + 1` at
        // minimum), so every renewal changes `lock_expires_at` even
        // when two renewals land in the same millisecond; providers
        // reporting changed (not matched) rows must not see a
        // false `rowsAffected === 0`.
        const names = ledgerNames(dialect, common);
        const lockTable = qualifiedLedgerTable(
            dialect,
            names,
            migrationLockTableName(common),
        );
        const q = (name) => quoteIdent(dialect, name);
        const rawNextExpiry = migrateDateNow() + lock.leaseMs;
        const nextExpiry =
            rawNextExpiry > lock.lastExpiresAt ? rawNextExpiry : lock.lastExpiresAt + 1;
        const updated = await exec.execute(
            `UPDATE ${lockTable} SET ${q("lock_expires_at")}=${ledgerPlaceholder(dialect, 0)} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 1)} AND ${q("lock_owner")}=${ledgerPlaceholder(dialect, 2)}`,
            [nextExpiry, common.module, lock.owner],
        );
        if (migrationLockRowsAffected(updated) !== 1) {
            throw new DbError(
                "MIGRATION_LOCK_LOST",
                "migration lock lease was lost",
            );
        }
        lock.lastExpiresAt = nextExpiry;
    }

    async function renewCustomMigrationLock(lock, execOverride) {
        if (lock === null || lock === undefined) return;
        if (lock.lost) {
            throw new DbError("MIGRATION_LOCK_LOST", "migration lock lease was lost");
        }
        try {
            // R5: `execOverride` is the in-flight transaction executor
            // (`txExec`) for the post-step fence, so the ownership
            // re-check lands inside the same transaction that is about
            // to record history/meta and commit; callers without an
            // override keep the pool executor (`lock.exec`).
            await pinPromise(
                renewDbMigrationLock(
                    execOverride === undefined ? lock.exec : execOverride,
                    lock.dialect,
                    lock.common,
                    lock,
                ),
            );
        } catch (err) {
            lock.lost = true;
            throw err;
        }
    }

    function clearMigrationLockRenewalTimer(lock) {
        if (lock === null || lock === undefined) return;
        const timerId = lock.renewTimerId;
        lock.renewTimerId = null;
        cancelMigrationTimer(timerId);
    }

    function scheduleMigrationLockRenewal(lock) {
        lock.renewTimerId = null;
        if (lock.released || lock.lost || migrateSetTimeout === null) return;
        const intervalMs = lock.leaseMs / 3;
        try {
            lock.renewTimerId = migrateSetTimeout(async () => {
                lock.renewTimerId = null;
                if (lock.released || lock.lost) return;
                try {
                    await pinPromise(
                        renewDbMigrationLock(
                            lock.exec,
                            lock.dialect,
                            lock.common,
                            lock,
                        ),
                    );
                } catch (err) {
                    // Record the loss; the next pre-step renewal fails
                    // closed. Never surface as an unhandled rejection
                    // from a bare timer callback.
                    lock.lost = true;
                    lock.renewalError = err;
                    return;
                }
                scheduleMigrationLockRenewal(lock);
            }, intervalMs);
        } catch {
            lock.renewTimerId = null;
        }
    }

    async function releaseDbMigrationLock(exec, dialect, common, owner) {
        try {
            const names = ledgerNames(dialect, common);
            const lockTable = qualifiedLedgerTable(
                dialect,
                names,
                migrationLockTableName(common),
            );
            const q = (name) => quoteIdent(dialect, name);
            await exec.execute(
                `DELETE FROM ${lockTable} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 0)} AND ${q("lock_owner")}=${ledgerPlaceholder(dialect, 1)}`,
                [common.module, owner],
            );
        } catch {
            // Best-effort release: the lease expiry is the backstop.
        }
    }

    async function acquireCustomMigrationLock(classified, resolved, common) {
        const started = migrateDateNow();
        const deadline = started + common.lockTimeoutMs;
        // R4: every internal lock await is pinned so a throwing
        // `Promise.prototype.constructor` getter can never abort
        // between acquisition and assignment into `lock`.
        const releaseMutex = await pinPromise(
            acquireInProcessMigrationLock(
                migrationLockKey(classified, common),
                common.lockTimeoutMs,
            ),
        );
        const owner = newMigrationLockOwner();
        const lock = {
            __proto__: null,
            owner,
            releaseMutex,
            released: false,
            lost: false,
            renewalError: null,
            renewTimerId: null,
            leaseMs: common.lockTimeoutMs > 30000 ? common.lockTimeoutMs : 30000,
            lastExpiresAt: 0,
            exec: poolExec(resolved),
            dialect: resolved.meta.dialect,
            common,
        };
        try {
            const leaseMs = await pinPromise(
                acquireDbMigrationLock(lock.exec, lock.dialect, common, deadline, owner, lock),
            );
            if (typeof leaseMs === "number") lock.leaseMs = leaseMs;
        } catch (err) {
            try {
                releaseMutex();
            } catch {
                // Preserve the acquire error.
            }
            throw err;
        }
        // Background lease renewal at leaseMs/3 keeps ownership alive
        // across a single slow statement; strictly cleared on release.
        scheduleMigrationLockRenewal(lock);
        return lock;
    }

    async function releaseCustomMigrationLock(lock) {
        if (lock === null || lock === undefined || lock.released) return;
        lock.released = true;
        clearMigrationLockRenewalTimer(lock);
        try {
            await pinPromise(
                releaseDbMigrationLock(lock.exec, lock.dialect, lock.common, lock.owner),
            );
        } finally {
            // R4 unconditional cleanup: the renewal timer and the
            // in-process mutex are released even when the DB release
            // above fails, so neither can leak.
            clearMigrationLockRenewalTimer(lock);
            try {
                lock.releaseMutex();
            } catch {
                // Mutex release never throws; keep finally paths simple.
            }
        }
    }

    function isPlainMigrateObject(value) {
        if (value === null || typeof value !== "object" || opIsProxy(value) || dbIsArray(value)) {
            return false;
        }
        const proto = dbGetProto(value);
        return proto === null || proto === dbObjectProto;
    }

    function readOptionEntries(opts) {
        if (opts === undefined || opts === null) return [];
        if (!isPlainMigrateObject(opts)) {
            throw new DbError("INVALID_PARAM", "migration options must be a plain object");
        }
        const keys = dbKeys(opts);
        const entries = [];
        for (let i = 0; i < keys.length; i++) {
            const desc = dbGetOwnPropDesc(opts, keys[i]);
            if (!desc || !dbHasOwn(desc, "value")) {
                throw new DbError("INVALID_PARAM", "migration options must be a plain object");
            }
            pushItem(entries, [keys[i], desc.value]);
        }
        return entries;
    }

    function toSafeOptionInt(value, min, max, errMsg) {
        let num = value;
        if (typeof value === "bigint") {
            if (value < migrateBigIntCtor(min) || value > migrateBigIntCtor(max)) {
                throw new DbError("INVALID_PARAM", errMsg);
            }
            num = migrateNumberCtor(value);
        }
        if (typeof num !== "number" || !bootNumberIsSafeInteger(num) || num < min || num > max) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        return num;
    }

    function isValidLedgerTable(name) {
        if (name.length < 1 || name.length > 55) return false;
        for (let i = 0; i < name.length; i++) {
            const code = stringCharCodeAt(name, i);
            const lower = code >= 97 && code <= 122;
            const digit = code >= 48 && code <= 57;
            if (i === 0) {
                if (!lower && code !== 95) return false;
            } else if (!lower && !digit && code !== 95) {
                return false;
            }
        }
        return true;
    }

    function isValidSchemaName(name) {
        if (name.length < 1 || name.length > 63) return false;
        for (let i = 0; i < name.length; i++) {
            const code = stringCharCodeAt(name, i);
            const alpha = (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
            const digit = code >= 48 && code <= 57;
            if (i === 0) {
                if (!alpha && code !== 95) return false;
            } else if (!alpha && !digit && code !== 95) {
                return false;
            }
        }
        return true;
    }

    // kind: "common" | "up" | "down" | "plan" | "verify" | "reconcile" | "flatten"
    function normalizeMigrationOptions(kind, opts) {
        const allowed = [
            "table",
            "schema",
            "module",
            "lockTimeoutMs",
            "managedObjects",
            "bindings",
            "baselineVersion",
        ];
        if (kind === "up" || kind === "down") { pushItem(allowed, "step"); pushItem(allowed, "to"); }
        if (kind === "plan") { pushItem(allowed, "direction"); pushItem(allowed, "step"); pushItem(allowed, "to"); }
        if (kind === "reconcile") { pushItem(allowed, "migrations"); pushItem(allowed, "outcome"); }
        if (kind === "flatten") {
            pushItem(allowed, "migrations"); pushItem(allowed, "legacy"); pushItem(allowed, "legacyMaxVersion"); pushItem(allowed, "baseline");
        }
        const fields = { __proto__: null };
        const entries = readOptionEntries(opts);
        for (let i = 0; i < entries.length; i++) {
            const key = entries[i][0];
            if (!listIncludes(allowed, key)) {
                throw new DbError(
                    "INVALID_PARAM",
                    "migration options contains an unknown property",
                );
            }
            if (entries[i][1] !== undefined) fields[key] = entries[i][1];
        }
        const common = {
            __proto__: null,
            table: "_vael_migrations",
            schema: undefined,
            module: "app",
            lockTimeoutMs: 30000,
            managedObjects: [],
            bindings: {},
            baselineVersion: undefined,
        };
        if (fields.table !== undefined) {
            if (typeof fields.table !== "string" || !isValidLedgerTable(fields.table)) {
                throw new DbError(
                    "CONFIG",
                    "ledger table must match [a-z_][a-z0-9_]* and be <= 55 bytes",
                );
            }
            common.table = fields.table;
        }
        if (fields.module !== undefined) {
            if (
                typeof fields.module !== "string" ||
                fields.module.length < 1 ||
                fields.module.length > 255 ||
                stringContainsNul(fields.module)
            ) {
                throw new DbError("CONFIG", "module must be 1..=255 bytes without NUL");
            }
            common.module = fields.module;
        }
        if (fields.schema !== undefined && fields.schema !== null) {
            if (typeof fields.schema !== "string" || !isValidSchemaName(fields.schema)) {
                throw new DbError("CONFIG", "schema must be a valid identifier");
            }
            common.schema = fields.schema;
        }
        if (fields.lockTimeoutMs !== undefined) {
            common.lockTimeoutMs = toSafeOptionInt(
                fields.lockTimeoutMs,
                1,
                2147483647,
                "lockTimeoutMs must be an integer in 1..=i32::MAX",
            );
        }
        if (fields.managedObjects !== undefined) {
            if (opIsProxy(fields.managedObjects) || !dbIsArray(fields.managedObjects)) {
                throw new DbError("INVALID_PARAM", "managedObjects must be an array of strings");
            }
            if (fields.managedObjects.length > 1024) {
                throw new DbError("CONFIG", "too many managedObjects entries");
            }
            const managed = [];
            for (let i = 0; i < fields.managedObjects.length; i++) {
                const desc = dbGetOwnPropDesc(fields.managedObjects, "" + i);
                if (!desc || !dbHasOwn(desc, "value") || typeof desc.value !== "string") {
                    throw new DbError("INVALID_PARAM", "managedObjects entries must be strings");
                }
                pushItem(managed, desc.value);
            }
            common.managedObjects = managed;
        }
        if (fields.bindings !== undefined) {
            if (!isPlainMigrateObject(fields.bindings)) {
                throw new DbError("INVALID_PARAM", "bindings must be a plain object");
            }
            const bindingKeys = dbKeys(fields.bindings);
            if (bindingKeys.length > 256) {
                throw new DbError("INVALID_PARAM", "bindings exceeds 256 entry limit");
            }
            const bindings = { __proto__: null };
            for (let i = 0; i < bindingKeys.length; i++) {
                const desc = dbGetOwnPropDesc(fields.bindings, bindingKeys[i]);
                if (!desc || !dbHasOwn(desc, "value") || typeof desc.value !== "string") {
                    throw new DbError("INVALID_PARAM", "binding target identifier must be a string");
                }
                defineDataProp(bindings, bindingKeys[i], desc.value);
            }
            common.bindings = bindings;
        }
        if (fields.baselineVersion !== undefined && fields.baselineVersion !== null) {
            common.baselineVersion = toSafeOptionInt(
                fields.baselineVersion,
                1,
                9007199254740991,
                "baselineVersion must be an integer >= 1",
            );
        }
        const out = { __proto__: null, common, fields };
        if (kind === "up" || kind === "down" || kind === "plan") {
            if (fields.step !== undefined) {
                out.step = toSafeOptionInt(
                    fields.step,
                    1,
                    1024,
                    "step must be an integer >= 1",
                );
            }
            if (fields.to !== undefined) {
                out.to = toSafeOptionInt(
                    fields.to,
                    0,
                    9007199254740991,
                    "to must be a non-negative integer version",
                );
            }
            if (out.step !== undefined && out.to !== undefined) {
                throw new DbError("CONFIG", "cannot specify both `step` and `to`");
            }
        }
        if (kind === "plan") {
            out.direction = "up";
            if (fields.direction !== undefined) {
                if (fields.direction !== "up" && fields.direction !== "down") {
                    throw new DbError("INVALID_PARAM", "direction must be 'up' or 'down'");
                }
                out.direction = fields.direction;
            }
        }
        if (kind === "reconcile") {
            if (fields.migrations === undefined) {
                throw new DbError("INVALID_PARAM", "reconcile requires `migrations`");
            }
            if (fields.outcome === undefined) {
                throw new DbError("INVALID_PARAM", "reconcile requires `outcome`");
            }
            if (
                fields.outcome !== "applied" &&
                fields.outcome !== "reverted" &&
                fields.outcome !== "notApplied"
            ) {
                throw new DbError("INVALID_PARAM", "outcome must be 'applied' or 'reverted'");
            }
            out.migrations = fields.migrations;
            out.outcome = fields.outcome === "applied" ? "applied" : "reverted";
        }
        if (kind === "flatten") {
            const hasMigrations = fields.migrations !== undefined;
            const hasLegacy = fields.legacy !== undefined;
            if (hasMigrations && hasLegacy) {
                throw new DbError("INVALID_PARAM", "cannot specify both `migrations` and `legacy`");
            }
            if (!hasMigrations && !hasLegacy) {
                throw new DbError("INVALID_PARAM", "flatten requires `migrations` (or `legacy`)");
            }
            if (fields.baseline === undefined) {
                throw new DbError("INVALID_PARAM", "flatten requires `baseline`");
            }
            out.legacy = hasMigrations ? fields.migrations : fields.legacy;
            out.baseline = fields.baseline;
            if (fields.legacyMaxVersion !== undefined && fields.legacyMaxVersion !== null) {
                out.legacyMaxVersion = toSafeOptionInt(
                    fields.legacyMaxVersion,
                    1,
                    9007199254740991,
                    "legacyMaxVersion must be an integer >= 1",
                );
            }
        }
        return out;
    }

    async function prepareCustomMigrations(migrations, dialect, common) {
        if (typeof opPrepare !== "function") {
            throw new DbError(
                "DATABASE",
                "custom provider migration preparation is unavailable",
                "Unsupported",
            );
        }
        const opts = {
            __proto__: null,
            bindings: common.bindings,
            baselineVersion: common.baselineVersion === undefined ? null : common.baselineVersion,
        };
        const prepared = unwrap(await pinPromise(callNativeOp(opPrepare, [migrations, dialect, opts])));
        return prepared;
    }

    async function prepareCustomBaseline(path, dialect, common) {
        if (typeof opBaseline !== "function") {
            throw new DbError(
                "DATABASE",
                "custom provider baseline loading is unavailable",
                "Unsupported",
            );
        }
        const opts = {
            __proto__: null,
            bindings: common.bindings,
            baselineVersion: null,
        };
        const prepared = unwrap(await pinPromise(callNativeOp(opBaseline, [path, dialect, opts])));
        return prepared;
    }

    function ledgerNames(dialect, common) {
        const table = common.table;
        const metaTable = `${table}_modules`;
        let schema = common.schema;
        if (schema === undefined) {
            if (dialect === "postgres") schema = "public";
            else if (dialect === "mssql") schema = "dbo";
        }
        return { __proto__: null, table, metaTable, schema };
    }

    function quoteIdent(dialect, name) {
        let out = "";
        if (dialect === "mysql" || dialect === "mariadb") {
            out = "`";
            for (let i = 0; i < name.length; i++) {
                out += name[i] === "`" ? "``" : name[i];
            }
            return out + "`";
        }
        if (dialect === "mssql") {
            out = "[";
            for (let i = 0; i < name.length; i++) {
                out += name[i] === "]" ? "]]" : name[i];
            }
            return out + "]";
        }
        out = '"';
        for (let i = 0; i < name.length; i++) {
            out += name[i] === '"' ? '""' : name[i];
        }
        return out + '"';
    }

    function qualifiedLedgerTable(dialect, names, tableName) {
        const quoted = quoteIdent(dialect, tableName);
        if (dialect === "sqlite") return `main.${quoted}`;
        if ((dialect === "postgres" || dialect === "mssql") && names.schema !== undefined) {
            return `${quoteIdent(dialect, names.schema)}.${quoted}`;
        }
        return quoted;
    }

    function ledgerPlaceholder(dialect, index) {
        if (dialect === "postgres") return `$${index + 1}`;
        if (dialect === "mssql") return `@p${index + 1}`;
        return "?";
    }

    function ledgerDriftError(message) {
        return new DbError("MIGRATION_DRIFT", message);
    }

    function ledgerValueInt(value) {
        if (typeof value === "bigint") {
            if (value > 9007199254740991n || value < -9007199254740991n) {
                throw ledgerDriftError("migration ledger is corrupt");
            }
            return migrateNumberCtor(value);
        }
        if (typeof value === "number" && bootNumberIsSafeInteger(value)) return value;
        throw ledgerDriftError("migration ledger is corrupt");
    }

    function ledgerBarrierColumn(dialect) {
        return dialect === "mysql" || dialect === "mariadb" ? "barrier_version" : "barrier";
    }

    function ledgerDdl(dialect, names) {
        const hist = qualifiedLedgerTable(dialect, names, names.table);
        const meta = qualifiedLedgerTable(dialect, names, names.metaTable);
        const q = (name) => quoteIdent(dialect, name);
        if (dialect === "postgres") {
            return [
                `CREATE TABLE IF NOT EXISTS ${hist} (module text NOT NULL, version bigint NOT NULL, checksum text NOT NULL, fingerprint text NOT NULL, barrier bigint, barrier_checksum text, PRIMARY KEY (module, version))`,
                `CREATE TABLE IF NOT EXISTS ${meta} (module text PRIMARY KEY, fingerprint text NOT NULL, barrier bigint, barrier_checksum text, dirty_version bigint, dirty_checksum text, dirty_direction varchar(8), dirty_stage varchar(16), applied_count bigint NOT NULL, head_version bigint, head_checksum text)`,
            ];
        }
        if (dialect === "mysql" || dialect === "mariadb") {
            const bq = (name) => quoteIdent(dialect, name);
            return [
                `CREATE TABLE IF NOT EXISTS ${hist} (${bq("module")} VARCHAR(255) NOT NULL, ${bq("version")} BIGINT NOT NULL, ${bq("checksum")} VARCHAR(255) NOT NULL, ${bq("fingerprint")} VARCHAR(255) NOT NULL, ${bq("barrier_version")} BIGINT NULL, ${bq("barrier_checksum")} VARCHAR(255) NULL, PRIMARY KEY (${bq("module")}, ${bq("version")}))`,
                `CREATE TABLE IF NOT EXISTS ${meta} (${bq("module")} VARCHAR(255) NOT NULL PRIMARY KEY, ${bq("fingerprint")} VARCHAR(255) NOT NULL, ${bq("barrier_version")} BIGINT NULL, ${bq("barrier_checksum")} VARCHAR(255) NULL, ${bq("dirty_version")} BIGINT NULL, ${bq("dirty_checksum")} VARCHAR(255) NULL, ${bq("dirty_direction")} VARCHAR(8) NULL, ${bq("dirty_stage")} VARCHAR(16) NULL, ${bq("applied_count")} BIGINT NOT NULL, ${bq("head_version")} BIGINT NULL, ${bq("head_checksum")} VARCHAR(255) NULL)`,
            ];
        }
        if (dialect === "mssql") {
            return [
                `CREATE TABLE ${hist} ([module] nvarchar(255) NOT NULL, [version] bigint NOT NULL, [checksum] nvarchar(255) NOT NULL, [fingerprint] nvarchar(255) NOT NULL, [barrier] bigint NULL, [barrier_checksum] nvarchar(255) NULL, PRIMARY KEY ([module], [version]))`,
                `CREATE TABLE ${meta} ([module] nvarchar(255) NOT NULL PRIMARY KEY, [fingerprint] nvarchar(255) NOT NULL, [barrier] bigint NULL, [barrier_checksum] nvarchar(255) NULL, [dirty_version] bigint NULL, [dirty_checksum] nvarchar(255) NULL, [dirty_direction] nvarchar(8) NULL, [dirty_stage] nvarchar(16) NULL, [applied_count] bigint NOT NULL, [head_version] bigint NULL, [head_checksum] nvarchar(255) NULL)`,
            ];
        }
        // sqlite (exact native ledger shape)
        return [
            `CREATE TABLE ${hist} (module TEXT NOT NULL, version INTEGER NOT NULL, checksum TEXT NOT NULL, fingerprint TEXT NOT NULL, barrier INTEGER, barrier_checksum TEXT, PRIMARY KEY(module,version))`,
            `CREATE TABLE ${meta} (module TEXT PRIMARY KEY, fingerprint TEXT NOT NULL, barrier INTEGER, barrier_checksum TEXT, dirty_version INTEGER, dirty_checksum TEXT, dirty_direction TEXT, dirty_stage TEXT, applied_count INTEGER NOT NULL, head_version INTEGER, head_checksum TEXT)`,
        ];
    }

    async function ledgerExists(exec, dialect, names) {
        const ph = (i) => ledgerPlaceholder(dialect, i);
        // Catalog errors (auth, connection, missing catalog objects a
        // real server rejects) propagate: they are NEVER reinterpreted
        // as "table missing". A ledger is absent only when the catalog
        // positively confirms both tables are gone.
        if (dialect === "sqlite") {
            const histRows = await exec.query(
                `SELECT 1 FROM main.sqlite_master WHERE type='table' AND name=${ph(0)} COLLATE NOCASE`,
                [names.table],
            );
            const metaRows = await exec.query(
                `SELECT 1 FROM main.sqlite_master WHERE type='table' AND name=${ph(0)} COLLATE NOCASE`,
                [names.metaTable],
            );
            return { __proto__: null, history: histRows.length > 0, meta: metaRows.length > 0 };
        }
        if (dialect === "postgres") {
            const histRows = await exec.query(
                `SELECT 1 FROM information_schema.tables WHERE table_schema=${ph(0)} AND table_name=${ph(1)}`,
                [names.schema, names.table],
            );
            const metaRows = await exec.query(
                `SELECT 1 FROM information_schema.tables WHERE table_schema=${ph(0)} AND table_name=${ph(1)}`,
                [names.schema, names.metaTable],
            );
            return { __proto__: null, history: histRows.length > 0, meta: metaRows.length > 0 };
        }
        if (dialect === "mssql") {
            const schema = names.schema === undefined ? "dbo" : names.schema;
            const histRows = await exec.query(
                `SELECT 1 FROM sys.tables WHERE name=${ph(0)} AND schema_id = SCHEMA_ID(${ph(1)})`,
                [names.table, schema],
            );
            const metaRows = await exec.query(
                `SELECT 1 FROM sys.tables WHERE name=${ph(0)} AND schema_id = SCHEMA_ID(${ph(1)})`,
                [names.metaTable, schema],
            );
            return { __proto__: null, history: histRows.length > 0, meta: metaRows.length > 0 };
        }
        // mysql / mariadb (and any other dialect): catalog probe scoped
        // to the connected database.
        const histRows = await exec.query(
            `SELECT 1 FROM information_schema.tables WHERE table_schema=DATABASE() AND table_name=${ph(0)}`,
            [names.table],
        );
        const metaRows = await exec.query(
            `SELECT 1 FROM information_schema.tables WHERE table_schema=DATABASE() AND table_name=${ph(0)}`,
            [names.metaTable],
        );
        return { __proto__: null, history: histRows.length > 0, meta: metaRows.length > 0 };
    }

    async function readPersistedLedger(exec, dialect, common, create) {
        const names = ledgerNames(dialect, common);
        const exists = await ledgerExists(exec, dialect, names);
        if (create) {
            if (exists.history !== exists.meta) {
                throw ledgerDriftError("migration ledger is corrupt");
            }
            if (!exists.history) {
                const ddlStatements = ledgerDdl(dialect, names);
                for (let i = 0; i < ddlStatements.length; i++) {
                    await exec.execute(ddlStatements[i], []);
                }
            }
        } else if (!exists.history && !exists.meta) {
            return null;
        } else if (exists.history !== exists.meta) {
            throw ledgerDriftError("migration ledger is corrupt");
        }
        const metaTable = qualifiedLedgerTable(dialect, names, names.metaTable);
        const histTable = qualifiedLedgerTable(dialect, names, names.table);
        const q = (name) => quoteIdent(dialect, name);
        const barrierCol = ledgerBarrierColumn(dialect);
        const metaColumns =
            `${q("module")},${q("fingerprint")},${q(barrierCol)} AS barrier,${q("barrier_checksum")},${q("dirty_version")},${q("dirty_checksum")},${q("dirty_direction")},${q("dirty_stage")},${q("applied_count")},${q("head_version")},${q("head_checksum")}`;
        // A failed meta read on a confirmed-present ledger is a real
        // error (auth/catalog/connection), never "no ledger": it
        // propagates instead of being swallowed into a null result.
        const metaRows = await exec.query(
            `SELECT ${metaColumns} FROM ${metaTable} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 0)}`,
            [common.module],
        );
        if (metaRows.length === 0) {
            const stray = await exec.query(
                `SELECT ${q("version")} FROM ${histTable} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 0)}`,
                [common.module],
            );
            if (stray.length > 0) {
                throw ledgerDriftError("migration ledger is corrupt");
            }
            return null;
        }
        const metaRow = metaRows[0];
        if (typeof metaRow.fingerprint !== "string" || metaRow.fingerprint.length === 0) {
            throw ledgerDriftError("migration ledger is corrupt");
        }
        const appliedCount = ledgerValueInt(metaRow.applied_count);
        if (appliedCount < 0) throw ledgerDriftError("migration ledger is corrupt");
        const metaBarrier =
            metaRow.barrier === null || metaRow.barrier === undefined
                ? null
                : {
                      version: ledgerValueInt(metaRow.barrier),
                      checksum: migrateStringCtor(metaRow.barrier_checksum),
                  };
        if ((metaRow.barrier === null) !== (metaRow.barrier_checksum === null)) {
            throw ledgerDriftError("migration ledger is corrupt");
        }
        // Parse the dirty marker BEFORE the clean-ledger row-count /
        // head / barrier consistency checks below: a non-transactional
        // migration that failed after inserting its history row but
        // before updating this meta row leaves applied_count/head
        // stale (and the inserted row may carry the next barrier).
        // That interrupted state must surface as `dirty` (so status
        // reports it and reconcile can recover it), not as an opaque
        // MIGRATION_DRIFT that reconcile can never reach.
        let dirty = null;
        if (metaRow.dirty_version !== null && metaRow.dirty_version !== undefined) {
            dirty = {
                __proto__: null,
                direction: migrateStringCtor(metaRow.dirty_direction),
                stage: migrateStringCtor(metaRow.dirty_stage),
                version: ledgerValueInt(metaRow.dirty_version),
                checksum: migrateStringCtor(metaRow.dirty_checksum),
            };
        }
        const histRows = await exec.query(
            `SELECT ${q("version")},${q("checksum")},${q("fingerprint")},${q(barrierCol)} AS barrier,${q("barrier_checksum")} FROM ${histTable} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 0)} ORDER BY ${q("version")}`,
            [common.module],
        );
        if (dirty === null && histRows.length !== appliedCount) {
            throw ledgerDriftError("migration ledger is corrupt");
        }
        const applied = [];
        for (let i = 0; i < histRows.length; i++) {
            const row = histRows[i];
            if (typeof row.checksum !== "string" || row.fingerprint !== metaRow.fingerprint) {
                throw ledgerDriftError("migration ledger is corrupt");
            }
            const rowBarrierVersion =
                row.barrier === null || row.barrier === undefined ? null : ledgerValueInt(row.barrier);
            const expectedBarrierVersion = metaBarrier === null ? null : metaBarrier.version;
            if (dirty === null && rowBarrierVersion !== expectedBarrierVersion) {
                throw ledgerDriftError("migration ledger is corrupt");
            }
            const rowBarrierChecksum =
                row.barrier_checksum === null || row.barrier_checksum === undefined
                    ? null
                    : migrateStringCtor(row.barrier_checksum);
            const expectedBarrierChecksum = metaBarrier === null ? null : metaBarrier.checksum;
            if (dirty === null && rowBarrierChecksum !== expectedBarrierChecksum) {
                throw ledgerDriftError("migration ledger is corrupt");
            }
            pushItem(applied, {
                __proto__: null,
                version: ledgerValueInt(row.version),
                checksum: row.checksum,
            });
        }
        const headVersion =
            metaRow.head_version === null || metaRow.head_version === undefined
                ? null
                : ledgerValueInt(metaRow.head_version);
        const headChecksum =
            metaRow.head_checksum === null || metaRow.head_checksum === undefined
                ? null
                : migrateStringCtor(metaRow.head_checksum);
        // Head consistency is a clean-ledger invariant only: while
        // dirty, head still describes the pre-interruption applied
        // set, so enforcing it here would mask the dirty marker.
        if (dirty === null && appliedCount === 0) {
            if (headVersion !== null || headChecksum !== null) {
                throw ledgerDriftError("migration ledger is corrupt");
            }
        } else if (dirty === null) {
            const last = applied[applied.length - 1];
            if (headVersion !== last.version || headChecksum !== last.checksum) {
                throw ledgerDriftError("migration ledger is corrupt");
            }
        }
        return {
            __proto__: null,
            applied,
            bindingFingerprint: metaRow.fingerprint,
            barrier: metaBarrier,
            dirty,
        };
    }

    function placeholderList(dialect, count) {
        let out = "";
        for (let i = 0; i < count; i++) {
            if (i > 0) out += ",";
            out += ledgerPlaceholder(dialect, i);
        }
        return out;
    }

    async function writeLedgerMeta(exec, dialect, common, fingerprint, barrier, appliedRows, dirty) {
        const names = ledgerNames(dialect, common);
        const metaTable = qualifiedLedgerTable(dialect, names, names.metaTable);
        const q = (name) => quoteIdent(dialect, name);
        const barrierCol = ledgerBarrierColumn(dialect);
        const head = appliedRows.length > 0 ? appliedRows[appliedRows.length - 1] : null;
        await exec.execute(
            `DELETE FROM ${metaTable} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 0)}`,
            [common.module],
        );
        const columns = `${q("module")},${q("fingerprint")},${q(barrierCol)},${q("barrier_checksum")},${q("dirty_version")},${q("dirty_checksum")},${q("dirty_direction")},${q("dirty_stage")},${q("applied_count")},${q("head_version")},${q("head_checksum")}`;
        const params = [
            common.module,
            fingerprint,
            barrier === null ? null : barrier.version,
            barrier === null ? null : barrier.checksum,
            dirty ? dirty.version : null,
            dirty ? dirty.checksum : null,
            dirty ? dirty.direction : null,
            dirty ? dirty.stage : null,
            appliedRows.length,
            head === null ? null : head.version,
            head === null ? null : head.checksum,
        ];
        const placeholders = placeholderList(dialect, params.length);
        await exec.execute(`INSERT INTO ${metaTable} (${columns}) VALUES (${placeholders})`, params);
    }

    async function insertHistoryRow(exec, dialect, common, row, fingerprint, barrier) {
        const names = ledgerNames(dialect, common);
        const histTable = qualifiedLedgerTable(dialect, names, names.table);
        const q = (name) => quoteIdent(dialect, name);
        const barrierCol = ledgerBarrierColumn(dialect);
        const params = [
            common.module,
            row.version,
            row.checksum,
            fingerprint,
            barrier === null ? null : barrier.version,
            barrier === null ? null : barrier.checksum,
        ];
        const placeholders = placeholderList(dialect, params.length);
        await exec.execute(
            `INSERT INTO ${histTable} (${q("module")},${q("version")},${q("checksum")},${q("fingerprint")},${q(barrierCol)},${q("barrier_checksum")}) VALUES (${placeholders})`,
            params,
        );
    }

    async function deleteHistoryRow(exec, dialect, common, version) {
        const names = ledgerNames(dialect, common);
        const histTable = qualifiedLedgerTable(dialect, names, names.table);
        const q = (name) => quoteIdent(dialect, name);
        await exec.execute(
            `DELETE FROM ${histTable} WHERE ${q("module")}=${ledgerPlaceholder(dialect, 0)} AND ${q("version")}=${ledgerPlaceholder(dialect, 1)}`,
            [common.module, version],
        );
    }

    function validatePersistedDrift(prepared, persisted) {
        if (persisted === null) return null;
        if (persisted.bindingFingerprint !== prepared.bindingFingerprint) {
            return {
                __proto__: null,
                kind: "binding_drift",
                message: "binding fingerprint does not match persisted ledger",
            };
        }
        const defs = prepared.migrations;
        const byVersion = versionLookup(defs);
        for (let i = 0; i < persisted.applied.length; i++) {
            const row = persisted.applied[i];
            const def = lookupVersion(byVersion, row.version);
            if (def === undefined) {
                return {
                    __proto__: null,
                    kind: "unknown_applied",
                    message: "database ledger contains an unknown applied migration",
                };
            }
            if (defs[i] === undefined || defs[i].version !== row.version) {
                return {
                    __proto__: null,
                    kind: "history_drift",
                    message: "migration version order drifted from persisted ledger",
                };
            }
            if (def.checksum !== row.checksum) {
                return {
                    __proto__: null,
                    kind: "modified",
                    message: "migration checksum does not match persisted ledger",
                };
            }
        }
        return null;
    }

    function throwIfDrift(drift) {
        if (drift !== null) throw ledgerDriftError(drift.message);
    }

    function computeBarrier(defs, appliedRows) {
        if (appliedRows.length === 0) return null;
        for (let i = 0; i < defs.length; i++) {
            const def = defs[i];
            if (def.version === appliedRows[0].version) {
                return def.baseline ? { __proto__: null, version: def.version, checksum: def.checksum } : null;
            }
        }
        return null;
    }

    function planUpTargetLength(prepared, persisted, step, to) {
        const defs = prepared.migrations;
        const appliedLen = persisted === null ? 0 : persisted.applied.length;
        if (step !== undefined) {
            return appliedLen + step < defs.length ? appliedLen + step : defs.length;
        }
        if (to !== undefined) {
            if (to === 0) {
                throw new DbError("CONFIG", "target version must be >= 1");
            }
            let pos = -1;
            for (let i = 0; i < defs.length; i++) {
                if (defs[i].version === to) pos = i;
            }
            if (pos < 0) {
                throw new DbError("CONFIG", "target version not found in migrations");
            }
            if (appliedLen > 0 && to < defs[appliedLen - 1].version) {
                throw new DbError(
                    "CONFIG",
                    "target version is below current applied version; use down() to revert",
                );
            }
            return pos + 1;
        }
        return defs.length;
    }

    function planDownCount(prepared, persisted, step, to) {
        const applied = persisted.applied;
        if (step !== undefined) return step;
        if (to !== undefined) {
            if (to === 0) return applied.length;
            let pos = -1;
            for (let i = 0; i < applied.length; i++) {
                if (applied[i].version === to) pos = i;
            }
            if (pos < 0) {
                throw new DbError(
                    "CONFIG",
                    "target version is not currently applied in database ledger",
                );
            }
            return applied.length - (pos + 1);
        }
        return 1;
    }

    function plannedDownDefs(prepared, persisted, count) {
        const defs = prepared.migrations;
        const byVersion = versionLookup(defs);
        const applied = persisted.applied;
        const plannedCount = count < applied.length ? count : applied.length;
        const planned = [];
        for (let i = applied.length - 1; i >= applied.length - plannedCount; i--) {
            const def = lookupVersion(byVersion, applied[i].version);
            if (def === undefined) {
                throw ledgerDriftError("database ledger contains an unknown applied migration");
            }
            if (!def.hasDown) {
                throw new DbError("MIGRATION_MISSING_DOWN", "migration does not define down SQL");
            }
            if (def.baseline) {
                throw new DbError(
                    "MIGRATION_BASELINE",
                    "rollback exceeds applied count or crosses baseline barrier",
                );
            }
            pushItem(planned, def);
        }
        return planned;
    }

    // Executes Rust-pre-split migration statements (per-batch lists
    // from `op_vael_db_migrate_prepare` / `op_vael_db_migrate_baseline`)
    // through the provider executor one statement at a time. SQL
    // splitting is dialect-exact Rust work; JS never parses SQL here.
    async function executePreparedStatements(exec, statementBatches) {
        if (statementBatches === undefined || statementBatches === null) return;
        for (let b = 0; b < statementBatches.length; b++) {
            const statements = statementBatches[b];
            for (let s = 0; s < statements.length; s++) {
                await exec.execute(statements[s], []);
            }
        }
    }

    async function rejectUntrackedObjects(exec, dialect, common) {
        const names = ledgerNames(dialect, common);
        for (let oi = 0; oi < common.managedObjects.length; oi++) {
            const objectName = common.managedObjects[oi];
            let rows;
            if (dialect === "sqlite") {
                rows = await exec.query(
                    `SELECT 1 FROM main.sqlite_master WHERE name=${ledgerPlaceholder(dialect, 0)} COLLATE NOCASE AND type IN ('table','view','trigger','index') LIMIT 1`,
                    [objectName],
                );
            } else if (dialect === "postgres") {
                rows = await exec.query(
                    `SELECT 1 FROM information_schema.tables WHERE table_schema=${ledgerPlaceholder(dialect, 0)} AND table_name=${ledgerPlaceholder(dialect, 1)} UNION ALL SELECT 1 FROM information_schema.views WHERE table_schema=${ledgerPlaceholder(dialect, 0)} AND table_name=${ledgerPlaceholder(dialect, 1)} LIMIT 1`,
                    [names.schema, objectName],
                );
            } else if (dialect === "mysql" || dialect === "mariadb") {
                rows = await exec.query(
                    `SELECT 1 FROM information_schema.tables WHERE table_schema=DATABASE() AND table_name=${ledgerPlaceholder(dialect, 0)} UNION ALL SELECT 1 FROM information_schema.views WHERE table_schema=DATABASE() AND table_name=${ledgerPlaceholder(dialect, 1)} LIMIT 1`,
                    [objectName, objectName],
                );
            } else if (dialect === "mssql") {
                const schema = names.schema === undefined ? "dbo" : names.schema;
                rows = await exec.query(
                    `SELECT TOP 1 1 FROM sys.tables WHERE name=${ledgerPlaceholder(dialect, 0)} AND schema_id = SCHEMA_ID(${ledgerPlaceholder(dialect, 1)}) UNION ALL SELECT TOP 1 1 FROM sys.views WHERE name=${ledgerPlaceholder(dialect, 0)} AND schema_id = SCHEMA_ID(${ledgerPlaceholder(dialect, 1)})`,
                    [objectName, schema],
                );
            } else {
                // Non-standard catalog: refuse to silently no-op a
                // non-empty managedObjects declaration.
                throw new DbError(
                    "UNSUPPORTED",
                    "managedObjects catalog checks are not supported for this dialect",
                );
            }
            if (rows.length > 0) {
                throw new DbError(
                    "MIGRATION_UNTRACKED_OBJECTS",
                    "managed objects already exist for an unregistered module",
                );
            }
        }
    }

    async function customStatus(classified, migrations, opts) {
        const normalized = normalizeMigrationOptions("common", opts);
        const common = normalized.common;
        const resolved = await resolveCustomTarget(classified);
        try {
            const dialect = resolved.meta.dialect;
            const prepared = await prepareCustomMigrations(migrations, dialect, common);
            const persisted = await readPersistedLedger(poolExec(resolved), dialect, common, false);
            const drift = validatePersistedDrift(prepared, persisted);
            const dirty = persisted === null ? null : persisted.dirty;
            const byVersion = versionLookup(prepared.migrations);
            const applied = [];
            const appliedVersions = [];
            if (persisted !== null) {
                for (let i = 0; i < persisted.applied.length; i++) {
                    const row = persisted.applied[i];
                    const def = lookupVersion(byVersion, row.version);
                    pushItem(applied, {
                        __proto__: null,
                        version: row.version,
                        name: def === undefined ? null : def.name,
                        checksum: row.checksum,
                    });
                    pushItem(appliedVersions, row.version);
                }
            }
            const pending = [];
            for (let i = 0; i < prepared.migrations.length; i++) {
                const def = prepared.migrations[i];
                if (!listIncludes(appliedVersions, def.version)) {
                    pushItem(pending, {
                        __proto__: null,
                        version: def.version,
                        name: def.name,
                        checksum: def.checksum,
                        hasDown: def.hasDown,
                        baseline: def.baseline,
                    });
                }
            }
            const currentVersion =
                persisted === null || persisted.applied.length === 0
                    ? null
                    : persisted.applied[persisted.applied.length - 1].version;
            const result = {
                __proto__: null,
                driver: dialect,
                module: common.module,
                table: common.table,
                initialized: persisted !== null,
                healthy: drift === null && dirty === null,
                currentVersion,
                bindingFingerprint: prepared.bindingFingerprint,
                applied,
                pending,
                drift,
                dirty,
            };
            dbFreeze(result.applied);
            dbFreeze(result.pending);
            if (result.drift !== null) dbFreeze(result.drift);
            if (result.dirty !== null) dbFreeze(result.dirty);
            return dbFreeze(result);
        } finally {
            await pinPromise(closeOwnedTarget(resolved));
        }
    }

    async function customPlan(classified, migrations, opts) {
        const normalized = normalizeMigrationOptions("plan", opts);
        const common = normalized.common;
        const resolved = await resolveCustomTarget(classified);
        try {
            const dialect = resolved.meta.dialect;
            const prepared = await prepareCustomMigrations(migrations, dialect, common);
            const persisted = await readPersistedLedger(poolExec(resolved), dialect, common, false);
            if (persisted !== null && persisted.dirty !== null) {
                throw new DbError(
                    "MIGRATION_DIRTY",
                    "migration ledger is dirty; inspect schema and run reconcile",
                );
            }
            const currentVersion =
                persisted === null || persisted.applied.length === 0
                    ? null
                    : persisted.applied[persisted.applied.length - 1].version;
            let steps;
            let targetVersion;
            if (normalized.direction === "up") {
                throwIfDrift(validatePersistedDrift(prepared, persisted));
                const appliedLen = persisted === null ? 0 : persisted.applied.length;
                const targetLen = planUpTargetLength(prepared, persisted, normalized.step, normalized.to);
                steps = [];
                for (let i = appliedLen; i < targetLen; i++) {
                    const def = prepared.migrations[i];
                    const step = {
                        __proto__: null,
                        version: def.version,
                        name: def.name,
                        checksum: def.checksum,
                        sql: def.upSql,
                    };
                    if (dialect === "mssql") step.batches = def.upBatches;
                    pushItem(steps, step);
                }
                targetVersion = steps.length > 0 ? steps[steps.length - 1].version : currentVersion;
            } else {
                if (persisted === null) {
                    throw new DbError("MIGRATION_UNREGISTERED", "migration module is not registered");
                }
                throwIfDrift(validatePersistedDrift(prepared, persisted));
                const count = planDownCount(prepared, persisted, normalized.step, normalized.to);
                const planned = plannedDownDefs(prepared, persisted, count);
                steps = [];
                for (let i = 0; i < planned.length; i++) {
                    const def = planned[i];
                    const step = {
                        __proto__: null,
                        version: def.version,
                        name: def.name,
                        checksum: def.checksum,
                        sql: def.downSql,
                    };
                    if (dialect === "mssql") step.batches = def.downBatches;
                    pushItem(steps, step);
                }
                const remaining = persisted.applied.length - steps.length;
                targetVersion = remaining === 0 ? null : persisted.applied[remaining - 1].version;
            }
            const result = {
                __proto__: null,
                driver: dialect,
                direction: normalized.direction,
                currentVersion,
                targetVersion,
                steps,
            };
            for (let i = 0; i < result.steps.length; i++) {
                if (result.steps[i].batches !== undefined) dbFreeze(result.steps[i].batches);
                dbFreeze(result.steps[i]);
            }
            dbFreeze(result.steps);
            return dbFreeze(result);
        } finally {
            await pinPromise(closeOwnedTarget(resolved));
        }
    }

    function copyAppliedRows(rows) {
        const out = [];
        for (let i = 0; i < rows.length; i++) {
            pushItem(out, {
                __proto__: null,
                version: rows[i].version,
                checksum: rows[i].checksum,
            });
        }
        return out;
    }

    // Whether the custom runner can run each migration atomically in
    // its own transaction: transactional dialects with a
    // transaction-capable provider. MySQL/MariaDB (DDL implicitly
    // commits) and transactionless providers always use the
    // dirty-marker protocol instead.
    function customUsesPerMigrationTx(resolved, dialect) {
        const transactionalDialect =
            dialect === "sqlite" || dialect === "postgres" || dialect === "mssql";
        return (
            transactionalDialect &&
            resolved.meta.hasTransaction === true &&
            typeof resolved.handle.transaction === "function"
        );
    }

    async function customUp(classified, migrations, opts) {
        const normalized = normalizeMigrationOptions("up", opts);
        const common = normalized.common;
        const resolved = await resolveCustomTarget(classified);
        let migrationLock = null;
        try {
            migrationLock = await pinPromise(
                acquireCustomMigrationLock(classified, resolved, common),
            );
        } catch (err) {
            try {
                await pinPromise(closeOwnedTarget(resolved));
            } catch {
                // Preserve the lock-acquire error.
            }
            throw err;
        }
        try {
            const dialect = resolved.meta.dialect;
            const prepared = await prepareCustomMigrations(migrations, dialect, common);
            const pool = poolExec(resolved);
            // Ledger tables are ensured (committed) before any migration
            // runs, so a dirty marker can always be persisted first.
            const persisted = await readPersistedLedger(pool, dialect, common, true);
            if (persisted !== null && persisted.dirty !== null) {
                throw new DbError(
                    "MIGRATION_DIRTY",
                    "migration ledger is dirty; inspect schema and run reconcile",
                );
            }
            if (persisted === null) {
                await rejectUntrackedObjects(pool, dialect, common);
            }
            throwIfDrift(validatePersistedDrift(prepared, persisted));
            const appliedLen = persisted === null ? 0 : persisted.applied.length;
            const targetLen = planUpTargetLength(prepared, persisted, normalized.step, normalized.to);
            const plans = [];
            for (let i = appliedLen; i < targetLen; i++) {
                pushItem(plans, prepared.migrations[i]);
            }
            if (persisted !== null && plans.length === 0) {
                const earlyResult = {
                    __proto__: null,
                    driver: dialect,
                    direction: "up",
                    applied: [],
                    currentVersion:
                        appliedLen === 0 ? null : prepared.migrations[appliedLen - 1].version,
                    appliedCount: appliedLen,
                };
                dbFreeze(earlyResult.applied);
                return dbFreeze(earlyResult);
            }
            const useTx = customUsesPerMigrationTx(resolved, dialect);
            const appliedRows = persisted === null ? [] : copyAppliedRows(persisted.applied);
            let barrier = persisted !== null ? persisted.barrier : null;
            const appliedNow = [];
            // Ledger state is recorded PER MIGRATION: transactional
            // providers run statements + history/meta in that
            // migration's own transaction; MySQL/MariaDB and
            // transactionless providers write a dirty marker before the
            // statements and clear it only after they succeed, so a
            // mid-migration failure stays visibly dirty for reconcile.
            for (let pi = 0; pi < plans.length; pi++) {
                // R4: renew/fence the DB lease before EACH step so a
                // lost lease aborts before this step mutates anything.
                await pinPromise(renewCustomMigrationLock(migrationLock));
                const def = plans[pi];
                const row = {
                    __proto__: null,
                    version: def.version,
                    checksum: def.checksum,
                };
                const nextApplied = copyAppliedRows(appliedRows);
                pushItem(nextApplied, row);
                const nextBarrier =
                    barrier !== null
                        ? barrier
                        : computeBarrier(prepared.migrations, nextApplied);
                if (useTx) {
                    // R5: pin the transaction promise like every other
                    // internal await in this module.
                    await pinPromise(resolved.handle.transaction(async (tx) => {
                        const exec = txExec(tx);
                        await executePreparedStatements(exec, def.upStatements);
                        // R5 post-step fence: re-verify lease ownership
                        // INSIDE this transaction, immediately before
                        // history/meta are written and before commit.
                        // A lease lost to a takeover during the step
                        // (`rowsAffected !== 1`) throws
                        // MIGRATION_LOCK_LOST here, so the transaction
                        // rolls back with no history/meta recorded.
                        await pinPromise(renewCustomMigrationLock(migrationLock, exec));
                        await insertHistoryRow(
                            exec,
                            dialect,
                            common,
                            row,
                            prepared.bindingFingerprint,
                            nextBarrier,
                        );
                        await writeLedgerMeta(
                            exec,
                            dialect,
                            common,
                            prepared.bindingFingerprint,
                            nextBarrier,
                            nextApplied,
                            null,
                        );
                    }));
                } else {
                    const dirtyMarker = {
                        __proto__: null,
                        version: def.version,
                        direction: "up",
                        stage: "started",
                        checksum: def.checksum,
                    };
                    await writeLedgerMeta(
                        pool,
                        dialect,
                        common,
                        prepared.bindingFingerprint,
                        barrier,
                        appliedRows,
                        dirtyMarker,
                    );
                    await executePreparedStatements(pool, def.upStatements);
                    // R5 post-step fence (transactionless): re-verify
                    // lease ownership immediately before recording
                    // clean history/meta. On loss this throws
                    // MIGRATION_LOCK_LOST, leaving the dirty marker
                    // in place and no clean history written.
                    await pinPromise(renewCustomMigrationLock(migrationLock, pool));
                    await insertHistoryRow(
                        pool,
                        dialect,
                        common,
                        row,
                        prepared.bindingFingerprint,
                        nextBarrier,
                    );
                    await writeLedgerMeta(
                        pool,
                        dialect,
                        common,
                        prepared.bindingFingerprint,
                        nextBarrier,
                        nextApplied,
                        null,
                    );
                }
                pushItem(appliedRows, row);
                barrier = nextBarrier;
                pushItem(appliedNow, {
                    __proto__: null,
                    version: def.version,
                    name: def.name,
                    checksum: def.checksum,
                });
            }
            if (persisted === null && plans.length === 0) {
                await pinPromise(renewCustomMigrationLock(migrationLock));
                await writeLedgerMeta(
                    pool,
                    dialect,
                    common,
                    prepared.bindingFingerprint,
                    barrier,
                    appliedRows,
                    null,
                );
            }
            const result = {
                __proto__: null,
                driver: dialect,
                direction: "up",
                applied: appliedNow,
                currentVersion: targetLen === 0 ? null : prepared.migrations[targetLen - 1].version,
                appliedCount: targetLen,
            };
            dbFreeze(result.applied);
            return dbFreeze(result);
        } finally {
            // R4: release failures must never leak the owned handle
            // (close runs in the inner finally) nor mask the primary
            // migration error (the DB release itself is best-effort
            // and the mutex/timer cleanup is unconditional).
            try {
                await pinPromise(releaseCustomMigrationLock(migrationLock));
            } finally {
                await pinPromise(closeOwnedTarget(resolved));
            }
        }
    }

    async function customDown(classified, migrations, opts) {
        const normalized = normalizeMigrationOptions("down", opts);
        const common = normalized.common;
        const resolved = await resolveCustomTarget(classified);
        let migrationLock = null;
        try {
            migrationLock = await pinPromise(
                acquireCustomMigrationLock(classified, resolved, common),
            );
        } catch (err) {
            try {
                await pinPromise(closeOwnedTarget(resolved));
            } catch {
                // Preserve the lock-acquire error.
            }
            throw err;
        }
        try {
            const dialect = resolved.meta.dialect;
            const prepared = await prepareCustomMigrations(migrations, dialect, common);
            const pool = poolExec(resolved);
            const persisted = await readPersistedLedger(pool, dialect, common, false);
            if (persisted === null) {
                throw new DbError("MIGRATION_UNREGISTERED", "migration module is not registered");
            }
            if (persisted.dirty !== null) {
                throw new DbError(
                    "MIGRATION_DIRTY",
                    "migration ledger is dirty; inspect schema and run reconcile",
                );
            }
            throwIfDrift(validatePersistedDrift(prepared, persisted));
            const count = planDownCount(prepared, persisted, normalized.step, normalized.to);
            const planned = plannedDownDefs(prepared, persisted, count);
            const useTx = customUsesPerMigrationTx(resolved, dialect);
            let appliedRows = copyAppliedRows(persisted.applied);
            const appliedNow = [];
            for (let pi = 0; pi < planned.length; pi++) {
                await pinPromise(renewCustomMigrationLock(migrationLock));
                const def = planned[pi];
                const nextApplied = [];
                for (let i = 0; i < appliedRows.length - 1; i++) {
                    pushItem(nextApplied, appliedRows[i]);
                }
                if (useTx) {
                    // R5: pin the transaction promise (see customUp).
                    await pinPromise(resolved.handle.transaction(async (tx) => {
                        const exec = txExec(tx);
                        await executePreparedStatements(exec, def.downStatements);
                        // R5 post-step fence: re-verify ownership in
                        // this transaction before deleting history /
                        // writing meta; on loss the tx rolls back.
                        await pinPromise(renewCustomMigrationLock(migrationLock, exec));
                        await deleteHistoryRow(exec, dialect, common, def.version);
                        await writeLedgerMeta(
                            exec,
                            dialect,
                            common,
                            prepared.bindingFingerprint,
                            persisted.barrier,
                            nextApplied,
                            null,
                        );
                    }));
                } else {
                    const dirtyMarker = {
                        __proto__: null,
                        version: def.version,
                        direction: "down",
                        stage: "started",
                        checksum: def.checksum,
                    };
                    await writeLedgerMeta(
                        pool,
                        dialect,
                        common,
                        prepared.bindingFingerprint,
                        persisted.barrier,
                        appliedRows,
                        dirtyMarker,
                    );
                    await executePreparedStatements(pool, def.downStatements);
                    // R5 post-step fence (transactionless, see
                    // customUp): on loss the dirty marker stays and
                    // no clean history deletion/meta is recorded.
                    await pinPromise(renewCustomMigrationLock(migrationLock, pool));
                    await deleteHistoryRow(pool, dialect, common, def.version);
                    await writeLedgerMeta(
                        pool,
                        dialect,
                        common,
                        prepared.bindingFingerprint,
                        persisted.barrier,
                        nextApplied,
                        null,
                    );
                }
                appliedRows = nextApplied;
                pushItem(appliedNow, {
                    __proto__: null,
                    version: def.version,
                    name: def.name,
                    checksum: def.checksum,
                });
            }
            const result = {
                __proto__: null,
                driver: dialect,
                direction: "down",
                applied: appliedNow,
                currentVersion:
                    appliedRows.length === 0
                        ? null
                        : appliedRows[appliedRows.length - 1].version,
                appliedCount: appliedRows.length,
            };
            dbFreeze(result.applied);
            return dbFreeze(result);
        } finally {
            // R4: release failures must never leak the owned handle
            // (close runs in the inner finally) nor mask the primary
            // migration error (the DB release itself is best-effort
            // and the mutex/timer cleanup is unconditional).
            try {
                await pinPromise(releaseCustomMigrationLock(migrationLock));
            } finally {
                await pinPromise(closeOwnedTarget(resolved));
            }
        }
    }

    async function customVerify(migrations, classified, opts) {
        const normalized = normalizeMigrationOptions("verify", opts);
        const common = normalized.common;
        const resolved = await resolveCustomTarget(classified);
        try {
            const dialect = resolved.meta.dialect;
            const prepared = await prepareCustomMigrations(migrations, dialect, common);
            const persisted = await readPersistedLedger(poolExec(resolved), dialect, common, false);
            if (persisted !== null && persisted.dirty !== null) {
                throw new DbError(
                    "MIGRATION_DIRTY",
                    "migration ledger is dirty; inspect schema and run reconcile",
                );
            }
            throwIfDrift(validatePersistedDrift(prepared, persisted));
            const appliedCount = persisted === null ? 0 : persisted.applied.length;
            return dbFreeze({
                __proto__: null,
                valid: true,
                driver: dialect,
                localCount: prepared.migrations.length,
                appliedCount,
                pendingCount: prepared.migrations.length - appliedCount,
                bindingFingerprint: prepared.bindingFingerprint,
            });
        } finally {
            await pinPromise(closeOwnedTarget(resolved));
        }
    }

    async function customReconcile(classified, opts) {
        const normalized = normalizeMigrationOptions("reconcile", opts);
        const common = normalized.common;
        const resolved = await resolveCustomTarget(classified);
        let migrationLock = null;
        try {
            migrationLock = await pinPromise(
                acquireCustomMigrationLock(classified, resolved, common),
            );
        } catch (err) {
            try {
                await pinPromise(closeOwnedTarget(resolved));
            } catch {
                // Preserve the lock-acquire error.
            }
            throw err;
        }
        try {
            const dialect = resolved.meta.dialect;
            const prepared = await prepareCustomMigrations(normalized.migrations, dialect, common);
            await pinPromise(renewCustomMigrationLock(migrationLock));
            await withCustomTx(resolved, async (exec) => {
                const persisted = await readPersistedLedger(exec, dialect, common, false);
                if (persisted === null || persisted.dirty === null) {
                    throw new DbError(
                        "MIGRATION_NOT_DIRTY",
                        "migration ledger is not dirty",
                    );
                }
                throwIfDrift(validatePersistedDrift(prepared, persisted));
                const dirty = persisted.dirty;
                const defs = prepared.migrations;
                let dirtyIndex = -1;
                for (let i = 0; i < defs.length; i++) {
                    if (defs[i].version === dirty.version) dirtyIndex = i;
                }
                if (dirtyIndex < 0) {
                    throw ledgerDriftError("database ledger contains an unknown applied migration");
                }
                let alreadyApplied = false;
                for (let i = 0; i < persisted.applied.length; i++) {
                    if (persisted.applied[i].version === dirty.version) alreadyApplied = true;
                }
                // R5 fence: `exec` is the tx executor on transactional
                // providers and the pool executor otherwise; re-verify
                // ownership immediately before any history/meta write
                // below, so a lost lease aborts (rolling back the tx
                // where there is one) instead of recording a clean
                // reconciled ledger.
                await pinPromise(renewCustomMigrationLock(migrationLock, exec));
                let appliedRows;
                if (normalized.outcome === "applied") {
                    if (!alreadyApplied) {
                        const def = defs[dirtyIndex];
                        const withDirty = copyAppliedRows(persisted.applied);
                        pushItem(withDirty, {
                            __proto__: null,
                            version: def.version,
                            checksum: def.checksum,
                        });
                        const barrier = computeBarrier(defs, withDirty);
                        await insertHistoryRow(exec, dialect, common, def, prepared.bindingFingerprint, barrier);
                    }
                    appliedRows = [];
                    for (let i = 0; i <= dirtyIndex; i++) {
                        pushItem(appliedRows, {
                            __proto__: null,
                            version: defs[i].version,
                            checksum: defs[i].checksum,
                        });
                    }
                } else {
                    if (alreadyApplied) {
                        await deleteHistoryRow(exec, dialect, common, dirty.version);
                    }
                    appliedRows = [];
                    for (let i = 0; i < persisted.applied.length; i++) {
                        if (persisted.applied[i].version !== dirty.version) {
                            pushItem(appliedRows, persisted.applied[i]);
                        }
                    }
                }
                const barrier = computeBarrier(defs, appliedRows) ?? persisted.barrier;
                await writeLedgerMeta(
                    exec,
                    dialect,
                    common,
                    prepared.bindingFingerprint,
                    barrier,
                    appliedRows,
                    null,
                );
            });
        } finally {
            // R4: release failures must never leak the owned handle
            // (close runs in the inner finally) nor mask the primary
            // migration error (the DB release itself is best-effort
            // and the mutex/timer cleanup is unconditional).
            try {
                await pinPromise(releaseCustomMigrationLock(migrationLock));
            } finally {
                await pinPromise(closeOwnedTarget(resolved));
            }
        }
    }

    async function customFlatten(classified, manifest) {
        const normalized = normalizeMigrationOptions("flatten", manifest);
        const common = normalized.common;
        const resolved = await resolveCustomTarget(classified);
        let migrationLock = null;
        try {
            migrationLock = await pinPromise(
                acquireCustomMigrationLock(classified, resolved, common),
            );
        } catch (err) {
            try {
                await pinPromise(closeOwnedTarget(resolved));
            } catch {
                // Preserve the lock-acquire error.
            }
            throw err;
        }
        try {
            const dialect = resolved.meta.dialect;
            if (dialect !== "sqlite" && dialect !== "postgres") {
                throw new DbError(
                    "UNSUPPORTED",
                    "flatten is only supported on SQLite and PostgreSQL",
                );
            }
            let baselineItem;
            if (typeof normalized.baseline === "string") {
                const preparedBaseline = await prepareCustomBaseline(normalized.baseline, dialect, common);
                if (preparedBaseline.migrations.length !== 1) {
                    throw new DbError("CONFIG", "flatten baseline must be a single migration");
                }
                baselineItem = preparedBaseline.migrations[0];
            } else if (isPlainMigrateObject(normalized.baseline)) {
                const preparedBaseline = await prepareCustomMigrations(
                    [normalized.baseline],
                    dialect,
                    common,
                );
                if (preparedBaseline.migrations.length !== 1) {
                    throw new DbError("CONFIG", "flatten baseline must be a single migration");
                }
                baselineItem = copyWithOverrides(preparedBaseline.migrations[0], {
                    __proto__: null,
                    baseline: true,
                    downSql: null,
                });
            } else {
                throw new DbError(
                    "INVALID_PARAM",
                    "flatten baseline must be a migration file path or loaded migration",
                );
            }
            const legacyCommon = copyWithOverrides(common, {
                __proto__: null,
                baselineVersion: undefined,
            });
            const legacyPrepared = await prepareCustomMigrations(normalized.legacy, dialect, legacyCommon);
            const legacyDefs = [];
            for (let i = 0; i < legacyPrepared.migrations.length; i++) {
                const def = legacyPrepared.migrations[i];
                const keep =
                    normalized.legacyMaxVersion !== undefined
                        ? def.version <= normalized.legacyMaxVersion
                        : def.version < baselineItem.version;
                if (keep) pushItem(legacyDefs, def);
            }
            await pinPromise(renewCustomMigrationLock(migrationLock));
            await withCustomTx(resolved, async (exec) => {
                const persisted = await readPersistedLedger(exec, dialect, common, false);
                if (persisted === null) {
                    throw new DbError("MIGRATION_INVALID", "migration core validation failed");
                }
                if (persisted.dirty !== null) {
                    throw new DbError(
                        "MIGRATION_DIRTY",
                        "migration ledger is dirty; inspect schema and run reconcile",
                    );
                }
                let exact =
                    persisted.bindingFingerprint === legacyPrepared.bindingFingerprint &&
                    persisted.applied.length === legacyDefs.length;
                if (exact) {
                    for (let i = 0; i < legacyDefs.length; i++) {
                        if (
                            persisted.applied[i].version !== legacyDefs[i].version ||
                            persisted.applied[i].checksum !== legacyDefs[i].checksum
                        ) {
                            exact = false;
                            break;
                        }
                    }
                }
                if (!exact) {
                    throw ledgerDriftError(
                        "persisted ledger does not match exact legacy flatten history",
                    );
                }
                // R5 fence: re-verify ownership (tx or pool `exec`)
                // immediately before deleting/replacing history and
                // writing meta; on loss nothing below is recorded.
                await pinPromise(renewCustomMigrationLock(migrationLock, exec));
                const names = ledgerNames(dialect, common);
                const histTable = qualifiedLedgerTable(dialect, names, names.table);
                await exec.execute(
                    `DELETE FROM ${histTable} WHERE ${quoteIdent(dialect, "module")}=${ledgerPlaceholder(dialect, 0)}`,
                    [common.module],
                );
                const baselineRow = {
                    __proto__: null,
                    version: baselineItem.version,
                    checksum: baselineItem.checksum,
                };
                await insertHistoryRow(
                    exec,
                    dialect,
                    common,
                    baselineRow,
                    legacyPrepared.bindingFingerprint,
                    baselineRow,
                );
                await writeLedgerMeta(
                    exec,
                    dialect,
                    common,
                    legacyPrepared.bindingFingerprint,
                    baselineRow,
                    [baselineRow],
                    null,
                );
            });
        } finally {
            // R4: release failures must never leak the owned handle
            // (close runs in the inner finally) nor mask the primary
            // migration error (the DB release itself is best-effort
            // and the mutex/timer cleanup is unconditional).
            try {
                await pinPromise(releaseCustomMigrationLock(migrationLock));
            } finally {
                await pinPromise(closeOwnedTarget(resolved));
            }
        }
    }

    function freezeLoaded(items) {
        for (let i = 0; i < items.length; i++) {
            dbFreeze(items[i]);
        }
        return dbFreeze(items);
    }

    async function loadMigrations(dir, opts) {
        const items = unwrap(await pinPromise(callNativeOp(opLoad, [dir, opts])));
        return freezeLoaded(items);
    }

    async function status(target, migrations, opts) {
        const classified = classifyTarget(target);
        if (classified.type !== "native") {
            return await customStatus(classified, migrations, opts);
        }
        const encoded = encodeTarget(target);
        const st = unwrap(
            await pinPromise(callNativeOp(opStatus, [encoded, migrations, opts])),
        );
        dbFreeze(st.applied);
        dbFreeze(st.pending);
        if (st.drift !== null) dbFreeze(st.drift);
        if (st.dirty !== null) dbFreeze(st.dirty);
        return dbFreeze(st);
    }

    async function plan(target, migrations, opts) {
        const classified = classifyTarget(target);
        if (classified.type !== "native") {
            return await customPlan(classified, migrations, opts);
        }
        const encoded = encodeTarget(target);
        const p = unwrap(
            await pinPromise(callNativeOp(opPlan, [encoded, migrations, opts])),
        );
        for (let i = 0; i < p.steps.length; i++) {
            if (p.steps[i].batches !== undefined) {
                dbFreeze(p.steps[i].batches);
            }
            dbFreeze(p.steps[i]);
        }
        dbFreeze(p.steps);
        return dbFreeze(p);
    }

    async function up(target, migrations, opts) {
        const classified = classifyTarget(target);
        if (classified.type !== "native") {
            return await customUp(classified, migrations, opts);
        }
        const encoded = encodeTarget(target);
        const res = unwrap(
            await pinPromise(callNativeOp(opUp, [encoded, migrations, opts])),
        );
        dbFreeze(res.applied);
        return dbFreeze(res);
    }

    async function down(target, migrations, opts) {
        const classified = classifyTarget(target);
        if (classified.type !== "native") {
            return await customDown(classified, migrations, opts);
        }
        const encoded = encodeTarget(target);
        const res = unwrap(
            await pinPromise(callNativeOp(opDown, [encoded, migrations, opts])),
        );
        dbFreeze(res.applied);
        return dbFreeze(res);
    }

    async function verify(migrations, target, opts) {
        if (target !== undefined && target !== null) {
            const classified = classifyTarget(target);
            if (classified.type !== "native") {
                return await customVerify(migrations, classified, opts);
            }
        }
        const encoded = target === undefined || target === null ? null : encodeTarget(target);
        const res = unwrap(
            await pinPromise(callNativeOp(opVerify, [migrations, encoded, opts])),
        );
        return dbFreeze(res);
    }

    async function reconcile(target, opts) {
        const classified = classifyTarget(target);
        if (classified.type !== "native") {
            await customReconcile(classified, opts);
            return;
        }
        const encoded = encodeTarget(target);
        const outcome = await pinPromise(callNativeOp(opReconcile, [encoded, opts]));
        if (!outcome.ok) {
            throw migrateError(outcome);
        }
    }

    async function flatten(target, manifest) {
        const classified = classifyTarget(target);
        if (classified.type !== "native") {
            await customFlatten(classified, manifest);
            return;
        }
        const encoded = encodeTarget(target);
        const outcome = await pinPromise(callNativeOp(opFlatten, [encoded, manifest]));
        if (!outcome.ok) {
            throw migrateError(outcome);
        }
    }

    return dbFreeze({
        DbError,
        loadMigrations,
        status,
        plan,
        up,
        down,
        verify,
        reconcile,
        flatten,
    });
}
