// Track 6: driver-specific `options` + vanilla-JS custom DB providers
// for vael:db and vael:db/migrate. Runs on V8 (`vjs`) and DB-enabled
// Lite (`vjs-lite --features vael-db`) against in-memory SQLite mocks
// shaped like Cloudflare D1 (HTTP-style query/execute + transaction
// callback) and Turso/libSQL (begin/commit/rollback).
import { test } from "vael:test";
import * as fs from "vael:fs";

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
  defineDbProvider,
  listDbProviders,
  open,
  openSqlite,
  registerDbProvider,
  sql,
  unregisterDbProvider,
} = dbMod ?? {};
const { down, flatten, plan, reconcile, status, up, verify } = migrateMod ?? {};

function assert(cond, message) {
  if (!cond) throw new Error(message);
}

async function expectDbError(fn, code, label) {
  try {
    await fn();
  } catch (error) {
    assert(error instanceof DbError, `${label}: expected DbError, got ${error}`);
    assert(
      error.code === code,
      `${label}: expected code ${code}, got ${error.code} (${error.message})`,
    );
    return error;
  }
  throw new Error(`${label}: expected ${code} rejection`);
}

function expectThrow(fn, code, label) {
  try {
    fn();
  } catch (error) {
    assert(error instanceof DbError, `${label}: expected DbError, got ${error}`);
    assert(
      error.code === code,
      `${label}: expected code ${code}, got ${error.code} (${error.message})`,
    );
    return error;
  }
  throw new Error(`${label}: expected ${code} throw`);
}

if (globalThis.Vael?.engine === "vael" && !hasDb) {
  test("custom providers suite: vael:db must be available on V8", () => {
    assert(hasDb === true, "vael:db must be present on V8");
  });
} else if (!hasDb) {
  test("vael:db capability check on Lite without vael-db", async () => {
    assert(globalThis.Vael?.engine === "vael-lite", `expected vael-lite engine, got ${globalThis.Vael?.engine}`);
    assert(hasDb === false && hasMigrate === false, "vael:db and vael:db/migrate must both be absent");
  });
}

// ---------------------------------------------------------------------
// Mock providers

function txConn(tx) {
  return {
    query: (sqlText, params, opts) => tx.query(sqlText, params ?? [], opts),
    execute: (sqlText, params, opts) => tx.execute(sqlText, params ?? [], opts),
    savepoint: (name, fn) =>
      tx.savepoint(name, (sp) => fn(txConn(sp))),
  };
}

// Cloudflare D1 HTTP-style mock: JSON-ish query/execute over a native
// SQLite handle, transaction(fn) delegation, no begin().
function makeD1Provider(inner, seenConfigs) {
  return defineDbProvider({
    name: "cloudflare-d1",
    dialect: "sqlite",
    open: async (config) => {
      if (seenConfigs) seenConfigs.push(config);
      return {
        query: (sqlText, params, opts) => inner.query(sqlText, params ?? [], opts),
        execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
        transaction: (fn) => inner.transaction((tx) => fn(txConn(tx))),
        close: async () => {},
      };
    },
  });
}

// Turso/libSQL-style mock: begin()/commit()/rollback() with one-shot
// savepoint primitives, bridged over a deferred native transaction.
function makeTursoSpec(inner) {
  return {
    name: "turso",
    dialect: "sqlite",
    open: async () => ({
      query: (sqlText, params, opts) => inner.query(sqlText, params ?? [], opts),
      execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
      begin: async () => {
        let resolveStarted;
        let finishTx;
        let failTx;
        const started = new Promise((res) => {
          resolveStarted = res;
        });
        const gate = new Promise((res, rej) => {
          finishTx = res;
          failTx = rej;
        });
        const savepoints = new Map();
        const running = inner.transaction(async (tx) => {
          // While a savepoint is entered, operations must go through
          // the savepoint handle (the parent tx scope slot is held by
          // the savepoint body), so the mock delegates to the active
          // handle and restores the parent on release/rollback.
          let activeTx = tx;
          resolveStarted({
            query: (sqlText, params, opts) => activeTx.query(sqlText, params ?? [], opts),
            execute: (sqlText, params, opts) => activeTx.execute(sqlText, params ?? [], opts),
            savepoint: async (name) => {
              let releaseGate;
              let rejectGate;
              const spGate = new Promise((res, rej) => {
                releaseGate = res;
                rejectGate = rej;
              });
              let entered;
              const enteredP = new Promise((res) => {
                entered = res;
              });
              const prevTx = activeTx;
              const spRunning = prevTx.savepoint(name, async (sp) => {
                activeTx = sp;
                entered(sp);
                await spGate;
              });
              spRunning.catch(() => {});
              await enteredP;
              savepoints.set(name, { releaseGate, rejectGate, running: spRunning, prevTx });
            },
            releaseSavepoint: async (name) => {
              const state = savepoints.get(name);
              if (!state) return;
              savepoints.delete(name);
              activeTx = state.prevTx;
              state.releaseGate();
              await state.running;
            },
            rollbackToSavepoint: async (name) => {
              const state = savepoints.get(name);
              if (!state) return;
              savepoints.delete(name);
              state.rejectGate(new Error("rollback to savepoint"));
              await state.running.catch(() => {});
              activeTx = state.prevTx;
            },
            commit: async () => finishTx(),
            rollback: async () => failTx(new Error("rollback")),
          });
          await gate;
        });
        running.catch(() => {});
        const conn = await started;
        const origCommit = conn.commit;
        const origRollback = conn.rollback;
        conn.commit = async () => {
          await origCommit();
          await running;
        };
        conn.rollback = async () => {
          try {
            await origRollback();
          } catch {}
          await running.catch(() => {});
        };
        return conn;
      },
      close: async () => {},
    }),
  };
}

async function freshD1() {
  const inner = await openSqlite(":memory:");
  const provider = makeD1Provider(inner);
  const db = await open({
    provider,
    options: { accountId: "acc", databaseId: "db1", apiToken: "tok" },
  });
  return { inner, provider, db };
}

if (dbAvailable) {
  test("sqlite options apply pragmas and validate strictly without echoing secrets", async () => {
    const db = await open({
      driver: "sqlite",
      database: ":memory:",
      options: {
        journalMode: "MEMORY",
        foreignKeys: true,
        synchronous: "NORMAL",
        busyTimeoutMs: 1234,
        cacheSize: -2000,
      },
    });
    try {
      const fk = await db.queryOne("PRAGMA foreign_keys");
      assert(Number(fk.foreign_keys) === 1, `foreign_keys expected 1, got ${fk.foreign_keys}`);
      const sync = await db.queryOne("PRAGMA synchronous");
      assert(Number(sync.synchronous) === 1, `synchronous NORMAL expected 1, got ${sync.synchronous}`);
      const cache = await db.queryOne("PRAGMA cache_size");
      assert(Number(cache.cache_size) === -2000, `cache_size expected -2000, got ${cache.cache_size}`);
      const busy = await db.queryOne("PRAGMA busy_timeout");
      const busyValue = busy.busy_timeout ?? busy.timeout;
      assert(Number(busyValue) === 1234, `busy_timeout expected 1234, got ${busyValue}`);
    } finally {
      await db.close();
    }

    const badOptions = [
      [],
      "SECRET-LEAK-CHECK",
      { journalMode: "WAL; DROP TABLE t" },
      { journalMode: "wal" },
      { synchronous: "SOMETIMES-SECRET" },
      { foreignKeys: "yes" },
      { busyTimeoutMs: 0 },
      { cacheSize: 0 },
      { unknownKey: 1 },
    ];
    for (const options of badOptions) {
      const err = await expectDbError(
        () => open({ driver: "sqlite", database: ":memory:", options }),
        "CONFIG",
        `invalid sqlite options ${JSON.stringify(options)}`,
      );
      assert(
        !String(err.message).includes("SECRET-LEAK-CHECK") &&
          !String(err.message).includes("SOMETIMES-SECRET"),
        `error must not echo option values: ${err.message}`,
      );
    }
    await expectDbError(
      () =>
        open({
          driver: "sqlite",
          database: ":memory:",
          options: new Proxy({}, {}),
        }),
      "CONFIG",
      "proxy sqlite options",
    );
    const many = {};
    for (let i = 0; i < 65; i++) many[`k${i}`] = i;
    await expectDbError(
      () => open({ driver: "sqlite", database: ":memory:", options: many }),
      "CONFIG",
      "oversized sqlite options",
    );
    // Invalid journal mode containing a secret must not echo it.
    const secretErr = await expectDbError(
      () =>
        open({
          driver: "sqlite",
          database: ":memory:",
          options: { journalMode: "SECRET-TOKEN-VALUE" },
        }),
      "CONFIG",
      "secret journalMode",
    );
    assert(!String(secretErr.message).includes("SECRET-TOKEN-VALUE"), "secret echoed in error");
    assert(!String(secretErr).includes("SECRET-TOKEN-VALUE"), "secret echoed in error string");
  });

  test("sqlite options journalMode WAL persists on a file database", async () => {
    const dir = fs.mkdtempSync();
    const path = `${dir}/options.db`;
    try {
      const db = await open({
        driver: "sqlite",
        database: path,
        max_connections: 1,
        options: { journalMode: "WAL", synchronous: "NORMAL" },
      });
      try {
        const mode = await db.queryOne("PRAGMA journal_mode");
        assert(
          String(mode.journal_mode).toLowerCase() === "wal",
          `journal_mode expected wal, got ${mode.journal_mode}`,
        );
      } finally {
        await db.close();
      }
    } finally {
      fs.rmSync(dir, { recursive: true });
    }
  });

  test("network options wire only genuinely supported keys and fail closed otherwise", async () => {
    await expectDbError(
      () =>
        open({
          driver: "postgres",
          host: "127.0.0.1",
          port: 1,
          database: "app",
          user: "app",
          options: { connectTimeoutMs: 0 },
        }),
      "CONFIG",
      "invalid connectTimeoutMs",
    );
    await expectDbError(
      () =>
        open({
          driver: "postgres",
          host: "127.0.0.1",
          port: 1,
          database: "app",
          user: "app",
          options: { trustServerCertificate: "yes" },
        }),
      "CONFIG",
      "invalid trustServerCertificate",
    );
    // Unwired keys fail closed on built-in drivers (never silently
    // accepted and discarded like the old preserve-unknown behavior).
    for (const [driver, options, label] of [
      ["postgres", { customDriverFlag: { nested: true } }, "unknown key"],
      ["postgres", { charset: "UTF8" }, "charset unwired"],
      ["mysql", { charset: "utf8mb4" }, "mysql charset unwired"],
      ["mysql", { applicationName: "vael" }, "mysql applicationName unwired"],
      ["mariadb", { searchPath: "app" }, "mariadb searchPath unwired"],
      ["mssql", { statementTimeoutMs: 5000 }, "mssql statementTimeoutMs unwired"],
      ["postgres", { searchPath: "app; DROP TABLE t" }, "searchPath injection"],
      ["postgres", { searchPath: "app, 1bad" }, "searchPath bad identifier"],
      ["postgres", { applicationName: "vael\u0001app" }, "applicationName control char"],
      ["postgres", { applicationName: "" }, "applicationName empty"],
    ]) {
      await expectDbError(
        () =>
          open({
            driver,
            host: "127.0.0.1",
            port: 1,
            database: "app",
            user: "app",
            options,
          }),
        "CONFIG",
        `unwired network option: ${label}`,
      );
    }
    // Genuinely wired PostgreSQL options must not reject as CONFIG;
    // the outcome is driver-availability or a connection failure
    // depending on build features.
    try {
      const db = await open({
        driver: "postgres",
        host: "127.0.0.1",
        port: 1,
        database: "app",
        user: "app",
        options: {
          applicationName: "vael-test",
          connectTimeoutMs: 250,
          statementTimeoutMs: 5000,
          trustServerCertificate: true,
          searchPath: "app, public",
        },
      });
      await db.close();
    } catch (error) {
      assert(error instanceof DbError, `expected DbError, got ${error}`);
      assert(error.code !== "CONFIG", `valid network options rejected as CONFIG: ${error.message}`);
    }
  });

  test("defineDbProvider validates spec, slug, dialect, and built-in collisions", () => {
    for (const name of ["sqlite", "postgres", "mysql", "mariadb", "mssql", "postgresql", "pg", "sqlserver", "sqlite3"]) {
      expectThrow(
        () => defineDbProvider({ name, open: async () => ({}) }),
        "CONFIG",
        `built-in collision ${name}`,
      );
    }
    expectThrow(() => defineDbProvider({ name: "SQLite", open: async () => ({}) }), "CONFIG", "uppercase name");
    expectThrow(() => defineDbProvider({ name: "1abc", open: async () => ({}) }), "CONFIG", "leading digit");
    expectThrow(() => defineDbProvider({ name: "", open: async () => ({}) }), "CONFIG", "empty name");
    expectThrow(
      () => defineDbProvider({ name: "ok-name", dialect: "oracle", open: async () => ({}) }),
      "CONFIG",
      "bad dialect",
    );
    expectThrow(() => defineDbProvider({ name: "ok-name" }), "CONFIG", "missing open");
    expectThrow(
      () => defineDbProvider({ name: "ok-name", open: async () => ({}), extra: 1 }),
      "CONFIG",
      "unknown spec key",
    );
    expectThrow(() => defineDbProvider(new Proxy({}, {})), "CONFIG", "proxy spec");
    expectThrow(() => defineDbProvider(null), "CONFIG", "null spec");
    const provider = defineDbProvider({ name: "ok-name", open: async () => ({}) });
    assert(Object.isFrozen(provider), "provider must be frozen");
    assert(provider.name === "ok-name" && provider.dialect === "sqlite", "provider defaults");
  });

  test("register/unregister/list providers with duplicate, replace, and 64 cap", async () => {
    const make = (name) => defineDbProvider({ name, open: async () => ({}) });
    const p = make("reg-test");
    registerDbProvider(p);
    try {
      assert(listDbProviders().includes("reg-test"), "list includes reg-test");
      assert(Object.isFrozen(listDbProviders()), "list snapshot frozen");
      expectThrow(() => registerDbProvider(p), "CONFIG", "duplicate registration");
      const replacement = make("reg-test");
      registerDbProvider(replacement, { replace: true });
      assert(unregisterDbProvider("reg-test") === true, "unregister returns true");
      assert(unregisterDbProvider("reg-test") === false, "second unregister false");
      assert(!listDbProviders().includes("reg-test"), "list no longer includes reg-test");

      const added = [];
      while (listDbProviders().length < 64) {
        const name = `cap-${added.length}`;
        registerDbProvider(make(name));
        added.push(name);
      }
      assert(listDbProviders().length === 64, "registry at cap");
      expectThrow(() => registerDbProvider(make("cap-overflow")), "CONFIG", "65th provider");
      for (const name of added) unregisterDbProvider(name);
      assert(!listDbProviders().includes("cap-0"), "cap providers cleaned up");
    } finally {
      unregisterDbProvider("reg-test");
    }
  });

  test("custom provider by registered name: builders, sql, run guards, bounds, dispose", async () => {
    const inner = await openSqlite(":memory:");
    const seen = [];
    const provider = makeD1Provider(inner, seen);
    registerDbProvider(provider);
    const callerOptions = { accountId: "acc-1", databaseId: "db-1", apiToken: "tok-1" };
    let db;
    try {
      db = await open({ driver: "cloudflare-d1", options: callerOptions });
      assert(db.dialect === "sqlite", `dialect sqlite, got ${db.dialect}`);
      assert(seen.length === 1, "provider open called once");
      assert(seen[0].options.accountId === "acc-1", "provider received options");
      assert(seen[0].options !== callerOptions, "provider options is a clone");

      await db.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, active INTEGER NOT NULL DEFAULT 1)");
      const ins = await db.insertInto("users").values({ name: "Ada" }).execute();
      assert(ins.rowsAffected === 1, `insert rowsAffected ${ins.rowsAffected}`);
      await db.insertInto("users").values([{ name: "Grace" }, { name: "Linus" }]).execute();

      const all = await db.from("users").select("id", "name").orderBy("id").all();
      assert(all.length === 3 && all[0].name === "Ada" && all[2].name === "Linus", `from/all ${JSON.stringify(all)}`);

      const viaTag = await db.sql`SELECT id, name FROM users WHERE id = ${2}`.first();
      assert(viaTag.name === "Grace", `db.sql first ${JSON.stringify(viaTag)}`);

      const frag = sql`SELECT id FROM users WHERE name = ${"Ada"}`;
      assert(frag.toSql("postgres").sql.includes("$1"), `standalone sql postgres placeholder ${frag.toSql("postgres").sql}`);
      const viaFrag = await db.query(frag);
      assert(viaFrag.length === 1 && viaFrag[0].id === 1, `db.query(fragment) ${JSON.stringify(viaFrag)}`);

      const one = await db.queryOne("SELECT name FROM users WHERE id = ?", [1]);
      assert(one.name === "Ada", "queryOne raw");
      assert((await db.queryOne("SELECT name FROM users WHERE id = ?", [999])) === null, "queryOne null");

      const upd = await db.update("users").set("active", 0).where("id", 3).execute();
      assert(upd.rowsAffected === 1, "update rowsAffected");
      const del = await db.deleteFrom("users").where("id", 3).execute();
      assert(del.rowsAffected === 1, "delete rowsAffected");

      const first = await db.from("users").orderBy("id").first();
      assert(first.id === 1, "builder first");
      const only = await db.from("users").where("id", 1).one();
      assert(only.name === "Ada", "builder one");
      const cnt = await db.from("users").count();
      assert(Number(cnt) === 2, `count ${cnt}`);
      assert((await db.from("users").where("id", 2).exists()) === true, "exists true");
      assert((await db.from("users").where("id", 999).exists()) === false, "exists false");

      let streamed = 0;
      for await (const row of db.from("users").orderBy("id").stream({ batch: 1 })) {
        streamed++;
        assert(typeof row.id === "number", "stream row");
      }
      assert(streamed === 2, `stream count ${streamed}`);

      const { select } = dbMod;
      const runStandalone = await db.run(select("users").select("id").where("id", 1));
      assert(runStandalone.length === 1 && runStandalone[0].id === 1, "run(select builder)");
      const runFragErr = await expectDbError(
        () => db.run(sql`DELETE FROM users WHERE id = ${1}`),
        "INVALID_PARAM",
        "run() mutation fragment guard",
      );
      assert(runFragErr instanceof DbError, "run guard DbError");

      const overflow = await expectDbError(
        () => db.query("SELECT id FROM users", undefined, { maxRows: 1 }),
        "DATABASE",
        "maxRows overflow",
      );
      assert(overflow.databaseKind === "Overflow", `overflow kind ${overflow.databaseKind}`);
      assert(overflow.reason === "RowLimitExceeded", `overflow reason ${overflow.reason}`);
      const byteOverflow = await expectDbError(
        () => db.query("SELECT id, name FROM users", undefined, { maxBytes: 4 }),
        "DATABASE",
        "maxBytes overflow",
      );
      assert(byteOverflow.reason === "RowLimitExceeded", "maxBytes reason");

      assert(typeof db[Symbol.asyncDispose] === "function", "asyncDispose present");
      const disposedDb = db;
      await disposedDb[Symbol.asyncDispose]();
      await expectDbError(() => disposedDb.query("SELECT 1"), "CLOSED", "disposed handle");
      db = null;
    } finally {
      unregisterDbProvider("cloudflare-d1");
      await inner.close();
    }
  });

  test("custom provider closed handle rejects and close is idempotent", async () => {
    const { inner, db } = await freshD1();
    try {
      await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
      await db.close();
      await db.close();
      await expectDbError(() => db.query("SELECT 1"), "CLOSED", "query after close");
      await expectDbError(() => db.from("t").all(), "CLOSED", "builder after close");
      await expectDbError(
        () => db.transaction(async () => {}),
        "CLOSED",
        "transaction after close",
      );
    } finally {
      await inner.close();
    }
  });

  test("custom provider transactions: commit, rollback, nested savepoint, unsupported", async () => {
    const { inner, db } = await freshD1();
    try {
      await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)");
      await db.transaction(async (tx) => {
        await tx.insertInto("t").values({ v: "outer" }).execute();
        await tx.savepoint("inner_sp", async (sp) => {
          await sp.insertInto("t").values({ v: "inner" }).execute();
        });
        // A failing savepoint rolls back only its own work; the
        // enclosing transaction stays usable and can still commit.
        let spErr = null;
        try {
          await tx.savepoint("bad_sp", async (sp) => {
            await sp.insertInto("t").values({ v: "rolled-back" }).execute();
            throw new Error("sp boom");
          });
        } catch (e) {
          spErr = e;
        }
        assert(spErr !== null && String(spErr.message).includes("sp boom"), `sentinel preserved: ${spErr}`);
        await tx.insertInto("t").values({ v: "after-sp" }).execute();
        let nestedErr = null;
        try {
          await tx.transaction(async () => {});
        } catch (e) {
          nestedErr = e;
        }
        assert(nestedErr instanceof DbError && nestedErr.code === "SQL", `nested tx SQL: ${nestedErr}`);
      });
      const after = (await db.from("t").orderBy("id").all()).map((r) => r.v);
      assert(after.includes("outer") && after.includes("inner") && after.includes("after-sp"), `commit values ${after}`);
      assert(!after.includes("rolled-back"), "savepoint rollback discarded inner row");

      let rollbackErr = null;
      try {
        await db.transaction(async (tx) => {
          await tx.insertInto("t").values({ v: "never" }).execute();
          throw new Error("rollback please");
        });
      } catch (e) {
        rollbackErr = e;
      }
      assert(rollbackErr !== null && String(rollbackErr.message).includes("rollback please"), "rollback error propagates");
      const finalValues = (await db.from("t").orderBy("id").all()).map((r) => r.v);
      assert(!finalValues.includes("never"), "rolled back row absent");
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("custom provider without transaction support rejects cleanly as Unsupported", async () => {
    const inner = await openSqlite(":memory:");
    try {
      const provider = defineDbProvider({
        name: "no-tx-provider",
        open: async () => ({
          query: (s, p) => inner.query(s, p ?? []),
          execute: (s, p) => inner.execute(s, p ?? []),
        }),
      });
      const db = await open({ provider, options: {} });
      try {
        await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
        const err = await expectDbError(
          () => db.transaction(async () => {}),
          "DATABASE",
          "unsupported transaction",
        );
        assert(err.databaseKind === "Unsupported", `databaseKind Unsupported, got ${err.databaseKind}`);
      } finally {
        await db.close();
      }
    } finally {
      await inner.close();
    }
  });

  test("begin-style custom provider (turso shape) works inline with savepoints", async () => {
    const inner = await openSqlite(":memory:");
    try {
      const db = await open({ provider: makeTursoSpec(inner), options: { url: "libsql://example" } });
      try {
        assert(db.dialect === "sqlite", "turso dialect");
        await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, v TEXT NOT NULL)");
        await db.insertInto("items").values({ v: "a" }).execute();
        await db.transaction(async (tx) => {
          await tx.insertInto("items").values({ v: "b" }).execute();
          await tx.savepoint("sp1", async (sp) => {
            await sp.insertInto("items").values({ v: "c" }).execute();
          });
          let spErr = null;
          try {
            await tx.savepoint("sp2", async (sp) => {
              await sp.insertInto("items").values({ v: "d" }).execute();
              throw new Error("sp2 fail");
            });
          } catch (e) {
            spErr = e;
          }
          assert(spErr !== null, "sp2 error surfaces");
        });
        const values = (await db.from("items").orderBy("id").all()).map((r) => r.v);
        assert(values.join(",") === "a,b,c", `begin tx values ${values}`);

        let rb = null;
        try {
          await db.transaction(async (tx) => {
            await tx.insertInto("items").values({ v: "e" }).execute();
            throw new Error("begin rollback");
          });
        } catch (e) {
          rb = e;
        }
        assert(rb !== null, "begin rollback error");
        const after = (await db.from("items").orderBy("id").all()).map((r) => r.v);
        assert(!after.includes("e"), "begin rollback discarded");
      } finally {
        await db.close();
      }
    } finally {
      await inner.close();
    }
  });

  test("custom provider errors are sanitized and DbErrors propagate; proxy rows cannot pollute", async () => {
    const inner = await openSqlite(":memory:");
    try {
      await inner.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
      const evil = defineDbProvider({
        name: "evil-provider",
        open: async () => ({
          query: async (sqlText, params, opts) => {
            if (sqlText.includes("DBOOM")) {
              throw new DbError("DATABASE", "provider constraint failed", "Constraint");
            }
            if (sqlText.includes("BOOM")) throw new Error("leak SECRET-XYZ");
            if (sqlText.includes("POLLUTE")) {
              return [JSON.parse('{"__proto__":{"polluted":"yes"},"id":7}')];
            }
            if (sqlText.includes("PROXYROW")) {
              return [new Proxy({ id: 1 }, {})];
            }
            return inner.query(sqlText, params ?? [], opts);
          },
          execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
        }),
      });
      const db = await open({ provider: evil, options: {} });
      try {
        const generic = await expectDbError(() => db.query("SELECT BOOM"), "DATABASE", "generic provider error");
        assert(!String(generic.message).includes("SECRET-XYZ"), "generic error sanitized");
        const typed = await expectDbError(() => db.query("SELECT DBOOM"), "DATABASE", "DbError propagation");
        assert(typed.databaseKind === "Constraint", `kind preserved ${typed.databaseKind}`);
        assert(typed.message === "provider constraint failed", "message preserved");
        const rows = await db.query("SELECT POLLUTE");
        assert(rows[0].id === 7, "polluted row id");
        assert(Object.prototype.polluted === undefined, "Object.prototype not polluted");
        assert({}.polluted === undefined, "fresh objects not polluted");
        await expectDbError(() => db.query("SELECT PROXYROW"), "DATABASE", "proxy row rejected");
      } finally {
        await db.close();
      }
      // Proxy connection and invalid connections rejected at open.
      const proxyProvider = defineDbProvider({
        name: "proxy-conn",
        open: async () => new Proxy({}, {}),
      });
      await expectDbError(() => open({ provider: proxyProvider, options: {} }), "CONFIG", "proxy connection");
      const bareProvider = defineDbProvider({
        name: "bare-conn",
        open: async () => ({ query: async () => [] }),
      });
      await expectDbError(() => open({ provider: bareProvider, options: {} }), "CONFIG", "missing execute");
      await expectDbError(
        () => open({ driver: "no-such-provider", options: {} }),
        "CONFIG",
        "unregistered driver name",
      );
      await expectDbError(
        () => open({ provider: evil, options: new Proxy({}, {}) }),
        "CONFIG",
        "proxy custom options",
      );
    } finally {
      await inner.close();
    }
  });

  test("vael:db/migrate end-to-end against a custom provider handle and config", async () => {
    const { inner, db } = await freshD1();
    try {
      const migrations = [
        {
          version: 1,
          name: "create_users",
          upSql: "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
          downSql: "DROP TABLE users;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
        {
          version: 2,
          name: "seed_users",
          upSql:
            "INSERT INTO users (id, name) VALUES (1, 'Ada'); INSERT INTO users (id, name) VALUES (2, 'Grace');",
          downSql: "DELETE FROM users;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];

      const before = await status(db, migrations);
      assert(before.initialized === false && before.pending.length === 2, `status before ${JSON.stringify(before)}`);
      assert(Object.isFrozen(before), "status frozen");
      const planned = await plan(db, migrations);
      assert(planned.direction === "up" && planned.steps.length === 2, `plan ${JSON.stringify(planned)}`);
      const applied = await up(db, migrations);
      assert(applied.currentVersion === 2 && applied.appliedCount === 2, `up ${JSON.stringify(applied)}`);
      const rows = await db.from("users").orderBy("id").all();
      assert(rows.length === 2 && rows[1].name === "Grace", `seeded rows ${JSON.stringify(rows)}`);

      const after = await status(db, migrations);
      assert(after.initialized === true && after.healthy === true && after.pending.length === 0, "status after");
      const verified = await verify(migrations, db);
      assert(verified.valid === true && verified.appliedCount === 2 && verified.pendingCount === 0, `verify ${JSON.stringify(verified)}`);

      // Drift: same version, different SQL (checksum recomputed by prepare).
      const drifted = migrations.map((m) => ({ ...m }));
      drifted[0] = { ...drifted[0], upSql: "CREATE TABLE users (id INTEGER PRIMARY KEY, title TEXT NOT NULL);" };
      const driftStatus = await status(db, drifted);
      assert(driftStatus.healthy === false && driftStatus.drift !== null, `drift status ${JSON.stringify(driftStatus)}`);
      assert(driftStatus.drift.kind === "modified", `drift kind ${driftStatus.drift.kind}`);
      await expectDbError(() => up(db, drifted), "MIGRATION_DRIFT", "drift up");
      await expectDbError(() => verify(drifted, db), "MIGRATION_DRIFT", "drift verify");

      const downOne = await down(db, migrations);
      assert(downOne.applied.length === 1 && downOne.currentVersion === 1 && downOne.appliedCount === 1, `down ${JSON.stringify(downOne)}`);
      assert((await db.from("users").all()).length === 0, "down removed seed rows");

      await expectDbError(
        () => reconcile(db, { migrations, outcome: "applied" }),
        "MIGRATION_NOT_DIRTY",
        "reconcile without a dirty marker",
      );

      // Missing down SQL.
      const noDown = [
        {
          version: 3,
          name: "no_down",
          upSql: "CREATE TABLE extra (id INTEGER PRIMARY KEY);",
          downSql: null,
          checksum: "",
          hasDown: false,
          baseline: false,
        },
      ];
      const withExtra = [...migrations.slice(0, 1), ...noDown];
      await up(db, withExtra);
      await expectDbError(() => down(db, withExtra), "MIGRATION_MISSING_DOWN", "missing down");
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("vael:db/migrate accepts a custom DbConfig directly and flatten compacts history", async () => {
    const { inner, provider, db } = await freshD1();
    try {
      const dir = fs.mkdtempSync();
      try {
        fs.writeTextFileSync(
          `${dir}/0001_create_items.up.sql`,
          "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL);\n",
        );
        fs.writeTextFileSync(`${dir}/0001_create_items.down.sql`, "DROP TABLE items;\n");
        fs.writeTextFileSync(
          `${dir}/0002_seed_items.up.sql`,
          "INSERT INTO items (id, label) VALUES (1, 'one');\n",
        );
        fs.writeTextFileSync(`${dir}/0002_seed_items.down.sql`, "DELETE FROM items;\n");

        // Config target opened and closed for the call, by registered
        // name and by inline provider:
        registerDbProvider(provider);
        const applied = await up({ driver: "cloudflare-d1", options: { accountId: "acc" } }, dir);
        unregisterDbProvider("cloudflare-d1");
        const appliedInline = await up({ provider, options: { accountId: "acc" } }, dir);
        assert(appliedInline.appliedCount === 2, `inline provider config up ${JSON.stringify(appliedInline)}`);
        assert(applied.appliedCount === 2 && applied.currentVersion === 2, `config up ${JSON.stringify(applied)}`);
        const rows = await db.from("items").all();
        assert(rows.length === 1 && rows[0].label === "one", "config up applied through shared inner");

        const loaded = await migrateMod.loadMigrations(dir);
        const baseline = {
          version: 3,
          name: "baseline_items",
          upSql: "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL);",
          downSql: null,
          checksum: "",
          hasDown: false,
          baseline: true,
        };
        await flatten(db, { migrations: loaded, baseline });
        const ledger = await db.query("SELECT version, checksum FROM _vael_migrations ORDER BY version");
        assert(ledger.length === 1 && Number(ledger[0].version) === 3, `flatten ledger ${JSON.stringify(ledger)}`);
        const flatStatus = await status(db, [baseline]);
        assert(flatStatus.healthy === true && flatStatus.applied.length === 1, `flatten status ${JSON.stringify(flatStatus)}`);
      } finally {
        fs.rmSync(dir, { recursive: true });
      }
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("vael:db/migrate rejects structural lookalikes even with custom providers present", async () => {
    const { inner, db } = await freshD1();
    try {
      const lookalike = { dialect: "sqlite", close: async () => {} };
      const err = await expectDbError(() => status(lookalike, []), "INVALID_PARAM", "structural lookalike");
      assert(String(err.message).includes("structural { dialect, close }"), `lookalike message: ${err.message}`);
      await db.close();
    } finally {
      await inner.close();
    }
  });

  test("custom rows: budget clone rejects spoofed byteLength, BigInt bypass, proxies, huge blobs, cycles, non-plain values", async () => {
    const inner = await openSqlite(":memory:");
    try {
      let evilByteLength = 0;
      const trapLog = [];
      let capturedBlob = null;
      let sourceRow = null;
      const provider = defineDbProvider({
        name: "row-budget",
        open: async () => ({
          query: async (sqlText, params, opts) => {
            if (sqlText.includes("ROWEVIL")) {
              return [{ v: { byteLength: evilByteLength }, s: "x".repeat(64) }];
            }
            if (sqlText.includes("ROWBIGSTR")) {
              return [{ v: { byteLength: 0 }, s: "x".repeat(100) }];
            }
            if (sqlText.includes("ROWMANYBIGINT")) {
              const row = {};
              for (let i = 0; i < 10; i++) row["b" + i] = 1n;
              return [row];
            }
            if (sqlText.includes("ROWSMALLBIGINT")) return [{ v: 7n }];
            if (sqlText.includes("ROWARRAYPROXY")) {
              return new Proxy([], {
                get(target, prop, receiver) {
                  trapLog.push(String(prop));
                  return Reflect.get(target, prop, receiver);
                },
                getPrototypeOf(target) {
                  trapLog.push("getPrototypeOf");
                  return Reflect.getPrototypeOf(target);
                },
              });
            }
            if (sqlText.includes("ROWROWSPROXY")) {
              return {
                rows: new Proxy([{ id: 1 }], {
                  get(target, prop, receiver) {
                    trapLog.push(String(prop));
                    return Reflect.get(target, prop, receiver);
                  },
                  getPrototypeOf(target) {
                    trapLog.push("getPrototypeOf");
                    return Reflect.getPrototypeOf(target);
                  },
                }),
              };
            }
            if (sqlText.includes("ROWREVOKED")) {
              const revoked = Proxy.revocable([], {});
              revoked.revoke();
              return revoked.proxy;
            }
            if (sqlText.includes("ROWHUGEBLOB")) return [{ v: new Uint8Array(17 * 1024 * 1024) }];
            if (sqlText.includes("ROWCYCLE")) {
              const row = { id: 1 };
              row.self = row;
              return [row];
            }
            if (sqlText.includes("ROWMAP")) return [{ v: new Map([["a", 1]]) }];
            if (sqlText.includes("ROWSET")) return [{ v: new Set([1]) }];
            if (sqlText.includes("ROWCLASS")) {
              class Foo {
                constructor() {
                  this.x = 1;
                }
              }
              return [{ v: new Foo() }];
            }
            if (sqlText.includes("ROWDATEBLOB")) {
              capturedBlob = new Uint8Array([9, 8, 7]);
              return [{ blob: capturedBlob, when: new Date(123) }];
            }
            if (sqlText.includes("ROWMUTATE")) {
              sourceRow = { id: 1, s: "before" };
              return [sourceRow];
            }
            return inner.query(sqlText, params ?? [], opts);
          },
          execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
        }),
      });
      const db = await open({ provider, options: {} });
      try {
        for (const evil of [0, -1e9, Number.NaN]) {
          evilByteLength = evil;
          const err = await expectDbError(
            () => db.query("SELECT ROWEVIL", undefined, { maxBytes: 16 }),
            "DATABASE",
            `spoofed byteLength ${evil}`,
          );
          assert(err.reason === "RowLimitExceeded", `reason for byteLength ${evil}: ${err.reason}`);
        }
        // Object.prototype.byteLength poison cannot shrink the count.
        Object.prototype.byteLength = -1e9;
        try {
          const err = await expectDbError(
            () => db.query("SELECT ROWBIGSTR", undefined, { maxBytes: 16 }),
            "DATABASE",
            "Object.prototype.byteLength poison",
          );
          assert(err.reason === "RowLimitExceeded", "poisoned byteLength still bounded");
        } finally {
          delete Object.prototype.byteLength;
        }
        const bigIntErr = await expectDbError(
          () => db.query("SELECT ROWMANYBIGINT", undefined, { maxBytes: 64 }),
          "DATABASE",
          "many BigInt fields exceed maxBytes",
        );
        assert(bigIntErr.reason === "RowLimitExceeded", "BigInt bytes counted");
        const smallBigInt = await db.query("SELECT ROWSMALLBIGINT");
        assert(typeof smallBigInt[0].v === "bigint" && smallBigInt[0].v === 7n, "small BigInt row value preserved");

        // Awaiting the provider promise itself performs the standard
        // promise-adoption [[Get]]("then") read; every other trap
        // (length/index/getPrototypeOf from an Array.isArray probe)
        // must stay silent because opIsProxy is checked first.
        trapLog.length = 0;
        await expectDbError(() => db.query("SELECT ROWARRAYPROXY"), "DATABASE", "array proxy result");
        assert(
          trapLog.every((name) => name === "then"),
          `array proxy traps beyond promise adoption fired: ${trapLog.join(",")}`,
        );
        trapLog.length = 0;
        await expectDbError(() => db.query("SELECT ROWROWSPROXY"), "DATABASE", "rows proxy result");
        assert(
          trapLog.every((name) => name === "then"),
          `rows proxy traps beyond promise adoption fired: ${trapLog.join(",")}`,
        );
        await expectDbError(() => db.query("SELECT ROWREVOKED"), "DATABASE", "revoked proxy result");

        const hugeErr = await expectDbError(
          () => db.query("SELECT ROWHUGEBLOB"),
          "DATABASE",
          "17 MiB blob row over default maxBytes",
        );
        assert(hugeErr.reason === "RowLimitExceeded", `huge blob reason ${hugeErr.reason}`);

        await expectDbError(() => db.query("SELECT ROWCYCLE"), "DATABASE", "cyclic row");
        await expectDbError(() => db.query("SELECT ROWMAP"), "DATABASE", "Map row value");
        await expectDbError(() => db.query("SELECT ROWSET"), "DATABASE", "Set row value");
        await expectDbError(() => db.query("SELECT ROWCLASS"), "DATABASE", "class instance row value");

        const dateRows = await db.query("SELECT ROWDATEBLOB");
        assert(dateRows[0].when instanceof Date && dateRows[0].when.getTime() === 123, "genuine Date row cloned");
        assert(dateRows[0].blob instanceof Uint8Array && dateRows[0].blob[0] === 9, "Uint8Array row cloned");
        assert(dateRows[0].blob !== capturedBlob, "Uint8Array row is a copy");

        const mutRows = await db.query("SELECT ROWMUTATE");
        sourceRow.s = "after";
        assert(mutRows[0].s === "before", "row clone detached from provider source");
      } finally {
        await db.close();
      }
    } finally {
      await inner.close();
    }
  });

  test("custom options: single-pass walker rejects BigInt/toJSON/DAG/deep/cycles/accessors without firing hooks", async () => {
    const inner = await openSqlite(":memory:");
    try {
      let capturedConfig = null;
      const provider = defineDbProvider({
        name: "options-walker",
        open: async (config) => {
          capturedConfig = config;
          return {
            query: (sqlText, params, opts) => inner.query(sqlText, params ?? [], opts),
            execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
          };
        },
      });
      const callerOptions = { nested: { arr: [1, "two", true, null], obj: { a: 1 } } };
      const db = await open({ provider, options: callerOptions });
      assert(capturedConfig.options.nested.obj.a === 1, "provider received cloned options");
      assert(capturedConfig.options !== callerOptions, "options cloned");
      callerOptions.nested.obj.a = 999;
      assert(capturedConfig.options.nested.obj.a === 1, "options clone detached from caller");
      await db.close();

      let toJsonCalled = false;
      let getterCalled = false;
      const deep = {};
      let deepCur = deep;
      for (let i = 0; i < 24; i++) {
        deepCur.n = {};
        deepCur = deepCur.n;
      }
      const cyclic = {};
      cyclic.self = cyclic;
      const shared = { s: "x" };
      const dagArr = [];
      for (let i = 0; i < 300; i++) dagArr.push(shared);
      const accessorObj = {};
      Object.defineProperty(accessorObj, "x", {
        enumerable: true,
        get() {
          getterCalled = true;
          return 1;
        },
      });
      const badOptions = [
        ["bigint", { v: 10n }],
        ["toJSON", { v: { toJSON() { toJsonCalled = true; return {}; } } }],
        ["function", { v: () => 1 }],
        ["symbol", { v: Symbol("x") }],
        ["date", { v: new Date() }],
        ["class instance", { v: new (class Foo {})() }],
        ["cycle", { v: cyclic }],
        ["deep nesting", { v: deep }],
        ["dag amplification", { v: dagArr }],
        ["accessor", { v: accessorObj }],
        ["huge string", { v: "x".repeat(20000) }],
        ["map", { v: new Map() }],
      ];
      for (const [label, options] of badOptions) {
        await expectDbError(() => open({ provider, options }), "CONFIG", `options walker: ${label}`);
      }
      assert(toJsonCalled === false, "toJSON hook must never fire");
      assert(getterCalled === false, "accessor getter must never fire");

      // The built-in config walker shares the same rules (no stringify).
      let builtinToJsonCalled = false;
      await expectDbError(
        () =>
          open({
            driver: "sqlite",
            database: ":memory:",
            options: {
              journalMode: "WAL",
              hook: { toJSON() { builtinToJsonCalled = true; return {}; } },
            },
          }),
        "CONFIG",
        "builtin options toJSON rejected",
      );
      assert(builtinToJsonCalled === false, "builtin toJSON hook must never fire");
      await expectDbError(
        () => open({ driver: "sqlite", database: ":memory:", options: { journalMode: "WAL", extra: 10n } }),
        "CONFIG",
        "builtin options BigInt rejected",
      );
    } finally {
      await inner.close();
    }
  });

  test("built-in aliases reserved and custom config shape is strict", async () => {
    const inner = await openSqlite(":memory:");
    try {
      const provider = makeD1Provider(inner);
      registerDbProvider(provider);
      try {
        const db = await open({ provider, options: {} });
        await db.close();
        await expectDbError(
          () => open({ provider, driver: "sqlite", options: {} }),
          "CONFIG",
          "both driver and provider",
        );
        await expectDbError(
          () => open({ provider, bogus: 1, options: {} }),
          "CONFIG",
          "unknown custom config key (provider form)",
        );
        await expectDbError(
          () => open({ driver: "cloudflare-d1", bogus: 1, options: {} }),
          "CONFIG",
          "unknown custom config key (driver form)",
        );
        class Cfg {
          constructor() {
            this.provider = provider;
          }
        }
        await expectDbError(() => open(new Cfg()), "CONFIG", "non-plain custom config");
        await expectDbError(
          () => open({ driver: "pg", host: "127.0.0.1", database: "app", user: "app" }),
          "CONFIG",
          "pg alias is not a custom provider",
        );
        await expectDbError(
          () => open({ driver: "sqlite3", database: ":memory:" }),
          "CONFIG",
          "sqlite3 alias is not a custom provider",
        );
      } finally {
        unregisterDbProvider("cloudflare-d1");
      }
    } finally {
      await inner.close();
    }
  });

  test("sqlite session-scoped pragmas fail closed on multi-connection file pools and apply at max_connections 1", async () => {
    const dir = fs.mkdtempSync();
    const path = `${dir}/gate.db`;
    try {
      await expectDbError(
        () => open({ driver: "sqlite", database: path, options: { foreignKeys: true } }),
        "CONFIG",
        "foreignKeys on default pool",
      );
      await expectDbError(
        () => open({ driver: "sqlite", database: path, options: { journalMode: "OFF" } }),
        "CONFIG",
        "journalMode OFF on default pool",
      );
      await expectDbError(
        () => open({ driver: "sqlite", database: path, options: { synchronous: "NORMAL" } }),
        "CONFIG",
        "synchronous on default pool",
      );
      const single = await open({
        driver: "sqlite",
        database: path,
        max_connections: 1,
        options: { foreignKeys: true, synchronous: "FULL" },
      });
      try {
        const fk = await single.queryOne("PRAGMA foreign_keys");
        assert(Number(fk.foreign_keys) === 1, `single-conn foreign_keys expected 1, got ${fk.foreign_keys}`);
        const sync = await single.queryOne("PRAGMA synchronous");
        assert(Number(sync.synchronous) === 2, `single-conn synchronous FULL expected 2, got ${sync.synchronous}`);
      } finally {
        await single.close();
      }
      const walDb = await open({
        driver: "sqlite",
        database: path,
        options: { journalMode: "WAL", busyTimeoutMs: 777 },
      });
      try {
        const mode = await walDb.queryOne("PRAGMA journal_mode");
        assert(String(mode.journal_mode).toLowerCase() === "wal", `WAL on pool, got ${mode.journal_mode}`);
        const busy = await walDb.queryOne("PRAGMA busy_timeout");
        assert(Number(busy.busy_timeout ?? busy.timeout) === 777, "busyTimeoutMs wired per-connection on pool");
      } finally {
        await walDb.close();
      }
    } finally {
      fs.rmSync(dir, { recursive: true });
    }
  });

  test("custom provider first/one/exists clamp rows and bytes and compile LIMIT/EXISTS in Rust", async () => {
    const inner = await openSqlite(":memory:");
    try {
      await inner.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT NOT NULL)");
      await inner.execute("INSERT INTO t (id, name) VALUES (1, 'Ada'), (2, 'Grace'), (3, 'Linus')");
      const seen = [];
      const provider = defineDbProvider({
        name: "clamp-provider",
        open: async () => ({
          query: async (sqlText, params, opts) => {
            seen.push({ sql: sqlText, opts });
            return inner.query(sqlText, params ?? [], undefined);
          },
          execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
        }),
      });
      const db = await open({ provider, options: {} });
      try {
        const first = await db.from("t").options({ maxRows: 5000, maxBytes: 12345 }).orderBy("id").first();
        assert(first.id === 1, "first row");
        let last = seen[seen.length - 1];
        assert(last.opts.maxRows === 1, `first maxRows clamped to 1, got ${last.opts.maxRows}`);
        assert(last.opts.maxBytes === 12345, `first maxBytes honored, got ${last.opts.maxBytes}`);
        assert(last.sql.includes("LIMIT 1"), `first SQL LIMIT 1: ${last.sql}`);

        const one = await db.from("t").options({ maxRows: 5000, maxBytes: 12345 }).where("id", 1).one();
        assert(one.name === "Ada", "one row");
        last = seen[seen.length - 1];
        assert(last.opts.maxRows === 2, `one maxRows clamped to 2, got ${last.opts.maxRows}`);
        assert(last.opts.maxBytes === 12345, "one maxBytes honored");
        assert(last.sql.includes("LIMIT 2"), `one SQL LIMIT 2: ${last.sql}`);

        const exists = await db.from("t").options({ maxRows: 5000, maxBytes: 12345 }).where("id", 2).exists();
        assert(exists === true, "exists true");
        last = seen[seen.length - 1];
        assert(last.opts.maxRows === 1, `exists maxRows clamped to 1, got ${last.opts.maxRows}`);
        assert(last.opts.maxBytes === 12345, "exists maxBytes honored");
        assert(
          last.sql.startsWith("SELECT 1 FROM") && last.sql.includes("LIMIT 1"),
          `exists SQL is the native SELECT 1 probe: ${last.sql}`,
        );
        assert(
          (await db.from("t").where("id", 999).exists()) === false,
          "exists false for missing row",
        );

        const tinyErr = await expectDbError(
          () => db.from("t").options({ maxBytes: 4 }).orderBy("id").first(),
          "DATABASE",
          "first with tiny maxBytes must not be widened",
        );
        assert(tinyErr.reason === "RowLimitExceeded", `tiny maxBytes reason ${tinyErr.reason}`);
      } finally {
        await db.close();
      }
    } finally {
      await inner.close();
    }
  });

  test("provider errors: forged DbError lookalikes sanitized, genuine branded DbErrors propagate, savepoint errors wrapped", async () => {
    const inner = await openSqlite(":memory:");
    try {
      const provider = defineDbProvider({
        name: "forged-provider",
        open: async () => ({
          query: async (sqlText, params, opts) => {
            if (sqlText.includes("FORGED1")) {
              throw Object.assign(new Error("forged-secret"), { name: "DbError", code: "DATABASE" });
            }
            if (sqlText.includes("FORGED2")) {
              const fake = Object.create(DbError.prototype);
              fake.name = "DbError";
              fake.code = "DATABASE";
              fake.message = "forged2-secret";
              throw fake;
            }
            if (sqlText.includes("GENUINE")) {
              throw new DbError("DATABASE", "genuine provider failure", "Constraint");
            }
            return inner.query(sqlText, params ?? [], opts);
          },
          execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
          transaction: (fn) =>
            inner.transaction((tx) =>
              fn({
                query: (s, p, o) => tx.query(s, p ?? [], o),
                execute: (s, p, o) => tx.execute(s, p ?? [], o),
                savepoint: async (name, cb) => {
                  throw new Error("sp-provider-secret");
                },
              }),
            ),
        }),
      });
      const db = await open({ provider, options: {} });
      try {
        for (const marker of ["FORGED1", "FORGED2"]) {
          const err = await expectDbError(() => db.query(`SELECT ${marker}`), "DATABASE", `forged ${marker}`);
          assert(err.message === "custom database provider operation failed", `forged ${marker} sanitized message: ${err.message}`);
          assert(!String(err.message).includes("forged"), "forged secret not echoed");
        }
        const genuine = await expectDbError(() => db.query("SELECT GENUINE"), "DATABASE", "genuine DbError");
        assert(genuine.message === "genuine provider failure", "genuine message preserved");
        assert(genuine.databaseKind === "Constraint", "genuine kind preserved");

        await inner.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
        let spErr = null;
        try {
          await db.transaction(async (tx) => {
            await tx.savepoint("sp1", async () => {});
          });
        } catch (e) {
          spErr = e;
        }
        assert(spErr instanceof DbError && spErr.code === "DATABASE", `savepoint provider error wrapped: ${spErr}`);
        assert(!String(spErr.message).includes("sp-provider-secret"), "savepoint provider secret sanitized");
      } finally {
        await db.close();
      }

      // Callback-thrown errors through savepointWithCallback are preserved.
      const { inner: inner2, db: db2 } = await freshD1();
      try {
        await db2.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
        let cbErr = null;
        try {
          await db2.transaction(async (tx) => {
            await tx.savepoint("cb_sp", async () => {
              throw new Error("cb-sentinel");
            });
          });
        } catch (e) {
          cbErr = e;
        }
        assert(cbErr !== null && String(cbErr.message).includes("cb-sentinel"), `callback error preserved: ${cbErr}`);
      } finally {
        await db2.close();
        await inner2.close();
      }
    } finally {
      await inner.close();
    }
  });

  test("mssql custom savepoints use SAVE TRANSACTION without RELEASE; invalid begin() connections cleaned up", async () => {
    const inner = await openSqlite(":memory:");
    try {
      await inner.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
      const seenSql = [];
      const mssqlProvider = defineDbProvider({
        name: "fake-mssql-sp",
        dialect: "mssql",
        open: async () => ({
          query: (sqlText, params, opts) => inner.query(sqlText, params ?? [], opts),
          execute: async (sqlText, params, opts) => {
            seenSql.push(sqlText);
            const trimmed = sqlText.trim();
            if (
              trimmed.startsWith("SAVE TRANSACTION") ||
              trimmed.startsWith("ROLLBACK TRANSACTION") ||
              trimmed.startsWith("RELEASE SAVEPOINT") ||
              trimmed.startsWith("SAVEPOINT")
            ) {
              return { rowsAffected: 0 };
            }
            return inner.execute(sqlText, params ?? [], opts);
          },
          transaction: (fn) =>
            inner.transaction((tx) =>
              fn({
                query: (s, p, o) => tx.query(s, p ?? [], o),
                execute: async (s, p, o) => {
                  seenSql.push(s);
                  const trimmed = s.trim();
                  if (
                    trimmed.startsWith("SAVE TRANSACTION") ||
                    trimmed.startsWith("ROLLBACK TRANSACTION") ||
                    trimmed.startsWith("RELEASE SAVEPOINT") ||
                    trimmed.startsWith("SAVEPOINT")
                  ) {
                    return { rowsAffected: 0 };
                  }
                  return tx.execute(s, p ?? [], o);
                },
              }),
            ),
        }),
      });
      const db = await open({ provider: mssqlProvider, options: {} });
      try {
        seenSql.length = 0;
        await db.transaction(async (tx) => {
          await tx.savepoint("mysp", async (sp) => {
            await sp.execute("INSERT INTO t (id) VALUES (1)");
          });
          let caught = null;
          try {
            await tx.savepoint("badsp", async (sp) => {
              await sp.execute("INSERT INTO t (id) VALUES (2)");
              throw new Error("mssql sp fail");
            });
          } catch (e) {
            caught = e;
          }
          assert(caught !== null && String(caught.message).includes("mssql sp fail"), `callback error preserved: ${caught}`);
        });
        assert(seenSql.some((s) => s.includes("SAVE TRANSACTION")), `SAVE TRANSACTION emitted: ${seenSql.join(" | ")}`);
        assert(seenSql.some((s) => s.includes("ROLLBACK TRANSACTION")), `ROLLBACK TRANSACTION emitted: ${seenSql.join(" | ")}`);
        assert(!seenSql.some((s) => s.includes("RELEASE SAVEPOINT")), `no RELEASE SAVEPOINT on mssql: ${seenSql.join(" | ")}`);
        assert(!seenSql.some((s) => s.trim().startsWith("SAVEPOINT ")), "no bare SAVEPOINT on mssql");
      } finally {
        await db.close();
      }

      // Invalid begin() connections: rollback/close cleanup runs
      // before the CONFIG validation error surfaces.
      let rollbackCalls = 0;
      let closeCalls = 0;
      const noCommit = defineDbProvider({
        name: "begin-nocommit",
        open: async () => ({
          query: async () => [],
          execute: async () => ({ rowsAffected: 0 }),
          begin: async () => ({
            query: async () => [],
            execute: async () => ({ rowsAffected: 0 }),
            rollback: async () => {
              rollbackCalls++;
            },
          }),
        }),
      });
      const db2 = await open({ provider: noCommit, options: {} });
      try {
        await expectDbError(() => db2.transaction(async () => {}), "CONFIG", "begin without commit");
        assert(rollbackCalls === 1, `rollback cleanup called once, got ${rollbackCalls}`);
      } finally {
        await db2.close();
      }
      const bareBegin = defineDbProvider({
        name: "begin-bare",
        open: async () => ({
          query: async () => [],
          execute: async () => ({ rowsAffected: 0 }),
          begin: async () => ({
            rollback: async () => {
              rollbackCalls++;
            },
          }),
        }),
      });
      const db3 = await open({ provider: bareBegin, options: {} });
      try {
        await expectDbError(() => db3.transaction(async () => {}), "CONFIG", "begin without query/execute");
        assert(rollbackCalls === 2, `raw rollback cleanup called, got ${rollbackCalls}`);
      } finally {
        await db3.close();
      }
      const closeOnly = defineDbProvider({
        name: "begin-closeonly",
        open: async () => ({
          query: async () => [],
          execute: async () => ({ rowsAffected: 0 }),
          begin: async () => ({
            query: async () => [],
            execute: async () => ({ rowsAffected: 0 }),
            close: async () => {
              closeCalls++;
            },
          }),
        }),
      });
      const db4 = await open({ provider: closeOnly, options: {} });
      try {
        await expectDbError(() => db4.transaction(async () => {}), "CONFIG", "begin without commit/rollback");
        assert(closeCalls === 1, `close cleanup called once, got ${closeCalls}`);
      } finally {
        await db4.close();
      }
    } finally {
      await inner.close();
    }
  });

  test("Object.prototype poisoning cannot supply provider methods", async () => {
    const inner = await openSqlite(":memory:");
    try {
      await inner.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
      let poisoned = false;
      Object.prototype.transaction = async function () {
        poisoned = true;
        throw new Error("poisoned transaction");
      };
      try {
        const provider = defineDbProvider({
          name: "proto-poison",
          open: async () => ({
            query: (sqlText, params, opts) => inner.query(sqlText, params ?? [], opts),
            execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
          }),
        });
        const db = await open({ provider, options: {} });
        try {
          const err = await expectDbError(
            () => db.transaction(async () => {}),
            "DATABASE",
            "transaction unsupported despite poisoned Object.prototype.transaction",
          );
          assert(err.databaseKind === "Unsupported", `unsupported kind ${err.databaseKind}`);
          assert(poisoned === false, "poisoned prototype method never called");
        } finally {
          await db.close();
        }
      } finally {
        delete Object.prototype.transaction;
      }
    } finally {
      await inner.close();
    }
  });

  test("named parameter amplification fails closed in the native Rust binder", async () => {
    const db = await openSqlite(":memory:");
    try {
      const blob = new Uint8Array(1024 * 1024);
      const parts = [];
      for (let i = 0; i < 40; i++) parts.push("@a");
      const sql = "SELECT " + parts.join(", ") + " AS x";
      await expectDbError(() => db.query(sql, { a: blob }), "PARAMETER", "amplified named parameter");
    } finally {
      await db.close();
    }
  });

  test("custom migrations: transactionless failure leaves a dirty marker that reconcile clears", async () => {
    const inner = await openSqlite(":memory:");
    try {
      const provider = defineDbProvider({
        name: "txless-migrate",
        dialect: "sqlite",
        open: async () => ({
          query: (sqlText, params, opts) => inner.query(sqlText, params ?? [], opts),
          execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
        }),
      });
      const db = await open({ provider, options: {} });
      try {
        const migrations = [
          {
            version: 1,
            name: "create_t",
            upSql: "CREATE TABLE mig_t (id INTEGER PRIMARY KEY);",
            downSql: "DROP TABLE mig_t;",
            checksum: "",
            hasDown: true,
            baseline: false,
          },
          {
            version: 2,
            name: "bad_seed",
            upSql: "INSERT INTO missing_table_xyz (id) VALUES (1);",
            downSql: "DELETE FROM mig_t;",
            checksum: "",
            hasDown: true,
            baseline: false,
          },
        ];
        await expectDbError(() => up(db, migrations), "DATABASE", "failing transactionless migration");
        const dirtyStatus = await status(db, migrations);
        assert(dirtyStatus.dirty !== null, `dirty marker persisted: ${JSON.stringify(dirtyStatus)}`);
        assert(Number(dirtyStatus.dirty.version) === 2, `dirty version 2, got ${dirtyStatus.dirty.version}`);
        assert(dirtyStatus.healthy === false, "dirty ledger unhealthy");
        assert(dirtyStatus.applied.length === 1, `migration 1 recorded per-migration: ${JSON.stringify(dirtyStatus.applied)}`);
        await expectDbError(() => up(db, migrations), "MIGRATION_DIRTY", "up while dirty");
        await expectDbError(() => verify(migrations, db), "MIGRATION_DIRTY", "verify while dirty");
        await reconcile(db, { migrations, outcome: "reverted" });
        const cleanStatus = await status(db, migrations);
        assert(cleanStatus.dirty === null, "dirty cleared by reconcile");
        assert(cleanStatus.applied.length === 1, "still only migration 1 applied");

        const fixed = [migrations[0], { ...migrations[1], upSql: "INSERT INTO mig_t (id) VALUES (1);" }];
        const applied = await up(db, fixed);
        assert(applied.currentVersion === 2 && applied.appliedCount === 2, `fixed up ${JSON.stringify(applied)}`);
        const rows = await db.from("mig_t").all();
        assert(rows.length === 1, "fixed migration row present");
      } finally {
        await db.close();
      }
    } finally {
      await inner.close();
    }
  });

  test("custom migrations execute Rust-split statements: PG dollar bodies and E-strings stay intact", async () => {
    const seen = [];
    const pgProvider = defineDbProvider({
      name: "fake-pg-migrate",
      dialect: "postgres",
      open: async () => ({
        query: async (sqlText, params) => {
          seen.push({ kind: "query", sql: sqlText, params });
          return [];
        },
        execute: async (sqlText, params) => {
          seen.push({ kind: "execute", sql: sqlText, params });
          // Lease renewals UPDATE the lock row we own: report the
          // row as affected, like a real provider would.
          if (sqlText.includes("_lock") && sqlText.trim().startsWith("UPDATE")) {
            return { rowsAffected: 1 };
          }
          return { rowsAffected: 0 };
        },
      }),
    });
    const db = await open({ provider: pgProvider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "fns",
          upSql:
            "CREATE FUNCTION f() RETURNS void AS $body$ BEGIN PERFORM 1; PERFORM 2; END; $body$ LANGUAGE plpgsql; SELECT E'foo\\'; DROP TABLE t;';",
          downSql: "DROP FUNCTION f();",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const applied = await up(db, migrations);
      assert(applied.appliedCount === 1, `pg fake up ${JSON.stringify(applied)}`);
      const execs = [];
      for (const entry of seen) {
        if (entry.kind === "execute") execs.push(entry.sql);
      }
      const fnStmt = execs.find((s) => s.includes("$body$"));
      assert(
        fnStmt !== undefined && fnStmt.includes("PERFORM 1;") && fnStmt.includes("PERFORM 2;"),
        `dollar body kept as one statement: ${execs.join(" | ")}`,
      );
      const eStmt = execs.find((s) => s.includes("DROP TABLE t;"));
      assert(eStmt !== undefined && eStmt.includes("E'foo"), `E-string kept intact: ${execs.join(" | ")}`);
      const dirtyWrites = seen.filter(
        (x) =>
          x.kind === "execute" &&
          x.sql.includes("_vael_migrations_modules") &&
          Array.isArray(x.params) &&
          x.params[4] === 1,
      );
      assert(dirtyWrites.length >= 1, "dirty marker written before statements for transactionless provider");
    } finally {
      await db.close();
    }
  });

  test("custom migrate ledger discovery: MSSQL schema filter, corrupt ledger drift, catalog errors propagate, managedObjects probes", async () => {
    const mig = [
      {
        version: 1,
        name: "a",
        upSql: "SELECT 1;",
        downSql: "SELECT 1;",
        checksum: "",
        hasDown: true,
        baseline: false,
      },
    ];
    // MSSQL: schema-filtered catalog probe with dbo default.
    const seen = [];
    const mssqlProvider = defineDbProvider({
      name: "fake-mssql-ledger",
      dialect: "mssql",
      open: async () => ({
        query: async (sqlText, params) => {
          seen.push({ sql: sqlText, params });
          return [];
        },
        execute: async (sqlText, params) => {
          seen.push({ sql: sqlText, params });
          return { rowsAffected: 0 };
        },
      }),
    });
    const db1 = await open({ provider: mssqlProvider, options: {} });
    try {
      const st = await status(db1, mig);
      assert(st.initialized === false, "mssql fake status uninitialized");
      const sysQuery = seen.find((x) => x.sql.includes("sys.tables"));
      assert(sysQuery !== undefined && sysQuery.sql.includes("SCHEMA_ID(@p2)"), `schema filter: ${sysQuery && sysQuery.sql}`);
      assert(sysQuery.params.includes("dbo"), `schema param defaults dbo: ${sysQuery.params}`);
    } finally {
      await db1.close();
    }

    // MSSQL managedObjects probe hits sys.tables with the object name.
    const mssqlManaged = defineDbProvider({
      name: "fake-mssql-managed",
      dialect: "mssql",
      open: async () => ({
        query: async (sqlText, params) => {
          if ((sqlText.includes("sys.tables") || sqlText.includes("sys.views")) && params[0] === "users") {
            return [{}];
          }
          return [];
        },
        execute: async () => ({ rowsAffected: 0 }),
      }),
    });
    const db2 = await open({ provider: mssqlManaged, options: {} });
    try {
      await expectDbError(
        () => up(db2, mig, { managedObjects: ["users"] }),
        "MIGRATION_UNTRACKED_OBJECTS",
        "mssql managedObjects probe",
      );
    } finally {
      await db2.close();
    }

    // Postgres: history present but meta absent is MIGRATION_DRIFT on
    // every dialect, not just sqlite.
    const pgCorrupt = defineDbProvider({
      name: "fake-pg-corrupt",
      dialect: "postgres",
      open: async () => ({
        query: async (sqlText, params) => {
          if (sqlText.includes("information_schema.tables") && params[1] === "_vael_migrations") {
            return [{}];
          }
          return [];
        },
        execute: async () => ({ rowsAffected: 0 }),
      }),
    });
    const db3 = await open({ provider: pgCorrupt, options: {} });
    try {
      await expectDbError(() => status(db3, mig), "MIGRATION_DRIFT", "pg corrupt ledger drift");
    } finally {
      await db3.close();
    }

    // Catalog errors propagate sanitized, never read as "table missing".
    const pgBoom = defineDbProvider({
      name: "fake-pg-boom",
      dialect: "postgres",
      open: async () => ({
        query: async (sqlText) => {
          if (sqlText.includes("information_schema")) throw new Error("catalog secret boom");
          return [];
        },
        execute: async () => ({ rowsAffected: 0 }),
      }),
    });
    const db4 = await open({ provider: pgBoom, options: {} });
    try {
      const err = await expectDbError(() => status(db4, mig), "DATABASE", "catalog error propagates");
      assert(!String(err.message).includes("catalog secret boom"), "catalog error sanitized");
    } finally {
      await db4.close();
    }

    // Postgres managedObjects probe via information_schema.
    const pgManaged = defineDbProvider({
      name: "fake-pg-managed",
      dialect: "postgres",
      open: async () => ({
        query: async (sqlText, params) => {
          if (sqlText.includes("information_schema") && params[params.length - 1] === "users") {
            return [{}];
          }
          return [];
        },
        execute: async () => ({ rowsAffected: 0 }),
      }),
    });
    const db5 = await open({ provider: pgManaged, options: {} });
    try {
      await expectDbError(
        () => up(db5, mig, { managedObjects: ["users"] }),
        "MIGRATION_UNTRACKED_OBJECTS",
        "pg managedObjects probe",
      );
    } finally {
      await db5.close();
    }
  });

  test("custom migrations survive String.prototype.charCodeAt and Array.prototype.join poisoning", async () => {
    const { inner, db } = await freshD1();
    try {
      const migrations = [
        {
          version: 1,
          name: "create_poison",
          upSql: "CREATE TABLE poison_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE poison_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const savedCharCodeAt = String.prototype.charCodeAt;
      const savedJoin = Array.prototype.join;
      try {
        String.prototype.charCodeAt = function () {
          throw new Error("poisoned charCodeAt");
        };
        Array.prototype.join = function () {
          throw new Error("poisoned join");
        };
        const applied = await up(db, migrations, { table: "poison_ledger" });
        assert(applied.appliedCount === 1, "up succeeds under prototype poisoning");
        const st = await status(db, migrations, { table: "poison_ledger" });
        assert(st.initialized === true && st.applied.length === 1, "status succeeds under poisoning");
      } finally {
        String.prototype.charCodeAt = savedCharCodeAt;
        Array.prototype.join = savedJoin;
      }
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R3 interrupted history-row dirty state is reported by status, flatten rejects it, reconcile recovers it", async () => {
    const inner = await openSqlite(":memory:");
    let historyInserted = false;
    let crashArmed = true;
    const provider = defineDbProvider({
      name: "interrupt-provider",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          if (
            crashArmed &&
            historyInserted &&
            s.includes("DELETE") &&
            s.includes("_vael_migrations_modules")
          ) {
            crashArmed = false;
            throw new Error("simulated crash after history row");
          }
          const res = await inner.execute(s, p ?? [], o);
          if (s.includes('INSERT INTO main."_vael_migrations"')) historyInserted = true;
          return res;
        },
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_interrupt_t",
          upSql: "CREATE TABLE interrupt_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE interrupt_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      await expectDbError(() => up(db, migrations), "DATABASE", "interrupted up");
      assert(historyInserted === true, "history row inserted before crash");
      const st = await status(db, migrations);
      assert(
        st.dirty !== null && st.dirty.version === 1,
        `status reports dirty instead of drift: ${JSON.stringify(st)}`,
      );
      const baseline = {
        version: 2,
        name: "baseline_interrupt",
        upSql: "CREATE TABLE interrupt_t (id INTEGER PRIMARY KEY);",
        downSql: null,
        checksum: "",
        hasDown: false,
        baseline: true,
      };
      await expectDbError(
        () => flatten(db, { migrations, baseline }),
        "MIGRATION_DIRTY",
        "flatten rejects dirty ledger",
      );
      await reconcile(db, { migrations, outcome: "applied" });
      const after = await status(db, migrations);
      assert(
        after.dirty === null && after.healthy === true && after.applied.length === 1,
        `reconciled healthy: ${JSON.stringify(after)}`,
      );
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R3 custom migration lock serializes concurrent up and times out waiters", async () => {
    const inner = await openSqlite(":memory:");
    let releaseGate = null;
    let enteredResolve = null;
    const gate = new Promise((res) => {
      releaseGate = res;
    });
    const entered = new Promise((res) => {
      enteredResolve = res;
    });
    let gateArmed = true;
    const provider = defineDbProvider({
      name: "lock-gate-provider",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          if (gateArmed && s.includes("gate_lock_t")) {
            gateArmed = false;
            enteredResolve();
            await gate;
          }
          return inner.execute(s, p ?? [], o);
        },
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_gate_lock_t",
          upSql: "CREATE TABLE gate_lock_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE gate_lock_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const first = up(db, migrations, { lockTimeoutMs: 5000 });
      await entered;
      await expectDbError(
        () => up(db, migrations, { lockTimeoutMs: 150 }),
        "MIGRATION_LOCK_TIMEOUT",
        "lock waiter timeout",
      );
      releaseGate();
      const applied = await first;
      assert(applied.appliedCount === 1, "first up completes after gate");
      const again = await up(db, migrations, { lockTimeoutMs: 5000 });
      assert(
        again.appliedCount === 1 && again.applied.length === 0,
        "up after lock release is a no-op",
      );
    } finally {
      releaseGate();
      await db.close();
      await inner.close();
    }
  });

  test("R3 mysql managedObjects probe passes two params for two placeholders", async () => {
    const seen = [];
    const provider = defineDbProvider({
      name: "fake-mysql-managed",
      dialect: "mysql",
      open: async () => ({
        query: async (s, p) => {
          seen.push({ sql: s, params: p ? [...p] : p });
          return [];
        },
        execute: async () => ({ rowsAffected: 1 }),
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_users",
          upSql: "CREATE TABLE users (id INT PRIMARY KEY);",
          downSql: "DROP TABLE users;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const applied = await up(db, migrations, { managedObjects: ["users"] });
      assert(applied.appliedCount === 1, "mysql fake up applied");
      let found = null;
      for (let i = 0; i < seen.length; i++) {
        if (seen[i].sql.includes("information_schema.views")) found = seen[i];
      }
      assert(found !== null, "managedObjects probe observed");
      assert(
        found.params.length === 2 && found.params[0] === "users" && found.params[1] === "users",
        `managedObjects probe params ${JSON.stringify(found.params)}`,
      );
    } finally {
      await db.close();
    }
  });

  test("R3 custom migrations survive Math.min, Array iterator, and Map.prototype poisoning", async () => {
    const { inner, db } = await freshD1();
    try {
      const migrations = [
        {
          version: 1,
          name: "create_poison2_t",
          upSql: "CREATE TABLE poison2_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE poison2_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const savedMin = Math.min;
      const savedIter = Array.prototype[Symbol.iterator];
      const savedMapGet = Map.prototype.get;
      const savedMapSet = Map.prototype.set;
      let plannedSteps = -1;
      let appliedCount = -1;
      let statusApplied = -1;
      let downAppliedCount = -1;
      try {
        Math.min = () => {
          throw new Error("poisoned Math.min");
        };
        Array.prototype[Symbol.iterator] = function () {
          throw new Error("poisoned Array iterator");
        };
        Map.prototype.get = function () {
          throw new Error("poisoned Map.get");
        };
        Map.prototype.set = function () {
          throw new Error("poisoned Map.set");
        };
        const planned = await plan(db, migrations, { table: "poison2_ledger", step: 1 });
        plannedSteps = planned.steps.length;
        const applied = await up(db, migrations, { table: "poison2_ledger" });
        appliedCount = applied.appliedCount;
        const st = await status(db, migrations, { table: "poison2_ledger" });
        statusApplied = st.applied.length;
        const downRes = await down(db, migrations, { table: "poison2_ledger", step: 1 });
        downAppliedCount = downRes.appliedCount;
      } finally {
        Math.min = savedMin;
        Array.prototype[Symbol.iterator] = savedIter;
        Map.prototype.get = savedMapGet;
        Map.prototype.set = savedMapSet;
      }
      assert(
        plannedSteps === 1 && appliedCount === 1 && statusApplied === 1 && downAppliedCount === 0,
        `poison-surviving plan/up/status/down: plan=${plannedSteps} up=${appliedCount} status=${statusApplied} down=${downAppliedCount}`,
      );
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R3 custom migrations use captured Number/String/BigInt constructors", async () => {
    const inner = await openSqlite(":memory:");
    const realBigInt = BigInt;
    const provider = defineDbProvider({
      name: "ctor-capture",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          const res = await inner.execute(s, p ?? [], o);
          return { rowsAffected: realBigInt(res.rowsAffected ?? 0) };
        },
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "baseline_ctor",
          upSql: "CREATE TABLE ctor_t (id INTEGER PRIMARY KEY);",
          downSql: null,
          checksum: "",
          hasDown: false,
          baseline: true,
        },
      ];
      const savedNumber = globalThis.Number;
      const savedString = globalThis.String;
      const savedBigInt = globalThis.BigInt;
      let appliedCount = -1;
      let healthyAfter = false;
      let dirtyAfter = "unset";
      try {
        globalThis.Number = () => {
          throw new Error("poisoned Number");
        };
        globalThis.String = () => {
          throw new Error("poisoned String");
        };
        globalThis.BigInt = () => {
          throw new Error("poisoned BigInt");
        };
        const applied = await up(db, migrations, { lockTimeoutMs: 10000n });
        appliedCount = applied.appliedCount;
        const st = await status(db, migrations);
        healthyAfter = st.healthy;
        dirtyAfter = st.dirty;
      } finally {
        globalThis.Number = savedNumber;
        globalThis.String = savedString;
        globalThis.BigInt = savedBigInt;
      }
      assert(
        appliedCount === 1 && healthyAfter === true && dirtyAfter === null,
        `ctor-captured up/status: applied=${appliedCount} healthy=${healthyAfter} dirty=${dirtyAfter}`,
      );
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R3 custom transaction rejects commit and outer release while a savepoint is pending", async () => {
    const { inner, db } = await freshD1();
    try {
      await db.execute("CREATE TABLE sp_t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)");
      let err1 = null;
      try {
        await db.transaction(async (tx) => {
          const spPromise = tx.savepoint("sp_root", async (sp) => {
            await sp.execute("INSERT INTO sp_t (id, v) VALUES (1, 'root')");
          });
          spPromise.catch(() => {});
        });
      } catch (e) {
        err1 = e;
      }
      assert(
        err1 instanceof DbError && err1.code === "SQL" && err1.reason === "SavepointsPending",
        `root pending: ${err1 && err1.code}/${err1 && err1.reason} ${err1 && err1.message}`,
      );
      let rows = await db.from("sp_t").all();
      assert(rows.length === 0, "root pending transaction rolled back");

      let err2 = null;
      await db.transaction(async (tx) => {
        try {
          await tx.savepoint("sp_outer", async (sp) => {
            const innerPromise = sp.savepoint("sp_inner", async (innerSp) => {
              await innerSp.execute("INSERT INTO sp_t (id, v) VALUES (2, 'inner')");
            });
            innerPromise.catch(() => {});
          });
        } catch (e) {
          err2 = e;
        }
        await tx.execute("INSERT INTO sp_t (id, v) VALUES (3, 'after')");
      });
      assert(
        err2 instanceof DbError && err2.code === "SQL" && err2.reason === "SavepointsPending",
        `nested pending: ${err2 && err2.code}/${err2 && err2.reason} ${err2 && err2.message}`,
      );
      rows = await db.from("sp_t").all();
      const vals = rows.map((r) => r.v);
      assert(
        vals.length === 1 && vals[0] === "after",
        `outer rolled back, tx committed after: ${vals}`,
      );
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R3 custom provider top-level Uint8Array/Date rows are rejected", async () => {
    const inner = await openSqlite(":memory:");
    try {
      const provider = defineDbProvider({
        name: "row-shape",
        open: async () => ({
          query: async (sqlText, params, opts) => {
            if (sqlText.includes("ROWBYTES")) return [new Uint8Array([1, 2])];
            if (sqlText.includes("ROWDATE")) return [new Date(123)];
            return inner.query(sqlText, params ?? [], opts);
          },
          execute: (sqlText, params, opts) => inner.execute(sqlText, params ?? [], opts),
        }),
      });
      const db = await open({ provider, options: {} });
      try {
        await expectDbError(() => db.query("SELECT ROWBYTES"), "DATABASE", "Uint8Array row");
        await expectDbError(() => db.query("SELECT ROWDATE"), "DATABASE", "Date row");
      } finally {
        await db.close();
      }
    } finally {
      await inner.close();
    }
  });

  test("R4 contended lock winner cancels its waiter timer and acquires promptly", async () => {
    const inner = await openSqlite(":memory:");
    let releaseGate = null;
    let enteredResolve = null;
    const gate = new Promise((res) => {
      releaseGate = res;
    });
    const entered = new Promise((res) => {
      enteredResolve = res;
    });
    let gateArmed = true;
    const provider = defineDbProvider({
      name: "r4-lock-winner",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          if (gateArmed && s.includes("r4_winner_t")) {
            gateArmed = false;
            enteredResolve();
            await gate;
          }
          return inner.execute(s, p ?? [], o);
        },
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_r4_winner",
          upSql: "CREATE TABLE r4_winner_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r4_winner_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const first = up(db, migrations, { lockTimeoutMs: 5000 });
      await entered;
      const timed = up(db, migrations, { lockTimeoutMs: 8000 });
      timed.catch(() => {});
      // Flush microtasks so the second runner is queued as a mutex
      // waiter (with a long timeout timer) before the gate opens.
      for (let i = 0; i < 20; i++) await Promise.resolve();
      const startedAt = Date.now();
      releaseGate();
      const appliedFirst = await first;
      const appliedSecond = await timed;
      const elapsed = Date.now() - startedAt;
      assert(appliedFirst.appliedCount === 1, "first up applied");
      assert(
        appliedSecond.appliedCount === 1 && appliedSecond.applied.length === 0,
        `winner up is a no-op after acquiring: ${JSON.stringify(appliedSecond)}`,
      );
      assert(
        elapsed < 4000,
        `winner acquired promptly instead of waiting out its 8s timer: ${elapsed}ms`,
      );
      // A subsequent run still works: the winner's timer cancellation
      // and mutex release left no stale waiter or entry behind.
      const again = await up(db, migrations, { lockTimeoutMs: 5000 });
      assert(again.appliedCount === 1 && again.applied.length === 0, "up after winner release");
    } finally {
      releaseGate();
      await db.close();
      await inner.close();
    }
  });

  test("R4 poisoned Promise ctor / Number.isSafeInteger / Math.random / global setTimeout do not affect lock acquire/release", async () => {
    const inner = await openSqlite(":memory:");
    const savedCtorDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
    const savedIsSafeInteger = Number.isSafeInteger;
    const savedRandom = Math.random;
    const savedSetTimeout = globalThis.setTimeout;
    let poisonInstalled = false;
    const installPromisePoison = () => {
      if (poisonInstalled) return;
      poisonInstalled = true;
      Object.defineProperty(Promise.prototype, "constructor", {
        configurable: true,
        get() {
          throw new Error("poisoned Promise.prototype.constructor");
        },
      });
    };
    const removePromisePoison = () => {
      if (savedCtorDesc) {
        Object.defineProperty(Promise.prototype, "constructor", savedCtorDesc);
      }
      poisonInstalled = false;
    };
    const removePoisons = () => {
      Number.isSafeInteger = savedIsSafeInteger;
      Math.random = savedRandom;
      globalThis.setTimeout = savedSetTimeout;
      removePromisePoison();
    };
    // The mock pins the inner promise it derives a removal handler
    // from, so calling `.then` under the throwing getter reads the
    // own constructor instead of the poisoned prototype getter.
    const pinMockPromise = (p) => {
      try {
        Object.defineProperty(p, "constructor", {
          value: Promise,
          writable: false,
          enumerable: false,
          configurable: true,
        });
      } catch {}
      return p;
    };
    const provider = defineDbProvider({
      name: "r4-poison-lock",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: (s, p, o) => {
          const trimmed = s.trim();
          // The throwing getter is scoped to the lock windows under
          // test: DB-lock acquire (lock-table CREATE through the
          // INSERT), each lease renewal UPDATE, and the release
          // DELETE. Internal lock promises are pinned so their
          // awaits never consult it; removal in a `.then` handler
          // on the completing lock statement runs before the pinned
          // internal await resumes, and keeps the test's own outer
          // await safe (engine assimilation of an async function's
          // return promise legitimately consults the getter). The
          // mock returns the inner promise directly instead of
          // awaiting it in an async frame of its own.
          const isLockCreate = trimmed.startsWith("CREATE TABLE") && s.includes("_lock");
          const isLockInsert = trimmed.startsWith("INSERT") && s.includes("_lock");
          const isLockRenew =
            trimmed.startsWith("UPDATE") &&
            s.includes("_lock") &&
            s.includes("SET \"lock_expires_at\"");
          const isLockDelete = trimmed.startsWith("DELETE FROM") && s.includes("_lock");
          if (isLockCreate || isLockRenew || isLockDelete) {
            installPromisePoison();
          }
          const resultPromise = inner.execute(s, p ?? [], o);
          if (isLockInsert || isLockRenew || isLockDelete) {
            return pinMockPromise(resultPromise).then(
              (res) => {
                removePromisePoison();
                return res;
              },
              (err) => {
                removePromisePoison();
                throw err;
              },
            );
          }
          return resultPromise;
        },
        transaction: (fn) =>
          inner.transaction((tx) =>
            fn({
              query: (s, p, o) => tx.query(s, p ?? [], o),
              execute: (s, p, o) => tx.execute(s, p ?? [], o),
              savepoint: (name, cb) => tx.savepoint(name, (sp) => cb(txConn(sp))),
            }),
          ),
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_r4_poison",
          upSql: "CREATE TABLE r4_poison_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r4_poison_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
        {
          version: 2,
          name: "seed_r4_poison",
          upSql: "INSERT INTO r4_poison_t (id) VALUES (1);",
          downSql: "DELETE FROM r4_poison_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      // Statics/global poisons installed before up(): no test-code
      // await runs between installation and the synchronous up()
      // call, and lock ownership uses only bootstrap captures.
      Number.isSafeInteger = () => {
        throw new Error("poisoned Number.isSafeInteger");
      };
      Math.random = () => {
        throw new Error("poisoned Math.random");
      };
      globalThis.setTimeout = () => {
        throw new Error("poisoned globalThis.setTimeout");
      };
      let applied = null;
      try {
        applied = await up(db, migrations, { lockTimeoutMs: 10000 });
      } finally {
        removePoisons();
      }
      assert(applied.appliedCount === 2, `poisoned up applied: ${JSON.stringify(applied)}`);
      assert(poisonInstalled === false, "promise poison removed by release path");
      const rows = await db.from("r4_poison_t").all();
      assert(rows.length === 1, "poisoned up seed row present");
      const st = await status(db, migrations);
      assert(st.healthy === true && st.applied.length === 2, "status healthy after poisoned up");
    } finally {
      removePoisons();
      await db.close();
      await inner.close();
    }
  });

  test("R4 permanent lock INSERT error propagates immediately instead of spinning to lock timeout", async () => {
    const inner = await openSqlite(":memory:");
    const provider = defineDbProvider({
      name: "r4-readonly-lock",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          if (s.includes("_lock") && s.trim().startsWith("INSERT")) {
            throw new Error("readonly lock insert secret");
          }
          return inner.execute(s, p ?? [], o);
        },
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_r4_ro",
          upSql: "CREATE TABLE r4_ro_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r4_ro_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const startedAt = Date.now();
      let err = null;
      try {
        await up(db, migrations, { lockTimeoutMs: 5000 });
      } catch (e) {
        err = e;
      }
      const elapsed = Date.now() - startedAt;
      assert(err instanceof DbError, `expected DbError, got ${err}`);
      assert(
        err.code !== "MIGRATION_LOCK_TIMEOUT",
        `permanent INSERT error must not spin to timeout, got ${err.code}`,
      );
      assert(err.code === "DATABASE", `permanent INSERT error code, got ${err.code}`);
      assert(!String(err.message).includes("readonly lock insert secret"), "insert error sanitized");
      assert(elapsed < 3000, `permanent INSERT error propagated immediately: ${elapsed}ms`);
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R4 lease renewal extends the lock expiry before each migration step", async () => {
    const inner = await openSqlite(":memory:");
    const renewals = [];
    const provider = defineDbProvider({
      name: "r4-renew-lock",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          const res = await inner.execute(s, p ?? [], o);
          if (
            s.trim().startsWith("UPDATE") &&
            s.includes("_lock") &&
            s.includes("lock_expires_at")
          ) {
            renewals.push({ sql: s, params: p ? [...p] : p, at: Date.now() });
          }
          return res;
        },
        transaction: (fn) => inner.transaction((tx) => fn(txConn(tx))),
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_r4_renew",
          upSql: "CREATE TABLE r4_renew_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r4_renew_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
        {
          version: 2,
          name: "seed_r4_renew",
          upSql: "INSERT INTO r4_renew_t (id) VALUES (1); INSERT INTO r4_renew_t (id) VALUES (2);",
          downSql: "DELETE FROM r4_renew_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const applied = await up(db, migrations);
      assert(applied.appliedCount === 2, "renewal up applied both steps");
      // Renewal UPDATEs set only lock_expires_at (params:
      // [expiry, module, owner]); the takeover UPDATE also sets
      // lock_owner and does not occur on a fresh lock.
      const stepRenewals = renewals.filter(
        (r) => Array.isArray(r.params) && r.params.length === 3 && r.sql.includes("SET \"lock_expires_at\""),
      );
      assert(stepRenewals.length >= 2, `renewal before each step: ${stepRenewals.length}`);
      for (const renewal of stepRenewals) {
        const expiry = Number(renewal.params[0]);
        assert(
          expiry >= renewal.at + 20000,
          `renewal expiry extends lease into the future: expiry=${expiry} at=${renewal.at}`,
        );
        assert(renewal.params[1] === "app", `renewal module param: ${renewal.params[1]}`);
        assert(
          typeof renewal.params[2] === "string" && renewal.params[2].length > 0,
          "renewal owner param present",
        );
      }
      const lockRows = await db.query("SELECT module FROM _vael_migrations_lock");
      assert(lockRows.length === 0, "lock row released after up");
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R4 fencing: a taken-over lease aborts with MIGRATION_LOCK_LOST before the step mutates", async () => {
    const inner = await openSqlite(":memory:");
    const seen = [];
    let armed = true;
    const provider = defineDbProvider({
      name: "r4-fence-lock",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          seen.push(s);
          const trimmed = s.trim();
          const isRenewal =
            trimmed.startsWith("UPDATE") &&
            s.includes("_vael_migrations_lock") &&
            s.includes("lock_expires_at") &&
            s.includes("SET \"lock_expires_at\"");
          if (armed && isRenewal) {
            armed = false;
            // A concurrent runner takes over the expired lease
            // between our acquire and the first pre-step renewal.
            await inner.execute(
              "UPDATE main.\"_vael_migrations_lock\" SET \"lock_owner\" = 'intruder-owner'",
            );
          }
          return inner.execute(s, p ?? [], o);
        },
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_r4_fence",
          upSql: "CREATE TABLE r4_fence_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r4_fence_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      await expectDbError(() => up(db, migrations), "MIGRATION_LOCK_LOST", "fenced lease renewal");
      assert(armed === false, "renewal hook fired");
      assert(
        !seen.some((s) => s.includes("r4_fence_t")),
        "migration statement never executed after fencing",
      );
      const tables = await inner.query(
        "SELECT name FROM main.sqlite_master WHERE type='table' AND name='r4_fence_t'",
      );
      assert(tables.length === 0, "fenced migration table not created");
      const history = await inner.query("SELECT COUNT(*) AS n FROM main.\"_vael_migrations\"");
      assert(Number(history[0].n) === 0, "no history row written after fencing");
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R4 concurrent runner takes over an expired lock row and releases it cleanly", async () => {
    const { inner, db } = await freshD1();
    try {
      await inner.execute(
        "CREATE TABLE IF NOT EXISTS main.\"_vael_migrations_lock\" (\"module\" TEXT NOT NULL PRIMARY KEY, \"lock_owner\" TEXT NOT NULL, \"lock_expires_at\" INTEGER NOT NULL)",
      );
      await inner.execute(
        "INSERT INTO main.\"_vael_migrations_lock\" (\"module\", \"lock_owner\", \"lock_expires_at\") VALUES ('app', 'dead-owner', 1)",
      );
      const migrations = [
        {
          version: 1,
          name: "create_r4_takeover",
          upSql: "CREATE TABLE r4_takeover_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r4_takeover_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      const applied = await up(db, migrations, { lockTimeoutMs: 5000 });
      assert(applied.appliedCount === 1, `takeover up applied: ${JSON.stringify(applied)}`);
      const lockRows = await db.query("SELECT module, lock_owner FROM _vael_migrations_lock");
      assert(lockRows.length === 0, "taken-over lock released after up");
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R5 CAS expiry guard: takeover fails when holder renews between SELECT and UPDATE", async () => {
    const inner = await openSqlite(":memory:");
    const takeoverSqls = [];
    const takeoverResults = [];
    let armed = true;
    const provider = defineDbProvider({
      name: "r5-cas-lock",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          const isTakeover =
            s.trim().startsWith("UPDATE") &&
            s.includes("_vael_migrations_lock") &&
            s.includes('SET "lock_owner"');
          if (armed && isTakeover) {
            armed = false;
            takeoverSqls.push(s);
            // The holder renews its lease between the contender's
            // SELECT (which saw the old, expired row) and its UPDATE.
            await inner.execute(
              "UPDATE main.\"_vael_migrations_lock\" SET \"lock_expires_at\" = ? WHERE \"lock_owner\" = 'dead-owner'",
              [Date.now() + 60000],
            );
          }
          const res = await inner.execute(s, p ?? [], o);
          if (isTakeover) takeoverResults.push(res.rowsAffected);
          return res;
        },
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      await inner.execute(
        "CREATE TABLE IF NOT EXISTS main.\"_vael_migrations_lock\" (\"module\" TEXT NOT NULL PRIMARY KEY, \"lock_owner\" TEXT NOT NULL, \"lock_expires_at\" INTEGER NOT NULL)",
      );
      await inner.execute(
        "INSERT INTO main.\"_vael_migrations_lock\" (\"module\", \"lock_owner\", \"lock_expires_at\") VALUES ('app', 'dead-owner', 1)",
      );
      const migrations = [
        {
          version: 1,
          name: "create_r5_cas",
          upSql: "CREATE TABLE r5_cas_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r5_cas_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      await expectDbError(
        () => up(db, migrations, { lockTimeoutMs: 800 }),
        "MIGRATION_LOCK_TIMEOUT",
        "R5 CAS takeover must not steal a renewed lease",
      );
      assert(armed === false, "takeover hook fired");
      assert(
        takeoverSqls.length >= 1 && takeoverSqls[0].includes('"lock_expires_at" <='),
        `takeover UPDATE carries the CAS expiry predicate: ${takeoverSqls[0]}`,
      );
      assert(
        takeoverResults.length >= 1 && takeoverResults.every((n) => n === 0),
        `takeover rowsAffected must be 0 after renewal: ${takeoverResults}`,
      );
      const lockRows = await inner.query(
        "SELECT lock_owner, lock_expires_at FROM main.\"_vael_migrations_lock\"",
      );
      assert(
        lockRows.length === 1 && lockRows[0].lock_owner === "dead-owner",
        `lease still owned by the renewing holder: ${JSON.stringify(lockRows)}`,
      );
      assert(Number(lockRows[0].lock_expires_at) > Date.now(), "renewed expiry is in the future");
      const tables = await inner.query(
        "SELECT name FROM main.sqlite_master WHERE type='table' AND name='r5_cas_t'",
      );
      assert(tables.length === 0, "migration never ran after the failed takeover");
    } finally {
      await db.close();
      await inner.close();
    }
  });

  test("R5 post-step fence: lease lost during a step fails before history/meta or commit", async () => {
    // Transactional provider: the lease is taken over while the
    // migration statement runs inside the tx; the fence inside the
    // same tx must abort and roll everything back.
    const innerTx = await openSqlite(":memory:");
    let armedTx = true;
    let tookOverTx = false;
    const txProvider = defineDbProvider({
      name: "r5-post-tx",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => innerTx.query(s, p ?? [], o),
        execute: (s, p, o) => innerTx.execute(s, p ?? [], o),
        transaction: (fn) =>
          innerTx.transaction((tx) =>
            fn({
              query: (s, p, o) => tx.query(s, p ?? [], o),
              execute: async (s, p, o) => {
                if (armedTx && s.includes("r5_post_tx_t")) {
                  armedTx = false;
                  tookOverTx = true;
                  await tx.execute(
                    "UPDATE main.\"_vael_migrations_lock\" SET \"lock_owner\" = 'intruder-r5'",
                    [],
                  );
                }
                return tx.execute(s, p ?? [], o);
              },
              savepoint: (name, cb) => tx.savepoint(name, (sp) => cb(txConn(sp))),
            }),
          ),
      }),
    });
    const dbTx = await open({ provider: txProvider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_r5_post_tx",
          upSql: "CREATE TABLE r5_post_tx_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r5_post_tx_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      await expectDbError(() => up(dbTx, migrations), "MIGRATION_LOCK_LOST", "R5 post-step fence (tx)");
      assert(tookOverTx, "tx takeover during the step fired");
      const tables = await innerTx.query(
        "SELECT name FROM main.sqlite_master WHERE type='table' AND name='r5_post_tx_t'",
      );
      assert(tables.length === 0, "rolled back: migration table not committed");
      const history = await innerTx.query("SELECT COUNT(*) AS n FROM main.\"_vael_migrations\"");
      assert(Number(history[0].n) === 0, "no history row written before the fence abort");
    } finally {
      await dbTx.close();
      await innerTx.close();
    }

    // Transactionless provider: the statement has already run when
    // the fence fires, so the dirty marker must remain and no clean
    // history/meta may be recorded.
    const innerPool = await openSqlite(":memory:");
    let armedPool = true;
    let tookOverPool = false;
    const poolProvider = defineDbProvider({
      name: "r5-post-pool",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => innerPool.query(s, p ?? [], o),
        execute: async (s, p, o) => {
          if (armedPool && s.includes("r5_post_pool_t")) {
            armedPool = false;
            tookOverPool = true;
            await innerPool.execute(
              "UPDATE main.\"_vael_migrations_lock\" SET \"lock_owner\" = 'intruder-r5-pool'",
              [],
            );
          }
          return innerPool.execute(s, p ?? [], o);
        },
      }),
    });
    const dbPool = await open({ provider: poolProvider, options: {} });
    try {
      const migrations = [
        {
          version: 1,
          name: "create_r5_post_pool",
          upSql: "CREATE TABLE r5_post_pool_t (id INTEGER PRIMARY KEY);",
          downSql: "DROP TABLE r5_post_pool_t;",
          checksum: "",
          hasDown: true,
          baseline: false,
        },
      ];
      await expectDbError(() => up(dbPool, migrations), "MIGRATION_LOCK_LOST", "R5 post-step fence (transactionless)");
      assert(tookOverPool, "pool takeover during the step fired");
      const st = await status(dbPool, migrations);
      assert(
        st.dirty !== null && Number(st.dirty.version) === 1,
        `dirty marker left in place, not cleared clean: ${JSON.stringify(st)}`,
      );
      assert(st.applied.length === 0, "no clean applied history recorded after fence abort");
      const history = await innerPool.query("SELECT COUNT(*) AS n FROM main.\"_vael_migrations\"");
      assert(Number(history[0].n) === 0, "no history row written before the fence abort");
      const tables = await innerPool.query(
        "SELECT name FROM main.sqlite_master WHERE type='table' AND name='r5_post_pool_t'",
      );
      assert(tables.length === 1, "transactionless statement ran; dirty marker guards reconcile");
    } finally {
      await dbPool.close();
      await innerPool.close();
    }
  });

  test("R5 makeCustomDatabase.close() succeeds under poisoned Promise.prototype.constructor getter", async () => {
    const inner = await openSqlite(":memory:");
    const savedCtorDesc = Object.getOwnPropertyDescriptor(Promise.prototype, "constructor");
    let poisonInstalled = false;
    let releaseClose = null;
    let closeCalls = 0;
    const installPoison = () => {
      if (poisonInstalled) return;
      poisonInstalled = true;
      Object.defineProperty(Promise.prototype, "constructor", {
        configurable: true,
        get() {
          throw new Error("poisoned Promise.prototype.constructor");
        },
      });
    };
    const removePoison = () => {
      if (savedCtorDesc) {
        Object.defineProperty(Promise.prototype, "constructor", savedCtorDesc);
      }
      poisonInstalled = false;
    };
    // Pin a promise with an own constructor (like the engine's
    // internal pinning) so awaiting it under the poison reads the
    // own property instead of the throwing prototype getter.
    const pinOwn = (p) => {
      try {
        Object.defineProperty(p, "constructor", {
          value: Promise,
          writable: false,
          enumerable: false,
          configurable: true,
        });
      } catch {}
      return p;
    };
    try {
      const provider = defineDbProvider({
        name: "r5-poison-close",
        dialect: "sqlite",
        open: async () => ({
          query: (s, p, o) => inner.query(s, p ?? [], o),
          execute: (s, p, o) => inner.execute(s, p ?? [], o),
          close: () => {
            closeCalls++;
            const gate = new Promise((res) => {
              releaseClose = res;
            });
            pinOwn(gate);
            installPoison();
            return gate.then(() => {
              removePoison();
            });
          },
        }),
      });
      const db = await open({ provider, options: {} });
      try {
        await db.execute("CREATE TABLE r5_close_t (id INTEGER PRIMARY KEY)");
        // The first close() runs the provider close, which installs
        // the poison synchronously; the second concurrent close()
        // awaits the in-flight close promise. Every internal await
        // in makeCustomDatabase.close() is pinned, so both succeed;
        // the gate handler removes the poison before completions
        // resume the test's own awaits.
        const firstClose = db.close();
        const secondClose = db.close();
        pinOwn(firstClose);
        pinOwn(secondClose);
        assert(poisonInstalled === true, "poison installed by provider close");
        assert(closeCalls === 1, `provider close called once, got ${closeCalls}`);
        releaseClose();
        await firstClose;
        await secondClose;
        assert(poisonInstalled === false, "poison removed by close completion");
        assert(closeCalls === 1, "concurrent closes shared one provider close");
        await expectDbError(() => db.query("SELECT 1"), "CLOSED", "query after poisoned close");
        await db.close();
      } finally {
        removePoison();
        if (releaseClose) releaseClose();
      }
    } finally {
      removePoison();
      await inner.close();
    }
  });

  test("R6 same-millisecond renewals succeed with a changed-rows provider (no false MIGRATION_LOCK_LOST)", async () => {
    const inner = await openSqlite(":memory:");
    // Every lock write (the acquire INSERT plus each renewal UPDATE),
    // recorded synchronously at execute() entry — BEFORE any await —
    // so `wallNow` is the provider-side instant closest to the impl's
    // sample that produced `newExpiry`. `Date.now` cannot be stubbed
    // to force this path: db_migrate captures `migrateDateNow` at
    // bootstrap, before test code runs. Same-millisecond execution is
    // therefore PROVEN from observed consecutive pairs below, not
    // manufactured by stubbing the clock.
    const lockWrites = [];
    // The same recording + changed-rows interception wraps both the
    // pool executor and the per-migration transaction executor (the
    // post-step fence renewal runs inside the tx). Existence of
    // `transaction` also puts migrate on its per-migration tx path,
    // where only BEGIN sits between the pre-step and post-step
    // renewals (the burst's comment-only steps execute zero
    // statements) — keeping consecutive lock writes well under a
    // millisecond apart. The transactionless
    // dirty-marker path inserts extra ledger writes between renewals
    // and stretches the gap past 1ms.
    // Stored lock expiry as last written through this provider. This
    // provider is the sole writer of the lock row and records every
    // lock write in `lockWrites`, so the last recorded expiry IS the
    // stored value a changed-rows provider compares against;
    // tracking it avoids an extra SELECT round-trip inside every
    // renewal (which would itself stretch the renewal-to-renewal gap
    // past 1ms on Lite).
    let storedLockExpiry = null;
    const makeExecute = (execFn) => async (s, p, o) => {
      const wallNow = Date.now();
      const isLockInsert =
        s.trim().startsWith("INSERT") &&
        s.includes("_vael_migrations_lock") &&
        Array.isArray(p) &&
        p.length === 3;
      const isRenewal =
        s.trim().startsWith("UPDATE") &&
        s.includes("_vael_migrations_lock") &&
        s.includes('SET "lock_expires_at"') &&
        !s.includes('SET "lock_owner"') &&
        Array.isArray(p) &&
        p.length === 3;
      if (isLockInsert) {
        // Acquire INSERT params: [module, owner, now + leaseMs].
        storedLockExpiry = Number(p[2]);
        lockWrites.push({ kind: "insert", wallNow, newExpiry: storedLockExpiry });
        return execFn(s, p ?? [], o);
      }
      if (isRenewal) {
        // Renewal UPDATE params: [nextExpiry, module, owner].
        const newExpiry = Number(p[0]);
        const existingVal = storedLockExpiry;
        storedLockExpiry = newExpiry;
        lockWrites.push({ kind: "renewal", wallNow, newExpiry });
        await execFn(s, p ?? [], o);
        // MySQL-style changed-rows semantics (CLIENT_FOUND_ROWS=0):
        // 0 iff the new expiry equals the stored value, else 1.
        return { rowsAffected: existingVal !== null && newExpiry !== existingVal ? 1 : 0 };
      }
      return execFn(s, p ?? [], o);
    };
    const provider = defineDbProvider({
      name: "r6-changed-rows",
      dialect: "sqlite",
      open: async () => ({
        query: (s, p, o) => inner.query(s, p ?? [], o),
        execute: makeExecute((s, p, o) => inner.execute(s, p ?? [], o)),
        transaction: (fn) =>
          inner.transaction((tx) => {
            const conn = txConn(tx);
            return fn({
              query: conn.query,
              execute: makeExecute(conn.execute),
              savepoint: conn.savepoint,
            });
          }),
      }),
    });
    const db = await open({ provider, options: {} });
    try {
      // Burst of 48 tiny no-op migrations (comment-only upSql: splits
      // to zero executable statements between the pre-step renewal and
      // the post-step fence renewal): those renewals, plus the acquire
      // INSERT, land back-to-back fast enough that consecutive lock
      // writes routinely share one wall-clock millisecond. The burst
      // is sized well past a token handful because on Lite a single
      // migration cycle (history + ledger-meta writes between the
      // post-step renewal of one step and the pre-step renewal of the
      // next) costs ~2ms — 96 renewal gaps make a same-millisecond
      // pair a practical certainty there, while the assert below still
      // fails loudly if none occurs.
      const migrations = [];
      for (let n = 1; n <= 48; n++) {
        migrations.push({
          version: n,
          name: `r6_renew_${n}`,
          upSql: "-- r6 no-op;",
          downSql: "-- r6 no-op;",
          checksum: "",
          hasDown: true,
          baseline: false,
        });
      }
      const applied = await up(db, migrations);
      assert(applied.appliedCount === 48, `R6 changed-rows up applied: ${JSON.stringify(applied)}`);
      const renewalWrites = lockWrites.filter((w) => w.kind === "renewal");
      assert(
        renewalWrites.length >= 48,
        `burst renewals observed: ${renewalWrites.length} (lockWrites=${JSON.stringify(lockWrites)})`,
      );
      for (let i = 1; i < lockWrites.length; i++) {
        assert(
          lockWrites[i].newExpiry > lockWrites[i - 1].newExpiry,
          `lock expiries strictly monotonic (same-ms safe): ${JSON.stringify(lockWrites)}`,
        );
      }
      // Deterministic same-ms proof: at least one renewal must have
      // run in the exact same wall-clock millisecond as the preceding
      // lock write AND taken the `rawNextExpiry <= lastExpiresAt`
      // branch, i.e. newExpiry === prevExpiry + 1 (not a fresh
      // wallNow + leaseMs). Zero such pairs means the burst never
      // exercised the same-ms path — fail loudly rather than pass on
      // monotonicity alone, which later-millisecond renewals satisfy
      // trivially.
      let sameMsBumps = 0;
      for (let i = 1; i < lockWrites.length; i++) {
        if (
          lockWrites[i].kind === "renewal" &&
          lockWrites[i].wallNow === lockWrites[i - 1].wallNow &&
          lockWrites[i].newExpiry === lockWrites[i - 1].newExpiry + 1
        ) {
          sameMsBumps++;
        }
      }
      assert(
        sameMsBumps >= 1,
        `R6: expected >= 1 same-millisecond renewal with wallNow === prevWallNow AND ` +
          `newExpiry === prevExpiry + 1 (rawNextExpiry <= lastExpiresAt +1 bump), got ` +
          `${sameMsBumps}; lockWrites=${JSON.stringify(lockWrites)}`,
      );
    } finally {
      await db.close();
      await inner.close();
    }
  });

}
