function createVaelConfigKeepass(host) {
  "use strict";
  const freeze = host.objectFreeze ?? Object.freeze;
  const defineProperty = host.objectDefineProperty ?? Object.defineProperty;
  const WeakMapCtor = host.WeakMap ?? WeakMap;
  const wmGetFn = WeakMapCtor.prototype.get;
  const wmSetFn = WeakMapCtor.prototype.set;
  const wmHasFn = WeakMapCtor.prototype.has;
  const wmDeleteFn = WeakMapCtor.prototype.delete;
  const wmGet = host.weakMapGet ?? ((m, k) => wmGetFn.call(m, k));
  const wmSet = host.weakMapSet ?? ((m, k, v) => wmSetFn.call(m, k, v));
  const wmHas = host.weakMapHas ?? ((m, k) => wmHasFn.call(m, k));
  const wmDelete = host.weakMapDelete ?? ((m, k) => wmDeleteFn.call(m, k));
  void wmHas; void wmDelete;
  const getProtoOf = Object.getPrototypeOf;

  function invalid(message) {
    const e = new Error(message);
    e.name = "ConfigError";
    e.code = "VAEL_CONFIG_INVALID_OPTION";
    return e;
  }
  function isProxyValue(v) {
    try { return typeof host.isProxy === "function" ? !!host.isProxy(v) : false; } catch { return true; }
  }
  function isPlain(v) {
    if (v === null || typeof v !== "object" || Array.isArray(v)) return false;
    if (isProxyValue(v)) return false;
    const p = getProtoOf(v);
    return p === Object.prototype || p === null;
  }
  const getOwnDesc = globalThis.Object?.getOwnPropertyDescriptor ?? Object.getOwnPropertyDescriptor;
  function ownDataProps(v) {
    const out = Object.create(null);
    for (const k of Object.keys(v)) {
      const d = getOwnDesc ? getOwnDesc(v, k) : null;
      if (d && !("value" in d)) throw invalid("accessor properties are not allowed in keepassSource options");
      out[k] = d ? d.value : v[k];
    }
    return out;
  }
  function strArray(v, what) {
    if (!Array.isArray(v) || isProxyValue(v) || v.some((s) => typeof s !== "string" || s.length === 0)) {
      throw invalid(`${what} must be an array of non-empty strings`);
    }
    return [...v];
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
        out.push(freeze([...entry]));
      } else {
        throw invalid(`${what} entries must be strings or segment arrays`);
      }
    }
    return freeze(out);
  }

  /**
   * Builds a `vael:config/keepass` source descriptor for `loadConfig`.
   * Every resolved KeePass entry is automatically marked secret.
   * Credentials are stored opaquely (WeakMap) and never appear on the
   * returned object.
   */
  function keepassSource(options) {
    if (!isPlain(options)) throw invalid("keepassSource requires an options object");
    const o = ownDataProps(options);
    const allowed = ["name", "path", "password", "keyFile", "keyFilePath", "credentials", "optional", "rootGroup", "groupPrefix", "includePaths", "includeFields", "allowFields", "includeRecycleBin", "mappings", "secretPaths", "secret", "maxBytes"];
    for (const k of Object.keys(o)) if (!allowed.includes(k)) throw invalid(`keepassSource: unknown option '${k}'`);
    if (typeof o.path !== "string" || o.path.length === 0) throw invalid("keepassSource requires a string path");
    if (o.name !== undefined && (typeof o.name !== "string" || o.name.length === 0)) throw invalid("keepassSource name must be a non-empty string");
    let password = o.password;
    let keyFilePath = o.keyFilePath;
    let keyFile = o.keyFile;
    if (o.credentials !== undefined) {
      if (!isPlain(o.credentials)) throw invalid("keepassSource credentials must be a plain object");
      const c = ownDataProps(o.credentials);
      password = password ?? c.password;
      keyFilePath = keyFilePath ?? c.keyFilePath;
      keyFile = keyFile ?? c.keyFile;
    }
    if (keyFile !== undefined && keyFilePath !== undefined && keyFile !== keyFilePath) {
      throw invalid("keepassSource keyFile and keyFilePath disagree");
    }
    if (password !== undefined && typeof password !== "string") throw invalid("keepassSource password must be a string");
    if (keyFilePath !== undefined && typeof keyFilePath !== "string") throw invalid("keepassSource keyFilePath must be a string");
    if (keyFile !== undefined && typeof keyFile !== "string") throw invalid("keepassSource keyFile must be a string path");
    const secret = boolOpt(o.secret, "keepassSource secret");
    const optional = boolOpt(o.optional, "keepassSource optional");
    const includeFields = boolOpt(o.includeFields, "keepassSource includeFields");
    const includeRecycleBin = boolOpt(o.includeRecycleBin, "keepassSource includeRecycleBin");
    if (o.maxBytes !== undefined && (typeof o.maxBytes !== "number" || !Number.isFinite(o.maxBytes) || o.maxBytes <= 0)) {
      throw invalid("keepassSource maxBytes must be a positive number");
    }
    let mappings;
    if (o.mappings !== undefined) {
      if (!Array.isArray(o.mappings) || isProxyValue(o.mappings)) throw invalid("keepassSource mappings must be an array");
      mappings = o.mappings.map((m) => {
        if (!isPlain(m)) throw invalid("keepassSource mappings entries must be plain objects");
        const mp = ownDataProps(m);
        if (typeof mp.entryUuid !== "string" || typeof mp.field !== "string" || typeof mp.path !== "string") throw invalid("keepass mapping requires entryUuid, field, and path strings");
        return freeze({ entryUuid: mp.entryUuid, field: mp.field, path: mp.path });
      });
    }
    const rootGroup = o.rootGroup ?? o.groupPrefix;
    if (rootGroup !== undefined && typeof rootGroup !== "string") throw invalid("keepassSource rootGroup must be a string");
    const descriptor = freeze({
      kind: "keepass",
      name: o.name ?? "keepass",
      path: o.path,
      ...(optional !== undefined ? { optional } : {}),
      ...(rootGroup !== undefined ? { rootGroup } : {}),
      ...(o.includePaths !== undefined ? { includePaths: freeze(strArray(o.includePaths, "includePaths")) } : {}),
      ...(includeFields !== undefined ? { includeFields } : {}),
      ...(o.allowFields !== undefined ? { allowFields: freeze(strArray(o.allowFields, "allowFields")) } : {}),
      ...(includeRecycleBin !== undefined ? { includeRecycleBin } : {}),
      ...(mappings !== undefined ? { mappings: freeze(mappings) } : {}),
      ...(o.secretPaths !== undefined ? { secretPaths: secretPathsOpt(o.secretPaths, "secretPaths") } : {}),
      ...(o.maxBytes !== undefined ? { maxBytes: o.maxBytes } : {}),
      // KeePass entries are always secret, regardless of the flag value.
      secret: true,
    });
    void secret;
    if (password !== undefined || keyFile !== undefined || keyFilePath !== undefined) {
      wmSet(credsMap(), descriptor, Object.freeze({
        ...(password !== undefined ? { password } : {}),
        ...(keyFile !== undefined ? { keyFile } : {}),
        ...(keyFilePath !== undefined ? { keyFilePath } : {}),
      }));
    }
    return descriptor;
  }
  return freeze({ keepassSource });
}
