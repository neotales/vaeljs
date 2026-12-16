function createVaelConfig(host) {
  "use strict";
  const loadNative = host.loadNative;
  const enabledProviders = typeof host.enabledProviders === "string"
    ? JSON.parse(host.enabledProviders)
    : (host.enabledProviders ?? []);
  const jsonParse = host.jsonParse ?? JSON.parse;
  const jsonStringify = host.jsonStringify ?? JSON.stringify;
  const freeze = host.objectFreeze ?? Object.freeze;
  const defineProperty = host.objectDefineProperty ?? Object.defineProperty;
  const createObj = host.objectCreate ?? Object.create;
  const WeakMapCtor = host.WeakMap ?? WeakMap;
  const PromiseCtor = host.Promise ?? Promise;
  const inspectSym = Symbol.for("nodejs.util.inspect.custom");

  const DANGEROUS = new Set(["__proto__", "constructor", "prototype"]);
  const BUILTIN_KINDS = new Set(["map", "env", "dotenv", "json", "jsonc", "toml", "yaml", "keepass"]);

  class ConfigError extends Error {
    constructor(code, message, sourceName) {
      super(message);
      this.name = "ConfigError";
      this.code = code;
      if (sourceName !== undefined) this.sourceName = sourceName;
    }
  }
  function cfgError(code, message, sourceName) { return new ConfigError(code, message, sourceName); }
  function invalid(message) { return cfgError("VAEL_CONFIG_INVALID_OPTION", message); }

  const secretText = new WeakMapCtor();
  class SecretValue {
    constructor(value) {
      if (value === undefined || (value !== null && typeof value === "object")) {
        throw invalid("SecretValue requires a scalar value");
      }
      secretText.set(this, value === null ? "" : String(value));
      freeze(this);
    }
    expose() {
      if (!secretText.has(this)) throw invalid("SecretValue branding check failed");
      return secretText.get(this);
    }
    reveal() { return this.expose(); }
    toString() { return "[REDACTED]"; }
    toJSON() { return "[REDACTED]"; }
    [inspectSym]() { return "[REDACTED]"; }
  }
  function makeSecret(value) {
    const sv = Object.create(SecretValue.prototype);
    secretText.set(sv, value === null ? "" : String(value));
    return freeze(sv);
  }
  function isSecret(v) { return secretText.has(v); }

  function isPlainObject(v) {
    if (v === null || typeof v !== "object" || Array.isArray(v)) return false;
    const proto = Object.getPrototypeOf(v);
    return proto === Object.prototype || proto === null;
  }
  function sanitizeData(value, seen) {
    if (value === null || typeof value === "string" || typeof value === "boolean") return value;
    if (typeof value === "number") {
      if (!Number.isFinite(value)) throw invalid("non-finite numbers are not allowed in config data");
      return value;
    }
    if (typeof value === "bigint") return { $vael_i128: value.toString() };
    if (Array.isArray(value)) {
      if (seen.has(value)) throw invalid("circular config data");
      seen.add(value);
      const out = value.map((item) => item === undefined ? null : sanitizeData(item, seen));
      seen.delete(value);
      return out;
    }
    if (isPlainObject(value)) {
      if (seen.has(value)) throw invalid("circular config data");
      seen.add(value);
      const out = createObj(null);
      for (const key of Object.keys(value)) {
        if (DANGEROUS.has(key)) throw invalid(`key '${key}' is not allowed`);
        const item = value[key];
        if (item === undefined) continue;
        out[key] = sanitizeData(item, seen);
      }
      seen.delete(value);
      return out;
    }
    throw invalid("config data must contain only plain objects, arrays, and scalars");
  }
  function decodeValue(v) {
    if (Array.isArray(v)) return v.map(decodeValue);
    if (v !== null && typeof v === "object") {
      const keys = Object.keys(v);
      if (keys.length === 1 && keys[0] === "$vael_i128") return BigInt(v.$vael_i128);
      if (keys.length === 1 && keys[0] === "$vael_datetime") return v.$vael_datetime;
      const out = createObj(null);
      for (const k of keys) out[k] = decodeValue(v[k]);
      return out;
    }
    return v;
  }
  function typeNameOf(v) {
    if (v === null) return "null";
    if (Array.isArray(v)) return "array";
    const t = typeof v;
    if (t === "object") return "map";
    if (t === "number") return Number.isInteger(v) ? "int" : "float";
    if (t === "boolean") return "bool";
    return t;
  }
  function splitPath(path) {
    if (typeof path !== "string" || path.length === 0) throw invalid("path must be a non-empty string");
    const parts = path.split(".");
    if (parts.some((p) => p.length === 0)) throw invalid("path must not contain empty segments");
    return parts;
  }
  function lookupRaw(root, parts) {
    let cur = root;
    for (const seg of parts) {
      if (cur === null || typeof cur !== "object" || Array.isArray(cur)) return { found: false };
      if (!Object.prototype.hasOwnProperty.call(cur, seg)) return { found: false };
      cur = cur[seg];
    }
    return { found: true, value: cur };
  }

  const snapState = new WeakMapCtor();
  class ConfigSnapshot {
    constructor() { throw invalid("ConfigSnapshot instances are created by loadConfig"); }
    get(path, fallback) {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      const parts = splitPath(path);
      const hit = lookupRaw(st.value, parts);
      if (!hit.found) return arguments.length >= 2 ? fallback : undefined;
      return st.materialize(parts.join("."), hit.value, true);
    }
    require(path) {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      const parts = splitPath(path);
      const hit = lookupRaw(st.value, parts);
      if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${path}'`);
      return st.materialize(path, hit.value, true);
    }
    has(path) {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      return lookupRaw(st.value, splitPath(path)).found;
    }
    _scalar(path, kind) {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      const hit = lookupRaw(st.value, splitPath(path));
      if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${path}'`);
      if (st.secretPaths.has(path)) throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is secret; use getSecret()`);
      return hit.value;
    }
    getString(path) {
      const v = this._scalar(path, "string");
      if (typeof v !== "string") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a string`);
      return v;
    }
    getNumber(path) {
      const v = this._scalar(path, "number");
      if (typeof v === "number") return v;
      if (typeof v === "bigint" && v >= BigInt(Number.MIN_SAFE_INTEGER) && v <= BigInt(Number.MAX_SAFE_INTEGER)) return Number(v);
      throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a number`);
    }
    getBoolean(path) {
      const v = this._scalar(path, "boolean");
      if (typeof v !== "boolean") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a boolean`);
      return v;
    }
    getBool(path) { return this.getBoolean(path); }
    getSecret(path) {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      const hit = lookupRaw(st.value, splitPath(path));
      if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${path}'`);
      const v = hit.value;
      if (v !== null && typeof v === "object") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a scalar secret`);
      return makeSecret(v);
    }
    keys(prefix) {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      let node = st.value;
      if (prefix !== undefined) {
        const hit = lookupRaw(st.value, splitPath(prefix));
        if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${prefix}'`);
        node = hit.value;
      }
      if (node === null || typeof node !== "object" || Array.isArray(node)) throw cfgError("VAEL_CONFIG_TYPE_ERROR", "keys() requires a map");
      return freeze(Object.keys(node));
    }
    toObject() {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      return st.materialize("", st.value, false);
    }
    toJSON() { return this.toObject(); }
    explain(path) {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      const parts = splitPath(path);
      const hit = lookupRaw(st.value, parts);
      const layers = [];
      let origin;
      for (let i = 0; i < st.layers.length; i += 1) {
        const layer = st.layers[i];
        const lhit = lookupRaw(layer.value, parts);
        if (!lhit.found) continue;
        const raw = lhit.value;
        const isMarker = raw !== null && typeof raw === "object" && !Array.isArray(raw) && raw.$vael_secret === true && Object.keys(raw).length === 1;
        const secret = isMarker || pathMatchesSecret(path, layer.secretPaths, layer.secret);
        origin = layer.name;
        let preview;
        if (secret) preview = "[REDACTED]";
        else if (raw !== null && typeof raw !== "object") preview = String(raw).slice(0, 64);
        const entry = createObj(null);
        entry.source = layer.name; entry.name = layer.name;
        entry.sourceIndex = i; entry.index = i;
        entry.active = false;
        entry.secret = secret;
        entry.valueType = isMarker ? "string" : typeNameOf(raw);
        entry.preview = preview;
        layers.push(entry);
      }
      // Mark the winning (last matching) layer active.
      if (layers.length > 0) layers[layers.length - 1].active = true;
      for (const l of layers) freeze(l);
      return freeze({
        path, exists: hit.found,
        ...(origin !== undefined ? { origin } : {}),
        secret: st.secretPaths.has(path),
        valueType: hit.found ? typeNameOf(hit.value) : undefined,
        layers: freeze(layers),
      });
    }
    validate(schema) {
      const st = snapState.get(this);
      if (!st) throw invalid("ConfigSnapshot branding check failed");
      return runSchema(schema, snapshotView(this, st));
    }
    [inspectSym]() { return "[ConfigSnapshot redacted]"; }
  }
  function pathMatchesSecret(path, patterns, all) {
    if (all) return true;
    for (const p of patterns ?? []) {
      if (p.endsWith(".*")) { const pre = p.slice(0, -2); if (path === pre || path.startsWith(pre + ".")) return true; }
      else if (path === p) return true;
    }
    return false;
  }
  function snapshotView(snap, st) {
    return st.materialize("", st.value, true);
  }
  function runSchema(schema, value) {
    if (typeof schema === "function") {
      try { return schema(value); } catch (e) {
        if (e instanceof ConfigError) throw e;
        throw cfgError("VAEL_CONFIG_VALIDATION_ERROR", "schema validation failed");
      }
    }
    const std = schema !== null && typeof schema === "object" ? schema["~standard"] : undefined;
    if (!std || typeof std.validate !== "function") throw invalid("schema must be a Standard Schema v1 object or a function");
    const result = std.validate(value);
    if (result !== null && typeof result === "object" && typeof result.then === "function") {
      throw cfgError("VAEL_CONFIG_VALIDATION_ERROR", "async Standard Schema validation is not supported by synchronous validate()");
    }
    if (result && Array.isArray(result.issues) && result.issues.length > 0) {
      const issues = result.issues.map((i) => freeze({
        path: Array.isArray(i.path) ? i.path.map(String).join(".") : String(i.path ?? ""),
        message: String(i.message ?? "invalid"),
      }));
      const err = cfgError("VAEL_CONFIG_VALIDATION_ERROR", "config validation failed");
      err.issues = freeze(issues);
      throw err;
    }
    return result ? result.value : undefined;
  }

  function makeSnapshot(envelope) {
    const rawValue = decodeValue(envelope.value ?? {});
    const secretPaths = new Set(envelope.secretPaths ?? []);
    const layers = (envelope.layers ?? []).map((l) => ({
      name: l.name, secret: !!l.secret, secretPaths: l.secretPaths ?? [], value: decodeValue(l.value ?? {}),
    }));
    function materialize(prefix, v, withSecrets) {
      if (Array.isArray(v)) return freeze(v.map((item, idx) => materialize(prefix, item, withSecrets)));
      if (v !== null && typeof v === "object") {
        const out = createObj(null);
        for (const k of Object.keys(v)) {
          const childPath = prefix ? `${prefix}.${k}` : k;
          out[k] = materialize(childPath, v[k], withSecrets);
        }
        return freeze(out);
      }
      if (prefix && secretPaths.has(prefix)) {
        return withSecrets ? makeSecret(v) : "[REDACTED]";
      }
      return v;
    }
    const snap = Object.create(ConfigSnapshot.prototype);
    snapState.set(snap, { value: rawValue, secretPaths, layers, materialize });
    return freeze(snap);
  }

  function validateProvider(spec) {
    if (!isPlainObject(spec) && (spec === null || typeof spec !== "object")) throw invalid("provider must be an object");
    if (typeof spec.name !== "string" || spec.name.length === 0) throw invalid("provider.name must be a non-empty string");
    const hasLoad = typeof spec.load === "function";
    const hasSync = typeof spec.loadSync === "function";
    if (!hasLoad && !hasSync) throw invalid("provider must implement load() and/or loadSync()");
    if (spec.secretPaths !== undefined && (!Array.isArray(spec.secretPaths) || spec.secretPaths.some((s) => typeof s !== "string"))) throw invalid("provider.secretPaths must be an array of strings");
    if (spec.optional !== undefined && typeof spec.optional !== "boolean") throw invalid("provider.optional must be a boolean");
    return freeze({
      name: spec.name,
      ...(hasLoad ? { load: spec.load } : {}),
      ...(hasSync ? { loadSync: spec.loadSync } : {}),
      ...(spec.secretPaths ? { secretPaths: freeze([...spec.secretPaths]) } : {}),
      ...(spec.optional !== undefined ? { optional: spec.optional } : {}),
    });
  }
  function defineProvider(spec) { return validateProvider(spec); }

  function checkOptionsObject(opts, allowed, what) {
    if (opts === undefined) return {};
    if (!isPlainObject(opts)) throw invalid(`${what} options must be a plain object`);
    for (const k of Object.keys(opts)) if (!allowed.includes(k)) throw invalid(`${what}: unknown option '${k}'`);
    return opts;
  }
  function commonOpts(opts, what) {
    const o = checkOptionsObject(opts, ["name", "secret", "secretPaths", "optional", "maxBytes"], what);
    return o;
  }
  function strOpt(v, what) { if (v !== undefined && typeof v !== "string") throw invalid(`${what} must be a string`); return v; }
  function fileDescriptor(kind, opts, what) {
    const o = checkOptionsObject(opts, ["name", "path", "optional", "maxBytes", "secret", "secretPaths", "prefix", "separator", "flat", "case", "vars", "env", "allow", "allowlist", "noInterpolate"], what);
    if (typeof o.path !== "string" || o.path.length === 0) throw invalid(`${what} requires a string path`);
    return freeze({ kind, ...o });
  }
  function mapSource(data, opts) {
    const o = commonOpts(opts, "mapSource");
    if (!isPlainObject(data)) throw invalid("mapSource data must be a plain object");
    return freeze({ kind: "map", name: o.name ?? "map", data: sanitizeData(data, new Set()), ...(o.secret !== undefined ? { secret: o.secret } : {}), ...(o.secretPaths ? { secretPaths: [...o.secretPaths] } : {}) });
  }
  function envSource(opts) {
    const o = checkOptionsObject(opts, ["name", "prefix", "separator", "flat", "case", "vars", "allow", "allowlist", "secret", "secretPaths"], "envSource");
    const allow = o.allow ?? o.allowlist;
    if (o.vars !== undefined && !isPlainObject(o.vars)) throw invalid("envSource vars must be a plain object");
    if (allow !== undefined && (!Array.isArray(allow) || allow.some((s) => typeof s !== "string"))) throw invalid("envSource allow must be an array of strings");
    return freeze({ kind: "env", name: o.name ?? "env", ...(o.prefix !== undefined ? { prefix: strOpt(o.prefix, "prefix") } : {}), ...(o.separator !== undefined ? { separator: o.separator } : {}), ...(o.flat !== undefined ? { flat: !!o.flat } : {}), ...(o.case !== undefined ? { case: o.case } : {}), ...(o.vars ? { vars: sanitizeData(o.vars, new Set()) } : {}), ...(allow ? { allow } : {}), ...(o.secret !== undefined ? { secret: o.secret } : {}), ...(o.secretPaths ? { secretPaths: [...o.secretPaths] } : {}) });
  }
  function dotenvSource(opts) {
    const o = checkOptionsObject(opts, ["name", "path", "prefix", "separator", "flat", "optional", "maxBytes", "secret", "secretPaths", "env", "vars", "noInterpolate", "interpolate"], "dotenvSource");
    if (typeof o.path !== "string" || o.path.length === 0) throw invalid("dotenvSource requires a string path");
    const d = { kind: "dotenv", name: o.name ?? "dotenv", path: o.path, ...(o.prefix !== undefined ? { prefix: o.prefix } : {}), ...(o.separator !== undefined ? { separator: o.separator } : {}), ...(o.flat !== undefined ? { flat: !!o.flat } : {}), ...(o.optional !== undefined ? { optional: !!o.optional } : {}), ...(o.maxBytes !== undefined ? { maxBytes: o.maxBytes } : {}), ...(o.secret !== undefined ? { secret: o.secret } : {}), ...(o.secretPaths ? { secretPaths: [...o.secretPaths] } : {}), ...(o.interpolate === false ? { noInterpolate: true } : {}) };
    const envv = o.env ?? o.vars;
    if (envv !== undefined) d.env = sanitizeData(envv, new Set());
    return freeze(d);
  }
  function jsonSource(opts) { return freeze({ ...fileDescriptor("json", typeof opts === "string" ? { path: opts } : opts, "jsonSource") }); }
  function jsoncSource(opts) { return freeze({ ...fileDescriptor("jsonc", typeof opts === "string" ? { path: opts } : opts, "jsoncSource") }); }
  function tomlSource(opts) { return freeze({ ...fileDescriptor("toml", typeof opts === "string" ? { path: opts } : opts, "tomlSource") }); }
  function yamlSource(opts) { return freeze({ ...fileDescriptor("yaml", typeof opts === "string" ? { path: opts } : opts, "yamlSource") }); }

  function normalizeOptions(options) {
    if (Array.isArray(options)) return { sources: options };
    if (!isPlainObject(options)) throw invalid("loadConfig requires an options object with sources");
    for (const k of Object.keys(options)) if (!["sources", "secretPaths", "schema"].includes(k)) throw invalid(`loadConfig: unknown option '${k}'`);
    if (!Array.isArray(options.sources)) throw invalid("loadConfig requires sources array");
    return options;
  }
  function isCustomProvider(s) {
    return s !== null && typeof s === "object" && !BUILTIN_KINDS.has(s.kind) && (typeof s.load === "function" || typeof s.loadSync === "function");
  }
  function checkEnabled(kind, name) {
    if (kind === "map") return;
    if (!enabledProviders.includes(kind)) {
      throw cfgError("VAEL_CONFIG_PROVIDER_DISABLED", `provider '${kind}' (${name}) requires Cargo feature 'config-${kind}', which is not compiled in`);
    }
  }
  function toDescriptor(s, index) {
    if (isCustomProvider(s)) return null; // resolved by caller
    if (s === null || typeof s !== "object" || typeof s.kind !== "string" || !BUILTIN_KINDS.has(s.kind)) {
      throw invalid(`sources[${index}] must be a source descriptor or a custom provider`);
    }
    checkEnabled(s.kind, s.name ?? s.kind);
    const d = { kind: s.kind, name: s.name ?? `${s.kind}-${index}` };
    for (const k of ["path", "prefix", "separator", "flat", "case", "vars", "env", "allow", "optional", "maxBytes", "secret", "secretPaths", "data", "password", "keyFile", "keyFilePath", "rootGroup", "includePaths", "includeFields", "allowFields", "includeRecycleBin", "mappings", "noInterpolate"]) {
      if (s[k] !== undefined) d[k] = s[k];
    }
    return d;
  }
  function callNative(descriptors, secretPaths) {
    const envelope = jsonParse(loadNative(jsonStringify({ sources: descriptors, secretPaths: secretPaths ?? [] })));
    if (!envelope || envelope.ok !== true) {
      throw cfgError(envelope?.code ?? "VAEL_CONFIG_PROVIDER_ERROR", envelope?.message ?? "config load failed", envelope?.sourceName);
    }
    return makeSnapshot(envelope);
  }
  function finishSchema(snap, schema) {
    if (schema !== undefined) runSchema(schema, snapshotView(snap, snapState.get(snap)));
    return snap;
  }

  async function loadConfig(options) {
    const opts = normalizeOptions(options);
    const descriptors = [];
    for (let i = 0; i < opts.sources.length; i += 1) {
      const s = opts.sources[i];
      if (isCustomProvider(s)) {
        const provider = validateProvider(s);
        const ctx = freeze({ name: provider.name, index: i, sourceIndex: i });
        let data;
        try {
          if (typeof provider.load === "function") data = await provider.load(ctx);
          else data = provider.loadSync(ctx);
        } catch (e) {
          if (provider.optional) { data = {}; }
          else if (e instanceof ConfigError) throw e;
          else throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' failed`, provider.name);
        }
        if (data === undefined || data === null) data = {};
        if (!isPlainObject(data)) throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' must return a plain object`, provider.name);
        descriptors.push({ kind: "map", name: provider.name, data: sanitizeData(data, new Set()), ...(provider.secretPaths ? { secretPaths: [...provider.secretPaths] } : {}), ...(provider.optional ? { optional: true } : {}) });
      } else {
        descriptors.push(toDescriptor(s, i));
      }
    }
    const snap = callNative(descriptors, opts.secretPaths);
    return finishSchema(snap, opts.schema);
  }

  function loadConfigSync(options) {
    const opts = normalizeOptions(options);
    const descriptors = [];
    for (let i = 0; i < opts.sources.length; i += 1) {
      const s = opts.sources[i];
      if (isCustomProvider(s)) {
        const provider = validateProvider(s);
        const ctx = freeze({ name: provider.name, index: i, sourceIndex: i });
        let data;
        try {
          if (typeof provider.loadSync === "function") data = provider.loadSync(ctx);
          else {
            data = provider.load(ctx);
            if (data !== null && typeof data === "object" && typeof data.then === "function") {
              data.then(() => {}, () => {});
              throw cfgError("VAEL_CONFIG_ASYNC_PROVIDER", `custom provider '${provider.name}' is async; use loadConfig() or implement loadSync()`, provider.name);
            }
          }
        } catch (e) {
          if (e instanceof ConfigError) throw e;
          if (provider.optional) data = {};
          else throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' failed`, provider.name);
        }
        if (data === undefined || data === null) data = {};
        if (!isPlainObject(data)) throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' must return a plain object`, provider.name);
        descriptors.push({ kind: "map", name: provider.name, data: sanitizeData(data, new Set()), ...(provider.secretPaths ? { secretPaths: [...provider.secretPaths] } : {}) });
      } else {
        descriptors.push(toDescriptor(s, i));
      }
    }
    const snap = callNative(descriptors, opts.secretPaths);
    return finishSchema(snap, opts.schema);
  }

  return freeze({
    ConfigError, SecretValue, ConfigSnapshot,
    loadConfig, loadConfigSync,
    mapSource, envSource, dotenvSource, jsonSource, jsoncSource, tomlSource, yamlSource,
    defineProvider,
  });
}
