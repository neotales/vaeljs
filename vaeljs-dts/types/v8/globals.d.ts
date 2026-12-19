/**
 * Global runtime declarations for the `vjs` (`vaeljs`, V8) profile.
 *
 * Declares `Vael`, `console`, and default Web globals. Text encoding,
 * WHATWG `URL`/`URLSearchParams`, and the native WebCrypto subset work with
 * `--no-node-compat`; other WinterCG globals and extended WebCrypto are
 * available only with Node compatibility.
 * Opt-in legacy host globals enabled by `--node-globals` are intentionally
 * absent from this ambient surface.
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
 * `vjs` / `vjs-lite` runtime with exactly five methods.
 *
 * `log`, `debug`, and `info` write to stdout; `warn` and `error` write to
 * stderr. Formatting is bounded, accessor-safe, and does not interpret
 * format specifiers; strings print unchanged (including raw terminal escape
 * sequences). Writes are synchronous and ignore closed pipes.
 *
 * @example
 * ```ts
 * console.log("hello", { ok: true });
 * console.debug("debug");
 * console.info("info");
 * console.warn("warn");
 * console.error("error");
 * ```
 *
 * @since 0.0.0-alpha.0
 */
interface VaelConsole extends import("vael:console").VaelConsole {}

/**
 * Mapping from canonical `vael:*` and `node:*` built-in module specifiers available in the
 * `vjs` (`vaeljs`, V8) profile to the object returned by `Vael.getBuiltInModule`.
 *
 * @since 0.0.0-alpha.0
 */
interface VaelBuiltInModuleMap {
  "node:assert": typeof import("node:assert").default | undefined;
  "node:assert/strict": typeof import("node:assert/strict").default | undefined;
  "node:async_hooks": typeof import("node:async_hooks").default | undefined;
  "node:buffer": typeof import("node:buffer").default | undefined;
  "node:child_process": typeof import("node:child_process").default | undefined;
  "node:console": typeof import("node:console").default | undefined;
  "node:constants": typeof import("node:constants").default | undefined;
  "node:crypto": typeof import("node:crypto").default | undefined;
  "node:dgram": typeof import("node:dgram").default | undefined;
  "node:diagnostics_channel": typeof import("node:diagnostics_channel").default | undefined;
  "node:dns": typeof import("node:dns").default | undefined;
  "node:dns/promises": typeof import("node:dns/promises").default | undefined;
  "node:events": typeof import("node:events").default | undefined;
  "node:fs": typeof import("node:fs").default | undefined;
  "node:fs/promises": typeof import("node:fs/promises").default | undefined;
  "node:http": typeof import("node:http").default | undefined;
  "node:http2": typeof import("node:http2").default | undefined;
  "node:https": typeof import("node:https").default | undefined;
  "node:module": typeof import("node:module").default | undefined;
  "node:net": typeof import("node:net").default | undefined;
  "node:os": typeof import("node:os").default | undefined;
  "node:path": typeof import("node:path").default | undefined;
  "node:path/posix": typeof import("node:path/posix").default | undefined;
  "node:path/win32": typeof import("node:path/win32").default | undefined;
  "node:perf_hooks": typeof import("node:perf_hooks").default | undefined;
  "node:process": typeof import("node:process").default | undefined;
  "node:punycode": typeof import("node:punycode").default | undefined;
  "node:querystring": typeof import("node:querystring").default | undefined;
  "node:readline": typeof import("node:readline").default | undefined;
  "node:readline/promises": typeof import("node:readline/promises").default | undefined;
  "node:sqlite": typeof import("node:sqlite").default | undefined;
  "node:sea": typeof import("node:sea").default | undefined;
  "node:quic": typeof import("node:quic").default | undefined;
  "node:ffi": typeof import("node:ffi").default | undefined;
  "node:repl": typeof import("node:repl").default | undefined;
  "node:stream": typeof import("node:stream").default | undefined;
  "node:stream/consumers": typeof import("node:stream/consumers").default | undefined;
  "node:stream/promises": typeof import("node:stream/promises").default | undefined;
  "node:stream/web": typeof import("node:stream/web").default | undefined;
  "node:string_decoder": typeof import("node:string_decoder").default | undefined;
  "node:sys": typeof import("node:sys").default | undefined;
  "node:test": typeof import("node:test").default | undefined;
  "node:test/reporters": typeof import("node:test/reporters").default | undefined;
  "node:timers": typeof import("node:timers").default | undefined;
  "node:timers/promises": typeof import("node:timers/promises").default | undefined;
  "node:tls": typeof import("node:tls").default | undefined;
  "node:tty": typeof import("node:tty").default | undefined;
  "node:url": typeof import("node:url").default | undefined;
  "node:util": typeof import("node:util").default | undefined;
  "node:util/types": typeof import("node:util/types").default | undefined;
  "node:vm": typeof import("node:vm").default | undefined;
  "node:v8": typeof import("node:v8").default | undefined;
  "node:worker_threads": typeof import("node:worker_threads").default | undefined;
  "node:zlib": typeof import("node:zlib").default | undefined;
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
  /** Built-in `vael:config` module object. @since 0.0.0-alpha.19 */
  "vael:config": typeof import("vael:config");
  /** Built-in `vael:config/dotenv` module object. @since 0.0.0-alpha.19 */
  "vael:config/dotenv": typeof import("vael:config/dotenv");
  /** Built-in `vael:config/env` module object. @since 0.0.0-alpha.19 */
  "vael:config/env": typeof import("vael:config/env");
  /** Built-in `vael:config/json` module object. @since 0.0.0-alpha.19 */
  "vael:config/json": typeof import("vael:config/json");
  /** Built-in `vael:config/jsonc` module object. @since 0.0.0-alpha.19 */
  "vael:config/jsonc": typeof import("vael:config/jsonc");
  /** Built-in `vael:config/keepass` module object. @since 0.0.0-alpha.19 */
  "vael:config/keepass": typeof import("vael:config/keepass");
  /** Built-in `vael:config/map` module object. @since 0.0.0-alpha.19 */
  "vael:config/map": typeof import("vael:config/map");
  /** Built-in `vael:config/toml` module object. @since 0.0.0-alpha.19 */
  "vael:config/toml": typeof import("vael:config/toml");
  /** Built-in `vael:config/yaml` module object. @since 0.0.0-alpha.19 */
  "vael:config/yaml": typeof import("vael:config/yaml");
  /** Built-in `vael:dotenv` module object. @since 0.0.0-alpha.8 */
  "vael:dotenv": typeof import("vael:dotenv");
  /** Built-in `vael:error` module object. @since 0.0.0-alpha.5 */
  "vael:error": typeof import("vael:error");
  /** Built-in `vael:exec` module object. @since 0.0.0-alpha.2 */
  "vael:exec": typeof import("vael:exec");
  /** Built-in `vael:exec/script` module object. @since 0.0.0-alpha.24 */
  "vael:exec/script": typeof import("vael:exec/script");
  /** Built-in `vael:exec/sh` module object. @since 0.0.0-alpha.24 */
  "vael:exec/sh": typeof import("vael:exec/sh");
  /** Built-in `vael:exec/bash` module object. @since 0.0.0-alpha.24 */
  "vael:exec/bash": typeof import("vael:exec/bash");
  /** Built-in `vael:exec/pwsh` module object. @since 0.0.0-alpha.24 */
  "vael:exec/pwsh": typeof import("vael:exec/pwsh");
  /** Built-in `vael:exec/powershell` module object. @since 0.0.0-alpha.24 */
  "vael:exec/powershell": typeof import("vael:exec/powershell");
  /** Built-in `vael:exec/cmd` module object. @since 0.0.0-alpha.24 */
  "vael:exec/cmd": typeof import("vael:exec/cmd");
  /** Built-in `vael:exec/python` module object. @since 0.0.0-alpha.24 */
  "vael:exec/python": typeof import("vael:exec/python");
  /** Built-in `vael:exec/uv` module object. @since 0.0.0-alpha.24 */
  "vael:exec/uv": typeof import("vael:exec/uv");
  /** Built-in `vael:exec/node` module object. @since 0.0.0-alpha.24 */
  "vael:exec/node": typeof import("vael:exec/node");
  /** Built-in `vael:exec/deno` module object. @since 0.0.0-alpha.24 */
  "vael:exec/deno": typeof import("vael:exec/deno");
  /** Built-in `vael:exec/bun` module object. @since 0.0.0-alpha.24 */
  "vael:exec/bun": typeof import("vael:exec/bun");
  /** Built-in `vael:exec/go` module object. @since 0.0.0-alpha.24 */
  "vael:exec/go": typeof import("vael:exec/go");
  /** Built-in `vael:exec/dotnet` module object. @since 0.0.0-alpha.24 */
  "vael:exec/dotnet": typeof import("vael:exec/dotnet");
  /** Built-in `vael:exec/ruby` module object. @since 0.0.0-alpha.24 */
  "vael:exec/ruby": typeof import("vael:exec/ruby");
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
  "vael:log": typeof import("vael:log");
  /** Built-in `vael:log/file` module object (native builds only). @since 0.0.0-alpha.19 */
  "vael:log/file": typeof import("vael:log/file");
  /** Built-in `vael:log/json` module object. @since 0.0.0-alpha.19 */
  "vael:log/json": typeof import("vael:log/json");
  "vael:metrics": typeof import("vael:metrics");
  /** Opt-in built-in `vael:nats` module object (requires Cargo feature `vael-nats`). @since 0.0.0-alpha.2 */
  "vael:nats": typeof import("vael:nats");
  /** Built-in `vael:os` module object. @since 0.0.0-alpha.0 */
  "vael:os": typeof import("vael:os");
  /** Built-in `vael:os/dirs` module object. @since 0.0.0-alpha.2 */
  "vael:os/dirs": typeof import("vael:os/dirs");
  /** Built-in `vael:os/env` module object. @since 0.0.0-alpha.8 */
  "vael:os/env": typeof import("vael:os/env");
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
  /** Opt-in built-in `vael:otel` module object (requires Cargo feature `vael-otel`). @since 0.0.0-alpha.20 */
  "vael:otel": typeof import("vael:otel");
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
  /** Built-in `vael:s3` module object. @since 0.0.0-alpha.19 */
  "vael:s3": typeof import("vael:s3");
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
  "vael:trace": typeof import("vael:trace");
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
 * Runtime permission verbs by domain (`Vael.permissions` descriptors).
 *
 * @since 0.0.0-alpha.25
 */
interface VaelPermissionVerbs {
  fs: "read" | "list" | "write" | "remove" | "metadata" | "link" | "watch";
  env: "read" | "list" | "write" | "remove";
  net: "dns" | "connect" | "listen" | "accept" | "send" | "receive" | "ipc";
  run: "spawn" | "shell" | "kill" | "worker";
  ffi: "open" | "symbol" | "call" | "callback" | "memory";
  native: "load";
  sys: "read" | "write" | "control" | "stdin" | "stdout" | "stderr" | "vm" | "host";
}

/** Primitive permission domain. @since 0.0.0-alpha.25 */
type VaelPermissionDomain = keyof VaelPermissionVerbs;

/**
 * A permission query/revocation descriptor. `target` uses the typed
 * selector grammar (for example `key:APP_MODE`, `tree:./in`).
 *
 * @since 0.0.0-alpha.25
 */
type VaelPermissionDescriptor = {
  [D in VaelPermissionDomain]: Readonly<{
    domain: D;
    verb?: VaelPermissionVerbs[D];
    target?: string;
  }>;
}[VaelPermissionDomain];

/** Tri-state result of a permission query. @since 0.0.0-alpha.25 */
type VaelPermissionState = "granted" | "denied" | "conditional";

/**
 * A new deeply frozen permission status snapshot (never a live view).
 *
 * @since 0.0.0-alpha.25
 */
interface VaelPermissionStatus {
  readonly descriptor: VaelPermissionDescriptor;
  readonly state: VaelPermissionState;
  readonly locked: boolean;
  readonly sealed: boolean;
  readonly revision: string;
}

/** Synchronous or asynchronous operation classification. @since 0.0.0-alpha.25 */
type VaelPermissionMode = "sync" | "async";

/** Stage of an operation when an authorization check occurs. @since 0.0.0-alpha.25 */
type VaelPermissionPhase = "request" | "resolved" | "use";

/** Fields common to every permission event. @since 0.0.0-alpha.25 */
type VaelPermissionBase = Readonly<{
  id: string;
  step: number;
  runtimeId: string;
  origin: string;
  operation: string;
  mode: VaelPermissionMode;
  phase: VaelPermissionPhase;
  target: string;
}>;

/** Domain-specific permission event details. @since 0.0.0-alpha.25 */
interface VaelPermissionDetails {
  fs: {
    namespace: "host" | "virtual" | "npm";
    path: string;
    role: "single" | "source" | "destination" | "staging" | "entry";
    follow: boolean;
    viaHandle: boolean;
  };
  env: {
    key: string;
    store: "process" | "overlay" | "worker" | "virtual";
    purpose: "direct" | "enumerate" | "expand" | "inherit" | "provider";
  };
  net: {
    transport: "tcp" | "tls" | "udp" | "quic" | "unix" | "pipe" | "dns";
    host: string | null;
    port: number | null;
    ip: string | null;
    peerPort: number | null;
    ipcPath: string | null;
    scheme: string | null;
    method: string | null;
    rrtype: string | null;
    hop: number;
    attempt: number;
  };
  run: {
    executable: string | null;
    argc: number;
    cwd: string | null;
    shell: boolean;
    inheritedEnv: boolean;
    pid: number | null;
    signal: string | null;
    entry: "file" | "file-url" | "data" | "eval" | "remote" | "npm" | null;
  };
  ffi: {
    image: "library" | "self" | "raw";
    path: string | null;
    symbol: string | null;
  };
  native: { path: string; abi: "napi" };
  sys: {
    resource: string;
    action: string;
    module: string | null;
    exportName: string | null;
  };
}

/** One concrete permission event. @since 0.0.0-alpha.25 */
type VaelPermissionEvent = {
  [D in VaelPermissionDomain]: {
    [V in VaelPermissionVerbs[D]]: VaelPermissionBase &
      Readonly<{ event: `${D}:${V}`; domain: D; verb: V }> &
      Readonly<VaelPermissionDetails[D]>;
  }[VaelPermissionVerbs[D]];
}[VaelPermissionDomain];

/** Permission event name, or `"*"` for every event. @since 0.0.0-alpha.25 */
type VaelPermissionName = VaelPermissionEvent["event"] | "*";

/** Event info narrowed to one permission event name. @since 0.0.0-alpha.25 */
type VaelPermissionInfo<N extends VaelPermissionName> =
  N extends "*" ? VaelPermissionEvent : Extract<VaelPermissionEvent, { event: N }>;

/** A policy authorizer's vote for one permission event. @since 0.0.0-alpha.25 */
type VaelPermissionDecision =
  | boolean
  | Readonly<{ allow: true }>
  | Readonly<{ allow: false; reason?: string }>;

/** A completed permission audit record. @since 0.0.0-alpha.25 */
type VaelPermissionAudit<N extends VaelPermissionName> = VaelPermissionInfo<N> &
  Readonly<{
    outcome: "allow" | "deny";
    by: "capability" | "rules" | "revocation" | "rust" | "js" | "fault" | "pass";
  }>;

/** Handle for a `Vael.permissions` listener subscription. @since 0.0.0-alpha.25 */
interface VaelPermissionSubscription {
  readonly active: boolean;
  /**
   * Removes this listener. Only valid before the runtime is locked.
   *
   * @example
   * ```ts
   * const sub = Vael.permissions.on("env:read", () => true);
   * sub.dispose();
   * ```
   */
  dispose(): void;
}

/** Subscribes a permission authorizer or audit observer. @since 0.0.0-alpha.25 */
interface VaelPermissionSubscribe {
  /**
   * Registers a synchronous authorizer for a permission event.
   *
   * @example
   * ```ts
   * Vael.permissions.on("fs:write", (info) => info.path.endsWith(".json"));
   * ```
   */
  <N extends VaelPermissionName>(
    event: N,
    fn: (info: VaelPermissionInfo<N>) => VaelPermissionDecision,
    options?: Readonly<{ mode?: "authorize"; async?: false }>
  ): VaelPermissionSubscription;
  /**
   * Registers an asynchronous authorizer for a permission event.
   *
   * @example
   * ```ts
   * Vael.permissions.on("net:connect", async () => true, { async: true });
   * ```
   */
  <N extends VaelPermissionName>(
    event: N,
    fn: (info: VaelPermissionInfo<N>) =>
      VaelPermissionDecision | Promise<VaelPermissionDecision>,
    options: Readonly<{ mode?: "authorize"; async: true }>
  ): VaelPermissionSubscription;
  /**
   * Registers a best-effort audit observer for a permission event.
   *
   * @example
   * ```ts
   * Vael.permissions.on("*", (info) => console.log(info.event, info.outcome), { mode: "audit" });
   * ```
   */
  <N extends VaelPermissionName>(
    event: N,
    fn: (info: VaelPermissionAudit<N>) => void,
    options: Readonly<{ mode: "audit"; async?: false }>
  ): VaelPermissionSubscription;
}

/**
 * The runtime permission facade on the frozen `Vael` global.
 *
 * Query/status are side-effect free; revoke narrows this runtime subtree
 * (an `env:read` revocation also revokes `env:list`); guest runtimes start
 * locked, so `on`/`once` throw `VAEL_PERMISSIONS_LOCKED`, and after
 * `seal()` revocation throws `VAEL_PERMISSIONS_SEALED`.
 *
 * @since 0.0.0-alpha.25
 */
interface VaelPermissions {
  /**
   * Query a permission asynchronously (settles via the microtask queue).
   *
   * @example
   * ```ts
   * const status = await Vael.permissions.query({ domain: "env", verb: "read", target: "key:APP_X" });
   * ```
   */
  query(descriptor: VaelPermissionDescriptor): Promise<VaelPermissionStatus>;
  /**
   * Query a permission synchronously without side effects or I/O.
   *
   * @example
   * ```ts
   * const status = Vael.permissions.querySync({ domain: "env", verb: "read", target: "key:APP_X" });
   * ```
   */
  querySync(descriptor: VaelPermissionDescriptor): VaelPermissionStatus;
  /**
   * Alias for `querySync`.
   *
   * @example
   * ```ts
   * const status = Vael.permissions.status({ domain: "fs", verb: "read", target: "tree:./in" });
   * ```
   */
  status(descriptor: VaelPermissionDescriptor): VaelPermissionStatus;
  /**
   * Revoke a permission; applied synchronously before the promise settles.
   *
   * @example
   * ```ts
   * const status = await Vael.permissions.revoke({ domain: "env", verb: "read", target: "key:APP_X" });
   * ```
   */
  revoke(descriptor: VaelPermissionDescriptor): Promise<VaelPermissionStatus>;
  /**
   * Revoke a permission synchronously, narrowing this runtime subtree.
   *
   * @example
   * ```ts
   * const status = Vael.permissions.revokeSync({ domain: "env", verb: "read", target: "key:APP_X" });
   * ```
   */
  revokeSync(descriptor: VaelPermissionDescriptor): VaelPermissionStatus;
  readonly on: VaelPermissionSubscribe;
  readonly once: VaelPermissionSubscribe;
  /**
   * Permanently freeze listener membership (idempotent).
   *
   * @example
   * ```ts
   * Vael.permissions.lock();
   * ```
   */
  lock(): void;
  /**
   * Permanently freeze listener membership and local revocation (idempotent).
   *
   * @example
   * ```ts
   * Vael.permissions.seal();
   * ```
   */
  seal(): void;
  /**
   * Whether listener membership is locked.
   *
   * @example
   * ```ts
   * const locked = Vael.permissions.isLocked();
   * ```
   */
  isLocked(): boolean;
  /**
   * Whether local revocation is sealed.
   *
   * @example
   * ```ts
   * const sealed = Vael.permissions.isSealed();
   * ```
   */
  isSealed(): boolean;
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
   * Frozen runtime permission facade: query, revoke, lock, and seal the
   * engine that gates `env`/`fs` effects in Rust.
   *
   * @since 0.0.0-alpha.25
   */
  readonly permissions: VaelPermissions;

  /**
   * Return the cached built-in for a canonical `vael:*` or `node:*` specifier.
   * Enabled `node:*` entries share the ESM default and Node's built-in lookup
   * value. Bare names and unavailable specifiers return `undefined`.
   *
   * @param specifier Canonical built-in module specifier.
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
   * Return the cached built-in module object for a canonical specifier,
   * or `undefined` when the specifier is not registered.
   *
   * @param specifier Module specifier string to look up.
   * @returns The cached built-in module object, or `undefined` if unknown.
   * @throws {TypeError} when `specifier` is not a string.
   * @since 0.0.0-alpha.0
   */
  getBuiltInModule(specifier: string): unknown;

  /**
   * Return the frozen array of canonical built-in specifiers enabled in this
   * runtime, in registration order. No `node:*` entries with `--no-node-compat`.
   *
   * @returns Frozen array of registered `vael:*` and `node:*` specifiers.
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

// ---------------------------------------------------------------------------
// Default Web / WinterCG Globals (@since 0.0.0-alpha.14)
// ---------------------------------------------------------------------------

/** Binary view or buffer source accepted by encoding and cryptography APIs. @since 0.0.0-alpha.14 */
type VaelBinaryBufferSource = ArrayBufferView | ArrayBuffer;

/** Primitive or binary chunk source accepted by `Blob` and `File` constructors. @since 0.0.0-alpha.14 */
type VaelBlobPart = string | ArrayBufferView | ArrayBuffer | Blob;

/**
 * Queuing strategy sizing contract for Web Streams.
 *
 * @since 0.0.0-alpha.14
 */
interface QueuingStrategy<T = any> {
  /** Desired internal queue high-water mark. @since 0.0.0-alpha.14 */
  highWaterMark?: number;
  /** Compute size of `chunk` in units or bytes. @since 0.0.0-alpha.14 */
  size?: (chunk: T) => number;
}

/** Strategy constructor options requiring `highWaterMark`. @since 0.0.0-alpha.14 */
interface QueuingStrategyInit {
  /** Desired queue high-water mark threshold. @since 0.0.0-alpha.14 */
  highWaterMark: number;
}

/** Underlying source callbacks passed to `new ReadableStream(source, strategy)`. @since 0.0.0-alpha.14 */
interface UnderlyingSource<R = any> {
  /** Called once when constructing the stream. @since 0.0.0-alpha.14 */
  start?: (controller: ReadableStreamDefaultController<R>) => void | PromiseLike<void>;
  /** Called when the internal queue has available capacity. @since 0.0.0-alpha.14 */
  pull?: (controller: ReadableStreamDefaultController<R>) => void | PromiseLike<void>;
  /** Called if the stream is canceled. @since 0.0.0-alpha.14 */
  cancel?: (reason?: any) => void | PromiseLike<void>;
}

/** Underlying sink callbacks passed to `new WritableStream(sink, strategy)`. @since 0.0.0-alpha.14 */
interface UnderlyingSink<W = any> {
  /** Called once when constructing the stream. @since 0.0.0-alpha.14 */
  start?: (controller: WritableStreamDefaultController) => void | PromiseLike<void>;
  /** Called for each chunk written to the sink. @since 0.0.0-alpha.14 */
  write?: (chunk: W, controller: WritableStreamDefaultController) => void | PromiseLike<void>;
  /** Called once all chunks have been written and the stream closes cleanly. @since 0.0.0-alpha.14 */
  close?: () => void | PromiseLike<void>;
  /** Called if the stream is aborted. @since 0.0.0-alpha.14 */
  abort?: (reason?: any) => void | PromiseLike<void>;
}

/** Transformer callbacks passed to `new TransformStream(transformer)`. @since 0.0.0-alpha.14 */
interface Transformer<I = any, O = any> {
  /** Called once when constructing the transform stream. @since 0.0.0-alpha.14 */
  start?: (controller: TransformStreamDefaultController<O>) => void | PromiseLike<void>;
  /** Transform one incoming chunk and optionally enqueue output chunks. @since 0.0.0-alpha.14 */
  transform?: (chunk: I, controller: TransformStreamDefaultController<O>) => void | PromiseLike<void>;
  /** Flush remaining output before closing the readable side. @since 0.0.0-alpha.14 */
  flush?: (controller: TransformStreamDefaultController<O>) => void | PromiseLike<void>;
}

/** Pipe control options accepted by `ReadableStream.pipeTo()` and `pipeThrough()`. @since 0.0.0-alpha.14 */
interface StreamPipeOptions {
  /** Prevent closing the destination writable stream when the source closes. @since 0.0.0-alpha.14 */
  preventClose?: boolean;
  /** Prevent aborting the destination writable stream when the source errors. @since 0.0.0-alpha.14 */
  preventAbort?: boolean;
  /** Prevent canceling the source readable stream when the destination errors. @since 0.0.0-alpha.14 */
  preventCancel?: boolean;
  /** Optional `AbortSignal` canceling the pipe operation. @since 0.0.0-alpha.14 */
  signal?: AbortSignal;
}

/** Result returned by `ReadableStreamDefaultReader.read()`. @since 0.0.0-alpha.14 */
interface ReadableStreamReadResult<T> {
  /** True once the stream has reached end-of-stream. @since 0.0.0-alpha.14 */
  readonly done: boolean;
  /** Chunk value when `done` is `false`. @since 0.0.0-alpha.14 */
  readonly value: T | undefined;
}

/** Controller managing a `ReadableStream` queue. @since 0.0.0-alpha.14 */
interface ReadableStreamDefaultController<R = any> {
  /** Remaining desired size before applying backpressure, or `null` when closed/errored. @since 0.0.0-alpha.14 */
  readonly desiredSize: number | null;
  /**
   * Close the controlled stream.
   *
   * @example
   * ```ts
   * readableStreamDefaultController.close()
   * ```
   * @since 0.0.0-alpha.14
   */
  close(): void;
  /**
   * Enqueue a chunk into the controlled stream.
   *
   * @example
   * ```ts
   * readableStreamDefaultController.enqueue()
   * ```
   * @since 0.0.0-alpha.14
   */
  enqueue(chunk?: R): void;
  /**
   * Transition the controlled stream into an errored state.
   *
   * @example
   * ```ts
   * readableStreamDefaultController.error()
   * ```
   * @since 0.0.0-alpha.14
   */
  error(err?: any): void;
}

/** Constructor interface for `ReadableStreamDefaultController`. @since 0.0.0-alpha.14 */
interface ReadableStreamDefaultControllerConstructor {
  /**
   * Construct a new `ReadableStreamDefaultController` instance.
   *
   * @example
   * ```ts
   * const item = new ReadableStreamDefaultController();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): ReadableStreamDefaultController;
  readonly prototype: ReadableStreamDefaultController;
}

/** Default reader locked to a `ReadableStream`. @since 0.0.0-alpha.14 */
interface ReadableStreamDefaultReader<R = any> {
  /** Promise fulfilled when the stream closes, or rejected if it errors. @since 0.0.0-alpha.14 */
  readonly closed: Promise<void>;
  /**
   * Cancel the underlying stream.
   *
   * @example
   * ```ts
   * readableStreamDefaultReader.cancel()
   * ```
   * @since 0.0.0-alpha.14
   */
  cancel(reason?: any): Promise<void>;
  /**
   * Pull the next chunk from the stream.
   *
   * @example
   * ```ts
   * readableStreamDefaultReader.read()
   * ```
   * @since 0.0.0-alpha.14
   */
  read(): Promise<ReadableStreamReadResult<R>>;
  /**
   * Release the reader lock on the stream.
   *
   * @example
   * ```ts
   * readableStreamDefaultReader.releaseLock()
   * ```
   * @since 0.0.0-alpha.14
   */
  releaseLock(): void;
}

/** Constructor interface for `ReadableStreamDefaultReader`. @since 0.0.0-alpha.14 */
interface ReadableStreamDefaultReaderConstructor {
  /**
   * Construct a new `ReadableStreamDefaultReader` instance.
   *
   * @example
   * ```ts
   * const item = new ReadableStreamDefaultReader();
   * ```
   * @since 0.0.0-alpha.14
   */
  new <R = any>(stream: ReadableStream<R>): ReadableStreamDefaultReader<R>;
  readonly prototype: ReadableStreamDefaultReader;
}


/** Pending BYOB read request returned by `ReadableByteStreamController.byobRequest`. @since 0.0.0-alpha.24 */
interface ReadableStreamBYOBRequest {
  /** Destination view of the pending request, or `null` once responded to. @since 0.0.0-alpha.24 */
  readonly view: ArrayBufferView | null;
  /**
   * Report that `bytesWritten` bytes were fulfilled into `view`.
   *
   * @example
   * ```ts
   * request.respond(4);
   * ```
   * @throws {TypeError} when the request was already responded to or invalidated.
   * @since 0.0.0-alpha.24
   */
  respond(bytesWritten: number): void;
  /**
   * Respond with a new view over the filled bytes.
   *
   * @example
   * ```ts
   * request.respondWithNewView(new Uint8Array([65]));
   * ```
   * @throws {TypeError} when the request was already responded to or invalidated.
   * @since 0.0.0-alpha.24
   */
  respondWithNewView(view: ArrayBufferView): void;
}

/** Constructor interface for `ReadableStreamBYOBRequest` (not directly constructible). @since 0.0.0-alpha.24 */
interface ReadableStreamBYOBRequestConstructor {
  readonly prototype: ReadableStreamBYOBRequest;
}

/** WHATWG `ReadableStream` instance. @since 0.0.0-alpha.14 */
interface ReadableStream<R = any> {
  /** True when a reader is currently locked to this stream. @since 0.0.0-alpha.14 */
  readonly locked: boolean;
  /**
   * Cancel the stream with an optional reason.
   *
   * @example
   * ```ts
   * readableStream.cancel()
   * ```
   * @since 0.0.0-alpha.14
   */
  cancel(reason?: any): Promise<void>;
  /**
   * Acquire an exclusive default reader.
   *
   * @example
   * ```ts
   * readableStream.getReader()
   * ```
   * @since 0.0.0-alpha.14
   */
  getReader(): ReadableStreamDefaultReader<R>;
  /**
   * Pipe chunks through a transform pair and return its readable side.
   *
   * @example
   * ```ts
   * readableStream.pipeThrough()
   * ```
   * @since 0.0.0-alpha.14
   */
  pipeThrough<T>(transform: { writable: WritableStream<R>; readable: ReadableStream<T> }, options?: StreamPipeOptions): ReadableStream<T>;
  /**
   * Pipe all chunks to a destination writable stream.
   *
   * @example
   * ```ts
   * readableStream.pipeTo()
   * ```
   * @since 0.0.0-alpha.14
   */
  pipeTo(destination: WritableStream<R>, options?: StreamPipeOptions): Promise<void>;
  /**
   * Split the stream into two independent readable branches.
   *
   * @example
   * ```ts
   * readableStream.tee()
   * ```
   * @since 0.0.0-alpha.14
   */
  tee(): [ReadableStream<R>, ReadableStream<R>];
  /**
   * Async iterator yielding chunks from this stream.
   *
   * @example
   * ```ts
   * for await (const chunk of readableStream) console.log(chunk);
   * ```
   * @since 0.0.0-alpha.14
   */
  [Symbol.asyncIterator](): AsyncIterableIterator<R>;
}

/** Constructor interface for `ReadableStream`. @since 0.0.0-alpha.14 */
interface ReadableStreamConstructor {
  /**
   * Construct a new `ReadableStream` instance.
   *
   * @example
   * ```ts
   * const item = new ReadableStream();
   * ```
   * @since 0.0.0-alpha.14
   */
  new <R = any>(underlyingSource?: UnderlyingSource<R>, strategy?: QueuingStrategy<R>): ReadableStream<R>;
  readonly prototype: ReadableStream;
}

/** Controller managing a `WritableStream` sink. @since 0.0.0-alpha.14 */
interface WritableStreamDefaultController {
  /** Signal aborting when the writable stream errors. @since 0.0.0-alpha.14 */
  readonly signal?: AbortSignal;
  /**
   * Transition the writable stream into an errored state.
   *
   * @example
   * ```ts
   * writableStreamDefaultController.error()
   * ```
   * @since 0.0.0-alpha.14
   */
  error(err?: any): void;
}

/** Constructor interface for `WritableStreamDefaultController`. @since 0.0.0-alpha.14 */
interface WritableStreamDefaultControllerConstructor {
  /**
   * Construct a new `WritableStreamDefaultController` instance.
   *
   * @example
   * ```ts
   * const item = new WritableStreamDefaultController();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): WritableStreamDefaultController;
  readonly prototype: WritableStreamDefaultController;
}

/** Default writer locked to a `WritableStream`. @since 0.0.0-alpha.14 */
interface WritableStreamDefaultWriter<W = any> {
  /** Promise settled when the stream finishes closing or errors. @since 0.0.0-alpha.14 */
  readonly closed: Promise<void>;
  /** Remaining desired size before backpressure, or `null` when closed/errored. @since 0.0.0-alpha.14 */
  readonly desiredSize: number | null;
  /** Promise settled when backpressure clears. @since 0.0.0-alpha.14 */
  readonly ready: Promise<void>;
  /**
   * Abort the underlying writable stream.
   *
   * @example
   * ```ts
   * writableStreamDefaultWriter.abort()
   * ```
   * @since 0.0.0-alpha.14
   */
  abort(reason?: any): Promise<void>;
  /**
   * Flush pending chunks and close the writable stream.
   *
   * @example
   * ```ts
   * writableStreamDefaultWriter.close()
   * ```
   * @since 0.0.0-alpha.14
   */
  close(): Promise<void>;
  /**
   * Release the writer lock on the stream.
   *
   * @example
   * ```ts
   * writableStreamDefaultWriter.releaseLock()
   * ```
   * @since 0.0.0-alpha.14
   */
  releaseLock(): void;
  /**
   * Write one chunk to the stream.
   *
   * @example
   * ```ts
   * writableStreamDefaultWriter.write()
   * ```
   * @since 0.0.0-alpha.14
   */
  write(chunk?: W): Promise<void>;
}

/** Constructor interface for `WritableStreamDefaultWriter`. @since 0.0.0-alpha.14 */
interface WritableStreamDefaultWriterConstructor {
  /**
   * Construct a new `WritableStreamDefaultWriter` instance.
   *
   * @example
   * ```ts
   * const item = new WritableStreamDefaultWriter();
   * ```
   * @since 0.0.0-alpha.14
   */
  new <W = any>(stream: WritableStream<W>): WritableStreamDefaultWriter<W>;
  readonly prototype: WritableStreamDefaultWriter;
}

/** WHATWG `WritableStream` instance. @since 0.0.0-alpha.14 */
interface WritableStream<W = any> {
  /** True when a writer is currently locked to this stream. @since 0.0.0-alpha.14 */
  readonly locked: boolean;
  /**
   * Abort the stream.
   *
   * @example
   * ```ts
   * writableStream.abort()
   * ```
   * @since 0.0.0-alpha.14
   */
  abort(reason?: any): Promise<void>;
  /**
   * Close the stream.
   *
   * @example
   * ```ts
   * writableStream.close()
   * ```
   * @since 0.0.0-alpha.14
   */
  close(): Promise<void>;
  /**
   * Acquire an exclusive default writer.
   *
   * @example
   * ```ts
   * writableStream.getWriter()
   * ```
   * @since 0.0.0-alpha.14
   */
  getWriter(): WritableStreamDefaultWriter<W>;
}

/** Constructor interface for `WritableStream`. @since 0.0.0-alpha.14 */
interface WritableStreamConstructor {
  /**
   * Construct a new `WritableStream` instance.
   *
   * @example
   * ```ts
   * const item = new WritableStream();
   * ```
   * @since 0.0.0-alpha.14
   */
  new <W = any>(underlyingSink?: UnderlyingSink<W>, strategy?: QueuingStrategy<W>): WritableStream<W>;
  readonly prototype: WritableStream;
}

/** Controller passed to `TransformStream` callbacks. @since 0.0.0-alpha.14 */
interface TransformStreamDefaultController<O = any> {
  /** Remaining desired size on the readable side. @since 0.0.0-alpha.14 */
  readonly desiredSize: number | null;
  /**
   * Enqueue a transformed chunk onto the readable side.
   *
   * @example
   * ```ts
   * transformStreamDefaultController.enqueue()
   * ```
   * @since 0.0.0-alpha.14
   */
  enqueue(chunk?: O): void;
  /**
   * Error both sides of the transform stream.
   *
   * @example
   * ```ts
   * transformStreamDefaultController.error()
   * ```
   * @since 0.0.0-alpha.14
   */
  error(reason?: any): void;
  /**
   * Close the readable side and error the writable side.
   *
   * @example
   * ```ts
   * transformStreamDefaultController.terminate()
   * ```
   * @since 0.0.0-alpha.14
   */
  terminate(): void;
}

/** Constructor interface for `TransformStreamDefaultController`. @since 0.0.0-alpha.14 */
interface TransformStreamDefaultControllerConstructor {
  /**
   * Construct a new `TransformStreamDefaultController` instance.
   *
   * @example
   * ```ts
   * const item = new TransformStreamDefaultController();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): TransformStreamDefaultController;
  readonly prototype: TransformStreamDefaultController;
}

/** Paired writable and readable streams connected by a transform function. @since 0.0.0-alpha.14 */
interface TransformStream<I = any, O = any> {
  /** Readable output stream. @since 0.0.0-alpha.14 */
  readonly readable: ReadableStream<O>;
  /** Writable input stream. @since 0.0.0-alpha.14 */
  readonly writable: WritableStream<I>;
}

/** Constructor interface for `TransformStream`. @since 0.0.0-alpha.14 */
interface TransformStreamConstructor {
  /**
   * Construct a new `TransformStream` instance.
   *
   * @example
   * ```ts
   * const item = new TransformStream();
   * ```
   * @since 0.0.0-alpha.14
   */
  new <I = any, O = any>(
    transformer?: Transformer<I, O>,
    writableStrategy?: QueuingStrategy<I>,
    readableStrategy?: QueuingStrategy<O>,
  ): TransformStream<I, O>;
  readonly prototype: TransformStream;
}


/** Options accepted by `new TextDecoderStream(label, options)`. @since 0.0.0-alpha.23 */
interface TextDecoderStreamOptions {
  /** Throw on invalid sequences instead of inserting U+FFFD. @since 0.0.0-alpha.23 */
  fatal?: boolean;
  /** Whether a leading byte-order mark is preserved in the output. @since 0.0.0-alpha.23 */
  ignoreBOM?: boolean;
}

/** Transform stream encoding strings as UTF-8 bytes. @since 0.0.0-alpha.23 */
interface TextEncoderStream extends TransformStream<string, Uint8Array> {
  /** Fixed encoding label (`"utf-8"`). @since 0.0.0-alpha.23 */
  readonly encoding: string;
}

/** Constructor interface for `TextEncoderStream`. @since 0.0.0-alpha.23 */
interface TextEncoderStreamConstructor {
  /**
   * Construct a new `TextEncoderStream` instance.
   *
   * @example
   * ```ts
   * const item = new TextEncoderStream();
   * ```
   * @since 0.0.0-alpha.23
   */
  new (): TextEncoderStream;
  readonly prototype: TextEncoderStream;
}

/** Transform stream decoding bytes into strings. @since 0.0.0-alpha.23 */
interface TextDecoderStream extends TransformStream<Uint8Array, string> {
  /** Encoding label used by the decoder. @since 0.0.0-alpha.23 */
  readonly encoding: string;
}

/** Constructor interface for `TextDecoderStream`. @since 0.0.0-alpha.23 */
interface TextDecoderStreamConstructor {
  /**
   * Construct a new `TextDecoderStream` instance.
   *
   * @example
   * ```ts
   * const item = new TextDecoderStream();
   * ```
   * @since 0.0.0-alpha.23
   */
  new (label?: string, options?: TextDecoderStreamOptions): TextDecoderStream;
  readonly prototype: TextDecoderStream;
}

/** Compression format accepted by `CompressionStream` and `DecompressionStream`. @since 0.0.0-alpha.23 */
type CompressionFormat = "gzip" | "deflate" | "deflate-raw";

/** WHATWG compression transform pair: write uncompressed bytes, read compressed bytes. @since 0.0.0-alpha.23 */
interface CompressionStream {
  /** Compressed byte output stream. @since 0.0.0-alpha.23 */
  readonly readable: ReadableStream<Uint8Array>;
  /** Uncompressed `BufferSource` input stream. @since 0.0.0-alpha.23 */
  readonly writable: WritableStream<ArrayBufferView | ArrayBuffer>;
}

/** Constructor interface for `CompressionStream`. @since 0.0.0-alpha.23 */
interface CompressionStreamConstructor {
  /**
   * Construct a new `CompressionStream` instance for `format`.
   *
   * @example
   * ```ts
   * const item = new CompressionStream("gzip");
   * ```
   * @since 0.0.0-alpha.23
   */
  new (format: CompressionFormat): CompressionStream;
  readonly prototype: CompressionStream;
}

/** WHATWG decompression transform pair: write compressed bytes, read uncompressed bytes. @since 0.0.0-alpha.23 */
interface DecompressionStream {
  /** Decompressed byte output stream. @since 0.0.0-alpha.23 */
  readonly readable: ReadableStream<Uint8Array>;
  /** Compressed `BufferSource` input stream. @since 0.0.0-alpha.23 */
  readonly writable: WritableStream<ArrayBufferView | ArrayBuffer>;
}

/** Constructor interface for `DecompressionStream`. @since 0.0.0-alpha.23 */
interface DecompressionStreamConstructor {
  /**
   * Construct a new `DecompressionStream` instance for `format`.
   *
   * @example
   * ```ts
   * const item = new DecompressionStream("gzip");
   * ```
   * @since 0.0.0-alpha.23
   */
  new (format: CompressionFormat): DecompressionStream;
  readonly prototype: DecompressionStream;
}

/** Queuing strategy measuring chunk `byteLength`. @since 0.0.0-alpha.14 */
interface ByteLengthQueuingStrategy extends QueuingStrategy<{ byteLength: number }> {
  /** Desired byte high-water mark. @since 0.0.0-alpha.14 */
  readonly highWaterMark: number;
  /**
   * Return `chunk.byteLength`.
   *
   * @example
   * ```ts
   * byteLengthQueuingStrategy.size()
   * ```
   * @since 0.0.0-alpha.14
   */
  size(chunk: { byteLength: number }): number;
}

/** Constructor interface for `ByteLengthQueuingStrategy`. @since 0.0.0-alpha.14 */
interface ByteLengthQueuingStrategyConstructor {
  /**
   * Construct a new `ByteLengthQueuingStrategy` instance.
   *
   * @example
   * ```ts
   * const item = new ByteLengthQueuingStrategy();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (init: QueuingStrategyInit): ByteLengthQueuingStrategy;
  readonly prototype: ByteLengthQueuingStrategy;
}

/** Queuing strategy counting each chunk as `1`. @since 0.0.0-alpha.14 */
interface CountQueuingStrategy extends QueuingStrategy<any> {
  /** Desired chunk-count high-water mark. @since 0.0.0-alpha.14 */
  readonly highWaterMark: number;
  /**
   * Return `1` for any chunk.
   *
   * @example
   * ```ts
   * countQueuingStrategy.size()
   * ```
   * @since 0.0.0-alpha.14
   */
  size(): number;
}

/** Constructor interface for `CountQueuingStrategy`. @since 0.0.0-alpha.14 */
interface CountQueuingStrategyConstructor {
  /**
   * Construct a new `CountQueuingStrategy` instance.
   *
   * @example
   * ```ts
   * const item = new CountQueuingStrategy();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (init: QueuingStrategyInit): CountQueuingStrategy;
  readonly prototype: CountQueuingStrategy;
}

/** WebCrypto algorithm dictionary or name. @since 0.0.0-alpha.14 */
type AlgorithmIdentifier = string | { name: string; [key: string]: any };

/** Supported hashes for WebCrypto HMAC keys. SHA-1 is for raw HMAC interoperability only. */
type VaelWebHmacHash = "SHA-1" | "SHA-256" | "SHA-384" | "SHA-512";

/** Parameters for importing a raw HMAC key. The hash stays bound to the imported key. */
interface VaelWebHmacImportParams {
  name: "HMAC";
  hash: VaelWebHmacHash | { name: VaelWebHmacHash };
  length?: number;
}

/** WebCrypto key usage tag. @since 0.0.0-alpha.14 */
type KeyUsage =
  | "encrypt"
  | "decrypt"
  | "sign"
  | "verify"
  | "deriveKey"
  | "deriveBits"
  | "wrapKey"
  | "unwrapKey";

/** WebCrypto key serialization format. @since 0.0.0-alpha.14 */
type KeyFormat = "raw" | "pkcs8" | "spki" | "jwk";

/** WebCrypto key classification. @since 0.0.0-alpha.14 */
type KeyType = "public" | "private" | "secret";

/** WebCrypto opaque cryptographic key object. @since 0.0.0-alpha.14 */
interface CryptoKey {
  /** Key classification (`"secret"`, `"public"`, or `"private"`). @since 0.0.0-alpha.14 */
  readonly type: KeyType;
  /** Whether raw key material can be exported via `subtle.exportKey()`. @since 0.0.0-alpha.14 */
  readonly extractable: boolean;
  /** Normalized algorithm metadata for this key. @since 0.0.0-alpha.14 */
  readonly algorithm: { readonly name: string; readonly [key: string]: any };
  /** Permitted cryptographic usages. @since 0.0.0-alpha.14 */
  readonly usages: readonly KeyUsage[];
}

/** Constructor interface for `CryptoKey`. Non-constructible directly; obtained via `crypto.subtle`. @since 0.0.0-alpha.14 */
interface CryptoKeyConstructor {
  /**
   * Prototype object for `CryptoKey` instances created via `crypto.subtle.generateKey()` or `importKey()`.
   *
   * @example
   * ```ts
   * const key = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt"]);
   * console.log(key instanceof CryptoKey);
   * ```
   * @since 0.0.0-alpha.14
   */
  readonly prototype: CryptoKey;
}

/** WebCrypto asynchronous cryptographic primitives container. @since 0.0.0-alpha.14 */
interface SubtleCrypto {
  /**
   * Compute an unkeyed SHA-256, SHA-384, or SHA-512 digest over `data`.
   *
   * @example
   * ```ts
   * await crypto.subtle.digest("SHA-256", new Uint8Array([1]))
   * ```
   * @since 0.0.0-alpha.14
   */
  digest(algorithm: AlgorithmIdentifier, data: VaelBinaryBufferSource): Promise<ArrayBuffer>;
  /**
   * Import a raw HMAC key for signing and/or verification, even without Node compatibility.
   *
   * @example
   * ```ts
   * const bytes = crypto.getRandomValues(new Uint8Array(32));
   * const key = await crypto.subtle.importKey("raw", bytes, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
   * ```
   */
  importKey(
    format: "raw",
    keyData: VaelBinaryBufferSource,
    algorithm: VaelWebHmacImportParams,
    extractable: boolean,
    keyUsages: readonly ("sign" | "verify")[],
  ): Promise<CryptoKey>;
  /**
   * Import raw key material as a `CryptoKey`.
   *
   * @example
   * ```ts
   * subtleCrypto.importKey()
   * ```
   * @since 0.0.0-alpha.14
   */
  importKey(
    format: KeyFormat,
    keyData: VaelBinaryBufferSource,
    algorithm: AlgorithmIdentifier,
    extractable: boolean,
    keyUsages: readonly KeyUsage[],
  ): Promise<CryptoKey>;
  /**
   * Export extractable raw key bytes from a `CryptoKey`.
   *
   * @example
   * ```ts
   * subtleCrypto.exportKey()
   * ```
   * @since 0.0.0-alpha.14
   */
  exportKey(format: KeyFormat, key: CryptoKey): Promise<ArrayBuffer>;
  /**
   * Generate a fresh random `CryptoKey`.
   *
   * @example
   * ```ts
   * subtleCrypto.generateKey()
   * ```
   * @since 0.0.0-alpha.14
   */
  generateKey(
    algorithm: AlgorithmIdentifier,
    extractable: boolean,
    keyUsages: readonly KeyUsage[],
  ): Promise<CryptoKey>;
  /**
   * Encrypt `data` using `algorithm` and `key`.
   *
   * @example
   * ```ts
   * subtleCrypto.encrypt()
   * ```
   * @since 0.0.0-alpha.14
   */
  encrypt(algorithm: AlgorithmIdentifier, key: CryptoKey, data: VaelBinaryBufferSource): Promise<ArrayBuffer>;
  /**
   * Decrypt `data` using `algorithm` and `key`.
   *
   * @example
   * ```ts
   * subtleCrypto.decrypt()
   * ```
   * @since 0.0.0-alpha.14
   */
  decrypt(algorithm: AlgorithmIdentifier, key: CryptoKey, data: VaelBinaryBufferSource): Promise<ArrayBuffer>;
  /**
   * Compute a MAC/signature over `data`.
   *
   * @example
   * ```ts
   * subtleCrypto.sign()
   * ```
   * @since 0.0.0-alpha.14
   */
  sign(algorithm: AlgorithmIdentifier, key: CryptoKey, data: VaelBinaryBufferSource): Promise<ArrayBuffer>;
  /**
   * Verify a MAC/signature over `data`.
   *
   * @example
   * ```ts
   * subtleCrypto.verify()
   * ```
   * @since 0.0.0-alpha.14
   */
  verify(
    algorithm: AlgorithmIdentifier,
    key: CryptoKey,
    signature: VaelBinaryBufferSource,
    data: VaelBinaryBufferSource,
  ): Promise<boolean>;
  /**
   * Derive `length` bits from a base key.
   *
   * @example
   * ```ts
   * subtleCrypto.deriveBits()
   * ```
   * @since 0.0.0-alpha.14
   */
  deriveBits(algorithm: AlgorithmIdentifier, baseKey: CryptoKey, length: number): Promise<ArrayBuffer>;
  /**
   * Derive a new `CryptoKey` from `baseKey`.
   *
   * @example
   * ```ts
   * subtleCrypto.deriveKey()
   * ```
   * @since 0.0.0-alpha.14
   */
  deriveKey(
    algorithm: AlgorithmIdentifier,
    baseKey: CryptoKey,
    derivedKeyType: AlgorithmIdentifier,
    extractable: boolean,
    keyUsages: readonly KeyUsage[],
  ): Promise<CryptoKey>;
}

/** Constructor interface for `SubtleCrypto`. Non-constructible; accessed via `crypto.subtle`. @since 0.0.0-alpha.14 */
interface SubtleCryptoConstructor {
  /**
   * Prototype object for `crypto.subtle`.
   *
   * @example
   * ```ts
   * console.log(crypto.subtle instanceof SubtleCrypto);
   * ```
   * @since 0.0.0-alpha.14
   */
  readonly prototype: SubtleCrypto;
}

/** Standard WebCrypto surface installed on `globalThis.crypto`. @since 0.0.0-alpha.14 */
interface Crypto {
  /** Subtle cryptography primitive operations. @since 0.0.0-alpha.14 */
  readonly subtle: SubtleCrypto;
  /**
   * Fill an integer `TypedArray` with cryptographically strong random values.
   * Throws `QuotaExceededError` for views larger than 65,536 bytes.
   *
   * @example
   * ```ts
   * crypto.getRandomValues(new Uint8Array(16))
   * ```
   * @since 0.0.0-alpha.14
   */
  getRandomValues<T extends ArrayBufferView>(typedArray: T): T;
  /**
   * Generate a random RFC 4122 version-4 UUID string.
   *
   * @example
   * ```ts
   * crypto.randomUUID()
   * ```
   * @since 0.0.0-alpha.14
   */
  randomUUID(): string;
}

/** Constructor interface for `Crypto`. Non-constructible; accessed via `globalThis.crypto`. @since 0.0.0-alpha.14 */
interface CryptoConstructor {
  /**
   * Prototype object for `globalThis.crypto`.
   *
   * @example
   * ```ts
   * console.log(crypto instanceof Crypto);
   * console.log(crypto.randomUUID());
   * ```
   * @since 0.0.0-alpha.14
   */
  readonly prototype: Crypto;
}

/** Byte/code-unit counters returned by `TextEncoder.encodeInto()`. @since 0.0.0-alpha.14 */
interface TextEncoderEncodeIntoResult {
  /** Number of UTF-16 code units consumed from the source string. @since 0.0.0-alpha.14 */
  readonly read: number;
  /** Number of UTF-8 bytes written to the destination `Uint8Array`. @since 0.0.0-alpha.14 */
  readonly written: number;
}

/** UTF-8 `TextEncoder` instance. @since 0.0.0-alpha.14 */
interface TextEncoder {
  /** Encoding identifier (`"utf-8"`). @since 0.0.0-alpha.14 */
  readonly encoding: string;
  /**
   * Encode `input` into a freshly allocated UTF-8 `Uint8Array`.
   *
   * @example
   * ```ts
   * textEncoder.encode()
   * ```
   * @since 0.0.0-alpha.14
   */
  encode(input?: string): Uint8Array;
  /**
   * Encode `source` into an existing destination `Uint8Array`.
   *
   * @example
   * ```ts
   * textEncoder.encodeInto()
   * ```
   * @since 0.0.0-alpha.14
   */
  encodeInto(source: string, destination: Uint8Array): TextEncoderEncodeIntoResult;
}

/** Constructor interface for `TextEncoder`. @since 0.0.0-alpha.14 */
interface TextEncoderConstructor {
  /**
   * Construct a new `TextEncoder` instance.
   *
   * @example
   * ```ts
   * const item = new TextEncoder();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): TextEncoder;
  readonly prototype: TextEncoder;
}

/** Options accepted by `new TextDecoder(label, options)`. @since 0.0.0-alpha.14 */
interface TextDecoderOptions {
  /** Throw `TypeError` on invalid sequences instead of substituting U+FFFD. @since 0.0.0-alpha.14 */
  fatal?: boolean;
  /** Retain any leading UTF-8/UTF-16 byte order mark instead of stripping it. @since 0.0.0-alpha.14 */
  ignoreBOM?: boolean;
}

/** Options accepted by `TextDecoder.decode()`. @since 0.0.0-alpha.14 */
interface TextDecodeOptions {
  /** Retain incomplete multi-byte trailing sequences for the next `decode()` call. @since 0.0.0-alpha.14 */
  stream?: boolean;
}

/** Streaming byte-to-text decoder (`TextDecoder`). @since 0.0.0-alpha.14 */
interface TextDecoder {
  /** Normalized encoding label (e.g. `"utf-8"`). @since 0.0.0-alpha.14 */
  readonly encoding: string;
  /** Whether invalid sequences throw instead of emitting replacement characters. @since 0.0.0-alpha.14 */
  readonly fatal: boolean;
  /** Whether leading BOM characters are preserved. @since 0.0.0-alpha.14 */
  readonly ignoreBOM: boolean;
  /**
   * Decode bytes from `input` into a JavaScript string.
   *
   * @example
   * ```ts
   * textDecoder.decode()
   * ```
   * @since 0.0.0-alpha.14
   */
  decode(input?: VaelBinaryBufferSource, options?: TextDecodeOptions): string;
}

/** Constructor interface for `TextDecoder`. @since 0.0.0-alpha.14 */
interface TextDecoderConstructor {
  /**
   * Construct a new `TextDecoder` instance.
   *
   * @example
   * ```ts
   * const item = new TextDecoder();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (label?: string, options?: TextDecoderOptions): TextDecoder;
  readonly prototype: TextDecoder;
}

/** Input accepted by `new URLSearchParams(init)`. @since 0.0.0-alpha.14 */
type URLSearchParamsInit =
  | string
  | URLSearchParams
  | readonly [string, string][]
  | Iterable<[string, string]>
  | Record<string, string>;

/** WHATWG mutable query-parameter collection. @since 0.0.0-alpha.14 */
interface URLSearchParams {
  /** Number of parameter entries. @since 0.0.0-alpha.14 */
  readonly size: number;
  /**
   * Append a key/value entry.
   *
   * @example
   * ```ts
   * uRLSearchParams.append()
   * ```
   * @since 0.0.0-alpha.14
   */
  append(name: string, value: string): void;
  /**
   * Remove entries matching `name` (and optional `value`).
   *
   * @example
   * ```ts
   * uRLSearchParams.delete()
   * ```
   * @since 0.0.0-alpha.14
   */
  delete(name: string, value?: string): void;
  /**
   * Return the first value associated with `name`, or `null`.
   *
   * @example
   * ```ts
   * uRLSearchParams.get()
   * ```
   * @since 0.0.0-alpha.14
   */
  get(name: string): string | null;
  /**
   * Return all values associated with `name`.
   *
   * @example
   * ```ts
   * uRLSearchParams.getAll()
   * ```
   * @since 0.0.0-alpha.14
   */
  getAll(name: string): string[];
  /**
   * Return `true` if `name` (and optional `value`) exists.
   *
   * @example
   * ```ts
   * uRLSearchParams.has()
   * ```
   * @since 0.0.0-alpha.14
   */
  has(name: string, value?: string): boolean;
  /**
   * Replace all existing entries for `name` with `value`.
   *
   * @example
   * ```ts
   * uRLSearchParams.set()
   * ```
   * @since 0.0.0-alpha.14
   */
  set(name: string, value: string): void;
  /**
   * Sort all entries in-place by key code units.
   *
   * @example
   * ```ts
   * uRLSearchParams.sort()
   * ```
   * @since 0.0.0-alpha.14
   */
  sort(): void;
  /**
   * Iterate over `[name, value]` entries.
   *
   * @example
   * ```ts
   * uRLSearchParams.entries()
   * ```
   * @since 0.0.0-alpha.14
   */
  entries(): IterableIterator<[string, string]>;
  /**
   * Iterate over parameter names.
   *
   * @example
   * ```ts
   * uRLSearchParams.keys()
   * ```
   * @since 0.0.0-alpha.14
   */
  keys(): IterableIterator<string>;
  /**
   * Iterate over parameter values.
   *
   * @example
   * ```ts
   * uRLSearchParams.values()
   * ```
   * @since 0.0.0-alpha.14
   */
  values(): IterableIterator<string>;
  /**
   * Invoke `callbackFn` for each entry.
   *
   * @example
   * ```ts
   * uRLSearchParams.forEach()
   * ```
   * @since 0.0.0-alpha.14
   */
  forEach(callbackFn: (value: string, key: string, parent: URLSearchParams) => void, thisArg?: any): void;
  /**
   * Default `[name, value]` iterator.
   *
   * @example
   * ```ts
   * for (const entry of uRLSearchParams) console.log(entry);
   * ```
   * @since 0.0.0-alpha.14
   */
  [Symbol.iterator](): IterableIterator<[string, string]>;
  /**
   * Serialize as an `application/x-www-form-urlencoded` query string.
   *
   * @example
   * ```ts
   * uRLSearchParams.toString()
   * ```
   * @since 0.0.0-alpha.14
   */
  toString(): string;
}

/** Constructor interface for `URLSearchParams`. @since 0.0.0-alpha.14 */
interface URLSearchParamsConstructor {
  /**
   * Construct a new `URLSearchParams` instance.
   *
   * @example
   * ```ts
   * const item = new URLSearchParams();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (init?: URLSearchParamsInit): URLSearchParams;
  readonly prototype: URLSearchParams;
}

/** WHATWG parsed `URL` instance. @since 0.0.0-alpha.14 */
interface URL {
  /** Full serialized URL string. @since 0.0.0-alpha.14 */
  href: string;
  /** Serialized origin (`scheme://host[:port]`). @since 0.0.0-alpha.14 */
  readonly origin: string;
  /** URL scheme with trailing colon. @since 0.0.0-alpha.14 */
  protocol: string;
  /** Percent-encoded username component. @since 0.0.0-alpha.14 */
  username: string;
  /** Percent-encoded password component. @since 0.0.0-alpha.14 */
  password: string;
  /** Hostname plus optional `:port`. @since 0.0.0-alpha.14 */
  host: string;
  /** Hostname without port. @since 0.0.0-alpha.14 */
  hostname: string;
  /** Explicit port string, or empty string if default/absent. @since 0.0.0-alpha.14 */
  port: string;
  /** Path component starting with `"/"` for hierarchical URLs. @since 0.0.0-alpha.14 */
  pathname: string;
  /** Query string including leading `"?"`, or `""`. @since 0.0.0-alpha.14 */
  search: string;
  /** Live `URLSearchParams` view over `search`. @since 0.0.0-alpha.14 */
  readonly searchParams: URLSearchParams;
  /** Fragment identifier including leading `"#"`, or `""`. @since 0.0.0-alpha.14 */
  hash: string;
  /**
   * Serialize `this.href`.
   *
   * @example
   * ```ts
   * uRL.toString()
   * ```
   * @since 0.0.0-alpha.14
   */
  toString(): string;
  /**
   * Serialize `this.href` for `JSON.stringify()`.
   *
   * @example
   * ```ts
   * uRL.toJSON()
   * ```
   * @since 0.0.0-alpha.14
   */
  toJSON(): string;
}

/** Constructor interface for `URL`. @since 0.0.0-alpha.14 */
interface URLConstructor {
  /**
   * Construct a new `URL` instance.
   *
   * @example
   * ```ts
   * const item = new URL();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (url: string | URL, base?: string | URL): URL;
  readonly prototype: URL;
  /**
   * Return `true` when `url` parses cleanly against optional `base`.
   *
   * @example
   * ```ts
   * URL.canParse()
   * ```
   * @since 0.0.0-alpha.14
   */
  canParse(url: string | URL, base?: string | URL): boolean;
  /**
   * Parse `url` against optional `base`, returning `null` instead of throwing.
   *
   * @example
   * ```ts
   * URL.parse()
   * ```
   * @since 0.0.0-alpha.14
   */
  parse(url: string | URL, base?: string | URL): URL | null;
  /**
   * Create an opaque `blob:nodedata:` object URL for a `Blob`.
   *
   * @example
   * ```ts
   * const objectUrl = URL.createObjectURL(new Blob(["hello"]));
   * console.log(objectUrl.startsWith("blob:"));
   * ```
   * @since 0.0.0-alpha.19
   */
  createObjectURL(obj: Blob): string;
  /**
   * Revoke a URL returned by `URL.createObjectURL`.
   *
   * @example
   * ```ts
   * URL.revokeObjectURL(URL.createObjectURL(new Blob(["hello"])));
   * ```
   * @since 0.0.0-alpha.19
   */
  revokeObjectURL(url: string): void;
}


/** Options accepted by `new URLPattern(...)`. @since 0.0.0-alpha.24 */
interface URLPatternOptions {
  /** Match pathname, search, and hash components case-insensitively. @since 0.0.0-alpha.24 */
  ignoreCase?: boolean;
}

/** Component patterns or base for `new URLPattern(...)`, `test(...)`, and `exec(...)`. @since 0.0.0-alpha.24 */
interface URLPatternInit {
  /** Protocol/scheme pattern, such as `"https"` or `"http{s}?"`. @since 0.0.0-alpha.24 */
  protocol?: string;
  /** Username pattern. @since 0.0.0-alpha.24 */
  username?: string;
  /** Password pattern. @since 0.0.0-alpha.24 */
  password?: string;
  /** Hostname pattern. @since 0.0.0-alpha.24 */
  hostname?: string;
  /** Port pattern. @since 0.0.0-alpha.24 */
  port?: string;
  /** Pathname pattern. @since 0.0.0-alpha.24 */
  pathname?: string;
  /** Search pattern, with or without a leading `"?"`. @since 0.0.0-alpha.24 */
  search?: string;
  /** Hash pattern, with or without a leading `"#"`. @since 0.0.0-alpha.24 */
  hash?: string;
  /** Base URL supplying static component values for omitted parts. @since 0.0.0-alpha.24 */
  baseURL?: string;
}

/** Input accepted by the `URLPattern` constructor, `test()`, and `exec()`. @since 0.0.0-alpha.24 */
type URLPatternInput = string | URLPatternInit;

/** Per-component match result returned by `URLPattern.exec()`. @since 0.0.0-alpha.24 */
interface URLPatternComponentResult {
  /** Canonical input component that matched. @since 0.0.0-alpha.24 */
  readonly input: string;
  /** Captured groups by name or numeric index; unmatched optional groups are `undefined`. @since 0.0.0-alpha.24 */
  readonly groups: Record<string, string | undefined>;
}

/** Result returned by `URLPattern.exec()` on a successful match. @since 0.0.0-alpha.24 */
interface URLPatternResult {
  /** Inputs passed to `exec()`: `[input]` or `[input, baseURL]`. @since 0.0.0-alpha.24 */
  readonly inputs: URLPatternInput[];
  /** Protocol component result. @since 0.0.0-alpha.24 */
  readonly protocol: URLPatternComponentResult;
  /** Username component result. @since 0.0.0-alpha.24 */
  readonly username: URLPatternComponentResult;
  /** Password component result. @since 0.0.0-alpha.24 */
  readonly password: URLPatternComponentResult;
  /** Hostname component result. @since 0.0.0-alpha.24 */
  readonly hostname: URLPatternComponentResult;
  /** Port component result. @since 0.0.0-alpha.24 */
  readonly port: URLPatternComponentResult;
  /** Pathname component result. @since 0.0.0-alpha.24 */
  readonly pathname: URLPatternComponentResult;
  /** Search component result. @since 0.0.0-alpha.24 */
  readonly search: URLPatternComponentResult;
  /** Hash component result. @since 0.0.0-alpha.24 */
  readonly hash: URLPatternComponentResult;
}

/**
 * WHATWG `URLPattern` instance matching URL components against pattern strings.
 *
 * Custom group patterns use a deliberate ReDoS-safe subset: lookarounds
 * (`(?=...)`, `(?!...)`, `(?<=...)`, `(?<!...)`), backreferences
 * (`\1`, `\k<...>`), and Unicode property escapes (`\p{...}`) are
 * intentionally rejected with `TypeError` to guarantee linear-time
 * Thompson NFA execution across V8, Lite, and Wasm.
 *
 * @since 0.0.0-alpha.24
 */
interface URLPattern {
  /** Normalized protocol pattern string. @since 0.0.0-alpha.24 */
  readonly protocol: string;
  /** Normalized username pattern string. @since 0.0.0-alpha.24 */
  readonly username: string;
  /** Normalized password pattern string. @since 0.0.0-alpha.24 */
  readonly password: string;
  /** Normalized hostname pattern string. @since 0.0.0-alpha.24 */
  readonly hostname: string;
  /** Normalized port pattern string. @since 0.0.0-alpha.24 */
  readonly port: string;
  /** Normalized pathname pattern string. @since 0.0.0-alpha.24 */
  readonly pathname: string;
  /** Normalized search pattern string. @since 0.0.0-alpha.24 */
  readonly search: string;
  /** Normalized hash pattern string. @since 0.0.0-alpha.24 */
  readonly hash: string;
  /** Whether any component contains a custom regular-expression group. @since 0.0.0-alpha.24 */
  readonly hasRegExpGroups: boolean;
  /**
   * Test whether `input` matches this pattern.
   *
   * @example
   * ```ts
   * const pattern = new URLPattern({ pathname: "/books/:id" });
   * console.log(pattern.test({ pathname: "/books/42" })); // true
   * ```
   * @param input URL string or component values; defaults to `{}`.
   * @param baseURL Optional base URL for a relative string input.
   * @since 0.0.0-alpha.24
   */
  test(input?: URLPatternInput, baseURL?: string): boolean;
  /**
   * Match `input` against this pattern, returning capture groups on success.
   *
   * @example
   * ```ts
   * const pattern = new URLPattern({ pathname: "/books/:id" });
   * console.log(pattern.exec({ pathname: "/books/42" })?.pathname.groups.id); // "42"
   * ```
   * @param input URL string or component values; defaults to `{}`.
   * @param baseURL Optional base URL for a relative string input.
   * @returns Match result, or `null` when the input does not match or cannot be parsed.
   * @since 0.0.0-alpha.24
   */
  exec(input?: URLPatternInput, baseURL?: string): URLPatternResult | null;
}

/** Constructor interface for `URLPattern`. @since 0.0.0-alpha.24 */
interface URLPatternConstructor {
  /**
   * Construct a `URLPattern` from a pattern string and optional base URL.
   *
   * @example
   * ```ts
   * const pattern = new URLPattern("https://example.com/books/:id");
   * console.log(pattern.pathname); // "/books/:id"
   * ```
   * @since 0.0.0-alpha.24
   */
  new (input: string, baseURL: string, options?: URLPatternOptions): URLPattern;
  /**
   * Construct a `URLPattern` from an init object or pattern string plus options.
   *
   * @example
   * ```ts
   * const pattern = new URLPattern({ pathname: "/books/:id" }, { ignoreCase: true });
   * console.log(pattern.test({ pathname: "/BOOKS/42" })); // true
   * ```
   * @since 0.0.0-alpha.24
   */
  new (input?: URLPatternInput, options?: URLPatternOptions): URLPattern;
  readonly prototype: URLPattern;
}

/** Options accepted by `new Blob(sources, options)`. @since 0.0.0-alpha.14 */
interface BlobPropertyBag {
  /** Line-ending mode (`"transparent"` or `"native"`). @since 0.0.0-alpha.14 */
  endings?: "transparent" | "native";
  /** Lowercase MIME media type string. @since 0.0.0-alpha.14 */
  type?: string;
}

/** Immutable binary `Blob` container. @since 0.0.0-alpha.14 */
interface Blob {
  /** Byte length of the blob. @since 0.0.0-alpha.14 */
  readonly size: number;
  /** Normalized MIME media type string. @since 0.0.0-alpha.14 */
  readonly type: string;
  /**
   * Read contents as an `ArrayBuffer`.
   *
   * @example
   * ```ts
   * blob.arrayBuffer()
   * ```
   * @since 0.0.0-alpha.14
   */
  arrayBuffer(): Promise<ArrayBuffer>;
  /**
   * Read contents as a `Uint8Array`.
   *
   * @example
   * ```ts
   * blob.bytes()
   * ```
   * @since 0.0.0-alpha.14
   */
  bytes(): Promise<Uint8Array>;
  /**
   * Decode contents as UTF-8 text.
   *
   * @example
   * ```ts
   * blob.text()
   * ```
   * @since 0.0.0-alpha.14
   */
  text(): Promise<string>;
  /**
   * Create a sliced sub-`Blob` from byte offsets `[start, end)`.
   *
   * @example
   * ```ts
   * blob.slice()
   * ```
   * @since 0.0.0-alpha.14
   */
  slice(start?: number, end?: number, contentType?: string): Blob;
  /**
   * Stream the blob contents via a `ReadableStream<Uint8Array>`.
   *
   * @example
   * ```ts
   * blob.stream()
   * ```
   * @since 0.0.0-alpha.14
   */
  stream(): ReadableStream<Uint8Array>;
}

/** Constructor interface for `Blob`. @since 0.0.0-alpha.14 */
interface BlobConstructor {
  /**
   * Construct a new `Blob` instance.
   *
   * @example
   * ```ts
   * const item = new Blob();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (sources?: readonly VaelBlobPart[] | Iterable<VaelBlobPart>, options?: BlobPropertyBag): Blob;
  readonly prototype: Blob;
}

/** Options accepted by `new File(fileBits, fileName, options)`. @since 0.0.0-alpha.14 */
interface FilePropertyBag extends BlobPropertyBag {
  /** File modification time in Unix epoch milliseconds (default `Date.now()`). @since 0.0.0-alpha.14 */
  lastModified?: number;
}

/** Named binary file object extending `Blob`. @since 0.0.0-alpha.14 */
interface File extends Blob {
  /** File modification timestamp in epoch milliseconds. @since 0.0.0-alpha.14 */
  readonly lastModified: number;
  /** File name string. @since 0.0.0-alpha.14 */
  readonly name: string;
}

/** Constructor interface for `File`. @since 0.0.0-alpha.14 */
interface FileConstructor {
  /**
   * Construct a new `File` instance.
   *
   * @example
   * ```ts
   * const item = new File();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (fileBits: readonly VaelBlobPart[] | Iterable<VaelBlobPart>, fileName: string, options?: FilePropertyBag): File;
  readonly prototype: File;
}

/** Value stored in a `FormData` entry (`string` or `File`). @since 0.0.0-alpha.14 */
type FormDataEntryValue = string | File;

/** WHATWG multipart/urlencoded key-value form container. @since 0.0.0-alpha.14 */
interface FormData {
  /**
   * Append an entry, converting `Blob` inputs into a named `File`.
   *
   * @example
   * ```ts
   * formData.append()
   * ```
   * @since 0.0.0-alpha.14
   */
  append(name: string, value: string | Blob, filename?: string): void;
  /**
   * Delete all entries matching `name`.
   *
   * @example
   * ```ts
   * formData.delete()
   * ```
   * @since 0.0.0-alpha.14
   */
  delete(name: string): void;
  /**
   * Return the first value matching `name`, or `null`.
   *
   * @example
   * ```ts
   * formData.get()
   * ```
   * @since 0.0.0-alpha.14
   */
  get(name: string): FormDataEntryValue | null;
  /**
   * Return all values matching `name`.
   *
   * @example
   * ```ts
   * formData.getAll()
   * ```
   * @since 0.0.0-alpha.14
   */
  getAll(name: string): FormDataEntryValue[];
  /**
   * Return `true` if `name` is present.
   *
   * @example
   * ```ts
   * formData.has()
   * ```
   * @since 0.0.0-alpha.14
   */
  has(name: string): boolean;
  /**
   * Replace all entries matching `name` with a single entry.
   *
   * @example
   * ```ts
   * formData.set()
   * ```
   * @since 0.0.0-alpha.14
   */
  set(name: string, value: string | Blob, filename?: string): void;
  /**
   * Iterate over `[name, value]` entries.
   *
   * @example
   * ```ts
   * formData.entries()
   * ```
   * @since 0.0.0-alpha.14
   */
  entries(): IterableIterator<[string, FormDataEntryValue]>;
  /**
   * Iterate over field names.
   *
   * @example
   * ```ts
   * formData.keys()
   * ```
   * @since 0.0.0-alpha.14
   */
  keys(): IterableIterator<string>;
  /**
   * Iterate over field values.
   *
   * @example
   * ```ts
   * formData.values()
   * ```
   * @since 0.0.0-alpha.14
   */
  values(): IterableIterator<FormDataEntryValue>;
  /**
   * Invoke `callbackFn` for each entry.
   *
   * @example
   * ```ts
   * formData.forEach()
   * ```
   * @since 0.0.0-alpha.14
   */
  forEach(callbackFn: (value: FormDataEntryValue, key: string, parent: FormData) => void, thisArg?: any): void;
  /**
   * Default `[name, value]` iterator.
   *
   * @example
   * ```ts
   * for (const entry of formData) console.log(entry);
   * ```
   * @since 0.0.0-alpha.14
   */
  [Symbol.iterator](): IterableIterator<[string, FormDataEntryValue]>;
}

/** Constructor interface for `FormData`. @since 0.0.0-alpha.14 */
interface FormDataConstructor {
  /**
   * Construct a new `FormData` instance.
   *
   * @example
   * ```ts
   * const item = new FormData();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): FormData;
  readonly prototype: FormData;
}

/** Standard WebIDL `DOMException` error instance. @since 0.0.0-alpha.14 */
interface DOMException extends Error {
  /** Legacy numeric WebIDL exception code. @since 0.0.0-alpha.14 */
  readonly code: number;
  /** Exception name (e.g. `"AbortError"` or `"DataCloneError"`). @since 0.0.0-alpha.14 */
  readonly name: string;
}

/** Constructor interface for `DOMException`. @since 0.0.0-alpha.14 */
interface DOMExceptionConstructor {
  /**
   * Construct a new `DOMException` instance.
   *
   * @example
   * ```ts
   * const item = new DOMException();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (message?: string, name?: string): DOMException;
  readonly prototype: DOMException;
}

/** Initialization options accepted by `new Event(type, init)`. @since 0.0.0-alpha.14 */
interface EventInit {
  /** Whether the event bubbles up through ancestor targets. @since 0.0.0-alpha.14 */
  bubbles?: boolean;
  /** Whether `preventDefault()` can cancel the event. @since 0.0.0-alpha.14 */
  cancelable?: boolean;
  /** Whether the event crosses shadow boundaries. @since 0.0.0-alpha.14 */
  composed?: boolean;
}

/** DOM-style event instance dispatched through `EventTarget`. @since 0.0.0-alpha.14 */
interface Event {
  /** Whether the event bubbles. @since 0.0.0-alpha.14 */
  readonly bubbles: boolean;
  /** Whether `stopPropagation()` was invoked. @since 0.0.0-alpha.14 */
  cancelBubble: boolean;
  /** Whether `preventDefault()` can cancel the event. @since 0.0.0-alpha.14 */
  readonly cancelable: boolean;
  /** Whether the event is composed. @since 0.0.0-alpha.14 */
  readonly composed: boolean;
  /** Target currently handling the event during dispatch, or `null`. @since 0.0.0-alpha.14 */
  readonly currentTarget: EventTarget | null;
  /** Whether `preventDefault()` was invoked on a cancelable event. @since 0.0.0-alpha.14 */
  readonly defaultPrevented: boolean;
  /** Current dispatch phase (`NONE`, `AT_TARGET`). @since 0.0.0-alpha.14 */
  readonly eventPhase: number;
  /** Always `false` for script-constructed events. @since 0.0.0-alpha.14 */
  readonly isTrusted: boolean;
  /** Legacy negation of `defaultPrevented`. @since 0.0.0-alpha.14 */
  returnValue: boolean;
  /** Event target that initiated dispatch, or `null`. @since 0.0.0-alpha.14 */
  readonly target: EventTarget | null;
  /** Event creation timestamp in milliseconds. @since 0.0.0-alpha.14 */
  readonly timeStamp: number;
  /** Event type name. @since 0.0.0-alpha.14 */
  readonly type: string;
  /**
   * Return the propagation path for this event.
   *
   * @example
   * ```ts
   * event.composedPath()
   * ```
   * @since 0.0.0-alpha.14
   */
  composedPath(): EventTarget[];
  /**
   * Mark a cancelable event as default-prevented.
   *
   * @example
   * ```ts
   * event.preventDefault()
   * ```
   * @since 0.0.0-alpha.14
   */
  preventDefault(): void;
  /**
   * Stop propagation after the current listener target.
   *
   * @example
   * ```ts
   * event.stopPropagation()
   * ```
   * @since 0.0.0-alpha.14
   */
  stopPropagation(): void;
  /**
   * Stop any further listeners (including siblings on the same target).
   *
   * @example
   * ```ts
   * event.stopImmediatePropagation()
   * ```
   * @since 0.0.0-alpha.14
   */
  stopImmediatePropagation(): void;
}

/** Constructor interface for `Event`. @since 0.0.0-alpha.14 */
interface EventConstructor {
  /**
   * Construct a new `Event` instance.
   *
   * @example
   * ```ts
   * const item = new Event();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (type: string, eventInitDict?: EventInit): Event;
  readonly prototype: Event;
  readonly NONE: 0;
  readonly CAPTURING_PHASE: 1;
  readonly AT_TARGET: 2;
  readonly BUBBLING_PHASE: 3;
}

/** Initialization options accepted by `new CustomEvent(type, init)`. @since 0.0.0-alpha.14 */
interface CustomEventInit<T = any> extends EventInit {
  /** Custom payload exposed on `event.detail`. @since 0.0.0-alpha.14 */
  detail?: T;
}

/** Custom event carrying an arbitrary `detail` payload. @since 0.0.0-alpha.14 */
interface CustomEvent<T = any> extends Event {
  /** Event payload data (defaults to `null`). @since 0.0.0-alpha.14 */
  readonly detail: T;
}

/** Constructor interface for `CustomEvent`. @since 0.0.0-alpha.14 */
interface CustomEventConstructor {
  /**
   * Construct a new `CustomEvent` instance.
   *
   * @example
   * ```ts
   * const item = new CustomEvent();
   * ```
   * @since 0.0.0-alpha.14
   */
  new <T = any>(type: string, eventInitDict?: CustomEventInit<T>): CustomEvent<T>;
  readonly prototype: CustomEvent;
}


/** Initialization options accepted by `new MessageEvent(type, init)`. @since 0.0.0-alpha.23 */
interface MessageEventInit extends EventInit {
  /** Event payload data (defaults to `null`). @since 0.0.0-alpha.23 */
  data?: any;
  /** Origin of the message sender (defaults to `""`). @since 0.0.0-alpha.23 */
  origin?: string;
  /** Identifier of the last event that produced this one (defaults to `""`). @since 0.0.0-alpha.23 */
  lastEventId?: string;
  /** Source port of the message (defaults to `null`). @since 0.0.0-alpha.23 */
  source?: MessagePort | null;
  /** Ports transferred with the message (defaults to `[]`). @since 0.0.0-alpha.23 */
  ports?: MessagePort[];
}

/** Event carrying a message payload from a port or channel. @since 0.0.0-alpha.23 */
interface MessageEvent extends Event {
  /** Event payload data (defaults to `null`). @since 0.0.0-alpha.23 */
  readonly data: any;
  /** Origin of the message sender. @since 0.0.0-alpha.23 */
  readonly origin: string;
  /** Identifier of the last event that produced this one. @since 0.0.0-alpha.23 */
  readonly lastEventId: string;
  /** Source port of the message, if any. @since 0.0.0-alpha.23 */
  readonly source: MessagePort | null;
  /** Ports transferred with the message. @since 0.0.0-alpha.23 */
  readonly ports: ReadonlyArray<MessagePort>;
}

/** Constructor interface for `MessageEvent`. @since 0.0.0-alpha.23 */
interface MessageEventConstructor {
  /**
   * Construct a new `MessageEvent` instance.
   *
   * @example
   * ```ts
   * const item = new MessageEvent("message");
   * ```
   * @since 0.0.0-alpha.23
   */
  new (type: string, eventInitDict?: MessageEventInit): MessageEvent;
  readonly prototype: MessageEvent;
}

/** Initialization options accepted by `new ErrorEvent(type, init)`. @since 0.0.0-alpha.23 */
interface ErrorEventInit extends EventInit {
  /** Human-readable error message (defaults to `""`). @since 0.0.0-alpha.23 */
  message?: string;
  /** Source file that raised the error (defaults to `""`). @since 0.0.0-alpha.23 */
  filename?: string;
  /** Line number that raised the error (unsigned long, defaults to `0`). @since 0.0.0-alpha.23 */
  lineno?: number;
  /** Column number that raised the error (unsigned long, defaults to `0`). @since 0.0.0-alpha.23 */
  colno?: number;
  /** Thrown value associated with the event (defaults to `null`). @since 0.0.0-alpha.23 */
  error?: any;
}

/** Error event carrying message, location, and thrown-value fields. @since 0.0.0-alpha.23 */
interface ErrorEvent extends Event {
  /** Human-readable error message. @since 0.0.0-alpha.23 */
  readonly message: string;
  /** Source file that raised the error. @since 0.0.0-alpha.23 */
  readonly filename: string;
  /** Line number that raised the error. @since 0.0.0-alpha.23 */
  readonly lineno: number;
  /** Column number that raised the error. @since 0.0.0-alpha.23 */
  readonly colno: number;
  /** Thrown value associated with the event. @since 0.0.0-alpha.23 */
  readonly error: any;
}

/** Constructor interface for `ErrorEvent`. @since 0.0.0-alpha.23 */
interface ErrorEventConstructor {
  /**
   * Construct a new `ErrorEvent` instance.
   *
   * @example
   * ```ts
   * const item = new ErrorEvent("error", { message: "boom" });
   * ```
   * @since 0.0.0-alpha.23
   */
  new (type: string, eventInitDict?: ErrorEventInit): ErrorEvent;
  readonly prototype: ErrorEvent;
}

/** Initialization options accepted by `new CloseEvent(type, init)`. @since 0.0.0-alpha.23 */
interface CloseEventInit extends EventInit {
  /** Whether the connection closed cleanly (defaults to `false`). @since 0.0.0-alpha.23 */
  wasClean?: boolean;
  /** Close code (unsigned short, defaults to `0`). @since 0.0.0-alpha.23 */
  code?: number;
  /** Human-readable close reason (defaults to `""`). @since 0.0.0-alpha.23 */
  reason?: string;
}

/** Event dispatched when a connection closes. @since 0.0.0-alpha.23 */
interface CloseEvent extends Event {
  /** Whether the connection closed cleanly. @since 0.0.0-alpha.23 */
  readonly wasClean: boolean;
  /** Close code. @since 0.0.0-alpha.23 */
  readonly code: number;
  /** Human-readable close reason. @since 0.0.0-alpha.23 */
  readonly reason: string;
}

/** Constructor interface for `CloseEvent`. @since 0.0.0-alpha.23 */
interface CloseEventConstructor {
  /**
   * Construct a new `CloseEvent` instance.
   *
   * @example
   * ```ts
   * const item = new CloseEvent("close", { code: 1000, reason: "done" });
   * ```
   * @since 0.0.0-alpha.23
   */
  new (type: string, eventInitDict?: CloseEventInit): CloseEvent;
  readonly prototype: CloseEvent;
}

/** WHATWG / WinterTC `WebSocket` client connection. @since 0.0.0-alpha.24 */
interface WebSocket extends EventTarget {
  /**
   * Serialized WebSocket URL (`ws:` or `wss:`).
   *
   * @example
   * ```ts
   * const socket = new WebSocket("ws://127.0.0.1:8080/chat");
   * console.log(socket.url);
   * ```
   * @since 0.0.0-alpha.24
   */
  readonly url: string;
  /** Connection state (`CONNECTING`, `OPEN`, `CLOSING`, or `CLOSED`). @since 0.0.0-alpha.24 */
  readonly readyState: number;
  /** Bytes queued via `send()` but not yet flushed to the socket. @since 0.0.0-alpha.24 */
  readonly bufferedAmount: number;
  /** Negotiated extensions (always `""`; no permessage-deflate is offered). @since 0.0.0-alpha.24 */
  readonly extensions: string;
  /** Server-negotiated subprotocol (`""` until the handshake selects one). @since 0.0.0-alpha.24 */
  readonly protocol: string;
  /**
   * Binary message representation: `"blob"` (default) or `"arraybuffer"`.
   * Assigning any other value is silently ignored.
   * @since 0.0.0-alpha.24
   */
  binaryType: "blob" | "arraybuffer";
  /** `open` event handler. @since 0.0.0-alpha.24 */
  onopen: ((this: WebSocket, ev: Event) => any) | null;
  /** `message` event handler. @since 0.0.0-alpha.24 */
  onmessage: ((this: WebSocket, ev: MessageEvent) => any) | null;
  /** `error` event handler. @since 0.0.0-alpha.24 */
  onerror: ((this: WebSocket, ev: ErrorEvent) => any) | null;
  /** `close` event handler. @since 0.0.0-alpha.24 */
  onclose: ((this: WebSocket, ev: CloseEvent) => any) | null;
  /**
   * Send a text or binary message. Throws `InvalidStateError` while
   * `CONNECTING`; client frames are always masked per RFC 6455.
   *
   * @example
   * ```ts
   * socket.send("hello");
   * ```
   * @since 0.0.0-alpha.24
   */
  send(data: string | Blob | ArrayBuffer | ArrayBufferView): void;
  /**
   * Begin the closing handshake. `code` must be `1000` or `3000..=4999`
   * and `reason` must encode to at most 123 UTF-8 bytes.
   *
   * @example
   * ```ts
   * socket.close(1000, "done");
   * ```
   * @since 0.0.0-alpha.24
   */
  close(code?: number, reason?: string): void;
  readonly CONNECTING: 0;
  readonly OPEN: 1;
  readonly CLOSING: 2;
  readonly CLOSED: 3;
}

/** Constructor interface for `WebSocket`. @since 0.0.0-alpha.24 */
interface WebSocketConstructor {
  /**
   * Construct a new `WebSocket` and start its RFC 6455 handshake.
   *
   * @example
   * ```ts
   * const socket = new WebSocket("ws://127.0.0.1:8080/chat", ["chat"]);
   * ```
   * @since 0.0.0-alpha.24
   */
  new (url: string | URL, protocols?: string | string[]): WebSocket;
  readonly prototype: WebSocket;
  readonly CONNECTING: 0;
  readonly OPEN: 1;
  readonly CLOSING: 2;
  readonly CLOSED: 3;
}

/** Event listener function or object implementing `handleEvent()`. @since 0.0.0-alpha.14 */
type EventListener = ((evt: Event) => void) | { handleEvent(object: Event): void };

/** Options accepted by `EventTarget.removeEventListener()`. @since 0.0.0-alpha.14 */
interface EventListenerOptions {
  /** Match capturing listener registrations. @since 0.0.0-alpha.14 */
  capture?: boolean;
}

/** Options accepted by `EventTarget.addEventListener()`. @since 0.0.0-alpha.14 */
interface AddEventListenerOptions extends EventListenerOptions {
  /** Automatically remove the listener after its first invocation. @since 0.0.0-alpha.14 */
  once?: boolean;
  /** Passive flag accepted for Web compatibility. @since 0.0.0-alpha.14 */
  passive?: boolean;
  /** Abort signal removing the listener automatically when aborted. @since 0.0.0-alpha.14 */
  signal?: AbortSignal;
}

/** DOM-compatible event emitter supporting listener registration and dispatch. @since 0.0.0-alpha.14 */
interface EventTarget {
  /**
   * Register an event listener for `type`.
   *
   * @example
   * ```ts
   * eventTarget.addEventListener()
   * ```
   * @since 0.0.0-alpha.14
   */
  addEventListener(type: string, listener: EventListener | null, options?: boolean | AddEventListenerOptions): void;
  /**
   * Unregister a previously registered listener for `type`.
   *
   * @example
   * ```ts
   * eventTarget.removeEventListener()
   * ```
   * @since 0.0.0-alpha.14
   */
  removeEventListener(type: string, listener: EventListener | null, options?: boolean | EventListenerOptions): void;
  /**
   * Dispatch `event` synchronously to registered listeners.
   *
   * @example
   * ```ts
   * eventTarget.dispatchEvent()
   * ```
   * @since 0.0.0-alpha.14
   */
  dispatchEvent(event: Event): boolean;
}

/** Constructor interface for `EventTarget`. @since 0.0.0-alpha.14 */
interface EventTargetConstructor {
  /**
   * Construct a new `EventTarget` instance.
   *
   * @example
   * ```ts
   * const item = new EventTarget();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): EventTarget;
  readonly prototype: EventTarget;
}

/** Cancellation token emitted by `AbortController` or `AbortSignal` factories. @since 0.0.0-alpha.14 */
interface AbortSignal extends EventTarget {
  /** `true` once cancellation has been signaled. @since 0.0.0-alpha.14 */
  readonly aborted: boolean;
  /** Optional abort reason value set when aborted. @since 0.0.0-alpha.14 */
  readonly reason: unknown;
  /** Event handler property invoked on `"abort"`. @since 0.0.0-alpha.14 */
  onabort: ((this: AbortSignal, ev: Event) => any) | null;
  /**
   * Throw `this.reason` synchronously if already aborted.
   *
   * @example
   * ```ts
   * abortSignal.throwIfAborted()
   * ```
   * @since 0.0.0-alpha.14
   */
  throwIfAborted(): void;
}

/** Constructor and static helpers for `AbortSignal`. @since 0.0.0-alpha.14 */
interface AbortSignalConstructor {
  /**
   * Construct a new `AbortSignal` instance.
   *
   * @example
   * ```ts
   * const item = new AbortSignal();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): AbortSignal;
  readonly prototype: AbortSignal;
  /**
   * Return an already-aborted `AbortSignal` with optional `reason`.
   *
   * @example
   * ```ts
   * AbortSignal.abort()
   * ```
   * @since 0.0.0-alpha.14
   */
  abort(reason?: unknown): AbortSignal;
  /**
   * Return an `AbortSignal` that aborts after `milliseconds` with `TimeoutError`.
   *
   * @example
   * ```ts
   * AbortSignal.timeout()
   * ```
   * @since 0.0.0-alpha.14
   */
  timeout(milliseconds: number): AbortSignal;
  /**
   * Return an `AbortSignal` that aborts when any signal in `signals` aborts.
   *
   * @example
   * ```ts
   * AbortSignal.any()
   * ```
   * @since 0.0.0-alpha.14
   */
  any(signals: Iterable<AbortSignal>): AbortSignal;
}

/** Controller owning one cancellable `AbortSignal`. @since 0.0.0-alpha.14 */
interface AbortController {
  /** Associated `AbortSignal` instance. @since 0.0.0-alpha.14 */
  readonly signal: AbortSignal;
  /**
   * Trigger abort on `this.signal` with an optional `reason`.
   *
   * @example
   * ```ts
   * abortController.abort()
   * ```
   * @since 0.0.0-alpha.14
   */
  abort(reason?: unknown): void;
}

/** Constructor interface for `AbortController`. @since 0.0.0-alpha.14 */
interface AbortControllerConstructor {
  /**
   * Construct a new `AbortController` instance.
   *
   * @example
   * ```ts
   * const item = new AbortController();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): AbortController;
  readonly prototype: AbortController;
}

/** Event delivered to `MessagePort` and `BroadcastChannel` message handlers. @since 0.0.0-alpha.14 */
interface VaelChannelMessageEvent {
  readonly data: unknown;
  readonly ports: readonly MessagePort[];
}

/**
 * One endpoint of an in-isolate or host-backed `MessageChannel`.
 *
 * Direct construction via `new MessagePort()` throws `TypeError: Illegal constructor`;
 * obtain connected endpoints from `new MessageChannel()` or worker transport,
 * and close both endpoints (`port1.close()` and `port2.close()`) when finished.
 *
 * Per-port outbound queues hold at most 1,024 messages or 16 MiB, and
 * structured clones are bounded to 64 MiB, 65,536 nodes, and depth 128
 * (`SharedArrayBuffer` is unsupported). In-isolate `MessagePort` transfer works
 * on both engines; cross-thread `MessagePort` transfer across `Worker` threads
 * works on `vjs-lite` and is rejected on `vjs`.
 *
 * @since 0.0.0-alpha.14
 */
interface MessagePort {
  onmessage: ((event: VaelChannelMessageEvent) => void) | null;
  onmessageerror: ((event: unknown) => void) | null;
  onclose: ((event: unknown) => void) | null;
  /**
   * Post a structured-cloned value to the paired endpoint.
   *
   * Enforces the 1,024-message / 16 MiB per-port queue limit and 64 MiB /
   * 65,536-node / 128-depth clone bounds (`ERR_WORKER_MESSAGE_QUEUE_FULL` or
   * `DataCloneError`).
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => {
   *   port2.onmessage = (event) => { console.log(event.data); resolve(); };
   * });
   * port1.postMessage("ping");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  postMessage(value: unknown, transferList?: unknown[]): void;
  /**
   * Begin dispatching queued messages asynchronously.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => {
   *   port2.addEventListener("message", (event) => { console.log(event.data); resolve(); });
   * });
   * port2.start();
   * port1.postMessage("ready");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  start(): void;
  /**
   * Close this endpoint and mark it inactive. Always close both `port1` and
   * `port2` when done.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  close(): void;
  /**
   * Mark this endpoint as keeping the event loop active.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * port1.ref();
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  ref(): this;
  /**
   * Mark this endpoint as not keeping the event loop active independently.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * port1.unref();
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  unref(): this;
  /**
   * Report whether this endpoint is currently ref'd.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * console.log(port1.hasRef());
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  hasRef(): boolean;
  /**
   * Register a Web-style event listener on this port.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => {
   *   port2.addEventListener("message", (event) => { console.log(event.data); resolve(); });
   * });
   * port2.start();
   * port1.postMessage("hi");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  addEventListener(type: string, listener: (event: any) => void): void;
  /**
   * Remove a previously registered Web-style event listener.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const onMsg = (_event: any) => {};
   * port1.addEventListener("message", onMsg);
   * port1.start();
   * port1.removeEventListener("message", onMsg);
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  removeEventListener(type: string, listener: (event: any) => void): void;
  /**
   * Register a Node `EventEmitter` listener on this port.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => {
   *   port2.on("message", (value) => { console.log(value); resolve(); });
   * });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  on(type: string, listener: (...args: any[]) => void): this;
  /**
   * Alias for `on()`.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * port1.addListener("close", () => console.log("closed"));
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  addListener(type: string, listener: (...args: any[]) => void): this;
  /**
   * Register a one-shot `EventEmitter` listener on this port.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => {
   *   port2.once("message", (value) => { console.log(value); resolve(); });
   * });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  once(type: string, listener: (...args: any[]) => void): this;
  /**
   * Remove an `EventEmitter` listener registered with `on()` or `once()`.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const fn = () => {};
   * port1.on("close", fn).removeListener("close", fn);
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  removeListener(type: string, listener: (...args: any[]) => void): this;
  /**
   * Alias for `removeListener()`.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const fn = () => {};
   * port1.on("close", fn).off("close", fn);
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  off(type: string, listener: (...args: any[]) => void): this;
  /**
   * Synchronously emit an event to registered `EventEmitter` listeners.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * port1.on("message", (value) => console.log(value));
   * port1.emit("message", "local");
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  emit(type: string, ...args: any[]): boolean;
}

/**
 * Constructor interface for `MessagePort`.
 *
 * Non-constructible directly (`new MessagePort()` throws `TypeError: Illegal constructor`);
 * obtain connected ports from `new MessageChannel()` or worker transport and
 * close both endpoints when finished.
 *
 * @since 0.0.0-alpha.14
 */
interface MessagePortConstructor {
  /**
   * Prototype object for `MessagePort`. Obtain connected endpoints from
   * `new MessageChannel()` or worker transport and close both endpoints when done.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  readonly prototype: MessagePort;
}

/**
 * Paired `port1` / `port2` asynchronous messaging channel.
 *
 * Callers own both endpoints and must call `port1.close()` and `port2.close()`
 * when finished. Queue bounds: 1,024 messages / 16 MiB per port (64 MiB tree
 * pool on Lite host bridge); clone bounds: 64 MiB / 65,536 nodes / 128 depth.
 * In-isolate `MessagePort` transfer works on both engines; cross-thread
 * `MessagePort` transfer works on `vjs-lite` and is rejected on `vjs`.
 *
 * @since 0.0.0-alpha.14
 */
interface MessageChannel {
  readonly port1: MessagePort;
  readonly port2: MessagePort;
}

/** Constructor interface for `MessageChannel`. @since 0.0.0-alpha.14 */
interface MessageChannelConstructor {
  /**
   * Create a new `MessageChannel` with paired `port1` and `port2`.
   *
   * Callers own both endpoints and should close both `port1` and `port2` when done.
   *
   * @example
   * ```ts
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): MessageChannel;
  readonly prototype: MessageChannel;
}

/**
 * Isolate-local named broadcast messaging channel.
 *
 * Never crosses worker threads. Isolate-wide caps: 256 subscribers per name,
 * 1,024 distinct active names, 4,096 total open channels, 16 MiB aggregate
 * stored channel name bytes, 1,024 pending tasks, and 16 MiB pending bytes
 * (`ERR_WORKER_MESSAGE_QUEUE_FULL` when exceeded); structured clone bounds are
 * 64 MiB / 65,536 nodes / 128 depth. Call `close()` when finished to release
 * channel and name capacity.
 *
 * @since 0.0.0-alpha.14
 */
interface BroadcastChannel {
  readonly name: string;
  onmessage: ((event: VaelChannelMessageEvent) => void) | null;
  onmessageerror: ((event: unknown) => void) | null;
  /**
   * Broadcast a structured-cloned payload to open peer channels with the same name.
   *
   * @example
   * ```ts
   * const bc = new BroadcastChannel("updates");
   * const peer = new BroadcastChannel("updates");
   * const received = new Promise<void>((resolve) => {
   *   peer.onmessage = (event) => { console.log(event.data); resolve(); };
   * });
   * bc.postMessage({ ok: true });
   * await received;
   * peer.close();
   * bc.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  postMessage(value: unknown): void;
  /**
   * Register a Web-style listener on this broadcast channel.
   *
   * @example
   * ```ts
   * const bc = new BroadcastChannel("updates");
   * const peer = new BroadcastChannel("updates");
   * const received = new Promise<void>((resolve) => {
   *   bc.addEventListener("message", (event) => { console.log(event.data); resolve(); });
   * });
   * peer.postMessage("hello");
   * await received;
   * peer.close();
   * bc.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  addEventListener(type: string, listener: (event: any) => void): void;
  /**
   * Remove a previously registered listener from this broadcast channel.
   *
   * @example
   * ```ts
   * const bc = new BroadcastChannel("updates");
   * const onMsg = (_event: any) => {};
   * bc.addEventListener("message", onMsg);
   * bc.removeEventListener("message", onMsg);
   * const peer = new BroadcastChannel("updates");
   * const received = new Promise<void>((resolve) => { bc.onmessage = () => resolve(); });
   * peer.postMessage("hello");
   * await received;
   * peer.close();
   * bc.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  removeEventListener(type: string, listener: (event: any) => void): void;
  /**
   * Detach this subscriber from the named broadcast channel.
   *
   * @example
   * ```ts
   * const bc = new BroadcastChannel("updates");
   * const peer = new BroadcastChannel("updates");
   * const received = new Promise<void>((resolve) => { bc.onmessage = () => resolve(); });
   * peer.postMessage("hello");
   * await received;
   * peer.close();
   * bc.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  close(): void;
  /**
   * Keep the event loop active while open (returns `this`).
   *
   * @example
   * ```ts
   * const bc = new BroadcastChannel("updates").ref();
   * const peer = new BroadcastChannel("updates");
   * const received = new Promise<void>((resolve) => { bc.onmessage = () => resolve(); });
   * peer.postMessage("hello");
   * await received;
   * peer.close();
   * bc.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  ref(): this;
  /**
   * Allow the event loop to exit independently of this channel (returns `this`).
   *
   * @example
   * ```ts
   * const bc = new BroadcastChannel("updates").unref();
   * const peer = new BroadcastChannel("updates");
   * const received = new Promise<void>((resolve) => { bc.onmessage = () => resolve(); });
   * peer.postMessage("hello");
   * await received;
   * peer.close();
   * bc.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  unref(): this;
}

/** Constructor interface for `BroadcastChannel`. @since 0.0.0-alpha.14 */
interface BroadcastChannelConstructor {
  /**
   * Subscribe to an isolate-local broadcast channel identified by `name`.
   *
   * @example
   * ```ts
   * const bc = new BroadcastChannel("updates");
   * const peer = new BroadcastChannel("updates");
   * const received = new Promise<void>((resolve) => { bc.onmessage = () => resolve(); });
   * peer.postMessage("hello");
   * await received;
   * peer.close();
   * bc.close();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (name: string): BroadcastChannel;
  readonly prototype: BroadcastChannel;
}

/** Transfer options accepted by `structuredClone(value, options)`. @since 0.0.0-alpha.14 */
interface StructuredSerializeOptions {
  /** Iterable of `ArrayBuffer` objects whose ownership should transfer into the clone. @since 0.0.0-alpha.14 */
  transfer?: Iterable<ArrayBuffer>;
}

/** Timer handle returned by `setTimeout()` and `setInterval()`. @since 0.0.0-alpha.14 */
interface VaelTimerHandle {
  /**
   * Keep the event loop active while this timer remains pending.
   *
   * @example
   * ```ts
   * vaelTimerHandle.ref()
   * ```
   * @since 0.0.0-alpha.14
   */
  ref(): this;
  /**
   * Allow the event loop to exit even if this timer remains pending.
   *
   * @example
   * ```ts
   * vaelTimerHandle.unref()
   * ```
   * @since 0.0.0-alpha.14
   */
  unref(): this;
  /**
   * Return `true` when `ref()` is currently active.
   *
   * @example
   * ```ts
   * vaelTimerHandle.hasRef()
   * ```
   * @since 0.0.0-alpha.14
   */
  hasRef(): boolean;
  /**
   * Reset the timer delay.
   *
   * @example
   * ```ts
   * vaelTimerHandle.refresh()
   * ```
   * @since 0.0.0-alpha.14
   */
  refresh(): this;
}

/** Runtime identity and parallelism information exposed on `globalThis.navigator`. @since 0.0.0-alpha.23 */
interface Navigator {
  /** Runtime agent string (`"VaelJS/<version>"`). @since 0.0.0-alpha.23 */
  readonly userAgent: string;
  /** Logical CPU count available to this runtime (positive integer). @since 0.0.0-alpha.23 */
  readonly hardwareConcurrency: number;
  /** Preferred language (`"en-US"`). @since 0.0.0-alpha.23 */
  readonly language: string;
  /** Preferred languages (`["en-US"]`, frozen). @since 0.0.0-alpha.23 */
  readonly languages: readonly string[];
  /** `Object.prototype.toString` tag (`"Navigator"`). @since 0.0.0-alpha.23 */
  readonly [Symbol.toStringTag]: "Navigator";
}

/** Constructor interface for `Navigator`. Non-constructible directly; accessed via `globalThis.navigator`. @since 0.0.0-alpha.23 */
interface NavigatorConstructor {
  /**
   * Prototype object for `globalThis.navigator`.
   *
   * @example
   * ```ts
   * console.log(navigator instanceof Navigator);
   * ```
   * @since 0.0.0-alpha.23
   */
  readonly prototype: Navigator;
}

/** Performance timeline entry record. @since 0.0.0-alpha.14 */
interface PerformanceEntry {
  /** Duration in milliseconds. @since 0.0.0-alpha.14 */
  readonly duration: number;
  /** Entry category (`"mark"` or `"measure"`). @since 0.0.0-alpha.14 */
  readonly entryType: string;
  /** Entry name. @since 0.0.0-alpha.14 */
  readonly name: string;
  /** Start timestamp in milliseconds. @since 0.0.0-alpha.14 */
  readonly startTime: number;
  /**
   * Serialize entry fields to a plain JSON object.
   *
   * @example
   * ```ts
   * performanceEntry.toJSON()
   * ```
   * @since 0.0.0-alpha.14
   */
  toJSON(): Record<string, unknown>;
}

/** Constructor interface for `PerformanceEntry`. @since 0.0.0-alpha.14 */
interface PerformanceEntryConstructor {
  /**
   * Construct a new `PerformanceEntry` instance.
   *
   * @example
   * ```ts
   * const item = new PerformanceEntry();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): PerformanceEntry;
  readonly prototype: PerformanceEntry;
}

/** Options accepted by `performance.mark()` and `new PerformanceMark()`. @since 0.0.0-alpha.14 */
interface PerformanceMarkOptions {
  /** Metadata attached to the mark entry. @since 0.0.0-alpha.14 */
  detail?: unknown;
  /** Custom timestamp in milliseconds. @since 0.0.0-alpha.14 */
  startTime?: number;
}

/** Named high-resolution timestamp mark entry. @since 0.0.0-alpha.14 */
interface PerformanceMark extends PerformanceEntry {
  /** Custom metadata attached to this mark. @since 0.0.0-alpha.14 */
  readonly detail: unknown;
}

/** Constructor interface for `PerformanceMark`. @since 0.0.0-alpha.14 */
interface PerformanceMarkConstructor {
  /**
   * Construct a new `PerformanceMark` instance.
   *
   * @example
   * ```ts
   * const item = new PerformanceMark();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (markName: string, markOptions?: PerformanceMarkOptions): PerformanceMark;
  readonly prototype: PerformanceMark;
}

/** Options accepted by `performance.measure()`. @since 0.0.0-alpha.14 */
interface PerformanceMeasureOptions {
  /** Metadata attached to the measure entry. @since 0.0.0-alpha.14 */
  detail?: unknown;
  /** Explicit duration in milliseconds. @since 0.0.0-alpha.14 */
  duration?: number;
  /** End mark name or timestamp. @since 0.0.0-alpha.14 */
  end?: number | string;
  /** Start mark name or timestamp. @since 0.0.0-alpha.14 */
  start?: number | string;
}

/** Measured span between two marks or timestamps. @since 0.0.0-alpha.14 */
interface PerformanceMeasure extends PerformanceEntry {
  /** Custom metadata attached to this measure. @since 0.0.0-alpha.14 */
  readonly detail: unknown;
}

/** Constructor interface for `PerformanceMeasure`. @since 0.0.0-alpha.14 */
interface PerformanceMeasureConstructor {
  /**
   * Construct a new `PerformanceMeasure` instance.
   *
   * @example
   * ```ts
   * const item = new PerformanceMeasure();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (): PerformanceMeasure;
  readonly prototype: PerformanceMeasure;
}

/** Batch of observed performance entries delivered to `PerformanceObserver`. @since 0.0.0-alpha.14 */
interface PerformanceObserverEntryList {
  /**
   * Return all entries in this batch.
   *
   * @example
   * ```ts
   * performanceObserverEntryList.getEntries()
   * ```
   * @since 0.0.0-alpha.14
   */
  getEntries(): PerformanceEntry[];
  /**
   * Return entries matching `name` and optional `type`.
   *
   * @example
   * ```ts
   * performanceObserverEntryList.getEntriesByName()
   * ```
   * @since 0.0.0-alpha.14
   */
  getEntriesByName(name: string, type?: string): PerformanceEntry[];
  /**
   * Return entries matching `type`.
   *
   * @example
   * ```ts
   * performanceObserverEntryList.getEntriesByType()
   * ```
   * @since 0.0.0-alpha.14
   */
  getEntriesByType(type: string): PerformanceEntry[];
}

/** Callback invoked by `PerformanceObserver` when new entries arrive. @since 0.0.0-alpha.14 */
type PerformanceObserverCallback = (list: PerformanceObserverEntryList, observer: PerformanceObserver) => void;

/** Subscription options accepted by `PerformanceObserver.observe()`. @since 0.0.0-alpha.14 */
interface PerformanceObserverInit {
  /** Whether already-buffered entries should be delivered immediately. @since 0.0.0-alpha.14 */
  buffered?: boolean;
  /** List of entry types to observe (e.g. `["mark", "measure"]`). @since 0.0.0-alpha.14 */
  entryTypes?: readonly string[];
  /** Single entry type to observe. @since 0.0.0-alpha.14 */
  type?: string;
}

/** Observer subscribed to high-resolution performance timeline entries. @since 0.0.0-alpha.14 */
interface PerformanceObserver {
  /**
   * Start observing specified performance entry types.
   *
   * @example
   * ```ts
   * performanceObserver.observe()
   * ```
   * @since 0.0.0-alpha.14
   */
  observe(options: PerformanceObserverInit): void;
  /**
   * Stop receiving entries.
   *
   * @example
   * ```ts
   * performanceObserver.disconnect()
   * ```
   * @since 0.0.0-alpha.14
   */
  disconnect(): void;
  /**
   * Drain and return queued entries immediately.
   *
   * @example
   * ```ts
   * performanceObserver.takeRecords()
   * ```
   * @since 0.0.0-alpha.14
   */
  takeRecords(): PerformanceEntry[];
}

/** Constructor interface for `PerformanceObserver`. @since 0.0.0-alpha.14 */
interface PerformanceObserverConstructor {
  /**
   * Construct a new `PerformanceObserver` instance.
   *
   * @example
   * ```ts
   * const item = new PerformanceObserver();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (callback: PerformanceObserverCallback): PerformanceObserver;
  readonly prototype: PerformanceObserver;
  /** Entry type strings supported by this runtime. @since 0.0.0-alpha.14 */
  readonly supportedEntryTypes?: readonly string[];
}

/** Constructor interface for `PerformanceObserverEntryList`. Non-constructible directly; delivered to `PerformanceObserver` callbacks. @since 0.0.0-alpha.23 */
interface PerformanceObserverEntryListConstructor {
  /**
   * Prototype object for entry batches delivered to `PerformanceObserver` callbacks.
   *
   * @example
   * ```ts
   * console.log(list instanceof PerformanceObserverEntryList);
   * ```
   * @since 0.0.0-alpha.23
   */
  readonly prototype: PerformanceObserverEntryList;
}

/** Resource timing entry recorded for fetched resources. @since 0.0.0-alpha.23 */
interface PerformanceResourceTiming extends PerformanceEntry {
  /** Type of initiator that started the fetch (for example `"fetch"`). @since 0.0.0-alpha.23 */
  readonly initiatorType: string;
  /** Delivery type of the fetched resource. @since 0.0.0-alpha.23 */
  readonly deliveryType: string;
  /** Protocol used to fetch the resource. @since 0.0.0-alpha.23 */
  readonly nextHopProtocol: string;
  /** Total transfer size in bytes. @since 0.0.0-alpha.23 */
  readonly transferSize: number;
  /** Encoded body size in bytes. @since 0.0.0-alpha.23 */
  readonly encodedBodySize: number;
  /** Decoded body size in bytes. @since 0.0.0-alpha.23 */
  readonly decodedBodySize: number;
  /** Server timing entries for the fetch. @since 0.0.0-alpha.23 */
  readonly serverTiming: readonly unknown[];
  /** Worker start timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly workerStart: number;
  /** Fetch start timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly fetchStart: number;
  /** DNS lookup start timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly domainLookupStart: number;
  /** DNS lookup end timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly domainLookupEnd: number;
  /** Connection start timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly connectStart: number;
  /** Connection end timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly connectEnd: number;
  /** Secure connection start timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly secureConnectionStart: number;
  /** Redirect start timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly redirectStart: number;
  /** Redirect end timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly redirectEnd: number;
  /** Request start timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly requestStart: number;
  /** Response start timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly responseStart: number;
  /** Response end timestamp in milliseconds. @since 0.0.0-alpha.23 */
  readonly responseEnd: number;
}

/** Constructor interface for `PerformanceResourceTiming`. Non-constructible directly; created by the performance timeline. @since 0.0.0-alpha.23 */
interface PerformanceResourceTimingConstructor {
  /**
   * Prototype object for resource timing entries.
   *
   * @example
   * ```ts
   * console.log(entry instanceof PerformanceResourceTiming);
   * ```
   * @since 0.0.0-alpha.23
   */
  readonly prototype: PerformanceResourceTiming;
}

/** High-resolution clock and User Timing timeline object on `globalThis.performance`. @since 0.0.0-alpha.14 */
interface VaelPerformance {
  /** Epoch time origin in milliseconds. @since 0.0.0-alpha.14 */
  readonly timeOrigin: number;
  /**
   * High-resolution monotonic clock in milliseconds since `timeOrigin`.
   *
   * @example
   * ```ts
   * vaelPerformance.now()
   * ```
   * @since 0.0.0-alpha.14
   */
  now(): number;
  /**
   * Create and record a named `PerformanceMark`.
   *
   * @example
   * ```ts
   * vaelPerformance.mark()
   * ```
   * @since 0.0.0-alpha.14
   */
  mark(markName: string, markOptions?: PerformanceMarkOptions): PerformanceMark;
  /**
   * Create and record a named `PerformanceMeasure`.
   *
   * @example
   * ```ts
   * vaelPerformance.measure()
   * ```
   * @since 0.0.0-alpha.14
   */
  measure(measureName: string, startOrMeasureOptions?: string | PerformanceMeasureOptions, endMark?: string): PerformanceMeasure;
  /**
   * Remove recorded marks matching `markName`, or all marks when omitted.
   *
   * @example
   * ```ts
   * vaelPerformance.clearMarks()
   * ```
   * @since 0.0.0-alpha.14
   */
  clearMarks(markName?: string): void;
  /**
   * Remove recorded measures matching `measureName`, or all measures when omitted.
   *
   * @example
   * ```ts
   * vaelPerformance.clearMeasures()
   * ```
   * @since 0.0.0-alpha.14
   */
  clearMeasures(measureName?: string): void;
  /**
   * Return all recorded timeline entries.
   *
   * @example
   * ```ts
   * vaelPerformance.getEntries()
   * ```
   * @since 0.0.0-alpha.14
   */
  getEntries(): PerformanceEntry[];
  /**
   * Return recorded entries matching `name` and optional `type`.
   *
   * @example
   * ```ts
   * vaelPerformance.getEntriesByName()
   * ```
   * @since 0.0.0-alpha.14
   */
  getEntriesByName(name: string, type?: string): PerformanceEntry[];
  /**
   * Return recorded entries matching `type`.
   *
   * @example
   * ```ts
   * vaelPerformance.getEntriesByType()
   * ```
   * @since 0.0.0-alpha.14
   */
  getEntriesByType(type: string): PerformanceEntry[];
  /**
   * Serialize `timeOrigin` to JSON.
   *
   * @example
   * ```ts
   * vaelPerformance.toJSON()
   * ```
   * @since 0.0.0-alpha.14
   */
  toJSON(): { timeOrigin: number };
}

/** High-resolution clock and User Timing timeline object type. The `performance` global is its sole instance. @since 0.0.0-alpha.23 */
interface Performance extends VaelPerformance {}

/** Constructor interface for `Performance`. Non-constructible directly; accessed via `globalThis.performance`. @since 0.0.0-alpha.23 */
interface PerformanceConstructor {
  /**
   * Prototype object for `globalThis.performance`.
   *
   * @example
   * ```ts
   * console.log(performance instanceof Performance);
   * ```
   * @since 0.0.0-alpha.23
   */
  readonly prototype: Performance;
}

/** Header collection initializers accepted by `new Headers()`, `Request`, and `Response`. @since 0.0.0-alpha.14 */
type HeadersInit = Headers | readonly [string, string][] | Iterable<[string, string]> | Record<string, string>;

/** WHATWG case-insensitive HTTP header map supporting multi-value `Set-Cookie`. @since 0.0.0-alpha.14 */
interface Headers {
  /**
   * Append `value` for header `name`, preserving multiple `Set-Cookie` entries.
   *
   * @example
   * ```ts
   * headers.append()
   * ```
   * @since 0.0.0-alpha.14
   */
  append(name: string, value: string): void;
  /**
   * Remove header `name`.
   *
   * @example
   * ```ts
   * headers.delete()
   * ```
   * @since 0.0.0-alpha.14
   */
  delete(name: string): void;
  /**
   * Return combined comma-separated values for `name`, or `null` if absent.
   *
   * @example
   * ```ts
   * headers.get()
   * ```
   * @since 0.0.0-alpha.14
   */
  get(name: string): string | null;
  /**
   * Return all individual `"set-cookie"` header values in insertion order.
   *
   * @example
   * ```ts
   * headers.getSetCookie()
   * ```
   * @since 0.0.0-alpha.14
   */
  getSetCookie(): string[];
  /**
   * Return `true` if header `name` exists.
   *
   * @example
   * ```ts
   * headers.has()
   * ```
   * @since 0.0.0-alpha.14
   */
  has(name: string): boolean;
  /**
   * Replace header `name` with `value`.
   *
   * @example
   * ```ts
   * headers.set()
   * ```
   * @since 0.0.0-alpha.14
   */
  set(name: string, value: string): void;
  /**
   * Iterate over `[name, value]` entries.
   *
   * @example
   * ```ts
   * headers.entries()
   * ```
   * @since 0.0.0-alpha.14
   */
  entries(): IterableIterator<[string, string]>;
  /**
   * Iterate over lowercase header names.
   *
   * @example
   * ```ts
   * headers.keys()
   * ```
   * @since 0.0.0-alpha.14
   */
  keys(): IterableIterator<string>;
  /**
   * Iterate over header values.
   *
   * @example
   * ```ts
   * headers.values()
   * ```
   * @since 0.0.0-alpha.14
   */
  values(): IterableIterator<string>;
  /**
   * Invoke `callbackFn` once per header entry.
   *
   * @example
   * ```ts
   * headers.forEach()
   * ```
   * @since 0.0.0-alpha.14
   */
  forEach(callbackFn: (value: string, key: string, parent: Headers) => void, thisArg?: any): void;
  /**
   * Default `[name, value]` iterator.
   *
   * @example
   * ```ts
   * for (const entry of headers) console.log(entry);
   * ```
   * @since 0.0.0-alpha.14
   */
  [Symbol.iterator](): IterableIterator<[string, string]>;
}

/** Constructor interface for `Headers`. @since 0.0.0-alpha.14 */
interface HeadersConstructor {
  /**
   * Construct a new `Headers` instance.
   *
   * @example
   * ```ts
   * const item = new Headers();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (init?: HeadersInit): Headers;
  readonly prototype: Headers;
}

/** Request and response payload types supported by `Request`, `Response`, and `fetch()`. @since 0.0.0-alpha.14 */
type BodyInit =
  | string
  | ArrayBufferView
  | ArrayBuffer
  | Blob
  | FormData
  | URLSearchParams
  | ReadableStream<Uint8Array>;

/** HTTP redirect handling policy accepted by `Request` and `fetch()`. @since 0.0.0-alpha.14 */
type RequestRedirect = "follow" | "manual" | "error";

/** Input value accepted by `new Request(input, init)` and `fetch(input, init)`. @since 0.0.0-alpha.14 */
type RequestInfo = string | URL | Request;

/** Initialization options accepted by `new Request()` and `fetch()`. @since 0.0.0-alpha.14 */
interface RequestInit {
  /** HTTP method string (`GET`, `POST`, `PUT`, `DELETE`, `PATCH`, `HEAD`, `OPTIONS`). @since 0.0.0-alpha.14 */
  method?: string;
  /** Request headers. @since 0.0.0-alpha.14 */
  headers?: HeadersInit;
  /** Request payload body (disallowed for `GET` and `HEAD`). @since 0.0.0-alpha.14 */
  body?: BodyInit | null;
  /** Redirect handling mode (`"follow"`, `"manual"`, or `"error"`). @since 0.0.0-alpha.14 */
  redirect?: RequestRedirect;
  /** Cancellation signal aborting the request. @since 0.0.0-alpha.14 */
  signal?: AbortSignal | null;
}

/** WHATWG HTTP `Request` representation. @since 0.0.0-alpha.14 */
interface Request {
  /** Request URL string. @since 0.0.0-alpha.14 */
  readonly url: string;
  /** Normalized HTTP method name. @since 0.0.0-alpha.14 */
  readonly method: string;
  /** Associated `Headers` collection. @since 0.0.0-alpha.14 */
  readonly headers: Headers;
  /** Redirect handling policy. @since 0.0.0-alpha.14 */
  readonly redirect: RequestRedirect;
  /** Associated cancellation `AbortSignal`. @since 0.0.0-alpha.14 */
  readonly signal: AbortSignal;
  /** Request payload stream, or `null`. @since 0.0.0-alpha.14 */
  readonly body: ReadableStream<Uint8Array> | null;
  /** `true` once the body has been read. @since 0.0.0-alpha.14 */
  readonly bodyUsed: boolean;
  /**
   * Create an independent clone of this `Request`.
   *
   * @example
   * ```ts
   * request.clone()
   * ```
   * @since 0.0.0-alpha.14
   */
  clone(): Request;
  /**
   * Consume body bytes as an `ArrayBuffer`.
   *
   * @example
   * ```ts
   * request.arrayBuffer()
   * ```
   * @since 0.0.0-alpha.14
   */
  arrayBuffer(): Promise<ArrayBuffer>;
  /**
   * Consume body bytes as a `Uint8Array`.
   *
   * @example
   * ```ts
   * request.bytes()
   * ```
   * @since 0.0.0-alpha.14
   */
  bytes(): Promise<Uint8Array>;
  /**
   * Consume body bytes as a `Blob`.
   *
   * @example
   * ```ts
   * request.blob()
   * ```
   * @since 0.0.0-alpha.14
   */
  blob(): Promise<Blob>;
  /**
   * Consume body as parsed `FormData`.
   *
   * @example
   * ```ts
   * request.formData()
   * ```
   * @since 0.0.0-alpha.14
   */
  formData(): Promise<FormData>;
  /**
   * Consume body bytes decoded as UTF-8 text.
   *
   * @example
   * ```ts
   * request.text()
   * ```
   * @since 0.0.0-alpha.14
   */
  text(): Promise<string>;
  /**
   * Consume body bytes decoded and parsed as JSON.
   *
   * @example
   * ```ts
   * request.json()
   * ```
   * @since 0.0.0-alpha.14
   */
  json<T = any>(): Promise<T>;
}

/** Constructor interface for `Request`. @since 0.0.0-alpha.14 */
interface RequestConstructor {
  /**
   * Construct a new `Request` instance.
   *
   * @example
   * ```ts
   * const item = new Request();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (input: RequestInfo, init?: RequestInit): Request;
  readonly prototype: Request;
}

/** Response origin classification. @since 0.0.0-alpha.14 */
type ResponseType = "basic" | "default" | "error";

/** Initialization options accepted by `new Response(body, init)`. @since 0.0.0-alpha.14 */
interface ResponseInit {
  /** HTTP status code (`200..599`, default `200`). @since 0.0.0-alpha.14 */
  status?: number;
  /** HTTP status reason phrase. @since 0.0.0-alpha.14 */
  statusText?: string;
  /** Response headers. @since 0.0.0-alpha.14 */
  headers?: HeadersInit;
}

/** WHATWG HTTP `Response` representation. @since 0.0.0-alpha.14 */
interface Response {
  /** Response classification (`"basic"`, `"default"`, or `"error"`). @since 0.0.0-alpha.14 */
  readonly type: ResponseType;
  /** Final response URL after following redirects, or `""` on constructed responses. @since 0.0.0-alpha.14 */
  readonly url: string;
  /** `true` if one or more HTTP redirects were followed. @since 0.0.0-alpha.14 */
  readonly redirected: boolean;
  /** HTTP status code. @since 0.0.0-alpha.14 */
  readonly status: number;
  /** `true` when `status` is in `200..299`. @since 0.0.0-alpha.14 */
  readonly ok: boolean;
  /** HTTP status reason phrase. @since 0.0.0-alpha.14 */
  readonly statusText: string;
  /** Response `Headers` collection. @since 0.0.0-alpha.14 */
  readonly headers: Headers;
  /** Response body stream, or `null` for null-body responses. @since 0.0.0-alpha.14 */
  readonly body: ReadableStream<Uint8Array> | null;
  /** `true` once the body has been read or locked. @since 0.0.0-alpha.14 */
  readonly bodyUsed: boolean;
  /**
   * Create an independent clone of this `Response`.
   *
   * @example
   * ```ts
   * response.clone()
   * ```
   * @since 0.0.0-alpha.14
   */
  clone(): Response;
  /**
   * Consume body bytes as an `ArrayBuffer`.
   *
   * @example
   * ```ts
   * response.arrayBuffer()
   * ```
   * @since 0.0.0-alpha.14
   */
  arrayBuffer(): Promise<ArrayBuffer>;
  /**
   * Consume body bytes as a `Uint8Array`.
   *
   * @example
   * ```ts
   * response.bytes()
   * ```
   * @since 0.0.0-alpha.14
   */
  bytes(): Promise<Uint8Array>;
  /**
   * Consume body bytes as a `Blob`.
   *
   * @example
   * ```ts
   * response.blob()
   * ```
   * @since 0.0.0-alpha.14
   */
  blob(): Promise<Blob>;
  /**
   * Consume body as parsed `FormData`.
   *
   * @example
   * ```ts
   * response.formData()
   * ```
   * @since 0.0.0-alpha.14
   */
  formData(): Promise<FormData>;
  /**
   * Consume body bytes decoded as UTF-8 text.
   *
   * @example
   * ```ts
   * response.text()
   * ```
   * @since 0.0.0-alpha.14
   */
  text(): Promise<string>;
  /**
   * Consume body bytes decoded and parsed as JSON.
   *
   * @example
   * ```ts
   * response.json()
   * ```
   * @since 0.0.0-alpha.14
   */
  json<T = any>(): Promise<T>;
}

/** Constructor and static helpers for `Response`. @since 0.0.0-alpha.14 */
interface ResponseConstructor {
  /**
   * Construct a new `Response` instance.
   *
   * @example
   * ```ts
   * const item = new Response();
   * ```
   * @since 0.0.0-alpha.14
   */
  new (body?: BodyInit | null, init?: ResponseInit): Response;
  readonly prototype: Response;
  /**
   * Construct a JSON-encoded `Response` with `Content-Type: application/json`.
   *
   * @example
   * ```ts
   * Response.json()
   * ```
   * @since 0.0.0-alpha.14
   */
  json(data: unknown, init?: ResponseInit): Response;
  /**
   * Construct a redirect `Response` (`301`, `302`, `303`, `307`, or `308`).
   *
   * @example
   * ```ts
   * Response.redirect()
   * ```
   * @since 0.0.0-alpha.14
   */
  redirect(url: string | URL, status?: number): Response;
  /**
   * Construct a network-error `Response` (`status: 0`, `type: "error"`).
   *
   * @example
   * ```ts
   * Response.error()
   * ```
   * @since 0.0.0-alpha.14
   */
  error(): Response;
}

/** Web Streams constructor for `ReadableStream`. @since 0.0.0-alpha.14 */
declare const ReadableStream: ReadableStreamConstructor;
/** Web Streams controller constructor for `ReadableStreamDefaultController`. @since 0.0.0-alpha.14 */
declare const ReadableStreamDefaultController: ReadableStreamDefaultControllerConstructor;
/** Web Streams reader constructor for `ReadableStreamDefaultReader`. @since 0.0.0-alpha.14 */
declare const ReadableStreamDefaultReader: ReadableStreamDefaultReaderConstructor;
/** Pending BYOB read request constructor. @since 0.0.0-alpha.24 */
declare const ReadableStreamBYOBRequest: ReadableStreamBYOBRequestConstructor;
/** Web Streams constructor for `WritableStream`. @since 0.0.0-alpha.14 */
declare const WritableStream: WritableStreamConstructor;
/** Web Streams controller constructor for `WritableStreamDefaultController`. @since 0.0.0-alpha.14 */
declare const WritableStreamDefaultController: WritableStreamDefaultControllerConstructor;
/** Web Streams writer constructor for `WritableStreamDefaultWriter`. @since 0.0.0-alpha.14 */
declare const WritableStreamDefaultWriter: WritableStreamDefaultWriterConstructor;
/** Web Streams constructor for `TransformStream`. @since 0.0.0-alpha.14 */
declare const TransformStream: TransformStreamConstructor;
/** Web Streams controller constructor for `TransformStreamDefaultController`. @since 0.0.0-alpha.14 */
declare const TransformStreamDefaultController: TransformStreamDefaultControllerConstructor;
/** Web Streams constructor for `TextEncoderStream`. @since 0.0.0-alpha.23 */
declare const TextEncoderStream: TextEncoderStreamConstructor;
/** Web Streams constructor for `TextDecoderStream`. @since 0.0.0-alpha.23 */
declare const TextDecoderStream: TextDecoderStreamConstructor;
/** Web Streams constructor for `CompressionStream`. @since 0.0.0-alpha.23 */
declare const CompressionStream: CompressionStreamConstructor;
/** Web Streams constructor for `DecompressionStream`. @since 0.0.0-alpha.23 */
declare const DecompressionStream: DecompressionStreamConstructor;
/** Byte-length queuing strategy constructor. @since 0.0.0-alpha.14 */
declare const ByteLengthQueuingStrategy: ByteLengthQueuingStrategyConstructor;
/** Chunk-count queuing strategy constructor. @since 0.0.0-alpha.14 */
declare const CountQueuingStrategy: CountQueuingStrategyConstructor;

/** WebCrypto instance, unless the host disabled `vael:crypto`. @since 0.0.0-alpha.14 */
declare const crypto: Crypto;
/** WebCrypto `Crypto` constructor. @since 0.0.0-alpha.14 */
declare const Crypto: CryptoConstructor;
/** WebCrypto `SubtleCrypto` constructor. @since 0.0.0-alpha.14 */
declare const SubtleCrypto: SubtleCryptoConstructor;
/** WebCrypto `CryptoKey` constructor. @since 0.0.0-alpha.14 */
declare const CryptoKey: CryptoKeyConstructor;

/** UTF-8 `TextEncoder` constructor. @since 0.0.0-alpha.14 */
declare const TextEncoder: TextEncoderConstructor;
/** Streaming `TextDecoder` constructor. @since 0.0.0-alpha.14 */
declare const TextDecoder: TextDecoderConstructor;

/**
 * Decode a Base64-encoded ASCII string into a Latin-1 binary string.
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * console.log(atob("dmFlbGpz"));
 * ```
 */
declare function atob(data: string): string;

/**
 * Encode a Latin-1 binary string into Base64 ASCII text.
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * console.log(btoa("vaeljs"));
 * ```
 */
declare function btoa(data: string): string;

/** WHATWG `URL` constructor. @since 0.0.0-alpha.14 */
declare const URL: URLConstructor;
/** WHATWG `URLSearchParams` constructor. @since 0.0.0-alpha.14 */
declare const URLSearchParams: URLSearchParamsConstructor;
/** WHATWG `URLPattern` constructor. @since 0.0.0-alpha.24 */
declare const URLPattern: URLPatternConstructor;
/** Immutable `Blob` constructor. @since 0.0.0-alpha.14 */
declare const Blob: BlobConstructor;
/** Named `File` constructor extending `Blob`. @since 0.0.0-alpha.14 */
declare const File: FileConstructor;
/** Multipart/urlencoded `FormData` constructor. @since 0.0.0-alpha.14 */
declare const FormData: FormDataConstructor;

/** Standard `Event` constructor. @since 0.0.0-alpha.14 */
declare const Event: EventConstructor;
/** Standard `CustomEvent` constructor. @since 0.0.0-alpha.14 */
declare const CustomEvent: CustomEventConstructor;
/** Standard `MessageEvent` constructor. @since 0.0.0-alpha.23 */
declare const MessageEvent: MessageEventConstructor;
/** Standard `ErrorEvent` constructor. @since 0.0.0-alpha.23 */
declare const ErrorEvent: ErrorEventConstructor;
/** Standard `CloseEvent` constructor. @since 0.0.0-alpha.23 */
declare const CloseEvent: CloseEventConstructor;
/** Standard `EventTarget` constructor. @since 0.0.0-alpha.14 */
declare const EventTarget: EventTargetConstructor;
/** Standard `AbortController` constructor. @since 0.0.0-alpha.14 */
declare const AbortController: AbortControllerConstructor;
/** Standard `AbortSignal` constructor. @since 0.0.0-alpha.14 */
declare const AbortSignal: AbortSignalConstructor;
/** Standard `DOMException` constructor. @since 0.0.0-alpha.14 */
declare const DOMException: DOMExceptionConstructor;
/** Standard `MessageChannel` constructor. @since 0.0.0-alpha.14 */
declare const MessageChannel: MessageChannelConstructor;
/** Standard `MessagePort` constructor. @since 0.0.0-alpha.14 */
declare const MessagePort: MessagePortConstructor;
/** Standard `BroadcastChannel` constructor. @since 0.0.0-alpha.14 */
declare const BroadcastChannel: BroadcastChannelConstructor;
/** WHATWG / WinterTC `WebSocket` constructor. @since 0.0.0-alpha.24 */
declare const WebSocket: WebSocketConstructor;

/**
 * Deep-clone a JavaScript value using the structured clone algorithm.
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * const copy = structuredClone({ ok: true });
 * ```
 */
declare function structuredClone<T>(value: T, options?: StructuredSerializeOptions): T;

/**
 * Enqueue a microtask callback on the microtask checkpoint queue.
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * queueMicrotask(() => console.log("microtask"));
 * ```
 */
declare function queueMicrotask(callback: () => void): void;

/**
 * Schedule a one-shot callback after `delay` milliseconds (available when timers are enabled).
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * const id = setTimeout(() => console.log("tick"), 10);
 * ```
 */
declare function setTimeout(callback: (...args: any[]) => void, delay?: number, ...args: any[]): VaelTimerHandle;

/**
 * Cancel a timer scheduled via `setTimeout()`.
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * clearTimeout(setTimeout(() => {}, 10));
 * ```
 */
declare function clearTimeout(id?: VaelTimerHandle | number | string | null): void;

/**
 * Schedule a repeating interval callback every `delay` milliseconds (available when timers are enabled).
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * const id = setInterval(() => clearInterval(id), 10);
 * ```
 */
declare function setInterval(callback: (...args: any[]) => void, delay?: number, ...args: any[]): VaelTimerHandle;

/**
 * Cancel an interval scheduled via `setInterval()`.
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * const id = setInterval(() => {}, 10);
 * clearInterval(id);
 * ```
 */
declare function clearInterval(id?: VaelTimerHandle | number | string | null): void;

/** High-resolution `performance` clock and timeline API on `globalThis.performance`. @since 0.0.0-alpha.14 */
declare const performance: VaelPerformance;
/** `PerformanceEntry` constructor. @since 0.0.0-alpha.14 */
declare const PerformanceEntry: PerformanceEntryConstructor;
/** `PerformanceMark` constructor. @since 0.0.0-alpha.14 */
declare const PerformanceMark: PerformanceMarkConstructor;
/** `PerformanceMeasure` constructor. @since 0.0.0-alpha.14 */
declare const PerformanceMeasure: PerformanceMeasureConstructor;
/** `PerformanceObserver` constructor. @since 0.0.0-alpha.14 */
declare const PerformanceObserver: PerformanceObserverConstructor;
/** `Performance` constructor (non-constructible; `globalThis.performance` is its sole instance). @since 0.0.0-alpha.23 */
declare const Performance: PerformanceConstructor;
/** `PerformanceObserverEntryList` constructor (non-constructible; delivered to observer callbacks). @since 0.0.0-alpha.23 */
declare const PerformanceObserverEntryList: PerformanceObserverEntryListConstructor;
/** `PerformanceResourceTiming` constructor (non-constructible; created by the performance timeline). @since 0.0.0-alpha.23 */
declare const PerformanceResourceTiming: PerformanceResourceTimingConstructor;
/** `Navigator` constructor (non-constructible; `globalThis.navigator` is its sole instance). @since 0.0.0-alpha.23 */
declare const Navigator: NavigatorConstructor;
/** Runtime identity and parallelism information on `globalThis.navigator`. @since 0.0.0-alpha.23 */
declare const navigator: Navigator;

/**
 * Report an error through the host error-reporting channel: dispatches
 * an `error` `ErrorEvent` on `globalThis` when possible, otherwise
 * routes to `uncaughtException` handling. Never throws for a reported
 * value.
 *
 * @param error The value to report (required; may be `undefined`).
 * @throws {TypeError} when called with no arguments.
 * @example
 * ```ts
 * reportError(new Error("boom"));
 * ```
 * @since 0.0.0-alpha.23
 */
declare function reportError(error: any): void;

/** WHATWG HTTP `Headers` constructor. @since 0.0.0-alpha.14 */
declare const Headers: HeadersConstructor;
/** WHATWG HTTP `Request` constructor. @since 0.0.0-alpha.14 */
declare const Request: RequestConstructor;
/** WHATWG HTTP `Response` constructor. @since 0.0.0-alpha.14 */
declare const Response: ResponseConstructor;

/**
 * Perform a standard WHATWG `fetch()` request (`http:`, `https:`, or `data:`),
 * returning a `Promise<Response>`. Allows loopback/private endpoints; use
 * `vael:fetch` when SSRF-hardened defaults are desired.
 *
 * @since 0.0.0-alpha.14
 * @example
 * ```ts
 * const res = await fetch("https://example.com");
 * console.log(res.status);
 * ```
 */
declare function fetch(input: RequestInfo, init?: RequestInit): Promise<Response>;

