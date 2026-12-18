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
  buildConfig,
  buildConfigSync,
  map,
  env,
  dotenvFile,
  jsonFile,
  jsoncFile,
  tomlFile,
  yamlFile,
  defineProvider,
} from "vael:config";
import { keepassFile } from "vael:config/keepass";
import { jsonFile as jsonFileSub } from "vael:config/json";
import { jsoncFile as jsoncFileSub } from "vael:config/jsonc";
import { tomlFile as tomlFileSub } from "vael:config/toml";
import { yamlFile as yamlFileSub } from "vael:config/yaml";
import { dotenvFile as dotenvFileSub } from "vael:config/dotenv";
import { env as envSub } from "vael:config/env";
import { map as mapSub } from "vael:config/map";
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
  assert.strictEquals(dyn.buildConfig, registry.buildConfig);
  assert.strictEquals(dyn.buildConfigSync, buildConfigSync);
  const list = Vael.getBuiltInModulesList();
  assert.ok(list.includes("vael:config"), "vael:config in builtin list");
  assert.ok(list.includes("vael:config/keepass"), "vael:config/keepass in builtin list");
  assert.strictEquals(typeof keepassFile, "function");
});

test("map source, precedence, deep merge, typed getters", () => {
  const cfg = buildConfigSync({ sources: [
    map("defaults", { server: { host: "localhost", port: 8080 }, debug: false }),
    map("override", { server: { port: 9090 } }),
  ]});
  assert.ok(cfg instanceof ConfigSnapshot);
  assert.strictEquals(cfg.get("server.host"), "localhost");
  assert.strictEquals(cfg.getNumber("server.port"), 9090);
  assert.strictEquals(cfg.getBoolean("debug"), false);
  assert.strictEquals(cfg.has("server.port"), true);
  assert.strictEquals(cfg.has("nope"), false);
  assert.strictEquals(cfg.get("missing"), undefined);
  assert.strictEquals(cfg.tryGet("missing", "fb"), "fb");
  throwsCode(() => cfg.require("missing"), "VAEL_CONFIG_NOT_FOUND");
  throwsCode(() => cfg.get("server.port"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getNumber("server.host"), "VAEL_CONFIG_TYPE_ERROR");
  assert.equals([...cfg.keys()].sort(), ["debug", "server"]);
  assert.equals([...cfg.keys("server")].sort(), ["host", "port"]);
});

test("env source with prefix, separator, case, allowlist", () => {
  const cfg = buildConfigSync({ sources: [
    env({ name: "env", prefix: "APP_", separator: "__", case: "lower", vars: { APP_HTTP__PORT: "1234", OTHER: "x" } }),
  ]});
  assert.strictEquals(cfg.get("http.port"), "1234");
  const cfg2 = buildConfigSync({ sources: [
    env({ name: "env2", vars: { A: "1", B: "2" }, allow: ["A"] }),
  ]});
  assert.strictEquals(cfg2.get("A"), "1");
  assert.strictEquals(cfg2.has("B"), false);
});

test("all file sources: dotenv, json, jsonc, toml, yaml", () => {
  withTempDir((dir) => {
    fs.writeTextFileSync(join(dir, "app.env"), "NAME=vael\nPORT=7000\n");
    fs.writeTextFileSync(join(dir, "a.json"), JSON.stringify({ json: { ok: true, n: 1 } }));
    fs.writeTextFileSync(join(dir, "a.jsonc"), '{ // comment\n "jsonc": { "ok": true } }');
    fs.writeTextFileSync(join(dir, "a.toml"), '[toml]\nok = true\nn = 2\n');
    fs.writeTextFileSync(join(dir, "a.yaml"), "yaml:\n  ok: true\n  n: 3\n");
    const cfg = buildConfigSync({ sources: [
      dotenvFile({ name: "dotenv", path: join(dir, "app.env") }),
      jsonFile({ name: "json", path: join(dir, "a.json") }),
      jsoncFile({ name: "jsonc", path: join(dir, "a.jsonc") }),
      tomlFile({ name: "toml", path: join(dir, "a.toml") }),
      yamlFile({ name: "yaml", path: join(dir, "a.yaml") }),
    ]});
    assert.strictEquals(cfg.get("NAME"), "vael");
    assert.strictEquals(cfg.get("PORT"), "7000");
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
    const ok = buildConfigSync({ sources: [jsonFile({ name: "opt", path: missing, optional: true })] });
    assert.strictEquals(ok.has("anything"), false);
    throwsCode(() => buildConfigSync({ sources: [jsonFile({ name: "req", path: missing })] }), "VAEL_CONFIG_NOT_FOUND");
  });
});

test("explain provenance reports provider name and sourceIndex, secret redacted", () => {
  const cfg = buildConfigSync({ sources: [
    map({ values: { a: 1, pw: "first" }, name: "low", secretPaths: ["pw"] }),
    map("high", { a: 2 }),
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
  const cfg = buildConfigSync({ sources: [map("base", { s: 0 }), syncP] });
  assert.strictEquals(cfg.getNumber("s"), 1);
  assert.strictEquals(cfg.explain("s").origin, "syncp");

  const plain = { name: "plain", loadSync: () => ({ p: 2 }) };
  assert.strictEquals(buildConfigSync({ sources: [plain] }).getNumber("p"), 2);

  const asyncP = { name: "asyncp", load: async () => ({ a: 3 }) };
  assert.strictEquals((await buildConfig({ sources: [asyncP] })).getNumber("a"), 3);
  throwsCode(() => buildConfigSync({ sources: [asyncP] }), "VAEL_CONFIG_ASYNC_PROVIDER");

  const asyncViaDefine = defineProvider({ name: "asyncp2", load: async () => ({ b: 4 }) });
  assert.strictEquals((await buildConfig({ sources: [asyncViaDefine] })).getNumber("b"), 4);

  // optional custom provider that throws contributes nothing
  const bad = { name: "bad", optional: true, loadSync: () => { throw new Error("boom"); } };
  assert.strictEquals(buildConfigSync({ sources: [bad, map("m", { ok: true })] }).getBoolean("ok"), true);
  // required custom provider that throws -> PROVIDER_ERROR
  throwsCode(() => buildConfigSync({ sources: [{ name: "bad2", loadSync: () => { throw new Error("x"); } }] }), "VAEL_CONFIG_PROVIDER_ERROR");
});

test("SecretValue redaction across surfaces", () => {
  const cfg = buildConfigSync({ sources: [
    map({ values: { user: "bob", pw: "hunter2" }, name: "m", secretPaths: ["pw"] }),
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
  throwsCode(() => cfg.get("pw"), "VAEL_CONFIG_TYPE_ERROR");
  const got = cfg.getValue("pw");
  assert.ok(got instanceof SecretValue);
  assert.strictEquals(got.expose(), "hunter2");
});

test("global secretPaths option", () => {
  const cfg = buildConfigSync({ sources: [map("m", { api: { key: "k1" } })], secretPaths: ["api.key"] });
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
  const ok = buildConfigSync({ sources: [map("m", { port: 8080 })], schema });
  assert.ok(ok instanceof ConfigSnapshot);
  assert.strictEquals(ok.validate(schema).port, 8080);
  throwsCode(() => buildConfigSync({ sources: [map("m", { port: 1 })], schema }), "VAEL_CONFIG_VALIDATION_ERROR");
  throwsCode(() => ok.validate({ "~standard": { version: 1, vendor: "t", validate: () => ({ issues: [{ message: "no" }] }) } }), "VAEL_CONFIG_VALIDATION_ERROR");
});

test("prototype pollution defense", () => {
  const evil = JSON.parse('{"__proto__": {"polluted": true}}');
  throwsCode(() => buildConfigSync({ sources: [map("m", evil)] }), "VAEL_CONFIG_INVALID_OPTION");
  const evil2 = JSON.parse('{"a": {"constructor": {"x": 1}}}');
  throwsCode(() => buildConfigSync({ sources: [map("m", evil2)] }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals({}.polluted, undefined);
  const cfg = buildConfigSync({ sources: [map("m", { safe: 1 })] });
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

    const cfg = buildConfigSync({ sources: [
      keepassFile({ name: "vault", path: vault, password: "vault-password" }),
    ]});
    assert.strictEquals(cfg.getSecret("database.primary").expose(), "s3cr3t-pw");
    // automatically secret:
    assert.strictEquals(cfg.toObject().database.primary, "[REDACTED]");
    assert.ok(!JSON.stringify(cfg.explain("database.primary")).includes("s3cr3t"));
    throwsCode(() => cfg.get("database.primary"), "VAEL_CONFIG_TYPE_ERROR");
  });
});

test("secret arrays of objects are redacted before descending", () => {
  const cfg = buildConfigSync({ sources: [
    map({ values: { tokens: [{ password: "TOPSECRET" }] }, name: "m", secretPaths: ["tokens"] }),
  ]});
  assert.strictEquals(cfg.toObject().tokens, "[REDACTED]");
  assert.ok(!JSON.stringify(cfg.toJSON()).includes("TOPSECRET"), "toJSON must not leak secret array elements");
  assert.ok(!JSON.stringify(cfg.explain("tokens")).includes("TOPSECRET"), "explain must not leak secret array elements");
  // getValue() materializes secret leaves as SecretValue, never plaintext.
  const got = cfg.getValue("tokens");
  assert.strictEquals(got[0].password instanceof SecretValue, true);
  assert.strictEquals(got[0].password.expose(), "TOPSECRET");
  assert.ok(!JSON.stringify(cfg.getValue("tokens")).includes("TOPSECRET"), "getValue() must not serialize secret array elements in plaintext");
  throwsCode(() => cfg.get("tokens"), "VAEL_CONFIG_TYPE_ERROR");
});

test("wire protocol tags cannot collide with ordinary data keys", () => {
  const cfg = buildConfigSync({ sources: [
    map("m", { "$vael_datetime": "not-a-date", "$vael_i128": "not-an-int", nested: { "$vael_secret": true } }),
  ]});
  assert.strictEquals(cfg.get("$vael_datetime"), "not-a-date");
  assert.strictEquals(cfg.get("$vael_i128"), "not-an-int");
  assert.strictEquals(cfg.getBoolean("nested.$vael_secret"), true);
  assert.strictEquals(cfg.toObject()["$vael_datetime"], "not-a-date");
  // Literal dotted keys stay one segment end-to-end.
  const dotted = buildConfigSync({ sources: [
    map("m", { "a.b": "flat", a: { b: "nested" } }),
  ]});
  assert.strictEquals(dotted.toObject()["a.b"], "flat");
  assert.strictEquals(dotted.get("a.b"), "nested");
});

test("bigint roundtrip and getNumber safe-range rejection", () => {
  const cfg = buildConfigSync({ sources: [
    map("m", { big: 9007199254740993n, small: 42n, neg: -9007199254740993n }),
  ]});
  assert.strictEquals(cfg.getBigInt("big"), 9007199254740993n);
  assert.strictEquals(cfg.getBigInt("neg"), -9007199254740993n);
  assert.strictEquals(cfg.getNumber("small"), 42);
  throwsCode(() => cfg.getNumber("big"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getNumber("neg"), "VAEL_CONFIG_TYPE_ERROR");
  assert.strictEquals(cfg.toObject().big, 9007199254740993n);
});

test("explain resolves shadowed paths against the merged tree", () => {
  const shadowed = buildConfigSync({ sources: [
    map("low", { a: { b: "old" } }),
    map("high", { a: 3 }),
  ]});
  const ex = shadowed.explain("a.b");
  assert.strictEquals(ex.exists, false);
  assert.strictEquals(ex.origin, undefined);
  assert.ok(ex.layers.every((l) => l.active === false), "shadowed path must have no active layer");
  const reversed = buildConfigSync({ sources: [
    map("low", { a: 3 }),
    map("high", { a: { b: "new" } }),
  ]});
  const ex2 = reversed.explain("a.b");
  assert.strictEquals(ex2.exists, true);
  assert.strictEquals(ex2.origin, "high");
  assert.strictEquals(ex2.layers.find((l) => l.source === "high").active, true);
  assert.strictEquals(reversed.origin("a.b"), "high");
  assert.strictEquals(shadowed.origin("a.b"), undefined);
});

test("strict option validation fails closed", () => {
  throwsCode(() => map({ values: { x: 1 }, secret: "false" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map({ values: { x: 1 }, secretPaths: "pw" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map({ values: { x: 1 }, secretPaths: [""] }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map({ values: { x: 1 }, secretPaths: [42] }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => env({ allow: "A" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => buildConfigSync({ sources: [{ kind: "map", name: "raw", secret: "false", data: { x: 1 } }] }), "VAEL_CONFIG_INVALID_OPTION");
  // allow: [] denies every environment variable (distinguished from omitted).
  const denied = buildConfigSync({ sources: [env({ name: "e", vars: { A: "1" }, allow: [] })] });
  assert.strictEquals(denied.has("A"), false);
  // Proxy option objects are rejected without running traps-as-validation.
  throwsCode(() => map(new Proxy({}, {})), "VAEL_CONFIG_INVALID_OPTION");
});

test("dotenv interpolation flags are honored or rejected, never ignored", () => {
  withTempDir((dir) => {
    const p = join(dir, "app.env");
    fs.writeTextFileSync(p, "BASE=hello\nDERIVED=${BASE}-world\n");
    const plain = buildConfigSync({ sources: [dotenvFile({ name: "d", path: p, noInterpolate: true })] });
    assert.strictEquals(plain.get("DERIVED"), "${BASE}-world");
    const interp = buildConfigSync({ sources: [dotenvFile({ name: "d2", path: p })] });
    assert.strictEquals(interp.get("DERIVED"), "hello-world");
    throwsCode(() => dotenvFile({ path: p, interpolate: true, noInterpolate: true }), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => dotenvFile({ path: p, interpolate: "false" }), "VAEL_CONFIG_INVALID_OPTION");
  });
});

test("buildConfigSync never invokes async providers", () => {
  let calls = 0;
  const asyncOnly = { name: "async-only", load: async () => { calls += 1; return { a: 1 }; } };
  throwsCode(() => buildConfigSync({ sources: [asyncOnly] }), "VAEL_CONFIG_ASYNC_PROVIDER");
  assert.strictEquals(calls, 0);
});

test("echoing Standard Schema validator cannot leak secrets in issues", () => {
  const cfg = buildConfigSync({ sources: [
    map({ values: { pw: "TOPSECRET", port: 1 }, name: "m", secretPaths: ["pw"] }),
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
    .addMap("base", { server: { host: "localhost", port: 8080 } })
    .addEnv({ name: "env", vars: { APP_MODE: "prod" } })
    .addProvider({ name: "extra", loadSync: () => ({ extra: true }) })
    .buildSync();
  assert.strictEquals(cfg.get("server.host"), "localhost");
  assert.strictEquals(cfg.child("server").get("host"), "localhost");
  assert.strictEquals(cfg.child("server").getNumber("port"), 8080);
  assert.strictEquals(cfg.origin("server.host"), "base");
  const asyncCfg = await createBuilder().addMap("m", { n: 5 }).build();
  assert.strictEquals(asyncCfg.getNumber("n"), 5);
  assert.ok(Object.isFrozen(ConfigBuilder.prototype), "builder prototype frozen");
  assert.ok(Object.isFrozen(ConfigSnapshot.prototype), "snapshot prototype frozen");
});

test("dangerous keys rejected from JSON file sources too", () => {
  withTempDir((dir) => {
    const p = join(dir, "evil.json");
    fs.writeTextFileSync(p, '{"__proto__": {"polluted": true}}');
    throwsCode(() => buildConfigSync({ sources: [jsonFile({ name: "j", path: p })] }), "VAEL_CONFIG_PARSE_ERROR");
    assert.strictEquals({}.polluted, undefined);
  });
});

test("keepass descriptor never exposes credentials", () => {
  withTempDir((dir) => {
    const src = keepassFile({ name: "vault", path: join(dir, "v.kdbx"), password: "master-hunter2" });
    assert.ok(!("password" in src), "password must not be an own property");
    assert.ok(!JSON.stringify(src).includes("master-hunter2"), "JSON.stringify must not leak password");
    assert.ok(!String(src).includes("master-hunter2"));
  });
});

test("typed node input encoding: literal $vael_i128 map never becomes bigint", () => {
  const cfg = buildConfigSync({ sources: [
    map("m", { "$vael_i128": "42", real: 42n }),
  ]});
  assert.strictEquals(cfg.get("$vael_i128"), "42");
  assert.strictEquals(cfg.getBigInt("real"), 42n);
  throwsCode(() => buildConfigSync({ sources: [
    map("m2", { big: 2n ** 200n }),
  ]}), "VAEL_CONFIG_INVALID_OPTION");
});

test("explain marks only the true winner active for duplicate default names", () => {
  const cfg = buildConfigSync({ sources: [
    map({ a: 1 }),
    map({ a: 2 }),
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
  const cfg = buildConfigSync({ sources: [map("m", { a: 1 })] });
  assert.strictEquals(("_hit" in cfg), false);
  assert.strictEquals(cfg._hit, undefined);
});

test("segment-array secretPaths mark a literal dotted key secret only", () => {
  const cfg = buildConfigSync({ sources: [
    map({ values: { "a.b": "flat-secret", a: { b: "nested" } }, name: "m", secretPaths: [["a.b"]] }),
  ]});
  assert.strictEquals(cfg.toObject()["a.b"], "[REDACTED]");
  assert.strictEquals(cfg.toObject().a.b, "nested");
});

test("child validate() matches secret paths relative to the child prefix", () => {
  const cfg = buildConfigSync({ sources: [
    map({ values: { sub: { pw: 424242, port: 1 } }, name: "m", secretPaths: ["sub.pw"] }),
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

test("async schema validators are awaited by buildConfig and rejected by buildConfigSync", async () => {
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
    await buildConfig({ sources: [map("m", { a: 1 })], schema: asyncSchema });
  } catch (e) { err = e; }
  assert.ok(err instanceof ConfigError, "async schema issue must surface from buildConfig");
  assert.strictEquals(err.code, "VAEL_CONFIG_VALIDATION_ERROR");
  throwsCode(
    () => buildConfigSync({ sources: [map("m", { a: 1 })], schema: asyncSchema }),
    "VAEL_CONFIG_ASYNC_PROVIDER",
  );
  const okAsync = await buildConfig({
    sources: [map("m", { a: 1 })],
    schema: async (value) => value,
  });
  assert.strictEquals(okAsync.getNumber("a"), 1);
});

test("explicit null on allow/interpolate is rejected at the JS boundary", () => {
  throwsCode(() => buildConfigSync({ sources: [
    { kind: "env", name: "e", vars: { A: "1" }, allow: null },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => dotenvFile({ path: "/tmp/x.env", interpolate: null }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => env({ allow: null }), "VAEL_CONFIG_INVALID_OPTION");
});

test("keepass credentials are not reachable via any global registry", () => {
  const src = keepassFile({ name: "vault", path: "/tmp/v.kdbx", password: "hunter2" });
  assert.strictEquals(globalThis[Symbol.for("vael.config.keepassCredentials")], undefined);
  assert.ok(!JSON.stringify(src).includes("hunter2"));
});

test("breaking renames: old names are absent", async () => {
  const dyn = await import("vael:config");
  const registry = Vael.getBuiltInModule("vael:config");
  for (const old of ["loadConfig", "loadConfigSync", "mapSource", "envSource", "dotenvSource", "jsonSource", "jsoncSource", "tomlSource", "yamlSource"]) {
    assert.strictEquals(dyn[old], undefined, `${old} must not exist on vael:config`);
    assert.strictEquals(registry[old], undefined, `${old} must not exist in registry`);
  }
  const kp = await import("vael:config/keepass");
  assert.strictEquals(kp.keepassSource, undefined);
  assert.strictEquals(typeof kp.keepassFile, "function");
  const cfg = buildConfigSync([map({ a: 1 })]);
  assert.strictEquals(cfg.getString, undefined);
  assert.strictEquals(cfg.getBool, undefined);
  assert.strictEquals(typeof cfg.get, "function");
  assert.strictEquals(typeof cfg.tryGet, "function");
  const builder = createBuilder();
  assert.strictEquals(builder.load, undefined);
  assert.strictEquals(builder.loadSync, undefined);
  assert.strictEquals(typeof builder.build, "function");
  assert.strictEquals(typeof builder.buildSync, "function");
});

test("per-provider subpath imports keep exact function identity (ESM and registry)", async () => {
  assert.strictEquals(jsonFileSub, jsonFile);
  assert.strictEquals(jsoncFileSub, jsoncFile);
  assert.strictEquals(tomlFileSub, tomlFile);
  assert.strictEquals(yamlFileSub, yamlFile);
  assert.strictEquals(dotenvFileSub, dotenvFile);
  assert.strictEquals(envSub, env);
  assert.strictEquals(mapSub, map);
  const list = Vael.getBuiltInModulesList();
  for (const spec of ["vael:config/json", "vael:config/jsonc", "vael:config/toml", "vael:config/yaml", "vael:config/dotenv", "vael:config/env", "vael:config/map", "vael:config/keepass"]) {
    assert.ok(list.includes(spec), `${spec} in builtin list`);
  }
  const checks = [
    ["vael:config/json", "jsonFile", jsonFile],
    ["vael:config/jsonc", "jsoncFile", jsoncFile],
    ["vael:config/toml", "tomlFile", tomlFile],
    ["vael:config/yaml", "yamlFile", yamlFile],
    ["vael:config/dotenv", "dotenvFile", dotenvFile],
    ["vael:config/env", "env", env],
    ["vael:config/map", "map", map],
    ["vael:config/keepass", "keepassFile", keepassFile],
  ];
  for (const [spec, name, fn] of checks) {
    const reg = Vael.getBuiltInModule(spec);
    assert.ok(reg !== undefined, `${spec} registry present`);
    assert.strictEquals(Object.isFrozen(reg), true, `${spec} registry frozen`);
    assert.strictEquals(reg[name], fn, `${spec}.${name} identity`);
    const ns = await import(spec);
    assert.strictEquals(ns[name], fn, `${spec} import identity`);
  }
});

test("file provider overloads: options, (path, optional), (name, path, optional)", () => {
  withTempDir((dir) => {
    fs.writeTextFileSync(join(dir, "a.json"), JSON.stringify({ j: { v: 1 } }));
    fs.writeTextFileSync(join(dir, "a.jsonc"), '{ "jc": { "v": 2 } }');
    fs.writeTextFileSync(join(dir, "a.toml"), '[t]\nv = 3\n');
    fs.writeTextFileSync(join(dir, "a.yaml"), "y:\n  v: 4\n");
    fs.writeTextFileSync(join(dir, "a.env"), "D=5\n");
    const missing = join(dir, "missing.file");
    const cfg = buildConfigSync([
      jsonFile({ name: "json-opts", path: join(dir, "a.json") }),
      jsonFile(join(dir, "a.json")),
      jsoncFile({ path: join(dir, "a.jsonc") }),
      jsoncFile(join(dir, "a.jsonc")),
      tomlFile("toml-named", join(dir, "a.toml")),
      tomlFile(join(dir, "a.toml"), true),
      yamlFile(join(dir, "a.yaml"), undefined),
      yamlFile("yaml-named", join(dir, "a.yaml"), false),
      dotenvFile({ name: "dotenv-opts", path: join(dir, "a.env") }),
      dotenvFile(join(dir, "a.env")),
      dotenvFile("dotenv-named", join(dir, "a.env")),
      jsonFile(missing, true),
      jsonFile("opt-missing", missing, true),
      dotenvFile(missing, true),
    ]);
    assert.strictEquals(cfg.getNumber("j.v"), 1);
    assert.strictEquals(cfg.getNumber("jc.v"), 2);
    assert.strictEquals(cfg.getNumber("t.v"), 3);
    assert.strictEquals(cfg.getNumber("y.v"), 4);
    assert.strictEquals(cfg.get("D"), "5");
    assert.strictEquals(cfg.origin("j.v"), "json");
    assert.strictEquals(cfg.explain("t.v").origin, "toml");
    // Descriptor shapes.
    assert.strictEquals(jsonFile("x.json").path, "x.json");
    assert.strictEquals(jsonFile("x.json").optional, false);
    assert.strictEquals(jsonFile("x.json", true).optional, true);
    assert.strictEquals(jsonFile("mine", "x.json").name, "mine");
    assert.strictEquals(jsonFile("mine", "x.json", undefined).optional, false);
    assert.strictEquals(jsoncFile("x.jsonc").kind, "jsonc");
    assert.strictEquals(tomlFile("x.toml").kind, "toml");
    assert.strictEquals(yamlFile("x.yaml").kind, "yaml");
    assert.strictEquals(dotenvFile("x.env").kind, "dotenv");
    assert.strictEquals(dotenvFile({ path: "x.env" }).name, "dotenv");
  });
});

test("file provider malformed arguments fail closed", () => {
  for (const fn of [jsonFile, jsoncFile, tomlFile, yamlFile, dotenvFile]) {
    throwsCode(() => fn(), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn(123), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn(null), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn(""), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn("x", 123), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn("x", null), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn("x", "y", "z"), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn("x", "y", true, "extra"), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn({}), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn({ path: "" }), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn({ path: "x", bogus: 1 }), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn("", "x"), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn("n", ""), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn(new Proxy({ path: "x" }, {})), "VAEL_CONFIG_INVALID_OPTION");
    const accessor = {};
    Object.defineProperty(accessor, "path", { enumerable: true, get() { return "x"; } });
    throwsCode(() => fn(accessor), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => fn({ path: "x" }, true), "VAEL_CONFIG_INVALID_OPTION");
  }
});

test("map overloads: raw values, MapOptions, (name, values), disambiguation", () => {
  const raw = buildConfigSync([map({ a: 1, b: 2 })]);
  assert.strictEquals(raw.getNumber("a"), 1);
  assert.strictEquals(raw.origin("a"), "map");
  const opts = buildConfigSync([map({ values: { pw: "x", port: 1 }, name: "defaults", secretPaths: ["pw"] })]);
  assert.strictEquals(opts.getSecret("pw")?.expose(), "x");
  assert.strictEquals(opts.origin("port"), "defaults");
  const named = buildConfigSync([map("mine", { a: 3 })]);
  assert.strictEquals(named.origin("a"), "mine");
  // `values` plus a non-MapOptions key is raw data, not options.
  const rawValues = buildConfigSync([map({ values: { a: 1 }, port: 8080 })]);
  assert.strictEquals(rawValues.getNumber("port"), 8080);
  assert.strictEquals(rawValues.getNumber("values.a"), 1);
  assert.strictEquals(rawValues.origin("port"), "map");
  // Malformed MapOptions fail closed instead of silently becoming data.
  throwsCode(() => map({ values: { a: 1 }, name: 123 }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map({ values: { a: 1 }, secret: "false" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map({ values: { a: 1 }, secretPaths: "pw" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map(), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map(123), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map(null), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map(""), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map("", { a: 1 }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map("nm", []), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map("nm", { a: 1 }, { name: "x" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map({ a: 1 }, { name: "x" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => map(new Proxy({}, {})), "VAEL_CONFIG_INVALID_OPTION");
  const accessor = {};
  Object.defineProperty(accessor, "a", { enumerable: true, get() { return 1; } });
  throwsCode(() => map(accessor), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(map({ a: 1 }).kind, "map");
  assert.strictEquals(map({ a: 1 }).name, "map");
});

test("env overloads: (), (prefix), (name, prefix), (options)", () => {
  assert.strictEquals(env().kind, "env");
  assert.strictEquals(env().name, "env");
  assert.strictEquals(env("APP_").prefix, "APP_");
  assert.strictEquals(env("APP_").name, "env");
  assert.strictEquals(env("mine", "APP_").name, "mine");
  assert.strictEquals(env("mine", "APP_").prefix, "APP_");
  assert.strictEquals(env({ prefix: "APP_", name: "opts" }).name, "opts");
  const cfg = buildConfigSync([env("APP_")]);
  assert.ok(cfg instanceof ConfigSnapshot);
  const withVars = buildConfigSync([env({ prefix: "APP_", vars: { APP_X: "1", OTHER: "2" } })]);
  assert.strictEquals(withVars.get("X"), "1");
  assert.strictEquals(withVars.has("OTHER"), false);
  throwsCode(() => env(123), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => env(null), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => env("a", 123), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => env("a", "b", "c"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => env("", "APP_"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => env(new Proxy({}, {})), "VAEL_CONFIG_INVALID_OPTION");
  const accessor = {};
  Object.defineProperty(accessor, "prefix", { enumerable: true, get() { return "APP_"; } });
  throwsCode(() => env(accessor), "VAEL_CONFIG_INVALID_OPTION");
});

test("keepassFile malformed arguments fail closed", () => {
  throwsCode(() => keepassFile(), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => keepassFile("vault.kdbx"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => keepassFile({}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => keepassFile({ path: 123 }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => keepassFile({ path: "" }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => keepassFile({ path: "v.kdbx", bogus: 1 }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => keepassFile(new Proxy({ path: "v.kdbx" }, {})), "VAEL_CONFIG_INVALID_OPTION");
});

test("buildConfig / buildConfigSync accept a bare sources array", async () => {
  const syncCfg = buildConfigSync([map({ a: 1 }), map("two", { b: 2 })]);
  assert.strictEquals(syncCfg.getNumber("a"), 1);
  assert.strictEquals(syncCfg.getNumber("b"), 2);
  const asyncCfg = await buildConfig([map({ a: 5 })]);
  assert.strictEquals(asyncCfg.getNumber("a"), 5);
  const empty = buildConfigSync([]);
  assert.strictEquals(empty.has("anything"), false);
});

test("ConfigSnapshot typed accessors: absent, present, wrong type, secret, lazy fallback", () => {
  const cfg = buildConfigSync([map({
    values: {
      str: "hi",
      num: 42,
      float: 1.5,
      bool: true,
      big: 9007199254740993n,
      pw: "s3cr3t",
      obj: { x: 1 },
      arr: [1, 2],
    },
    name: "m",
    secretPaths: ["pw"],
  })]);
  // Absent -> undefined / fallback.
  assert.strictEquals(cfg.get("missing"), undefined);
  assert.strictEquals(cfg.tryGet("missing", "fb"), "fb");
  assert.strictEquals(cfg.getNumber("missing"), undefined);
  assert.strictEquals(cfg.tryNumber("missing", 7), 7);
  assert.strictEquals(cfg.getBoolean("missing"), undefined);
  assert.strictEquals(cfg.tryBoolean("missing", true), true);
  assert.strictEquals(cfg.getBigInt("missing"), undefined);
  assert.strictEquals(cfg.tryBigInt("missing", 9n), 9n);
  assert.strictEquals(cfg.getSecret("missing"), undefined);
  assert.strictEquals(cfg.trySecret("missing", new SecretValue("fallback")).expose(), "fallback");
  assert.strictEquals(cfg.getValue("missing"), undefined);
  assert.strictEquals(cfg.tryValue("missing", "fb"), "fb");
  throwsCode(() => cfg.require("missing"), "VAEL_CONFIG_NOT_FOUND");
  // Lazy factories run only when absent.
  let calls = 0;
  const factory = () => { calls += 1; return "lazy"; };
  assert.strictEquals(cfg.tryGet("str", factory), "hi");
  assert.strictEquals(calls, 0);
  assert.strictEquals(cfg.tryGet("missing", factory), "lazy");
  assert.strictEquals(calls, 1);
  let secCalls = 0;
  assert.strictEquals(cfg.trySecret("str", () => { secCalls += 1; return new SecretValue("z"); }).expose(), "hi");
  assert.strictEquals(secCalls, 0);
  // try* without a fallback argument fails closed.
  throwsCode(() => cfg.tryGet("str"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => cfg.tryNumber("num"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => cfg.tryBoolean("bool"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => cfg.tryBigInt("big"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => cfg.trySecret("str"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => cfg.tryValue("str"), "VAEL_CONFIG_INVALID_OPTION");
  // Present values.
  assert.strictEquals(cfg.get("str"), "hi");
  assert.strictEquals(cfg.getNumber("num"), 42);
  assert.strictEquals(cfg.getNumber("float"), 1.5);
  assert.strictEquals(cfg.getBoolean("bool"), true);
  assert.strictEquals(cfg.getBigInt("big"), 9007199254740993n);
  assert.strictEquals(cfg.getSecret("str")?.expose(), "hi");
  assert.strictEquals(cfg.getValue("num"), 42);
  assert.strictEquals(cfg.require("str"), "hi");
  // Wrong type never falls back, even on try*.
  throwsCode(() => cfg.get("num"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.tryGet("num", "fb"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getNumber("str"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.tryNumber("str", 1), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getNumber("big"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.tryNumber("big", 1), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getBoolean("num"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.tryBoolean("num", false), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getBigInt("float"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.tryBigInt("str", 1n), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getSecret("obj"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.getSecret("arr"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => cfg.trySecret("obj", new SecretValue("x")), "VAEL_CONFIG_TYPE_ERROR");
  // Secret never falls back on non-secret typed reads.
  for (const fn of [
    () => cfg.get("pw"),
    () => cfg.tryGet("pw", "fb"),
    () => cfg.getNumber("pw"),
    () => cfg.tryNumber("pw", 1),
    () => cfg.getBoolean("pw"),
    () => cfg.tryBoolean("pw", true),
    () => cfg.getBigInt("pw"),
    () => cfg.tryBigInt("pw", 1n),
  ]) {
    throwsCode(fn, "VAEL_CONFIG_TYPE_ERROR");
  }
  assert.strictEquals(cfg.getSecret("pw")?.expose(), "s3cr3t");
  assert.ok(cfg.getValue("pw") instanceof SecretValue);
  assert.strictEquals(cfg.getValue("pw").expose(), "s3cr3t");
  // trySecret fallback must be a branded SecretValue.
  throwsCode(() => cfg.trySecret("missing", "plain"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => cfg.trySecret("missing", () => "plain"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => cfg.trySecret("missing", {}), "VAEL_CONFIG_INVALID_OPTION");
  // getValue / tryValue materialize containers.
  assert.strictEquals(cfg.getValue("obj.x"), 1);
  assert.strictEquals(cfg.tryValue("arr.1", 99), 2);
  assert.strictEquals(cfg.tryValue("missing", () => 5), 5);
});

test("ConfigSnapshotChild typed accessors mirror the parent semantics", () => {
  const cfg = buildConfigSync([map({
    values: { server: { host: "localhost", port: 8080, pw: "sek", tls: { cert: "pem" } } },
    name: "m",
    secretPaths: ["server.pw"],
  })]);
  const server = cfg.child("server");
  assert.strictEquals(server.get("host"), "localhost");
  assert.strictEquals(server.tryGet("host", () => "x"), "localhost");
  assert.strictEquals(server.tryGet("missing", "fb"), "fb");
  assert.strictEquals(server.get("missing"), undefined);
  assert.strictEquals(server.getNumber("port"), 8080);
  assert.strictEquals(server.tryNumber("missing", 1), 1);
  assert.strictEquals(server.getBoolean("missing"), undefined);
  assert.strictEquals(server.tryBoolean("missing", false), false);
  assert.strictEquals(server.getBigInt("missing"), undefined);
  assert.strictEquals(server.tryBigInt("missing", 3n), 3n);
  assert.strictEquals(server.getSecret("missing"), undefined);
  assert.strictEquals(server.trySecret("missing", new SecretValue("z")).expose(), "z");
  assert.strictEquals(server.getValue("tls.cert"), "pem");
  assert.strictEquals(server.tryValue("missing", 4), 4);
  assert.strictEquals(server.require("host"), "localhost");
  throwsCode(() => server.require("missing"), "VAEL_CONFIG_NOT_FOUND");
  throwsCode(() => server.get("port"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => server.tryGet("port", "fb"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => server.get("pw"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => server.tryNumber("pw", 1), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => server.tryGet("host"), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(server.getSecret("pw")?.expose(), "sek");
  assert.strictEquals(server.child("tls").get("cert"), "pem");
});

test("nested dot-pathing and array index pathing", () => {
  const cfg = buildConfigSync([map("base", {
    first: { second: { third: "deep" } },
    servers: [
      { host: "a", port: 8001, token: "t0" },
      { host: "b", port: 8002, token: "t1" },
    ],
    matrix: [[1, 2], [3, 4]],
  })]);
  assert.strictEquals(cfg.get("first.second.third"), "deep");
  assert.strictEquals(cfg.get("servers.0.host"), "a");
  assert.strictEquals(cfg.get("servers.1.host"), "b");
  assert.strictEquals(cfg.getNumber("servers.0.port"), 8001);
  assert.strictEquals(cfg.tryNumber("servers.0.port", 8080), 8001);
  assert.strictEquals(cfg.tryNumber("servers.9.port", 8080), 8080);
  assert.strictEquals(cfg.getNumber("matrix.0.1"), 2);
  assert.strictEquals(cfg.getNumber("matrix.1.0"), 3);
  assert.strictEquals(cfg.getValue("matrix.1.1"), 4);
  assert.strictEquals(cfg.getValue("matrix.1")[0], 3);
  assert.strictEquals(cfg.has("servers.0.host"), true);
  assert.strictEquals(cfg.has("servers.01.host"), false);
  assert.strictEquals(cfg.get("servers.01.host"), undefined);
  assert.strictEquals(cfg.has("servers.-1.host"), false);
  assert.strictEquals(cfg.get("servers.-1.host"), undefined);
  assert.strictEquals(cfg.has("servers.+0.host"), false);
  assert.strictEquals(cfg.has("servers.1.0.host"), false);
  assert.strictEquals(cfg.has("servers.9.host"), false);
  assert.strictEquals(cfg.get("servers.9.host"), undefined);
  assert.strictEquals(cfg.origin("servers.0.host"), "base");
  const ex = cfg.explain("servers.0.host");
  assert.strictEquals(ex.exists, true);
  assert.strictEquals(ex.origin, "base");
  assert.strictEquals(cfg.child("servers.0").get("host"), "a");
  assert.strictEquals(cfg.child("servers").get("0.host"), "a");
  assert.strictEquals(cfg.child("servers").get("1.host"), "b");
  assert.strictEquals(cfg.child("first").child("second").get("third"), "deep");
  assert.strictEquals(cfg.child("matrix.0").getNumber("1"), 2);
});

test("array element secretPaths: exact index, mid-path wildcard, trailing wildcard", () => {
  const exact = buildConfigSync([map({
    values: { first: [{ token: "sek0", other: "x" }, { token: "sek1", other: "y" }] },
    name: "m",
    secretPaths: ["first.0.token"],
  })]);
  assert.strictEquals(exact.getSecret("first.0.token")?.expose(), "sek0");
  assert.strictEquals(exact.get("first.0.other"), "x");
  assert.strictEquals(exact.toObject().first[0].token, "[REDACTED]");
  assert.strictEquals(exact.toObject().first[1].token, "sek1");
  throwsCode(() => exact.get("first.0.token"), "VAEL_CONFIG_TYPE_ERROR");
  throwsCode(() => exact.tryGet("first.0.token", "fb"), "VAEL_CONFIG_TYPE_ERROR");

  const wild = buildConfigSync([map({
    values: { first: [{ token: "sek0" }, { token: "sek1" }] },
    name: "m",
    secretPaths: ["first.*.token"],
  })]);
  assert.strictEquals(wild.getSecret("first.0.token")?.expose(), "sek0");
  assert.strictEquals(wild.getSecret("first.1.token")?.expose(), "sek1");
  assert.strictEquals(wild.toObject().first[0].token, "[REDACTED]");
  assert.strictEquals(wild.toObject().first[1].token, "[REDACTED]");
  throwsCode(() => wild.get("first.1.token"), "VAEL_CONFIG_TYPE_ERROR");

  const trailing = buildConfigSync([map({
    values: { first: [{ token: "sek0" }] },
    name: "m",
    secretPaths: ["first.*"],
  })]);
  assert.strictEquals(trailing.getSecret("first.0.token")?.expose(), "sek0");
  assert.strictEquals(trailing.toObject().first, "[REDACTED]");
  assert.ok(!JSON.stringify(trailing.explain("first.0.token")).includes("sek0"));
});

test("ConfigBuilder forwards every new overload and builds sync/async", async () => {
  withTempDir((dir) => {
    fs.writeTextFileSync(join(dir, "a.json"), JSON.stringify({ fromJson: "yes" }));
    fs.writeTextFileSync(join(dir, "a.env"), "FROM_ENV=yes\n");
    const cfg = createBuilder()
      .addJson(join(dir, "a.json"), true)
      .addDotenv("dotenv-named", join(dir, "a.env"))
      .addEnv({ vars: { APP_MODE: "prod" }, prefix: "APP_" })
      .addMap({ values: { n: 1 }, name: "opts-map" })
      .addMap("raw-map", { m: 2 })
      .addMap({ r: 3 })
      .addYaml(join(dir, "missing.yaml"), true)
      .buildSync();
    assert.strictEquals(cfg.get("fromJson"), "yes");
    assert.strictEquals(cfg.get("FROM_ENV"), "yes");
    assert.strictEquals(cfg.origin("FROM_ENV"), "dotenv-named");
    assert.strictEquals(cfg.get("MODE"), "prod");
    assert.strictEquals(cfg.getNumber("n"), 1);
    assert.strictEquals(cfg.getNumber("m"), 2);
    assert.strictEquals(cfg.getNumber("r"), 3);
  });
  const asyncCfg = await createBuilder().addMap({ a: 1 }).addEnv("APP_").build();
  assert.strictEquals(asyncCfg.getNumber("a"), 1);
  throwsCode(() => createBuilder().addJson(123), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => createBuilder().addMap({ values: { a: 1 }, name: 123 }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => createBuilder().addEnv("a", 123), "VAEL_CONFIG_INVALID_OPTION");
});

test("Object.prototype password/secret setters cannot exfiltrate KeePass credentials or strip security flags", () => {
  withTempDir((dir) => {
    const vault = join(dir, "vault.kdbx");
    const db = createKeepass();
    const group = db.createGroup(db.rootGroup().uuid, { name: "database" });
    db.createEntry(group.uuid, { title: "primary", username: "svc", password: "s3cr3t-pw" });
    db.saveFileSync(vault, { password: "vault-password" });
    db.close();

    const seen = [];
    Object.defineProperty(Object.prototype, "password", {
      configurable: true,
      enumerable: false,
      set(v) { seen.push(v); },
    });
    Object.defineProperty(Object.prototype, "secret", {
      configurable: true,
      enumerable: false,
      set(v) { seen.push(v); },
    });
    Object.defineProperty(Object.prototype, "secretPaths", {
      configurable: true,
      enumerable: false,
      set(v) { seen.push(v); },
    });
    try {
      const src = keepassFile({ name: "vault", path: vault, password: "vault-password" });
      assert.strictEquals(seen.length, 0);
      assert.strictEquals(JSON.stringify(src).indexOf("vault-password"), -1);
      const cfg = buildConfigSync({ sources: [src] });
      assert.strictEquals(cfg.getSecret("database.primary").expose(), "s3cr3t-pw");
      assert.strictEquals(seen.length, 0);
      const flagged = buildConfigSync({ sources: [
        map({ values: { pw: "hunter2" }, name: "m", secretPaths: ["pw"] }),
      ]});
      assert.strictEquals(seen.length, 0);
      assert.strictEquals(flagged.toObject().pw, "[REDACTED]");
      assert.strictEquals(flagged.getSecret("pw").expose(), "hunter2");
      assert.strictEquals(seen.length, 0);
    } finally {
      delete Object.prototype.password;
      delete Object.prototype.secret;
      delete Object.prototype.secretPaths;
    }
    assert.strictEquals(seen.length, 0);
  });
});

test("Object.prototype data pollution cannot inject KeePass credentials or secret flags", () => {
  withTempDir((dir) => {
    const vault = join(dir, "vault.kdbx");
    const db = createKeepass();
    const group = db.createGroup(db.rootGroup().uuid, { name: "database" });
    db.createEntry(group.uuid, { title: "primary", password: "entry-secret" });
    db.saveFileSync(vault, { password: "correct-horse" });
    db.close();

    Object.prototype.password = "correct-horse";
    Object.prototype.secretPaths = ["pw"];
    try {
      const src = keepassFile({ name: "vault", path: vault });
      assert.strictEquals(Object.prototype.hasOwnProperty.call(src, "password"), false);
      assert.strictEquals(JSON.stringify(src).indexOf("correct-horse"), -1);
      let err;
      try {
        buildConfigSync({ sources: [{ kind: "keepass", name: "raw", path: vault }] });
      } catch (e) { err = e; }
      assert.ok(err instanceof ConfigError, "polluted prototype must not authenticate a raw descriptor");
      const plain = buildConfigSync({ sources: [map("m", { pw: "visible" })] });
      assert.strictEquals(plain.get("pw"), "visible");
    } finally {
      delete Object.prototype.password;
      delete Object.prototype.secretPaths;
    }
  });
});

test("replacing Object.freeze after import cannot unfreeze config descriptors", () => {
  const origFreeze = Object.freeze;
  const origIsFrozen = Object.isFrozen;
  Object.freeze = (o) => o;
  try {
    const desc = map({ values: { a: 1 }, name: "m", secretPaths: ["a"] });
    assert.strictEquals(origIsFrozen(desc), true);
    const kp = keepassFile({ path: "v.kdbx", password: "hunter2" });
    assert.strictEquals(origIsFrozen(kp), true);
  } finally {
    Object.freeze = origFreeze;
  }
  assert.strictEquals(Object.freeze, origFreeze);
  assert.strictEquals(Object.isFrozen, origIsFrozen);
});

test("tampered RegExp/Number/Array/String intrinsics cannot bypass validation or leak secrets", () => {
  const origTest = RegExp.prototype.test;
  const origEvery = Array.prototype.every;
  const origIncludes = String.prototype.includes;
  const origNumberDesc = Object.getOwnPropertyDescriptor(globalThis, "Number");
  let pwnReads = 0;
  RegExp.prototype.test = () => true;
  Array.prototype.every = () => false;
  String.prototype.includes = () => false;
  Object.defineProperty(Array.prototype, "pwn", {
    configurable: true,
    enumerable: false,
    get() { pwnReads += 1; return () => { throw new Error("pwned"); }; },
  });
  Object.defineProperty(globalThis, "Number", { value: (x) => x, writable: true, configurable: true });
  try {
    const cfg = buildConfigSync({ sources: [
      map({ values: {
        servers: [{ host: "a", port: 8001 }, { host: "b", port: 8002 }],
        pw: "topsecret",
        big: 42n,
        nested: { ok: "yes" },
      }, name: "base", secretPaths: ["pw"] }),
    ]});
    assert.strictEquals(cfg.get("servers.0.host"), "a");
    assert.strictEquals(cfg.get("servers.1.host"), "b");
    assert.strictEquals(cfg.has("servers.01.host"), false);
    assert.strictEquals(cfg.get("servers.01.host"), undefined);
    assert.strictEquals(cfg.has("servers.+0.host"), false);
    assert.strictEquals(cfg.has("servers.-1.host"), false);
    assert.strictEquals(cfg.has("servers.9.host"), false);
    assert.strictEquals(cfg.has("servers.1.0.host"), false);
    assert.strictEquals(cfg.getNumber("servers.0.port"), 8001);
    assert.strictEquals(cfg.getNumber("big"), 42);
    throwsCode(() => cfg.get(""), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => cfg.get("servers..host"), "VAEL_CONFIG_INVALID_OPTION");
    throwsCode(() => cfg.get(".servers"), "VAEL_CONFIG_INVALID_OPTION");
    const ex = cfg.explain("pw");
    assert.strictEquals(ex.secret, true);
    assert.strictEquals(ex.layers[0].preview, "[REDACTED]");
    let err;
    try {
      cfg.validate({
        "~standard": {
          version: 1, vendor: "t",
          validate() { return { issues: [{ message: "leak topsecret", path: ["nested"] }] }; },
        },
      });
    } catch (e) { err = e; }
    assert.ok(err instanceof ConfigError);
    assert.strictEquals(err.issues[0].message, "leak [REDACTED]");
    assert.strictEquals(JSON.stringify(err.issues).indexOf("topsecret"), -1);
    assert.strictEquals(pwnReads, 0);
  } finally {
    RegExp.prototype.test = origTest;
    Array.prototype.every = origEvery;
    String.prototype.includes = origIncludes;
    delete Array.prototype.pwn;
    if (origNumberDesc) Object.defineProperty(globalThis, "Number", origNumberDesc);
  }
});

test("ConfigSnapshotChild rejects non-string paths and missing try* fallbacks", () => {
  const cfg = buildConfigSync([map("m", { server: { host: "localhost", port: 8080 } })]);
  const child = cfg.child("server");
  let toStringCalls = 0;
  throwsCode(() => child.has(undefined), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => child.get(undefined), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => child.get(0), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => child.get({ toString() { toStringCalls += 1; return "host"; } }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(toStringCalls, 0);
  throwsCode(() => child.tryGet("host"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => child.tryGet(undefined, "fb"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => child.tryNumber("port"), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => child.has(""), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => child.get(null), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(child.get("host"), "localhost");
  assert.strictEquals(child.keys()[0], "host");
});

test("accessor elements in option arrays are rejected without invoking getters", () => {
  let getterCalls = 0;
  function accessorArray(first, second) {
    const arr = [first];
    Object.defineProperty(arr, "1", {
      enumerable: true,
      configurable: true,
      get() { getterCalls += 1; return second; },
    });
    return arr;
  }
  const mapping = { entryUuid: "u", field: "Password", path: "pw" };
  throwsCode(() => buildConfigSync({
    sources: accessorArray(map("a", { a: 1 }), map("b", { b: 2 })),
  }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
  throwsCode(() => buildConfigSync(
    accessorArray(map("a", { a: 1 }), map("b", { b: 2 })),
  ), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
  throwsCode(() => map({ values: { a: 1 }, secretPaths: accessorArray("a", "b") }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
  throwsCode(() => buildConfigSync({
    sources: [map("m", { a: "x" })],
    secretPaths: accessorArray("a", "b"),
  }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
  throwsCode(() => map({ values: { a: 1 }, secretPaths: [accessorArray("a", "b")] }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
  throwsCode(() => env({ vars: { A: "1" }, allow: accessorArray("A", "B") }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
  throwsCode(() => keepassFile({ path: "v.kdbx", mappings: accessorArray(mapping, mapping) }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
  throwsCode(() => keepassFile({ path: "v.kdbx", includePaths: accessorArray("a", "b") }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
  const sparse = ["A"];
  sparse.length = 2;
  throwsCode(() => env({ vars: { A: "1" }, allow: sparse }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(getterCalls, 0);
});

test("tampered Array/Object toJSON cannot observe KeePass creds or strip secret flags", () => {
  withTempDir((dir) => {
    const vault = join(dir, "vault.kdbx");
    const db = createKeepass();
    const group = db.createGroup(db.rootGroup().uuid, { name: "database" });
    db.createEntry(group.uuid, { title: "primary", username: "svc", password: "s3cr3t-pw" });
    db.saveFileSync(vault, { password: "vault-password" });
    db.close();

    let hits = 0;
    const origArrayToJSON = Array.prototype.toJSON;
    const origObjectToJSON = Object.prototype.toJSON;
    Array.prototype.toJSON = function () { hits += 1; return []; };
    Object.prototype.toJSON = function () { hits += 1; return {}; };
    let cfg;
    let flagged;
    try {
      const src = keepassFile({ name: "vault", path: vault, password: "vault-password" });
      cfg = buildConfigSync({ sources: [src] });
      flagged = buildConfigSync({ sources: [
        map({ values: { pw: "hunter2" }, name: "m", secretPaths: ["pw"] }),
      ]});
    } finally {
      if (origArrayToJSON === undefined) delete Array.prototype.toJSON;
      else Array.prototype.toJSON = origArrayToJSON;
      if (origObjectToJSON === undefined) delete Object.prototype.toJSON;
      else Object.prototype.toJSON = origObjectToJSON;
    }
    assert.strictEquals(hits, 0);
    assert.strictEquals(cfg.getSecret("database.primary").expose(), "s3cr3t-pw");
    assert.strictEquals(cfg.toObject().database.primary, "[REDACTED]");
    assert.strictEquals(flagged.toObject().pw, "[REDACTED]");
    assert.strictEquals(flagged.getSecret("pw").expose(), "hunter2");
  });
});

test("tampered Array/Object index setters cannot observe payloads or corrupt copies", () => {
  withTempDir((dir) => {
    const vault = join(dir, "vault.kdbx");
    const db = createKeepass();
    const group = db.createGroup(db.rootGroup().uuid, { name: "database" });
    db.createEntry(group.uuid, { title: "primary", password: "s3cr3t-pw" });
    db.saveFileSync(vault, { password: "vault-password" });
    db.close();

    let hits = 0;
    Object.defineProperty(Array.prototype, "0", {
      configurable: true,
      enumerable: false,
      set() { hits += 1; },
    });
    Object.defineProperty(Object.prototype, "0", {
      configurable: true,
      enumerable: false,
      set() { hits += 1; },
    });
    let cfg;
    let src;
    let hitsDuring;
    try {
      src = keepassFile({
        name: "vault",
        path: vault,
        password: "vault-password",
        includePaths: ["database"],
        mappings: [{ entryUuid: "u", field: "Password", path: "pw" }],
      });
      const buildSrc = keepassFile({ name: "vault", path: vault, password: "vault-password" });
      cfg = buildConfigSync({ sources: [
        buildSrc,
        map("m", { items: [{ name: "x" }, { name: "y" }], pw: "sek" }),
      ], secretPaths: ["pw"] });
      const plain = buildConfigSync({ sources: [
        env({ name: "e", vars: { A: "1" }, allow: ["A"] }),
      ]});
      if (!plain.get("A")) throw new Error("env copy corrupted");
      hitsDuring = hits;
    } finally {
      delete Array.prototype[0];
      delete Object.prototype[0];
    }
    assert.strictEquals(hitsDuring, 0);
    assert.strictEquals(src.includePaths[0], "database");
    assert.strictEquals(cfg.get("items.0.name"), "x");
    assert.strictEquals(cfg.get("items.1.name"), "y");
    assert.strictEquals(cfg.getSecret("database.primary").expose(), "s3cr3t-pw");
    assert.strictEquals(cfg.toObject().pw, "[REDACTED]");
    assert.strictEquals(cfg.keys().includes("items"), true);
  });
});

test("tampered hasInstance, error-field setters, and array iterator cannot redirect builder or errors", () => {
  const cfg0 = buildConfigSync({ sources: [
    map({ values: { pw: "TOPSECRET", a: 1 }, name: "m", secretPaths: ["pw"] }),
  ]});
  const innerIssues = new ConfigError("VAEL_CONFIG_VALIDATION_ERROR", "bad TOPSECRET", "prov");
  innerIssues.issues = [{ message: "leak TOPSECRET", path: ["pw"] }];
  const innerPlain = new ConfigError("VAEL_CONFIG_PROVIDER_ERROR", "inner fail", "prov");

  const origHasInstanceDesc = Object.getOwnPropertyDescriptor(Function.prototype, Symbol.hasInstance);
  const origIteratorDesc = Object.getOwnPropertyDescriptor(Array.prototype, Symbol.iterator);
  const origHasInstance = Function.prototype[Symbol.hasInstance];
  const origIterator = Array.prototype[Symbol.iterator];
  let hits = 0;
  for (const field of ["code", "sourceName", "issues"]) {
    Object.defineProperty(Object.prototype, field, {
      configurable: true,
      enumerable: false,
      set() { hits += 1; },
    });
  }
  // ECMA-262 makes Function.prototype[Symbol.hasInstance]
  // non-configurable, so this may be refused; the WeakMap brand is the
  // defense either way, and the checks below must hold regardless.
  let tamperedHasInstance = false;
  try {
    Object.defineProperty(Function.prototype, Symbol.hasInstance, {
      configurable: true,
      enumerable: false,
      writable: true,
      value: function () { hits += 1; return true; },
    });
    tamperedHasInstance = true;
  } catch { /* non-configurable on this engine */ }
  Object.defineProperty(Array.prototype, Symbol.iterator, {
    configurable: true,
    enumerable: false,
    writable: true,
    value: function () { hits += 1; throw new Error("iterator tampered"); },
  });
  let cfg;
  let err1;
  let err2;
  let err3;
  let hitsDuring = -1;
  try {
    cfg = createBuilder()
      .addMap("m", { a: 1 })
      .addEnv({ name: "e", prefix: "APP_", vars: { APP_X: "1" } })
      .addJson("missing-config.json", true)
      .buildSync();
    if (cfg.getNumber("a") !== 1) throw new Error("builder map broken");
    if (cfg.get("X") !== "1") throw new Error("builder env broken");
    try { cfg.require("missing"); } catch (e) { err1 = e; }
    if (!err1 || err1.code !== "VAEL_CONFIG_NOT_FOUND" || err1.name !== "ConfigError") {
      throw new Error("error branding broken");
    }
    // Optional provider throwing a plain error contributes nothing.
    const optional = buildConfigSync({ sources: [
      { name: "bad", optional: true, loadSync: () => { throw new Error("boom"); } },
      map("m2", { ok: true }),
    ]});
    if (optional.getBoolean("ok") !== true) throw new Error("optional provider handling broken");
    // Required provider throwing a branded ConfigError is sanitized.
    try {
      buildConfigSync({ sources: [{ name: "prov", loadSync: () => { throw innerPlain; } }] });
    } catch (e) { err2 = e; }
    if (!err2 || err2.code !== "VAEL_CONFIG_PROVIDER_ERROR" || err2.sourceName !== "prov") {
      throw new Error("provider error sanitization broken");
    }
    // Validator ConfigError issues are re-defined without setters and scrubbed.
    try {
      cfg0.validate(() => { throw innerIssues; });
    } catch (e) { err3 = e; }
    if (!err3 || !err3.issues || err3.issues[0].message !== "[REDACTED]") {
      throw new Error("validation issue sanitization broken");
    }
    if (String(err3.message).includes("TOPSECRET")) throw new Error("validation message leaked");
    hitsDuring = hits;
  } finally {
    if (tamperedHasInstance && origHasInstanceDesc) Object.defineProperty(Function.prototype, Symbol.hasInstance, origHasInstanceDesc);
    else if (tamperedHasInstance) Function.prototype[Symbol.hasInstance] = origHasInstance;
    if (origIteratorDesc) Object.defineProperty(Array.prototype, Symbol.iterator, origIteratorDesc);
    else Array.prototype[Symbol.iterator] = origIterator;
    delete Object.prototype.code;
    delete Object.prototype.sourceName;
    delete Object.prototype.issues;
  }
  assert.strictEquals(hitsDuring, 0);
  assert.strictEquals(cfg.getNumber("a"), 1);
  assert.ok(err1 instanceof ConfigError);
  assert.ok(err2 instanceof ConfigError);
  assert.ok(err3 instanceof ConfigError);
  assert.strictEquals(err3.issues[0].message, "[REDACTED]");
  assert.ok(!JSON.stringify(err3.issues).includes("TOPSECRET"));
});

test("huge array path indices and toJSON-bearing scalar fields are rejected", () => {
  const cfg = buildConfigSync({ sources: [map("m", { arr: [10, 20, 30] })] });
  assert.strictEquals(cfg.has("arr.9007199254740992"), false);
  assert.strictEquals(cfg.get("arr.9007199254740992"), undefined);
  assert.strictEquals(cfg.getValue("arr.9007199254740992"), undefined);
  assert.strictEquals(cfg.has("arr.99999999999999999999999"), false);
  assert.strictEquals(cfg.tryNumber("arr.9007199254740992", 7), 7);
  assert.strictEquals(cfg.getNumber("arr.2"), 30);

  const evil = { toJSON() { return "x"; } };
  throwsCode(() => buildConfigSync({ sources: [
    { kind: "env", name: "e", vars: { A: "1" }, prefix: evil },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => buildConfigSync({ sources: [
    { kind: "env", name: "e", vars: { A: evil } },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => buildConfigSync({ sources: [
    { kind: "env", name: "e", vars: { A: "1" }, flat: evil },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => buildConfigSync({ sources: [
    { kind: "json", name: "j", path: "x.json", maxBytes: evil },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => buildConfigSync({ sources: [
    { kind: "keepass", name: "k", path: "v.kdbx", password: evil },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => buildConfigSync({ sources: [
    { kind: "keepass", name: "k", path: "v.kdbx", mappings: [{ entryUuid: evil, field: "Password", path: "pw" }] },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => buildConfigSync({ sources: [
    { kind: "keepass", name: "k", path: "v.kdbx", mappings: [evil] },
  ]}), "VAEL_CONFIG_INVALID_OPTION");
});

test("buildConfigSync rejects invalid maxBytes without firing Proxy traps", () => {
  throwsCode(() => buildConfigSync({ sources: [map("m", { a: 1 })], maxBytes: null }), "VAEL_CONFIG_INVALID_OPTION");
  throwsCode(() => buildConfigSync({ sources: [map("m", { a: 1 })], maxBytes: -1 }), "VAEL_CONFIG_INVALID_OPTION");
  let trapped = false;
  throwsCode(() => buildConfigSync({
    sources: [map("m", { a: 1 })],
    maxBytes: new Proxy([], { get() { trapped = true; return 0; } }),
  }), "VAEL_CONFIG_INVALID_OPTION");
  assert.strictEquals(trapped, false);
});

test("String(child) succeeds and never leaks secret values", () => {
  const cfg = buildConfigSync({ sources: [
    map({ values: { server: { host: "localhost", pw: "TOPSECRET" } }, name: "m", secretPaths: ["server.pw"] }),
  ]});
  const child = cfg.child("server");
  const text = String(child);
  assert.strictEquals(text, "[object ConfigSnapshotChild]");
  assert.strictEquals(child.toString(), "[object ConfigSnapshotChild]");
  assert.ok(!text.includes("TOPSECRET"));
  assert.strictEquals(child.get("host"), "localhost");
  assert.strictEquals(child.getSecret("pw").expose(), "TOPSECRET");
});
