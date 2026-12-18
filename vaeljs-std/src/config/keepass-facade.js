function createVaelConfigKeepass(host) {
  "use strict";
  const freeze = host.objectFreeze;
  const createObj = host.objectCreate;
  const objectDefineProperty = host.objectDefineProperty;
  const WeakMapCtor = host.WeakMap;
  const objectKeys = host.objectKeys;
  const getOwnDesc = host.objectGetOwnPropertyDescriptor;
  const objectGetPrototypeOf = host.objectGetPrototypeOf;
  const OBJECT_PROTO = host.objectProto;
  const arrayIsArray = host.arrayIsArray;
  const stringCtor = host.String;
  const numberIsFinite = host.numberIsFinite;
  const wmSet = host.weakMapSet;
  const ErrorCtor = typeof host.Error === "function" ? host.Error : null;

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
  // Own-data definition bypassing prototype setters.
  function defineOwnData(obj, key, value) {
    const desc = createObj(null);
    desc.value = value;
    desc.writable = true;
    desc.enumerable = true;
    desc.configurable = true;
    objectDefineProperty(obj, key, desc);
  }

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

  const ConfigErrorCtor = typeof host.ConfigError === "function" ? host.ConfigError : null;
  function invalid(message) {
    if (ConfigErrorCtor) {
      try { return new ConfigErrorCtor("VAEL_CONFIG_INVALID_OPTION", message); } catch { /* fall through */ }
    }
    const e = new ErrorCtor(message);
    defineOwnData(e, "name", "ConfigError");
    defineOwnData(e, "code", "VAEL_CONFIG_INVALID_OPTION");
    return e;
  }
  function isProxyValue(v) {
    try { return typeof host.isProxy === "function" ? !!host.isProxy(v) : false; } catch { return true; }
  }
  function isPlain(v) {
    if (v === null || typeof v !== "object" || arrayIsArray(v)) return false;
    if (isProxyValue(v)) return false;
    const p = objectGetPrototypeOf(v);
    return p === OBJECT_PROTO || p === null;
  }
  function listIncludes(arr, x) {
    for (let i = 0; i < arr.length; i += 1) if (arr[i] === x) return true;
    return false;
  }
  function ownDataProps(v) {
    const out = createObj(null);
    const keys = objectKeys(v);
    for (let i = 0; i < keys.length; i += 1) {
      const k = keys[i];
      const val = ownDescValue(v, k);
      if (val === NO_VALUE) throw invalid("accessor properties are not allowed in keepassFile options");
      out[k] = val;
    }
    return out;
  }
  function ownArrayDataItems(arr, what) {
    if (!arrayIsArray(arr) || isProxyValue(arr)) throw invalid(`${what} must be an array`);
    const out = [];
    for (let i = 0; i < arr.length; i += 1) {
      const val = ownDescValue(arr, stringCtor(i));
      if (val === NO_VALUE) throw invalid("accessor properties are not allowed in config options");
      pushOwn(out, val);
    }
    return out;
  }
  function strArray(v, what) {
    const items = ownArrayDataItems(v, what);
    for (let i = 0; i < items.length; i += 1) {
      if (typeof items[i] !== "string" || items[i].length === 0) {
        throw invalid(`${what} must be an array of non-empty strings`);
      }
    }
    return items;
  }
  function boolOpt(v, what) {
    if (v !== undefined && typeof v !== "boolean") throw invalid(`${what} must be a boolean`);
    return v;
  }

  // Credentials are kept in a WeakMap keyed by the returned descriptor —
  // never as enumerable properties — so JSON.stringify(src) and
  // console.log(src) cannot expose the master password or key path. The
  // map is shared privately through the internal bootstrap bridge
  // (host.keepassCreds) with the vael:config facade, never via a public
  // realm-global registry. Without a bridge this facade keeps a
  // closure-local map.
  const keepassCredsBridge = host.keepassCreds ?? null;
  let localCredsMap = null;
  function credsMap() {
    if (keepassCredsBridge) return keepassCredsBridge;
    if (!localCredsMap) localCredsMap = new WeakMapCtor();
    return localCredsMap;
  }
  function secretPathsOpt(v, what) {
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
        pushOwn(out, freeze(segs));
      } else {
        throw invalid(`${what} entries must be strings or segment arrays`);
      }
    }
    return freeze(out);
  }

  /**
   * Builds a `vael:config/keepass` source descriptor for `buildConfig`.
   * Every resolved KeePass entry is automatically marked secret.
   * Credentials are stored opaquely (WeakMap) and never appear on the
   * returned object.
   */
  function keepassFile(options) {
    if (!isPlain(options)) throw invalid("keepassFile requires an options object");
    const o = ownDataProps(options);
    const allowed = ["name", "path", "password", "keyFile", "keyFilePath", "credentials", "optional", "rootGroup", "groupPrefix", "includePaths", "includeFields", "allowFields", "includeRecycleBin", "mappings", "secretPaths", "secret", "maxBytes"];
    const oKeys = objectKeys(o);
    for (let i = 0; i < oKeys.length; i += 1) if (!listIncludes(allowed, oKeys[i])) throw invalid(`keepassFile: unknown option '${oKeys[i]}'`);
    if (typeof o.path !== "string" || o.path.length === 0) throw invalid("keepassFile requires a string path");
    if (o.name !== undefined && (typeof o.name !== "string" || o.name.length === 0)) throw invalid("keepassFile name must be a non-empty string");
    let password = o.password;
    let keyFilePath = o.keyFilePath;
    let keyFile = o.keyFile;
    if (o.credentials !== undefined) {
      if (!isPlain(o.credentials)) throw invalid("keepassFile credentials must be a plain object");
      const c = ownDataProps(o.credentials);
      password = password ?? c.password;
      keyFilePath = keyFilePath ?? c.keyFilePath;
      keyFile = keyFile ?? c.keyFile;
    }
    if (keyFile !== undefined && keyFilePath !== undefined && keyFile !== keyFilePath) {
      throw invalid("keepassFile keyFile and keyFilePath disagree");
    }
    if (password !== undefined && typeof password !== "string") throw invalid("keepassFile password must be a string");
    if (keyFilePath !== undefined && typeof keyFilePath !== "string") throw invalid("keepassFile keyFilePath must be a string");
    if (keyFile !== undefined && typeof keyFile !== "string") throw invalid("keepassFile keyFile must be a string path");
    boolOpt(o.secret, "keepassFile secret");
    const optional = boolOpt(o.optional, "keepassFile optional");
    const includeFields = boolOpt(o.includeFields, "keepassFile includeFields");
    const includeRecycleBin = boolOpt(o.includeRecycleBin, "keepassFile includeRecycleBin");
    if (o.maxBytes !== undefined && (typeof o.maxBytes !== "number" || !numberIsFinite(o.maxBytes) || o.maxBytes <= 0)) {
      throw invalid("keepassFile maxBytes must be a positive number");
    }
    let mappings;
    if (o.mappings !== undefined) {
      const items = ownArrayDataItems(o.mappings, "keepassFile mappings");
      mappings = [];
      for (let i = 0; i < items.length; i += 1) {
        const m = items[i];
        if (!isPlain(m)) throw invalid("keepassFile mappings entries must be plain objects");
        const mp = ownDataProps(m);
        if (typeof mp.entryUuid !== "string" || typeof mp.field !== "string" || typeof mp.path !== "string") throw invalid("keepass mapping requires entryUuid, field, and path strings");
        const rec = createObj(null);
        rec.entryUuid = mp.entryUuid;
        rec.field = mp.field;
        rec.path = mp.path;
        pushOwn(mappings, freeze(rec));
      }
    }
    const rootGroup = o.rootGroup ?? o.groupPrefix;
    if (rootGroup !== undefined && typeof rootGroup !== "string") throw invalid("keepassFile rootGroup must be a string");
    const descriptor = createObj(null);
    descriptor.kind = "keepass";
    descriptor.name = o.name ?? "keepass";
    descriptor.path = o.path;
    if (optional !== undefined) descriptor.optional = optional;
    if (rootGroup !== undefined) descriptor.rootGroup = rootGroup;
    if (o.includePaths !== undefined) descriptor.includePaths = freeze(strArray(o.includePaths, "includePaths"));
    if (includeFields !== undefined) descriptor.includeFields = includeFields;
    if (o.allowFields !== undefined) descriptor.allowFields = freeze(strArray(o.allowFields, "allowFields"));
    if (includeRecycleBin !== undefined) descriptor.includeRecycleBin = includeRecycleBin;
    if (mappings !== undefined) descriptor.mappings = freeze(mappings);
    if (o.secretPaths !== undefined) descriptor.secretPaths = secretPathsOpt(o.secretPaths, "secretPaths");
    if (o.maxBytes !== undefined) descriptor.maxBytes = o.maxBytes;
    // KeePass entries are always secret, regardless of the flag value.
    descriptor.secret = true;
    const tsDesc = createObj(null);
    tsDesc.value = function () { return "[object Object]"; };
    tsDesc.writable = false;
    tsDesc.enumerable = false;
    tsDesc.configurable = false;
    objectDefineProperty(descriptor, "toString", tsDesc);
    freeze(descriptor);
    if (password !== undefined || keyFile !== undefined || keyFilePath !== undefined) {
      const creds = createObj(null);
      if (password !== undefined) creds.password = password;
      if (keyFile !== undefined) creds.keyFile = keyFile;
      if (keyFilePath !== undefined) creds.keyFilePath = keyFilePath;
      freeze(creds);
      wmSet(credsMap(), descriptor, creds);
    }
    return descriptor;
  }
  const moduleObj = createObj(null);
  moduleObj.keepassFile = keepassFile;
  return freeze(moduleObj);
}
