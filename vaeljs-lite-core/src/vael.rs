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
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    stdio: Persistent<Object<'static>>,
    /// Bootstrap-captured `Object.freeze` intrinsic.
    pub(super) object_freeze: Persistent<Function<'static>>,
    /// Bootstrap-captured `JSON.parse` intrinsic.
    pub(super) json_parse: Persistent<Function<'static>>,
    /// Bootstrap-captured `JSON.stringify` intrinsic.
    pub(super) json_stringify: Persistent<Function<'static>>,
    /// Bootstrap-captured frozen null-prototype intrinsics bag.
    pub(super) boot_intrinsics: Persistent<Object<'static>>,
    /// Private expand-limit brand shared only with `vael:os/env` and `vael:dotenv`.
    expand_limit_brand: Persistent<Object<'static>>,
    /// Bootstrap-captured `TypedArray.prototype.buffer` getter. Call-time stdio
    /// checks use this intrinsic instead of walking a mutable prototype chain.
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    pub(super) typed_array_buffer_get: Option<Persistent<Function<'static>>>,
    /// Bootstrap-captured `RegExp.prototype` getters. Held in userdata so user
    /// code cannot replace them and they are dropped before the runtime.
    regexp_inspect: Option<Rc<RegExpInspect>>,
    /// Bootstrap-captured `Symbol.dispose` (or `Symbol.for("Symbol.dispose")`).
    #[cfg(any(
        feature = "vael-html",
        feature = "vael-ssh",
        feature = "vael-crypto",
        all(not(target_arch = "wasm32"), feature = "vael-os")
    ))]
    pub(super) symbol_dispose: Option<Persistent<Value<'static>>>,
    /// Bootstrap-captured `Symbol.asyncDispose`.
    #[cfg(feature = "vael-ssh")]
    pub(super) symbol_async_dispose: Option<Persistent<Value<'static>>>,
    /// Bootstrap-captured `Symbol.iterator`.
    #[cfg(feature = "vael-html")]
    pub(super) symbol_iterator: Option<Persistent<Value<'static>>>,
    /// Bootstrap-captured `FinalizationRegistry` handles for `vael:ssh`.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_fr_ctor: Option<Persistent<Function<'static>>>,
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_fr_register: Option<Persistent<Function<'static>>>,
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_fr_unregister: Option<Persistent<Function<'static>>>,
    /// Optional stdout sink for lazy `vael:ansi`, `vael:fmt`, and `vael:test`.
    #[cfg(any(
        feature = "vael-ansi",
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-test",
        feature = "vael-trace"
    ))]
    pub(super) stdout: Option<crate::runtime::StdoutSink>,
    /// Optional stderr sink for lazy `vael:test`, `vael:fmt`, and the telemetry console providers.
    #[cfg(any(
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-test",
        feature = "vael-trace"
    ))]
    pub(super) stderr: Option<crate::runtime::StdoutSink>,
    /// Optional TTY override for lazy `vael:ansi` and `vael:fmt`.
    #[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
    pub(super) force_tty: Option<bool>,
    /// Shared rejection queue for lazy `vael:test`.
    #[cfg(feature = "vael-test")]
    pub(super) rejections: Rc<RefCell<crate::runtime::RejectionState>>,
    /// The frozen public `vael:ansi` object, when selected.
    #[cfg(feature = "vael-ansi")]
    pub(super) ansi: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:archive` object, when selected.
    #[cfg(feature = "vael-archive")]
    pub(super) archive: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:s3` object, when selected.
    #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
    pub(super) s3: RefCell<Option<Persistent<Object<'static>>>>,
    /// In-flight `vael:s3` cancellation tokens by facade cancel id.
    #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
    pub(super) s3_cancels: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<String, vaeljs_std::fetch::FetchCancelToken>>,
    >,
    /// Live `vael:s3` download stream handles by id.
    #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
    pub(super) s3_streams:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u64, super::s3::StreamEntry>>>,
    /// Next `vael:s3` stream handle id.
    #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
    pub(super) s3_next_handle: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The frozen public `vael:keepass` object, when selected.
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    pub(super) keepass: RefCell<Option<Persistent<Object<'static>>>>,
    /// Per-context KeePass handle table.
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    pub(super) keepass_state: RefCell<super::keepass::KeepassTable>,
    /// The frozen public `vael:assert` callable function, when selected.
    #[cfg(feature = "vael-assert")]
    pub(super) assert: RefCell<Option<Persistent<Value<'static>>>>,
    /// The frozen public `vael:chars` object, when the feature is selected.
    #[cfg(feature = "vael-chars")]
    pub(super) chars: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:concurrency` object, when selected.
    #[cfg(feature = "vael-concurrency")]
    pub(super) concurrency: RefCell<Option<Persistent<Object<'static>>>>,
    /// Host-configured telemetry provider lock from `RuntimeOptions`.
    #[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
    pub(super) telemetry_locked: bool,
    /// Optional host-owned telemetry event sink `(level, target, message)`.
    #[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
    pub(super) telemetry_sink: Option<crate::runtime::TelemetrySink>,
    /// The frozen public `vael:log` object, when selected.
    #[cfg(feature = "vael-log")]
    pub(super) telemetry_log: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:log/json` object, when selected.
    #[cfg(feature = "vael-log")]
    pub(super) telemetry_log_json: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:log/file` object, when selected.
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    pub(super) telemetry_log_file: RefCell<Option<Persistent<Object<'static>>>>,
    /// Bounded native log-file handle table for `vael:log/file`.
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    pub(super) log_file_table: std::sync::Mutex<vaeljs_std::log_file::LogFileTable>,
    /// The frozen public `vael:trace` object, when selected.
    #[cfg(feature = "vael-trace")]
    pub(super) telemetry_trace: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:metrics` object, when selected.
    #[cfg(feature = "vael-metrics")]
    pub(super) telemetry_metrics: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:otel` object, when selected.
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    pub(super) telemetry_otel: RefCell<Option<Persistent<Object<'static>>>>,
    /// Whether native `vael:otel` hooks may be attached in this context.
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    pub(super) otel_allowed: bool,
    /// Whether the native `vael:log/file` sink hooks may be attached.
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    pub(super) log_file_allowed: bool,
    /// Per-context OTLP exporter table and ticket map.
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    pub(super) otel_state: RefCell<Option<crate::otel::OtelState>>,
    /// Private bootstrap slot shared by `vael:fetch` and telemetry for
    /// auto-instrumentation; created once per context from Rust and handed
    /// to both factories as a host-only value (never a guest global).
    #[cfg(any(
        feature = "vael-fetch",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    ))]
    pub(super) telemetry_fetch_slot: RefCell<Option<Persistent<Object<'static>>>>,
    /// The live `globalThis.console` object captured at installation time, when
    /// `vael-console` is selected.
    #[cfg(feature = "vael-console")]
    pub(super) console: Option<Persistent<Object<'static>>>,
    /// The frozen public `vael:crypto` object, when the feature is selected.
    #[cfg(feature = "vael-crypto")]
    pub(super) crypto: RefCell<Option<Persistent<Object<'static>>>>,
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
    pub(super) dotenv: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config` object, when the feature is selected.
    #[cfg(feature = "vael-config")]
    pub(super) config: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config/dotenv` object, when selected.
    #[cfg(feature = "vael-config")]
    pub(super) config_dotenv: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config/env` object, when selected.
    #[cfg(feature = "vael-config")]
    pub(super) config_env: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config/json` object, when selected.
    #[cfg(feature = "vael-config")]
    pub(super) config_json: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config/jsonc` object, when selected.
    #[cfg(feature = "vael-config")]
    pub(super) config_jsonc: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config/map` object, when selected.
    #[cfg(feature = "vael-config")]
    pub(super) config_map: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config/toml` object, when selected.
    #[cfg(feature = "vael-config")]
    pub(super) config_toml: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config/yaml` object, when selected.
    #[cfg(feature = "vael-config")]
    pub(super) config_yaml: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:config/keepass` object, when selected.
    #[cfg(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    ))]
    pub(super) config_keepass: RefCell<Option<Persistent<Object<'static>>>>,
    /// The private shared KeePass credential bridge (a `WeakMap`) handed
    /// to both config facades at bootstrap; never exposed to user code.
    #[cfg(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    ))]
    pub(super) config_keepass_creds: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:os/env` object, when the feature is selected.
    #[cfg(feature = "vael-env")]
    pub(super) env: RefCell<Option<Persistent<Object<'static>>>>,
    /// Per-runtime isolated environment store for `wasm32`, `virtual-fs`, or
    /// `node:worker_threads` workers (shared with `node:process` env).
    #[cfg(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    ))]
    #[cfg_attr(
        not(any(
            feature = "vael-env",
            feature = "node-compat",
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        )),
        allow(dead_code)
    )]
    pub(super) env_store: Rc<RefCell<SharedEnvStore>>,
    /// Whether this runtime is a `node:worker_threads` worker.
    #[allow(dead_code)]
    pub(super) is_worker: bool,
    /// Tree-shared runtime permission engine (`Vael.permissions` facade and
    /// the Rust `env`/`fs` gates). The identical `Arc` is propagated to
    /// worker children.
    #[allow(dead_code)]
    pub(super) permissions: std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>,
    /// Startup cwd anchored at runtime creation for relative fs selectors.
    #[allow(dead_code)]
    pub(super) permission_cwd: std::path::PathBuf,
    /// Cached sealed-`allow_all` fast-path flag taken at runtime creation.
    #[allow(dead_code)]
    pub(super) permission_fast_path: bool,
    /// The frozen public `vael:error` object, when selected.
    #[cfg(feature = "vael-error")]
    pub(super) error: RefCell<Option<Persistent<Object<'static>>>>,
    /// Frozen `Cipher.prototype` for `createEncryptor` / `createDecryptor`.
    #[cfg(feature = "vael-crypto")]
    pub(super) cipher_proto: RefCell<Option<Persistent<Object<'static>>>>,
    /// Frozen `Hash.prototype` for `createHash` / `createHmac`.
    #[cfg(feature = "vael-crypto")]
    pub(super) hash_proto: RefCell<Option<Persistent<Object<'static>>>>,
    /// Per-context bounded table of open stateful ciphers.
    #[cfg(feature = "vael-crypto")]
    pub(super) cipher_table: RefCell<vaeljs_std::crypto::cipher::CipherTable>,
    /// Per-context bounded table of open incremental hashes / HMACs.
    #[cfg(feature = "vael-crypto")]
    pub(super) digest_table: RefCell<vaeljs_std::crypto::hash::DigestTable>,
    /// Shared pending job & byte budget for `*Async` `vael:crypto` helpers.
    #[cfg(feature = "vael-crypto")]
    pub(super) crypto_async_budget: std::sync::Arc<crate::crypto::CryptoAsyncBudget>,
    /// Bootstrap-captured `FinalizationRegistry` handles for `vael:crypto`.
    #[cfg(feature = "vael-crypto")]
    pub(super) crypto_fr_ctor: Option<Persistent<Function<'static>>>,
    #[cfg(feature = "vael-crypto")]
    pub(super) crypto_fr_register: Option<Persistent<Function<'static>>>,
    #[cfg(feature = "vael-crypto")]
    pub(super) crypto_fr_unregister: Option<Persistent<Function<'static>>>,
    /// Opaque-token GC cleanup for abandoned `Cipher` slots.
    #[cfg(feature = "vael-crypto")]
    pub(super) cipher_gc: RefCell<Option<crate::crypto::SlotGcRegistry>>,
    /// Opaque-token GC cleanup for abandoned `Hash` slots.
    #[cfg(feature = "vael-crypto")]
    pub(super) hash_gc: RefCell<Option<crate::crypto::SlotGcRegistry>>,
    /// Internal QuickJS class ID for `SharedArrayBuffer`, if available.
    pub(super) shared_array_buffer_class_id: Option<rquickjs::qjs::JSClassID>,
    /// The frozen public `vael:exec` object, when the feature is selected.
    #[cfg(feature = "vael-exec")]
    pub(super) exec: RefCell<Option<Persistent<Object<'static>>>>,
    /// Per-context handle table of active OS advisory file locks, dropped when
    /// the QuickJS context drops.
    #[cfg(feature = "vael-exec")]
    pub(super) exec_locks: Rc<RefCell<crate::exec::ExecLockTable>>,
    /// Per-context handle table of active spawned child processes, killed and
    /// reaped when the QuickJS context drops.
    #[cfg(feature = "vael-exec")]
    pub(super) exec_children: Rc<RefCell<crate::exec::ExecChildTable>>,
    /// Per-runtime budgeted output buffers, cleared after `JSRuntime` drops.
    #[cfg(feature = "vael-exec")]
    pub(super) exec_buffers: crate::exec::ExecBudgetMap,
    /// The frozen public `vael:fetch` object, when the feature is selected.
    #[cfg(feature = "vael-fetch")]
    pub(super) fetch: RefCell<Option<Persistent<Object<'static>>>>,
    /// Active async download slot counter capped at `MAX_OPEN_DOWNLOADS`.
    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    pub(super) open_downloads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Per-context fetch admission gate (active + wait queue).
    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    pub(super) fetch_admission: std::sync::Arc<vaeljs_std::fetch::FetchAdmission>,
    /// Wakes queued fetches when an active slot is released.
    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    pub(super) fetch_gate: std::sync::Arc<(std::sync::Mutex<()>, std::sync::Condvar)>,
    /// Non-blocking FIFO admission queue for async fetches: waiters
    /// sit here (never parked on the worker pool) until a permit is
    /// granted on the JS thread / reactor deadline callback.
    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    pub(super) fetch_wait_queue: std::sync::Arc<std::sync::Mutex<crate::fetch::FetchWaitQueue>>,
    /// Per-context aggregate fetch byte budget.
    #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
    pub(super) fetch_budget: std::sync::Arc<vaeljs_std::fetch::FetchByteBudget>,
    /// The frozen public `vael:fmt` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:fmt/bytes` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_bytes: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:fmt/duration` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_duration: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:fmt/inspect` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_inspect: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:fmt/printf` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_printf: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:fmt/strip-ansi-code` object, when the feature is selected.
    #[cfg(feature = "vael-fmt")]
    pub(super) fmt_strip_ansi_code: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:fs` object, when the feature is selected.
    #[cfg(feature = "vael-fs")]
    pub(super) fs: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(feature = "vael-fs")]
    pub(super) fs_state: std::sync::Arc<crate::fs::FsState>,
    #[cfg(any(
        feature = "vael-fs",
        feature = "virtual-fs",
        feature = "node-compat",
        feature = "vael-fetch"
    ))]
    pub(super) fs_signal_hooks: RefCell<Option<Persistent<Object<'static>>>>,
    /// Frozen `vael:fs/acl` object, when `vael-fs` is enabled outside VFS mode.
    #[cfg(feature = "vael-fs")]
    pub(super) fs_acl: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:html` object, when `vael-html` is enabled.
    #[cfg(feature = "vael-html")]
    pub(super) html: RefCell<Option<Persistent<Object<'static>>>>,
    /// Per-context bounded store of open HTML documents and node handles.
    #[cfg(feature = "vael-html")]
    pub(super) html_store: Rc<RefCell<vaeljs_std::html::HtmlStore>>,
    /// Frozen `HtmlDocument.prototype`.
    #[cfg(feature = "vael-html")]
    pub(super) html_doc_proto: RefCell<Option<Persistent<Object<'static>>>>,
    /// Frozen `HtmlElement.prototype`.
    #[cfg(feature = "vael-html")]
    pub(super) html_elem_proto: RefCell<Option<Persistent<Object<'static>>>>,
    /// Frozen `ClassList.prototype`.
    #[cfg(feature = "vael-html")]
    pub(super) html_class_list_proto: RefCell<Option<Persistent<Object<'static>>>>,
    /// Saved `(code, message) => new HtmlError(code, message)` factory.
    #[cfg(feature = "vael-html")]
    pub(super) html_error_factory: RefCell<Option<Persistent<Function<'static>>>>,
    /// Saved `Array.prototype.values` intrinsic for `ClassList[Symbol.iterator]`.
    #[cfg(feature = "vael-html")]
    pub(super) html_array_values: Option<Persistent<Function<'static>>>,
    /// Shared virtual filesystem handle when `virtual-fs` is active.
    #[cfg(feature = "virtual-fs")]
    pub(super) virtual_fs: Option<Rc<RefCell<crate::virtual_fs::VirtualFs>>>,
    /// Frozen virtual `vael:fs` registry object when `virtual-fs` is active.
    #[cfg(feature = "virtual-fs")]
    pub(super) virtual_fs_obj: RefCell<Option<Persistent<Object<'static>>>>,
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
    /// Used by Web codecs, `vael:archive`, `vael:crypto`, `vael:exec`, `vael:fetch`,
    /// `vael:fs`, and `vael:ssh` to read the live byte length of
    /// length-tracking resizable-`ArrayBuffer` `Uint8Array` views without
    /// consulting mutable prototype properties.
    #[allow(dead_code)]
    // retained capture; live lengths now come from the `JS_GetTypedArrayBuffer` C out-param
    pub(super) typed_array_byte_length: Option<Persistent<Function<'static>>>,
    /// Captured pristine `ArrayBuffer.prototype.resizable` getter.
    ///
    /// QuickJS exports no C API to query resizability
    /// (`JS_GetArrayBufferMaxByteLength` / `JS_IsResizableArrayBuffer`
    /// do not exist in `vaeljs-quickjs-sys`), so the bootstrap-captured
    /// intrinsic getter (a C function reading the internal
    /// `max_byte_length` slot, captured before any user code runs) is
    /// the only non-`Object::get` way to classify a backing buffer.
    /// It is invoked strictly BEFORE the raw `JS_GetArrayBuffer`
    /// pointer is captured, so no user getter installed on
    /// `ArrayBuffer.prototype` can detach/resize/spoof the buffer
    /// while a Rust slice over it is alive.
    pub(super) array_buffer_resizable: Option<Persistent<Function<'static>>>,
    /// Captured pristine `ArrayBuffer.prototype.maxByteLength` getter
    /// (see [`Self::array_buffer_resizable`] for the rationale).
    pub(super) array_buffer_max_byte_length: Option<Persistent<Function<'static>>>,
    /// Captured pristine `ArrayBuffer.prototype.byteLength` getter
    /// (buffer length for the max-vs-current resizable comparison;
    /// never the view length, which a zero-length view would
    /// falsely flag).
    pub(super) array_buffer_byte_length: Option<Persistent<Function<'static>>>,
    /// JS-thread-only FreeBSD abort-unsubscribe handles keyed by
    /// waiter id. QuickJS `Persistent` handles are NEVER sent across
    /// threads: workers hold only the `u64` waiter id plus the shared
    /// abort flag, and the unsubscribe function is restored/called
    /// exclusively on the JS thread (completion conversion, or this
    /// map's drop when `VaelState` drops on the JS thread).
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    pub(super) freebsd_unsubscribes:
        RefCell<std::collections::HashMap<u64, Persistent<Function<'static>>>>,
    /// The frozen public `vael:os` object, when the feature is selected.
    #[cfg(feature = "vael-os")]
    pub(super) os: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:os/dirs` object, when the feature is selected.
    #[cfg(feature = "vael-os")]
    pub(super) os_dirs: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:os/release` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_release: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:os/user` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_user: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:os/signals` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_signals: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:os/sysinfo` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_sysinfo: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:os/proc` object, when native `vael-os` is active.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_proc: RefCell<Option<Persistent<Object<'static>>>>,
    /// Active `vael:os/signals` listener records for `off()` and cleanup on `Drop`.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_signal_listeners: RefCell<Vec<super::os::SignalListenerEntry>>,
    /// Monotonic ID generator for `os_signal_listeners`.
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    pub(super) os_signal_next_id: std::sync::atomic::AtomicU64,
    /// The frozen public `vael:path` object, when the feature is selected.
    #[cfg(feature = "vael-path")]
    pub(super) path: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:resilience` object, when selected.
    #[cfg(feature = "vael-resilience")]
    pub(super) resilience: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:resilience/http` object, when selected.
    #[cfg(feature = "vael-resilience")]
    pub(super) resilience_http: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:results` object, when selected.
    #[cfg(feature = "vael-results")]
    pub(super) results: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:slices` object, when the feature is selected.
    #[cfg(feature = "vael-slices")]
    pub(super) slices: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:ssh` object, when the feature is selected.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh: RefCell<Option<Persistent<Object<'static>>>>,
    /// Frozen `SshConnection` prototype carrying `[Symbol.dispose]`.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_conn_proto: RefCell<Option<Persistent<Object<'static>>>>,
    /// Private `FinalizationRegistry` cleanup state for abandoned `SshConnection`s.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_gc: RefCell<Option<super::ssh::SshGcRegistry>>,
    /// Per-context handle table of open SSH connections, dropped when the
    /// QuickJS context drops.
    #[cfg(feature = "vael-ssh")]
    pub(super) ssh_state: RefCell<crate::ssh::LiteSshState>,
    /// The frozen public `vael:strings` object, when the feature is selected.
    #[cfg(feature = "vael-strings")]
    pub(super) strings: RefCell<Option<Persistent<Object<'static>>>>,
    /// The captured `String.prototype.slice` used for bounded text windows.
    ///
    /// The search binding calls this intrinsic instead of converting the whole
    /// string. A replacement made after runtime creation does not change it.
    #[cfg(feature = "vael-strings")]
    pub(super) slice: Option<Persistent<Function<'static>>>,
    /// The frozen public `vael:template` object, when the feature is selected.
    #[cfg(feature = "vael-template")]
    pub(super) template: RefCell<Option<Persistent<Object<'static>>>>,
    /// Frozen `Template.prototype` for `compile()`.
    #[cfg(feature = "vael-template")]
    pub(super) template_proto: RefCell<Option<Persistent<Object<'static>>>>,
    /// Frozen `TemplateSet.prototype` for `createTemplateSet()`.
    #[cfg(feature = "vael-template")]
    pub(super) template_set_proto: RefCell<Option<Persistent<Object<'static>>>>,
    /// Internal QuickJS class ID for plain/user objects (`JS_CLASS_OBJECT`).
    #[cfg(feature = "vael-template")]
    pub(super) object_class_id: rquickjs::qjs::JSClassID,
    /// Intrinsic `TypeError` constructor captured at installation time.
    #[cfg(feature = "vael-template")]
    pub(super) type_error_ctor: Option<Persistent<Function<'static>>>,
    /// Intrinsic `RangeError` constructor captured at installation time.
    #[cfg(feature = "vael-template")]
    pub(super) range_error_ctor: Option<Persistent<Function<'static>>>,
    /// Live compiled template and template-set handles for this context.
    #[cfg(feature = "vael-template")]
    pub(super) template_slots: std::rc::Rc<std::cell::Cell<usize>>,
    /// The frozen public `vael:test` object, when the feature is selected.
    #[cfg(feature = "vael-test")]
    pub(super) test: RefCell<Option<Persistent<Object<'static>>>>,
    /// Installs the unhandled rejection handler on first `vael:test` access.
    #[cfg(feature = "vael-test")]
    pub(super) test_ensure_handler: RefCell<Option<Persistent<Function<'static>>>>,
    /// The JS unhandled rejection callback registered by `vael:test`.
    #[cfg(feature = "vael-test")]
    pub(super) rejection_handler: RefCell<Option<Persistent<Function<'static>>>>,
    /// The frozen public `vael:uuid` object, when the feature is selected.
    #[cfg(feature = "vael-uuid")]
    pub(super) uuid: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:uuid/v4` object, when the feature is selected.
    #[cfg(feature = "vael-uuid")]
    pub(super) uuid_v4: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:uuid/v7` object, when the feature is selected.
    #[cfg(feature = "vael-uuid")]
    pub(super) uuid_v7: RefCell<Option<Persistent<Object<'static>>>>,
    /// Captured `Date` constructor for pure-Rust `vael:darwin/plist`.
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    pub(super) plist_date_ctor: Option<Persistent<Function<'static>>>,
    /// Captured `Date.prototype.getTime` for pure-Rust `vael:darwin/plist`.
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    pub(super) plist_date_get_time: Option<Persistent<Function<'static>>>,
    /// Frozen `vael:darwin/plist` object, when `vael-darwin-plist` or `vael-darwin` is enabled.
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    pub(super) darwin_plist: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    pub(super) darwin_keychain: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    pub(super) darwin_launchd: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    pub(super) freebsd_jails: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    pub(super) freebsd_rc: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    pub(super) linux_keyring: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    pub(super) linux_libsecret: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    pub(super) linux_mounts: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    pub(super) linux_systemd: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    pub(super) os_keyring: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    pub(super) os_service: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    pub(super) unix_rlimit: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    pub(super) unix_signals: RefCell<Option<Persistent<Object<'static>>>>,
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    pub(super) unix_user: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:win32/pe` object, when `vael-win32-pe` or `vael-win32` is selected.
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    pub(super) win32_pe: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:win32/cred` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_cred: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:win32/registry` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_registry: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:win32/env` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_env: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:win32/accounts` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_accounts: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:win32/shortcut` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_shortcut: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:win32/service` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_service: RefCell<Option<Persistent<Object<'static>>>>,
    /// The frozen public `vael:win32/scheduler` object, when native `vael-win32` is active.
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    pub(super) win32_scheduler: RefCell<Option<Persistent<Object<'static>>>>,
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
#[allow(
    clippy::too_many_arguments,
    reason = "independent optional bootstrap inputs coexist in this feature union"
)]
pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    stdout: Option<&crate::runtime::StdoutSink>,
    stderr: Option<&crate::runtime::StdoutSink>,
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))] stdin: Option<
        vaeljs_builtins::stdio::Stdin,
    >,
    force_tty: Option<bool>,
    telemetry_provider_lock: bool,
    telemetry_sink: Option<crate::runtime::TelemetrySink>,
    otel_allowed: bool,
    log_file_allowed: bool,
    #[cfg(feature = "virtual-fs")] virtual_fs: Option<&Rc<RefCell<crate::virtual_fs::VirtualFs>>>,
    #[cfg(feature = "vael-test")] rejections: &Rc<RefCell<crate::runtime::RejectionState>>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    worker_env: Option<&std::collections::HashMap<String, String>>,
    shared_env_store: Option<&Rc<RefCell<SharedEnvStore>>>,
    permissions: std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>,
) -> Result<()> {
    // Guest runtimes start locked: listener registration from guest code
    // is refused with VAEL_PERMISSIONS_LOCKED.
    permissions.lock();
    let permission_fast_path = permissions.is_unrestricted_fast_path();
    let permission_cwd = crate::perm_state::startup_cwd_canonical();
    let is_worker = worker_env.is_some();
    #[cfg(feature = "virtual-fs")]
    let in_virtual_fs = virtual_fs.is_some();
    #[cfg(not(feature = "virtual-fs"))]
    let in_virtual_fs = false;
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    let stdio = Persistent::save(ctx, crate::stdio::install(ctx, stdin, stdout, stderr)?);
    #[cfg(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    ))]
    let env_store = match worker_env {
        Some(snapshot) => Rc::new(RefCell::new(
            SharedEnvStore::from_snapshot(snapshot)
                .map_err(|error| Exception::throw_range(ctx, &error.to_string()))?,
        )),
        None => match shared_env_store {
            Some(shared) => Rc::clone(shared),
            None => Rc::new(RefCell::new(if in_virtual_fs {
                SharedEnvStore::default()
            } else {
                SharedEnvStore::from_host_env()
            })),
        },
    };
    #[cfg(not(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    )))]
    let _ = worker_env;
    let _ = shared_env_store;
    #[cfg(not(any(
        feature = "vael-ansi",
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-test",
        feature = "vael-trace"
    )))]
    let _ = stdout;
    #[cfg(not(any(
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-test",
        feature = "vael-trace"
    )))]
    let _ = stderr;
    #[cfg(not(any(feature = "vael-ansi", feature = "vael-fmt")))]
    let _ = force_tty;
    #[cfg(not(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace")))]
    let _ = (telemetry_provider_lock, telemetry_sink);
    #[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
    let _ = otel_allowed;
    #[cfg(not(all(feature = "vael-log", not(target_arch = "wasm32"))))]
    let _ = log_file_allowed;
    #[cfg(not(all(feature = "timers", not(target_arch = "wasm32"))))]
    let _ = reactor;
    #[cfg(all(
        feature = "timers",
        not(target_arch = "wasm32"),
        not(any(feature = "vael-concurrency", feature = "vael-test"))
    ))]
    let _ = reactor;
    let object_freeze: Persistent<Function<'static>> = {
        let object_constructor: Object<'js> = ctx.globals().get("Object")?;
        let freeze_fn: Function<'js> = object_constructor.get("freeze")?;
        Persistent::save(ctx, freeze_fn)
    };
    let (json_parse, json_stringify): (
        Persistent<Function<'static>>,
        Persistent<Function<'static>>,
    ) = {
        let json_obj: Object<'js> = ctx.globals().get("JSON")?;
        let parse_fn: Function<'js> = json_obj.get("parse")?;
        let stringify_fn: Function<'js> = json_obj.get("stringify")?;
        (
            Persistent::save(ctx, parse_fn),
            Persistent::save(ctx, stringify_fn),
        )
    };
    ctx.globals()
        .set("__vaelConsoleIsProxy", console_is_proxy_fn(ctx)?)?;
    ctx.globals()
        .set("__vaelConsoleRegExpParts", console_regexp_parts_fn(ctx)?)?;
    // R4: the bootstrap timer pair is wired directly to the native
    // reactor here. `vael::install` runs BEFORE `node_compat::install`
    // installs the global `setTimeout`, so reading the global at this
    // point would capture `undefined` even in timerful builds.
    #[cfg(all(
        feature = "timers",
        not(target_arch = "wasm32"),
        any(
            feature = "vael-concurrency",
            feature = "vael-test",
            feature = "vael-otel",
            feature = "vael-db"
        )
    ))]
    {
        let schedule_reactor = Rc::clone(reactor);
        ctx.globals().set(
            "__vaelBootSetTimeout",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      callback: Opt<Value<'js>>,
                      delay_ms: Opt<Value<'js>>|
                      -> Result<f64> {
                    let Some(callback) = callback.0.and_then(|v| v.into_function()) else {
                        return Err(Exception::throw_type(
                            &ctx,
                            "timer callback must be a function",
                        ));
                    };
                    let ms_raw = delay_ms
                        .0
                        .and_then(|v| v.as_number().filter(|_| v.is_number()))
                        .unwrap_or(0.0);
                    let ms = if !ms_raw.is_finite() || ms_raw <= 0.0 {
                        0.0
                    } else {
                        ms_raw.min(2_147_483_647.0)
                    };
                    schedule_reactor
                        .borrow_mut()
                        .schedule_timer(&ctx, ms, callback, false)
                },
            )?,
        )?;
        let cancel_reactor = Rc::clone(reactor);
        ctx.globals().set(
            "__vaelBootClearTimeout",
            Function::new(ctx.clone(), move |id: Opt<Value<'js>>| -> bool {
                let num = match id.0 {
                    Some(v) => v.as_number().filter(|_| v.is_number()).or_else(|| {
                        v.as_string()
                            .and_then(|s| s.to_string().ok())
                            .and_then(|text| text.trim().parse::<f64>().ok())
                    }),
                    None => None,
                };
                match num {
                    Some(num) => cancel_reactor.borrow_mut().cancel_timer(num),
                    None => false,
                }
            })?,
        )?;
    }
    #[cfg(not(all(
        feature = "timers",
        not(target_arch = "wasm32"),
        any(
            feature = "vael-concurrency",
            feature = "vael-test",
            feature = "vael-otel",
            feature = "vael-db"
        )
    )))]
    {
        ctx.globals()
            .set("__vaelBootSetTimeout", Value::new_undefined(ctx.clone()))?;
        ctx.globals()
            .set("__vaelBootClearTimeout", Value::new_undefined(ctx.clone()))?;
    }
    let (boot_intrinsics, expand_limit_brand): (
        Persistent<Object<'static>>,
        Persistent<Object<'static>>,
    ) = {
        let boot_pack: Object<'js> = ctx.eval(
            r#"(() => {
                "use strict";
                const c = Function.prototype.call;
                const bind = c.bind.bind(c);
                const tp = Object.getPrototypeOf(Uint8Array.prototype);
                const wm = WeakMap.prototype;
                const reflectApply = Reflect.apply;
                const fnCall = (fn, receiver, ...args) => reflectApply(fn, receiver, args);
                const mapSizeGet = bind(Object.getOwnPropertyDescriptor(Map.prototype, "size").get);
                const setSizeGet = bind(Object.getOwnPropertyDescriptor(Set.prototype, "size").get);
                const mapIteratorNext = bind(Object.getPrototypeOf(new Map().entries()).next);
                const setIteratorNext = bind(Object.getPrototypeOf(new Set().values()).next);
                const symbolDescriptionGet = (() => {
                    const desc = Object.getOwnPropertyDescriptor(Symbol.prototype, "description");
                    return desc && typeof desc.get === "function" ? bind(desc.get) : undefined;
                })();
                const bigintValueOf =
                    typeof BigInt === "function" ? bind(BigInt.prototype.valueOf) : undefined;
                const bigintToString =
                    typeof BigInt === "function" ? bind(BigInt.prototype.toString) : undefined;
                const regexpGetter = (name) => {
                    const desc = Object.getOwnPropertyDescriptor(RegExp.prototype, name);
                    return desc && typeof desc.get === "function" ? bind(desc.get) : undefined;
                };
                const regexpSourceGet = regexpGetter("source");
                const regexpHasIndicesGet = regexpGetter("hasIndices");
                const regexpGlobalGet = regexpGetter("global");
                const regexpIgnoreCaseGet = regexpGetter("ignoreCase");
                const regexpMultilineGet = regexpGetter("multiline");
                const regexpDotAllGet = regexpGetter("dotAll");
                const regexpUnicodeGet = regexpGetter("unicode");
                const regexpUnicodeSetsGet = regexpGetter("unicodeSets");
                const regexpStickyGet = regexpGetter("sticky");
                const errorIsError =
                    typeof Error.isError === "function" ? Error.isError.bind(Error) : null;
                const weakSetAdd = bind(WeakSet.prototype.add);
                const weakSetHas = bind(WeakSet.prototype.has);
                const expandLimitErrors = new WeakSet();
                function markExpandLimitError(err) {
                    weakSetAdd(expandLimitErrors, err);
                    return err;
                }
                function isExpandLimitError(err) {
                    if (err === null || (typeof err !== "object" && typeof err !== "function")) return false;
                    return weakSetHas(expandLimitErrors, err) === true;
                }
                const bag = Object.freeze({
                    __proto__: null,
                    objectCreate: Object.create,
                    objectDefineProperty: Object.defineProperty,
                    defineProperty: Object.defineProperty,
                    objectFreeze: Object.freeze,
                    freeze: Object.freeze,
                    objectKeys: Object.keys,
                    objectGetOwnPropertyDescriptor: Object.getOwnPropertyDescriptor,
                    arrayIsArray: Array.isArray,
                    hasOwn: bind(Object.prototype.hasOwnProperty),
                    objectSetPrototypeOf: Object.setPrototypeOf,
                    symbolHasInstance: Symbol.hasInstance,
                    Array: Array,
                    objectToString: bind(Object.prototype.toString),
                    functionHasInstance: Function.prototype[Symbol.hasInstance],
                    stringToWellFormed:
                        typeof String.prototype.toWellFormed === "function"
                            ? bind(String.prototype.toWellFormed)
                            : undefined,
                    isInteger: Number.isInteger,
                    Symbol: Symbol,
                    symbolFor: bind(Symbol.for, Symbol),
                    jsonParse: JSON.parse,
                    jsonStringify: JSON.stringify,
                    makeWeakMap: WeakMap,
                    WeakMap: WeakMap,
                    weakMapGet: bind(wm.get),
                    weakMapSet: bind(wm.set),
                    weakMapHas: bind(wm.has),
                    weakMapDelete: bind(wm.delete),
                    Promise: Promise,
                    promiseThen: bind(Promise.prototype.then),
                    symbolToStringTag: Symbol.toStringTag,
                    makeUint8Array: Uint8Array,
                    Uint8Array: Uint8Array,
                    uint8Set: bind(Uint8Array.prototype.set),
                    taIndexOf: bind(tp.indexOf),
                    taByteLength: bind(Object.getOwnPropertyDescriptor(tp, "byteLength").get),
                    taTag: bind(Object.getOwnPropertyDescriptor(tp, Symbol.toStringTag).get),
                    strLower: bind(String.prototype.toLowerCase),
                    strUpper: bind(String.prototype.toUpperCase),
                    stringToUpperCase: bind(String.prototype.toUpperCase),
                    objectGetOwnPropertyNames: Object.getOwnPropertyNames,
                    objectGetOwnPropertySymbols: Object.getOwnPropertySymbols,
                    objectGetPrototypeOf: Object.getPrototypeOf,
                    arrayPush: bind(Array.prototype.push),
                    arraySlice: bind(Array.prototype.slice),
                    arraySplice: bind(Array.prototype.splice),
                    arrayFilter: bind(Array.prototype.filter),
                    arrayMap: bind(Array.prototype.map),
                    arraySort: bind(Array.prototype.sort),
                    arrayJoin: bind(Array.prototype.join),
                    arrayIncludes: bind(Array.prototype.includes),
                    arrayIndexOf: bind(Array.prototype.indexOf),
                    arrayFrom: Array.from,
                    arrayShift: bind(Array.prototype.shift),
                    arrayReverse: bind(Array.prototype.reverse),
                    arrayIsArray: Array.isArray,
                    Proxy: Proxy,
                    RegExp: RegExp,
                    FinalizationRegistry: typeof FinalizationRegistry === "function" ? FinalizationRegistry : undefined,
                    numberIsFinite: Number.isFinite,
                    numberIsInteger: Number.isInteger,
                    numberIsSafeInteger: Number.isSafeInteger,
                    maxSafeInteger: Number.MAX_SAFE_INTEGER,
                    mathFloor: Math.floor,
                    mathMin: Math.min,
                    mathMax: Math.max,
                    stringCharCodeAt: bind(String.prototype.charCodeAt),
                    stringSlice: bind(String.prototype.slice),
                    stringIndexOf: bind(String.prototype.indexOf),
                    stringLastIndexOf: bind(String.prototype.lastIndexOf),
                    stringToLowerCase: bind(String.prototype.toLowerCase),
                    URL: typeof URL === "function" ? URL : undefined,
                    urlOriginGet: (() => {
                        try {
                            const desc = Object.getOwnPropertyDescriptor(URL.prototype, "origin");
                            return desc && typeof desc.get === "function" ? desc.get : undefined;
                        } catch {
                            return undefined;
                        }
                    })(),
                    stringStartsWith: bind(String.prototype.startsWith),
                    stringEndsWith: bind(String.prototype.endsWith),
                    stringIncludes: bind(String.prototype.includes),
                    stringTrim: bind(String.prototype.trim),
                    stringSplit: bind(String.prototype.split),
                    stringReplace: bind(String.prototype.replace),
                    stringPadEnd: bind(String.prototype.padEnd),
                    stringPadStart: bind(String.prototype.padStart),
                    stringFromCharCode: String.fromCharCode,
                    dateNow: Date.now,
                    Date: Date,
                    dateParse: Date.parse,
                    dateToIsoString: bind(Date.prototype.toISOString),
                    BigInt: typeof BigInt === "function" ? BigInt : undefined,
                    Promise: Promise,
                    promiseThen: bind(Promise.prototype.then),
                    promiseResolve: bind(Promise.resolve, Promise),
                    Error: Error,
                    TypeError: TypeError,
                    FinalizationRegistry:
                        typeof FinalizationRegistry === "function" ? FinalizationRegistry : undefined,
                    functionCall: Function.prototype.call,
                    registryRegister:
                        typeof FinalizationRegistry === "function"
                            ? bind(FinalizationRegistry.prototype.register)
                            : undefined,
                    registryUnregister:
                        typeof FinalizationRegistry === "function"
                            ? bind(FinalizationRegistry.prototype.unregister)
                            : undefined,
                    finalizationRegister:
                        typeof FinalizationRegistry === "function"
                            ? bind(FinalizationRegistry.prototype.register)
                            : undefined,
                    finalizationUnregister:
                        typeof FinalizationRegistry === "function"
                            ? bind(FinalizationRegistry.prototype.unregister)
                            : undefined,
                    encodeURIComponent:
                        typeof encodeURIComponent === "function" ? encodeURIComponent : undefined,
                    decodeURIComponent:
                        typeof decodeURIComponent === "function" ? decodeURIComponent : undefined,
                    regexpTest: bind(RegExp.prototype.test),
                    symbolDispose: Symbol.dispose,
                    RangeError: RangeError,
                    WeakMap: WeakMap,
                    WeakSet: WeakSet,
                    weakSetAdd: bind(WeakSet.prototype.add),
                    weakSetHas: bind(WeakSet.prototype.has),
                    weakSetDelete: bind(WeakSet.prototype.delete),
                    Map: Map,
                    Set: Set,
                    mapGet: bind(Map.prototype.get),
                    mapSet: bind(Map.prototype.set),
                    mapHas: bind(Map.prototype.has),
                    mapDelete: bind(Map.prototype.delete),
                    mapClear: bind(Map.prototype.clear),
                    mapForEach: bind(Map.prototype.forEach),
                    setHas: bind(Set.prototype.has),
                    setAdd: bind(Set.prototype.add),
                    setDelete: bind(Set.prototype.delete),
                    setForEach: bind(Set.prototype.forEach),
                    uint8ArrayProto: Uint8Array.prototype,
                    freeze: Object.freeze,
                    create: Object.create,
                    getPrototypeOf: Object.getPrototypeOf,
                    objectPrototype: Object.prototype,
                    ownKeys: Reflect.ownKeys,
                    isArray: Array.isArray,
                    isInteger: Number.isInteger,
                    codePointAt: bind(String.prototype.codePointAt),
                    slice: bind(String.prototype.slice),
                    indexOf: bind(String.prototype.indexOf),
                    includes: bind(String.prototype.includes),
                    lower: bind(String.prototype.toLowerCase),
                    NativeRegExp: RegExp,
                    NativeError: Error,
                    NativeTypeError: TypeError,
                    fromCodePoint: String.fromCodePoint,
                    symbolIterator: Symbol.iterator,
                    Uint32Array: Uint32Array,
                    Int8Array: Int8Array,
                    Uint8ClampedArray: Uint8ClampedArray,
                    Int16Array: Int16Array,
                    Uint16Array: Uint16Array,
                    Int32Array: Int32Array,
                    Float32Array: Float32Array,
                    Float64Array: Float64Array,
                    BigInt64Array: BigInt64Array,
                    BigUint64Array: BigUint64Array,
                    Float16Array: typeof Float16Array === "function" ? Float16Array : undefined,
                    typedArrayPrototype: tp,
                    typedArrayLengthOf: bind(Object.getOwnPropertyDescriptor(tp, "length").get),
                    typedArrayBufferOf: bind(Object.getOwnPropertyDescriptor(tp, "buffer").get),
                    typedArrayTagOf: bind(Object.getOwnPropertyDescriptor(tp, Symbol.toStringTag).get),
                    typedArrayBufferGet: Object.getOwnPropertyDescriptor(tp, "buffer").get,
                    typedArrayByteOffsetGet: Object.getOwnPropertyDescriptor(tp, "byteOffset").get,
                    typedArrayByteLengthGet: Object.getOwnPropertyDescriptor(tp, "byteLength").get,
                    typedArrayToStringTagGet: Object.getOwnPropertyDescriptor(tp, Symbol.toStringTag).get,
                    dateGetTime: Date.prototype.getTime,
                    uint8SetRaw: Uint8Array.prototype.set,
                    bootObjectGetPrototypeOf: Object.getPrototypeOf,
                    bootStringCharCodeAt: String.prototype.charCodeAt,
                    bootPromisePrototypeConstructorDesc: Object.getOwnPropertyDescriptor(Promise.prototype, "constructor"),
                    bootPromiseSpeciesDesc: Object.getOwnPropertyDescriptor(Promise, Symbol.species),
                    bootSymbolSpecies: Symbol.species,
                    bootReflectOwnKeys: Reflect.ownKeys,
                    bootObjectKeys: Object.keys,
                    bootObjectHasOwn: Object.hasOwn,
                    bootArrayIsArray: Array.isArray,
                    stringLastIndexOf: bind(String.prototype.lastIndexOf),
                    charCodeAt: bind(String.prototype.charCodeAt),
                    split: bind(String.prototype.split),
                    lastIndexOf: bind(String.prototype.lastIndexOf),
                    isSafeInteger: Number.isSafeInteger,
                    defineProperty: Object.defineProperty,
                    joinArray: bind(Array.prototype.join),
                    sliceArray: bind(Array.prototype.slice),
                    String: String,
                    setTimeout: globalThis.__vaelBootSetTimeout,
                    clearTimeout: globalThis.__vaelBootClearTimeout,
                    mathRandom: Math.random,
                    bootNumberIsSafeInteger: Number.isSafeInteger,
                    reflectApply: Reflect.apply,
                    symbolDispose: Symbol.dispose,
                    symbolAsyncDispose: Symbol.asyncDispose,
                    NativeRangeError: RangeError,
                    NativeDate: Date,
                    NativeMap: Map,
                    NativeSet: Set,
                    NativeBigInt: typeof BigInt === "function" ? BigInt : undefined,
                    getOwnPropertyDescriptor: Object.getOwnPropertyDescriptor,
                    fnCall,
                    objectIs: Object.is,
                    toNativeBoolean: Boolean,
                    toNativeNumber: Number,
                    toNativeString: String,
                    numberIsNaN: Number.isNaN,
                    numberParseInt: Number.parseInt,
                    numberToString: bind(Number.prototype.toString),
                    numberToExponential: bind(Number.prototype.toExponential),
                    numberToPrecision: bind(Number.prototype.toPrecision),
                    numberToFixed: bind(Number.prototype.toFixed),
                    numberToLocaleString: bind(Number.prototype.toLocaleString),
                    numberValueOf: bind(Number.prototype.valueOf),
                    stringValueOf: bind(String.prototype.valueOf),
                    booleanValueOf: bind(Boolean.prototype.valueOf),
                    bigintValueOf,
                    bigintToString,
                    mathAbs: Math.abs,
                    mathRound: Math.round,
                    mathTrunc: Math.trunc,
                    mathPow: Math.pow,
                    mathLog: Math.log,
                    mathLog10: Math.log10,
                    strSlice: bind(String.prototype.slice),
                    strIndexOf: bind(String.prototype.indexOf),
                    strIncludes: bind(String.prototype.includes),
                    strToLowerCase: bind(String.prototype.toLowerCase),
                    strStartsWith: bind(String.prototype.startsWith),
                    strPadStart: bind(String.prototype.padStart),
                    strPadEnd: bind(String.prototype.padEnd),
                    strRepeat: bind(String.prototype.repeat),
                    strToUpperCase: bind(String.prototype.toUpperCase),
                    regexpExec: bind(RegExp.prototype.exec),
                    regexpToString: bind(RegExp.prototype.toString),
                    regexpSourceGet,
                    regexpHasIndicesGet,
                    regexpGlobalGet,
                    regexpIgnoreCaseGet,
                    regexpMultilineGet,
                    regexpDotAllGet,
                    regexpUnicodeGet,
                    regexpUnicodeSetsGet,
                    regexpStickyGet,
                    errorIsError,
                    symbolDescriptionGet,
                    makeWeakSet: WeakSet,
                    mapSizeGet,
                    setSizeGet,
                    mapEntries: bind(Map.prototype.entries),
                    setValues: bind(Set.prototype.values),
                    mapIteratorNext,
                    setIteratorNext,
                    dateValueOf: bind(Date.prototype.valueOf),
                    dateToISOString: bind(Date.prototype.toISOString),
                    arrayBufferIsView: ArrayBuffer.isView,
                    typedArrayLengthGet: bind(Object.getOwnPropertyDescriptor(tp, "length").get),
                    typedArrayTagGet: bind(Object.getOwnPropertyDescriptor(tp, Symbol.toStringTag).get),
                    arrayPop: bind(Array.prototype.pop),
                    isProxy: globalThis.__vaelConsoleIsProxy,
                    eventTargetAddEventListener: typeof EventTarget === "function" ? EventTarget.prototype.addEventListener : undefined,
                    eventTargetRemoveEventListener: typeof EventTarget === "function" ? EventTarget.prototype.removeEventListener : undefined,
                    getRegExpParts: globalThis.__vaelConsoleRegExpParts,
                    arrayPrototype: Array.prototype,
                });
                return Object.freeze({
                    __proto__: null,
                    bag,
                    markExpandLimitError,
                    isExpandLimitError,
                });
            })()"#,
        )?;
        let bag: Object<'js> = boot_pack.get("bag")?;
        let expand_limit_brand = crate::native::new_null_proto_object(ctx)?;
        let mark_expand_limit: Function<'js> = boot_pack.get("markExpandLimitError")?;
        let is_expand_limit: Function<'js> = boot_pack.get("isExpandLimitError")?;
        crate::native::define_own_prop(
            ctx,
            &expand_limit_brand,
            "markExpandLimitError",
            mark_expand_limit,
        )?;
        crate::native::define_own_prop(
            ctx,
            &expand_limit_brand,
            "isExpandLimitError",
            is_expand_limit,
        )?;
        let boot_intrinsics = Persistent::save(ctx, bag);
        let expand_limit_brand = Persistent::save(ctx, expand_limit_brand);
        (boot_intrinsics, expand_limit_brand)
    };
    let _ = ctx.globals().remove("__vaelConsoleIsProxy");
    let _ = ctx.globals().remove("__vaelConsoleRegExpParts");
    let _ = ctx.globals().remove("__vaelBootSetTimeout");
    let _ = ctx.globals().remove("__vaelBootClearTimeout");
    #[cfg(any(
        feature = "vael-html",
        feature = "vael-ssh",
        feature = "vael-crypto",
        all(not(target_arch = "wasm32"), feature = "vael-os")
    ))]
    let symbol_obj: Object<'js> = ctx.globals().get("Symbol")?;
    #[cfg(any(
        feature = "vael-html",
        feature = "vael-ssh",
        feature = "vael-crypto",
        all(not(target_arch = "wasm32"), feature = "vael-os")
    ))]
    let symbol_dispose: Option<Persistent<Value<'static>>> = {
        let dispose: Value<'js> = symbol_obj.get("dispose")?;
        let resolved = if dispose.is_symbol() {
            dispose
        } else {
            let for_fn: Function<'js> = symbol_obj.get("for")?;
            for_fn.call(("Symbol.dispose",))?
        };
        Some(Persistent::save(ctx, resolved))
    };
    #[cfg(feature = "vael-ssh")]
    let symbol_async_dispose: Option<Persistent<Value<'static>>> = {
        let dispose: Value<'js> = symbol_obj.get("asyncDispose")?;
        if dispose.is_symbol() {
            Some(Persistent::save(ctx, dispose))
        } else {
            None
        }
    };
    #[cfg(feature = "vael-html")]
    let symbol_iterator: Option<Persistent<Value<'static>>> = {
        let iter: Value<'js> = symbol_obj.get("iterator")?;
        Some(Persistent::save(ctx, iter))
    };
    #[cfg(feature = "vael-html")]
    let html_array_values: Option<Persistent<Function<'static>>> = {
        let array_ctor: Object<'js> = ctx.globals().get("Array")?;
        let array_proto: Object<'js> = array_ctor.get("prototype")?;
        let array_values: Function<'js> = array_proto.get("values")?;
        Some(Persistent::save(ctx, array_values))
    };
    #[cfg(feature = "vael-ssh")]
    let (ssh_fr_ctor, ssh_fr_register, ssh_fr_unregister) = {
        let fr_val: Value<'js> = ctx.globals().get("FinalizationRegistry")?;
        if let Ok(fr_ctor) = Function::from_value(fr_val) {
            let fr_proto: Object<'js> = fr_ctor.get("prototype")?;
            let register_fn: Function<'js> = fr_proto.get("register")?;
            let unregister_fn: Function<'js> = fr_proto.get("unregister")?;
            (
                Some(Persistent::save(ctx, fr_ctor)),
                Some(Persistent::save(ctx, register_fn)),
                Some(Persistent::save(ctx, unregister_fn)),
            )
        } else {
            (None, None, None)
        }
    };
    #[cfg(feature = "vael-crypto")]
    let (crypto_fr_ctor, crypto_fr_register, crypto_fr_unregister) = {
        let fr_val: Value<'js> = ctx.globals().get("FinalizationRegistry")?;
        if let Ok(fr_ctor) = Function::from_value(fr_val) {
            let fr_proto: Object<'js> = fr_ctor.get("prototype")?;
            let register_fn: Function<'js> = fr_proto.get("register")?;
            let unregister_fn: Function<'js> = fr_proto.get("unregister")?;
            (
                Some(Persistent::save(ctx, fr_ctor)),
                Some(Persistent::save(ctx, register_fn)),
                Some(Persistent::save(ctx, unregister_fn)),
            )
        } else {
            (None, None, None)
        }
    };
    #[cfg(feature = "vael-console")]
    let console: Option<Object<'js>> = Some(ctx.globals().get("console")?);
    let shared_array_buffer_class_id: Option<rquickjs::qjs::JSClassID> = {
        let sab_ctor: Value<'js> = ctx.globals().get("SharedArrayBuffer")?;
        if sab_ctor.is_function() {
            let sab_val: Value<'js> = ctx.eval("new SharedArrayBuffer(0)")?;
            if sab_val.is_object() {
                Some(unsafe { rquickjs::qjs::JS_GetClassID(sab_val.as_raw()) })
            } else {
                None
            }
        } else {
            None
        }
    };
    #[cfg(feature = "vael-exec")]
    let exec_locks = Rc::new(RefCell::new(crate::exec::ExecLockTable::new()));
    #[cfg(feature = "vael-exec")]
    let exec_children = Rc::new(RefCell::new(crate::exec::ExecChildTable::new()));
    #[cfg(feature = "vael-exec")]
    let exec_buffers: crate::exec::ExecBudgetMap =
        std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let typed_array_byte_length: Persistent<Function<'static>> = {
        let uint8_ctor: Object<'js> = ctx.globals().get("Uint8Array")?;
        let uint8_proto: Object<'js> = uint8_ctor.get("prototype")?;
        let ta_proto = super::native::get_prototype(ctx, uint8_proto.as_raw())?;
        let getter = super::native::own_getter(ctx, ta_proto.as_raw(), c"byteLength")?;
        Persistent::save(ctx, getter)
    };
    let array_buffer_resizable: Persistent<Function<'static>> = {
        let ab_ctor: Object<'js> = ctx.globals().get("ArrayBuffer")?;
        let ab_proto: Object<'js> = ab_ctor.get("prototype")?;
        let getter = super::native::own_getter(ctx, ab_proto.as_raw(), c"resizable")?;
        Persistent::save(ctx, getter)
    };
    let array_buffer_max_byte_length: Persistent<Function<'static>> = {
        let ab_ctor: Object<'js> = ctx.globals().get("ArrayBuffer")?;
        let ab_proto: Object<'js> = ab_ctor.get("prototype")?;
        let getter = super::native::own_getter(ctx, ab_proto.as_raw(), c"maxByteLength")?;
        Persistent::save(ctx, getter)
    };
    let array_buffer_byte_length: Persistent<Function<'static>> = {
        let ab_ctor: Object<'js> = ctx.globals().get("ArrayBuffer")?;
        let ab_proto: Object<'js> = ab_ctor.get("prototype")?;
        let getter = super::native::own_getter(ctx, ab_proto.as_raw(), c"byteLength")?;
        Persistent::save(ctx, getter)
    };
    #[cfg(feature = "vael-strings")]
    let slice: Persistent<Function<'static>> = {
        let constructor: Object<'js> = ctx.globals().get("String")?;
        let prototype: Object<'js> = constructor.get("prototype")?;
        let function: Function<'js> = prototype.get("slice")?;
        Persistent::save(ctx, function)
    };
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

    let list_entries: Vec<String> = active_specifiers(in_virtual_fs)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let list = Array::new(ctx.clone())?;
    for (index, specifier) in list_entries.iter().enumerate() {
        list.set(index, specifier.as_str())?;
    }
    freeze_with(ctx, &object_freeze, list.as_object())?;
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    let db_state = crate::db::DbState::new(ctx)?;

    #[cfg(feature = "vael-fs")]
    let fs_state = {
        let state = std::sync::Arc::new(crate::fs::FsState::new(worker_env.is_some()));
        state.set_permissions(std::sync::Arc::clone(&permissions), permission_cwd.clone());
        state
    };

    ctx.store_userdata(VaelState {
        #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
        stdio,
        object_freeze,
        json_parse,
        json_stringify,
        boot_intrinsics,
        expand_limit_brand,
        #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
        typed_array_buffer_get: capture_typed_array_buffer_getter(ctx).ok(),
        regexp_inspect: capture_regexp_inspect(ctx).ok(),
        #[cfg(any(
            feature = "vael-html",
            feature = "vael-ssh",
            feature = "vael-crypto",
            all(not(target_arch = "wasm32"), feature = "vael-os")
        ))]
        symbol_dispose,
        #[cfg(feature = "vael-ssh")]
        symbol_async_dispose,
        #[cfg(feature = "vael-html")]
        symbol_iterator,
        #[cfg(feature = "vael-ssh")]
        ssh_fr_ctor,
        #[cfg(feature = "vael-ssh")]
        ssh_fr_register,
        #[cfg(feature = "vael-ssh")]
        ssh_fr_unregister,
        #[cfg(feature = "vael-crypto")]
        crypto_fr_ctor,
        #[cfg(feature = "vael-crypto")]
        crypto_fr_register,
        #[cfg(feature = "vael-crypto")]
        crypto_fr_unregister,
        #[cfg(any(
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-test",
            feature = "vael-trace"
        ))]
        stdout: stdout.cloned(),
        #[cfg(any(
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-test",
            feature = "vael-trace"
        ))]
        stderr: stderr.cloned(),
        #[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
        force_tty,
        #[cfg(feature = "vael-test")]
        rejections: Rc::clone(rejections),
        #[cfg(feature = "vael-ansi")]
        ansi: RefCell::new(None),
        #[cfg(feature = "vael-archive")]
        archive: RefCell::new(None),
        #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
        s3: RefCell::new(None),
        #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
        s3_cancels: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
        s3_streams: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
        s3_next_handle: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1)),
        #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
        keepass: RefCell::new(None),
        #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
        keepass_state: RefCell::new(super::keepass::KeepassTable::new()),
        #[cfg(feature = "vael-assert")]
        assert: RefCell::new(None),
        #[cfg(feature = "vael-chars")]
        chars: RefCell::new(None),
        #[cfg(feature = "vael-concurrency")]
        concurrency: RefCell::new(None),
        #[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
        telemetry_locked: telemetry_provider_lock,
        #[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
        telemetry_sink,
        #[cfg(feature = "vael-log")]
        telemetry_log: RefCell::new(None),
        #[cfg(feature = "vael-log")]
        telemetry_log_json: RefCell::new(None),
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        telemetry_log_file: RefCell::new(None),
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        log_file_table: std::sync::Mutex::new(vaeljs_std::log_file::LogFileTable::new()),
        #[cfg(feature = "vael-trace")]
        telemetry_trace: RefCell::new(None),
        #[cfg(feature = "vael-metrics")]
        telemetry_metrics: RefCell::new(None),
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        telemetry_otel: RefCell::new(None),
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        otel_allowed,
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        log_file_allowed,
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        otel_state: RefCell::new(Some(crate::otel::OtelState::new())),
        #[cfg(any(
            feature = "vael-fetch",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        ))]
        telemetry_fetch_slot: RefCell::new(None),
        #[cfg(feature = "vael-console")]
        console: console.map(|console| Persistent::save(ctx, console)),
        #[cfg(feature = "vael-crypto")]
        crypto: RefCell::new(None),
        #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
        db: RefCell::new(None),
        #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
        db_migrate: RefCell::new(None),
        #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
        db_state: RefCell::new(db_state),
        #[cfg(feature = "vael-dotenv")]
        dotenv: RefCell::new(None),
        #[cfg(feature = "vael-config")]
        config: RefCell::new(None),
        #[cfg(feature = "vael-config")]
        config_dotenv: RefCell::new(None),
        #[cfg(feature = "vael-config")]
        config_env: RefCell::new(None),
        #[cfg(feature = "vael-config")]
        config_json: RefCell::new(None),
        #[cfg(feature = "vael-config")]
        config_jsonc: RefCell::new(None),
        #[cfg(feature = "vael-config")]
        config_map: RefCell::new(None),
        #[cfg(feature = "vael-config")]
        config_toml: RefCell::new(None),
        #[cfg(feature = "vael-config")]
        config_yaml: RefCell::new(None),
        #[cfg(all(
            feature = "vael-config",
            feature = "config-keepass",
            not(target_arch = "wasm32")
        ))]
        config_keepass: RefCell::new(None),
        #[cfg(all(
            feature = "vael-config",
            feature = "config-keepass",
            not(target_arch = "wasm32")
        ))]
        config_keepass_creds: RefCell::new(None),
        #[cfg(feature = "vael-env")]
        env: RefCell::new(None),
        #[cfg(any(
            feature = "vael-env",
            feature = "node-compat",
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        ))]
        env_store,
        is_worker,
        permissions,
        permission_cwd,
        permission_fast_path,
        #[cfg(feature = "vael-error")]
        error: RefCell::new(None),
        #[cfg(feature = "vael-crypto")]
        cipher_proto: RefCell::new(None),
        #[cfg(feature = "vael-crypto")]
        hash_proto: RefCell::new(None),
        #[cfg(feature = "vael-crypto")]
        cipher_table: RefCell::new(vaeljs_std::crypto::cipher::CipherTable::default()),
        #[cfg(feature = "vael-crypto")]
        digest_table: RefCell::new(vaeljs_std::crypto::hash::DigestTable::default()),
        #[cfg(feature = "vael-crypto")]
        crypto_async_budget: std::sync::Arc::new(crate::crypto::CryptoAsyncBudget::default()),
        #[cfg(feature = "vael-crypto")]
        cipher_gc: RefCell::new(None),
        #[cfg(feature = "vael-crypto")]
        hash_gc: RefCell::new(None),
        shared_array_buffer_class_id,
        #[cfg(feature = "vael-exec")]
        exec: RefCell::new(None),
        #[cfg(feature = "vael-exec")]
        exec_locks,
        #[cfg(feature = "vael-exec")]
        exec_children,
        #[cfg(feature = "vael-exec")]
        exec_buffers,
        #[cfg(feature = "vael-fetch")]
        fetch: RefCell::new(None),
        #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
        open_downloads: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
        fetch_admission: vaeljs_std::fetch::FetchAdmission::with_defaults(),
        #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
        fetch_gate: std::sync::Arc::new((std::sync::Mutex::new(()), std::sync::Condvar::new())),
        #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
        fetch_wait_queue: std::sync::Arc::new(std::sync::Mutex::new(
            crate::fetch::FetchWaitQueue::default(),
        )),
        #[cfg(all(feature = "vael-fetch", not(target_arch = "wasm32")))]
        fetch_budget: vaeljs_std::fetch::FetchByteBudget::with_default_limit(),
        #[cfg(feature = "vael-fmt")]
        fmt: RefCell::new(None),
        #[cfg(feature = "vael-fmt")]
        fmt_bytes: RefCell::new(None),
        #[cfg(feature = "vael-fmt")]
        fmt_duration: RefCell::new(None),
        #[cfg(feature = "vael-fmt")]
        fmt_inspect: RefCell::new(None),
        #[cfg(feature = "vael-fmt")]
        fmt_printf: RefCell::new(None),
        #[cfg(feature = "vael-fmt")]
        fmt_strip_ansi_code: RefCell::new(None),
        #[cfg(feature = "vael-fs")]
        fs: RefCell::new(None),
        #[cfg(feature = "vael-fs")]
        fs_state,
        #[cfg(any(
            feature = "vael-fs",
            feature = "virtual-fs",
            feature = "node-compat",
            feature = "vael-fetch"
        ))]
        fs_signal_hooks: RefCell::new(None),
        #[cfg(feature = "vael-fs")]
        fs_acl: RefCell::new(None),
        #[cfg(feature = "vael-html")]
        html: RefCell::new(None),
        #[cfg(feature = "vael-html")]
        html_store: Rc::new(RefCell::new(vaeljs_std::html::HtmlStore::new())),
        #[cfg(feature = "vael-html")]
        html_doc_proto: RefCell::new(None),
        #[cfg(feature = "vael-html")]
        html_elem_proto: RefCell::new(None),
        #[cfg(feature = "vael-html")]
        html_class_list_proto: RefCell::new(None),
        #[cfg(feature = "vael-html")]
        html_error_factory: RefCell::new(None),
        #[cfg(feature = "vael-html")]
        html_array_values,
        #[cfg(feature = "virtual-fs")]
        virtual_fs: virtual_fs.map(Rc::clone),
        #[cfg(feature = "virtual-fs")]
        virtual_fs_obj: RefCell::new(None),
        in_virtual_fs,
        typed_array_byte_length: Some(typed_array_byte_length),
        array_buffer_resizable: Some(array_buffer_resizable),
        array_buffer_max_byte_length: Some(array_buffer_max_byte_length),
        array_buffer_byte_length: Some(array_buffer_byte_length),
        #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
        freebsd_unsubscribes: RefCell::new(std::collections::HashMap::new()),
        #[cfg(feature = "vael-os")]
        os: RefCell::new(None),
        #[cfg(feature = "vael-os")]
        os_dirs: RefCell::new(None),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_release: RefCell::new(None),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_user: RefCell::new(None),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_signals: RefCell::new(None),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_sysinfo: RefCell::new(None),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_proc: RefCell::new(None),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_signal_listeners: RefCell::new(Vec::new()),
        #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
        os_signal_next_id: std::sync::atomic::AtomicU64::new(1),
        #[cfg(feature = "vael-path")]
        path: RefCell::new(None),
        #[cfg(feature = "vael-resilience")]
        resilience: RefCell::new(None),
        #[cfg(feature = "vael-resilience")]
        resilience_http: RefCell::new(None),
        #[cfg(feature = "vael-results")]
        results: RefCell::new(None),
        #[cfg(feature = "vael-slices")]
        slices: RefCell::new(None),
        #[cfg(feature = "vael-ssh")]
        ssh: RefCell::new(None),
        #[cfg(feature = "vael-ssh")]
        ssh_conn_proto: RefCell::new(None),
        #[cfg(feature = "vael-ssh")]
        ssh_gc: RefCell::new(None),
        #[cfg(feature = "vael-ssh")]
        ssh_state: RefCell::new(crate::ssh::LiteSshState::new()),
        #[cfg(feature = "vael-strings")]
        strings: RefCell::new(None),
        #[cfg(feature = "vael-strings")]
        slice: Some(slice),
        #[cfg(feature = "vael-template")]
        template: RefCell::new(None),
        #[cfg(feature = "vael-template")]
        template_proto: RefCell::new(None),
        #[cfg(feature = "vael-template")]
        template_set_proto: RefCell::new(None),
        #[cfg(feature = "vael-template")]
        object_class_id,
        #[cfg(feature = "vael-template")]
        type_error_ctor: Some(type_error_ctor),
        #[cfg(feature = "vael-template")]
        range_error_ctor: Some(range_error_ctor),
        #[cfg(feature = "vael-template")]
        template_slots: std::rc::Rc::new(std::cell::Cell::new(0)),
        #[cfg(feature = "vael-test")]
        test: RefCell::new(None),
        #[cfg(feature = "vael-test")]
        test_ensure_handler: RefCell::new(None),
        #[cfg(feature = "vael-test")]
        rejection_handler: RefCell::new(None),
        #[cfg(feature = "vael-uuid")]
        uuid: RefCell::new(None),
        #[cfg(feature = "vael-uuid")]
        uuid_v4: RefCell::new(None),
        #[cfg(feature = "vael-uuid")]
        uuid_v7: RefCell::new(None),
        #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
        plist_date_ctor: Some(plist_date_ctor),
        #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
        plist_date_get_time: Some(plist_date_get_time),
        #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
        darwin_plist: RefCell::new(None),
        #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
        darwin_keychain: RefCell::new(None),
        #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
        darwin_launchd: RefCell::new(None),
        #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
        freebsd_jails: RefCell::new(None),
        #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
        freebsd_rc: RefCell::new(None),
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        linux_keyring: RefCell::new(None),
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        linux_libsecret: RefCell::new(None),
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        linux_mounts: RefCell::new(None),
        #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
        linux_systemd: RefCell::new(None),
        #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
        os_keyring: RefCell::new(None),
        #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
        os_service: RefCell::new(None),
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        unix_rlimit: RefCell::new(None),
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        unix_signals: RefCell::new(None),
        #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
        unix_user: RefCell::new(None),
        #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
        win32_pe: RefCell::new(None),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_cred: RefCell::new(None),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_registry: RefCell::new(None),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_env: RefCell::new(None),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_accounts: RefCell::new(None),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_shortcut: RefCell::new(None),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_service: RefCell::new(None),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_scheduler: RefCell::new(None),
        #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
        win32_reg_keys: RefCell::new(crate::win32::RegKeyTable::new(ctx, in_virtual_fs)?),
        reactor: Rc::clone(reactor),
        host_modules: RefCell::new(BTreeMap::new()),
        blocked_builtins: RefCell::new(HashSet::new()),
        list_entries: RefCell::new(list_entries),
        list: RefCell::new(Persistent::save(ctx, list)),
    })
    .map_err(|_| rquickjs::Error::Unknown)?;

    // `vael:keepass` eagerly resolves `vael:results` `ok`/`fail` at its
    // first import so later guest poisoning cannot break `try*` Result
    // construction. Build the results module now, in the pristine
    // startup window before any user code runs, so that import-time
    // resolution never evaluates the results installer under poisoned
    // globals. Failure is ignored here; lazy resolution can retry.
    #[cfg(all(feature = "vael-keepass", feature = "vael-results"))]
    {
        let _ = ensure_results(ctx);
    }

    let vael = Object::new(ctx.clone())?;
    vael.prop("engine", "vael-lite")?;
    vael.prop("getBuiltInModule", Function::new(ctx.clone(), get_builtin)?)?;
    vael.prop(
        "getBuiltInModulesList",
        Function::new(ctx.clone(), get_builtin_list)?,
    )?;
    vael.prop("permissions", crate::permissions_api::install(ctx)?.clone())?;
    freeze(ctx, &vael)?;
    ctx.globals().prop("Vael", vael)?;
    Ok(())
}

#[allow(dead_code)]
#[derive(Default)]
pub(super) struct SharedEnvStore {
    /// Mutation counter backing the JS process.env snapshot cache (NPROC-06).
    pub(super) version: u64,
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
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_key_valid(key: &str) -> bool {
    !key.is_empty() && !key.contains('=') && !key.contains('\0')
}

/// JS-visible `process.env` keys (including inherited worker snapshots) may
/// contain `=`; only empty keys and NUL bytes are refused.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_snapshot_key_valid(key: &str) -> bool {
    !key.is_empty() && !key.contains('\0')
}

/// Win32 per-drive working-directory key (`=C:`): the one legal
/// `=`-containing environment key, read by `path.win32.resolve`.
#[cfg(feature = "node-compat")]
fn is_win32_drive_cwd_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() == 3 && bytes[0] == b'=' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':'
}

/// Explicit bounds for JS-visible `process.env` entries and worker snapshots.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
const MAX_PROCESS_ENV_KEY_BYTES: usize = 4 * 1024;
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
const MAX_PROCESS_ENV_VALUE_BYTES: usize = 1024 * 1024;
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
const MAX_PROCESS_ENV_ENTRIES: usize = 4_096;
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
const MAX_PROCESS_ENV_TOTAL_BYTES: usize = 16 * 1024 * 1024;

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_value_valid(value: &str) -> bool {
    !value.contains('\0')
}

#[cfg(feature = "vael-env")]
fn process_env_store_error(error: vaeljs_std::env::StdEnvError) -> ProcessEnvError {
    use vaeljs_std::env::StdEnvError;
    match error {
        StdEnvError::InvalidKey { .. } => ProcessEnvError::InvalidKey,
        StdEnvError::NulValue => ProcessEnvError::InvalidValue,
        _ => ProcessEnvError::StoreRejected,
    }
}

/// Rejection reasons for bounded JS-visible `process.env` mutations and
/// explicit worker environment snapshots.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessEnvError {
    /// The key is empty or contains a NUL byte.
    InvalidKey,
    /// The key exceeds [`MAX_PROCESS_ENV_KEY_BYTES`].
    KeyTooLarge,
    /// The value contains a NUL byte.
    InvalidValue,
    /// The value exceeds [`MAX_PROCESS_ENV_VALUE_BYTES`].
    ValueTooLarge,
    /// Adding the entry would exceed [`MAX_PROCESS_ENV_ENTRIES`].
    TooManyEntries,
    /// Adding or updating the entry would exceed [`MAX_PROCESS_ENV_TOTAL_BYTES`].
    TotalBytesExceeded,
    /// The backing environment store rejected the update for another reason.
    ///
    /// Only `vael-env` maps `vaeljs_std::env::StdEnvError` onto this variant.
    /// `node-compat` and the telemetry features still compile the enum.
    #[cfg_attr(not(feature = "vael-env"), allow(dead_code))]
    StoreRejected,
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
impl ProcessEnvError {
    /// Human-readable, non-secret description of the rejected environment write.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::InvalidKey => "process.env key must be non-empty and must not contain NUL",
            Self::KeyTooLarge => "process.env key exceeds the supported byte limit",
            Self::InvalidValue => "process.env value must not contain NUL",
            Self::ValueTooLarge => "process.env value exceeds the supported byte limit",
            Self::TooManyEntries => "process.env exceeds the supported entry limit",
            Self::TotalBytesExceeded => "process.env exceeds the supported total byte limit",
            Self::StoreRejected => "process.env backing store rejected the environment update",
        }
    }
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
impl std::fmt::Display for ProcessEnvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn validate_process_env_entry(key: &str, value: &str) -> std::result::Result<(), ProcessEnvError> {
    if !process_env_snapshot_key_valid(key) {
        return Err(ProcessEnvError::InvalidKey);
    }
    if key.len() > MAX_PROCESS_ENV_KEY_BYTES {
        return Err(ProcessEnvError::KeyTooLarge);
    }
    if !process_env_value_valid(value) {
        return Err(ProcessEnvError::InvalidValue);
    }
    if value.len() > MAX_PROCESS_ENV_VALUE_BYTES {
        return Err(ProcessEnvError::ValueTooLarge);
    }
    Ok(())
}

/// Sorts snapshot entries by key and, on Windows, collapses case-equivalent
/// aliases deterministically so materialization never depends on `HashMap`
/// iteration order.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn sorted_process_env_snapshot(
    snapshot: &std::collections::HashMap<String, String>,
) -> Vec<(&String, &String)> {
    sorted_process_env_snapshot_with_alias_collapse(snapshot, cfg!(windows))
}

/// Sorts snapshot entries by key and optionally collapses case-equivalent
/// aliases, keeping the lexicographically first spelling.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn sorted_process_env_snapshot_with_alias_collapse(
    snapshot: &std::collections::HashMap<String, String>,
    collapse_aliases: bool,
) -> Vec<(&String, &String)> {
    let mut entries: Vec<(&String, &String)> = snapshot.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    if collapse_aliases {
        let mut seen_aliases = HashSet::new();
        entries.retain(|(key, _)| seen_aliases.insert(process_env_key_alias(key)));
    }
    entries
}

/// Rejects an explicit worker environment snapshot whose entries cannot all be
/// admitted identically; `Ok(())` means the snapshot fits every process-env bound.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
pub(crate) fn validate_process_env_snapshot(
    snapshot: &std::collections::HashMap<String, String>,
) -> std::result::Result<(), ProcessEnvError> {
    let mut total_bytes = 0usize;
    for (entries, (key, value)) in sorted_process_env_snapshot(snapshot)
        .into_iter()
        .enumerate()
    {
        validate_process_env_entry(key, value)?;
        let entry_bytes = key.len().saturating_add(value.len());
        let next_total = total_bytes.saturating_add(entry_bytes);
        if entries >= MAX_PROCESS_ENV_ENTRIES {
            return Err(ProcessEnvError::TooManyEntries);
        }
        if next_total > MAX_PROCESS_ENV_TOTAL_BYTES {
            return Err(ProcessEnvError::TotalBytesExceeded);
        }
        total_bytes = next_total;
    }
    Ok(())
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_key_alias(key: &str) -> String {
    key.to_uppercase()
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_keys_equal(candidate: &str, key: &str) -> bool {
    #[cfg(windows)]
    {
        process_env_key_alias(candidate) == process_env_key_alias(key)
    }
    #[cfg(not(windows))]
    {
        candidate == key
    }
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_map_get(
    map: &std::collections::HashMap<String, String>,
    key: &str,
) -> Option<String> {
    if !process_env_snapshot_key_valid(key) {
        return None;
    }
    if cfg!(windows) {
        map.iter()
            .find(|(candidate, _)| process_env_keys_equal(candidate, key))
            .map(|(_, value)| value.clone())
    } else {
        map.get(key).cloned()
    }
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
#[allow(dead_code)]
fn process_env_map_remove(map: &mut std::collections::HashMap<String, String>, key: &str) {
    if !process_env_snapshot_key_valid(key) {
        return;
    }
    if cfg!(windows) {
        if let Some(actual) = map
            .keys()
            .find(|candidate| process_env_keys_equal(candidate, key))
            .cloned()
        {
            map.remove(&actual);
        }
    } else {
        map.remove(key);
    }
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_map_insert(
    map: &mut std::collections::HashMap<String, String>,
    key: &str,
    value: &str,
) {
    if !process_env_snapshot_key_valid(key) || !process_env_value_valid(value) {
        return;
    }
    if cfg!(windows)
        && let Some(actual) = map
            .keys()
            .find(|candidate| process_env_keys_equal(candidate, key))
            .cloned()
    {
        map.insert(actual, value.to_owned());
        return;
    }
    map.insert(key.to_owned(), value.to_owned());
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
impl SharedEnvStore {
    pub(super) fn from_snapshot(
        snapshot: &std::collections::HashMap<String, String>,
    ) -> std::result::Result<Self, ProcessEnvError> {
        validate_process_env_snapshot(snapshot)?;
        let mut store = Self::default();
        for (key, value) in sorted_process_env_snapshot(snapshot) {
            store.insert_snapshot(key, value)?;
        }
        Ok(store)
    }

    /// Creates the per-runtime overlay store seeded from the host process
    /// environment snapshot. On `wasm32` the base snapshot is empty and the
    /// store is a pure in-memory environment.
    #[allow(unused_mut)]
    pub(super) fn from_host_env() -> Self {
        let mut store = Self::default();
        #[cfg(not(target_arch = "wasm32"))]
        for (key, value) in std::env::vars_os() {
            let Ok(key) = key.into_string() else {
                continue;
            };
            let value = value.to_string_lossy().into_owned();
            if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
                continue;
            }
            store.insert_host(&key, &value);
        }
        store
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn current_usage(&self) -> (usize, usize) {
        let mut entries = 0usize;
        let mut total_bytes = 0usize;
        #[cfg(feature = "vael-env")]
        {
            for (key, value) in self.memory.entries() {
                entries += 1;
                total_bytes = total_bytes.saturating_add(key.len().saturating_add(value.len()));
            }
            for (key, value) in &self.extra {
                entries += 1;
                total_bytes = total_bytes.saturating_add(key.len().saturating_add(value.len()));
            }
        }
        #[cfg(not(feature = "vael-env"))]
        {
            for (key, value) in &self.vars {
                entries += 1;
                total_bytes = total_bytes.saturating_add(key.len().saturating_add(value.len()));
            }
        }
        (entries, total_bytes)
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn existing_value_bytes(&self, key: &str) -> Option<usize> {
        #[cfg(feature = "vael-env")]
        {
            self.memory
                .entries()
                .iter()
                .find(|(candidate, _)| process_env_keys_equal(candidate, key))
                .map(|(_, value)| value.len())
                .or_else(|| {
                    self.extra
                        .iter()
                        .find(|(candidate, _)| process_env_keys_equal(candidate, key))
                        .map(|(_, value)| value.len())
                })
        }
        #[cfg(not(feature = "vael-env"))]
        {
            self.vars
                .iter()
                .find(|(candidate, _)| process_env_keys_equal(candidate, key))
                .map(|(_, value)| value.len())
        }
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn check_entry(&self, key: &str, value: &str) -> std::result::Result<(), ProcessEnvError> {
        validate_process_env_entry(key, value)?;
        let (entries, total_bytes) = self.current_usage();
        match self.existing_value_bytes(key) {
            Some(old_value_bytes) => {
                // Updating an existing key keeps its stored spelling (including
                // case-insensitive matches on Windows), so only the value length
                // changes in the total-byte budget.
                let new_total = total_bytes
                    .saturating_sub(old_value_bytes)
                    .saturating_add(value.len());
                if new_total > MAX_PROCESS_ENV_TOTAL_BYTES {
                    return Err(ProcessEnvError::TotalBytesExceeded);
                }
            }
            None => {
                if entries >= MAX_PROCESS_ENV_ENTRIES {
                    return Err(ProcessEnvError::TooManyEntries);
                }
                let new_total = total_bytes
                    .saturating_add(key.len())
                    .saturating_add(value.len());
                if new_total > MAX_PROCESS_ENV_TOTAL_BYTES {
                    return Err(ProcessEnvError::TotalBytesExceeded);
                }
            }
        }
        Ok(())
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn insert_checked(
        &mut self,
        key: &str,
        value: &str,
    ) -> std::result::Result<(), ProcessEnvError> {
        // Node.js silently ignores invalid-syntax environment writes and writes
        // to brand-new keys containing `=`. Existing non-OS keys seeded by an
        // explicit worker snapshot remain mutable.
        if !process_env_snapshot_key_valid(key) || !process_env_value_valid(value) {
            return Ok(());
        }
        #[cfg(feature = "node-compat")]
        let is_drive_cwd_key = is_win32_drive_cwd_key(key);
        #[cfg(not(feature = "node-compat"))]
        let is_drive_cwd_key = false;
        if key.contains('=') && !is_drive_cwd_key && self.existing_value_bytes(key).is_none() {
            return Ok(());
        }
        self.check_entry(key, value)?;
        self.insert_snapshot(key, value)
    }

    /// Loads a native host process-environment entry without applying the
    /// worker `process.env` admission bounds. Host environments can legitimately
    /// exceed the JS-visible limits, and startup must not silently truncate
    /// them (especially in builds without `vael-env`).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fn insert_host(&mut self, key: &str, value: &str) {
        #[cfg(feature = "vael-env")]
        {
            if key.contains('=') {
                process_env_map_insert(&mut self.extra, key, value);
                return;
            }
            match self.memory.set(key, value) {
                Ok(()) => process_env_map_remove(&mut self.extra, key),
                Err(_) => {
                    let _ = self.memory.remove(key);
                    process_env_map_insert(&mut self.extra, key, value);
                }
            }
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_insert(&mut self.vars, key, value);
        }
    }

    /// Seeds a worker `process.env` snapshot. Explicit worker environments may
    /// include non-OS keys such as `odd=key`; those remain JS-visible only and
    /// are filtered out of OS child-process environment snapshots. Keys
    /// rejected by `MemoryEnvStore` for size/count/NUL reasons never fall back
    /// into the overlay map.
    pub(super) fn insert_snapshot(
        &mut self,
        key: &str,
        value: &str,
    ) -> std::result::Result<(), ProcessEnvError> {
        validate_process_env_entry(key, value)?;
        #[cfg(feature = "vael-env")]
        {
            if key.contains('=') {
                process_env_map_insert(&mut self.extra, key, value);
                return Ok(());
            }
            match self.memory.set(key, value) {
                Ok(()) => {
                    process_env_map_remove(&mut self.extra, key);
                    Ok(())
                }
                Err(vaeljs_std::env::StdEnvError::InvalidKey { .. }) => {
                    let _ = self.memory.remove(key);
                    process_env_map_insert(&mut self.extra, key, value);
                    Ok(())
                }
                Err(error) => Err(process_env_store_error(error)),
            }
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_insert(&mut self.vars, key, value);
            Ok(())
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
                .or_else(|| process_env_map_get(&self.extra, key))
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_get(&self.vars, key)
        }
    }

    /// Exclusive env-store lookup for `vael:s3` `fromEnv()`: only this
    /// configured store is consulted, never the host process env.
    #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
    pub(super) fn s3_get(&self, key: &str) -> Option<String> {
        if key.is_empty() || key.contains('=') || key.contains('\0') {
            return None;
        }
        #[cfg(feature = "vael-env")]
        {
            self.memory
                .get(key)
                .or_else(|| process_env_map_get(&self.extra, key))
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_get(&self.vars, key)
        }
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn has_vael(&self, key: &str) -> bool {
        self.get_vael(key).is_some()
    }

    /// Applies the shared env-store admission bounds to a `vael:` write,
    /// mirroring V8's `WorkerEnvStore::vael_set` guard.
    #[cfg(feature = "vael-env")]
    fn admit_env_write(
        &self,
        key: &str,
        value: &str,
    ) -> std::result::Result<(), vaeljs_std::env::StdEnvError> {
        use vaeljs_std::env::StdEnvError;
        match self.check_entry(key, value) {
            Ok(()) => Ok(()),
            Err(ProcessEnvError::InvalidKey) => Err(StdEnvError::InvalidKey {
                key: key.to_owned(),
            }),
            Err(ProcessEnvError::InvalidValue) => Err(StdEnvError::NulValue),
            Err(_) => Err(StdEnvError::LimitExceeded),
        }
    }

    /// Applies a `PATH` mutation through the unified admission limit,
    /// mirroring V8's `WorkerEnvStore::vael_update_path`: the trial store
    /// is committed only when the resulting PATH passes admission, and a
    /// changed PATH clears any overlay entry and bumps the version.
    #[cfg(feature = "vael-env")]
    pub(super) fn update_path(
        &mut self,
        mutate: impl FnOnce(
            &mut vaeljs_std::env::MemoryEnvStore,
        ) -> std::result::Result<(), vaeljs_std::env::StdEnvError>,
    ) -> std::result::Result<(), vaeljs_std::env::StdEnvError> {
        let path_key = self.memory.platform().path_key();
        let previous = if self.memory.has(path_key) {
            Some(self.memory.get(path_key).unwrap_or_default())
        } else {
            None
        };
        let mut trial = self.memory.clone();
        mutate(&mut trial)?;
        let new_present = trial.has(path_key);
        let new = trial.get(path_key).unwrap_or_default();
        if new_present {
            self.admit_env_write(path_key, &new)?;
        }
        let changed = new_present != previous.is_some()
            || new_present && previous.as_deref() != Some(new.as_str());
        self.memory = trial;
        if changed {
            process_env_map_remove(&mut self.extra, path_key);
            self.version = self.version.wrapping_add(1);
        }
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn set_vael(
        &mut self,
        key: &str,
        value: &str,
    ) -> std::result::Result<(), vaeljs_std::env::StdEnvError> {
        self.admit_env_write(key, value)?;
        self.memory.set(key, value)?;
        process_env_map_remove(&mut self.extra, key);
        self.version = self.version.wrapping_add(1);
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn remove_vael(
        &mut self,
        key: &str,
    ) -> std::result::Result<(), vaeljs_std::env::StdEnvError> {
        self.memory.remove(key)?;
        process_env_map_remove(&mut self.extra, key);
        self.version = self.version.wrapping_add(1);
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(super) fn to_object_vael(&self) -> Vec<(String, String)> {
        let mut out = self.memory.to_object();
        for (k, v) in &self.extra {
            if !k.is_empty() && !k.contains('=') && !k.contains('\0') {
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
                vaeljs_std::env::validate_store_key(key)?;
                vaeljs_std::env::validate_value(v)?;
                if !self.memory.has(key) && process_env_map_get(&self.extra, key).is_none() {
                    self.set_vael(key, v)?;
                }
            } else {
                vaeljs_std::env::validate_store_key(key)?;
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
            .filter(|(k, v)| process_env_key_valid(k) && process_env_value_valid(v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    #[cfg(feature = "node-compat")]
    pub(super) fn process_get(&self, key: &str) -> Option<String> {
        if !process_env_snapshot_key_valid(key) {
            return None;
        }
        #[cfg(feature = "vael-env")]
        {
            self.memory
                .get(key)
                .or_else(|| process_env_map_get(&self.extra, key))
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_get(&self.vars, key)
        }
    }

    #[cfg(feature = "node-compat")]
    pub(super) fn process_set(
        &mut self,
        key: &str,
        value: &str,
    ) -> std::result::Result<(), ProcessEnvError> {
        let result = self.insert_checked(key, value);
        if result.is_ok() {
            self.version = self.version.wrapping_add(1);
        }
        result
    }

    /// Monotonic mutation counter for the JS `process.env` snapshot cache.
    #[cfg(feature = "node-compat")]
    pub(super) fn version(&self) -> u64 {
        self.version
    }

    #[cfg(feature = "node-compat")]
    pub(super) fn process_delete(&mut self, key: &str) {
        if !process_env_snapshot_key_valid(key) {
            return;
        }
        #[cfg(feature = "vael-env")]
        {
            if !key.contains('=') {
                let _ = self.memory.remove(key);
            }
            process_env_map_remove(&mut self.extra, key);
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_remove(&mut self.vars, key);
        }
        self.version = self.version.wrapping_add(1);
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

    /// Full snapshot of the store as owned pairs, for consumers (e.g.
    /// `vael:config`) that need the isolated environment.
    #[cfg_attr(
        not(any(
            all(
                feature = "vael-config",
                any(
                    feature = "vael-env",
                    feature = "node-compat",
                    feature = "vael-ansi",
                    feature = "vael-fmt"
                )
            ),
            all(feature = "vael-env", feature = "node-compat")
        )),
        allow(dead_code)
    )]
    pub(super) fn entries_snapshot(&self) -> Vec<(String, String)> {
        let mut entries: Vec<(String, String)> = {
            #[cfg(feature = "vael-env")]
            {
                self.memory
                    .entries()
                    .iter()
                    .chain(self.extra.iter())
                    .filter(|(k, v)| process_env_key_valid(k) && process_env_value_valid(v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            }
            #[cfg(not(feature = "vael-env"))]
            {
                self.vars
                    .iter()
                    .filter(|(k, v)| process_env_key_valid(k) && process_env_value_valid(v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            }
        };
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        entries
    }
}

#[cfg(any(
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn host_get_env<'js>(ctx: Ctx<'js>, name: Opt<Value<'js>>) -> Result<Value<'js>> {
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
    // Permission gate: `vael:ansi`/`vael:fmt` env lookups go through
    // `env:read` in checked mode; denial reads as absent (fail closed).
    {
        let snap = crate::perm_state::snapshot(&ctx);
        if !snap.fast_path
            && crate::perm_state::check_env_snapshot(
                &snap,
                vaeljs_module_policy::permissions::EnvVerb::Read,
                &name,
                "vael:ansi",
                "getEnv",
            )
            .is_err()
        {
            return Ok(Value::new_undefined(ctx));
        }
    }
    let (found, in_virtual_fs) = ctx
        .userdata::<VaelState>()
        .map(|s| (s.env_store.borrow().get_vael(&name), s.in_virtual_fs))
        .unwrap_or((None, false));
    let found = match found {
        Some(val) => Some(val),
        // Color-capability variables remain visible in a virtual filesystem so
        // Lite and V8 agree on FORCE_COLOR/NO_COLOR/TERM.
        None if in_virtual_fs
            && matches!(
                name.as_str(),
                "NO_COLOR"
                    | "FORCE_COLOR"
                    | "COLOR"
                    | "TERM"
                    | "COLORTERM"
                    | "WT_SESSION"
                    | "CLICOLOR"
                    | "CLICOLOR_FORCE"
            ) =>
        {
            std::env::var(&name).ok()
        }
        None => None,
    };
    match found {
        Some(val) => Ok(JsString::from_str(ctx, &val)?.into_value()),
        None => Ok(Value::new_undefined(ctx)),
    }
}

#[cfg(any(
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-path",
    feature = "vael-slices"
))]
fn attach_boot_intrinsics<'js>(ctx: &Ctx<'js>, host: &Object<'js>) -> Result<()> {
    let boot = captured_boot_intrinsics(ctx)?;
    crate::native::define_own_prop(ctx, host, "intrinsics", boot)
}

#[cfg(feature = "vael-ansi")]
fn build_ansi<'js>(
    ctx: &Ctx<'js>,
    stdout: Option<&crate::runtime::StdoutSink>,
    force_tty: Option<bool>,
    in_virtual_fs: bool,
) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::ansi::INSTALLER_SOURCE)?;
    let host = crate::native::new_null_proto_object(ctx)?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "getEnv",
        Function::new(ctx.clone(), host_get_env)?,
    )?;
    let tty_sink = stdout.cloned();
    crate::native::define_own_prop(
        ctx,
        &host,
        "isStdoutTty",
        Function::new(ctx.clone(), move || -> bool {
            crate::runtime::is_stdout_tty(tty_sink.as_ref(), force_tty, in_virtual_fs)
        })?,
    )?;
    attach_boot_intrinsics(ctx, &host)?;
    crate::native::freeze_native(ctx, &host)?;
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
    stderr: Option<&crate::runtime::StdoutSink>,
    force_tty: Option<bool>,
    in_virtual_fs: bool,
) -> Result<FmtObjects<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::fmt::INSTALLER_SOURCE)?;
    let host = crate::native::new_null_proto_object(ctx)?;
    let write_sink = stdout.cloned();
    crate::native::define_own_prop(
        ctx,
        &host,
        "writeStdout",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: Opt<Value<'js>>| {
            crate::runtime::write_stream_arg(&ctx, write_sink.as_ref(), text, false)
        })?,
    )?;
    let error_sink = stderr.cloned();
    crate::native::define_own_prop(
        ctx,
        &host,
        "writeStderr",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: Opt<Value<'js>>| {
            crate::runtime::write_stream_arg(&ctx, error_sink.as_ref(), text, true)
        })?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "getEnv",
        Function::new(ctx.clone(), host_get_env)?,
    )?;
    let tty_sink = stdout.cloned();
    crate::native::define_own_prop(
        ctx,
        &host,
        "isStdoutTty",
        Function::new(ctx.clone(), move || -> bool {
            crate::runtime::is_stdout_tty(tty_sink.as_ref(), force_tty, in_virtual_fs)
        })?,
    )?;
    attach_boot_intrinsics(ctx, &host)?;
    crate::native::freeze_native(ctx, &host)?;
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
    let host = crate::native::new_null_proto_object(ctx)?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "observePromise",
        Function::new(ctx.clone(), crate::promise::observe_promise)?,
    )?;
    crate::native::freeze_native(ctx, &host)?;
    factory.call((host,))
}

#[cfg(feature = "vael-path")]
fn build_path<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::path::FACTORY_SOURCE)?;
    let host = crate::native::new_null_proto_object(ctx)?;
    crate::native::define_own_prop(ctx, &host, "isWindows", vaeljs_builtins::path::is_windows())?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "readCwd",
        Function::new(ctx.clone(), path_read_cwd)?,
    )?;
    attach_boot_intrinsics(ctx, &host)?;
    crate::native::freeze_native(ctx, &host)?;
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
fn build_results<'js>(ctx: &Ctx<'js>, error: Option<&Object<'js>>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::results::INSTALLER_SOURCE)?;
    let host = crate::native::new_null_proto_object(ctx)?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "error",
        error.map_or_else(
            || Value::new_undefined(ctx.clone()),
            |o| o.clone().into_value(),
        ),
    )?;
    crate::native::define_own_prop(ctx, &host, "getModule", Value::new_undefined(ctx.clone()))?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "createCancellationSource",
        Value::new_undefined(ctx.clone()),
    )?;
    crate::native::freeze_native(ctx, &host)?;
    factory.call((host,))
}

#[cfg(feature = "vael-concurrency")]
fn build_concurrency<'js>(
    ctx: &Ctx<'js>,
    error: Option<&Object<'js>>,
    results: Option<&Object<'js>>,
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))] reactor: &Rc<
        RefCell<crate::reactor::HostReactor>,
    >,
) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::concurrency::INSTALLER_SOURCE)?;
    let host = crate::native::new_null_proto_object(ctx)?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "error",
        error.map_or_else(
            || Value::new_undefined(ctx.clone()),
            |o| o.clone().into_value(),
        ),
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "results",
        results.map_or_else(
            || Value::new_undefined(ctx.clone()),
            |o| o.clone().into_value(),
        ),
    )?;
    crate::native::define_own_prop(ctx, &host, "getModule", Value::new_undefined(ctx.clone()))?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    {
        let schedule_reactor = Rc::clone(reactor);
        crate::native::define_own_prop(
            ctx,
            &host,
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
        crate::native::define_own_prop(
            ctx,
            &host,
            "cancelTimer",
            Function::new(ctx.clone(), move |id: Opt<Value<'js>>| -> bool {
                match id.0.and_then(|v| v.as_number().filter(|_| v.is_number())) {
                    Some(num) => cancel_reactor.borrow_mut().cancel_timer(num),
                    None => false,
                }
            })?,
        )?;
    }
    #[cfg(not(all(feature = "timers", not(target_arch = "wasm32"))))]
    {
        crate::native::define_own_prop(
            ctx,
            &host,
            "createTimer",
            Value::new_undefined(ctx.clone()),
        )?;
        crate::native::define_own_prop(
            ctx,
            &host,
            "cancelTimer",
            Value::new_undefined(ctx.clone()),
        )?;
    }
    crate::native::freeze_native(ctx, &host)?;
    let promise_hooks = crate::runtime::promise_hooks_carrier(ctx)
        .map(|carrier| carrier.into_value())
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    factory.call((host, promise_hooks))
}

#[cfg(feature = "vael-resilience")]
struct ResilienceObjects<'js> {
    resilience: Object<'js>,
    http: Object<'js>,
}

#[cfg(feature = "vael-resilience")]
fn build_resilience<'js>(
    ctx: &Ctx<'js>,
    error: Option<&Object<'js>>,
    results: Option<&Object<'js>>,
    concurrency: Option<&Object<'js>>,
) -> Result<ResilienceObjects<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::resilience::INSTALLER_SOURCE)?;
    let host = crate::native::new_null_proto_object(ctx)?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "error",
        error.map_or_else(
            || Value::new_undefined(ctx.clone()),
            |o| o.clone().into_value(),
        ),
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "results",
        results.map_or_else(
            || Value::new_undefined(ctx.clone()),
            |o| o.clone().into_value(),
        ),
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "concurrency",
        concurrency.map_or_else(
            || Value::new_undefined(ctx.clone()),
            |o| o.clone().into_value(),
        ),
    )?;
    crate::native::define_own_prop(ctx, &host, "getModule", Value::new_undefined(ctx.clone()))?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "observePromise",
        Function::new(ctx.clone(), crate::promise::observe_promise)?,
    )?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let origin = std::time::Instant::now();
        crate::native::define_own_prop(
            ctx,
            &host,
            "nowMs",
            Function::new(ctx.clone(), move || -> f64 {
                origin.elapsed().as_secs_f64() * 1000.0
            })?,
        )?;
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::native::define_own_prop(ctx, &host, "nowMs", Value::new_undefined(ctx.clone()))?;
    }
    crate::native::freeze_native(ctx, &host)?;
    let bundle: Object<'js> = factory.call((host,))?;
    Ok(ResilienceObjects {
        resilience: bundle.get(vaeljs_builtins::resilience::SPECIFIER)?,
        http: bundle.get(vaeljs_builtins::resilience::HTTP_SPECIFIER)?,
    })
}

#[cfg(feature = "vael-slices")]
fn build_slices<'js>(ctx: &Ctx<'js>, chars: Option<&Object<'js>>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::slices::FACTORY_SOURCE)?;
    let host = crate::native::new_null_proto_object(ctx)?;
    let (to_upper, to_lower) = match chars {
        Some(chars) => (
            chars.get::<_, Value<'js>>("toUpper")?,
            chars.get::<_, Value<'js>>("toLower")?,
        ),
        None => (
            Value::new_undefined(ctx.clone()),
            Value::new_undefined(ctx.clone()),
        ),
    };
    crate::native::define_own_prop(ctx, &host, "toUpper", to_upper)?;
    crate::native::define_own_prop(ctx, &host, "toLower", to_lower)?;
    attach_boot_intrinsics(ctx, &host)?;
    crate::native::freeze_native(ctx, &host)?;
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
    let host = crate::native::new_null_proto_object(ctx)?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "isNativePromise",
        Function::new(ctx.clone(), crate::promise::is_native_promise)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "observePromise",
        Function::new(ctx.clone(), crate::promise::observe_promise)?,
    )?;
    let print_sink = stdout.cloned();
    let err_sink = stderr.cloned();
    crate::native::define_own_prop(
        ctx,
        &host,
        "print",
        Function::new(ctx.clone(), move |ctx, text, is_error| {
            crate::runtime::host_print(&ctx, print_sink.as_ref(), err_sink.as_ref(), text, is_error)
        })?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "setUnhandledRejectionHandler",
        Function::new(ctx.clone(), test_set_rejection_handler)?,
    )?;
    #[cfg(feature = "node-compat")]
    crate::native::define_own_prop(
        ctx,
        &host,
        "processDispatchUnhandled",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, reason: Value<'js>, promise: Value<'js>| -> bool {
                crate::node_compat::dispatch_process_unhandled(&ctx, reason, promise)
            },
        )?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "eventLoopHasMoreWork",
        Function::new(ctx.clone(), test_is_job_pending)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "activeWorkIds",
        Function::new(ctx.clone(), test_active_work_ids)?,
    )?;
    let flush_rejections = Rc::clone(rejections);
    crate::native::define_own_prop(
        ctx,
        &host,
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
        crate::native::define_own_prop(
            ctx,
            &host,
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
        crate::native::define_own_prop(
            ctx,
            &host,
            "cancelTimer",
            Function::new(ctx.clone(), move |id: Opt<Value<'js>>| -> bool {
                match id.0.and_then(|v| v.as_number().filter(|_| v.is_number())) {
                    Some(num) => cancel_reactor.borrow_mut().cancel_timer(num),
                    None => false,
                }
            })?,
        )?;
    }
    #[cfg(not(all(feature = "timers", not(target_arch = "wasm32"))))]
    {
        crate::native::define_own_prop(
            ctx,
            &host,
            "createTimer",
            Value::new_undefined(ctx.clone()),
        )?;
        crate::native::define_own_prop(
            ctx,
            &host,
            "cancelTimer",
            Value::new_undefined(ctx.clone()),
        )?;
    }
    crate::native::freeze_native(ctx, &host)?;
    let intrinsics = captured_boot_intrinsics(ctx)?;
    let harness: Object<'js> = factory.call((host, intrinsics))?;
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
fn test_active_work_ids(ctx: Ctx<'_>) -> Result<Array<'_>> {
    let array = Array::new(ctx.clone())?;
    let mut index = 0u32;
    if crate::runtime::is_job_pending(&ctx) {
        crate::native::define_own_index(&ctx, array.as_object(), index, "job")?;
        index += 1;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(state) = ctx.userdata::<VaelState>() {
        for id in state.reactor.borrow().active_refed_work_ids() {
            crate::native::define_own_index(&ctx, array.as_object(), index, id.as_str())?;
            index += 1;
        }
    }
    let _ = index;
    Ok(array)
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

/// Returns the bootstrap-captured `Symbol.dispose` value.
#[cfg(any(
    feature = "vael-html",
    feature = "vael-ssh",
    feature = "vael-crypto",
    all(not(target_arch = "wasm32"), feature = "vael-os")
))]
pub(super) fn symbol_dispose<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .symbol_dispose
        .as_ref()
        .ok_or(rquickjs::Error::Unknown)?
        .clone()
        .restore(ctx)
}

/// Returns the bootstrap-captured `Symbol.asyncDispose` value, when present.
#[cfg(feature = "vael-ssh")]
pub(super) fn symbol_async_dispose<'js>(ctx: &Ctx<'js>) -> Result<Option<Value<'js>>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .symbol_async_dispose
        .as_ref()
        .map(|val| val.clone().restore(ctx))
        .transpose()
}

/// Returns the bootstrap-captured `Symbol.iterator` value.
#[cfg(feature = "vael-html")]
pub(super) fn symbol_iterator<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .symbol_iterator
        .as_ref()
        .ok_or(rquickjs::Error::Unknown)?
        .clone()
        .restore(ctx)
}

/// Bootstrap-captured `FinalizationRegistry` handles `(ctor, register, unregister)`.
#[cfg(feature = "vael-ssh")]
pub(super) type SshFrHandles<'js> = (
    Function<'js>,
    Persistent<Function<'static>>,
    Persistent<Function<'static>>,
);

/// Returns the bootstrap-captured `FinalizationRegistry` handles for `vael:ssh`.
#[cfg(feature = "vael-ssh")]
pub(super) fn ssh_fr_handles<'js>(ctx: &Ctx<'js>) -> Result<Option<SshFrHandles<'js>>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let (Some(ctor), Some(register), Some(unregister)) = (
        state.ssh_fr_ctor.as_ref(),
        state.ssh_fr_register.as_ref(),
        state.ssh_fr_unregister.as_ref(),
    ) else {
        return Ok(None);
    };
    Ok(Some((
        ctor.clone().restore(ctx)?,
        register.clone(),
        unregister.clone(),
    )))
}

#[allow(dead_code)]
fn get_or_init_obj<'js, F>(
    ctx: &Ctx<'js>,
    slot: impl Fn(&VaelState) -> &RefCell<Option<Persistent<Object<'static>>>>,
    build: F,
) -> Result<Object<'js>>
where
    F: FnOnce(&Ctx<'js>) -> Result<Object<'js>>,
{
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = slot(&state).borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let obj = build(ctx)?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut guard = slot(&state).borrow_mut();
    if let Some(existing) = guard.as_ref() {
        return existing.clone().restore(ctx);
    }
    *guard = Some(Persistent::save(ctx, obj.clone()));
    Ok(obj)
}

#[cfg(feature = "vael-assert")]
fn ensure_assert<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = state.assert.borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let val = build_assert(ctx)?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut guard = state.assert.borrow_mut();
    if let Some(existing) = guard.as_ref() {
        return existing.clone().restore(ctx);
    }
    *guard = Some(Persistent::save(ctx, val.clone()));
    Ok(val)
}

#[cfg(feature = "vael-error")]
fn ensure_error<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    get_or_init_obj(ctx, |s| &s.error, build_error)
}

#[cfg(feature = "vael-env")]
fn ensure_env<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let in_virtual_fs = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?
        .in_virtual_fs;
    get_or_init_obj(ctx, |s| &s.env, |c| super::env::object(c, in_virtual_fs))
}

#[cfg(feature = "vael-results")]
fn ensure_results<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = state.results.borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let error_obj =
        resolve_builtin(ctx, vaeljs_builtins::error::SPECIFIER)?.and_then(|val| val.into_object());
    get_or_init_obj(
        ctx,
        |s| &s.results,
        |c| build_results(c, error_obj.as_ref()),
    )
}

#[cfg(feature = "vael-concurrency")]
fn ensure_concurrency<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = state.concurrency.borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let error_obj =
        resolve_builtin(ctx, vaeljs_builtins::error::SPECIFIER)?.and_then(|val| val.into_object());
    let results_obj = resolve_builtin(ctx, vaeljs_builtins::results::SPECIFIER)?
        .and_then(|val| val.into_object());
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    let reactor = Rc::clone(
        &ctx.userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?
            .reactor,
    );
    get_or_init_obj(
        ctx,
        |s| &s.concurrency,
        |c| {
            build_concurrency(
                c,
                error_obj.as_ref(),
                results_obj.as_ref(),
                #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
                &reactor,
            )
        },
    )
}

#[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
struct TelemetryBundle<'js> {
    #[cfg(feature = "vael-log")]
    log: Option<Object<'js>>,
    #[cfg(feature = "vael-log")]
    log_json: Option<Object<'js>>,
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    log_file: Option<Object<'js>>,
    #[cfg(feature = "vael-trace")]
    trace: Option<Object<'js>>,
    #[cfg(feature = "vael-metrics")]
    metrics: Option<Object<'js>>,
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    otel: Option<Object<'js>>,
}

#[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
fn build_telemetry<'js>(ctx: &Ctx<'js>) -> Result<TelemetryBundle<'js>> {
    let factory: Function<'js> = ctx.eval(vaeljs_builtins::telemetry::INSTALLER_SOURCE)?;
    let host = crate::native::new_null_proto_object(ctx)?;
    let (
        stdout_sink,
        stderr_sink,
        force_tty,
        locked,
        telemetry_sink,
        in_virtual_fs,
        otel_allowed,
        log_file_allowed,
    ) = {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        #[cfg(any(
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-test",
            feature = "vael-trace"
        ))]
        let stdout_sink = state.stdout.clone();
        #[cfg(not(any(
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-test",
            feature = "vael-trace"
        )))]
        let stdout_sink: Option<crate::runtime::StdoutSink> = None;
        #[cfg(any(
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-test",
            feature = "vael-trace"
        ))]
        let stderr_sink = state.stderr.clone();
        #[cfg(not(any(
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-test",
            feature = "vael-trace"
        )))]
        let stderr_sink: Option<crate::runtime::StdoutSink> = None;
        #[cfg(feature = "vael-ansi")]
        let force_tty = state.force_tty;
        #[cfg(not(feature = "vael-ansi"))]
        let force_tty: Option<bool> = None;
        let locked = state.telemetry_locked;
        let telemetry_sink = state.telemetry_sink.clone();
        let in_virtual_fs = state.in_virtual_fs;
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        let otel_allowed = state.otel_allowed;
        #[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
        let otel_allowed = false;
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        let log_file_allowed = state.log_file_allowed && !in_virtual_fs;
        #[cfg(not(all(feature = "vael-log", not(target_arch = "wasm32"))))]
        let log_file_allowed = false;
        (
            stdout_sink,
            stderr_sink,
            force_tty,
            locked,
            telemetry_sink,
            in_virtual_fs,
            otel_allowed,
            log_file_allowed,
        )
    };
    #[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
    let _ = otel_allowed;
    let _ = log_file_allowed;
    let print_out = stdout_sink.clone();
    let print_err = stderr_sink.clone();
    crate::native::define_own_prop(
        ctx,
        &host,
        "print",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, text: Opt<Value<'js>>, is_error: Opt<Value<'js>>| {
                crate::runtime::host_print(
                    &ctx,
                    print_out.as_ref(),
                    print_err.as_ref(),
                    text,
                    is_error,
                )
            },
        )?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "getEnv",
        Function::new(ctx.clone(), host_get_env)?,
    )?;
    let tty_sink = stdout_sink.clone();
    crate::native::define_own_prop(
        ctx,
        &host,
        "isStdoutTty",
        Function::new(ctx.clone(), move || -> bool {
            crate::runtime::is_stdout_tty(tty_sink.as_ref(), force_tty, in_virtual_fs)
        })?,
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "nativePromiseHooks",
        Value::new_bool(ctx.clone(), true),
    )?;
    crate::native::define_own_prop(
        ctx,
        &host,
        "hostLocked",
        Value::new_bool(ctx.clone(), locked),
    )?;
    // Native `vael:log/file` sink hooks. They are deliberately
    // absent (and `logFileSupported` is false) in virtual-fs mode
    // and whenever builtin policy blocks/overrides `vael:log/file`
    // or blocks `vael:fs`, so the JS `FileProvider` fails closed
    // with `VAEL_LOG_FILE_UNSUPPORTED` even via `vael:log`.
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    {
        crate::native::define_own_prop(
            ctx,
            &host,
            "logFileSupported",
            Value::new_bool(ctx.clone(), log_file_allowed),
        )?;
        if log_file_allowed {
            crate::native::define_own_prop(
                ctx,
                &host,
                "logFileOpen",
                Function::new(
                    ctx.clone(),
                    |ctx: Ctx<'js>, path: String, max_bytes: f64, max_files: f64, append: bool| {
                        let state = ctx
                            .userdata::<VaelState>()
                            .ok_or(rquickjs::Error::Unknown)?;
                        let opts = vaeljs_std::log_file::LogFileOptions {
                            max_bytes: if max_bytes.is_finite() && max_bytes > 0.0 {
                                max_bytes as u64
                            } else {
                                0
                            },
                            max_files: if max_files.is_finite() && max_files > 0.0 {
                                max_files as u32
                            } else {
                                0
                            },
                            append,
                        };
                        let mut table = state
                            .log_file_table
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        table
                            .open(std::path::Path::new(&path), &opts)
                            .map_err(|err| Exception::throw_type(&ctx, &err.to_string()))
                    },
                )?,
            )?;
            crate::native::define_own_prop(
                ctx,
                &host,
                "logFileWrite",
                Function::new(
                    ctx.clone(),
                    |ctx: Ctx<'js>, id: u32, line: rquickjs::String<'js>| -> Result<()> {
                        // Length is checked on the JS string's
                        // C-string view BEFORE any Rust allocation
                        // or copy of its bytes.
                        let c_line = line.to_cstring()?;
                        if c_line.len() > vaeljs_std::log_file::MAX_LOG_LINE_BYTES {
                            return Err(Exception::throw_type(
                                &ctx,
                                "log line exceeds maximum size",
                            ));
                        }
                        let line = c_line.validate()?;
                        let state = ctx
                            .userdata::<VaelState>()
                            .ok_or(rquickjs::Error::Unknown)?;
                        let mut table = state
                            .log_file_table
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        table
                            .write(id, line.as_str())
                            .map_err(|err| Exception::throw_type(&ctx, &err.to_string()))
                    },
                )?,
            )?;
            crate::native::define_own_prop(
                ctx,
                &host,
                "logFileFlush",
                Function::new(ctx.clone(), |ctx: Ctx<'js>, id: u32| -> Result<()> {
                    let state = ctx
                        .userdata::<VaelState>()
                        .ok_or(rquickjs::Error::Unknown)?;
                    let mut table = state
                        .log_file_table
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    table
                        .flush(id)
                        .map_err(|err| Exception::throw_type(&ctx, &err.to_string()))
                })?,
            )?;
            crate::native::define_own_prop(
                ctx,
                &host,
                "logFileClose",
                Function::new(ctx.clone(), |ctx: Ctx<'js>, id: u32| -> Result<()> {
                    let state = ctx
                        .userdata::<VaelState>()
                        .ok_or(rquickjs::Error::Unknown)?;
                    let mut table = state
                        .log_file_table
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    table
                        .close(id)
                        .map_err(|err| Exception::throw_type(&ctx, &err.to_string()))
                })?,
            )?;
        }
    }
    crate::native::define_own_prop(
        ctx,
        &host,
        "emitTracing",
        Function::new(
            ctx.clone(),
            |level: Opt<Value<'js>>, target: Opt<Value<'js>>, message: Opt<Value<'js>>| {
                let level = level
                    .0
                    .and_then(|v| v.as_string().and_then(|s| s.to_string().ok()))
                    .unwrap_or_else(|| "info".to_owned());
                let target = target
                    .0
                    .and_then(|v| v.as_string().and_then(|s| s.to_string().ok()))
                    .unwrap_or_default();
                let message = message
                    .0
                    .and_then(|v| v.as_string().and_then(|s| s.to_string().ok()))
                    .unwrap_or_default();
                vaeljs_builtins::telemetry::emit_tracing_event(
                    vaeljs_builtins::telemetry::TracingSeverity::parse(&level),
                    &target,
                    &message,
                );
            },
        )?,
    )?;
    if let Some(sink) = telemetry_sink {
        crate::native::define_own_prop(
            ctx,
            &host,
            "hostSink",
            Function::new(
                ctx.clone(),
                move |level: Opt<Value<'js>>, target: Opt<Value<'js>>, message: Opt<Value<'js>>| {
                    let level = level
                        .0
                        .and_then(|v| v.as_string().and_then(|s| s.to_string().ok()))
                        .unwrap_or_else(|| "info".to_owned());
                    let target = target
                        .0
                        .and_then(|v| v.as_string().and_then(|s| s.to_string().ok()))
                        .unwrap_or_default();
                    let message = message
                        .0
                        .and_then(|v| v.as_string().and_then(|s| s.to_string().ok()))
                        .unwrap_or_default();
                    sink.emit(&level, &target, &message);
                },
            )?,
        )?;
    }
    #[cfg(any(
        feature = "vael-fetch",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    ))]
    crate::native::define_own_prop(
        ctx,
        &host,
        "fetchInstrumentation",
        fetch_instrumentation_slot(ctx)?.into_value(),
    )?;
    #[cfg(feature = "node-compat")]
    crate::native::define_own_prop(
        ctx,
        &host,
        "getDiagnosticsChannelModule",
        Function::new(ctx.clone(), |ctx: Ctx<'js>| -> Result<Value<'js>> {
            match crate::node_compat::process_get_builtin(&ctx) {
                Ok(found) => found.call(("node:diagnostics_channel",)),
                Err(_) => Ok(Value::new_undefined(ctx)),
            }
        })?,
    )?;
    {
        let boot = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?
            .boot_intrinsics
            .clone()
            .restore(ctx)?;
        crate::native::define_own_prop(ctx, &host, "primordials", boot)?;
    }
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    if otel_allowed {
        crate::otel::attach_host(ctx, &host)?;
    }
    crate::native::freeze_native(ctx, &host)?;
    let promise_hooks = crate::runtime::promise_hooks_carrier(ctx)
        .map(|carrier| carrier.into_value())
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let bundle: Object<'js> = factory.call((host, promise_hooks))?;
    #[cfg(feature = "vael-log")]
    let log = bundle.get::<_, Option<Object<'js>>>("log")?;
    #[cfg(feature = "vael-log")]
    let log_json = bundle.get::<_, Option<Object<'js>>>("logJson")?;
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    let log_file = bundle.get::<_, Option<Object<'js>>>("logFile")?;
    #[cfg(feature = "vael-trace")]
    let trace = bundle.get::<_, Option<Object<'js>>>("trace")?;
    #[cfg(feature = "vael-metrics")]
    let metrics = bundle.get::<_, Option<Object<'js>>>("metrics")?;
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    let otel = bundle.get::<_, Option<Object<'js>>>("otel")?;
    Ok(TelemetryBundle {
        #[cfg(feature = "vael-log")]
        log,
        #[cfg(feature = "vael-log")]
        log_json,
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        log_file,
        #[cfg(feature = "vael-trace")]
        trace,
        #[cfg(feature = "vael-metrics")]
        metrics,
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        otel,
    })
}

#[cfg(any(
    feature = "vael-fetch",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
pub(super) fn fetch_instrumentation_slot<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    if let Some(existing) = state.telemetry_fetch_slot.borrow().as_ref() {
        return existing.clone().restore(ctx);
    }
    let slot = crate::native::new_null_proto_object(ctx)?;
    crate::native::define_own_prop(ctx, &slot, "handler", Value::new_null(ctx.clone()))?;
    *state.telemetry_fetch_slot.borrow_mut() = Some(Persistent::save(ctx, slot.clone()));
    Ok(slot)
}

#[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
fn ensure_telemetry<'js>(ctx: &Ctx<'js>) -> Result<()> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        #[cfg(feature = "vael-log")]
        if state.telemetry_log.borrow().is_some() {
            return Ok(());
        }
        #[cfg(all(not(feature = "vael-log"), feature = "vael-trace"))]
        if state.telemetry_trace.borrow().is_some() {
            return Ok(());
        }
        #[cfg(all(
            not(any(feature = "vael-log", feature = "vael-trace")),
            feature = "vael-metrics"
        ))]
        if state.telemetry_metrics.borrow().is_some() {
            return Ok(());
        }
    }
    let bundle = build_telemetry(ctx)?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    #[cfg(feature = "vael-log")]
    if let Some(obj) = bundle.log {
        *state.telemetry_log.borrow_mut() = Some(Persistent::save(ctx, obj));
    }
    #[cfg(feature = "vael-log")]
    if let Some(obj) = bundle.log_json {
        *state.telemetry_log_json.borrow_mut() = Some(Persistent::save(ctx, obj));
    }
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    if let Some(obj) = bundle.log_file {
        *state.telemetry_log_file.borrow_mut() = Some(Persistent::save(ctx, obj));
    }
    #[cfg(feature = "vael-trace")]
    if let Some(obj) = bundle.trace {
        *state.telemetry_trace.borrow_mut() = Some(Persistent::save(ctx, obj));
    }
    #[cfg(feature = "vael-metrics")]
    if let Some(obj) = bundle.metrics {
        *state.telemetry_metrics.borrow_mut() = Some(Persistent::save(ctx, obj));
    }
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    if let Some(obj) = bundle.otel {
        *state.telemetry_otel.borrow_mut() = Some(Persistent::save(ctx, obj));
    }
    Ok(())
}

#[cfg(feature = "vael-resilience")]
fn ensure_resilience<'js>(ctx: &Ctx<'js>, http: bool) -> Result<Object<'js>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let slot = if http {
            &state.resilience_http
        } else {
            &state.resilience
        };
        if let Some(existing) = slot.borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let error_obj =
        resolve_builtin(ctx, vaeljs_builtins::error::SPECIFIER)?.and_then(|val| val.into_object());
    let results_obj = resolve_builtin(ctx, vaeljs_builtins::results::SPECIFIER)?
        .and_then(|val| val.into_object());
    let concurrency_obj = resolve_builtin(ctx, vaeljs_builtins::concurrency::SPECIFIER)?
        .and_then(|val| val.into_object());
    let objs = build_resilience(
        ctx,
        error_obj.as_ref(),
        results_obj.as_ref(),
        concurrency_obj.as_ref(),
    )?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.resilience.borrow_mut() = Some(Persistent::save(ctx, objs.resilience.clone()));
    *state.resilience_http.borrow_mut() = Some(Persistent::save(ctx, objs.http.clone()));
    Ok(if http { objs.http } else { objs.resilience })
}

#[cfg(feature = "vael-fmt")]
fn ensure_fmt<'js>(ctx: &Ctx<'js>, name: &str) -> Result<Option<Object<'js>>> {
    let pick = |state: &VaelState| -> Option<Result<Object<'js>>> {
        let slot = match name {
            vaeljs_builtins::fmt::SPECIFIER => &state.fmt,
            vaeljs_builtins::fmt::BYTES_SPECIFIER => &state.fmt_bytes,
            vaeljs_builtins::fmt::DURATION_SPECIFIER => &state.fmt_duration,
            vaeljs_builtins::fmt::INSPECT_SPECIFIER => &state.fmt_inspect,
            vaeljs_builtins::fmt::PRINTF_SPECIFIER => &state.fmt_printf,
            vaeljs_builtins::fmt::STRIP_ANSI_CODE_SPECIFIER => &state.fmt_strip_ansi_code,
            _ => return None,
        };
        slot.borrow().as_ref().map(|obj| obj.clone().restore(ctx))
    };
    let (stdout, stderr, force_tty, in_virtual_fs) = {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(res) = pick(&state) {
            return res.map(Some);
        }
        if !matches!(
            name,
            vaeljs_builtins::fmt::SPECIFIER
                | vaeljs_builtins::fmt::BYTES_SPECIFIER
                | vaeljs_builtins::fmt::DURATION_SPECIFIER
                | vaeljs_builtins::fmt::INSPECT_SPECIFIER
                | vaeljs_builtins::fmt::PRINTF_SPECIFIER
                | vaeljs_builtins::fmt::STRIP_ANSI_CODE_SPECIFIER
        ) {
            return Ok(None);
        }
        (
            state.stdout.clone(),
            state.stderr.clone(),
            state.force_tty,
            state.in_virtual_fs,
        )
    };
    let fmt_objects = build_fmt(
        ctx,
        stdout.as_ref(),
        stderr.as_ref(),
        force_tty,
        in_virtual_fs,
    )?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.fmt.borrow_mut() = Some(Persistent::save(ctx, fmt_objects.fmt));
    *state.fmt_bytes.borrow_mut() = Some(Persistent::save(ctx, fmt_objects.bytes));
    *state.fmt_duration.borrow_mut() = Some(Persistent::save(ctx, fmt_objects.duration));
    *state.fmt_inspect.borrow_mut() = Some(Persistent::save(ctx, fmt_objects.inspect));
    *state.fmt_printf.borrow_mut() = Some(Persistent::save(ctx, fmt_objects.printf));
    *state.fmt_strip_ansi_code.borrow_mut() =
        Some(Persistent::save(ctx, fmt_objects.strip_ansi_code));
    pick(&state).transpose()
}

#[cfg(feature = "vael-crypto")]
fn ensure_crypto<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = state.crypto.borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let cipher_proto = super::crypto::build_cipher_proto(ctx)?;
    let hash_proto = super::crypto::build_hash_proto(ctx)?;
    let cipher_gc = super::crypto::init_slot_gc(ctx, super::crypto::GcSlotKind::Cipher)?;
    let hash_gc = super::crypto::init_slot_gc(ctx, super::crypto::GcSlotKind::Hash)?;
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        *state.cipher_proto.borrow_mut() = Some(Persistent::save(ctx, cipher_proto));
        *state.hash_proto.borrow_mut() = Some(Persistent::save(ctx, hash_proto));
        *state.cipher_gc.borrow_mut() = cipher_gc;
        *state.hash_gc.borrow_mut() = hash_gc;
    }
    get_or_init_obj(ctx, |s| &s.crypto, super::crypto::object)
}

#[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
fn ensure_db<'js>(ctx: &Ctx<'js>, migrate: bool) -> Result<Option<Object<'js>>> {
    let in_virtual_fs = {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if state.in_virtual_fs {
            return Ok(None);
        }
        let slot = if migrate {
            &state.db_migrate
        } else {
            &state.db
        };
        if let Some(existing) = slot.borrow().as_ref() {
            return Ok(Some(existing.clone().restore(ctx)?));
        }
        state.in_virtual_fs
    };
    let _ = in_virtual_fs;
    let (db_obj, db_migrate_obj) = crate::db::install_modules(ctx)?;
    freeze(ctx, &db_obj)?;
    freeze(ctx, &db_migrate_obj)?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.db.borrow_mut() = Some(Persistent::save(ctx, db_obj.clone()));
    *state.db_migrate.borrow_mut() = Some(Persistent::save(ctx, db_migrate_obj.clone()));
    Ok(Some(if migrate { db_migrate_obj } else { db_obj }))
}

#[cfg(feature = "vael-html")]
fn ensure_html<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = state.html.borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let html_init = super::html::init(ctx)?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.html_doc_proto.borrow_mut() = Some(html_init.doc_proto);
    *state.html_elem_proto.borrow_mut() = Some(html_init.elem_proto);
    *state.html_class_list_proto.borrow_mut() = Some(html_init.class_list_proto);
    *state.html_error_factory.borrow_mut() = Some(html_init.error_factory);
    *state.html.borrow_mut() = Some(Persistent::save(ctx, html_init.module.clone()));
    Ok(html_init.module)
}

#[cfg(feature = "vael-ssh")]
fn ensure_ssh<'js>(ctx: &Ctx<'js>) -> Result<Option<Object<'js>>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if state.in_virtual_fs {
            return Ok(None);
        }
        if let Some(existing) = state.ssh.borrow().as_ref() {
            return Ok(Some(existing.clone().restore(ctx)?));
        }
    }
    let ssh_conn_proto = super::ssh::connection_proto(ctx)?;
    let ssh_gc = super::ssh::init_gc_registry(ctx)?;
    let ssh = super::ssh::object(ctx)?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.ssh_conn_proto.borrow_mut() = Some(Persistent::save(ctx, ssh_conn_proto));
    *state.ssh_gc.borrow_mut() = ssh_gc;
    *state.ssh.borrow_mut() = Some(Persistent::save(ctx, ssh.clone()));
    Ok(Some(ssh))
}

#[cfg(feature = "vael-template")]
fn ensure_template<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = state.template.borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let template_proto = super::template::build_template_proto(ctx)?;
    let template_set_proto = super::template::build_template_set_proto(ctx)?;
    let template = super::template::object(ctx)?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.template_proto.borrow_mut() = Some(Persistent::save(ctx, template_proto));
    *state.template_set_proto.borrow_mut() = Some(Persistent::save(ctx, template_set_proto));
    *state.template.borrow_mut() = Some(Persistent::save(ctx, template.clone()));
    Ok(template)
}

#[cfg(feature = "vael-test")]
fn ensure_test<'js>(ctx: &Ctx<'js>) -> Result<(Object<'js>, Function<'js>)> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let (Some(test), Some(ensure)) = (
            state.test.borrow().as_ref(),
            state.test_ensure_handler.borrow().as_ref(),
        ) {
            return Ok((test.clone().restore(ctx)?, ensure.clone().restore(ctx)?));
        }
    }
    let (stdout, stderr, rejections, reactor) = {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        (
            state.stdout.clone(),
            state.stderr.clone(),
            Rc::clone(&state.rejections),
            Rc::clone(&state.reactor),
        )
    };
    let _ = &reactor;
    let (test_module, test_ensure_handler) = build_test(
        ctx,
        stdout.as_ref(),
        stderr.as_ref(),
        &rejections,
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        &reactor,
    )?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.test.borrow_mut() = Some(Persistent::save(ctx, test_module.clone()));
    *state.test_ensure_handler.borrow_mut() =
        Some(Persistent::save(ctx, test_ensure_handler.clone()));
    Ok((test_module, test_ensure_handler))
}

#[cfg(feature = "vael-uuid")]
fn ensure_uuid<'js>(ctx: &Ctx<'js>, variant: u8) -> Result<Object<'js>> {
    {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let slot = match variant {
            0 => &state.uuid,
            4 => &state.uuid_v4,
            _ => &state.uuid_v7,
        };
        if let Some(existing) = slot.borrow().as_ref() {
            return existing.clone().restore(ctx);
        }
    }
    let uuid_objects = super::uuid::objects(ctx)?;
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    *state.uuid.borrow_mut() = Some(Persistent::save(ctx, uuid_objects.uuid.clone()));
    *state.uuid_v4.borrow_mut() = Some(Persistent::save(ctx, uuid_objects.v4.clone()));
    *state.uuid_v7.borrow_mut() = Some(Persistent::save(ctx, uuid_objects.v7.clone()));
    Ok(match variant {
        0 => uuid_objects.uuid,
        4 => uuid_objects.v4,
        _ => uuid_objects.v7,
    })
}

#[cfg(feature = "vael-chars")]
fn ensure_chars<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    get_or_init_obj(ctx, |s| &s.chars, super::chars::object)
}

/// Resolves and lazily builds a built-in `vael:*` module by canonical specifier.
pub(super) fn resolve_builtin<'js>(ctx: &Ctx<'js>, name: &str) -> Result<Option<Value<'js>>> {
    let in_virtual_fs = {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let blocked = state.blocked_builtins.borrow();
        let blocked_iter = || blocked.iter().map(String::as_str);
        if vaeljs_module_policy::is_builtin_blocked(name, blocked_iter())
            || super::loader::resolve_vael_builtin(name)
                .is_some_and(|c| vaeljs_module_policy::is_builtin_blocked(c, blocked_iter()))
        {
            return Ok(None);
        }
        drop(blocked);
        if let Some(host_obj) = state.host_modules.borrow().get(name) {
            return Ok(Some(host_obj.clone().restore(ctx)?.into_value()));
        }
        #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
        if name == vaeljs_builtins::stdio::SPECIFIER {
            return Ok(Some(state.stdio.clone().restore(ctx)?.into_value()));
        }
        state.in_virtual_fs
    };
    let _ = in_virtual_fs;

    #[cfg(feature = "vael-ansi")]
    if name == vaeljs_builtins::ansi::SPECIFIER {
        let (stdout, force_tty) = {
            let state = ctx
                .userdata::<VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            (state.stdout.clone(), state.force_tty)
        };
        let obj = get_or_init_obj(
            ctx,
            |s| &s.ansi,
            |c| build_ansi(c, stdout.as_ref(), force_tty, in_virtual_fs),
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-archive")]
    if name == super::archive::SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.archive, super::archive::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
    if name == super::s3::SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.s3, super::s3::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-keepass", not(target_arch = "wasm32")))]
    if name == super::keepass::SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.keepass, super::keepass::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-assert")]
    if name == vaeljs_builtins::assert::SPECIFIER {
        return Ok(Some(ensure_assert(ctx)?));
    }
    #[cfg(feature = "vael-chars")]
    if name == vaeljs_builtins::chars::SPECIFIER {
        return Ok(Some(ensure_chars(ctx)?.into_value()));
    }
    #[cfg(feature = "vael-concurrency")]
    if name == vaeljs_builtins::concurrency::SPECIFIER {
        return Ok(Some(ensure_concurrency(ctx)?.into_value()));
    }
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::telemetry::LOG_FILE_SPECIFIER {
        ensure_telemetry(ctx)?;
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = state.telemetry_log_file.borrow().as_ref() {
            return Ok(Some(existing.clone().restore(ctx)?.into_value()));
        }
        return Ok(None);
    }
    #[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
    if name == vaeljs_builtins::telemetry::LOG_SPECIFIER
        || name == vaeljs_builtins::telemetry::LOG_JSON_SPECIFIER
        || name == vaeljs_builtins::telemetry::TRACE_SPECIFIER
        || name == vaeljs_builtins::telemetry::METRICS_SPECIFIER
    {
        ensure_telemetry(ctx)?;
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        #[cfg(feature = "vael-log")]
        if name == vaeljs_builtins::telemetry::LOG_SPECIFIER
            && let Some(existing) = state.telemetry_log.borrow().as_ref()
        {
            return Ok(Some(existing.clone().restore(ctx)?.into_value()));
        }
        #[cfg(feature = "vael-log")]
        if name == vaeljs_builtins::telemetry::LOG_JSON_SPECIFIER
            && let Some(existing) = state.telemetry_log_json.borrow().as_ref()
        {
            return Ok(Some(existing.clone().restore(ctx)?.into_value()));
        }
        #[cfg(feature = "vael-trace")]
        if name == vaeljs_builtins::telemetry::TRACE_SPECIFIER
            && let Some(existing) = state.telemetry_trace.borrow().as_ref()
        {
            return Ok(Some(existing.clone().restore(ctx)?.into_value()));
        }
        #[cfg(feature = "vael-metrics")]
        if name == vaeljs_builtins::telemetry::METRICS_SPECIFIER
            && let Some(existing) = state.telemetry_metrics.borrow().as_ref()
        {
            return Ok(Some(existing.clone().restore(ctx)?.into_value()));
        }
        return Ok(None);
    }
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::telemetry::OTEL_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        {
            let state = ctx
                .userdata::<VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            if !state.otel_allowed {
                return Ok(None);
            }
        }
        ensure_telemetry(ctx)?;
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if let Some(existing) = state.telemetry_otel.borrow().as_ref() {
            return Ok(Some(existing.clone().restore(ctx)?.into_value()));
        }
        return Ok(None);
    }
    #[cfg(feature = "vael-console")]
    if name == vaeljs_builtins::console::SPECIFIER {
        let state = ctx
            .userdata::<VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        return Ok(match state.console.as_ref() {
            Some(console) => Some(console.clone().restore(ctx)?.into_value()),
            None => None,
        });
    }
    #[cfg(feature = "vael-crypto")]
    if name == super::crypto::SPECIFIER {
        return Ok(Some(ensure_crypto(ctx)?.into_value()));
    }
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::db::SPECIFIER {
        return Ok(ensure_db(ctx, false)?.map(Object::into_value));
    }
    #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
    if name == vaeljs_builtins::db::MIGRATE_SPECIFIER {
        return Ok(ensure_db(ctx, true)?.map(Object::into_value));
    }
    #[cfg(feature = "vael-config")]
    if name == super::config::SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.config, super::config::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-config")]
    if name == super::config::DOTENV_SPECIFIER
        || name == super::config::ENV_SPECIFIER
        || name == super::config::JSON_SPECIFIER
        || name == super::config::JSONC_SPECIFIER
        || name == super::config::MAP_SPECIFIER
        || name == super::config::TOML_SPECIFIER
        || name == super::config::YAML_SPECIFIER
    {
        // Ensure the main object exists first so subpath functions keep
        // exact identity with `vael:config`.
        let _main = get_or_init_obj(ctx, |s| &s.config, super::config::object)?;
        if name == super::config::DOTENV_SPECIFIER {
            let obj = get_or_init_obj(
                ctx,
                |s| &s.config_dotenv,
                |c| super::config::subpath_object(c, "dotenvFile"),
            )?;
            return Ok(Some(obj.into_value()));
        }
        if name == super::config::ENV_SPECIFIER {
            let obj = get_or_init_obj(
                ctx,
                |s| &s.config_env,
                |c| super::config::subpath_object(c, "env"),
            )?;
            return Ok(Some(obj.into_value()));
        }
        if name == super::config::JSON_SPECIFIER {
            let obj = get_or_init_obj(
                ctx,
                |s| &s.config_json,
                |c| super::config::subpath_object(c, "jsonFile"),
            )?;
            return Ok(Some(obj.into_value()));
        }
        if name == super::config::JSONC_SPECIFIER {
            let obj = get_or_init_obj(
                ctx,
                |s| &s.config_jsonc,
                |c| super::config::subpath_object(c, "jsoncFile"),
            )?;
            return Ok(Some(obj.into_value()));
        }
        if name == super::config::MAP_SPECIFIER {
            let obj = get_or_init_obj(
                ctx,
                |s| &s.config_map,
                |c| super::config::subpath_object(c, "map"),
            )?;
            return Ok(Some(obj.into_value()));
        }
        if name == super::config::TOML_SPECIFIER {
            let obj = get_or_init_obj(
                ctx,
                |s| &s.config_toml,
                |c| super::config::subpath_object(c, "tomlFile"),
            )?;
            return Ok(Some(obj.into_value()));
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.config_yaml,
            |c| super::config::subpath_object(c, "yamlFile"),
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    ))]
    if name == super::config::KEEPASS_SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.config_keepass, super::config::keepass_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-dotenv")]
    if name == super::dotenv::SPECIFIER {
        {
            let state = ctx
                .userdata::<VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            if let Some(existing) = state.dotenv.borrow().as_ref() {
                return Ok(Some(existing.clone().restore(ctx)?.into_value()));
            }
        }
        #[cfg(feature = "vael-env")]
        let env_obj =
            resolve_builtin(ctx, super::env::SPECIFIER)?.and_then(|val| val.into_object());
        #[cfg(not(feature = "vael-env"))]
        let env_obj: Option<Object<'js>> = None;
        let obj = get_or_init_obj(
            ctx,
            |s| &s.dotenv,
            |c| super::dotenv::object(c, env_obj.as_ref()),
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-env")]
    if name == super::env::SPECIFIER {
        return Ok(Some(ensure_env(ctx)?.into_value()));
    }
    #[cfg(feature = "vael-error")]
    if name == vaeljs_builtins::error::SPECIFIER {
        return Ok(Some(ensure_error(ctx)?.into_value()));
    }
    #[cfg(feature = "vael-exec")]
    if name == super::exec::SPECIFIER
        || (!cfg!(target_arch = "wasm32")
            && matches!(
                name,
                "vael:exec/script"
                    | "vael:exec/sh"
                    | "vael:exec/bash"
                    | "vael:exec/pwsh"
                    | "vael:exec/powershell"
                    | "vael:exec/cmd"
                    | "vael:exec/python"
                    | "vael:exec/uv"
                    | "vael:exec/node"
                    | "vael:exec/deno"
                    | "vael:exec/bun"
                    | "vael:exec/go"
                    | "vael:exec/dotnet"
                    | "vael:exec/ruby"
            ))
    {
        if in_virtual_fs {
            return Ok(None);
        }
        let exec_locks = Rc::clone(
            &ctx.userdata::<VaelState>()
                .ok_or(rquickjs::Error::Unknown)?
                .exec_locks,
        );
        // `exec` state caches the whole group bag ({exec, script, runners})
        // built by one factory evaluation so classes are shared.
        let bag = get_or_init_obj(ctx, |s| &s.exec, |c| super::exec::object(c, &exec_locks))?;
        if name == super::exec::SPECIFIER {
            let sub: Object<'js> = bag.get("exec")?;
            return Ok(Some(sub.into_value()));
        }
        if name == "vael:exec/script" {
            let sub: Object<'js> = bag.get("script")?;
            return Ok(Some(sub.into_value()));
        }
        let runner_name = name.strip_prefix("vael:exec/").unwrap_or(name);
        let runners: Object<'js> = bag.get("runners")?;
        let sub: Object<'js> = runners.get(runner_name)?;
        return Ok(Some(sub.into_value()));
    }
    #[cfg(feature = "vael-fetch")]
    if name == super::fetch::SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.fetch, super::fetch::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-fmt")]
    if let Some(fmt_obj) = ensure_fmt(ctx, name)? {
        return Ok(Some(fmt_obj.into_value()));
    }
    #[cfg(feature = "virtual-fs")]
    if in_virtual_fs && name == super::virtual_fs::SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.virtual_fs_obj, super::virtual_fs::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-fs")]
    if name == vaeljs_std::fs::SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.fs, super::fs::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-fs")]
    if name == super::fs_acl::SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.fs_acl, super::fs_acl::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-html")]
    if name == super::html::SPECIFIER {
        return Ok(Some(ensure_html(ctx)?.into_value()));
    }
    #[cfg(feature = "vael-os")]
    if name == super::os::SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.os, super::os::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-os")]
    if name == super::os::DIRS_SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.os_dirs, super::os::dirs_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::RELEASE_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.os_release, super::os::release_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::USER_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.os_user, super::os::user_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::SIGNALS_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.os_signals, super::os::signals_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::SYSINFO_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.os_sysinfo, super::os::sysinfo_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
    if name == super::os::PROC_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.os_proc, super::os::proc_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-path")]
    if name == vaeljs_builtins::path::SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.path, build_path)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-resilience")]
    if name == vaeljs_builtins::resilience::SPECIFIER {
        return Ok(Some(ensure_resilience(ctx, false)?.into_value()));
    }
    #[cfg(feature = "vael-resilience")]
    if name == vaeljs_builtins::resilience::HTTP_SPECIFIER {
        return Ok(Some(ensure_resilience(ctx, true)?.into_value()));
    }
    #[cfg(feature = "vael-results")]
    if name == vaeljs_builtins::results::SPECIFIER {
        return Ok(Some(ensure_results(ctx)?.into_value()));
    }
    #[cfg(feature = "vael-slices")]
    if name == vaeljs_builtins::slices::SPECIFIER {
        {
            let state = ctx
                .userdata::<VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            if let Some(existing) = state.slices.borrow().as_ref() {
                return Ok(Some(existing.clone().restore(ctx)?.into_value()));
            }
        }
        let chars_obj = resolve_builtin(ctx, vaeljs_builtins::chars::SPECIFIER)?
            .and_then(|val| val.into_object());
        let obj = get_or_init_obj(ctx, |s| &s.slices, |c| build_slices(c, chars_obj.as_ref()))?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-ssh", not(target_arch = "wasm32")))]
    if name == vaeljs_std::ssh::SPECIFIER {
        return Ok(ensure_ssh(ctx)?.map(Object::into_value));
    }
    #[cfg(feature = "vael-strings")]
    if name == vaeljs_builtins::strings::SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.strings, super::strings::object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(feature = "vael-template")]
    if name == super::template::SPECIFIER {
        return Ok(Some(ensure_template(ctx)?.into_value()));
    }
    #[cfg(feature = "vael-test")]
    if name == vaeljs_builtins::test::SPECIFIER {
        let (test, ensure) = ensure_test(ctx)?;
        let _: Value<'js> = ensure.call(())?;
        return Ok(Some(test.into_value()));
    }
    #[cfg(feature = "vael-uuid")]
    if name == vaeljs_builtins::uuid::SPECIFIER {
        return Ok(Some(ensure_uuid(ctx, 0)?.into_value()));
    }
    #[cfg(feature = "vael-uuid")]
    if name == vaeljs_builtins::uuid::V4_SPECIFIER {
        return Ok(Some(ensure_uuid(ctx, 4)?.into_value()));
    }
    #[cfg(feature = "vael-uuid")]
    if name == vaeljs_builtins::uuid::V7_SPECIFIER {
        return Ok(Some(ensure_uuid(ctx, 7)?.into_value()));
    }
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    if name == super::platform_os::darwin_plist::PLIST_SPECIFIER {
        let obj = get_or_init_obj(
            ctx,
            |s| &s.darwin_plist,
            super::platform_os::darwin_plist::plist_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if name == super::platform_os::darwin::KEYCHAIN_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.darwin_keychain,
            super::platform_os::darwin::keychain_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
    if name == super::platform_os::darwin::LAUNCHD_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.darwin_launchd,
            super::platform_os::darwin::launchd_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if name == super::platform_os::freebsd::JAILS_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.freebsd_jails,
            super::platform_os::freebsd::jails_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
    if name == super::platform_os::freebsd::RC_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.freebsd_rc,
            super::platform_os::freebsd::rc_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == super::platform_os::linux::KEYRING_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.linux_keyring,
            super::platform_os::linux::keyring_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == super::platform_os::linux::LIBSECRET_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.linux_libsecret,
            super::platform_os::linux::libsecret_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == super::platform_os::linux::MOUNTS_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.linux_mounts,
            super::platform_os::linux::mounts_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
    if name == super::platform_os::linux::SYSTEMD_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.linux_systemd,
            super::platform_os::linux::systemd_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    if name == super::platform_os::os_facades::KEYRING_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.os_keyring,
            super::platform_os::os_facades::keyring_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
    if name == super::platform_os::os_facades::SERVICE_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.os_service,
            super::platform_os::os_facades::service_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == super::platform_os::unix::RLIMIT_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.unix_rlimit,
            super::platform_os::unix::rlimit_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == super::platform_os::unix::SIGNALS_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(
            ctx,
            |s| &s.unix_signals,
            super::platform_os::unix::signals_object,
        )?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
    if name == super::platform_os::unix::USER_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.unix_user, super::platform_os::unix::user_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    if name == super::win32::PE_SPECIFIER {
        let obj = get_or_init_obj(ctx, |s| &s.win32_pe, super::win32::pe_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::CRED_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.win32_cred, super::win32::cred_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::REGISTRY_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.win32_registry, super::win32::registry_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::ENV_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.win32_env, super::win32::env_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::ACCOUNTS_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.win32_accounts, super::win32::accounts_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::SHORTCUT_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.win32_shortcut, super::win32::shortcut_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::SERVICE_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.win32_service, super::win32::service_object)?;
        return Ok(Some(obj.into_value()));
    }
    #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
    if name == super::win32::SCHEDULER_SPECIFIER {
        if in_virtual_fs {
            return Ok(None);
        }
        let obj = get_or_init_obj(ctx, |s| &s.win32_scheduler, super::win32::scheduler_object)?;
        return Ok(Some(obj.into_value()));
    }
    Ok(None)
}

fn export_object_props<'js>(
    exports: &rquickjs::module::Exports<'js>,
    object: Object<'js>,
    names: &[&str],
    export_default: bool,
) -> Result<()> {
    for name in names {
        let value: Value<'js> = object.get(*name)?;
        exports.export(*name, value)?;
    }
    if export_default {
        exports.export("default", object)?;
    }
    Ok(())
}

/// Evaluates a native `vael:*` `ModuleDef` using lazy module initialization.
#[allow(dead_code)]
pub(super) fn export_builtin<'js>(
    ctx: &Ctx<'js>,
    exports: &rquickjs::module::Exports<'js>,
    specifier: &str,
    names: &[&str],
    export_default: bool,
) -> Result<()> {
    let Some(val) = resolve_builtin(ctx, specifier)? else {
        return Err(rquickjs::Error::Unknown);
    };
    let object = Object::from_value(val)?;
    export_object_props(exports, object, names, export_default)
}

/// Evaluates a native `vael:*` `ModuleDef` throwing a ReferenceError when disabled.
#[allow(dead_code)]
pub(super) fn export_builtin_ref<'js>(
    ctx: &Ctx<'js>,
    exports: &rquickjs::module::Exports<'js>,
    specifier: &str,
    names: &[&str],
) -> Result<()> {
    let Some(val) = resolve_builtin(ctx, specifier)? else {
        return Err(Exception::throw_reference(
            ctx,
            &format!("`{specifier}` is not available in this runtime"),
        ));
    };
    let object = Object::from_value(val)?;
    export_object_props(exports, object, names, false)
}

/// Evaluates a platform `vael:*` `ModuleDef` throwing `VAEL_UNSUPPORTED_PLATFORM` when unavailable.
#[cfg_attr(
    all(
        not(any(feature = "vael-darwin", feature = "vael-darwin-plist")),
        not(any(feature = "vael-win32", feature = "vael-win32-pe")),
        not(all(
            not(target_arch = "wasm32"),
            any(
                feature = "vael-unix",
                feature = "vael-linux",
                feature = "vael-freebsd",
                feature = "vael-os-facades"
            )
        ))
    ),
    allow(dead_code)
)]
pub(super) fn export_platform_builtin<'js>(
    ctx: &Ctx<'js>,
    exports: &rquickjs::module::Exports<'js>,
    specifier: &str,
    names: &[&str],
) -> Result<()> {
    let Some(val) = resolve_builtin(ctx, specifier)? else {
        return Err(crate::native::throw_coded_error(
            ctx,
            None,
            "VAEL_UNSUPPORTED_PLATFORM",
            &format!("module {specifier} is unavailable in this sandbox"),
        ));
    };
    let object = Object::from_value(val)?;
    export_object_props(exports, object, names, false)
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
    #[cfg(feature = "node-compat")]
    if name.starts_with("node:") {
        let listed = ctx
            .userdata::<VaelState>()
            .is_some_and(|state| state.list_entries.borrow().iter().any(|spec| spec == &name));
        if listed {
            return crate::node_compat::process_get_builtin(&ctx)?.call((name,));
        }
        return Ok(Value::new_undefined(ctx));
    }
    Ok(resolve_builtin(&ctx, &name)?.unwrap_or_else(|| Value::new_undefined(ctx.clone())))
}

/// Adds the same enabled specifiers as the Node loader, without running lazy factories.
#[cfg(feature = "node-compat")]
pub(super) fn register_node_builtins(ctx: &Ctx<'_>) -> Result<()> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.list_entries.borrow_mut().extend(
        vaeljs_node_core::canonical::SUPPORTED_LITE_NODE_MODULES
            .iter()
            .filter(|spec| crate::node_compat::resolve_specifier(spec).is_some())
            .map(ToString::to_string),
    );
    rebuild_builtin_list(ctx, &state)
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
    #[cfg(feature = "vael-config")]
    specs.push(super::config::SPECIFIER);
    #[cfg(feature = "vael-config")]
    specs.push(super::config::DOTENV_SPECIFIER);
    #[cfg(feature = "vael-config")]
    specs.push(super::config::ENV_SPECIFIER);
    #[cfg(feature = "vael-config")]
    specs.push(super::config::JSON_SPECIFIER);
    #[cfg(feature = "vael-config")]
    specs.push(super::config::JSONC_SPECIFIER);
    #[cfg(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    ))]
    specs.push(super::config::KEEPASS_SPECIFIER);
    #[cfg(feature = "vael-config")]
    specs.push(super::config::MAP_SPECIFIER);
    #[cfg(feature = "vael-config")]
    specs.push(super::config::TOML_SPECIFIER);
    #[cfg(feature = "vael-config")]
    specs.push(super::config::YAML_SPECIFIER);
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
    #[cfg(feature = "vael-error")]
    specs.push(vaeljs_builtins::error::SPECIFIER);
    #[cfg(feature = "vael-exec")]
    if !in_virtual_fs {
        specs.push(super::exec::SPECIFIER);
        #[cfg(not(target_arch = "wasm32"))]
        {
            specs.push(super::exec::SCRIPT_SPECIFIER);
            for runner_spec in super::exec::RUNNER_SPECIFIERS {
                specs.push(runner_spec);
            }
        }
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
    #[cfg(feature = "vael-log")]
    specs.push(vaeljs_builtins::telemetry::LOG_SPECIFIER);
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    specs.push(vaeljs_builtins::telemetry::LOG_FILE_SPECIFIER);
    #[cfg(feature = "vael-log")]
    specs.push(vaeljs_builtins::telemetry::LOG_JSON_SPECIFIER);
    #[cfg(feature = "vael-metrics")]
    specs.push(vaeljs_builtins::telemetry::METRICS_SPECIFIER);
    #[cfg(feature = "vael-os")]
    {
        specs.push(super::os::SPECIFIER);
        specs.push(super::os::DIRS_SPECIFIER);
        #[cfg(feature = "vael-env")]
        specs.push(super::env::SPECIFIER);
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
    #[cfg(all(feature = "vael-env", not(feature = "vael-os")))]
    specs.push(super::env::SPECIFIER);
    #[cfg(all(
        feature = "vael-os-facades",
        not(feature = "vael-os"),
        not(target_arch = "wasm32")
    ))]
    if !in_virtual_fs {
        specs.push(super::platform_os::os_facades::KEYRING_SPECIFIER);
        specs.push(super::platform_os::os_facades::SERVICE_SPECIFIER);
    }
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(vaeljs_builtins::telemetry::OTEL_SPECIFIER);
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
    #[cfg(all(feature = "vael-s3", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(super::s3::SPECIFIER);
    }
    #[cfg(feature = "vael-slices")]
    specs.push(vaeljs_builtins::slices::SPECIFIER);
    #[cfg(all(feature = "vael-ssh", not(target_arch = "wasm32")))]
    if !in_virtual_fs {
        specs.push(vaeljs_std::ssh::SPECIFIER);
    }
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    specs.push(vaeljs_builtins::stdio::SPECIFIER);
    #[cfg(feature = "vael-strings")]
    specs.push(vaeljs_builtins::strings::SPECIFIER);
    #[cfg(feature = "vael-template")]
    specs.push(super::template::SPECIFIER);
    #[cfg(feature = "vael-test")]
    specs.push(vaeljs_builtins::test::SPECIFIER);
    #[cfg(feature = "vael-trace")]
    specs.push(vaeljs_builtins::telemetry::TRACE_SPECIFIER);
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
        feature = "vael-s3",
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
        crate::native::define_own_prop(ctx, &snapshot, &key, val)?;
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
        rebuild_builtin_list(ctx, &state)?;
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
    }
    let before = entries.len();
    entries.retain(|existing| {
        let canonical = {
            #[cfg(feature = "node-compat")]
            {
                crate::node_compat::resolve_specifier(existing).unwrap_or(existing.as_str())
            }
            #[cfg(not(feature = "node-compat"))]
            {
                existing.as_str()
            }
        };
        !vaeljs_module_policy::is_builtin_blocked(canonical, blocked_set.iter().map(String::as_str))
    });
    if entries.len() != before {
        changed = true;
    }
    drop(blocked_set);
    drop(entries);
    if changed {
        rebuild_builtin_list(ctx, &state)?;
    }
    Ok(())
}

fn rebuild_builtin_list(ctx: &Ctx<'_>, state: &VaelState) -> Result<()> {
    let next_list = Array::new(ctx.clone())?;
    for (idx, item) in state.list_entries.borrow().iter().enumerate() {
        next_list.set(idx, item.as_str())?;
    }
    freeze(ctx, next_list.as_object())?;
    *state.list.borrow_mut() = Persistent::save(ctx, next_list);
    Ok(())
}

/// Returns the frozen canonical module list.
fn get_builtin_list<'js>(ctx: Ctx<'js>) -> Result<Value<'js>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    Ok(state.list.borrow().clone().restore(&ctx)?.into_value())
}

fn freeze_with<'js>(
    ctx: &Ctx<'js>,
    freeze_fn: &Persistent<Function<'static>>,
    object: &Object<'js>,
) -> Result<()> {
    let freeze = freeze_fn.clone().restore(ctx)?;
    let _: Value<'js> = freeze.call((object.clone(),))?;
    Ok(())
}

/// Freezes an object with the realm's `Object.freeze` intrinsic.
///
/// This is a native call to a language intrinsic, not an ECMAScript module
/// implementation. The intrinsic was captured at installation time; replacing
/// `Object.freeze` later cannot change the result.
pub(super) fn freeze<'js>(ctx: &Ctx<'js>, object: &Object<'js>) -> Result<()> {
    let freeze_fn = ctx
        .userdata::<VaelState>()
        .map(|state| state.object_freeze.clone());
    if let Some(freeze_fn) = freeze_fn {
        return freeze_with(ctx, &freeze_fn, object);
    }
    let object_constructor: Object<'js> = ctx.globals().get("Object")?;
    let freeze: Function<'js> = object_constructor.get("freeze")?;
    let _: Value<'js> = freeze.call((object.clone(),))?;
    Ok(())
}

/// Returns the bootstrap-captured `Object.freeze` intrinsic function.
#[allow(dead_code)]
pub(super) fn captured_object_freeze<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>> {
    if let Some(state) = ctx.userdata::<VaelState>() {
        return state.object_freeze.clone().restore(ctx);
    }
    let object_constructor: Object<'js> = ctx.globals().get("Object")?;
    object_constructor.get("freeze")
}

/// Returns the bootstrap-captured `JSON.parse` intrinsic function.
#[allow(dead_code)]
pub(super) fn captured_json_parse<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>> {
    if let Some(state) = ctx.userdata::<VaelState>() {
        return state.json_parse.clone().restore(ctx);
    }
    let json_obj: Object<'js> = ctx.globals().get("JSON")?;
    json_obj.get("parse")
}

/// Returns the bootstrap-captured `JSON.stringify` intrinsic function.
#[allow(dead_code)]
pub(super) fn captured_json_stringify<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>> {
    if let Some(state) = ctx.userdata::<VaelState>() {
        return state.json_stringify.clone().restore(ctx);
    }
    let json_obj: Object<'js> = ctx.globals().get("JSON")?;
    json_obj.get("stringify")
}

struct RegExpInspect {
    source: Persistent<Function<'static>>,
    flags: Vec<(u8, Persistent<Function<'static>>)>,
}

/// Captures `RegExp.prototype` internal-slot getters once. The persistents live
/// in Rust, not on `globalThis`, so user code cannot delete or replace them.
#[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
fn capture_typed_array_buffer_getter<'js>(ctx: &Ctx<'js>) -> Result<Persistent<Function<'static>>> {
    let object_ctor: Object<'js> = ctx.globals().get("Object")?;
    let get_desc: Function<'js> = object_ctor.get("getOwnPropertyDescriptor")?;
    let get_proto: Function<'js> = object_ctor.get("getPrototypeOf")?;
    let uint8: Object<'js> = ctx.globals().get("Uint8Array")?;
    let uint8_proto: Object<'js> = uint8.get("prototype")?;
    let typed_proto: Object<'js> = get_proto.call((uint8_proto,))?;
    let desc: Object<'js> = get_desc.call((typed_proto, "buffer"))?;
    let getter: Function<'js> = desc.get("get")?;
    Ok(Persistent::save(ctx, getter))
}

fn capture_regexp_inspect<'js>(ctx: &Ctx<'js>) -> Result<Rc<RegExpInspect>> {
    let object_ctor: Object<'js> = ctx.globals().get("Object")?;
    let get_desc: Function<'js> = object_ctor.get("getOwnPropertyDescriptor")?;
    let regexp: Object<'js> = ctx.globals().get("RegExp")?;
    let proto: Object<'js> = regexp.get("prototype")?;
    let source_desc: Object<'js> = get_desc.call((proto.clone(), "source"))?;
    let source: Function<'js> = source_desc.get("get")?;
    let names: &[(&str, u8)] = &[
        ("hasIndices", b'd'),
        ("global", b'g'),
        ("ignoreCase", b'i'),
        ("multiline", b'm'),
        ("dotAll", b's'),
        ("unicode", b'u'),
        ("unicodeSets", b'v'),
        ("sticky", b'y'),
    ];
    let mut flags = Vec::with_capacity(names.len());
    for (name, letter) in names {
        let desc: Object<'js> = get_desc.call((proto.clone(), *name))?;
        let getter: Function<'js> = desc.get("get")?;
        flags.push((*letter, Persistent::save(ctx, getter)));
    }
    Ok(Rc::new(RegExpInspect {
        source: Persistent::save(ctx, source),
        flags,
    }))
}

fn call_getter<'js>(
    ctx: &Ctx<'js>,
    getter: &Function<'js>,
    receiver: &Value<'js>,
) -> Result<Value<'js>> {
    let raw = unsafe {
        rquickjs::qjs::JS_Call(
            ctx.as_raw().as_ptr(),
            getter.as_raw(),
            receiver.as_raw(),
            0,
            std::ptr::null_mut(),
        )
    };
    if unsafe { rquickjs::qjs::JS_IsException(raw) } {
        let _ = ctx.catch();
        return Err(rquickjs::Error::Exception);
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

fn regexp_parts_value<'js>(
    ctx: &Ctx<'js>,
    inspect: &RegExpInspect,
    value: Value<'js>,
) -> Result<Value<'js>> {
    if value.is_proxy() || unsafe { !rquickjs::qjs::JS_IsRegExp(value.as_raw()) } {
        return Ok(Value::new_null(ctx.clone()));
    }
    let source_fn = inspect.source.clone().restore(ctx)?;
    let source =
        call_getter(ctx, &source_fn, &value).unwrap_or_else(|_| Value::new_undefined(ctx.clone()));
    let mut flags = String::new();
    for (letter, getter) in &inspect.flags {
        let function = getter.clone().restore(ctx)?;
        if let Ok(result) = call_getter(ctx, &function, &value)
            && result.as_bool() == Some(true)
        {
            flags.push(char::from(*letter));
        }
    }
    let array = Array::new(ctx.clone())?;
    // Own indexes. `Array::set` walks `Array.prototype` and can run a Proxy trap.
    crate::native::define_own_index(ctx, array.as_object(), 0, source)?;
    crate::native::define_own_index(ctx, array.as_object(), 1, flags)?;
    Ok(array.into_value())
}

/// Trap-free proxy check for console and dotenv record validation.
pub(super) fn console_is_proxy_fn<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>> {
    Function::new(ctx.clone(), |value: Value<'_>| value.is_proxy())
}

/// Native Error brand check. `Value::is_error` is `JS_IsError`, a class-id
/// test that does not walk `[[Prototype]]` or run a Proxy trap.
#[cfg(feature = "vael-console")]
pub(super) fn console_is_error_fn<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>> {
    Function::new(ctx.clone(), |value: Value<'_>| {
        !value.is_proxy() && value.is_error()
    })
}

/// Internal-slot regexp reader. Does not look up `.source` or `.flags` on the receiver.
pub(super) fn console_regexp_parts_fn<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, value: Value<'js>| -> Result<Value<'js>> {
            let inspect = ctx
                .userdata::<VaelState>()
                .and_then(|state| state.regexp_inspect.clone());
            let Some(inspect) = inspect else {
                return Ok(Value::new_null(ctx));
            };
            regexp_parts_value(&ctx, &inspect, value)
        },
    )
}

#[cfg(feature = "vael-console")]
struct PropertyEnumGuard {
    raw: *mut rquickjs::qjs::JSContext,
    tab: *mut rquickjs::qjs::JSPropertyEnum,
    len: u32,
}

#[cfg(feature = "vael-console")]
impl Drop for PropertyEnumGuard {
    fn drop(&mut self) {
        if !self.tab.is_null() {
            // SAFETY: `tab` and `len` were returned by `JS_GetOwnPropertyNames`
            // on this context and have not been freed yet.
            unsafe { rquickjs::qjs::JS_FreePropertyEnum(self.raw, self.tab, self.len) };
        }
    }
}

/// Own enumerable string keys, capped. Proxies return null without traps.
///
/// Checked against `rquickjs-sys` 0.14 `qjs`: `JS_GetOwnPropertyNames` writes a
/// heap `JSPropertyEnum` table and a `len`, and `JS_GetOwnProperty` reads one
/// property. There is no `JS_GetOwnPropertyCount`, no max-count argument, and
/// no per-object shape-size query. `JSMemoryUsage::prop_count` is a
/// runtime-wide counter from `JS_ComputeMemoryUsage`, not an object property
/// count. QuickJS therefore allocates the full own-key table. This function
/// converts at most `max_keys` atoms to strings and frees that C array in
/// `PropertyEnumGuard::drop` immediately after the copy. Numeric own keys are
/// included so `{ 0: "value", a: 1 }` matches V8. Arrays and typed arrays
/// return an empty list so index names are never materialized.
#[cfg(feature = "vael-console")]
pub(super) fn console_own_keys_fn<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>> {
    let skip_classes = collection_class_ids(ctx)?;
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, value: Value<'js>, max_keys: Opt<i32>| -> Result<Value<'js>> {
            if value.is_proxy() || !value.is_object() {
                return Ok(Value::new_null(ctx));
            }
            let class_id = unsafe { rquickjs::qjs::JS_GetClassID(value.as_raw()) };
            if skip_classes.contains(&class_id)
                || unsafe { rquickjs::qjs::JS_IsArray(value.as_raw()) }
            {
                return empty_key_list(&ctx, false);
            }
            let raw = ctx.as_raw().as_ptr();
            let mut tab: *mut rquickjs::qjs::JSPropertyEnum = std::ptr::null_mut();
            let mut len: u32 = 0;
            let flags = (rquickjs::qjs::JS_GPN_STRING_MASK | rquickjs::qjs::JS_GPN_ENUM_ONLY)
                as std::ffi::c_int;
            let rc = unsafe {
                rquickjs::qjs::JS_GetOwnPropertyNames(
                    raw,
                    &mut tab,
                    &mut len,
                    value.as_raw(),
                    flags,
                )
            };
            let _guard = PropertyEnumGuard { raw, tab, len };
            if rc < 0 {
                if ctx.has_exception() {
                    let _ = ctx.catch();
                }
                return Ok(Value::new_null(ctx));
            }
            let cap = max_keys.0.unwrap_or(0).clamp(0, 10_000) as u32;
            let take = len.min(cap);
            let truncated = len > cap;
            let keys = Array::new(ctx.clone())?;
            for index in 0..take {
                let atom = unsafe { (*tab.add(index as usize)).atom };
                let key = unsafe {
                    Value::from_raw(ctx.clone(), rquickjs::qjs::JS_AtomToValue(raw, atom))
                };
                crate::native::define_own_index(&ctx, keys.as_object(), index, key)?;
            }
            let out = Array::new(ctx.clone())?;
            crate::native::define_own_index(&ctx, out.as_object(), 0, keys)?;
            crate::native::define_own_index(&ctx, out.as_object(), 1, truncated)?;
            Ok(out.into_value())
        },
    )
}

#[cfg(feature = "vael-console")]
fn empty_key_list<'js>(ctx: &Ctx<'js>, truncated: bool) -> Result<Value<'js>> {
    let keys = Array::new(ctx.clone())?;
    let out = Array::new(ctx.clone())?;
    crate::native::define_own_index(ctx, out.as_object(), 0, keys)?;
    crate::native::define_own_index(ctx, out.as_object(), 1, truncated)?;
    Ok(out.into_value())
}

#[cfg(feature = "vael-console")]
fn collection_class_ids(ctx: &Ctx<'_>) -> Result<Rc<std::collections::HashSet<u32>>> {
    let samples: Array<'_> = ctx.eval(
        r#"(() => {
            const samples = [[]];
            const ctors = [Uint8Array, Int8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, DataView];
            for (let index = 0; index < ctors.length; index += 1) {
                const ctor = ctors[index];
                if (typeof ctor === "function") {
                    try { samples.push(ctor === DataView ? new ctor(new ArrayBuffer(0)) : new ctor(0)); } catch { /* optional typed array */ }
                }
            }
            return samples;
        })()"#,
    )?;
    let mut ids = std::collections::HashSet::new();
    for index in 0..samples.len() {
        let sample: Value<'_> = samples.get(index)?;
        if sample.is_object() {
            ids.insert(unsafe { rquickjs::qjs::JS_GetClassID(sample.as_raw()) });
        }
    }
    Ok(Rc::new(ids))
}

/// Returns the bootstrap-captured frozen null-prototype intrinsics bag.
#[allow(dead_code)]
pub(super) fn captured_boot_intrinsics<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.boot_intrinsics.clone().restore(ctx)
}

/// Returns the private expand-limit brand (`markExpandLimitError` / `isExpandLimitError`).
///
/// The functions close over a bootstrap `WeakSet` and are copied only onto the
/// internal `vael:os/env` and `vael:dotenv` host bags.
#[allow(dead_code)]
pub(super) fn captured_expand_limit_brand<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let state = ctx
        .userdata::<VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.expand_limit_brand.clone().restore(ctx)
}

#[cfg(all(test, feature = "vael-env", feature = "node-compat"))]
mod process_env_tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn process_delete_removes_retained_oversized_host_key() {
        let key = "L".repeat(MAX_PROCESS_ENV_KEY_BYTES + 1);
        let mut store = SharedEnvStore::default();
        store.insert_host(&key, "host-value");
        assert_eq!(store.process_get(&key).as_deref(), Some("host-value"));
        assert!(
            store
                .process_entries()
                .iter()
                .any(|(candidate, value)| candidate == &key && value == "host-value")
        );
        store.process_delete(&key);
        assert_eq!(store.process_get(&key), None);
        assert!(
            !store
                .process_entries()
                .iter()
                .any(|(candidate, _)| candidate == &key)
        );
    }

    #[test]
    fn insert_host_keeps_backing_store_rejections_in_overlay() {
        let mut store = SharedEnvStore::default();
        // Hyphenated keys are accepted by the backing store (Batch 2B).
        store.insert_host("HOST-DASHED", "kept");
        assert_eq!(store.memory.get("HOST-DASHED").as_deref(), Some("kept"));
        assert!(!store.extra.contains_key("HOST-DASHED"));
        assert_eq!(store.process_get("HOST-DASHED").as_deref(), Some("kept"));
        // A genuine backing-store rejection reaches the overlay: fill the
        // store to 1 byte below its byte cap with one large entry so the
        // next `memory.set` fails with `LimitExceeded`. This is O(1)
        // entries, unlike filling to `MAX_ENV_KEYS`, whose repeated
        // case-insensitive scans are ~O(n^2) on Windows. (Empty/`=`/NUL
        // keys are rejected earlier or dropped by the overlay guard, and
        // `=` short-circuits.)
        let used: usize = store
            .memory
            .entries()
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum();
        let filler_len = vaeljs_std::env::MAX_ENV_BYTES - used - "FILL".len() - 1;
        store.memory.set("FILL", &"x".repeat(filler_len)).unwrap();
        store.insert_host("OVERFLOW", "kept-overflow");
        assert!(store.memory.get("OVERFLOW").is_none());
        assert_eq!(
            store.extra.get("OVERFLOW").map(String::as_str),
            Some("kept-overflow")
        );
        assert_eq!(
            store.process_get("OVERFLOW").as_deref(),
            Some("kept-overflow")
        );
    }

    #[test]
    fn insert_snapshot_preserves_errors_and_previous_entries() {
        use vaeljs_std::env::StdEnvError;
        let mut store = SharedEnvStore::default();
        store.insert_snapshot("KEEP", "old").unwrap();
        assert_eq!(
            store.insert_snapshot("KEEP", "bad\0value"),
            Err(ProcessEnvError::InvalidValue)
        );
        assert_eq!(store.process_get("KEEP").as_deref(), Some("old"));
        assert_eq!(
            process_env_store_error(StdEnvError::Syntax {
                message: "backing store detail".to_owned(),
            }),
            ProcessEnvError::StoreRejected
        );
        assert_eq!(
            process_env_store_error(StdEnvError::NulValue),
            ProcessEnvError::InvalidValue
        );
        assert_eq!(
            ProcessEnvError::StoreRejected.message(),
            "process.env backing store rejected the environment update"
        );
        assert!(!ProcessEnvError::StoreRejected.message().contains("NUL"));
    }

    #[test]
    fn windows_process_env_alias_collapse_is_deterministic() {
        for _ in 0..32 {
            let mut snapshot = HashMap::new();
            snapshot.insert("pAtH".to_owned(), "weird".to_owned());
            snapshot.insert("Path".to_owned(), "mixed".to_owned());
            snapshot.insert("OTHER".to_owned(), "kept".to_owned());
            snapshot.insert("PATH".to_owned(), "upper".to_owned());
            let collapsed = sorted_process_env_snapshot_with_alias_collapse(&snapshot, true);
            let keys: Vec<&str> = collapsed.iter().map(|(key, _)| key.as_str()).collect();
            assert_eq!(keys, vec!["OTHER", "PATH"]);
            assert_eq!(
                collapsed
                    .iter()
                    .find(|(key, _)| key.as_str() == "PATH")
                    .map(|(_, value)| value.as_str()),
                Some("upper")
            );
        }
        let mut snapshot = HashMap::new();
        snapshot.insert("Path".to_owned(), "mixed".to_owned());
        snapshot.insert("pAtH".to_owned(), "weird".to_owned());
        snapshot.insert("PATH".to_owned(), "upper".to_owned());
        let uncollapsed = sorted_process_env_snapshot_with_alias_collapse(&snapshot, false);
        let keys: Vec<&str> = uncollapsed.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, vec!["PATH", "Path", "pAtH"]);
        assert_eq!(process_env_key_alias("Path"), "PATH");
        assert_eq!(process_env_key_alias("pAtH"), "PATH");
    }
}
