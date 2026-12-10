/**
 * Global runtime declarations for the `vjs` (`vaeljs`, V8) profile.
 *
 * Available in the `vjs` runtime. Declares only `Vael` and `console`; browser
 * and legacy host globals are absent.
 *
 * @example
 * ```ts
 * console.log("Engine:", Vael.engine);
 * console.log("Modules:", Vael.getBuiltInModulesList());
 * const os = Vael.getBuiltInModule("vael:os");
 * console.log(os.platform, os.arch);
 * ```
 *
 * @since 0.0.0-alpha.0
 */

/**
 * Standard console output methods installed on `globalThis.console` in the
 * `vjs` (`vaeljs`, V8) runtime.
 *
 * `log`, `debug`, and `info` write to stdout; `warn` and `error` write to
 * stderr. Strings print unchanged, typed arrays print their type and up to
 * ten elements, and objects are formatted as indented JSON when serializable.
 *
 * @since 0.0.0-alpha.0
 */
interface VaelConsole {
  /**
   * Write formatted arguments separated by spaces to stdout, followed by a newline.
   *
   * @param args Values to format and write to stdout.
   * @example
   * ```ts
   * console.log("hello", { ok: true });
   * ```
   * @since 0.0.0-alpha.0
   */
  log(...args: unknown[]): void;

  /**
   * Write formatted debug arguments separated by spaces to stdout, followed by a newline.
   *
   * @param args Values to format and write to stdout.
   * @example
   * ```ts
   * console.debug("cache hit:", "user:1");
   * ```
   * @since 0.0.0-alpha.0
   */
  debug(...args: unknown[]): void;

  /**
   * Write formatted informational arguments separated by spaces to stdout, followed by a newline.
   *
   * @param args Values to format and write to stdout.
   * @example
   * ```ts
   * console.info("server listening on", 8080);
   * ```
   * @since 0.0.0-alpha.0
   */
  info(...args: unknown[]): void;

  /**
   * Write formatted warning arguments separated by spaces to stderr, followed by a newline.
   *
   * @param args Values to format and write to stderr.
   * @example
   * ```ts
   * console.warn("slow query:", 420);
   * ```
   * @since 0.0.0-alpha.0
   */
  warn(...args: unknown[]): void;

  /**
   * Write formatted error arguments separated by spaces to stderr, followed by a newline.
   *
   * @param args Values to format and write to stderr.
   * @example
   * ```ts
   * console.error("operation failed:", new Error("timeout"));
   * ```
   * @since 0.0.0-alpha.0
   */
  error(...args: unknown[]): void;
}

/**
 * Mapping from canonical `vael:*` built-in module specifiers available in the
 * `vjs` (`vaeljs`, V8) profile to the object returned by `Vael.getBuiltInModule`.
 *
 * @since 0.0.0-alpha.0
 */
interface VaelBuiltInModuleMap {
  /** Built-in `vael:age` module object. @since 0.0.0-alpha.0 */
  "vael:age": typeof import("vael:age");
  /** Opt-in built-in `vael:amqp` module object (requires Cargo feature `vael-amqp`). @since 0.0.0-alpha.2 */
  "vael:amqp": typeof import("vael:amqp");
  /** Built-in `vael:ansi` module object. @since 0.0.0-alpha.2 */
  "vael:ansi": typeof import("vael:ansi");
  /** Built-in `vael:archive` module object. @since 0.0.0-alpha.2 */
  "vael:archive": typeof import("vael:archive");
  /** Built-in `vael:assert` callable assertion object. @since 0.0.0-alpha.0 */
  "vael:assert": typeof import("vael:assert")["default"];
  /** Built-in `vael:chars` module object. @since 0.0.0-alpha.0 */
  "vael:chars": typeof import("vael:chars");
  /** Built-in `vael:concurrency` module object. @since 0.0.0-alpha.5 */
  "vael:concurrency": typeof import("vael:concurrency");
  /** Built-in `vael:console` live console object. @since 0.0.0-alpha.0 */
  "vael:console": typeof import("vael:console")["default"];
  /** Built-in `vael:cron` module object. @since 0.0.0-alpha.0 */
  "vael:cron": typeof import("vael:cron");
  /** Built-in `vael:crypto` module object. @since 0.0.0-alpha.0 */
  "vael:crypto": typeof import("vael:crypto");
  /** Built-in `vael:darwin/keychain` module object. @since 0.0.0-alpha.8 */
  "vael:darwin/keychain": typeof import("vael:darwin/keychain");
  /** Built-in `vael:darwin/launchd` module object. @since 0.0.0-alpha.8 */
  "vael:darwin/launchd": typeof import("vael:darwin/launchd");
  /** Built-in `vael:darwin/plist` module object. @since 0.0.0-alpha.8 */
  "vael:darwin/plist": typeof import("vael:darwin/plist");
  /** Built-in `vael:db` module object. @since 0.0.0-alpha.0 */
  "vael:db": typeof import("vael:db");
  /** Built-in `vael:db/migrate` module object. @since 0.0.0-alpha.2 */
  "vael:db/migrate": typeof import("vael:db/migrate");
  /** Built-in `vael:dotenv` module object. @since 0.0.0-alpha.8 */
  "vael:dotenv": typeof import("vael:dotenv");
  /** Built-in `vael:env` module object. @since 0.0.0-alpha.8 */
  "vael:env": typeof import("vael:env");
  /** Built-in `vael:error` module object. @since 0.0.0-alpha.5 */
  "vael:error": typeof import("vael:error");
  /** Built-in `vael:exec` module object. @since 0.0.0-alpha.2 */
  "vael:exec": typeof import("vael:exec");
  /** Built-in `vael:fetch` module object. @since 0.0.0-alpha.2 */
  "vael:fetch": typeof import("vael:fetch");
  /** Built-in `vael:fmt` module object. @since 0.0.0-alpha.2 */
  "vael:fmt": typeof import("vael:fmt");
  /** Built-in `vael:fmt/bytes` module object. @since 0.0.0-alpha.2 */
  "vael:fmt/bytes": typeof import("vael:fmt/bytes");
  /** Built-in `vael:fmt/duration` module object. @since 0.0.0-alpha.2 */
  "vael:fmt/duration": typeof import("vael:fmt/duration");
  /** Built-in `vael:fmt/inspect` module object. @since 0.0.0-alpha.2 */
  "vael:fmt/inspect": typeof import("vael:fmt/inspect");
  /** Built-in `vael:fmt/printf` module object. @since 0.0.0-alpha.2 */
  "vael:fmt/printf": typeof import("vael:fmt/printf");
  /** Built-in `vael:fmt/strip-ansi-code` module object. @since 0.0.0-alpha.2 */
  "vael:fmt/strip-ansi-code": typeof import("vael:fmt/strip-ansi-code");
  /** Built-in `vael:freebsd/jails` module object. @since 0.0.0-alpha.8 */
  "vael:freebsd/jails": typeof import("vael:freebsd/jails");
  /** Built-in `vael:freebsd/rc` module object. @since 0.0.0-alpha.8 */
  "vael:freebsd/rc": typeof import("vael:freebsd/rc");
  /** Built-in `vael:fs` module object. @since 0.0.0-alpha.0 */
  "vael:fs": typeof import("vael:fs");
  /** Built-in `vael:fs/acl` module object. @since 0.0.0-alpha.2 */
  "vael:fs/acl": typeof import("vael:fs/acl");
  /** Built-in `vael:html` module object. @since 0.0.0-alpha.8 */
  "vael:html": typeof import("vael:html");
  /** Built-in `vael:http` module object. @since 0.0.0-alpha.0 */
  "vael:http": typeof import("vael:http");
  /** Built-in `vael:keepass` module object. @since 0.0.0-alpha.10 */
  "vael:keepass": typeof import("vael:keepass");
  /** Built-in `vael:linux/keyring` module object. @since 0.0.0-alpha.8 */
  "vael:linux/keyring": typeof import("vael:linux/keyring");
  /** Built-in `vael:linux/libsecret` module object. @since 0.0.0-alpha.8 */
  "vael:linux/libsecret": typeof import("vael:linux/libsecret");
  /** Built-in `vael:linux/mounts` module object. @since 0.0.0-alpha.8 */
  "vael:linux/mounts": typeof import("vael:linux/mounts");
  /** Built-in `vael:linux/systemd` module object. @since 0.0.0-alpha.8 */
  "vael:linux/systemd": typeof import("vael:linux/systemd");
  /** Opt-in built-in `vael:nats` module object (requires Cargo feature `vael-nats`). @since 0.0.0-alpha.2 */
  "vael:nats": typeof import("vael:nats");
  /** Built-in `vael:os` module object. @since 0.0.0-alpha.0 */
  "vael:os": typeof import("vael:os");
  /** Built-in `vael:os/dirs` module object. @since 0.0.0-alpha.2 */
  "vael:os/dirs": typeof import("vael:os/dirs");
  /** Built-in `vael:os/keyring` module object. @since 0.0.0-alpha.8 */
  "vael:os/keyring": typeof import("vael:os/keyring");
  /** Built-in `vael:os/proc` module object. @since 0.0.0-alpha.8 */
  "vael:os/proc": typeof import("vael:os/proc");
  /** Built-in `vael:os/release` module object. @since 0.0.0-alpha.8 */
  "vael:os/release": typeof import("vael:os/release");
  /** Built-in `vael:os/service` module object. @since 0.0.0-alpha.8 */
  "vael:os/service": typeof import("vael:os/service");
  /** Built-in `vael:os/signals` module object. @since 0.0.0-alpha.8 */
  "vael:os/signals": typeof import("vael:os/signals");
  /** Built-in `vael:os/sysinfo` module object. @since 0.0.0-alpha.8 */
  "vael:os/sysinfo": typeof import("vael:os/sysinfo");
  /** Built-in `vael:os/user` module object. @since 0.0.0-alpha.8 */
  "vael:os/user": typeof import("vael:os/user");
  /** Built-in `vael:path` module object. @since 0.0.0-alpha.0 */
  "vael:path": typeof import("vael:path");
  /** Opt-in built-in `vael:redis` module object (requires Cargo feature `vael-redis`). @since 0.0.0-alpha.2 */
  "vael:redis": typeof import("vael:redis");
  /** Built-in `vael:resilience` module object. @since 0.0.0-alpha.5 */
  "vael:resilience": typeof import("vael:resilience");
  /** Built-in `vael:resilience/http` module object. @since 0.0.0-alpha.5 */
  "vael:resilience/http": typeof import("vael:resilience/http");
  /** Built-in `vael:results` module object. @since 0.0.0-alpha.5 */
  "vael:results": typeof import("vael:results");
  /** Built-in `vael:slices` module object. @since 0.0.0-alpha.0 */
  "vael:slices": typeof import("vael:slices");
  /** Built-in `vael:ssh` module object. @since 0.0.0-alpha.0 */
  "vael:ssh": typeof import("vael:ssh");
  /** Built-in `vael:stdio` module object. @since 0.0.0-alpha.0 */
  "vael:stdio": typeof import("vael:stdio");
  /** Built-in `vael:strings` module object. @since 0.0.0-alpha.0 */
  "vael:strings": typeof import("vael:strings");
  /** Built-in `vael:template` module object. @since 0.0.0-alpha.0 */
  "vael:template": Omit<typeof import("vael:template"), "default">;
  /** Built-in `vael:test` module object. @since 0.0.0-alpha.0 */
  "vael:test": Omit<typeof import("vael:test"), "default">;
  /** Built-in `vael:unix/rlimit` module object. @since 0.0.0-alpha.8 */
  "vael:unix/rlimit": typeof import("vael:unix/rlimit");
  /** Built-in `vael:unix/signals` module object. @since 0.0.0-alpha.8 */
  "vael:unix/signals": typeof import("vael:unix/signals");
  /** Built-in `vael:unix/user` module object. @since 0.0.0-alpha.8 */
  "vael:unix/user": typeof import("vael:unix/user");
  /** Built-in `vael:uuid` module object. @since 0.0.0-alpha.0 */
  "vael:uuid": typeof import("vael:uuid");
  /** Built-in `vael:uuid/v4` module object. @since 0.0.0-alpha.0 */
  "vael:uuid/v4": typeof import("vael:uuid/v4");
  /** Built-in `vael:uuid/v7` module object. @since 0.0.0-alpha.0 */
  "vael:uuid/v7": typeof import("vael:uuid/v7");
  /** Built-in `vael:win32/accounts` module object. @since 0.0.0-alpha.8 */
  "vael:win32/accounts": typeof import("vael:win32/accounts");
  /** Built-in `vael:win32/cred` module object. @since 0.0.0-alpha.8 */
  "vael:win32/cred": typeof import("vael:win32/cred");
  /** Built-in `vael:win32/env` module object. @since 0.0.0-alpha.8 */
  "vael:win32/env": typeof import("vael:win32/env");
  /** Built-in `vael:win32/pe` module object. @since 0.0.0-alpha.8 */
  "vael:win32/pe": typeof import("vael:win32/pe");
  /** Built-in `vael:win32/registry` module object. @since 0.0.0-alpha.8 */
  "vael:win32/registry": typeof import("vael:win32/registry");
  /** Built-in `vael:win32/scheduler` module object. @since 0.0.0-alpha.8 */
  "vael:win32/scheduler": typeof import("vael:win32/scheduler");
  /** Built-in `vael:win32/service` module object. @since 0.0.0-alpha.8 */
  "vael:win32/service": typeof import("vael:win32/service");
  /** Built-in `vael:win32/shortcut` module object. @since 0.0.0-alpha.8 */
  "vael:win32/shortcut": typeof import("vael:win32/shortcut");
}

/**
 * Frozen introspection global installed on `globalThis.Vael` in the `vjs`
 * (`vaeljs`, V8) runtime.
 *
 * @since 0.0.0-alpha.0
 */
interface VaelGlobal {
  /**
   * Active runtime engine identifier (`"vael"` for V8).
   *
   * @since 0.0.0-alpha.0
   */
  readonly engine: "vael";

  /**
   * Return the cached built-in module object for a canonical `vael:*` specifier,
   * or `undefined` when the specifier is not registered.
   *
   * @param specifier Canonical `vael:*` built-in module specifier.
   * @returns The cached built-in module object for `specifier`.
   * @throws {TypeError} when `specifier` is not a string.
   * @example
   * ```ts
   * const os = Vael.getBuiltInModule("vael:os");
   * console.log(os.platform);
   * ```
   * @example
   * ```ts
   * const maybeMod = Vael.getBuiltInModule("vael:unknown");
   * console.log(maybeMod === undefined); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  getBuiltInModule<K extends keyof VaelBuiltInModuleMap>(specifier: K): VaelBuiltInModuleMap[K];

  /**
   * Return the cached built-in module object for a canonical `vael:*` specifier,
   * or `undefined` when the specifier is not registered.
   *
   * @param specifier Module specifier string to look up.
   * @returns The cached built-in module object, or `undefined` if unknown.
   * @throws {TypeError} when `specifier` is not a string.
   * @since 0.0.0-alpha.0
   */
  getBuiltInModule(specifier: string): unknown;

  /**
   * Return the frozen array of canonical `vael:*` specifiers enabled in this
   * runtime, in registration order.
   *
   * @returns Frozen array of registered `vael:*` module specifiers.
   * @example
   * ```ts
   * const modules = Vael.getBuiltInModulesList();
   * console.log(modules.includes("vael:fs"));
   * ```
   * @since 0.0.0-alpha.0
   */
  getBuiltInModulesList(): readonly string[];
}

/**
 * Global console output object installed by `vjs` (`vaeljs`, V8).
 *
 * @since 0.0.0-alpha.0
 */
declare const console: VaelConsole;

/**
 * Frozen VaelJS runtime introspection object (`engine: "vael"`).
 *
 * @since 0.0.0-alpha.0
 */
declare const Vael: VaelGlobal;

/**
 * Structured clone, installed only when node globals are enabled
 * (`--node-globals` / `RuntimeOptions::with_node_globals`).
 *
 * Clones plain objects, arrays, `Map`, `Set`, `Date`, `RegExp`, `Error`,
 * `ArrayBuffer`, typed arrays, `DataView`, and `Blob`. Functions, symbols,
 * `WeakMap`, `WeakSet`, and `SharedArrayBuffer` throw `DataCloneError`.
 * `options.transfer` accepts `ArrayBuffer`s and detaches them only after the
 * clone succeeds. Graphs wider than 65,536 objects or larger than 64 MiB throw.
 *
 * @example
 * ```ts
 * const cloned = structuredClone({ n: 1, when: new Date(0) });
 * console.log(cloned.n);
 * ```
 */
declare function structuredClone(value: unknown, options?: { transfer?: ArrayBuffer[] }): unknown;
