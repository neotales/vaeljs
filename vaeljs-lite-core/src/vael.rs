//! Native `Vael` introspection object for the QuickJS runtime.
//!
//! The registry, the module list, and the native `vael:chars`, `vael:crypto`,
//! `vael:fs`, `vael:os`, `vael:os/dirs`, `vael:ssh`, `vael:strings`, and
//! `vael:uuid` (`vael:uuid`, `vael:uuid/v4`, `vael:uuid/v7`) objects are Rust
//! values. Shared ECMAScript and factory modules (`vael:ansi`, `vael:archive`,
//! `vael:assert`, `vael:concurrency`, `vael:console`, `vael:error`, `vael:exec`,
//! `vael:fetch`, `vael:fmt`, `vael:fmt/bytes`, `vael:fmt/duration`,
//! `vael:fmt/inspect`, `vael:fmt/printf`, `vael:fmt/strip-ansi-code`,
//! `vael:fs/acl`, `vael:path`, `vael:resilience`, `vael:resilience/http`,
//! `vael:results`, `vael:slices`, `vael:template`, and `vael:test`) are
//! constructed once per context from their factories with native QuickJS host
//! hooks.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use rquickjs::{
    Array, Ctx, Exception, Function, JsLifetime, Object, Persistent, Result, String as JsString,
    Value, function::Opt,
};

/// The context-local native state shared by the registry and the native module.
///
/// It is stored as QuickJS userdata so user code cannot replace the function
/// objects between runtime creation and a later import. The persistent roots are
/// released when the context is dropped, while the runtime is still alive.
pub(super) struct VaelState {
    /// The frozen public `vael:ansi` object, when selected.
    #[cfg(feature = "vael-ansi")]
    pub(super) ansi: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:archive` object, when selected.
    #[cfg(feature = "vael-archive")]
    pub(super) archive: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:keepass` object, when selected.
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    pub(super) keepass: Option<Persistent<Object<'static>>>,
    /// Per-context KeePass handle table.
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    pub(super) keepass_state: RefCell<super::keepass::KeepassTable>,
    /// The frozen public `vael:assert` callable function, when selected.
    #[cfg(feature = "vael-assert")]
    pub(super) assert: Option<Persistent<Value<'static>>>,
    /// The frozen public `vael:chars` object, when the feature is selected.
    #[cfg(feature = "vael-chars")]
    pub(super) chars: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:concurrency` object, when selected.
    #[cfg(feature = "vael-concurrency")]
    pub(super) concurrency: Option<Persistent<Object<'static>>>,
    /// The live `globalThis.console` object captured at installation time, when
    /// `vael-console` is selected.
    #[cfg(feature = "vael-console")]
    pub(super) console: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:crypto` object, when the feature is selected.
    #[cfg(feature = "vael-crypto")]
    pub(super) crypto: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:db` object, when `vael-db` is enabled (and not virtual-fs).
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    pub(super) db: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:db/migrate` object, when `vael-db` is enabled (and not virtual-fs).
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    pub(super) db_migrate: RefCell<Option<Persistent<Object<'static>>>>,
    /// Per-context database connection & transaction registry.
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    pub(super) db_state: RefCell<crate::db::DbState>,
    /// The frozen public `vael:dotenv` object, when the feature is selected.
    #[cfg(feature = "vael-dotenv")]
    pub(super) dotenv: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:env` object, when the feature is selected.
    #[cfg(feature = "vael-env")]
    pub(super) env: Option<Persistent<Object<'static>>>,
    /// Per-runtime isolated environment store for `wasm32`, `virtual-fs`, or
    /// `node:worker_threads` workers (shared with `node:process` env).
    #[cfg(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt"
    ))]
    #[cfg_attr(
        not(any(
            feature = "vael-env",
            feature = "node-compat",
            feature = "vael-ansi",
            feature = "vael-fmt"
        )),
        allow(dead_code)
    )]
    pub(super) env_store: Rc<RefCell<SharedEnvStore>>,
    /// Whether this runtime is a `node:worker_threads` worker.
    #[cfg_attr(
        not(any(feature = "vael-env", feature = "vael-ansi", feature = "vael-fmt")),
        allow(dead_code)
    )]
    pub(super) is_worker: bool,
    /// The frozen public `vael:error` object, when selected.
    #[cfg(feature = "vael-error")]
    pub(super) error: Option<Persistent<Object<'static>>>,
    /// Frozen `Cipher.prototype` for `createEncryptor` / `createDecryptor`.
    #[cfg(feature = "vael-crypto")]
    pub(super) cipher_proto: Option<Persistent<Object<'static>>>,
    /// Frozen `Hash.prototype` for `createHash` / `createHmac`.
    #[cfg(feature = "vael-crypto")]
    pub(super) hash_proto: Option<Persistent<Object<'static>>>,
    /// Per-context bounded table of open stateful ciphers.
    #[cfg(feature = "vael-crypto")]
    pub(super) cipher_table: RefCell<vaeljs_std::crypto::cipher::CipherTable>,
    /// Per-context bounded table of open incremental hashes / HMACs.
    #[cfg(feature = "vael-crypto")]
    pub(super) digest_table: RefCell<vaeljs_std::crypto::hash::DigestTable>,
    /// Shared pending job & byte budget for `*Async` `vael:crypto` helpers.
    #[cfg(feature = "vael-crypto")]
    pub(super) crypto_async_budget: std::sync::Arc<crate::crypto::CryptoAsyncBudget>,
    /// Internal QuickJS class ID for `SharedArrayBuffer`, if available.
    #[cfg(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "node-compat",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades"
            )
        )
    ))]
    pub(super) shared_array_buffer_class_id: Option<rquickjs::qjs::JSClassID>,
    /// The frozen public `vael:exec` object, when the feature is selected.
    #[cfg(feature = "vael-exec")]
    pub(super) exec: Option<Persistent<Object<'static>>>,
    /// Per-context handle table of active OS advisory file locks, dropped when
    /// the QuickJS context drops.
    #[cfg(feature = "vael-exec")]
    pub(super) exec_locks: Rc<RefCell<crate::exec::ExecLockTable>>,
    /// Per-context handle table of active spawned child processes, killed and
    /// reaped when the QuickJS context drops.
    #[cfg(feature = "vael-exec")]
    pub(super) exec_children: Rc<RefCell<crate::exec::ExecChildTable>>,
    /// The frozen public `vael:fetch` object, when the feature is selected.
    #[cfg(feature = "vael-fetch")]
    pub(super) fetch: Option<Persistent<Object<'static>>>,
    /// Active async download slot counter capped at `MAX_OPEN_DOWNLOADS`.
    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    pub(super) open_downloads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// The frozen public `vael:fmt` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:fmt/bytes` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_bytes: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:fmt/duration` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_duration: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:fmt/inspect` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_inspect: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:fmt/printf` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_printf: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:fmt/strip-ansi-code` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_strip_ansi_code: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:fs` object, when the feature is selected.
    #[cfg(feature = "vael-fs")]
    pub(super) fs: Option<Persistent<Object<'static>>>,
    /// Frozen `vael:fs/acl` object, when `vael-fs` is enabled outside VFS mode.
    #[cfg(feature = "vael-fs")]
    pub(super) fs_acl: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:html` object, when `vael-html` is enabled.
    #[cfg(feature = "vael-html")]
    pub(super) html: Option<Persistent<Object<'static>>>,
    /// Per-context bounded store of open HTML documents and node handles.
    #[cfg(feature = "vael-html")]
    pub(super) html_store: Rc<RefCell<vaeljs_std::html::HtmlStore>>,
    /// Frozen `HtmlDocument.prototype`.
    #[cfg(feature = "vael-html")]
    pub(super) html_doc_proto: Option<Persistent<Object<'static>>>,
    /// Frozen `HtmlElement.prototype`.
    #[cfg(feature = "vael-html")]
    pub(super) html_elem_proto: Option<Persistent<Object<'static>>>,
    /// Frozen `ClassList.prototype`.
    #[cfg(feature = "vael-html")]
    pub(super) html_class_list_proto: Option<Persistent<Object<'static>>>,
    /// Saved `(code, message) => new HtmlError(code, message)` factory.
    #[cfg(feature = "vael-html")]
    pub(super) html_error_factory: Option<Persistent<Function<'static>>>,
    /// Saved `Array.prototype.values` intrinsic for `ClassList[Symbol.iterator]`.
    #[cfg(feature = "vael-html")]
    pub(super) html_array_values: Option<Persistent<Function<'static>>>,
    /// Shared virtual filesystem handle when `virtual-fs` is active.
    #[cfg(feature = "virtual-fs")]
    pub(super) virtual_fs: Option<Rc<RefCell<crate::virtual_fs::VirtualFs>>>,
    /// Frozen virtual `vael:fs` registry object when `virtual-fs` is active.
    #[cfg(feature = "virtual-fs")]
    pub(super) virtual_fs_obj: Option<Persistent<Object<'static>>>,
    /// Whether this runtime is running inside a bounded virtual filesystem.
    #[cfg_attr(
        not(any(
            feature = "vael-ansi",
            feature = "vael-env",
            feature = "vael-fmt",
            feature = "vael-os",
            feature = "vael-path",
            feature = "vael-template",
            all(
                not(target_arch = "wasm32"),
                any(
                    feature = "vael-darwin",
                    feature = "vael-darwin-plist",
                    feature = "vael-win32"
                )
            )
        )),
        allow(dead_code)
    )]
    pub(super) in_virtual_fs: bool,
    /// The captured `%TypedArray%.prototype.byteLength` native getter.
    ///
    /// Used by `vael:archive`, `vael:crypto`, `vael:exec`, `vael:fetch`,
    /// `vael:fs`, and `vael:ssh` to read the live byte length of
    /// length-tracking resizable-`ArrayBuffer` `Uint8Array` views without
    /// consulting mutable prototype properties.
    #[cfg(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "node-compat",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades"
            )
        )
    ))]
    pub(super) typed_array_byte_length: Option<Persistent<Function<'static>>>,
    /// The frozen public `vael:os` object, when the feature is selected.
    #[cfg(feature = "vael-os")]
    pub(super) os: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:os/dirs` object, when the feature is selected.
    #[cfg(feature = "vael-os")]
    pub(super) os_dirs: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:os/release` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_release: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:os/user` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_user: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:os/signals` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_signals: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:os/sysinfo` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_sysinfo: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:os/proc` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_proc: Option<Persistent<Object<'static>>>,
    /// Active `vael:os/signals` listener records for `off()` and cleanup on `Drop`.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_signal_listeners: RefCell<Vec<super::os::SignalListenerEntry>>,
    /// Monotonic ID generator for `os_signal_listeners`.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_signal_next_id: std::sync::atomic::AtomicU64,
    /// The frozen public `vael:path` object, when the feature is selected.
    #[cfg(feature = "vael-path")]
    pub(super) path: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:resilience` object, when selected.
    #[cfg(feature = "vael-resilience")]
    pub(super) resilience: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:resilience/http` object, when selected.
    #[cfg(feature = "vael-resilience")]
    pub(super) resilience_http: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:results` object, when selected.
    #[cfg(feature = "vael-results")]
    pub(super) results: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:slices` object, when the feature is selected.
    #[cfg(feature = "vael-slices")]
    pub(super) slices: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:ssh` object, when the feature is selected.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh: Option<Persistent<Object<'static>>>,
    /// Frozen `SshConnection` prototype carrying `[Symbol.dispose]`.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_conn_proto: Option<Persistent<Object<'static>>>,
    /// Private `FinalizationRegistry` cleanup state for abandoned `SshConnection`s.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_gc: Option<super::ssh::SshGcRegistry>,
    /// Per-context handle table of open SSH connections, dropped when the
    /// QuickJS context drops.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_state: RefCell<crate::ssh::LiteSshState>,
    /// The frozen public `vael:strings` object, when the feature is selected.
    #[cfg(feature = "vael-strings")]
    pub(super) strings: Option<Persistent<Object<'static>>>,
    /// The captured `String.prototype.slice` used for bounded text windows.
    ///
    /// The search binding calls this intrinsic instead of converting the whole
    /// string. A replacement made after runtime creation does not change it.
    #[cfg(feature = "vael-strings")]
    pub(super) slice: Option<Persistent<Function<'static>>>,
    /// The frozen public `vael:template` object, when the feature is selected.
    #[cfg(feature = "vael-template")]
    pub(super) template: Option<Persistent<Object<'static>>>,
    /// Frozen `Template.prototype` for `compile()`.
    #[cfg(feature = "vael-template")]
    pub(super) template_proto: Option<Persistent<Object<'static>>>,
    /// Frozen `TemplateSet.prototype` for `createTemplateSet()`.
    #[cfg(feature = "vael-template")]
    pub(super) template_set_proto: Option<Persistent<Object<'static>>>,
    /// Internal QuickJS class ID for plain/user objects (`JS_CLASS_OBJECT`).
    #[cfg(feature = "vael-template")]
    pub(super) object_class_id: rquickjs::qjs::JSClassID,
    /// Intrinsic `TypeError` constructor captured at installation time.
    #[cfg(feature = "vael-template")]
    pub(super) type_error_ctor: Option<Persistent<Function<'static>>>,
    /// Intrinsic `RangeError` constructor captured at installation time.
    #[cfg(feature = "vael-template")]
    pub(super) range_error_ctor: Option<Persistent<Function<'static>>>,
    /// The frozen public `vael:test` object, when the feature is selected.
    #[cfg(feature = "vael-test")]
    pub(super) test: Option<Persistent<Object<'static>>>,
    /// Installs the unhandled rejection handler on first `vael:test` access.
    #[cfg(feature = "vael-test")]
    pub(super) test_ensure_handler: Option<Persistent<Function<'static>>>,
    /// The JS unhandled rejection callback registered by `vael:test`.
    #[cfg(feature = "vael-test")]
    pub(super) rejection_handler: RefCell<Option<Persistent<Function<'static>>>>,
    /// The frozen public `vael:uuid` object, when the feature is selected.
    #[cfg(feature = "vael-uuid")]
    pub(super) uuid: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:uuid/v4` object, when the feature is selected.
    #[cfg(feature = "vael-uuid")]
    pub(super) uuid_v4: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:uuid/v7` object, when the feature is selected.
    #[cfg(feature = "vael-uuid")]
    pub(super) uuid_v7: Option<Persistent<Object<'static>>>,
    /// Captured `Date` constructor for pure-Rust `vael:darwin/plist`.
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    pub(super) plist_date_ctor: Option<Persistent<Function<'static>>>,
    /// Captured `Date.prototype.getTime` for pure-Rust `vael:darwin/plist`.
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    pub(super) plist_date_get_time: Option<Persistent<Function<'static>>>,
    /// Frozen `vael:darwin/plist` object, when `vael-darwin-plist` or `vael-darwin` is enabled.
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    pub(super) darwin_plist: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    pub(super) darwin_keychain: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    pub(super) darwin_launchd: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    pub(super) freebsd_jails: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    pub(super) freebsd_rc: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    pub(super) linux_keyring: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    pub(super) linux_libsecret: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    pub(super) linux_mounts: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    pub(super) linux_systemd: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    pub(super) os_keyring: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    pub(super) os_service: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    pub(super) unix_rlimit: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    pub(super) unix_signals: Option<Persistent<Object<'static>>>,
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    pub(super) unix_user: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:win32/pe` object, when `vael-win32-pe` or `vael-win32` is selected.
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    pub(super) win32_pe: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:win32/cred` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_cred: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:win32/registry` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_registry: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:win32/env` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_env: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:win32/accounts` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_accounts: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:win32/shortcut` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_shortcut: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:win32/service` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_service: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:win32/scheduler` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_scheduler: Option<Persistent<Object<'static>>>,
    /// Open `RegistryKey` handle table cleaned up on `close()` or `Runtime::drop`.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_reg_keys: RefCell<crate::win32::RegKeyTable>,
    /// Shared host event-loop reactor (timers, completions, worker pool).
    #[allow(dead_code)]
    pub(super) reactor: Rc<RefCell<crate::reactor::HostReactor>>,
    /// Frozen snapshots of embedder `vael:*` host modules (including opt-in overrides).
    pub(super) host_modules: RefCell<BTreeMap<String, Persistent<Object<'static>>>>,
    /// Built-in specifiers explicitly disabled in this runtime (e.g. parent
    /// overrides blocked inside child worker isolates).
    pub(super) blocked_builtins: RefCell<HashSet<String>>,
    /// Specifiers currently included in `list`.
    pub(super) list_entries: RefCell<Vec<String>>,
    /// The frozen canonical module list returned for every call.
    pub(super) list: RefCell<Persistent<Array<'static>>>,
}

// `VaelState` holds no `'js` value directly: `Persistent` is runtime-rooted and
// carries no lifetime. The type is therefore safe to store as userdata.
unsafe impl<'js> JsLifetime<'js> for VaelState {
    type Changed<'to> = VaelState;
}

/// Installs the native `Vael` global and its registry.
///
/// The object and its properties are non-writable, non-enumerable, and
/// non-configurable. The registry returns the same object for every lookup and
/// `undefined` for every other string; a non-string name throws the intrinsic
/// `TypeError`.
pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    stdout: Option<&crate::runtime::StdoutSink>,
    stderr: Option<&crate::runtime::StdoutSink>,
    force_tty: Option<bool>,
    #[cfg(feature = "virtual-fs")] virtual_fs: Option<&Rc<RefCell<crate::virtual_fs::VirtualFs>>>,
    #[cfg(feature = "vael-test")] rejections: &Rc<RefCell<crate::runtime::RejectionState>>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    worker_env: Option<&std::collections::HashMap<String, String>>,
) -> Result<()> {
    let is_worker = worker_env.is_some();
    #[cfg(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt"
    ))]
    let env_store = Rc::new(RefCell::new(match worker_env {
        Some(snapshot) => SharedEnvStore::from_snapshot(snapshot),
        None => SharedEnvStore::default(),
    }));
    #[cfg(not(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt"
    )))]
    let _ = worker_env;
    #[cfg(not(any(feature = "vael-ansi", feature = "vael-fmt", feature = "vael-test")))]
    let _ = stdout;
    #[cfg(not(feature = "vael-test"))]
    let _ = stderr;
    #[cfg(not(feature = "vael-ansi"))]
    let _ = force_tty;
    #[cfg(not(all(feature = "timers", not(target_arch = "wasm32"))))]
    let _ = reactor;
    #[cfg(all(
        feature = "timers",
        not(target_arch = "wasm32"),
        not(any(feature = "vael-concurrency", feature = "vael-test"))
    ))]
    let _ = reactor;
    #[cfg(feature = "virtual-fs")]
    let in_virtual_fs = virtual_fs.is_some();
    #[cfg(not(feature = "virtual-fs"))]
    let in_virtual_fs = false;
    #[cfg(feature = "vael-ansi")]
    let ansi: Option<Object<'js>> = Some(build_ansi(ctx, stdout, force_tty, in_virtual_fs)?);
    #[cfg(feature = "vael-archive")]
    let archive: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::archive::object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    let keepass: Option<Object<'js>> = Some(super::keepass::object(ctx)?);
    #[cfg(feature = "vael-assert")]
    let assert: Option<Value<'js>> = Some(build_assert(ctx)?);
    #[cfg(feature = "vael-chars")]
    let chars: Option<Object<'js>> = Some(super::chars::object(ctx)?);
    #[cfg(feature = "vael-error")]
    let error: Option<Object<'js>> = Some(build_error(ctx)?);
    #[cfg(feature = "vael-env")]
    let env: Option<Object<'js>> = Some(super::env::object(ctx, in_virtual_fs)?);
    #[cfg(all(feature = "vael-dotenv", feature = "vael-env"))]
    let dotenv: Option<Object<'js>> = Some(super::dotenv::object(ctx, env.as_ref())?);
    #[cfg(all(feature = "vael-dotenv", not(feature = "vael-env")))]
    let dotenv: Option<Object<'js>> = Some(super::dotenv::object(ctx, None)?);
    #[cfg(feature = "vael-results")]
    let results: Option<Object<'js>> = {
        let error_obj = error.as_ref().ok_or(rquickjs::Error::Unknown)?;
        Some(build_results(ctx, error_obj)?)
    };
    #[cfg(feature = "vael-concurrency")]
    let concurrency: Option<Object<'js>> = {
        let error_obj = error.as_ref().ok_or(rquickjs::Error::Unknown)?;
        let results_obj = results.as_ref().ok_or(rquickjs::Error::Unknown)?;
        Some(build_concurrency(
            ctx,
            error_obj,
            results_obj,
            #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
            reactor,
        )?)
    };
    #[cfg(feature = "vael-resilience")]
    let resilience_objects: Option<ResilienceObjects<'js>> = {
        let error_obj = error.as_ref().ok_or(rquickjs::Error::Unknown)?;
        let results_obj = results.as_ref().ok_or(rquickjs::Error::Unknown)?;
        let concurrency_obj = concurrency.as_ref().ok_or(rquickjs::Error::Unknown)?;
        Some(build_resilience(
            ctx,
            error_obj,
            results_obj,
            concurrency_obj,
        )?)
    };
    #[cfg(feature = "vael-console")]
    let console: Option<Object<'js>> = Some(ctx.globals().get("console")?);
    #[cfg(feature = "vael-crypto")]
    let crypto: Option<Object<'js>> = Some(super::crypto::object(ctx)?);
    #[cfg(feature = "vael-crypto")]
    let cipher_proto: Option<Object<'js>> = Some(super::crypto::build_cipher_proto(ctx)?);
    #[cfg(feature = "vael-crypto")]
    let hash_proto: Option<Object<'js>> = Some(super::crypto::build_hash_proto(ctx)?);
    #[cfg(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "node-compat",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades"
            )
        )
    ))]
    let shared_array_buffer_class_id: Option<rquickjs::qjs::JSClassID> = {
        let sab_val: Value<'js> = ctx.eval(
            "typeof SharedArrayBuffer === 'function' ? new SharedArrayBuffer(0) : undefined",
        )?;
        if sab_val.is_object() {
            Some(unsafe { rquickjs::qjs::JS_GetClassID(sab_val.as_raw()) })
        } else {
            None
        }
    };
    #[cfg(feature = "vael-exec")]
    let exec_locks = Rc::new(RefCell::new(crate::exec::ExecLockTable::new()));
    #[cfg(feature = "vael-exec")]
    let exec_children = Rc::new(RefCell::new(crate::exec::ExecChildTable::new()));
    #[cfg(feature = "vael-exec")]
    let exec: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::exec::object(ctx, &exec_locks)?)
    } else {
        None
    };
    #[cfg(feature = "vael-fetch")]
    let fetch: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::fetch::object(ctx)?)
    } else {
        None
    };
    #[cfg(feature = "vael-fmt")]
    let fmt_objects = build_fmt(ctx, stdout)?;
    #[cfg(feature = "vael-fs")]
    let fs: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::fs::object(ctx)?)
    } else {
        None
    };
    #[cfg(feature = "vael-fs")]
    let fs_acl: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::fs_acl::object(ctx)?)
    } else {
        None
    };
    #[cfg(feature = "vael-html")]
    let html_init = super::html::init(ctx)?;
    #[cfg(feature = "virtual-fs")]
    let virtual_fs_obj: Option<Object<'js>> = if in_virtual_fs {
        Some(super::virtual_fs::object(ctx)?)
    } else {
        None
    };
    #[cfg(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-crypto",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "node-compat",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades"
            )
        )
    ))]
    let typed_array_byte_length: Persistent<Function<'static>> = {
        let uint8_ctor: Object<'js> = ctx.globals().get("Uint8Array")?;
        let uint8_proto: Object<'js> = uint8_ctor.get("prototype")?;
        let ta_proto = super::native::get_prototype(ctx, uint8_proto.as_raw())?;
        let getter = super::native::own_getter(ctx, ta_proto.as_raw(), c"byteLength")?;
        Persistent::save(ctx, getter)
    };
    #[cfg(feature = "vael-os")]
    let os: Option<Object<'js>> = Some(super::os::object(ctx)?);
    #[cfg(feature = "vael-os")]
    let os_dirs: Option<Object<'js>> = Some(super::os::dirs_object(ctx)?);
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    let os_release: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::os::release_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    let os_user: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::os::user_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    let os_signals: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::os::signals_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    let os_sysinfo: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::os::sysinfo_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    let os_proc: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::os::proc_object(ctx)?)
    } else {
        None
    };
    #[cfg(feature = "vael-path")]
    let path: Option<Object<'js>> = Some(build_path(ctx)?);
    #[cfg(feature = "vael-slices")]
    let slices: Option<Object<'js>> = {
        let chars_obj = chars.as_ref().ok_or(rquickjs::Error::Unknown)?;
        Some(build_slices(ctx, chars_obj)?)
    };
    #[cfg(feature = "vael-ssh")]
    let ssh: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::ssh::object(ctx)?)
    } else {
        None
    };
    #[cfg(feature = "vael-ssh")]
    let ssh_conn_proto: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::ssh::connection_proto(ctx)?)
    } else {
        None
    };
    #[cfg(feature = "vael-ssh")]
    let ssh_gc = if !in_virtual_fs {
        super::ssh::init_gc_registry(ctx)?
    } else {
        None
    };
    #[cfg(feature = "vael-strings")]
    let strings: Option<Object<'js>> = Some(super::strings::object(ctx)?);
    #[cfg(feature = "vael-strings")]
    let slice: Persistent<Function<'static>> = {
        let constructor: Object<'js> = ctx.globals().get("String")?;
        let prototype: Object<'js> = constructor.get("prototype")?;
        let function: Function<'js> = prototype.get("slice")?;
        Persistent::save(ctx, function)
    };
    #[cfg(feature = "vael-template")]
    let template: Option<Object<'js>> = Some(super::template::object(ctx)?);
    #[cfg(feature = "vael-template")]
    let template_proto: Option<Object<'js>> = Some(super::template::build_template_proto(ctx)?);
    #[cfg(feature = "vael-template")]
    let template_set_proto: Option<Object<'js>> =
        Some(super::template::build_template_set_proto(ctx)?);
    #[cfg(feature = "vael-template")]
    let object_class_id: rquickjs::qjs::JSClassID = {
        let obj = Object::new(ctx.clone())?;
        unsafe { rquickjs::qjs::JS_GetClassID(obj.as_raw()) }
    };
    #[cfg(feature = "vael-template")]
    let type_error_ctor: Persistent<Function<'static>> = {
        let ctor: Function<'js> = ctx.globals().get("TypeError")?;
        Persistent::save(ctx, ctor)
    };
    #[cfg(feature = "vael-template")]
    let range_error_ctor: Persistent<Function<'static>> = {
        let ctor: Function<'js> = ctx.globals().get("RangeError")?;
        Persistent::save(ctx, ctor)
    };
    #[cfg(feature = "vael-test")]
    let (test_module, test_ensure_handler) = build_test(
        ctx,
        stdout,
        stderr,
        rejections,
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        reactor,
    )?;
    #[cfg(feature = "vael-uuid")]
    let uuid_objects = super::uuid::objects(ctx)?;
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    let (plist_date_ctor, plist_date_get_time): (
        Persistent<Function<'static>>,
        Persistent<Function<'static>>,
    ) = {
        let date_obj: Object<'js> = ctx.globals().get("Date")?;
        let date_ctor: Function<'js> = ctx.eval("((D) => (ms) => new D(ms))(Date)")?;
        let date_proto: Object<'js> = date_obj.get("prototype")?;
        let get_time: Function<'js> = date_proto.get("getTime")?;
        (
            Persistent::save(ctx, date_ctor),
            Persistent::save(ctx, get_time),
        )
    };
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    let darwin_plist: Option<Object<'js>> =
        Some(super::platform_os::darwin_plist::plist_object(ctx)?);
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    let darwin_keychain: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::darwin::keychain_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    let darwin_launchd: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::darwin::launchd_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    let freebsd_jails: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::freebsd::jails_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    let freebsd_rc: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::freebsd::rc_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    let linux_keyring: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::linux::keyring_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    let linux_libsecret: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::linux::libsecret_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    let linux_mounts: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::linux::mounts_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    let linux_systemd: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::linux::systemd_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    let os_keyring: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::os_facades::keyring_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    let os_service: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::os_facades::service_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    let unix_rlimit: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::unix::rlimit_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    let unix_signals: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::unix::signals_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    let unix_user: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::platform_os::unix::user_object(ctx)?)
    } else {
        None
    };
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    let win32_pe: Option<Object<'js>> = Some(super::win32::pe_object(ctx)?);
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    let win32_cred: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::win32::cred_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    let win32_registry: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::win32::registry_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    let win32_env: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::win32::env_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    let win32_accounts: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::win32::accounts_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    let win32_shortcut: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::win32::shortcut_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    let win32_service: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::win32::service_object(ctx)?)
    } else {
        None
    };
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    let win32_scheduler: Option<Object<'js>> = if !in_virtual_fs {
        Some(super::win32::scheduler_object(ctx)?)
    } else {
        None
    };

    let list = Array::new(ctx.clone())?;
    #[cfg_attr(
        not(any(
            feature = "vael-ansi",
            feature = "vael-archive",
            feature = "vael-keepass",
            feature = "vael-assert",
            feature = "vael-chars",
            feature = "vael-concurrency",
            feature = "vael-console",
            feature = "vael-crypto",
            feature = "vael-darwin",
            feature = "vael-darwin-plist",
            feature = "vael-error",
            feature = "vael-exec",
            feature = "vael-fetch",
            feature = "vael-fmt",
            feature = "vael-freebsd",
            feature = "vael-fs",
            feature = "vael-html",
            feature = "vael-linux",
            feature = "vael-os",
            feature = "vael-os-facades",
            feature = "vael-path",
            feature = "vael-resilience",
            feature = "vael-results",
            feature = "vael-slices",
            feature = "vael-ssh",
            feature = "vael-strings",
            feature = "vael-template",
            feature = "vael-test",
            feature = "vael-unix",
            feature = "vael-uuid",
            feature = "vael-win32",
            feature = "vael-win32-pe",
            feature = "virtual-fs"
        )),
        allow(unused_mut)
    )]
    let mut index = 0;
    #[cfg(feature = "vael-ansi")]
    if ansi.is_some() {
        list.set(index, vaeljs_builtins::ansi::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-archive")]
    if archive.is_some() {
        list.set(index, super::archive::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-assert")]
    if assert.is_some() {
        list.set(index, vaeljs_builtins::assert::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-chars")]
    if chars.is_some() {
        list.set(index, vaeljs_builtins::chars::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-concurrency")]
    if concurrency.is_some() {
        list.set(index, vaeljs_builtins::concurrency::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-console")]
    if console.is_some() {
        list.set(index, vaeljs_builtins::console::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-crypto")]
    if crypto.is_some() {
        list.set(index, super::crypto::SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if darwin_keychain.is_some() {
        list.set(index, super::platform_os::darwin::KEYCHAIN_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if darwin_launchd.is_some() {
        list.set(index, super::platform_os::darwin::LAUNCHD_SPECIFIER)?;
        index += 1;
    }
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    if darwin_plist.is_some() {
        list.set(index, super::platform_os::darwin_plist::PLIST_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        list.set(index, vaeljs_builtins::db::SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::db::MIGRATE_SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-dotenv")]
    if dotenv.is_some() {
        list.set(index, super::dotenv::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-env")]
    if env.is_some() {
        list.set(index, super::env::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-error")]
    if error.is_some() {
        list.set(index, vaeljs_builtins::error::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-exec")]
    if exec.is_some() {
        list.set(index, super::exec::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-fetch")]
    if fetch.is_some() {
        list.set(index, super::fetch::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-fmt")]
    {
        list.set(index, vaeljs_builtins::fmt::SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::fmt::BYTES_SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::fmt::DURATION_SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::fmt::INSPECT_SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::fmt::PRINTF_SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::fmt::STRIP_ANSI_CODE_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if freebsd_jails.is_some() {
        list.set(index, super::platform_os::freebsd::JAILS_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if freebsd_rc.is_some() {
        list.set(index, super::platform_os::freebsd::RC_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-fs", not(feature = "virtual-fs")))]
    if fs.is_some() {
        list.set(index, vaeljs_std::fs::SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-fs", feature = "virtual-fs"))]
    if fs.is_some() || virtual_fs_obj.is_some() {
        list.set(index, vaeljs_std::fs::SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "virtual-fs", not(feature = "vael-fs")))]
    if virtual_fs_obj.is_some() {
        list.set(index, super::virtual_fs::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-fs")]
    if fs_acl.is_some() {
        list.set(index, super::fs_acl::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-html")]
    {
        list.set(index, super::html::SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    if keepass.is_some() {
        list.set(index, super::keepass::SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if linux_keyring.is_some() {
        list.set(index, super::platform_os::linux::KEYRING_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if linux_libsecret.is_some() {
        list.set(index, super::platform_os::linux::LIBSECRET_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if linux_mounts.is_some() {
        list.set(index, super::platform_os::linux::MOUNTS_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if linux_systemd.is_some() {
        list.set(index, super::platform_os::linux::SYSTEMD_SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-os")]
    if os.is_some() {
        list.set(index, super::os::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-os")]
    if os_dirs.is_some() {
        list.set(index, super::os::DIRS_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    if os_keyring.is_some() {
        list.set(index, super::platform_os::os_facades::KEYRING_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if os_proc.is_some() {
        list.set(index, super::os::PROC_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if os_release.is_some() {
        list.set(index, super::os::RELEASE_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    if os_service.is_some() {
        list.set(index, super::platform_os::os_facades::SERVICE_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if os_signals.is_some() {
        list.set(index, super::os::SIGNALS_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if os_sysinfo.is_some() {
        list.set(index, super::os::SYSINFO_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if os_user.is_some() {
        list.set(index, super::os::USER_SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-path")]
    if path.is_some() {
        list.set(index, vaeljs_builtins::path::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-resilience")]
    if resilience_objects.is_some() {
        list.set(index, vaeljs_builtins::resilience::SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::resilience::HTTP_SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-results")]
    if results.is_some() {
        list.set(index, vaeljs_builtins::results::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-slices")]
    if slices.is_some() {
        list.set(index, vaeljs_builtins::slices::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-ssh")]
    if ssh.is_some() {
        list.set(index, vaeljs_std::ssh::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-strings")]
    if strings.is_some() {
        list.set(index, vaeljs_builtins::strings::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-template")]
    if template.is_some() {
        list.set(index, super::template::SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-test")]
    {
        list.set(index, vaeljs_builtins::test::SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if unix_rlimit.is_some() {
        list.set(index, super::platform_os::unix::RLIMIT_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if unix_signals.is_some() {
        list.set(index, super::platform_os::unix::SIGNALS_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if unix_user.is_some() {
        list.set(index, super::platform_os::unix::USER_SPECIFIER)?;
        index += 1;
    }
    #[cfg(feature = "vael-uuid")]
    {
        list.set(index, vaeljs_builtins::uuid::SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::uuid::V4_SPECIFIER)?;
        index += 1;
        list.set(index, vaeljs_builtins::uuid::V7_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if win32_accounts.is_some() {
        list.set(index, super::win32::ACCOUNTS_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if win32_cred.is_some() {
        list.set(index, super::win32::CRED_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if win32_env.is_some() {
        list.set(index, super::win32::ENV_SPECIFIER)?;
        index += 1;
    }
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    if win32_pe.is_some() {
        list.set(index, super::win32::PE_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if win32_registry.is_some() {
        list.set(index, super::win32::REGISTRY_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if win32_scheduler.is_some() {
        list.set(index, super::win32::SCHEDULER_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if win32_service.is_some() {
        list.set(index, super::win32::SERVICE_SPECIFIER)?;
        index += 1;
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if win32_shortcut.is_some() {
        list.set(index, super::win32::SHORTCUT_SPECIFIER)?;
        index += 1;
    }
    let _ = index;
    let mut list_entries = Vec::with_capacity(list.len());
    for entry in list.iter::<String>() {
        list_entries.push(entry?);
    }
    freeze(ctx, list.as_object())?;
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    let db_state = crate::db::DbState::new(ctx)?;

    ctx.store_userdata(VaelState {
        #[cfg(feature = "vael-ansi")]
        ansi: ansi.map(|ansi| Persistent::save(ctx, ansi)),
        #[cfg(feature = "vael-archive")]
        archive: archive.map(|archive| Persistent::save(ctx, archive)),
        #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
        keepass: keepass.map(|keepass| Persistent::save(ctx, keepass)),
        #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
        keepass_state: RefCell::new(super::keepass::KeepassTable::new()),
        #[cfg(feature = "vael-assert")]
        assert: assert.map(|value| Persistent::save(ctx, value)),
        #[cfg(feature = "vael-chars")]
        chars: chars.map(|chars| Persistent::save(ctx, chars)),
        #[cfg(feature = "vael-concurrency")]
        concurrency: concurrency.map(|concurrency| Persistent::save(ctx, concurrency)),
        #[cfg(feature = "vael-console")]
        console: console.map(|console| Persistent::save(ctx, console)),
        #[cfg(feature = "vael-crypto")]
        crypto: crypto.map(|crypto| Persistent::save(ctx, crypto)),
        #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
        db: RefCell::new(None),
        #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
        db_migrate: RefCell::new(None),
        #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
        db_state: RefCell::new(db_state),
        #[cfg(feature = "vael-dotenv")]
        dotenv: dotenv.map(|dotenv| Persistent::save(ctx, dotenv)),
        #[cfg(feature = "vael-env")]
        env: env.map(|env| Persistent::save(ctx, env)),
        #[cfg(any(
            feature = "vael-env",
            feature = "node-compat",
            feature = "vael-ansi",
            feature = "vael-fmt"
        ))]
        env_store,
        is_worker,
        #[cfg(feature = "vael-error")]
        error: error.map(|error| Persistent::save(ctx, error)),
        #[cfg(feature = "vael-crypto")]
        cipher_proto: cipher_proto.map(|proto| Persistent::save(ctx, proto)),
        #[cfg(feature = "vael-crypto")]
        hash_proto: hash_proto.map(|proto| Persistent::save(ctx, proto)),
        #[cfg(feature = "vael-crypto")]
        cipher_table: RefCell::new(vaeljs_std::crypto::cipher::CipherTable::default()),
        #[cfg(feature = "vael-crypto")]
        digest_table: RefCell::new(vaeljs_std::crypto::hash::DigestTable::default()),
        #[cfg(feature = "vael-crypto")]
        crypto_async_budget: std::sync::Arc::new(crate::crypto::CryptoAsyncBudget::default()),
        #[cfg(any(
            feature = "vael-archive",
            feature = "vael-keepass",
            feature = "vael-crypto",
            feature = "vael-darwin",
            feature = "vael-darwin-plist",
            feature = "vael-exec",
            feature = "vael-fetch",
            feature = "vael-fs",
            feature = "vael-ssh",
            feature = "vael-win32",
            feature = "vael-win32-pe",
            feature = "node-compat",
            feature = "virtual-fs",
            all(
                not(target_arch = "wasm32"),
                any(
                    feature = "vael-linux",
                    feature = "vael-os",
                    feature = "vael-os-facades"
                )
            )
        ))]
        shared_array_buffer_class_id,
        #[cfg(feature = "vael-exec")]
        exec: exec.map(|exec| Persistent::save(ctx, exec)),
        #[cfg(feature = "vael-exec")]
        exec_locks,
        #[cfg(feature = "vael-exec")]
        exec_children,
        #[cfg(feature = "vael-fetch")]
        fetch: fetch.map(|fetch| Persistent::save(ctx, fetch)),
        #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
        open_downloads: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        #[cfg(feature = "vael-fmt")]
        fmt: Some(Persistent::save(ctx, fmt_objects.fmt)),
        #[cfg(feature = "vael-fmt")]
        fmt_bytes: Some(Persistent::save(ctx, fmt_objects.bytes)),
        #[cfg(feature = "vael-fmt")]
        fmt_duration: Some(Persistent::save(ctx, fmt_objects.duration)),
        #[cfg(feature = "vael-fmt")]
        fmt_inspect: Some(Persistent::save(ctx, fmt_objects.inspect)),
        #[cfg(feature = "vael-fmt")]
        fmt_printf: Some(Persistent::save(ctx, fmt_objects.printf)),
        #[cfg(feature = "vael-fmt")]
        fmt_strip_ansi_code: Some(Persistent::save(ctx, fmt_objects.strip_ansi_code)),
        #[cfg(feature = "vael-fs")]
        fs: fs.map(|fs| Persistent::save(ctx, fs)),
        #[cfg(feature = "vael-fs")]
        fs_acl: fs_acl.map(|fs_acl| Persistent::save(ctx, fs_acl)),
        #[cfg(feature = "vael-html")]
        html: Some(Persistent::save(ctx, html_init.module)),
        #[cfg(feature = "vael-html")]
        html_store: Rc::new(RefCell::new(vaeljs_std::html::HtmlStore::new())),
        #[cfg(feature = "vael-html")]
        html_doc_proto: Some(html_init.doc_proto),
        #[cfg(feature = "vael-html")]
        html_elem_proto: Some(html_init.elem_proto),
        #[cfg(feature = "vael-html")]
        html_class_list_proto: Some(html_init.class_list_proto),
        #[cfg(feature = "vael-html")]
        html_error_factory: Some(html_init.error_factory),
        #[cfg(feature = "vael-html")]
        html_array_values: Some(html_init.array_values),
        #[cfg(feature = "virtual-fs")]
        virtual_fs: virtual_fs.map(Rc::clone),
        #[cfg(feature = "virtual-fs")]
        virtual_fs_obj: virtual_fs_obj.map(|obj| Persistent::save(ctx, obj)),
        in_virtual_fs,
        #[cfg(any(
            feature = "vael-archive",
            feature = "vael-keepass",
            feature = "vael-crypto",
            feature = "vael-darwin",
            feature = "vael-darwin-plist",
            feature = "vael-exec",
            feature = "vael-fetch",
            feature = "vael-fs",
            feature = "vael-ssh",
            feature = "vael-win32",
            feature = "vael-win32-pe",
            feature = "node-compat",
            feature = "virtual-fs",
            all(
                not(target_arch = "wasm32"),
                any(
                    feature = "vael-linux",
                    feature = "vael-os",
                    feature = "vael-os-facades"
                )
            )
        ))]
        typed_array_byte_length: Some(typed_array_byte_length),
        #[cfg(feature = "vael-os")]
        os: os.map(|os| Persistent::save(ctx, os)),
        #[cfg(feature = "vael-os")]
        os_dirs: os_dirs.map(|os_dirs| Persistent::save(ctx, os_dirs)),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_release: os_release.map(|os_release| Persistent::save(ctx, os_release)),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_user: os_user.map(|os_user| Persistent::save(ctx, os_user)),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_signals: os_signals.map(|os_signals| Persistent::save(ctx, os_signals)),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_sysinfo: os_sysinfo.map(|os_sysinfo| Persistent::save(ctx, os_sysinfo)),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_proc: os_proc.map(|os_proc| Persistent::save(ctx, os_proc)),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_signal_listeners: RefCell::new(Vec::new()),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_signal_next_id: std::sync::atomic::AtomicU64::new(1),
        #[cfg(feature = "vael-path")]
        path: path.map(|path| Persistent::save(ctx, path)),
        #[cfg(feature = "vael-resilience")]
        resilience: resilience_objects
            .as_ref()
            .map(|objs| Persistent::save(ctx, objs.resilience.clone())),
        #[cfg(feature = "vael-resilience")]
        resilience_http: resilience_objects.map(|objs| Persistent::save(ctx, objs.http)),
        #[cfg(feature = "vael-results")]
        results: results.map(|results| Persistent::save(ctx, results)),
        #[cfg(feature = "vael-slices")]
        slices: slices.map(|slices| Persistent::save(ctx, slices)),
        #[cfg(feature = "vael-ssh")]
        ssh: ssh.map(|ssh| Persistent::save(ctx, ssh)),
        #[cfg(feature = "vael-ssh")]
        ssh_conn_proto: ssh_conn_proto.map(|proto| Persistent::save(ctx, proto)),
        #[cfg(feature = "vael-ssh")]
        ssh_gc,
        #[cfg(feature = "vael-ssh")]
        ssh_state: RefCell::new(crate::ssh::LiteSshState::new()),
        #[cfg(feature = "vael-strings")]
        strings: strings.map(|strings| Persistent::save(ctx, strings)),
        #[cfg(feature = "vael-strings")]
        slice: Some(slice),
        #[cfg(feature = "vael-template")]
        template: template.map(|template| Persistent::save(ctx, template)),
        #[cfg(feature = "vael-template")]
        template_proto: template_proto.map(|proto| Persistent::save(ctx, proto)),
        #[cfg(feature = "vael-template")]
        template_set_proto: template_set_proto.map(|proto| Persistent::save(ctx, proto)),
        #[cfg(feature = "vael-template")]
        object_class_id,
        #[cfg(feature = "vael-template")]
        type_error_ctor: Some(type_error_ctor),
        #[cfg(feature = "vael-template")]
        range_error_ctor: Some(range_error_ctor),
        #[cfg(feature = "vael-test")]
        test: Some(Persistent::save(ctx, test_module)),
        #[cfg(feature = "vael-test")]
        test_ensure_handler: Some(Persistent::save(ctx, test_ensure_handler)),
        #[cfg(feature = "vael-test")]
        rejection_handler: RefCell::new(None),
        #[cfg(feature = "vael-uuid")]
        uuid: Some(Persistent::save(ctx, uuid_objects.uuid)),
        #[cfg(feature = "vael-uuid")]
        uuid_v4: Some(Persistent::save(ctx, uuid_objects.v4)),
        #[cfg(feature = "vael-uuid")]
        uuid_v7: Some(Persistent::save(ctx, uuid_objects.v7)),
        #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
        plist_date_ctor: Some(plist_date_ctor),
        #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
        plist_date_get_time: Some(plist_date_get_time),
        #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
        darwin_plist: darwin_plist.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
        darwin_keychain: darwin_keychain.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
        darwin_launchd: darwin_launchd.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
        freebsd_jails: freebsd_jails.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
        freebsd_rc: freebsd_rc.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        linux_keyring: linux_keyring.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        linux_libsecret: linux_libsecret.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        linux_mounts: linux_mounts.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        linux_systemd: linux_systemd.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
        os_keyring: os_keyring.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
        os_service: os_service.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        unix_rlimit: unix_rlimit.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        unix_signals: unix_signals.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        unix_user: unix_user.map(|o| Persistent::save(ctx, o)),
        #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
        win32_pe: win32_pe.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_cred: win32_cred.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_registry: win32_registry.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_env: win32_env.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_accounts: win32_accounts.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_shortcut: win32_shortcut.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_service: win32_service.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_scheduler: win32_scheduler.map(|o| Persistent::save(ctx, o)),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_reg_keys: RefCell::new(crate::win32::RegKeyTable::new(ctx, in_virtual_fs)?),
        reactor: Rc::clone(reactor),
        host_modules: RefCell::new(BTreeMap::new()),
        blocked_builtins: RefCell::new(HashSet::new()),
        list_entries: RefCell::new(list_entries),
        list: RefCell::new(Persistent::save(ctx, list)),
    })
    .map_err(|_| rquickjs::Error::Unknown)?;

    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        let (db_obj, db_migrate_obj) = crate::db::install_modules(ctx)?;
        freeze(ctx, &db_obj)?;
        freeze(ctx, &db_migrate_obj)?;
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        *state.db.borrow_mut() = Some(Persistent::save(ctx, db_obj));
        *state.db_migrate.borrow_mut() = Some(Persistent::save(ctx, db_migrate_obj));
    }

    let vael = Object::new(ctx.clone())?;
    vael.prop("engine", "vael-lite")?;
    vael.prop("getBuiltInModule", Function::new(ctx.clone(), get_builtin)?)?;
    vael.prop(
        "getBuiltInModulesList",
        Function::new(ctx.clone(), get_builtin_list)?,
    )?;
    freeze(ctx, &vael)?;
    ctx.globals().prop("Vael", vael)?;
    Ok(())
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt"
))]
#[derive(Default)]
pub(super) struct SharedEnvStore {
    #[cfg(feature = "vael-env")]
    pub(super) memory: vaeljs_std::env::MemoryEnvStore,
    #[cfg(feature = "vael-env")]
    extra: std::collections::HashMap<String, String>,
    #[cfg(not(feature = "vael-env"))]
    vars: std::collections::HashMap<String, String>,
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt"
))]
impl SharedEnvStore {
    pub(super) fn from_snapshot(snapshot: &std::collections::HashMap<String, String>) -> Self {
        let mut store = Self::default();
        for (k, v) in snapshot {
            store.insert_raw(k, v);
        }
        store
    }

    pub(super) fn insert_raw(&mut self, key: &str, value: &str) {
        #[cfg(feature = "vael-env")]
        {
            if self.memory.set(key, value).is_ok() {
                self.extra.remove(key);
            } else {
                let _ = self.memory.remove(key);
                self.extra.insert(key.to_owned(), value.to_owned());
            }
        }
        #[cfg(not(feature = "vael-env"))]
        {
            self.vars.insert(key.to_owned(), value.to_owned());
        }
    }

    #[cfg_attr(
        not(any(feature = "vael-env", feature = "vael-ansi", feature = "vael-fmt")),
        allow(dead_code)
    )]
    pub(super) fn get_vael(&self, key: &str) -> Option<String> {
        if key.is_empty() || key.contains('=') || key.contains('\0') {
            return None;
        }
        #[cfg(feature = "vael-env")]
        {
            self.memory
                .get(key)
                .or_else(|| self.extra.get(key).cloned())
        }
        #[cfg(not(feature = "vael-env"))]
        {
            self.vars.get(key).cloned()
        }
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn has_vael(&self, key: &str) -> bool {
        self.get_vael(key).is_some()
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn set_vael(
        &mut self,
        key: &str,
        value: &str,
    ) -> std::result::Result<(), vaeljs_std::env::StdEnvError> {
        self.memory.set(key, value)?;
        self.extra.remove(key);
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn remove_vael(
        &mut self,
        key: &str,
    ) -> std::result::Result<(), vaeljs_std::env::StdEnvError> {
        self.memory.remove(key)?;
        self.extra.remove(key);
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn to_object_vael(&self) -> Vec<(String, String)> {
        let mut out = self.memory.to_object();
        for (k, v) in &self.extra {
            if !k.is_empty() && !k.contains('=') && !k.contains('\0') && !v.is_empty() {
                out.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        out.into_iter().collect()
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn merge_vael(
        &mut self,
        entries: &[(String, Option<String>)],
    ) -> std::result::Result<(), vaeljs_std::env::StdEnvError> {
        for (key, val) in entries {
            match val {
                Some(v) => self.set_vael(key, v)?,
                None => self.remove_vael(key)?,
            }
        }
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn union_vael(
        &mut self,
        entries: &[(String, Option<String>)],
    ) -> std::result::Result<(), vaeljs_std::env::StdEnvError> {
        for (key, val) in entries {
            if let Some(v) = val {
                vaeljs_std::env::validate_key(key)?;
                vaeljs_std::env::validate_value(v)?;
                if !self.memory.has(key) && !self.extra.contains_key(key) {
                    self.set_vael(key, v)?;
                }
            } else {
                vaeljs_std::env::validate_key(key)?;
            }
        }
        Ok(())
    }

    #[cfg(all(feature = "vael-env", not(target_arch = "wasm32")))]
    pub(super) fn command_base_env(&self) -> BTreeMap<String, String> {
        self.memory
            .entries()
            .iter()
            .chain(self.extra.iter())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    #[cfg(feature = "node-compat")]
    pub(super) fn process_get(&self, key: &str) -> Option<String> {
        #[cfg(feature = "vael-env")]
        {
            self.memory
                .get(key)
                .or_else(|| self.extra.get(key).cloned())
        }
        #[cfg(not(feature = "vael-env"))]
        {
            self.vars.get(key).cloned()
        }
    }

    #[cfg(feature = "node-compat")]
    pub(super) fn process_set(&mut self, key: &str, value: &str) {
        self.insert_raw(key, value);
    }

    #[cfg(feature = "node-compat")]
    pub(super) fn process_delete(&mut self, key: &str) {
        #[cfg(feature = "vael-env")]
        {
            let _ = self.memory.remove(key);
            self.extra.remove(key);
        }
        #[cfg(not(feature = "vael-env"))]
        {
            self.vars.remove(key);
        }
    }

    #[cfg(feature = "node-compat")]
    pub(super) fn process_entries(&self) -> Vec<(String, String)> {
        let mut entries: Vec<(String, String)> = {
            #[cfg(feature = "vael-env")]
            {
                self.memory
                    .entries()
                    .iter()
                    .chain(self.extra.iter())
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            }
            #[cfg(not(feature = "vael-env"))]
            {
                self.vars
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            }
        };
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        entries
    }
}

#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
fn host_get_env<'js>(ctx: Ctx<'js>, name: Opt<Value<'js>>) -> Result<Value<'js>> {
    if ctx.userdata::<VaelState>().is_some_and(|s| s.in_virtual_fs) {
        return Ok(Value::new_undefined(ctx));
    }
    let Some(value) = name.0 else {
        return Ok(Value::new_undefined(ctx));
    };
    if !value.is_string() {
        return Ok(Value::new_undefined(ctx));
    }
    let Ok(name) = JsString::from_value(value).and_then(|s| s.to_string()) else {
        return Ok(Value::new_undefined(ctx));
    };
    if name.is_empty() || name.contains('=') || name.contains('\0') {
        return Ok(Value::new_undefined(ctx));
    }
    let worker_val = ctx
        .userdata::<VaelState>()
        .filter(|s| s.is_worker)
        .map(|s| s.env_store.borrow().get_vael(&name));
    if let Some(found) = worker_val {
        return match found {
            Some(val) => Ok(JsString::from_str(ctx, &val)?.into_value()),
            None => Ok(Value::new_undefined(ctx)),
        };
    }
    match std::env::var(&name) {
        Ok(val) => Ok(JsString::from_str(ctx, &val)?.into_value()),
        Err(_) => Ok(Value::new_undefined(ctx)),
    }
}

#[cfg(feature = "vael-ansi")]
fn build_ansi<'js>(
    ctx: &Ctx<'js>,
    stdout: Option<&crate::runtime::StdoutSink>,
    force_tty: Option<bool>,
    in_virtual_fs: bool,
) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::ansi::INSTALLER_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    host.set("getEnv", Function::new(ctx.clone(), host_get_env)?)?;
    let tty_sink = stdout.cloned();
    host.set(
        "isStdoutTty",
        Function::new(ctx.clone(), move || -> bool {
            crate::runtime::is_stdout_tty(tty_sink.as_ref(), force_tty, in_virtual_fs)
        })?,
    )?;
    factory.call((host,))
}

#[cfg(feature = "vael-fmt")]
struct FmtObjects<'js> {
    fmt: Object<'js>,
    bytes: Object<'js>,
    duration: Object<'js>,
    inspect: Object<'js>,
    printf: Object<'js>,
    strip_ansi_code: Object<'js>,
}

#[cfg(feature = "vael-fmt")]
fn build_fmt<'js>(
    ctx: &Ctx<'js>,
    stdout: Option<&crate::runtime::StdoutSink>,
) -> Result<FmtObjects<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::fmt::INSTALLER_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    let write_sink = stdout.cloned();
    host.set(
        "writeStdout",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: Opt<Value<'js>>| {
            crate::runtime::write_stdout_arg(&ctx, write_sink.as_ref(), text)
        })?,
    )?;
    host.set("getEnv", Function::new(ctx.clone(), host_get_env)?)?;
    let bundle: Object<'js> = factory.call((host,))?;
    Ok(FmtObjects {
        fmt: bundle.get(vaeljs_builtins::fmt::SPECIFIER)?,
        bytes: bundle.get(vaeljs_builtins::fmt::BYTES_SPECIFIER)?,
        duration: bundle.get(vaeljs_builtins::fmt::DURATION_SPECIFIER)?,
        inspect: bundle.get(vaeljs_builtins::fmt::INSPECT_SPECIFIER)?,
        printf: bundle.get(vaeljs_builtins::fmt::PRINTF_SPECIFIER)?,
        strip_ansi_code: bundle.get(vaeljs_builtins::fmt::STRIP_ANSI_CODE_SPECIFIER)?,
    })
}

#[cfg(feature = "vael-assert")]
fn build_assert<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::assert::FACTORY_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    host.set(
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    host.set(
        "observePromise",
        Function::new(ctx.clone(), crate::promise::observe_promise)?,
    )?;
    factory.call((host,))
}

#[cfg(feature = "vael-path")]
fn build_path<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::path::FACTORY_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    host.set("isWindows", vaeljs_builtins::path::is_windows())?;
    host.set("readCwd", Function::new(ctx.clone(), path_read_cwd)?)?;
    factory.call((host,))
}

#[cfg(feature = "vael-path")]
fn path_read_cwd<'js>(ctx: Ctx<'js>) -> Result<Value<'js>> {
    if ctx.userdata::<VaelState>().is_some_and(|s| s.in_virtual_fs) {
        return Ok(JsString::from_str(ctx, "/")?.into_value());
    }
    match vaeljs_builtins::path::current_dir() {
        Some(text) => Ok(JsString::from_str(ctx, &text)?.into_value()),
        None => Ok(Value::new_null(ctx)),
    }
}

#[cfg(feature = "vael-error")]
fn build_error<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::error::INSTALLER_SOURCE)?;
    factory.call(())
}

#[cfg(feature = "vael-results")]
fn build_results<'js>(ctx: &Ctx<'js>, error: &Object<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::results::INSTALLER_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    host.set("error", error.clone())?;
    host.set(
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    factory.call((host,))
}

#[cfg(feature = "vael-concurrency")]
fn build_concurrency<'js>(
    ctx: &Ctx<'js>,
    error: &Object<'js>,
    results: &Object<'js>,
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))] reactor: &Rc<
        RefCell<crate::reactor::HostReactor>,
    >,
) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::concurrency::INSTALLER_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    host.set("error", error.clone())?;
    host.set("results", results.clone())?;
    host.set(
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    {
        let schedule_reactor = Rc::clone(reactor);
        host.set(
            "createTimer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      delay_ms: Opt<Value<'js>>,
                      callback: Opt<Value<'js>>,
                      unref: Opt<Value<'js>>|
                      -> Result<f64> {
                    let delay_ms = delay_ms
                        .0
                        .and_then(|v| v.as_number().filter(|_| v.is_number()))
                        .ok_or_else(|| {
                            Exception::throw_type(&ctx, "timer delay must be a number")
                        })?;
                    let Some(callback) = callback.0.and_then(|v| v.into_function()) else {
                        return Err(Exception::throw_type(
                            &ctx,
                            "timer callback must be a function",
                        ));
                    };
                    let unref = unref.0.and_then(|v| v.as_bool()).unwrap_or(false);
                    schedule_reactor
                        .borrow_mut()
                        .schedule_timer(&ctx, delay_ms, callback, unref)
                },
            )?,
        )?;
        let cancel_reactor = Rc::clone(reactor);
        host.set(
            "cancelTimer",
            Function::new(ctx.clone(), move |id: Opt<Value<'js>>| -> bool {
                match id.0.and_then(|v| v.as_number().filter(|_| v.is_number())) {
                    Some(num) => cancel_reactor.borrow_mut().cancel_timer(num),
                    None => false,
                }
            })?,
        )?;
    }
    factory.call((host,))
}

#[cfg(feature = "vael-resilience")]
struct ResilienceObjects<'js> {
    resilience: Object<'js>,
    http: Object<'js>,
}

#[cfg(feature = "vael-resilience")]
fn build_resilience<'js>(
    ctx: &Ctx<'js>,
    error: &Object<'js>,
    results: &Object<'js>,
    concurrency: &Object<'js>,
) -> Result<ResilienceObjects<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::resilience::INSTALLER_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    host.set("error", error.clone())?;
    host.set("results", results.clone())?;
    host.set("concurrency", concurrency.clone())?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let origin = std::time::Instant::now();
        host.set(
            "nowMs",
            Function::new(ctx.clone(), move || -> f64 {
                origin.elapsed().as_secs_f64() * 1000.0
            })?,
        )?;
    }
    let bundle: Object<'js> = factory.call((host,))?;
    Ok(ResilienceObjects {
        resilience: bundle.get(vaeljs_builtins::resilience::SPECIFIER)?,
        http: bundle.get(vaeljs_builtins::resilience::HTTP_SPECIFIER)?,
    })
}

#[cfg(feature = "vael-slices")]
fn build_slices<'js>(ctx: &Ctx<'js>, chars: &Object<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::slices::FACTORY_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    let to_upper: Value<'js> = chars.get("toUpper")?;
    let to_lower: Value<'js> = chars.get("toLower")?;
    host.set("toUpper", to_upper)?;
    host.set("toLower", to_lower)?;
    factory.call((host,))
}

#[cfg(feature = "vael-test")]
fn build_test<'js>(
    ctx: &Ctx<'js>,
    stdout: Option<&crate::runtime::StdoutSink>,
    stderr: Option<&crate::runtime::StdoutSink>,
    rejections: &Rc<RefCell<crate::runtime::RejectionState>>,
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))] reactor: &Rc<
        RefCell<crate::reactor::HostReactor>,
    >,
) -> Result<(Object<'js>, Function<'js>)> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::test::FACTORY_SOURCE)?;
    let host = Object::new(ctx.clone())?;
    host.set(
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    host.set(
        "observePromise",
        Function::new(ctx.clone(), crate::promise::observe_promise)?,
    )?;
    let print_sink = stdout.cloned();
    let err_sink = stderr.cloned();
    host.set(
        "print",
        Function::new(ctx.clone(), move |ctx, text, is_error| {
            crate::runtime::host_print(&ctx, print_sink.as_ref(), err_sink.as_ref(), text, is_error)
        })?,
    )?;
    host.set(
        "setUnhandledRejectionHandler",
        Function::new(ctx.clone(), test_set_rejection_handler)?,
    )?;
    host.set(
        "eventLoopHasMoreWork",
        Function::new(ctx.clone(), test_is_job_pending)?,
    )?;
    let flush_rejections = Rc::clone(rejections);
    host.set(
        "flushUnhandledRejections",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> Result<()> {
            crate::runtime::flush_unhandled_rejections(&ctx, &flush_rejections)
        })?,
    )?;
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    {
        let schedule_reactor = Rc::clone(reactor);
        // 6-arg adapter matching `vaeljs-builtins/src/test.js`:
        // `(callback, delayMs, _arg, _repeat, isRefed, _extra)`.
        host.set(
            "createTimer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      callback: Opt<Value<'js>>,
                      delay_ms: Opt<Value<'js>>,
                      _arg: Opt<Value<'js>>,
                      _repeat: Opt<Value<'js>>,
                      is_refed: Opt<Value<'js>>,
                      _extra: Opt<Value<'js>>|
                      -> Result<f64> {
                    let Some(callback) = callback.0.and_then(|v| v.into_function()) else {
                        return Err(Exception::throw_type(
                            &ctx,
                            "timer callback must be a function",
                        ));
                    };
                    let delay_ms = delay_ms
                        .0
                        .and_then(|v| v.as_number().filter(|_| v.is_number()))
                        .ok_or_else(|| {
                            Exception::throw_type(&ctx, "timer delay must be a number")
                        })?;
                    let is_refed = is_refed.0.and_then(|v| v.as_bool()).unwrap_or(true);
                    schedule_reactor
                        .borrow_mut()
                        .schedule_timer(&ctx, delay_ms, callback, !is_refed)
                },
            )?,
        )?;
        let cancel_reactor = Rc::clone(reactor);
        host.set(
            "cancelTimer",
            Function::new(ctx.clone(), move |id: Opt<Value<'js>>| -> bool {
                match id.0.and_then(|v| v.as_number().filter(|_| v.is_number())) {
                    Some(num) => cancel_reactor.borrow_mut().cancel_timer(num),
                    None => false,
                }
            })?,
        )?;
    }
    let harness: Object<'js> = factory.call((host,))?;
    let module: Object<'js> = harness.get("module")?;
    let ensure_handler: Function<'js> = harness.get("ensureHandler")?;
    Ok((module, ensure_handler))
}

#[cfg(feature = "vael-test")]
fn test_set_rejection_handler<'js>(ctx: Ctx<'js>, handler: Opt<Value<'js>>) -> Result<()> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let Some(handler) = handler.0.and_then(|value| value.into_function()) else {
        return Err(Exception::throw_type(&ctx, "handler must be a function"));
    };
    *state.rejection_handler.borrow_mut() = Some(Persistent::save(&ctx, handler));
    Ok(())
}

#[cfg(feature = "vael-test")]
fn test_is_job_pending(ctx: Ctx<'_>) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if crate::runtime::is_job_pending(&ctx) {
            return true;
        }
        ctx.userdata::<VaelState>()
            .is_some_and(|state| state.reactor.borrow().has_active_refed_work())
    }
    #[cfg(target_arch = "wasm32")]
    crate::runtime::is_job_pending(&ctx)
}

/// Returns a built-in module by canonical specifier.
fn get_builtin<'js>(ctx: Ctx<'js>, name: Opt<Value<'js>>) -> Result<Value<'js>> {
    let Some(value) = name.0 else {
        return Err(Exception::throw_type(&ctx, "module name must be a string"));
    };
    if !value.is_string() {
        return Err(Exception::throw_type(&ctx, "module name must be a string"));
    }
    let name = JsString::from_value(value)?.to_string()?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    {
        let blocked = state.blocked_builtins.borrow();
        if blocked.contains(&name)
            || super::loader::resolve_vael_builtin(&name).is_some_and(|c| blocked.contains(c))
        {
            return Ok(Value::new_undefined(ctx.clone()));
        }
    }
    if let Some(host_obj) = state.host_modules.borrow().get(&name) {
        return Ok(host_obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-ansi")]
    if name == vaeljs_builtins::ansi::SPECIFIER {
        let Some(ansi) = state.ansi.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(ansi.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-archive")]
    if name == super::archive::SPECIFIER {
        let Some(archive) = state.archive.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(archive.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    if name == super::keepass::SPECIFIER {
        let Some(keepass) = state.keepass.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(keepass.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-assert")]
    if name == vaeljs_builtins::assert::SPECIFIER {
        let Some(assert) = state.assert.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return assert.clone().restore(&ctx);
    }
    #[cfg(feature = "vael-chars")]
    if name == vaeljs_builtins::chars::SPECIFIER {
        let Some(chars) = state.chars.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(chars.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-concurrency")]
    if name == vaeljs_builtins::concurrency::SPECIFIER {
        let Some(concurrency) = state.concurrency.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(concurrency.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-console")]
    if name == vaeljs_builtins::console::SPECIFIER {
        let Some(console) = state.console.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(console.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-crypto")]
    if name == super::crypto::SPECIFIER {
        let Some(crypto) = state.crypto.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(crypto.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::db::SPECIFIER {
        let db_guard = state.db.borrow();
        let Some(db) = db_guard.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(db.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::db::MIGRATE_SPECIFIER {
        let migrate_guard = state.db_migrate.borrow();
        let Some(migrate) = migrate_guard.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(migrate.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-dotenv")]
    if name == super::dotenv::SPECIFIER {
        let Some(dotenv) = state.dotenv.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(dotenv.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-env")]
    if name == super::env::SPECIFIER {
        let Some(env) = state.env.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(env.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-error")]
    if name == vaeljs_builtins::error::SPECIFIER {
        let Some(error) = state.error.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(error.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-exec")]
    if name == super::exec::SPECIFIER {
        let Some(exec) = state.exec.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(exec.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-fetch")]
    if name == super::fetch::SPECIFIER {
        let Some(fetch) = state.fetch.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(fetch.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-fmt")]
    if let Some(fmt_obj) = match name.as_str() {
        vaeljs_builtins::fmt::SPECIFIER => state.fmt.as_ref(),
        vaeljs_builtins::fmt::BYTES_SPECIFIER => state.fmt_bytes.as_ref(),
        vaeljs_builtins::fmt::DURATION_SPECIFIER => state.fmt_duration.as_ref(),
        vaeljs_builtins::fmt::INSPECT_SPECIFIER => state.fmt_inspect.as_ref(),
        vaeljs_builtins::fmt::PRINTF_SPECIFIER => state.fmt_printf.as_ref(),
        vaeljs_builtins::fmt::STRIP_ANSI_CODE_SPECIFIER => state.fmt_strip_ansi_code.as_ref(),
        _ => None,
    } {
        return Ok(fmt_obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "virtual-fs")]
    if name == super::virtual_fs::SPECIFIER
        && let Some(vfs_obj) = state.virtual_fs_obj.as_ref()
    {
        return Ok(vfs_obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-fs")]
    if name == vaeljs_std::fs::SPECIFIER {
        let Some(fs) = state.fs.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(fs.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-fs")]
    if name == super::fs_acl::SPECIFIER {
        let Some(fs_acl) = state.fs_acl.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(fs_acl.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-html")]
    if name == super::html::SPECIFIER {
        let Some(html) = state.html.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(html.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-os")]
    if name == super::os::SPECIFIER {
        let Some(os) = state.os.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(os.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-os")]
    if name == super::os::DIRS_SPECIFIER {
        let Some(os_dirs) = state.os_dirs.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(os_dirs.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::RELEASE_SPECIFIER {
        let Some(os_release) = state.os_release.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(os_release.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::USER_SPECIFIER {
        let Some(os_user) = state.os_user.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(os_user.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::SIGNALS_SPECIFIER {
        let Some(os_signals) = state.os_signals.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(os_signals.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::SYSINFO_SPECIFIER {
        let Some(os_sysinfo) = state.os_sysinfo.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(os_sysinfo.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::PROC_SPECIFIER {
        let Some(os_proc) = state.os_proc.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(os_proc.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-path")]
    if name == vaeljs_builtins::path::SPECIFIER {
        let Some(path) = state.path.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(path.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-resilience")]
    if name == vaeljs_builtins::resilience::SPECIFIER {
        let Some(resilience) = state.resilience.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(resilience.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-resilience")]
    if name == vaeljs_builtins::resilience::HTTP_SPECIFIER {
        let Some(resilience_http) = state.resilience_http.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(resilience_http.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-results")]
    if name == vaeljs_builtins::results::SPECIFIER {
        let Some(results) = state.results.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(results.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-slices")]
    if name == vaeljs_builtins::slices::SPECIFIER {
        let Some(slices) = state.slices.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(slices.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-ssh")]
    if name == vaeljs_std::ssh::SPECIFIER {
        let Some(ssh) = state.ssh.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(ssh.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-strings")]
    if name == vaeljs_builtins::strings::SPECIFIER {
        let Some(strings) = state.strings.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(strings.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-template")]
    if name == super::template::SPECIFIER {
        let Some(template) = state.template.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(template.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-test")]
    if name == vaeljs_builtins::test::SPECIFIER {
        if let Some(ensure) = state.test_ensure_handler.as_ref() {
            let ensure = ensure.clone().restore(&ctx)?;
            drop(state);
            let _: Value<'js> = ensure.call(())?;
            let state = ctx
                .userdata::<VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            let Some(test) = state.test.as_ref() else {
                return Ok(Value::new_undefined(ctx.clone()));
            };
            return Ok(test.clone().restore(&ctx)?.into_value());
        }
        let Some(test) = state.test.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(test.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-uuid")]
    if name == vaeljs_builtins::uuid::SPECIFIER {
        let Some(uuid) = state.uuid.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(uuid.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-uuid")]
    if name == vaeljs_builtins::uuid::V4_SPECIFIER {
        let Some(uuid_v4) = state.uuid_v4.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(uuid_v4.clone().restore(&ctx)?.into_value());
    }
    #[cfg(feature = "vael-uuid")]
    if name == vaeljs_builtins::uuid::V7_SPECIFIER {
        let Some(uuid_v7) = state.uuid_v7.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(uuid_v7.clone().restore(&ctx)?.into_value());
    }
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    if name == super::platform_os::darwin_plist::PLIST_SPECIFIER {
        let Some(obj) = state.darwin_plist.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if name == super::platform_os::darwin::KEYCHAIN_SPECIFIER {
        let Some(obj) = state.darwin_keychain.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if name == super::platform_os::darwin::LAUNCHD_SPECIFIER {
        let Some(obj) = state.darwin_launchd.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if name == super::platform_os::freebsd::JAILS_SPECIFIER {
        let Some(obj) = state.freebsd_jails.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if name == super::platform_os::freebsd::RC_SPECIFIER {
        let Some(obj) = state.freebsd_rc.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == super::platform_os::linux::KEYRING_SPECIFIER {
        let Some(obj) = state.linux_keyring.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == super::platform_os::linux::LIBSECRET_SPECIFIER {
        let Some(obj) = state.linux_libsecret.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == super::platform_os::linux::MOUNTS_SPECIFIER {
        let Some(obj) = state.linux_mounts.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == super::platform_os::linux::SYSTEMD_SPECIFIER {
        let Some(obj) = state.linux_systemd.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    if name == super::platform_os::os_facades::KEYRING_SPECIFIER {
        let Some(obj) = state.os_keyring.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    if name == super::platform_os::os_facades::SERVICE_SPECIFIER {
        let Some(obj) = state.os_service.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == super::platform_os::unix::RLIMIT_SPECIFIER {
        let Some(obj) = state.unix_rlimit.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == super::platform_os::unix::SIGNALS_SPECIFIER {
        let Some(obj) = state.unix_signals.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == super::platform_os::unix::USER_SPECIFIER {
        let Some(obj) = state.unix_user.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    if name == super::win32::PE_SPECIFIER {
        let Some(obj) = state.win32_pe.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::CRED_SPECIFIER {
        let Some(obj) = state.win32_cred.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::REGISTRY_SPECIFIER {
        let Some(obj) = state.win32_registry.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::ENV_SPECIFIER {
        let Some(obj) = state.win32_env.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::ACCOUNTS_SPECIFIER {
        let Some(obj) = state.win32_accounts.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::SHORTCUT_SPECIFIER {
        let Some(obj) = state.win32_shortcut.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::SERVICE_SPECIFIER {
        let Some(obj) = state.win32_service.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::SCHEDULER_SPECIFIER {
        let Some(obj) = state.win32_scheduler.as_ref() else {
            return Ok(Value::new_undefined(ctx.clone()));
        };
        return Ok(obj.clone().restore(&ctx)?.into_value());
    }
    Ok(Value::new_undefined(ctx.clone()))
}

/// Returns the list of built-in `vael:*` specifiers active for a runtime
/// configured with `in_virtual_fs`.
#[allow(clippy::vec_init_then_push)]
pub(super) fn active_specifiers(in_virtual_fs: bool) -> Vec<&'static str> {
    let _ = in_virtual_fs;
    #[allow(unused_mut)]
    let mut specs = Vec::new();
    #[cfg(feature = "vael-ansi")]
    specs.push(vaeljs_builtins::ansi::SPECIFIER);
    #[cfg(feature = "vael-archive")]
    if !in_virtual_fs {
        specs.push(super::archive::SPECIFIER);
    }
    #[cfg(feature = "vael-assert")]
    specs.push(vaeljs_builtins::assert::SPECIFIER);
    #[cfg(feature = "vael-chars")]
    specs.push(vaeljs_builtins::chars::SPECIFIER);
    #[cfg(feature = "vael-concurrency")]
    specs.push(vaeljs_builtins::concurrency::SPECIFIER);
    #[cfg(feature = "vael-console")]
    specs.push(vaeljs_builtins::console::SPECIFIER);
    #[cfg(feature = "vael-crypto")]
    specs.push(super::crypto::SPECIFIER);
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(super::platform_os::darwin::KEYCHAIN_SPECIFIER);
        specs.push(super::platform_os::darwin::LAUNCHD_SPECIFIER);
    }
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    specs.push(super::platform_os::darwin_plist::PLIST_SPECIFIER);
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(vaeljs_builtins::db::SPECIFIER);
        specs.push(vaeljs_builtins::db::MIGRATE_SPECIFIER);
    }
    #[cfg(feature = "vael-dotenv")]
    specs.push(super::dotenv::SPECIFIER);
    #[cfg(feature = "vael-env")]
    specs.push(super::env::SPECIFIER);
    #[cfg(feature = "vael-error")]
    specs.push(vaeljs_builtins::error::SPECIFIER);
    #[cfg(feature = "vael-exec")]
    if !in_virtual_fs {
        specs.push(super::exec::SPECIFIER);
    }
    #[cfg(feature = "vael-fetch")]
    if !in_virtual_fs {
        specs.push(super::fetch::SPECIFIER);
    }
    #[cfg(feature = "vael-fmt")]
    {
        specs.push(vaeljs_builtins::fmt::SPECIFIER);
        specs.push(vaeljs_builtins::fmt::BYTES_SPECIFIER);
        specs.push(vaeljs_builtins::fmt::DURATION_SPECIFIER);
        specs.push(vaeljs_builtins::fmt::INSPECT_SPECIFIER);
        specs.push(vaeljs_builtins::fmt::PRINTF_SPECIFIER);
        specs.push(vaeljs_builtins::fmt::STRIP_ANSI_CODE_SPECIFIER);
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(super::platform_os::freebsd::JAILS_SPECIFIER);
        specs.push(super::platform_os::freebsd::RC_SPECIFIER);
    }
    #[cfg(all(feature = "vael-fs", not(feature = "virtual-fs")))]
    {
        let _ = in_virtual_fs;
        specs.push(vaeljs_std::fs::SPECIFIER);
    }
    #[cfg(all(feature = "vael-fs", feature = "virtual-fs"))]
    {
        specs.push(vaeljs_std::fs::SPECIFIER);
    }
    #[cfg(all(feature = "virtual-fs", not(feature = "vael-fs")))]
    if in_virtual_fs {
        specs.push(super::virtual_fs::SPECIFIER);
    }
    #[cfg(feature = "vael-fs")]
    if !in_virtual_fs {
        specs.push(super::fs_acl::SPECIFIER);
    }
    #[cfg(feature = "vael-html")]
    specs.push(super::html::SPECIFIER);
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    specs.push(super::keepass::SPECIFIER);
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(super::platform_os::linux::KEYRING_SPECIFIER);
        specs.push(super::platform_os::linux::LIBSECRET_SPECIFIER);
        specs.push(super::platform_os::linux::MOUNTS_SPECIFIER);
        specs.push(super::platform_os::linux::SYSTEMD_SPECIFIER);
    }
    #[cfg(feature = "vael-os")]
    {
        specs.push(super::os::SPECIFIER);
        specs.push(super::os::DIRS_SPECIFIER);
        #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
        if !in_virtual_fs {
            specs.push(super::platform_os::os_facades::KEYRING_SPECIFIER);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !in_virtual_fs {
            specs.push(super::os::PROC_SPECIFIER);
            specs.push(super::os::RELEASE_SPECIFIER);
            #[cfg(feature = "vael-os-facades")]
            specs.push(super::platform_os::os_facades::SERVICE_SPECIFIER);
            specs.push(super::os::SIGNALS_SPECIFIER);
            specs.push(super::os::SYSINFO_SPECIFIER);
            specs.push(super::os::USER_SPECIFIER);
        }
    }
    #[cfg(all(
        feature = "vael-os-facades",
        not(feature = "vael-os"),
        not(target_arch = "wasm32")
    ))]
    if !in_virtual_fs {
        specs.push(super::platform_os::os_facades::KEYRING_SPECIFIER);
        specs.push(super::platform_os::os_facades::SERVICE_SPECIFIER);
    }
    #[cfg(feature = "vael-path")]
    specs.push(vaeljs_builtins::path::SPECIFIER);
    #[cfg(feature = "vael-resilience")]
    {
        specs.push(vaeljs_builtins::resilience::SPECIFIER);
        specs.push(vaeljs_builtins::resilience::HTTP_SPECIFIER);
    }
    #[cfg(feature = "vael-results")]
    specs.push(vaeljs_builtins::results::SPECIFIER);
    #[cfg(feature = "vael-slices")]
    specs.push(vaeljs_builtins::slices::SPECIFIER);
    #[cfg(feature = "vael-ssh")]
    if !in_virtual_fs {
        specs.push(vaeljs_std::ssh::SPECIFIER);
    }
    #[cfg(feature = "vael-strings")]
    specs.push(vaeljs_builtins::strings::SPECIFIER);
    #[cfg(feature = "vael-template")]
    specs.push(super::template::SPECIFIER);
    #[cfg(feature = "vael-test")]
    specs.push(vaeljs_builtins::test::SPECIFIER);
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(super::platform_os::unix::RLIMIT_SPECIFIER);
        specs.push(super::platform_os::unix::SIGNALS_SPECIFIER);
        specs.push(super::platform_os::unix::USER_SPECIFIER);
    }
    #[cfg(feature = "vael-uuid")]
    {
        specs.push(vaeljs_builtins::uuid::SPECIFIER);
        specs.push(vaeljs_builtins::uuid::V4_SPECIFIER);
        specs.push(vaeljs_builtins::uuid::V7_SPECIFIER);
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(super::win32::ACCOUNTS_SPECIFIER);
        specs.push(super::win32::CRED_SPECIFIER);
        specs.push(super::win32::ENV_SPECIFIER);
    }
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    specs.push(super::win32::PE_SPECIFIER);
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(super::win32::REGISTRY_SPECIFIER);
        specs.push(super::win32::SCHEDULER_SPECIFIER);
        specs.push(super::win32::SERVICE_SPECIFIER);
        specs.push(super::win32::SHORTCUT_SPECIFIER);
    }
    #[cfg(not(any(
        feature = "vael-archive",
        feature = "vael-keepass",
        feature = "vael-db",
        feature = "vael-exec",
        feature = "vael-fetch",
        feature = "vael-fs",
        feature = "vael-ssh",
        feature = "vael-win32",
        feature = "virtual-fs",
        all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-darwin",
                feature = "vael-freebsd",
                feature = "vael-linux",
                feature = "vael-os",
                feature = "vael-os-facades",
                feature = "vael-unix"
            )
        )
    )))]
    let _ = in_virtual_fs;
    specs
}

/// Registers (or overrides) a `vael:*` embedder [`HostModule`] namespace in
/// `Vael.getBuiltInModule` and `Vael.getBuiltInModulesList`.
pub(super) fn register_host_module<'js>(
    ctx: &Ctx<'js>,
    specifier: &str,
    namespace: &Object<'js>,
) -> Result<()> {
    let snapshot = Object::new(ctx.clone())?;
    for entry in namespace.props::<String, Value<'js>>() {
        let (key, val) = entry?;
        snapshot.set(key, val)?;
    }
    freeze(ctx, &snapshot)?;

    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .host_modules
        .borrow_mut()
        .insert(specifier.to_owned(), Persistent::save(ctx, snapshot));

    let mut added = false;
    {
        let mut entries = state.list_entries.borrow_mut();
        if !entries.iter().any(|existing| existing == specifier) {
            entries.push(specifier.to_owned());
            entries.sort();
            added = true;
        }
    }
    if added {
        let entries = state.list_entries.borrow();
        let next_list = Array::new(ctx.clone())?;
        for (idx, item) in entries.iter().enumerate() {
            next_list.set(idx, item.as_str())?;
        }
        freeze(ctx, next_list.as_object())?;
        *state.list.borrow_mut() = Persistent::save(ctx, next_list);
    }
    Ok(())
}

/// Disables built-in specifiers explicitly excluded from this runtime (for
/// example parent `HostModule` built-in overrides blocked in child workers).
#[cfg_attr(
    not(all(feature = "node-compat", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
pub(super) fn disable_builtins<'js>(ctx: &Ctx<'js>, blocked: &[String]) -> Result<()> {
    if blocked.is_empty() {
        return Ok(());
    }
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut blocked_set = state.blocked_builtins.borrow_mut();
    let mut changed = false;
    let mut entries = state.list_entries.borrow_mut();
    for spec in blocked {
        blocked_set.insert(spec.clone());
        let before = entries.len();
        entries.retain(|existing| existing != spec);
        if entries.len() != before {
            changed = true;
        }
    }
    drop(blocked_set);
    if changed {
        let next_list = Array::new(ctx.clone())?;
        for (idx, item) in entries.iter().enumerate() {
            next_list.set(idx, item.as_str())?;
        }
        freeze(ctx, next_list.as_object())?;
        *state.list.borrow_mut() = Persistent::save(ctx, next_list);
    }
    Ok(())
}

/// Returns the frozen canonical module list.
fn get_builtin_list<'js>(ctx: Ctx<'js>) -> Result<Value<'js>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    Ok(state.list.borrow().clone().restore(&ctx)?.into_value())
}

/// Freezes an object with the realm's `Object.freeze` intrinsic.
///
/// This is a native call to a language intrinsic, not an ECMAScript module
/// implementation. The intrinsic is looked up at installation time; replacing
/// `Object.freeze` later cannot change the result.
pub(super) fn freeze<'js>(ctx: &Ctx<'js>, object: &Object<'js>) -> Result<()> {
    let object_constructor: Object<'js> = ctx.globals().get("Object")?;
    let freeze: Function<'js> = object_constructor.get("freeze")?;
    let _: Value<'js> = freeze.call((object.clone(),))?;
    Ok(())
}
