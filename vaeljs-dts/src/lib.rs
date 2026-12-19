//! Engine-neutral TypeScript declaration (`.d.ts`) bundles for `vaeljs` and
//! `vaeljs-lite` runtime profiles.
//!
//! This crate embeds profile-accurate TypeScript declarations for `globalThis.Vael`,
//! `globalThis.console`, and every built-in `vael:*` module via `include_str!`.
//! It has zero JavaScript engine dependencies and zero runtime dependencies
//! beyond `std`, so `vjs lsp`, `vjs types`, release archive staging, and
//! runtime CI drift tests can consume it without linking V8 or QuickJS.
//!
//! # Profiles
//!
//! * [`Profile::V8`] targets the full `vjs` (`vaeljs`) binary (`Vael.engine === "vael"`,
//!   `console.{log,debug,info,warn,error}`, 88 `vael:*` built-in modules — 84 default
//!   plus 3 opt-in messaging and 1 opt-in native OTLP module — and 54 `node:*`
//!   compatibility modules — 142 modules total).
//! * [`Profile::Lite`] targets the `vjs-lite` (`vaeljs-lite`) binary
//!   (`Vael.engine === "vael-lite"`, `console.{log,debug,info,warn,error}`,
//!   80 `vael:*` built-in modules, and 54 `node:*` compatibility modules —
//!   134 modules total. `node:http2` uses the native zero-Tokio `simoom-h2` transport when the default `node-http2` feature is enabled, and
//!   `node:quic`, `node:ffi` and `node:repl` are native-only, excluded with
//!   `node:vm` on `wasm32`).

//!
//! # Example
//!
//! ```
//! use vaeljs_dts::{Profile, expected_exports, parse_declared_exports, render_bundle};
//!
//! let bundle = render_bundle(Profile::Lite);
//! assert!(bundle.contains("readonly engine: \"vael-lite\""));
//!
//! let declared = parse_declared_exports(&bundle);
//! let expected = expected_exports(Profile::Lite);
//! assert_eq!(declared.len(), expected.len());
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod parser;

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Runtime target profile selecting the globals and `vael:*` built-in modules
/// included in generated TypeScript declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Profile {
    /// Full V8-backed `vjs` (`vaeljs`) runtime (`engine: "vael"`, 5 `console`
    /// methods, 88 `vael:*` built-ins — 84 default + 3 opt-in messaging + 1 opt-in
    /// native OTLP module — and 54 `node:*` compatibility modules — 140
    /// modules total).
    V8,
    /// QuickJS-backed `vjs-lite` (`vaeljs-lite`) runtime (`engine: "vael-lite"`,
    /// `console.{log,debug,info,warn,error}`, 80 `vael:*` built-ins, and 54
    /// `node:*` compatibility modules — 134 modules total).
    Lite,
}

impl Profile {
    /// Returns the runtime's `Vael.engine` identifier (`"vael"` or `"vael-lite"`).
    #[must_use]
    pub const fn engine(self) -> &'static str {
        match self {
            Self::V8 => "vael",
            Self::Lite => "vael-lite",
        }
    }

    /// Returns the canonical CLI binary / profile name (`"vjs"` or `"vjs-lite"`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::V8 => "vjs",
            Self::Lite => "vjs-lite",
        }
    }

    /// Returns the ordered list of embedded `.d.ts` files for this profile.
    #[must_use]
    pub fn files(self) -> &'static [DtsFile] {
        files(self)
    }

    /// Returns the ambient global `.d.ts` source (`Vael` and `console`) for this
    /// profile.
    #[must_use]
    pub fn globals_dts(self) -> &'static str {
        globals_dts(self)
    }

    /// Returns the `.d.ts` declaration source for a canonical `vael:*` module
    /// specifier in this profile, or `None` if that specifier is not enabled.
    #[must_use]
    pub fn module_dts(self, specifier: &str) -> Option<&'static str> {
        module_dts(self, specifier)
    }

    /// Returns the expected runtime export contract for every `vael:*` module in
    /// this profile.
    #[must_use]
    pub fn expected_exports(self) -> &'static [ModuleExports] {
        expected_exports(self)
    }

    /// Renders a self-contained single-file `.d.ts` bundle for stdout (`vjs types`).
    #[must_use]
    pub fn render_bundle(self) -> String {
        render_bundle(self)
    }

    /// Materializes this profile's `types/` directory layout under `dir`.
    ///
    /// See [`write_types_dir`] for overwrite, retention, and partial-write
    /// semantics.
    pub fn write_types_dir(self, dir: &Path) -> io::Result<()> {
        write_types_dir(self, dir)
    }
}

/// One embedded TypeScript declaration file belonging to a runtime profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtsFile {
    /// Relative path within the staged `types/` directory (for example
    /// `"globals.d.ts"`, `"index.d.ts"`, or `"vael/fs.d.ts"`).
    pub path: &'static str,
    /// Canonical `vael:*` specifier declared by this file, or `None` for global
    /// and index files.
    pub specifier: Option<&'static str>,
    /// UTF-8 `.d.ts` declaration contents.
    pub content: &'static str,
}

/// Expected runtime export surface for one `vael:*` built-in module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleExports {
    /// Canonical `vael:*` specifier (for example `"vael:fs"`).
    pub specifier: &'static str,
    /// Named value exports in declaration order (excludes `"default"` and
    /// TypeScript-only `type`/`interface` declarations).
    pub exports: &'static [&'static str],
    /// Whether the ES module namespace also exports `"default"`.
    pub has_default: bool,
}

impl ModuleExports {
    /// Returns all runtime namespace keys expected from
    /// `Object.keys(moduleNamespace)`, sorted lexicographically (including
    /// `"default"` when [`Self::has_default`] is `true`).
    #[must_use]
    pub fn runtime_keys(&self) -> Vec<&'static str> {
        let mut keys = self.exports.to_vec();
        if self.has_default {
            keys.push("default");
        }
        keys.sort_unstable();
        keys
    }
}

/// Runtime value exports parsed from a `declare module "..." { ... }` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredModuleExports {
    /// Canonical module specifier from `declare module "<specifier>"`.
    pub specifier: String,
    /// Named value exports declared in the module block (excludes `"default"`
    /// and TypeScript-only `type`/`interface` declarations).
    pub exports: Vec<String>,
    /// Whether `export default` (or `export { ... as default }`) is declared.
    pub has_default: bool,
}

impl DeclaredModuleExports {
    /// Returns all runtime namespace keys declared by this module, sorted
    /// lexicographically (including `"default"` when [`Self::has_default`] is `true`).
    #[must_use]
    pub fn runtime_keys(&self) -> Vec<&str> {
        let mut keys: Vec<&str> = self.exports.iter().map(String::as_str).collect();
        if self.has_default {
            keys.push("default");
        }
        keys.sort_unstable();
        keys
    }
}

/// Opt-in `vael:*` messaging module specifiers included in [`Profile::V8`]
/// declarations for IDE typing, which are only present at runtime when their
/// corresponding Cargo feature (`vael-redis`, `vael-nats`, `vael-amqp`, or
/// `vael-messaging`) is enabled.
pub const OPTIONAL_V8_VAEL_MODULES: &[&str] = &["vael:redis", "vael:nats", "vael:amqp"];

/// Opt-in native `vael:*` module specifiers included in both profile
/// declarations for IDE typing, present at runtime only when the opt-in
/// `vael-otel` Cargo feature is enabled.
pub const OPTIONAL_NATIVE_VAEL_MODULES: &[&str] = &["vael:otel"];

const V8_GLOBALS_DTS: &str = include_str!("../types/v8/globals.d.ts");
const V8_INDEX_DTS: &str = include_str!("../types/v8/index.d.ts");
const LITE_GLOBALS_DTS: &str = include_str!("../types/lite/globals.d.ts");
const LITE_INDEX_DTS: &str = include_str!("../types/lite/index.d.ts");

const VAEL_AGE_DTS: &str = include_str!("../types/vael/age.d.ts");
const VAEL_AMQP_DTS: &str = include_str!("../types/vael/amqp.d.ts");
const VAEL_ANSI_DTS: &str = include_str!("../types/vael/ansi.d.ts");
const VAEL_ARCHIVE_DTS: &str = include_str!("../types/vael/archive.d.ts");
const VAEL_ASSERT_DTS: &str = include_str!("../types/vael/assert.d.ts");
const VAEL_CHARS_DTS: &str = include_str!("../types/vael/chars.d.ts");
const VAEL_CONCURRENCY_DTS: &str = include_str!("../types/vael/concurrency.d.ts");
const VAEL_CONSOLE_DTS: &str = include_str!("../types/vael/console.d.ts");
const VAEL_CONFIG_DTS: &str = include_str!("../types/vael/config.d.ts");
const VAEL_CONFIG_DOTENV_DTS: &str = include_str!("../types/vael/config/dotenv.d.ts");
const VAEL_CONFIG_ENV_DTS: &str = include_str!("../types/vael/config/env.d.ts");
const VAEL_CONFIG_JSON_DTS: &str = include_str!("../types/vael/config/json.d.ts");
const VAEL_CONFIG_JSONC_DTS: &str = include_str!("../types/vael/config/jsonc.d.ts");
const VAEL_CONFIG_KEEPASS_DTS: &str = include_str!("../types/vael/config/keepass.d.ts");
const VAEL_CONFIG_MAP_DTS: &str = include_str!("../types/vael/config/map.d.ts");
const VAEL_CONFIG_TOML_DTS: &str = include_str!("../types/vael/config/toml.d.ts");
const VAEL_CONFIG_YAML_DTS: &str = include_str!("../types/vael/config/yaml.d.ts");
const VAEL_LOG_DTS: &str = include_str!("../types/vael/log.d.ts");
const VAEL_LOG_JSON_DTS: &str = include_str!("../types/vael/log/json.d.ts");
const VAEL_LOG_FILE_DTS: &str = include_str!("../types/vael/log/file.d.ts");
const VAEL_METRICS_DTS: &str = include_str!("../types/vael/metrics.d.ts");
const VAEL_TRACE_DTS: &str = include_str!("../types/vael/trace.d.ts");
const VAEL_CRON_DTS: &str = include_str!("../types/vael/cron.d.ts");
const VAEL_CRYPTO_DTS: &str = include_str!("../types/vael/crypto.d.ts");
const VAEL_DARWIN_KEYCHAIN_DTS: &str = include_str!("../types/vael/darwin/keychain.d.ts");
const VAEL_DARWIN_LAUNCHD_DTS: &str = include_str!("../types/vael/darwin/launchd.d.ts");
const VAEL_DARWIN_PLIST_DTS: &str = include_str!("../types/vael/darwin/plist.d.ts");
const VAEL_DB_DTS: &str = include_str!("../types/vael/db.d.ts");
const VAEL_DB_MIGRATE_DTS: &str = include_str!("../types/vael/db/migrate.d.ts");
const VAEL_DOTENV_DTS: &str = include_str!("../types/vael/dotenv.d.ts");
const VAEL_ENV_DTS: &str = include_str!("../types/vael/os/env.d.ts");
const VAEL_ERROR_DTS: &str = include_str!("../types/vael/error.d.ts");
const VAEL_EXEC_DTS: &str = include_str!("../types/vael/exec.d.ts");
const VAEL_EXEC_SCRIPT_DTS: &str = include_str!("../types/vael/exec/script.d.ts");
const VAEL_EXEC_SH_DTS: &str = include_str!("../types/vael/exec/sh.d.ts");
const VAEL_EXEC_BASH_DTS: &str = include_str!("../types/vael/exec/bash.d.ts");
const VAEL_EXEC_PWSH_DTS: &str = include_str!("../types/vael/exec/pwsh.d.ts");
const VAEL_EXEC_POWERSHELL_DTS: &str = include_str!("../types/vael/exec/powershell.d.ts");
const VAEL_EXEC_CMD_DTS: &str = include_str!("../types/vael/exec/cmd.d.ts");
const VAEL_EXEC_PYTHON_DTS: &str = include_str!("../types/vael/exec/python.d.ts");
const VAEL_EXEC_UV_DTS: &str = include_str!("../types/vael/exec/uv.d.ts");
const VAEL_EXEC_NODE_DTS: &str = include_str!("../types/vael/exec/node.d.ts");
const VAEL_EXEC_DENO_DTS: &str = include_str!("../types/vael/exec/deno.d.ts");
const VAEL_EXEC_BUN_DTS: &str = include_str!("../types/vael/exec/bun.d.ts");
const VAEL_EXEC_GO_DTS: &str = include_str!("../types/vael/exec/go.d.ts");
const VAEL_EXEC_DOTNET_DTS: &str = include_str!("../types/vael/exec/dotnet.d.ts");
const VAEL_EXEC_RUBY_DTS: &str = include_str!("../types/vael/exec/ruby.d.ts");
const VAEL_FETCH_DTS: &str = include_str!("../types/vael/fetch.d.ts");
const VAEL_S3_DTS: &str = include_str!("../types/vael/s3.d.ts");
const VAEL_FMT_DTS: &str = include_str!("../types/vael/fmt.d.ts");
const VAEL_FMT_BYTES_DTS: &str = include_str!("../types/vael/fmt/bytes.d.ts");
const VAEL_FMT_DURATION_DTS: &str = include_str!("../types/vael/fmt/duration.d.ts");
const VAEL_FMT_INSPECT_DTS: &str = include_str!("../types/vael/fmt/inspect.d.ts");
const VAEL_FMT_PRINTF_DTS: &str = include_str!("../types/vael/fmt/printf.d.ts");
const VAEL_FMT_STRIP_ANSI_CODE_DTS: &str = include_str!("../types/vael/fmt/strip-ansi-code.d.ts");
const VAEL_FREEBSD_JAILS_DTS: &str = include_str!("../types/vael/freebsd/jails.d.ts");
const VAEL_FREEBSD_RC_DTS: &str = include_str!("../types/vael/freebsd/rc.d.ts");
const VAEL_FS_DTS: &str = include_str!("../types/vael/fs.d.ts");
const VAEL_FS_ACL_DTS: &str = include_str!("../types/vael/fs/acl.d.ts");
const VAEL_HTML_DTS: &str = include_str!("../types/vael/html.d.ts");
const VAEL_HTTP_DTS: &str = include_str!("../types/vael/http.d.ts");
const VAEL_KEEPASS_DTS: &str = include_str!("../types/vael/keepass.d.ts");
const VAEL_LINUX_KEYRING_DTS: &str = include_str!("../types/vael/linux/keyring.d.ts");
const VAEL_LINUX_LIBSECRET_DTS: &str = include_str!("../types/vael/linux/libsecret.d.ts");
const VAEL_LINUX_MOUNTS_DTS: &str = include_str!("../types/vael/linux/mounts.d.ts");
const VAEL_LINUX_SYSTEMD_DTS: &str = include_str!("../types/vael/linux/systemd.d.ts");
const VAEL_NATS_DTS: &str = include_str!("../types/vael/nats.d.ts");
const VAEL_OS_DTS: &str = include_str!("../types/vael/os.d.ts");
const VAEL_OS_DIRS_DTS: &str = include_str!("../types/vael/os/dirs.d.ts");
const VAEL_OS_KEYRING_DTS: &str = include_str!("../types/vael/os/keyring.d.ts");
const VAEL_OS_PROC_DTS: &str = include_str!("../types/vael/os/proc.d.ts");
const VAEL_OS_RELEASE_DTS: &str = include_str!("../types/vael/os/release.d.ts");
const VAEL_OS_SERVICE_DTS: &str = include_str!("../types/vael/os/service.d.ts");
const VAEL_OS_SIGNALS_DTS: &str = include_str!("../types/vael/os/signals.d.ts");
const VAEL_OS_SYSINFO_DTS: &str = include_str!("../types/vael/os/sysinfo.d.ts");
const VAEL_OS_USER_DTS: &str = include_str!("../types/vael/os/user.d.ts");
const VAEL_OTEL_DTS: &str = include_str!("../types/vael/otel.d.ts");
const VAEL_PATH_DTS: &str = include_str!("../types/vael/path.d.ts");
const VAEL_REDIS_DTS: &str = include_str!("../types/vael/redis.d.ts");
const VAEL_RESILIENCE_DTS: &str = include_str!("../types/vael/resilience.d.ts");
const VAEL_RESILIENCE_HTTP_DTS: &str = include_str!("../types/vael/resilience/http.d.ts");
const VAEL_RESULTS_DTS: &str = include_str!("../types/vael/results.d.ts");
const VAEL_SLICES_DTS: &str = include_str!("../types/vael/slices.d.ts");
const VAEL_SSH_DTS: &str = include_str!("../types/vael/ssh.d.ts");
const VAEL_STDIO_DTS: &str = include_str!("../types/vael/stdio.d.ts");
const VAEL_STRINGS_DTS: &str = include_str!("../types/vael/strings.d.ts");
const VAEL_TEMPLATE_DTS: &str = include_str!("../types/vael/template.d.ts");
const VAEL_TEST_DTS: &str = include_str!("../types/vael/test.d.ts");
const VAEL_UNIX_RLIMIT_DTS: &str = include_str!("../types/vael/unix/rlimit.d.ts");
const VAEL_UNIX_SIGNALS_DTS: &str = include_str!("../types/vael/unix/signals.d.ts");
const VAEL_UNIX_USER_DTS: &str = include_str!("../types/vael/unix/user.d.ts");
const VAEL_UUID_DTS: &str = include_str!("../types/vael/uuid.d.ts");
const VAEL_UUID_V4_DTS: &str = include_str!("../types/vael/uuid/v4.d.ts");
const VAEL_UUID_V7_DTS: &str = include_str!("../types/vael/uuid/v7.d.ts");
const VAEL_WIN32_ACCOUNTS_DTS: &str = include_str!("../types/vael/win32/accounts.d.ts");
const VAEL_WIN32_CRED_DTS: &str = include_str!("../types/vael/win32/cred.d.ts");
const VAEL_WIN32_ENV_DTS: &str = include_str!("../types/vael/win32/env.d.ts");
const VAEL_WIN32_PE_DTS: &str = include_str!("../types/vael/win32/pe.d.ts");
const VAEL_WIN32_REGISTRY_DTS: &str = include_str!("../types/vael/win32/registry.d.ts");
const VAEL_WIN32_SCHEDULER_DTS: &str = include_str!("../types/vael/win32/scheduler.d.ts");
const VAEL_WIN32_SERVICE_DTS: &str = include_str!("../types/vael/win32/service.d.ts");
const VAEL_WIN32_SHORTCUT_DTS: &str = include_str!("../types/vael/win32/shortcut.d.ts");

const NODE_ASSERT_DTS: &str = include_str!("../types/node/assert.d.ts");
const NODE_ASSERT_STRICT_DTS: &str = include_str!("../types/node/assert/strict.d.ts");
const NODE_ASYNC_HOOKS_DTS: &str = include_str!("../types/node/async_hooks.d.ts");
const NODE_BUFFER_DTS: &str = include_str!("../types/node/buffer.d.ts");
const NODE_CHILD_PROCESS_DTS: &str = include_str!("../types/node/child_process.d.ts");
const NODE_CONSOLE_DTS: &str = include_str!("../types/node/console.d.ts");
const NODE_CONSTANTS_DTS: &str = include_str!("../types/node/constants.d.ts");
const NODE_CRYPTO_DTS: &str = include_str!("../types/node/crypto.d.ts");
const NODE_DGRAM_DTS: &str = include_str!("../types/node/dgram.d.ts");
const NODE_DIAGNOSTICS_CHANNEL_DTS: &str = include_str!("../types/node/diagnostics_channel.d.ts");
const NODE_DNS_DTS: &str = include_str!("../types/node/dns.d.ts");
const NODE_DNS_PROMISES_DTS: &str = include_str!("../types/node/dns/promises.d.ts");
const NODE_EVENTS_DTS: &str = include_str!("../types/node/events.d.ts");
const NODE_FS_DTS: &str = include_str!("../types/node/fs.d.ts");
const NODE_FS_PROMISES_DTS: &str = include_str!("../types/node/fs-promises.d.ts");
const NODE_HTTP_DTS: &str = include_str!("../types/node/http.d.ts");
const NODE_HTTP2_DTS: &str = include_str!("../types/node/http2.d.ts");
const NODE_HTTPS_DTS: &str = include_str!("../types/node/https.d.ts");
const NODE_MODULE_DTS: &str = include_str!("../types/node/module.d.ts");
const NODE_NET_DTS: &str = include_str!("../types/node/net.d.ts");
const NODE_OS_DTS: &str = include_str!("../types/node/os.d.ts");
const NODE_PATH_DTS: &str = include_str!("../types/node/path.d.ts");
const NODE_PATH_POSIX_DTS: &str = include_str!("../types/node/path/posix.d.ts");
const NODE_PATH_WIN32_DTS: &str = include_str!("../types/node/path/win32.d.ts");
const NODE_PERF_HOOKS_DTS: &str = include_str!("../types/node/perf_hooks.d.ts");
const NODE_PERF_HOOKS_LITE_DTS: &str = include_str!("../types/node/perf_hooks-lite.d.ts");
const NODE_PROCESS_DTS: &str = include_str!("../types/node/process.d.ts");
const NODE_QUERYSTRING_DTS: &str = include_str!("../types/node/querystring.d.ts");
const NODE_READLINE_DTS: &str = include_str!("../types/node/readline.d.ts");
const NODE_READLINE_PROMISES_DTS: &str = include_str!("../types/node/readline/promises.d.ts");
const NODE_STREAM_DTS: &str = include_str!("../types/node/stream.d.ts");
const NODE_STREAM_CONSUMERS_DTS: &str = include_str!("../types/node/stream/consumers.d.ts");
const NODE_STREAM_PROMISES_DTS: &str = include_str!("../types/node/stream/promises.d.ts");
const NODE_STREAM_WEB_DTS: &str = include_str!("../types/node/stream/web.d.ts");
const NODE_STRING_DECODER_DTS: &str = include_str!("../types/node/string_decoder.d.ts");
const NODE_TIMERS_DTS: &str = include_str!("../types/node/timers.d.ts");
const NODE_TIMERS_PROMISES_DTS: &str = include_str!("../types/node/timers/promises.d.ts");
const NODE_TLS_DTS: &str = include_str!("../types/node/tls.d.ts");
const NODE_TTY_DTS: &str = include_str!("../types/node/tty.d.ts");
const NODE_TTY_LITE_DTS: &str = include_str!("../types/node/tty-lite.d.ts");
const NODE_URL_DTS: &str = include_str!("../types/node/url.d.ts");
const NODE_UTIL_DTS: &str = include_str!("../types/node/util.d.ts");
const NODE_UTIL_TYPES_DTS: &str = include_str!("../types/node/util/types.d.ts");
const NODE_V8_DTS: &str = include_str!("../types/node/v8.d.ts");
const NODE_VM_DTS: &str = include_str!("../types/node/vm.d.ts");
const NODE_SYS_DTS: &str = include_str!("../types/node/sys.d.ts");
const NODE_PUNYCODE_DTS: &str = include_str!("../types/node/punycode.d.ts");
const NODE_SQLITE_DTS: &str = include_str!("../types/node/sqlite.d.ts");
const NODE_SEA_DTS: &str = include_str!("../types/node/sea.d.ts");
const NODE_QUIC_DTS: &str = include_str!("../types/node/quic.d.ts");
const NODE_FFI_DTS: &str = include_str!("../types/node/ffi.d.ts");
const NODE_REPL_DTS: &str = include_str!("../types/node/repl.d.ts");
const NODE_TEST_DTS: &str = include_str!("../types/node/test.d.ts");
const NODE_TEST_REPORTERS_DTS: &str = include_str!("../types/node/test/reporters.d.ts");
const NODE_WORKER_THREADS_DTS: &str = include_str!("../types/node/worker_threads.d.ts");
const NODE_ZLIB_DTS: &str = include_str!("../types/node/zlib.d.ts");

const V8_FILES: &[DtsFile] = &[
    DtsFile {
        path: "index.d.ts",
        specifier: None,
        content: V8_INDEX_DTS,
    },
    DtsFile {
        path: "globals.d.ts",
        specifier: None,
        content: V8_GLOBALS_DTS,
    },
    DtsFile {
        path: "vael/age.d.ts",
        specifier: Some("vael:age"),
        content: VAEL_AGE_DTS,
    },
    DtsFile {
        path: "vael/amqp.d.ts",
        specifier: Some("vael:amqp"),
        content: VAEL_AMQP_DTS,
    },
    DtsFile {
        path: "vael/ansi.d.ts",
        specifier: Some("vael:ansi"),
        content: VAEL_ANSI_DTS,
    },
    DtsFile {
        path: "vael/archive.d.ts",
        specifier: Some("vael:archive"),
        content: VAEL_ARCHIVE_DTS,
    },
    DtsFile {
        path: "vael/assert.d.ts",
        specifier: Some("vael:assert"),
        content: VAEL_ASSERT_DTS,
    },
    DtsFile {
        path: "vael/chars.d.ts",
        specifier: Some("vael:chars"),
        content: VAEL_CHARS_DTS,
    },
    DtsFile {
        path: "vael/concurrency.d.ts",
        specifier: Some("vael:concurrency"),
        content: VAEL_CONCURRENCY_DTS,
    },
    DtsFile {
        path: "vael/config.d.ts",
        specifier: Some("vael:config"),
        content: VAEL_CONFIG_DTS,
    },
    DtsFile {
        path: "vael/config/dotenv.d.ts",
        specifier: Some("vael:config/dotenv"),
        content: VAEL_CONFIG_DOTENV_DTS,
    },
    DtsFile {
        path: "vael/config/env.d.ts",
        specifier: Some("vael:config/env"),
        content: VAEL_CONFIG_ENV_DTS,
    },
    DtsFile {
        path: "vael/config/json.d.ts",
        specifier: Some("vael:config/json"),
        content: VAEL_CONFIG_JSON_DTS,
    },
    DtsFile {
        path: "vael/config/jsonc.d.ts",
        specifier: Some("vael:config/jsonc"),
        content: VAEL_CONFIG_JSONC_DTS,
    },
    DtsFile {
        path: "vael/config/keepass.d.ts",
        specifier: Some("vael:config/keepass"),
        content: VAEL_CONFIG_KEEPASS_DTS,
    },
    DtsFile {
        path: "vael/config/map.d.ts",
        specifier: Some("vael:config/map"),
        content: VAEL_CONFIG_MAP_DTS,
    },
    DtsFile {
        path: "vael/config/toml.d.ts",
        specifier: Some("vael:config/toml"),
        content: VAEL_CONFIG_TOML_DTS,
    },
    DtsFile {
        path: "vael/config/yaml.d.ts",
        specifier: Some("vael:config/yaml"),
        content: VAEL_CONFIG_YAML_DTS,
    },
    DtsFile {
        path: "vael/console.d.ts",
        specifier: Some("vael:console"),
        content: VAEL_CONSOLE_DTS,
    },
    DtsFile {
        path: "vael/cron.d.ts",
        specifier: Some("vael:cron"),
        content: VAEL_CRON_DTS,
    },
    DtsFile {
        path: "vael/crypto.d.ts",
        specifier: Some("vael:crypto"),
        content: VAEL_CRYPTO_DTS,
    },
    DtsFile {
        path: "vael/darwin/keychain.d.ts",
        specifier: Some("vael:darwin/keychain"),
        content: VAEL_DARWIN_KEYCHAIN_DTS,
    },
    DtsFile {
        path: "vael/darwin/launchd.d.ts",
        specifier: Some("vael:darwin/launchd"),
        content: VAEL_DARWIN_LAUNCHD_DTS,
    },
    DtsFile {
        path: "vael/darwin/plist.d.ts",
        specifier: Some("vael:darwin/plist"),
        content: VAEL_DARWIN_PLIST_DTS,
    },
    DtsFile {
        path: "vael/db.d.ts",
        specifier: Some("vael:db"),
        content: VAEL_DB_DTS,
    },
    DtsFile {
        path: "vael/db/migrate.d.ts",
        specifier: Some("vael:db/migrate"),
        content: VAEL_DB_MIGRATE_DTS,
    },
    DtsFile {
        path: "vael/dotenv.d.ts",
        specifier: Some("vael:dotenv"),
        content: VAEL_DOTENV_DTS,
    },
    DtsFile {
        path: "vael/error.d.ts",
        specifier: Some("vael:error"),
        content: VAEL_ERROR_DTS,
    },
    DtsFile {
        path: "vael/exec.d.ts",
        specifier: Some("vael:exec"),
        content: VAEL_EXEC_DTS,
    },
    DtsFile {
        path: "vael/exec/script.d.ts",
        specifier: Some("vael:exec/script"),
        content: VAEL_EXEC_SCRIPT_DTS,
    },
    DtsFile {
        path: "vael/exec/sh.d.ts",
        specifier: Some("vael:exec/sh"),
        content: VAEL_EXEC_SH_DTS,
    },
    DtsFile {
        path: "vael/exec/bash.d.ts",
        specifier: Some("vael:exec/bash"),
        content: VAEL_EXEC_BASH_DTS,
    },
    DtsFile {
        path: "vael/exec/pwsh.d.ts",
        specifier: Some("vael:exec/pwsh"),
        content: VAEL_EXEC_PWSH_DTS,
    },
    DtsFile {
        path: "vael/exec/powershell.d.ts",
        specifier: Some("vael:exec/powershell"),
        content: VAEL_EXEC_POWERSHELL_DTS,
    },
    DtsFile {
        path: "vael/exec/cmd.d.ts",
        specifier: Some("vael:exec/cmd"),
        content: VAEL_EXEC_CMD_DTS,
    },
    DtsFile {
        path: "vael/exec/python.d.ts",
        specifier: Some("vael:exec/python"),
        content: VAEL_EXEC_PYTHON_DTS,
    },
    DtsFile {
        path: "vael/exec/uv.d.ts",
        specifier: Some("vael:exec/uv"),
        content: VAEL_EXEC_UV_DTS,
    },
    DtsFile {
        path: "vael/exec/node.d.ts",
        specifier: Some("vael:exec/node"),
        content: VAEL_EXEC_NODE_DTS,
    },
    DtsFile {
        path: "vael/exec/deno.d.ts",
        specifier: Some("vael:exec/deno"),
        content: VAEL_EXEC_DENO_DTS,
    },
    DtsFile {
        path: "vael/exec/bun.d.ts",
        specifier: Some("vael:exec/bun"),
        content: VAEL_EXEC_BUN_DTS,
    },
    DtsFile {
        path: "vael/exec/go.d.ts",
        specifier: Some("vael:exec/go"),
        content: VAEL_EXEC_GO_DTS,
    },
    DtsFile {
        path: "vael/exec/dotnet.d.ts",
        specifier: Some("vael:exec/dotnet"),
        content: VAEL_EXEC_DOTNET_DTS,
    },
    DtsFile {
        path: "vael/exec/ruby.d.ts",
        specifier: Some("vael:exec/ruby"),
        content: VAEL_EXEC_RUBY_DTS,
    },
    DtsFile {
        path: "vael/fetch.d.ts",
        specifier: Some("vael:fetch"),
        content: VAEL_FETCH_DTS,
    },
    DtsFile {
        path: "vael/fmt.d.ts",
        specifier: Some("vael:fmt"),
        content: VAEL_FMT_DTS,
    },
    DtsFile {
        path: "vael/fmt/bytes.d.ts",
        specifier: Some("vael:fmt/bytes"),
        content: VAEL_FMT_BYTES_DTS,
    },
    DtsFile {
        path: "vael/fmt/duration.d.ts",
        specifier: Some("vael:fmt/duration"),
        content: VAEL_FMT_DURATION_DTS,
    },
    DtsFile {
        path: "vael/fmt/inspect.d.ts",
        specifier: Some("vael:fmt/inspect"),
        content: VAEL_FMT_INSPECT_DTS,
    },
    DtsFile {
        path: "vael/fmt/printf.d.ts",
        specifier: Some("vael:fmt/printf"),
        content: VAEL_FMT_PRINTF_DTS,
    },
    DtsFile {
        path: "vael/fmt/strip-ansi-code.d.ts",
        specifier: Some("vael:fmt/strip-ansi-code"),
        content: VAEL_FMT_STRIP_ANSI_CODE_DTS,
    },
    DtsFile {
        path: "vael/freebsd/jails.d.ts",
        specifier: Some("vael:freebsd/jails"),
        content: VAEL_FREEBSD_JAILS_DTS,
    },
    DtsFile {
        path: "vael/freebsd/rc.d.ts",
        specifier: Some("vael:freebsd/rc"),
        content: VAEL_FREEBSD_RC_DTS,
    },
    DtsFile {
        path: "vael/fs.d.ts",
        specifier: Some("vael:fs"),
        content: VAEL_FS_DTS,
    },
    DtsFile {
        path: "vael/fs/acl.d.ts",
        specifier: Some("vael:fs/acl"),
        content: VAEL_FS_ACL_DTS,
    },
    DtsFile {
        path: "vael/html.d.ts",
        specifier: Some("vael:html"),
        content: VAEL_HTML_DTS,
    },
    DtsFile {
        path: "vael/http.d.ts",
        specifier: Some("vael:http"),
        content: VAEL_HTTP_DTS,
    },
    DtsFile {
        path: "vael/keepass.d.ts",
        specifier: Some("vael:keepass"),
        content: VAEL_KEEPASS_DTS,
    },
    DtsFile {
        path: "vael/linux/keyring.d.ts",
        specifier: Some("vael:linux/keyring"),
        content: VAEL_LINUX_KEYRING_DTS,
    },
    DtsFile {
        path: "vael/linux/libsecret.d.ts",
        specifier: Some("vael:linux/libsecret"),
        content: VAEL_LINUX_LIBSECRET_DTS,
    },
    DtsFile {
        path: "vael/linux/mounts.d.ts",
        specifier: Some("vael:linux/mounts"),
        content: VAEL_LINUX_MOUNTS_DTS,
    },
    DtsFile {
        path: "vael/linux/systemd.d.ts",
        specifier: Some("vael:linux/systemd"),
        content: VAEL_LINUX_SYSTEMD_DTS,
    },
    DtsFile {
        path: "vael/log.d.ts",
        specifier: Some("vael:log"),
        content: VAEL_LOG_DTS,
    },
    DtsFile {
        path: "vael/log/file.d.ts",
        specifier: Some("vael:log/file"),
        content: VAEL_LOG_FILE_DTS,
    },
    DtsFile {
        path: "vael/log/json.d.ts",
        specifier: Some("vael:log/json"),
        content: VAEL_LOG_JSON_DTS,
    },
    DtsFile {
        path: "vael/metrics.d.ts",
        specifier: Some("vael:metrics"),
        content: VAEL_METRICS_DTS,
    },
    DtsFile {
        path: "vael/nats.d.ts",
        specifier: Some("vael:nats"),
        content: VAEL_NATS_DTS,
    },
    DtsFile {
        path: "vael/os.d.ts",
        specifier: Some("vael:os"),
        content: VAEL_OS_DTS,
    },
    DtsFile {
        path: "vael/os/dirs.d.ts",
        specifier: Some("vael:os/dirs"),
        content: VAEL_OS_DIRS_DTS,
    },
    DtsFile {
        path: "vael/os/env.d.ts",
        specifier: Some("vael:os/env"),
        content: VAEL_ENV_DTS,
    },
    DtsFile {
        path: "vael/os/keyring.d.ts",
        specifier: Some("vael:os/keyring"),
        content: VAEL_OS_KEYRING_DTS,
    },
    DtsFile {
        path: "vael/os/proc.d.ts",
        specifier: Some("vael:os/proc"),
        content: VAEL_OS_PROC_DTS,
    },
    DtsFile {
        path: "vael/os/release.d.ts",
        specifier: Some("vael:os/release"),
        content: VAEL_OS_RELEASE_DTS,
    },
    DtsFile {
        path: "vael/os/service.d.ts",
        specifier: Some("vael:os/service"),
        content: VAEL_OS_SERVICE_DTS,
    },
    DtsFile {
        path: "vael/os/signals.d.ts",
        specifier: Some("vael:os/signals"),
        content: VAEL_OS_SIGNALS_DTS,
    },
    DtsFile {
        path: "vael/os/sysinfo.d.ts",
        specifier: Some("vael:os/sysinfo"),
        content: VAEL_OS_SYSINFO_DTS,
    },
    DtsFile {
        path: "vael/os/user.d.ts",
        specifier: Some("vael:os/user"),
        content: VAEL_OS_USER_DTS,
    },
    DtsFile {
        path: "vael/otel.d.ts",
        specifier: Some("vael:otel"),
        content: VAEL_OTEL_DTS,
    },
    DtsFile {
        path: "vael/path.d.ts",
        specifier: Some("vael:path"),
        content: VAEL_PATH_DTS,
    },
    DtsFile {
        path: "vael/redis.d.ts",
        specifier: Some("vael:redis"),
        content: VAEL_REDIS_DTS,
    },
    DtsFile {
        path: "vael/resilience.d.ts",
        specifier: Some("vael:resilience"),
        content: VAEL_RESILIENCE_DTS,
    },
    DtsFile {
        path: "vael/resilience/http.d.ts",
        specifier: Some("vael:resilience/http"),
        content: VAEL_RESILIENCE_HTTP_DTS,
    },
    DtsFile {
        path: "vael/results.d.ts",
        specifier: Some("vael:results"),
        content: VAEL_RESULTS_DTS,
    },
    DtsFile {
        path: "vael/s3.d.ts",
        specifier: Some("vael:s3"),
        content: VAEL_S3_DTS,
    },
    DtsFile {
        path: "vael/slices.d.ts",
        specifier: Some("vael:slices"),
        content: VAEL_SLICES_DTS,
    },
    DtsFile {
        path: "vael/ssh.d.ts",
        specifier: Some("vael:ssh"),
        content: VAEL_SSH_DTS,
    },
    DtsFile {
        path: "vael/stdio.d.ts",
        specifier: Some("vael:stdio"),
        content: VAEL_STDIO_DTS,
    },
    DtsFile {
        path: "vael/strings.d.ts",
        specifier: Some("vael:strings"),
        content: VAEL_STRINGS_DTS,
    },
    DtsFile {
        path: "vael/template.d.ts",
        specifier: Some("vael:template"),
        content: VAEL_TEMPLATE_DTS,
    },
    DtsFile {
        path: "vael/test.d.ts",
        specifier: Some("vael:test"),
        content: VAEL_TEST_DTS,
    },
    DtsFile {
        path: "vael/trace.d.ts",
        specifier: Some("vael:trace"),
        content: VAEL_TRACE_DTS,
    },
    DtsFile {
        path: "vael/unix/rlimit.d.ts",
        specifier: Some("vael:unix/rlimit"),
        content: VAEL_UNIX_RLIMIT_DTS,
    },
    DtsFile {
        path: "vael/unix/signals.d.ts",
        specifier: Some("vael:unix/signals"),
        content: VAEL_UNIX_SIGNALS_DTS,
    },
    DtsFile {
        path: "vael/unix/user.d.ts",
        specifier: Some("vael:unix/user"),
        content: VAEL_UNIX_USER_DTS,
    },
    DtsFile {
        path: "vael/uuid.d.ts",
        specifier: Some("vael:uuid"),
        content: VAEL_UUID_DTS,
    },
    DtsFile {
        path: "vael/uuid/v4.d.ts",
        specifier: Some("vael:uuid/v4"),
        content: VAEL_UUID_V4_DTS,
    },
    DtsFile {
        path: "vael/uuid/v7.d.ts",
        specifier: Some("vael:uuid/v7"),
        content: VAEL_UUID_V7_DTS,
    },
    DtsFile {
        path: "vael/win32/accounts.d.ts",
        specifier: Some("vael:win32/accounts"),
        content: VAEL_WIN32_ACCOUNTS_DTS,
    },
    DtsFile {
        path: "vael/win32/cred.d.ts",
        specifier: Some("vael:win32/cred"),
        content: VAEL_WIN32_CRED_DTS,
    },
    DtsFile {
        path: "vael/win32/env.d.ts",
        specifier: Some("vael:win32/env"),
        content: VAEL_WIN32_ENV_DTS,
    },
    DtsFile {
        path: "vael/win32/pe.d.ts",
        specifier: Some("vael:win32/pe"),
        content: VAEL_WIN32_PE_DTS,
    },
    DtsFile {
        path: "vael/win32/registry.d.ts",
        specifier: Some("vael:win32/registry"),
        content: VAEL_WIN32_REGISTRY_DTS,
    },
    DtsFile {
        path: "vael/win32/scheduler.d.ts",
        specifier: Some("vael:win32/scheduler"),
        content: VAEL_WIN32_SCHEDULER_DTS,
    },
    DtsFile {
        path: "vael/win32/service.d.ts",
        specifier: Some("vael:win32/service"),
        content: VAEL_WIN32_SERVICE_DTS,
    },
    DtsFile {
        path: "vael/win32/shortcut.d.ts",
        specifier: Some("vael:win32/shortcut"),
        content: VAEL_WIN32_SHORTCUT_DTS,
    },
    DtsFile {
        path: "node/assert.d.ts",
        specifier: Some("node:assert"),
        content: NODE_ASSERT_DTS,
    },
    DtsFile {
        path: "node/assert/strict.d.ts",
        specifier: Some("node:assert/strict"),
        content: NODE_ASSERT_STRICT_DTS,
    },
    DtsFile {
        path: "node/async_hooks.d.ts",
        specifier: Some("node:async_hooks"),
        content: NODE_ASYNC_HOOKS_DTS,
    },
    DtsFile {
        path: "node/buffer.d.ts",
        specifier: Some("node:buffer"),
        content: NODE_BUFFER_DTS,
    },
    DtsFile {
        path: "node/child_process.d.ts",
        specifier: Some("node:child_process"),
        content: NODE_CHILD_PROCESS_DTS,
    },
    DtsFile {
        path: "node/console.d.ts",
        specifier: Some("node:console"),
        content: NODE_CONSOLE_DTS,
    },
    DtsFile {
        path: "node/constants.d.ts",
        specifier: Some("node:constants"),
        content: NODE_CONSTANTS_DTS,
    },
    DtsFile {
        path: "node/crypto.d.ts",
        specifier: Some("node:crypto"),
        content: NODE_CRYPTO_DTS,
    },
    DtsFile {
        path: "node/dgram.d.ts",
        specifier: Some("node:dgram"),
        content: NODE_DGRAM_DTS,
    },
    DtsFile {
        path: "node/diagnostics_channel.d.ts",
        specifier: Some("node:diagnostics_channel"),
        content: NODE_DIAGNOSTICS_CHANNEL_DTS,
    },
    DtsFile {
        path: "node/dns.d.ts",
        specifier: Some("node:dns"),
        content: NODE_DNS_DTS,
    },
    DtsFile {
        path: "node/dns/promises.d.ts",
        specifier: Some("node:dns/promises"),
        content: NODE_DNS_PROMISES_DTS,
    },
    DtsFile {
        path: "node/events.d.ts",
        specifier: Some("node:events"),
        content: NODE_EVENTS_DTS,
    },
    DtsFile {
        path: "node/fs.d.ts",
        specifier: Some("node:fs"),
        content: NODE_FS_DTS,
    },
    DtsFile {
        path: "node/fs-promises.d.ts",
        specifier: Some("node:fs/promises"),
        content: NODE_FS_PROMISES_DTS,
    },
    DtsFile {
        path: "node/http.d.ts",
        specifier: Some("node:http"),
        content: NODE_HTTP_DTS,
    },
    DtsFile {
        path: "node/http2.d.ts",
        specifier: Some("node:http2"),
        content: NODE_HTTP2_DTS,
    },
    DtsFile {
        path: "node/https.d.ts",
        specifier: Some("node:https"),
        content: NODE_HTTPS_DTS,
    },
    DtsFile {
        path: "node/module.d.ts",
        specifier: Some("node:module"),
        content: NODE_MODULE_DTS,
    },
    DtsFile {
        path: "node/net.d.ts",
        specifier: Some("node:net"),
        content: NODE_NET_DTS,
    },
    DtsFile {
        path: "node/os.d.ts",
        specifier: Some("node:os"),
        content: NODE_OS_DTS,
    },
    DtsFile {
        path: "node/path.d.ts",
        specifier: Some("node:path"),
        content: NODE_PATH_DTS,
    },
    DtsFile {
        path: "node/path/posix.d.ts",
        specifier: Some("node:path/posix"),
        content: NODE_PATH_POSIX_DTS,
    },
    DtsFile {
        path: "node/path/win32.d.ts",
        specifier: Some("node:path/win32"),
        content: NODE_PATH_WIN32_DTS,
    },
    DtsFile {
        path: "node/perf_hooks.d.ts",
        specifier: Some("node:perf_hooks"),
        content: NODE_PERF_HOOKS_DTS,
    },
    DtsFile {
        path: "node/process.d.ts",
        specifier: Some("node:process"),
        content: NODE_PROCESS_DTS,
    },
    DtsFile {
        path: "node/querystring.d.ts",
        specifier: Some("node:querystring"),
        content: NODE_QUERYSTRING_DTS,
    },
    DtsFile {
        path: "node/readline.d.ts",
        specifier: Some("node:readline"),
        content: NODE_READLINE_DTS,
    },
    DtsFile {
        path: "node/readline/promises.d.ts",
        specifier: Some("node:readline/promises"),
        content: NODE_READLINE_PROMISES_DTS,
    },
    DtsFile {
        path: "node/stream.d.ts",
        specifier: Some("node:stream"),
        content: NODE_STREAM_DTS,
    },
    DtsFile {
        path: "node/stream/consumers.d.ts",
        specifier: Some("node:stream/consumers"),
        content: NODE_STREAM_CONSUMERS_DTS,
    },
    DtsFile {
        path: "node/stream/promises.d.ts",
        specifier: Some("node:stream/promises"),
        content: NODE_STREAM_PROMISES_DTS,
    },
    DtsFile {
        path: "node/stream/web.d.ts",
        specifier: Some("node:stream/web"),
        content: NODE_STREAM_WEB_DTS,
    },
    DtsFile {
        path: "node/string_decoder.d.ts",
        specifier: Some("node:string_decoder"),
        content: NODE_STRING_DECODER_DTS,
    },
    DtsFile {
        path: "node/timers.d.ts",
        specifier: Some("node:timers"),
        content: NODE_TIMERS_DTS,
    },
    DtsFile {
        path: "node/timers/promises.d.ts",
        specifier: Some("node:timers/promises"),
        content: NODE_TIMERS_PROMISES_DTS,
    },
    DtsFile {
        path: "node/tls.d.ts",
        specifier: Some("node:tls"),
        content: NODE_TLS_DTS,
    },
    DtsFile {
        path: "node/tty.d.ts",
        specifier: Some("node:tty"),
        content: NODE_TTY_DTS,
    },
    DtsFile {
        path: "node/url.d.ts",
        specifier: Some("node:url"),
        content: NODE_URL_DTS,
    },
    DtsFile {
        path: "node/util.d.ts",
        specifier: Some("node:util"),
        content: NODE_UTIL_DTS,
    },
    DtsFile {
        path: "node/util/types.d.ts",
        specifier: Some("node:util/types"),
        content: NODE_UTIL_TYPES_DTS,
    },
    DtsFile {
        path: "node/v8.d.ts",
        specifier: Some("node:v8"),
        content: NODE_V8_DTS,
    },
    DtsFile {
        path: "node/vm.d.ts",
        specifier: Some("node:vm"),
        content: NODE_VM_DTS,
    },
    DtsFile {
        path: "node/sys.d.ts",
        specifier: Some("node:sys"),
        content: NODE_SYS_DTS,
    },
    DtsFile {
        path: "node/punycode.d.ts",
        specifier: Some("node:punycode"),
        content: NODE_PUNYCODE_DTS,
    },
    DtsFile {
        path: "node/test.d.ts",
        specifier: Some("node:test"),
        content: NODE_TEST_DTS,
    },
    DtsFile {
        path: "node/test/reporters.d.ts",
        specifier: Some("node:test/reporters"),
        content: NODE_TEST_REPORTERS_DTS,
    },
    DtsFile {
        path: "node/sqlite.d.ts",
        specifier: Some("node:sqlite"),
        content: NODE_SQLITE_DTS,
    },
    DtsFile {
        path: "node/sea.d.ts",
        specifier: Some("node:sea"),
        content: NODE_SEA_DTS,
    },
    DtsFile {
        path: "node/quic.d.ts",
        specifier: Some("node:quic"),
        content: NODE_QUIC_DTS,
    },
    DtsFile {
        path: "node/ffi.d.ts",
        specifier: Some("node:ffi"),
        content: NODE_FFI_DTS,
    },
    DtsFile {
        path: "node/repl.d.ts",
        specifier: Some("node:repl"),
        content: NODE_REPL_DTS,
    },
    DtsFile {
        path: "node/worker_threads.d.ts",
        specifier: Some("node:worker_threads"),
        content: NODE_WORKER_THREADS_DTS,
    },
    DtsFile {
        path: "node/zlib.d.ts",
        specifier: Some("node:zlib"),
        content: NODE_ZLIB_DTS,
    },
];

const LITE_FILES: &[DtsFile] = &[
    DtsFile {
        path: "index.d.ts",
        specifier: None,
        content: LITE_INDEX_DTS,
    },
    DtsFile {
        path: "globals.d.ts",
        specifier: None,
        content: LITE_GLOBALS_DTS,
    },
    DtsFile {
        path: "vael/ansi.d.ts",
        specifier: Some("vael:ansi"),
        content: VAEL_ANSI_DTS,
    },
    DtsFile {
        path: "vael/archive.d.ts",
        specifier: Some("vael:archive"),
        content: VAEL_ARCHIVE_DTS,
    },
    DtsFile {
        path: "vael/assert.d.ts",
        specifier: Some("vael:assert"),
        content: VAEL_ASSERT_DTS,
    },
    DtsFile {
        path: "vael/chars.d.ts",
        specifier: Some("vael:chars"),
        content: VAEL_CHARS_DTS,
    },
    DtsFile {
        path: "vael/concurrency.d.ts",
        specifier: Some("vael:concurrency"),
        content: VAEL_CONCURRENCY_DTS,
    },
    DtsFile {
        path: "vael/config.d.ts",
        specifier: Some("vael:config"),
        content: VAEL_CONFIG_DTS,
    },
    DtsFile {
        path: "vael/config/dotenv.d.ts",
        specifier: Some("vael:config/dotenv"),
        content: VAEL_CONFIG_DOTENV_DTS,
    },
    DtsFile {
        path: "vael/config/env.d.ts",
        specifier: Some("vael:config/env"),
        content: VAEL_CONFIG_ENV_DTS,
    },
    DtsFile {
        path: "vael/config/json.d.ts",
        specifier: Some("vael:config/json"),
        content: VAEL_CONFIG_JSON_DTS,
    },
    DtsFile {
        path: "vael/config/jsonc.d.ts",
        specifier: Some("vael:config/jsonc"),
        content: VAEL_CONFIG_JSONC_DTS,
    },
    DtsFile {
        path: "vael/config/keepass.d.ts",
        specifier: Some("vael:config/keepass"),
        content: VAEL_CONFIG_KEEPASS_DTS,
    },
    DtsFile {
        path: "vael/config/map.d.ts",
        specifier: Some("vael:config/map"),
        content: VAEL_CONFIG_MAP_DTS,
    },
    DtsFile {
        path: "vael/config/toml.d.ts",
        specifier: Some("vael:config/toml"),
        content: VAEL_CONFIG_TOML_DTS,
    },
    DtsFile {
        path: "vael/config/yaml.d.ts",
        specifier: Some("vael:config/yaml"),
        content: VAEL_CONFIG_YAML_DTS,
    },
    DtsFile {
        path: "vael/console.d.ts",
        specifier: Some("vael:console"),
        content: VAEL_CONSOLE_DTS,
    },
    DtsFile {
        path: "vael/crypto.d.ts",
        specifier: Some("vael:crypto"),
        content: VAEL_CRYPTO_DTS,
    },
    DtsFile {
        path: "vael/darwin/keychain.d.ts",
        specifier: Some("vael:darwin/keychain"),
        content: VAEL_DARWIN_KEYCHAIN_DTS,
    },
    DtsFile {
        path: "vael/darwin/launchd.d.ts",
        specifier: Some("vael:darwin/launchd"),
        content: VAEL_DARWIN_LAUNCHD_DTS,
    },
    DtsFile {
        path: "vael/darwin/plist.d.ts",
        specifier: Some("vael:darwin/plist"),
        content: VAEL_DARWIN_PLIST_DTS,
    },
    DtsFile {
        path: "vael/dotenv.d.ts",
        specifier: Some("vael:dotenv"),
        content: VAEL_DOTENV_DTS,
    },
    DtsFile {
        path: "vael/error.d.ts",
        specifier: Some("vael:error"),
        content: VAEL_ERROR_DTS,
    },
    DtsFile {
        path: "vael/exec.d.ts",
        specifier: Some("vael:exec"),
        content: VAEL_EXEC_DTS,
    },
    DtsFile {
        path: "vael/exec/script.d.ts",
        specifier: Some("vael:exec/script"),
        content: VAEL_EXEC_SCRIPT_DTS,
    },
    DtsFile {
        path: "vael/exec/sh.d.ts",
        specifier: Some("vael:exec/sh"),
        content: VAEL_EXEC_SH_DTS,
    },
    DtsFile {
        path: "vael/exec/bash.d.ts",
        specifier: Some("vael:exec/bash"),
        content: VAEL_EXEC_BASH_DTS,
    },
    DtsFile {
        path: "vael/exec/pwsh.d.ts",
        specifier: Some("vael:exec/pwsh"),
        content: VAEL_EXEC_PWSH_DTS,
    },
    DtsFile {
        path: "vael/exec/powershell.d.ts",
        specifier: Some("vael:exec/powershell"),
        content: VAEL_EXEC_POWERSHELL_DTS,
    },
    DtsFile {
        path: "vael/exec/cmd.d.ts",
        specifier: Some("vael:exec/cmd"),
        content: VAEL_EXEC_CMD_DTS,
    },
    DtsFile {
        path: "vael/exec/python.d.ts",
        specifier: Some("vael:exec/python"),
        content: VAEL_EXEC_PYTHON_DTS,
    },
    DtsFile {
        path: "vael/exec/uv.d.ts",
        specifier: Some("vael:exec/uv"),
        content: VAEL_EXEC_UV_DTS,
    },
    DtsFile {
        path: "vael/exec/node.d.ts",
        specifier: Some("vael:exec/node"),
        content: VAEL_EXEC_NODE_DTS,
    },
    DtsFile {
        path: "vael/exec/deno.d.ts",
        specifier: Some("vael:exec/deno"),
        content: VAEL_EXEC_DENO_DTS,
    },
    DtsFile {
        path: "vael/exec/bun.d.ts",
        specifier: Some("vael:exec/bun"),
        content: VAEL_EXEC_BUN_DTS,
    },
    DtsFile {
        path: "vael/exec/go.d.ts",
        specifier: Some("vael:exec/go"),
        content: VAEL_EXEC_GO_DTS,
    },
    DtsFile {
        path: "vael/exec/dotnet.d.ts",
        specifier: Some("vael:exec/dotnet"),
        content: VAEL_EXEC_DOTNET_DTS,
    },
    DtsFile {
        path: "vael/exec/ruby.d.ts",
        specifier: Some("vael:exec/ruby"),
        content: VAEL_EXEC_RUBY_DTS,
    },
    DtsFile {
        path: "vael/fetch.d.ts",
        specifier: Some("vael:fetch"),
        content: VAEL_FETCH_DTS,
    },
    DtsFile {
        path: "vael/fmt.d.ts",
        specifier: Some("vael:fmt"),
        content: VAEL_FMT_DTS,
    },
    DtsFile {
        path: "vael/fmt/bytes.d.ts",
        specifier: Some("vael:fmt/bytes"),
        content: VAEL_FMT_BYTES_DTS,
    },
    DtsFile {
        path: "vael/fmt/duration.d.ts",
        specifier: Some("vael:fmt/duration"),
        content: VAEL_FMT_DURATION_DTS,
    },
    DtsFile {
        path: "vael/fmt/inspect.d.ts",
        specifier: Some("vael:fmt/inspect"),
        content: VAEL_FMT_INSPECT_DTS,
    },
    DtsFile {
        path: "vael/fmt/printf.d.ts",
        specifier: Some("vael:fmt/printf"),
        content: VAEL_FMT_PRINTF_DTS,
    },
    DtsFile {
        path: "vael/fmt/strip-ansi-code.d.ts",
        specifier: Some("vael:fmt/strip-ansi-code"),
        content: VAEL_FMT_STRIP_ANSI_CODE_DTS,
    },
    DtsFile {
        path: "vael/freebsd/jails.d.ts",
        specifier: Some("vael:freebsd/jails"),
        content: VAEL_FREEBSD_JAILS_DTS,
    },
    DtsFile {
        path: "vael/freebsd/rc.d.ts",
        specifier: Some("vael:freebsd/rc"),
        content: VAEL_FREEBSD_RC_DTS,
    },
    DtsFile {
        path: "vael/fs.d.ts",
        specifier: Some("vael:fs"),
        content: VAEL_FS_DTS,
    },
    DtsFile {
        path: "vael/fs/acl.d.ts",
        specifier: Some("vael:fs/acl"),
        content: VAEL_FS_ACL_DTS,
    },
    DtsFile {
        path: "vael/html.d.ts",
        specifier: Some("vael:html"),
        content: VAEL_HTML_DTS,
    },
    DtsFile {
        path: "vael/keepass.d.ts",
        specifier: Some("vael:keepass"),
        content: VAEL_KEEPASS_DTS,
    },
    DtsFile {
        path: "vael/linux/keyring.d.ts",
        specifier: Some("vael:linux/keyring"),
        content: VAEL_LINUX_KEYRING_DTS,
    },
    DtsFile {
        path: "vael/linux/libsecret.d.ts",
        specifier: Some("vael:linux/libsecret"),
        content: VAEL_LINUX_LIBSECRET_DTS,
    },
    DtsFile {
        path: "vael/linux/mounts.d.ts",
        specifier: Some("vael:linux/mounts"),
        content: VAEL_LINUX_MOUNTS_DTS,
    },
    DtsFile {
        path: "vael/linux/systemd.d.ts",
        specifier: Some("vael:linux/systemd"),
        content: VAEL_LINUX_SYSTEMD_DTS,
    },
    DtsFile {
        path: "vael/log.d.ts",
        specifier: Some("vael:log"),
        content: VAEL_LOG_DTS,
    },
    DtsFile {
        path: "vael/log/file.d.ts",
        specifier: Some("vael:log/file"),
        content: VAEL_LOG_FILE_DTS,
    },
    DtsFile {
        path: "vael/log/json.d.ts",
        specifier: Some("vael:log/json"),
        content: VAEL_LOG_JSON_DTS,
    },
    DtsFile {
        path: "vael/metrics.d.ts",
        specifier: Some("vael:metrics"),
        content: VAEL_METRICS_DTS,
    },
    DtsFile {
        path: "vael/os.d.ts",
        specifier: Some("vael:os"),
        content: VAEL_OS_DTS,
    },
    DtsFile {
        path: "vael/os/dirs.d.ts",
        specifier: Some("vael:os/dirs"),
        content: VAEL_OS_DIRS_DTS,
    },
    DtsFile {
        path: "vael/os/env.d.ts",
        specifier: Some("vael:os/env"),
        content: VAEL_ENV_DTS,
    },
    DtsFile {
        path: "vael/os/keyring.d.ts",
        specifier: Some("vael:os/keyring"),
        content: VAEL_OS_KEYRING_DTS,
    },
    DtsFile {
        path: "vael/os/proc.d.ts",
        specifier: Some("vael:os/proc"),
        content: VAEL_OS_PROC_DTS,
    },
    DtsFile {
        path: "vael/os/release.d.ts",
        specifier: Some("vael:os/release"),
        content: VAEL_OS_RELEASE_DTS,
    },
    DtsFile {
        path: "vael/os/service.d.ts",
        specifier: Some("vael:os/service"),
        content: VAEL_OS_SERVICE_DTS,
    },
    DtsFile {
        path: "vael/os/signals.d.ts",
        specifier: Some("vael:os/signals"),
        content: VAEL_OS_SIGNALS_DTS,
    },
    DtsFile {
        path: "vael/os/sysinfo.d.ts",
        specifier: Some("vael:os/sysinfo"),
        content: VAEL_OS_SYSINFO_DTS,
    },
    DtsFile {
        path: "vael/os/user.d.ts",
        specifier: Some("vael:os/user"),
        content: VAEL_OS_USER_DTS,
    },
    DtsFile {
        path: "vael/otel.d.ts",
        specifier: Some("vael:otel"),
        content: VAEL_OTEL_DTS,
    },
    DtsFile {
        path: "vael/path.d.ts",
        specifier: Some("vael:path"),
        content: VAEL_PATH_DTS,
    },
    DtsFile {
        path: "vael/resilience.d.ts",
        specifier: Some("vael:resilience"),
        content: VAEL_RESILIENCE_DTS,
    },
    DtsFile {
        path: "vael/resilience/http.d.ts",
        specifier: Some("vael:resilience/http"),
        content: VAEL_RESILIENCE_HTTP_DTS,
    },
    DtsFile {
        path: "vael/results.d.ts",
        specifier: Some("vael:results"),
        content: VAEL_RESULTS_DTS,
    },
    DtsFile {
        path: "vael/s3.d.ts",
        specifier: Some("vael:s3"),
        content: VAEL_S3_DTS,
    },
    DtsFile {
        path: "vael/slices.d.ts",
        specifier: Some("vael:slices"),
        content: VAEL_SLICES_DTS,
    },
    DtsFile {
        path: "vael/ssh.d.ts",
        specifier: Some("vael:ssh"),
        content: VAEL_SSH_DTS,
    },
    DtsFile {
        path: "vael/stdio.d.ts",
        specifier: Some("vael:stdio"),
        content: VAEL_STDIO_DTS,
    },
    DtsFile {
        path: "vael/strings.d.ts",
        specifier: Some("vael:strings"),
        content: VAEL_STRINGS_DTS,
    },
    DtsFile {
        path: "vael/template.d.ts",
        specifier: Some("vael:template"),
        content: VAEL_TEMPLATE_DTS,
    },
    DtsFile {
        path: "vael/test.d.ts",
        specifier: Some("vael:test"),
        content: VAEL_TEST_DTS,
    },
    DtsFile {
        path: "vael/trace.d.ts",
        specifier: Some("vael:trace"),
        content: VAEL_TRACE_DTS,
    },
    DtsFile {
        path: "vael/unix/rlimit.d.ts",
        specifier: Some("vael:unix/rlimit"),
        content: VAEL_UNIX_RLIMIT_DTS,
    },
    DtsFile {
        path: "vael/unix/signals.d.ts",
        specifier: Some("vael:unix/signals"),
        content: VAEL_UNIX_SIGNALS_DTS,
    },
    DtsFile {
        path: "vael/unix/user.d.ts",
        specifier: Some("vael:unix/user"),
        content: VAEL_UNIX_USER_DTS,
    },
    DtsFile {
        path: "vael/uuid.d.ts",
        specifier: Some("vael:uuid"),
        content: VAEL_UUID_DTS,
    },
    DtsFile {
        path: "vael/uuid/v4.d.ts",
        specifier: Some("vael:uuid/v4"),
        content: VAEL_UUID_V4_DTS,
    },
    DtsFile {
        path: "vael/uuid/v7.d.ts",
        specifier: Some("vael:uuid/v7"),
        content: VAEL_UUID_V7_DTS,
    },
    DtsFile {
        path: "vael/win32/accounts.d.ts",
        specifier: Some("vael:win32/accounts"),
        content: VAEL_WIN32_ACCOUNTS_DTS,
    },
    DtsFile {
        path: "vael/win32/cred.d.ts",
        specifier: Some("vael:win32/cred"),
        content: VAEL_WIN32_CRED_DTS,
    },
    DtsFile {
        path: "vael/win32/env.d.ts",
        specifier: Some("vael:win32/env"),
        content: VAEL_WIN32_ENV_DTS,
    },
    DtsFile {
        path: "vael/win32/pe.d.ts",
        specifier: Some("vael:win32/pe"),
        content: VAEL_WIN32_PE_DTS,
    },
    DtsFile {
        path: "vael/win32/registry.d.ts",
        specifier: Some("vael:win32/registry"),
        content: VAEL_WIN32_REGISTRY_DTS,
    },
    DtsFile {
        path: "vael/win32/scheduler.d.ts",
        specifier: Some("vael:win32/scheduler"),
        content: VAEL_WIN32_SCHEDULER_DTS,
    },
    DtsFile {
        path: "vael/win32/service.d.ts",
        specifier: Some("vael:win32/service"),
        content: VAEL_WIN32_SERVICE_DTS,
    },
    DtsFile {
        path: "vael/win32/shortcut.d.ts",
        specifier: Some("vael:win32/shortcut"),
        content: VAEL_WIN32_SHORTCUT_DTS,
    },
    DtsFile {
        path: "node/assert.d.ts",
        specifier: Some("node:assert"),
        content: NODE_ASSERT_DTS,
    },
    DtsFile {
        path: "node/assert/strict.d.ts",
        specifier: Some("node:assert/strict"),
        content: NODE_ASSERT_STRICT_DTS,
    },
    DtsFile {
        path: "node/async_hooks.d.ts",
        specifier: Some("node:async_hooks"),
        content: NODE_ASYNC_HOOKS_DTS,
    },
    DtsFile {
        path: "node/buffer.d.ts",
        specifier: Some("node:buffer"),
        content: NODE_BUFFER_DTS,
    },
    DtsFile {
        path: "node/child_process.d.ts",
        specifier: Some("node:child_process"),
        content: NODE_CHILD_PROCESS_DTS,
    },
    DtsFile {
        path: "node/console.d.ts",
        specifier: Some("node:console"),
        content: NODE_CONSOLE_DTS,
    },
    DtsFile {
        path: "node/constants.d.ts",
        specifier: Some("node:constants"),
        content: NODE_CONSTANTS_DTS,
    },
    DtsFile {
        path: "node/crypto.d.ts",
        specifier: Some("node:crypto"),
        content: NODE_CRYPTO_DTS,
    },
    DtsFile {
        path: "node/dgram.d.ts",
        specifier: Some("node:dgram"),
        content: NODE_DGRAM_DTS,
    },
    DtsFile {
        path: "node/diagnostics_channel.d.ts",
        specifier: Some("node:diagnostics_channel"),
        content: NODE_DIAGNOSTICS_CHANNEL_DTS,
    },
    DtsFile {
        path: "node/dns.d.ts",
        specifier: Some("node:dns"),
        content: NODE_DNS_DTS,
    },
    DtsFile {
        path: "node/dns/promises.d.ts",
        specifier: Some("node:dns/promises"),
        content: NODE_DNS_PROMISES_DTS,
    },
    DtsFile {
        path: "node/events.d.ts",
        specifier: Some("node:events"),
        content: NODE_EVENTS_DTS,
    },
    DtsFile {
        path: "node/fs.d.ts",
        specifier: Some("node:fs"),
        content: NODE_FS_DTS,
    },
    DtsFile {
        path: "node/fs-promises.d.ts",
        specifier: Some("node:fs/promises"),
        content: NODE_FS_PROMISES_DTS,
    },
    DtsFile {
        path: "node/http.d.ts",
        specifier: Some("node:http"),
        content: NODE_HTTP_DTS,
    },
    DtsFile {
        path: "node/http2.d.ts",
        specifier: Some("node:http2"),
        content: NODE_HTTP2_DTS,
    },
    DtsFile {
        path: "node/https.d.ts",
        specifier: Some("node:https"),
        content: NODE_HTTPS_DTS,
    },
    DtsFile {
        path: "node/module.d.ts",
        specifier: Some("node:module"),
        content: NODE_MODULE_DTS,
    },
    DtsFile {
        path: "node/net.d.ts",
        specifier: Some("node:net"),
        content: NODE_NET_DTS,
    },
    DtsFile {
        path: "node/os.d.ts",
        specifier: Some("node:os"),
        content: NODE_OS_DTS,
    },
    DtsFile {
        path: "node/path.d.ts",
        specifier: Some("node:path"),
        content: NODE_PATH_DTS,
    },
    DtsFile {
        path: "node/path/posix.d.ts",
        specifier: Some("node:path/posix"),
        content: NODE_PATH_POSIX_DTS,
    },
    DtsFile {
        path: "node/path/win32.d.ts",
        specifier: Some("node:path/win32"),
        content: NODE_PATH_WIN32_DTS,
    },
    DtsFile {
        path: "node/perf_hooks.d.ts",
        specifier: Some("node:perf_hooks"),
        content: NODE_PERF_HOOKS_LITE_DTS,
    },
    DtsFile {
        path: "node/process.d.ts",
        specifier: Some("node:process"),
        content: NODE_PROCESS_DTS,
    },
    DtsFile {
        path: "node/querystring.d.ts",
        specifier: Some("node:querystring"),
        content: NODE_QUERYSTRING_DTS,
    },
    DtsFile {
        path: "node/readline.d.ts",
        specifier: Some("node:readline"),
        content: NODE_READLINE_DTS,
    },
    DtsFile {
        path: "node/readline/promises.d.ts",
        specifier: Some("node:readline/promises"),
        content: NODE_READLINE_PROMISES_DTS,
    },
    DtsFile {
        path: "node/stream.d.ts",
        specifier: Some("node:stream"),
        content: NODE_STREAM_DTS,
    },
    DtsFile {
        path: "node/stream/consumers.d.ts",
        specifier: Some("node:stream/consumers"),
        content: NODE_STREAM_CONSUMERS_DTS,
    },
    DtsFile {
        path: "node/stream/promises.d.ts",
        specifier: Some("node:stream/promises"),
        content: NODE_STREAM_PROMISES_DTS,
    },
    DtsFile {
        path: "node/stream/web.d.ts",
        specifier: Some("node:stream/web"),
        content: NODE_STREAM_WEB_DTS,
    },
    DtsFile {
        path: "node/string_decoder.d.ts",
        specifier: Some("node:string_decoder"),
        content: NODE_STRING_DECODER_DTS,
    },
    DtsFile {
        path: "node/timers.d.ts",
        specifier: Some("node:timers"),
        content: NODE_TIMERS_DTS,
    },
    DtsFile {
        path: "node/timers/promises.d.ts",
        specifier: Some("node:timers/promises"),
        content: NODE_TIMERS_PROMISES_DTS,
    },
    DtsFile {
        path: "node/tls.d.ts",
        specifier: Some("node:tls"),
        content: NODE_TLS_DTS,
    },
    DtsFile {
        path: "node/tty.d.ts",
        specifier: Some("node:tty"),
        content: NODE_TTY_LITE_DTS,
    },
    DtsFile {
        path: "node/url.d.ts",
        specifier: Some("node:url"),
        content: NODE_URL_DTS,
    },
    DtsFile {
        path: "node/util.d.ts",
        specifier: Some("node:util"),
        content: NODE_UTIL_DTS,
    },
    DtsFile {
        path: "node/util/types.d.ts",
        specifier: Some("node:util/types"),
        content: NODE_UTIL_TYPES_DTS,
    },
    DtsFile {
        path: "node/v8.d.ts",
        specifier: Some("node:v8"),
        content: NODE_V8_DTS,
    },
    DtsFile {
        path: "node/vm.d.ts",
        specifier: Some("node:vm"),
        content: NODE_VM_DTS,
    },
    DtsFile {
        path: "node/sys.d.ts",
        specifier: Some("node:sys"),
        content: NODE_SYS_DTS,
    },
    DtsFile {
        path: "node/punycode.d.ts",
        specifier: Some("node:punycode"),
        content: NODE_PUNYCODE_DTS,
    },
    DtsFile {
        path: "node/test.d.ts",
        specifier: Some("node:test"),
        content: NODE_TEST_DTS,
    },
    DtsFile {
        path: "node/test/reporters.d.ts",
        specifier: Some("node:test/reporters"),
        content: NODE_TEST_REPORTERS_DTS,
    },
    DtsFile {
        path: "node/sqlite.d.ts",
        specifier: Some("node:sqlite"),
        content: NODE_SQLITE_DTS,
    },
    DtsFile {
        path: "node/sea.d.ts",
        specifier: Some("node:sea"),
        content: NODE_SEA_DTS,
    },
    DtsFile {
        path: "node/quic.d.ts",
        specifier: Some("node:quic"),
        content: NODE_QUIC_DTS,
    },
    DtsFile {
        path: "node/ffi.d.ts",
        specifier: Some("node:ffi"),
        content: NODE_FFI_DTS,
    },
    DtsFile {
        path: "node/repl.d.ts",
        specifier: Some("node:repl"),
        content: NODE_REPL_DTS,
    },
    DtsFile {
        path: "node/worker_threads.d.ts",
        specifier: Some("node:worker_threads"),
        content: NODE_WORKER_THREADS_DTS,
    },
    DtsFile {
        path: "node/zlib.d.ts",
        specifier: Some("node:zlib"),
        content: NODE_ZLIB_DTS,
    },
];

const AGE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:age",
    exports: &[
        "generateIdentity",
        "identityToRecipient",
        "encrypt",
        "decrypt",
        "inspect",
    ],
    has_default: false,
};

const AMQP_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:amqp",
    exports: &["AmqpError", "connect"],
    has_default: false,
};

const ANSI_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:ansi",
    exports: &[
        "BEL",
        "CSI",
        "ColorLevel",
        "CursorShape",
        "ESC",
        "OSC",
        "RESET",
        "ST",
        "beep",
        "bg",
        "bgBlack",
        "bgBlue",
        "bgBrightBlack",
        "bgBrightBlue",
        "bgBrightCyan",
        "bgBrightGreen",
        "bgBrightMagenta",
        "bgBrightRed",
        "bgBrightWhite",
        "bgBrightYellow",
        "bgCyan",
        "bgGreen",
        "bgHex",
        "bgMagenta",
        "bgRed",
        "bgRgb24",
        "bgRgb256",
        "bgWhite",
        "bgYellow",
        "black",
        "blink",
        "blue",
        "bold",
        "brightBlack",
        "brightBlue",
        "brightCyan",
        "brightGreen",
        "brightMagenta",
        "brightRed",
        "brightWhite",
        "brightYellow",
        "clearScreen",
        "cursorBack",
        "cursorDown",
        "cursorForward",
        "cursorHide",
        "cursorHome",
        "cursorHorizontalAbsolute",
        "cursorMove",
        "cursorNextLine",
        "cursorPrevLine",
        "cursorRestore",
        "cursorSave",
        "cursorShape",
        "cursorShow",
        "cursorTo",
        "cursorUp",
        "cyan",
        "detectColorLevel",
        "dim",
        "disableLineWrap",
        "enableLineWrap",
        "enterAltScreen",
        "eraseLine",
        "eraseLineToEnd",
        "eraseLineToStart",
        "eraseLines",
        "eraseScreen",
        "eraseScreenToEnd",
        "eraseScreenToStart",
        "eraseScrollback",
        "exitAltScreen",
        "fg",
        "gray",
        "green",
        "hex",
        "hidden",
        "hyperlink",
        "inverse",
        "isColorEnabled",
        "italic",
        "magenta",
        "overline",
        "red",
        "reset",
        "rgb",
        "rgb24",
        "rgb256",
        "scrollDown",
        "scrollUp",
        "setColorLevel",
        "setTitle",
        "strikethrough",
        "stripAnsi",
        "style",
        "syncOutput",
        "syncOutputEnd",
        "syncOutputStart",
        "truncate",
        "underline",
        "visibleWidth",
        "white",
        "wrap",
        "yellow",
    ],
    has_default: false,
};

const ARCHIVE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:archive",
    exports: &[
        "ArchiveError",
        "create",
        "createSync",
        "detectFormat",
        "extract",
        "extractSync",
        "list",
        "listSync",
        "packBytesSync",
        "readEntry",
        "readEntrySync",
        "unpackBytesSync",
    ],
    has_default: false,
};

const ASSERT_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:assert",
    exports: &[
        "assert",
        "AssertionError",
        "ok",
        "equals",
        "notEquals",
        "strictEquals",
        "notStrictEquals",
        "fail",
        "throws",
        "doesNotThrow",
        "rejects",
        "doesNotReject",
    ],
    has_default: true,
};

const CHARS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:chars",
    exports: &[
        "isChar",
        "isAscii",
        "isLatin1",
        "isControl",
        "isDigit",
        "isLetter",
        "isLetterOrDigit",
        "isLower",
        "isUpper",
        "isPunc",
        "isPunct",
        "isSpace",
        "isSymbol",
        "toLower",
        "toUpper",
    ],
    has_default: false,
};

const CONCURRENCY_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:concurrency",
    exports: &[
        "CancellationSignal",
        "CancellationSource",
        "ConcurrencyError",
        "Deferred",
        "Latch",
        "Mutex",
        "Queue",
        "Scope",
        "Semaphore",
        "all",
        "allSettled",
        "hasTimers",
        "linkSignals",
        "map",
        "race",
        "raceOk",
        "scoped",
        "sleep",
        "timeout",
    ],
    has_default: false,
};

const CONSOLE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:console",
    exports: &["log", "debug", "info", "warn", "error"],
    has_default: true,
};

const LOG_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:log",
    exports: &[
        "ConsoleProvider",
        "FileLogger",
        "FileProvider",
        "JsonProvider",
        "LogLevel",
        "Logger",
        "MemoryProvider",
        "NoopProvider",
        "SecretRedactor",
        "TelemetryError",
        "createFileLogger",
        "createJsonLogger",
        "createLogFilter",
        "createLogger",
        "defineLogProvider",
        "getDefaultProvider",
        "getGlobalLogger",
        "getLogFilter",
        "parseLogFilter",
        "resetDefaultProvider",
        "resetGlobalLogger",
        "resetLogFilter",
        "setDefaultProvider",
        "setGlobalLogger",
        "setLogFilter",
    ],
    has_default: false,
};

const LOG_JSON_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:log/json",
    exports: &[
        "JsonProvider",
        "createJsonLogger",
        "formatJson",
        "formatNdjson",
    ],
    has_default: false,
};

const LOG_FILE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:log/file",
    exports: &["FileLogger", "FileProvider", "createFileLogger"],
    has_default: false,
};

const METRICS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:metrics",
    exports: &[
        "ConsoleMeterProvider",
        "MemoryMeterProvider",
        "NoopMeterProvider",
        "createMeter",
        "defineMeterProvider",
        "getMeter",
        "getMeterProvider",
        "renderConsoleSummary",
        "renderPrometheus",
        "setMeterProvider",
        "snapshotMetrics",
    ],
    has_default: false,
};

const TRACE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:trace",
    exports: &[
        "ConsoleTracerProvider",
        "MemoryTracerProvider",
        "NoopTracerProvider",
        "Span",
        "Tracer",
        "activeContext",
        "defineTracerProvider",
        "disableAutoInstrumentation",
        "enableAutoInstrumentation",
        "extractBaggage",
        "extractTraceContext",
        "formatBaggage",
        "formatTraceparent",
        "getActiveSpan",
        "getBaggage",
        "getBaggageEntry",
        "getTracer",
        "getTracerProvider",
        "injectBaggageHeader",
        "injectTraceHeaders",
        "parseBaggage",
        "parseTraceparent",
        "parseTracestate",
        "setTracerProvider",
        "startSpan",
        "withBaggage",
        "withContext",
        "withSpan",
    ],
    has_default: false,
};

const CRON_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:cron",
    exports: &["cron", "next", "activeJobs", "CronError"],
    has_default: false,
};

const CRYPTO_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:crypto",
    exports: &[
        "generateEnvelopeKey",
        "randomBytes",
        "randomInt",
        "scrypt",
        "scryptAsync",
        "encrypt",
        "decrypt",
        "createEncryptor",
        "createDecryptor",
        "createHash",
        "createHmac",
        "hashAsync",
        "hmacAsync",
        "hmacVerify",
        "hmacVerifyAsync",
        "pbkdf2",
        "pbkdf2Async",
        "bcryptHash",
        "bcryptHashAsync",
        "bcryptVerify",
        "bcryptVerifyAsync",
        "shamirSplit",
        "shamirSplitAsync",
        "shamirCombine",
        "shamirCombineAsync",
        "blake3",
        "blake3Keyed",
        "blake3DeriveKey",
        "blake2b",
        "blake2s",
        "timingSafeEqual",
    ],
    has_default: false,
};

const DB_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:db",
    exports: &[
        "DbError",
        "col",
        "defineDbProvider",
        "deleteFrom",
        "func",
        "insertInto",
        "listDbProviders",
        "open",
        "openSqlite",
        "registerDbProvider",
        "select",
        "sql",
        "table",
        "unregisterDbProvider",
        "update",
    ],
    has_default: false,
};

const DB_MIGRATE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:db/migrate",
    exports: &[
        "DbError",
        "down",
        "flatten",
        "loadMigrations",
        "plan",
        "reconcile",
        "status",
        "up",
        "verify",
    ],
    has_default: false,
};

const ERROR_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:error",
    exports: &[
        "CancelledError",
        "Panic",
        "TaggedError",
        "TimeoutError",
        "UnhandledError",
        "VaelError",
        "causeChain",
        "findCause",
        "formatError",
        "hasCode",
        "isPanic",
        "isTaggedError",
        "matchError",
        "matchErrorPartial",
        "panic",
    ],
    has_default: false,
};

const EXEC_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec",
    exports: &[
        "ChildProcess",
        "Command",
        "CommandError",
        "FileLock",
        "NotFoundOnPathError",
        "Output",
        "PathFinder",
        "addLogger",
        "clearLoggers",
        "cmd",
        "exec",
        "execSync",
        "lockFile",
        "lockFileSync",
        "pathFinder",
        "run",
        "runSync",
        "spawn",
        "splitArgs",
        "which",
        "whichAll",
        "whichAllSync",
        "whichSync",
    ],
    has_default: false,
};

const EXEC_SCRIPT_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/script",
    exports: &[
        "CommandError",
        "ScriptOutput",
        "exec",
        "execFile",
        "execFileSync",
        "execSync",
        "parse",
        "run",
        "runFile",
        "runFileSync",
        "runSync",
        "validate",
    ],
    has_default: false,
};

const EXEC_SH_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/sh",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_BASH_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/bash",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_PWSH_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/pwsh",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_POWERSHELL_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/powershell",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_CMD_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/cmd",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_PYTHON_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/python",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_UV_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/uv",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_NODE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/node",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_DENO_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/deno",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_BUN_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/bun",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_GO_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/go",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_DOTNET_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/dotnet",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const EXEC_RUBY_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:exec/ruby",
    exports: &[
        "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
    ],
    has_default: false,
};

const FETCH_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fetch",
    exports: &[
        "FetchError",
        "fetch",
        "fetchSync",
        "download",
        "downloadSync",
    ],
    has_default: false,
};

const S3_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:s3",
    exports: &[
        "DEFAULT_MAX_KEYS",
        "DEFAULT_MAX_READ_BYTES",
        "DEFAULT_MULTIPART_THRESHOLD_BYTES",
        "DEFAULT_PART_SIZE_BYTES",
        "MAX_PART_COUNT",
        "S3Client",
        "S3Error",
        "S3File",
        "S3MultipartWriter",
    ],
    has_default: false,
};

const FMT_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fmt",
    exports: &[
        "echo",
        "echof",
        "eerrorf",
        "eprint",
        "eprintf",
        "errorf",
        "formatBytes",
        "formatDuration",
        "inspect",
        "print",
        "printf",
        "setNoColor",
        "sprintf",
        "stripAnsiCode",
        "write",
        "writeLine",
    ],
    has_default: false,
};

const FMT_BYTES_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fmt/bytes",
    exports: &["format", "formatBytes"],
    has_default: false,
};

const FMT_DURATION_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fmt/duration",
    exports: &["format", "formatDuration"],
    has_default: false,
};

const FMT_INSPECT_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fmt/inspect",
    exports: &["inspect", "setNoColor"],
    has_default: false,
};

const FMT_PRINTF_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fmt/printf",
    exports: &[
        "echo",
        "echof",
        "eerrorf",
        "eprint",
        "eprintf",
        "errorf",
        "print",
        "printf",
        "setNoColor",
        "sprintf",
        "write",
        "writeLine",
    ],
    has_default: false,
};

const FMT_STRIP_ANSI_CODE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fmt/strip-ansi-code",
    exports: &["stripAnsiCode"],
    has_default: false,
};

const CONFIG_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config",
    exports: &[
        "ConfigError",
        "SecretValue",
        "ConfigSnapshot",
        "ConfigBuilder",
        "createBuilder",
        "buildConfig",
        "buildConfigSync",
        "map",
        "env",
        "dotenvFile",
        "jsonFile",
        "jsoncFile",
        "tomlFile",
        "yamlFile",
        "defineProvider",
    ],
    has_default: false,
};

const CONFIG_DOTENV_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config/dotenv",
    exports: &["dotenvFile"],
    has_default: false,
};

const CONFIG_ENV_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config/env",
    exports: &["env"],
    has_default: false,
};

const CONFIG_JSON_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config/json",
    exports: &["jsonFile"],
    has_default: false,
};

const CONFIG_JSONC_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config/jsonc",
    exports: &["jsoncFile"],
    has_default: false,
};

const CONFIG_KEEPASS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config/keepass",
    exports: &["keepassFile"],
    has_default: false,
};

const CONFIG_MAP_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config/map",
    exports: &["map"],
    has_default: false,
};

const CONFIG_TOML_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config/toml",
    exports: &["tomlFile"],
    has_default: false,
};

const CONFIG_YAML_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:config/yaml",
    exports: &["yamlFile"],
    has_default: false,
};

const DOTENV_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:dotenv",
    exports: &[
        "parse",
        "parseDocument",
        "stringify",
        "stringifyDocument",
        "expand",
        "load",
        "DotenvDocument",
    ],
    has_default: false,
};

const ENV_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/env",
    exports: &[
        "EnvDiff",
        "UnpermittedCommandError",
        "get",
        "set",
        "has",
        "remove",
        "toObject",
        "merge",
        "union",
        "proxy",
        "home",
        "hostname",
        "shell",
        "os",
        "user",
        "path",
        "getPath",
        "setPath",
        "splitPath",
        "joinPath",
        "prependPath",
        "appendPath",
        "hasPath",
        "removePath",
        "replacePath",
        "expand",
        "expandAsync",
    ],
    has_default: false,
};

const HTML_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:html",
    exports: &[
        "parse",
        "parseFragment",
        "HtmlDocument",
        "HtmlElement",
        "ClassList",
        "HtmlError",
    ],
    has_default: false,
};

const FS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fs",
    exports: &[
        "AlreadyExistsError",
        "NotFoundError",
        "SubdirectoryMoveError",
        "WalkError",
        "chmod",
        "chmodSync",
        "chown",
        "chownSync",
        "copyFile",
        "copyFileSync",
        "cp",
        "cpSync",
        "create",
        "createSync",
        "cwd",
        "emptyDir",
        "emptyDirSync",
        "ensureDir",
        "ensureDirSync",
        "ensureFile",
        "ensureFileSync",
        "ensureLink",
        "ensureLinkSync",
        "ensureSymlink",
        "ensureSymlinkSync",
        "expandGlob",
        "expandGlobSync",
        "gid",
        "isAlreadyExistsError",
        "isDir",
        "isDirSync",
        "isFile",
        "isFileSync",
        "isNotFoundError",
        "isPermissionDeniedError",
        "link",
        "linkSync",
        "lstat",
        "lstatSync",
        "mkdir",
        "mkdirSync",
        "mkdtemp",
        "mkdtempSync",
        "mktemp",
        "mktempSync",
        "move",
        "moveSync",
        "open",
        "openSync",
        "readFile",
        "readFileSync",
        "readJson",
        "readJsonSync",
        "readTextFile",
        "readTextFileLines",
        "readTextFileLinesSync",
        "readTextFileSync",
        "readdir",
        "readdirSync",
        "readlink",
        "readlinkSync",
        "realpath",
        "realpathSync",
        "rename",
        "renameSync",
        "rm",
        "rmSync",
        "stat",
        "statSync",
        "symlink",
        "symlinkSync",
        "truncate",
        "truncateSync",
        "uid",
        "umask",
        "utimes",
        "utimesSync",
        "walk",
        "walkSync",
        "writeFile",
        "writeFileAtomic",
        "writeFileAtomicSync",
        "writeFileSync",
        "writeJson",
        "writeJsonSync",
        "writeTextFile",
        "writeTextFileSync",
    ],
    has_default: false,
};

const FS_ACL_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:fs/acl",
    exports: &[
        "AclError",
        "capabilities",
        "getAclSync",
        "getModeSync",
        "getXattrSync",
        "listXattrsSync",
        "removeXattrSync",
        "setAclSync",
        "setModeSync",
        "setXattrSync",
    ],
    has_default: false,
};

const HTTP_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:http",
    exports: &[
        "HttpError",
        "HttpRequest",
        "HttpResponse",
        "ServeMux",
        "createRouter",
        "response",
        "json",
        "html",
        "text",
        "redirect",
        "noContent",
        "setCookie",
        "httpError",
        "badRequest",
        "unauthorized",
        "forbidden",
        "notFound",
        "conflict",
        "methodNotAllowed",
        "recover",
        "requestId",
        "logger",
        "securityHeaders",
        "cors",
        "compose",
        "serve",
        "parseCookies",
        "formatSetCookie",
    ],
    has_default: false,
};

const KEEPASS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:keepass",
    exports: &[
        "KeePassError",
        "create",
        "open",
        "openSync",
        "openFile",
        "openFileSync",
        "parseOtpUri",
        "totp",
        "hotp",
        "verifyTotp",
        "verifyHotp",
        "Database",
    ],
    has_default: false,
};

const NATS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:nats",
    exports: &["NatsError", "connect"],
    has_default: false,
};

const OS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os",
    exports: &[
        "platform", "arch", "WINDOWS", "LINUX", "DARWIN", "FREEBSD", "UNIX", "EOL", "PATH_SEP",
        "DIR_SEP", "DEV_NULL", "EXE_EXT",
    ],
    has_default: false,
};

const OS_DIRS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/dirs",
    exports: &[
        "cacheDir",
        "configDir",
        "dataDir",
        "desktopDir",
        "documentsDir",
        "downloadsDir",
        "homeDir",
        "localDataDir",
        "picturesDir",
        "runtimeDir",
        "specialFolder",
        "stateDir",
        "tempDir",
        "xdgDirs",
    ],
    has_default: false,
};

const OS_RELEASE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/release",
    exports: &["release", "parseOsRelease", "parseSystemVersionPlist"],
    has_default: false,
};

const OS_USER_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/user",
    exports: &[
        "current",
        "currentAsync",
        "lookup",
        "lookupAsync",
        "lookupGroup",
        "lookupGroupAsync",
        "groups",
        "groupsAsync",
        "isElevated",
    ],
    has_default: false,
};

const OS_SIGNALS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/signals",
    exports: &["SIGNALS", "on", "once", "off", "waitFor", "send", "raise"],
    has_default: false,
};

const OS_SYSINFO_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/sysinfo",
    exports: &[
        "hostname",
        "uptime",
        "cpus",
        "memory",
        "diskUsage",
        "loadavg",
        "networkInterfaces",
    ],
    has_default: false,
};

const OS_PROC_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/proc",
    exports: &["current", "list", "get", "findByName", "isRunning"],
    has_default: false,
};

const OTEL_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:otel",
    exports: &[
        "OtelError",
        "OtlpExporter",
        "OtlpLogProvider",
        "OtlpMeterProvider",
        "OtlpTracerProvider",
        "configureOtel",
        "createOtlpExporter",
        "flush",
        "shutdown",
    ],
    has_default: false,
};

const PATH_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:path",
    exports: &[
        "posix",
        "win32",
        "join",
        "normalize",
        "basename",
        "dirname",
        "extname",
        "isAbsolute",
        "parse",
        "format",
        "common",
        "resolve",
        "relative",
        "toNamespacedPath",
        "SEPARATOR",
        "DELIMITER",
        "SEPARATOR_PATTERN",
        "sep",
        "delimiter",
    ],
    has_default: false,
};

const REDIS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:redis",
    exports: &["RedisError", "connect"],
    has_default: false,
};

const RESILIENCE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:resilience",
    exports: &[
        "Bulkhead",
        "CircuitBreaker",
        "Delay",
        "ManualClock",
        "Pipeline",
        "Policy",
        "RateLimiter",
        "ResilienceError",
        "SystemClock",
        "outcomeToResult",
        "retry",
        "retrySync",
    ],
    has_default: false,
};

const RESILIENCE_HTTP_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:resilience/http",
    exports: &["mayRetryMethod", "retryAfter", "retryStatus"],
    has_default: false,
};

const RESULTS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:results",
    exports: &[
        "Fail",
        "Ok",
        "Result",
        "ResultError",
        "all",
        "allSettled",
        "allSettledSync",
        "allSync",
        "fail",
        "failFrom",
        "fromNullable",
        "fromPredicate",
        "gen",
        "isFail",
        "isOk",
        "isResult",
        "match",
        "ok",
        "partition",
        "partitionSync",
        "step",
        "tryCatch",
        "tryCatchSync",
    ],
    has_default: false,
};

const SLICES_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:slices",
    exports: &[
        "Slice",
        "ReadOnlySlice",
        "CharSlice",
        "ReadOnlyCharSlice",
        "slice",
        "readonlySlice",
        "charSlice",
        "isSlice",
        "readonlyCharSlice",
    ],
    has_default: false,
};

const SSH_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:ssh",
    exports: &[
        "MAX_COMMAND_BYTES",
        "MAX_OUTPUT_BYTES",
        "DEFAULT_CONNECT_TIMEOUT_MS",
        "DEFAULT_EXEC_TIMEOUT_MS",
        "connect",
        "connectSync",
    ],
    has_default: false,
};

const STDIO_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:stdio",
    exports: &[
        "MAX_BYTES",
        "Readable",
        "Writable",
        "StdioError",
        "stdin",
        "stdout",
        "stderr",
    ],
    has_default: false,
};

const STRINGS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:strings",
    exports: &[
        "equalFold",
        "startsWithFold",
        "endsWithFold",
        "indexOfFold",
        "lastIndexOfFold",
        "trim",
        "trimStart",
        "trimEnd",
    ],
    has_default: false,
};

const TEMPLATE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:template",
    exports: &["render", "compile", "createTemplateSet", "escapeHtml"],
    has_default: true,
};

const TEST_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:test",
    exports: &["MAX_TESTS", "TestFailureError", "test", "run"],
    has_default: true,
};

const UUID_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:uuid",
    exports: &["v4", "v7"],
    has_default: false,
};

const UUID_V4_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:uuid/v4",
    exports: &["v4"],
    has_default: true,
};

const UUID_V7_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:uuid/v7",
    exports: &["v7"],
    has_default: true,
};

const WIN32_ACCOUNTS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:win32/accounts",
    exports: &[
        "isAvailable",
        "listUsers",
        "listUsersSync",
        "getUser",
        "getUserSync",
        "createUser",
        "createUserSync",
        "updateUser",
        "updateUserSync",
        "deleteUser",
        "deleteUserSync",
        "listGroups",
        "listGroupsSync",
        "getGroup",
        "getGroupSync",
        "createGroup",
        "createGroupSync",
        "deleteGroup",
        "deleteGroupSync",
        "listGroupMembers",
        "listGroupMembersSync",
        "addGroupMember",
        "addGroupMemberSync",
        "removeGroupMember",
        "removeGroupMemberSync",
    ],
    has_default: false,
};

const WIN32_CRED_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:win32/cred",
    exports: &[
        "isAvailable",
        "getSecret",
        "getSecretSync",
        "getSecretString",
        "getSecretStringSync",
        "saveSecret",
        "saveSecretSync",
        "removeSecret",
        "removeSecretSync",
        "listSecrets",
        "listSecretsSync",
        "listAccounts",
        "listAccountsSync",
    ],
    has_default: false,
};

const WIN32_ENV_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:win32/env",
    exports: &[
        "isAvailable",
        "get",
        "getSync",
        "set",
        "setSync",
        "setExpand",
        "setExpandSync",
        "remove",
        "removeSync",
        "list",
        "listSync",
        "getPath",
        "getPathSync",
        "appendPath",
        "appendPathSync",
        "prependPath",
        "prependPathSync",
        "removePath",
        "removePathSync",
        "broadcastChange",
        "broadcastChangeSync",
    ],
    has_default: false,
};

const WIN32_PE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:win32/pe",
    exports: &[
        "isAvailable",
        "canVerifySignature",
        "parseVersionInfo",
        "readVersionInfo",
        "readVersionInfoSync",
        "verifySignature",
        "verifySignatureSync",
    ],
    has_default: false,
};

const WIN32_REGISTRY_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:win32/registry",
    exports: &[
        "isAvailable",
        "parseRegistryPath",
        "getValue",
        "getValueSync",
        "setValue",
        "setValueSync",
        "deleteValue",
        "deleteValueSync",
        "deleteKey",
        "deleteKeySync",
        "deleteTree",
        "deleteTreeSync",
        "listKeys",
        "listKeysSync",
        "listValues",
        "listValuesSync",
        "statKey",
        "statKeySync",
        "openKey",
        "openKeySync",
        "createKey",
        "createKeySync",
    ],
    has_default: false,
};

const WIN32_SCHEDULER_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:win32/scheduler",
    exports: &[
        "isAvailable",
        "buildTaskXml",
        "parseTaskXml",
        "list",
        "listSync",
        "get",
        "getSync",
        "register",
        "registerSync",
        "registerXml",
        "registerXmlSync",
        "deleteTask",
        "deleteTaskSync",
        "run",
        "runSync",
        "stop",
        "stopSync",
        "setEnabled",
        "setEnabledSync",
    ],
    has_default: false,
};

const WIN32_SERVICE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:win32/service",
    exports: &[
        "isAvailable",
        "list",
        "listSync",
        "status",
        "statusSync",
        "config",
        "configSync",
        "start",
        "startSync",
        "stop",
        "stopSync",
        "restart",
        "restartSync",
        "create",
        "createSync",
        "deleteService",
        "deleteServiceSync",
        "setStartType",
        "setStartTypeSync",
        "waitForState",
        "waitForStateSync",
    ],
    has_default: false,
};

const WIN32_SHORTCUT_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:win32/shortcut",
    exports: &["isAvailable", "create", "createSync", "read", "readSync"],
    has_default: false,
};

const UNIX_RLIMIT_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:unix/rlimit",
    exports: &["isAvailable", "get", "set"],
    has_default: false,
};

const UNIX_SIGNALS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:unix/signals",
    exports: &[
        "UnixSignal",
        "isAvailable",
        "listSignals",
        "signalNumber",
        "signalName",
        "kill",
        "raise",
    ],
    has_default: false,
};

const UNIX_USER_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:unix/user",
    exports: &[
        "isAvailable",
        "uid",
        "euid",
        "gid",
        "egid",
        "groups",
        "groupsSync",
        "getPasswd",
        "getPasswdSync",
        "getGroup",
        "getGroupSync",
        "umask",
    ],
    has_default: false,
};

const LINUX_KEYRING_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:linux/keyring",
    exports: &[
        "isAvailable",
        "getSecret",
        "getSecretSync",
        "getSecretString",
        "getSecretStringSync",
        "saveSecret",
        "saveSecretSync",
        "removeSecret",
        "removeSecretSync",
        "listKeys",
        "listKeysSync",
        "setKeyTimeout",
        "setKeyTimeoutSync",
    ],
    has_default: false,
};

const LINUX_LIBSECRET_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:linux/libsecret",
    exports: &[
        "isAvailable",
        "isAvailableAsync",
        "probe",
        "getSecret",
        "getSecretSync",
        "getSecretString",
        "getSecretStringSync",
        "saveSecret",
        "saveSecretSync",
        "removeSecret",
        "removeSecretSync",
        "listSecrets",
        "listSecretsSync",
        "listAccounts",
        "listAccountsSync",
    ],
    has_default: false,
};

const LINUX_MOUNTS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:linux/mounts",
    exports: &[
        "isAvailable",
        "list",
        "listSync",
        "findMount",
        "findMountSync",
        "parseMountinfo",
    ],
    has_default: false,
};

const LINUX_SYSTEMD_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:linux/systemd",
    exports: &[
        "isAvailable",
        "notify",
        "notifySync",
        "ready",
        "readySync",
        "reloading",
        "reloadingSync",
        "stopping",
        "stoppingSync",
        "notifyStatus",
        "notifyStatusSync",
        "notifyRaw",
        "notifyRawSync",
        "watchdog",
        "watchdogSync",
        "watchdogUsec",
        "list",
        "listSync",
        "unitStatus",
        "unitStatusSync",
        "isActive",
        "isActiveSync",
        "isEnabled",
        "isEnabledSync",
        "start",
        "startSync",
        "stop",
        "stopSync",
        "restart",
        "restartSync",
        "reload",
        "reloadSync",
        "enable",
        "enableSync",
        "disable",
        "disableSync",
        "daemonReload",
        "daemonReloadSync",
        "parseSystemctlShow",
        "parseSystemctlList",
    ],
    has_default: false,
};

const DARWIN_KEYCHAIN_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:darwin/keychain",
    exports: &[
        "isAvailable",
        "getSecret",
        "getSecretSync",
        "getSecretString",
        "getSecretStringSync",
        "saveSecret",
        "saveSecretSync",
        "removeSecret",
        "removeSecretSync",
        "listSecrets",
        "listSecretsSync",
        "listAccounts",
        "listAccountsSync",
    ],
    has_default: false,
};

const DARWIN_LAUNCHD_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:darwin/launchd",
    exports: &[
        "isAvailable",
        "list",
        "listSync",
        "status",
        "statusSync",
        "bootstrap",
        "bootstrapSync",
        "bootout",
        "bootoutSync",
        "kickstart",
        "kickstartSync",
        "enable",
        "enableSync",
        "disable",
        "disableSync",
        "renderPlist",
        "parseLaunchctlList",
        "parseLaunchctlPrint",
    ],
    has_default: false,
};

const DARWIN_PLIST_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:darwin/plist",
    exports: &[
        "isAvailable",
        "parse",
        "parseXml",
        "parseBinary",
        "stringifyXml",
        "encodeBinary",
        "readFile",
        "readFileSync",
        "writeXmlFile",
        "writeXmlFileSync",
        "writeBinaryFile",
        "writeBinaryFileSync",
    ],
    has_default: false,
};

const FREEBSD_JAILS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:freebsd/jails",
    exports: &[
        "isAvailable",
        "isJailed",
        "currentJid",
        "list",
        "listSync",
        "get",
        "getSync",
        "parseJlsJson",
    ],
    has_default: false,
};

const FREEBSD_RC_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:freebsd/rc",
    exports: &[
        "isAvailable",
        "list",
        "listSync",
        "status",
        "statusSync",
        "isActive",
        "isActiveSync",
        "isEnabled",
        "isEnabledSync",
        "start",
        "startSync",
        "stop",
        "stopSync",
        "restart",
        "restartSync",
        "reload",
        "reloadSync",
        "enable",
        "enableSync",
        "disable",
        "disableSync",
        "rcvar",
        "rcvarSync",
        "getSysrc",
        "getSysrcSync",
        "setSysrc",
        "setSysrcSync",
        "parseServiceList",
        "parseServiceStatus",
        "parseRcvar",
    ],
    has_default: false,
};

const OS_KEYRING_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/keyring",
    exports: &[
        "isAvailable",
        "isAvailableAsync",
        "wipeSecret",
        "getSecret",
        "getSecretSync",
        "getSecretString",
        "getSecretStringSync",
        "saveSecret",
        "saveSecretSync",
        "removeSecret",
        "removeSecretSync",
        "listSecrets",
        "listSecretsSync",
        "listAccounts",
        "listAccountsSync",
    ],
    has_default: false,
};

const OS_SERVICE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "vael:os/service",
    exports: &[
        "isAvailable",
        "list",
        "listSync",
        "status",
        "statusSync",
        "isActive",
        "isActiveSync",
        "isEnabled",
        "isEnabledSync",
        "start",
        "startSync",
        "stop",
        "stopSync",
        "restart",
        "restartSync",
        "reload",
        "reloadSync",
        "enable",
        "enableSync",
        "disable",
        "disableSync",
    ],
    has_default: false,
};

const NODE_ASSERT_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:assert",
    exports: &[
        "AssertionError",
        "ok",
        "equal",
        "notEqual",
        "strictEqual",
        "notStrictEqual",
        "deepEqual",
        "notDeepEqual",
        "deepStrictEqual",
        "notDeepStrictEqual",
        "throws",
        "doesNotThrow",
        "rejects",
        "doesNotReject",
        "match",
        "doesNotMatch",
        "ifError",
        "fail",
        "strict",
        "partialDeepStrictEqual",
        "Assert",
    ],
    has_default: true,
};

const NODE_ASSERT_STRICT_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:assert/strict",
    exports: &[
        "AssertionError",
        "ok",
        "equal",
        "notEqual",
        "strictEqual",
        "notStrictEqual",
        "deepEqual",
        "notDeepEqual",
        "deepStrictEqual",
        "notDeepStrictEqual",
        "throws",
        "doesNotThrow",
        "rejects",
        "doesNotReject",
        "match",
        "doesNotMatch",
        "ifError",
        "fail",
        "strict",
        "partialDeepStrictEqual",
        "Assert",
    ],
    has_default: true,
};

const NODE_ASYNC_HOOKS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:async_hooks",
    exports: &[
        "AsyncLocalStorage",
        "AsyncResource",
        "executionAsyncId",
        "triggerAsyncId",
        "executionAsyncResource",
        "asyncWrapProviders",
        "createHook",
    ],
    has_default: true,
};

const NODE_BUFFER_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:buffer",
    exports: &[
        "Buffer",
        "SlowBuffer",
        "Blob",
        "File",
        "atob",
        "btoa",
        "isUtf8",
        "isAscii",
        "isLatin1",
        "constants",
        "kMaxLength",
        "kStringMaxLength",
        "INSPECT_MAX_BYTES",
        "transcode",
        "resolveObjectURL",
    ],
    has_default: true,
};

const NODE_CHILD_PROCESS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:child_process",
    exports: &[
        "spawnSync",
        "execFileSync",
        "execSync",
        "exec",
        "execFile",
        "spawn",
        "ChildProcess",
        "fork",
    ],
    has_default: true,
};

const NODE_CONSOLE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:console",
    exports: &[
        "Console",
        "assert",
        "clear",
        "count",
        "countReset",
        "debug",
        "dir",
        "error",
        "group",
        "groupCollapsed",
        "groupEnd",
        "info",
        "log",
        "table",
        "time",
        "timeEnd",
        "timeLog",
        "trace",
        "warn",
        "context",
        "createTask",
        "dirxml",
        "profile",
        "profileEnd",
        "timeStamp",
    ],
    has_default: true,
};

const NODE_CONSTANTS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:constants",
    exports: &[
        "RTLD_LAZY",
        "RTLD_NOW",
        "RTLD_GLOBAL",
        "RTLD_LOCAL",
        "RTLD_DEEPBIND",
        "E2BIG",
        "EACCES",
        "EADDRINUSE",
        "EADDRNOTAVAIL",
        "EAFNOSUPPORT",
        "EAGAIN",
        "EALREADY",
        "EBADF",
        "EBADMSG",
        "EBUSY",
        "ECANCELED",
        "ECHILD",
        "ECONNABORTED",
        "ECONNREFUSED",
        "ECONNRESET",
        "EDEADLK",
        "EDESTADDRREQ",
        "EDOM",
        "EDQUOT",
        "EEXIST",
        "EFAULT",
        "EFBIG",
        "EHOSTUNREACH",
        "EIDRM",
        "EILSEQ",
        "EINPROGRESS",
        "EINTR",
        "EINVAL",
        "EIO",
        "EISCONN",
        "EISDIR",
        "ELOOP",
        "EMFILE",
        "EMLINK",
        "EMSGSIZE",
        "EMULTIHOP",
        "ENAMETOOLONG",
        "ENETDOWN",
        "ENETRESET",
        "ENETUNREACH",
        "ENFILE",
        "ENOBUFS",
        "ENODATA",
        "ENODEV",
        "ENOENT",
        "ENOEXEC",
        "ENOLCK",
        "ENOLINK",
        "ENOMEM",
        "ENOMSG",
        "ENOPROTOOPT",
        "ENOSPC",
        "ENOSR",
        "ENOSTR",
        "ENOSYS",
        "ENOTCONN",
        "ENOTDIR",
        "ENOTEMPTY",
        "ENOTSOCK",
        "ENOTSUP",
        "ENOTTY",
        "ENXIO",
        "EOPNOTSUPP",
        "EOVERFLOW",
        "EPERM",
        "EPIPE",
        "EPROTO",
        "EPROTONOSUPPORT",
        "EPROTOTYPE",
        "ERANGE",
        "EROFS",
        "ESPIPE",
        "ESRCH",
        "ESTALE",
        "ETIME",
        "ETIMEDOUT",
        "ETXTBSY",
        "EWOULDBLOCK",
        "EXDEV",
        "PRIORITY_LOW",
        "PRIORITY_BELOW_NORMAL",
        "PRIORITY_NORMAL",
        "PRIORITY_ABOVE_NORMAL",
        "PRIORITY_HIGH",
        "PRIORITY_HIGHEST",
        "SIGHUP",
        "SIGINT",
        "SIGQUIT",
        "SIGILL",
        "SIGTRAP",
        "SIGABRT",
        "SIGIOT",
        "SIGBUS",
        "SIGFPE",
        "SIGKILL",
        "SIGUSR1",
        "SIGSEGV",
        "SIGUSR2",
        "SIGPIPE",
        "SIGALRM",
        "SIGTERM",
        "SIGCHLD",
        "SIGSTKFLT",
        "SIGCONT",
        "SIGSTOP",
        "SIGTSTP",
        "SIGTTIN",
        "SIGTTOU",
        "SIGURG",
        "SIGXCPU",
        "SIGXFSZ",
        "SIGVTALRM",
        "SIGPROF",
        "SIGWINCH",
        "SIGIO",
        "SIGPOLL",
        "SIGPWR",
        "SIGSYS",
        "UV_FS_SYMLINK_DIR",
        "UV_FS_SYMLINK_JUNCTION",
        "O_RDONLY",
        "O_WRONLY",
        "O_RDWR",
        "UV_DIRENT_UNKNOWN",
        "UV_DIRENT_FILE",
        "UV_DIRENT_DIR",
        "UV_DIRENT_LINK",
        "UV_DIRENT_FIFO",
        "UV_DIRENT_SOCKET",
        "UV_DIRENT_CHAR",
        "UV_DIRENT_BLOCK",
        "S_IFMT",
        "S_IFREG",
        "S_IFDIR",
        "S_IFCHR",
        "S_IFBLK",
        "S_IFIFO",
        "S_IFLNK",
        "S_IFSOCK",
        "O_CREAT",
        "O_EXCL",
        "UV_FS_O_FILEMAP",
        "UV_FS_O_TEMPORARY",
        "UV_FS_O_SHORT_LIVED",
        "UV_FS_O_SEQUENTIAL",
        "UV_FS_O_RANDOM",
        "O_NOCTTY",
        "O_TRUNC",
        "O_APPEND",
        "O_DIRECTORY",
        "O_NOATIME",
        "O_NOFOLLOW",
        "O_SYNC",
        "O_DSYNC",
        "O_DIRECT",
        "O_NONBLOCK",
        "S_IRWXU",
        "S_IRUSR",
        "S_IWUSR",
        "S_IXUSR",
        "S_IRWXG",
        "S_IRGRP",
        "S_IWGRP",
        "S_IXGRP",
        "S_IRWXO",
        "S_IROTH",
        "S_IWOTH",
        "S_IXOTH",
        "F_OK",
        "R_OK",
        "W_OK",
        "X_OK",
        "UV_FS_COPYFILE_EXCL",
        "COPYFILE_EXCL",
        "UV_FS_COPYFILE_FICLONE",
        "COPYFILE_FICLONE",
        "UV_FS_COPYFILE_FICLONE_FORCE",
        "COPYFILE_FICLONE_FORCE",
        "OPENSSL_VERSION_NUMBER",
        "SSL_OP_ALL",
        "SSL_OP_ALLOW_NO_DHE_KEX",
        "SSL_OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION",
        "SSL_OP_CIPHER_SERVER_PREFERENCE",
        "SSL_OP_CISCO_ANYCONNECT",
        "SSL_OP_COOKIE_EXCHANGE",
        "SSL_OP_CRYPTOPRO_TLSEXT_BUG",
        "SSL_OP_DONT_INSERT_EMPTY_FRAGMENTS",
        "SSL_OP_LEGACY_SERVER_CONNECT",
        "SSL_OP_NO_COMPRESSION",
        "SSL_OP_NO_ENCRYPT_THEN_MAC",
        "SSL_OP_NO_QUERY_MTU",
        "SSL_OP_NO_RENEGOTIATION",
        "SSL_OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION",
        "SSL_OP_NO_SSLv2",
        "SSL_OP_NO_SSLv3",
        "SSL_OP_NO_TICKET",
        "SSL_OP_NO_TLSv1",
        "SSL_OP_NO_TLSv1_1",
        "SSL_OP_NO_TLSv1_2",
        "SSL_OP_NO_TLSv1_3",
        "SSL_OP_PRIORITIZE_CHACHA",
        "SSL_OP_TLS_ROLLBACK_BUG",
        "ENGINE_METHOD_RSA",
        "ENGINE_METHOD_DSA",
        "ENGINE_METHOD_DH",
        "ENGINE_METHOD_RAND",
        "ENGINE_METHOD_EC",
        "ENGINE_METHOD_CIPHERS",
        "ENGINE_METHOD_DIGESTS",
        "ENGINE_METHOD_PKEY_METHS",
        "ENGINE_METHOD_PKEY_ASN1_METHS",
        "ENGINE_METHOD_ALL",
        "ENGINE_METHOD_NONE",
        "DH_CHECK_P_NOT_SAFE_PRIME",
        "DH_CHECK_P_NOT_PRIME",
        "DH_UNABLE_TO_CHECK_GENERATOR",
        "DH_NOT_SUITABLE_GENERATOR",
        "RSA_PKCS1_PADDING",
        "RSA_SSLV23_PADDING",
        "RSA_NO_PADDING",
        "RSA_PKCS1_OAEP_PADDING",
        "RSA_X931_PADDING",
        "RSA_PKCS1_PSS_PADDING",
        "RSA_PSS_SALTLEN_DIGEST",
        "RSA_PSS_SALTLEN_MAX_SIGN",
        "RSA_PSS_SALTLEN_AUTO",
        "defaultCoreCipherList",
        "TLS1_VERSION",
        "TLS1_1_VERSION",
        "TLS1_2_VERSION",
        "TLS1_3_VERSION",
        "POINT_CONVERSION_COMPRESSED",
        "POINT_CONVERSION_UNCOMPRESSED",
        "POINT_CONVERSION_HYBRID",
        "defaultCipherList",
    ],
    has_default: true,
};

const NODE_CRYPTO_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:crypto",
    exports: &[
        "randomBytes",
        "randomUUID",
        "createHash",
        "createHmac",
        "pbkdf2Sync",
        "timingSafeEqual",
        "createCipheriv",
        "createDecipheriv",
        "scryptSync",
        "scrypt",
        "hkdfSync",
        "hkdf",
        "pbkdf2",
        "hash",
        "randomInt",
        "randomFillSync",
        "randomFill",
        "getHashes",
        "webcrypto",
        "constants",
        "KeyObject",
        "createSecretKey",
        "createPrivateKey",
        "createPublicKey",
        "createSign",
        "createVerify",
        "generateKeyPairSync",
        "generateKeyPair",
        "diffieHellman",
        "sign",
        "verify",
        "publicEncrypt",
        "privateDecrypt",
        "privateEncrypt",
        "publicDecrypt",
        "subtle",
        "getRandomValues",
        "randomUUIDv7",
        "Hash",
        "Hmac",
        "Sign",
        "Verify",
        "Cipheriv",
        "Decipheriv",
        "X509Certificate",
        "Certificate",
        "ECDH",
        "createECDH",
        "DiffieHellman",
        "createDiffieHellman",
        "DiffieHellmanGroup",
        "createDiffieHellmanGroup",
        "getDiffieHellman",
        "checkPrime",
        "checkPrimeSync",
        "generatePrime",
        "generatePrimeSync",
        "generateKey",
        "generateKeySync",
        "getCiphers",
        "getCurves",
        "getCipherInfo",
        "getFips",
        "setFips",
        "secureHeapUsed",
        "argon2",
        "argon2Sync",
        "encapsulate",
        "decapsulate",
    ],
    has_default: true,
};

const NODE_DIAGNOSTICS_CHANNEL_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:diagnostics_channel",
    exports: &[
        "Channel",
        "TracingChannel",
        "channel",
        "hasSubscribers",
        "subscribe",
        "unsubscribe",
        "tracingChannel",
        "boundedChannel",
        "BoundedChannel",
    ],
    has_default: true,
};

const NODE_DNS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:dns",
    exports: &[
        "Resolver",
        "ADDRCONFIG",
        "ALL",
        "V4MAPPED",
        "BADFAMILY",
        "BADFLAGS",
        "BADHINTS",
        "BADNAME",
        "BADQUERY",
        "BADRESP",
        "BADSTR",
        "CANCELLED",
        "CONNREFUSED",
        "DESTRUCTION",
        "EOF",
        "FILE",
        "FORMERR",
        "LOADIPHLPAPI",
        "NODATA",
        "NOMEM",
        "NONAME",
        "NOTFOUND",
        "NOTIMP",
        "NOTINITIALIZED",
        "REFUSED",
        "SERVFAIL",
        "TIMEOUT",
        "ADDRGETNETWORKPARAMS",
        "getDefaultResultOrder",
        "setDefaultResultOrder",
        "getServers",
        "setServers",
        "lookup",
        "lookupService",
        "resolve",
        "resolve4",
        "resolve6",
        "resolveAny",
        "resolveCaa",
        "resolveCname",
        "resolveMx",
        "resolveNaptr",
        "resolveNs",
        "resolvePtr",
        "resolveSoa",
        "resolveSrv",
        "resolveTlsa",
        "resolveTxt",
        "reverse",
        "promises",
    ],
    has_default: true,
};

const NODE_DNS_PROMISES_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:dns/promises",
    exports: &[
        "Resolver",
        "BADFAMILY",
        "BADFLAGS",
        "BADHINTS",
        "BADNAME",
        "BADQUERY",
        "BADRESP",
        "BADSTR",
        "CANCELLED",
        "CONNREFUSED",
        "DESTRUCTION",
        "EOF",
        "FILE",
        "FORMERR",
        "LOADIPHLPAPI",
        "NODATA",
        "NOMEM",
        "NONAME",
        "NOTFOUND",
        "NOTIMP",
        "NOTINITIALIZED",
        "REFUSED",
        "SERVFAIL",
        "TIMEOUT",
        "ADDRGETNETWORKPARAMS",
        "getDefaultResultOrder",
        "setDefaultResultOrder",
        "getServers",
        "setServers",
        "lookup",
        "lookupService",
        "resolve",
        "resolve4",
        "resolve6",
        "resolveAny",
        "resolveCaa",
        "resolveCname",
        "resolveMx",
        "resolveNaptr",
        "resolveNs",
        "resolvePtr",
        "resolveSoa",
        "resolveSrv",
        "resolveTlsa",
        "resolveTxt",
        "reverse",
    ],
    has_default: true,
};

const NODE_EVENTS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:events",
    exports: &[
        "defaultMaxListeners",
        "errorMonitor",
        "captureRejectionSymbol",
        "captureRejections",
        "EventEmitter",
        "once",
        "on",
        "getEventListeners",
        "setMaxListeners",
        "addAbortListener",
        "listenerCount",
        "getMaxListeners",
        "EventEmitterAsyncResource",
    ],
    has_default: true,
};

const NODE_FS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:fs",
    exports: &[
        "readFileSync",
        "writeFileSync",
        "appendFileSync",
        "existsSync",
        "statSync",
        "lstatSync",
        "readdirSync",
        "utimesSync",
        "mkdirSync",
        "rmSync",
        "rmdirSync",
        "Dirent",
        "unlinkSync",
        "renameSync",
        "copyFileSync",
        "realpathSync",
        "mkdtempSync",
        "openSync",
        "open",
        "readSync",
        "read",
        "writeSync",
        "write",
        "closeSync",
        "close",
        "fstatSync",
        "fstat",
        "fsyncSync",
        "fsync",
        "ftruncateSync",
        "ftruncate",
        "truncateSync",
        "truncate",
        "accessSync",
        "symlinkSync",
        "symlink",
        "readlinkSync",
        "readlink",
        "chmodSync",
        "chmod",
        "cpSync",
        "cp",
        "createReadStream",
        "createWriteStream",
        "watch",
        "constants",
        "promises",
        "readFile",
        "writeFile",
        "appendFile",
        "stat",
        "lstat",
        "mkdir",
        "readdir",
        "access",
        "mkdtemp",
        "rm",
        "rmdir",
        "unlink",
        "rename",
        "copyFile",
        "realpath",
        "utimes",
        "chownSync",
        "lchownSync",
        "fchownSync",
        "lchmodSync",
        "lutimesSync",
        "futimesSync",
        "fdatasyncSync",
        "fchmodSync",
        "linkSync",
        "statfsSync",
        "opendirSync",
        "Dir",
        "globSync",
        "openAsBlobSync",
        "mkstempSync",
        "mkdtempDisposableSync",
        "watchFile",
        "unwatchFile",
        "StatWatcher",
        "Stats",
        "StatFs",
        "readvSync",
        "writevSync",
        "chown",
        "lchown",
        "fchown",
        "lchmod",
        "lutimes",
        "futimes",
        "fdatasync",
        "fchmod",
        "link",
        "statfs",
        "opendir",
        "glob",
        "openAsBlob",
        "mkstemp",
        "readv",
        "writev",
        "exists",
        "ReadStream",
        "WriteStream",
        "FileReadStream",
        "FileWriteStream",
        "FSWatcher",
    ],
    has_default: true,
};

const NODE_FS_PROMISES_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:fs/promises",
    exports: &[
        "readFile",
        "writeFile",
        "appendFile",
        "stat",
        "lstat",
        "readdir",
        "mkdir",
        "rm",
        "rmdir",
        "unlink",
        "rename",
        "copyFile",
        "realpath",
        "mkdtemp",
        "open",
        "access",
        "symlink",
        "readlink",
        "chmod",
        "cp",
        "truncate",
        "watch",
        "constants",
        "utimes",
        "chown",
        "lchown",
        "lchmod",
        "lutimes",
        "link",
        "statfs",
        "opendir",
        "glob",
        "mkdtempDisposable",
        "mkstemp",
    ],
    has_default: true,
};

const NODE_HTTP_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:http",
    exports: &[
        "Agent",
        "IncomingMessage",
        "OutgoingMessage",
        "ServerResponse",
        "ClientRequest",
        "Server",
        "METHODS",
        "STATUS_CODES",
        "globalAgent",
        "maxHeaderSize",
        "createServer",
        "request",
        "get",
        "validateHeaderName",
        "validateHeaderValue",
    ],
    has_default: true,
};

const NODE_HTTP2_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:http2",
    exports: &[
        "connect",
        "constants",
        "createServer",
        "createSecureServer",
        "getDefaultSettings",
        "getPackedSettings",
        "getUnpackedSettings",
        "performServerHandshake",
        "sensitiveHeaders",
        "Http2Session",
        "ClientHttp2Session",
        "ServerHttp2Session",
        "Http2Stream",
        "ClientHttp2Stream",
        "ServerHttp2Stream",
        "Http2Server",
        "Http2SecureServer",
        "Http2ServerRequest",
        "Http2ServerResponse",
    ],
    has_default: true,
};

const NODE_HTTPS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:https",
    exports: &[
        "Agent",
        "Server",
        "globalAgent",
        "createServer",
        "request",
        "get",
    ],
    has_default: true,
};

const NODE_MODULE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:module",
    exports: &[
        "Module",
        "SourceMap",
        "_cache",
        "_extensions",
        "_findPath",
        "_initPaths",
        "_load",
        "_nodeModulePaths",
        "_pathCache",
        "_preloadModules",
        "_resolveFilename",
        "_resolveLookupPaths",
        "builtinModules",
        "constants",
        "createRequire",
        "enableCompileCache",
        "findPackageJSON",
        "findSourceMap",
        "flushCompileCache",
        "getCompileCacheDir",
        "getSourceMapsSupport",
        "globalPaths",
        "isBuiltin",
        "register",
        "registerHooks",
        "runMain",
        "setSourceMapsSupport",
        "stripTypeScriptTypes",
        "syncBuiltinESMExports",
        "wrap",
        "wrapper",
    ],
    has_default: true,
};

const NODE_DGRAM_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:dgram",
    exports: &["Socket", "createSocket"],
    has_default: true,
};

const NODE_NET_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:net",
    exports: &[
        "SocketAddress",
        "BlockList",
        "Socket",
        "Server",
        "createServer",
        "createConnection",
        "connect",
        "isIP",
        "isIPv4",
        "isIPv6",
        "getDefaultAutoSelectFamily",
        "setDefaultAutoSelectFamily",
        "getDefaultAutoSelectFamilyAttemptTimeout",
        "setDefaultAutoSelectFamilyAttemptTimeout",
    ],
    has_default: true,
};

const NODE_OS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:os",
    exports: &[
        "platform",
        "arch",
        "EOL",
        "homedir",
        "tmpdir",
        "hostname",
        "cpus",
        "endianness",
        "type",
        "machine",
        "availableParallelism",
        "release",
        "devNull",
        "constants",
        "userInfo",
        "networkInterfaces",
        "totalmem",
        "freemem",
        "uptime",
        "loadavg",
        "version",
        "getPriority",
        "setPriority",
    ],
    has_default: true,
};

const NODE_PATH_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:path",
    exports: &[
        "sep",
        "delimiter",
        "join",
        "resolve",
        "normalize",
        "relative",
        "dirname",
        "basename",
        "extname",
        "parse",
        "format",
        "isAbsolute",
        "matchesGlob",
        "toNamespacedPath",
        "_makeLong",
        "posix",
        "win32",
    ],
    has_default: true,
};

const NODE_PATH_POSIX_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:path/posix",
    exports: &[
        "sep",
        "delimiter",
        "join",
        "resolve",
        "normalize",
        "relative",
        "dirname",
        "basename",
        "extname",
        "parse",
        "format",
        "isAbsolute",
        "matchesGlob",
        "toNamespacedPath",
        "_makeLong",
        "posix",
        "win32",
    ],
    has_default: true,
};

const NODE_PATH_WIN32_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:path/win32",
    exports: &[
        "sep",
        "delimiter",
        "join",
        "resolve",
        "normalize",
        "relative",
        "dirname",
        "basename",
        "extname",
        "parse",
        "format",
        "isAbsolute",
        "matchesGlob",
        "toNamespacedPath",
        "_makeLong",
        "posix",
        "win32",
    ],
    has_default: true,
};

const NODE_PERF_HOOKS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:perf_hooks",
    exports: &[
        "Performance",
        "PerformanceEntry",
        "PerformanceMark",
        "PerformanceMeasure",
        "PerformanceObserver",
        "PerformanceObserverEntryList",
        "PerformanceResourceTiming",
        "constants",
        "createHistogram",
        "createSlidingWindowHistogram",
        "eventLoopUtilization",
        "importHistogram",
        "monitorEventLoopDelay",
        "performance",
        "timerify",
    ],
    has_default: true,
};

const NODE_PERF_HOOKS_LITE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:perf_hooks",
    exports: &[
        "Performance",
        "PerformanceEntry",
        "PerformanceMark",
        "PerformanceMeasure",
        "PerformanceObserver",
        "PerformanceObserverEntryList",
        "PerformanceResourceTiming",
        "constants",
        "createHistogram",
        "createSlidingWindowHistogram",
        "eventLoopUtilization",
        "importHistogram",
        "monitorEventLoopDelay",
        "performance",
        "timerify",
    ],
    has_default: true,
};

const NODE_PROCESS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:process",
    exports: &[
        "argv",
        "cwd",
        "chdir",
        "env",
        "exit",
        "exitCode",
        "platform",
        "arch",
        "pid",
        "getuid",
        "geteuid",
        "getgid",
        "getegid",
        "getgroups",
        "version",
        "versions",
        "features",
        "hrtime",
        "stdin",
        "stdout",
        "stderr",
        "argv0",
        "execPath",
        "execArgv",
        "nextTick",
        "uptime",
        "on",
        "once",
        "off",
        "emit",
        "addListener",
        "removeListener",
        "removeAllListeners",
        "listeners",
        "listenerCount",
        "getBuiltinModule",
        "sourceMapsEnabled",
        "setSourceMapsEnabled",
        "emitWarning",
        "dlopen",
        "ppid",
        "umask",
        "kill",
        "memoryUsage",
        "cpuUsage",
        "resourceUsage",
        "threadCpuUsage",
        "availableMemory",
        "constrainedMemory",
        "release",
        "config",
        "allowedNodeEnvironmentFlags",
        "title",
        "abort",
        "reallyExit",
        "openStdin",
        "loadEnvFile",
        "hasUncaughtExceptionCaptureCallback",
        "setUncaughtExceptionCaptureCallback",
        "addUncaughtExceptionCaptureCallback",
        "getActiveResourcesInfo",
        "debugPort",
        "binding",
        "execve",
        "moduleLoadList",
        "ref",
        "unref",
        "channel",
        "permission",
        "report",
        "setuid",
        "seteuid",
        "setgid",
        "setegid",
        "setgroups",
        "initgroups",
        "prependListener",
        "prependOnceListener",
        "rawListeners",
    ],
    has_default: true,
};

const NODE_QUERYSTRING_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:querystring",
    exports: &[
        "parse",
        "stringify",
        "escape",
        "unescape",
        "unescapeBuffer",
        "decode",
        "encode",
    ],
    has_default: true,
};

const NODE_READLINE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:readline",
    exports: &[
        "Interface",
        "clearLine",
        "clearScreenDown",
        "createInterface",
        "cursorTo",
        "emitKeypressEvents",
        "moveCursor",
        "promises",
    ],
    has_default: true,
};

const NODE_READLINE_PROMISES_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:readline/promises",
    exports: &["Interface", "Readline", "createInterface"],
    has_default: true,
};

const NODE_STREAM_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:stream",
    exports: &[
        "Stream",
        "Readable",
        "Writable",
        "Duplex",
        "Transform",
        "PassThrough",
        "pipeline",
        "finished",
        "compose",
        "addAbortSignal",
        "isErrored",
        "isReadable",
        "isWritable",
        "getDefaultHighWaterMark",
        "setDefaultHighWaterMark",
        "promises",
        "consumers",
    ],
    has_default: true,
};

const NODE_STREAM_CONSUMERS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:stream/consumers",
    exports: &["arrayBuffer", "blob", "buffer", "bytes", "json", "text"],
    has_default: true,
};

const NODE_STREAM_PROMISES_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:stream/promises",
    exports: &["pipeline", "finished"],
    has_default: true,
};

const NODE_STREAM_WEB_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:stream/web",
    exports: &[
        "ReadableStreamDefaultController",
        "ReadableStreamDefaultReader",
        "ReadableStream",
        "WritableStreamDefaultController",
        "WritableStreamDefaultWriter",
        "WritableStream",
        "TransformStreamDefaultController",
        "TransformStream",
        "ByteLengthQueuingStrategy",
        "CountQueuingStrategy",
        "ReadableByteStreamController",
        "ReadableStreamBYOBReader",
        "ReadableStreamBYOBRequest",
        "TextEncoderStream",
        "TextDecoderStream",
        "CompressionStream",
        "DecompressionStream",
    ],
    has_default: true,
};

const NODE_STRING_DECODER_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:string_decoder",
    exports: &["StringDecoder"],
    has_default: true,
};

const NODE_TIMERS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:timers",
    exports: &[
        "setTimeout",
        "clearTimeout",
        "setInterval",
        "clearInterval",
        "setImmediate",
        "clearImmediate",
        "promises",
    ],
    has_default: true,
};

const NODE_TIMERS_PROMISES_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:timers/promises",
    exports: &["setTimeout", "setInterval", "setImmediate", "scheduler"],
    has_default: true,
};

const NODE_TLS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:tls",
    exports: &[
        "TLSSocket",
        "Server",
        "DEFAULT_CIPHERS",
        "DEFAULT_ECDH_CURVE",
        "DEFAULT_MAX_VERSION",
        "DEFAULT_MIN_VERSION",
        "rootCertificates",
        "checkServerIdentity",
        "connect",
        "createSecureContext",
        "createServer",
        "getCiphers",
    ],
    has_default: true,
};

const NODE_TTY_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:tty",
    exports: &["ReadStream", "WriteStream", "isatty"],
    has_default: true,
};

const NODE_TTY_LITE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:tty",
    exports: &["ReadStream", "WriteStream", "isatty"],
    has_default: true,
};

const NODE_URL_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:url",
    exports: &[
        "fileURLToPath",
        "fileURLToPathBuffer",
        "pathToFileURL",
        "URL",
        "URLSearchParams",
        "URLPattern",
        "parse",
        "format",
        "resolve",
        "Url",
        "domainToASCII",
        "domainToUnicode",
        "urlToHttpOptions",
        "resolveObject",
    ],
    has_default: true,
};

const NODE_UTIL_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:util",
    exports: &[
        "format",
        "formatWithOptions",
        "inspect",
        "promisify",
        "callbackify",
        "deprecate",
        "inherits",
        "parseArgs",
        "parseEnv",
        "styleText",
        "stripVTControlCharacters",
        "TextEncoder",
        "TextDecoder",
        "isDeepStrictEqual",
        "aborted",
        "debuglog",
        "debug",
        "_errnoException",
        "_exceptionWithHostPort",
        "_extend",
        "MIMEParams",
        "MIMEType",
        "convertProcessSignalToExitCode",
        "debounce",
        "diff",
        "getCallSites",
        "getSystemErrorMap",
        "getSystemErrorMessage",
        "getSystemErrorName",
        "isArray",
        "isPartialDeepStrictEqual",
        "markPromiseAsHandled",
        "setTraceSigInt",
        "throttle",
        "toUSVString",
        "transferableAbortController",
        "transferableAbortSignal",
        "types",
    ],
    has_default: true,
};

const NODE_UTIL_TYPES_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:util/types",
    exports: &[
        "isAnyArrayBuffer",
        "isArgumentsObject",
        "isArrayBuffer",
        "isArrayBufferView",
        "isAsyncFunction",
        "isBigInt64Array",
        "isBigUint64Array",
        "isBooleanObject",
        "isBoxedPrimitive",
        "isDataView",
        "isDate",
        "isFloat32Array",
        "isFloat64Array",
        "isGeneratorFunction",
        "isGeneratorObject",
        "isInt8Array",
        "isInt16Array",
        "isInt32Array",
        "isMap",
        "isMapIterator",
        "isModuleNamespaceObject",
        "isNativeError",
        "isNumberObject",
        "isPromise",
        "isProxy",
        "isRegExp",
        "isSet",
        "isSetIterator",
        "isSharedArrayBuffer",
        "isStringObject",
        "isSymbolObject",
        "isTypedArray",
        "isUint8Array",
        "isUint8ClampedArray",
        "isUint16Array",
        "isUint32Array",
        "isWeakMap",
        "isWeakSet",
        "isBigIntObject",
        "isCryptoKey",
        "isExternal",
        "isFloat16Array",
        "isKeyObject",
    ],
    has_default: true,
};

const NODE_V8_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:v8",
    exports: &[
        "startupSnapshot",
        "Serializer",
        "Deserializer",
        "DefaultSerializer",
        "DefaultDeserializer",
        "cachedDataVersionTag",
        "getHeapStatistics",
        "getHeapSpaceStatistics",
        "getHeapCodeStatistics",
        "getHeapSnapshot",
        "getCppHeapStatistics",
        "GCProfiler",
        "promiseHooks",
        "writeHeapSnapshot",
        "queryObjects",
        "setHeapSnapshotNearHeapLimit",
        "setHeapProfileNearHeapLimit",
        "startCpuProfile",
        "startHeapProfile",
        "isStringOneByteRepresentation",
        "setFlagsFromString",
        "takeCoverage",
        "stopCoverage",
        "serialize",
        "deserialize",
    ],
    has_default: true,
};

const NODE_VM_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:vm",
    exports: &[
        "Script",
        "createScript",
        "createContext",
        "isContext",
        "runInContext",
        "runInNewContext",
        "runInThisContext",
        "compileFunction",
        "measureMemory",
        "constants",
    ],
    has_default: true,
};

const NODE_SYS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:sys",
    ..NODE_UTIL_EXPORTS
};
const NODE_PUNYCODE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:punycode",
    exports: &[
        "version",
        "ucs2",
        "encode",
        "decode",
        "toASCII",
        "toUnicode",
    ],
    has_default: true,
};
const NODE_TEST_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:test",
    exports: &[
        "test",
        "it",
        "describe",
        "suite",
        "before",
        "after",
        "beforeEach",
        "afterEach",
        "mock",
        "run",
        "snapshot",
        "getTestContext",
        "skip",
        "todo",
        "only",
        "expectFailure",
        "assert",
    ],
    has_default: true,
};
const NODE_TEST_REPORTERS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:test/reporters",
    exports: &["tap", "spec", "dot", "junit", "lcov"],
    has_default: true,
};
const NODE_SQLITE_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:sqlite",
    exports: &[
        "Database",
        "DatabaseSync",
        "Session",
        "SQLTagStore",
        "Statement",
        "StatementSync",
        "backup",
        "constants",
    ],
    has_default: true,
};

const NODE_FFI_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:ffi",
    exports: &[
        "DynamicLibrary",
        "dlopen",
        "dlclose",
        "dlsym",
        "exportArrayBuffer",
        "exportArrayBufferView",
        "exportString",
        "exportBuffer",
        "getInt8",
        "getUint8",
        "getInt16",
        "getUint16",
        "getInt32",
        "getUint32",
        "getInt64",
        "getUint64",
        "getFloat32",
        "getFloat64",
        "getCurrentEventLoop",
        "getRawPointer",
        "setInt8",
        "setUint8",
        "setInt16",
        "setUint16",
        "setInt32",
        "setUint32",
        "setInt64",
        "setUint64",
        "setFloat32",
        "setFloat64",
        "suffix",
        "toString",
        "toArrayBuffer",
        "toBuffer",
        "types",
    ],
    has_default: true,
};

const NODE_SEA_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:sea",
    exports: &[
        "isSea",
        "getAsset",
        "getRawAsset",
        "getAssetAsBlob",
        "getAssetKeys",
    ],
    has_default: true,
};

const NODE_QUIC_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:quic",
    exports: &[
        "connect",
        "listen",
        "listEndpoints",
        "QuicEndpoint",
        "QuicSession",
        "QuicStream",
        "QuicError",
        "constants",
    ],
    has_default: true,
};

const NODE_REPL_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:repl",
    exports: &[
        "start",
        "writer",
        "REPLServer",
        "REPL_MODE_SLOPPY",
        "REPL_MODE_STRICT",
        "Recoverable",
        "isValidSyntax",
    ],
    has_default: true,
};

const NODE_WORKER_THREADS_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:worker_threads",
    exports: &[
        "BroadcastChannel",
        "MessageChannel",
        "MessagePort",
        "SHARE_ENV",
        "Worker",
        "getEnvironmentData",
        "isInternalThread",
        "isMainThread",
        "isMarkedAsUntransferable",
        "locks",
        "markAsUncloneable",
        "markAsUntransferable",
        "moveMessagePortToContext",
        "parentPort",
        "postMessageToThread",
        "receiveMessageOnPort",
        "resourceLimits",
        "setEnvironmentData",
        "threadId",
        "threadName",
        "workerData",
    ],
    has_default: true,
};

const NODE_ZLIB_EXPORTS: ModuleExports = ModuleExports {
    specifier: "node:zlib",
    exports: &[
        "gzipSync",
        "gunzipSync",
        "deflateSync",
        "inflateSync",
        "deflateRawSync",
        "inflateRawSync",
        "unzipSync",
        "crc32",
        "gzip",
        "gunzip",
        "deflate",
        "inflate",
        "deflateRaw",
        "inflateRaw",
        "unzip",
        "createGzip",
        "createGunzip",
        "createDeflate",
        "createInflate",
        "createDeflateRaw",
        "createInflateRaw",
        "createUnzip",
        "brotliCompressSync",
        "brotliDecompressSync",
        "brotliCompress",
        "brotliDecompress",
        "createBrotliCompress",
        "createBrotliDecompress",
        "Deflate",
        "Inflate",
        "Gzip",
        "Gunzip",
        "DeflateRaw",
        "InflateRaw",
        "Unzip",
        "BrotliCompress",
        "BrotliDecompress",
        "ZstdCompress",
        "ZstdDecompress",
        "zstdCompressSync",
        "zstdDecompressSync",
        "zstdCompress",
        "zstdDecompress",
        "createZstdCompress",
        "createZstdDecompress",
        "Z_MIN_CHUNK",
        "constants",
        "codes",
    ],
    has_default: true,
};

const V8_EXPECTED_EXPORTS: &[ModuleExports] = &[
    AGE_EXPORTS,
    AMQP_EXPORTS,
    ANSI_EXPORTS,
    ARCHIVE_EXPORTS,
    ASSERT_EXPORTS,
    CHARS_EXPORTS,
    CONCURRENCY_EXPORTS,
    CONFIG_EXPORTS,
    CONFIG_DOTENV_EXPORTS,
    CONFIG_ENV_EXPORTS,
    CONFIG_JSON_EXPORTS,
    CONFIG_JSONC_EXPORTS,
    CONFIG_KEEPASS_EXPORTS,
    CONFIG_MAP_EXPORTS,
    CONFIG_TOML_EXPORTS,
    CONFIG_YAML_EXPORTS,
    CONSOLE_EXPORTS,
    CRON_EXPORTS,
    CRYPTO_EXPORTS,
    DARWIN_KEYCHAIN_EXPORTS,
    DARWIN_LAUNCHD_EXPORTS,
    DARWIN_PLIST_EXPORTS,
    DB_EXPORTS,
    DB_MIGRATE_EXPORTS,
    DOTENV_EXPORTS,
    ERROR_EXPORTS,
    EXEC_EXPORTS,
    EXEC_SCRIPT_EXPORTS,
    EXEC_SH_EXPORTS,
    EXEC_BASH_EXPORTS,
    EXEC_PWSH_EXPORTS,
    EXEC_POWERSHELL_EXPORTS,
    EXEC_CMD_EXPORTS,
    EXEC_PYTHON_EXPORTS,
    EXEC_UV_EXPORTS,
    EXEC_NODE_EXPORTS,
    EXEC_DENO_EXPORTS,
    EXEC_BUN_EXPORTS,
    EXEC_GO_EXPORTS,
    EXEC_DOTNET_EXPORTS,
    EXEC_RUBY_EXPORTS,
    FETCH_EXPORTS,
    FMT_EXPORTS,
    FMT_BYTES_EXPORTS,
    FMT_DURATION_EXPORTS,
    FMT_INSPECT_EXPORTS,
    FMT_PRINTF_EXPORTS,
    FMT_STRIP_ANSI_CODE_EXPORTS,
    FREEBSD_JAILS_EXPORTS,
    FREEBSD_RC_EXPORTS,
    FS_EXPORTS,
    FS_ACL_EXPORTS,
    HTML_EXPORTS,
    HTTP_EXPORTS,
    KEEPASS_EXPORTS,
    LINUX_KEYRING_EXPORTS,
    LINUX_LIBSECRET_EXPORTS,
    LINUX_MOUNTS_EXPORTS,
    LINUX_SYSTEMD_EXPORTS,
    LOG_EXPORTS,
    LOG_FILE_EXPORTS,
    LOG_JSON_EXPORTS,
    METRICS_EXPORTS,
    NATS_EXPORTS,
    OS_EXPORTS,
    OS_DIRS_EXPORTS,
    ENV_EXPORTS,
    OS_KEYRING_EXPORTS,
    OS_PROC_EXPORTS,
    OS_RELEASE_EXPORTS,
    OS_SERVICE_EXPORTS,
    OS_SIGNALS_EXPORTS,
    OS_SYSINFO_EXPORTS,
    OS_USER_EXPORTS,
    OTEL_EXPORTS,
    PATH_EXPORTS,
    REDIS_EXPORTS,
    RESILIENCE_EXPORTS,
    RESILIENCE_HTTP_EXPORTS,
    RESULTS_EXPORTS,
    S3_EXPORTS,
    SLICES_EXPORTS,
    SSH_EXPORTS,
    STDIO_EXPORTS,
    STRINGS_EXPORTS,
    TEMPLATE_EXPORTS,
    TEST_EXPORTS,
    TRACE_EXPORTS,
    UNIX_RLIMIT_EXPORTS,
    UNIX_SIGNALS_EXPORTS,
    UNIX_USER_EXPORTS,
    UUID_EXPORTS,
    UUID_V4_EXPORTS,
    UUID_V7_EXPORTS,
    WIN32_ACCOUNTS_EXPORTS,
    WIN32_CRED_EXPORTS,
    WIN32_ENV_EXPORTS,
    WIN32_PE_EXPORTS,
    WIN32_REGISTRY_EXPORTS,
    WIN32_SCHEDULER_EXPORTS,
    WIN32_SERVICE_EXPORTS,
    WIN32_SHORTCUT_EXPORTS,
    NODE_ASSERT_EXPORTS,
    NODE_ASSERT_STRICT_EXPORTS,
    NODE_ASYNC_HOOKS_EXPORTS,
    NODE_BUFFER_EXPORTS,
    NODE_CHILD_PROCESS_EXPORTS,
    NODE_CONSOLE_EXPORTS,
    NODE_CONSTANTS_EXPORTS,
    NODE_CRYPTO_EXPORTS,
    NODE_DGRAM_EXPORTS,
    NODE_DIAGNOSTICS_CHANNEL_EXPORTS,
    NODE_DNS_EXPORTS,
    NODE_DNS_PROMISES_EXPORTS,
    NODE_EVENTS_EXPORTS,
    NODE_FS_EXPORTS,
    NODE_FS_PROMISES_EXPORTS,
    NODE_HTTP_EXPORTS,
    NODE_HTTP2_EXPORTS,
    NODE_HTTPS_EXPORTS,
    NODE_MODULE_EXPORTS,
    NODE_NET_EXPORTS,
    NODE_OS_EXPORTS,
    NODE_PATH_EXPORTS,
    NODE_PATH_POSIX_EXPORTS,
    NODE_PATH_WIN32_EXPORTS,
    NODE_PERF_HOOKS_EXPORTS,
    NODE_PROCESS_EXPORTS,
    NODE_QUERYSTRING_EXPORTS,
    NODE_READLINE_EXPORTS,
    NODE_READLINE_PROMISES_EXPORTS,
    NODE_STREAM_EXPORTS,
    NODE_STREAM_CONSUMERS_EXPORTS,
    NODE_STREAM_PROMISES_EXPORTS,
    NODE_STREAM_WEB_EXPORTS,
    NODE_STRING_DECODER_EXPORTS,
    NODE_TIMERS_EXPORTS,
    NODE_TIMERS_PROMISES_EXPORTS,
    NODE_TLS_EXPORTS,
    NODE_TTY_EXPORTS,
    NODE_URL_EXPORTS,
    NODE_UTIL_EXPORTS,
    NODE_UTIL_TYPES_EXPORTS,
    NODE_V8_EXPORTS,
    NODE_VM_EXPORTS,
    NODE_SYS_EXPORTS,
    NODE_PUNYCODE_EXPORTS,
    NODE_TEST_EXPORTS,
    NODE_TEST_REPORTERS_EXPORTS,
    NODE_SQLITE_EXPORTS,
    NODE_SEA_EXPORTS,
    NODE_QUIC_EXPORTS,
    NODE_FFI_EXPORTS,
    NODE_REPL_EXPORTS,
    NODE_WORKER_THREADS_EXPORTS,
    NODE_ZLIB_EXPORTS,
];

const LITE_EXPECTED_EXPORTS: &[ModuleExports] = &[
    ANSI_EXPORTS,
    ARCHIVE_EXPORTS,
    ASSERT_EXPORTS,
    CHARS_EXPORTS,
    CONCURRENCY_EXPORTS,
    CONFIG_EXPORTS,
    CONFIG_DOTENV_EXPORTS,
    CONFIG_ENV_EXPORTS,
    CONFIG_JSON_EXPORTS,
    CONFIG_JSONC_EXPORTS,
    CONFIG_KEEPASS_EXPORTS,
    CONFIG_MAP_EXPORTS,
    CONFIG_TOML_EXPORTS,
    CONFIG_YAML_EXPORTS,
    CONSOLE_EXPORTS,
    CRYPTO_EXPORTS,
    DARWIN_KEYCHAIN_EXPORTS,
    DARWIN_LAUNCHD_EXPORTS,
    DARWIN_PLIST_EXPORTS,
    DOTENV_EXPORTS,
    ERROR_EXPORTS,
    EXEC_EXPORTS,
    EXEC_SCRIPT_EXPORTS,
    EXEC_SH_EXPORTS,
    EXEC_BASH_EXPORTS,
    EXEC_PWSH_EXPORTS,
    EXEC_POWERSHELL_EXPORTS,
    EXEC_CMD_EXPORTS,
    EXEC_PYTHON_EXPORTS,
    EXEC_UV_EXPORTS,
    EXEC_NODE_EXPORTS,
    EXEC_DENO_EXPORTS,
    EXEC_BUN_EXPORTS,
    EXEC_GO_EXPORTS,
    EXEC_DOTNET_EXPORTS,
    EXEC_RUBY_EXPORTS,
    FETCH_EXPORTS,
    FMT_EXPORTS,
    FMT_BYTES_EXPORTS,
    FMT_DURATION_EXPORTS,
    FMT_INSPECT_EXPORTS,
    FMT_PRINTF_EXPORTS,
    FMT_STRIP_ANSI_CODE_EXPORTS,
    FREEBSD_JAILS_EXPORTS,
    FREEBSD_RC_EXPORTS,
    FS_EXPORTS,
    FS_ACL_EXPORTS,
    HTML_EXPORTS,
    KEEPASS_EXPORTS,
    LINUX_KEYRING_EXPORTS,
    LINUX_LIBSECRET_EXPORTS,
    LINUX_MOUNTS_EXPORTS,
    LINUX_SYSTEMD_EXPORTS,
    LOG_EXPORTS,
    LOG_FILE_EXPORTS,
    LOG_JSON_EXPORTS,
    METRICS_EXPORTS,
    OS_EXPORTS,
    OS_DIRS_EXPORTS,
    ENV_EXPORTS,
    OS_KEYRING_EXPORTS,
    OS_PROC_EXPORTS,
    OS_RELEASE_EXPORTS,
    OS_SERVICE_EXPORTS,
    OS_SIGNALS_EXPORTS,
    OS_SYSINFO_EXPORTS,
    OS_USER_EXPORTS,
    OTEL_EXPORTS,
    PATH_EXPORTS,
    RESILIENCE_EXPORTS,
    RESILIENCE_HTTP_EXPORTS,
    RESULTS_EXPORTS,
    S3_EXPORTS,
    SLICES_EXPORTS,
    SSH_EXPORTS,
    STDIO_EXPORTS,
    STRINGS_EXPORTS,
    TEMPLATE_EXPORTS,
    TEST_EXPORTS,
    TRACE_EXPORTS,
    UNIX_RLIMIT_EXPORTS,
    UNIX_SIGNALS_EXPORTS,
    UNIX_USER_EXPORTS,
    UUID_EXPORTS,
    UUID_V4_EXPORTS,
    UUID_V7_EXPORTS,
    WIN32_ACCOUNTS_EXPORTS,
    WIN32_CRED_EXPORTS,
    WIN32_ENV_EXPORTS,
    WIN32_PE_EXPORTS,
    WIN32_REGISTRY_EXPORTS,
    WIN32_SCHEDULER_EXPORTS,
    WIN32_SERVICE_EXPORTS,
    WIN32_SHORTCUT_EXPORTS,
    NODE_ASSERT_EXPORTS,
    NODE_ASSERT_STRICT_EXPORTS,
    NODE_ASYNC_HOOKS_EXPORTS,
    NODE_BUFFER_EXPORTS,
    NODE_CHILD_PROCESS_EXPORTS,
    NODE_CONSOLE_EXPORTS,
    NODE_CONSTANTS_EXPORTS,
    NODE_CRYPTO_EXPORTS,
    NODE_DGRAM_EXPORTS,
    NODE_DIAGNOSTICS_CHANNEL_EXPORTS,
    NODE_DNS_EXPORTS,
    NODE_DNS_PROMISES_EXPORTS,
    NODE_EVENTS_EXPORTS,
    NODE_FS_EXPORTS,
    NODE_FS_PROMISES_EXPORTS,
    NODE_HTTP_EXPORTS,
    NODE_HTTP2_EXPORTS,
    NODE_HTTPS_EXPORTS,
    NODE_MODULE_EXPORTS,
    NODE_NET_EXPORTS,
    NODE_OS_EXPORTS,
    NODE_PATH_EXPORTS,
    NODE_PATH_POSIX_EXPORTS,
    NODE_PATH_WIN32_EXPORTS,
    NODE_PERF_HOOKS_LITE_EXPORTS,
    NODE_PROCESS_EXPORTS,
    NODE_QUERYSTRING_EXPORTS,
    NODE_READLINE_EXPORTS,
    NODE_READLINE_PROMISES_EXPORTS,
    NODE_STREAM_EXPORTS,
    NODE_STREAM_CONSUMERS_EXPORTS,
    NODE_STREAM_PROMISES_EXPORTS,
    NODE_STREAM_WEB_EXPORTS,
    NODE_STRING_DECODER_EXPORTS,
    NODE_TIMERS_EXPORTS,
    NODE_TIMERS_PROMISES_EXPORTS,
    NODE_TLS_EXPORTS,
    NODE_TTY_LITE_EXPORTS,
    NODE_URL_EXPORTS,
    NODE_UTIL_EXPORTS,
    NODE_UTIL_TYPES_EXPORTS,
    NODE_V8_EXPORTS,
    NODE_VM_EXPORTS,
    NODE_SYS_EXPORTS,
    NODE_PUNYCODE_EXPORTS,
    NODE_TEST_EXPORTS,
    NODE_TEST_REPORTERS_EXPORTS,
    NODE_SQLITE_EXPORTS,
    NODE_SEA_EXPORTS,
    NODE_QUIC_EXPORTS,
    NODE_FFI_EXPORTS,
    NODE_REPL_EXPORTS,
    NODE_WORKER_THREADS_EXPORTS,
    NODE_ZLIB_EXPORTS,
];

/// Returns all embedded `.d.ts` files for `profile`, suitable for release
/// archive `types/` staging or synthetic LSP workspace projection.
#[must_use]
pub fn files(profile: Profile) -> &'static [DtsFile] {
    match profile {
        Profile::V8 => V8_FILES,
        Profile::Lite => LITE_FILES,
    }
}

/// Returns the ambient global `.d.ts` source (`Vael` and `console`) for `profile`.
#[must_use]
pub fn globals_dts(profile: Profile) -> &'static str {
    match profile {
        Profile::V8 => V8_GLOBALS_DTS,
        Profile::Lite => LITE_GLOBALS_DTS,
    }
}

/// Returns the `.d.ts` declaration source for a canonical `vael:*` module
/// specifier in `profile`, or `None` if that specifier is not enabled in
/// `profile`.
#[must_use]
pub fn module_dts(profile: Profile, specifier: &str) -> Option<&'static str> {
    files(profile)
        .iter()
        .find(|file| file.specifier == Some(specifier))
        .map(|file| file.content)
}

/// Renders a deterministic, self-contained single-file `.d.ts` bundle for
/// `profile` (for example for `vjs types` stdout).
///
/// The bundle omits `/// <reference path="..." />` directives and inlines the
/// profile's `globals.d.ts` followed by every enabled `declare module "vael:*"`
/// declaration in registration order.
///
/// # Example
///
/// ```
/// use vaeljs_dts::{Profile, render_bundle};
///
/// let v8 = render_bundle(Profile::V8);
/// assert!(v8.contains("declare module \"vael:age\""));
/// assert!(v8.contains("declare module \"vael:fs\""));
/// ```
#[must_use]
pub fn render_bundle(profile: Profile) -> String {
    let profile_files = files(profile);
    let capacity: usize = profile_files
        .iter()
        .filter(|file| file.path != "index.d.ts")
        .map(|file| file.content.len() + 2)
        .sum();
    let mut out = String::with_capacity(capacity + 96);
    out.push_str("// TypeScript declarations for ");
    out.push_str(profile.name());
    out.push_str(" (Vael.engine = \"");
    out.push_str(profile.engine());
    out.push_str("\")\n\n");

    for file in profile_files {
        if file.path == "index.d.ts" {
            continue;
        }
        out.push_str(file.content.trim_end());
        out.push_str("\n\n");
    }
    out
}

/// Writes the complete `types/` declaration directory for `profile` into `dir`.
///
/// Creates `dir` and any nested subdirectories (such as `vael/uuid/`) as needed.
/// Output is deterministic and overwrites files at the same paths while
/// retaining any unrelated pre-existing files in `dir`.
///
/// # Errors
///
/// Returns an [`io::Error`] if directory creation or writing any `.d.ts` file
/// fails. Because files are written sequentially, an I/O error mid-operation
/// may leave earlier files written in `dir` without rolling back.
///
/// # Example
///
/// ```
/// use vaeljs_dts::{Profile, write_types_dir};
///
/// let dir = std::env::temp_dir().join(format!("vaeljs-dts-doctest-{}", std::process::id()));
/// write_types_dir(Profile::Lite, &dir).unwrap();
/// assert!(dir.join("index.d.ts").is_file());
/// assert!(dir.join("vael/fs.d.ts").is_file());
/// assert!(!dir.join("vael/age.d.ts").exists());
/// std::fs::remove_dir_all(&dir).unwrap();
/// ```
pub fn write_types_dir(profile: Profile, dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for file in files(profile) {
        let mut dest = PathBuf::from(dir);
        for component in Path::new(file.path).components() {
            match component {
                Component::Normal(part) => dest.push(part),
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("invalid embedded declaration path component: {other:?}"),
                    ));
                }
            }
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, file.content)?;
    }
    Ok(())
}

/// Returns the expected runtime export surface for every `vael:*` module
/// enabled in `profile`, in registration order.
#[must_use]
pub fn expected_exports(profile: Profile) -> &'static [ModuleExports] {
    match profile {
        Profile::V8 => V8_EXPECTED_EXPORTS,
        Profile::Lite => LITE_EXPECTED_EXPORTS,
    }
}

/// Parses every `declare module "<specifier>" { ... }` block in `dts` and
/// returns its declared runtime value exports.
///
/// TypeScript-only exports (`export type`, `export interface`, `export const enum`,
/// and `export { type ... }`) are excluded so runtime CI drift tests can compare
/// declared exports 1:1 against `Object.keys(moduleNamespace)`.
///
/// # Example
///
/// ```
/// use vaeljs_dts::{Profile, module_dts, parse_declared_exports};
///
/// let fs_dts = module_dts(Profile::V8, "vael:fs").unwrap();
/// let parsed = parse_declared_exports(fs_dts);
/// assert_eq!(parsed.len(), 1);
/// assert_eq!(parsed[0].specifier, "vael:fs");
/// assert!(parsed[0].exports.contains(&"writeFileAtomic".to_string()));
/// assert!(!parsed[0].has_default);
/// ```
#[must_use]
pub fn parse_declared_exports(dts: &str) -> Vec<DeclaredModuleExports> {
    parser::parse_declared_exports(dts)
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
