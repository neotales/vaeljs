//! Integration tests for `vael:db/migrate`, driven through V8 `Runtime`.
#![cfg(feature = "vael-db")]

use std::fs;

use vaeljs_core::Runtime;

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

fn json_str(path: &std::path::Path) -> String {
    serde_json::to_string(path.to_str().expect("utf-8 path")).expect("json string")
}

#[test]
fn module_identity_and_specifier_resolution() {
    run_js(
        r#"
import * as db from "vael:db";
import * as ns from "vael:db/migrate";
import {
    DbError,
    down,
    flatten,
    loadMigrations,
    plan,
    reconcile,
    status,
    up,
    verify,
} from "vael:db/migrate";

const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:db/migrate")) throw new Error("vael:db/migrate missing from list");
if (list.includes("db/migrate")) throw new Error("bare db/migrate listed");

const reg = Vael.getBuiltInModule("vael:db/migrate");
if (!reg || typeof reg !== "object") throw new Error("registry missing vael:db/migrate");
if (Vael.getBuiltInModule("vael:db/migrate") !== reg) throw new Error("registry not cached");
if (Vael.getBuiltInModule("db/migrate") !== undefined) throw new Error("bare db/migrate accepted");

const dyn = await import("vael:db/migrate");
if (dyn === reg) throw new Error("namespace must be distinct from registry");
if (DbError !== db.DbError) throw new Error("DbError identity mismatch with vael:db");

for (const [name, val] of [
    ["DbError", DbError],
    ["loadMigrations", loadMigrations],
    ["status", status],
    ["plan", plan],
    ["up", up],
    ["down", down],
    ["verify", verify],
    ["reconcile", reconcile],
    ["flatten", flatten],
]) {
    if (dyn[name] !== val || reg[name] !== val || ns[name] !== val) {
        throw new Error(`${name} identity mismatch`);
    }
}
"#,
    );
}

#[test]
fn load_migrations_paired_single_bindings_and_rejections() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mig_dir = dir.path().join("migrations");
    fs::create_dir(&mig_dir).expect("create migrations dir");

    fs::write(
        mig_dir.join("0001_init.up.sql"),
        "CREATE TABLE {{tbl}} (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
    )
    .expect("write 0001 up");
    fs::write(mig_dir.join("0001_init.down.sql"), "DROP TABLE {{tbl}};").expect("write 0001 down");
    fs::write(
        mig_dir.join("0002_items.sql"),
        "-- migrate:up\nCREATE TABLE items (id INTEGER PRIMARY KEY);\n-- migrate:down\nDROP TABLE items;\n",
    )
    .expect("write 0002 single");

    let bad_dir = dir.path().join("bad_migrations");
    fs::create_dir(&bad_dir).expect("create bad dir");
    fs::write(
        bad_dir.join("0001_broken.sql"),
        "-- migrate:down\nDROP TABLE x;\n-- migrate:up\nCREATE TABLE x (id INT);\n",
    )
    .expect("write broken single");

    let mig_lit = json_str(&mig_dir);
    let bad_lit = json_str(&bad_dir);
    let missing_lit = json_str(&dir.path().join("does_not_exist"));

    let script = format!(
        r#"
import {{ DbError, loadMigrations }} from "vael:db/migrate";

const loaded = await loadMigrations({mig_lit}, {{
    bindings: {{ tbl: "accounts" }},
    dialect: "sqlite",
}});
if (!Object.isFrozen(loaded)) throw new Error("loaded array should be frozen");
if (loaded.length !== 2) throw new Error(`expected 2 loaded, got ${{loaded.length}}`);
if (!Object.isFrozen(loaded[0])) throw new Error("loaded entry should be frozen");
if (loaded[0].version !== 1 || loaded[0].name !== "init" || loaded[0].format !== "paired") {{
    throw new Error("unexpected loaded[0] metadata");
}}
if (loaded[0].boundDriver !== "sqlite") throw new Error("expected boundDriver sqlite");
if (!loaded[0].upSql.includes('"accounts"')) throw new Error("binding not substituted in upSql");
if (!loaded[0].hasDown || !loaded[0].downSql.includes('"accounts"')) {{
    throw new Error("binding not substituted in downSql");
}}
if (loaded[1].version !== 2 || loaded[1].format !== "single" || !loaded[1].hasDown) {{
    throw new Error("unexpected loaded[1] metadata");
}}

let threw = false;
try {{
    await loadMigrations({bad_lit});
}} catch (err) {{
    threw = true;
    if (!(err instanceof DbError) || err.code !== "MIGRATION_INVALID") {{
        throw new Error(`expected MIGRATION_INVALID, got ${{err?.code}}: ${{err?.message}}`);
    }}
}}
if (!threw) throw new Error("expected invalid single-file order to fail");

threw = false;
try {{
    await loadMigrations({missing_lit});
}} catch (err) {{
    threw = true;
    if (!(err instanceof DbError) || (err.code !== "IO" && err.code !== "MIGRATION_INVALID")) {{
        throw new Error(`unexpected error code for missing dir: ${{err?.code}}`);
    }}
}}
if (!threw) throw new Error("expected missing dir to fail");
"#
    );
    run_js(&script);
}

#[test]
fn status_plan_up_down_verify_on_open_handle_and_readonly_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mig_dir = dir.path().join("migrations");
    fs::create_dir(&mig_dir).expect("create migrations dir");

    fs::write(
        mig_dir.join("0001_users.up.sql"),
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);",
    )
    .expect("0001 up");
    fs::write(mig_dir.join("0001_users.down.sql"), "DROP TABLE users;").expect("0001 down");

    fs::write(
        mig_dir.join("0002_posts.sql"),
        "-- migrate:up\nCREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL);\n-- migrate:down\nDROP TABLE posts;\n",
    )
    .expect("0002");

    fs::write(
        mig_dir.join("0003_tags.up.sql"),
        "CREATE TABLE tags (id INTEGER PRIMARY KEY, label TEXT NOT NULL);",
    )
    .expect("0003 up");
    fs::write(mig_dir.join("0003_tags.down.sql"), "DROP TABLE tags;").expect("0003 down");

    let mig_lit = json_str(&mig_dir);
    let script = format!(
        r#"
import {{ openSqlite, sql }} from "vael:db";
import {{ down, plan, status, up, verify }} from "vael:db/migrate";

const db = await openSqlite(":memory:");
try {{
    const st0 = await status(db, {mig_lit});
    if (st0.driver !== "sqlite" || st0.initialized !== false || st0.healthy !== true) {{
        throw new Error("unexpected initial status: " + JSON.stringify(st0));
    }}
    if (st0.currentVersion !== null || st0.applied.length !== 0 || st0.pending.length !== 3) {{
        throw new Error("unexpected initial counts");
    }}
    if (!Object.isFrozen(st0) || !Object.isFrozen(st0.applied) || !Object.isFrozen(st0.pending)) {{
        throw new Error("status should be frozen");
    }}

    const tables0 = await db.query(sql`SELECT name FROM sqlite_master WHERE type = 'table'`);
    if (tables0.length !== 0) {{
        throw new Error("status() must not create ledger tables on empty DB");
    }}

    const p0 = await plan(db, {mig_lit});
    if (p0.direction !== "up" || p0.currentVersion !== null || p0.targetVersion !== 3 || p0.steps.length !== 3) {{
        throw new Error("unexpected initial plan");
    }}
    const tables1 = await db.query(sql`SELECT name FROM sqlite_master WHERE type = 'table'`);
    if (tables1.length !== 0) {{
        throw new Error("plan() must not create ledger tables on empty DB");
    }}

    const r1 = await up(db, {mig_lit}, {{ step: 2 }});
    if (r1.direction !== "up" || r1.applied.length !== 2 || r1.currentVersion !== 2 || r1.appliedCount !== 2) {{
        throw new Error("unexpected step=2 up result: " + JSON.stringify(r1));
    }}

    const pDown = await plan(db, {mig_lit}, {{ direction: "down", step: 1 }});
    if (pDown.direction !== "down" || pDown.currentVersion !== 2 || pDown.targetVersion !== 1 || pDown.steps.length !== 1) {{
        throw new Error("unexpected down plan");
    }}

    const r2 = await up(db, {mig_lit}, {{ to: 3 }});
    if (r2.applied.length !== 1 || r2.applied[0].version !== 3 || r2.currentVersion !== 3 || r2.appliedCount !== 3) {{
        throw new Error("unexpected to=3 up result");
    }}

    const vOnline = await verify({mig_lit}, db);
    if (!vOnline.valid || vOnline.driver !== "sqlite" || vOnline.localCount !== 3 || vOnline.appliedCount !== 3 || vOnline.pendingCount !== 0) {{
        throw new Error("unexpected online verify result");
    }}

    const vOffline = await verify({mig_lit});
    if (!vOffline.valid || vOffline.driver !== null || vOffline.localCount !== 3) {{
        throw new Error("unexpected offline verify result");
    }}

    await db.execute(sql`INSERT INTO users (id, email) VALUES (1, 'a@example.com')`);
    const q = await db.query(sql`SELECT email FROM users WHERE id = 1`);
    if (q[0].email !== "a@example.com") throw new Error("expected migrated table to work");

    const d1 = await down(db, {mig_lit});
    if (d1.direction !== "down" || d1.applied.length !== 1 || d1.applied[0].version !== 3 || d1.currentVersion !== 2 || d1.appliedCount !== 2) {{
        throw new Error("unexpected default down(step=1) result");
    }}

    const dAll = await down(db, {mig_lit}, {{ to: 0 }});
    if (dAll.applied.length !== 2 || dAll.currentVersion !== null || dAll.appliedCount !== 0) {{
        throw new Error("unexpected down(to=0) result");
    }}

    const tablesAfter = await db.query(sql`SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('users', 'posts', 'tags')`);
    if (tablesAfter.length !== 0) {{
        throw new Error("expected all app tables dropped after down(to=0)");
    }}
}} finally {{
    await db.close();
}}
"#
    );
    run_js(&script);
}

#[test]
fn targets_dbconfig_and_dsn_with_preloaded_and_bindings() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mig_dir = dir.path().join("migrations");
    fs::create_dir(&mig_dir).expect("create migrations dir");
    fs::write(
        mig_dir.join("0001_cfg.up.sql"),
        "CREATE TABLE {{cfg_tbl}} (id INTEGER PRIMARY KEY);",
    )
    .expect("0001 up");
    fs::write(mig_dir.join("0001_cfg.down.sql"), "DROP TABLE {{cfg_tbl}};").expect("0001 down");
    fs::write(
        mig_dir.join("0002_dsn.up.sql"),
        "CREATE TABLE {{dsn_tbl}} (id INTEGER PRIMARY KEY);",
    )
    .expect("0002 up");
    fs::write(mig_dir.join("0002_dsn.down.sql"), "DROP TABLE {{dsn_tbl}};").expect("0002 down");

    let db_path = dir.path().join("app.sqlite");
    let dsn = format!("sqlite:{}", db_path.display());

    let mig_lit = json_str(&mig_dir);
    let db_lit = json_str(&db_path);
    let dsn_lit = json_str_raw(&dsn);

    let script = format!(
        r#"
import {{ openSqlite, sql }} from "vael:db";
import {{ loadMigrations, status, up, verify }} from "vael:db/migrate";

const bindings = {{ cfg_tbl: "alpha_records", dsn_tbl: "beta_records" }};
const preloaded = await loadMigrations({mig_lit}, {{ bindings, dialect: "sqlite" }});

const cfgTarget = {{ driver: "sqlite", database: {db_lit} }};
const r1 = await up(cfgTarget, preloaded, {{ step: 1, bindings, table: "custom_ledger" }});
if (r1.currentVersion !== 1 || r1.appliedCount !== 1) throw new Error("config target step=1 failed");

const r2 = await up({dsn_lit}, {mig_lit}, {{ bindings, table: "custom_ledger" }});
if (r2.currentVersion !== 2 || r2.appliedCount !== 2) throw new Error("dsn target step=2 failed");

const st = await status({dsn_lit}, {mig_lit}, {{ bindings, table: "custom_ledger" }});
if (!st.initialized || !st.healthy || st.table !== "custom_ledger" || st.applied.length !== 2) {{
    throw new Error("unexpected status on custom ledger: " + JSON.stringify(st));
}}

await verify(preloaded, cfgTarget, {{ bindings, table: "custom_ledger" }});

const db = await openSqlite({db_lit});
try {{
    const rows = await db.query(
        sql`SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('alpha_records', 'beta_records', 'custom_ledger') ORDER BY name`,
    );
    if (rows.length !== 3) {{
        throw new Error("expected both bound tables and custom_ledger to exist");
    }}
}} finally {{
    await db.close();
}}
"#
    );
    run_js(&script);
}

fn json_str_raw(s: &str) -> String {
    serde_json::to_string(s).expect("json string")
}

#[test]
fn drift_missing_down_flatten_baseline_unsupported_and_closed_errors() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mig_dir = dir.path().join("migrations");
    fs::create_dir(&mig_dir).expect("create migrations dir");
    fs::write(
        mig_dir.join("0001_one.up.sql"),
        "CREATE TABLE one (id INTEGER PRIMARY KEY);",
    )
    .expect("0001 up");
    fs::write(
        mig_dir.join("0002_no_down.up.sql"),
        "CREATE TABLE two (id INTEGER PRIMARY KEY);",
    )
    .expect("0002 up");

    let baseline_file = dir.path().join("0003_baseline.up.sql");
    fs::write(
        &baseline_file,
        "CREATE TABLE one (id INTEGER PRIMARY KEY);\nCREATE TABLE two (id INTEGER PRIMARY KEY);\n",
    )
    .expect("baseline sql");

    let drift_dir = dir.path().join("drift_migrations");
    fs::create_dir(&drift_dir).expect("create drift dir");
    fs::write(
        drift_dir.join("0001_one.up.sql"),
        "CREATE TABLE one (id INTEGER PRIMARY KEY, extra TEXT);",
    )
    .expect("drifted 0001 up");
    fs::write(
        drift_dir.join("0002_no_down.up.sql"),
        "CREATE TABLE two (id INTEGER PRIMARY KEY);",
    )
    .expect("unchanged 0002 up");

    let flat_dir = dir.path().join("flattened_migrations");
    fs::create_dir(&flat_dir).expect("create flat dir");
    fs::copy(&baseline_file, flat_dir.join("0003_baseline.up.sql")).expect("copy baseline");
    fs::write(
        flat_dir.join("0004_four.up.sql"),
        "CREATE TABLE four (id INTEGER PRIMARY KEY);",
    )
    .expect("0004 up");
    fs::write(flat_dir.join("0004_four.down.sql"), "DROP TABLE four;").expect("0004 down");

    let mig_lit = json_str(&mig_dir);
    let drift_lit = json_str(&drift_dir);
    let base_lit = json_str(&baseline_file);
    let flat_lit = json_str(&flat_dir);

    let script = format!(
        r#"
import {{ openSqlite }} from "vael:db";
import {{ DbError, down, flatten, reconcile, status, up, verify }} from "vael:db/migrate";

const db = await openSqlite(":memory:");

// Apply 0001 and 0002 (no down on 0002)
await up(db, {mig_lit});

// 1. Missing down error
let caught = null;
try {{
    await down(db, {mig_lit});
}} catch (err) {{
    caught = err;
}}
if (!(caught instanceof DbError) || caught.code !== "MIGRATION_MISSING_DOWN") {{
    throw new Error(`expected MIGRATION_MISSING_DOWN, got ${{caught?.code}}: ${{caught?.message}}`);
}}

// 2. Drift inspection & verify/up failure
const driftedStatus = await status(db, {drift_lit});
if (driftedStatus.healthy || !driftedStatus.drift || driftedStatus.drift.kind !== "modified") {{
    throw new Error("expected modified drift in status: " + JSON.stringify(driftedStatus));
}}
caught = null;
try {{
    await verify({drift_lit}, db);
}} catch (err) {{
    caught = err;
}}
if (!(caught instanceof DbError) || caught.code !== "MIGRATION_DRIFT") {{
    throw new Error(`expected MIGRATION_DRIFT, got ${{caught?.code}}`);
}}

// 3. Unsupported reconcile on SQLite
caught = null;
try {{
    await reconcile(db, {{ migrations: {mig_lit}, outcome: "applied" }});
}} catch (err) {{
    caught = err;
}}
if (!(caught instanceof DbError) || caught.code !== "UNSUPPORTED") {{
    throw new Error(`expected UNSUPPORTED for reconcile on sqlite, got ${{caught?.code}}`);
}}

// 4. Flatten legacy v1..v2 into 0003_baseline, apply v4, then down to 0 rejects baseline
await flatten(db, {{ migrations: {mig_lit}, baseline: {base_lit} }});
const afterFlat = await up(db, {flat_lit}, {{ baselineVersion: 3 }});
if (afterFlat.currentVersion !== 4 || afterFlat.applied.length !== 1) {{
    throw new Error("expected v4 applied after flatten");
}}

await down(db, {flat_lit}, {{ baselineVersion: 3, step: 1 }});
caught = null;
try {{
    await down(db, {flat_lit}, {{ baselineVersion: 3, to: 0 }});
}} catch (err) {{
    caught = err;
}}
if (!(caught instanceof DbError) || caught.code !== "MIGRATION_BASELINE") {{
    throw new Error(`expected MIGRATION_BASELINE, got ${{caught?.code}}: ${{caught?.message}}`);
}}

// 5. Closed handle throws CLOSED
await db.close();
caught = null;
try {{
    await status(db, {flat_lit});
}} catch (err) {{
    caught = err;
}}
if (!(caught instanceof DbError) || caught.code !== "CLOSED") {{
    throw new Error(`expected CLOSED on closed handle, got ${{caught?.code}}`);
}}
"#
    );
    run_js(&script);
}

#[test]
fn rejects_proxies_getters_and_prototype_pollution() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mig_dir = dir.path().join("migrations");
    fs::create_dir(&mig_dir).expect("create migrations dir");
    fs::write(
        mig_dir.join("0001_init.up.sql"),
        "CREATE TABLE t (id INTEGER PRIMARY KEY);",
    )
    .expect("0001 up");
    let mig_lit = json_str(&mig_dir);

    let script = format!(
        r#"
import {{ openSqlite }} from "vael:db";
import {{ DbError, loadMigrations, status, up }} from "vael:db/migrate";

let trapFired = false;
const proxyObj = new Proxy({{ driver: "sqlite", database: ":memory:" }}, {{
    get() {{
        trapFired = true;
        return undefined;
    }},
    ownKeys() {{
        trapFired = true;
        return [];
    }},
}});

for (const badCall of [
    () => status(proxyObj, {mig_lit}),
    () => status(":memory:", {mig_lit}, proxyObj),
    () => loadMigrations({mig_lit}, proxyObj),
]) {{
    let caught = null;
    try {{
        await badCall();
    }} catch (err) {{
        caught = err;
    }}
    if (!(caught instanceof DbError) || (caught.code !== "INVALID_PARAM" && caught.code !== "CONFIG")) {{
        throw new Error(`expected INVALID_PARAM/CONFIG for proxy, got ${{caught?.code}}`);
    }}
}}
if (trapFired) throw new Error("Proxy trap must never be invoked");

let getterFired = false;
const getterOpts = {{}};
Object.defineProperty(getterOpts, "table", {{
    enumerable: true,
    get() {{
        getterFired = true;
        return "oops";
    }},
}});

const getterConfig = {{ driver: "sqlite" }};
Object.defineProperty(getterConfig, "database", {{
    enumerable: true,
    get() {{
        getterFired = true;
        return ":memory:";
    }},
}});

const db = await openSqlite(":memory:");
try {{
    const loaded = await loadMigrations({mig_lit});
    const getterArr = [loaded[0]];
    Object.defineProperty(getterArr, 0, {{
        enumerable: true,
        get() {{
            getterFired = true;
            return loaded[0];
        }},
    }});

    const protoPolluted = Object.assign(Object.create({{ inherited: 1 }}), {{ step: 1 }});

    for (const [label, fn] of [
        ["getterOpts", () => status(db, {mig_lit}, getterOpts)],
        ["getterConfig", () => status(getterConfig, {mig_lit})],
        ["getterArr", () => status(db, getterArr)],
        ["protoPolluted", () => up(db, {mig_lit}, protoPolluted)],
    ]) {{
        let caught = null;
        try {{
            await fn();
        }} catch (err) {{
            caught = err;
        }}
        if (!(caught instanceof DbError) || (caught.code !== "INVALID_PARAM" && caught.code !== "CONFIG")) {{
            throw new Error(`${{label}}: expected INVALID_PARAM/CONFIG, got ${{caught?.code}}: ${{caught?.message}}`);
        }}
    }}
    if (getterFired) throw new Error("accessor getter must never be invoked");
}} finally {{
    await db.close();
}}
"#
    );
    run_js(&script);
}
