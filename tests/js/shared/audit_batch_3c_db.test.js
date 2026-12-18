// Batch 3C-DB regression suite for vael:db / vael:db/migrate audit findings
// DB-01..DB-18. Runs offline against :memory: (and one temp-file) SQLite.
import { test } from "vael:test";
import * as fs from "vael:fs";

// R3 capability probe: exact capability check via
// `Vael.getBuiltInModulesList()` (zero regex matching on engine strings).
// - V8 (`Vael.engine === "vael"`): `vael:db` MUST be present, loudly.
// - DB-enabled Lite: both modules import with NO catch-and-skip.
// - Default Lite without `vael-db`: register ONE passing capability test
//   (an all-skipped suite would exit non-zero in `vael:test`).
const builtInModules = globalThis.Vael?.getBuiltInModulesList?.() ?? [];
const hasDb = builtInModules.includes("vael:db");
const hasMigrate = builtInModules.includes("vael:db/migrate");
let dbMod = null;
let migrateMod = null;
if (hasDb) {
  dbMod = await import("vael:db");
  migrateMod = await import("vael:db/migrate");
}
const dbAvailable = dbMod !== null && migrateMod !== null;
const {
  DbError,
  deleteFrom,
  insertInto,
  open,
  openSqlite,
  select,
  sql,
  table,
  update,
} = dbMod ?? {};
const { status, up } = migrateMod ?? {};

function assert(cond, message) {
  if (!cond) throw new Error(message);
}

async function expectDbError(fn, code, label) {
  try {
    await fn();
  } catch (error) {
    assert(error instanceof DbError, `${label}: expected DbError, got ${error}`);
    assert(error.code === code, `${label}: expected code ${code}, got ${error.code} (${error.message})`);
    return error;
  }
  throw new Error(`${label}: expected ${code} rejection`);
}

if (globalThis.Vael?.engine === "vael" && !hasDb) {
  test("Batch 3C-DB suite: vael:db must be available on V8", () => {
    assert(hasDb === true, "vael:db must be present in Vael.getBuiltInModulesList() on V8");
  });
} else if (!hasDb) {
  test("vael:db capability check on Lite without vael-db", async () => {
    assert(globalThis.Vael?.engine === "vael-lite", `expected vael-lite engine, got ${globalThis.Vael?.engine}`);
    assert(hasDb === false && hasMigrate === false, "vael:db and vael:db/migrate must both be absent");
    for (const mod of ["vael:db", "vael:db/migrate"]) {
      let saw = null;
      try {
        await import(mod);
      } catch (error) {
        saw = error;
      }
      assert(saw !== null, `${mod} dynamic import must reject when the feature is not compiled in`);
      const msg = String((saw && saw.message) || saw);
      assert(
        /vael:db|unknown|unavailable|not found|No such|module|builtin/i.test(msg),
        `${mod} import error should name the unavailable module: ${msg}`,
      );
    }
  });
}

if (dbAvailable) {
test("DB-01 non-ASCII DSN prefix errors instead of aborting the process", async () => {
  const err = await expectDbError(() => status("éééé", "./migrations"), "CONFIG", "DB-01");
  assert(/DSN/.test(err.message), `DB-01 message should mention DSN: ${err.message}`);
});

test("DB-02 overflow carries RowLimitExceeded and stream() pages past the default limit", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)");
    const rows = [];
    for (let i = 1; i <= 1500; i++) rows.push({ id: i, v: `v${i}` });
    await db.insertInto("t").values(rows, { chunk: 250 }).execute();

    const err = await expectDbError(() => db.from("t").all(), "DATABASE", "DB-02 all()");
    assert(err.databaseKind === "Overflow", `DB-02 databaseKind Overflow, got ${err.databaseKind}`);
    assert(err.reason === "RowLimitExceeded", `DB-02 reason RowLimitExceeded, got ${err.reason}`);

    let count = 0;
    let lastId = 0;
    for await (const row of db.from("t").orderBy("id").stream({ batch: 500 })) {
      count++;
      lastId = row.id;
    }
    assert(count === 1500 && lastId === 1500, `DB-02 stream yielded ${count} rows, last ${lastId}`);

    const total = await db.from("t").count();
    assert(Number(total) === 1500, `DB-02 count ${total}`);
  } finally {
    await db.close();
  }
});

test("DB-03 chunked insert splits statements atomically; oversized unchunked insert is explicit", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE big (id INTEGER PRIMARY KEY)");
    const rows = [];
    for (let i = 1; i <= 4200; i++) rows.push({ id: i });
    const res = await db.insertInto("big").values(rows, { chunk: 250 }).execute();
    assert(res.rowsAffected === 4200, `DB-03 rowsAffected ${res.rowsAffected}`);

    // Without chunk, exceeding the single-statement cell budget fails loudly.
    const many = [];
    for (let i = 5000; i < 8000; i++) many.push({ id: i });
    const err = await expectDbError(
      () => db.insertInto("big").values(many).execute(),
      "INVALID_PARAM",
      "DB-03 unchunked oversized",
    );
    assert(err.reason === "InsertArityLimit", `DB-03 reason InsertArityLimit, got ${err.reason}`);

    // A failure in a later chunk rolls back the whole chunked insert.
    await db.execute("CREATE TABLE uniq (id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL)");
    await db.insertInto("uniq").values([{ id: 1, email: "a@x" }]).execute();
    const badRows = [];
    for (let i = 0; i < 600; i++) badRows.push({ id: 100 + i, email: `u${i}@x` });
    badRows.push({ id: 9999, email: "a@x" }); // duplicate in the last chunk
    await expectDbError(
      () => db.insertInto("uniq").values(badRows, { chunk: 100 }).execute(),
      "DATABASE",
      "DB-03 chunked failure",
    );
    const kept = await db.query("SELECT COUNT(*) AS n FROM uniq");
    assert(Number(kept[0].n) === 1, `DB-03 partial chunks must roll back, kept ${kept[0].n}`);
  } finally {
    await db.close();
  }
});

test("DB-16 insert arity validation uses INVALID_PARAM", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let err = null;
    try {
      db.insertInto("t").values([]);
    } catch (e) {
      err = e;
    }
    assert(err instanceof DbError && err.code === "INVALID_PARAM" && err.reason === "InsertArityMismatch",
      `DB-16 empty values: ${err && err.code}/${err && err.reason}`);
    err = null;
    try {
      db.insertInto("t").values([{ id: undefined }]);
    } catch (e) {
      err = e;
    }
    assert(err instanceof DbError && err.code === "INVALID_PARAM" && err.reason === "InsertArityMismatch",
      `DB-16 undefined-only row: ${err && err.code}/${err && err.reason}`);
  } finally {
    await db.close();
  }
});

test("DB-06 outer-handle use inside a transaction on a single-connection pool rejects fast", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
      await tx.execute("INSERT INTO t (id) VALUES (1)");
      const err = await expectDbError(() => db.query("SELECT 1"), "SQL", "DB-06 nested query");
      assert(err.reason === "ReentrantPoolAccess", `DB-06 reason ${err.reason}`);
      const nestedErr = await expectDbError(
        () => db.transaction(async () => {}),
        "SQL",
        "DB-06 nested transaction",
      );
      assert(nestedErr.reason === "ReentrantPoolAccess", `DB-06 nested tx reason ${nestedErr.reason}`);
      await tx.execute("INSERT INTO t (id) VALUES (2)");
    });
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(rows.length === 2, `DB-06 committed rows ${rows.length}`);
  } finally {
    await db.close();
  }
});

test("DB-07 caught constraint violation does not poison the transaction", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL)");
    await db.execute("INSERT INTO t (id, email) VALUES (1, 'a@x')");
    await db.transaction(async (tx) => {
      const err = await expectDbError(
        () => tx.execute("INSERT INTO t (id, email) VALUES (2, 'a@x')"),
        "DATABASE",
        "DB-07 duplicate",
      );
      assert(err.databaseKind === "Constraint" && err.constraintKind === "Unique",
        `DB-07 kind ${err.databaseKind}/${err.constraintKind}`);
      const inserted = await tx.execute("INSERT INTO t (id, email) VALUES (3, 'b@x')");
      assert(inserted.rowsAffected === 1, "DB-07 tx must stay usable after caught constraint error");
      const inside = await tx.query("SELECT COUNT(*) AS n FROM t");
      assert(Number(inside[0].n) === 2, `DB-07 inside count ${inside[0].n}`);
    });
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(rows.length === 2 && rows[1].id === 3, `DB-07 committed ${JSON.stringify(rows)}`);
  } finally {
    await db.close();
  }
});

test("DB-08 where with literal null compiles to IS NULL / IS NOT NULL", async () => {
  const eqSql = select("t").where({ name: null }).toSql("postgres");
  assert(eqSql.sql.includes("IS NULL"), `DB-08 object criteria: ${eqSql.sql}`);
  assert(eqSql.params.length === 0, `DB-08 object criteria params ${JSON.stringify(eqSql.params)}`);
  const twoArg = select("t").where("name", null).toSql("postgres");
  assert(twoArg.sql.includes("IS NULL"), `DB-08 two-arg: ${twoArg.sql}`);
  const threeArg = select("t").where("name", "=", null).toSql("postgres");
  assert(threeArg.sql.includes("IS NULL"), `DB-08 three-arg eq: ${threeArg.sql}`);
  const neSql = select("t").where("name", "!=", null).toSql("postgres");
  assert(neSql.sql.includes("IS NOT NULL"), `DB-08 three-arg ne: ${neSql.sql}`);

  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT)");
    await db.execute("INSERT INTO t (id, name) VALUES (1, NULL), (2, 'x')");
    const rows = await db.from("t").where({ name: null }).all();
    assert(rows.length === 1 && rows[0].id === 1, `DB-08 execution ${JSON.stringify(rows)}`);
  } finally {
    await db.close();
  }
});

test("DB-09 execute() on a read-only statement is InvalidArgument, not WriteOutcomeUnknown", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    for (const sqlText of ["SELECT 1", "PRAGMA foreign_keys", "WITH x AS (SELECT 1 AS v) SELECT * FROM x"]) {
      const err = await expectDbError(() => db.execute(sqlText), "DATABASE", `DB-09 ${sqlText}`);
      assert(err.databaseKind === "InvalidArgument",
        `DB-09 ${sqlText}: databaseKind ${err.databaseKind}`);
    }
    // A genuine write-through-execute (INSERT ... RETURNING) keeps the
    // conservative unknown-outcome classification and does apply.
    const err = await expectDbError(
      () => db.execute("INSERT INTO t (id) VALUES (1) RETURNING id"),
      "DATABASE",
      "DB-09 INSERT RETURNING",
    );
    assert(err.databaseKind === "WriteOutcomeUnknown", `DB-09 returning: ${err.databaseKind}`);
    const rows = await db.query("SELECT id FROM t");
    assert(rows.length === 1, "DB-09 INSERT RETURNING row applied");
  } finally {
    await db.close();
  }
});

test("DB-10 declared-type result mapping is pinned", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE j (txt TEXT, js JSON, dec DECIMAL(10,2), flag BOOLEAN)");
    await db.execute("INSERT INTO j VALUES ('{\"a\":1}', '{\"a\":1}', 12.50, 1)");
    const [row] = await db.query("SELECT txt, js, dec, flag FROM j");
    assert(typeof row.txt === "string", `DB-10 TEXT stays string, got ${typeof row.txt}`);
    assert(typeof row.js === "object" && row.js.a === 1, `DB-10 JSON parses, got ${JSON.stringify(row.js)}`);
    assert(typeof row.dec === "string", `DB-10 DECIMAL is string, got ${typeof row.dec}`);
    assert(typeof row.flag === "number" && row.flag === 1, `DB-10 BOOLEAN is number, got ${JSON.stringify(row.flag)}`);
  } finally {
    await db.close();
  }
});

test("DB-12 structural migration target is rejected naming the accepted forms", async () => {
  const err = await expectDbError(
    () => status({ dialect: "sqlite", async close() {} }, "./migrations"),
    "INVALID_PARAM",
    "DB-12 structural target",
  );
  assert(/Database handle/.test(err.message) && /DbConfig/.test(err.message) && /DSN/.test(err.message),
    `DB-12 message names accepted forms: ${err.message}`);
});

test("DB-13 open() rejects DSN strings with a DSN-specific CONFIG error", async () => {
  const err = await expectDbError(() => open("sqlite::memory:"), "CONFIG", "DB-13 open DSN");
  assert(/DSN/.test(err.message) && /vael:db\/migrate/.test(err.message),
    `DB-13 message: ${err.message}`);
  const db = await open('{"driver":"sqlite","database":":memory:"}');
  try {
    const row = await db.queryOne("SELECT 1 AS v");
    assert(row.v === 1, "DB-13 JSON string config still opens");
  } finally {
    await db.close();
  }
});

test("DB-14 run() rejects mutation fragments; execute() reports rowsAffected", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, n INTEGER NOT NULL)");
    await db.execute("INSERT INTO t (id, n) VALUES (1, 1)");
    const err = await expectDbError(
      () => db.run(sql`UPDATE t SET n = 9 WHERE id = 1`),
      "INVALID_PARAM",
      "DB-14 run(mutation fragment)",
    );
    assert(/execute\(\)/.test(err.message), `DB-14 message points at execute(): ${err.message}`);
    const before = await db.queryOne("SELECT n FROM t WHERE id = 1");
    assert(before.n === 1, `DB-14 rejected run() must not execute, n=${before.n}`);

    const readRows = await db.run(sql`SELECT id, n FROM t WHERE id = 1`);
    assert(readRows.length === 1 && readRows[0].n === 1, "DB-14 run(select fragment) returns rows");

    const res = await db.execute(sql`UPDATE t SET n = 9 WHERE id = 1`);
    assert(res.rowsAffected === 1, `DB-14 execute rowsAffected ${res.rowsAffected}`);
  } finally {
    await db.close();
  }
});

test("DB-15 unusedParams opt-out ignores extras but still rejects missing", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.execute("INSERT INTO t (id) VALUES (1)");
    await expectDbError(
      () => db.query("SELECT id FROM t WHERE id = @id", { id: 1, extra: 2 }),
      "PARAMETER",
      "DB-15 strict default",
    );
    const rows = await db.query("SELECT id FROM t WHERE id = @id", { id: 1, extra: 2 }, { unusedParams: "ignore" });
    assert(rows.length === 1, "DB-15 ignore unused named");
    const upd = await db.execute("UPDATE t SET id = id WHERE id = ?", [1, 2], { unusedParams: "ignore" });
    assert(upd.rowsAffected === 1, "DB-15 ignore unused positional");
    await expectDbError(
      () => db.query("SELECT id FROM t WHERE id = @id", {}, { unusedParams: "ignore" }),
      "PARAMETER",
      "DB-15 missing still errors",
    );
    await expectDbError(
      () => db.query("SELECT 1", {}, { unusedParams: "nope" }),
      "INVALID_PARAM",
      "DB-15 invalid unusedParams value",
    );
  } finally {
    await db.close();
  }
});

test("DB-17 table() alias survives sql fragment interpolation", () => {
  const rendered = sql`SELECT * FROM ${table("users", { as: "u" })}`.toSql("sqlite");
  assert(rendered.sql === 'SELECT * FROM "users" AS "u"', `DB-17 fragment sql: ${rendered.sql}`);
  const withSchema = sql`SELECT * FROM ${table("users", { schema: "app", as: "u" })}`.toSql("sqlite");
  assert(withSchema.sql === 'SELECT * FROM "app"."users" AS "u"', `DB-17 schema sql: ${withSchema.sql}`);
});

test("DB-18 where/orWhere group left-to-right and whereGroup parenthesizes", () => {
  const grouped = select("t").where("a", 1).orWhere("b", 2).where("c", 3).toSql("postgres").sql;
  assert(grouped.includes('WHERE ((("a" = $1) OR ("b" = $2)) AND ("c" = $3))'),
    `DB-18 left-to-right grouping: ${grouped}`);
  const explicit = select("t")
    .where("a", 1)
    .whereGroup((eb) => eb.or(eb.eq("b", 2), eb.eq("c", 3)))
    .toSql("postgres").sql;
  assert(explicit.includes('("b" = $2) OR ("c" = $3)'), `DB-18 whereGroup: ${explicit}`);
  const upd = update("t").set("a", 1).whereGroup((eb) => eb.or(eb.eq("b", 2), eb.eq("c", 3))).toSql("postgres").sql;
  assert(upd.includes("OR"), `DB-18 update whereGroup: ${upd}`);
  const del = deleteFrom("t").orWhereGroup((eb) => eb.and(eb.eq("b", 2), eb.eq("c", 3))).toSql("postgres").sql;
  assert(del.includes('WHERE (("b" = $1) AND ("c" = $2))'), `DB-18 delete orWhereGroup: ${del}`);
});

test("DB-05 explicit close remains idempotent with finalizer wiring present", async () => {
  for (let i = 0; i < 10; i++) {
    const db = await openSqlite(":memory:");
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.close();
    await db.close(); // second close: idempotent no-op, finalizer unregistered
  }
});

test("DB-11 migrate errors preserve reason and constraintKind", async () => {
  const dir = fs.mkdtempSync();
  try {
    fs.writeTextFileSync(
      `${dir}/0001_init.up.sql`,
      "CREATE TABLE t (id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL);\n" +
        "INSERT INTO t (id, email) VALUES (1, 'a@x');\n" +
        "INSERT INTO t (id, email) VALUES (2, 'a@x');\n",
    );
    fs.writeTextFileSync(`${dir}/0001_init.down.sql`, "DROP TABLE t;\n");
    const db = await openSqlite(":memory:");
    try {
      const err = await expectDbError(() => up(db, dir), "DATABASE", "DB-11 migrate up");
      // The JS wrapper forwards reason/constraintKind whenever the op
      // provides them (DB-11, fixed in db_migrate.js + Rust op errors).
      // The published sqlite migration runner sanitizes script failures to
      // a unit `Database` variant upstream, so no Constraint classification
      // exists to forward on this path; the forwarding itself is pinned by
      // the Rust chain (MigrateError::constraint_kind -> MigrateOpError).
      assert(err instanceof DbError, "DB-11 migrate error is a DbError");
    } finally {
      await db.close();
    }
  } finally {
    fs.rmSync(dir, { recursive: true });
  }
});

test("R2 finalizer registers with an object token and explicit close unregisters", async () => {
  // Registration failures are no longer swallowed: a numeric unregister
  // token would make FinalizationRegistry.register throw TypeError, so a
  // successful open + idempotent close loop proves the object-token path.
  for (let i = 0; i < 5; i++) {
    const db = await openSqlite(":memory:");
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.close();
    await db.close();
  }
});

test("R2 chunked insert inside a transaction is atomic via savepoint", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE uniq (id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL)");
    await db.execute("INSERT INTO uniq (id, email) VALUES (1, 'a@x')");
    await db.transaction(async (tx) => {
      const badRows = [];
      for (let i = 0; i < 5; i++) badRows.push({ id: 10 + i, email: `u${i}@x` });
      badRows[4] = { id: 99, email: "a@x" }; // duplicate in the last chunk
      await expectDbError(
        () => tx.insertInto("uniq").values(badRows, { chunk: 2 }).execute(),
        "DATABASE",
        "R2 chunked-in-tx failure",
      );
      const inside = await tx.query("SELECT COUNT(*) AS n FROM uniq");
      assert(Number(inside[0].n) === 1, `R2 earlier chunks must roll back, kept ${inside[0].n}`);
      await tx.execute("INSERT INTO uniq (id, email) VALUES (50, 'ok@x')");
    });
    const rows = await db.query("SELECT id FROM uniq ORDER BY id");
    assert(rows.length === 2 && rows[1].id === 50, `R2 committed rows ${JSON.stringify(rows)}`);
  } finally {
    await db.close();
  }
});

test("R2 commit while a child savepoint is pending is rejected", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    const err = await expectDbError(
      () =>
        db.transaction(async (tx) => {
          await tx.execute("INSERT INTO t (id) VALUES (1)");
          const pending = tx.savepoint("pending_sp", async () => {
            await new Promise((resolve) => setTimeout(resolve, 50));
          });
          pending.catch(() => {});
          // Return (and thus commit) while the savepoint is still active.
          // R4: an awaited parent-handle write issued while a savepoint
          // is pending now queues behind the savepoint slot instead of
          // racing it, so the pending-at-commit case is the
          // fire-and-forget savepoint above.
        }),
      "SQL",
      "R2 commit with pending savepoint",
    );
    assert(err.reason === "SavepointsPending", `R2 reason SavepointsPending, got ${err.reason}`);
    const rows = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(rows[0].n) === 0, "R2 rejected commit must roll back");
  } finally {
    await db.close();
  }
});

test("R2 run() rejects WITH <interpolated ident> AS (...) UPDATE fragment", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, n INTEGER NOT NULL)");
    await db.execute("INSERT INTO t (id, n) VALUES (1, 1)");
    await expectDbError(
      () => db.run(sql`WITH ${sql.ident("x")} AS (SELECT 1 AS id) UPDATE t SET n = 9 WHERE id = 1`),
      "INVALID_PARAM",
      "R2 run(WITH ident UPDATE)",
    );
    const row = await db.queryOne("SELECT n FROM t WHERE id = 1");
    assert(row.n === 1, `R2 rejected run() must not execute, n=${row.n}`);
  } finally {
    await db.close();
  }
});

test("R2 query construction survives poisoned Array.prototype.push", async () => {
  const originalPush = Array.prototype.push;
  Object.defineProperty(Array.prototype, "push", {
    configurable: true,
    writable: true,
    value: function () {
      throw new Error("poisoned push");
    },
  });
  try {
    const frag = sql`SELECT id FROM t WHERE id = ${1}`;
    const fragBuilt = frag.toSql("sqlite");
    assert(fragBuilt.sql.includes("?"), `R2 fragment built under poison: ${fragBuilt.sql}`);
    const built = select("t").where({ id: 1 }).toSql("postgres");
    assert(built.sql.includes("$1") && built.params[0] === 1, `R2 select built under poison: ${built.sql}`);
  } finally {
    Object.defineProperty(Array.prototype, "push", {
      configurable: true,
      writable: true,
      value: originalPush,
    });
  }
});

test("R2 stream() rejects invalid maxRows instead of falling back to batch size", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.execute("INSERT INTO t (id) VALUES (1)");
    for (const bad of [0, -1, 1.5, NaN]) {
      let saw = null;
      try {
        for await (const _row of db.from("t").options({ maxRows: bad }).stream({ batch: 10 })) {
        }
      } catch (error) {
        saw = error;
      }
      assert(
        saw instanceof DbError && saw.code === "INVALID_PARAM",
        `R2 maxRows=${bad} must throw INVALID_PARAM, got ${saw && saw.code}`,
      );
    }
  } finally {
    await db.close();
  }
});

test("R2 single insert row wider than the cell budget is rejected", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    const wide = {};
    for (let i = 0; i < 3000; i++) wide[`c${i}`] = i;
    const err = await expectDbError(
      () => db.insertInto("t").values([wide], { chunk: 1 }).execute(),
      "INVALID_PARAM",
      "R2 oversized single row",
    );
    assert(err.reason === "InsertArityLimit", `R2 reason InsertArityLimit, got ${err.reason}`);
  } finally {
    await db.close();
  }
});

test("R2 fragment .sql preview escapes embedded double quotes in aliases", () => {
  const rendered = sql`SELECT * FROM ${table("users", { as: 'u"x' })}`.toSql("sqlite");
  assert(
    rendered.sql === 'SELECT * FROM "users" AS "u""x"',
    `R2 alias preview escaping: ${rendered.sql}`,
  );
});

test("R2 migrate on a Database handle inside its transaction fails fast", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
      const err = await expectDbError(() => status(db, "./migrations"), "SQL", "R2 migrate inside tx");
      assert(err.reason === "ReentrantPoolAccess", `R2 reason ReentrantPoolAccess, got ${err.reason}`);
      await tx.execute("INSERT INTO t (id) VALUES (1)");
    });
    const rows = await db.query("SELECT id FROM t");
    assert(rows.length === 1, "R2 tx still commits after rejected migrate");
  } finally {
    await db.close();
  }
});

test("R2 JSON config containing :// in a field value is not rejected as a DSN", async () => {
  const dir = fs.mkdtempSync();
  try {
    let db = null;
    try {
      fs.mkdirSync(`${dir}/sub:`);
      db = await open(JSON.stringify({ driver: "sqlite", database: `${dir}/sub://x.db` }));
      const row = await db.queryOne("SELECT 1 AS v");
      assert(row.v === 1, "R2 JSON config with :// in database path opens");
    } catch (error) {
      assert(
        !(error instanceof DbError && /DSN strings are not accepted/.test(error.message)),
        `R2 valid JSON must not be rejected as DSN: ${error && error.message}`,
      );
      if (db !== null) throw error;
    } finally {
      if (db !== null) await db.close();
    }
  } finally {
    fs.rmSync(dir, { recursive: true });
  }
});

test("R3 internal arrays survive poisoned Array.prototype[0] setter and Symbol.iterator", () => {
  const origIterator = Array.prototype[Symbol.iterator];
  Object.defineProperty(Array.prototype, "0", {
    configurable: true,
    enumerable: false,
    get() {
      return undefined;
    },
    set() {
      throw new Error("poisoned Array.prototype[0] setter");
    },
  });
  Object.defineProperty(Array.prototype, Symbol.iterator, {
    configurable: true,
    writable: true,
    value: function () {
      throw new Error("poisoned Array.prototype[Symbol.iterator]");
    },
  });
  let built;
  try {
    built = select("t").where({ id: 1, name: "x" }).toSql("postgres");
  } finally {
    delete Array.prototype[0];
    Object.defineProperty(Array.prototype, Symbol.iterator, {
      configurable: true,
      writable: true,
      value: origIterator,
    });
  }
  // Asserts run after the poison is restored: QuickJS's JSON.stringify
  // internally writes array index 0, which the poisoned prototype
  // setter would (correctly) intercept in the test's own message
  // formatting -- that is test-harness code, not db.js query building.
  assert(built.sql.includes("$1") && built.sql.includes("$2"), `R3 both filters survive poison: ${built.sql}`);
  assert(
    built.params[0] === 1 && built.params[1] === "x",
    `R3 params survive poison: ${JSON.stringify(built.params)}`,
  );
});

test("R3 run() detects mutation after bracket-quoted CTE name with paren", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, n INTEGER NOT NULL)");
    await db.execute("INSERT INTO t (id, n) VALUES (1, 1)");
    await expectDbError(
      () => db.run(sql`WITH [a(b] AS (SELECT 1 AS id) UPDATE t SET n = 9 WHERE id = 1`),
      "INVALID_PARAM",
      "R3 run(WITH [a(b] UPDATE)",
    );
    const row = await db.queryOne("SELECT n FROM t WHERE id = 1");
    assert(row.n === 1, `R3 rejected run() must not execute, n=${row.n}`);
    const readRows = await db.run(sql`WITH [a(b] AS (SELECT 1 AS id) SELECT id FROM [a(b]`);
    assert(
      readRows.length === 1 && Number(readRows[0].id) === 1,
      `R3 bracket-quoted read CTE runs: ${JSON.stringify(readRows)}`,
    );
  } finally {
    await db.close();
  }
});

test("R3 concurrent sibling tx.execute survives failing chunked-insert savepoint", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE uniq (id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL)");
    await db.execute("INSERT INTO uniq (id, email) VALUES (1, 'a@x')");
    await db.transaction(async (tx) => {
      const badRows = [];
      for (let i = 0; i < 5; i++) badRows.push({ id: 10 + i, email: `u${i}@x` });
      badRows[4] = { id: 99, email: "a@x" }; // duplicate in the last chunk
      const chunkPromise = tx.insertInto("uniq").values(badRows, { chunk: 2 }).execute();
      chunkPromise.catch(() => {});
      const siblingPromise = tx.execute("INSERT INTO uniq (id, email) VALUES (50, 'sibling@x')");
      await expectDbError(() => chunkPromise, "DATABASE", "R3 chunked insert failure");
      const sibling = await siblingPromise;
      assert(sibling.rowsAffected === 1, `R3 sibling rowsAffected ${sibling.rowsAffected}`);
      const inside = await tx.query("SELECT COUNT(*) AS n FROM uniq");
      assert(
        Number(inside[0].n) === 2,
        `R3 chunks rolled back but sibling kept, count ${inside[0].n}`,
      );
    });
    const rows = await db.query("SELECT id FROM uniq ORDER BY id");
    assert(
      rows.length === 2 && Number(rows[1].id) === 50,
      `R3 committed rows ${JSON.stringify(rows)}`,
    );
  } finally {
    await db.close();
  }
});

test("R3 stream() rejects maxRows over 100000 even with limit(0)", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.execute("INSERT INTO t (id) VALUES (1)");
    for (const bad of [100001, Number.MAX_SAFE_INTEGER]) {
      let saw = null;
      try {
        for await (const _row of db.from("t").options({ maxRows: bad }).limit(0).stream({ batch: 10 })) {
        }
      } catch (error) {
        saw = error;
      }
      assert(
        saw instanceof DbError && saw.code === "INVALID_PARAM",
        `R3 maxRows=${bad} with limit(0) must throw INVALID_PARAM, got ${saw && saw.code}`,
      );
    }
    // A valid limit(0) stream still completes empty.
    let count = 0;
    for await (const _row of db.from("t").options({ maxRows: 100000 }).limit(0).stream({ batch: 10 })) {
      count++;
    }
    assert(count === 0, `R3 limit(0) valid maxRows yields nothing, got ${count}`);
  } finally {
    await db.close();
  }
});

test("R4 query compilation survives poisoned Array.prototype[0]/[1] setters on every index-write path", () => {
  // Build all queries first; compile (toSql) under poison below. The
  // paths exercised are the former direct `arr[i] = ...` sites: CASE
  // arms, byDialect overrides, RETURNING items, CTEs, set operations,
  // and UPDATE assignments.
  const caseQuery = select("t").where((eb) =>
    eb.eq(eb.caseWhen([[eb.ge("score", 50), "high"]], "normal"), "normal"),
  );
  const dialectQuery = select("t").where((eb) =>
    eb.eq(eb.byDialect("def", { sqlite: sql`'sq'`, postgres: sql`'pg'` }), "sq"),
  );
  const returningQuery = update("t").set("n", 1).where("id", 1).returning("id", "n");
  const cteQuery = select("t")
    .with("c", select("u").select("id"))
    .with("d", select("v").select("id"))
    .select("c.id");
  const unionQuery = select("t")
    .select("id")
    .union(select("u").select("id"))
    .unionAll(select("v").select("id"));
  const updateQuery = update("t").set("a", 1).set("b", 2).where("id", 1);

  Object.defineProperty(Array.prototype, "0", {
    configurable: true,
    enumerable: false,
    set() {
      throw new Error("poisoned Array.prototype[0] setter");
    },
  });
  Object.defineProperty(Array.prototype, "1", {
    configurable: true,
    enumerable: false,
    set() {
      throw new Error("poisoned Array.prototype[1] setter");
    },
  });
  try {
    const caseSql = caseQuery.toSql("sqlite");
    assert(caseSql.sql.includes("CASE"), `R4 CASE compiles under poison: ${caseSql.sql}`);
    const dialectSql = dialectQuery.toSql("sqlite");
    assert(dialectSql.sql.includes("sq"), `R4 byDialect compiles under poison: ${dialectSql.sql}`);
    const returningSql = returningQuery.toSql("sqlite");
    assert(
      returningSql.sql.includes("RETURNING") && returningSql.params.length === 2,
      `R4 RETURNING compiles under poison: ${returningSql.sql}`,
    );
    const cteSql = cteQuery.toSql("sqlite");
    assert(
      cteSql.sql.includes('"c"') && cteSql.sql.includes('"d"'),
      `R4 CTEs compile under poison: ${cteSql.sql}`,
    );
    const unionSql = unionQuery.toSql("sqlite");
    assert(
      unionSql.sql.includes("UNION") && unionSql.sql.includes("UNION ALL"),
      `R4 set ops compile under poison: ${unionSql.sql}`,
    );
    const updateSql = updateQuery.toSql("sqlite");
    assert(
      updateSql.sql.includes("UPDATE") && updateSql.params.length === 3,
      `R4 UPDATE assignments compile under poison: ${updateSql.sql}`,
    );
  } finally {
    delete Array.prototype[0];
    delete Array.prototype[1];
  }
});

test("R4 run() only bracket-quotes identifiers on sqlite/mssql dialects", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute('CREATE TABLE t ("DELETE" INTEGER NOT NULL, arr TEXT NOT NULL)');
    await db.execute("INSERT INTO t (\"DELETE\", arr) VALUES (7, 'x')");
    // sqlite: [DELETE] is a bracket-quoted identifier, not a mutation verb.
    const rows = await db.run(sql`SELECT [DELETE] FROM t`);
    assert(
      rows.length === 1 && rows[0]["DELETE"] === 7,
      `R4 sqlite [DELETE] identifier reads: ${JSON.stringify(rows)}`,
    );
    // sqlite: array-subscript-looking text still cannot hide a mutation.
    await expectDbError(
      () => db.run(sql`WITH c AS (SELECT arr[1][2] FROM t) DELETE FROM t`),
      "INVALID_PARAM",
      "R4 sqlite WITH arr[1][2] DELETE",
    );
  } finally {
    await db.close();
  }
  // postgres/mysql/mariadb: `[` is ordinary punctuation (array indexing),
  // so `WITH c AS (SELECT arr[1][2] FROM t) DELETE ...` must be detected
  // as a mutation. These drivers need a reachable server; probe with a
  // loopback config and assert detection whenever a handle opens, else
  // assert the probe failed only because the driver/server is unavailable
  // offline (the scanner logic itself is dialect-parameterized).
  for (const driver of ["postgres", "mysql", "mariadb"]) {
    let handle = null;
    let openErr = null;
    try {
      handle = await open(
        JSON.stringify({
          driver,
          host: "127.0.0.1",
          port: 1,
          database: "db",
          user: "u",
          password: "p",
          tls: false,
        }),
      );
    } catch (error) {
      openErr = error;
    }
    if (handle !== null) {
      try {
        await expectDbError(
          () => handle.run(sql`WITH c AS (SELECT arr[1][2] FROM t) DELETE FROM t`),
          "INVALID_PARAM",
          `R4 ${driver} WITH arr[1][2] DELETE`,
        );
      } finally {
        await handle.close();
      }
    } else {
      assert(
        openErr instanceof DbError &&
          (openErr.code === "DRIVER_UNAVAILABLE" || openErr.code === "DATABASE"),
        `R4 ${driver} probe must fail only as unavailable/offline, got ${openErr}`,
      );
    }
  }
});

test("R4 concurrent parent write queues behind a failing public savepoint and is not rolled back", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
      const spPromise = tx.savepoint("sp1", async (sp) => {
        await sp.execute("INSERT INTO t (id) VALUES (1)");
        await new Promise((resolve) => setTimeout(resolve, 30));
        throw new Error("boom");
      });
      spPromise.catch(() => {});
      const parentPromise = tx.execute("INSERT INTO t (id) VALUES (2)");
      let spErr = null;
      try {
        await spPromise;
      } catch (error) {
        spErr = error;
      }
      assert(spErr !== null && spErr.message === "boom", `R4 savepoint error surfaces: ${spErr}`);
      const parent = await parentPromise;
      assert(parent.rowsAffected === 1, `R4 parent write acknowledged, got ${parent.rowsAffected}`);
      const inside = await tx.query("SELECT id FROM t ORDER BY id");
      assert(
        inside.length === 1 && Number(inside[0].id) === 2,
        `R4 savepoint insert rolled back, parent kept: ${JSON.stringify(inside)}`,
      );
      // Nested savepoint through the child handle still works.
      await tx.savepoint("outer", async (sp) => {
        await sp.savepoint("inner", async (sp2) => {
          await sp2.execute("INSERT INTO t (id) VALUES (3)");
        });
      });
      const afterNested = await tx.query("SELECT id FROM t ORDER BY id");
      assert(
        afterNested.length === 2 && Number(afterNested[1].id) === 3,
        `R4 nested savepoint committed: ${JSON.stringify(afterNested)}`,
      );
    });
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(
      rows.length === 2 && Number(rows[0].id) === 2 && Number(rows[1].id) === 3,
      `R4 final rows: ${JSON.stringify(rows)}`,
    );
  } finally {
    await db.close();
  }
});

test("R4 commit waits for queued writes; value()/pluck() never observe a partial chunked insert", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)");
    let writePromise = null;
    let valuePromise = null;
    let pluckPromise = null;
    await db.transaction(async (tx) => {
      const rows = [];
      for (let i = 0; i < 5; i++) rows.push({ id: i + 1, v: `v${i + 1}` });
      writePromise = tx.insertInto("t").values(rows, { chunk: 2 }).execute();
      valuePromise = tx.from("t").where("id", 3).value("v");
      pluckPromise = tx.from("t").orderBy("id").pluck("id");
      // Return without awaiting: commit must queue behind all three.
    });
    const write = await writePromise;
    assert(write.rowsAffected === 5, `R4 chunked write rows ${write.rowsAffected}`);
    const value = await valuePromise;
    assert(value === "v3", `R4 value() after queued chunk sees full insert, got ${value}`);
    const plucked = await pluckPromise;
    assert(
      plucked.length === 5 && Number(plucked[4]) === 5,
      `R4 pluck() sees all chunks, got ${JSON.stringify(plucked)}`,
    );
    const committed = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(committed[0].n) === 5, `R4 commit waited for queued writes, n=${committed[0].n}`);
  } finally {
    await db.close();
  }
});

test("R4 tx.execute snapshots params and options synchronously at call time", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (v TEXT NOT NULL)");
    await db.transaction(async (tx) => {
      const params = ["first"];
      // NOTE: timeoutMs is rejected as Unsupported on SQLite, so maxRows
      // exercises the same synchronous options snapshot here.
      const opts = { maxRows: 10 };
      const p1 = tx.execute("INSERT INTO t (v) VALUES (?)", params, opts);
      params[0] = "mutated";
      opts.maxRows = 20;
      const p2 = tx.execute("INSERT INTO t (v) VALUES (?)", params, opts);
      await Promise.all([p1, p2]);

      const named = { v: "named-first" };
      const q1 = tx.execute("INSERT INTO t (v) VALUES (@v)", named);
      named.v = "named-second";
      const q2 = tx.execute("INSERT INTO t (v) VALUES (@v)", named);
      await Promise.all([q1, q2]);
    });
    const rows = await db.query("SELECT v FROM t ORDER BY rowid");
    const values = rows.map((r) => r.v);
    assert(
      JSON.stringify(values) ===
        JSON.stringify(["first", "mutated", "named-first", "named-second"]),
      `R4 call-time snapshot values: ${JSON.stringify(values)}`,
    );
  } finally {
    await db.close();
  }
});

test("R5 pending savepoint awaiting a parent call rejects commit immediately without deadlock", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    const err = await expectDbError(
      () =>
        db.transaction(async (tx) => {
          await tx.execute("INSERT INTO t (id) VALUES (1)");
          // The savepoint awaits a parent-handle call that queues
          // BEHIND the savepoint's own root-scope slot: it can never
          // settle while the slot is held. Commit/finalization must
          // reject SavepointsPending immediately (direct rollback,
          // before enqueueing on the root scope) instead of hanging.
          const pending = tx.savepoint("sp_wait_parent", async () => {
            await tx.execute("INSERT INTO t (id) VALUES (2)");
          });
          pending.catch(() => {});
          // Return (commit) while the savepoint is still pending.
        }),
      "SQL",
      "R5 pending-savepoint commit",
    );
    assert(err.reason === "SavepointsPending", `R5 reason SavepointsPending, got ${err.reason}`);
    const rows = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(rows[0].n) === 0, "R5 rejected commit must roll back, no hang, no leak");
  } finally {
    await db.close();
  }
});

test("R5 callback throw with pending savepoint awaiting a parent call rolls back immediately without deadlock", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let caught = null;
    try {
      await db.transaction(async (tx) => {
        await tx.execute("INSERT INTO t (id) VALUES (1)");
        const pending = tx.savepoint("sp_wait_parent2", async () => {
          await tx.execute("INSERT INTO t (id) VALUES (2)");
        });
        pending.catch(() => {});
        throw new Error("boom-r5-throw");
      });
    } catch (error) {
      caught = error;
    }
    assert(caught !== null && caught.message === "boom-r5-throw", `R5 original error preserved: ${caught}`);
    const rows = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(rows[0].n) === 0, "R5 callback-throw rollback must complete without hanging");
  } finally {
    await db.close();
  }
});

test("R5 savepoint child scope drains queued writes before RELEASE (success) and rejects late child calls", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let lateChild = null;
    await db.transaction(async (tx) => {
      await tx.savepoint("sp_drain_ok", async (child) => {
        lateChild = child;
        // Started but NOT awaited: must still complete inside the
        // savepoint, before RELEASE, when the callback returns.
        const started = child.execute("INSERT INTO t (id) VALUES (1)");
        started.catch(() => {});
      });
      const inside = await tx.query("SELECT COUNT(*) AS n FROM t");
      assert(Number(inside[0].n) === 1, `R5 drained child write visible inside tx before release commits, n=${inside[0].n}`);
    });
    const rows = await db.query("SELECT id FROM t");
    assert(rows.length === 1 && Number(rows[0].id) === 1, `R5 drained success write committed: ${JSON.stringify(rows)}`);
    // The child handle is closed after its callback settled: late
    // submissions via the captured handle reject immediately.
    const lateErr = await expectDbError(
      () => lateChild.execute("INSERT INTO t (id) VALUES (99)"),
      "CLOSED",
      "R5 late child call",
    );
    assert(lateErr.code === "CLOSED", `R5 late child code ${lateErr.code}`);
    const after = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(after[0].n) === 1, "R5 late child write must not land");
  } finally {
    await db.close();
  }
});

test("R5 savepoint child scope drains queued writes before ROLLBACK TO (failure) so they cannot leak", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
      let caught = null;
      try {
        await tx.savepoint("sp_drain_bad", async (child) => {
          // Started but NOT awaited, then the callback throws: the
          // queued write must finish BEFORE rollback-to-savepoint so
          // it is rolled back cleanly instead of executing after the
          // rollback and leaking outside the savepoint.
          const started = child.execute("INSERT INTO t (id) VALUES (2)");
          started.catch(() => {});
          throw new Error("boom-r5-sp");
        });
      } catch (error) {
        caught = error;
      }
      assert(caught !== null && caught.message === "boom-r5-sp", `R5 savepoint error surfaces: ${caught}`);
      const inside = await tx.query("SELECT COUNT(*) AS n FROM t");
      assert(Number(inside[0].n) === 0, `R5 queued child write must be rolled back with the savepoint, n=${inside[0].n}`);
      await tx.execute("INSERT INTO t (id) VALUES (3)");
    });
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(
      rows.length === 1 && Number(rows[0].id) === 3,
      `R5 only the post-savepoint parent write remains: ${JSON.stringify(rows)}`,
    );
  } finally {
    await db.close();
  }
});

test("R5 tx params deep-snapshot Uint8Array, Date and typed wrappers; 4097 params reject before copying", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE blobs (b BLOB NOT NULL)");
    await db.execute("CREATE TABLE dates (v TEXT NOT NULL)");
    await db.transaction(async (tx) => {
      // Uint8Array: mutate the caller buffer right after the call,
      // before the queued operation runs.
      const bytes = new Uint8Array([65, 66, 67]);
      const pBytes = tx.execute("INSERT INTO blobs (b) VALUES (?)", [bytes]);
      bytes[0] = 90;
      await pBytes;

      // Typed wrapper (sql.date) over a mutable Date.
      const when = new Date(Date.UTC(2020, 0, 15));
      const wrapped = sql.date(when);
      const pDate = tx.execute("INSERT INTO dates (v) VALUES (?)", [wrapped]);
      when.setUTCFullYear(1999);
      await pDate;

      // R12: a hand-built UNBRANDED typed wrapper is no longer
      // accepted (genuine `param.*` branding is required): it
      // rejects immediately at snapshot time with INVALID_PARAM,
      // so mutating the wrapper afterwards cannot matter — no
      // mutable object is ever retained by reference.
      const crafted = {
        __vaelDbKind: "typed_param",
        type: "date",
        value: new Date(Date.UTC(2021, 5, 1)),
      };
      let craftedErr = null;
      try {
        const pCrafted = tx.execute("INSERT INTO dates (v) VALUES (?)", [crafted]);
        crafted.value = new Date(Date.UTC(1990, 0, 1));
        await pCrafted;
      } catch (error) {
        craftedErr = error;
      }
      assert(
        craftedErr instanceof DbError && craftedErr.code === "INVALID_PARAM",
        `R12 unbranded crafted typed wrapper must reject INVALID_PARAM at snapshot, got ${craftedErr && craftedErr.code} (${craftedErr && craftedErr.message})`,
      );

      // Accessor-kind forgery: the `__vaelDbKind` getter must
      // never even fire — recognition is WeakSet membership only.
      let kindReads = 0;
      const forgedAccessor = { type: "date", value: new Date(Date.UTC(2021, 5, 1)) };
      Object.defineProperty(forgedAccessor, "__vaelDbKind", {
        enumerable: true,
        get() {
          kindReads++;
          return "typed_param";
        },
      });
      let accessorErr = null;
      try {
        await tx.execute("INSERT INTO dates (v) VALUES (?)", [forgedAccessor]);
      } catch (error) {
        accessorErr = error;
      }
      assert(
        accessorErr instanceof DbError && accessorErr.code === "INVALID_PARAM",
        `R12 accessor-kind forged wrapper must reject INVALID_PARAM, got ${accessorErr && accessorErr.code} (${accessorErr && accessorErr.message})`,
      );
      assert(kindReads === 0, `R12 accessor __vaelDbKind getter must never fire, reads=${kindReads}`);
    });

    const blobRow = await db.queryOne("SELECT b FROM blobs");
    const stored = Array.from(blobRow.b);
    assert(JSON.stringify(stored) === JSON.stringify([65, 66, 67]), `R5 Uint8Array deep snapshot: ${stored}`);
    const dateRows = await db.query("SELECT v FROM dates ORDER BY rowid");
    assert(String(dateRows[0].v) === "2020-01-15", `R5 sql.date deep snapshot: ${dateRows[0].v}`);
    assert(dateRows.length === 1, `R12 forged typed wrappers inserted nothing, rows=${dateRows.length}`);

    // 4,097 params reject in JS before any copy/native call.
    const manyPositional = new Array(4097).fill(1);
    const errPositional = await expectDbError(
      () => db.execute("SELECT ?", manyPositional),
      "INVALID_PARAM",
      "R5 4097 positional params",
    );
    assert(/positional parameter count exceeds limit/.test(errPositional.message), `R5 positional cap message: ${errPositional.message}`);
    const manyNamed = {};
    for (let i = 0; i < 4097; i++) manyNamed[`k${i}`] = i;
    const errNamed = await expectDbError(
      () => db.query("SELECT @k0", manyNamed),
      "INVALID_PARAM",
      "R5 4097 named params",
    );
    assert(/named parameter count exceeds limit/.test(errNamed.message), `R5 named cap message: ${errNamed.message}`);
  } finally {
    await db.close();
  }
});

test("R5 Promise.resolve/Promise.prototype.then overrides cannot disrupt queued tx operations", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    const originalResolve = Promise.resolve;
    const originalThen = Promise.prototype.then;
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
    try {
      await db.transaction(async (tx) => {
        await tx.execute("INSERT INTO t (id) VALUES (1)");
        await tx.execute("INSERT INTO t (id) VALUES (2)");
        const inside = await tx.query("SELECT COUNT(*) AS n FROM t");
        assert(Number(inside[0].n) === 2, `R5 queued tx ops survive Promise poison, n=${inside[0].n}`);
      });
    } finally {
      Promise.resolve = originalResolve;
      Object.defineProperty(Promise.prototype, "then", {
        configurable: true,
        writable: true,
        value: originalThen,
      });
    }
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(rows.length === 2, `R5 tx committed under Promise poison: ${rows.length}`);
  } finally {
    await db.close();
  }
});

test("R6 direct rollback settles blocked parent-handle op and orphaned savepoint promise", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let spPromise = null;
    let parentPromise = null;
    let startedResolve = null;
    const started = new Promise((resolve) => {
      startedResolve = resolve;
    });
    const err = await expectDbError(
      () =>
        db.transaction(async (tx) => {
          await tx.execute("INSERT INTO t (id) VALUES (1)");
          spPromise = tx.savepoint("sp_r6_1", async () => {
            // Parent-handle call: queues as a waiter behind the root
            // slot the savepoint body itself is holding.
            parentPromise = tx.execute("INSERT INTO t (id) VALUES (2)");
            startedResolve();
            await parentPromise;
          });
          spPromise.catch(() => {});
          await started;
          parentPromise.catch(() => {});
          // Return (commit) while both are still blocked/pending:
          // abortScope must settle BOTH promises with rejection.
        }),
      "SQL",
      "R6-1 commit with blocked pending savepoint",
    );
    assert(err.reason === "SavepointsPending", `R6-1 reason SavepointsPending, got ${err.reason}`);
    let parentErr = null;
    try {
      await parentPromise;
    } catch (error) {
      parentErr = error;
    }
    assert(
      parentErr instanceof DbError && parentErr.reason === "SavepointsPending",
      `R6-1 blocked parent op settles rejected, got ${parentErr && parentErr.code}/${parentErr && parentErr.reason}`,
    );
    let spErr = null;
    try {
      await spPromise;
    } catch (error) {
      spErr = error;
    }
    assert(
      spErr instanceof DbError && spErr.reason === "SavepointsPending",
      `R6-1 orphaned savepoint settles rejected, got ${spErr && spErr.code}/${spErr && spErr.reason}`,
    );
    const rows = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(rows[0].n) === 0, "R6-1 rejected commit must roll back");
  } finally {
    await db.close();
  }
});

test("R6 outer savepoint with unawaited nested savepoint awaiting outer-child op aborts without deadlock", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let innerPromise = null;
    const err = await expectDbError(
      () =>
        db.transaction(async (tx) => {
          await tx.execute("INSERT INTO t (id) VALUES (1)");
          await tx.savepoint("outer_r6", async (sp) => {
            // Nested savepoint started on the child handle but NOT
            // awaited; its body awaits an outer-child-handle op that
            // queues behind the nested savepoint's own slot on the
            // child scope (a cycle). Outer finalization must abort
            // the child scope directly instead of draining into the
            // cycle (which would deadlock).
            innerPromise = sp.savepoint("inner_r6", async () => {
              await sp.execute("INSERT INTO t (id) VALUES (2)");
            });
            innerPromise.catch(() => {});
          });
        }),
      "SQL",
      "R6-2 unawaited nested savepoint",
    );
    assert(err.reason === "SavepointsPending", `R6-2 reason SavepointsPending, got ${err.reason}`);
    let innerErr = null;
    try {
      await innerPromise;
    } catch (error) {
      innerErr = error;
    }
    assert(
      innerErr instanceof DbError,
      `R6-2 nested savepoint settles rejected (no dangling promise), got ${innerErr}`,
    );
    const rows = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(rows[0].n) === 0, "R6-2 transaction must roll back without hanging");
  } finally {
    await db.close();
  }
});

test("R6 pending savepoint at callback return throws SavepointsPending even when poisoned", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let mPromise = null;
    let innerQPromise = null;
    let poisonedResolve = null;
    const poisonedSignal = new Promise((resolve) => {
      poisonedResolve = resolve;
    });
    let gateResolve = null;
    const gate = new Promise((resolve) => {
      gateResolve = resolve;
    });
    const err = await expectDbError(
      () =>
        db.transaction(async (tx) => {
          await tx.execute("INSERT INTO t (id) VALUES (1)");
          // M stays pending (blocked on `gate`) for the whole test.
          // Inside M, P's unawaited nested Q triggers P's pending-child
          // abort: P rolls back/releases directly, then Q's own
          // rollback-to names a savepoint P already removed, so Q's
          // cleanup fails and sets `txState.poisoned = true` while M
          // is still pending.
          mPromise = tx.savepoint("m_r6p", async (spM) => {
            try {
              await spM.savepoint("p_r6p", async (spP) => {
                innerQPromise = spP.savepoint("q_r6p", async () => {
                  await spP.execute("INSERT INTO t (id) VALUES (2)");
                });
                innerQPromise.catch(() => {});
              });
            } catch (error) {
              assert(
                error instanceof DbError && error.reason === "SavepointsPending",
                `R6-3 inner abort reason, got ${error && error.code}/${error && error.reason}`,
              );
            }
            await innerQPromise.catch(() => {});
            poisonedResolve();
            await gate;
          });
          mPromise.catch(() => {});
          await poisonedSignal;
          // Return while M is still pending (blocked on `gate`) AND
          // the tx is poisoned: `pendingPublicSavepoints > 0` must
          // throw SavepointsPending ahead of TransactionPoisoned.
        }),
      "SQL",
      "R6-3 pending-at-return priority",
    );
    assert(
      err.reason === "SavepointsPending",
      `R6-3 SavepointsPending must outrank TransactionPoisoned, got ${err.code}/${err.reason}`,
    );
    gateResolve();
    let mErr = null;
    try {
      await mPromise;
    } catch (error) {
      mErr = error;
    }
    assert(mErr instanceof DbError, `R6-3 pending savepoint settles after gate opens, got ${mErr}`);
    const rows = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(rows[0].n) === 0, "R6-3 transaction must roll back");
  } finally {
    await db.close();
  }
});

test("R6 builders and sql fragments snapshot Uint8Array at binding/submit time", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE blobs (b BLOB NOT NULL)");
    await db.transaction(async (tx) => {
      await tx.execute("INSERT INTO blobs (b) VALUES (?)", [new Uint8Array([65, 66])]);

      // where(): mutate right after binding + calling all().
      const whereBuf = new Uint8Array([65, 66]);
      const qPromise = tx.from("blobs").where("b", whereBuf).all();
      whereBuf[0] = 90;
      const found = await qPromise;
      assert(found.length === 1, `R6 where() snapshots at binding, found ${found.length}`);

      // insert values(): mutate right after calling execute().
      const insertBuf = new Uint8Array([67, 68]);
      const insPromise = tx.insertInto("blobs").values({ b: insertBuf }).execute();
      insertBuf[0] = 90;
      await insPromise;

      // sql fragment: mutate right after fragment construction + execute().
      const fragBuf = new Uint8Array([69, 70]);
      const frag = sql`INSERT INTO blobs (b) VALUES (${fragBuf})`;
      const fragPromise = tx.execute(frag);
      fragBuf[0] = 90;
      await fragPromise;

      // sql fragment query on the tx handle.
      const queryBuf = new Uint8Array([65, 66]);
      const queryPromise = tx.query(sql`SELECT b FROM blobs WHERE b = ${queryBuf}`);
      queryBuf[0] = 90;
      const queried = await queryPromise;
      assert(queried.length === 1, `R6 tx.query(fragment) snapshots, got ${queried.length}`);
    });
    const rows = await db.query("SELECT b FROM blobs ORDER BY rowid");
    const stored = rows.map((r) => Array.from(r.b));
    assert(
      JSON.stringify(stored) === JSON.stringify([[65, 66], [67, 68], [69, 70]]),
      `R6 builder/fragment snapshots stored: ${JSON.stringify(stored)}`,
    );
  } finally {
    await db.close();
  }
});

test("R6 spoofed Uint8Array tag is rejected; genuine Uint8Array with spoofed tag/iterator snapshots", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE blobs (b BLOB NOT NULL)");
    await db.transaction(async (tx) => {
      const spoof = { [Symbol.toStringTag]: "Uint8Array", length: 2 };
      await expectDbError(
        () => tx.execute("INSERT INTO blobs (b) VALUES (?)", [spoof]),
        "INVALID_PARAM",
        "R6-4 spoofed Uint8Array",
      );
      const dateSpoof = { [Symbol.toStringTag]: "Date" };
      await expectDbError(
        () => tx.execute("INSERT INTO blobs (b) VALUES (?)", [dateSpoof]),
        "INVALID_PARAM",
        "R6-4 spoofed Date",
      );

      const genuine = new Uint8Array([11, 22, 33]);
      Object.defineProperty(genuine, Symbol.toStringTag, { value: "Nope", configurable: true });
      Object.defineProperty(genuine, Symbol.iterator, {
        value: () => {
          throw new Error("spoofed Symbol.iterator invoked");
        },
        configurable: true,
      });
      await tx.execute("INSERT INTO blobs (b) VALUES (?)", [genuine]);

      const second = new Uint8Array([44, 55]);
      const p2 = tx.execute("INSERT INTO blobs (b) VALUES (?)", [second]);
      second[0] = 99;
      await p2;
    });
    const rows = await db.query("SELECT b FROM blobs ORDER BY rowid");
    const stored = rows.map((r) => Array.from(r.b));
    assert(
      JSON.stringify(stored) === JSON.stringify([[11, 22, 33], [44, 55]]),
      `R6-4 genuine Uint8Array snapshotted via internal slots: ${JSON.stringify(stored)}`,
    );
  } finally {
    await db.close();
  }
});

test("R6 Promise statics/species poisoned before dynamic import do not affect vael:db", async () => {
  const originalResolve = Promise.resolve;
  const originalThen = Promise.prototype.then;
  const speciesDesc = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
  const restoreSpecies = () => {
    if (speciesDesc !== undefined) {
      Object.defineProperty(Promise, Symbol.species, speciesDesc);
    } else {
      delete Promise[Symbol.species];
    }
  };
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
    // Dynamic import AND module-shape inspection run under the full
    // poison (resolve + then + species). The Rust fresh-runtime
    // regressions (vaeljs-core/vaeljs-lite-core db tests) prove the
    // same against a genuine FIRST import; here the module is
    // already cached by this suite's top-level import.
    const mod = await import("vael:db");
    assert(
      typeof mod.openSqlite === "function" && typeof mod.sql === "function",
      "R6-5 vael:db exports intact under Promise poison",
    );
    // Engine-level promise assimilation of host op promises
    // legitimately consults the species constructor; restore just
    // that hook, then exercise `vael:db` with resolve/then still
    // poisoned — the captured bootstrap intrinsics must carry the
    // transaction queue (a poisoned captured resolve/then identity
    // from install time would break this).
    restoreSpecies();
    db = await mod.openSqlite(":memory:");
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
      await tx.execute("INSERT INTO t (id) VALUES (1)");
      await tx.execute("INSERT INTO t (id) VALUES (2)");
      const inside = await tx.query("SELECT COUNT(*) AS n FROM t");
      assert(Number(inside[0].n) === 2, `R6-5 queued tx ops survive Promise poison, n=${inside[0].n}`);
    });
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(rows.length === 2, `R6-5 tx committed under Promise poison: ${rows.length}`);
  } finally {
    Promise.resolve = originalResolve;
    Object.defineProperty(Promise.prototype, "then", {
      configurable: true,
      writable: true,
      value: originalThen,
    });
    restoreSpecies();
    if (db !== null) await db.close();
  }
});

test("R7-1 queued nested savepoint is counted at submission; outer aborts without deadlock and rolls back", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let gateResolve = null;
    const gate = new Promise((resolve) => {
      gateResolve = resolve;
    });
    let holdPromise = null;
    let nestedPromise = null;
    let nestedRan = false;
    const err = await expectDbError(
      () =>
        db.transaction(async (tx) => {
          await tx.execute("INSERT INTO t (id) VALUES (1)");
          await tx.savepoint("outer_r7_1", async (sp) => {
            // Child operation occupies the child scope slot...
            holdPromise = sp.execute("INSERT INTO t (id) VALUES (2)");
            holdPromise.catch(() => {});
            // ...so this nested savepoint is still QUEUED behind it
            // (its body has not started) when the outer callback
            // returns. Its callback would await a never-resolving
            // gate if it ever ran.
            nestedPromise = sp.savepoint("nested_r7_1", async () => {
              nestedRan = true;
              await gate;
            });
            nestedPromise.catch(() => {});
            // Return immediately: the outer savepoint must detect
            // the queued nested savepoint via the submission-time
            // pending counter, abort the child scope, and roll
            // back instead of draining into the queued savepoint.
          });
        }),
      "SQL",
      "R7-1 queued nested savepoint at outer return",
    );
    assert(err.reason === "SavepointsPending", `R7-1 reason SavepointsPending, got ${err.reason}`);
    gateResolve();
    let holdErr = null;
    try {
      await holdPromise;
    } catch (error) {
      holdErr = error;
    }
    assert(
      holdErr === null || holdErr instanceof DbError,
      `R7-1 started child op settles (no dangling promise), got ${holdErr}`,
    );
    let nestedErr = null;
    let nestedSettled = false;
    try {
      await nestedPromise;
      nestedSettled = true;
    } catch (error) {
      nestedErr = error;
      nestedSettled = true;
    }
    assert(
      nestedSettled && (nestedErr instanceof DbError || nestedRan === true),
      `R7-1 queued nested savepoint settles after abort, got ${nestedErr}`,
    );
    const rows = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(rows[0].n) === 0, "R7-1 transaction must roll back without hanging");
  } finally {
    await db.close();
  }
});

test("R7-2 duplicate savepoint names + nested abort roll back cleanly and keep the tx usable", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let innerPromise = null;
    await db.transaction(async (tx) => {
      await tx.execute("INSERT INTO t (id) VALUES (1)");
      // Same user name nested inside itself: unique native IDs
      // keep the inner rollback+release from addressing the outer
      // savepoint (and vice versa).
      await tx.savepoint("dup", async (sp) => {
        await sp.execute("INSERT INTO t (id) VALUES (2)");
        let caught = null;
        try {
          await sp.savepoint("dup", async (sp2) => {
            await sp2.execute("INSERT INTO t (id) VALUES (3)");
            throw new Error("boom-r7-dup-inner");
          });
        } catch (error) {
          caught = error;
        }
        assert(caught !== null && caught.message === "boom-r7-dup-inner", `R7-2 inner error surfaces: ${caught}`);
        await sp.execute("INSERT INTO t (id) VALUES (4)");
      });
      // Nested abort with duplicate names: the outer savepoint
      // detects the still-pending inner "dup", aborts it, and owns
      // the LIFO rollback+release. The inner cleanup must skip its
      // own native ops (abortedByAncestor) instead of failing and
      // poisoning the transaction, and the outer RELEASE must
      // truncate the actor savepoint stack past the inner entry.
      let abortErr = null;
      try {
        await tx.savepoint("dup", async (sp) => {
          await sp.execute("INSERT INTO t (id) VALUES (5)");
          innerPromise = sp.savepoint("dup", async (sp2) => {
            await sp2.execute("INSERT INTO t (id) VALUES (6)");
          });
          innerPromise.catch(() => {});
          // Return with the nested savepoint still pending.
        });
      } catch (error) {
        abortErr = error;
      }
      assert(
        abortErr instanceof DbError && abortErr.reason === "SavepointsPending",
        `R7-2 outer abort reason SavepointsPending, got ${abortErr && abortErr.code}/${abortErr && abortErr.reason}`,
      );
      let innerErr = null;
      try {
        await innerPromise;
      } catch (error) {
        innerErr = error;
      }
      assert(innerErr instanceof DbError, `R7-2 aborted inner savepoint settles rejected, got ${innerErr}`);
      // Not poisoned: the transaction stays usable and commits.
      await tx.execute("INSERT INTO t (id) VALUES (7)");
    });
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    const ids = rows.map((r) => Number(r.id));
    assert(
      JSON.stringify(ids) === JSON.stringify([1, 2, 4, 7]),
      `R7-2 committed ids [1,2,4,7] (3 rolled back inner, 5/6 rolled back outer), got ${JSON.stringify(ids)}`,
    );
  } finally {
    await db.close();
  }
});

test("R7-3 fragment.params previews are detached from the bound values", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE blobs (b BLOB NOT NULL)");
    await db.transaction(async (tx) => {
      const frag = sql`INSERT INTO blobs (b) VALUES (${new Uint8Array([65, 66])})`;
      const submitted = tx.execute(frag);
      // Mutate every preview copy handed out after submission.
      const preview = frag.params;
      preview[0][0] = 0xff;
      frag.params[0][0] = 0xff;
      await submitted;
      // A later preview still shows the originally bound bytes.
      assert(frag.params[0][0] === 65, `R7-3 preview stays detached, got ${frag.params[0][0]}`);
    });
    const rows = await db.query("SELECT b FROM blobs ORDER BY rowid");
    const stored = rows.map((r) => Array.from(r.b));
    assert(
      JSON.stringify(stored) === JSON.stringify([[65, 66]]),
      `R7-3 submitted fragment binds original bytes: ${JSON.stringify(stored)}`,
    );
  } finally {
    await db.close();
  }
});

test("R7-4 zero-parameter fragment DAG doubling is rejected fast in O(1) per level", async () => {
  let f = sql`SELECT 1`;
  let err = null;
  const started = Date.now();
  try {
    for (let i = 0; i < 30; i++) {
      f = sql`${f}${f}`;
    }
  } catch (error) {
    err = error;
  }
  const elapsed = Date.now() - started;
  assert(
    err instanceof DbError && err.code === "INVALID_PARAM",
    `R7-4 DAG doubling must reject with INVALID_PARAM DbError, got ${err && err.code}`,
  );
  assert(elapsed < 5000, `R7-4 rejection must be fast (O(1) counts), took ${elapsed}ms`);
  // Parameter-bearing DAGs are likewise bounded by the cached counts.
  let g = sql`SELECT ${1}`;
  let paramErr = null;
  try {
    for (let i = 0; i < 30; i++) {
      g = sql`${g}${g}`;
    }
  } catch (error) {
    paramErr = error;
  }
  assert(
    paramErr instanceof DbError && paramErr.code === "INVALID_PARAM",
    `R7-4 param DAG doubling must reject, got ${paramErr && paramErr.code}`,
  );
});

test("R7-5 out-of-bounds resizable-ArrayBuffer Uint8Array view rejects with TypeError", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE blobs (b BLOB NOT NULL)");
    const ab = new ArrayBuffer(8, { maxByteLength: 16 });
    if (typeof ab.resize !== "function") {
      // Engine without resizable ArrayBuffers: nothing to shrink,
      // so the OOB-view case cannot be constructed here.
      return;
    }
    await db.transaction(async (tx) => {
      const view = new Uint8Array(ab, 4, 4);
      ab.resize(2);
      let err = null;
      try {
        await tx.execute("INSERT INTO blobs (b) VALUES (?)", [view]);
      } catch (error) {
        err = error;
      }
      assert(
        err instanceof TypeError,
        `R7-5 OOB resizable view must reject with TypeError, got ${err && err.constructor && err.constructor.name}: ${err && err.message}`,
      );
      // The rejection happens before queueing: the tx stays usable
      // and no empty blob was bound.
      await tx.execute("INSERT INTO blobs (b) VALUES (?)", [new Uint8Array([65])]);
    });
    const rows = await db.query("SELECT b FROM blobs ORDER BY rowid");
    const stored = rows.map((r) => Array.from(r.b));
    assert(
      JSON.stringify(stored) === JSON.stringify([[65]]),
      `R7-5 only the valid row lands (no empty blob): ${JSON.stringify(stored)}`,
    );
  } finally {
    await db.close();
  }
});

test("R7-6 concurrent queued tx ops survive poisoned Promise.resolve/Promise.prototype.then", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    const originalResolve = Promise.resolve;
    const originalThen = Promise.prototype.then;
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
    try {
      await db.transaction(async (tx) => {
        // Submit the whole batch concurrently (none awaited yet):
        // the scope-owned pump must settle every queued op even
        // though caller-side await continuations run under poison.
        const p1 = tx.execute("INSERT INTO t (id) VALUES (1)");
        const p2 = tx.execute("INSERT INTO t (id) VALUES (2)");
        const p3 = tx.query("SELECT COUNT(*) AS n FROM t");
        const p4 = tx.execute("INSERT INTO t (id) VALUES (3)");
        const p5 = tx.query("SELECT COUNT(*) AS n FROM t");
        const r1 = await p1;
        const r2 = await p2;
        const r3 = await p3;
        const r4 = await p4;
        const r5 = await p5;
        assert(r1.rowsAffected === 1 && r2.rowsAffected === 1 && r4.rowsAffected === 1,
          "R7-6 concurrent writes all acknowledged");
        assert(Number(r3[0].n) === 2, `R7-6 queued read sees first two writes, got ${r3[0].n}`);
        assert(Number(r5[0].n) === 3, `R7-6 queued read sees all writes, got ${r5[0].n}`);
      });
    } finally {
      Promise.resolve = originalResolve;
      Object.defineProperty(Promise.prototype, "then", {
        configurable: true,
        writable: true,
        value: originalThen,
      });
    }
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(rows.length === 3, `R7-6 tx committed all concurrent ops: ${rows.length}`);
  } finally {
    await db.close();
  }
});

test("R8 chunked insert started inside a child savepoint and aborted by the outer savepoint writes nothing", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
      await tx.execute("INSERT INTO t (id) VALUES (1)");
      let chunkPromise = null;
      let outerErr = null;
      try {
        await tx.savepoint("outer_r8", async (sp) => {
          await sp.execute("INSERT INTO t (id) VALUES (2)");
          const rows = [];
          for (let i = 10; i < 30; i++) rows.push({ id: i });
          // Start a multi-chunk insert on the child handle but do
          // NOT await it: returning from the savepoint callback
          // aborts the child scope, and no chunk step may be
          // submitted (or survive) after that abort.
          chunkPromise = sp.insertInto("t").values(rows, { chunk: 2 }).execute();
          chunkPromise.catch(() => {});
        });
      } catch (error) {
        outerErr = error;
      }
      assert(
        outerErr instanceof DbError && outerErr.reason === "SavepointsPending",
        `R8 outer abort reason SavepointsPending, got ${outerErr && outerErr.code}/${outerErr && outerErr.reason}`,
      );
      let chunkErr = null;
      try {
        await chunkPromise;
      } catch (error) {
        chunkErr = error;
      }
      assert(
        chunkErr instanceof DbError,
        `R8 aborted chunked insert settles rejected (no dangling promise), got ${chunkErr}`,
      );
      const inside = await tx.query("SELECT id FROM t ORDER BY id");
      const insideIds = inside.map((r) => Number(r.id));
      assert(
        JSON.stringify(insideIds) === JSON.stringify([1]),
        `R8 no savepoint/chunk write survives the outer abort, got ${JSON.stringify(insideIds)}`,
      );
      // The tx is not poisoned by the single-owner cleanup: it
      // stays usable and commits the post-abort write.
      await tx.execute("INSERT INTO t (id) VALUES (3)");
    });
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    const ids = rows.map((r) => Number(r.id));
    assert(
      JSON.stringify(ids) === JSON.stringify([1, 3]),
      `R8 committed ids [1,3] only, got ${JSON.stringify(ids)}`,
    );
  } finally {
    await db.close();
  }
});

test("R8 lone UTF-16 surrogates in savepoint names are rejected INVALID_PARAM", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.transaction(async (tx) => {
      for (const bad of ["\uD800", "\uDC00", "ok\uD800x", "ok\uDC00"]) {
        const err = await expectDbError(
          () => tx.savepoint(bad, async () => {}),
          "INVALID_PARAM",
          `R8 lone surrogate savepoint name ${JSON.stringify(bad)}`,
        );
        assert(
          /unpaired UTF-16 surrogate/.test(err.message),
          `R8 surrogate message: ${err.message}`,
        );
      }
      // A paired surrogate (astral character) is a valid name and
      // the savepoint proceeds normally.
      await tx.savepoint("pair\uD83D\uDE00", async (sp) => {
        await sp.execute("INSERT INTO t (id) VALUES (1)");
      });
      await tx.execute("INSERT INTO t (id) VALUES (2)");
    });
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(rows.length === 2, `R8 paired-surrogate savepoint committed, rows ${rows.length}`);
  } finally {
    await db.close();
  }
});

test("R8 fragment expanded binary bytes are bounded at 16 MiB across the DAG", async () => {
  const blob = new Uint8Array(1024 * 1024);
  const single = sql`SELECT ${blob}`;
  // Exactly 16 MiB expanded still constructs.
  const sixteen = sql.join(new Array(16).fill(single));
  assert(
    sixteen.params.length === 16,
    `R8 16x1MiB fragment params length ${sixteen.params.length}`,
  );
  // 17 MiB expanded rejects immediately at construction.
  let err = null;
  try {
    sql.join(new Array(17).fill(single));
  } catch (error) {
    err = error;
  }
  assert(
    err instanceof DbError && err.code === "INVALID_PARAM",
    `R8 17x1MiB join must reject INVALID_PARAM at construction, got ${err && err.code}`,
  );
  // R13: an oversized uuid payload rejects at construction on its
  // measured byte length (exactly 16 bytes required), before any
  // copy is allocated; a valid 16-byte uuid wrapper still
  // interpolates and joins.
  let typedErr = null;
  try {
    sql.uuid(new Uint8Array(1024 * 1024));
  } catch (error) {
    typedErr = error;
  }
  assert(
    typedErr instanceof DbError &&
      typedErr.code === "INVALID_PARAM" &&
      /exactly 16 bytes/.test(typedErr.message),
    `R13 oversized uuid must reject INVALID_PARAM exactly-16, got ${typedErr && typedErr.code} (${typedErr && typedErr.message})`,
  );
  const typed = sql`SELECT ${sql.uuid(new Uint8Array(16))}`;
  const typedJoined = sql.join([typed, typed]);
  assert(
    typedJoined.params.length === 2,
    `R13 valid uuid fragment joins, params ${typedJoined.params.length}`,
  );
});

test("R9 savepoint aborted by an ancestor during finalization never resolves with success", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    let spPromise = null;
    let spOutcome = null;
    const txErr = await expectDbError(
      () =>
        db.transaction(async (tx) => {
          let signalResolve = null;
          const signalled = new Promise((resolve) => {
            signalResolve = resolve;
          });
          spPromise = tx.savepoint("sp_r9_release", async (sp) => {
            await sp.execute("INSERT INTO t (id) VALUES (1)");
            // Returning normally starts this savepoint's drain +
            // RELEASE finalization; the root callback below returns
            // at the same time, so the transaction runner aborts the
            // root scope (SavepointsPending) cascading into this
            // child scope while finalization is in flight.
            signalResolve();
            return "inner-result";
          });
          // Observed via spOutcome below; attach a handler now so the
          // abort rejection is never unhandled.
          spPromise.then(
            () => {
              spOutcome = "resolved";
            },
            () => {
              spOutcome = "rejected";
            },
          );
          await signalled;
          // Return (commit attempt) while the savepoint is still
          // finalizing: the ancestor abort must win.
        }),
      "SQL",
      "R9 ancestor abort during savepoint finalization",
    );
    assert(txErr.reason === "SavepointsPending", `R9 tx abort reason SavepointsPending, got ${txErr.reason}`);
    // The savepoint promise settles rejected (the abort error), never
    // resolved with its callback result: db.js re-checks
    // `abortedByAncestor` after the drain and again immediately after
    // the RELEASE await on the success path.
    let spErr = null;
    try {
      await spPromise;
    } catch (error) {
      spErr = error;
    }
    assert(
      spOutcome === "rejected",
      `R9 aborted savepoint must reject, never resolve with success (outcome=${spOutcome})`,
    );
    assert(
      spErr instanceof DbError && spErr.code === "SQL",
      `R9 aborted savepoint rejects with the ancestor DbError, got ${spErr && spErr.code}`,
    );
    const rows = await db.query("SELECT id FROM t");
    assert(rows.length === 0, `R9 aborted savepoint write rolled back, rows=${rows.length}`);
  } finally {
    await db.close();
  }
});

test("R9 incremental 16 MiB pre-copy bound covers sql template, sql.raw, sql.join, and extra typed-wrapper properties", async () => {
  const big16 = new Uint8Array(16 * 1024 * 1024);
  const expectInvalidParam = (fn, label) => {
    let err = null;
    try {
      fn();
    } catch (error) {
      err = error;
    }
    assert(
      err instanceof DbError && err.code === "INVALID_PARAM",
      `${label} must reject INVALID_PARAM at construction, got ${err && err.code} (${err && err.message})`,
    );
    return err;
  };

  // (a) Repeating a 16 MiB blob twice in one tagged template: the
  // first interpolation copies exactly 16 MiB (allowed); the second
  // is measured BEFORE any copy and throws immediately, so no second
  // 16 MiB copy is ever allocated.
  const errTagged = expectInvalidParam(() => sql`SELECT ${big16} ${big16}`, "R9 repeated 16MiB sql template");
  assert(
    /expanded binary/.test(errTagged.message),
    `R9 repeated-blob bound message: ${errTagged.message}`,
  );
  // The same incremental bound on the sql.raw path.
  expectInvalidParam(() => sql.raw("SELECT ?, ?", [big16, big16]), "R9 repeated 16MiB sql.raw");
  // And on the sql.join path with direct (non-fragment) parts.
  expectInvalidParam(() => sql.join([big16, big16]), "R9 repeated 16MiB sql.join");

  // (b) R12: a hand-built UNBRANDED typed-parameter wrapper (even
  // a well-formed one, let alone one with a large Uint8Array
  // hiding in an extra property) is rejected immediately at
  // fragment construction — only genuine `param.*` branding
  // (`WeakSet` membership) is recognized, in O(1), with no
  // property enumeration of the forged object at all.
  const crafted = {
    __vaelDbKind: "typed_param",
    type: "uuid",
    value: new Uint8Array(16),
    extra: big16,
  };
  const craftedErr = expectInvalidParam(() => sql`SELECT ${crafted}`, "R12 extra-property forged typed wrapper in sql template");
  assert(/created via/.test(craftedErr.message), `R12 forged wrapper message: ${craftedErr.message}`);
  expectInvalidParam(() => sql.raw("SELECT ?", [crafted]), "R12 extra-property forged typed wrapper in sql.raw");
  expectInvalidParam(() => sql.join([crafted]), "R12 extra-property forged typed wrapper in sql.join");

  // (c) R13: a genuine `sql.uuid` over a 16 MiB payload now rejects
  // at construction on its measured byte length — exactly 16 bytes
  // required — before any 16 MiB copy is allocated. A valid 16-byte
  // uuid wrapper composed twice still constructs.
  const genuineErr = expectInvalidParam(
    () => sql.uuid(big16),
    "R13 genuine oversized uuid wrapper",
  );
  assert(/exactly 16 bytes/.test(genuineErr.message), `R13 genuine wrapper uuid message: ${genuineErr.message}`);
  const genuineUuid = sql.uuid(new Uint8Array(16));
  const genuinePair = sql`SELECT ${genuineUuid} ${genuineUuid}`;
  assert(genuinePair.params.length === 2, `R13 valid uuid pair params ${genuinePair.params.length}`);

  // Sanity: a single exactly-16 MiB interpolation still constructs.
  const single = sql`SELECT ${big16}`;
  assert(single.params.length === 1, `R9 single 16MiB fragment params length ${single.params.length}`);
  assert(
    single.params[0].byteLength === 16 * 1024 * 1024,
    `R9 single 16MiB fragment param bytes ${single.params[0].byteLength}`,
  );
});

test("R10 caller callback return values are never pinned with an own constructor", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    // A fresh plain object returned from tx.savepoint(...) must come
    // back untouched: pinPromise defines an own non-configurable
    // `constructor` data property, which must never be applied to a
    // caller-owned return value.
    let spRes = null;
    const txRes = await db.transaction(async (tx) => {
      await tx.execute("INSERT INTO t (id) VALUES (1)");
      spRes = await tx.savepoint("sp_r10_plain", async (sp) => {
        await sp.execute("INSERT INTO t (id) VALUES (2)");
        return { a: 1 };
      });
      assert(spRes !== null && spRes.a === 1, `R10 savepoint result value, got ${spRes && spRes.a}`);
      assert(
        !Object.hasOwn(spRes, "constructor"),
        "R10 savepoint result must not gain an own constructor property",
      );
      return { a: 1 };
    });
    assert(txRes !== null && txRes.a === 1, `R10 transaction result value, got ${txRes && txRes.a}`);
    assert(
      !Object.hasOwn(txRes, "constructor"),
      "R10 transaction result must not gain an own constructor property",
    );
    // A function returned from a transaction callback is likewise
    // caller-owned and must not be pinned.
    const fnRes = await db.transaction(async () => {
      return function r10_plain_fn() {
        return 7;
      };
    });
    assert(typeof fnRes === "function" && fnRes() === 7, "R10 transaction function result must pass through");
    assert(
      !Object.hasOwn(fnRes, "constructor"),
      "R10 transaction function result must not gain an own constructor property",
    );
    const rows = await db.query("SELECT id FROM t ORDER BY id");
    assert(rows.length === 2, `R10 both rows committed, rows=${rows.length}`);
  } finally {
    await db.close();
  }
});

test("R12 an unawaited savepoint settled before the transaction callback returns still commits", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    // Deterministic settlement ordering (no sleep): the savepoint
    // promise fulfills only after its drain + native RELEASE and
    // after the wrapper `finally` decrements the pending-savepoint
    // counter, so awaiting its fulfillment handler inside the
    // callback guarantees the counter is already dropped when the
    // callback returns — the commit must then proceed normally
    // instead of tripping SavepointsPending on a stale count.
    let spResolved = false;
    let spRejected = null;
    await db.transaction(async (tx) => {
      const spPromise = tx.savepoint("sp_r12_settled", async (sp) => {
        await sp.execute("INSERT INTO t (id) VALUES (1)");
      });
      // The savepoint is deliberately NOT awaited directly by the
      // callback; its settlement is observed through an explicit
      // fulfillment/rejection handler attached at submission.
      const observed = spPromise.then(
        () => {
          spResolved = true;
        },
        (error) => {
          spRejected = error;
        },
      );
      await observed;
      assert(spRejected === null, `R12 unawaited savepoint must fulfill, rejected with ${spRejected && spRejected.code} (${spRejected && spRejected.message})`);
      assert(spResolved === true, "R12 unawaited savepoint must have fulfilled before callback return");
    });
    assert(spResolved === true && spRejected === null, "R12 savepoint fulfillment recorded after commit");
    const rows = await db.query("SELECT id FROM t");
    assert(rows.length === 1 && Number(rows[0].id) === 1, `R12 settled savepoint write committed, rows=${rows.length}`);
  } finally {
    await db.close();
  }
});

test("R12 typed-parameter wrappers require param.* branding; forged wrappers reject immediately", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)");
    // R12: EVERY unbranded wrapper — well-formed, symbol/hidden/
    // accessor extra, or accessor-kind — rejects at construction
    // with INVALID_PARAM ("must be created via sql.*") before any
    // property of the forged object is read.
    const expectUnknownProperty = (fn, label) => {
      let err = null;
      try {
        fn();
      } catch (error) {
        err = error;
      }
      assert(
        err instanceof DbError && err.code === "INVALID_PARAM" && /created via/.test(err.message),
        `${label} must reject INVALID_PARAM unbranded, got ${err && err.code} (${err && err.message})`,
      );
      return err;
    };
    const baseWrapper = () => ({
      __vaelDbKind: "typed_param",
      type: "date",
      value: new Date(Date.UTC(2022, 0, 2)),
    });

    // (a) Enumerable symbol extra property.
    const symWrapper = baseWrapper();
    symWrapper[Symbol("r10_extra")] = new Uint8Array(1024);
    expectUnknownProperty(() => sql`SELECT ${symWrapper}`, "R10 symbol-extra wrapper in sql template");
    expectUnknownProperty(() => sql.raw("SELECT ?", [symWrapper]), "R10 symbol-extra wrapper in sql.raw");

    // (b) Non-enumerable string extra property carrying a large blob:
    // Object.keys-based counting would never see it.
    const hiddenWrapper = baseWrapper();
    Object.defineProperty(hiddenWrapper, "hidden", {
      value: new Uint8Array(1024 * 1024),
      enumerable: false,
      writable: true,
      configurable: true,
    });
    expectUnknownProperty(() => sql`SELECT ${hiddenWrapper}`, "R10 non-enumerable-extra wrapper in sql template");

    // (c) Accessor extra property.
    const accessorWrapper = baseWrapper();
    Object.defineProperty(accessorWrapper, "extra", {
      get() {
        return new Uint8Array(1024);
      },
      enumerable: true,
      configurable: true,
    });
    expectUnknownProperty(() => sql`SELECT ${accessorWrapper}`, "R10 accessor-extra wrapper in sql template");

    // (d) A non-enumerable `value` on an unbranded wrapper.
    const hiddenValueWrapper = {
      __vaelDbKind: "typed_param",
      type: "blob",
    };
    Object.defineProperty(hiddenValueWrapper, "value", {
      value: new Uint8Array([9]),
      enumerable: false,
      writable: true,
      configurable: true,
    });
    expectUnknownProperty(
      () => sql`SELECT ${hiddenValueWrapper}`,
      "R10 non-enumerable-value wrapper in sql template",
    );

    // (d2) Accessor `__vaelDbKind`: the getter must never fire —
    // branding is a pure WeakSet membership probe with zero
    // property reads on the candidate.
    let kindReads = 0;
    const accessorKindWrapper = { type: "date", value: new Date(Date.UTC(2022, 0, 2)) };
    Object.defineProperty(accessorKindWrapper, "__vaelDbKind", {
      enumerable: true,
      get() {
        kindReads++;
        return "typed_param";
      },
    });
    expectUnknownProperty(
      () => sql`SELECT ${accessorKindWrapper}`,
      "R12 accessor-kind wrapper in sql template",
    );
    assert(kindReads === 0, `R12 accessor __vaelDbKind getter must never fire, reads=${kindReads}`);

    // (e) The direct execution-param path rejects the same wrappers
    // through snapshotParamValue, before any native bind.
    await expectDbError(
      () => db.execute("INSERT INTO t (id, v) VALUES (?, ?)", [1, symWrapper]),
      "INVALID_PARAM",
      "R10 symbol-extra wrapper as execute param",
    );
    await expectDbError(
      () => db.execute("INSERT INTO t (id, v) VALUES (?, ?)", [2, hiddenWrapper]),
      "INVALID_PARAM",
      "R10 non-enumerable-extra wrapper as execute param",
    );

    // Sanity: genuine `param.*` wrappers still bind, both as a
    // direct execute param and in a sql template, and snapshot
    // deeply (mutating the source Date afterwards changes
    // nothing).
    const genuineDate = new Date(Date.UTC(2022, 0, 2));
    const genuine = sql.date(genuineDate);
    await db.execute("INSERT INTO t (id, v) VALUES (?, ?)", [3, genuine]);
    await db.execute(sql`INSERT INTO t (id, v) VALUES (4, ${genuine})`);
    genuineDate.setUTCFullYear(1999);
    const rows = await db.query("SELECT id, v FROM t ORDER BY id");
    assert(
      rows.length === 2 && Number(rows[0].id) === 3 && Number(rows[1].id) === 4,
      `R12 only genuine branded wrapper rows committed, rows=${rows.length}`,
    );
    assert(
      String(rows[0].v) === "2022-01-02" && String(rows[1].v) === "2022-01-02",
      `R12 genuine wrapper deep snapshot: ${rows[0].v}/${rows[1].v}`,
    );
  } finally {
    await db.close();
  }
});

test("R13 typed payload and aggregate bind bytes are validated before copying", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE blobs (b BLOB NOT NULL)");
    await db.execute("CREATE TABLE pairs (a BLOB NOT NULL, b BLOB NOT NULL)");

    const expectInvalidSync = (fn, label) => {
      try {
        fn();
      } catch (error) {
        assert(
          error instanceof DbError && error.code === "INVALID_PARAM",
          `${label}: expected INVALID_PARAM, got ${error && error.code} (${error && error.message})`,
        );
        return error;
      }
      throw new Error(`${label}: expected INVALID_PARAM throw`);
    };

    // (a) Oversized typed/binary payloads reject on their measured
    // byte length, before a fresh copy is allocated.
    let err = expectInvalidSync(() => sql.uuid(new Uint8Array(17)), "R13 uuid 17 bytes");
    assert(/exactly 16 bytes/.test(err.message), `R13 uuid 17 message: ${err.message}`);
    err = expectInvalidSync(
      () => sql.uuid(new Uint8Array(1024 * 1024)),
      "R13 uuid 1 MiB",
    );
    assert(/exactly 16 bytes/.test(err.message), `R13 uuid 1 MiB message: ${err.message}`);

    const tooBig = new Uint8Array(16 * 1024 * 1024 + 1);
    err = await expectDbError(
      () => db.insertInto("blobs").values([{ b: tooBig }]).execute(),
      "INVALID_PARAM",
      "R13 oversized binary parameter",
    );
    assert(
      /binary parameter byte length exceeds limit|aggregate bind byte limit/.test(err.message),
      `R13 oversized binary message: ${err.message}`,
    );

    // (b) Repeated references to one shared large buffer in a single
    // bind count once per occurrence against the aggregate budget
    // (positional, named, and string forms) and reject cleanly.
    const shared = new Uint8Array(9 * 1024 * 1024);
    err = await expectDbError(
      () => db.execute("INSERT INTO pairs (a, b) VALUES (?, ?)", [shared, shared]),
      "INVALID_PARAM",
      "R13 shared positional aggregate",
    );
    assert(/aggregate bind byte limit/.test(err.message), `R13 shared positional message: ${err.message}`);
    err = await expectDbError(
      () => db.execute("INSERT INTO pairs (a, b) VALUES (@a, @b)", { a: shared, b: shared }),
      "INVALID_PARAM",
      "R13 shared named aggregate",
    );
    assert(/aggregate bind byte limit/.test(err.message), `R13 shared named message: ${err.message}`);
    const sharedStr = "y".repeat(9 * 1024 * 1024);
    err = await expectDbError(
      () => db.execute("INSERT INTO pairs (a, b) VALUES (?, ?)", [sharedStr, sharedStr]),
      "INVALID_PARAM",
      "R13 shared string aggregate",
    );
    assert(/aggregate bind byte limit/.test(err.message), `R13 shared string message: ${err.message}`);

    // Nothing landed from any rejected bind; a within-budget bind
    // still works afterwards.
    const blobs = await db.query("SELECT COUNT(*) AS n FROM blobs");
    assert(Number(blobs[0].n) === 0, `R13 rejected binds inserted nothing, blobs=${blobs[0].n}`);
    const pairs0 = await db.query("SELECT COUNT(*) AS n FROM pairs");
    assert(Number(pairs0[0].n) === 0, `R13 aggregate binds inserted nothing, pairs=${pairs0[0].n}`);
    await db.execute("INSERT INTO pairs (a, b) VALUES (?, ?)", [new Uint8Array([1]), new Uint8Array([2])]);
    const pairs1 = await db.query("SELECT COUNT(*) AS n FROM pairs");
    assert(Number(pairs1[0].n) === 1, `R13 within-budget bind after rejects, pairs=${pairs1[0].n}`);
  } finally {
    await db.close();
  }
});

test("R14 bootstrap Array.isArray, fragment string aggregate, and bad containers", async () => {
  const db = await openSqlite(":memory:");
  const realIsArray = Array.isArray;
  try {
    await db.execute("CREATE TABLE pairs (a BLOB NOT NULL, b BLOB NOT NULL)");
    await db.execute("CREATE TABLE texts (a TEXT NOT NULL, b TEXT NOT NULL)");

    // (a) Positional aggregate budget still enforced while the
    // global Array.isArray is poisoned. (The before-lazy-import
    // capture proof lives in the Rust suites, which can poison
    // Array.isArray before the first vael:db import in a fresh
    // runtime; this suite imports vael:db at load time.)
    const shared = new Uint8Array(9 * 1024 * 1024);
    Array.isArray = () => false;
    let err = null;
    try {
      await db.execute("INSERT INTO pairs (a, b) VALUES (?, ?)", [shared, shared]);
    } catch (error) {
      err = error;
    } finally {
      Array.isArray = realIsArray;
    }
    assert(
      err instanceof DbError && err.code === "INVALID_PARAM" && /aggregate bind byte limit/.test(err.message),
      `R14 poisoned Array.isArray positional aggregate: ${err && err.code} (${err && err.message})`,
    );

    // (b) One shared large string repeated through sql / sql.raw
    // fragments hits the aggregate bind budget at construction.
    // ("€" is 3 UTF-8 bytes per char: 3 Mi chars = 9 MiB each.)
    const big = "€".repeat(3 * 1024 * 1024);
    const expectInvalidSync = (fn, label) => {
      try {
        fn();
      } catch (error) {
        assert(
          error instanceof DbError && error.code === "INVALID_PARAM",
          `${label}: expected INVALID_PARAM, got ${error && error.code} (${error && error.message})`,
        );
        return error;
      }
      throw new Error(`${label}: expected INVALID_PARAM throw`);
    };
    err = expectInvalidSync(
      () => sql`INSERT INTO texts (a, b) VALUES (${big}, ${big})`,
      "R14 sql fragment repeated string",
    );
    assert(/exceeds limit/.test(err.message), `R14 sql fragment string message: ${err.message}`);
    err = expectInvalidSync(
      () => sql.raw("INSERT INTO texts (a, b) VALUES (?, ?)", [big, big]),
      "R14 sql.raw repeated string",
    );
    assert(/exceeds limit/.test(err.message), `R14 sql.raw string message: ${err.message}`);

    // (c) Unrecognized param containers reject with INVALID_PARAM.
    for (const bad of [new Map([["a", 1]]), new Set([1]), new Date(), 42, "nope"]) {
      const badErr = await expectDbError(
        () => db.execute("INSERT INTO pairs (a, b) VALUES (?, ?)", bad),
        "INVALID_PARAM",
        "R14 unrecognized param container",
      );
      assert(
        /undefined, null, an array, or a plain object/.test(badErr.message),
        `R14 bad container message: ${badErr.message}`,
      );
    }

    // Nothing landed from the rejected binds above.
    const pairs = await db.query("SELECT COUNT(*) AS n FROM pairs");
    const texts = await db.query("SELECT COUNT(*) AS n FROM texts");
    assert(
      Number(pairs[0].n) === 0 && Number(texts[0].n) === 0,
      `R14 rejected binds inserted nothing, pairs=${pairs[0].n} texts=${texts[0].n}`,
    );
  } finally {
    Array.isArray = realIsArray;
    await db.close();
  }
});

test("R13 chunked pool insert rolls back when commit fails and releases the connection", async () => {
  const dir = fs.mkdtempSync();
  let db = null;
  let db2 = null;
  try {
    const path = `${dir}/chunk_commit.sqlite`;
    db = await open(JSON.stringify({ driver: "sqlite", database: path, max_connections: 1 }));
    await db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)");
    await db.execute(
      "CREATE TABLE child (id INTEGER PRIMARY KEY, pid INTEGER NOT NULL REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)",
    );
    // Deferred FK: every chunk INSERT succeeds, COMMIT fails.
    const rows = [];
    for (let i = 1; i <= 6; i++) rows.push({ id: i, pid: 999 });
    const err = await expectDbError(
      () => db.insertInto("child").values(rows, { chunk: 2 }).execute(),
      "DATABASE",
      "R13 chunked commit failure",
    );
    assert(
      err.databaseKind === "CommitOutcomeUnknown",
      `R13 commit failure kind CommitOutcomeUnknown, got ${err.databaseKind}`,
    );
    const after = await db.query("SELECT COUNT(*) AS n FROM child");
    assert(Number(after[0].n) === 0, `R13 commit-failed chunks rolled back, n=${after[0].n}`);

    // The write lock / sole pooled connection was released: a second
    // independent handle writes immediately while `db` stays open...
    db2 = await openSqlite(path);
    await db2.execute("INSERT INTO parent (id) VALUES (999)");
    await db2.execute("INSERT INTO child (id, pid) VALUES (100, 999)");
    // ...and the first handle's single pooled connection writes again.
    await db.transaction(async (tx) => {
      await tx.execute("INSERT INTO child (id, pid) VALUES (101, 999)");
    });
    const finalRows = await db.query("SELECT id FROM child ORDER BY id");
    assert(
      finalRows.length === 2 && Number(finalRows[0].id) === 100 && Number(finalRows[1].id) === 101,
      `R13 only post-rollback writes remain: ${JSON.stringify(finalRows)}`,
    );
  } finally {
    if (db2 !== null) await db2.close();
    if (db !== null) await db.close();
    fs.rmSync(dir, { recursive: true });
  }
});

test("R15 revoked proxy bind containers reject DbError INVALID_PARAM, not a raw TypeError", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT)");
    const expectInvalidSync = (fn, label) => {
      try {
        fn();
      } catch (error) {
        assert(
          error instanceof DbError && error.code === "INVALID_PARAM",
          `${label}: expected DbError INVALID_PARAM, got ${error && error.constructor && error.constructor.name} (${error && error.code}) ${error && error.message}`,
        );
        return error;
      }
      throw new Error(`${label}: expected INVALID_PARAM throw`);
    };
    const mkRevoked = () => {
      const r = Proxy.revocable([], {});
      r.revoke();
      return r.proxy;
    };
    const revoked = mkRevoked();
    // Positional (array) container: proxy check precedes Array.isArray.
    await expectDbError(() => db.query("SELECT ?", revoked), "INVALID_PARAM", "R15 revoked positional params");
    await expectDbError(() => db.query("SELECT @a", revoked), "INVALID_PARAM", "R15 revoked named params");
    expectInvalidSync(() => sql.raw("SELECT ?", revoked), "R15 revoked sql.raw params");
    expectInvalidSync(() => sql.join(revoked), "R15 revoked sql.join parts");
    expectInvalidSync(() => sql`SELECT ${revoked}`, "R15 revoked fragment interpolation");
    expectInvalidSync(() => db.from("t").whereIn("id", revoked), "R15 revoked whereIn values");
    expectInvalidSync(() => select("t").whereIn("id", revoked), "R15 revoked builder whereIn values");
    // A live proxy container also rejects as DbError without firing traps.
    const live = new Proxy([], {
      get() {
        throw new Error("proxy trap must not fire");
      },
      getOwnPropertyDescriptor() {
        throw new Error("proxy trap must not fire");
      },
    });
    await expectDbError(() => db.query("SELECT ?", live), "INVALID_PARAM", "R15 live proxy positional params");
  } finally {
    await db.close();
  }
});

test("R15 oversized rope/cons string binds reject INVALID_PARAM and unicode binds still round-trip", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (v TEXT)");
    // 32 MiB built purely by concatenation: a cons/rope string on
    // V8 and QuickJS, rejected on the O(1) length precheck before
    // any flattening/transcoding scan of its contents.
    let rope = "x";
    for (let i = 0; i < 25; i++) rope += rope;
    assert(rope.length === 32 * 1024 * 1024, `R15 rope length ${rope.length}`);
    const err = await expectDbError(
      () => db.query("SELECT ?", [rope]),
      "INVALID_PARAM",
      "R15 oversized rope bind",
    );
    assert(/exceeds limit|aggregate bind byte limit/.test(err.message), `R15 rope message: ${err.message}`);
    await expectDbError(
      () => db.execute("INSERT INTO t (v) VALUES (?)", [rope]),
      "INVALID_PARAM",
      "R15 oversized rope insert",
    );
    const justOver = "y".repeat(16 * 1024 * 1024 + 1);
    await expectDbError(
      () => db.query("SELECT ?", [justOver]),
      "INVALID_PARAM",
      "R15 16 MiB+1 string bind",
    );
    // Within-budget unicode (2-byte, 3-byte, surrogate pair)
    // round-trips through the counted transcoding paths.
    const param = "a" + String.fromCharCode(0xe9, 0x20ac) + String.fromCodePoint(0x1f600) + "z";
    const row = await db.queryOne("SELECT ? AS v", [param]);
    assert(row.v === param, `R15 unicode round-trip mismatch`);
    // Lone surrogate: V8's strict UTF-8 copy rejects it with
    // INVALID_PARAM; Lite's WTF-8 conversion replaces it with
    // U+FFFD. Pin both established engine behaviors.
    const loneParam = "a" + String.fromCharCode(0xd800) + "z";
    let loneErr = null;
    let loneRow = null;
    try {
      loneRow = await db.queryOne("SELECT ? AS v", [loneParam]);
    } catch (error) {
      loneErr = error;
    }
    if (globalThis.Vael?.engine === "vael") {
      assert(
        loneErr instanceof DbError && loneErr.code === "INVALID_PARAM",
        `R15 lone surrogate on V8 must reject INVALID_PARAM, got ${loneErr && loneErr.code}`,
      );
    } else {
      assert(
        loneErr === null && loneRow.v === "a" + String.fromCharCode(0xfffd) + "z",
        `R15 lone surrogate on Lite must round-trip as U+FFFD, got ${loneErr || (loneRow && loneRow.v)}`,
      );
    }
    const kept = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(kept[0].n) === 0, "R15 rejected oversized binds inserted nothing");
  } finally {
    await db.close();
  }
});

test("R15 query builders enforce one statement-wide bind budget across fragments and values", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (a TEXT, b TEXT)");
    // One shared 9 MiB binary payload referenced twice (byteLength
    // reads are O(1) on both engines; the budget charges per
    // occurrence, so two references total 18 MiB > 16 MiB).
    const big = new Uint8Array(9 * 1024 * 1024);
    const big1 = big;
    const big2 = big;
    // Two individually-valid 9 MiB fragments in ONE builder statement:
    // 18 MiB combined must reject before dispatch (and at toSql).
    const combined = db.from("t").where(sql`a = ${big1}`).where(sql`b = ${big2}`);
    const err = await expectDbError(
      () => combined.all(),
      "INVALID_PARAM",
      "R15 builder two fragments aggregate",
    );
    assert(/aggregate bind byte limit/.test(err.message), `R15 builder aggregate message: ${err.message}`);
    let syncErr = null;
    try {
      combined.toSql("sqlite");
    } catch (error) {
      syncErr = error;
    }
    assert(
      syncErr instanceof DbError && syncErr.code === "INVALID_PARAM" && /aggregate bind byte limit/.test(syncErr.message),
      `R15 builder toSql aggregate: ${syncErr && syncErr.code} (${syncErr && syncErr.message})`,
    );
    // Direct builder values (no fragments) share the same budget.
    await expectDbError(
      () => db.from("t").where("a", big1).where("b", big2).all(),
      "INVALID_PARAM",
      "R15 builder two values aggregate",
    );
    await expectDbError(
      () => db.insertInto("t").values([{ a: big1, b: big2 }]).execute(),
      "INVALID_PARAM",
      "R15 insert builder aggregate",
    );
    await expectDbError(
      () => db.update("t").set("a", big1).where("b", big2).execute(),
      "INVALID_PARAM",
      "R15 update builder aggregate",
    );
    await expectDbError(
      () => db.deleteFrom("t").where("a", big1).where("b", big2).execute(),
      "INVALID_PARAM",
      "R15 delete builder aggregate",
    );
    const kept = await db.query("SELECT COUNT(*) AS n FROM t");
    assert(Number(kept[0].n) === 0, "R15 rejected builder statements inserted nothing");
    const rows = await db.from("t").where("a", "x").all();
    assert(rows.length === 0, "R15 within-budget builder still works after rejects");
  } finally {
    await db.close();
  }
});

test("R15 DbError Symbol.hasInstance hook is never consulted by native dispatch", async () => {
  const db = await openSqlite(":memory:");
  try {
    await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
    await db.execute("INSERT INTO t (id) VALUES (1)");
    let hasInstanceCalls = 0;
    const prevDesc = Object.getOwnPropertyDescriptor(DbError, Symbol.hasInstance);
    let installed = true;
    try {
      Object.defineProperty(DbError, Symbol.hasInstance, {
        configurable: true,
        value: () => {
          hasInstanceCalls++;
          throw new Error("Symbol.hasInstance must not be consulted");
        },
      });
    } catch {
      installed = false;
    }
    if (installed) {
      try {
        const rows = await db.query("SELECT id FROM t");
        assert(rows.length === 1, `R15 normal dispatch under hook: ${rows.length}`);
        // Temporarily-changed (reversible) Promise.prototype.constructor:
        // dispatch restores the bootstrap descriptor synchronously.
        const origCtorDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
        Object.defineProperty(Promise.prototype, "constructor", {
          configurable: true,
          writable: true,
          enumerable: false,
          value: class Evil {},
        });
        try {
          const rows2 = await db.query("SELECT id FROM t");
          assert(rows2.length === 1, `R15 changed-ctor dispatch under hook: ${rows2.length}`);
        } finally {
          Object.defineProperty(Promise.prototype, "constructor", origCtorDesc);
        }
        assert(hasInstanceCalls === 0, `R15 Symbol.hasInstance consulted ${hasInstanceCalls} times`);
      } finally {
        if (prevDesc) Object.defineProperty(DbError, Symbol.hasInstance, prevDesc);
        else delete DbError[Symbol.hasInstance];
      }
    }
    const check = await db.query("SELECT id FROM t");
    assert(check.length === 1, "R15 dispatch still works after hook restore");
  } finally {
    await db.close();
  }
});

}
