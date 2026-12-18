function createVaelConfig(host) {
  "use strict";
  const loadNative = host.loadNative;
  const loadNativeAsync = typeof host.loadNativeAsync === "function" ? host.loadNativeAsync : null;
  const jsonParse = host.jsonParse;
  const jsonStringify = host.jsonStringify;
  // Bootstrap-captured intrinsics forwarded through the host bag: every
  // operation below uses only these captured values, never a live global
  // or prototype lookup at call time, so later tampering with globals or
  // prototypes cannot redirect validation, parsing, or redaction.
  const freeze = host.objectFreeze;
  const createObj = host.objectCreate;
  const objectDefineProperty = host.objectDefineProperty;
  const objectKeys = host.objectKeys;
  const getOwnDesc = host.objectGetOwnPropertyDescriptor;
  const objectGetPrototypeOf = host.objectGetPrototypeOf;
  const OBJECT_PROTO = host.objectProto;
  const arrayIsArray = host.arrayIsArray;
  const numberIsFinite = host.numberIsFinite;
  const numberIsInteger = host.numberIsInteger;
  const MAX_SAFE_INTEGER = host.maxSafeInteger ?? 9007199254740991;
  const BigIntCtor = host.BigInt;
  const NumberCtor = host.Number;
  const StringCtor = host.String;
  const SetCtor = host.Set;
  const setHas = host.setHas;
  const setAdd = host.setAdd;
  const setDelete = host.setDelete;
  const stringSplit = host.stringSplit;
  const stringIncludes = host.stringIncludes;
  const stringCharCodeAt = host.stringCharCodeAt;
  const stringSlice = host.stringSlice;
  const arrayJoin = host.arrayJoin;
  const WeakMapCtor = host.WeakMap;
  const isProxyFn = typeof host.isProxy === "function" ? host.isProxy : null;
  const wmGet = host.weakMapGet;
  const wmSet = host.weakMapSet;
  const wmHas = host.weakMapHas;
  const ErrorCtor = host.Error;
  const enabledProviders = typeof host.enabledProviders === "string"
    ? jsonParse(host.enabledProviders)
    : (host.enabledProviders ?? []);
  const inspectSym = host.inspectSym;

  const NO_VALUE = createObj(null);
  function ownDescValue(holder, key) {
    if (holder === null || holder === undefined) return NO_VALUE;
    let desc;
    try { desc = getOwnDesc(holder, key); } catch { return NO_VALUE; }
    if (!desc) return NO_VALUE;
    let valueDesc;
    try { valueDesc = getOwnDesc(desc, "value"); } catch { return NO_VALUE; }
    if (!valueDesc) return NO_VALUE;
    return valueDesc.value;
  }
  function fieldOf(holder, key) {
    const v = ownDescValue(holder, key);
    return v === NO_VALUE ? undefined : v;
  }
  function listIncludes(arr, x) {
    for (let i = 0; i < arr.length; i += 1) if (arr[i] === x) return true;
    return false;
  }
  // defineProperty-based append: Array.prototype.push would perform
  // [[Set]] and fire tampered Array.prototype[<index>] /
  // Object.prototype[<index>] setters (ECMA-262 §23.1.3.20).
  function pushOwn(arr, value) {
    const desc = createObj(null);
    desc.value = value;
    desc.writable = true;
    desc.enumerable = true;
    desc.configurable = true;
    objectDefineProperty(arr, arr.length, desc);
  }
  // Own-data definition bypassing prototype setters (e.g. tampered
  // Object.prototype.code / .issues accessors).
  function defineOwnData(obj, key, value) {
    const desc = createObj(null);
    desc.value = value;
    desc.writable = true;
    desc.enumerable = true;
    desc.configurable = true;
    objectDefineProperty(obj, key, desc);
  }
  function arrayCopy(arr) {
    const out = [];
    for (let i = 0; i < arr.length; i += 1) pushOwn(out, arr[i]);
    return out;
  }
  function nodeOf(kind, value) {
    const o = createObj(null);
    o.kind = kind;
    o.value = value;
    return o;
  }
  function notFound() {
    const o = createObj(null);
    o.found = false;
    return o;
  }
  // Public frozen descriptors are null-prototype objects; a
  // non-enumerable own toString keeps String(descriptor) working as
  // "[object Object]" without reintroducing prototype setters.
  function withObjectToString(o) {
    const desc = createObj(null);
    desc.value = function () { return "[object Object]"; };
    desc.writable = false;
    desc.enumerable = false;
    desc.configurable = false;
    objectDefineProperty(o, "toString", desc);
    return o;
  }

  // Populated through the captured setAdd only: `new SetCtor([...])`
  // would consult live Set.prototype.add and
  // Array.prototype[Symbol.iterator] during lazy initialization.
  function makeSet(items) {
    const s = new SetCtor();
    for (let i = 0; i < items.length; i += 1) setAdd(s, items[i]);
    return s;
  }
  const DANGEROUS = makeSet(["__proto__", "constructor", "prototype"]);
  const BUILTIN_KINDS = makeSet(["map", "env", "dotenv", "json", "jsonc", "toml", "yaml", "keepass"]);
  const FILE_KINDS = makeSet(["dotenv", "json", "jsonc", "toml", "yaml", "keepass"]);

  // WeakMap brand: identity checks never consult the tamperable
  // Function.prototype[Symbol.hasInstance] via `instanceof`.
  const configErrorBrand = new WeakMapCtor();
  function isConfigError(e) {
    if (e === null || (typeof e !== "object" && typeof e !== "function")) return false;
    return wmHas(configErrorBrand, e) === true;
  }
  class ConfigError extends ErrorCtor {
    constructor(code, message, sourceName) {
      super(message);
      defineOwnData(this, "name", "ConfigError");
      defineOwnData(this, "code", code);
      if (sourceName !== undefined) defineOwnData(this, "sourceName", sourceName);
      wmSet(configErrorBrand, this, true);
    }
  }
  function cfgError(code, message, sourceName) { return new ConfigError(code, message, sourceName); }
  function invalid(message) { return cfgError("VAEL_CONFIG_INVALID_OPTION", message); }

  // Native payload serialization without JSON.stringify's toJSON hook:
  // calling jsonStringify on arrays/objects would invoke live
  // Array.prototype.toJSON / Object.prototype.toJSON
  // (ECMA-262 §25.5.2.1), letting tampered prototypes observe
  // credentials or strip secret/secretPaths. Primitives go through the
  // captured jsonStringify; containers are walked with own-data reads.
  function safeJsonStringify(value) {
    if (value === null) return "null";
    const t = typeof value;
    if (t === "boolean") return value ? "true" : "false";
    if (t === "number") {
      if (!numberIsFinite(value)) throw invalid("non-finite numbers cannot be serialized to the native config loader");
      return jsonStringify(value);
    }
    if (t === "string") return jsonStringify(value);
    if (t === "object" && isProxyValue(value)) throw invalid("proxies are not allowed in the native config payload");
    if (arrayIsArray(value)) {
      let out = "[";
      for (let i = 0; i < value.length; i += 1) {
        const item = ownDescValue(value, StringCtor(i));
        if (item === NO_VALUE) throw invalid("accessor properties are not allowed in the native config payload");
        if (i > 0) out += ",";
        out += safeJsonStringify(item === undefined ? null : item);
      }
      return out + "]";
    }
    if (t === "object") {
      if (objectGetPrototypeOf(value) !== null) throw invalid("native config payload objects must be null-prototype");
      const keys = objectKeys(value);
      let out = "{";
      let first = true;
      for (let i = 0; i < keys.length; i += 1) {
        const k = keys[i];
        const v = ownDescValue(value, k);
        if (v === NO_VALUE) throw invalid("accessor properties are not allowed in the native config payload");
        if (v === undefined) continue;
        if (!first) out += ",";
        first = false;
        out += jsonStringify(k);
        out += ":";
        out += safeJsonStringify(v);
      }
      return out + "}";
    }
    throw invalid("unsupported value in the native config payload");
  }

  const secretText = new WeakMapCtor();
  class SecretValue {
    constructor(value) {
      if (value === undefined || (value !== null && typeof value === "object")) {
        throw invalid("SecretValue requires a scalar value");
      }
      wmSet(secretText, this, value === null ? "" : StringCtor(value));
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
    wmSet(secretText, sv, value === null ? "" : StringCtor(value));
    return freeze(sv);
  }

  function isProxyValue(v) {
    try { return isProxyFn ? !!isProxyFn(v) : false; } catch { return true; }
  }
  function isPlainObject(v) {
    if (v === null || typeof v !== "object" || arrayIsArray(v)) return false;
    if (isProxyValue(v)) return false;
    const proto = objectGetPrototypeOf(v);
    return proto === OBJECT_PROTO || proto === null;
  }
  // Copies own enumerable data properties only; accessor properties (which
  // would run user getters) are rejected instead of invoked.
  function ownDataProps(v) {
    const out = createObj(null);
    const keys = objectKeys(v);
    for (let i = 0; i < keys.length; i += 1) {
      const k = keys[i];
      const val = ownDescValue(v, k);
      if (val === NO_VALUE) throw invalid("accessor properties are not allowed in config options");
      out[k] = val;
    }
    return out;
  }
  function sanitizeData(value, seen) {
    if (value === null || typeof value === "string" || typeof value === "boolean") return value;
    if (typeof value === "number") {
      if (!numberIsFinite(value)) throw invalid("non-finite numbers are not allowed in config data");
      return value;
    }
    if (typeof value === "bigint") return value;
    if (isProxyValue(value)) throw invalid("proxies are not allowed in config data");
    if (arrayIsArray(value)) {
      if (setHas(seen, value)) throw invalid("circular config data");
      setAdd(seen, value);
      const out = [];
      for (let i = 0; i < value.length; i += 1) {
        const item = ownDescValue(value, StringCtor(i));
        if (item === NO_VALUE) throw invalid("accessor properties are not allowed in config data");
        pushOwn(out, item === undefined ? null : sanitizeData(item, seen));
      }
      setDelete(seen, value);
      return out;
    }
    if (isPlainObject(value)) {
      if (setHas(seen, value)) throw invalid("circular config data");
      setAdd(seen, value);
      const out = createObj(null);
      const props = ownDataProps(value);
      const pKeys = objectKeys(props);
      for (let i = 0; i < pKeys.length; i += 1) {
        const key = pKeys[i];
        if (setHas(DANGEROUS, key)) throw invalid(`key '${key}' is not allowed`);
        const item = props[key];
        if (item === undefined) continue;
        out[key] = sanitizeData(item, seen);
      }
      setDelete(seen, value);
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
    if (value === null) return nodeOf("null", null);
    if (typeof value === "boolean") return nodeOf("bool", value);
    if (typeof value === "string") return nodeOf("string", value);
    if (typeof value === "number") {
      if (!numberIsFinite(value)) throw invalid("non-finite numbers are not allowed in config data");
      if (numberIsInteger(value) && (value < 0 ? -value : value) <= MAX_SAFE_INTEGER) {
        return nodeOf("int", StringCtor(value));
      }
      return nodeOf("float", value);
    }
    if (typeof value === "bigint") {
      if (value < I128_MIN || value > I128_MAX) throw invalid("bigint config value is outside the i128 range");
      return nodeOf("int", StringCtor(value));
    }
    if (isProxyValue(value)) throw invalid("proxies are not allowed in config data");
    if (arrayIsArray(value)) {
      if (setHas(seen, value)) throw invalid("circular config data");
      setAdd(seen, value);
      const out = [];
      for (let i = 0; i < value.length; i += 1) {
        const item = ownDescValue(value, StringCtor(i));
        if (item === NO_VALUE) throw invalid("accessor properties are not allowed in config data");
        pushOwn(out, sanitizeNode(item === undefined ? null : item, seen));
      }
      setDelete(seen, value);
      return nodeOf("array", out);
    }
    if (isPlainObject(value)) {
      if (setHas(seen, value)) throw invalid("circular config data");
      setAdd(seen, value);
      const props = ownDataProps(value);
      const pairs = [];
      const pKeys = objectKeys(props);
      for (let i = 0; i < pKeys.length; i += 1) {
        const key = pKeys[i];
        if (setHas(DANGEROUS, key)) throw invalid(`key '${key}' is not allowed`);
        const item = props[key];
        if (item === undefined) continue;
        const pair = [];
        pushOwn(pair, key);
        pushOwn(pair, sanitizeNode(item, seen));
        pushOwn(pairs, pair);
      }
      setDelete(seen, value);
      return nodeOf("map", pairs);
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
        const b = BigIntCtor(node.value);
        return b >= -9007199254740991n && b <= 9007199254740991n ? NumberCtor(b) : b;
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
  // Pure ASCII-digit canonical array-index parsing: no pattern matching
  // objects and no numeric-coercion calls, so tampered globals or
  // prototypes cannot widen the accepted index syntax. Returns -1 for
  // empty, leading-zero multi-digit, or non-digit segments.
  function parseArrayIndex(seg) {
    if (seg.length === 0) return -1;
    if (seg.length > 1 && stringCharCodeAt(seg, 0) === 48) return -1;
    let n = 0;
    for (let i = 0; i < seg.length; i += 1) {
      const code = stringCharCodeAt(seg, i);
      if (code < 48 || code > 57) return -1;
      n = n * 10 + (code - 48);
      if (n > MAX_SAFE_INTEGER) return -1;
    }
    return n;
  }
  function lookupNode(root, parts) {
    let cur = root;
    let secretAbove = false;
    for (let pi = 0; pi < parts.length; pi += 1) {
      const seg = parts[pi];
      if (!cur) return notFound();
      if (cur.secret) secretAbove = true;
      let next;
      if (cur.kind === "map") {
        for (let j = 0; j < cur.value.length; j += 1) {
          const pair = cur.value[j];
          if (pair[0] === seg) { next = pair[1]; break; }
        }
      } else if (cur.kind === "array") {
        const idx = parseArrayIndex(seg);
        if (idx < 0 || idx >= cur.value.length) return notFound();
        next = cur.value[idx];
      } else {
        return notFound();
      }
      if (next === undefined) return notFound();
      cur = next;
    }
    const hit = createObj(null);
    hit.found = true;
    hit.node = cur;
    hit.secretAbove = secretAbove;
    hit.secret = secretAbove || (cur ? !!cur.secret : false);
    return hit;
  }
  function resolveFallback(fallback) {
    return typeof fallback === "function" ? fallback() : fallback;
  }
  function secretTypeError(path) {
    return cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is secret; use getSecret()`);
  }
  function splitPath(path) {
    if (typeof path !== "string" || path.length === 0) throw invalid("path must be a non-empty string");
    const parts = stringSplit(path, ".");
    for (let i = 0; i < parts.length; i += 1) {
      if (parts[i].length === 0) throw invalid("path must not contain empty segments");
    }
    return parts;
  }
  function collectSecretInfo(node, segs, secretSegs, secretValues) {
    const secret = !!node.secret;
    if (secret && segs.length > 0) pushOwn(secretSegs, arrayJoin(segs, "\u0000"));
    if (secret && isScalarKind(node.kind)) {
      const v = scalarJS(node);
      if (v !== null && v !== undefined) {
        const text = StringCtor(v);
        if (text.length > 0) pushOwn(secretValues, text);
      }
    }
    if (node.kind === "array") {
      for (let i = 0; i < node.value.length; i += 1) {
        const childSegs = arrayCopy(segs);
        pushOwn(childSegs, StringCtor(i));
        collectSecretInfo(node.value[i], childSegs, secretSegs, secretValues);
      }
    } else if (node.kind === "map") {
      for (let i = 0; i < node.value.length; i += 1) {
        const pair = node.value[i];
        const childSegs = arrayCopy(segs);
        pushOwn(childSegs, pair[0]);
        collectSecretInfo(pair[1], childSegs, secretSegs, secretValues);
      }
    }
  }

  // Raw node lookup stays private to this closure: external callers must
  // never receive a mutable raw subtree (which could contain secret
  // descendants and bypass redaction).
  function hitOf(self, path) {
    const st = stateOf(self);
    const hit = lookupNode(st.root, splitPath(path));
    if (hit.found && hit.secret) throw secretTypeError(path);
    return hit;
  }
  const snapState = new WeakMapCtor();
  function stateOf(self) {
    const st = wmGet(snapState, self);
    if (!st) throw invalid("ConfigSnapshot branding check failed");
    return st;
  }
  class ConfigSnapshot {
    constructor() { throw invalid("ConfigSnapshot instances are created by buildConfig"); }
    get(path) {
      const hit = hitOf(this, path);
      if (!hit.found) return undefined;
      if (hit.node.kind !== "string" && hit.node.kind !== "datetime") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a string`);
      return hit.node.value;
    }
    tryGet(path, fallback) {
      if (arguments.length < 2) throw invalid("tryGet requires a fallback argument");
      const hit = hitOf(this, path);
      if (!hit.found) return resolveFallback(fallback);
      if (hit.node.kind !== "string" && hit.node.kind !== "datetime") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a string`);
      return hit.node.value;
    }
    getValue(path) {
      const st = stateOf(this);
      const hit = lookupNode(st.root, splitPath(path));
      if (!hit.found) return undefined;
      return st.materializeNode(hit.node, true, hit.secretAbove);
    }
    tryValue(path, fallback) {
      if (arguments.length < 2) throw invalid("tryValue requires a fallback argument");
      const st = stateOf(this);
      const hit = lookupNode(st.root, splitPath(path));
      if (!hit.found) return resolveFallback(fallback);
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
    getNumber(path) {
      const hit = hitOf(this, path);
      if (!hit.found) return undefined;
      if (hit.node.kind === "float") return hit.node.value;
      if (hit.node.kind === "int" || hit.node.kind === "uint") {
        const b = BigIntCtor(hit.node.value);
        if (b < -9007199254740991n || b > 9007199254740991n) {
          throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is outside the safe range for getNumber(); use getBigInt()`);
        }
        return NumberCtor(b);
      }
      throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a number`);
    }
    tryNumber(path, fallback) {
      if (arguments.length < 2) throw invalid("tryNumber requires a fallback argument");
      const hit = hitOf(this, path);
      if (!hit.found) return resolveFallback(fallback);
      if (hit.node.kind === "float") return hit.node.value;
      if (hit.node.kind === "int" || hit.node.kind === "uint") {
        const b = BigIntCtor(hit.node.value);
        if (b < -9007199254740991n || b > 9007199254740991n) {
          throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is outside the safe range for tryNumber(); use tryBigInt()`);
        }
        return NumberCtor(b);
      }
      throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a number`);
    }
    getBigInt(path) {
      const hit = hitOf(this, path);
      if (!hit.found) return undefined;
      if (hit.node.kind !== "int" && hit.node.kind !== "uint") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not an integer`);
      return BigIntCtor(hit.node.value);
    }
    tryBigInt(path, fallback) {
      if (arguments.length < 2) throw invalid("tryBigInt requires a fallback argument");
      const hit = hitOf(this, path);
      if (!hit.found) return resolveFallback(fallback);
      if (hit.node.kind !== "int" && hit.node.kind !== "uint") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not an integer`);
      return BigIntCtor(hit.node.value);
    }
    getBoolean(path) {
      const hit = hitOf(this, path);
      if (!hit.found) return undefined;
      if (hit.node.kind !== "bool") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a boolean`);
      return hit.node.value;
    }
    tryBoolean(path, fallback) {
      if (arguments.length < 2) throw invalid("tryBoolean requires a fallback argument");
      const hit = hitOf(this, path);
      if (!hit.found) return resolveFallback(fallback);
      if (hit.node.kind !== "bool") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a boolean`);
      return hit.node.value;
    }
    getSecret(path) {
      const st = stateOf(this);
      const hit = lookupNode(st.root, splitPath(path));
      if (!hit.found) return undefined;
      if (!isScalarKind(hit.node.kind)) throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a scalar secret`);
      return makeSecret(scalarJS(hit.node));
    }
    trySecret(path, fallback) {
      if (arguments.length < 2) throw invalid("trySecret requires a fallback argument");
      const st = stateOf(this);
      const hit = lookupNode(st.root, splitPath(path));
      if (!hit.found) {
        const resolved = resolveFallback(fallback);
        if (resolved === null || (typeof resolved !== "object" && typeof resolved !== "function") || !wmHas(secretText, resolved)) {
          throw invalid("trySecret fallback must be a SecretValue");
        }
        return resolved;
      }
      if (!isScalarKind(hit.node.kind)) throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${path}' is not a scalar secret`);
      return makeSecret(scalarJS(hit.node));
    }
    keys(prefix) {
      const st = stateOf(this);
      const hit = prefix === undefined ? lookupNode(st.root, []) : lookupNode(st.root, splitPath(prefix));
      if (!hit.found) throw cfgError("VAEL_CONFIG_NOT_FOUND", `no config value at '${prefix}'`);
      if (!hit.node || hit.node.kind !== "map") throw cfgError("VAEL_CONFIG_TYPE_ERROR", "keys() requires a map");
      const out = [];
      for (let i = 0; i < hit.node.value.length; i += 1) pushOwn(out, hit.node.value[i][0]);
      return freeze(out);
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
      if (hit.node.kind !== "map" && hit.node.kind !== "array") throw cfgError("VAEL_CONFIG_TYPE_ERROR", `config value at '${prefix}' is not a map or array`);
      const self = this;
      function join(p) {
        if (typeof p !== "string" || p.length === 0) throw invalid("path must be a non-empty string");
        return `${prefix}.${p}`;
      }
      const childObj = createObj(null);
      childObj.get = function (p) { return self.get(join(p)); };
      childObj.tryGet = function (p, fallback) {
        if (arguments.length < 2) throw invalid("tryGet requires a fallback argument");
        return self.tryGet(join(p), fallback);
      };
      childObj.getValue = function (p) { return self.getValue(join(p)); };
      childObj.tryValue = function (p, fallback) {
        if (arguments.length < 2) throw invalid("tryValue requires a fallback argument");
        return self.tryValue(join(p), fallback);
      };
      childObj.require = function (p) { return self.require(join(p)); };
      childObj.has = function (p) { return self.has(join(p)); };
      childObj.getNumber = function (p) { return self.getNumber(join(p)); };
      childObj.tryNumber = function (p, fallback) {
        if (arguments.length < 2) throw invalid("tryNumber requires a fallback argument");
        return self.tryNumber(join(p), fallback);
      };
      childObj.getBigInt = function (p) { return self.getBigInt(join(p)); };
      childObj.tryBigInt = function (p, fallback) {
        if (arguments.length < 2) throw invalid("tryBigInt requires a fallback argument");
        return self.tryBigInt(join(p), fallback);
      };
      childObj.getBoolean = function (p) { return self.getBoolean(join(p)); };
      childObj.tryBoolean = function (p, fallback) {
        if (arguments.length < 2) throw invalid("tryBoolean requires a fallback argument");
        return self.tryBoolean(join(p), fallback);
      };
      childObj.getSecret = function (p) { return self.getSecret(join(p)); };
      childObj.trySecret = function (p, fallback) {
        if (arguments.length < 2) throw invalid("trySecret requires a fallback argument");
        return self.trySecret(join(p), fallback);
      };
      childObj.keys = function (p) { return p === undefined ? self.keys(prefix) : self.keys(join(p)); };
      childObj.origin = function (p) { return self.origin(join(p)); };
      childObj.explain = function (p) { return self.explain(join(p)); };
      childObj.child = function (p) { return self.child(join(p)); };
      childObj.toObject = function () { return st.materializeNode(hit.node, false, hit.secretAbove); };
      childObj.toJSON = function () { return st.materializeNode(hit.node, false, hit.secretAbove); };
      childObj.validate = function (schema) { return runSchema(schema, st.materializeNode(hit.node, true, hit.secretAbove), st, parts); };
      childObj.toString = function () { return "[object ConfigSnapshotChild]"; };
      return freeze(childObj);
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
        else if (isScalarKind(lhit.node.kind)) entry.preview = stringSlice(StringCtor(scalarJS(lhit.node)), 0, 64);
        pushOwn(layers, freeze(entry));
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
  function pathMatchesSecret(path, patterns) {
    const parts = stringSplit(StringCtor(path), ".");
    const list = patterns ?? [];
    for (let pi = 0; pi < list.length; pi += 1) {
      const p = list[pi];
      const segs = arrayIsArray(p) ? p : stringSplit(StringCtor(p), ".");
      if (segs.length > 0 && segs[segs.length - 1] === "*") {
        const preLen = segs.length - 1;
        if (parts.length >= preLen) {
          let ok = true;
          for (let i = 0; i < preLen; i += 1) {
            if (!(segs[i] === parts[i] || segs[i] === "*")) { ok = false; break; }
          }
          if (ok) return true;
        }
      } else if (segs.length === parts.length) {
        let ok = true;
        for (let i = 0; i < segs.length; i += 1) {
          if (!(segs[i] === parts[i] || segs[i] === "*")) { ok = false; break; }
        }
        if (ok) return true;
      }
    }
    return false;
  }

  // --- Schema validation with secret-safe messages -----------------------
  function issueSegs(pathVal) {
    if (!arrayIsArray(pathVal)) return pathVal === undefined || pathVal === "" ? [] : [StringCtor(pathVal)];
    const out = [];
    for (let i = 0; i < pathVal.length; i += 1) {
      const seg = pathVal[i];
      if (seg !== null && typeof seg === "object") {
        const kv = fieldOf(seg, "key");
        pushOwn(out, kv === undefined || kv === null ? "" : StringCtor(kv));
      } else {
        pushOwn(out, StringCtor(seg));
      }
    }
    return out;
  }
  function isPrefix(a, b) {
    if (a.length > b.length) return false;
    for (let i = 0; i < a.length; i += 1) if (a[i] !== b[i]) return false;
    return true;
  }
  function issueTouchesSecret(st, segs) {
    if (!st || !st.secretSegs) return false;
    for (let i = 0; i < st.secretSegs.length; i += 1) {
      const secretSegs = stringSplit(st.secretSegs[i], "\u0000");
      if (isPrefix(segs, secretSegs) || isPrefix(secretSegs, segs)) return true;
    }
    return false;
  }
  function scrubMessage(message, st) {
    let out = StringCtor(message);
    if (st && st.secretValues) {
      for (let i = 0; i < st.secretValues.length; i += 1) {
        const v = st.secretValues[i];
        if (v && stringIncludes(out, v)) out = arrayJoin(stringSplit(out, v), "[REDACTED]");
      }
    }
    return out;
  }
  function sanitizeConfigError(e, st, prefixSegs) {
    const err = cfgError(fieldOf(e, "code") ?? "VAEL_CONFIG_VALIDATION_ERROR", scrubMessage(fieldOf(e, "message") ?? "config error", st), fieldOf(e, "sourceName"));
    const rawIssues = fieldOf(e, "issues");
    if (arrayIsArray(rawIssues)) {
      const prefix = prefixSegs ?? [];
      const issues = [];
      for (let i = 0; i < rawIssues.length; i += 1) {
        const iss = rawIssues[i];
        const segs = issueSegs(fieldOf(iss, "path"));
        const joinedSegs = arrayCopy(prefix);
        for (let j = 0; j < segs.length; j += 1) pushOwn(joinedSegs, segs[j]);
        const secret = issueTouchesSecret(st, joinedSegs);
        const msgVal = fieldOf(iss, "message");
        const rec = createObj(null);
        rec.path = arrayJoin(segs, ".");
        rec.message = secret ? "[REDACTED]" : scrubMessage(StringCtor(msgVal ?? "invalid"), st);
        pushOwn(issues, freeze(rec));
      }
      defineOwnData(err, "issues", freeze(issues));
    }
    return err;
  }
  function isThenable(v) {
    return v !== null && (typeof v === "object" || typeof v === "function") && typeof v.then === "function";
  }
  function standardResult(result, st, prefixSegs) {
    const rawIssues = result ? fieldOf(result, "issues") : undefined;
    if (arrayIsArray(rawIssues) && rawIssues.length > 0) {
      const issues = [];
      const prefix = prefixSegs ?? [];
      for (let i = 0; i < rawIssues.length; i += 1) {
        const iss = rawIssues[i];
        const segs = issueSegs(fieldOf(iss, "path"));
        const joinedSegs = arrayCopy(prefix);
        for (let j = 0; j < segs.length; j += 1) pushOwn(joinedSegs, segs[j]);
        const secret = issueTouchesSecret(st, joinedSegs);
        const msgVal = fieldOf(iss, "message");
        const rec = createObj(null);
        rec.path = arrayJoin(segs, ".");
        rec.message = secret ? "[REDACTED]" : scrubMessage(StringCtor(msgVal ?? "invalid"), st);
        pushOwn(issues, freeze(rec));
      }
      const err = cfgError("VAEL_CONFIG_VALIDATION_ERROR", "config validation failed");
      defineOwnData(err, "issues", freeze(issues));
      throw err;
    }
    return result ? fieldOf(result, "value") : undefined;
  }
  function validationFailure(e, st, prefixSegs) {
    if (isConfigError(e)) return sanitizeConfigError(e, st, prefixSegs);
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
    const std = schema !== null && typeof schema === "object" ? fieldOf(schema, "~standard") : undefined;
    const validateFn = std ? fieldOf(std, "validate") : undefined;
    if (!std || typeof validateFn !== "function") throw invalid("schema must be a Standard Schema v1 object or a function");
    let result;
    try { result = validateFn(value); } catch (e) { throw validationFailure(e, st, prefix); }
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
    const std = schema !== null && typeof schema === "object" ? fieldOf(schema, "~standard") : undefined;
    const validateFn = std ? fieldOf(std, "validate") : undefined;
    if (!std || typeof validateFn !== "function") throw invalid("schema must be a Standard Schema v1 object or a function");
    let result;
    try {
      result = validateFn(value);
      if (isThenable(result)) result = await result;
    } catch (e) { throw validationFailure(e, st, prefix); }
    return standardResult(result, st, prefix);
  }

  function makeSnapshot(envelope) {
    let root = fieldOf(envelope, "value");
    if (root === undefined || root === null) {
      root = createObj(null);
      root.kind = "map";
      root.value = [];
      root.secret = false;
    }
    const rawLayers = fieldOf(envelope, "layers") ?? [];
    const layers = [];
    for (let idx = 0; idx < rawLayers.length; idx += 1) {
      const l = rawLayers[idx];
      const layer = createObj(null);
      const lIndex = fieldOf(l, "index");
      layer.name = fieldOf(l, "name");
      layer.index = typeof lIndex === "number" ? lIndex : idx;
      layer.secret = !!fieldOf(l, "secret");
      layer.secretPaths = fieldOf(l, "secretPaths") ?? [];
      layer.root = fieldOf(l, "value");
      pushOwn(layers, layer);
    }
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
        const outArr = [];
        for (let i = 0; i < node.value.length; i += 1) {
          pushOwn(outArr, materializeNode(node.value[i], withSecrets, secret));
        }
        return freeze(outArr);
      }
      if (node.kind === "map") {
        const out = createObj(null);
        for (let i = 0; i < node.value.length; i += 1) {
          const pair = node.value[i];
          out[pair[0]] = materializeNode(pair[1], withSecrets, secret);
        }
        return freeze(out);
      }
      const v = scalarJS(node);
      if (secret) return withSecrets ? makeSecret(v) : "[REDACTED]";
      return v;
    }
    const snap = createObj(ConfigSnapshot.prototype);
    const state = createObj(null);
    state.root = root;
    state.layers = layers;
    state.secretSegs = secretSegs;
    state.secretValues = secretValues;
    state.materializeNode = materializeNode;
    wmSet(snapState, snap, state);
    return freeze(snap);
  }

  // --- Option validation (strict, fail-closed) ---------------------------
  function boolOpt(v, what) {
    if (v !== undefined && typeof v !== "boolean") throw invalid(`${what} must be a boolean`);
    return v;
  }
  // Fresh dense copy of an option array read only through own data
  // descriptors: sparse holes and accessor elements are rejected without
  // ever invoking a getter.
  function ownArrayDataItems(arr, what) {
    if (!arrayIsArray(arr) || isProxyValue(arr)) throw invalid(`${what} must be an array`);
    const out = [];
    for (let i = 0; i < arr.length; i += 1) {
      const val = ownDescValue(arr, StringCtor(i));
      if (val === NO_VALUE) throw invalid("accessor properties are not allowed in config options");
      pushOwn(out, val);
    }
    return out;
  }
  function strsOpt(v, what) {
    if (v === undefined) return undefined;
    const items = ownArrayDataItems(v, what);
    for (let i = 0; i < items.length; i += 1) {
      if (typeof items[i] !== "string" || items[i].length === 0) {
        throw invalid(`${what} must be an array of non-empty strings`);
      }
    }
    return items;
  }
  // secretPaths entries are dot-strings or explicit segment arrays
  // (e.g. [["literal.dotted.key"]]) so dotted keys can be marked secret.
  function secretPathsOpt(v, what) {
    if (v === undefined) return undefined;
    const items = ownArrayDataItems(v, what);
    const out = [];
    for (let i = 0; i < items.length; i += 1) {
      const entry = items[i];
      if (typeof entry === "string") {
        if (entry.length === 0) throw invalid(`${what} entries must not be empty`);
        pushOwn(out, entry);
      } else if (arrayIsArray(entry) && !isProxyValue(entry)) {
        if (entry.length === 0) throw invalid(`${what} segment entries must not be empty`);
        const segs = ownArrayDataItems(entry, what);
        for (let j = 0; j < segs.length; j += 1) {
          if (typeof segs[j] !== "string") throw invalid(`${what} segments must be strings`);
        }
        pushOwn(out, segs);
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
    const pKeys = objectKeys(props);
    for (let i = 0; i < pKeys.length; i += 1) {
      if (typeof props[pKeys[i]] !== "string") throw invalid(`${what} values must be strings`);
    }
    return sanitizeData(props, new SetCtor());
  }
  function checkOptionsObject(opts, allowed, what) {
    if (opts === undefined) return createObj(null);
    if (!isPlainObject(opts)) throw invalid(`${what} options must be a plain object`);
    const props = ownDataProps(opts);
    const pKeys = objectKeys(props);
    for (let i = 0; i < pKeys.length; i += 1) {
      if (!listIncludes(allowed, pKeys[i])) throw invalid(`${what}: unknown option '${pKeys[i]}'`);
    }
    return props;
  }
  function securityFields(o) {
    const out = createObj(null);
    const secret = boolOpt(o.secret, "secret");
    if (secret !== undefined) out.secret = secret;
    const sp = secretPathsOpt(o.secretPaths, "secretPaths");
    if (sp !== undefined) out.secretPaths = sp;
    const optional = boolOpt(o.optional, "optional");
    if (optional !== undefined) out.optional = optional;
    if (o.maxBytes !== undefined) {
      if (typeof o.maxBytes !== "number" || !numberIsFinite(o.maxBytes) || o.maxBytes <= 0) throw invalid("maxBytes must be a positive number");
      out.maxBytes = o.maxBytes;
    }
    return out;
  }
  function copyOwn(target, source) {
    const keys = objectKeys(source);
    for (let i = 0; i < keys.length; i += 1) target[keys[i]] = source[keys[i]];
    return target;
  }
  function map(...args) {
    if (args.length === 1) {
      const a0 = args[0];
      if (!isPlainObject(a0)) throw invalid("map requires a plain object of values or MapOptions");
      const props = ownDataProps(a0);
      const keys = objectKeys(props);
      const allowed = ["name", "values", "secret", "secretPaths"];
      let onlyAllowed = true;
      for (let i = 0; i < keys.length; i += 1) {
        if (!listIncludes(allowed, keys[i])) { onlyAllowed = false; break; }
      }
      const valuesVal = fieldOf(props, "values");
      const isOptions = valuesVal !== undefined && isPlainObject(valuesVal) && onlyAllowed;
      if (isOptions) {
        const name = nameOpt(props.name, "map");
        const secret = boolOpt(props.secret, "secret");
        const sp = secretPathsOpt(props.secretPaths, "secretPaths");
        const sec = createObj(null);
        if (secret !== undefined) sec.secret = secret;
        if (sp !== undefined) sec.secretPaths = sp;
        const desc = createObj(null);
        desc.kind = "map";
        desc.name = name;
        desc.data = sanitizeData(props.values, new SetCtor());
        copyOwn(desc, sec);
        return freeze(withObjectToString(desc));
      }
      const desc = createObj(null);
      desc.kind = "map";
      desc.name = "map";
      desc.data = sanitizeData(a0, new SetCtor());
      return freeze(withObjectToString(desc));
    }
    if (args.length === 2) {
      const name = args[0];
      const values = args[1];
      if (typeof name !== "string" || name.length === 0) throw invalid("map name must be a non-empty string");
      if (!isPlainObject(values)) throw invalid("map values must be a plain object");
      const desc = createObj(null);
      desc.kind = "map";
      desc.name = name;
      desc.data = sanitizeData(values, new SetCtor());
      return freeze(withObjectToString(desc));
    }
    throw invalid("map accepts (values), (options), or (name, values)");
  }
  function envDescriptor(opts) {
    const o = checkOptionsObject(opts, ["name", "prefix", "separator", "flat", "case", "vars", "allow", "allowlist", "secret", "secretPaths"], "env");
    if (o.allow !== undefined && o.allowlist !== undefined) {
      const a = strsOpt(o.allow, "allow");
      const b = strsOpt(o.allowlist, "allowlist");
      let disagree = a.length !== b.length;
      if (!disagree) {
        for (let i = 0; i < a.length; i += 1) if (a[i] !== b[i]) { disagree = true; break; }
      }
      if (disagree) throw invalid("env allow and allowlist disagree");
    }
    const allow = o.allow !== undefined ? strsOpt(o.allow, "allow") : strsOpt(o.allowlist, "allowlist");
    const d = createObj(null);
    d.kind = "env";
    d.name = nameOpt(o.name, "env");
    copyOwn(d, securityFields(o));
    if (o.prefix !== undefined) d.prefix = strOpt(o.prefix, "prefix");
    if (o.separator !== undefined) d.separator = strOpt(o.separator, "separator");
    const flat = boolOpt(o.flat, "flat");
    if (flat !== undefined) d.flat = flat;
    if (o.case !== undefined) {
      if (!listIncludes(["preserve", "lower", "upper"], o.case)) throw invalid("env case must be preserve, lower, or upper");
      d.case = o.case;
    }
    const vars = stringVars(o.vars, "env vars");
    if (vars !== undefined) d.vars = vars;
    // An explicit empty allow list denies ALL variables and is preserved.
    if (allow !== undefined) d.allow = allow;
    return freeze(withObjectToString(d));
  }
  function env(...args) {
    if (args.length === 0) return envDescriptor(createObj(null));
    if (args.length === 1) {
      const a0 = args[0];
      if (typeof a0 === "string") {
        const o = createObj(null);
        o.prefix = a0;
        return envDescriptor(o);
      }
      if (isPlainObject(a0)) return envDescriptor(a0);
      throw invalid("env requires (), (prefix), (name, prefix), or (options)");
    }
    if (args.length === 2) {
      const a0 = args[0];
      const a1 = args[1];
      if (typeof a0 !== "string" || typeof a1 !== "string") throw invalid("env requires (), (prefix), (name, prefix), or (options)");
      const o = createObj(null);
      o.name = a0;
      o.prefix = a1;
      return envDescriptor(o);
    }
    throw invalid("env requires (), (prefix), (name, prefix), or (options)");
  }
  function dotenvDescriptor(opts) {
    const o = checkOptionsObject(opts, ["name", "path", "prefix", "separator", "flat", "optional", "maxBytes", "secret", "secretPaths", "env", "vars", "noInterpolate", "interpolate"], "dotenvFile");
    if (typeof o.path !== "string" || o.path.length === 0) throw invalid("dotenvFile requires a string path");
    const interpolate = boolOpt(o.interpolate, "interpolate");
    const noInterpolate = boolOpt(o.noInterpolate, "noInterpolate");
    if ((interpolate === true && noInterpolate === true) || (interpolate === false && noInterpolate === false)) {
      throw invalid("dotenvFile interpolate and noInterpolate conflict");
    }
    const envv = stringVars(o.env, "dotenvFile env");
    const varsv = stringVars(o.vars, "dotenvFile vars");
    if (envv !== undefined && varsv !== undefined && safeJsonStringify(envv) !== safeJsonStringify(varsv)) {
      throw invalid("dotenvFile env and vars disagree");
    }
    const d = createObj(null);
    d.kind = "dotenv";
    d.name = nameOpt(o.name, "dotenv");
    d.path = o.path;
    copyOwn(d, securityFields(o));
    if (o.prefix !== undefined) d.prefix = strOpt(o.prefix, "prefix");
    if (o.separator !== undefined) d.separator = strOpt(o.separator, "separator");
    const flat = boolOpt(o.flat, "flat");
    if (flat !== undefined) d.flat = flat;
    if (interpolate === false || noInterpolate === true) d.noInterpolate = true;
    else if (interpolate !== undefined) d.interpolate = interpolate;
    else if (noInterpolate !== undefined) d.noInterpolate = noInterpolate;
    const envChosen = envv ?? varsv;
    if (envChosen !== undefined) d.env = envChosen;
    return freeze(withObjectToString(d));
  }
  function fileDescriptor(kind, opts, what) {
    const o = checkOptionsObject(opts, ["name", "path", "optional", "maxBytes", "secret", "secretPaths"], what);
    if (typeof o.path !== "string" || o.path.length === 0) throw invalid(`${what} requires a string path`);
    const d = createObj(null);
    d.kind = kind;
    d.name = nameOpt(o.name, kind);
    d.path = o.path;
    copyOwn(d, securityFields(o));
    return freeze(withObjectToString(d));
  }
  function fileArgs(args, what) {
    if (args.length === 1) {
      const a0 = args[0];
      if (typeof a0 === "string") {
        const o = createObj(null);
        o.path = a0;
        o.optional = false;
        return o;
      }
      if (isPlainObject(a0)) return a0;
      throw invalid(`${what} requires (options), (path, optional?), or (name, path, optional?)`);
    }
    if (args.length === 2) {
      const a0 = args[0];
      const a1 = args[1];
      if (typeof a0 !== "string") throw invalid(`${what} requires (options), (path, optional?), or (name, path, optional?)`);
      if (typeof a1 === "string") {
        const o = createObj(null);
        o.name = a0;
        o.path = a1;
        o.optional = false;
        return o;
      }
      if (typeof a1 === "boolean" || a1 === undefined) {
        const o = createObj(null);
        o.path = a0;
        o.optional = a1 ?? false;
        return o;
      }
      throw invalid(`${what} requires (options), (path, optional?), or (name, path, optional?)`);
    }
    if (args.length === 3) {
      const a0 = args[0];
      const a1 = args[1];
      const a2 = args[2];
      if (typeof a0 !== "string" || typeof a1 !== "string") throw invalid(`${what} requires (options), (path, optional?), or (name, path, optional?)`);
      if (typeof a2 === "boolean" || a2 === undefined) {
        const o = createObj(null);
        o.name = a0;
        o.path = a1;
        o.optional = a2 ?? false;
        return o;
      }
      throw invalid(`${what} requires (options), (path, optional?), or (name, path, optional?)`);
    }
    throw invalid(`${what} requires (options), (path, optional?), or (name, path, optional?)`);
  }
  function dotenvFile(...args) { return dotenvDescriptor(fileArgs(args, "dotenvFile")); }
  function jsonFile(...args) { return fileDescriptor("json", fileArgs(args, "jsonFile"), "jsonFile"); }
  function jsoncFile(...args) { return fileDescriptor("jsonc", fileArgs(args, "jsoncFile"), "jsoncFile"); }
  function tomlFile(...args) { return fileDescriptor("toml", fileArgs(args, "tomlFile"), "tomlFile"); }
  function yamlFile(...args) { return fileDescriptor("yaml", fileArgs(args, "yamlFile"), "yamlFile"); }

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
    const d = createObj(null);
    d.name = props.name;
    if (props.load) d.load = props.load;
    if (props.loadSync) d.loadSync = props.loadSync;
    if (secret !== undefined) d.secret = secret;
    if (secretPaths) d.secretPaths = freeze(secretPaths);
    if (optional !== undefined) d.optional = optional;
    return freeze(withObjectToString(d));
  }
  function defineProvider(spec) { return validateProvider(spec); }

  function normalizeOptions(options) {
    if (arrayIsArray(options)) {
      if (isProxyValue(options)) throw invalid("buildConfig options must not be a proxy");
      const sources = ownArrayDataItems(options, "sources");
      const out = createObj(null);
      out.sources = sources;
      return out;
    }
    if (!isPlainObject(options)) throw invalid("buildConfig requires an options object with sources");
    const props = ownDataProps(options);
    const pKeys = objectKeys(props);
    for (let i = 0; i < pKeys.length; i += 1) {
      if (!listIncludes(["sources", "secretPaths", "schema", "maxBytes"], pKeys[i])) throw invalid(`buildConfig: unknown option '${pKeys[i]}'`);
    }
    if (props.sources === undefined) throw invalid("buildConfig requires sources array");
    const sources = ownArrayDataItems(props.sources, "sources");
    const secretPaths = secretPathsOpt(props.secretPaths, "secretPaths");
    const out = createObj(null);
    out.sources = sources;
    if (secretPaths !== undefined) out.secretPaths = secretPaths;
    if (props.schema !== undefined) out.schema = props.schema;
    if (props.maxBytes !== undefined) {
      if (typeof props.maxBytes !== "number" || !numberIsFinite(props.maxBytes) || props.maxBytes <= 0) {
        throw invalid("maxBytes must be a positive number");
      }
      out.maxBytes = props.maxBytes;
    }
    return out;
  }
  function isCustomProps(props) {
    return !!props && !setHas(BUILTIN_KINDS, props.kind) && (typeof props.load === "function" || typeof props.loadSync === "function");
  }
  function descriptorProps(s) {
    return isPlainObject(s) ? ownDataProps(s) : null;
  }
  function checkEnabled(kind, name) {
    if (kind === "map") return;
    if (!listIncludes(enabledProviders, kind)) {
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
    if (typeof kind !== "string" || !setHas(BUILTIN_KINDS, kind)) {
      throw invalid(`sources[${index}] must be a source descriptor or a custom provider`);
    }
    if (props.name !== undefined && (typeof props.name !== "string" || props.name.length === 0)) {
      throw invalid("source name must be a non-empty string");
    }
    checkEnabled(kind, props.name ?? kind);
    const d = createObj(null);
    d.kind = kind;
    d.name = props.name ?? `${kind}-${index}`;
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
    const fieldList = ["path", "prefix", "separator", "flat", "case", "vars", "env", "allow", "allowlist", "maxBytes", "password", "keyFile", "keyFilePath", "rootGroup", "includePaths", "includeFields", "allowFields", "includeRecycleBin", "mappings", "noInterpolate", "interpolate"];
    for (let fi = 0; fi < fieldList.length; fi += 1) {
      const k = fieldList[fi];
      const v = props[k];
      if (v === undefined) continue;
      if (k === "allow") {
        d[k] = strsOpt(v, "allow");
      } else if (k === "allowlist") {
        d[k] = strsOpt(v, "allowlist");
      } else if (k === "includePaths") {
        d[k] = strsOpt(v, "includePaths");
      } else if (k === "allowFields") {
        d[k] = strsOpt(v, "allowFields");
      } else if (k === "mappings") {
        const items = ownArrayDataItems(v, "mappings");
        const mapped = [];
        for (let mi = 0; mi < items.length; mi += 1) {
          const mItem = items[mi];
          if (!isPlainObject(mItem)) throw invalid("mappings entries must be plain objects");
          const mp = ownDataProps(mItem);
          const mKeys = objectKeys(mp);
          for (let mj = 0; mj < mKeys.length; mj += 1) {
            if (typeof mp[mKeys[mj]] !== "string") throw invalid("mappings fields must be strings");
          }
          pushOwn(mapped, mp);
        }
        d[k] = mapped;
      } else if (k === "vars" || k === "env") {
        if (!isPlainObject(v)) throw invalid(`${k} must be a plain object`);
        const vp = ownDataProps(v);
        const vKeys = objectKeys(vp);
        for (let vi = 0; vi < vKeys.length; vi += 1) {
          if (typeof vp[vKeys[vi]] !== "string") throw invalid(`${k} values must be strings`);
        }
        d[k] = vp;
      } else if (k === "path" || k === "prefix" || k === "separator" || k === "case" || k === "password" || k === "keyFile" || k === "keyFilePath" || k === "rootGroup") {
        if (typeof v !== "string") throw invalid(`${k} must be a string`);
        if (k === "case" && !listIncludes(["preserve", "lower", "upper"], v)) throw invalid("env case must be preserve, lower, or upper");
        d[k] = v;
      } else if (k === "flat" || k === "includeFields" || k === "includeRecycleBin" || k === "noInterpolate" || k === "interpolate") {
        if (typeof v !== "boolean") throw invalid(`${k} must be a boolean`);
        d[k] = v;
      } else if (k === "maxBytes") {
        if (typeof v !== "number" || !numberIsFinite(v) || v <= 0) throw invalid("maxBytes must be a positive number");
        d[k] = v;
      } else {
        d[k] = v;
      }
    }
    if (kind === "map" && props.data !== undefined) {
      if (!isPlainObject(props.data)) throw invalid("map data must be a plain object");
      // Explicit distinct wire field: only `typedData` is decoded as a
      // typed node tree natively; plain `data` never triggers sniffing.
      d.typedData = sanitizeNode(props.data, new SetCtor());
    }
    if (kind === "keepass") {
      // Prefer opaque WeakMap credentials over any enumerable fields.
      const creds = wmGet(keepassCredsMap(), s);
      if (creds) {
        if (creds.password !== undefined) {
          if (typeof creds.password !== "string") throw invalid("keepass password must be a string");
          d.password = creds.password;
        }
        if (creds.keyFile !== undefined) {
          if (typeof creds.keyFile !== "string") throw invalid("keepass keyFile must be a string");
          d.keyFile = creds.keyFile;
        }
        if (creds.keyFilePath !== undefined) {
          if (typeof creds.keyFilePath !== "string") throw invalid("keepass keyFilePath must be a string");
          d.keyFilePath = creds.keyFilePath;
        }
      }
    }
    return d;
  }
  function snapshotFromEnvelopeText(text) {
    const envelope = jsonParse(text);
    if (!envelope || envelope.ok !== true) {
      throw cfgError(fieldOf(envelope, "code") ?? "VAEL_CONFIG_PROVIDER_ERROR", fieldOf(envelope, "message") ?? "config load failed", fieldOf(envelope, "sourceName"));
    }
    return makeSnapshot(envelope);
  }
  function callNative(descriptors, secretPaths) {
    const payload = createObj(null);
    payload.sources = descriptors;
    payload.secretPaths = secretPaths ?? [];
    return snapshotFromEnvelopeText(loadNative(safeJsonStringify(payload)));
  }
  async function callNativeAsync(descriptors, secretPaths) {
    const payload = createObj(null);
    payload.sources = descriptors;
    payload.secretPaths = secretPaths ?? [];
    const input = safeJsonStringify(payload);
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
  function providerDescriptor(provider, data) {
    if (!isPlainObject(data)) throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' must return a plain object`, provider.name);
    const d = createObj(null);
    d.kind = "map";
    d.name = provider.name;
    d.typedData = sanitizeNode(data, new SetCtor());
    if (provider.secretPaths) d.secretPaths = ownArrayDataItems(provider.secretPaths, "secretPaths");
    if (provider.secret !== undefined) d.secret = provider.secret;
    if (provider.optional) d.optional = true;
    return d;
  }
  function applyMaxBytes(descriptor, maxBytes) {
    if (maxBytes === undefined || !descriptor || typeof descriptor !== "object") return descriptor;
    if (!setHas(FILE_KINDS, descriptor.kind) || descriptor.maxBytes !== undefined) return descriptor;
    const copy = createObj(null);
    const cKeys = objectKeys(descriptor);
    for (let i = 0; i < cKeys.length; i += 1) copy[cKeys[i]] = descriptor[cKeys[i]];
    copy.maxBytes = maxBytes;
    const creds = wmGet(keepassCredsMap(), descriptor);
    if (creds) wmSet(keepassCredsMap(), copy, creds);
    return freeze(copy);
  }

  async function buildConfig(options) {
    const opts = normalizeOptions(options);
    const descriptors = [];
    for (let i = 0; i < opts.sources.length; i += 1) {
      const s = opts.sources[i];
      const sProps = descriptorProps(s);
      if (isCustomProps(sProps)) {
        const provider = validateProviderProps(sProps);
        const ctx = createObj(null);
        ctx.name = provider.name;
        ctx.index = i;
        ctx.sourceIndex = i;
        freeze(ctx);
        let data;
        try {
          if (typeof provider.load === "function") data = await provider.load(ctx);
          else data = provider.loadSync(ctx);
        } catch (e) {
          if (provider.optional && !(isConfigError(e))) data = createObj(null);
          else if (isConfigError(e)) throw sanitizeConfigError(e, null);
          else throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' failed`, provider.name);
        }
        if (data === undefined || data === null) data = createObj(null);
        pushOwn(descriptors, providerDescriptor(provider, data));
      } else {
        pushOwn(descriptors, applyMaxBytes(toDescriptor(s, i), opts.maxBytes));
      }
    }
    const snap = await callNativeAsync(descriptors, opts.secretPaths);
    return finishSchemaAsync(snap, opts.schema);
  }

  function buildConfigSync(options) {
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
          throw cfgError("VAEL_CONFIG_ASYNC_PROVIDER", `custom provider '${provider.name}' is async; use buildConfig() or implement loadSync()`, provider.name);
        }
        const ctx = createObj(null);
        ctx.name = provider.name;
        ctx.index = i;
        ctx.sourceIndex = i;
        freeze(ctx);
        let data;
        try {
          data = provider.loadSync(ctx);
        } catch (e) {
          if (isConfigError(e)) throw sanitizeConfigError(e, null);
          if (provider.optional) data = createObj(null);
          else throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' failed`, provider.name);
        }
        if (data !== null && typeof data === "object" && typeof data.then === "function") {
          throw cfgError("VAEL_CONFIG_PROVIDER_ERROR", `custom provider '${provider.name}' loadSync returned a promise`, provider.name);
        }
        if (data === undefined || data === null) data = createObj(null);
        pushOwn(descriptors, providerDescriptor(provider, data));
      } else {
        pushOwn(descriptors, applyMaxBytes(toDescriptor(s, i), opts.maxBytes));
      }
    }
    const snap = callNative(descriptors, opts.secretPaths);
    return finishSchema(snap, opts.schema);
  }

  // --- ConfigBuilder -------------------------------------------------------
  const builderState = new WeakMapCtor();
  class ConfigBuilder {
    constructor() {
      const state = createObj(null);
      state.sources = [];
      state.secretPaths = [];
      state.schema = undefined;
      state.maxBytes = undefined;
      wmSet(builderState, this, state);
      freeze(this);
    }
    _st() {
      const st = wmGet(builderState, this);
      if (!st) throw invalid("ConfigBuilder branding check failed");
      return st;
    }
    add(source) { pushOwn(this._st().sources, source); return this; }
    // Explicit argument dispatch: spread forwarding would consult live
    // Array.prototype[Symbol.iterator] on the rest array.
    addMap(a, b) {
      if (arguments.length === 0) return this.add(map());
      if (arguments.length === 1) return this.add(map(a));
      if (arguments.length === 2) return this.add(map(a, b));
      return this.add(map(a, b, arguments[2]));
    }
    addEnv(a, b) {
      if (arguments.length === 0) return this.add(env());
      if (arguments.length === 1) return this.add(env(a));
      if (arguments.length === 2) return this.add(env(a, b));
      return this.add(env(a, b, arguments[2]));
    }
    addDotenv(a, b, c) {
      if (arguments.length === 0) return this.add(dotenvFile());
      if (arguments.length === 1) return this.add(dotenvFile(a));
      if (arguments.length === 2) return this.add(dotenvFile(a, b));
      if (arguments.length === 3) return this.add(dotenvFile(a, b, c));
      return this.add(dotenvFile(a, b, c, arguments[3]));
    }
    addJson(a, b, c) {
      if (arguments.length === 0) return this.add(jsonFile());
      if (arguments.length === 1) return this.add(jsonFile(a));
      if (arguments.length === 2) return this.add(jsonFile(a, b));
      if (arguments.length === 3) return this.add(jsonFile(a, b, c));
      return this.add(jsonFile(a, b, c, arguments[3]));
    }
    addJsonc(a, b, c) {
      if (arguments.length === 0) return this.add(jsoncFile());
      if (arguments.length === 1) return this.add(jsoncFile(a));
      if (arguments.length === 2) return this.add(jsoncFile(a, b));
      if (arguments.length === 3) return this.add(jsoncFile(a, b, c));
      return this.add(jsoncFile(a, b, c, arguments[3]));
    }
    addToml(a, b, c) {
      if (arguments.length === 0) return this.add(tomlFile());
      if (arguments.length === 1) return this.add(tomlFile(a));
      if (arguments.length === 2) return this.add(tomlFile(a, b));
      if (arguments.length === 3) return this.add(tomlFile(a, b, c));
      return this.add(tomlFile(a, b, c, arguments[3]));
    }
    addYaml(a, b, c) {
      if (arguments.length === 0) return this.add(yamlFile());
      if (arguments.length === 1) return this.add(yamlFile(a));
      if (arguments.length === 2) return this.add(yamlFile(a, b));
      if (arguments.length === 3) return this.add(yamlFile(a, b, c));
      return this.add(yamlFile(a, b, c, arguments[3]));
    }
    addProvider(spec) { return this.add(defineProvider(spec)); }
    secretPaths(paths) {
      const v = secretPathsOpt(paths, "secretPaths");
      if (v === undefined) throw invalid("secretPaths must be an array of non-empty strings");
      this._st().secretPaths = v;
      return this;
    }
    schema(s) { this._st().schema = s; return this; }
    maxBytes(n) {
      if (typeof n !== "number" || !numberIsFinite(n) || n <= 0) throw invalid("maxBytes must be a positive number");
      this._st().maxBytes = n;
      return this;
    }
    _options() {
      const st = this._st();
      const options = createObj(null);
      options.sources = arrayCopy(st.sources);
      if (st.secretPaths.length > 0) options.secretPaths = arrayCopy(st.secretPaths);
      if (st.schema !== undefined) options.schema = st.schema;
      if (st.maxBytes !== undefined) options.maxBytes = st.maxBytes;
      return options;
    }
    build() { return buildConfig(this._options()); }
    buildSync() { return buildConfigSync(this._options()); }
  }
  function createBuilder() { return new ConfigBuilder(); }

  // Class hardening: exported classes and prototypes are immutable.
  freeze(ConfigError); freeze(ConfigError.prototype);
  freeze(SecretValue); freeze(SecretValue.prototype);
  freeze(ConfigSnapshot); freeze(ConfigSnapshot.prototype);
  freeze(ConfigBuilder); freeze(ConfigBuilder.prototype);

  const moduleObj = createObj(null);
  moduleObj.ConfigError = ConfigError;
  moduleObj.SecretValue = SecretValue;
  moduleObj.ConfigSnapshot = ConfigSnapshot;
  moduleObj.ConfigBuilder = ConfigBuilder;
  moduleObj.createBuilder = createBuilder;
  moduleObj.buildConfig = buildConfig;
  moduleObj.buildConfigSync = buildConfigSync;
  moduleObj.map = map;
  moduleObj.env = env;
  moduleObj.dotenvFile = dotenvFile;
  moduleObj.jsonFile = jsonFile;
  moduleObj.jsoncFile = jsoncFile;
  moduleObj.tomlFile = tomlFile;
  moduleObj.yamlFile = yamlFile;
  moduleObj.defineProvider = defineProvider;
  return freeze(moduleObj);
}
