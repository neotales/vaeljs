function createVaelConfig(host) {
  "use strict";
  const loadNative = host.loadNative;
  const loadNativeAsync = typeof host.loadNativeAsync === "function" ? host.loadNativeAsync : null;
  const enabledProviders = typeof host.enabledProviders === "string"
    ? JSON.parse(host.enabledProviders)
    : (host.enabledProviders ?? []);
  const jsonParse = host.jsonParse ?? JSON.parse;
  const jsonStringify = host.jsonStringify ?? JSON.stringify;
  // Captured intrinsics: function objects are captured once at facade
  // creation so later prototype tampering cannot redirect them.
  const OBJ_FREEZE = host.objectFreeze ?? Object.freeze;
  const freeze = OBJ_FREEZE;
  const defineProperty = host.objectDefineProperty ?? Object.defineProperty;
  const createObj = host.objectCreate ?? Object.create;
  const WeakMapCtor = host.WeakMap ?? WeakMap;
  const PromiseCtor = host.Promise ?? Promise;
  const isProxyFn = typeof host.isProxy === "function" ? host.isProxy : null;
  const wmGetFn = WeakMapCtor.prototype.get;
  const wmSetFn = WeakMapCtor.prototype.set;
  const wmHasFn = WeakMapCtor.prototype.has;
  const wmDeleteFn = WeakMapCtor.prototype.delete;
  const wmGet = host.weakMapGet ?? ((m, k) => wmGetFn.call(m, k));
  const wmSet = host.weakMapSet ?? ((m, k, v) => wmSetFn.call(m, k, v));
  const wmHas = host.weakMapHas ?? ((m, k) => wmHasFn.call(m, k));
  const wmDelete = host.weakMapDelete ?? ((m, k) => wmDeleteFn.call(m, k));
  const getProtoOf = Object.getPrototypeOf;
  const hasOwnFn = Object.prototype.hasOwnProperty;
  const inspectSym = Symbol.for("nodejs.util.inspect.custom");

  const DANGEROUS = new Set(["__proto__", "constructor", "prototype"]);
  const BUILTIN_KINDS = new Set(["map", "env", "dotenv", "json", "jsonc", "toml", "yaml", "keepass"]);
  const FILE_KINDS = new Set(["dotenv", "json", "jsonc", "toml", "yaml", "keepass"]);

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
      wmSet(secretText, this, value === null ? "" : String(value));
      freeze(this);
    }
    expose() {
      if (!wmHas(secretText, this)) throw invalid("SecretValue branding check failed");
      return wmGet(secretText, this);
    }
    reveal() { return this.expose(); }
    toString() { return "[REDACTED]"; }
    toJSON() { return "[REDACTED]"; }
    [inspectSym]() { return "[REDACTED]"; }
  }
  function makeSecret(value) {
    const sv = createObj(SecretValue.prototype);
    wmSet(secretText, sv, value === null ? "" : String(value));
    return freeze(sv);
  }
  function isSecretValue(v) {
    return (v !== null && (typeof v === "object" || typeof v === "function")) && wmHas(secretText, v);
  }

  function isProxyValue(v) {
    try { return isProxyFn ? !!isProxyFn(v) : false; } catch { return true; }
  }
  function isPlainObject(v) {
    if (v === null || typeof v !== "object" || Array.isArray(v)) return false;
    if (isProxyValue(v)) return false;
    const proto = getProtoOf(v);
    return proto === Object.prototype || proto === null;
  }
  // Copies own enumerable data properties only; accessor properties (which
  // would run user getters) are rejected instead of invoked.
  const getOwnDesc = globalThis.Object?.getOwnPropertyDescriptor ?? Object.getOwnPropertyDescriptor;
  function ownDataProps(v) {
    const out = createObj(null);
    for (const k of Object.keys(v)) {
      const d = getOwnDesc ? getOwnDesc(v, k) : null;
      if (d && !("value" in d)) throw invalid("accessor properties are not allowed in config options");
      out[k] = d ? d.value : v[k];
    }
    return out;
  }
  function sanitizeData(value, seen) {
    if (value === null || typeof value === "string" || typeof value === "boolean") return value;
    if (typeof value === "number") {
      if (!Number.isFinite(value)) throw invalid("non-finite numbers are not allowed in config data");
      return value;
    }
    if (typeof value === "bigint") return value;
    if (isProxyValue(value)) throw invalid("proxies are not allowed in config data");
    if (Array.isArray(value)) {
      if (seen.has(value)) throw invalid("circular config data");
      seen.add(value);
      const out = [];
      for (let i = 0; i < value.length; i += 1) {
        const d = getOwnDesc ? getOwnDesc(value, String(i)) : null;
        const item = d && "value" in d ? d.value : undefined;
        if (item === undefined && !(d && "value" in d)) throw invalid("accessor properties are not allowed in config data");
        out.push(item === undefined ? null : sanitizeData(item, seen));
      }
      seen.delete(value);
      return out;
    }
    if (isPlainObject(value)) {
      if (seen.has(value)) throw invalid("circular config data");
      seen.add(value);
      const out = createObj(null);
      const props = ownDataProps(value);
      for (const key of Object.keys(props)) {
        if (DANGEROUS.has(key)) throw invalid(`key '${key}' is not allowed`);
        const item = props[key];
        if (item === undefined) continue;
        out[key] = sanitizeData(item, seen);
      }
      seen.delete(value);
      return out;
    }
    throw invalid("config data must contain only plain objects, arrays, and scalars");
  }

  // Encodes validated data as an explicit typed node tree matching the
  // output wire shape: maps are [key, node] pairs and bigints are explicit
  // int nodes, so a literal map like {"$vael_i128": "42"} can never collide
  // with a bigint encoding. Out-of-range bigints are rejected.
  const I128_MIN = -(2n ** 127n);
  const I128_MAX = 2n ** 127n - 1n;
  function sanitizeNode(value, seen) {
    if (value === null) return { kind: "null", value: null };
    if (typeof value === "boolean") return { kind: "bool", value };
    if (typeof value === "string") return { kind: "string", value };
    if (typeof value === "number") {
      if (!Number.isFinite(value)) throw invalid("non-finite numbers are not allowed in config data");
      if (Number.isInteger(value) && Math.abs(value) <= Number.MAX_SAFE_INTEGER) {
        return { kind: "int", value: String(value) };
      }
      return { kind: "float", value };
    }
    if (typeof value === "bigint") {
      if (value < I128_MIN || value > I128_MAX) throw invalid("bigint config value is outside the i128 range");
      return { kind: "int", value: value.toString() };
    }
    if (isProxyValue(value)) throw invalid("proxies are not allowed in config data");
    if (Array.isArray(value)) {
      if (seen.has(value)) throw invalid("circular config data");
      seen.add(value);
      const out = [];
      for (let i = 0; i < value.length; i += 1) {
        const d = getOwnDesc ? getOwnDesc(value, String(i)) : null;
        const item = d && "value" in d ? d.value : undefined;
        if (item === undefined && !(d && "value" in d)) throw invalid("accessor properties are not allowed in config data");
        out.push(sanitizeNode(item === undefined ? null : item, seen));
      }
      seen.delete(value);
      return { kind: "array", value: out };
    }
    if (isPlainObject(value)) {
      if (seen.has(value)) throw invalid("circular config data");
      seen.add(value);
      const props = ownDataProps(value);
      const pairs = [];
      for (const key of Object.keys(props)) {
        if (DANGEROUS.has(key)) throw invalid(`key '${key}' is not allowed`);
        const item = props[key];
        if (item === undefined) continue;
        pairs.push([key, sanitizeNode(item, seen)]);
      }
      seen.delete(value);
      return { kind: "map", value: pairs };
    }
    throw invalid("config data must contain only plain objects, arrays, and scalars");
  }

  // --- Structured-node tree handling -------------------------------------
  // Nodes are {kind, value, secret, origin?}; map values are [key, node]
  // pairs; int/uint values are exact decimal strings.
  function scalarJS(node) {
    switch (node.kind) {
      case "null": return null;
      case "bool": return node.value;
      case "int":
      case "uint": {
        const b = BigInt(node.value);
        return b >= BigInt(Number.MIN_SAFE_INTEGER) && b <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(b) : b;
      }
      case "float": return node.value;
      case "string": return node.value;
      case "datetime": return node.value;
      default: throw invalid("not a scalar node");
    }
  }
  function isScalarKind(kind) {
    return kind !== "array" && kind !== "map";
  }
  function lookupNode(root, parts) {
    let cur = root;
    let secretAbove = false;
    for (const seg of parts) {
      if (!cur || cur.kind !== "map") return { found: false };
      if (cur.secret) secretAbove = true;
      let next;
      for (const pair of cur.value) {
        if (pair[0] === seg) { next = pair[1]; break; }
      }
      if (next === undefined) return { found: false };
      cur = next;
    }
    return { found: true, node: cur, secretAbove, secret: secretAbove || (cur ? !!cur.secret : false) };
  }
  function splitPath(path) {
    if (typeof path !== "string" || path.length === 0) throw invalid("path must be a non-empty string");
    const parts = path.split(".");
    if (parts.some((p) => p.length === 0)) throw invalid("path must not contain empty segments");
    return parts;
  }
  function collectSecretInfo(node, segs, secretSegs, secretValues) {
    const secret = !!node.secret;
    if (secret && segs.length > 0) secretSegs.push(segs.join("\u0000"));
    if (secret && isScalarKind(node.kind)) {
      const v = scalarJS(node);
      if (v !== null && v !== undefined) {
        const text = String(v);
        if (text.length > 0) secretValues.push(text);
      }
    }
    if (node.kind === "array") {
      for (const item of node.value) collectSecretInfo(item, segs, secretSegs, secretValues);
    } else if (node.kind === "map") {
      for (const pair of node.value) collectSecretInfo(pair[1], [...segs, pair[0]], secretSegs, secretValues);
    }
  }

  // Raw node lookup stays private to this closure: external callers must
  // never receive a mutable raw subtree (which could contain secret
  // descendants and bypass redaction).
  function hitOf(self, path) {
    const st = stateOf(self);
    const hit = lookupNode(st.root, splitPath(path));
    if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${path}'`);
    if (hit.secret) throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is secret; use getSecret()`);
    return hit;
  }
  const snapState = new WeakMapCtor();
  function stateOf(self) {
    const st = wmGet(snapState, self);
    if (!st) throw invalid("ConfigSnapshot branding check failed");
    return st;
  }
  class ConfigSnapshot {
    constructor() { throw invalid("ConfigSnapshot instances are created by loadConfig"); }
    get(path, fallback) {
      const st = stateOf(this);
      const hit = lookupNode(st.root, splitPath(path));
      if (!hit.found) return arguments.length >= 2 ? fallback : undefined;
      // Secrecy is checked before descending: a secret node never exposes
      // its structure through get() either (leaves become SecretValues).
      return st.materializeNode(hit.node, true, hit.secretAbove);
    }
    require(path) {
      const st = stateOf(this);
      const hit = lookupNode(st.root, splitPath(path));
      if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${path}'`);
      return st.materializeNode(hit.node, true, hit.secretAbove);
    }
    has(path) {
      const st = stateOf(this);
      return lookupNode(st.root, splitPath(path)).found;
    }
    getString(path) {
      const hit = hitOf(this, path);
      if (hit.node.kind !== "string" && hit.node.kind !== "datetime") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a string`);
      return hit.node.value;
    }
    getNumber(path) {
      const hit = hitOf(this, path);
      if (hit.node.kind === "float") return hit.node.value;
      if (hit.node.kind === "int" || hit.node.kind === "uint") {
        const b = BigInt(hit.node.value);
        if (b < BigInt(Number.MIN_SAFE_INTEGER) || b > BigInt(Number.MAX_SAFE_INTEGER)) {
          throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is outside the safe range for getNumber(); use getBigInt()`);
        }
        return Number(b);
      }
      throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a number`);
    }
    getBigInt(path) {
      const hit = hitOf(this, path);
      if (hit.node.kind !== "int" && hit.node.kind !== "uint") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not an integer`);
      return BigInt(hit.node.value);
    }
    getBoolean(path) {
      const hit = hitOf(this, path);
      if (hit.node.kind !== "bool") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a boolean`);
      return hit.node.value;
    }
    getBool(path) { return this.getBoolean(path); }
    getSecret(path) {
      const st = stateOf(this);
      const hit = lookupNode(st.root, splitPath(path));
      if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${path}'`);
      if (!isScalarKind(hit.node.kind)) throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a scalar secret`);
      return makeSecret(scalarJS(hit.node));
    }
    keys(prefix) {
      const st = stateOf(this);
      const hit = prefix === undefined ? { found: true, node: st.root } : lookupNode(st.root, splitPath(prefix));
      if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${prefix}'`);
      if (!hit.node || hit.node.kind !== "map") throw cfgError("VAEL_CONFIG_TYPE_ERROR", "keys() requires a map");
      return freeze(hit.node.value.map((pair) => pair[0]));
    }
    origin(path) {
      const st = stateOf(this);
      const hit = lookupNode(st.root, splitPath(path));
      if (!hit.found) return undefined;
      return hit.node.origin;
    }
    child(prefix) {
      const st = stateOf(this);
      const parts = splitPath(prefix);
      const hit = lookupNode(st.root, parts);
      if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${prefix}'`);
      if (hit.node.kind !== "map") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${prefix}' is not a map`);
      const self = this;
      const join = (p) => (p === undefined ? prefix : `${prefix}.${p}`);
      return freeze({
        get: (p, fb) => (p === undefined ? foreignMaterialize(st, hit) : self.get(join(p), fb)),
        require: (p) => self.require(join(p)),
        has: (p) => self.has(join(p)),
        getString: (p) => self.getString(join(p)),
        getNumber: (p) => self.getNumber(join(p)),
        getBigInt: (p) => self.getBigInt(join(p)),
        getBoolean: (p) => self.getBoolean(join(p)),
        getBool: (p) => self.getBoolean(join(p)),
        getSecret: (p) => self.getSecret(join(p)),
        keys: (p) => (p === undefined ? self.keys(prefix) : self.keys(join(p))),
        origin: (p) => self.origin(join(p)),
        explain: (p) => self.explain(join(p)),
        child: (p) => self.child(join(p)),
        toObject: () => st.materializeNode(hit.node, false, hit.secretAbove),
        toJSON: () => st.materializeNode(hit.node, false, hit.secretAbove),
        validate: (schema) => runSchema(schema, st.materializeNode(hit.node, true, hit.secretAbove), st, parts),
      });
    }
    toObject() {
      const st = stateOf(this);
      return st.materializeNode(st.root, false, false);
    }
    toJSON() { return this.toObject(); }
    explain(path) {
      const st = stateOf(this);
      const parts = splitPath(path);
      const hit = lookupNode(st.root, parts);
      const layers = [];
      for (let i = 0; i < st.layers.length; i += 1) {
        const layer = st.layers[i];
        const lhit = lookupNode(layer.root, parts);
        if (!lhit.found) continue;
        const secret = lhit.secret || layer.secret || pathMatchesSecret(path, layer.secretPaths);
        const active = hit.found && (hit.node.originIndex !== undefined
          ? hit.node.originIndex === layer.index
          : hit.node.origin === layer.name);
        const entry = createObj(null);
        entry.source = layer.name; entry.name = layer.name;
        entry.sourceIndex = i; entry.index = i;
        entry.active = active;
        entry.secret = secret;
        entry.valueType = lhit.node.kind;
        if (secret) entry.preview = "[REDACTED]";
        else if (isScalarKind(lhit.node.kind)) entry.preview = String(scalarJS(lhit.node)).slice(0, 64);
        layers.push(freeze(entry));
      }
      const exists = hit.found;
      const origin = exists ? hit.node.origin : undefined;
      const out = createObj(null);
      out.path = path;
      out.exists = exists;
      if (origin !== undefined) out.origin = origin;
      if (exists && hit.node.originIndex !== undefined) out.originIndex = hit.node.originIndex;
      out.secret = exists ? hit.secret : false;
      if (exists) out.valueType = hit.node.kind;
      out.layers = freeze(layers);
      return freeze(out);
    }
    validate(schema) {
      const st = stateOf(this);
      return runSchema(schema, st.materializeNode(st.root, true, false), st);
    }
    [inspectSym]() { return "[ConfigSnapshot redacted]"; }
  }
  function foreignMaterialize(st, hit) {
    return st.materializeNode(hit.node, true, hit.secretAbove);
  }
  function pathMatchesSecret(path, patterns) {
    const parts = String(path).split(".");
    for (const p of patterns ?? []) {
      const segs = Array.isArray(p) ? p : String(p).split(".");
      if (segs.length > 0 && segs[segs.length - 1] === "*") {
        const pre = segs.slice(0, -1);
        if (parts.length >= pre.length && pre.every((seg, i) => seg === parts[i])) return true;
      } else if (segs.length === parts.length && segs.every((seg, i) => seg === parts[i])) return true;
    }
    return false;
  }

  // --- Schema validation with secret-safe messages -----------------------
  function issueSegs(pathVal) {
    if (!Array.isArray(pathVal)) return pathVal === undefined || pathVal === "" ? [] : [String(pathVal)];
    return pathVal.map((seg) => {
      if (seg !== null && typeof seg === "object") return String(seg.key ?? "");
      return String(seg);
    });
  }
  function isPrefix(a, b) {
    if (a.length > b.length) return false;
    return a.every((s, i) => s === b[i]);
  }
  function issueTouchesSecret(st, segs) {
    if (!st || !st.secretSegs) return false;
    for (const joined of st.secretSegs) {
      const secretSegs = joined.split("\u0000");
      if (isPrefix(segs, secretSegs) || isPrefix(secretSegs, segs)) return true;
    }
    return false;
  }
  function scrubMessage(message, st) {
    let out = String(message);
    if (st && st.secretValues) {
      for (const v of st.secretValues) {
        if (v && out.includes(v)) out = out.split(v).join("[REDACTED]");
      }
    }
    return out;
  }
  function sanitizeConfigError(e, st, prefixSegs) {
    const err = cfgError(e.code ?? "VAEL_CONFIG_VALIDATION_ERROR", scrubMessage(e.message ?? "config error", st), e.sourceName);
    if (Array.isArray(e.issues)) {
      const prefix = prefixSegs ?? [];
      err.issues = freeze(e.issues.map((i) => {
        const segs = issueSegs(i.path);
        const secret = issueTouchesSecret(st, [...prefix, ...segs]);
        return freeze({
          path: segs.join("."),
          message: secret ? "[REDACTED]" : scrubMessage(String(i.message ?? "invalid"), st),
        });
      }));
    }
    return err;
  }
  function isThenable(v) {
    return v !== null && (typeof v === "object" || typeof v === "function") && typeof v.then === "function";
  }
  function standardResult(result, st, prefixSegs) {
    if (result && Array.isArray(result.issues) && result.issues.length > 0) {
      const issues = result.issues.map((i) => {
        const segs = issueSegs(i.path);
        const secret = issueTouchesSecret(st, [...(prefixSegs ?? []), ...segs]);
        return freeze({
          path: segs.join("."),
          message: secret ? "[REDACTED]" : scrubMessage(String(i.message ?? "invalid"), st),
        });
      });
      const err = cfgError("VAEL_CONFIG_VALIDATION_ERROR", "config validation failed");
      err.issues = freeze(issues);
      throw err;
    }
    return result ? result.value : undefined;
  }
  function validationFailure(e, st, prefixSegs) {
    if (e instanceof ConfigError) return sanitizeConfigError(e, st, prefixSegs);
    return cfgError("VAEL_CONFIG_VALIDATION_ERROR", "schema validation failed");
  }
  function runSchema(schema, value, st, prefixSegs) {
    const prefix = prefixSegs ?? [];
    if (typeof schema === "function") {
      let result;
      try { result = schema(value); } catch (e) { throw validationFailure(e, st, prefix); }
      if (isThenable(result)) {
        throw cfgError("VAEL_CONFIG_ASYNC_PROVIDER", "async schema validators are not supported by synchronous validation");
      }
      return result;
    }
    const std = schema !== null && typeof schema === "object" ? schema["~standard"] : undefined;
    if (!std || typeof std.validate !== "function") throw invalid("schema must be a Standard Schema v1 object or a function");
    let result;
    try { result = std.validate(value); } catch (e) { throw validationFailure(e, st, prefix); }
    if (isThenable(result)) {
      throw cfgError("VAEL_CONFIG_ASYNC_PROVIDER", "async schema validators are not supported by synchronous validation");
    }
    return standardResult(result, st, prefix);
  }
  async function runSchemaAsync(schema, value, st, prefixSegs) {
    const prefix = prefixSegs ?? [];
    if (typeof schema === "function") {
      let result;
      try {
        result = schema(value);
        if (isThenable(result)) result = await result;
      } catch (e) { throw validationFailure(e, st, prefix); }
      return result;
    }
    const std = schema !== null && typeof schema === "object" ? schema["~standard"] : undefined;
    if (!std || typeof std.validate !== "function") throw invalid("schema must be a Standard Schema v1 object or a function");
    let result;
    try {
      result = std.validate(value);
      if (isThenable(result)) result = await result;
    } catch (e) { throw validationFailure(e, st, prefix); }
    return standardResult(result, st, prefix);
  }

  function makeSnapshot(envelope) {
    const root = envelope.value ?? { kind: "map", value: [], secret: false };
    const layers = (envelope.layers ?? []).map((l, idx) => ({
      name: l.name, index: typeof l.index === "number" ? l.index : idx,
      secret: !!l.secret, secretPaths: l.secretPaths ?? [], root: l.value,
    }));
    const secretSegs = [];
    const secretValues = [];
    collectSecretInfo(root, [], secretSegs, secretValues);
    function materializeNode(node, withSecrets, forceSecret) {
      const secret = forceSecret || !!node.secret;
      // Secrecy is checked BEFORE descending into arrays/scalars: a
      // secret array or scalar is replaced wholesale. A secret map
      // container carries no scalar value itself, and every descendant
      // inherits its secrecy in the wire tree, so descending into it is
      // safe — each child is checked before its own descent.
      if (secret && !withSecrets && node.kind !== "map") return "[REDACTED]";
      if (node.kind === "array") {
        return freeze(node.value.map((item) => materializeNode(item, withSecrets, secret)));
      }
      if (node.kind === "map") {
        const out = createObj(null);
        for (const pair of node.value) out[pair[0]] = materializeNode(pair[1], withSecrets, secret);
        return freeze(out);
      }
      const v = scalarJS(node);
      if (secret) return withSecrets ? makeSecret(v) : "[REDACTED]";
      return v;
    }
    const snap = createObj(ConfigSnapshot.prototype);
    wmSet(snapState, snap, { root, layers, secretSegs, secretValues, materializeNode });
    return freeze(snap);
  }

  // --- Option validation (strict, fail-closed) ---------------------------
  function boolOpt(v, what) {
    if (v !== undefined && typeof v !== "boolean") throw invalid(`${what} must be a boolean`);
    return v;
  }
  function strsOpt(v, what) {
    if (v === undefined) return undefined;
    if (!Array.isArray(v) || isProxyValue(v) || v.some((s) => typeof s !== "string" || s.length === 0)) {
      throw invalid(`${what} must be an array of non-empty strings`);
    }
    return [...v];
  }
  // secretPaths entries are dot-strings or explicit segment arrays
  // (e.g. [["literal.dotted.key"]]) so dotted keys can be marked secret.
  function secretPathsOpt(v, what) {
    if (v === undefined) return undefined;
    if (!Array.isArray(v) || isProxyValue(v)) throw invalid(`${what} must be an array`);
    const out = [];
    for (const entry of v) {
      if (typeof entry === "string") {
        if (entry.length === 0) throw invalid(`${what} entries must not be empty`);
        out.push(entry);
      } else if (Array.isArray(entry) && !isProxyValue(entry)) {
        if (entry.length === 0) throw invalid(`${what} segment entries must not be empty`);
        for (const seg of entry) {
          if (typeof seg !== "string") throw invalid(`${what} segments must be strings`);
        }
        out.push([...entry]);
      } else {
        throw invalid(`${what} entries must be strings or segment arrays`);
      }
    }
    return out;
  }
  function strOpt(v, what) {
    if (v !== undefined && typeof v !== "string") throw invalid(`${what} must be a string`);
    return v;
  }
  function nameOpt(v, fallback) {
    if (v === undefined) return fallback;
    if (typeof v !== "string" || v.length === 0) throw invalid("name must be a non-empty string");
    return v;
  }
  function stringVars(v, what) {
    if (v === undefined) return undefined;
    if (!isPlainObject(v)) throw invalid(`${what} must be a plain object`);
    const props = ownDataProps(v);
    for (const k of Object.keys(props)) {
      if (typeof props[k] !== "string") throw invalid(`${what} values must be strings`);
    }
    return sanitizeData(props, new Set());
  }
  function checkOptionsObject(opts, allowed, what) {
    if (opts === undefined) return createObj(null);
    if (!isPlainObject(opts)) throw invalid(`${what} options must be a plain object`);
    const props = ownDataProps(opts);
    for (const k of Object.keys(props)) if (!allowed.includes(k)) throw invalid(`${what}: unknown option '${k}'`);
    return props;
  }
  function securityFields(o) {
    const out = {};
    const secret = boolOpt(o.secret, "secret");
    if (secret !== undefined) out.secret = secret;
    const sp = secretPathsOpt(o.secretPaths, "secretPaths");
    if (sp !== undefined) out.secretPaths = sp;
    const optional = boolOpt(o.optional, "optional");
    if (optional !== undefined) out.optional = optional;
    if (o.maxBytes !== undefined) {
      if (typeof o.maxBytes !== "number" || !Number.isFinite(o.maxBytes) || o.maxBytes <= 0) throw invalid("maxBytes must be a positive number");
      out.maxBytes = o.maxBytes;
    }
    return out;
  }
  function commonOpts(opts, what) {
    return checkOptionsObject(opts, ["name", "secret", "secretPaths", "optional", "maxBytes"], what);
  }
  function mapSource(data, opts) {
    const o = commonOpts(opts, "mapSource");
    if (!isPlainObject(data)) throw invalid("mapSource data must be a plain object");
    return freeze({ kind: "map", name: nameOpt(o.name, "map"), data: sanitizeData(data, new Set()), ...securityFields(o) });
  }
  function envSource(opts) {
    const o = checkOptionsObject(opts, ["name", "prefix", "separator", "flat", "case", "vars", "allow", "allowlist", "secret", "secretPaths"], "envSource");
    if (o.allow !== undefined && o.allowlist !== undefined) {
      const a = strsOpt(o.allow, "allow");
      const b = strsOpt(o.allowlist, "allowlist");
      if (a.length !== b.length || a.some((v, i) => v !== b[i])) throw invalid("envSource allow and allowlist disagree");
    }
    const allow = o.allow !== undefined ? strsOpt(o.allow, "allow") : strsOpt(o.allowlist, "allowlist");
    const d = { kind: "env", name: nameOpt(o.name, "env"), ...securityFields(o) };
    if (o.prefix !== undefined) d.prefix = strOpt(o.prefix, "prefix");
    if (o.separator !== undefined) d.separator = strOpt(o.separator, "separator");
    const flat = boolOpt(o.flat, "flat");
    if (flat !== undefined) d.flat = flat;
    if (o.case !== undefined) {
      if (!["preserve", "lower", "upper"].includes(o.case)) throw invalid("envSource case must be preserve, lower, or upper");
      d.case = o.case;
    }
    const vars = stringVars(o.vars, "envSource vars");
    if (vars !== undefined) d.vars = vars;
    // An explicit empty allow list denies ALL variables and is preserved.
    if (allow !== undefined) d.allow = allow;
    return freeze(d);
  }
  function dotenvSource(opts) {
    const o = checkOptionsObject(opts, ["name", "path", "prefix", "separator", "flat", "optional", "maxBytes", "secret", "secretPaths", "env", "vars", "noInterpolate", "interpolate"], "dotenvSource");
    if (typeof o.path !== "string" || o.path.length === 0) throw invalid("dotenvSource requires a string path");
    const interpolate = boolOpt(o.interpolate, "interpolate");
    const noInterpolate = boolOpt(o.noInterpolate, "noInterpolate");
    if ((interpolate === true && noInterpolate === true) || (interpolate === false && noInterpolate === false)) {
      throw invalid("dotenvSource interpolate and noInterpolate conflict");
    }
    const envv = stringVars(o.env, "dotenvSource env");
    const varsv = stringVars(o.vars, "dotenvSource vars");
    if (envv !== undefined && varsv !== undefined && jsonStringify(envv) !== jsonStringify(varsv)) {
      throw invalid("dotenvSource env and vars disagree");
    }
    const d = { kind: "dotenv", name: nameOpt(o.name, "dotenv"), path: o.path, ...securityFields(o) };
    if (o.prefix !== undefined) d.prefix = strOpt(o.prefix, "prefix");
    if (o.separator !== undefined) d.separator = strOpt(o.separator, "separator");
    const flat = boolOpt(o.flat, "flat");
    if (flat !== undefined) d.flat = flat;
    if (interpolate === false || noInterpolate === true) d.noInterpolate = true;
    else if (interpolate !== undefined) d.interpolate = interpolate;
    else if (noInterpolate !== undefined) d.noInterpolate = noInterpolate;
    const envChosen = envv ?? varsv;
    if (envChosen !== undefined) d.env = envChosen;
    return freeze(d);
  }
  function fileDescriptor(kind, opts, what) {
    const o = checkOptionsObject(opts, ["name", "path", "optional", "maxBytes", "secret", "secretPaths"], what);
    if (typeof o.path !== "string" || o.path.length === 0) throw invalid(`${what} requires a string path`);
    return freeze({ kind, name: nameOpt(o.name, kind), path: o.path, ...securityFields(o) });
  }
  function jsonSource(opts) { return fileDescriptor("json", typeof opts === "string" ? { path: opts } : opts, "jsonSource"); }
  function jsoncSource(opts) { return fileDescriptor("jsonc", typeof opts === "string" ? { path: opts } : opts, "jsoncSource"); }
  function tomlSource(opts) { return fileDescriptor("toml", typeof opts === "string" ? { path: opts } : opts, "tomlSource"); }
  function yamlSource(opts) { return fileDescriptor("yaml", typeof opts === "string" ? { path: opts } : opts, "yamlSource"); }

  function validateProvider(spec) {
    if (!isPlainObject(spec)) throw invalid("provider must be a plain object");
    return validateProviderProps(ownDataProps(spec));
  }
  function validateProviderProps(props) {
    if (typeof props.name !== "string" || props.name.length === 0) throw invalid("provider.name must be a non-empty string");
    if (props.load !== undefined && typeof props.load !== "function") throw invalid("provider.load must be a function");
    if (props.loadSync !== undefined && typeof props.loadSync !== "function") throw invalid("provider.loadSync must be a function");
    if (props.load === undefined && props.loadSync === undefined) throw invalid("provider must implement load() and/or loadSync()");
    const secret = boolOpt(props.secret, "provider.secret");
    const secretPaths = secretPathsOpt(props.secretPaths, "provider.secretPaths");
    const optional = boolOpt(props.optional, "provider.optional");
    return freeze({
      name: props.name,
      ...(props.load ? { load: props.load } : {}),
      ...(props.loadSync ? { loadSync: props.loadSync } : {}),
      ...(secret !== undefined ? { secret } : {}),
      ...(secretPaths ? { secretPaths: freeze(secretPaths) } : {}),
      ...(optional !== undefined ? { optional } : {}),
    });
  }
  function defineProvider(spec) { return validateProvider(spec); }

  function normalizeOptions(options) {
    if (Array.isArray(options)) {
      if (isProxyValue(options)) throw invalid("loadConfig options must not be a proxy");
      return { sources: options };
    }
    if (!isPlainObject(options)) throw invalid("loadConfig requires an options object with sources");
    const props = ownDataProps(options);
    for (const k of Object.keys(props)) if (!["sources", "secretPaths", "schema", "maxBytes"].includes(k)) throw invalid(`loadConfig: unknown option '${k}'`);
    if (!Array.isArray(props.sources) || isProxyValue(props.sources)) throw invalid("loadConfig requires sources array");
    const secretPaths = secretPathsOpt(props.secretPaths, "secretPaths");
    return { sources: props.sources, ...(secretPaths !== undefined ? { secretPaths } : {}), ...(props.schema !== undefined ? { schema: props.schema } : {}), ...(props.maxBytes !== undefined ? { maxBytes: props.maxBytes } : {}) };
  }
  function isCustomProvider(s) {
    return isPlainObject(s) && isCustomProps(ownDataProps(s));
  }
  function isCustomProps(props) {
    return !!props && !BUILTIN_KINDS.has(props.kind) && (typeof props.load === "function" || typeof props.loadSync === "function");
  }
  function descriptorProps(s) {
    return isPlainObject(s) ? ownDataProps(s) : null;
  }
  function checkEnabled(kind, name) {
    if (kind === "map") return;
    if (!enabledProviders.includes(kind)) {
      throw cfgError("VAEL_CONFIG_PROVIDER_DISABLED", `provider '${kind}' (${name}) requires Cargo feature 'config-${kind}', which is not compiled in`);
    }
  }

  // KeePass credentials live in a WeakMap shared privately through the
  // internal bootstrap bridge (host.keepassCreds) between the config and
  // config/keepass facades — never in a public realm-global registry, and
  // never on the descriptor object, so JSON.stringify/console.log of a
  // descriptor cannot expose them. Without a bridge (standalone embedding)
  // each facade keeps its own closure-local map.
  const keepassCredsBridge = host.keepassCreds ?? null;
  let localKeepassCreds = null;
  function keepassCredsMap() {
    if (keepassCredsBridge) return keepassCredsBridge;
    if (!localKeepassCreds) localKeepassCreds = new WeakMapCtor();
    return localKeepassCreds;
  }

  function toDescriptor(s, index) {
    if (s === null || typeof s !== "object" || isProxyValue(s)) {
      throw invalid(`sources[${index}] must be a source descriptor or a custom provider`);
    }
    // Validate own-data descriptors BEFORE reading any raw field, so an
    // accessor cannot run user code during validation.
    if (!isPlainObject(s)) {
      throw invalid(`sources[${index}] must be a source descriptor or a custom provider`);
    }
    const props = ownDataProps(s);
    const kind = props.kind;
    if (typeof kind !== "string" || !BUILTIN_KINDS.has(kind)) {
      throw invalid(`sources[${index}] must be a source descriptor or a custom provider`);
    }
    if (props.name !== undefined && (typeof props.name !== "string" || props.name.length === 0)) {
      throw invalid("source name must be a non-empty string");
    }
    checkEnabled(kind, props.name ?? kind);
    const d = { kind, name: props.name ?? `${kind}-${index}` };
    // Fail-closed validation of security-sensitive fields on raw descriptors.
    const secret = boolOpt(props.secret, "secret");
    if (secret !== undefined) d.secret = secret;
    const secretPaths = secretPathsOpt(props.secretPaths, "secretPaths");
    if (secretPaths !== undefined) d.secretPaths = secretPaths;
    const optional = boolOpt(props.optional, "optional");
    if (optional !== undefined) d.optional = optional;
    // Explicit null on allow/interpolate fields is malformed, not omission.
    if (props.allow !== undefined) strsOpt(props.allow, "allow");
    if (props.allowlist !== undefined) strsOpt(props.allowlist, "allowlist");
    if (props.interpolate !== undefined) boolOpt(props.interpolate, "interpolate");
    if (props.noInterpolate !== undefined) boolOpt(props.noInterpolate, "noInterpolate");
    for (const k of ["path", "prefix", "separator", "flat", "case", "vars", "env", "allow", "allowlist", "maxBytes", "password", "keyFile", "keyFilePath", "rootGroup", "includePaths", "includeFields", "allowFields", "includeRecycleBin", "mappings", "noInterpolate", "interpolate"]) {
      if (props[k] !== undefined) d[k] = props[k];
    }
    if (kind === "map" && props.data !== undefined) {
      if (!isPlainObject(props.data)) throw invalid("mapSource data must be a plain object");
      // Explicit distinct wire field: only `typedData` is decoded as a
      // typed node tree natively; plain `data` never triggers sniffing.
      d.typedData = sanitizeNode(props.data, new Set());
    }
    if (kind === "keepass") {
      // Prefer opaque WeakMap credentials over any enumerable fields.
      const creds = wmGet(keepassCredsMap(), s);
      if (creds) {
        if (creds.password !== undefined) d.password = creds.password;
        if (creds.keyFile !== undefined) d.keyFile = creds.keyFile;
        if (creds.keyFilePath !== undefined) d.keyFilePath = creds.keyFilePath;
      }
    }
    return d;
  }
  function snapshotFromEnvelopeText(text) {
    const envelope = jsonParse(text);
    if (!envelope || envelope.ok !== true) {
      throw cfgError(envelope?.code ?? "VAEL_CONFIG_PROVIDER_ERROR", envelope?.message ?? "config load failed", envelope?.sourceName);
    }
    return makeSnapshot(envelope);
  }
  function callNative(descriptors, secretPaths) {
    return snapshotFromEnvelopeText(loadNative(jsonStringify({ sources: descriptors, secretPaths: secretPaths ?? [] })));
  }
  async function callNativeAsync(descriptors, secretPaths) {
    const input = jsonStringify({ sources: descriptors, secretPaths: secretPaths ?? [] });
    if (loadNativeAsync) return snapshotFromEnvelopeText(await loadNativeAsync(input));
    return snapshotFromEnvelopeText(loadNative(input));
  }
  function finishSchema(snap, schema) {
    if (schema !== undefined) {
      const st = wmGet(snapState, snap);
      runSchema(schema, st.materializeNode(st.root, true, false), st);
    }
    return snap;
  }
  async function finishSchemaAsync(snap, schema) {
    if (schema !== undefined) {
      const st = wmGet(snapState, snap);
      await runSchemaAsync(schema, st.materializeNode(st.root, true, false), st);
    }
    return snap;
  }
  function providerDescriptor(provider, data, i) {
    if (!isPlainObject(data)) throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' must return a plain object`, provider.name);
    const d = { kind: "map", name: provider.name, typedData: sanitizeNode(data, new Set()) };
    if (provider.secretPaths) d.secretPaths = [...provider.secretPaths];
    if (provider.secret !== undefined) d.secret = provider.secret;
    if (provider.optional) d.optional = true;
    void i;
    return d;
  }
  function applyMaxBytes(descriptor, maxBytes) {
    if (maxBytes === undefined || !descriptor || typeof descriptor !== "object") return descriptor;
    if (!FILE_KINDS.has(descriptor.kind) || descriptor.maxBytes !== undefined) return descriptor;
    const copy = { ...descriptor, maxBytes };
    const creds = wmGet(keepassCredsMap(), descriptor);
    if (creds) wmSet(keepassCredsMap(), copy, creds);
    return freeze(copy);
  }

  async function loadConfig(options) {
    const opts = normalizeOptions(options);
    const descriptors = [];
    for (let i = 0; i < opts.sources.length; i += 1) {
      const s = opts.sources[i];
      const sProps = descriptorProps(s);
      if (isCustomProps(sProps)) {
        const provider = validateProviderProps(sProps);
        const ctx = freeze({ name: provider.name, index: i, sourceIndex: i });
        let data;
        try {
          if (typeof provider.load === "function") data = await provider.load(ctx);
          else data = provider.loadSync(ctx);
        } catch (e) {
          if (provider.optional && !(e instanceof ConfigError)) data = {};
          else if (e instanceof ConfigError) throw sanitizeConfigError(e, null);
          else throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' failed`, provider.name);
        }
        if (data === undefined || data === null) data = {};
        descriptors.push(providerDescriptor(provider, data, i));
      } else {
        descriptors.push(applyMaxBytes(toDescriptor(s, i), opts.maxBytes));
      }
    }
    const snap = await callNativeAsync(descriptors, opts.secretPaths);
    return finishSchemaAsync(snap, opts.schema);
  }

  function loadConfigSync(options) {
    const opts = normalizeOptions(options);
    const descriptors = [];
    for (let i = 0; i < opts.sources.length; i += 1) {
      const s = opts.sources[i];
      const sProps = descriptorProps(s);
      if (isCustomProps(sProps)) {
        const provider = validateProviderProps(sProps);
        // Require an explicit synchronous capability up front: never
        // invoke async load() on a sync call (zero side effects).
        if (typeof provider.loadSync !== "function") {
          throw cfgError("VAEL_CONFIG_ASYNC_PROVIDER", `custom provider '${provider.name}' is async; use loadConfig() or implement loadSync()`, provider.name);
        }
        const ctx = freeze({ name: provider.name, index: i, sourceIndex: i });
        let data;
        try {
          data = provider.loadSync(ctx);
        } catch (e) {
          if (e instanceof ConfigError) throw sanitizeConfigError(e, null);
          if (provider.optional) data = {};
          else throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' failed`, provider.name);
        }
        if (data !== null && typeof data === "object" && typeof data.then === "function") {
          throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' loadSync returned a promise`, provider.name);
        }
        if (data === undefined || data === null) data = {};
        descriptors.push(providerDescriptor(provider, data, i));
      } else {
        descriptors.push(applyMaxBytes(toDescriptor(s, i), opts.maxBytes));
      }
    }
    const snap = callNative(descriptors, opts.secretPaths);
    return finishSchema(snap, opts.schema);
  }

  // --- ConfigBuilder -------------------------------------------------------
  const builderState = new WeakMapCtor();
  class ConfigBuilder {
    constructor() {
      wmSet(builderState, this, { sources: [], secretPaths: [], schema: undefined, maxBytes: undefined });
      freeze(this);
    }
    _st() {
      const st = wmGet(builderState, this);
      if (!st) throw invalid("ConfigBuilder branding check failed");
      return st;
    }
    add(source) { this._st().sources.push(source); return this; }
    addMap(data, opts) { return this.add(mapSource(data, opts)); }
    addEnv(opts) { return this.add(envSource(opts)); }
    addDotenv(opts) { return this.add(dotenvSource(opts)); }
    addJson(opts) { return this.add(jsonSource(opts)); }
    addJsonc(opts) { return this.add(jsoncSource(opts)); }
    addToml(opts) { return this.add(tomlSource(opts)); }
    addYaml(opts) { return this.add(yamlSource(opts)); }
    addProvider(spec) { return this.add(defineProvider(spec)); }
    secretPaths(paths) {
      const v = secretPathsOpt(paths, "secretPaths");
      if (v === undefined) throw invalid("secretPaths must be an array of non-empty strings");
      this._st().secretPaths = v;
      return this;
    }
    schema(s) { this._st().schema = s; return this; }
    maxBytes(n) {
      if (typeof n !== "number" || !Number.isFinite(n) || n <= 0) throw invalid("maxBytes must be a positive number");
      this._st().maxBytes = n;
      return this;
    }
    _options() {
      const st = this._st();
      const options = { sources: [...st.sources] };
      if (st.secretPaths.length > 0) options.secretPaths = [...st.secretPaths];
      if (st.schema !== undefined) options.schema = st.schema;
      if (st.maxBytes !== undefined) options.maxBytes = st.maxBytes;
      return options;
    }
    load() { return loadConfig(this._options()); }
    loadSync() { return loadConfigSync(this._options()); }
  }
  function createBuilder() { return new ConfigBuilder(); }

  // Class hardening: exported classes and prototypes are immutable.
  freeze(ConfigError); freeze(ConfigError.prototype);
  freeze(SecretValue); freeze(SecretValue.prototype);
  freeze(ConfigSnapshot); freeze(ConfigSnapshot.prototype);
  freeze(ConfigBuilder); freeze(ConfigBuilder.prototype);

  return freeze({
    ConfigError, SecretValue, ConfigSnapshot, ConfigBuilder, createBuilder,
    loadConfig, loadConfigSync,
    mapSource, envSource, dotenvSource, jsonSource, jsoncSource, tomlSource, yamlSource,
    defineProvider,
  });
}
