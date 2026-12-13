import test from "vael:test";
import { equals, ok, strictEquals } from "vael:assert";

import sqliteDefault, {
    Database,
    DatabaseSync,
    SQLTagStore,
    Session,
    Statement,
    StatementSync,
    backup,
    constants,
} from "node:sqlite";

const ENGINE = globalThis.Vael.engine;
const bytesOf = (value) => Array.from(value);
const throwsMatch = (fn, predicate) => {
    let error;
    try {
        fn();
    } catch (caught) {
        error = caught;
    }
    ok(error !== undefined, "expected the function to throw");
    ok(predicate(error), `unexpected error: ${error && error.message}`);
    return error;
};

test("node:sqlite exports, aliases, and all 45 constants", () => {
    strictEquals(Database, DatabaseSync);
    strictEquals(Statement, StatementSync);
    strictEquals(typeof Session, "function");
    strictEquals(typeof SQLTagStore, "function");
    strictEquals(typeof backup, "function");
    strictEquals(sqliteDefault.DatabaseSync, DatabaseSync);
    strictEquals(sqliteDefault.Database, DatabaseSync);
    strictEquals(sqliteDefault.StatementSync, StatementSync);
    strictEquals(sqliteDefault.Statement, StatementSync);
    strictEquals(sqliteDefault.Session, Session);
    strictEquals(sqliteDefault.SQLTagStore, SQLTagStore);
    strictEquals(sqliteDefault.backup, backup);
    strictEquals(sqliteDefault.constants, constants);
    equals(Object.keys(constants).sort(), [
        "SQLITE_ALTER_TABLE", "SQLITE_ANALYZE", "SQLITE_ATTACH", "SQLITE_CHANGESET_ABORT",
        "SQLITE_CHANGESET_CONFLICT", "SQLITE_CHANGESET_CONSTRAINT", "SQLITE_CHANGESET_DATA",
        "SQLITE_CHANGESET_FOREIGN_KEY", "SQLITE_CHANGESET_NOTFOUND", "SQLITE_CHANGESET_OMIT",
        "SQLITE_CHANGESET_REPLACE", "SQLITE_COPY", "SQLITE_CREATE_INDEX", "SQLITE_CREATE_TABLE",
        "SQLITE_CREATE_TEMP_INDEX", "SQLITE_CREATE_TEMP_TABLE", "SQLITE_CREATE_TEMP_TRIGGER",
        "SQLITE_CREATE_TEMP_VIEW", "SQLITE_CREATE_TRIGGER", "SQLITE_CREATE_VIEW",
        "SQLITE_CREATE_VTABLE", "SQLITE_DELETE", "SQLITE_DENY", "SQLITE_DETACH",
        "SQLITE_DROP_INDEX", "SQLITE_DROP_TABLE", "SQLITE_DROP_TEMP_INDEX",
        "SQLITE_DROP_TEMP_TABLE", "SQLITE_DROP_TEMP_TRIGGER", "SQLITE_DROP_TEMP_VIEW",
        "SQLITE_DROP_TRIGGER", "SQLITE_DROP_VIEW", "SQLITE_DROP_VTABLE", "SQLITE_FUNCTION",
        "SQLITE_IGNORE", "SQLITE_INSERT", "SQLITE_OK", "SQLITE_PRAGMA", "SQLITE_READ",
        "SQLITE_RECURSIVE", "SQLITE_REINDEX", "SQLITE_SAVEPOINT", "SQLITE_SELECT",
        "SQLITE_TRANSACTION", "SQLITE_UPDATE",
    ]);
    strictEquals(Object.keys(constants).length, 45);
    strictEquals(constants.SQLITE_OK, 0);
    strictEquals(constants.SQLITE_DENY, 1);
    strictEquals(constants.SQLITE_IGNORE, 2);
    strictEquals(constants.SQLITE_ATTACH, 24);
    strictEquals(constants.SQLITE_RECURSIVE, 33);
});

test("DatabaseSync lifecycle, prepare, bindings, rows, and arrays", () => {
    const db = new DatabaseSync(":memory:");
    strictEquals(db.isOpen, true);
    strictEquals(db.isTransaction, false);
    strictEquals(db.location(), null);
    strictEquals(db.location("main"), null);
    strictEquals(db.location("temp"), null);
    db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, data BLOB, active INTEGER)");
    strictEquals(db.isTransaction, false);
    db.exec("BEGIN");
    strictEquals(db.isTransaction, true);
    db.exec("COMMIT");
    strictEquals(db.isTransaction, false);

    const insert = db.prepare("INSERT INTO items (name, data, active) VALUES (?, ?, ?)");
    let result = insert.run("first", new Uint8Array([1, 2, 3]), true);
    strictEquals(result.changes, 1);
    strictEquals(result.lastInsertRowid, 1);
    result = insert.run(undefined, null, false);
    strictEquals(result.changes, 1);
    strictEquals(result.lastInsertRowid, 2);

    const select = db.prepare("SELECT id, name, data, active FROM items WHERE id = :id");
    let row = select.get({ id: 1 });
    strictEquals(row.id, 1);
    strictEquals(row.name, "first");
    equals(bytesOf(row.data), [1, 2, 3]);
    strictEquals(row.active, 1);
    row = select.get({ ":id": 2 });
    strictEquals(row.name, null);
    strictEquals(row.data, null);
    strictEquals(row.active, 0);
    strictEquals(select.get({ id: 999 }), undefined);

    select.setAllowBareNamedParameters(false);
    strictEquals(select.get({ ":id": 1 }).id, 1);
    throwsMatch(() => select.get({ id: 1 }), (error) => error.code === "ERR_INVALID_STATE");
    select.setAllowBareNamedParameters(true);

    select.setAllowUnknownNamedParameters(true);
    strictEquals(select.get({ id: 1, ignored: "yes" }).id, 1);
    select.setAllowUnknownNamedParameters(false);
    throwsMatch(() => select.get({ id: 1, ignored: "yes" }), (error) => error.code === "ERR_INVALID_STATE");

    select.setReturnArrays(true);
    const arrayRow = select.get({ id: 1 });
    strictEquals(Array.isArray(arrayRow), true);
    strictEquals(arrayRow[0], 1);
    strictEquals(arrayRow[1], "first");
    equals(bytesOf(arrayRow[2]), [1, 2, 3]);
    select.setReturnArrays(false);

    const rows = db.prepare("SELECT id FROM items ORDER BY id").all();
    strictEquals(rows.length, 2);
    equals([...db.prepare("SELECT id FROM items ORDER BY id").iterate()].map((item) => item.id), [1, 2]);
});

test("parameter binding covers undefined, booleans, BigInt, and every binary view", () => {
    const db = new DatabaseSync(":memory:");
    const bind = db.prepare("SELECT typeof(?) AS type, length(?) AS length");
    strictEquals(bind.get(undefined, undefined).type, "null");
    strictEquals(bind.get(null, null).type, "null");
    strictEquals(bind.get(true, true).type, "integer");
    strictEquals(bind.get(1n, 1n).type, "integer");
    strictEquals(bind.get(1.5, 1.5).type, "real");
    strictEquals(bind.get("text", "text").type, "text");
    strictEquals(bind.get(new Uint8Array([1, 2]), new Uint8Array([1, 2])).type, "blob");
    strictEquals(bind.get(new Uint8Array([1, 2]), new Uint8Array([1, 2])).length, 2);
    strictEquals(bind.get(new Int32Array([1, 2]), new Int32Array([1, 2])).length, 8);
    strictEquals(bind.get(new DataView(new Uint8Array([1, 2, 3]).buffer), new DataView(new Uint8Array([1, 2, 3]).buffer)).length, 3);
    strictEquals(bind.get(new Uint8Array([1, 2, 3]).buffer, new Uint8Array([1, 2, 3]).buffer).type, "blob");
    strictEquals(bind.get(Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER).type, "integer");
    throwsMatch(() => bind.get(1n << 70n, 1n), (error) => error.code === "ERR_OUT_OF_RANGE");
    throwsMatch(() => bind.get(new Date(), new Date()), (error) => error.code === "ERR_INVALID_ARG_TYPE");

    const big = db.prepare("SELECT 9007199254740993 AS value");
    throwsMatch(() => big.get(), (error) => error.code === "ERR_OUT_OF_RANGE");
    big.setReadBigInts(true);
    strictEquals(big.get().value, 9007199254740993n);
    const run = db.prepare("SELECT 1 AS value");
    run.setReadBigInts(true);
    strictEquals(typeof db.prepare("SELECT changes() AS value").get().value, "number");
});

test("StatementSync metadata, stats, finalization, and limits", () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)");
    db.exec("INSERT INTO items (name) VALUES ('a'), ('b')");
    const statement = db.prepare("SELECT id, name FROM items WHERE id = ?");
    strictEquals(statement.sourceSQL, "SELECT id, name FROM items WHERE id = ?");
    ok(typeof statement.expandedSQL === "string");
    const columns = statement.columns();
    strictEquals(columns.length, 2);
    strictEquals(columns[0].name, "id");
    strictEquals(columns[0].database, "main");
    strictEquals(columns[0].table, "items");
    strictEquals(columns[0].type, "INTEGER");
    strictEquals(Object.getPrototypeOf(columns[0]), null);
    for (const counter of [
        "fullscanStep", "sort", "autoindex", "vmStep", "reprepare", "run",
        "filterMiss", "filterHit", "memused",
    ]) {
        ok(typeof statement.stat(counter) === "number", counter);
    }
    throwsMatch(() => statement.stat("not-a-counter"), (error) => error.code === "ERR_INVALID_ARG_VALUE");
    throwsMatch(() => statement.stat(1), (error) => error.code === "ERR_INVALID_ARG_TYPE");
    statement.resetStats();
    strictEquals(statement.stat("run"), 0);
    statement.close();
    throwsMatch(() => statement.close(), (error) => error.code === "ERR_INVALID_STATE");
    throwsMatch(() => statement.get(1), (error) => error.message === "statement has been finalized");

    const multi = db.prepare("SELECT 1 AS first; SELECT 2 AS second");
    strictEquals(multi.get().first, 1);
    multi.close();

    strictEquals(typeof db.limits.length, "number");
    const expected = [
        "length", "sqlLength", "column", "exprDepth", "compoundSelect", "vdbeOp",
        "functionArg", "attach", "likePatternLength", "variableNumber", "triggerDepth",
    ];
    equals(Object.keys(db.limits), expected);
    strictEquals(db.limits.attach, 1);
    db.limits.column = 64;
    strictEquals(db.limits.column, 64);
    db.limits.column = 99999;
    ok(db.limits.column <= 2000);
    db.limits.column = Infinity;
    strictEquals(db.limits.column, 2000);
    throwsMatch(() => { db.limits.column = null; }, (error) => error.code === "ERR_INVALID_ARG_TYPE");
    throwsMatch(() => { db.limits.column = -1; }, (error) => error.code === "ERR_INVALID_ARG_TYPE");
    db.enableDefensive(true);
    db.enableDefensive(false);
    throwsMatch(() => db.enableDefensive(1), (error) => error.code === "ERR_INVALID_ARG_TYPE");
});

test("user functions and aggregates", () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE numbers (value INTEGER)");
    db.exec("INSERT INTO numbers VALUES (1), (2), (3)");
    db.function("add_one", { deterministic: true, directOnly: true }, (value) => value + 1);
    strictEquals(db.prepare("SELECT add_one(41) AS value").get().value, 42);
    db.function("argument_count", { varargs: true }, (...args) => args.length);
    strictEquals(db.prepare("SELECT argument_count(1, 2, 3) AS value").get().value, 3);
    db.function("echo_blob", (value) => value);
    equals(bytesOf(db.prepare("SELECT echo_blob(?) AS value").get(new Uint8Array([4, 5])).value), [4, 5]);
    db.function("identity_big", { useBigIntArguments: true }, (value) => {
        strictEquals(typeof value, "bigint");
        return value;
    });
    const bigStmt = db.prepare("SELECT identity_big(9007199254740993) AS value");
    bigStmt.setReadBigInts(true);
    strictEquals(bigStmt.get().value, 9007199254740993n);
    db.function("explode", () => { throw new Error("callback boom"); });
    throwsMatch(() => db.prepare("SELECT explode()").get(), (error) => error.message === "callback boom");

    db.aggregate("total", {
        start: 0,
        step: (accumulator, value) => accumulator + value,
        result: (accumulator) => accumulator,
    });
    strictEquals(db.prepare("SELECT total(value) AS value FROM numbers").get().value, 6);
    db.aggregate("total_from_function", {
        start: () => 10,
        step: (accumulator, value) => accumulator + value,
    });
    strictEquals(db.prepare("SELECT total_from_function(value) AS value FROM numbers").get().value, 16);
    db.aggregate("running", {
        start: 0,
        step: (accumulator, value) => accumulator + value,
        inverse: (accumulator, value) => accumulator - value,
        result: (accumulator) => accumulator,
    });
    equals(
        db.prepare("SELECT running(value) OVER (ORDER BY value ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) AS value FROM numbers").all().map((row) => row.value),
        [1, 3, 5],
    );
});

test("the sandbox authorizer can only narrow policy", () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE items (name TEXT)");
    db.exec("INSERT INTO items VALUES ('a')");
    db.setAuthorizer((action) => action === constants.SQLITE_READ ? constants.SQLITE_DENY : constants.SQLITE_OK);
    throwsMatch(() => db.prepare("SELECT name FROM items").get(), (error) => error.code === "ERR_SQLITE_ERROR");
    db.setAuthorizer(() => constants.SQLITE_OK);
    throwsMatch(() => db.exec("ATTACH DATABASE ':memory:' AS attached"), (error) => error.message.includes("not authorized"));
    throwsMatch(() => db.exec("DETACH DATABASE main"), (error) => error.message.includes("not authorized"));
    throwsMatch(() => db.prepare("SELECT load_extension('nope')").get(), (error) => error.message.includes("not authorized"));
    throwsMatch(() => db.exec("PRAGMA writable_schema = 1"), (error) => error.message.includes("not authorized"));
    db.exec("PRAGMA user_version = 7");
    strictEquals(db.prepare("PRAGMA user_version").get().user_version, 7);
    db.setAuthorizer((action) => {
        if (action === constants.SQLITE_FUNCTION) return constants.SQLITE_IGNORE;
        return constants.SQLITE_OK;
    });
    db.setAuthorizer(null);
    strictEquals(db.prepare("SELECT 1 AS value").get().value, 1);
    throwsMatch(() => db.setAuthorizer(1), (error) => error.code === "ERR_INVALID_ARG_TYPE");
});

test("extension loading and sessions fail closed", () => {
    const db = new DatabaseSync(":memory:");
    throwsMatch(() => db.enableLoadExtension(true), (error) => error.code === "ERR_INVALID_STATE");
    throwsMatch(() => db.enableLoadExtension(false), (error) => error.code === "ERR_INVALID_STATE");
    throwsMatch(() => db.loadExtension("/tmp/nope"), (error) => error.code === "ERR_INVALID_STATE");
    throwsMatch(() => db.createSession(), (error) => error.code === "ERR_NOT_IMPLEMENTED");
    throwsMatch(() => db.applyChangeset(), (error) => error.code === "ERR_NOT_IMPLEMENTED");
    throwsMatch(() => new Session(), (error) => error.code === "ERR_ILLEGAL_CONSTRUCTOR");
    const session = Object.create(Session.prototype);
    throwsMatch(() => session.changeset(), (error) => error.code === "ERR_NOT_IMPLEMENTED");
    throwsMatch(() => session.patchset(), (error) => error.code === "ERR_NOT_IMPLEMENTED");
    throwsMatch(() => session.close(), (error) => error.code === "ERR_NOT_IMPLEMENTED");
});

test("serialize, deserialize, and online backup", async () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)");
    db.exec("INSERT INTO items (name) VALUES ('a'), ('b')");
    const image = db.serialize();
    ok(image instanceof Uint8Array);
    strictEquals(image.byteLength > 0, true);
    const restored = new DatabaseSync(":memory:");
    restored.deserialize(image, { db: "main" });
    strictEquals(restored.prepare("SELECT count(*) AS value FROM items").get().value, 2);
    throwsMatch(() => restored.deserialize(new Uint8Array([1, 2, 3]), { db: "main" }), (error) => error.message.includes("not a database"));
    throwsMatch(() => restored.deserialize(new Uint8Array([1, 2, 3]), {}), (error) => error.message.includes("not a database"));
    const progress = [];
    const pages = await backup(db, ":memory:", {
        rate: 50,
        progress: (state) => {
            strictEquals(typeof state.totalPages, "number");
            strictEquals(typeof state.remainingPages, "number");
            progress.push(state);
        },
    });
    strictEquals(typeof pages, "number");
    strictEquals(pages >= 1, true);
    strictEquals(progress.length >= 1, true);
    let sourceError;
    try {
        await backup({}, ":memory:");
    } catch (error) {
        sourceError = error;
    }
    strictEquals(sourceError.code, "ERR_INVALID_ARG_TYPE");
    let rateError;
    try {
        await backup(db, ":memory:", { rate: 0 });
    } catch (error) {
        rateError = error;
    }
    strictEquals(rateError.code, "ERR_OUT_OF_RANGE");
    let pathError;
    try {
        await backup(db, "file:memory");
    } catch (error) {
        pathError = error;
    }
    strictEquals(pathError.code, "ERR_INVALID_ARG_TYPE");
});

test("SQLTagStore bounds its LRU cache and validates template tags", () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE items (value INTEGER)");
    db.exec("INSERT INTO items VALUES (1), (2), (3)");
    const store = db.createTagStore(2);
    strictEquals(store.capacity, 2);
    strictEquals(store.size, 0);
    strictEquals(store.db, db);
    strictEquals(store.get`SELECT count(*) AS value FROM items`.value, 3);
    strictEquals(store.run`INSERT INTO items VALUES (4)`.changes, 1);
    equals(store.all`SELECT value FROM items WHERE value > 2 ORDER BY value`.map((row) => row.value), [3, 4]);
    equals([...store.iterate`SELECT value FROM items ORDER BY value LIMIT 2`].map((row) => row.value), [1, 2]);
    const value = 2;
    strictEquals(store.get`SELECT count(*) AS value FROM items WHERE value > ${value}`.value, 2);
    strictEquals(store.size, 2);
    store.get`SELECT 10 AS value`;
    strictEquals(store.size, 2);
    store.clear();
    strictEquals(store.size, 0);
    throwsMatch(() => store.get("SELECT 1"), (error) => error.code === "ERR_INVALID_ARG_TYPE");
    throwsMatch(() => db.createTagStore(0), (error) => error.code === "ERR_OUT_OF_RANGE");
    throwsMatch(() => new SQLTagStore(db, 2), (error) => error.code === "ERR_INVALID_ARG_TYPE");
    ok(`engine=${ENGINE}`);
});
