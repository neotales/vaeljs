import test from "vael:test";
import assert from "vael:assert";
import * as fs from "vael:fs";
import { platform } from "vael:os";
import {
  ConfigError,
  ConfigSnapshot,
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
