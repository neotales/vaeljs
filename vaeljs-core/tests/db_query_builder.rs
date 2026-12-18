//! Integration and adversarial tests for `vael:db` fluent query builders,
//! `sql` tagged templates, transaction savepoints, rich types, and TypeScript
//! generic usage on V8 `Runtime`.
#![cfg(feature = "vael-db")]

use std::fs;

use vaeljs_core::Runtime;

fn run_script(filename: &str, source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join(filename);
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("script assertions");
}

#[test]
fn fluent_crud_select_insert_update_delete_and_typescript_generics() {
    run_script(
        "typed_crud.ts",
        r#"
import {
    DbError,
    col,
    deleteFrom,
    func,
    insertInto,
    openSqlite,
    select,
    sql,
    table,
    update,
} from "vael:db";

interface AppDb {
    users: {
        id: number;
        email: string;
        name: string;
        nick: string | null;
        role: string;
        active: number;
    };
    orders: {
        id: number;
        user_id: number;
        total_cents: number;
        status: "pending" | "paid" | "void";
    };
}

await using db = await openSqlite<AppDb>(":memory:");

await db.execute(`
    CREATE TABLE users (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        email TEXT NOT NULL UNIQUE,
        name TEXT NOT NULL,
        nick TEXT,
        role TEXT NOT NULL DEFAULT 'member',
        active INTEGER NOT NULL DEFAULT 1
    )
`);
await db.execute(`
    CREATE TABLE orders (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL,
        total_cents INTEGER NOT NULL,
        status TEXT NOT NULL
    )
`);

// 1. Insert omitting `undefined` keys so DB defaults (`id`, `role`, `active`) apply,
//    while `null` explicitly emits SQL NULL.
const ada = await db
    .insertInto("users")
    .values({
        email: "ada@example.com",
        name: "Ada",
        nick: null,
        role: undefined,
    })
    .returning("id", "email", "role", "nick")
    .one();

if (ada.id !== 1 || ada.role !== "member" || ada.nick !== null) {
    throw new Error(`unexpected inserted ada: ${JSON.stringify(ada)}`);
}

// 2. Multi-row insert with reordered keys + upsert + returningAll
const upserted = await db
    .insertInto("users")
    .values([
        { email: "ada@example.com", name: "Ada Lovelace", nick: "ada_l", active: 1 },
        { nick: null, active: 1, name: "Grace", email: "grace@example.com" },
        { email: "linus@example.com", name: "Linus", nick: "torvalds", active: 0 },
    ])
    .upsert(["email"], ["name", "nick"])
    .returningAll()
    .all();

if (upserted.length !== 3) throw new Error(`expected 3 upserted rows, got ${upserted.length}`);
if (upserted[0].name !== "Ada Lovelace" || upserted[0].nick !== "ada_l") {
    throw new Error(`upsert did not update ada: ${JSON.stringify(upserted[0])}`);
}
if (upserted[1].nick !== null || upserted[2].active !== 0) {
    throw new Error(`unexpected multi-row values: ${JSON.stringify(upserted)}`);
}

// ON CONFLICT DO NOTHING
const ignored = await db
    .insertInto("users")
    .values({ email: "ada@example.com", name: "Duplicate", nick: null, active: 1 })
    .onConflict(["email"], { action: "ignore" })
    .execute();
if (ignored.rowsAffected !== 0) {
    throw new Error(`expected 0 rowsAffected for ignored conflict, got ${ignored.rowsAffected}`);
}

// 3. Immutable builder branching: base query is never mutated
const activeBase = db.from("users").where("active", 1);
const onlyAda = activeBase.where("name", "like", "Ada%");
const onlyGrace = activeBase.where("email", "grace@example.com");

const baseRows = await activeBase.orderAsc("id").all();
const adaRows = await onlyAda.all();
const graceRows = await onlyGrace.all();
if (baseRows.length !== 2 || adaRows.length !== 1 || graceRows.length !== 1) {
    throw new Error(`builder immutability failed: ${baseRows.length}/${adaRows.length}/${graceRows.length}`);
}

// 4. Select features: distinct, when, orWhere, whereIn, whereNotNull, whereBetween, whereILike,
//    value, pluck, exists, count
const onlyAdmins = false;
const filtered = await db
    .from("users")
    .select("id", "name", "email")
    .where("active", 1)
    .when(onlyAdmins, (q) => q.where("role", "admin"))
    .where((eb) => eb.or(eb.ilike("name", "%ada%"), eb.isNull("nick")))
    .orderDesc("id")
    .all();
if (filtered.length !== 2 || filtered[0].name !== "Grace" || filtered[1].name !== "Ada Lovelace") {
    throw new Error(`filtered select mismatch: ${JSON.stringify(filtered)}`);
}

const graceId = upserted[1].id;
const byBetween = await db
    .from("users")
    .whereBetween("id", 1, graceId)
    .whereNotIn("email", ["nobody@example.com"])
    .whereIn("email", ["ada@example.com", "grace@example.com"])
    .orWhere("email", "linus@example.com")
    .orderAsc("id")
    .pluck("name");
if (byBetween.join(",") !== "Ada Lovelace,Grace,Linus") {
    throw new Error(`pluck mismatch: ${JSON.stringify(byBetween)}`);
}

const singleEmail = await db.from("users").where("name", "Grace").value("email");
if (singleEmail !== "grace@example.com") {
    throw new Error(`value() mismatch: ${singleEmail}`);
}
const missingEmail = await db.from("users").where("name", "NoSuch").value("email");
if (missingEmail !== null) {
    throw new Error(`missing value() should be null, got ${missingEmail}`);
}

if (!(await db.from("users").where("email", "ada@example.com").exists())) {
    throw new Error("exists() should be true");
}
if (await db.from("users").where("email", "missing@example.com").exists()) {
    throw new Error("exists() should be false");
}

const activeCount = await db.from("users").where("active", 1).count();
if (activeCount !== 2) {
    throw new Error(`count() mismatch: ${activeCount}`);
}

const distinctRoles = await db.from("users").select("role").distinct().pluck("role");
if (distinctRoles.length !== 1 || distinctRoles[0] !== "member") {
    throw new Error(`distinct mismatch: ${JSON.stringify(distinctRoles)}`);
}

// first() vs one() cardinality semantics
const firstOfMany = await db.from("users").orderAsc("id").first();
if (!firstOfMany || firstOfMany.name !== "Ada Lovelace") {
    throw new Error(`first() mismatch: ${JSON.stringify(firstOfMany)}`);
}
let tooManyErr: DbError | null = null;
try {
    await db.from("users").one();
} catch (e) {
    tooManyErr = e as DbError;
}
if (!(tooManyErr instanceof DbError) || tooManyErr.databaseKind !== "TooManyRows") {
    throw new Error(`expected TooManyRows, got ${tooManyErr?.databaseKind}`);
}

let noRowsErr: DbError | null = null;
try {
    await db.from("users").where("id", 99999).one();
} catch (e) {
    noRowsErr = e as DbError;
}
if (!(noRowsErr instanceof DbError) || noRowsErr.databaseKind !== "NoRows") {
    throw new Error(`expected NoRows, got ${noRowsErr?.databaseKind}`);
}

// 5. Joins, alias projection map, groupBy, having, CTEs, and UNION ALL
await db
    .insertInto("orders")
    .values([
        { user_id: ada.id, total_cents: 500, status: "paid" },
        { user_id: ada.id, total_cents: 1500, status: "paid" },
        { user_id: upserted[1].id, total_cents: 300, status: "pending" },
    ])
    .execute();

const summaries = await db
    .from(table("orders", { as: "o" }))
    .join(table("users", { as: "u" }), (eb) => eb.eq(col("o", "user_id"), col("u", "id")))
    .select({
        userName: col("u", "name"),
        orderCount: func("COUNT", "*"),
        paidTotal: func("SUM", col("o", "total_cents")),
    })
    .where(col("o", "status"), "paid")
    .groupBy(col("u", "id"), col("u", "name"))
    .having((eb) => eb.gt(func("SUM", col("o", "total_cents")), 1000))
    .all();

if (summaries.length !== 1 || summaries[0].userName !== "Ada Lovelace" || summaries[0].orderCount !== 2 || summaries[0].paidTotal !== 2000) {
    throw new Error(`join/groupBy/having mismatch: ${JSON.stringify(summaries)}`);
}

const cteQuery = db
    .from("paid_orders")
    .with("paid_orders", select("orders").select("user_id", "total_cents").where("status", "paid"))
    .select("user_id", "total_cents")
    .orderAsc("total_cents");
const cteRows = await cteQuery.all();
if (cteRows.length !== 2 || cteRows[0].total_cents !== 500) {
    throw new Error(`CTE mismatch: ${JSON.stringify(cteRows)}`);
}

const unionRows = await db
    .from("users")
    .select("name")
    .where("id", 1)
    .unionAll(select("users").select("name").where("id", 1))
    .all();
if (unionRows.length !== 2) {
    throw new Error(`unionAll mismatch: ${JSON.stringify(unionRows)}`);
}

// 6. Update PATCH semantics (`undefined` omitted, `null` clears) + MissingWhereClause guard
const patched = await db
    .update("users")
    .set({ name: undefined, nick: null, role: "admin" })
    .where("id", ada.id)
    .returning("name", "nick", "role")
    .one();
if (patched.name !== "Ada Lovelace" || patched.nick !== null || patched.role !== "admin") {
    throw new Error(`update PATCH mismatch: ${JSON.stringify(patched)}`);
}

let missingWhereUpd: DbError | null = null;
try {
    await db.update("users").set({ role: "x" }).execute();
} catch (e) {
    missingWhereUpd = e as DbError;
}
if (!(missingWhereUpd instanceof DbError) || missingWhereUpd.reason !== "MissingWhereClause") {
    throw new Error(`expected MissingWhereClause on update, got ${missingWhereUpd?.reason}`);
}

let tautologyUpd: DbError | null = null;
try {
    await db.update("users").set({ role: "x" }).where(sql.raw("1 = 1")).execute();
} catch (e) {
    tautologyUpd = e as DbError;
}
if (!(tautologyUpd instanceof DbError) || tautologyUpd.reason !== "MissingWhereClause") {
    throw new Error(`expected MissingWhereClause on 1=1 update, got ${tautologyUpd?.reason}`);
}

// Explicit .unfiltered() permits full-table update/delete
const updAll = await db.update("users").set("role", "member").unfiltered().execute();
if (updAll.rowsAffected !== 3) throw new Error(`unfiltered update count: ${updAll.rowsAffected}`);

let missingWhereDel: DbError | null = null;
try {
    await db.deleteFrom("orders").execute();
} catch (e) {
    missingWhereDel = e as DbError;
}
if (!(missingWhereDel instanceof DbError) || missingWhereDel.reason !== "MissingWhereClause") {
    throw new Error(`expected MissingWhereClause on delete, got ${missingWhereDel?.reason}`);
}

const deleted = await db
    .deleteFrom("orders")
    .where("status", "pending")
    .returning("id")
    .all();
if (deleted.length !== 1) throw new Error(`delete returning mismatch: ${JSON.stringify(deleted)}`);

// 7. Standalone unbound builders executed via db.run / db.execute / db.query / db.queryOne
const unboundSel = select("users").select("id", "name").where("id", ada.id);
const runRows = await db.run(unboundSel);
if (runRows.length !== 1 || runRows[0].name !== "Ada Lovelace") {
    throw new Error(`db.run(select) mismatch: ${JSON.stringify(runRows)}`);
}
const oneRow = await db.queryOne(unboundSel);
if (!oneRow || oneRow.id !== ada.id) {
    throw new Error(`db.queryOne(select) mismatch: ${JSON.stringify(oneRow)}`);
}
const unboundIns = insertInto("orders").values({ user_id: ada.id, total_cents: 42, status: "void" });
const insRes = await db.run(unboundIns);
if (insRes.rowsAffected !== 1) throw new Error("db.run(insert) failed");
const unboundUpd = update("orders").set("status", "paid").where("total_cents", 42);
if ((await db.execute(unboundUpd)).rowsAffected !== 1) throw new Error("db.execute(update) failed");
const unboundDel = deleteFrom("orders").where("total_cents", 42);
if ((await db.execute(unboundDel)).rowsAffected !== 1) throw new Error("db.execute(delete) failed");
"#,
    );
}

#[test]
fn to_sql_renders_all_five_dialects() {
    run_script(
        "to_sql_dialects.js",
        r#"
import { DbError, col, deleteFrom, insertInto, select, sql, table, update } from "vael:db";

// 1. Select with ILIKE, LIMIT, OFFSET across all 5 dialects, plus NULLS LAST where supported
const q = select("users")
    .select("id", "name")
    .where("active", true)
    .whereILike("name", "%ada%")
    .orderBy("name", "desc")
    .limit(10)
    .offset(20);

const sqliteSql = q.toSql("sqlite");
if (sqliteSql.sql !== 'SELECT "id", "name" FROM "users" WHERE (("active" = ?) AND (LOWER("name") LIKE LOWER(?))) ORDER BY "name" DESC LIMIT 10 OFFSET 20') {
    throw new Error(`unexpected sqlite select: ${sqliteSql.sql}`);
}
if (sqliteSql.params.length !== 2 || sqliteSql.params[0] !== true || sqliteSql.params[1] !== "%ada%") {
    throw new Error(`unexpected sqlite params: ${JSON.stringify(sqliteSql.params)}`);
}

const pgSql = q.toSql("postgres");
if (pgSql.sql !== 'SELECT "id", "name" FROM "users" WHERE (("active" = $1) AND ("name" ILIKE $2)) ORDER BY "name" DESC LIMIT 10 OFFSET 20') {
    throw new Error(`unexpected postgres select: ${pgSql.sql}`);
}

const mysqlSql = q.toSql("mysql");
if (mysqlSql.sql !== 'SELECT `id`, `name` FROM `users` WHERE ((`active` = ?) AND (LOWER(`name`) LIKE LOWER(?))) ORDER BY `name` DESC LIMIT 10 OFFSET 20') {
    throw new Error(`unexpected mysql select: ${mysqlSql.sql}`);
}

const mariaSql = q.toSql("mariadb");
if (mariaSql.sql !== 'SELECT `id`, `name` FROM `users` WHERE ((`active` = ?) AND (LOWER(`name`) LIKE LOWER(?))) ORDER BY `name` DESC LIMIT 10 OFFSET 20') {
    throw new Error(`unexpected mariadb select: ${mariaSql.sql}`);
}

const mssqlSql = q.toSql("mssql");
if (mssqlSql.sql !== 'SELECT [id], [name] FROM [users] WHERE (([active] = @P1) AND (LOWER([name]) LIKE LOWER(@P2))) ORDER BY [name] DESC OFFSET 20 ROWS FETCH NEXT 10 ROWS ONLY') {
    throw new Error(`unexpected mssql select: ${mssqlSql.sql}`);
}

const nullsLastQ = select("users").select("id").orderBy("name", "desc", { nulls: "last" });
if (nullsLastQ.toSql("sqlite").sql !== 'SELECT "id" FROM "users" ORDER BY "name" DESC NULLS LAST') {
    throw new Error(`unexpected sqlite nulls last: ${nullsLastQ.toSql("sqlite").sql}`);
}
if (nullsLastQ.toSql("postgres").sql !== 'SELECT "id" FROM "users" ORDER BY "name" DESC NULLS LAST') {
    throw new Error(`unexpected pg nulls last: ${nullsLastQ.toSql("postgres").sql}`);
}
for (const unsupportedDialect of ["mysql", "mariadb", "mssql"]) {
    let err = null;
    try {
        nullsLastQ.toSql(unsupportedDialect);
    } catch (e) {
        err = e;
    }
    if (!(err instanceof DbError) || err.databaseKind !== "Unsupported") {
        throw new Error(`expected Unsupported for NULLS LAST on ${unsupportedDialect}, got ${err}`);
    }
}

// MSSQL TOP (n) when offset is omitted
const mssqlTop = select("users").select("id").limit(5).toSql("mssql");
if (mssqlTop.sql !== "SELECT TOP (5) [id] FROM [users]") {
    throw new Error(`unexpected mssql TOP: ${mssqlTop.sql}`);
}

// 2. Lock modes across Postgres vs MariaDB
const lockSkip = select("jobs").select("id").forUpdate("skipLocked");
if (lockSkip.toSql("postgres").sql !== 'SELECT "id" FROM "jobs" FOR UPDATE SKIP LOCKED') {
    throw new Error(`unexpected pg lock: ${lockSkip.toSql("postgres").sql}`);
}
const lockShare = select("jobs").select("id").forShare();
if (lockShare.toSql("mariadb").sql !== "SELECT `id` FROM `jobs` LOCK IN SHARE MODE") {
    throw new Error(`unexpected mariadb share lock: ${lockShare.toSql("mariadb").sql}`);
}

// 3. Upsert vs MySQL ON DUPLICATE KEY UPDATE / INSERT IGNORE
const insUpsert = insertInto("users")
    .values({ id: 1, name: "Ada" })
    .upsert(["id"], ["name"]);
if (insUpsert.toSql("postgres").sql !== 'INSERT INTO "users" ("id", "name") VALUES ($1, $2) ON CONFLICT ("id") DO UPDATE SET "name" = "excluded"."name"') {
    throw new Error(`unexpected pg upsert: ${insUpsert.toSql("postgres").sql}`);
}

const insMySql = insertInto("users")
    .values({ id: 1, name: "Ada" })
    .onDuplicateKeyUpdate(["name"]);
if (insMySql.toSql("mysql").sql !== "INSERT INTO `users` (`id`, `name`) VALUES (?, ?) ON DUPLICATE KEY UPDATE `name` = VALUES(`name`)") {
    throw new Error(`unexpected mysql upsert: ${insMySql.toSql("mysql").sql}`);
}

const insIgnore = insertInto("users").values({ id: 1, name: "Ada" }).insertIgnore();
if (insIgnore.toSql("mariadb").sql !== "INSERT IGNORE INTO `users` (`id`, `name`) VALUES (?, ?)") {
    throw new Error(`unexpected mariadb insertIgnore: ${insIgnore.toSql("mariadb").sql}`);
}

// 4. Tagged template sql`...` with sql.ident across all 5 dialects
const tmpl = sql`SELECT ${sql.col("u", "id")}, ${sql.ident("name")} FROM ${table("users", { as: "u" })} WHERE ${sql.ident("id")} = ${42}`;
// DB-17: the table alias is preserved inside fragments (was silently dropped).
if (tmpl.toSql("sqlite").sql !== 'SELECT "u"."id", "name" FROM "users" AS "u" WHERE "id" = ?') {
    throw new Error(`unexpected sqlite tmpl: ${tmpl.toSql("sqlite").sql}`);
}
if (tmpl.toSql("postgres").sql !== 'SELECT "u"."id", "name" FROM "users" AS "u" WHERE "id" = $1') {
    throw new Error(`unexpected postgres tmpl: ${tmpl.toSql("postgres").sql}`);
}
if (tmpl.toSql("mysql").sql !== 'SELECT `u`.`id`, `name` FROM `users` AS `u` WHERE `id` = ?') {
    throw new Error(`unexpected mysql tmpl: ${tmpl.toSql("mysql").sql}`);
}
if (tmpl.toSql("mssql").sql !== 'SELECT [u].[id], [name] FROM [users] AS [u] WHERE [id] = @P1') {
    throw new Error(`unexpected mssql tmpl: ${tmpl.toSql("mssql").sql}`);
}

// 5. Update & Delete across dialects
const upd = update("users").set("name", "Bob").where("id", 7);
if (upd.toSql("mssql").sql !== "UPDATE [users] SET [name] = @P1 WHERE ([id] = @P2)") {
    throw new Error(`unexpected mssql update: ${upd.toSql("mssql").sql}`);
}
const del = deleteFrom("users").where("id", 7);
if (del.toSql("postgres").sql !== 'DELETE FROM "users" WHERE ("id" = $1)') {
    throw new Error(`unexpected postgres delete: ${del.toSql("postgres").sql}`);
}
"#,
    );
}

#[test]
fn sql_tagged_templates_helpers_and_injection_defenses() {
    run_script(
        "sql_templates.js",
        r#"
import { DbError, col, openSqlite, sql } from "vael:db";

await using db = await openSqlite();
await db.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, age INTEGER NOT NULL)");
await db.execute("INSERT INTO users (id, name, age) VALUES (1, 'Ada', 36), (2, 'Grace', 42), (3, 'Linus', 55)");

// 1. db.sql`...` execution (.all, .first, .one, .execute, .toSql)
const one = await db.sql`SELECT id, name FROM users WHERE id = ${1}`.one();
if (one.name !== "Ada") throw new Error(`db.sql.one mismatch: ${JSON.stringify(one)}`);

const missing = await db.sql`SELECT id FROM users WHERE id = ${999}`.first();
if (missing !== null) throw new Error(`db.sql.first should be null`);

const preview = db.sql`SELECT ${sql.ident("name")} FROM users WHERE age >= ${40}`.toSql();
if (preview.sql !== 'SELECT "name" FROM users WHERE age >= ?' || preview.params[0] !== 40) {
    throw new Error(`db.sql.toSql mismatch: ${JSON.stringify(preview)}`);
}

// 2. Composing nested SqlFragment + sql.join + sql.col + sql.raw inside db.sql and SelectBuilder
const ids = [1, 3];
const inClause = sql.join(ids, ", ");
const cond = sql`age >= ${30}`;
const rows = await db.sql`
    SELECT ${sql.col("u", "id")}, ${sql.ident("name")}
    FROM users AS u
    WHERE ${cond} AND ${sql.col("u", "id")} IN (${inClause})
    ORDER BY ${sql.col("u", "id")} ASC
`.all();
if (rows.length !== 2 || rows[0].name !== "Ada" || rows[1].name !== "Linus") {
    throw new Error(`nested sql fragment mismatch: ${JSON.stringify(rows)}`);
}

const rawRows = await db
    .from("users")
    .select("name")
    .where(sql.raw("age > ? AND age < ?", [40, 50]))
    .all();
if (rawRows.length !== 1 || rawRows[0].name !== "Grace") {
    throw new Error(`sql.raw in builder mismatch: ${JSON.stringify(rawRows)}`);
}

// 3. Injection payload stays strictly bound
const evil = "'; DROP TABLE users; --";
await db.sql`INSERT INTO users (id, name, age) VALUES (${4}, ${evil}, ${20})`.execute();
const countRow = await db.sql`SELECT COUNT(*) AS n FROM users`.one();
if (countRow.n !== 4) throw new Error(`expected 4 rows, got ${countRow.n}`);

// 4. Reject semicolons & unbalanced parens in sql.raw and multi-statements in db.sql
const badFragments = [
    ["semicolon in sql.raw", () => db.from("users").where(sql.raw("1 = 1; DROP TABLE users")).toSql()],
    ["semicolon in nested sql.raw", () => db.sql`SELECT * FROM users WHERE ${sql.raw("1 = 1; DROP TABLE users")}`.toSql()],
    ["unbalanced open paren in sql.raw", () => db.from("users").where(sql.raw("(age > 1")).toSql()],
    ["unbalanced close paren in sql.raw", () => db.from("users").where(sql.raw("age > 1)")).toSql()],
    ["placeholder mismatch in sql.raw", () => db.from("users").where(sql.raw("age > ?", [1, 2])).toSql()],
    ["multi-statement in db.sql", () => db.sql`SELECT 1; SELECT ${2}`.toSql()],
    ["param after semicolon in db.sql", () => db.sql`SELECT 1; ${2}`.toSql()],
    ["param inside quoted literal in db.sql", () => db.sql`SELECT '${"x"}'`.toSql()],
];

for (const [label, fn] of badFragments) {
    let err = null;
    try {
        await fn();
    } catch (e) {
        err = e;
    }
    if (!(err instanceof DbError)) {
        throw new Error(`${label}: expected DbError, got ${err}`);
    }
}
"#,
    );
}

#[test]
fn rich_types_round_trip_and_validation() {
    run_script(
        "rich_types.js",
        r#"
import { DbError, openSqlite, sql } from "vael:db";

await using db = await openSqlite();
await db.execute(`
    CREATE TABLE typed_items (
        id INTEGER PRIMARY KEY,
        uid UUID,
        d DATE,
        ts TIMESTAMP,
        tstz TIMESTAMPTZ,
        amount_exact TEXT NOT NULL,
        amount DECIMAL NOT NULL,
        meta JSON NOT NULL
    )
`);

const uuidStr = "01234567-89ab-cdef-0123-456789abcdef";
const uuidBytes = new Uint8Array([
    0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
    0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
]);

await db
    .insertInto("typed_items")
    .values([
        {
            id: 1,
            uid: sql.uuid(uuidStr),
            d: sql.date("2024-02-29"),
            ts: sql.timestamp("2024-02-29T12:34:56.125000"),
            tstz: sql.timestampTz("2024-02-29T14:34:56.125000+02:00"),
            amount_exact: sql.decimal("999999999999999999.123456789"),
            amount: sql.decimal("12345.67"),
            meta: sql.json({ tags: ["a", "b"], nested: { count: 42 } }),
        },
        {
            id: 2,
            uid: sql.uuid(uuidBytes),
            d: sql.date(new Date("2025-01-15T00:00:00Z")),
            ts: sql.timestamp(1_700_000_000_123_456n),
            tstz: sql.timestampTz(new Date("2025-01-15T08:00:00.250Z")),
            amount_exact: sql.decimal(123.45),
            amount: sql.decimal(123.45),
            meta: sql.json([1, true, "ok"]),
        },
        {
            id: 3,
            uid: sql.uuid(null),
            d: sql.date(null),
            ts: sql.timestamp(null),
            tstz: sql.timestampTz(null),
            amount_exact: sql.decimal(1000n),
            amount: sql.decimal(1000n),
            meta: sql.json(null),
        },
    ])
    .execute();

const r1 = await db.from("typed_items").where("id", 1).one();
if (r1.uid !== uuidStr) throw new Error(`uuid mismatch: ${r1.uid}`);
if (r1.d !== "2024-02-29") throw new Error(`date mismatch: ${r1.d}`);
if (r1.ts !== "2024-02-29T12:34:56.125000") throw new Error(`ts mismatch: ${r1.ts}`);
if (r1.tstz !== "2024-02-29T12:34:56.125000Z") throw new Error(`tstz mismatch: ${r1.tstz}`);
if (r1.amount_exact !== "999999999999999999.123456789" || r1.amount !== "12345.67") {
    throw new Error(`decimal precision mismatch: ${r1.amount_exact} / ${r1.amount}`);
}
if (!r1.meta || r1.meta.nested?.count !== 42 || r1.meta.tags[1] !== "b") {
    throw new Error(`json auto-parse mismatch: ${JSON.stringify(r1.meta)}`);
}

const r2 = await db.from("typed_items").where("id", 2).one();
if (r2.uid !== "fedcba98-7654-3210-fedc-ba9876543210") throw new Error(`uuid bytes mismatch: ${r2.uid}`);
if (r2.d !== "2025-01-15") throw new Error(`Date->date mismatch: ${r2.d}`);
if (r2.tstz !== "2025-01-15T08:00:00.250000Z") throw new Error(`Date->tstz mismatch: ${r2.tstz}`);
if (r2.amount !== "123.45") throw new Error(`number->decimal mismatch: ${r2.amount}`);
if (!Array.isArray(r2.meta) || r2.meta[2] !== "ok") throw new Error(`json array mismatch: ${JSON.stringify(r2.meta)}`);

const r3 = await db.from("typed_items").where("id", 3).one();
if (r3.uid !== null || r3.d !== null || r3.ts !== null || r3.tstz !== null || r3.amount !== "1000" || r3.meta !== null) {
    throw new Error(`typed null mismatch: ${JSON.stringify(r3)}`);
}

// Rich type parameter also works via db.sql`...` and raw db.query(...)
const found = await db.sql`SELECT id FROM typed_items WHERE uid = ${sql.uuid(uuidStr)}`.one();
if (found.id !== 1) throw new Error(`db.sql rich type lookup failed`);

// Reject invalid rich types
const badValues = [
    ["invalid uuid string", () => db.query("SELECT ?", [sql.uuid("not-a-uuid")])],
    ["invalid uuid length", () => db.query("SELECT ?", [sql.uuid(new Uint8Array(8))])],
    ["invalid leap date", () => db.query("SELECT ?", [sql.date("2023-02-29")])],
    ["invalid Date(NaN)", () => db.query("SELECT ?", [sql.date(new Date(NaN))])],
    ["invalid timestamp", () => db.query("SELECT ?", [sql.timestamp("not-a-ts")])],
    ["NaN decimal", () => db.query("SELECT ?", [sql.decimal(NaN)])],
    ["non-numeric decimal", () => db.query("SELECT ?", [sql.decimal("12.34.56")])],
    ["undefined json", () => db.query("SELECT ?", [sql.json(undefined)])],
];

for (const [label, fn] of badValues) {
    let err = null;
    try {
        await fn();
    } catch (e) {
        err = e;
    }
    if (!(err instanceof DbError) || err.code !== "INVALID_PARAM") {
        throw new Error(`${label}: expected INVALID_PARAM, got ${err}`);
    }
}
"#,
    );
}

#[test]
fn transaction_savepoints_and_options_limits() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("savepoints_and_options.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

    run_script(
        "savepoints_and_options.js",
        &format!(
            r#"
import {{ DbError, openSqlite }} from "vael:db";

await using db = await openSqlite({db_path_json});
await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL)");

// 1. Savepoint commit, inner rollback + outer commit, nested savepoints
let leakedSp = null;
await db.transaction(async (tx) => {{
    await tx.insertInto("items").values({{ id: 1, label: "outer-1" }}).execute();

    // Committed savepoint
    await tx.savepoint("sp_ok", async (sp) => {{
        leakedSp = sp;
        await sp.insertInto("items").values({{ id: 2, label: "sp-ok" }}).execute();
        // Nested savepoint inside sp_ok that rolls back
        try {{
            await sp.savepoint("sp_inner_fail", async (sp2) => {{
                await sp2.insertInto("items").values({{ id: 3, label: "rolled-back" }}).execute();
                throw new Error("inner-abort");
            }});
        }} catch (e) {{
            if (e.message !== "inner-abort") throw e;
        }}
    }});

    // Post-savepoint leaked handle must refuse further use with CLOSED
    let postSpErr = null;
    try {{
        await leakedSp.query("SELECT 1");
    }} catch (e) {{
        postSpErr = e;
    }}
    if (!(postSpErr instanceof DbError) || postSpErr.code !== "CLOSED") {{
        throw new Error(`expected CLOSED on leaked savepoint handle, got ${{postSpErr}}`);
    }}

    // Invalid savepoint names must fail closed without entering
    for (const badName of ["", "bad\0sp", "bad\nsp", "a".repeat(129)]) {{
        let spErr = null;
        try {{
            await tx.savepoint(badName, async () => {{}});
        }} catch (e) {{
            spErr = e;
        }}
        if (!(spErr instanceof DbError)) {{
            throw new Error(`expected DbError for bad savepoint name ${{JSON.stringify(badName)}}, got ${{spErr}}`);
        }}
    }}

    await tx.insertInto("items").values({{ id: 4, label: "outer-2" }}).execute();
}});

const labels = await db.from("items").orderAsc("id").pluck("label");
if (labels.join(",") !== "outer-1,sp-ok,outer-2") {{
    throw new Error(`unexpected savepoint persisted labels: ${{JSON.stringify(labels)}}`);
}}

// 2. Per-query options (maxRows, maxBytes, timeoutMs)
const rowsOk = await db.from("items").options({{ maxRows: 3, maxBytes: 4096 }}).all();
if (rowsOk.length !== 3) throw new Error(`expected 3 rows with maxRows=3`);

// SQLite provider explicitly rejects per-statement timeoutMs as Unsupported
let timeoutUnsupportedErr = null;
try {{
    await db.from("items").options({{ timeoutMs: 5000 }}).all();
}} catch (e) {{
    timeoutUnsupportedErr = e;
}}
if (!(timeoutUnsupportedErr instanceof DbError) || timeoutUnsupportedErr.databaseKind !== "Unsupported") {{
    throw new Error(`expected Unsupported for timeoutMs on sqlite, got ${{timeoutUnsupportedErr?.databaseKind}}`);
}}

let overflowErr = null;
try {{
    await db.from("items").options({{ maxRows: 2 }}).all();
}} catch (e) {{
    overflowErr = e;
}}
if (!(overflowErr instanceof DbError) || overflowErr.databaseKind !== "Overflow") {{
    throw new Error(`expected Overflow for maxRows=2, got ${{overflowErr?.databaseKind}}`);
}}

let bytesErr = null;
try {{
    await db.from("items").options({{ maxBytes: 1 }}).all();
}} catch (e) {{
    bytesErr = e;
}}
if (!(bytesErr instanceof DbError) || bytesErr.databaseKind !== "Overflow") {{
    throw new Error(`expected Overflow for maxBytes=1, got ${{bytesErr?.databaseKind}}`);
}}

for (const badOpts of [
    {{ maxRows: 0 }},
    {{ maxRows: 100001 }},
    {{ maxBytes: 0 }},
    {{ maxBytes: 33554433 }},
    {{ timeoutMs: 0 }},
    {{ timeoutMs: 300001 }},
    {{ unknownOpt: 1 }},
]) {{
    let optErr = null;
    try {{
        await db.from("items").options(badOpts).all();
    }} catch (e) {{
        optErr = e;
    }}
    if (!(optErr instanceof DbError) || optErr.code !== "INVALID_PARAM") {{
        throw new Error(`expected INVALID_PARAM for options ${{JSON.stringify(badOpts)}}, got ${{optErr}}`);
    }}
}}
"#,
        ),
    );
}

#[test]
fn adversarial_ast_bounds_proxies_getters_identifiers_and_prototype_pollution() {
    run_script(
        "adversarial.js",
        r#"
import { DbError, openSqlite, select, sql } from "vael:db";

await using db = await openSqlite();
await db.execute("CREATE TABLE secrets (id INTEGER PRIMARY KEY, secret_col TEXT NOT NULL UNIQUE)");
await db.execute("INSERT INTO secrets (id, secret_col) VALUES (1, 'super_secret_val_123')");

async function expectDbError(fn, expectedCode, label) {
    let err = null;
    try {
        await fn();
    } catch (e) {
        err = e;
    }
    if (!(err instanceof DbError)) {
        throw new Error(`${label}: expected DbError, got ${err}`);
    }
    if (expectedCode && err.code !== expectedCode) {
        throw new Error(`${label}: expected code ${expectedCode}, got ${err.code} (${err.message})`);
    }
    return err;
}

if (typeof globalThis.Deno !== "undefined") {
    throw new Error("Deno leaked into user code");
}

// 1. AST depth > 128 rejected through the public builder. User code cannot
// reach the compile op directly after `globalThis.Deno` is hidden.
await expectDbError(
    () => {
        db.from("secrets").where((eb) => {
            let expr = eb.eq("id", 1);
            for (let i = 0; i < 140; i++) expr = eb.not(expr);
            return expr;
        }).toSql("sqlite");
    },
    "INVALID_PARAM",
    "deep where",
);

// 2. AST node count > 4096 rejected through the public builder.
const manyCols = new Array(4100).fill("id");
await expectDbError(
    () => {
        db.from("secrets").select(manyCols).toSql("sqlite");
    },
    "INVALID_PARAM",
    "wide select",
);

// 3. MAX_DB_PARAMS (> 4096) rejected
const tooManyIds = new Array(4097).fill(1);
await expectDbError(
    () => db.from("secrets").whereIn("id", tooManyIds).all(),
    "INVALID_PARAM",
    "over 4096 params in builder",
);

// 4. Proxy and getter rejection (must never invoke user traps!)
let trapCalled = false;
const proxyRow = new Proxy({ id: 2, secret_col: "x" }, {
    get() {
        trapCalled = true;
        return "x";
    },
    getOwnPropertyDescriptor() {
        trapCalled = true;
        return { value: "x", writable: true, enumerable: true, configurable: true };
    },
    ownKeys() {
        trapCalled = true;
        return ["id", "secret_col"];
    },
});
await expectDbError(() => db.insertInto("secrets").values(proxyRow).toSql(), "INVALID_PARAM", "proxy in values()");
if (trapCalled) throw new Error("proxy trap was invoked in values()");

trapCalled = false;
const proxyTable = new Proxy({ name: "secrets" }, {
    get() {
        trapCalled = true;
        return "secrets";
    },
    getOwnPropertyDescriptor() {
        trapCalled = true;
        return undefined;
    },
    ownKeys() {
        trapCalled = true;
        return ["name"];
    },
});
await expectDbError(
    () => { db.from(proxyTable).select("id").toSql("sqlite"); },
    "INVALID_PARAM",
    "proxy table ref",
);
if (trapCalled) throw new Error("proxy trap was invoked for a table ref");

let getterCalled = false;
const objWithGetter = {};
Object.defineProperty(objWithGetter, "secret_col", {
    enumerable: true,
    get() {
        getterCalled = true;
        return "evil";
    },
});
await expectDbError(() => db.update("secrets").set(objWithGetter).where("id", 1).toSql(), "INVALID_PARAM", "getter in set()");
if (getterCalled) throw new Error("getter was invoked in set()");

// 5. Invalid identifiers (\0, \n, quotes, empty, > 128 bytes)
for (const badIdent of ["", "bad\0col", "bad\ncol", "a".repeat(129)]) {
    const err = await expectDbError(
        () => select("secrets").select(badIdent).toSql("sqlite"),
        "DATABASE",
        `invalid ident ${JSON.stringify(badIdent)}`,
    );
    if (err.reason !== "InvalidIdentifier") {
        throw new Error(`expected InvalidIdentifier reason, got ${err.reason}`);
    }
}
// Quotes in identifiers are safely escaped (never breaking SQL)
const quoted = select("secrets").select('weird"col').toSql("sqlite");
if (quoted.sql !== 'SELECT "weird""col" FROM "secrets"') {
    throw new Error(`unexpected quote escaping: ${quoted.sql}`);
}

// 6. Duplicate columns & multi-row arity mismatch
await expectDbError(
    () => db.update("secrets").set("secret_col", "a").set("secret_col", "b").where("id", 1).toSql(),
    "DATABASE",
    "duplicate column in update",
);
await expectDbError(
    () => db.insertInto("secrets").values([{ id: 10, secret_col: "a" }, { id: 11 }]).toSql(),
    // DB-16: client-side argument validation is INVALID_PARAM, not DATABASE.
    "INVALID_PARAM",
    "multi-row insert arity mismatch",
);

// 7. Prototype pollution resilience
Object.prototype.polluted = "evil_polluted_prop";
Object.defineProperty(Object.prototype, "value", {
    __proto__: null,
    configurable: true,
    get() {
        throw new Error("poisoned Object.prototype.value");
    },
});
Object.defineProperty(Object.prototype, "get", {
    __proto__: null,
    configurable: true,
    get() {
        throw new Error("poisoned Object.prototype.get");
    },
});

try {
    const rows = await db.from("secrets").select("id", "secret_col").where({ id: 1 }).all();
    if (rows.length !== 1 || rows[0].secret_col !== "super_secret_val_123") {
        throw new Error("query failed under prototype poisoning");
    }
    const ins = await db
        .insertInto("secrets")
        .values({ id: 9, secret_col: "clean_row" })
        .toSql("postgres");
    if (ins.sql !== 'INSERT INTO "secrets" ("id", "secret_col") VALUES ($1, $2)') {
        throw new Error(`polluted insert SQL: ${ins.sql}`);
    }
} finally {
    delete Object.prototype.polluted;
    delete Object.prototype.value;
    delete Object.prototype.get;
}

// 8. Error redaction: zero SQL, table names, or bound param values leaked
const sensitiveVal = "TOP_SECRET_CREDENTIAL_XYZ_999";
const leakErr = await expectDbError(
    () => db.insertInto("secrets").values({ id: 1, secret_col: sensitiveVal }).execute(),
    "DATABASE",
    "unique constraint violation",
);
if (leakErr.constraintKind !== "Unique") {
    throw new Error(`expected Unique constraintKind, got ${leakErr.constraintKind}`);
}
for (const forbidden of ["secrets", "secret_col", sensitiveVal, "INSERT"]) {
    if (leakErr.message.includes(forbidden) || String(leakErr).includes(forbidden)) {
        throw new Error(`DbError leaked sensitive text: ${forbidden}`);
    }
}
"#,
    );
}

#[test]
fn expanded_fluent_operators_joins_set_ops_cte_and_conflicts() {
    run_script(
        "typed_expanded.ts",
        r##"
import {
    DbError,
    col,
    deleteFrom,
    func,
    insertInto,
    openSqlite,
    select,
    sql,
    table,
    update,
} from "vael:db";

interface Dept {
    id: number;
    parent_id: number | null;
    name: string;
}
interface Member {
    id: number;
    dept_id: number | null;
    email: string;
    score: number;
    tag: string | null;
}
interface ExpandedDb {
    depts: Dept;
    members: Member;
}

function assert(cond: unknown, msg: string): void {
    if (!cond) throw new Error(msg);
}

async function expectDbError(
    fn: () => unknown | Promise<unknown>,
    expectedCode: string,
    label: string,
): Promise<DbError> {
    try {
        await fn();
    } catch (err) {
        if (!(err instanceof DbError)) {
            throw new Error(`${label}: expected DbError, got ${String(err)}`);
        }
        if (err.code !== expectedCode) {
            throw new Error(`${label}: expected ${expectedCode}, got ${err.code} (${err.message})`);
        }
        return err;
    }
    throw new Error(`${label}: expected failure`);
}

await using db = await openSqlite<ExpandedDb>(":memory:");

await db.execute(`
    CREATE TABLE depts (
        id INTEGER PRIMARY KEY,
        parent_id INTEGER,
        name TEXT NOT NULL
    )
`);
await db.execute(`
    CREATE TABLE members (
        id INTEGER PRIMARY KEY,
        dept_id INTEGER,
        email TEXT NOT NULL UNIQUE,
        score INTEGER NOT NULL,
        tag TEXT
    )
`);

await db
    .insertInto("depts")
    .values([
        { id: 1, parent_id: null, name: "Root" },
        { id: 2, parent_id: 1, name: "Eng" },
        { id: 3, parent_id: 2, name: "Runtime" },
    ])
    .execute();

await db
    .insertInto("members")
    .values([
        { id: 1, dept_id: 2, email: "alice@example.com", score: 10, tag: "core" },
        { id: 2, dept_id: 3, email: "bob@example.com", score: 25, tag: "CoreOps" },
        { id: 3, dept_id: 3, email: "carol@example.com", score: 50, tag: null },
        { id: 4, dept_id: null, email: "dave@example.com", score: 75, tag: "ext" },
    ])
    .execute();

// 1. selectAll() + TableRow vs SelectedRow separation after .select()
const allDepts = await db.from("depts").selectAll().orderAsc("id").all();
assert(allDepts.length === 3 && allDepts[0].name === "Root", "selectAll failed");

const filteredAfterSelect = await db
    .from("members")
    .select("id", "email")
    .where("score", ">=", 25)
    .orderDesc("id")
    .all();
assert(
    filteredAfterSelect.length === 3 && filteredAfterSelect[0].id === 4 && filteredAfterSelect[0].email === "dave@example.com",
    "where/orderDesc after select mismatch",
);

// 2. 3-arg join(table, lhs, rhs) and inner/left/right/full/cross joins
const joinStrSql = select("members")
    .select(col("members", "email"), col("depts", "name"))
    .join("depts", "dept_id", "id")
    .toSql("postgres");
assert(
    joinStrSql.sql === 'SELECT "members"."email", "depts"."name" FROM "members" INNER JOIN "depts" ON ("dept_id" = "id")' &&
        joinStrSql.params.length === 0,
    `3-arg string join must emit column ref, got ${joinStrSql.sql} params=${JSON.stringify(joinStrSql.params)}`,
);

const joinSql = select("members")
    .select(col("members", "email"), col("depts", "name"))
    .join("depts", col("members", "dept_id"), col("depts", "id"))
    .toSql("postgres");
assert(
    joinSql.sql === 'SELECT "members"."email", "depts"."name" FROM "members" INNER JOIN "depts" ON ("members"."dept_id" = "depts"."id")' &&
        joinSql.params.length === 0,
    `3-arg join must emit column ref, got ${joinSql.sql} params=${JSON.stringify(joinSql.params)}`,
);

for (const [method, kw] of [
    ["innerJoin", "INNER JOIN"],
    ["leftJoin", "LEFT JOIN"],
    ["rightJoin", "RIGHT JOIN"],
    ["fullJoin", "FULL OUTER JOIN"],
] as const) {
    const rendered = (select("members") as any)[method]("depts", "dept_id", "id")
        .select(col("members", "id"))
        .toSql("sqlite");
    assert(
        rendered.sql.includes(`${kw} "depts" ON ("dept_id" = "id")`) &&
            rendered.params.length === 0,
        `${method} 3-arg SQL mismatch: ${rendered.sql}`,
    );
}

const crossRendered = select("members").select(col("members", "id")).crossJoin("depts").toSql("sqlite");
assert(crossRendered.sql.includes('CROSS JOIN "depts"'), `crossJoin SQL: ${crossRendered.sql}`);

const joinedRows = await db
    .from("members")
    .select({ memberId: col("members", "id"), deptName: col("depts", "name") })
    .leftJoin("depts", col("members", "dept_id"), col("depts", "id"))
    .orderAsc(col("members", "id"))
    .all();
assert(
    joinedRows.length === 4 && joinedRows[0].deptName === "Eng" && joinedRows[3].deptName === null,
    `3-arg leftJoin execution failed: ${JSON.stringify(joinedRows)}`,
);

// 3. withRecursive CTE
const tree = await db
    .from("tree")
    .withRecursive(
        "tree",
        select("depts")
            .select({ id: col("id"), name: col("name"), depth: sql`0` })
            .whereNull("parent_id")
            .unionAll(
                select("depts")
                    .select({ id: col("depts", "id"), name: col("depts", "name"), depth: sql`tree.depth + 1` })
                    .innerJoin("tree", col("depts", "parent_id"), col("tree", "id")),
            ),
    )
    .select("id", "name", "depth")
    .orderAsc("depth")
    .all();
assert(
    tree.length === 3 && tree[2].name === "Runtime" && tree[2].depth === 2,
    `withRecursive failed: ${JSON.stringify(tree)}`,
);

// 4. whereNull, whereNotNull, whereLike, page(), nulls first/last
const nullTagEmails = await db
    .from("members")
    .select("email")
    .whereNull("tag")
    .all();
assert(nullTagEmails.length === 1 && nullTagEmails[0].email === "carol@example.com", "whereNull failed");

const notNullLike = await db
    .from("members")
    .select("email")
    .whereNotNull("tag")
    .whereLike("email", "%@example.com")
    .orderAsc("id", { nulls: "last" })
    .page(1, 1)
    .all();
assert(notNullLike.length === 1 && notNullLike[0].email === "bob@example.com", `page/whereLike failed: ${JSON.stringify(notNullLike)}`);

const nullsOrderSql = select("members")
    .select("id")
    .orderAsc("tag", { nulls: "first" })
    .orderDesc("score", { nulls: "last" })
    .toSql("postgres");
assert(
    nullsOrderSql.sql.includes("NULLS FIRST") && nullsOrderSql.sql.includes("NULLS LAST"),
    `nulls ordering SQL: ${nullsOrderSql.sql}`,
);

// 5. union / intersect / except
const setUnion = await db
    .from("members")
    .select("id")
    .where("score", "<=", 10)
    .union(select("members").select("id").where("score", ">=", 75))
    .orderAsc("id")
    .pluck("id");
assert(JSON.stringify(setUnion) === "[1,4]", `union failed: ${JSON.stringify(setUnion)}`);

const setIntersect = await db
    .from("members")
    .select("id")
    .where("score", ">=", 20)
    .intersect(select("members").select("id").where("score", "<=", 60))
    .orderAsc("id")
    .pluck("id");
assert(JSON.stringify(setIntersect) === "[2,3]", `intersect failed: ${JSON.stringify(setIntersect)}`);

const setExcept = await db
    .from("members")
    .select("id")
    .except(select("members").select("id").where("score", ">=", 25))
    .pluck("id");
assert(JSON.stringify(setExcept) === "[1]", `except failed: ${JSON.stringify(setExcept)}`);

// 6. Locking clauses (forUpdate / forShare)
assert(
    select("members").select("id").forUpdate().toSql("postgres").sql.endsWith("FOR UPDATE"),
    "forUpdate() default SQL",
);
assert(
    select("members").select("id").forUpdate("nowait").toSql("postgres").sql.endsWith("FOR UPDATE NOWAIT"),
    "forUpdate(nowait) SQL",
);
assert(
    select("members").select("id").forUpdate("skipLocked").toSql("postgres").sql.endsWith("FOR UPDATE SKIP LOCKED"),
    "forUpdate(skipLocked) SQL",
);
assert(
    select("members").select("id").forShare().toSql("postgres").sql.endsWith("FOR SHARE"),
    "forShare() SQL",
);

// 7. onConflict ignore & doUpdate + excluded()
await db
    .insertInto("members")
    .values({ id: 99, dept_id: 1, email: "alice@example.com", score: 999, tag: "dup" })
    .onConflict(["email"], { action: "ignore" })
    .execute();
const aliceAfterIgnore = await db.from("members").where("email", "alice@example.com").one();
assert(aliceAfterIgnore.score === 10, "onConflict ignore mutated existing row");

await db
    .insertInto("members")
    .values({ id: 1, dept_id: 2, email: "alice@example.com", score: 15, tag: "updated" })
    .onConflict(["email"], {
        action: "update",
        set: {
            score: sql`members.score + excluded.score`,
            tag: sql`excluded.tag`,
        },
    })
    .execute();
const aliceAfterUpsert = await db.from("members").where("email", "alice@example.com").one();
assert(
    aliceAfterUpsert.score === 25 && aliceAfterUpsert.tag === "updated",
    `onConflict update failed: ${JSON.stringify(aliceAfterUpsert)}`,
);

const excludedSql = select("members")
    .where((eb) => eb.eq("score", eb.excluded("score")))
    .toSql("postgres");
assert(
    excludedSql.sql.toLowerCase().includes('"excluded"."score"'),
    `excluded() SQL mismatch: ${excludedSql.sql}`,
);

// 8. ExprBuilder operators, arithmetic, caseWhen, subquery/inSubquery/notInSubquery, byDialect, aggregates, sql.join empty
const exprMatches = await db
    .from("members")
    .select("id")
    .where((eb) =>
        eb.and(
            eb.ne("score", 10),
            eb.lt("score", 100),
            eb.ge("id", 1),
            eb.notIn("dept_id", [999]),
            eb.isNotNull("email"),
            eb.between("score", 20, 80),
            eb.notBetween("score", 90, 99),
            eb.like("email", "%@example.com"),
            eb.notLike("email", "%@evil.com"),
            eb.notILike("email", "NOBODY%"),
            eb.not(eb.isNull("dept_id")),
        ),
    )
    .orderAsc("id")
    .pluck("id");
assert(JSON.stringify(exprMatches) === "[1,2,3]", `ExprBuilder filter mismatch: ${JSON.stringify(exprMatches)}`);

const arithAndCase = await db
    .from("members")
    .select({
        id: col("id"),
        displayTag: func("COALESCE", col("tag"), "none"),
    })
    .where((eb) =>
        eb.and(
            eb.in("dept_id", select("depts").select("id").where("id", ">=", 2)),
            eb.notIn("id", select("members").select("id").where("score", "<", 0)),
            eb.eq(
                eb.sub(eb.div(eb.mul(eb.add(col("score"), 5), 2), 2), 5),
                eb.neg(eb.neg(col("score"))),
            ),
            eb.eq(eb.byDialect("def", { sqlite: sql`'sq'`, postgres: sql`'pg'` }), "sq"),
            eb.inList(eb.caseWhen([[eb.ge("score", 50), "high"]], "normal"), ["normal", "high"]),
        ),
    )
    .where((eb) =>
        eb.ge("score", eb.subquery(select("members").select(func("MIN", col("score"))))),
    )
    .orderAsc("id")
    .all();
assert(
    arithAndCase.length === 3 &&
        arithAndCase[0].id === 1 &&
        arithAndCase[2].displayTag === "none",
    `arithmetic/caseWhen/subquery failed: ${JSON.stringify(arithAndCase)}`,
);

const agg = await db
    .from("members")
    .select({
        cnt: func("COUNT", "*"),
        total: func("SUM", col("score")),
        mean: func("AVG", col("score")),
        low: func("MIN", col("score")),
        high: func("MAX", col("score")),
    })
    .one();
assert(
    agg.cnt === 4 && agg.total === 175 && agg.low === 25 && agg.high === 75 && Math.abs(agg.mean - 43.75) < 0.01,
    `aggregates failed: ${JSON.stringify(agg)}`,
);

const ebAggGroups = await db
    .from("members")
    .select("dept_id")
    .whereNotNull("dept_id")
    .groupBy("dept_id")
    .having((eb) =>
        eb.and(
            eb.ge(eb.countAll(), 1),
            eb.ge(eb.sum(col("score")), 10),
            eb.ge(eb.avg(col("score")), 1),
            eb.ge(eb.min(col("score")), 1),
            eb.ge(eb.max(col("score")), 1),
            eb.ne(eb.coalesce(col("dept_id"), 0), 0),
        ),
    )
    .orderAsc("dept_id")
    .pluck("dept_id");
assert(JSON.stringify(ebAggGroups) === "[2,3]", `ExprBuilder aggregate having failed: ${JSON.stringify(ebAggGroups)}`);

const emptyFrag = sql``;
assert(emptyFrag.sql === "", "empty sql fragment preview failed");
await expectDbError(() => emptyFrag.toSql("sqlite"), "SQL", "empty fragment toSql rejects empty SQL");
const emptyJoin = sql.join([], ", ");
assert(emptyJoin.sql === "", "empty sql.join preview failed");
assert(sql`SELECT 1${emptyJoin}`.toSql("sqlite").sql === "SELECT 1", "empty sql.join interpolation failed");
const nonemptyJoin = sql.join([col("id"), col("email")], " | ");
assert(nonemptyJoin.toSql("sqlite").sql === '"id" | "email"', `sql.join mismatch: ${nonemptyJoin.toSql("sqlite").sql}`);

// 9. UpdateBuilder & DeleteBuilder orWhere / colRef / expr forms
const updatedIds = await db
    .update("members")
    .set("score", sql`score + 1`)
    .where("id", 1)
    .orWhere({ id: 2 })
    .orWhere((eb) => eb.eq("id", 3))
    .returning("id")
    .all();
assert(updatedIds.length === 3, `UpdateBuilder orWhere updated ${updatedIds.length}`);

const delCount = await db
    .deleteFrom("members")
    .where("id", col("dept_id"))
    .orWhere((eb) => eb.eq("id", 999))
    .execute();
assert(delCount.rowsAffected === 1, `DeleteBuilder orWhere colRef deleted ${delCount.rowsAffected}`);

// 10. Reject unclosed line comments across SqlFragment segment boundaries inside Expr
await expectDbError(
    () => select("members").where(sql`score = 1 -- ${col("id")}\n`).toSql("sqlite"),
    "SQL",
    "unclosed -- before Ident in Expr SqlFragment must fail",
);
await expectDbError(
    () => select("members").where(sql`score = 1 -- ${1}\n`).toSql("postgres"),
    "SQL",
    "unclosed -- before Param in Expr SqlFragment must fail",
);
await expectDbError(
    () => select("members").where(sql`score = 1 # ${col("id")}\n`).toSql("mysql"),
    "SQL",
    "unclosed # before Ident in Expr SqlFragment must fail on MySQL",
);
await expectDbError(
    () => select("members").where(sql`${sql.raw("score = 1 -- note")} AND 1 = 1`).toSql("sqlite"),
    "SQL",
    "sql.raw ending with unclosed -- before text must fail",
);
"##,
    );
}

#[test]
fn first_one_query_one_value_pluck_count_and_options_regressions() {
    run_script(
        "regressions_pagination.js",
        r##"
import { DbError, col, func, openSqlite, select } from "vael:db";

function assert(cond, msg) {
    if (!cond) throw new Error(msg);
}

async function expectDbError(fn, expectedCode, label) {
    try {
        await fn();
    } catch (err) {
        if (!(err instanceof DbError)) {
            throw new Error(`${label}: expected DbError, got ${String(err)}`);
        }
        if (err.code !== expectedCode) {
            throw new Error(`${label}: expected ${expectedCode}, got ${err.code} (${err.message})`);
        }
        return err;
    }
    throw new Error(`${label}: expected failure`);
}

await using db = await openSqlite(":memory:");
await db.execute(`
    CREATE TABLE items (
        id INTEGER PRIMARY KEY,
        cat TEXT NOT NULL,
        name TEXT,
        val INTEGER NOT NULL
    )
`);

// Insert 1,500 rows (> default maxRows=1,000) in batches inside a transaction
await db.transaction(async (tx) => {
    const batch = [];
    for (let i = 1; i <= 1500; i++) {
        batch.push({
            id: i,
            cat: `c${i % 5}`,
            name: i === 2 ? null : `item-${i}`,
            val: i * 10,
        });
        if (batch.length === 250) {
            await tx.insertInto("items").values(batch).execute();
            batch.length = 0;
        }
    }
});

// .first(), .one(), queryOne(), and bound sql .first() / .one() must NOT Overflow on >1,000-row table
const firstRow = await db.from("items").orderAsc("id").first();
assert(firstRow && firstRow.id === 1, `first() failed: ${JSON.stringify(firstRow)}`);

const oneRow = await db.from("items").where("id", 1450).one();
assert(oneRow.id === 1450, `one() failed: ${JSON.stringify(oneRow)}`);

const queryOneRow = await db.queryOne(select("items").where("id", 999));
assert(queryOneRow && queryOneRow.id === 999, `queryOne() failed: ${JSON.stringify(queryOneRow)}`);

const sqlFirst = await db.sql`SELECT id FROM items ORDER BY id DESC LIMIT 1`.first();
assert(sqlFirst && sqlFirst.id === 1500, `sql.first() failed: ${JSON.stringify(sqlFirst)}`);

const sqlOne = await db.sql`SELECT id FROM items WHERE id = ${777}`.one();
assert(sqlOne.id === 777, `sql.one() failed: ${JSON.stringify(sqlOne)}`);

// Cardinality check still fires when >1 row matches .one() / queryOne()
const oneTooMany = await expectDbError(
    () => db.from("items").one(),
    "DATABASE",
    "one() on 1500 rows",
);
assert(oneTooMany.databaseKind === "TooManyRows", `expected TooManyRows, got ${oneTooMany.databaseKind}`);
await expectDbError(
    () => db.queryOne(select("items")),
    "CARDINALITY",
    "queryOne() on 1500 rows",
);

// Explicit aliases, distinct, and set-ops with value() / pluck()
const aliasedPluck = await db
    .from("items")
    .select({ label: col("name") })
    .where("id", "<=", 3)
    .orderAsc("id")
    .pluck("label");
assert(
    JSON.stringify(aliasedPluck) === '["item-1",null,"item-3"]',
    `aliased pluck failed: ${JSON.stringify(aliasedPluck)}`,
);

const aliasedValue = await db
    .from("items")
    .select({ total: func("COUNT", "*") })
    .value("total");
assert(aliasedValue === 1500, `aliased count value() failed: ${aliasedValue}`);

const distinctPluck = await db
    .from("items")
    .select("cat")
    .distinct()
    .orderAsc("cat")
    .pluck("cat");
assert(
    JSON.stringify(distinctPluck) === '["c0","c1","c2","c3","c4"]',
    `distinct pluck failed: ${JSON.stringify(distinctPluck)}`,
);

const unionPluck = await db
    .from("items")
    .select("id")
    .where("id", 10)
    .union(select("items").select("id").where("id", 20))
    .orderAsc("id")
    .pluck("id");
assert(JSON.stringify(unionPluck) === "[10,20]", `union pluck failed: ${JSON.stringify(unionPluck)}`);

const unionValue = await db
    .from("items")
    .select("id")
    .where("id", 42)
    .union(select("items").select("id").where("id", 42))
    .value("id");
assert(unionValue === 42, `union value failed: ${unionValue}`);

const missingValue = await db.from("items").where("id", -1).value("name");
const sqlNullValue = await db.from("items").where("id", 2).value("name");
assert(missingValue === null && sqlNullValue === null, "value() null contract mismatch");

// count() error code must be INVALID_PARAM when combined with projection / distinct / limit
await expectDbError(
    () => db.from("items").select("id").count(),
    "INVALID_PARAM",
    "count() with explicit select",
);
await expectDbError(
    () => db.from("items").distinct().count(),
    "INVALID_PARAM",
    "count() with distinct",
);

// options() merging across builder.options() and db.run / execute / query / queryOne
const limited = select("items").select("id").orderAsc("id").limit(8).options({ maxRows: 5 });
const mergeOverflowErr = await expectDbError(
    () => db.query(limited, { maxBytes: 1024 * 1024 }),
    "DATABASE",
    "db.query preserves builder maxRows when call opts only set maxBytes",
);
assert(
    mergeOverflowErr.databaseKind === "Overflow",
    `expected Overflow databaseKind, got ${mergeOverflowErr.databaseKind}`,
);
const overridingLimit = await db.query(limited, { maxRows: 10 });
assert(overridingLimit.length === 8, "explicit call option overrides builder maxRows");

const oneWithBuilderOpts = await db.queryOne(
    select("items").select("id").where("id", 5).options({ maxBytes: 65536, maxRows: 1 }),
);
assert(oneWithBuilderOpts && oneWithBuilderOpts.id === 5, "queryOne preserves builder options");

// queryOne preserves timeoutMs from builder.options() (rejected as Unsupported by SQLite)
const oneTimeoutErr = await expectDbError(
    () => db.queryOne(select("items").select("id").where("id", 5).options({ timeoutMs: 5000 })),
    "DATABASE",
    "queryOne preserves builder timeoutMs",
);
assert(
    oneTimeoutErr.databaseKind === "Unsupported",
    `expected Unsupported databaseKind, got ${oneTimeoutErr.databaseKind}`,
);
"##,
    );
}

#[test]
fn savepoint_concurrency_rollback_poison_and_v8_hardening_regressions() {
    run_script(
        "security_savepoints.js",
        r##"
import {
    DbError,
    col,
    open,
    openSqlite,
    select,
    sql,
    table,
} from "vael:db";

function assert(cond, msg) {
    if (!cond) throw new Error(msg);
}

async function expectDbError(fn, expectedCode, label) {
    try {
        await fn();
    } catch (err) {
        if (!(err instanceof DbError)) {
            throw new Error(`${label}: expected DbError, got ${String(err)}`);
        }
        if (err.code !== expectedCode) {
            throw new Error(`${label}: expected ${expectedCode}, got ${err.code} (${err.message})`);
        }
        return err;
    }
    throw new Error(`${label}: expected failure`);
}

await using db = await openSqlite(":memory:");
await db.execute("CREATE TABLE log (id INTEGER PRIMARY KEY, note TEXT NOT NULL)");

// 1. Concurrent overlapping tx.savepoint() on same tx must fail closed ("SQL"),
// while sequential & nested savepoints work, and await using tx does not throw.
let releaseHold;
const hold = new Promise((r) => {
    releaseHold = r;
});
await db.transaction(async (tx) => {
    await using _scopedTx = tx;
    const p1 = tx.savepoint("sp_a", async (sp) => {
        await sp.insertInto("log").values({ id: 1, note: "first" }).execute();
        // Nested savepoint inside active child sp MUST succeed
        await sp.savepoint("sp_nested", async (inner) => {
            await inner.insertInto("log").values({ id: 2, note: "nested" }).execute();
        });
        await hold;
    });
    // Yield one microtask so sp_a is active, then try concurrent overlapping tx.savepoint()
    await Promise.resolve();
    const p2Err = await expectDbError(
        () => tx.savepoint("sp_b", async () => {}),
        "SQL",
        "concurrent overlapping tx.savepoint()",
    );
    assert(p2Err.code === "SQL", "concurrent savepoint code");
    releaseHold();
    await p1;
    // Sequential savepoint after sp_a finishes MUST succeed
    await tx.savepoint("sp_seq", async (sp) => {
        await sp.insertInto("log").values({ id: 3, note: "sequential" }).execute();
    });
});
const rowsAfterSp = await db.from("log").orderAsc("id").all();
assert(rowsAfterSp.length === 3, `expected 3 committed rows, got ${rowsAfterSp.length}`);

// 2. Thrown error inside savepoint rolls back ONLY savepoint work while preserving outer tx work
await db.transaction(async (tx) => {
    await tx.insertInto("log").values({ id: 98, note: "outer_survives" }).execute();
    let spErr = null;
    try {
        await tx.savepoint("sp_rollback_only", async (sp) => {
            await sp.insertInto("log").values({ id: 99, note: "must_be_rolled_back" }).execute();
            throw new Error("rollback inner savepoint only");
        });
    } catch (err) {
        spErr = err;
    }
    if (!spErr || spErr.message !== "rollback inner savepoint only") {
        throw new Error(`expected inner savepoint error, got ${spErr}`);
    }
});
const outerSurvives = await db.from("log").where("id", 98).first();
const innerRolledBack = await db.from("log").where("id", 99).first();
assert(outerSurvives && outerSurvives.note === "outer_survives", "outer tx insert lost");
assert(innerRolledBack === null, "rolled-back savepoint work committed!");

// 3. WeakMap branding rejects forged __vaelDbKind objects
const spoofed = [
    ["SelectBuilder", { __vaelDbKind: "SelectBuilder", ast: { kind: "select" }, params: [] }],
    ["SqlFragment", { __vaelDbKind: "SqlFragment", segments: [{ kind: "text", text: "1" }] }],
    ["DbColumnRef", { __vaelDbKind: "DbColumnRef", column: "id" }],
    ["DbExpr", { __vaelDbKind: "DbExpr", kind: "col", column: "id" }],
    ["DbTableRef", { __vaelDbKind: "DbTableRef", table: "log" }],
    ["DbTypedParam", { __vaelDbKind: "DbTypedParam", dbType: "uuid", value: "00000000-0000-0000-0000-000000000000" }],
];
for (const [label, fake] of spoofed) {
    await expectDbError(
        () => db.from("log").select("id").where("id", "=", fake).toSql(),
        "INVALID_PARAM",
        `WeakMap reject spoofed ${label} in where()`,
    );
}
let querySpoofErr = null;
try {
    await db.query(spoofed[0][1]);
} catch (err) {
    querySpoofErr = err;
}
assert(
    querySpoofErr instanceof TypeError ||
        (querySpoofErr instanceof DbError && querySpoofErr.code === "INVALID_PARAM"),
    `WeakMap reject spoofed SelectBuilder in db.query(): got ${querySpoofErr}`,
);
await expectDbError(
    () => db.sql`SELECT ${spoofed[1][1]}`.all(),
    "INVALID_PARAM",
    "WeakMap reject spoofed SqlFragment in db.sql",
);

// 4. open() rejects Proxy, toJSON, and accessor getters cleanly without running traps
let trapFired = false;
const proxyCfg = new Proxy(
    { driver: "sqlite", database: ":memory:" },
    {
        get() {
            trapFired = true;
            return ":memory:";
        },
        ownKeys() {
            trapFired = true;
            return ["driver", "database"];
        },
    },
);
async function expectConfigOrInvalidParam(fn, label) {
    let caught = null;
    try {
        await fn();
    } catch (err) {
        caught = err;
    }
    if (!(caught instanceof DbError) || (caught.code !== "CONFIG" && caught.code !== "INVALID_PARAM")) {
        throw new Error(`${label}: expected CONFIG/INVALID_PARAM, got ${caught?.code}: ${caught?.message}`);
    }
}
await expectConfigOrInvalidParam(() => open(proxyCfg), "open(Proxy)");
const getterCfg = { driver: "sqlite" };
Object.defineProperty(getterCfg, "database", {
    enumerable: true,
    get() {
        trapFired = true;
        return ":memory:";
    },
});
await expectConfigOrInvalidParam(() => open(getterCfg), "open(getter)");
const toJsonCfg = {
    driver: "sqlite",
    database: ":memory:",
    toJSON() {
        trapFired = true;
        return {};
    },
};
await expectConfigOrInvalidParam(() => open(toJsonCfg), "open(toJSON)");
assert(!trapFired, "open() must not invoke Proxy/getter/toJSON traps");

// 5. orderBy() rejects Proxy, getter, and unknown option keys
await expectDbError(
    () => select("log").orderAsc("id", new Proxy({}, { get() { trapFired = true; } })),
    "INVALID_PARAM",
    "orderAsc(Proxy)",
);
const getterOpts = {};
Object.defineProperty(getterOpts, "nulls", {
    enumerable: true,
    get() {
        trapFired = true;
        return "first";
    },
});
await expectDbError(() => select("log").orderAsc("id", getterOpts), "INVALID_PARAM", "orderAsc(getter)");
await expectDbError(() => select("log").orderAsc("id", { unknownKey: true }), "INVALID_PARAM", "orderAsc(unknownKey)");
assert(!trapFired, "orderAsc must not invoke Proxy/getter traps");

// 6. Array.prototype tamper resilience (sparse/iterator/index getters bypassed)
let arrayHookFired = false;
const origIter = Array.prototype[Symbol.iterator];
Object.defineProperty(Array.prototype, Symbol.iterator, {
    configurable: true,
    value() {
        arrayHookFired = true;
        return [].values();
    },
});
try {
    const res = await db.from("log").select("id").where((eb) => eb.in("id", [1, 2])).orderAsc("id").pluck("id");
    assert(JSON.stringify(res) === "[1,2]", "dense array read bypassed tampered Array.prototype[Symbol.iterator]");
    assert(!arrayHookFired, "Array.prototype[Symbol.iterator] must not be called");
} finally {
    Object.defineProperty(Array.prototype, Symbol.iterator, {
        configurable: true,
        writable: true,
        enumerable: false,
        value: origIter,
    });
}

// 7. Cumulative Raw-param DoS rejection (> 4,096 total params across multiple Raw fragments)
const manyFrags = [];
const chunk = new Array(110).fill(1);
const placeholders = chunk.map(() => "?").join(",");
for (let i = 0; i < 40; i++) {
    manyFrags.push(sql.raw(`id IN (${placeholders})`, chunk));
}
await expectDbError(
    () => db.from("log").select("id").where(sql`(${sql.join(manyFrags, " OR ")})`).all(),
    "INVALID_PARAM",
    "cumulative Raw-param DoS > 4096",
);

// 8. sanity verify col/table builders unaffected
assert(
    select(table("log")).toSql("sqlite").sql === 'SELECT * FROM "log"' &&
        col("id").column === "id",
    "table/col baseline",
);
"##,
    );
}
