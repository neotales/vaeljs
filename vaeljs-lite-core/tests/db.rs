//! Integration tests for `vael:db` and `vael:db/migrate` on `vaeljs-lite-core`
//! (opt-in `vael-db` feature).

#![cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]

use vaeljs_lite_core::{HostValue, Runtime, RuntimeOptions};

#[test]
fn sqlite_memory_and_file_queries_builder_types_and_transactions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_file = dir.path().join("app.sqlite");
    let db_file_str = db_file.to_str().expect("utf8 path").replace('\\', "/");

    let mut rt = Runtime::new().expect("runtime");
    let script = format!(
        r#"
import {{
    open, openSqlite, sql, table, col, select, insertInto, update, deleteFrom, DbError
}} from "vael:db";

// 1. Vael built-in reflection matches ESM exports.
const viaVael = Vael.getBuiltInModule("vael:db");
if (!viaVael || viaVael.openSqlite !== openSqlite || !Vael.getBuiltInModulesList().includes("vael:db")) {{
    throw new Error("vael:db reflection mismatch");
}}

// 2. Open :memory: SQLite, DDL, parameterized execute/query/queryOne, BigInt > MAX_SAFE_INTEGER, Uint8Array blob.
const db = await openSqlite(":memory:");
await db.execute(`
    CREATE TABLE users (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL,
        big_id INTEGER NOT NULL,
        avatar BLOB
    )
`);
await db.execute(`
    CREATE TABLE posts (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        user_id INTEGER NOT NULL,
        title TEXT NOT NULL
    )
`);

const bigVal = 9007199254740993n;
const blob = new Uint8Array([10, 20, 30, 40]);
const ins = await db.execute(
    "INSERT INTO users (name, big_id, avatar) VALUES (?, ?, ?)",
    ["Alice", bigVal, blob]
);
if (ins.rowsAffected !== 1) {{
    throw new Error(`expected 1 inserted row, got ${{JSON.stringify(ins)}}`);
}}

const row = await db.queryOne("SELECT id, name, big_id, avatar FROM users WHERE name = @name", {{ name: "Alice" }});
if (!row || row.name !== "Alice" || row.big_id !== bigVal) {{
    throw new Error(`unexpected user row: ${{JSON.stringify(row, (_, v) => typeof v === "bigint" ? v.toString() : v)}}`);
}}
if (!(row.avatar instanceof Uint8Array) || row.avatar.length !== 4 || row.avatar[3] !== 40) {{
    throw new Error("avatar blob roundtrip failed");
}}

// 3. Tagged `db.sql` & fluent query builder (insertInto / select / join / update / deleteFrom / returning).
const Users = table("users");
const Posts = table("posts");

const insertedUsers = await db.query(
    insertInto(Users)
        .values({{ name: "Bob", big_id: 42 }})
        .returning(col("id"), col("name"))
);
if (insertedUsers.length !== 1 || insertedUsers[0].name !== "Bob") {{
    throw new Error(`insertInto returning failed: ${{JSON.stringify(insertedUsers)}}`);
}}

const bobId = insertedUsers[0].id;
await db.execute(sql`INSERT INTO posts (user_id, title) VALUES (${{bobId}}, ${{"Hello Fluent"}})`);

const joined = await db.query(
    select(Users)
        .select(col("users", "name"), col("posts", "title"))
        .join(Posts, sql`${{col("posts", "user_id")}} = ${{col("users", "id")}}`)
        .where(sql`${{col("users", "id")}} = ${{bobId}}`)
);
if (joined.length !== 1 || joined[0].name !== "Bob" || joined[0].title !== "Hello Fluent") {{
    throw new Error(`fluent select+join failed: ${{JSON.stringify(joined)}}`);
}}

const updated = await db.query(
    update(Users)
        .set({{ name: "Robert" }})
        .where(sql`${{col("id")}} = ${{bobId}}`)
        .returning(col("name"))
);
if (updated.length !== 1 || updated[0].name !== "Robert") {{
    throw new Error(`fluent update returning failed: ${{JSON.stringify(updated)}}`);
}}

const deleted = await db.query(
    deleteFrom(Users)
        .where(sql`${{col("id")}} = ${{bobId}}`)
        .returning(col("name"))
);
if (deleted.length !== 1 || deleted[0].name !== "Robert") {{
    throw new Error(`fluent deleteFrom returning failed: ${{JSON.stringify(deleted)}}`);
}}

// 4. Transactions: commit, rollback on error, and savepoints (commit + rollback).
// Savepoint callbacks use the child handle: parent-handle operations queue
// behind the savepoint's scope slot, so awaiting one inside the callback
// would self-deadlock.
await db.transaction(async (tx) => {{
    await tx.execute("INSERT INTO posts (user_id, title) VALUES (?, ?)", [1, "Outer"]);
    await tx.savepoint("sp_ok", async (sp) => {{
        await sp.execute("INSERT INTO posts (user_id, title) VALUES (?, ?)", [1, "SavepointKept"]);
    }});
    try {{
        await tx.savepoint("sp_fail", async (sp) => {{
            await sp.execute("INSERT INTO posts (user_id, title) VALUES (?, ?)", [1, "InnerRolledBack"]);
            throw new Error("abort inner savepoint");
        }});
        throw new Error("inner savepoint error did not propagate");
    }} catch (err) {{
        if (!String(err.message).includes("abort inner savepoint")) throw err;
    }}
    await tx.execute("INSERT INTO posts (user_id, title) VALUES (?, ?)", [1, "OuterKept"]);
}});

try {{
    await db.transaction(async (tx) => {{
        await tx.execute("INSERT INTO posts (user_id, title) VALUES (?, ?)", [1, "ShouldNeverCommit"]);
        throw new Error("rollback outer");
    }});
}} catch (_) {{}}

const finalPosts = await db.query("SELECT title FROM posts ORDER BY id");
const titles = finalPosts.map((r) => r.title);
if (JSON.stringify(titles) !== JSON.stringify(["Hello Fluent", "Outer", "SavepointKept", "OuterKept"])) {{
    throw new Error(`transaction/savepoint mismatch: ${{JSON.stringify(titles)}}`);
}}
await db.close();

// 5. File-backed SQLite persistence.
const fileDb1 = await openSqlite({db_file_json});
await fileDb1.execute("CREATE TABLE kv (k TEXT PRIMARY KEY, v TEXT NOT NULL)");
await fileDb1.execute("INSERT INTO kv (k, v) VALUES ('env', 'lite')");
await fileDb1.close();

const fileDb2 = await openSqlite({db_file_json});
const kvRow = await fileDb2.queryOne("SELECT v FROM kv WHERE k = 'env'");
if (!kvRow || kvRow.v !== "lite") {{
    throw new Error("file-backed SQLite did not persist across close/reopen");
}}
await fileDb2.close();

// 6. Disabled network driver returns DbError with code DRIVER_UNAVAILABLE.
let unavailCode = null;
try {{
    await open({{ driver: "postgres", host: "localhost", port: 5432, database: "test", user: "u" }});
}} catch (err) {{
    if (!(err instanceof DbError)) throw new Error("expected DbError instance");
    unavailCode = err.code;
}}
if (!{postgres_enabled} && unavailCode !== "DRIVER_UNAVAILABLE") {{
    throw new Error(`expected DRIVER_UNAVAILABLE for disabled postgres driver, got ${{unavailCode}}`);
}}
"#,
        db_file_json = serde_json::to_string(&db_file_str).expect("json"),
        postgres_enabled = cfg!(feature = "vael-db-postgres"),
    );

    rt.run_source("db_e2e.js", &script).expect("db e2e");
}

#[test]
fn migrate_lifecycle_and_shared_tokio_handle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mig_dir = dir.path().join("migrations");
    std::fs::create_dir_all(&mig_dir).expect("create migrations dir");
    std::fs::write(
        mig_dir.join("0001_create_items.up.sql"),
        "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL);",
    )
    .expect("write up 1");
    std::fs::write(
        mig_dir.join("0001_create_items.down.sql"),
        "DROP TABLE items;",
    )
    .expect("write down 1");
    std::fs::write(
        mig_dir.join("0002_seed_items.up.sql"),
        "INSERT INTO items (id, label) VALUES (1, 'alpha'), (2, 'beta');",
    )
    .expect("write up 2");
    std::fs::write(
        mig_dir.join("0002_seed_items.down.sql"),
        "DELETE FROM items WHERE id IN (1, 2);",
    )
    .expect("write down 2");

    let db_path = dir.path().join("migrate.sqlite");
    let mig_dir_json = serde_json::to_string(mig_dir.to_str().expect("utf8")).expect("json");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8")).expect("json");

    let tokio_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    let mut rt =
        Runtime::with_options(RuntimeOptions::new().with_tokio_handle(tokio_rt.handle().clone()))
            .expect("runtime with tokio handle");

    let js = format!(
        r#"
import {{ openSqlite }} from "vael:db";
import {{ loadMigrations, status, plan, up, down, verify }} from "vael:db/migrate";

export async function runMigrations() {{
    const db = await openSqlite({db_path_json});
    const loaded = await loadMigrations({mig_dir_json});
    if (loaded.length !== 2) throw new Error(`expected 2 migrations, got ${{loaded.length}}`);

    const st0 = await status(db, loaded);
    if (st0.pending.length !== 2 || st0.applied.length !== 0) {{
        throw new Error(`unexpected initial status: ${{JSON.stringify(st0)}}`);
    }}

    const pUp = await plan(db, loaded, {{ direction: "up" }});
    if (pUp.steps.length !== 2) throw new Error(`unexpected plan: ${{JSON.stringify(pUp)}}`);

    const applied = await up(db, loaded);
    if (applied.appliedCount !== 2 || applied.currentVersion !== 2) {{
        throw new Error(`unexpected up result: ${{JSON.stringify(applied)}}`);
    }}

    const verified = await verify(loaded, db);
    if (!verified.valid || verified.appliedCount !== 2 || verified.pendingCount !== 0) {{
        throw new Error(`verify failed: ${{JSON.stringify(verified)}}`);
    }}

    const rows = await db.query("SELECT id, label FROM items ORDER BY id");
    if (rows.length !== 2 || rows[1].label !== "beta") {{
        throw new Error(`unexpected seeded rows: ${{JSON.stringify(rows)}}`);
    }}

    const rolled = await down(db, loaded, {{ step: 1 }});
    if (rolled.appliedCount !== 1 || rolled.direction !== "down" || rolled.currentVersion !== 1) {{
        throw new Error(`unexpected down result: ${{JSON.stringify(rolled)}}`);
    }}

    const afterDown = await db.query("SELECT id FROM items");
    if (afterDown.length !== 0) throw new Error("expected 0 items after down(1)");

    await db.close();
    return verified.valid;
}}
"#
    );

    tokio_rt.block_on(async {
        let loaded = rt
            .load_source_async("migrate_test.js", &js)
            .await
            .expect("load migrate module");
        let res = rt
            .call_export_async(&loaded, "runMigrations", vec![])
            .await
            .expect("runMigrations");
        assert_eq!(res, HostValue::Bool(true));
    });
    tokio_rt.block_on(async {
        drop(rt);
    });
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_denies_vael_db_and_omits_from_reflection() {
    let mut files = std::collections::BTreeMap::new();
    files.insert(
        "/check_reflection.js".to_owned(),
        br#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:db") || list.includes("vael:db/migrate")) {
    throw new Error("vael:db leaked into Vael.getBuiltInModulesList in virtual-fs mode");
}
if (Vael.getBuiltInModule("vael:db") !== undefined || Vael.getBuiltInModule("vael:db/migrate") !== undefined) {
    throw new Error("vael:db leaked into Vael.getBuiltInModule in virtual-fs mode");
}
"#
        .to_vec(),
    );
    files.insert("/try_db.js".to_owned(), br#"import "vael:db";"#.to_vec());
    files.insert(
        "/try_migrate.js".to_owned(),
        br#"import "vael:db/migrate";"#.to_vec(),
    );

    let mut rt_refl = Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files.clone()))
        .expect("vfs runtime");
    rt_refl
        .run_virtual_file("/check_reflection.js")
        .expect("reflection check");

    for entry in ["/try_db.js", "/try_migrate.js"] {
        let mut rt = Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files.clone()))
            .expect("vfs runtime");
        let err = rt
            .run_virtual_file(entry)
            .expect_err("importing vael:db* in virtual-fs must fail");
        let msg = err.to_string();
        assert!(
            msg.contains("not available in virtual-fs mode"),
            "unexpected error for {entry}: {msg}"
        );
    }
}

#[test]
fn db_rollback_on_drop_nested_savepoints_poisoned_tx_async_dispose_and_negative_migrate() {
    let dir = tempfile::tempdir().expect("tempdir");
    let drop_db = dir.path().join("drop_rollback.sqlite");
    let drop_db_json = serde_json::to_string(drop_db.to_str().expect("utf8")).expect("json");

    // 1. Rollback-on-drop: uncommitted transaction is rolled back when Runtime drops.
    {
        let mut rt_setup = Runtime::new().expect("setup runtime");
        rt_setup
            .run_source(
                "setup.js",
                &format!(
                    r#"
import {{ openSqlite }} from "vael:db";
const db = await openSqlite({drop_db_json});
await db.execute("CREATE TABLE items (label TEXT NOT NULL)");
await db.execute("INSERT INTO items (label) VALUES ('committed')");
await db.close();
"#
                ),
            )
            .expect("setup db");
    }
    {
        let mut rt_drop = Runtime::new().expect("drop runtime");
        let loaded = rt_drop
            .load_source(
                "uncommitted.js",
                &format!(
                    r#"
import {{ openSqlite }} from "vael:db";
const db = await openSqlite({drop_db_json});
export function startPendingTx() {{
    // Intentionally leave transaction pending across drop.
    db.transaction(async (tx) => {{
        await tx.execute("INSERT INTO items (label) VALUES ('uncommitted')");
        await new Promise(() => {{}});
    }}).catch(() => {{}});
    return "started";
}}
"#
                ),
            )
            .expect("load uncommitted");
        assert_eq!(
            rt_drop
                .call_export(&loaded, "startPendingTx", vec![])
                .expect("startPendingTx"),
            HostValue::String("started".to_owned())
        );
        // Pump microtasks once so the transaction actor executes the INSERT before drop.
        rt_drop
            .load_source("pump.js", "await Promise.resolve();")
            .expect("pump");
    }
    {
        let mut rt_verify = Runtime::new().expect("verify runtime");
        rt_verify
            .run_source(
                "verify_drop.js",
                &format!(
                    r#"
import {{ openSqlite }} from "vael:db";
const db = await openSqlite({drop_db_json});
const rows = await db.query("SELECT label FROM items ORDER BY label");
await db.close();
if (rows.length !== 1 || rows[0].label !== "committed") {{
    throw new Error(`uncommitted row leaked across drop: ${{JSON.stringify(rows)}}`);
}}
"#
                ),
            )
            .expect("verify rollback on drop");
    }

    // 2. Nested 3-level savepoints, poisoned/closed tx error, [Symbol.asyncDispose], and DRIVER_UNAVAILABLE.
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_qa.js",
        &format!(
            r#"
import {{ open, openSqlite, DbError }} from "vael:db";

// [Symbol.asyncDispose] closes handle cleanly
let disposed = null;
{{
    await using scoped = await openSqlite(":memory:");
    disposed = scoped;
    if (typeof scoped[Symbol.asyncDispose] !== "function") {{
        throw new Error("missing Symbol.asyncDispose on Database");
    }}
    const row = await scoped.queryOne("SELECT 7 AS v");
    if (!row || row.v !== 7) throw new Error("scoped query failed");
}}
let closedAfterDispose = null;
try {{
    await disposed.query("SELECT 1");
}} catch (err) {{
    closedAfterDispose = err;
}}
if (!(closedAfterDispose instanceof DbError) || closedAfterDispose.code !== "CLOSED") {{
    throw new Error(`expected CLOSED after asyncDispose, got ${{closedAfterDispose}}`);
}}

// 3-level nested savepoints & leaked/poisoned tx handle error
const db = await openSqlite(":memory:");
await db.execute("CREATE TABLE log (note TEXT NOT NULL)");
let leakedTx = null;
await db.transaction(async (tx) => {{
    leakedTx = tx;
    await tx.execute("INSERT INTO log (note) VALUES ('outer')");
    await tx.savepoint("sp1", async (sp1) => {{
        await sp1.execute("INSERT INTO log (note) VALUES ('sp1-keep')");
        try {{
            await sp1.savepoint("sp2", async (sp2) => {{
                await sp2.execute("INSERT INTO log (note) VALUES ('sp2-drop')");
                await sp2.savepoint("sp3", async (sp3) => {{
                    await sp3.execute("INSERT INTO log (note) VALUES ('sp3-drop')");
                }});
                throw new Error("abort sp2");
            }});
            throw new Error("sp2 did not throw");
        }} catch (err) {{
            if (!String(err.message).includes("abort sp2")) throw err;
        }}
    }});
}});
const logRows = await db.query("SELECT note FROM log ORDER BY rowid");
const notes = logRows.map((r) => r.note);
if (JSON.stringify(notes) !== JSON.stringify(["outer", "sp1-keep"])) {{
    throw new Error(`nested savepoints mismatch: ${{JSON.stringify(notes)}}`);
}}

// Using leaked tx handle after transaction completion must fail with CLOSED.
let poisonedErr = null;
try {{
    await leakedTx.execute("INSERT INTO log (note) VALUES ('after-tx')");
}} catch (err) {{
    poisonedErr = err;
}}
if (!(poisonedErr instanceof DbError) || poisonedErr.code !== "CLOSED") {{
    throw new Error(`expected CLOSED on poisoned tx handle, got ${{poisonedErr}}`);
}}
await db.close();

// Disabled network drivers report DRIVER_UNAVAILABLE without leaking secrets.
const checks = [
    ["postgres", {pg_enabled}],
    ["mysql", {mysql_enabled}],
    ["mariadb", {mariadb_enabled}],
    ["mssql", {mssql_enabled}],
];
for (const [driver, enabled] of checks) {{
    if (enabled) continue;
    let err = null;
    try {{
        await open({{ driver, host: "secret.internal", database: "app", user: "admin", password: "pw" }});
    }} catch (e) {{
        err = e;
    }}
    if (!(err instanceof DbError) || err.code !== "DRIVER_UNAVAILABLE") {{
        throw new Error(`${{driver}}: expected DRIVER_UNAVAILABLE, got ${{err && err.code}}`);
    }}
    if (err.message.includes("secret.internal") || err.message.includes("pw")) {{
        throw new Error(`${{driver}}: error leaked credentials`);
    }}
}}
"#,
            pg_enabled = cfg!(feature = "vael-db-postgres"),
            mysql_enabled = cfg!(feature = "vael-db-mysql"),
            mariadb_enabled = cfg!(feature = "vael-db-mariadb"),
            mssql_enabled = cfg!(feature = "vael-db-mssql"),
        ),
    )
    .expect("db QA checks");

    // 3. Negative vael:db/migrate cases (missing dir, invalid migration filename, checksum mismatch).
    let missing_dir = dir.path().join("does_not_exist");
    let bad_mig_dir = dir.path().join("bad_migrations");
    std::fs::create_dir_all(&bad_mig_dir).expect("bad_mig_dir");
    std::fs::write(bad_mig_dir.join("not_a_migration.sql"), "SELECT 1;")
        .expect("write invalid migration");

    let ok_mig_dir = dir.path().join("ok_migrations");
    std::fs::create_dir_all(&ok_mig_dir).expect("ok_mig_dir");
    std::fs::write(
        ok_mig_dir.join("0001_init.up.sql"),
        "CREATE TABLE m (id INTEGER PRIMARY KEY);",
    )
    .expect("write init.up.sql");
    std::fs::write(ok_mig_dir.join("0001_init.down.sql"), "DROP TABLE m;")
        .expect("write init.down.sql");

    let mig_db = dir.path().join("neg_migrate.sqlite");
    let mut rt_mig = Runtime::new().expect("migrate neg runtime");
    rt_mig
        .run_source(
            "migrate_negative.js",
            &format!(
                r#"
import {{ openSqlite, DbError }} from "vael:db";
import {{ loadMigrations, up, verify }} from "vael:db/migrate";

async function expectDbErr(fn, label) {{
    try {{
        await fn();
    }} catch (err) {{
        if (!(err instanceof DbError)) {{
            throw new Error(`${{label}}: expected DbError, got ${{err}}`);
        }}
        return err;
    }}
    throw new Error(`${{label}}: expected failure`);
}}

await expectDbErr(() => loadMigrations({missing_json}), "missing dir");
await expectDbErr(() => loadMigrations({bad_json}), "invalid migration file");

const db = await openSqlite({mig_db_json});
const loaded = await loadMigrations({ok_json});
await up(db, loaded);

// Tamper with checksum/SQL -> verify must report valid: false or throw DbError.
const tampered = [{{ ...loaded[0], upSql: "CREATE TABLE m (id TEXT PRIMARY KEY);", checksum: "0000" }}];
let verifyFailed = false;
try {{
    const res = await verify(tampered, db);
    if (!res.valid) verifyFailed = true;
}} catch (err) {{
    if (err instanceof DbError) verifyFailed = true;
    else throw err;
}}
if (!verifyFailed) {{
    throw new Error("tampered migration passed verify()");
}}
await db.close();
"#,
                missing_json =
                    serde_json::to_string(missing_dir.to_str().expect("utf8")).expect("json"),
                bad_json =
                    serde_json::to_string(bad_mig_dir.to_str().expect("utf8")).expect("json"),
                ok_json = serde_json::to_string(ok_mig_dir.to_str().expect("utf8")).expect("json"),
                mig_db_json = serde_json::to_string(mig_db.to_str().expect("utf8")).expect("json"),
            ),
        )
        .expect("negative migrate checks");
}

#[test]
fn audit_batch_3c_db_regressions_lite() {
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "audit_batch_3c_db.js",
        r#"
import { DbError, open, openSqlite, select, sql, table } from "vael:db";
import { status } from "vael:db/migrate";

async function expectErr(fn, code, label) {
    try {
        await fn();
    } catch (err) {
        if (!(err instanceof DbError) || err.code !== code) {
            throw new Error(`${label}: expected DbError ${code}, got ${err && err.code} (${err && err.message})`);
        }
        return err;
    }
    throw new Error(`${label}: expected ${code} rejection`);
}

// DB-01 / DB-12 / DB-13.
await expectErr(() => status("éééé", "./migrations"), "CONFIG", "DB-01");
const structuralErr = await expectErr(
    () => status({ dialect: "sqlite", async close() {} }, "./migrations"),
    "INVALID_PARAM",
    "DB-12",
);
if (!/Database handle/.test(structuralErr.message)) throw new Error(`DB-12 message: ${structuralErr.message}`);
const openErr = await expectErr(() => open("sqlite::memory:"), "CONFIG", "DB-13");
if (!/DSN/.test(openErr.message)) throw new Error(`DB-13 message: ${openErr.message}`);

// DB-08 / DB-17 rendering.
if (!select("t").where({ name: null }).toSql("postgres").sql.includes("IS NULL")) {
    throw new Error("DB-08 where({col:null}) must render IS NULL");
}
const aliased = sql`SELECT * FROM ${table("users", { as: "u" })}`.toSql("sqlite").sql;
if (aliased !== 'SELECT * FROM "users" AS "u"') throw new Error(`DB-17 alias lost: ${aliased}`);

const db = await openSqlite(":memory:");
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL)");

// DB-09.
const execErr = await expectErr(() => db.execute("SELECT 1"), "DATABASE", "DB-09");
if (execErr.databaseKind !== "InvalidArgument") throw new Error(`DB-09 databaseKind: ${execErr.databaseKind}`);

// DB-07 + DB-06.
await db.execute("INSERT INTO t (id, email) VALUES (1, 'a@x')");
await db.transaction(async (tx) => {
    const dupErr = await expectErr(
        () => tx.execute("INSERT INTO t (id, email) VALUES (2, 'a@x')"),
        "DATABASE",
        "DB-07 duplicate",
    );
    if (dupErr.constraintKind !== "Unique") throw new Error(`DB-07 constraintKind: ${dupErr.constraintKind}`);
    const reentrant = await expectErr(() => db.query("SELECT 1"), "SQL", "DB-06");
    if (reentrant.reason !== "ReentrantPoolAccess") throw new Error(`DB-06 reason: ${reentrant.reason}`);
    await tx.execute("INSERT INTO t (id, email) VALUES (3, 'b@x')");
});
const txRows = await db.query("SELECT id FROM t ORDER BY id");
if (txRows.length !== 2) throw new Error(`DB-07 committed rows: ${JSON.stringify(txRows)}`);

// DB-02 / DB-03.
const bulk = [];
for (let i = 100; i < 1300; i++) bulk.push({ id: i, email: `u${i}@x` });
const inserted = await db.insertInto("t").values(bulk, { chunk: 200 }).execute();
if (inserted.rowsAffected !== 1200) throw new Error(`DB-03 rowsAffected: ${inserted.rowsAffected}`);
const overflowErr = await expectErr(() => db.from("t").all(), "DATABASE", "DB-02");
if (overflowErr.databaseKind !== "Overflow" || overflowErr.reason !== "RowLimitExceeded") {
    throw new Error(`DB-02 overflow metadata: ${overflowErr.databaseKind}/${overflowErr.reason}`);
}
let streamed = 0;
for await (const row of db.from("t").orderBy("id").stream({ batch: 700 })) streamed++;
if (streamed !== 1202) throw new Error(`DB-02 streamed rows: ${streamed}`);

// DB-14 / DB-15.
await expectErr(() => db.run(sql`UPDATE t SET email = 'z' WHERE id = 1`), "INVALID_PARAM", "DB-14");
await expectErr(
    () => db.query("SELECT id FROM t WHERE id = @id", { id: 1, extra: 2 }),
    "PARAMETER",
    "DB-15 strict",
);
const ignored = await db.query(
    "SELECT id FROM t WHERE id = @id",
    { id: 1, extra: 2 },
    { unusedParams: "ignore" },
);
if (ignored.length !== 1) throw new Error("DB-15 ignore unused failed");

await db.close();
await db.close();
"#,
    )
    .expect("audit batch 3c db regressions (lite)");
}

#[test]
fn promise_poison_before_first_import_cannot_affect_vael_db() {
    // R6 (Lite): `db.js` must receive bootstrap-captured intrinsics
    // (Promise, Uint8Array, Date, internal-slot getters,
    // Reflect.apply, ...) through the Lite `boot` host bag captured
    // at runtime creation. Mutating Promise statics / the prototype
    // hook / species BEFORE the first dynamic import in a fresh
    // runtime must not change `vael:db` behavior.
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_promise_poison.js",
        r##"
const originalResolve = Promise.resolve;
const originalThen = Promise.prototype.then;
const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
Promise.resolve = () => {
    throw new Error("poisoned Promise.resolve");
};
Object.defineProperty(Promise.prototype, "then", {
    configurable: true,
    writable: true,
    value: function () {
        throw new Error("poisoned Promise.prototype.then");
    },
});
Object.defineProperty(Promise, Symbol.species, {
    configurable: true,
    get() {
        return class PoisonedPromise extends Promise {};
    },
});
let db = null;
let committedCount = 0;
try {
    const mod = await import("vael:db");
    if (typeof mod.openSqlite !== "function" || typeof mod.sql !== "function") {
        throw new Error("vael:db exports missing under Promise poison");
    }
    // Engine-level promise assimilation of host op promises
    // legitimately consults the species constructor; restore just
    // that hook, then exercise vael:db with resolve/then still
    // poisoned (the bootstrap-captured intrinsics must carry it).
    if (speciesDesc !== undefined) {
        Object.defineProperty(Promise, Symbol.species, speciesDesc);
    } else {
        delete Promise[Symbol.species];
    }
    db = await mod.openSqlite(":memory:");
    await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, body BLOB)");
    await db.transaction(async (tx) => {
        await tx.execute("INSERT INTO items (id, body) VALUES (?, ?)", [1, new Uint8Array([65, 66])]);
        await tx.execute("INSERT INTO items (id, body) VALUES (?, ?)", [2, new Uint8Array([67, 68])]);
        const inside = await tx.query("SELECT COUNT(*) AS n FROM items");
        committedCount = Number(inside[0].n);
    });
    if (committedCount !== 2) {
        throw new Error(`expected 2 rows inside tx under Promise poison, got ${committedCount}`);
    }
} finally {
    Promise.resolve = originalResolve;
    Object.defineProperty(Promise.prototype, "then", {
        configurable: true,
        writable: true,
        value: originalThen,
    });
    if (speciesDesc !== undefined) {
        Object.defineProperty(Promise, Symbol.species, speciesDesc);
    } else {
        delete Promise[Symbol.species];
    }
}
if (db !== null) {
    const rows = await db.query("SELECT body FROM items ORDER BY id");
    if (rows.length !== 2 || Array.from(rows[1].body).join(",") !== "67,68") {
        throw new Error(`expected committed rows under Promise poison, got ${rows.length}`);
    }
    await db.close();
}
"##,
    )
    .expect("promise poison before first import (lite)");
}

#[test]
fn concurrent_tx_ops_survive_promise_poison_pump_scope() {
    // R7 (Lite): the tx scope owns its pump loop (`pumpScope`), so
    // concurrent queued operations settle through the pump even
    // when `Promise.resolve`/`Promise.prototype.then` are poisoned
    // before the first import.
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_concurrent_promise_poison.js",
        r##"
const originalResolve = Promise.resolve;
const originalThen = Promise.prototype.then;
const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
Promise.resolve = () => {
    throw new Error("poisoned Promise.resolve");
};
Object.defineProperty(Promise.prototype, "then", {
    configurable: true,
    writable: true,
    value: function () {
        throw new Error("poisoned Promise.prototype.then");
    },
});
Object.defineProperty(Promise, Symbol.species, {
    configurable: true,
    get() {
        return class PoisonedPromise extends Promise {};
    },
});
let db = null;
try {
    const mod = await import("vael:db");
    if (typeof mod.openSqlite !== "function") {
        throw new Error("vael:db exports missing under Promise poison");
    }
    if (speciesDesc !== undefined) {
        Object.defineProperty(Promise, Symbol.species, speciesDesc);
    } else {
        delete Promise[Symbol.species];
    }
    db = await mod.openSqlite(":memory:");
    await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
        const p1 = tx.execute("INSERT INTO items (id) VALUES (1)");
        const p2 = tx.execute("INSERT INTO items (id) VALUES (2)");
        const p3 = tx.query("SELECT COUNT(*) AS n FROM items");
        const p4 = tx.execute("INSERT INTO items (id) VALUES (3)");
        const p5 = tx.query("SELECT COUNT(*) AS n FROM items");
        const r1 = await p1;
        const r2 = await p2;
        const r3 = await p3;
        const r4 = await p4;
        const r5 = await p5;
        if (r1.rowsAffected !== 1 || r2.rowsAffected !== 1 || r4.rowsAffected !== 1) {
            throw new Error("concurrent tx writes not all acknowledged under Promise poison");
        }
        if (Number(r3[0].n) !== 2) {
            throw new Error(`queued read must see first two writes, got ${r3[0].n}`);
        }
        if (Number(r5[0].n) !== 3) {
            throw new Error(`queued read must see all writes, got ${r5[0].n}`);
        }
    });
} finally {
    Promise.resolve = originalResolve;
    Object.defineProperty(Promise.prototype, "then", {
        configurable: true,
        writable: true,
        value: originalThen,
    });
    if (speciesDesc !== undefined) {
        Object.defineProperty(Promise, Symbol.species, speciesDesc);
    } else {
        delete Promise[Symbol.species];
    }
}
if (db !== null) {
    const rows = await db.query("SELECT id FROM items ORDER BY id");
    if (rows.length !== 3) {
        throw new Error(`expected 3 committed rows under Promise poison, got ${rows.length}`);
    }
    await db.close();
}
"##,
    )
    .expect("concurrent tx ops under Promise poison (lite)");
}

#[test]
fn get_prototype_of_poison_before_first_import_cannot_affect_vael_db() {
    // R7 (Lite): `db.js` must receive the bootstrap-captured
    // `Object.getPrototypeOf` (`bootObjectGetPrototypeOf` in the
    // Lite `boot` bag) and skip the
    // `Object.getPrototypeOf(Uint8Array.prototype)` lookup entirely
    // when all four bootstrap typed-array getters are present.
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_get_prototype_of_poison.js",
        r##"
const originalGetPrototypeOf = Object.getPrototypeOf;
Object.getPrototypeOf = () => {
    throw new Error("poisoned Object.getPrototypeOf");
};
let db = null;
let committedCount = 0;
try {
    const mod = await import("vael:db");
    if (typeof mod.openSqlite !== "function" || typeof mod.sql !== "function") {
        throw new Error("vael:db exports missing under getPrototypeOf poison");
    }
    db = await mod.openSqlite(":memory:");
    await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, body BLOB)");
    await db.transaction(async (tx) => {
        await tx.execute("INSERT INTO items (id, body) VALUES (?, ?)", [1, new Uint8Array([65, 66])]);
        const inside = await tx.query("SELECT COUNT(*) AS n FROM items");
        committedCount = Number(inside[0].n);
    });
    if (committedCount !== 1) {
        throw new Error(`expected 1 row inside tx under getPrototypeOf poison, got ${committedCount}`);
    }
} finally {
    Object.getPrototypeOf = originalGetPrototypeOf;
}
if (db !== null) {
    const rows = await db.query("SELECT body FROM items ORDER BY id");
    if (rows.length !== 1 || Array.from(rows[0].body).join(",") !== "65,66") {
        throw new Error(`expected committed blob under getPrototypeOf poison, got ${rows.length}`);
    }
    await db.close();
}
"##,
    )
    .expect("getPrototypeOf poison before first import (lite)");
}

#[test]
fn concurrent_tx_ops_survive_poisoned_promise_prototype_constructor() {
    // R8/R9/R11 (Lite): a throwing getter on
    // `Promise.prototype.constructor` must not strand the scope
    // pump or lose a submitted op's acknowledgement. R11 removed
    // the R10 `callUserCallback` global-descriptor swap across
    // caller code/`await`: `transaction()` now invokes the
    // callback DIRECTLY (`await fn(tx)`), so this test installs
    // the throwing getter INSIDE the callback (before any
    // concurrent tx op is submitted), keeps it active throughout
    // submission + settlement of those ops, and restores it in a
    // `finally` BEFORE the async callback returns (Lite tx
    // commands are enqueued synchronously on the JS thread).
    // db.js still pins an own `constructor: dbPromise` on EVERY
    // internal awaited promise (`pinPromise`), so internal
    // awaits never consult the poisoned getter while it is
    // active. The test-side `pinCtor` mirrors that for the
    // user-visible tx op promises it awaits itself.
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_ctor_poison.js",
        r##"
const origCtorDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
const restoreCtor = () => {
    if (origCtorDesc !== undefined) {
        Object.defineProperty(Promise.prototype, "constructor", origCtorDesc);
    } else {
        delete Promise.prototype.constructor;
    }
};
const pinCtor = (p) => {
    Object.defineProperty(p, "constructor", {
        value: Promise,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    return p;
};
const mod = await import("vael:db");
const db = await mod.openSqlite(":memory:");
await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY)");
// R11: the throwing getter is installed INSIDE the transaction
// callback, stays active throughout submission + settlement of
// the concurrent tx ops below, and is restored in `finally`
// BEFORE the async callback returns. The first op is awaited
// BEFORE installation: `await fn(tx)` in `transaction()`
// registers its continuation on the callback's promise at the
// callback's first suspension, and ordinary ECMAScript
// `PromiseResolve` would consult the poisoned getter if it were
// already active at that point — after registration, every
// await left is inside the callback on a pinned promise. db.js
// never swaps the global descriptor across this callback.
let txOutcome = null;
try {
    await db.transaction(async (tx) => {
        const p1 = pinCtor(tx.execute("INSERT INTO items (id) VALUES (1)"));
        const r1 = await p1;
        try {
            Object.defineProperty(Promise.prototype, "constructor", {
                configurable: true,
                get() {
                    throw new Error("poisoned ctor");
                },
            });
            const p2 = pinCtor(tx.execute("INSERT INTO items (id) VALUES (2)"));
            const p3 = pinCtor(tx.query("SELECT COUNT(*) AS n FROM items"));
            const p4 = pinCtor(tx.execute("INSERT INTO items (id) VALUES (3)"));
            const p5 = pinCtor(tx.query("SELECT COUNT(*) AS n FROM items"));
            const r2 = await p2;
            const r3 = await p3;
            const r4 = await p4;
            const r5 = await p5;
            if (r1.rowsAffected !== 1 || r2.rowsAffected !== 1 || r4.rowsAffected !== 1) {
                throw new Error("concurrent tx writes not all acknowledged under ctor poison");
            }
            if (Number(r3[0].n) !== 2) {
                throw new Error(`queued read must see first two writes, got ${r3[0].n}`);
            }
            if (Number(r5[0].n) !== 3) {
                throw new Error(`queued read must see all writes, got ${r5[0].n}`);
            }
        } finally {
            restoreCtor();
        }
    });
    txOutcome = "ok";
} catch (e) {
    txOutcome = String((e && e.message) || e);
} finally {
    restoreCtor();
}
if (txOutcome !== "ok") {
    throw new Error(`concurrent tx ops under ctor poison must settle ok, got ${txOutcome}`);
}
const rows = await db.query("SELECT id FROM items ORDER BY id");
if (rows.length !== 3 || Number(rows[0].id) !== 1 || Number(rows[1].id) !== 2 || Number(rows[2].id) !== 3) {
    throw new Error(`expected FIFO committed rows [1,2,3], got ${JSON.stringify(rows)}`);
}
await db.transaction(async (tx) => {
    await tx.execute("INSERT INTO items (id) VALUES (4)");
});
const rows2 = await db.query("SELECT id FROM items ORDER BY id");
if (rows2.length !== 4) {
    throw new Error(`expected follow-up tx to work after ctor poison (scope not stuck), got ${rows2.length}`);
}
await db.close();
"##,
    )
    .expect("concurrent tx ops under ctor poison (lite)");
}

#[test]
fn caller_callbacks_never_mutate_promise_prototype_constructor_descriptor() {
    // R11 (Lite): `transaction()` / savepoint bodies invoke the
    // caller callback DIRECTLY (`await fn(tx)` / `await fn(sp)`)
    // — db.js never swaps the global
    // `Promise.prototype.constructor` descriptor across caller
    // code or an `await` of it (the deleted R10
    // `callUserCallback`). Phase 1: a callback-installed
    // configurable sentinel descriptor must be observed verbatim
    // at transaction entry, after internal tx ops, inside nested
    // savepoints, and after the transaction settles. Phase 2: a
    // callback-installed NON-configurable descriptor must also
    // survive untouched (native dispatch fails closed INTERNAL
    // rather than overwriting it).
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_ctor_descriptor_regression.js",
        r##"
const origDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
const curDesc = () => Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
const descIs = (d, exp) =>
    d !== undefined && d !== null &&
    d.value === exp.value && d.writable === exp.writable &&
    d.enumerable === exp.enumerable && d.configurable === exp.configurable;
if (!descIs(curDesc(), origDesc)) {
    throw new Error("test precondition: unexpected initial Promise.prototype.constructor descriptor");
}
const mod = await import("vael:db");
const db = await mod.openSqlite(":memory:");
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
// Phase 1: configurable sentinel installed by the callback itself.
const sentinelDesc = { value: Promise, writable: true, enumerable: true, configurable: true };
try {
    await db.transaction(async (tx) => {
        if (!descIs(curDesc(), origDesc)) {
            throw new Error("tx callback entry must observe the untouched descriptor");
        }
        Object.defineProperty(Promise.prototype, "constructor", sentinelDesc);
        await tx.execute("INSERT INTO t (id) VALUES (1)");
        if (!descIs(curDesc(), sentinelDesc)) {
            throw new Error("callback-installed descriptor overwritten during tx.execute");
        }
        await tx.savepoint("sp_r11", async (sp) => {
            if (!descIs(curDesc(), sentinelDesc)) {
                throw new Error("savepoint callback entry must observe the callback-installed descriptor");
            }
            await sp.execute("INSERT INTO t (id) VALUES (2)");
            if (!descIs(curDesc(), sentinelDesc)) {
                throw new Error("callback-installed descriptor overwritten during savepoint execute");
            }
            await sp.savepoint("sp_r11_nested", async (sp2) => {
                if (!descIs(curDesc(), sentinelDesc)) {
                    throw new Error("nested savepoint callback must observe the callback-installed descriptor");
                }
                await sp2.execute("INSERT INTO t (id) VALUES (3)");
            });
            if (!descIs(curDesc(), sentinelDesc)) {
                throw new Error("callback-installed descriptor overwritten after nested savepoint");
            }
        });
        if (!descIs(curDesc(), sentinelDesc)) {
            throw new Error("callback-installed descriptor overwritten after savepoint");
        }
    });
    if (!descIs(curDesc(), sentinelDesc)) {
        throw new Error("db.js overwrote the callback-installed descriptor after transaction");
    }
} finally {
    Object.defineProperty(Promise.prototype, "constructor", origDesc);
}
const phase1Rows = await db.query("SELECT id FROM t ORDER BY id");
if (phase1Rows.length !== 3) {
    throw new Error(`phase 1 sentinel transaction must commit 3 rows, got ${phase1Rows.length}`);
}
// Phase 2: non-configurable descriptor installed by the callback.
const ncDesc = { value: Promise, writable: true, enumerable: false, configurable: false };
let phase2Err = null;
try {
    await db.transaction(async (tx) => {
        Object.defineProperty(Promise.prototype, "constructor", ncDesc);
        if (!descIs(curDesc(), ncDesc)) {
            throw new Error("tx callback must observe its non-configurable descriptor");
        }
        let opErr = null;
        try {
            await tx.execute("INSERT INTO t (id) VALUES (4)");
        } catch (e) {
            opErr = e;
        }
        if (opErr === null || opErr.code !== "INTERNAL") {
            throw new Error(`non-configurable poison must fail closed INTERNAL, got ${opErr && opErr.code} (${opErr && opErr.message})`);
        }
        if (!descIs(curDesc(), ncDesc)) {
            throw new Error("db.js overwrote the non-configurable descriptor");
        }
        throw new Error("r11 phase2 sentinel rollback");
    });
} catch (e) {
    phase2Err = e;
}
if (phase2Err === null || phase2Err.message !== "r11 phase2 sentinel rollback") {
    throw new Error(`expected phase2 sentinel rollback, got ${phase2Err && phase2Err.message} (${phase2Err && phase2Err.code})`);
}
if (!descIs(curDesc(), ncDesc)) {
    throw new Error("db.js overwrote the non-configurable descriptor after transaction");
}
// No db.close(): with the descriptor non-configurable, native
// dispatch correctly fails closed by design; the runtime is
// discarded with this test.
"##,
    )
    .expect("caller callbacks never mutate Promise.prototype.constructor descriptor (lite)");
}

#[test]
fn char_code_at_poison_before_first_import_cannot_affect_savepoint_validation() {
    // R9 (Lite): `db.js` must receive the bootstrap-captured raw
    // `String.prototype.charCodeAt` through the Lite `boot` bag
    // (`vael.rs` -> `db.rs` `bootStringCharCodeAt`) BEFORE user code
    // runs. Replacing `String.prototype.charCodeAt` with a stub
    // returning `'a'` (97) before the first dynamic import of
    // `vael:db` must therefore not corrupt
    // `assertValidSavepointName`: a lone high surrogate must STILL
    // reject with INVALID_PARAM instead of being counted as ASCII.
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_char_code_at_poison.js",
        r##"
const originalCharCodeAt = String.prototype.charCodeAt;
String.prototype.charCodeAt = function () {
    return 97;
};
let db = null;
let savepointErr = null;
let savepointOk = false;
try {
    const mod = await import("vael:db");
    if (typeof mod.openSqlite !== "function" || typeof mod.sql !== "function") {
        throw new Error("vael:db exports missing under charCodeAt poison");
    }
    db = await mod.openSqlite(":memory:");
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
        try {
            await tx.savepoint("\uD800", async () => {});
            savepointOk = true;
        } catch (e) {
            savepointErr = e;
        } finally {
            String.prototype.charCodeAt = originalCharCodeAt;
        }
    });
} finally {
    String.prototype.charCodeAt = originalCharCodeAt;
}
if (savepointOk) {
    throw new Error("lone-surrogate savepoint name must reject under charCodeAt poison");
}
if (savepointErr === null || savepointErr.code !== "INVALID_PARAM") {
    throw new Error(`expected INVALID_PARAM for lone-surrogate savepoint name under charCodeAt poison, got ${savepointErr && savepointErr.code}`);
}
if (db !== null) {
    const rows = await db.query("SELECT id FROM t");
    if (rows.length !== 0) {
        throw new Error(`expected no rows after rejected savepoint, got ${rows.length}`);
    }
    await db.close();
}
"##,
    )
    .expect("charCodeAt poison before first import (lite)");
}

#[test]
fn object_keys_poison_before_first_import_cannot_bypass_fragment_blob_bound() {
    // R12 (Lite; supersedes R10): typed parameters are recognized
    // ONLY by genuine `param.*` branding (private `WeakSet`, O(1),
    // zero property enumeration — there is no native own-key
    // count op any more). Poisoning `Object.keys` to return `[]`
    // before the first dynamic import therefore cannot blind
    // anything: a forged extra-property wrapper rejects
    // immediately with INVALID_PARAM, an oversized genuine
    // `sql.uuid(...)` payload rejects at construction on its
    // measured byte length (exactly 16 bytes, R13) before any copy,
    // and a valid genuine wrapper still works under the poison.
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_object_keys_poison.js",
        r##"
const originalKeys = Object.keys;
Object.keys = () => [];
let db = null;
let extraErr = null;
let legitErr = null;
let extraConstructed = false;
try {
    const mod = await import("vael:db");
    if (typeof mod.openSqlite !== "function" || typeof mod.sql !== "function") {
        throw new Error("vael:db exports missing under Object.keys poison");
    }
    db = await mod.openSqlite(":memory:");
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, body BLOB)");
    const big16 = new Uint8Array(16 * 1024 * 1024);
    const crafted = {
        __vaelDbKind: "typed_param",
        type: "uuid",
        value: new Uint8Array(16),
        extra: big16,
    };
    try {
        mod.sql`SELECT ${crafted}`;
        extraConstructed = true;
    } catch (e) {
        extraErr = e;
    }
    try {
        mod.sql.uuid(big16);
    } catch (e) {
        legitErr = e;
    }
    const legitPair = mod.sql`SELECT ${mod.sql.uuid(new Uint8Array(16))} ${mod.sql.uuid(new Uint8Array(16))}`;
    if (legitPair.params.length !== 2) {
        throw new Error("valid uuid wrappers must construct under Object.keys poison");
    }
    const genuineFrag = mod.sql`SELECT ${mod.sql.date(new Date(Date.UTC(2020, 0, 1)))}`;
    if (genuineFrag.params.length !== 1) {
        throw new Error("genuine sql.date wrapper must construct under Object.keys poison");
    }
} finally {
    Object.keys = originalKeys;
}
if (extraConstructed) {
    throw new Error("extra-property typed wrapper must not construct under Object.keys poison");
}
if (extraErr === null || extraErr.code !== "INVALID_PARAM" || !/created via/.test(extraErr.message)) {
    throw new Error(`expected INVALID_PARAM unbranded rejection, got ${extraErr && extraErr.code} (${extraErr && extraErr.message})`);
}
if (legitErr === null || legitErr.code !== "INVALID_PARAM" || !/exactly 16 bytes/.test(legitErr.message)) {
    throw new Error(`expected INVALID_PARAM exactly-16 uuid bound, got ${legitErr && legitErr.code} (${legitErr && legitErr.message})`);
}
if (db !== null) {
    const rows = await db.query("SELECT id FROM t");
    if (rows.length !== 0) {
        throw new Error(`expected no rows under Object.keys poison, got ${rows.length}`);
    }
    await db.close();
}
"##,
    )
    .expect("Object.keys poison before first import (lite)");
}

#[test]
fn non_configurable_poisoned_promise_ctor_fails_closed_before_mutation() {
    // R10 (Lite): a NON-configurable throwing getter on
    // `Promise.prototype.constructor` cannot be temporarily restored
    // around native dispatch, so `callNativeOp` must fail closed with
    // DbError INTERNAL before invoking the native op — the attempted
    // INSERT must never reach the database. Verified in a second,
    // fresh runtime over the same file DB (the poisoned context is
    // discarded with the getter still installed): only the
    // pre-poison row is present.
    let dir = tempfile::tempdir().expect("tempdir");
    let db_file = dir.path().join("failclosed.sqlite");
    let db_file_str = db_file.to_str().expect("utf8 path").replace('\\', "/");
    let db_path_json = format!("{:?}", db_file_str);

    let mut rt = Runtime::new().expect("runtime");
    let first = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
await db.execute("INSERT INTO t (id) VALUES (1)");
Object.defineProperty(Promise.prototype, "constructor", {
    configurable: false,
    get() {
        throw new Error("poisoned ctor");
    },
});
const pinCtor = (p) => {
    Object.defineProperty(p, "constructor", {
        value: Promise,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    return p;
};
let err = null;
try {
    await pinCtor(db.execute("INSERT INTO t (id) VALUES (2)"));
} catch (e) {
    err = e;
}
if (err === null || err.code !== "INTERNAL" || !/non-configurable/.test(err.message)) {
    throw new Error(`expected INTERNAL non-configurable fail-closed, got ${err && err.code} (${err && err.message})`);
}
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt.run_source("db_ctor_nonconfig_poison.js", &first)
        .expect("non-configurable ctor poison fail-closed (lite)");
    drop(rt);

    let mut rt2 = Runtime::new().expect("runtime");
    let second = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
const rows = await db.query("SELECT id FROM t ORDER BY id");
if (rows.length !== 1 || Number(rows[0].id) !== 1) {
    throw new Error(`fail-closed INSERT must not have mutated the database, got ${JSON.stringify(rows)}`);
}
await db.close();
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt2.run_source("db_ctor_nonconfig_verify.js", &second)
        .expect("non-configurable ctor poison DB unchanged (lite)");
}

#[test]
fn r15_call_native_op_guard_uses_no_instanceof_db_error() {
    // R15 (Lite): the inspection catch in `callNativeOp` recognizes
    // its deliberate DbError by sentinel identity, never
    // `instanceof` — a throwing `Symbol.hasInstance` spoof on
    // DbError must neither be consulted nor replace the deliberate
    // INTERNAL failure. Fresh runtime, so the irreversible
    // non-configurable poison is discarded with the context.
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_r15_hasinstance_sentinel.js",
        r##"
const { DbError, openSqlite } = await import("vael:db");
const db = await openSqlite(":memory:");
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
let hasInstanceCalls = 0;
let hookInstalled = true;
try {
    Object.defineProperty(DbError, Symbol.hasInstance, {
        configurable: true,
        value: () => { hasInstanceCalls++; throw new Error("hasInstance boom"); },
    });
} catch { hookInstalled = false; }
Object.defineProperty(Promise.prototype, "constructor", {
    configurable: false,
    get() { throw new Error("poisoned ctor"); },
});
const pinCtor = (p) => {
    Object.defineProperty(p, "constructor", {
        value: Promise,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    return p;
};
let err = null;
try {
    await pinCtor(db.execute("INSERT INTO t (id) VALUES (1)"));
} catch (e) {
    err = e;
}
delete DbError[Symbol.hasInstance];
if (!hookInstalled) throw new Error("Symbol.hasInstance spoof could not be installed");
if (hasInstanceCalls !== 0) throw new Error(`Symbol.hasInstance consulted ${hasInstanceCalls} times`);
if (err === null || err.name !== "DbError" || err.code !== "INTERNAL" || !/non-configurable/.test(err.message)) {
    throw new Error(`expected deliberate INTERNAL DbError, got ${err && err.name} (${err && err.code}) ${err && err.message}`);
}
if (!(err instanceof DbError)) throw new Error("deliberate guard failure must be a DbError");
"##,
    )
    .expect("R15 hasInstance sentinel (lite)");
}

#[test]
fn non_configurable_promise_ctor_after_begin_aborts_tx_sync_and_rolls_back() {
    // R12 (Lite): locking `Promise.prototype.constructor`
    // non-configurable AFTER `BEGIN` makes the guarded async
    // rollback undispatchable (`callNativeOp` fails closed before
    // invoking the native op). The synchronous
    // `op_vael_db_tx_abort_sync` fallback must drop the native tx
    // handle so the actor rolls back and releases its connection
    // immediately — the transaction settles (never strands), the
    // pre-poison write is NOT committed, and a SECOND independent
    // runtime over the same file DB proves the rollback while the
    // FIRST runtime is still alive (not dropped): the uncommitted
    // row is invisible and a second writer immediately runs
    // BEGIN IMMEDIATE / INSERT / COMMIT with no SQLITE_BUSY,
    // proving the sync abort itself released the write lock rather
    // than runtime teardown. R14: that proof now runs with
    // `busy_timeout = 0` on the SAME connection (an independent
    // `vaeljs-sqlite` connection below executing literal
    // `BEGIN IMMEDIATE` with busy_timeout 0, plus a
    // single-connection `vael:db` pool at the 1ms busy_timeout
    // config floor), so no busy-wait/retry can hide a
    // stranded lock behind the default multi-second timeout. (Same-context native dispatch
    // correctly keeps failing closed INTERNAL by design while
    // the descriptor remains locked, exactly as in the R10
    // fail-closed test above.)
    let dir = tempfile::tempdir().expect("tempdir");
    let db_file = dir.path().join("abort_sync.sqlite");
    let db_file_str = db_file.to_str().expect("utf8 path").replace('\\', "/");
    let db_path_json = format!("{:?}", db_file_str);

    let mut rt = Runtime::new().expect("runtime");
    let first = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
await db.execute("INSERT INTO t (id) VALUES (1)");
const ncDesc = { value: Promise, writable: true, enumerable: false, configurable: false };
let txErr = null;
try {
    await db.transaction(async (tx) => {
        await tx.execute("INSERT INTO t (id) VALUES (2)");
        Object.defineProperty(Promise.prototype, "constructor", ncDesc);
        let opErr = null;
        try {
            await tx.execute("INSERT INTO t (id) VALUES (3)");
        } catch (e) {
            opErr = e;
        }
        if (opErr === null || opErr.code !== "INTERNAL") {
            throw new Error(`locked ctor must fail tx.execute closed INTERNAL, got ${opErr && opErr.code} (${opErr && opErr.message})`);
        }
        throw new Error("r12 abort-sync sentinel");
    });
} catch (e) {
    txErr = e;
}
if (txErr === null || txErr.message !== "r12 abort-sync sentinel") {
    throw new Error(`expected sentinel preserved after sync abort, got ${txErr && txErr.code} (${txErr && txErr.message})`);
}
const curDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
if (curDesc.value !== Promise || curDesc.configurable !== false) {
    throw new Error("db.js must never overwrite the locked constructor descriptor");
}
const pinCtor = (p) => {
    Object.defineProperty(p, "constructor", {
        value: Promise,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    return p;
};
let afterErr = null;
try {
    await pinCtor(db.query("SELECT id FROM t"));
} catch (e) {
    afterErr = e;
}
if (afterErr === null || afterErr.code !== "INTERNAL") {
    throw new Error(`post-abort dispatch must fail closed immediately (not hang on a stranded connection), got ${afterErr && afterErr.code}`);
}
// Let this still-live runtime's reactor turn so the dropped tx
// actor runs its rollback now (not at runtime teardown).
await new Promise((resolve) => setTimeout(resolve, 500));
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt.run_source("db_abort_sync_poison.js", &first)
        .expect("non-configurable ctor after BEGIN sync-aborts tx (lite, live first runtime)");
    // R13: `rt` (first runtime) intentionally stays ALIVE while the
    // second runtime verifies below; it is dropped only at the end.

    // R14 independent-connection proof, while `rt` is still alive
    // above: a separate SQLite connection (not either JS runtime)
    // with busy_timeout 0 executes literal `BEGIN IMMEDIATE` +
    // INSERT + COMMIT. With zero busy wait this can only succeed
    // if the sync abort already released the write lock — a
    // stranded lock would fail instantly with SQLITE_BUSY instead
    // of being hidden by seconds of retries.
    #[cfg(feature = "node-sqlite")]
    {
        use vaeljs_sqlite::{
            Bindings, Connection as SqliteConnection, OpenOptions, QueryKind, SqlValue,
        };
        let mut conn = SqliteConnection::open(
            &db_file_str,
            &OpenOptions {
                timeout_ms: 0,
                ..Default::default()
            },
        )
        .expect("independent sqlite connection opens with busy_timeout 0");
        // busy_timeout is already literal 0 from OpenOptions above
        // (the vaeljs-sqlite baseline authorizer denies PRAGMA).
        conn.exec("BEGIN IMMEDIATE")
            .expect("independent BEGIN IMMEDIATE succeeds immediately while first runtime alive");
        conn.exec("INSERT INTO t (id) VALUES (4)")
            .expect("independent INSERT after BEGIN IMMEDIATE");
        conn.exec("COMMIT").expect("independent COMMIT");
        let out = conn
            .query(
                QueryKind::All,
                "SELECT id FROM t ORDER BY id",
                &Bindings::default(),
                false,
            )
            .expect("independent SELECT after COMMIT");
        let insert_ids: Vec<i64> = out
            .rows
            .iter()
            .map(|row| match &row[0] {
                SqlValue::Integer(id) => *id,
                SqlValue::Real(f) if f.fract() == 0.0 => {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let id = *f as i64;
                    id
                }
                other => panic!("unexpected id value: {other:?}"),
            })
            .collect();
        assert_eq!(
            insert_ids,
            vec![1, 4],
            "sync-aborted row 2 must stay invisible; independent BEGIN IMMEDIATE row 4 committed"
        );
        conn.close();
    }

    let mut rt2 = Runtime::new().expect("runtime");
    let second = r##"
const mod = await import("vael:db");
// R14: single-connection pool, so the busy-timeout check and the
// transaction below run on the SAME SQLite connection
// (maxConnections: 1). busy_timeout_ms: 1 is the config floor
// (the config layer rejects 0; the literal-zero busy wait is
// proven by the independent connection in the Rust test above) —
// a 1ms ceiling cannot hide a stranded lock behind the default
// multi-second busy wait.
const db = await mod.open(JSON.stringify({
    driver: "sqlite",
    database: __DB_PATH_JSON__,
    max_connections: 1,
    busy_timeout_ms: 1,
}));
const btRows = await db.query("PRAGMA busy_timeout");
if (btRows.length !== 1 || Number(btRows[0].timeout) !== 1) {
    throw new Error(`single pooled connection must report the 1ms busy_timeout floor, got ${JSON.stringify(btRows)}`);
}
const rows = await db.query("SELECT id FROM t ORDER BY id");
if (rows.length === 0 || Number(rows[0].id) !== 1 || rows.some((r) => Number(r.id) === 2)) {
    throw new Error(`sync-aborted tx write must not be committed or visible while first runtime is still live, got ${JSON.stringify(rows)}`);
}
// Raw BEGIN IMMEDIATE is rejected by execute()'s transaction-control
// guard, so the immediate write-lock acquisition happens at the
// INSERT inside transaction() (BEGIN + first write). With the
// 1ms busy_timeout floor on this same sole connection there is
// effectively no busy retry window (and the independent
// connection above proved literal-zero BEGIN IMMEDIATE): success
// here (fast) proves the sync abort already released the write
// lock while the first runtime is still alive.
const txStart = Date.now();
await db.transaction(async (tx) => {
    await tx.execute("INSERT INTO t (id) VALUES (5)");
});
const txElapsed = Date.now() - txStart;
if (txElapsed >= 2000) {
    throw new Error(`zero-busy-wait transaction must settle immediately, took ${txElapsed}ms`);
}
const after = await db.query("SELECT id FROM t ORDER BY id");
const afterIds = after.map((r) => Number(r.id));
if (afterIds[0] !== 1 || afterIds[afterIds.length - 1] !== 5 || afterIds.includes(2)) {
    throw new Error(`subsequent live-runtime transaction on the same DB must succeed cleanly, got ${JSON.stringify(after)}`);
}
await db.close();
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt2.run_source("db_abort_sync_verify.js", &second)
        .expect("sync-aborted tx rolled back and lock released while first runtime alive (lite)");
    drop(rt2);
    drop(rt);
}

#[test]
fn r14_bind_budget_bootstrap_array_isarray_fragments_and_bad_container() {
    // R14 (Lite): (a) `Array.isArray = () => false` installed BEFORE
    // the lazy `vael:db` import must not blind the aggregate bind
    // budget on positional arrays (bootstrap-captured
    // `bootArrayIsArray` wins in `db.js`); (b) one shared large
    // string repeated via `sql` and `sql.raw` fragments hits the
    // aggregate bind budget at fragment construction; (c)
    // unrecognized param containers reject with a validation
    // DbError. ("€" is 3 UTF-8 bytes per char, so 3 Mi chars =
    // 9 MiB per occurrence — two occurrences exceed 16 MiB.)
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_r14_bind_budget.js",
        r##"
const realIsArray = Array.isArray;
Array.isArray = () => false;
const mod = await import("vael:db");
const db = await mod.openSqlite(":memory:");
await db.execute("CREATE TABLE pairs (a BLOB NOT NULL, b BLOB NOT NULL)");
await db.execute("CREATE TABLE texts (a TEXT NOT NULL, b TEXT NOT NULL)");
const expectInvalid = async (label, fn) => {
    let err = null;
    try {
        await fn();
    } catch (e) {
        err = e;
    }
    if (err === null || !(err instanceof mod.DbError) || err.code !== "INVALID_PARAM") {
        throw new Error(`${label}: expected INVALID_PARAM DbError, got ${err && err.code} (${err && err.message})`);
    }
    return err;
};
// (a) Positional aggregate enforced despite poisoned global Array.isArray.
const shared = new Uint8Array(9 * 1024 * 1024);
let err = await expectInvalid("R14 poisoned Array.isArray positional aggregate", async () => {
    await db.execute("INSERT INTO pairs (a, b) VALUES (?, ?)", [shared, shared]);
});
if (!/aggregate bind byte limit/.test(err.message)) {
    throw new Error(`R14 poisoned Array.isArray message: ${err.message}`);
}
Array.isArray = realIsArray;
// (b) Repeated large string through sql / sql.raw fragments.
const big = "€".repeat(3 * 1024 * 1024);
err = await expectInvalid("R14 sql fragment repeated string aggregate", async () => {
    await db.execute(mod.sql`INSERT INTO texts (a, b) VALUES (${big}, ${big})`);
});
if (!/exceeds limit/.test(err.message)) {
    throw new Error(`R14 sql fragment string message: ${err.message}`);
}
err = await expectInvalid("R14 sql.raw repeated string aggregate", async () => {
    await db.execute(mod.sql.raw("INSERT INTO texts (a, b) VALUES (?, ?)", [big, big]));
});
if (!/exceeds limit/.test(err.message)) {
    throw new Error(`R14 sql.raw string message: ${err.message}`);
}
// (c) Unrecognized param containers reject cleanly.
for (const bad of [new Map([["a", 1]]), new Set([1]), new Date(), 42, "nope"]) {
    await expectInvalid("R14 unrecognized param container", async () => {
        await db.execute("INSERT INTO pairs (a, b) VALUES (?, ?)", bad);
    });
}
// Within-budget binds still work afterwards; nothing landed above.
await db.execute("INSERT INTO pairs (a, b) VALUES (?, ?)", [new Uint8Array([1]), new Uint8Array([2])]);
await db.execute(mod.sql`INSERT INTO texts (a, b) VALUES (${"x"}, ${"y"})`);
const pairRows = await db.query("SELECT COUNT(*) AS n FROM pairs");
const textRows = await db.query("SELECT COUNT(*) AS n FROM texts");
if (Number(pairRows[0].n) !== 1 || Number(textRows[0].n) !== 1) {
    throw new Error(`R14 rejected binds must insert nothing, pairs=${pairRows[0].n} texts=${textRows[0].n}`);
}
await db.close();
"##,
    )
    .expect("R14 bind budget bootstrap/fragment/container proofs (lite)");
}

#[test]
fn promise_species_poison_guarded_in_native_dispatch() {
    // R12 (Lite): `Promise[Symbol.species]` is guarded identically
    // to `Promise.prototype.constructor` inside `callNativeOp`.
    // Phase 1 (configurable throwing getter): dispatch temporarily
    // restores the bootstrap species descriptor, the INSERT
    // succeeds, and the user's exact descriptor is restored
    // synchronously afterwards. Phase 2 (non-configurable
    // throwing getter): dispatch fails closed with INTERNAL
    // BEFORE the native op, so the INSERT never mutates the DB
    // (verified from a fresh runtime over the same file).
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "db_species_poison.js",
        r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(":memory:");
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
const bootSpeciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
function poisonSpeciesGet() {
    throw new Error("poisoned species");
}
Object.defineProperty(Promise, Symbol.species, {
    configurable: true,
    enumerable: false,
    get: poisonSpeciesGet,
});
const pInsert = db.execute("INSERT INTO t (id) VALUES (1)");
const duringDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
if (duringDesc === undefined || duringDesc.get !== poisonSpeciesGet || duringDesc.configurable !== true) {
    throw new Error("species descriptor must be restored exactly after guarded dispatch");
}
Object.defineProperty(Promise, Symbol.species, bootSpeciesDesc);
const res = await pInsert;
if (res.rowsAffected !== 1) throw new Error("insert under species poison must succeed via guarded dispatch");
const rows = await db.query("SELECT id FROM t ORDER BY id");
if (rows.length !== 1 || Number(rows[0].id) !== 1) {
    throw new Error(`guarded species insert must be committed, got ${JSON.stringify(rows)}`);
}
await db.close();
"##,
    )
    .expect("configurable species poison guarded dispatch (lite)");

    let dir = tempfile::tempdir().expect("tempdir");
    let db_file = dir.path().join("species_failclosed.sqlite");
    let db_file_str = db_file.to_str().expect("utf8 path").replace('\\', "/");
    let db_path_json = format!("{:?}", db_file_str);

    let mut rt = Runtime::new().expect("runtime");
    let first = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
await db.execute("INSERT INTO t (id) VALUES (1)");
function poisonSpeciesGet() {
    throw new Error("poisoned species");
}
Object.defineProperty(Promise, Symbol.species, {
    configurable: false,
    enumerable: false,
    get: poisonSpeciesGet,
});
const pinCtor = (p) => {
    Object.defineProperty(p, "constructor", {
        value: Promise,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    return p;
};
let err = null;
try {
    await pinCtor(db.execute("INSERT INTO t (id) VALUES (2)"));
} catch (e) {
    err = e;
}
if (err === null || err.code !== "INTERNAL" || !/Symbol\.species/.test(err.message) || !/non-configurable/.test(err.message)) {
    throw new Error(`expected INTERNAL species fail-closed, got ${err && err.code} (${err && err.message})`);
}
const curDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
if (curDesc.get !== poisonSpeciesGet || curDesc.configurable !== false) {
    throw new Error("db.js must never overwrite the locked species descriptor");
}
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt.run_source("db_species_nonconfig_poison.js", &first)
        .expect("non-configurable species poison fail-closed (lite)");
    drop(rt);

    let mut rt2 = Runtime::new().expect("runtime");
    let second = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
const rows = await db.query("SELECT id FROM t ORDER BY id");
if (rows.length !== 1 || Number(rows[0].id) !== 1) {
    throw new Error(`species fail-closed INSERT must not have mutated the database, got ${JSON.stringify(rows)}`);
}
await db.close();
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt2.run_source("db_species_nonconfig_verify.js", &second)
        .expect("non-configurable species poison DB unchanged (lite)");
}

#[test]
fn fake_global_symbol_species_still_fails_closed_on_locked_promise_species() {
    // R13 (Lite): `callNativeOp` must use the bootstrap-captured
    // `bootSymbolSpecies`, never the mutable global
    // `Symbol.species` at dispatch time. Replacing
    // `globalThis.Symbol` with a fake whose `species` is a fresh
    // symbol while `Promise[realSymbolSpecies]` is locked
    // non-configurable must STILL fail closed with INTERNAL before
    // the native op runs (the INSERT never lands, verified from a
    // fresh runtime over the same file DB).
    let dir = tempfile::tempdir().expect("tempdir");
    let db_file = dir.path().join("fake_symbol_species.sqlite");
    let db_file_str = db_file.to_str().expect("utf8 path").replace('\\', "/");
    let db_path_json = format!("{:?}", db_file_str);

    let mut rt = Runtime::new().expect("runtime");
    let first = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
await db.execute("INSERT INTO t (id) VALUES (1)");
const realSymbolSpecies = Symbol.species;
function poisonSpeciesGet() {
    throw new Error("poisoned species");
}
Object.defineProperty(Promise, realSymbolSpecies, {
    configurable: false,
    enumerable: false,
    get: poisonSpeciesGet,
});
globalThis.Symbol = { species: Symbol("fake") };
const pinCtor = (p) => {
    Object.defineProperty(p, "constructor", {
        value: Promise,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    return p;
};
let err = null;
try {
    await pinCtor(db.execute("INSERT INTO t (id) VALUES (2)"));
} catch (e) {
    err = e;
}
if (err === null || err.code !== "INTERNAL" || !/Symbol\.species/.test(err.message) || !/non-configurable/.test(err.message)) {
    throw new Error(`expected INTERNAL fail-closed via bootstrap species symbol despite fake global Symbol, got ${err && err.code} (${err && err.message})`);
}
const curDesc = Object.getOwnPropertyDescriptor(Promise, realSymbolSpecies);
if (curDesc.get !== poisonSpeciesGet || curDesc.configurable !== false) {
    throw new Error("db.js must never overwrite the locked real species descriptor");
}
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt.run_source("db_fake_symbol_species_poison.js", &first)
        .expect("fake global Symbol still fails closed on locked species (lite)");
    drop(rt);

    let mut rt2 = Runtime::new().expect("runtime");
    let second = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
const rows = await db.query("SELECT id FROM t ORDER BY id");
if (rows.length !== 1 || Number(rows[0].id) !== 1) {
    throw new Error(`fake-Symbol fail-closed INSERT must not have mutated the database, got ${JSON.stringify(rows)}`);
}
await db.close();
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt2.run_source("db_fake_symbol_species_verify.js", &second)
        .expect("fake-Symbol fail-closed DB unchanged (lite)");
}

#[test]
fn close_sync_fallback_closes_pool_under_locked_promise_ctor() {
    // R13 (Lite): with `Promise.prototype.constructor` locked
    // non-configurable, the guarded async `op_vael_db_close`
    // dispatch fails closed before submission; `db.close()` must
    // run the synchronous `op_vael_db_close_sync` fallback (zero
    // JS Promises), closing the native pool, unregistering the
    // finalizer, marking the handle closed, and preserving the
    // INTERNAL error for that first caller. A subsequent
    // `db.close()` resolves without retrying the closed handle,
    // pool use rejects CLOSED before dispatch, and a fresh
    // runtime over the same file proves the lock is free.
    let dir = tempfile::tempdir().expect("tempdir");
    let db_file = dir.path().join("close_sync.sqlite");
    let db_file_str = db_file.to_str().expect("utf8 path").replace('\\', "/");
    let db_path_json = format!("{:?}", db_file_str);

    let mut rt = Runtime::new().expect("runtime");
    let first = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
await db.execute("INSERT INTO t (id) VALUES (1)");
function poisonCtorGet() {
    throw new Error("poisoned ctor");
}
Object.defineProperty(Promise.prototype, "constructor", {
    configurable: false,
    enumerable: false,
    get: poisonCtorGet,
});
const pinCtor = (p) => {
    Object.defineProperty(p, "constructor", {
        value: Promise,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    return p;
};
let closeErr = null;
try {
    await pinCtor(db.close());
} catch (e) {
    closeErr = e;
}
if (closeErr === null || closeErr.code !== "INTERNAL" || !/non-configurable/.test(closeErr.message)) {
    throw new Error(`expected first close to preserve INTERNAL guard error after sync fallback, got ${closeErr && closeErr.code} (${closeErr && closeErr.message})`);
}
await pinCtor(db.close());
let qErr = null;
try {
    await pinCtor(db.query("SELECT id FROM t"));
} catch (e) {
    qErr = e;
}
if (qErr === null || qErr.code !== "CLOSED") {
    throw new Error(`expected CLOSED on pool use after sync-fallback close, got ${qErr && qErr.code} (${qErr && qErr.message})`);
}
const curDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
if (curDesc.get !== poisonCtorGet || curDesc.configurable !== false) {
    throw new Error("db.js must never overwrite the locked constructor descriptor");
}
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt.run_source("db_close_sync_poison.js", &first)
        .expect("close sync fallback under locked ctor (lite)");
    drop(rt);

    let mut rt2 = Runtime::new().expect("runtime");
    let second = r##"
const mod = await import("vael:db");
const db = await mod.openSqlite(__DB_PATH_JSON__);
await db.transaction(async (tx) => {
    await tx.execute("INSERT INTO t (id) VALUES (2)");
});
const rows = await db.query("SELECT id FROM t ORDER BY id");
if (rows.length !== 2 || Number(rows[0].id) !== 1 || Number(rows[1].id) !== 2) {
    throw new Error(`sync-closed pool must leave the file writable for a fresh runtime, got ${JSON.stringify(rows)}`);
}
await db.close();
"##
    .replace("__DB_PATH_JSON__", &db_path_json);
    rt2.run_source("db_close_sync_verify.js", &second)
        .expect("sync-closed pool file writable (lite)");
}
