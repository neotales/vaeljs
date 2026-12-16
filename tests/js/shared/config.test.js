import test from "vael:test";
import assert from "vael:assert";
import * as fs from "vael:fs";
import { platform } from "vael:os";
import {
  ConfigError,
  ConfigSnapshot,
  ConfigBuilder,
  createBuilder,
  SecretValue,
  loadConfig,
  loadConfigSync,
  mapSource,
  envSource,
  dotenvSource,
  jsonSource,
  jsoncSource,
  tomlSource,
  yamlSource,
  defineProvider,
} from "vael:config";
import { keepassSource } from "vael:config/keepass";
import { create as createKeepass } from "vael:keepass";

const sep = platform === "windows" ? "\\" : "/";
function join(dir, name) { return `${dir}${sep}${name}`; }
function withTempDir(fn) {
  const dir = fs.mkdtempSync();
  try { return fn(dir); } finally { fs.rmSync(dir, { recursive: true }); }
}
function throwsCode(fn, code) {
  let err;
  try { fn(); } catch (e) { err = e; }
  assert.ok(err instanceof ConfigError, `expected ConfigError ${code}, got ${err}`);
  assert.strictEquals(err.code, code);
}

test("vael:config registry inventory and identity", async () => {
  const dyn = await import("vael:config");
  const registry = Vael.getBuiltInModule("vael:config");
  assert.strictEquals(Object.isFrozen(registry), true);
  assert.strictEquals(dyn.loadConfig, registry.loadConfig);
  assert.strictEquals(dyn.loadConfigSync, loadConfigSync);
  const list = Vael.getBuiltInModulesList();
  assert.ok(list.includes("vael:config"), "vael:config in builtin list");
  assert.ok(list.includes("vael:config/keepass"), "vael:config/keepass in builtin list");
  assert.strictEquals(typeof keepassSource, "function");
});

test("map source, precedence, deep merge, typed getters", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ server: { host: "localhost", port: 8080 }, debug: false }, { name: "defaults" }),
    mapSource({ server: { port: 9090 } }, { name: "override" }),
  ]});
  assert.ok(cfg instanceof ConfigSnapshot);
  assert.strictEquals(cfg.getString("server.host"), "localhost");
  assert.strictEquals(cfg.getNumber("server.port"), 9090);
  assert.strictEquals(cfg.getBoolean("debug"), false);
  assert.strictEquals(cfg.has("server.port"), true);
  assert.strictEquals(cfg.has("nope"), false);
  assert.strictEquals(cfg.get("missing"), undefined);
  assert.strictEquals(cfg.get("missing", "fb"), "fb");
  throwsCode(() => cfg.require("missing"), "VAEL_CONFIG_NOT_FOUND");
  throwsCode(() => cfg.getString("server.port"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getNumber("server.host"), "VAEL_CONFIG_TYPE_ERROR");
  assert.equals([...cfg.keys()].sort(), ["debug", "server"]);
  assert.equals([...cfg.keys("server")].sort(), ["host", "port"]);
});

test("env source with prefix, separator, case, allowlist", () => {
  const cfg = loadConfigSync({ sources: [
    envSource({ name: "env", prefix: "APP_", separator: "__", case: "lower", vars: { APP_HTTP__PORT: "1234", OTHER: "x" } }),
  ]});
  assert.strictEquals(cfg.getString("http.port"), "1234");
  const cfg2 = loadConfigSync({ sources: [
    envSource({ name: "env2", vars: { A: "1", B: "2" }, allow: ["A"] }),
  ]});
  assert.strictEquals(cfg2.getString("A"), "1");
  assert.strictEquals(cfg2.has("B"), false);
});

test("all file sources: dotenv, json, jsonc, toml, yaml", () => {
  withTempDir((dir) => {
    fs.writeTextFileSync(join(dir, "app.env"), "NAME=vael\nPORT=7000\n");
    fs.writeTextFileSync(join(dir, "a.json"), JSON.stringify({ json: { ok: true, n: 1 } }));
    fs.writeTextFileSync(join(dir, "a.jsonc"), '{ // comment\n "jsonc": { "ok": true } }');
    fs.writeTextFileSync(join(dir, "a.toml"), '[toml]\nok = true\nn = 2\n');
    fs.writeTextFileSync(join(dir, "a.yaml"), "yaml:\n  ok: true\n  n: 3\n");
    const cfg = loadConfigSync({ sources: [
      dotenvSource({ name: "dotenv", path: join(dir, "app.env") }),
      jsonSource({ name: "json", path: join(dir, "a.json") }),
      jsoncSource({ name: "jsonc", path: join(dir, "a.jsonc") }),
      tomlSource({ name: "toml", path: join(dir, "a.toml") }),
      yamlSource({ name: "yaml", path: join(dir, "a.yaml") }),
    ]});
    assert.strictEquals(cfg.getString("NAME"), "vael");
    assert.strictEquals(cfg.getString("PORT"), "7000");
    assert.strictEquals(cfg.getBoolean("json.ok"), true);
    assert.strictEquals(cfg.getBoolean("jsonc.ok"), true);
    assert.strictEquals(cfg.getBoolean("toml.ok"), true);
    assert.strictEquals(cfg.getBoolean("yaml.ok"), true);
    assert.strictEquals(cfg.getNumber("yaml.n"), 3);
  });
});

test("optional vs required missing files", () => {
  withTempDir((dir) => {
    const missing = join(dir, "nope.json");
    const ok = loadConfigSync({ sources: [jsonSource({ name: "opt", path: missing, optional: true })] });
    assert.strictEquals(ok.has("anything"), false);
    throwsCode(() => loadConfigSync({ sources: [jsonSource({ name: "req", path: missing })] }), "VAEL_CONFIG_NOT_FOUND");
  });
});

test("explain provenance reports provider name and sourceIndex, secret redacted", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ a: 1, pw: "first" }, { name: "low", secretPaths: ["pw"] }),
    mapSource({ a: 2 }, { name: "high" }),
  ]});
  const ex = cfg.explain("a");
  assert.strictEquals(ex.exists, true);
  assert.strictEquals(ex.origin, "high");
  assert.strictEquals(ex.layers.length, 2);
  assert.strictEquals(ex.layers[0].source, "low");
  assert.strictEquals(ex.layers[0].sourceIndex, 0);
  assert.strictEquals(ex.layers[0].active, false);
  assert.strictEquals(ex.layers[1].active, true);
  assert.strictEquals(ex.layers[1].sourceIndex, 1);
  const pw = cfg.explain("pw");
  assert.strictEquals(pw.secret, true);
  assert.strictEquals(pw.layers[0].secret, true);
  assert.strictEquals(pw.layers[0].preview, "[REDACTED]");
  assert.ok(!JSON.stringify(pw).includes("first"), "explain must not leak secret");
});

test("custom providers: sync, async, plain objects, ASYNC_PROVIDER", async () => {
  const syncP = defineProvider({ name: "syncp", loadSync: () => ({ s: 1 }) });
  const cfg = loadConfigSync({ sources: [mapSource({ s: 0 }, { name: "base" }), syncP] });
  assert.strictEquals(cfg.getNumber("s"), 1);
  assert.strictEquals(cfg.explain("s").origin, "syncp");

  const plain = { name: "plain", loadSync: () => ({ p: 2 }) };
  assert.strictEquals(loadConfigSync({ sources: [plain] }).getNumber("p"), 2);

  const asyncP = { name: "asyncp", load: async () => ({ a: 3 }) };
  assert.strictEquals((await loadConfig({ sources: [asyncP] })).getNumber("a"), 3);
  throwsCode(() => loadConfigSync({ sources: [asyncP] }), "VAEL_CONFIG_ASYNC_PROVIDER");

  const asyncViaDefine = defineProvider({ name: "asyncp2", load: async () => ({ b: 4 }) });
  assert.strictEquals((await loadConfig({ sources: [asyncViaDefine] })).getNumber("b"), 4);

  // optional custom provider that throws contributes nothing
  const bad = { name: "bad", optional: true, loadSync: () => { throw new Error("boom"); } };
  assert.strictEquals(loadConfigSync({ sources: [bad, mapSource({ ok: true }, { name: "m" })] }).getBoolean("ok"), true);
  // required custom provider that throws -> PROVIDER_ERROR
  throwsCode(() => loadConfigSync({ sources: [{ name: "bad2", loadSync: () => { throw new Error("x"); } }] }), "VAEL_CONFIG_PROVIDER_ERROR");
});

test("SecretValue redaction across surfaces", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ user: "bob", pw: "hunter2" }, { name: "m", secretPaths: ["pw"] }),
  ]});
  const sec = cfg.getSecret("pw");
  assert.ok(sec instanceof SecretValue);
  assert.strictEquals(sec.expose(), "hunter2");
  assert.strictEquals(String(sec), "[REDACTED]");
  assert.strictEquals(sec.toString(), "[REDACTED]");
  assert.strictEquals(JSON.stringify(sec), '"[REDACTED]"');
  assert.strictEquals(sec[Symbol.for("nodejs.util.inspect.custom")](), "[REDACTED]");
  assert.strictEquals(cfg.toObject().pw, "[REDACTED]");
  assert.strictEquals(JSON.stringify(cfg.toJSON()).includes("hunter2"), false);
  throwsCode(() => cfg.getString("pw"), "VAEL_CONFIG_TYPE_ERROR");
  const got = cfg.get("pw");
  assert.ok(got instanceof SecretValue);
  assert.strictEquals(got.expose(), "hunter2");
});

test("global secretPaths option", () => {
  const cfg = loadConfigSync({ sources: [mapSource({ api: { key: "k1" } }, { name: "m" })], secretPaths: ["api.key"] });
  assert.strictEquals(cfg.toObject().api.key, "[REDACTED]");
  assert.strictEquals(cfg.getSecret("api.key").expose(), "k1");
});

test("Standard Schema v1 validation pass and fail", () => {
  const schema = {
    "~standard": {
      version: 1,
      vendor: "test",
      validate(value) {
        if (value && value.port === 8080) return { value };
        return { issues: [{ message: "port must be 8080", path: ["port"] }] };
      },
    },
  };
  const ok = loadConfigSync({ sources: [mapSource({ port: 8080 }, { name: "m" })], schema });
  assert.ok(ok instanceof ConfigSnapshot);
  assert.strictEquals(ok.validate(schema).port, 8080);
  throwsCode(() => loadConfigSync({ sources: [mapSource({ port: 1 }, { name: "m" })], schema }), "VAEL_CONFIG_VALIDATION_ERROR");
  throwsCode(() => ok.validate({ "~standard": { version: 1, vendor: "t", validate: () => ({ issues: [{ message: "no" }] }) } }), "VAEL_CONFIG_VALIDATION_ERROR");
});

test("prototype pollution defense", () => {
  const evil = JSON.parse('{"__proto__": {"polluted": true}}');
  throwsCode(() => loadConfigSync({ sources: [mapSource(evil, { name: "m" })] }), "VAEL_CONFIG_INVALID_OPTION");
  const evil2 = JSON.parse('{"a": {"constructor": {"x": 1}}}');
  throwsCode(() => loadConfigSync({ sources: [mapSource(evil2, { name: "m" })] }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals({}.polluted, undefined);
  const cfg = loadConfigSync({ sources: [mapSource({ safe: 1 }, { name: "m" })] });
  assert.strictEquals(cfg.toObject().safe, 1);
});

test("vael:config/keepass roundtrip via vael:keepass-created vault", () => {
  withTempDir((dir) => {
    const vault = join(dir, "vault.kdbx");
    const db = createKeepass();
    const group = db.createGroup(db.rootGroup().uuid, { name: "database" });
    db.createEntry(group.uuid, { title: "primary", username: "svc", password: "s3cr3t-pw" });
    db.saveFileSync(vault, { password: "vault-password" });
    db.close();

    const cfg = loadConfigSync({ sources: [
      keepassSource({ name: "vault", path: vault, password: "vault-password" }),
    ]});
    assert.strictEquals(cfg.getSecret("database.primary").expose(), "s3cr3t-pw");
    // automatically secret:
    assert.strictEquals(cfg.toObject().database.primary, "[REDACTED]");
    assert.ok(!JSON.stringify(cfg.explain("database.primary")).includes("s3cr3t"));
    throwsCode(() => cfg.getString("database.primary"), "VAEL_CONFIG_TYPE_ERROR");
  });
});

test("secret arrays of objects are redacted before descending", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ tokens: [{ password: "TOPSECRET" }] }, { name: "m", secretPaths: ["tokens"] }),
  ]});
  assert.strictEquals(cfg.toObject().tokens, "[REDACTED]");
  assert.ok(!JSON.stringify(cfg.toJSON()).includes("TOPSECRET"), "toJSON must not leak secret array elements");
  assert.ok(!JSON.stringify(cfg.explain("tokens")).includes("TOPSECRET"), "explain must not leak secret array elements");
  // get() materializes secret leaves as SecretValue, never plaintext.
  const got = cfg.get("tokens");
  assert.strictEquals(got[0].password instanceof SecretValue, true);
  assert.strictEquals(got[0].password.expose(), "TOPSECRET");
  assert.ok(!JSON.stringify(cfg.get("tokens")).includes("TOPSECRET"), "get() must not serialize secret array elements in plaintext");
  throwsCode(() => cfg.getString("tokens"), "VAEL_CONFIG_TYPE_ERROR");
});

test("wire protocol tags cannot collide with ordinary data keys", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ "$vael_datetime": "not-a-date", "$vael_i128": "not-an-int", nested: { "$vael_secret": true } }, { name: "m" }),
  ]});
  assert.strictEquals(cfg.getString("$vael_datetime"), "not-a-date");
  assert.strictEquals(cfg.getString("$vael_i128"), "not-an-int");
  assert.strictEquals(cfg.getBoolean("nested.$vael_secret"), true);
  assert.strictEquals(cfg.toObject()["$vael_datetime"], "not-a-date");
  // Literal dotted keys stay one segment end-to-end.
  const dotted = loadConfigSync({ sources: [
    mapSource({ "a.b": "flat", a: { b: "nested" } }, { name: "m" }),
  ]});
  assert.strictEquals(dotted.toObject()["a.b"], "flat");
  assert.strictEquals(dotted.getString("a.b"), "nested");
});

test("bigint roundtrip and getNumber safe-range rejection", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ big: 9007199254740993n, small: 42n, neg: -9007199254740993n }, { name: "m" }),
  ]});
  assert.strictEquals(cfg.getBigInt("big"), 9007199254740993n);
  assert.strictEquals(cfg.getBigInt("neg"), -9007199254740993n);
  assert.strictEquals(cfg.getNumber("small"), 42);
  throwsCode(() => cfg.getNumber("big"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getNumber("neg"), "VAEL_CONFIG_TYPE_ERROR");
  assert.strictEquals(cfg.toObject().big, 9007199254740993n);
});

test("explain resolves shadowed paths against the merged tree", () => {
  const shadowed = loadConfigSync({ sources: [
    mapSource({ a: { b: "old" } }, { name: "low" }),
    mapSource({ a: 3 }, { name: "high" }),
  ]});
  const ex = shadowed.explain("a.b");
  assert.strictEquals(ex.exists, false);
  assert.strictEquals(ex.origin, undefined);
  assert.ok(ex.layers.every((l) => l.active === false), "shadowed path must have no active layer");
  const reversed = loadConfigSync({ sources: [
    mapSource({ a: 3 }, { name: "low" }),
    mapSource({ a: { b: "new" } }, { name: "high" }),
  ]});
  const ex2 = reversed.explain("a.b");
  assert.strictEquals(ex2.exists, true);
  assert.strictEquals(ex2.origin, "high");
  assert.strictEquals(ex2.layers.find((l) => l.source === "high").active, true);
  assert.strictEquals(reversed.origin("a.b"), "high");
  assert.strictEquals(shadowed.origin("a.b"), undefined);
});

test("strict option validation fails closed", () => {
  throwsCode(() => mapSource({ x: 1 }, { secret: "false" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => mapSource({ x: 1 }, { secretPaths: "pw" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => mapSource({ x: 1 }, { secretPaths: [""] }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => mapSource({ x: 1 }, { secretPaths: [42] }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => envSource({ allow: "A" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => loadConfigSync({ sources: [{ kind: "map", name: "raw", secret: "false", data: { x: 1 } }] }), "VAEL_CONFIG_INVALID_OPTION");
  // allow: [] denies every environment variable (distinguished from omitted).
  const denied = loadConfigSync({ sources: [envSource({ name: "e", vars: { A: "1" }, allow: [] })] });
  assert.strictEquals(denied.has("A"), false);
  // Proxy option objects are rejected without running traps-as-validation.
  throwsCode(() => mapSource({ x: 1 }, new Proxy({}, {})), "VAEL_CONFIG_INVALID_OPTION");
});

test("dotenv interpolation flags are honored or rejected, never ignored", () => {
  withTempDir((dir) => {
    const p = join(dir, "app.env");
    fs.writeTextFileSync(p, "BASE=hello\nDERIVED=${BASE}-world\n");
    const plain = loadConfigSync({ sources: [dotenvSource({ name: "d", path: p, noInterpolate: true })] });
    assert.strictEquals(plain.getString("DERIVED"), "${BASE}-world");
    const interp = loadConfigSync({ sources: [dotenvSource({ name: "d2", path: p })] });
    assert.strictEquals(interp.getString("DERIVED"), "hello-world");
    throwsCode(() => dotenvSource({ path: p, interpolate: true, noInterpolate: true }), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => dotenvSource({ path: p, interpolate: "false" }), "VAEL_CONFIG_INVALID_OPTION");
  });
});

test("loadConfigSync never invokes async providers", () => {
  let calls = 0;
  const asyncOnly = { name: "async-only", load: async () => { calls += 1; return { a: 1 }; } };
  throwsCode(() => loadConfigSync({ sources: [asyncOnly] }), "VAEL_CONFIG_ASYNC_PROVIDER");
  assert.strictEquals(calls, 0);
});

test("echoing Standard Schema validator cannot leak secrets in issues", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ pw: "TOPSECRET", port: 1 }, { name: "m", secretPaths: ["pw"] }),
  ]});
  const schema = {
    "~standard": {
      version: 1, vendor: "test",
      validate(value) {
        return { issues: [{ message: `pw is ${value.pw && value.pw.expose ? value.pw.expose() : value.pw}`, path: ["pw"] }] };
      },
    },
  };
  let err;
  try { cfg.validate(schema); } catch (e) { err = e; }
  assert.ok(err instanceof ConfigError);
  assert.ok(!JSON.stringify(err.issues).includes("TOPSECRET"), "validator issue must be sanitized");
  // Function validators throwing ConfigError see messages scrubbed too.
  let err2;
  try {
    cfg.validate(() => { throw new ConfigError("VAEL_CONFIG_VALIDATION_ERROR", "bad pw TOPSECRET"); });
  } catch (e) { err2 = e; }
  assert.ok(err2 instanceof ConfigError);
  assert.ok(!String(err2.message).includes("TOPSECRET"), "function validator message must be scrubbed");
});

test("ConfigBuilder, child(), and origin() ergonomie surface", async () => {
  const cfg = createBuilder()
    .addMap({ server: { host: "localhost", port: 8080 } }, { name: "base" })
    .addEnv({ name: "env", vars: { APP_MODE: "prod" } })
    .addProvider({ name: "extra", loadSync: () => ({ extra: true }) })
    .loadSync();
  assert.strictEquals(cfg.getString("server.host"), "localhost");
  assert.strictEquals(cfg.child("server").getString("host"), "localhost");
  assert.strictEquals(cfg.child("server").getNumber("port"), 8080);
  assert.strictEquals(cfg.origin("server.host"), "base");
  const asyncCfg = await createBuilder().addMap({ n: 5 }, { name: "m" }).load();
  assert.strictEquals(asyncCfg.getNumber("n"), 5);
  assert.ok(Object.isFrozen(ConfigBuilder.prototype), "builder prototype frozen");
  assert.ok(Object.isFrozen(ConfigSnapshot.prototype), "snapshot prototype frozen");
});

test("dangerous keys rejected from JSON file sources too", () => {
  withTempDir((dir) => {
    const p = join(dir, "evil.json");
    fs.writeTextFileSync(p, '{"__proto__": {"polluted": true}}');
    throwsCode(() => loadConfigSync({ sources: [jsonSource({ name: "j", path: p })] }), "VAEL_CONFIG_PARSE_ERROR");
    assert.strictEquals({}.polluted, undefined);
  });
});

test("keepass descriptor never exposes credentials", () => {
  withTempDir((dir) => {
    const src = keepassSource({ name: "vault", path: join(dir, "v.kdbx"), password: "master-hunter2" });
    assert.ok(!("password" in src), "password must not be an own property");
    assert.ok(!JSON.stringify(src).includes("master-hunter2"), "JSON.stringify must not leak password");
    assert.ok(!String(src).includes("master-hunter2"));
  });
});

test("typed node input encoding: literal $vael_i128 map never becomes bigint", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ "$vael_i128": "42", real: 42n }, { name: "m" }),
  ]});
  assert.strictEquals(cfg.getString("$vael_i128"), "42");
  assert.strictEquals(cfg.getBigInt("real"), 42n);
  throwsCode(() => loadConfigSync({ sources: [
    mapSource({ big: 2n ** 200n }, { name: "m2" }),
  ]}), "VAEL_CONFIG_INVALID_OPTION");
});

test("explain marks only the true winner active for duplicate default names", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ a: 1 }),
    mapSource({ a: 2 }),
  ]});
  const ex = cfg.explain("a");
  assert.strictEquals(ex.layers.length, 2);
  assert.strictEquals(ex.layers[0].source, "map");
  assert.strictEquals(ex.layers[1].source, "map");
  assert.strictEquals(ex.layers[0].active, false);
  assert.strictEquals(ex.layers[1].active, true);
  assert.strictEquals(ex.originIndex, 1);
});

test("ConfigSnapshot exposes no raw-node lookup (_hit removed)", () => {
  assert.strictEquals(("_hit" in ConfigSnapshot.prototype), false);
  const cfg = loadConfigSync({ sources: [mapSource({ a: 1 }, { name: "m" })] });
  assert.strictEquals(("_hit" in cfg), false);
  assert.strictEquals(cfg._hit, undefined);
});

test("segment-array secretPaths mark a literal dotted key secret only", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ "a.b": "flat-secret", a: { b: "nested" } }, { name: "m", secretPaths: [["a.b"]] }),
  ]});
  assert.strictEquals(cfg.toObject()["a.b"], "[REDACTED]");
  assert.strictEquals(cfg.toObject().a.b, "nested");
});

test("child validate() matches secret paths relative to the child prefix", () => {
  const cfg = loadConfigSync({ sources: [
    mapSource({ sub: { pw: 424242, port: 1 } }, { name: "m", secretPaths: ["sub.pw"] }),
  ]});
  const child = cfg.child("sub");
  const schema = {
    "~standard": {
      version: 1, vendor: "test",
      validate(value) {
        return { issues: [{ message: "bad pw 424242", path: ["pw"] }] };
      },
    },
  };
  let err;
  try { child.validate(schema); } catch (e) { err = e; }
  assert.ok(err instanceof ConfigError);
  assert.ok(!JSON.stringify(err.issues).includes("424242"), "child numeric secret must be scrubbed");
  assert.strictEquals(err.issues[0].message, "[REDACTED]");
});

test("async schema validators are awaited by loadConfig and rejected by loadConfigSync", async () => {
  const asyncSchema = {
    "~standard": {
      version: 1, vendor: "test",
      async validate(value) {
        return { issues: [{ message: "nope", path: ["a"] }] };
      },
    },
  };
  let err;
  try {
    await loadConfig({ sources: [mapSource({ a: 1 }, { name: "m" })], schema: asyncSchema });
  } catch (e) { err = e; }
  assert.ok(err instanceof ConfigError, "async schema issue must surface from loadConfig");
  assert.strictEquals(err.code, "VAEL_CONFIG_VALIDATION_ERROR");
  throwsCode(
    () => loadConfigSync({ sources: [mapSource({ a: 1 }, { name: "m" })], schema: asyncSchema }),
    "VAEL_CONFIG_ASYNC_PROVIDER",
  );
  const okAsync = await loadConfig({
    sources: [mapSource({ a: 1 }, { name: "m" })],
    schema: async (value) => value,
  });
  assert.strictEquals(okAsync.getNumber("a"), 1);
});

test("explicit null on allow/interpolate is rejected at the JS boundary", () => {
  throwsCode(() => loadConfigSync({ sources: [
    { kind: "env", name: "e", vars: { A: "1" }, allow: null },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => dotenvSource({ path: "/tmp/x.env", interpolate: null }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => envSource({ allow: null }), "VAEL_CONFIG_INVALID_OPTION");
});

test("keepass credentials are not reachable via any global registry", () => {
  const src = keepassSource({ name: "vault", path: "/tmp/v.kdbx", password: "hunter2" });
  assert.strictEquals(globalThis[Symbol.for("vael.config.keepassCredentials")], undefined);
  assert.ok(!JSON.stringify(src).includes("hunter2"));
});
