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
    const dbFreeze = typeof host.objectFreeze === "function" ? host.objectFreeze : Object.freeze;
    const dbIsArray = Array.isArray;

    function unwrap(outcome) {
        if (outcome.ok) {
            return outcome.value;
        }
        throw new DbError(outcome.code, outcome.message, outcome.databaseKind);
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
                return { __proto__: null, kind: "handle", id: meta.id };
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
        const items = unwrap(await opLoad(dir, opts));
        return freezeLoaded(items);
    }

    async function status(target, migrations, opts) {
        const encoded = encodeTarget(target);
        const st = unwrap(await opStatus(encoded, migrations, opts));
        dbFreeze(st.applied);
        dbFreeze(st.pending);
        if (st.drift !== null) dbFreeze(st.drift);
        if (st.dirty !== null) dbFreeze(st.dirty);
        return dbFreeze(st);
    }

    async function plan(target, migrations, opts) {
        const encoded = encodeTarget(target);
        const p = unwrap(await opPlan(encoded, migrations, opts));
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
        const res = unwrap(await opUp(encoded, migrations, opts));
        dbFreeze(res.applied);
        return dbFreeze(res);
    }

    async function down(target, migrations, opts) {
        const encoded = encodeTarget(target);
        const res = unwrap(await opDown(encoded, migrations, opts));
        dbFreeze(res.applied);
        return dbFreeze(res);
    }

    async function verify(migrations, target, opts) {
        const encoded = target === undefined || target === null ? null : encodeTarget(target);
        const res = unwrap(await opVerify(migrations, encoded, opts));
        return dbFreeze(res);
    }

    async function reconcile(target, opts) {
        const encoded = encodeTarget(target);
        const outcome = await opReconcile(encoded, opts);
        if (!outcome.ok) {
            throw new DbError(outcome.code, outcome.message, outcome.databaseKind);
        }
    }

    async function flatten(target, manifest) {
        const encoded = encodeTarget(target);
        const outcome = await opFlatten(encoded, manifest);
        if (!outcome.ok) {
            throw new DbError(outcome.code, outcome.message, outcome.databaseKind);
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
