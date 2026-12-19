import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { DatabaseSync, StatementSync, backup, constants } from "node:sqlite";
import process from "node:process";
import { builtinModules, isBuiltin } from "node:module";

assert.ok(isBuiltin("node:sqlite"));
assert.ok(builtinModules.includes("node:sqlite"));
assert.equal(isBuiltin("sqlite"), false);
assert.equal(process.getBuiltinModule("node:sqlite").DatabaseSync, DatabaseSync);
assert.equal(constants.SQLITE_CHANGESET_ABORT, 2);
assert.throws(() => new StatementSync(), TypeError);
assert.throws(() => new DatabaseSync(":memory:", { allowExtension: true }), { code: "ERR_SQLITE_EXTENSION_DISABLED" });
assert.throws(() => new DatabaseSync("bad\0path"), TypeError);
assert.throws(() => new DatabaseSync(":memory:", { timeout: 60_001 }), RangeError);
const db = new DatabaseSync(":memory:", { open: false });
assert.equal(db.isOpen, false);
db.open();
assert.equal(db.location(), null);
assert.equal(db.isTransaction, false);
db.exec("CREATE TABLE sample (id INTEGER PRIMARY KEY, label TEXT UNIQUE, blob BLOB, value); BEGIN");
assert.equal(db.isTransaction, true);
const insert = db.prepare("INSERT INTO sample (label, blob, value) VALUES ($text, ?2, :value)");
const result = insert.run({ text: "a'b", ":value": 9007199254740993n }, Buffer.from([2, 3]));
assert.equal(result.changes, 1);
assert.equal(result.lastInsertRowid, 1);
assert.match(insert.expandedSQL, /'a''b'/);
insert.setAllowBareNamedParameters(false);
assert.throws(() => insert.run({ text: "bad", ":value": null }, new Uint8Array()), { code: "ERR_INVALID_STATE" });
insert.run({ $text: "second", ":value": null }, new Uint8Array());
db.exec("COMMIT");
assert.equal(db.isTransaction, false);
const query = db.prepare("SELECT label, blob, value FROM sample ORDER BY id");
assert.throws(() => query.get(), { code: "ERR_OUT_OF_RANGE" });
query.setReadBigInts(true);
const rows = [...query.iterate()];
assert.equal(rows.length, 2);
assert.equal(Object.getPrototypeOf(rows[0]), null);
assert.equal(rows[0].label, "a'b");
assert.deepEqual(Array.from(rows[0].blob), [2, 3]);
assert.equal(rows[0].value, 9007199254740993n);
assert.equal(rows[1].value, null);
assert.equal(query.columns()[0].column, "label");
assert.equal(query.columns()[0].table, "sample");
assert.equal(query.columns()[0].type, "TEXT");
assert.equal(db.prepare("SELECT ?1 AS n").get(1.5).n, 1.5);
assert.equal(db.prepare("SELECT ';' AS s; SELECT 2").sourceSQL, "SELECT ';' AS s;");
assert.throws(() => db.prepare("-- no statement"), { code: "ERR_INVALID_ARG_VALUE" });
assert.equal(db.prepare("SELECT id FROM sample WHERE id = ?").get(900), undefined);
assert.throws(() => db.prepare("SELECT $x, :x").get({ x: 1 }), { code: "ERR_INVALID_STATE" });
assert.throws(() => db.exec("SELECT load_extension(NULL)"), { code: "ERR_SQLITE_ERROR" });
assert.throws(() => db.exec("ATTACH DATABASE ':memory:' AS extra"), { code: "ERR_SQLITE_ERROR" });
for (const sql of ["PRAGMA hard_heap_limit = 0", "PRAGMA soft_heap_limit = 0", "PRAGMA shrink_memory",
    "PRAGMA threads = 0", "PRAGMA analysis_limit = 0", "PRAGMA busy_timeout = 60001"]) {
    assert.throws(() => db.exec(sql), { code: "ERR_SQLITE_ERROR" });
}
assert.equal(db.prepare("PRAGMA busy_timeout").get().timeout, 0);
db.exec("VACUUM");
db.exec("CREATE TABLE t(a); INSERT INTO t VALUES (1)");
const changing = db.prepare("SELECT * FROM t");
assert.deepEqual(Object.keys(changing.get()), ["a"]);
db.exec("ALTER TABLE t ADD COLUMN b INTEGER DEFAULT 3");
assert.deepEqual(Object.entries(changing.get()), [["a", 1], ["b", 3]]);
changing[Symbol.dispose]();
assert.throws(() => changing.close(), { code: "ERR_INVALID_STATE" });
assert.throws(() => changing.get(), { code: "ERR_INVALID_STATE" });
assert.throws(() => changing.sourceSQL, { code: "ERR_INVALID_STATE" });

const blob = db.prepare("SELECT ? AS blob");
const typedArrayPrototype = Object.getPrototypeOf(Uint8Array.prototype);
const lengthDescriptor = Object.getOwnPropertyDescriptor(typedArrayPrototype, "length");
const iterator = typedArrayPrototype[Symbol.iterator];
let blobRow;
try {
    Object.defineProperty(typedArrayPrototype, "length", { get() { return 0; } });
    typedArrayPrototype[Symbol.iterator] = () => { throw new Error("must not iterate"); };
    blobRow = blob.get(new Uint8Array([1, 2, 3]).subarray(1));
} finally {
    Object.defineProperty(typedArrayPrototype, "length", lengthDescriptor);
    typedArrayPrototype[Symbol.iterator] = iterator;
}
assert.deepEqual(Array.from(blobRow.blob), [2, 3]);
blob.close();

const recursive = "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x < ";
const manyRows = db.prepare(`${recursive}100001) SELECT x FROM n`);
for (const operation of ["run", "all"]) {
    assert.throws(() => manyRows[operation](), { code: "ERR_OUT_OF_RANGE" });
}
// NSQL-03: iterate() streams instead of materialising, so it is not
// subject to the 100,000-row cap above.
let streamedRows = 0;
for (const row of manyRows.iterate()) {
    streamedRows++;
    assert.equal(row.x, streamedRows);
}
assert.equal(streamedRows, 100001);
manyRows.close();
const expensive = `${recursive}2000000) SELECT sum(x) FROM n`;
assert.throws(() => db.exec(expensive), { code: "ERR_SQLITE_ERROR" });
const aggregate = db.prepare(expensive);
for (const operation of ["run", "all", "get"]) {
    assert.throws(() => aggregate[operation](), { code: "ERR_SQLITE_ERROR" });
}
aggregate.close();
const longSql = db.prepare(`SELECT 1 AS n /* ${"x".repeat(20_000)} */`);
assert.equal(longSql.get().n, 1);
longSql.close();
db.function("stub", () => 41);
assert.equal(db.prepare("SELECT stub() AS value").get().value, 41);
assert.equal(await backup(db, ":memory:", { rate: 10 }) >= 1, true);
db[Symbol.dispose]();
db[Symbol.dispose]();
assert.equal(db.isOpen, false);
db.open();
assert.throws(() => query.get(), { code: "ERR_INVALID_STATE" });
const held = Array.from({ length: 256 }, () => db.prepare("SELECT 1"));
assert.throws(() => db.prepare("SELECT 2"), RangeError);
assert.equal(Object.values(held[255].get())[0], 1);
for (const statement of held) statement.close();
for (let i = 0; i < 300; i++) {
    const statement = db.prepare(`SELECT ${i} AS n`);
    assert.equal(statement.get().n, i);
    statement.close();
}
db.close();
const open = Array.from({ length: 32 }, () => new DatabaseSync(":memory:"));
assert.throws(() => new DatabaseSync(":memory:"), RangeError);
open[0].close();
new DatabaseSync(":memory:").close();
for (const connection of open.slice(1)) connection.close();
