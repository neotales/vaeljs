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
