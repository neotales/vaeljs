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
await db.transaction(async (tx) => {{
    await tx.execute("INSERT INTO posts (user_id, title) VALUES (?, ?)", [1, "Outer"]);
    await tx.savepoint("sp_ok", async () => {{
        await tx.execute("INSERT INTO posts (user_id, title) VALUES (?, ?)", [1, "SavepointKept"]);
    }});
    try {{
        await tx.savepoint("sp_fail", async () => {{
            await tx.execute("INSERT INTO posts (user_id, title) VALUES (?, ?)", [1, "InnerRolledBack"]);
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
