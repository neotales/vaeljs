function createVaelConfigKeepass(host) {
  "use strict";
  const freeze = host.objectFreeze ?? Object.freeze;
  function invalid(message) {
    const e = new Error(message);
    e.name = "ConfigError";
    e.code = "VAEL_CONFIG_INVALID_OPTION";
    return e;
  }
  function isPlain(v) {
    if (v === null || typeof v !== "object" || Array.isArray(v)) return false;
    const p = Object.getPrototypeOf(v);
    return p === Object.prototype || p === null;
  }
  function strArray(v, what) {
    if (!Array.isArray(v) || v.some((s) => typeof s !== "string")) throw invalid(`${what} must be an array of strings`);
    return [...v];
  }
  /**
   * Builds a `vael:config/keepass` source descriptor for `loadConfig`.
   * Every resolved KeePass entry is automatically marked secret.
   */
  function keepassSource(options) {
    if (!isPlain(options)) throw invalid("keepassSource requires an options object");
    const allowed = ["name", "path", "password", "keyFile", "keyFilePath", "credentials", "optional", "rootGroup", "groupPrefix", "includePaths", "includeFields", "allowFields", "includeRecycleBin", "mappings", "secretPaths", "secret"];
    for (const k of Object.keys(options)) if (!allowed.includes(k)) throw invalid(`keepassSource: unknown option '${k}'`);
    if (typeof options.path !== "string" || options.path.length === 0) throw invalid("keepassSource requires a string path");
    let password = options.password;
    let keyFilePath = options.keyFilePath;
    if (options.credentials !== undefined) {
      if (!isPlain(options.credentials)) throw invalid("keepassSource credentials must be a plain object");
      password = password ?? options.credentials.password;
      keyFilePath = keyFilePath ?? options.credentials.keyFilePath ?? options.credentials.keyFile;
    }
    if (password !== undefined && typeof password !== "string") throw invalid("keepassSource password must be a string");
    if (keyFilePath !== undefined && typeof keyFilePath !== "string") throw invalid("keepassSource keyFilePath must be a string");
    if (options.keyFile !== undefined && typeof options.keyFile !== "string") throw invalid("keepassSource keyFile must be a string path");
    let mappings;
    if (options.mappings !== undefined) {
      if (!Array.isArray(options.mappings)) throw invalid("keepassSource mappings must be an array");
      mappings = options.mappings.map((m) => {
        if (!isPlain(m)) throw invalid("keepassSource mappings entries must be plain objects");
        if (typeof m.entryUuid !== "string" || typeof m.field !== "string" || typeof m.path !== "string") throw invalid("keepass mapping requires entryUuid, field, and path strings");
        return { entryUuid: m.entryUuid, field: m.field, path: m.path };
      });
    }
    const rootGroup = options.rootGroup ?? options.groupPrefix;
    return freeze({
      kind: "keepass",
      name: options.name ?? "keepass",
      path: options.path,
      ...(password !== undefined ? { password } : {}),
      ...(options.keyFile !== undefined ? { keyFile: options.keyFile } : {}),
      ...(keyFilePath !== undefined ? { keyFilePath } : {}),
      ...(options.optional !== undefined ? { optional: !!options.optional } : {}),
      ...(rootGroup !== undefined ? { rootGroup } : {}),
      ...(options.includePaths !== undefined ? { includePaths: strArray(options.includePaths, "includePaths") } : {}),
      ...(options.includeFields !== undefined ? { includeFields: !!options.includeFields } : {}),
      ...(options.allowFields !== undefined ? { allowFields: strArray(options.allowFields, "allowFields") } : {}),
      ...(options.includeRecycleBin !== undefined ? { includeRecycleBin: !!options.includeRecycleBin } : {}),
      ...(mappings !== undefined ? { mappings } : {}),
      ...(options.secretPaths !== undefined ? { secretPaths: strArray(options.secretPaths, "secretPaths") } : {}),
      secret: options.secret !== false,
    });
  }
  return freeze({ keepassSource });
}
