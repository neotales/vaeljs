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
    const opStatus = ops.op_vael_db_migrate_status;
    const opPlan = ops.op_vael_db_migrate_plan;
    const opUp = ops.op_vael_db_migrate_up;
    const opDown = ops.op_vael_db_migrate_down;
    const opVerify = ops.op_vael_db_migrate_verify;
    const opReconcile = ops.op_vael_db_migrate_reconcile;
    const opFlatten = ops.op_vael_db_migrate_flatten;

    const DbError = host.DbError;
    const getHandle = host.getHandle;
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
            : (op, args) => Reflect.apply(op, undefined, args);
    const pinPromise =
        typeof host.pinPromise === "function" ? host.pinPromise : (p) => p;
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
        const encoded = encodeTarget(target);
        const res = unwrap(
            await pinPromise(callNativeOp(opUp, [encoded, migrations, opts])),
        );
        dbFreeze(res.applied);
        return dbFreeze(res);
    }

    async function down(target, migrations, opts) {
        const encoded = encodeTarget(target);
        const res = unwrap(
            await pinPromise(callNativeOp(opDown, [encoded, migrations, opts])),
        );
        dbFreeze(res.applied);
        return dbFreeze(res);
    }

    async function verify(migrations, target, opts) {
        const encoded = target === undefined || target === null ? null : encodeTarget(target);
        const res = unwrap(
            await pinPromise(callNativeOp(opVerify, [migrations, encoded, opts])),
        );
        return dbFreeze(res);
    }

    async function reconcile(target, opts) {
        const encoded = encodeTarget(target);
        const outcome = await pinPromise(callNativeOp(opReconcile, [encoded, opts]));
        if (!outcome.ok) {
            throw migrateError(outcome);
        }
    }

    async function flatten(target, manifest) {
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
