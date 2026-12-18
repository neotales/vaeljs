//! Integration tests for `vael:db`, driven through V8 `Runtime`.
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

#[test]
fn module_identity_and_specifier_resolution() {
    run_js(
        r#"
import {
    DbError,
    col,
    defineDbProvider,
    deleteFrom,
    func,
    insertInto,
    listDbProviders,
    open,
    openSqlite,
    registerDbProvider,
    select,
    sql,
    table,
    unregisterDbProvider,
    update,
} from "vael:db";
import * as ns from "vael:db";

const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:db")) throw new Error("vael:db missing from list");
if (list.includes("db")) throw new Error("bare db listed");

const reg = Vael.getBuiltInModule("vael:db");
if (!reg || typeof reg !== "object") throw new Error("registry missing vael:db");
if (Vael.getBuiltInModule("vael:db") !== reg) throw new Error("registry not cached");
if (Vael.getBuiltInModule("db") !== undefined) throw new Error("bare db accepted");

const dyn = await import("vael:db");
if (dyn === reg) throw new Error("namespace must be distinct from registry");
for (const [name, val] of [
    ["open", open],
    ["openSqlite", openSqlite],
    ["DbError", DbError],
    ["sql", sql],
    ["table", table],
    ["col", col],
    ["func", func],
    ["select", select],
    ["insertInto", insertInto],
    ["update", update],
    ["deleteFrom", deleteFrom],
    ["defineDbProvider", defineDbProvider],
    ["registerDbProvider", registerDbProvider],
    ["unregisterDbProvider", unregisterDbProvider],
    ["listDbProviders", listDbProviders],
]) {
    if (dyn[name] !== val || reg[name] !== val) {
        throw new Error(`${name} identity mismatch`);
    }
}
if (
    Object.keys(ns).sort().join(",") !==
    "DbError,col,defineDbProvider,deleteFrom,func,insertInto,listDbProviders,open,openSqlite,registerDbProvider,select,sql,table,unregisterDbProvider,update"
) {
    throw new Error(`unexpected exports: ${Object.keys(ns).sort().join(",")}`);
}
if (import.meta.resolve("vael:db") !== "vael:db") throw new Error("resolve failed");
if (import.meta.resolve("VAEL:db") !== "vael:db") throw new Error("scheme case-fold failed");
"#,
    );
}

#[test]
fn sqlite_memory_and_file_crud_named_and_positional() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("app.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

    run_js(&format!(
        r#"
import {{ open, openSqlite }} from "vael:db";

// 1. Default in-memory SQLite via openSqlite()
const mem = await openSqlite();
await mem.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, age INTEGER NOT NULL)");
const ins1 = await mem.execute(
    "INSERT INTO users (id, name, age) VALUES (@id, @name, @age)",
    {{ id: 1, name: "Ada", age: 36 }},
);
if (ins1.rowsAffected !== 1) throw new Error(`expected 1 row affected, got ${{ins1.rowsAffected}}`);

const ins2 = await mem.execute(
    "INSERT INTO users (id, name, age) VALUES (?, ?, ?)",
    [2, "Grace", 42],
);
if (ins2.rowsAffected !== 1) throw new Error(`expected 1 row affected, got ${{ins2.rowsAffected}}`);

const all = await mem.query("SELECT id, name, age FROM users ORDER BY id ASC");
if (all.length !== 2) throw new Error(`expected 2 rows, got ${{all.length}}`);
if (all[0].id !== 1 || all[0].name !== "Ada" || all[0].age !== 36) {{
    throw new Error(`unexpected row 0: ${{JSON.stringify(all[0])}}`);
}}
if (all[1].id !== 2 || all[1].name !== "Grace" || all[1].age !== 42) {{
    throw new Error(`unexpected row 1: ${{JSON.stringify(all[1])}}`);
}}

const upd = await mem.execute("UPDATE users SET age = @age WHERE name = @name", {{ name: "Ada", age: 37 }});
if (upd.rowsAffected !== 1) throw new Error("update affected mismatch");

const one = await mem.queryOne("SELECT name, age FROM users WHERE id = ?", [1]);
if (!one || one.name !== "Ada" || one.age !== 37) throw new Error("queryOne mismatch");

const none = await mem.queryOne("SELECT name FROM users WHERE id = ?", [999]);
if (none !== null) throw new Error(`expected null, got ${{JSON.stringify(none)}}`);

const del = await mem.execute("DELETE FROM users WHERE id = ?", [2]);
if (del.rowsAffected !== 1) throw new Error("delete affected mismatch");

await mem.close();

// 2. File-backed SQLite via open(configObject) and open(jsonString)
const filePath = {db_path_json};
const fileDb1 = await open({{ driver: "sqlite", database: filePath }});
await fileDb1.execute("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)");
await fileDb1.execute("INSERT INTO notes (id, body) VALUES (@id, @body)", {{ id: 10, body: "persisted" }});
await fileDb1.close();

const fileDb2 = await open(JSON.stringify({{ driver: "sqlite", database: filePath }}));
const persisted = await fileDb2.queryOne("SELECT body FROM notes WHERE id = ?", [10]);
if (!persisted || persisted.body !== "persisted") {{
    throw new Error(`persistence failed: ${{JSON.stringify(persisted)}}`);
}}
await fileDb2.close();
"#,
    ));
}

#[test]
fn all_value_types_and_rab_uint8array_round_trip() {
    run_js(
        r#"
import { openSqlite } from "vael:db";

const db = await openSqlite();
await db.execute(
    "CREATE TABLE items (id INTEGER PRIMARY KEY, n TEXT, flag INTEGER, big INTEGER, score REAL, txt TEXT, raw BLOB)"
);

const bigSafe = Number.MAX_SAFE_INTEGER;
const bigIntVal = 9_007_199_254_740_993n; // MAX_SAFE_INTEGER + 2 (beyond safe JS number)
const bytes = new Uint8Array([0, 1, 127, 128, 255]);

// Resizable ArrayBuffer view
const rab = new ArrayBuffer(4, { maxByteLength: 16 });
const rabView = new Uint8Array(rab, 1, 2);
rabView.set([0xde, 0xad]);
rab.resize(8);

await db.execute(
    "INSERT INTO items (id, n, flag, big, score, txt, raw) VALUES (@id, @n, @flag, @big, @score, @txt, @raw)",
    {
        id: bigSafe,
        n: null,
        flag: true,
        big: bigIntVal,
        score: 3.25,
        txt: "hello 🌍",
        raw: bytes,
    },
);

await db.execute(
    "INSERT INTO items (id, n, flag, big, score, txt, raw) VALUES (?, ?, ?, ?, ?, ?, ?)",
    [2, null, false, -9_007_199_254_740_995n, -1.5, "rab", rabView],
);

// R7: shrink RAB so rabView becomes out of bounds. The direct
// `uint8Set(copy, view)` snapshot now throws TypeError instead of
// silently binding an empty blob (the pre-R7 pinned behavior).
rab.resize(1);
if (rabView.length !== 0) throw new Error("expected shrunk view length 0");
let shrunkErr = null;
try {
    await db.execute(
        "INSERT INTO items (id, n, flag, big, score, txt, raw) VALUES (?, ?, ?, ?, ?, ?, ?)",
        [3, null, false, 0n, 0.5, "empty-rab", rabView],
    );
} catch (e) {
    shrunkErr = e;
}
if (!(shrunkErr instanceof TypeError)) {
    throw new Error(`expected TypeError for shrunk rab view, got ${shrunkErr}`);
}

const r1 = await db.queryOne("SELECT id, n, flag, big, score, txt, raw FROM items WHERE id = ?", [bigSafe]);
if (!r1) throw new Error("missing r1");
if (r1.id !== bigSafe || typeof r1.id !== "number") throw new Error(`safe int mismatch: ${r1.id}`);
if (r1.n !== null) throw new Error(`null mismatch: ${r1.n}`);
if (r1.flag !== 1) throw new Error(`bool mismatch: ${r1.flag}`);
if (r1.big !== bigIntVal || typeof r1.big !== "bigint") throw new Error(`bigint mismatch: ${r1.big}`);
if (r1.score !== 3.25) throw new Error(`float mismatch: ${r1.score}`);
if (r1.txt !== "hello 🌍") throw new Error(`text mismatch: ${r1.txt}`);
if (!(r1.raw instanceof Uint8Array) || r1.raw.length !== 5 || r1.raw[0] !== 0 || r1.raw[4] !== 255) {
    throw new Error("bytes roundtrip mismatch");
}

const r2 = await db.queryOne("SELECT big, raw FROM items WHERE id = ?", [2]);
if (!r2 || r2.big !== -9_007_199_254_740_995n) throw new Error("negative bigint mismatch");
if (!(r2.raw instanceof Uint8Array) || r2.raw.length !== 2 || r2.raw[0] !== 0xde || r2.raw[1] !== 0xad) {
    throw new Error("rab bytes mismatch");
}

const r3 = await db.queryOne("SELECT raw FROM items WHERE id = ?", [3]);
if (r3 !== null) {
    throw new Error("shrunk rab view must not bind any row (no empty blob)");
}

await db.close();
"#,
    );
}

#[test]
fn rejects_invalid_params_binding_mismatches_and_cardinality() {
    run_js(
        r#"
import { DbError, openSqlite } from "vael:db";

const db = await openSqlite();
await db.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)");
await db.execute("INSERT INTO users (id, name) VALUES (1, 'Ada')");
await db.execute("INSERT INTO users (id, name) VALUES (2, 'Grace')");

async function expectCode(fn, expectedCodes, label) {
    let err = null;
    try {
        await fn();
    } catch (e) {
        err = e;
    }
    if (!err) throw new Error(`${label}: expected error, got success`);
    if (!(err instanceof DbError) || !(err instanceof Error)) {
        throw new Error(`${label}: expected DbError instance, got ${err}`);
    }
    const allowed = Array.isArray(expectedCodes) ? expectedCodes : [expectedCodes];
    if (!allowed.includes(err.code)) {
        throw new Error(`${label}: expected code in ${JSON.stringify(allowed)}, got ${err.code} (${err.message})`);
    }
    return err;
}

// Mixed named + positional
await expectCode(
    () => db.query("SELECT * FROM users WHERE id = ? AND name = @name", { name: "Ada" }),
    ["PARAMETER", "SQL"],
    "mixed named + positional",
);

// Missing named param
await expectCode(
    () => db.query("SELECT * FROM users WHERE id = @id", {}),
    "PARAMETER",
    "missing named param",
);

// Unused named param
await expectCode(
    () => db.query("SELECT * FROM users WHERE id = @id", { id: 1, extra: 2 }),
    "PARAMETER",
    "unused named param",
);

// Missing positional param
await expectCode(
    () => db.query("SELECT * FROM users WHERE id = ?", []),
    "PARAMETER",
    "missing positional param",
);

// Unused positional param
await expectCode(
    () => db.query("SELECT * FROM users WHERE id = ?", [1, 2]),
    "PARAMETER",
    "unused positional param",
);

// Cardinality > 1 in queryOne
await expectCode(
    () => db.queryOne("SELECT id FROM users"),
    "CARDINALITY",
    "queryOne cardinality",
);

// Invalid JS params -> INVALID_PARAM
const detached = new Uint8Array(new ArrayBuffer(4));
detached.buffer.transfer();

const badParams = [
    ["undefined in array", [undefined]],
    ["undefined in object", { id: undefined }],
    ["NaN", [NaN]],
    ["Infinity", [Infinity]],
    ["-Infinity", [-Infinity]],
    ["symbol", [Symbol("s")]],
    ["function", [() => {}]],
    ["nested object", [{ a: 1 }]],
    ["nested array", [[1]]],
    ["Date value", [new Date()]],
    ["top-level Date", new Date()],
    ["top-level primitive", 42],
    ["out-of-range positive bigint", [9223372036854775808n]],
    ["out-of-range negative bigint", [-9223372036854775809n]],
];

for (const [label, params] of badParams) {
    await expectCode(
        () => db.query("SELECT ? AS v", params),
        "INVALID_PARAM",
        label,
    );
}

// R7: a detached Uint8Array now rejects with TypeError from the
// direct `uint8Set(copy, view)` snapshot (superseding the pre-R7
// DbError INVALID_PARAM pin for this case).
let detachedErr = null;
try {
    await db.query("SELECT ? AS v", [detached]);
} catch (e) {
    detachedErr = e;
}
if (!(detachedErr instanceof TypeError)) {
    throw new Error(`detached Uint8Array: expected TypeError, got ${detachedErr}`);
}

await db.close();
"#,
    );
}

#[test]
fn transaction_commit_and_rollback_on_throw() {
    run_js(
        r#"
import { openSqlite } from "vael:db";

const db = await openSqlite();
await db.execute("CREATE TABLE accounts (id INTEGER PRIMARY KEY, balance INTEGER NOT NULL)");
await db.execute("INSERT INTO accounts (id, balance) VALUES (1, 100)");

// Commit path
const committed = await db.transaction(async (tx) => {
    await tx.execute("UPDATE accounts SET balance = balance - @amt WHERE id = @id", { amt: 30, id: 1 });
    const row = await tx.queryOne("SELECT balance FROM accounts WHERE id = ?", [1]);
    return row.balance;
});
if (committed !== 70) throw new Error(`unexpected committed balance: ${committed}`);
const afterCommit = await db.queryOne("SELECT balance FROM accounts WHERE id = ?", [1]);
if (afterCommit.balance !== 70) throw new Error("commit not persisted");

// Rollback path with custom error preserved
class CustomBoom extends Error {
    constructor() {
        super("business rule failed");
        this.tag = "KEEP_ME";
    }
}

let leakedTx = null;
let caught = null;
try {
    await db.transaction(async (tx) => {
        leakedTx = tx;
        await tx.execute("UPDATE accounts SET balance = 999 WHERE id = 1");
        throw new CustomBoom();
    });
} catch (err) {
    caught = err;
}
if (!(caught instanceof CustomBoom) || caught.tag !== "KEEP_ME") {
    throw new Error(`original error not rethrown cleanly: ${caught}`);
}
const afterRollback = await db.queryOne("SELECT balance FROM accounts WHERE id = ?", [1]);
if (afterRollback.balance !== 70) {
    throw new Error(`rollback did not discard changes: ${afterRollback.balance}`);
}

// Leaked tx handle must refuse post-transaction use with CLOSED
let postTxErr = null;
try {
    await leakedTx.query("SELECT 1");
} catch (err) {
    postTxErr = err;
}
if (!postTxErr || postTxErr.code !== "CLOSED") {
    throw new Error(`expected CLOSED on leaked tx, got ${postTxErr}`);
}

await db.close();
"#,
    );
}

#[test]
fn close_idempotency_post_close_refusal_and_async_dispose() {
    run_js(
        r#"
import { openSqlite } from "vael:db";

const db = await openSqlite();
await db.queryOne("SELECT 1");

await db.close();
// Idempotent second close
await db.close();

for (const op of [
    () => db.execute("CREATE TABLE IF NOT EXISTS post_close (id INTEGER PRIMARY KEY)"),
    () => db.query("SELECT 1"),
    () => db.queryOne("SELECT 1"),
    () => db.transaction(async () => {}),
]) {
    let err = null;
    try {
        await op();
    } catch (e) {
        err = e;
    }
    if (!err || err.code !== "CLOSED") {
        throw new Error(`expected CLOSED after close, got ${err}`);
    }
}

// await using / Symbol.asyncDispose
let disposedHandle = null;
{
    await using scoped = await openSqlite();
    disposedHandle = scoped;
    if (typeof scoped[Symbol.asyncDispose] !== "function") {
        throw new Error("missing Symbol.asyncDispose");
    }
    const row = await scoped.queryOne("SELECT 42 AS answer");
    if (!row || row.answer !== 42) throw new Error("query inside await using failed");
}

let errAfterScope = null;
try {
    await disposedHandle.query("SELECT 1");
} catch (e) {
    errAfterScope = e;
}
if (!errAfterScope || errAfterScope.code !== "CLOSED") {
    throw new Error(`expected CLOSED after await using exit, got ${errAfterScope}`);
}
"#,
    );
}

#[cfg(not(feature = "vael-db-all"))]
#[test]
fn unsupported_network_driver_and_provider_errors_are_redacted() {
    run_js(
        r#"
import { DbError, open, openSqlite } from "vael:db";

const secretHost = "secret-db.internal.example";
const secretUser = "super_secret_user";
const secretPass = "super_secret_password_987";
const secretDbName = "secret_prod_db";

for (const driver of ["postgres", "mysql", "mariadb", "mssql"]) {
    let netErr = null;
    try {
        await open({
            driver,
            host: secretHost,
            database: secretDbName,
            user: secretUser,
            password: secretPass,
            tls: true,
        });
    } catch (e) {
        netErr = e;
    }
    if (!(netErr instanceof DbError)) throw new Error(`${driver}: expected DbError, got ${netErr}`);
    if (netErr.code !== "DRIVER_UNAVAILABLE") {
        throw new Error(`${driver}: expected DRIVER_UNAVAILABLE, got ${netErr.code}`);
    }
    for (const secret of [secretHost, secretUser, secretPass, secretDbName]) {
        if (netErr.message.includes(secret) || String(netErr).includes(secret)) {
            throw new Error(`${driver}: network error leaked secret: ${secret}`);
        }
    }
}

// Invalid config does not leak config values
let cfgErr = null;
try {
    await open({
        driver: "sqlite",
        database: "/tmp/secret-path/app.db",
        password: secretPass,
    });
} catch (e) {
    cfgErr = e;
}
if (!(cfgErr instanceof DbError) || cfgErr.code !== "CONFIG") {
    throw new Error(`expected CONFIG, got ${cfgErr}`);
}
for (const secret of ["/tmp/secret-path/app.db", secretPass]) {
    if (cfgErr.message.includes(secret)) {
        throw new Error(`config error leaked value: ${secret}`);
    }
}

// Provider constraint error does not leak SQL or param value
const db = await openSqlite();
await db.execute("CREATE TABLE uniq (id INTEGER PRIMARY KEY, secret TEXT NOT NULL)");
await db.execute("INSERT INTO uniq (id, secret) VALUES (1, ?)", ["top_secret_val"]);

let dbErr = null;
try {
    await db.execute("INSERT INTO uniq (id, secret) VALUES (1, ?)", ["leaked_param_xyz"]);
} catch (e) {
    dbErr = e;
}
if (!(dbErr instanceof DbError) || dbErr.code !== "DATABASE") {
    throw new Error(`expected DATABASE, got ${dbErr}`);
}
if (dbErr.databaseKind !== "Constraint") {
    throw new Error(`expected databaseKind === 'Constraint', got ${dbErr.databaseKind}`);
}
for (const sensitive of ["uniq", "leaked_param_xyz", "INSERT"]) {
    if (dbErr.message.includes(sensitive)) {
        throw new Error(`database error leaked sensitive text: ${sensitive}`);
    }
}
await db.close();
"#,
    );
}

#[cfg(feature = "vael-db-all")]
#[test]
fn enabled_network_drivers_attempt_wire_connect_and_redact_errors() {
    use std::io::Write as _;
    use std::net::TcpListener;

    let mut ports = Vec::new();
    let mut handles = Vec::new();
    for _ in 0..4 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        ports.push(port);
        handles.push(std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"NOT_VALID_SQL_HANDSHAKE\r\n");
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }));
    }

    run_js(&format!(
        r#"
import {{ DbError, open }} from "vael:db";

const secretUser = "super_secret_user";
const secretPass = "super_secret_password_987";
const secretDbName = "secret_prod_db";
const cases = [
    ["postgres", {pg_port}],
    ["mysql", {mysql_port}],
    ["mariadb", {maria_port}],
    ["mssql", {mssql_port}],
];

for (const [driver, port] of cases) {{
    let err = null;
    try {{
        await open({{
            driver,
            host: "127.0.0.1",
            port,
            database: secretDbName,
            user: secretUser,
            password: secretPass,
            tls: false,
            max_connections: 2,
            connect_timeout_ms: 2000,
        }});
    }} catch (e) {{
        err = e;
    }}
    if (!(err instanceof DbError)) {{
        throw new Error(`${{driver}}: expected DbError, got ${{err}}`);
    }}
    if (err.code !== "DATABASE") {{
        throw new Error(`${{driver}}: expected DATABASE, got ${{err.code}} (${{err.message}})`);
    }}
    if (err.databaseKind !== "Connection" && err.databaseKind !== "Timeout") {{
        throw new Error(`${{driver}}: unexpected databaseKind ${{err.databaseKind}}`);
    }}
    for (const secret of ["127.0.0.1", String(port), secretUser, secretPass, secretDbName]) {{
        if (err.message.includes(secret) || String(err).includes(secret)) {{
            throw new Error(`${{driver}}: error leaked secret: ${{secret}}`);
        }}
    }}
}}
"#,
        pg_port = ports[0],
        mysql_port = ports[1],
        maria_port = ports[2],
        mssql_port = ports[3],
    ));

    for handle in handles {
        handle.join().expect("server thread");
    }
}

#[test]
fn i64_min_max_and_proto_column_round_trip() {
    run_js(
        r#"
import { openSqlite } from "vael:db";

const db = await openSqlite();
await db.execute("CREATE TABLE extremes (id INTEGER PRIMARY KEY, val INTEGER NOT NULL)");
const minI64 = -9223372036854775808n;
const maxI64 = 9223372036854775807n;

await db.execute("INSERT INTO extremes (id, val) VALUES (?, ?)", [1, minI64]);
await db.execute("INSERT INTO extremes (id, val) VALUES (?, ?)", [2, maxI64]);

const rMin = await db.queryOne("SELECT val FROM extremes WHERE id = ?", [1]);
if (!rMin || rMin.val !== minI64 || typeof rMin.val !== "bigint") {
    throw new Error(`i64::MIN mismatch: ${rMin?.val}`);
}

const rMax = await db.queryOne("SELECT val FROM extremes WHERE id = ?", [2]);
if (!rMax || rMax.val !== maxI64 || typeof rMax.val !== "bigint") {
    throw new Error(`i64::MAX mismatch: ${rMax?.val}`);
}

// Column literally named "__proto__" becomes an own data property without polluting prototype
const protoRow = await db.queryOne('SELECT 1 AS "__proto__"');
if (!protoRow) throw new Error("missing protoRow");
if (Object.getPrototypeOf(protoRow) !== Object.prototype) {
    throw new Error("row prototype was altered by __proto__ column");
}
const desc = Object.getOwnPropertyDescriptor(protoRow, "__proto__");
if (!desc || desc.value !== 1 || desc.enumerable !== true) {
    throw new Error(`__proto__ own data property mismatch: ${JSON.stringify(desc)}`);
}

await db.close();
"#,
    );
}

#[test]
fn hardened_param_parsing_rejects_proxies_getters_sparse_and_tampered_prototypes() {
    run_js(
        r#"
import { DbError, openSqlite } from "vael:db";

const db = await openSqlite();

async function expectInvalidParam(fn, label) {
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

// 1. Sparse arrays and oversized length
const sparse1 = [, 1];
await expectInvalidParam(() => db.query("SELECT ?, ?", sparse1), "leading sparse hole");

const sparse2 = [1, , 3];
await expectInvalidParam(() => db.query("SELECT ?, ?, ?", sparse2), "middle sparse hole");

const hugeSparse = [1];
hugeSparse.length = 0x80000000;
await expectInvalidParam(() => db.query("SELECT ?", hugeSparse), "huge sparse array");

// Too many dense params (> MAX_DB_PARAMS)
const tooMany = new Array(4097).fill(1);
await expectInvalidParam(() => db.query("SELECT 1", tooMany), "over MAX_DB_PARAMS positional");

// 2. Proxy params (must not invoke traps)
let proxyTrapCalled = false;
const proxyArr = new Proxy([1], {
    get() {
        proxyTrapCalled = true;
        return 1;
    },
    getOwnPropertyDescriptor() {
        proxyTrapCalled = true;
        return { value: 1, writable: true, enumerable: true, configurable: true };
    },
});
await expectInvalidParam(() => db.query("SELECT ?", proxyArr), "proxy array");
if (proxyTrapCalled) throw new Error("proxy array trap was invoked");

const proxyObj = new Proxy({ a: 1 }, {
    ownKeys() {
        proxyTrapCalled = true;
        return ["a"];
    },
    get() {
        proxyTrapCalled = true;
        return 1;
    },
});
await expectInvalidParam(() => db.query("SELECT @a", proxyObj), "proxy object");
if (proxyTrapCalled) throw new Error("proxy object trap was invoked");

// 3. Accessor getters on array and plain object (must never invoke getter)
let getterCalled = false;
const objWithGetter = {};
Object.defineProperty(objWithGetter, "a", {
    enumerable: true,
    get() {
        getterCalled = true;
        return 1;
    },
});
await expectInvalidParam(() => db.query("SELECT @a", objWithGetter), "object getter");
if (getterCalled) throw new Error("object getter was invoked");

const arrWithGetter = [];
Object.defineProperty(arrWithGetter, "0", {
    enumerable: true,
    get() {
        getterCalled = true;
        return 1;
    },
});
await expectInvalidParam(() => db.query("SELECT ?", arrWithGetter), "array getter");
if (getterCalled) throw new Error("array getter was invoked");

// 4. Object.prototype / Array.prototype poisoning resilience
Object.defineProperty(Object.prototype, "code", {
    __proto__: null,
    configurable: true,
    set() {
        throw new Error("poisoned Object.prototype.code setter");
    },
});
Object.defineProperty(Object.prototype, "name", {
    __proto__: null,
    configurable: true,
    set() {
        throw new Error("poisoned Object.prototype.name setter");
    },
});
Object.defineProperty(Object.prototype, "value", {
    __proto__: null,
    configurable: true,
    get() {
        throw new Error("poisoned Object.prototype.value getter");
    },
});
Object.defineProperty(Object.prototype, "get", {
    __proto__: null,
    configurable: true,
    get() {
        throw new Error("poisoned Object.prototype.get getter");
    },
});
Object.defineProperty(Array.prototype, "0", {
    __proto__: null,
    configurable: true,
    get() {
        // deno_core's tick queue (FixedCircularBuffer in ext:core
        // 00_infra.js) is a sparse Array(2048) whose shift() reads
        // list[bottom] unconditionally, including for empty slots.
        // That host-internal receiver (length exactly 2048) is not
        // parameter parsing: returning undefined there (the value a
        // hole read would normally produce) keeps the host drain
        // alive whenever its bottom index wraps to 0, while every
        // other receiver -- notably the sparse parameter array below
        // -- still throws if anything GETs index 0 through the
        // prototype instead of using own-property descriptors.
        if (this.length === 2048) return undefined;
        throw new Error("poisoned Array.prototype[0] getter");
    },
});

try {
    // Normal positional & named queries still work under prototype poisoning
    const row1 = await db.queryOne("SELECT ? AS x", [42]);
    if (!row1 || row1.x !== 42) throw new Error("positional query failed under poisoning");

    const row2 = await db.queryOne("SELECT @y AS y", { y: "ok" });
    if (!row2 || row2.y !== "ok") throw new Error("named query failed under poisoning");

    // DbError construction & code/name remain unpoisoned
    await expectInvalidParam(() => db.query("SELECT ?", [,]), "sparse hole under Array.prototype[0] poison");
} finally {
    delete Object.prototype.code;
    delete Object.prototype.name;
    delete Object.prototype.value;
    delete Object.prototype.get;
    delete Array.prototype["0"];
}

await db.close();
"#,
    );
}

#[test]
fn transaction_rejects_nested_tx_direct_close_and_concurrent_db_close() {
    run_js(
        r#"
import { DbError, openSqlite } from "vael:db";

const db = await openSqlite();
await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, val TEXT NOT NULL)");

// 1. tx.transaction() and tx.close() reject with SQL
await db.transaction(async (tx) => {
    let nestedErr = null;
    try {
        await tx.transaction(async () => {});
    } catch (e) {
        nestedErr = e;
    }
    if (!(nestedErr instanceof DbError) || nestedErr.code !== "SQL") {
        throw new Error(`expected SQL for nested tx, got ${nestedErr}`);
    }

    let closeErr = null;
    try {
        await tx.close();
    } catch (e) {
        closeErr = e;
    }
    if (!(closeErr instanceof DbError) || closeErr.code !== "SQL") {
        throw new Error(`expected SQL for tx.close(), got ${closeErr}`);
    }

    await tx.execute("INSERT INTO items (id, val) VALUES (1, 'before-close')");
});

// 2. db.close() called during an active transaction:
//    tx finishes committing cleanly, while db is closed afterward.
await db.transaction(async (tx) => {
    await tx.execute("INSERT INTO items (id, val) VALUES (2, 'during-close')");
    await db.close();
    await tx.execute("INSERT INTO items (id, val) VALUES (3, 'after-db-close-still-in-tx')");
});

let postCloseErr = null;
try {
    await db.query("SELECT * FROM items");
} catch (e) {
    postCloseErr = e;
}
if (!(postCloseErr instanceof DbError) || postCloseErr.code !== "CLOSED") {
    throw new Error(`expected CLOSED on db after close during tx, got ${postCloseErr}`);
}

// 3. db.close() racing concurrently with db.transaction() start
const db2 = await openSqlite();
const txPromise = db2.transaction(async (tx) => {
    await tx.queryOne("SELECT 1");
    return "ok";
});
const closePromise = db2.close();
const [txSettled] = await Promise.allSettled([txPromise, closePromise]);
if (txSettled.status === "fulfilled") {
    if (txSettled.value !== "ok") throw new Error(`unexpected tx result: ${txSettled.value}`);
} else if (!(txSettled.reason instanceof DbError) || txSettled.reason.code !== "CLOSED") {
    throw new Error(`unexpected tx race rejection: ${txSettled.reason}`);
}
"#,
    );
}

#[test]
fn sqlite_uri_prefixes_and_query_flags_are_rejected_in_js() {
    run_js(
        r#"
import { DbError, open, openSqlite } from "vael:db";

for (const bad of [
    "file:app.sqlite",
    "file::memory:?cache=shared",
    "file:app.sqlite?mode=ro",
    "app.sqlite?vfs=memdb",
]) {
    let err1 = null;
    try {
        await openSqlite(bad);
    } catch (e) {
        err1 = e;
    }
    if (!(err1 instanceof DbError) || err1.code !== "CONFIG") {
        throw new Error(`expected CONFIG for openSqlite(${bad}), got ${err1}`);
    }

    let err2 = null;
    try {
        await open({ driver: "sqlite", database: bad });
    } catch (e) {
        err2 = e;
    }
    if (!(err2 instanceof DbError) || err2.code !== "CONFIG") {
        throw new Error(`expected CONFIG for open(${bad}), got ${err2}`);
    }
}
"#,
    );
}

#[test]
fn wal_concurrent_readers_writers_and_busy_contention() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("wal-js.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

    run_js(&format!(
        r#"
import {{ DbError, open }} from "vael:db";

const dbPath = {db_path_json};
const db = await open({{
    driver: "sqlite",
    database: dbPath,
    max_connections: 4,
    busy_timeout_ms: 15000,
}});

const walRow = await db.queryOne("PRAGMA journal_mode = WAL");
if (!walRow || walRow.journal_mode !== "wal") {{
    throw new Error(`expected WAL journal_mode, got ${{JSON.stringify(walRow)}}`);
}}

await db.execute("CREATE TABLE events (id INTEGER PRIMARY KEY, worker INTEGER NOT NULL, seq INTEGER NOT NULL)");

// Concurrent writers + readers across the WAL pool.
const tasks = [];
for (let worker = 0; worker < 4; worker++) {{
    tasks.push((async () => {{
        for (let seq = 0; seq < 20; seq++) {{
            await db.execute(
                "INSERT INTO events (id, worker, seq) VALUES (@id, @worker, @seq)",
                {{ id: worker * 100 + seq, worker, seq }},
            );
        }}
    }})());
}}
for (let reader = 0; reader < 4; reader++) {{
    tasks.push((async () => {{
        for (let i = 0; i < 15; i++) {{
            const row = await db.queryOne("SELECT COUNT(*) AS n FROM events");
            if (!row || row.n < 0 || row.n > 80) {{
                throw new Error(`unexpected concurrent read count: ${{JSON.stringify(row)}}`);
            }}
        }}
    }})());
}}
await Promise.all(tasks);

const afterBulk = await db.queryOne("SELECT COUNT(*) AS n FROM events");
if (!afterBulk || afterBulk.n !== 80) {{
    throw new Error(`expected 80 rows after concurrent writes, got ${{JSON.stringify(afterBulk)}}`);
}}

// Contention check with a second pool having short busy_timeout_ms.
const dbShort = await open({{
    driver: "sqlite",
    database: dbPath,
    max_connections: 1,
    busy_timeout_ms: 25,
}});

let notifyLocked;
const lockHeld = new Promise((r) => {{ notifyLocked = r; }});
let releaseLock;
const unlockGate = new Promise((r) => {{ releaseLock = r; }});

const writerTx = db.transaction(async (tx) => {{
    await tx.execute("INSERT INTO events (id, worker, seq) VALUES (999, 9, 9)");
    notifyLocked();
    await unlockGate;
}});

await lockHeld;

// Reader on dbShort reads committed WAL snapshot without blocking on writerTx.
const snap = await dbShort.queryOne("SELECT COUNT(*) AS n FROM events");
if (!snap || snap.n !== 80) {{
    throw new Error(`expected WAL snapshot count 80, got ${{JSON.stringify(snap)}}`);
}}

// Competing writer on dbShort fails cleanly with DbError(DATABASE / Busy).
let busyErr = null;
try {{
    await dbShort.execute("INSERT INTO events (id, worker, seq) VALUES (1000, 10, 10)");
}} catch (e) {{
    busyErr = e;
}}
if (!(busyErr instanceof DbError) || busyErr.code !== "DATABASE" || busyErr.databaseKind !== "Busy") {{
    throw new Error(`expected DbError(DATABASE, Busy), got ${{busyErr}} (kind=${{busyErr?.databaseKind}})`);
}}

releaseLock();
await writerTx;

// Subsequent write on dbShort succeeds after lock release.
await dbShort.execute("INSERT INTO events (id, worker, seq) VALUES (1000, 10, 10)");
const finalCount = await db.queryOne("SELECT COUNT(*) AS n FROM events");
if (!finalCount || finalCount.n !== 82) {{
    throw new Error(`expected 82 rows total, got ${{JSON.stringify(finalCount)}}`);
}}

await dbShort.close();
await db.close();
"#,
    ));
}

#[test]
fn pool_saturation_contention_and_recovery_after_tx_release() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("pool-sat.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

    run_js(&format!(
        r#"
import {{ open }} from "vael:db";

const db = await open({{
    driver: "sqlite",
    database: {db_path_json},
    max_connections: 2,
    busy_timeout_ms: 1000,
}});
await db.queryOne("PRAGMA journal_mode = WAL");
await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, tag TEXT NOT NULL)");

let entered1, entered2;
const tx1Ready = new Promise((r) => {{ entered1 = r; }});
const tx2Ready = new Promise((r) => {{ entered2 = r; }});
let release1, fail2;
const gate1 = new Promise((r) => {{ release1 = r; }});
const gate2 = new Promise((_, rej) => {{ fail2 = rej; }});

const p1 = db.transaction(async (tx) => {{
    await tx.execute("INSERT INTO items (id, tag) VALUES (1, 'tx1')");
    entered1();
    await gate1;
}});
const p2 = db.transaction(async (tx) => {{
    await tx.query("SELECT * FROM items");
    entered2();
    await gate2;
}});

await Promise.all([tx1Ready, tx2Ready]);

// Pool is now saturated at max_connections=2. A 3rd query must wait.
let thirdSettled = false;
const p3 = db.queryOne("SELECT COUNT(*) AS n FROM items").then((row) => {{
    thirdSettled = true;
    return row;
}});

const {{ setTimeout }} = await import("node:timers");
await new Promise((r) => setTimeout(r, 50));
if (thirdSettled) {{
    throw new Error("3rd query resolved while max_connections=2 were both held");
}}

// Release tx1 -> p3 unblocks and observes tx1's committed row.
release1();
await p1;
const row3 = await p3;
if (!row3 || row3.n !== 1) {{
    throw new Error(`expected count 1 after tx1 commit, got ${{JSON.stringify(row3)}}`);
}}

// Fail tx2 so it rolls back and releases/cleans up its pool slot.
fail2(new Error("abort-tx2"));
let caught2 = false;
try {{
    await p2;
}} catch (e) {{
    if (e.message === "abort-tx2") caught2 = true;
}}
if (!caught2) throw new Error("expected tx2 failure");

// Full pool capacity (2 concurrent transactions) recovers cleanly.
await Promise.all([
    db.transaction(async (tx) => {{
        await tx.execute("INSERT INTO items (id, tag) VALUES (2, 'rec1')");
    }}),
    db.transaction(async (tx) => {{
        await tx.execute("INSERT INTO items (id, tag) VALUES (3, 'rec2')");
    }}),
]);
const finalRow = await db.queryOne("SELECT COUNT(*) AS n FROM items");
if (!finalRow || finalRow.n !== 3) {{
    throw new Error(`expected 3 rows after pool recovery, got ${{JSON.stringify(finalRow)}}`);
}}

await db.close();
"#,
    ));
}

#[test]
fn transaction_durability_and_abrupt_runtime_drop_recovery() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("durability-js.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

    // Phase 1: Commit baseline row, perform explicit rollback, and leave an open
    // uncommitted transaction mid-flight when Runtime drops.
    run_js(&format!(
        r#"
import {{ open }} from "vael:db";

const db = await open({{
    driver: "sqlite",
    database: {db_path_json},
    max_connections: 2,
    busy_timeout_ms: 2000,
}});
await db.queryOne("PRAGMA journal_mode = WAL");
await db.execute("PRAGMA synchronous = FULL");
await db.execute("CREATE TABLE ledger (id INTEGER PRIMARY KEY, status TEXT NOT NULL)");

await db.transaction(async (tx) => {{
    await tx.execute("INSERT INTO ledger (id, status) VALUES (1, 'committed-before')");
}});

try {{
    await db.transaction(async (tx) => {{
        await tx.execute("INSERT INTO ledger (id, status) VALUES (2, 'explicit-rollback')");
        throw new Error("rollback-me");
    }});
}} catch {{
    // Expected rollback.
}}

let notifyInserted;
const inserted = new Promise((r) => {{ notifyInserted = r; }});
void db.transaction(async (tx) => {{
    await tx.execute("INSERT INTO ledger (id, status) VALUES (3, 'abrupt-uncommitted')");
    notifyInserted();
    await new Promise(() => {{}});
}});
await inserted;
"#,
    ));

    // Phase 2: Fresh V8 Runtime reopens the file and verifies integrity & recovery.
    run_js(&format!(
        r#"
import {{ open }} from "vael:db";

const db = await open({{
    driver: "sqlite",
    database: {db_path_json},
    max_connections: 2,
    busy_timeout_ms: 2000,
}});

const integrity = await db.queryOne("PRAGMA integrity_check");
if (!integrity || integrity.integrity_check !== "ok") {{
    throw new Error(`integrity_check failed: ${{JSON.stringify(integrity)}}`);
}}

const rows = await db.query("SELECT id, status FROM ledger ORDER BY id ASC");
if (rows.length !== 1 || rows[0].id !== 1 || rows[0].status !== "committed-before") {{
    throw new Error(`unexpected recovered rows: ${{JSON.stringify(rows)}}`);
}}

await db.transaction(async (tx) => {{
    await tx.execute("INSERT INTO ledger (id, status) VALUES (4, 'committed-after')");
}});
const finalRows = await db.query("SELECT id, status FROM ledger ORDER BY id ASC");
if (finalRows.length !== 2 || finalRows[1].id !== 4 || finalRows[1].status !== "committed-after") {{
    throw new Error(`unexpected post-recovery rows: ${{JSON.stringify(finalRows)}}`);
}}

await db.close();
"#,
    ));
}

#[test]
fn runtime_drop_with_open_pools_and_transactions_never_panics() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("drop-regression.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

    // Clean exit with open in-memory + file pools, pending queries, and
    // uncommitted mid-flight transactions held in the V8 isolate at Drop time.
    for iteration in 0..4 {
        let file = dir.path().join(format!("clean_{iteration}.js"));
        fs::write(
            &file,
            format!(
                r#"
import {{ open, openSqlite }} from "vael:db";

const mem = await openSqlite();
await mem.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
const fileDb = await open({{
    driver: "sqlite",
    database: {db_path_json},
    max_connections: 4,
    busy_timeout_ms: 5000,
}});
await fileDb.execute("CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, val TEXT)");

let ready;
const txStarted = new Promise((r) => {{ ready = r; }});
void fileDb.transaction(async (tx) => {{
    await tx.execute("INSERT OR REPLACE INTO items (id, val) VALUES (1, 'pending')");
    ready();
    await new Promise(() => {{}});
}});
await txStarted;
// Leave another pending connection checkout / query in flight when Runtime drops.
void mem.query("SELECT * FROM t");
"#
            ),
        )
        .expect("write clean drop script");
        let mut runtime = Runtime::new().expect("runtime");
        runtime.run_file(&file).expect("clean exit run");
        drop(runtime);
    }

    // Error exit (uncaught JS exception) while open pools and uncommitted
    // transactions are live inside the V8 isolate at Drop time.
    for iteration in 0..4 {
        let file = dir.path().join(format!("error_{iteration}.js"));
        fs::write(
            &file,
            format!(
                r#"
import {{ open, openSqlite }} from "vael:db";

const mem = await openSqlite();
await mem.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
const fileDb = await open({{
    driver: "sqlite",
    database: {db_path_json},
    max_connections: 4,
    busy_timeout_ms: 5000,
}});
await fileDb.execute("CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, val TEXT)");

let ready;
const txStarted = new Promise((r) => {{ ready = r; }});
void fileDb.transaction(async (tx) => {{
    await tx.execute("INSERT OR REPLACE INTO items (id, val) VALUES (2, 'error-path')");
    ready();
    await new Promise(() => {{}});
}});
await txStarted;
void mem.query("SELECT * FROM t");
throw new Error("intentional error exit with open vael:db resources");
"#
            ),
        )
        .expect("write error drop script");
        let mut runtime = Runtime::new().expect("runtime");
        let err = runtime
            .run_file(&file)
            .expect_err("expected uncaught JS error");
        assert!(
            err.to_string()
                .contains("intentional error exit with open vael:db resources"),
            "unexpected error: {err}"
        );
        drop(runtime);
    }
}

#[test]
fn dialect_property_error_metadata_and_tls_mode_config() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("metadata.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

    run_js(&format!(
        r#"
import {{ DbError, open, openSqlite }} from "vael:db";

await using memDb = await openSqlite();
if (memDb.dialect !== "sqlite") {{
    throw new Error(`expected db.dialect === 'sqlite', got ${{memDb.dialect}}`);
}}
await memDb.transaction(async (tx) => {{
    if (tx.dialect !== "sqlite") {{
        throw new Error(`expected tx.dialect === 'sqlite', got ${{tx.dialect}}`);
    }}
}});

// File-backed pool so quarantined worker after Unique error preserves schema for NotNull check.
await using db = await openSqlite({db_path_json});
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, email TEXT UNIQUE, name TEXT NOT NULL)");
await db.execute("INSERT INTO t (id, email, name) VALUES (1, 'a@example.com', 'Ada')");

let uniqErr = null;
try {{
    await db.execute("INSERT INTO t (id, email, name) VALUES (2, 'a@example.com', 'Grace')");
}} catch (e) {{
    uniqErr = e;
}}
if (!(uniqErr instanceof DbError) || uniqErr.databaseKind !== "Constraint" || uniqErr.constraintKind !== "Unique") {{
    throw new Error(`expected Unique constraintKind, got ${{uniqErr?.databaseKind}}/${{uniqErr?.constraintKind}}`);
}}

let notNullErr = null;
try {{
    await db.execute("INSERT INTO t (id, email, name) VALUES (3, 'b@example.com', NULL)");
}} catch (e) {{
    notNullErr = e;
}}
if (!(notNullErr instanceof DbError) || notNullErr.databaseKind !== "Constraint" || notNullErr.constraintKind !== "NotNull") {{
    throw new Error(`expected NotNull constraintKind, got ${{notNullErr?.databaseKind}}/${{notNullErr?.constraintKind}}`);
}}

// tlsMode & caFile validation in NetworkDbConfig
const badConfigs = [
    {{ driver: "postgres", host: "db.internal", database: "app", user: "app", tlsMode: "require" }},
    {{ driver: "postgres", host: "db.internal", database: "app", user: "app", tls: false, tlsMode: "verifyFull" }},
    {{ driver: "postgres", host: "db.internal", database: "app", user: "app", tlsMode: "insecure", caFile: "/etc/ca.pem" }},
    {{ driver: "postgres", host: "db.internal", database: "app", user: "app", tlsMode: "verifyFull", caFile: "" }},
    {{ driver: "postgres", host: "db.internal", database: "app", user: "app", tlsMode: "verifyFull", tls_mode: "verify_full" }},
];
for (const cfg of badConfigs) {{
    let cfgErr = null;
    try {{
        await open(cfg);
    }} catch (e) {{
        cfgErr = e;
    }}
    if (!(cfgErr instanceof DbError) || cfgErr.code !== "CONFIG") {{
        throw new Error(`expected CONFIG for ${{JSON.stringify(cfg)}}, got ${{cfgErr}}`);
    }}
}}

// Valid tlsMode + caFile reaches driver check (DRIVER_UNAVAILABLE or DATABASE Connection, never CONFIG)
let netErr = null;
try {{
    await open({{
        driver: "postgres",
        host: "127.0.0.1",
        port: 1,
        database: "app",
        user: "app",
        tlsMode: "verifyFull",
        caFile: "/nonexistent/ca.pem",
        connect_timeout_ms: 500,
    }});
}} catch (e) {{
    netErr = e;
}}
if (!(netErr instanceof DbError) || (netErr.code !== "DRIVER_UNAVAILABLE" && netErr.code !== "DATABASE")) {{
    throw new Error(`expected DRIVER_UNAVAILABLE or DATABASE for valid tlsMode+caFile, got ${{netErr?.code}} (${{netErr?.message}})`);
}}
"#,
    ));
}

#[test]
fn sqlite_memory_survives_syntax_and_constraint_errors() {
    run_js(
        r#"
import { DbError, openSqlite } from "vael:db";

await using db = await openSqlite(":memory:");
await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE)");
await db.insertInto("items").values({ id: 1, code: "alpha" }).execute();

// Syntax error must NOT destroy :memory: database or lose existing tables
let synErr = null;
try {
    await db.query("SELEC broken syntax");
} catch (e) {
    synErr = e;
}
if (!(synErr instanceof DbError)) {
    throw new Error(`expected DbError for syntax error, got ${synErr}`);
}

// Unique & NotNull constraint errors must NOT drop or reset :memory:
let uniqErr = null;
try {
    await db.insertInto("items").values({ id: 2, code: "alpha" }).execute();
} catch (e) {
    uniqErr = e;
}
if (!(uniqErr instanceof DbError) || uniqErr.constraintKind !== "Unique") {
    throw new Error(`expected Unique error, got ${uniqErr?.constraintKind}`);
}

let notNullErr = null;
try {
    await db.execute("INSERT INTO items (id, code) VALUES (3, NULL)");
} catch (e) {
    notNullErr = e;
}
if (!(notNullErr instanceof DbError) || notNullErr.constraintKind !== "NotNull") {
    throw new Error(`expected NotNull error, got ${notNullErr?.constraintKind}`);
}

// Table and row 1 are intact, and subsequent transactions succeed cleanly
await db.transaction(async (tx) => {
    await tx.insertInto("items").values({ id: 4, code: "beta" }).execute();
});
const rows = await db.from("items").orderAsc("id").all();
if (rows.length !== 2 || rows[0].code !== "alpha" || rows[1].code !== "beta") {
    throw new Error(`:memory: lost state after errors: ${JSON.stringify(rows)}`);
}
"#,
    );
}

#[test]
fn wal_concurrency_stress_with_fluent_builder_savepoints_and_clean_close() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("stress_wal.sqlite");
    let path_lit = serde_json::to_string(db_path.to_str().expect("utf8")).expect("json string");

    run_js(&format!(
        r#"
import {{ open, openSqlite, sql }} from "vael:db";

const db = await open({{
    driver: "sqlite",
    database: {path_lit},
    busy_timeout_ms: 15000,
    max_connections: 4,
}});

await db.queryOne("PRAGMA journal_mode = WAL");
await db.execute("CREATE TABLE counters (id INTEGER PRIMARY KEY, worker INTEGER NOT NULL, amount INTEGER NOT NULL)");

const workers = 6;
const iters = 15;

async function runWorker(workerId) {{
    for (let i = 0; i < iters; i++) {{
        await db.transaction(async (tx) => {{
            const rowId = workerId * 1000 + i;
            await tx.insertInto("counters").values({{ id: rowId, worker: workerId, amount: 1 }}).execute();

            // Commit a nested savepoint update
            await tx.savepoint("add_bonus", async (sp) => {{
                await sp.update("counters").set("amount", sql`amount + 2`).where("id", rowId).execute();
            }});

            // Intentionally abort another savepoint to verify outer insert + prior savepoint survive
            try {{
                await tx.savepoint("aborted_sp", async (sp) => {{
                    await sp.update("counters").set("amount", 9999).where("id", rowId).execute();
                    throw new Error("abort inner savepoint");
                }});
            }} catch (_err) {{}}
        }});
        // Concurrent fluent read outside transaction
        await db.from("counters").where("worker", workerId).count();
    }}
}}

await Promise.all(Array.from({{ length: workers }}, (_, w) => runWorker(w)));

const totalRows = await db.from("counters").count();
if (totalRows !== workers * iters) {{
    throw new Error(`expected ${{workers * iters}} rows, got ${{totalRows}}`);
}}
const wrongAmount = await db.from("counters").where("amount", "!=", 3).count();
if (wrongAmount !== 0) {{
    throw new Error(`expected all amounts === 3, found ${{wrongAmount}} mismatched rows`);
}}

// Clean async close awaits worker thread cleanup; reopen verifies durable state
await db.close();
await using verifyDb = await openSqlite({path_lit});
const durableCount = await verifyDb.from("counters").count();
if (durableCount !== workers * iters) {{
    throw new Error(`durable count mismatch after close(): ${{durableCount}}`);
}}
"#,
    ));
}

#[test]
fn v8_db_weakmap_branding_ignores_post_bootstrap_weakmap_prototype() {
    run_js(
        r#"
let wmHits = 0;
const realGet = WeakMap.prototype.get;
const realSet = WeakMap.prototype.set;
const realHas = WeakMap.prototype.has;
const realDelete = WeakMap.prototype.delete;

function installWeakMapPoison() {
    WeakMap.prototype.get = function (...args) {
        wmHits += 1;
        return realGet.apply(this, args);
    };
    WeakMap.prototype.set = function (...args) {
        wmHits += 1;
        return realSet.apply(this, args);
    };
    WeakMap.prototype.has = function (...args) {
        wmHits += 1;
        return realHas.apply(this, args);
    };
    WeakMap.prototype.delete = function (...args) {
        wmHits += 1;
        return realDelete.apply(this, args);
    };
}

function restoreWeakMap() {
    WeakMap.prototype.get = realGet;
    WeakMap.prototype.set = realSet;
    WeakMap.prototype.has = realHas;
    WeakMap.prototype.delete = realDelete;
}

installWeakMapPoison();
let dbMod;
let migrateMod;
try {
    dbMod = await import("vael:db");
    migrateMod = await import("vael:db/migrate");
} finally {
    restoreWeakMap();
}
if (wmHits !== 0) {
    throw new Error(`first import invoked WeakMap.prototype: ${wmHits}`);
}

installWeakMapPoison();
try {
    const db = await dbMod.openSqlite(":memory:");
    try {
        await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)");
        await db.execute("INSERT INTO items (name) VALUES (?)", ["vael"]);
        const rows = await db.query("SELECT name FROM items");
        if (rows.length !== 1 || rows[0].name !== "vael") {
            throw new Error(`unexpected db rows: ${JSON.stringify(rows)}`);
        }
        const migStatus = await migrateMod.status(db, []);
        if (!migStatus || !Array.isArray(migStatus.applied)) {
            throw new Error(`unexpected migrate.status result: ${JSON.stringify(migStatus)}`);
        }
    } finally {
        await db.close();
    }
} finally {
    restoreWeakMap();
}

if (wmHits !== 0) {
    throw new Error(`vael:db / vael:db/migrate operations invoked post-bootstrap WeakMap.prototype: ${wmHits}`);
}
"#,
    );
}

#[test]
fn promise_poison_before_first_import_cannot_affect_vael_db() {
    // R6: `db.js` must receive bootstrap-captured intrinsics (Promise,
    // Uint8Array, Date, internal-slot getters, Reflect.apply, ...)
    // through the V8 `vaelEnv` host bag. Mutating the Promise statics
    // / prototype hook / species BEFORE the first dynamic import in a
    // fresh runtime must not change `vael:db` behavior.
    run_js(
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
    );
}

#[test]
fn concurrent_tx_ops_survive_promise_poison_pump_scope() {
    // R7: the tx scope owns its pump loop (`pumpScope`), so
    // concurrent queued operations settle through the pump even
    // when `Promise.resolve`/`Promise.prototype.then` are poisoned
    // before the first import. A caller-side `await` continuation
    // throwing under poison can no longer strand `scope.running`.
    run_js(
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
    );
}

#[test]
fn concurrent_tx_ops_survive_poisoned_promise_prototype_constructor() {
    // R8/R9/R11: a throwing getter on
    // `Promise.prototype.constructor` must not strand the scope
    // pump or lose a submitted op's acknowledgement. R11 removed
    // the R10 `callUserCallback` global-descriptor swap across
    // caller code/`await`: `transaction()` now invokes the
    // callback DIRECTLY (`await fn(tx)`), so this test installs
    // the throwing getter INSIDE the callback (before any
    // concurrent tx op is submitted), keeps it active throughout
    // submission + settlement of those ops, and restores it in a
    // `finally` BEFORE the async callback returns — so no
    // internal machinery ever needs to mutate globals across
    // user code, and awaiting the callback's own promise never
    // consults the poisoned getter. db.js still pins an own
    // `constructor: dbPromise` on EVERY internal awaited promise
    // (`pinPromise`), so internal awaits (native begin/commit,
    // queued terminals, savepoint/finalizer enqueues) never
    // consult the poisoned getter while it is active. The
    // test-side `pinCtor` mirrors that for the user-visible tx op
    // promises it awaits itself, exactly as db.js does
    // internally.
    run_js(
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
    txOutcome = String((e && e.stack) || (e && e.message) || e);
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
    );
}
#[test]
fn caller_callbacks_never_mutate_promise_prototype_constructor_descriptor() {
    // R11 (V8): `transaction()` / savepoint bodies invoke the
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
    run_js(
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
// dispatch correctly fails closed by design; the isolate is
// discarded with this test.
"##,
    );
}

#[test]
fn get_prototype_of_poison_before_first_import_cannot_affect_vael_db() {
    // R7: `db.js` must receive the bootstrap-captured
    // `Object.getPrototypeOf` through the host bag and must skip
    // the `Object.getPrototypeOf(Uint8Array.prototype)` lookup
    // entirely when all four bootstrap typed-array getters are
    // present. Poisoning the global before the first import must
    // therefore not affect `vael:db` (including genuine-Uint8Array
    // parameter snapshots, which ride the captured getters).
    run_js(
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
    );
}

#[test]
fn char_code_at_poison_before_first_import_cannot_affect_savepoint_validation() {
    // R9: `db.js` must receive the bootstrap-captured raw
    // `String.prototype.charCodeAt` through the host bag
    // (`vael.js` -> `vaelEnv` -> `builtins.rs`
    // `bootStringCharCodeAt`) BEFORE user code runs. Replacing
    // `String.prototype.charCodeAt` with a stub returning `'a'`
    // (97) before the first dynamic import of `vael:db` must
    // therefore not corrupt `assertValidSavepointName`: a lone
    // high surrogate must STILL reject with INVALID_PARAM instead
    // of being counted as an ASCII byte and accepted.
    run_js(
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
    );
}

#[test]
fn reflect_apply_descriptor_and_math_min_poison_before_first_import_cannot_affect_db() {
    // R3: the lazy `db`/`dbMigrate` host bags must receive the
    // bootstrap-captured `Reflect.apply` and
    // `Object.getOwnPropertyDescriptor` (from `vaelEnv`), never the
    // mutable globals read at factory-invocation time. Poisoning
    // those globals (plus `Math.min`) BEFORE the first dynamic
    // import in a fresh runtime must not change `vael:db` /
    // `vael:db/migrate` behavior: custom-provider migrations and
    // capped `first()` queries run on the captured intrinsics.
    run_js(
        r##"
const originalReflectApply = Reflect.apply;
const originalGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
const originalMin = Math.min;
Reflect.apply = () => {
    throw new Error("poisoned Reflect.apply");
};
Object.getOwnPropertyDescriptor = () => {
    throw new Error("poisoned Object.getOwnPropertyDescriptor");
};
Math.min = () => {
    throw new Error("poisoned Math.min");
};
let db = null;
let inner = null;
let appliedCount = -1;
let statusApplied = -1;
let firstId = -1;
try {
    const dbMod = await import("vael:db");
    const migrateMod = await import("vael:db/migrate");
    if (typeof dbMod.openSqlite !== "function" || typeof dbMod.defineDbProvider !== "function") {
        throw new Error("vael:db exports missing under Reflect/Descriptor poison");
    }
    if (typeof migrateMod.up !== "function" || typeof migrateMod.status !== "function") {
        throw new Error("vael:db/migrate exports missing under Reflect/Descriptor poison");
    }
    inner = await dbMod.openSqlite(":memory:");
    const provider = dbMod.defineDbProvider({
        name: "reflect-poison",
        dialect: "sqlite",
        open: async () => ({
            query: (s, p, o) => inner.query(s, p ?? [], o),
            execute: (s, p, o) => inner.execute(s, p ?? [], o),
        }),
    });
    db = await dbMod.open({ provider, options: {} });
    const migrations = [{
        version: 1,
        name: "create_rp_t",
        upSql: "CREATE TABLE rp_t (id INTEGER PRIMARY KEY);",
        downSql: "DROP TABLE rp_t;",
        checksum: "",
        hasDown: true,
        baseline: false,
    }];
    const applied = await migrateMod.up(db, migrations, { step: 1 });
    appliedCount = applied.appliedCount;
    const st = await migrateMod.status(db, migrations);
    statusApplied = st.applied.length;
    await db.execute("INSERT INTO rp_t (id) VALUES (7)");
    const firstRow = await db.from("rp_t").orderBy("id").first();
    firstId = firstRow === null ? -1 : firstRow.id;
    await db.close();
    db = null;
    await inner.close();
    inner = null;
} finally {
    Reflect.apply = originalReflectApply;
    Object.getOwnPropertyDescriptor = originalGetOwnPropertyDescriptor;
    Math.min = originalMin;
}
if (appliedCount !== 1 || statusApplied !== 1 || firstId !== 7) {
    throw new Error(`expected applied=1 status=1 first.id=7 under poison, got applied=${appliedCount} status=${statusApplied} first=${firstId}`);
}
"##,
    );
}

#[test]
fn audit_batch_3c_db_regressions() {
    run_js(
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

// DB-01: non-ASCII DSN must error, not abort.
const dsnErr = await expectErr(() => status("éééé", "./migrations"), "CONFIG", "DB-01");
if (!/DSN/.test(dsnErr.message)) throw new Error(`DB-01 message: ${dsnErr.message}`);

// DB-12: structural migration target rejected naming accepted forms.
const structuralErr = await expectErr(
    () => status({ dialect: "sqlite", async close() {} }, "./migrations"),
    "INVALID_PARAM",
    "DB-12",
);
if (!/Database handle/.test(structuralErr.message)) {
    throw new Error(`DB-12 message: ${structuralErr.message}`);
}

// DB-13: open() string argument is JSON, never a DSN.
const openErr = await expectErr(() => open("sqlite::memory:"), "CONFIG", "DB-13");
if (!/DSN/.test(openErr.message)) throw new Error(`DB-13 message: ${openErr.message}`);

// DB-08 / DB-17 / DB-18 rendering.
if (!select("t").where({ name: null }).toSql("postgres").sql.includes("IS NULL")) {
    throw new Error("DB-08 where({col:null}) must render IS NULL");
}
const aliased = sql`SELECT * FROM ${table("users", { as: "u" })}`.toSql("sqlite").sql;
if (aliased !== 'SELECT * FROM "users" AS "u"') throw new Error(`DB-17 alias lost: ${aliased}`);
const grouped = select("t").where("a", 1).orWhere("b", 2).where("c", 3).toSql("postgres").sql;
if (!grouped.includes('WHERE ((("a" = $1) OR ("b" = $2)) AND ("c" = $3))')) {
    throw new Error(`DB-18 grouping: ${grouped}`);
}

const db = await openSqlite(":memory:");
await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL, name TEXT)");

// DB-09: execute() on SELECT is InvalidArgument, not WriteOutcomeUnknown.
const execErr = await expectErr(() => db.execute("SELECT 1"), "DATABASE", "DB-09");
if (execErr.databaseKind !== "InvalidArgument") {
    throw new Error(`DB-09 databaseKind: ${execErr.databaseKind}`);
}

// DB-07 + DB-06: caught constraint error keeps tx alive; outer-handle use
// inside the callback rejects ReentrantPoolAccess instead of deadlocking.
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

// DB-02 / DB-03: chunked insert + overflow reason + stream paging.
const bulk = [];
for (let i = 100; i < 2500; i++) bulk.push({ id: i, email: `u${i}@x` });
const inserted = await db.insertInto("t").values(bulk, { chunk: 200 }).execute();
if (inserted.rowsAffected !== 2400) throw new Error(`DB-03 rowsAffected: ${inserted.rowsAffected}`);
const overflowErr = await expectErr(() => db.from("t").all(), "DATABASE", "DB-02");
if (overflowErr.databaseKind !== "Overflow" || overflowErr.reason !== "RowLimitExceeded") {
    throw new Error(`DB-02 overflow metadata: ${overflowErr.databaseKind}/${overflowErr.reason}`);
}
let streamed = 0;
for await (const row of db.from("t").orderBy("id").stream({ batch: 700 })) streamed++;
if (streamed !== 2402) throw new Error(`DB-02 streamed rows: ${streamed}`);

// DB-14: run() rejects mutation fragments.
await expectErr(() => db.run(sql`UPDATE t SET name = 'x' WHERE id = 1`), "INVALID_PARAM", "DB-14");

// DB-15: unusedParams opt-out at the raw query layer.
const strictErr = await expectErr(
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
await db.close(); // DB-05: idempotent explicit close with finalizer wiring.
"#,
    );
}

#[test]
fn object_keys_poison_before_first_import_cannot_bypass_fragment_blob_bound() {
    // R12 (V8; supersedes R10): typed parameters are recognized
    // ONLY by genuine `param.*` branding (private `WeakSet`, O(1),
    // zero property enumeration — there is no native own-key
    // count op any more). Poisoning `Object.keys` to return `[]`
    // before the first dynamic import therefore cannot blind
    // anything: a forged extra-property wrapper rejects
    // immediately with INVALID_PARAM, an oversized genuine
    // `sql.uuid(...)` payload rejects at construction on its
    // measured byte length (exactly 16 bytes, R13) before any copy,
    // and a valid genuine wrapper still works under the poison.
    run_js(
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
    );
}

#[test]
fn non_configurable_poisoned_promise_ctor_fails_closed_before_mutation() {
    // R10 (V8): a NON-configurable throwing getter on
    // `Promise.prototype.constructor` cannot be temporarily restored
    // around native dispatch, so `callNativeOp` must fail closed with
    // DbError INTERNAL before invoking the native op — the attempted
    // INSERT must never reach the database. Verified in a second,
    // fresh runtime over the same file DB (the poisoned isolate is
    // discarded with the getter still installed): only the
    // pre-poison row is present.
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("failclosed.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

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
    run_js(&first);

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
    run_js(&second);
}

#[test]
fn r15_call_native_op_guard_uses_no_instanceof_db_error() {
    // R15 (V8): the inspection catch in `callNativeOp` recognizes its
    // deliberate DbError by sentinel identity, never `instanceof` —
    // a throwing `Symbol.hasInstance` spoof on DbError must neither
    // be consulted nor replace the deliberate INTERNAL failure.
    // Fresh runtime per `run_js`, so the irreversible non-configurable
    // poison is discarded with the isolate.
    run_js(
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
    );
}

#[test]
fn non_configurable_promise_ctor_after_begin_aborts_tx_sync_and_rolls_back() {
    // R12 (V8): locking `Promise.prototype.constructor`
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
    // stranded lock behind the default multi-second timeout. (Same-isolate native dispatch
    // correctly keeps failing closed INTERNAL by design while
    // the descriptor remains locked, exactly as in the R10
    // fail-closed test above.)
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("abort_sync.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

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
    // R13 live-runtime proof: run the first script on a runtime
    // that STAYS ALIVE for the whole verification below.
    let first_file = dir.path().join("abort_sync_first.js");
    fs::write(&first_file, &first).expect("write first source");
    let mut first_runtime = Runtime::new().expect("runtime");
    first_runtime
        .run_file(&first_file)
        .expect("non-configurable ctor after BEGIN sync-aborts tx (live first runtime)");

    // R14 independent-connection proof, while `first_runtime` is
    // still alive above: a separate SQLite connection (not either
    // JS runtime) with busy_timeout 0 executes literal
    // `BEGIN IMMEDIATE` + INSERT + COMMIT. With zero busy wait this
    // can only succeed if the sync abort already released the write
    // lock — a stranded lock would fail instantly with SQLITE_BUSY
    // instead of being hidden by seconds of retries.
    #[cfg(feature = "node-sqlite")]
    {
        use vaeljs_sqlite::{
            Bindings, Connection as SqliteConnection, OpenOptions, QueryKind, SqlValue,
        };
        let path_str = db_path.to_str().expect("utf8 path");
        let mut conn = SqliteConnection::open(
            path_str,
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
    let second_file = dir.path().join("abort_sync_second.js");
    fs::write(&second_file, &second).expect("write second source");
    let mut second_runtime = Runtime::new().expect("runtime");
    second_runtime
        .run_file(&second_file)
        .expect("sync-aborted tx rolled back and lock released while first runtime alive");
    // Both runtimes were alive together above; drop only now.
    drop(second_runtime);
    drop(first_runtime);
}

#[test]
fn r14_bind_budget_bootstrap_array_isarray_fragments_and_bad_container() {
    // R14 (V8): (a) `Array.isArray = () => false` installed BEFORE
    // the lazy `vael:db` import must not blind the aggregate bind
    // budget on positional arrays (bootstrap-captured
    // `bootArrayIsArray` wins in `db.js`); (b) one shared large
    // string repeated via `sql` and `sql.raw` fragments hits the
    // aggregate bind budget at fragment construction; (c)
    // unrecognized param containers reject with a validation
    // DbError. ("€" is 3 UTF-8 bytes per char, so 3 Mi chars =
    // 9 MiB per occurrence — two occurrences exceed 16 MiB.)
    run_js(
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
    );
}

#[test]
fn promise_species_poison_guarded_in_native_dispatch() {
    // R12 (V8): `Promise[Symbol.species]` is guarded identically
    // to `Promise.prototype.constructor` inside `callNativeOp`.
    // Phase 1 (configurable throwing getter): dispatch temporarily
    // restores the bootstrap species descriptor, the INSERT
    // succeeds, and the user's exact descriptor is restored
    // synchronously afterwards. Phase 2 (non-configurable
    // throwing getter): dispatch fails closed with INTERNAL
    // BEFORE the native op, so the INSERT never mutates the DB
    // (verified from a fresh runtime over the same file).
    run_js(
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
    );

    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("species_failclosed.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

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
    run_js(&first);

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
    run_js(&second);
}

#[test]
fn fake_global_symbol_species_still_fails_closed_on_locked_promise_species() {
    // R13 (V8): `callNativeOp` must use the bootstrap-captured
    // `bootSymbolSpecies`, never the mutable global
    // `Symbol.species` at dispatch time. Replacing
    // `globalThis.Symbol` with a fake whose `species` is a fresh
    // symbol while `Promise[realSymbolSpecies]` is locked
    // non-configurable must STILL fail closed with INTERNAL before
    // the native op runs (the INSERT never lands, verified from a
    // fresh runtime over the same file DB).
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("fake_symbol_species.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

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
    run_js(&first);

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
    run_js(&second);
}

#[test]
fn close_sync_fallback_closes_pool_under_locked_promise_ctor() {
    // R13 (V8): with `Promise.prototype.constructor` locked
    // non-configurable, the guarded async `op_vael_db_close`
    // dispatch fails closed before submission; `db.close()` must
    // run the synchronous `op_vael_db_close_sync` fallback (zero
    // JS Promises), closing the native pool, unregistering the
    // finalizer, marking the handle closed, and preserving the
    // INTERNAL error for that first caller. A subsequent
    // `db.close()` resolves without retrying the closed handle,
    // pool use rejects CLOSED before dispatch, and a fresh
    // runtime over the same file proves the lock is free.
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("close_sync.sqlite");
    let db_path_json = serde_json::to_string(db_path.to_str().expect("utf8 path")).unwrap();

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
    run_js(&first);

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
    run_js(&second);
}
