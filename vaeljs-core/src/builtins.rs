//! JavaScript evaluated in every runtime before the entry module, and the
//! synthetic ECMAScript modules that import specifiers reach.
//!
//! The scripts here install globals that vaeljs supplies: currently
//! [`vael_shim`], which defines the `Vael` object, its cached built-in modules,
//! and the introspection surface `Vael.engine` and
//! `Vael.getBuiltInModulesList`. `console`, `os`, `slices`, and `test` are plain
//! ECMAScript (the `os` module contains twelve build-target constants substituted
//! by [`vael_shim`], and `os/dirs`, `os/release`, and `os/user` call host ops
//! registered by [`crate::os`]); `chars` and `strings` are native Rust bindings
//! installed
//! before the shim runs; `assert` calls one private host op registered
//! by [`crate::assert`] to observe a genuine native Promise. `cron` calls six
//! private host ops registered by [`crate::cron`]: it parses a UTC five-field
//! expression, computes the next occurrence, sleeps on the runtime's Tokio
//! timer, and cancels a job. An undisposed job keeps the event loop alive; one
//! callback runs at a time, and overlap, missed ticks, and callback failures are
//! reported through an optional observer. It adds no filesystem, environment,
//! network, or process capability and has no local-time, DST, time-zone, or
//! fake-timer surface.
//! `crypto` calls private host ops registered by [`crate::crypto`],
//! [`crate::crypto_cipher`], [`crate::crypto_hash`], and
//! [`crate::crypto_shamir`]; it
//! adds the operating system CSPRNG, the NEO1 AES-256-GCM envelope, bounded
//! stateful AES-256-CBC/AES-256-GCM ciphers, SHA-2 hashing and HMAC, PBKDF2,
//! bcrypt, and GF(256) Shamir secret sharing, but no permission, filesystem
//! access, or sandbox. `crypto`'s `hashAsync`, `hmacAsync`, `pbkdf2Async`,
//! `bcryptHashAsync`, `bcryptVerifyAsync`, `shamirSplitAsync`, and
//! `shamirCombineAsync` offload their work to the runtime's bounded blocking
//! pool. Shamir shares are not authenticated and a wrong reconstruction is not
//! detected. `age` calls private host
//! ops registered by [`crate::age`]; it adds binary age v1 encryption for X25519
//! keys, but no permission, file access, or sandbox. `ssh` calls private host
//! ops registered by [`crate::ssh`]; it adds outbound TCP, SSH command
//! execution, and SFTP file transfers with a mandatory host-key pin or
//! `known_hosts` document. Explicit agent opt-in (`agent: true` or
//! `agentSocket`) contacts `agentSocket`, `SSH_AUTH_SOCK` (Unix), or the
//! Windows OpenSSH agent named pipe after host verification; other modes read
//! no environment and no agent. Async ops offload blocking SSH/SFTP I/O onto a
//! bounded SSH blocking pool, while `*Sync` variants block the isolate. It
//! adds no permission system and never forwards an agent.
//! `uuid` calls two private host ops registered by [`crate::uuid`]: it
//! generates RFC 9562 version 4 and version 7 UUIDs from the operating system
//! CSPRNG and returns canonical lowercase text. It has no insecure fallback and
//! promises no monotonic order; the version 7 timestamp is the only ordering
//! component. The `uuid/v4` and `uuid/v7` subpath modules expose one generator
//! each as both the named and default export, backed by the same function
//! objects. Parsing, validation, and other versions are not implemented.
//! `strings` is a native Rust binding shared with VaelJS Lite through
//! `vaeljs-builtins`: case-insensitive folded matching (`equalFold`,
//! `startsWithFold`, `endsWithFold`, `indexOfFold`, `lastIndexOfFold`) and
//! trimming of a caller-supplied code point set. It operates on UTF-16 code
//! units and preserves lone surrogates. The search scan examines the text plus
//! the needle linearly and uses O(needle) extra memory plus one fixed window;
//! `lastIndexOfFold` also stops once no match can begin at or before its limit,
//! so a small limit does not copy the whole text. The binding bounds copied
//! units and retained memory, not V8's internal rope traversal time. It calls no host op
//! and adds no capability. Folding is Unicode 16.0 simple case folding from a
//! fixed table in the shared crate, so it is locale-independent and both
//! engines agree instead of following their own Unicode release.
//! `slices` is plain ECMAScript too: fixed-range, live, mutable and read-only
//! views over a JS Array or a genuine typed array, plus a `CharSlice` over a
//! caller-owned `Uint32Array` of Unicode code points. Construction, nested
//! `slice`, `at`, `set`, `indexOf`, `includes`, and iteration do not copy;
//! `copy`, `toArray`, and `toString` are the explicit snapshots. A view aliases
//! the target, so a Proxy's traps and an accessor element run, and it is not a
//! snapshot, a sandbox, or a cross-realm/cross-thread zero-copy mechanism. JS
//! strings are immutable: `CharSlice.fromString` allocates one code point
//! buffer and a view over it, `slice` allocates only a view/state object and no
//! character buffer, `toUpper`/`toLower` allocate no new character buffer but
//! may allocate a temporary string per mapped code point, and `toString`
//! allocates the result string and bounded chunk temporaries rather than a
//! string per code point.
//! `stdio` is plain
//! ECMAScript plus host ops registered by [`crate::stdio`]: bounded in-memory
//! byte streams, writes to the runtime's standard output and standard error,
//! and reads only from a reader explicitly supplied with
//! `RuntimeOptions::with_stdin`. It adds no filesystem, arbitrary descriptor,
//! or environment access. The
//! `console` module is the realm's installed console object, not a separate
//! console or an isolation boundary. `fs` installs the shared facade with
//! private V8 dispatch/resource hooks and engine-neutral native operations in
//! `vaeljs-std (fs)`. When `vael-http` is enabled, `http`
//! (`vael:http`) exposes a Go-style `ServeMux` router, traversal/symlink-safe
//! static file serving, RFC 6265 cookies, composable middleware, and a live
//! HTTP/1.1 server backed by `vaeljs-std (http)`, `hyper`, and `tokio`. `path` is lexical POSIX and Windows path
//! manipulation adapted from NeoLiteJS and `@neotales/path`; its only host read
//! is the process working directory, through [`crate::path`], and only when a
//! resolve/relative operation lacks an explicit absolute base. It adds no
//! filesystem, environment, network, or process capability and is not a
//! containment check.
//!
//! [`AGE_MODULE`], [`ASSERT_MODULE`], [`CONSOLE_MODULE`],
//! [`CRON_MODULE`], [`CRYPTO_MODULE`], [`FS_MODULE`], [`OS_MODULE`],
//! [`PATH_MODULE`], [`SLICES_MODULE`], [`SSH_MODULE`], [`STDIO_MODULE`],
//! [`TEST_MODULE`], [`UUID_MODULE`], [`UUID_V4_MODULE`], and [`UUID_V7_MODULE`]
//! are not evaluated as scripts. They are the sources returned by the module
//! loader for the canonical built-in specifiers [`AGE_SPECIFIER`],
//! [`ASSERT_SPECIFIER`], [`CHARS_SPECIFIER`], [`CONSOLE_SPECIFIER`],
//! [`CRON_SPECIFIER`], [`CRYPTO_SPECIFIER`], [`FS_SPECIFIER`], [`OS_SPECIFIER`],
//! [`PATH_SPECIFIER`], [`SLICES_SPECIFIER`], [`SSH_SPECIFIER`],
//! [`STDIO_SPECIFIER`], [`STRINGS_SPECIFIER`], [`TEST_SPECIFIER`],
//! [`UUID_SPECIFIER`], [`UUID_V4_SPECIFIER`], and [`UUID_V7_SPECIFIER`].
//! Only those exact `vael:` specifiers are accepted: a bare name is not a
//! built-in module specifier and the loader rejects it. `vael:chars` and
//! `vael:strings` are native V8 modules registered by `crate::chars::install`
//! and `crate::strings::install`; the loader source table returns only an empty
//! deduplication sentinel for them. `SLICES_MODULE`
//! exists only with `vael-slices`; with the feature off its name, source,
//! registry entry, and loader entry are absent. All except the native `chars`
//! and `strings` modules read the public module objects installed by
//! [`vael_shim`], so the
//! registry and the module bindings share identity. `assert` is the frozen callable
//! `assert` function itself, with its named assertions as properties; it also
//! has a default export in its module namespace. `age`, `chars`, `cron`, `fs`,
//! `slices`, `strings`, `test`, and `uuid` are frozen module objects whose named
//! exports are their function or class objects, plus `test`'s constants.
//! `console` is the console
//! object the runtime installed: the
//! default export's value is that object, and the named exports are its method
//! values when the module is evaluated. `crypto`, `path`, `ssh`, and `stdio` are
//! frozen module objects whose named exports are their synchronous classes,
//! functions, constants, and shared stream objects; `os` is a frozen module
//! object whose named exports are twelve build-target constants (`platform`,
//! `arch`, `WINDOWS`, `LINUX`, `DARWIN`, `FREEBSD`, `UNIX`, `EOL`, `PATH_SEP`,
//! `DIR_SEP`, `DEV_NULL`, `EXE_EXT`); `os/dirs`, `os/release`, and `os/user` are
//! frozen module objects backed by [`crate::os`]; `uuid` is a frozen
//! module object whose named exports are the two generator functions, and
//! `uuid/v4`/`uuid/v7` are frozen module objects that expose one generator as
//! both the named and default export. In every
//! case the ES module namespace is a separate object from the registry object.

use std::borrow::Cow;
use std::sync::OnceLock;

use deno_core::url::Url;
use deno_core::{FastString, OpState, op2, v8};
use deno_error::JsErrorBox;

/// Installs the global `Vael` object and the built-in module registry.
///
/// Evaluation happens once per realm. `Vael.engine` is `"vael"` for this V8
/// runtime. `Vael.getBuiltInModulesList` returns one frozen array of the
/// canonical `vael:` specifiers, built from the registry in insertion order;
/// repeated calls return that same array. The `age`,
/// `assert`, `chars`, `cron`, `crypto`, `fs`, `http` (when `vael-http` is
/// enabled), `os`, `path`, `slices`, `ssh`, `stdio`, `strings`, `test`,
/// `uuid`, `uuid/v4`, and `uuid/v7` module objects are frozen and cached, so
/// repeated `Vael.getBuiltInModule` calls with the canonical specifier return
/// the same object for each. The `console` module object is
/// the console object the runtime installed, captured after the console shim
/// runs. At installation time the
/// registry, the module bindings, and the global console share the same
/// function objects; a method replaced before the console module is evaluated
/// is what its named exports capture. Names that are not implemented return
/// `undefined`.
const VAEL_SHIM_SOURCE: &str = include_str!("builtins/vael.js");

/// The placeholder replaced with the build target's Deno-compatible OS name.
const OS_PLATFORM_TOKEN: &str = "__VAEL_OS_PLATFORM__";

/// The placeholder replaced with the build target's normalized arch name.
const OS_ARCH_TOKEN: &str = "__VAEL_OS_ARCH__";

const OS_WINDOWS_TOKEN: &str = "__VAEL_OS_WINDOWS__";
const OS_LINUX_TOKEN: &str = "__VAEL_OS_LINUX__";
const OS_DARWIN_TOKEN: &str = "__VAEL_OS_DARWIN__";
const OS_FREEBSD_TOKEN: &str = "__VAEL_OS_FREEBSD__";
const OS_UNIX_TOKEN: &str = "__VAEL_OS_UNIX__";
const OS_EOL_TOKEN: &str = "__VAEL_OS_EOL__";
const OS_PATH_SEP_TOKEN: &str = "__VAEL_OS_PATH_SEP__";
const OS_DIR_SEP_TOKEN: &str = "__VAEL_OS_DIR_SEP__";
const OS_DEV_NULL_TOKEN: &str = "__VAEL_OS_DEV_NULL__";
const OS_EXE_EXT_TOKEN: &str = "__VAEL_OS_EXE_EXT__";

/// The marker replaced with the native `vael:chars` registry entry.
///
/// The V8 runtime installs the native `vael:chars` object before this shim is
/// evaluated. The marker is replaced with a spread of that entry array, so the
/// `vael:chars` implementation never appears in JavaScript.
const NATIVE_ENTRIES_TOKEN: &str = "// __VAEL_NATIVE_ENTRIES__";

/// The marker replaced with the native `vael:strings` registry entry.
///
/// This marker is at the `strings` position in the registry, so enabling the
/// native binding does not reorder the introspection list. The implementation
/// never appears in JavaScript.
const NATIVE_STRINGS_TOKEN: &str = "// __VAEL_NATIVE_STRINGS_ENTRY__";

/// The marker replaced with the `ansi` registry entry.
const ANSI_REGISTRY_TOKEN: &str = "// __VAEL_ANSI_REGISTRY_ENTRY__";

/// The marker replaced with the `archive` registry entry.
const ARCHIVE_REGISTRY_TOKEN: &str = "// __VAEL_ARCHIVE_REGISTRY_ENTRY__";

/// The `vael:archive` factory source, compiled in only when `vael-archive` is enabled.
#[cfg(feature = "vael-archive")]
const ARCHIVE_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/archive.js"), "\n)");

/// The marker replaced with the `keepass` registry entry.
const KEEPASS_REGISTRY_TOKEN: &str = "// __VAEL_KEEPASS_REGISTRY_ENTRY__";

/// The `vael:fs/acl` factory source.
const FS_ACL_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/fs-acl.js"), "\n)");

/// The marker replaced with the `fmt` registry entries.
const FMT_REGISTRY_TOKEN: &str = "// __VAEL_FMT_REGISTRY_ENTRIES__";

/// The marker replaced with the `slices` registry entry.
const SLICES_REGISTRY_TOKEN: &str = "// __VAEL_SLICES_REGISTRY_ENTRY__";

/// The marker replaced with the `db` registry entry.
const DB_REGISTRY_TOKEN: &str = "// __VAEL_DB_REGISTRY_ENTRY__";

/// The marker replaced with the `env` registry entry.
const ENV_REGISTRY_TOKEN: &str = "// __VAEL_ENV_REGISTRY_ENTRY__";

/// The `vael:os/env` factory source, compiled in only when `vael-env` is enabled.
#[cfg(feature = "vael-env")]
const ENV_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/env.js"), "\n)");

/// The marker replaced with the `config` registry entries.
const CONFIG_REGISTRY_TOKEN: &str = "// __VAEL_CONFIG_REGISTRY_ENTRIES__";

/// The marker replaced with the `dotenv` registry entry.
const DOTENV_REGISTRY_TOKEN: &str = "// __VAEL_DOTENV_REGISTRY_ENTRY__";

/// The `vael:dotenv` factory source, compiled in only when `vael-dotenv` is enabled.
#[cfg(feature = "vael-dotenv")]
const DOTENV_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/dotenv.js"), "\n)");

/// The marker replaced with the `exec` registry entry.
const EXEC_REGISTRY_TOKEN: &str = "// __VAEL_EXEC_REGISTRY_ENTRY__";

/// The `vael:exec` factory source, compiled in only when `vael-exec` is enabled.
#[cfg(feature = "vael-exec")]
const EXEC_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/exec.js"), "\n)");

/// The marker replaced with the `fetch` registry entry.
const FETCH_REGISTRY_TOKEN: &str = "// __VAEL_FETCH_REGISTRY_ENTRY__";

/// The `vael:fetch` factory source, compiled in only when `vael-fetch` is enabled.
#[cfg(feature = "vael-fetch")]
const FETCH_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/fetch.js"), "\n)");

/// The marker replaced with the `s3` registry entry.
const S3_REGISTRY_TOKEN: &str = "// __VAEL_S3_REGISTRY_ENTRY__";

/// The marker replaced with the `html` registry entry.
const HTML_REGISTRY_TOKEN: &str = "// __VAEL_HTML_REGISTRY_ENTRY__";

/// The `vael:html` factory source, compiled in only when `vael-html` is enabled.
#[cfg(feature = "vael-html")]
const HTML_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/html.js"), "\n)");

/// The marker replaced with the `http` registry entry.
const HTTP_REGISTRY_TOKEN: &str = "// __VAEL_HTTP_REGISTRY_ENTRY__";

/// The `vael:http` factory source, compiled in only when `vael-http` is enabled.
#[cfg(feature = "vael-http")]
const HTTP_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/http.js"), "\n)");

/// The marker replaced with the `template` registry entry.
const TEMPLATE_REGISTRY_TOKEN: &str = "// __VAEL_TEMPLATE_REGISTRY_ENTRY__";

/// The marker replaced with the `unix` registry entries.
const UNIX_REGISTRY_TOKEN: &str = "// __VAEL_UNIX_REGISTRY_ENTRIES__";
#[cfg(feature = "vael-unix")]
const UNIX_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/unix.js"), "\n)");

/// The marker replaced with the `linux` registry entries.
const LINUX_REGISTRY_TOKEN: &str = "// __VAEL_LINUX_REGISTRY_ENTRIES__";
#[cfg(feature = "vael-linux")]
const LINUX_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/linux.js"), "\n)");

/// The marker replaced with the `darwin` registry entries.
const DARWIN_REGISTRY_TOKEN: &str = "// __VAEL_DARWIN_REGISTRY_ENTRIES__";
#[cfg(feature = "vael-darwin")]
const DARWIN_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/darwin.js"), "\n)");
#[cfg(all(feature = "vael-darwin-plist", not(feature = "vael-darwin")))]
const DARWIN_PLIST_IMPL_SOURCE: &str = concat!(
    "(\n",
    include_str!("builtins/darwin-plist-factory.js"),
    "\n)"
);

/// The marker replaced with the `freebsd` registry entries.
const FREEBSD_REGISTRY_TOKEN: &str = "// __VAEL_FREEBSD_REGISTRY_ENTRIES__";
#[cfg(feature = "vael-freebsd")]
const FREEBSD_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/freebsd.js"), "\n)");

/// The marker replaced with the `os/keyring` registry entry.
const OS_FACADES_KEYRING_REGISTRY_TOKEN: &str = "// __VAEL_OS_FACADES_KEYRING_REGISTRY_ENTRY__";
/// The marker replaced with the `os/service` registry entry.
const OS_FACADES_SERVICE_REGISTRY_TOKEN: &str = "// __VAEL_OS_FACADES_SERVICE_REGISTRY_ENTRY__";
#[cfg(feature = "vael-os-facades")]
const OS_FACADES_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/os-facades.js"), "\n)");

/// The marker replaced with the `win32` registry entries.
const WIN32_REGISTRY_TOKEN: &str = "// __VAEL_WIN32_REGISTRY_ENTRIES__";

/// The `vael:win32/*` factory source, compiled in only when `vael-win32` is enabled.
#[cfg(feature = "vael-win32")]
const WIN32_IMPL_SOURCE: &str = concat!("(\n", include_str!("builtins/win32.js"), "\n)");
#[cfg(all(feature = "vael-win32-pe", not(feature = "vael-win32")))]
const WIN32_PE_IMPL_SOURCE: &str =
    concat!("(\n", include_str!("builtins/win32-pe-factory.js"), "\n)");

const REDIS_REGISTRY_TOKEN: &str = "// __VAEL_REDIS_REGISTRY_ENTRY__";
const NATS_REGISTRY_TOKEN: &str = "// __VAEL_NATS_REGISTRY_ENTRY__";
const AMQP_REGISTRY_TOKEN: &str = "// __VAEL_AMQP_REGISTRY_ENTRY__";

/// The marker replaced with the `error` registry entry.
const ERROR_REGISTRY_TOKEN: &str = "// __VAEL_ERROR_REGISTRY_ENTRY__";

/// The marker replaced with the `results` registry entry.
const RESULTS_REGISTRY_TOKEN: &str = "// __VAEL_RESULTS_REGISTRY_ENTRY__";

/// The marker replaced with the `concurrency` registry entry.
const CONCURRENCY_REGISTRY_TOKEN: &str = "// __VAEL_CONCURRENCY_REGISTRY_ENTRY__";

/// The marker replaced with the `log` registry entry.
const LOG_REGISTRY_TOKEN: &str = "// __VAEL_LOG_REGISTRY_ENTRY__";

/// Registry-bag entry for `vael:log/file` (native non-wasm builds only).
#[cfg_attr(
    not(any(
        feature = "vael-log",
        feature = "vael-trace",
        feature = "vael-metrics",
        feature = "vael-otel"
    )),
    allow(dead_code)
)]
const LOG_FILE_BAG_ENTRY: &str = if cfg!(all(feature = "vael-log", not(target_arch = "wasm32"))) {
    "\"vael:log/file\": telemetry.logFile,"
} else {
    ""
};

/// The marker replaced with the `trace` registry entry.
const TRACE_REGISTRY_TOKEN: &str = "// __VAEL_TRACE_REGISTRY_ENTRY__";

/// The marker replaced with the `metrics` registry entry.
const METRICS_REGISTRY_TOKEN: &str = "// __VAEL_METRICS_REGISTRY_ENTRY__";

/// The marker replaced with the opt-in `vael:otel` registry entry.
const OTEL_REGISTRY_TOKEN: &str = "// __VAEL_OTEL_REGISTRY_ENTRY__";

/// Marker replaced with lazy group registrations for enabled optional `vael:*` modules.
const LAZY_FACTORIES_TOKEN: &str = "// __VAEL_LAZY_FACTORIES__";

/// The marker replaced with the `resilience` registry entries.
const RESILIENCE_REGISTRY_TOKEN: &str = "// __VAEL_RESILIENCE_REGISTRY_ENTRIES__";

/// Returns the shim with the build target's `os` constants substituted and the
/// selected built-in source and registration spliced in.
///
/// [`VAEL_SHIM_SOURCE`] holds twelve placeholders, one per `vael:os` constant.
/// They are replaced with ECMAScript literals for this build's
/// `vaeljs_builtins::os` constants (`platform`, `arch`, `WINDOWS`, `LINUX`,
/// `DARWIN`, `FREEBSD`, `UNIX`, `EOL`, `PATH_SEP`, `DIR_SEP`, `DEV_NULL`,
/// `EXE_EXT`), so the module reports the target the runtime was compiled for
/// and reads no host state at runtime.
///
/// `vael-chars` spreads the native entry installed by `crate::chars::install`
/// into the registry and the introspection list, and `vael-strings` splices the
/// entry installed by `crate::strings::install` at the `strings` position. The
/// objects and every function are native V8 values; no ECMAScript
/// implementation or facade is spliced in.
/// `vael-slices` splices the shared `vaeljs_builtins::slices::FACTORY_SOURCE`
/// and registry entry; it implies `vael-chars` because `CharSlice` captures
/// `chars.toUpper` and `chars.toLower`, and reads the native object through the
/// same entries global.
/// A disabled module's registry entry, loader entry, and name are all absent.
/// Returns the cached shim with the build target's `os` constants substituted
/// and the selected built-in source and registration spliced in using a single
/// template pass.
pub(crate) fn vael_shim() -> &'static str {
    static SHIM: OnceLock<&'static str> = OnceLock::new();
    SHIM.get_or_init(|| Box::leak(build_vael_shim().into_boxed_str()))
}

/// Compiles and executes a trusted `&'static str` script inside V8 without
/// consulting `globalThis.eval`.
pub(crate) fn eval_static_v8<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    src: &'static str,
    err_label: &str,
) -> Result<v8::Local<'s, v8::Value>, String> {
    let code = FastString::from_static(src)
        .v8_string(scope)
        .map_err(|_| format!("cannot allocate {err_label} source"))?;
    v8::tc_scope!(let tc, scope);
    let Some(script) = v8::Script::compile(tc, code, None) else {
        let msg = tc.exception().map_or_else(
            || format!("{err_label} compile failed"),
            |e| e.to_rust_string_lossy(tc),
        );
        return Err(msg);
    };
    let Some(value) = script.run(tc) else {
        let msg = tc.exception().map_or_else(
            || format!("{err_label} evaluation failed"),
            |e| e.to_rust_string_lossy(tc),
        );
        return Err(msg);
    };
    Ok(value)
}

fn wrap_lazy_vael_factory(body: &str) -> &'static str {
    Box::leak(
        format!(
            r#"(v) => {{
    "use strict";
    const {{
        Deno, ops, coreIsPromise, coreCreateTimer, coreCancelTimer, observePromise,
        print, setUnhandledRejectionHandler, eventLoopHasMoreWork, activeWorkIds,
        defineProperty, freeze, objectCreate, hasOwn, makeError, makeRangeError, makeTypeError,
        makeUint8Array, typedArrayIndexOf, typedArraySet, typedArrayByteLength,
        typedArrayToStringTag, typedArrayBufferGet, typedArrayByteOffsetGet,
        typedArrayByteLengthGet, typedArrayToStringTagGet, uint8Set, makeDate,
        dateGetTime, bootObjectGetPrototypeOf, bootStringCharCodeAt, bootPromisePrototypeConstructorDesc, bootPromiseSpeciesDesc, bootSymbolSpecies, bootReflectOwnKeys, bootObjectKeys, bootObjectHasOwn, uint8Slice, stringToLowerCase,
        os, mapGet, mapSet, mapDelete,
        weakMapGet, weakMapSet, weakMapHas, weakMapDelete,
        weakSetAdd, weakSetHas, weakSetDelete, arrayIsArray, intrinsics,
        promiseThen, unwrapUnit, engine, getBuiltIn, getVaelChars, fetchInstrumentation,
        primordials,
        promiseHooks,
        redisErrorSymbol: bootstrapRedisErrorSymbol,
        reflectApply: bootstrapReflectApply,
        promiseCtor, setCtor, weakMapCtor,
        objectDefineProperty, objectGetOwnPropertyDescriptor, reflectOwnKeys,
        objectGetPrototypeOf, objectProto,
        promiseThenFn, objectHasOwnFn, finalizationRegistryUnregisterFn, finalizationRegistryRegisterFn,
        mapForEachFn, mapSetFn, mapGetFn, mapDeleteFn, mapClearFn,
        setAddFn, setDeleteFn, setForEachFn, setClearFn, setHasFn,
        arrayPushFn, arrayShiftFn, arrayMapFn,
        objectKeysFn, objectEntriesFn, stringToUpperCaseFn, promiseAllSettledFn, getOwnPropertyDescriptorFn,
        abortSignalCtor, abortSignalAbortedGet, eventTargetAddEventListener, eventTargetRemoveEventListener,
        testIntrinsics,
        WeakMap, WeakSet, Map, Set, Promise, Error, TypeError, RangeError, Uint8Array, Date,
        Array, Object, Math, JSON, Symbol, Reflect, FinalizationRegistry, Proxy, RegExp,
        functionCall, registryRegister, registryUnregister, Number, String, BigInt, dateNow, setTimeoutFn, clearTimeoutFn, mathRandomFn,
        markExpandLimitError, isExpandLimitError, numberIsSafeInteger,
    }} = v;
    const makeBag = (src) => {{
        const out = Object.create(null);
        const keys = Object.keys(src);
        for (let i = 0; i < keys.length; i += 1) {{
            const k = keys[i];
            out[k] = src[k];
        }}
        return freeze(out);
    }};
{body}
}}"#
        )
        .into_boxed_str(),
    )
}

macro_rules! cached_lazy_vael {
    ($body:expr) => {{
        static SRC: OnceLock<&'static str> = OnceLock::new();
        *SRC.get_or_init(|| wrap_lazy_vael_factory(&$body))
    }};
}

/// Returns the lazy ECMAScript factory wrapper source for `group`, or `None` if
/// unknown or disabled at compile time.
pub(crate) fn lazy_vael_factory_source(group: &str) -> Option<&'static str> {
    match group {
        "assert" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:assert\": (\n{}\n)(makeBag({{ __proto__: null, isNativePromise: coreIsPromise, observePromise }})) }});",
            vaeljs_builtins::assert::FACTORY_SOURCE
        ))),
        "path" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:path\": (\n{}\n)(makeBag({{ __proto__: null, isWindows: ops.op_vael_path_is_windows(), readCwd: ops.op_vael_path_cwd, intrinsics }})) }});",
            vaeljs_builtins::path::FACTORY_SOURCE
        ))),
        "test" => Some(cached_lazy_vael!(format!(
            "const h = (\n{}\n)(makeBag({{ __proto__: null, isNativePromise: coreIsPromise, observePromise, print, createTimer: coreCreateTimer, cancelTimer: coreCancelTimer, setUnhandledRejectionHandler, eventLoopHasMoreWork, activeWorkIds, flushUnhandledRejections: undefined, processDispatchUnhandled: (reason, promise) => {{ try {{ return typeof ops.op_node_process_dispatch_unhandled === \"function\" ? ops.op_node_process_dispatch_unhandled(reason, promise) : false; }} catch {{ return false; }} }} }}), testIntrinsics);\nreturn makeBag({{ __proto__: null, modules: makeBag({{ __proto__: null, \"vael:test\": h.module }}), ensureHandler: h.ensureHandler }});",
            vaeljs_builtins::test::FACTORY_SOURCE
        ))),
        "fs_acl" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:fs/acl\": (\n{FS_ACL_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }})) }});"
        ))),
        #[cfg(feature = "vael-archive")]
        "archive" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:archive\": (\n{ARCHIVE_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }})) }});"
        ))),
        #[cfg(feature = "vael-keepass")]
        "keepass" => Some(cached_lazy_vael!({
            let results_bridge = if cfg!(feature = "vael-results") {
                ", getResultsModule: () => { try { return getBuiltIn(\"vael:results\") ?? null; } catch { return null; } }"
            } else {
                ", getResultsModule: () => null"
            };
            format!(
                "return makeBag({{ __proto__: null, \"vael:keepass\": ((\n{}\n))(makeBag({{ __proto__: null, call: ops.op_vael_keepass_call, toBytes: ops.op_vael_keepass_to_bytes, toBytesSync: ops.op_vael_keepass_to_bytes_sync, saveAs: ops.op_vael_keepass_save_as, saveBound: ops.op_vael_keepass_save_bound, openHandle: ops.op_vael_keepass_open_handle, open: ops.op_vael_keepass_open, openFile: ops.op_vael_keepass_open_file, revealAttachment: ops.op_vael_keepass_reveal_attachment, jsonParse: JSON.parse, jsonStringify: JSON.stringify, objectFreeze: freeze, objectDefineProperty: defineProperty, objectCreate: Object.create, WeakMap, weakMapGet, weakMapSet, weakMapDelete, Promise, promiseThen, symbolToStringTag: Symbol.toStringTag, hasOwn, objectSetPrototypeOf: Object.setPrototypeOf, WeakSet, weakSetAdd, weakSetHas, symbolHasInstance: Symbol.hasInstance, Array, makeError, makeTypeError, FinalizationRegistry, functionCall, registryRegister, registryUnregister, symbolDispose: Symbol.dispose, symbolAsyncDispose: Symbol.asyncDispose{results_bridge} }})) }});",
                vaeljs_std::keepass::JS_FACADE
            )
        })),
        #[cfg(feature = "vael-ansi")]
        "ansi" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:ansi\": (\n{}\n)(makeBag({{ __proto__: null, getEnv: ops.op_vael_ansi_fmt_get_env, isStdoutTty: ops.op_vael_ansi_is_stdout_tty, intrinsics }})) }});",
            vaeljs_builtins::ansi::INSTALLER_SOURCE
        ))),
        #[cfg(feature = "vael-fmt")]
        "fmt" => Some(cached_lazy_vael!(format!(
            "return makeBag((\n{}\n)(makeBag({{ __proto__: null, writeStdout: ops.op_vael_fmt_write_stdout, writeStderr: ops.op_vael_fmt_write_stderr, getEnv: ops.op_vael_ansi_fmt_get_env, isStdoutTty: ops.op_vael_ansi_is_stdout_tty, intrinsics }})));",
            vaeljs_builtins::fmt::INSTALLER_SOURCE
        ))),
        #[cfg(feature = "vael-slices")]
        "slices" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:slices\": (\n{}\n)(makeBag({{ __proto__: null, toUpper: getVaelChars().toUpper, toLower: getVaelChars().toLower, intrinsics }})) }});",
            vaeljs_builtins::slices::FACTORY_SOURCE
        ))),
        #[cfg(feature = "vael-db")]
        "db" => Some(cached_lazy_vael!(format!(
            "const dbHandles = new WeakMap();\nconst dbInternalBridge = {{ __proto__: null }};\nconst dbFinalizers = typeof FinalizationRegistry === \"function\" ? new FinalizationRegistry((id) => {{ try {{ ops.op_vael_db_close_sync(id); }} catch {{}} }}) : null;\nconst dbCustomFinalizers = typeof FinalizationRegistry === \"function\" ? new FinalizationRegistry((cleanup) => {{ try {{ cleanup(); }} catch {{}} }}) : null;\nconst db = (\n{}\n)(makeBag({{ __proto__: null, ops, isProxy: ops.op_vael_db_is_proxy, WeakMap, WeakSet, weakMapGet, weakMapSet, weakSetAdd, weakSetHas, objectFreeze: freeze, bootPromise: Promise, bootUint8Array: Uint8Array, bootDate: Date, bootDateGetTime: dateGetTime, bootTypedArrayToStringTagGet: typedArrayToStringTagGet, bootTypedArrayBufferGet: typedArrayBufferGet, bootTypedArrayByteOffsetGet: typedArrayByteOffsetGet, bootTypedArrayByteLengthGet: typedArrayByteLengthGet, bootUint8Set: uint8Set, bootReflectApply: bootstrapReflectApply, bootObjectDefineProperty: defineProperty, bootObjectGetOwnPropertyDescriptor: objectGetOwnPropertyDescriptor, bootObjectGetPrototypeOf, bootStringCharCodeAt, bootPromisePrototypeConstructorDesc, bootPromiseSpeciesDesc, bootSymbolSpecies, bootReflectOwnKeys, bootObjectKeys, bootObjectHasOwn, bootArrayIsArray: arrayIsArray, bootNumber: Number, bootString: String, bootBigInt: BigInt, bootObjectCreate: objectCreate, bootWeakMap: WeakMap, bootDateNow: dateNow, bootSetTimeout: setTimeoutFn, bootClearTimeout: clearTimeoutFn, bootNumberIsSafeInteger: numberIsSafeInteger, bootMathRandom: mathRandomFn, dbInternalBridge, registerHandle: (handle, meta) => weakMapSet(dbHandles, handle, meta), registerFinalizer: (handle, id) => {{ if (dbFinalizers === null) return null; const token = {{ __proto__: null }}; registryRegister(dbFinalizers, handle, id, token); return token; }}, unregisterFinalizer: (token) => {{ if (dbFinalizers !== null && token !== null && token !== undefined) registryUnregister(dbFinalizers, token); }}, registerCustomFinalizer: (handle, cleanup) => {{ if (dbCustomFinalizers === null) return null; const token = {{ __proto__: null }}; registryRegister(dbCustomFinalizers, handle, cleanup, token); return token; }}, unregisterCustomFinalizer: (token) => {{ if (dbCustomFinalizers !== null && token !== null && token !== undefined) registryUnregister(dbCustomFinalizers, token); }} }}));\nconst dbMigrate = (\n{}\n)(makeBag({{ __proto__: null, ops, isProxy: ops.op_vael_db_is_proxy, DbError: db.DbError, objectFreeze: freeze, objectHasOwn: bootObjectHasOwn, bootObjectHasOwn, bootArrayIsArray: arrayIsArray, callNativeOp: dbInternalBridge.callNativeOp, pinPromise: dbInternalBridge.pinPromise, dbInternalBridge, bootObjectGetPrototypeOf, bootObjectKeys, bootObjectGetOwnPropertyDescriptor: objectGetOwnPropertyDescriptor, bootStringCharCodeAt, bootReflectApply: bootstrapReflectApply, bootObjectDefineProperty: defineProperty, bootNumber: Number, bootString: String, bootBigInt: BigInt, bootObjectCreate: objectCreate, bootWeakMap: WeakMap, weakMapGet, weakMapSet, bootDateNow: dateNow, bootSetTimeout: setTimeoutFn, bootClearTimeout: clearTimeoutFn, bootNumberIsSafeInteger: numberIsSafeInteger, bootMathRandom: mathRandomFn, bootPromise: Promise, getHandle: (handle) => weakMapGet(dbHandles, handle) }}));\nreturn makeBag({{ __proto__: null, \"vael:db\": db, \"vael:db/migrate\": dbMigrate }});",
            vaeljs_builtins::db::INSTALLER_SOURCE,
            vaeljs_builtins::db::MIGRATE_INSTALLER_SOURCE
        ))),
        #[cfg(feature = "vael-env")]
        "env" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:os/env\": (\n{ENV_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops, markExpandLimitError, arrayIsArray, numberIsSafeInteger, Proxy, RegExp, FinalizationRegistry }})) }});"
        ))),
        #[cfg(feature = "vael-config")]
        "config" => Some(cached_lazy_vael!({
            // Both facades are created in this one factory so they can
            // share a private credential WeakMap through the bootstrap
            // bridge closure — never a public realm-global registry.
            let kp = if cfg!(all(feature = "config-keepass", not(target_arch = "wasm32"))) {
                format!(
                    ", \"vael:config/keepass\": ((\n{}\n))(makeBag({{ __proto__: null, objectFreeze: freeze, objectDefineProperty, objectCreate, objectKeys: primordials.objectKeys, objectGetOwnPropertyDescriptor, objectGetPrototypeOf, objectProto, arrayIsArray, jsonParse: primordials.jsonParse, jsonStringify: primordials.jsonStringify, Number, numberIsFinite: primordials.numberIsFinite, numberIsInteger: primordials.numberIsInteger, numberIsSafeInteger, maxSafeInteger: primordials.maxSafeInteger, BigInt: primordials.BigInt, String, Set, setHas: primordials.setHas, setAdd: primordials.setAdd, setDelete: primordials.setDelete, stringSplit: primordials.stringSplit, stringIncludes: primordials.stringIncludes, stringCharCodeAt: primordials.stringCharCodeAt, stringSlice: primordials.stringSlice, arrayJoin: primordials.arrayJoin, arrayPush: primordials.arrayPush, WeakMap, weakMapGet, weakMapSet, weakMapHas, weakMapDelete, Promise, Error, isProxy: ops.op_vael_config_is_proxy, keepassCreds, ConfigError: cfg.ConfigError }}))",
                    vaeljs_std::config::JS_KEEPASS_FACADE
                )
            } else {
                String::new()
            };
            format!(
                "const keepassCreds = new WeakMap();\nconst cfg = ((\n{}\n))(makeBag({{ __proto__: null, loadNative: ops.op_vael_config_load, loadNativeAsync: ops.op_vael_config_load_async, isProxy: ops.op_vael_config_is_proxy, enabledProviders: ops.op_vael_config_providers(), jsonParse: primordials.jsonParse, jsonStringify: primordials.jsonStringify, objectFreeze: freeze, objectDefineProperty, objectCreate, objectKeys: primordials.objectKeys, objectGetOwnPropertyDescriptor, objectGetPrototypeOf, objectProto, arrayIsArray, Number, numberIsFinite: primordials.numberIsFinite, numberIsInteger: primordials.numberIsInteger, numberIsSafeInteger, maxSafeInteger: primordials.maxSafeInteger, BigInt: primordials.BigInt, String, Set, setHas: primordials.setHas, setAdd: primordials.setAdd, setDelete: primordials.setDelete, stringSplit: primordials.stringSplit, stringIncludes: primordials.stringIncludes, stringCharCodeAt: primordials.stringCharCodeAt, stringSlice: primordials.stringSlice, arrayJoin: primordials.arrayJoin, arrayPush: primordials.arrayPush, WeakMap, weakMapGet, weakMapSet, weakMapHas, weakMapDelete, Promise, Error, inspectSym: Symbol.for(\"nodejs.util.inspect.custom\"), keepassCreds }}));\nreturn makeBag({{ __proto__: null, \"vael:config\": cfg, \"vael:config/dotenv\": makeBag({{ dotenvFile: cfg.dotenvFile }}), \"vael:config/env\": makeBag({{ env: cfg.env }}), \"vael:config/json\": makeBag({{ jsonFile: cfg.jsonFile }}), \"vael:config/jsonc\": makeBag({{ jsoncFile: cfg.jsoncFile }}), \"vael:config/map\": makeBag({{ map: cfg.map }}), \"vael:config/toml\": makeBag({{ tomlFile: cfg.tomlFile }}), \"vael:config/yaml\": makeBag({{ yamlFile: cfg.yamlFile }}){kp} }});",
                vaeljs_std::config::JS_FACADE
            )
        })),
        #[cfg(feature = "vael-dotenv")]
        "dotenv" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:dotenv\": (\n{DOTENV_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops, env: {}, isExpandLimitError }})) }});",
            if cfg!(feature = "vael-env") {
                "getBuiltIn(\"vael:os/env\") ?? null"
            } else {
                "null"
            }
        ))),
        #[cfg(feature = "vael-exec")]
        "exec" => Some(cached_lazy_vael!({
            let extra = if cfg!(not(target_arch = "wasm32")) {
                ", \"vael:exec/script\": m.script, \"vael:exec/sh\": m.runners.sh, \"vael:exec/bash\": m.runners.bash, \"vael:exec/pwsh\": m.runners.pwsh, \"vael:exec/powershell\": m.runners.powershell, \"vael:exec/cmd\": m.runners.cmd, \"vael:exec/python\": m.runners.python, \"vael:exec/uv\": m.runners.uv, \"vael:exec/node\": m.runners.node, \"vael:exec/deno\": m.runners.deno, \"vael:exec/bun\": m.runners.bun, \"vael:exec/go\": m.runners.go, \"vael:exec/dotnet\": m.runners.dotnet, \"vael:exec/ruby\": m.runners.ruby"
            } else {
                ""
            };
            format!(
                "const m = (\n{EXEC_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops, primordials, intrinsics, FinalizationRegistry, makeError, makeTypeError, makeRegExp: RegExp, makeUint8Array, freeze, defineProperty, objectGetOwnPropertyDescriptor, objectGetPrototypeOf, hasOwn, arrayIsArray, typedArrayByteLength, registryRegister, registryUnregister, abortSignalCtor, abortSignalAbortedGet, eventTargetAddEventListener, eventTargetRemoveEventListener, signalState: intrinsics.abortSignalSlot && typeof intrinsics.abortSignalSlot.signalState === \"function\" ? intrinsics.abortSignalSlot.signalState : null, signalSubscribe: intrinsics.abortSignalSlot && typeof intrinsics.abortSignalSlot.subscribe === \"function\" ? intrinsics.abortSignalSlot.subscribe : null }}));\nreturn makeBag({{ __proto__: null, \"vael:exec\": m.exec{extra} }});"
            )
        })),
        #[cfg(feature = "vael-fetch")]
        "fetch" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:fetch\": (\n{FETCH_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops, makeUint8Array, taByteLength: typedArrayByteLength, uint8Set: typedArraySet, typedArrayIndexOf, typedArrayToStringTag, uint8Slice, stringToLowerCase, arrayIsArray, fetchInstrumentation, signalState: intrinsics.abortSignalSlot && typeof intrinsics.abortSignalSlot.signalState === \"function\" ? intrinsics.abortSignalSlot.signalState : null, signalSubscribe: intrinsics.abortSignalSlot && typeof intrinsics.abortSignalSlot.subscribe === \"function\" ? intrinsics.abortSignalSlot.subscribe : null }})) }});"
        ))),
        #[cfg(feature = "vael-s3")]
        "s3" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:s3\": (\n{}\n)(makeBag({{ __proto__: null, callSync: ops.op_vael_s3_call, callAsync: ops.op_vael_s3_call_async, cancelOp: ops.op_vael_s3_cancel, streamOpen: ops.op_vael_s3_stream_open, streamRead: ops.op_vael_s3_stream_read, streamClose: ops.op_vael_s3_stream_close, envGet: ops.op_vael_s3_env_get, isProxy: ops.op_vael_s3_is_proxy }})) }});",
            vaeljs_std::s3::JS_FACADE
        ))),
        #[cfg(feature = "vael-html")]
        "html" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:html\": (\n{HTML_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops, primordials, Error, TypeError, RangeError, String, Symbol, FinalizationRegistry }})) }});"
        ))),
        #[cfg(feature = "vael-http")]
        "http" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:http\": (\n{HTTP_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops, console: getBuiltIn(\"vael:console\"), intrinsics, primordials, Error, TypeError, RangeError, URIError: intrinsics.NativeURIError ?? null, String, Number, Uint8Array, WeakMap, WeakSet, Set, Promise, Array, Object, Math, JSON, Symbol, FinalizationRegistry, defineProperty, freeze, makeError, makeTypeError, makeRangeError, makeUint8Array, typedArrayIndexOf, typedArraySet, typedArrayByteLength, typedArrayToStringTag, uint8Slice, stringToLowerCase, weakMapGet, weakMapSet, weakMapHas, weakSetHas, weakSetAdd, weakSetDelete, promiseThen, functionCall, registryRegister, registryUnregister, httpBootstrap: typeof __vaelHttpBootstrap === \"object\" && __vaelHttpBootstrap !== null ? __vaelHttpBootstrap : null, inspectWebResponseBody: intrinsics.httpInspectSlot && typeof intrinsics.httpInspectSlot.inspectWebResponseBody === \"function\" ? intrinsics.httpInspectSlot.inspectWebResponseBody : null, WebResponse: intrinsics.httpResponseCtor ?? null, setTimeoutFn: intrinsics.httpSetTimeoutFn ?? null, clearTimeoutFn: intrinsics.httpClearTimeoutFn ?? null }})) }});"
        ))),
        #[cfg(feature = "vael-template")]
        "template" => Some(cached_lazy_vael!(format!(
            "{}\nreturn makeBag({{ __proto__: null, \"vael:template\": template }});",
            include_str!("builtins/template.js")
        ))),
        #[cfg(feature = "vael-unix")]
        "unix" => Some(cached_lazy_vael!(format!(
            "const m = (\n{UNIX_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }}));\nreturn makeBag({{ __proto__: null, \"vael:unix/rlimit\": m.rlimit, \"vael:unix/signals\": m.signals, \"vael:unix/user\": m.user }});"
        ))),
        #[cfg(feature = "vael-linux")]
        "linux" => Some(cached_lazy_vael!(format!(
            "const m = (\n{LINUX_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }}));\nreturn makeBag({{ __proto__: null, \"vael:linux/keyring\": m.keyring, \"vael:linux/libsecret\": m.libsecret, \"vael:linux/mounts\": m.mounts, \"vael:linux/systemd\": m.systemd }});"
        ))),
        #[cfg(feature = "vael-darwin")]
        "darwin" => Some(cached_lazy_vael!(format!(
            "const m = (\n{DARWIN_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }}));\nreturn makeBag({{ __proto__: null, \"vael:darwin/keychain\": m.keychain, \"vael:darwin/launchd\": m.launchd, \"vael:darwin/plist\": m.plist }});"
        ))),
        #[cfg(all(feature = "vael-darwin-plist", not(feature = "vael-darwin")))]
        "darwin-plist" => Some(cached_lazy_vael!(format!(
            "const m = (\n{DARWIN_PLIST_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }}));\nreturn makeBag({{ __proto__: null, \"vael:darwin/plist\": m.plist }});"
        ))),
        #[cfg(feature = "vael-freebsd")]
        "freebsd" => Some(cached_lazy_vael!(format!(
            "const m = (\n{FREEBSD_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }}));\nreturn makeBag({{ __proto__: null, \"vael:freebsd/jails\": m.jails, \"vael:freebsd/rc\": m.rc }});"
        ))),
        #[cfg(feature = "vael-os-facades")]
        "os_facades" => Some(cached_lazy_vael!(format!(
            "const m = (\n{OS_FACADES_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }}));\nreturn makeBag({{ __proto__: null, \"vael:os/keyring\": m.keyring, \"vael:os/service\": m.service }});"
        ))),
        #[cfg(feature = "vael-win32")]
        "win32" => Some(cached_lazy_vael!(format!(
            "const m = (\n{WIN32_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops, FinalizationRegistry, registryRegister, registryUnregister }}));\nreturn makeBag({{ __proto__: null, \"vael:win32/accounts\": m.accounts, \"vael:win32/cred\": m.cred, \"vael:win32/env\": m.env, \"vael:win32/pe\": m.pe, \"vael:win32/registry\": m.registry, \"vael:win32/scheduler\": m.scheduler, \"vael:win32/service\": m.service, \"vael:win32/shortcut\": m.shortcut }});"
        ))),
        #[cfg(all(feature = "vael-win32-pe", not(feature = "vael-win32")))]
        "win32-pe" => Some(cached_lazy_vael!(format!(
            "const m = (\n{WIN32_PE_IMPL_SOURCE}\n)(makeBag({{ __proto__: null, ops }}));\nreturn makeBag({{ __proto__: null, \"vael:win32/pe\": m.pe }});"
        ))),
        #[cfg(feature = "vael-redis")]
        "redis" => Some(cached_lazy_vael!(format!(
            "{}\nreturn makeBag({{ __proto__: null, \"vael:redis\": redis }});",
            crate::messaging::REDIS_IMPL_SOURCE
        ))),
        #[cfg(feature = "vael-nats")]
        "nats" => Some(cached_lazy_vael!(format!(
            "{}\nreturn makeBag({{ __proto__: null, \"vael:nats\": nats }});",
            crate::messaging::NATS_IMPL_SOURCE
        ))),
        #[cfg(feature = "vael-amqp")]
        "amqp" => Some(cached_lazy_vael!(format!(
            "{}\nreturn makeBag({{ __proto__: null, \"vael:amqp\": amqp }});",
            crate::messaging::AMQP_IMPL_SOURCE
        ))),
        #[cfg(feature = "vael-error")]
        "error" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:error\": (\n{}\n)(makeBag({{ __proto__: null }})) }});",
            vaeljs_builtins::error::INSTALLER_SOURCE
        ))),
        #[cfg(feature = "vael-results")]
        "results" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:results\": (\n{}\n)(makeBag({{ __proto__: null, error: getBuiltIn(\"vael:error\"), getModule: undefined, isNativePromise: coreIsPromise, createCancellationSource: undefined }})) }});",
            vaeljs_builtins::results::INSTALLER_SOURCE
        ))),
        #[cfg(feature = "vael-concurrency")]
        "concurrency" => Some(cached_lazy_vael!(format!(
            "return makeBag({{ __proto__: null, \"vael:concurrency\": (\n{}\n)(makeBag({{ __proto__: null, error: getBuiltIn(\"vael:error\"), results: getBuiltIn(\"vael:results\"), getModule: undefined, isNativePromise: coreIsPromise, createTimer: (ms, onFire, unref) => coreCreateTimer(onFire, ms, undefined, false, !unref, false), cancelTimer: (timer) => coreCancelTimer(timer) }}), promiseHooks) }});",
            vaeljs_builtins::concurrency::INSTALLER_SOURCE
        ))),
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        "telemetry" => Some(cached_lazy_vael!(format!(
            "const installOtel = (\n{otel}\n);\nconst otelTimerHandles = new Map();\nlet otelNextTimerHandle = 1;\nconst otelTimer = {{ schedule: (ms, cb, unref) => {{ try {{ let handle = 0; const wrapped = (...args) => {{ if (handle !== 0) primordials.mapDelete(otelTimerHandles, handle); return cb(...args); }}; const timer = coreCreateTimer(wrapped, ms, undefined, false, !unref, false); handle = otelNextTimerHandle++; primordials.mapSet(otelTimerHandles, handle, timer); return '{{\"ok\":true,\"value\":' + handle + '}}'; }} catch {{ return '{{\"ok\":false,\"code\":\"VAEL_OTEL_UNAVAILABLE\"}}'; }} }}, cancelTimer: (handle) => {{ try {{ const timer = primordials.mapGet(otelTimerHandles, handle); if (timer !== undefined) {{ primordials.mapDelete(otelTimerHandles, handle); coreCancelTimer(timer); }} return '{{\"ok\":true}}'; }} catch {{ return '{{\"ok\":false,\"code\":\"VAEL_OTEL_INTERNAL\"}}'; }} }} }};\nconst otelOps = makeBag({{ __proto__: null, prepare: ops.op_vael_otel_prepare, activate: ops.op_vael_otel_activate, enqueue: ops.op_vael_otel_enqueue, noteDrop: ops.op_vael_otel_note_drop, begin: ops.op_vael_otel_begin, remaining: ops.op_vael_otel_remaining, seal: ops.op_vael_otel_seal, release: ops.op_vael_otel_release, poll: ops.op_vael_otel_poll, cancel: ops.op_vael_otel_cancel, stats: ops.op_vael_otel_stats, isProxy: ops.op_vael_otel_is_proxy, schedule: otelTimer.schedule, cancelTimer: otelTimer.cancelTimer }});\nconst otelAllowed = ops.op_vael_telemetry_otel_allowed();\nconst logFileAllowed = ops.op_vael_telemetry_log_file_allowed();\nconst telemetry = (\n{}\n)(makeBag({{ __proto__: null, primordials, installOtel: otelAllowed ? installOtel : undefined, otelOps: otelAllowed ? otelOps : undefined, otelAllowed, print, getEnv: ops.op_vael_ansi_fmt_get_env, isStdoutTty: ops.op_vael_ansi_is_stdout_tty, setPromiseHooks: Deno.core.setPromiseHooks, hostLocked: ops.op_vael_telemetry_host_locked(), emitTracing: ops.op_vael_telemetry_emit_tracing, hostSink: ops.op_vael_telemetry_has_host_sink() ? ops.op_vael_telemetry_host_sink : undefined, getDiagnosticsChannelModule: () => getBuiltIn(\"node:diagnostics_channel\"), logFileSupported: logFileAllowed, logFileOpen: logFileAllowed ? ops.op_vael_log_file_open : undefined, logFileWrite: logFileAllowed ? ops.op_vael_log_file_write : undefined, logFileFlush: logFileAllowed ? ops.op_vael_log_file_flush : undefined, logFileClose: logFileAllowed ? ops.op_vael_log_file_close : undefined, fetchInstrumentation }}), promiseHooks);\nreturn makeBag({{ __proto__: null, \"vael:log\": telemetry.log, \"vael:log/json\": telemetry.logJson, {log_file_entry} \"vael:trace\": telemetry.trace, \"vael:metrics\": telemetry.metrics, \"vael:otel\": telemetry.otel }});",
            vaeljs_builtins::telemetry::INSTALLER_SOURCE,
            otel = vaeljs_builtins::telemetry::OTEL_INSTALLER_SOURCE,
            log_file_entry = LOG_FILE_BAG_ENTRY
        ))),
        #[cfg(all(
            any(feature = "vael-log", feature = "vael-trace", feature = "vael-metrics"),
            not(all(feature = "vael-otel", not(target_arch = "wasm32")))
        ))]
        "telemetry" => Some(cached_lazy_vael!(format!(
            "const logFileAllowed = ops.op_vael_telemetry_log_file_allowed();\nconst telemetry = (\n{}\n)(makeBag({{ __proto__: null, primordials, print, getEnv: ops.op_vael_ansi_fmt_get_env, isStdoutTty: ops.op_vael_ansi_is_stdout_tty, setPromiseHooks: Deno.core.setPromiseHooks, hostLocked: ops.op_vael_telemetry_host_locked(), emitTracing: ops.op_vael_telemetry_emit_tracing, hostSink: ops.op_vael_telemetry_has_host_sink() ? ops.op_vael_telemetry_host_sink : undefined, getDiagnosticsChannelModule: () => getBuiltIn(\"node:diagnostics_channel\"), logFileSupported: logFileAllowed, logFileOpen: logFileAllowed ? ops.op_vael_log_file_open : undefined, logFileWrite: logFileAllowed ? ops.op_vael_log_file_write : undefined, logFileFlush: logFileAllowed ? ops.op_vael_log_file_flush : undefined, logFileClose: logFileAllowed ? ops.op_vael_log_file_close : undefined, fetchInstrumentation }}), promiseHooks);\nreturn makeBag({{ __proto__: null, \"vael:log\": telemetry.log, \"vael:log/json\": telemetry.logJson, {log_file_entry} \"vael:trace\": telemetry.trace, \"vael:metrics\": telemetry.metrics }});",
            vaeljs_builtins::telemetry::INSTALLER_SOURCE,
            log_file_entry = LOG_FILE_BAG_ENTRY
        ))),
        #[cfg(feature = "vael-resilience")]
        "resilience" => Some(cached_lazy_vael!(format!(
            "return makeBag((\n{}\n)(makeBag({{ __proto__: null, error: getBuiltIn(\"vael:error\"), results: getBuiltIn(\"vael:results\"), concurrency: getBuiltIn(\"vael:concurrency\"), getModule: undefined, isNativePromise: coreIsPromise, observePromise, nowMs: ops.op_vael_monotonic_now_ms }})));",
            vaeljs_builtins::resilience::INSTALLER_SOURCE
        ))),
        _ => None,
    }
}

#[op2(reentrant)]
pub fn op_vael_load_factory<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    #[string] group: &str,
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let Some(src) = lazy_vael_factory_source(group) else {
        return Err(JsErrorBox::type_error(format!(
            "unknown or disabled built-in module group: {group}"
        )));
    };
    // The private Redis error-envelope symbol reaches the facade only
    // through the frozen bootstrap `vaelEnv` bag (captured once in
    // `vael.js` via the one-shot `op_vael_redis_take_error_symbol`);
    // `globalThis` is never read or written here.
    eval_static_v8(scope, src, group).map_err(JsErrorBox::generic)
}

type TelemetrySinkFn = dyn Fn(&str, &str, &str) + Send + Sync;

/// Host-owned telemetry event sink invoked with `(level, target, message)`.
#[derive(Clone)]
pub(crate) struct TelemetrySink(std::sync::Arc<TelemetrySinkFn>);

impl TelemetrySink {
    pub(crate) fn new<F>(sink: F) -> Self
    where
        F: Fn(&str, &str, &str) + Send + Sync + 'static,
    {
        Self(std::sync::Arc::new(sink))
    }

    pub(crate) fn emit(&self, level: &str, target: &str, message: &str) {
        (self.0)(level, target, message);
    }
}

impl std::fmt::Debug for TelemetrySink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TelemetrySink(..)")
    }
}

/// Host-configured telemetry state for one isolate: whether the embedder
/// locked the default `vael:log`/`vael:trace`/`vael:metrics` providers via
/// `RuntimeOptions::with_telemetry_provider_lock`, and an optional host sink
/// configured via `RuntimeOptions::with_telemetry_sink`.
#[derive(Debug, Clone)]
pub(crate) struct TelemetryHostState {
    /// Whether JavaScript provider replacement is locked.
    pub locked: bool,
    /// Optional host-owned telemetry event sink `(level, target, message)`.
    pub sink: Option<TelemetrySink>,
    /// Whether the native `vael:otel` capability is permitted by builtin policy.
    pub otel_allowed: bool,
    /// Whether the native `vael:log/file` sink is permitted by builtin policy.
    pub log_file_allowed: bool,
}

/// Whether the host locked the telemetry default providers for this isolate.
#[op2(fast)]
pub fn op_vael_telemetry_host_locked(state: &mut OpState) -> bool {
    state
        .try_borrow::<TelemetryHostState>()
        .is_some_and(|host| host.locked)
}

/// Whether the native `vael:otel` capability is permitted by builtin policy.
#[op2(fast)]
pub fn op_vael_telemetry_otel_allowed(state: &mut OpState) -> bool {
    state
        .try_borrow::<TelemetryHostState>()
        .is_some_and(|host| host.otel_allowed)
}

/// Whether the native `vael:log/file` capability is permitted by builtin policy.
#[op2(fast)]
pub fn op_vael_telemetry_log_file_allowed(state: &mut OpState) -> bool {
    state
        .try_borrow::<TelemetryHostState>()
        .is_some_and(|host| host.log_file_allowed)
}

/// Whether the host configured an explicit telemetry sink for this isolate.
#[op2(fast)]
pub fn op_vael_telemetry_has_host_sink(state: &mut OpState) -> bool {
    state
        .try_borrow::<TelemetryHostState>()
        .is_some_and(|host| host.sink.is_some())
}

/// Forwards a JavaScript telemetry event `(level, target, message)` to the
/// host-owned sink configured via `RuntimeOptions::with_telemetry_sink`.
#[op2(fast)]
pub fn op_vael_telemetry_host_sink(
    state: &mut OpState,
    #[string] level: &str,
    #[string] target: &str,
    #[string] message: &str,
) {
    let sink = state
        .try_borrow::<TelemetryHostState>()
        .and_then(|host| host.sink.clone());
    if let Some(sink) = sink {
        sink.emit(level, target, message);
    }
}

/// Forwards a JavaScript telemetry event `(level, target, message)` to the
/// process-wide Rust `tracing` dispatcher when the host application has
/// installed a subscriber. Never installs a subscriber itself.
#[op2(fast)]
pub fn op_vael_telemetry_emit_tracing(
    #[string] level: &str,
    #[string] target: &str,
    #[string] message: &str,
) {
    #[cfg(any(feature = "vael-log", feature = "vael-trace", feature = "vael-metrics"))]
    {
        vaeljs_builtins::telemetry::emit_tracing_event(
            vaeljs_builtins::telemetry::TracingSeverity::parse(level),
            target,
            message,
        );
    }
    #[cfg(not(any(feature = "vael-log", feature = "vael-trace", feature = "vael-metrics")))]
    {
        let _ = (level, target, message);
    }
}

/// Per-isolate bounded native log-file sink state for `vael:log/file`.
/// The table drops with the isolate, closing every open handle.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct LogFileHostState(pub(crate) std::sync::Mutex<vaeljs_std::log_file::LogFileTable>);

#[cfg(not(target_arch = "wasm32"))]
fn with_log_file_table<R>(
    state: &mut OpState,
    f: impl FnOnce(
        &mut vaeljs_std::log_file::LogFileTable,
    ) -> Result<R, vaeljs_std::log_file::LogFileError>,
) -> Result<R, JsErrorBox> {
    // Defense in depth: the JS facade only installs these ops when the
    // host policy allows the sink, but re-check here so a leaked op
    // reference can never reach the filesystem sink when disallowed.
    let log_file_allowed = state
        .try_borrow::<TelemetryHostState>()
        .is_some_and(|host| host.log_file_allowed);
    if !log_file_allowed {
        return Err(JsErrorBox::generic(
            "vael:log/file is not available on this platform",
        ));
    }
    if state.try_borrow::<LogFileHostState>().is_none() {
        state.put(LogFileHostState(std::sync::Mutex::new(
            vaeljs_std::log_file::LogFileTable::new(),
        )));
    }
    let host = state
        .try_borrow::<LogFileHostState>()
        .expect("log file host state installed");
    let mut table = host
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut table).map_err(|err| JsErrorBox::generic(err.to_string()))
}

/// Opens a `vael:log/file` sink file and returns its handle id.
#[cfg(not(target_arch = "wasm32"))]
#[op2(fast)]
pub fn op_vael_log_file_open(
    state: &mut OpState,
    #[string] path: &str,
    max_bytes: u32,
    max_files: u32,
    append: bool,
) -> Result<u32, JsErrorBox> {
    let opts = vaeljs_std::log_file::LogFileOptions {
        max_bytes: u64::from(max_bytes),
        max_files,
        append,
    };
    let path = std::path::Path::new(path).to_path_buf();
    with_log_file_table(state, |table| table.open(&path, &opts))
}

/// Unsupported-platform stub (wasm32 has no filesystem sink).
#[cfg(target_arch = "wasm32")]
#[op2(fast)]
pub fn op_vael_log_file_open(
    _state: &mut OpState,
    #[string] _path: &str,
    _max_bytes: u32,
    _max_files: u32,
    _append: bool,
) -> Result<u32, JsErrorBox> {
    Err(JsErrorBox::generic(
        "vael:log/file is not available on this platform",
    ))
}

/// Writes one capped line to a `vael:log/file` handle.
#[cfg(not(target_arch = "wasm32"))]
#[op2(fast)]
pub fn op_vael_log_file_write<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    id: u32,
    line: v8::Local<'s, v8::String>,
) -> Result<(), JsErrorBox> {
    // Pre-copy length check: V8's own UTF-8 byte count (this binding
    // has no `utf8_length_v2`) rejects oversized lines before the
    // lossy Rust copy below allocates or converts anything.
    if line.utf8_length(scope) > vaeljs_std::log_file::MAX_LOG_LINE_BYTES {
        return Err(JsErrorBox::generic("log line exceeds maximum size"));
    }
    let line = line.to_rust_string_lossy(scope);
    with_log_file_table(state, |table| table.write(id, &line))
}

/// Unsupported-platform stub (wasm32 has no filesystem sink).
#[cfg(target_arch = "wasm32")]
#[op2(fast)]
pub fn op_vael_log_file_write(
    _state: &mut OpState,
    _id: u32,
    #[string] _line: &str,
) -> Result<(), JsErrorBox> {
    Err(JsErrorBox::generic(
        "vael:log/file is not available on this platform",
    ))
}

/// Flushes a `vael:log/file` handle (`sync_data`).
#[cfg(not(target_arch = "wasm32"))]
#[op2(fast)]
pub fn op_vael_log_file_flush(state: &mut OpState, id: u32) -> Result<(), JsErrorBox> {
    with_log_file_table(state, |table| table.flush(id))
}

/// Unsupported-platform stub (wasm32 has no filesystem sink).
#[cfg(target_arch = "wasm32")]
#[op2(fast)]
pub fn op_vael_log_file_flush(_state: &mut OpState, _id: u32) -> Result<(), JsErrorBox> {
    Err(JsErrorBox::generic(
        "vael:log/file is not available on this platform",
    ))
}

/// Closes a `vael:log/file` handle (idempotent).
#[cfg(not(target_arch = "wasm32"))]
#[op2(fast)]
pub fn op_vael_log_file_close(state: &mut OpState, id: u32) -> Result<(), JsErrorBox> {
    with_log_file_table(state, |table| table.close(id))
}

/// Unsupported-platform stub (wasm32 has no filesystem sink).
#[cfg(target_arch = "wasm32")]
#[op2(fast)]
pub fn op_vael_log_file_close(_state: &mut OpState, _id: u32) -> Result<(), JsErrorBox> {
    Err(JsErrorBox::generic(
        "vael:log/file is not available on this platform",
    ))
}

/// Bootstrap-captured `RegExp.prototype` flag getters. They read internal slots
/// when called with a regexp receiver and are never the `flags` getter, which
/// re-reads public properties.
struct ConsoleRegexpInspect {
    getters: Vec<(u8, v8::Global<v8::Function>)>,
}

fn capture_regexp_flag_getters(
    scope: &mut v8::PinScope<'_, '_>,
) -> Option<Vec<(u8, v8::Global<v8::Function>)>> {
    let context = scope.get_current_context();
    let global = context.global(scope);
    let regexp_key = v8::String::new(scope, "RegExp")?;
    let ctor = global.get(scope, regexp_key.into())?.to_object(scope)?;
    let proto_key = v8::String::new(scope, "prototype")?;
    let proto = ctor.get(scope, proto_key.into())?.to_object(scope)?;
    let get_key = v8::String::new(scope, "get")?;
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
    let mut getters = Vec::with_capacity(names.len());
    for (name, letter) in names {
        let key = v8::String::new(scope, name)?;
        let Some(descriptor) = proto.get_own_property_descriptor(scope, key.into()) else {
            continue;
        };
        let Some(descriptor) = descriptor.to_object(scope) else {
            continue;
        };
        let Some(getter_value) = descriptor.get(scope, get_key.into()) else {
            continue;
        };
        let Ok(getter) = v8::Local::<v8::Function>::try_from(getter_value) else {
            continue;
        };
        getters.push((*letter, v8::Global::new(scope, getter)));
    }
    Some(getters)
}

/// Reports whether `value` is a Proxy without invoking any trap.
#[op2(fast)]
fn op_vael_console_is_proxy(value: v8::Local<v8::Value>) -> bool {
    value.is_proxy()
}

/// Native Error brand check. `Value::is_native_error` reads V8's error bit and
/// does not walk the prototype chain, so a Proxy installed as
/// `[[Prototype]]` cannot run `getPrototypeOf`.
#[op2(fast)]
fn op_vael_console_is_error(value: v8::Local<v8::Value>) -> bool {
    !value.is_proxy() && value.is_native_error()
}

/// Returns `[source, flags]` from a regexp's internal slots, or `null`.
///
/// Proxies and non-regexps return `null`. Source comes from V8's `GetSource`.
/// Flags are read by calling bootstrap-captured per-flag internal-slot getters,
/// never `RegExp.prototype.flags` or a property lookup on the receiver.
#[op2]
fn op_vael_console_regexp_parts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if value.is_proxy() {
        return v8::null(scope).into();
    }
    let Ok(regexp) = v8::Local::<v8::RegExp>::try_from(value) else {
        return v8::null(scope).into();
    };
    if !state.has::<ConsoleRegexpInspect>() {
        let getters = capture_regexp_flag_getters(scope).unwrap_or_default();
        state.put(ConsoleRegexpInspect { getters });
    }
    let getters: Vec<(u8, v8::Global<v8::Function>)> =
        state.borrow::<ConsoleRegexpInspect>().getters.clone();
    let source = regexp.get_source(scope);
    let mut flags = String::new();
    let receiver = value;
    for (letter, getter) in getters {
        let function = v8::Local::new(scope, &getter);
        let Some(result) = function.call(scope, receiver, &[]) else {
            continue;
        };
        if result.is_true() {
            flags.push(letter as char);
        }
    }
    let flags_value = v8::String::new(scope, &flags).unwrap_or_else(|| v8::String::empty(scope));
    let parts = v8::Array::new(scope, 2);
    let _ = parts.set_index(scope, 0, source.into());
    let _ = parts.set_index(scope, 1, flags_value.into());
    parts.into()
}

/// Own enumerable string keys, capped, with no prototype walk and no proxy traps.
///
/// Returns `null` for proxies and non-objects. Otherwise `[keys, truncated]`.
/// Arrays and typed arrays return an empty key list: the formatter indexes
/// `0..min(length, MAX_ITEMS)` directly and must not materialize index names.
/// Plain objects include numeric own keys (`IndexFilter::IncludeIndices`) so
/// `{ 0: "value", a: 1 }` matches QuickJS enumeration.
///
/// Checked against `deno_core` 0.414 / `v8` 150: `v8::Object::get_property_names`
/// and `get_own_property_names` take `GetPropertyNamesArgs` (mode, filter, index
/// filter, key conversion) and have no max-count. `v8::Object` exposes no
/// `GetOwnPropertyCount` and no bounded `KeyCollection`. The public bindings
/// therefore allocate the full own-name array; this op copies at most
/// `max_keys` entries into the returned array and drops the engine array.
#[op2]
fn op_vael_console_own_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    #[smi] max_keys: i32,
) -> v8::Local<'s, v8::Value> {
    if value.is_proxy() || !value.is_object() {
        return v8::null(scope).into();
    }
    let empty = |scope: &mut v8::PinScope<'s, '_>| {
        let keys = v8::Array::new_with_elements(scope, &[]);
        let truncated = v8::Boolean::new(scope, false).into();
        v8::Array::new_with_elements(scope, &[keys.into(), truncated]).into()
    };
    if value.is_array() || value.is_typed_array() || value.is_array_buffer_view() {
        return empty(scope);
    }
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
        return v8::null(scope).into();
    };
    let args = v8::GetPropertyNamesArgsBuilder::new()
        .mode(v8::KeyCollectionMode::OwnOnly)
        .property_filter(v8::PropertyFilter::ONLY_ENUMERABLE | v8::PropertyFilter::SKIP_SYMBOLS)
        .index_filter(v8::IndexFilter::IncludeIndices)
        .key_conversion(v8::KeyConversionMode::ConvertToString)
        .build();
    let names = {
        v8::tc_scope!(let tc, scope);
        object.get_property_names(tc, args).or_else(|| {
            object.get_own_property_names(
                tc,
                v8::GetPropertyNamesArgs {
                    property_filter: v8::PropertyFilter::ONLY_ENUMERABLE
                        | v8::PropertyFilter::SKIP_SYMBOLS,
                    key_conversion: v8::KeyConversionMode::ConvertToString,
                    ..Default::default()
                },
            )
        })
    };
    let Some(names) = names else {
        return empty(scope);
    };
    let len = names.length();
    let cap = u32::try_from(max_keys).unwrap_or(0).min(10_000);
    let take = len.min(cap);
    let truncated = len > cap;
    let mut elements = Vec::with_capacity(take as usize);
    for index in 0..take {
        elements.push(
            names
                .get_index(scope, index)
                .unwrap_or_else(|| v8::undefined(scope).into()),
        );
    }
    let keys = v8::Array::new_with_elements(scope, &elements);
    let truncated_value = v8::Boolean::new(scope, truncated).into();
    v8::Array::new_with_elements(scope, &[keys.into(), truncated_value]).into()
}

/// Captured at runtime construction so test leak detection can count ref'd
/// timers and in-flight ops without borrowing `OpState` re-entrantly.
pub(crate) struct VaelActivityFactory(pub deno_core::stats::RuntimeActivityStatsFactory);

/// Identities of active timers, intervals, and in-flight async ops.
///
/// Each entry is `t:<id>`, `i:<id>`, or `o:<id>`. A strict test compares the
/// set of identities, so clearing timer A and starting timer B is a leak even
/// when the net count stays the same. `deno_core::stats::RuntimeActivity`
/// already carries those unique ids; this op only formats them.
#[op2]
fn op_vael_test_active_work_ids<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: std::rc::Rc<std::cell::RefCell<OpState>>,
) -> v8::Local<'s, v8::Array> {
    let factory = {
        let borrowed = state.borrow();
        let Some(slot) = borrowed.try_borrow::<VaelActivityFactory>() else {
            return v8::Array::new(scope, 0);
        };
        slot.0.clone()
    };
    let filter = deno_core::stats::RuntimeActivityStatsFilter::default()
        .with_timers()
        .with_ops();
    let stats = factory.capture(&filter);
    let mut ids = Vec::new();
    for activity in stats.dump().active {
        match activity {
            deno_core::stats::RuntimeActivity::Timer(id, _) => ids.push(format!("t:{id}")),
            deno_core::stats::RuntimeActivity::Interval(id, _) => ids.push(format!("i:{id}")),
            deno_core::stats::RuntimeActivity::AsyncOp(id, _, _) => ids.push(format!("o:{id}")),
            deno_core::stats::RuntimeActivity::Resource(_, _, _) => {}
        }
    }
    let mut elements = Vec::with_capacity(ids.len());
    for id in &ids {
        let value = match v8::String::new(scope, id) {
            Some(text) => text.into(),
            None => v8::undefined(scope).into(),
        };
        elements.push(value);
    }
    v8::Array::new_with_elements(scope, &elements)
}

deno_core::extension!(
    vaeljs_builtins_lazy,
    ops = [
        op_vael_load_factory,
        op_vael_telemetry_host_locked,
        op_vael_telemetry_otel_allowed,
        op_vael_telemetry_log_file_allowed,
        op_vael_telemetry_has_host_sink,
        op_vael_telemetry_host_sink,
        op_vael_telemetry_emit_tracing,
        op_vael_log_file_open,
        op_vael_log_file_write,
        op_vael_log_file_flush,
        op_vael_log_file_close,
        op_vael_console_is_proxy,
        op_vael_console_is_error,
        op_vael_console_regexp_parts,
        op_vael_console_own_keys,
        op_vael_test_active_work_ids
    ],
    docs = "Private on-demand static script loader for built-in vael:* modules."
);

fn build_lazy_factories_init() -> String {
    let mut out = String::from("function registerEnabledLazyGroups(registerLazy) {\n");
    if cfg!(feature = "vael-archive") {
        out.push_str("        registerLazy(\"archive\", [\"vael:archive\"]);\n");
    }
    if cfg!(feature = "vael-keepass") {
        out.push_str("        registerLazy(\"keepass\", [\"vael:keepass\"]);\n");
    }
    if cfg!(feature = "vael-ansi") {
        out.push_str("        registerLazy(\"ansi\", [\"vael:ansi\"]);\n");
    }
    if cfg!(feature = "vael-fmt") {
        out.push_str("        registerLazy(\"fmt\", [\"vael:fmt\", \"vael:fmt/bytes\", \"vael:fmt/duration\", \"vael:fmt/inspect\", \"vael:fmt/printf\", \"vael:fmt/strip-ansi-code\"]);\n");
    }
    if cfg!(feature = "vael-slices") {
        out.push_str("        registerLazy(\"slices\", [\"vael:slices\"]);\n");
    }
    if cfg!(feature = "vael-db") {
        out.push_str("        registerLazy(\"db\", [\"vael:db\", \"vael:db/migrate\"]);\n");
    }
    if cfg!(feature = "vael-env") {
        out.push_str("        registerLazy(\"env\", [\"vael:os/env\"]);\n");
    }
    if cfg!(feature = "vael-dotenv") {
        out.push_str("        registerLazy(\"dotenv\", [\"vael:dotenv\"]);\n");
    }
    if cfg!(feature = "vael-config") {
        if cfg!(all(feature = "config-keepass", not(target_arch = "wasm32"))) {
            out.push_str(
                "        registerLazy(\"config\", [\"vael:config\", \"vael:config/dotenv\", \"vael:config/env\", \"vael:config/json\", \"vael:config/jsonc\", \"vael:config/keepass\", \"vael:config/map\", \"vael:config/toml\", \"vael:config/yaml\"]);\n",
            );
        } else {
            out.push_str(
                "        registerLazy(\"config\", [\"vael:config\", \"vael:config/dotenv\", \"vael:config/env\", \"vael:config/json\", \"vael:config/jsonc\", \"vael:config/map\", \"vael:config/toml\", \"vael:config/yaml\"]);\n",
            );
        }
    }
    if cfg!(feature = "vael-exec") {
        if cfg!(not(target_arch = "wasm32")) {
            out.push_str("        registerLazy(\"exec\", [\"vael:exec\", \"vael:exec/script\", \"vael:exec/sh\", \"vael:exec/bash\", \"vael:exec/pwsh\", \"vael:exec/powershell\", \"vael:exec/cmd\", \"vael:exec/python\", \"vael:exec/uv\", \"vael:exec/node\", \"vael:exec/deno\", \"vael:exec/bun\", \"vael:exec/go\", \"vael:exec/dotnet\", \"vael:exec/ruby\"]);\n");
        } else {
            out.push_str("        registerLazy(\"exec\", [\"vael:exec\"]);\n");
        }
    }
    if cfg!(feature = "vael-fetch") {
        out.push_str("        registerLazy(\"fetch\", [\"vael:fetch\"]);\n");
    }
    if cfg!(feature = "vael-s3") {
        out.push_str("        registerLazy(\"s3\", [\"vael:s3\"]);\n");
    }
    if cfg!(feature = "vael-html") {
        out.push_str("        registerLazy(\"html\", [\"vael:html\"]);\n");
    }
    if cfg!(feature = "vael-http") {
        out.push_str("        registerLazy(\"http\", [\"vael:http\"]);\n");
    }
    if cfg!(feature = "vael-template") {
        out.push_str("        registerLazy(\"template\", [\"vael:template\"]);\n");
    }
    if cfg!(feature = "vael-unix") {
        out.push_str("        registerLazy(\"unix\", [\"vael:unix/rlimit\", \"vael:unix/signals\", \"vael:unix/user\"]);\n");
    }
    if cfg!(feature = "vael-linux") {
        out.push_str("        registerLazy(\"linux\", [\"vael:linux/keyring\", \"vael:linux/libsecret\", \"vael:linux/mounts\", \"vael:linux/systemd\"]);\n");
    }
    if cfg!(feature = "vael-darwin") {
        out.push_str("        registerLazy(\"darwin\", [\"vael:darwin/keychain\", \"vael:darwin/launchd\", \"vael:darwin/plist\"]);\n");
    } else if cfg!(feature = "vael-darwin-plist") {
        out.push_str("        registerLazy(\"darwin-plist\", [\"vael:darwin/plist\"]);\n");
    }
    if cfg!(feature = "vael-freebsd") {
        out.push_str(
            "        registerLazy(\"freebsd\", [\"vael:freebsd/jails\", \"vael:freebsd/rc\"]);\n",
        );
    }
    if cfg!(feature = "vael-os-facades") {
        out.push_str(
            "        registerLazy(\"os_facades\", [\"vael:os/keyring\", \"vael:os/service\"]);\n",
        );
    }
    if cfg!(feature = "vael-win32") {
        out.push_str("        registerLazy(\"win32\", [\"vael:win32/accounts\", \"vael:win32/cred\", \"vael:win32/env\", \"vael:win32/pe\", \"vael:win32/registry\", \"vael:win32/scheduler\", \"vael:win32/service\", \"vael:win32/shortcut\"]);\n");
    } else if cfg!(feature = "vael-win32-pe") {
        out.push_str("        registerLazy(\"win32-pe\", [\"vael:win32/pe\"]);\n");
    }
    if cfg!(feature = "vael-redis") {
        out.push_str("        registerLazy(\"redis\", [\"vael:redis\"]);\n");
    }
    if cfg!(feature = "vael-nats") {
        out.push_str("        registerLazy(\"nats\", [\"vael:nats\"]);\n");
    }
    if cfg!(feature = "vael-amqp") {
        out.push_str("        registerLazy(\"amqp\", [\"vael:amqp\"]);\n");
    }
    if cfg!(feature = "vael-error") {
        out.push_str("        registerLazy(\"error\", [\"vael:error\"]);\n");
    }
    if cfg!(feature = "vael-results") {
        out.push_str("        registerLazy(\"results\", [\"vael:results\"]);\n");
    }
    if cfg!(feature = "vael-concurrency") {
        out.push_str("        registerLazy(\"concurrency\", [\"vael:concurrency\"]);\n");
    }
    if cfg!(any(
        feature = "vael-log",
        feature = "vael-trace",
        feature = "vael-metrics"
    )) {
        let mut specs = String::from("[");
        if cfg!(feature = "vael-log") {
            specs.push_str("\"vael:log\",");
        }
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        if cfg!(feature = "vael-log") {
            specs.push_str("\"vael:log/file\",");
        }
        if cfg!(feature = "vael-log") {
            specs.push_str("\"vael:log/json\",");
        }
        if cfg!(feature = "vael-trace") {
            specs.push_str("\"vael:trace\",");
        }
        if cfg!(feature = "vael-metrics") {
            specs.push_str("\"vael:metrics\",");
        }
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        if cfg!(feature = "vael-otel") {
            specs.push_str("\"vael:otel\",");
        }
        specs.push(']');
        out.push_str(&format!("        registerLazy(\"telemetry\", {specs});\n"));
    }
    if cfg!(feature = "vael-resilience") {
        out.push_str("        registerLazy(\"resilience\", [\"vael:resilience\", \"vael:resilience/http\"]);\n");
    }
    out.push_str("    }");
    out
}

fn substitute_vael_token(token: &str) -> Option<Cow<'static, str>> {
    match token {
        "__VAEL_FS_FACADE__" => Some(Cow::Borrowed(vaeljs_builtins::fs::FACADE_JS)),
        "__VAEL_FS_HOST__" => Some(Cow::Borrowed(crate::fs::HOST_JS)),
        OS_PLATFORM_TOKEN => Some(Cow::Owned(js_string(vaeljs_builtins::os::platform()))),
        OS_ARCH_TOKEN => Some(Cow::Owned(js_string(vaeljs_builtins::os::arch()))),
        OS_WINDOWS_TOKEN => Some(Cow::Borrowed(if vaeljs_builtins::os::WINDOWS {
            "true"
        } else {
            "false"
        })),
        OS_LINUX_TOKEN => Some(Cow::Borrowed(if vaeljs_builtins::os::LINUX {
            "true"
        } else {
            "false"
        })),
        OS_DARWIN_TOKEN => Some(Cow::Borrowed(if vaeljs_builtins::os::DARWIN {
            "true"
        } else {
            "false"
        })),
        OS_FREEBSD_TOKEN => Some(Cow::Borrowed(if vaeljs_builtins::os::FREEBSD {
            "true"
        } else {
            "false"
        })),
        OS_UNIX_TOKEN => Some(Cow::Borrowed(if vaeljs_builtins::os::UNIX {
            "true"
        } else {
            "false"
        })),
        OS_EOL_TOKEN => Some(Cow::Owned(js_string(vaeljs_builtins::os::EOL))),
        OS_PATH_SEP_TOKEN => Some(Cow::Owned(js_string(vaeljs_builtins::os::PATH_SEP))),
        OS_DIR_SEP_TOKEN => Some(Cow::Owned(js_string(vaeljs_builtins::os::DIR_SEP))),
        OS_DEV_NULL_TOKEN => Some(Cow::Owned(js_string(vaeljs_builtins::os::DEV_NULL))),
        OS_EXE_EXT_TOKEN => Some(Cow::Owned(js_string(vaeljs_builtins::os::EXE_EXT))),
        LAZY_FACTORIES_TOKEN => Some(Cow::Owned(build_lazy_factories_init())),
        ARCHIVE_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-archive") {
            "[\"vael:archive\", null],"
        } else {
            ""
        })),
        KEEPASS_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-keepass") {
            "[\"vael:keepass\", null],"
        } else {
            ""
        })),
        ANSI_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-ansi") {
            "[\"vael:ansi\", null],"
        } else {
            ""
        })),
        FMT_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-fmt") {
            "[\"vael:fmt\", null],\n        [\"vael:fmt/bytes\", null],\n        [\"vael:fmt/duration\", null],\n        [\"vael:fmt/inspect\", null],\n        [\"vael:fmt/printf\", null],\n        [\"vael:fmt/strip-ansi-code\", null],"
        } else {
            ""
        })),
        NATIVE_ENTRIES_TOKEN => {
            #[cfg(feature = "vael-chars")]
            {
                Some(Cow::Owned(format!(
                    "...globalThis.{},",
                    crate::chars::NATIVE_ENTRIES_GLOBAL
                )))
            }
            #[cfg(not(feature = "vael-chars"))]
            {
                Some(Cow::Borrowed(""))
            }
        }
        NATIVE_STRINGS_TOKEN => {
            #[cfg(feature = "vael-strings")]
            {
                Some(Cow::Owned(format!(
                    "...globalThis.{},",
                    crate::strings::NATIVE_ENTRIES_GLOBAL
                )))
            }
            #[cfg(not(feature = "vael-strings"))]
            {
                Some(Cow::Borrowed(""))
            }
        }
        SLICES_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-slices") {
            "[\"vael:slices\", null],"
        } else {
            ""
        })),
        DB_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-db") {
            "[\"vael:db\", null],\n        [\"vael:db/migrate\", null],"
        } else {
            ""
        })),
        ENV_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-env") {
            "[\"vael:os/env\", null],"
        } else {
            ""
        })),
        CONFIG_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-config") {
            if cfg!(all(feature = "config-keepass", not(target_arch = "wasm32"))) {
                "[\"vael:config\", null],\n        [\"vael:config/dotenv\", null],\n        [\"vael:config/env\", null],\n        [\"vael:config/json\", null],\n        [\"vael:config/jsonc\", null],\n        [\"vael:config/keepass\", null],\n        [\"vael:config/map\", null],\n        [\"vael:config/toml\", null],\n        [\"vael:config/yaml\", null],"
            } else {
                "[\"vael:config\", null],\n        [\"vael:config/dotenv\", null],\n        [\"vael:config/env\", null],\n        [\"vael:config/json\", null],\n        [\"vael:config/jsonc\", null],\n        [\"vael:config/map\", null],\n        [\"vael:config/toml\", null],\n        [\"vael:config/yaml\", null],"
            }
        } else {
            ""
        })),
        DOTENV_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-dotenv") {
            "[\"vael:dotenv\", null],"
        } else {
            ""
        })),
        EXEC_REGISTRY_TOKEN => Some(Cow::Borrowed(
            if cfg!(all(feature = "vael-exec", not(target_arch = "wasm32"))) {
                "[\"vael:exec\", null],\n        [\"vael:exec/script\", null],\n        [\"vael:exec/sh\", null],\n        [\"vael:exec/bash\", null],\n        [\"vael:exec/pwsh\", null],\n        [\"vael:exec/powershell\", null],\n        [\"vael:exec/cmd\", null],\n        [\"vael:exec/python\", null],\n        [\"vael:exec/uv\", null],\n        [\"vael:exec/node\", null],\n        [\"vael:exec/deno\", null],\n        [\"vael:exec/bun\", null],\n        [\"vael:exec/go\", null],\n        [\"vael:exec/dotnet\", null],\n        [\"vael:exec/ruby\", null],"
            } else if cfg!(feature = "vael-exec") {
                "[\"vael:exec\", null],"
            } else {
                ""
            },
        )),
        FETCH_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-fetch") {
            "[\"vael:fetch\", null],"
        } else {
            ""
        })),
        S3_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-s3") {
            "[\"vael:s3\", null],"
        } else {
            ""
        })),
        HTML_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-html") {
            "[\"vael:html\", null],"
        } else {
            ""
        })),
        HTTP_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-http") {
            "[\"vael:http\", null],"
        } else {
            ""
        })),
        TEMPLATE_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-template") {
            "[\"vael:template\", null],"
        } else {
            ""
        })),
        UNIX_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-unix") {
            "[\"vael:unix/rlimit\", null],\n             [\"vael:unix/signals\", null],\n             [\"vael:unix/user\", null],"
        } else {
            ""
        })),
        LINUX_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-linux") {
            "[\"vael:linux/keyring\", null],\n             [\"vael:linux/libsecret\", null],\n             [\"vael:linux/mounts\", null],\n             [\"vael:linux/systemd\", null],"
        } else {
            ""
        })),
        DARWIN_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-darwin") {
            "[\"vael:darwin/keychain\", null],\n             [\"vael:darwin/launchd\", null],\n             [\"vael:darwin/plist\", null],"
        } else if cfg!(feature = "vael-darwin-plist") {
            "[\"vael:darwin/plist\", null],"
        } else {
            ""
        })),
        FREEBSD_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-freebsd") {
            "[\"vael:freebsd/jails\", null],\n             [\"vael:freebsd/rc\", null],"
        } else {
            ""
        })),
        OS_FACADES_KEYRING_REGISTRY_TOKEN => {
            Some(Cow::Borrowed(if cfg!(feature = "vael-os-facades") {
                "[\"vael:os/keyring\", null],"
            } else {
                ""
            }))
        }
        OS_FACADES_SERVICE_REGISTRY_TOKEN => {
            Some(Cow::Borrowed(if cfg!(feature = "vael-os-facades") {
                "[\"vael:os/service\", null],"
            } else {
                ""
            }))
        }
        WIN32_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-win32") {
            "[\"vael:win32/accounts\", null],\n             [\"vael:win32/cred\", null],\n             [\"vael:win32/env\", null],\n             [\"vael:win32/pe\", null],\n             [\"vael:win32/registry\", null],\n             [\"vael:win32/scheduler\", null],\n             [\"vael:win32/service\", null],\n             [\"vael:win32/shortcut\", null],"
        } else if cfg!(feature = "vael-win32-pe") {
            "[\"vael:win32/pe\", null],"
        } else {
            ""
        })),
        REDIS_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-redis") {
            "[\"vael:redis\", null],"
        } else {
            ""
        })),
        NATS_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-nats") {
            "[\"vael:nats\", null],"
        } else {
            ""
        })),
        AMQP_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-amqp") {
            "[\"vael:amqp\", null],"
        } else {
            ""
        })),
        ERROR_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-error") {
            "[\"vael:error\", null],"
        } else {
            ""
        })),
        RESULTS_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-results") {
            "[\"vael:results\", null],"
        } else {
            ""
        })),
        CONCURRENCY_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-concurrency") {
            "[\"vael:concurrency\", null],"
        } else {
            ""
        })),
        LOG_REGISTRY_TOKEN => Some(Cow::Borrowed(
            if cfg!(all(feature = "vael-log", not(target_arch = "wasm32"))) {
                "[\"vael:log\", null],\n        [\"vael:log/file\", null],\n        [\"vael:log/json\", null],"
            } else if cfg!(feature = "vael-log") {
                "[\"vael:log\", null],\n        [\"vael:log/json\", null],"
            } else {
                ""
            },
        )),
        TRACE_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-trace") {
            "[\"vael:trace\", null],"
        } else {
            ""
        })),
        METRICS_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-metrics") {
            "[\"vael:metrics\", null],"
        } else {
            ""
        })),
        OTEL_REGISTRY_TOKEN => Some(Cow::Borrowed(
            if cfg!(all(feature = "vael-otel", not(target_arch = "wasm32"))) {
                "[\"vael:otel\", null],"
            } else {
                ""
            },
        )),
        RESILIENCE_REGISTRY_TOKEN => Some(Cow::Borrowed(if cfg!(feature = "vael-resilience") {
            "[\"vael:resilience\", null],\n        [\"vael:resilience/http\", null],"
        } else {
            ""
        })),
        _ => None,
    }
}

fn build_vael_shim() -> String {
    let src = VAEL_SHIM_SOURCE;
    let mut shim = String::with_capacity(src.len() + 4096);
    let mut cursor = 0;
    let mut search_from = 0;
    let bytes = src.as_bytes();
    while let Some(rel) = src[search_from..].find("__VAEL_") {
        let marker_pos = search_from + rel;
        let Some(end_rel) = src[marker_pos + 7..].find("__") else {
            break;
        };
        let token_end = marker_pos + 7 + end_rel + 2;
        let token_start = if marker_pos >= 3 && &bytes[marker_pos - 3..marker_pos] == b"// " {
            marker_pos - 3
        } else {
            marker_pos
        };
        let token = &src[token_start..token_end];
        let replacement = match token {
            "__VAEL_STDIO_FACTORY__" => Some(Cow::Borrowed(vaeljs_builtins::stdio::FACTORY_SOURCE)),
            "__VAEL_STDIO_MAX_BYTES__" => {
                Some(Cow::Owned(vaeljs_builtins::stdio::MAX_BYTES.to_string()))
            }
            _ => substitute_vael_token(token),
        };
        if let Some(replacement) = replacement {
            shim.push_str(&src[cursor..token_start]);
            shim.push_str(&replacement);
            cursor = token_end;
            search_from = token_end;
        } else {
            search_from = token_end;
        }
    }
    shim.push_str(&src[cursor..]);

    debug_assert!(!shim.contains(OS_PLATFORM_TOKEN));
    debug_assert!(!shim.contains(OS_ARCH_TOKEN));
    debug_assert!(!shim.contains(OS_WINDOWS_TOKEN));
    debug_assert!(!shim.contains(OS_LINUX_TOKEN));
    debug_assert!(!shim.contains(OS_DARWIN_TOKEN));
    debug_assert!(!shim.contains(OS_FREEBSD_TOKEN));
    debug_assert!(!shim.contains(OS_UNIX_TOKEN));
    debug_assert!(!shim.contains(OS_EOL_TOKEN));
    debug_assert!(!shim.contains(OS_PATH_SEP_TOKEN));
    debug_assert!(!shim.contains(OS_DIR_SEP_TOKEN));
    debug_assert!(!shim.contains(OS_DEV_NULL_TOKEN));
    debug_assert!(!shim.contains(OS_EXE_EXT_TOKEN));
    debug_assert!(!shim.contains(LAZY_FACTORIES_TOKEN));
    debug_assert!(!shim.contains(ANSI_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(ARCHIVE_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(FMT_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(NATIVE_ENTRIES_TOKEN));
    debug_assert!(!shim.contains(NATIVE_STRINGS_TOKEN));
    debug_assert!(!shim.contains(SLICES_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(DB_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(EXEC_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(FETCH_REGISTRY_TOKEN));
    assert!(!shim.contains(S3_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(HTTP_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(TEMPLATE_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(REDIS_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(NATS_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(AMQP_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(ERROR_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(RESULTS_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(CONCURRENCY_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(LOG_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(TRACE_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(METRICS_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(OTEL_REGISTRY_TOKEN));
    debug_assert!(!shim.contains(RESILIENCE_REGISTRY_TOKEN));
    shim
}

/// Encodes `value` as a double-quoted ECMAScript string literal.
///
/// The build-target constants are plain ASCII identifiers, but the helper
/// escapes everything that would end or alter a literal so the substitution
/// cannot produce invalid or misleading source.
pub(crate) fn js_string(value: &str) -> String {
    let mut literal = String::with_capacity(value.len() + 2);
    literal.push('"');
    for character in value.chars() {
        match character {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            '\n' => literal.push_str("\\n"),
            '\r' => literal.push_str("\\r"),
            '\t' => literal.push_str("\\t"),
            character if character.is_control() => {
                literal.push_str(&format!("\\u{{{:x}}}", character as u32));
            }
            character => literal.push(character),
        }
    }
    literal.push('"');
    literal
}

/// The canonical module specifier for the `age` built-in.
///
/// Only `vael:age` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const AGE_SPECIFIER: &str = "vael:age";

/// The ECMAScript module source served for [`AGE_SPECIFIER`].
///
/// It re-exports the function objects from the public `age` module object, so
/// the module and `Vael.getBuiltInModule("vael:age")` share identity. The
/// functions call host ops registered by [`crate::age`].
const AGE_MODULE: &str = include_str!("builtins/age.esm.js");

/// The canonical module specifier for the `ansi` built-in.
///
/// Only `vael:ansi` resolves to this URL. With `vael-ansi` off, the specifier
/// is absent from the name and source tables and the loader rejects it.
#[cfg(feature = "vael-ansi")]
pub(crate) const ANSI_SPECIFIER: &str = vaeljs_builtins::ansi::SPECIFIER;

/// The ECMAScript module source served for [`ANSI_SPECIFIER`].
#[cfg(feature = "vael-ansi")]
const ANSI_MODULE: &str = vaeljs_builtins::ansi::ESM_SOURCE;

/// The canonical module specifier for the `archive` built-in.
///
/// Only `vael:archive` resolves to this URL. With `vael-archive` off, the
/// specifier is absent from the name and source tables and the loader rejects it.
#[cfg(feature = "vael-archive")]
pub(crate) const ARCHIVE_SPECIFIER: &str = vaeljs_std::archive::SPECIFIER;

/// The ECMAScript module source served for [`ARCHIVE_SPECIFIER`].
#[cfg(feature = "vael-archive")]
const ARCHIVE_MODULE: &str = include_str!("builtins/archive.esm.js");

/// The canonical module specifier for the `keepass` built-in.
#[cfg(feature = "vael-keepass")]
pub(crate) const KEEPASS_SPECIFIER: &str = vaeljs_std::keepass::SPECIFIER;

/// The ECMAScript module source served for [`KEEPASS_SPECIFIER`].
#[cfg(feature = "vael-keepass")]
const KEEPASS_MODULE: &str = include_str!("builtins/keepass.esm.js");

/// The canonical module specifier for the `assert` built-in.
///
/// Only `vael:assert` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const ASSERT_SPECIFIER: &str = "vael:assert";

/// The ECMAScript module source served for [`ASSERT_SPECIFIER`].
///
/// It re-exports the callable `assert` function and its named assertions from
/// the public `assert` module object, and also exposes that function as the
/// default export. The factory implementation and this ESM wrapper live in
/// `vaeljs_builtins::assert`; [`vael_shim`] supplies the V8 Promise hooks, and the
/// only host op called observes a genuine native Promise via [`crate::assert`].
const ASSERT_MODULE: &str = vaeljs_builtins::assert::ESM_SOURCE;

/// The canonical module specifier for the `chars` built-in.
///
/// Only `vael:chars` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one native module instance
/// for every importer. It is not a `file:` URL and is never read from disk. The
/// module is registered natively by `crate::chars::install`; the loader's
/// source table returns only an empty deduplication sentinel. With `vael-chars`
/// off, the specifier is absent from the name table and the loader rejects it.
#[cfg(feature = "vael-chars")]
pub(crate) const CHARS_SPECIFIER: &str = "vael:chars";

/// The canonical module specifier for the `concurrency` built-in.
#[cfg(feature = "vael-concurrency")]
pub(crate) const CONCURRENCY_SPECIFIER: &str = vaeljs_builtins::concurrency::SPECIFIER;

/// The ECMAScript module source served for [`CONCURRENCY_SPECIFIER`].
#[cfg(feature = "vael-concurrency")]
const CONCURRENCY_MODULE: &str = vaeljs_builtins::concurrency::ESM_SOURCE;

/// The canonical module specifier for the `console` built-in.
///
/// Only `vael:console` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const CONSOLE_SPECIFIER: &str = vaeljs_builtins::console::SPECIFIER;

/// The ECMAScript module source served for [`CONSOLE_SPECIFIER`].
///
/// It exports the console object the runtime installed as the default export
/// and its five vaeljs-defined method values as named exports. The method values
/// are read when the module is evaluated, so a replacement made before then is
/// captured. The ES module namespace is a separate object from the registry.
const CONSOLE_MODULE: &str = vaeljs_builtins::console::ESM_SOURCE;

/// The canonical `vael:log` module specifier.
#[cfg(feature = "vael-log")]
pub(crate) const LOG_SPECIFIER: &str = vaeljs_builtins::telemetry::LOG_SPECIFIER;

/// ECMAScript module source served for [`LOG_SPECIFIER`].
#[cfg(feature = "vael-log")]
const LOG_MODULE: &str = vaeljs_builtins::telemetry::LOG_ESM_SOURCE;

/// The canonical `vael:log/json` module specifier.
#[cfg(feature = "vael-log")]
pub(crate) const LOG_JSON_SPECIFIER: &str = vaeljs_builtins::telemetry::LOG_JSON_SPECIFIER;

/// ECMAScript module source served for [`LOG_JSON_SPECIFIER`].
#[cfg(feature = "vael-log")]
const LOG_JSON_MODULE: &str = vaeljs_builtins::telemetry::LOG_JSON_ESM_SOURCE;

/// The canonical `vael:log/file` module specifier.
#[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
pub(crate) const LOG_FILE_SPECIFIER: &str = vaeljs_builtins::telemetry::LOG_FILE_SPECIFIER;

/// ECMAScript module source served for [`LOG_FILE_SPECIFIER`].
#[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
const LOG_FILE_MODULE: &str = vaeljs_builtins::telemetry::LOG_FILE_ESM_SOURCE;

/// The canonical `vael:trace` module specifier.
#[cfg(feature = "vael-trace")]
pub(crate) const TRACE_SPECIFIER: &str = vaeljs_builtins::telemetry::TRACE_SPECIFIER;

/// ECMAScript module source served for [`TRACE_SPECIFIER`].
#[cfg(feature = "vael-trace")]
const TRACE_MODULE: &str = vaeljs_builtins::telemetry::TRACE_ESM_SOURCE;

/// The canonical `vael:metrics` module specifier.
#[cfg(feature = "vael-metrics")]
pub(crate) const METRICS_SPECIFIER: &str = vaeljs_builtins::telemetry::METRICS_SPECIFIER;

/// ECMAScript module source served for [`METRICS_SPECIFIER`].
#[cfg(feature = "vael-metrics")]
const METRICS_MODULE: &str = vaeljs_builtins::telemetry::METRICS_ESM_SOURCE;

/// The canonical opt-in `vael:otel` module specifier.
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
pub(crate) const OTEL_SPECIFIER: &str = vaeljs_builtins::telemetry::OTEL_SPECIFIER;

/// ECMAScript module source served for [`OTEL_SPECIFIER`].
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
const OTEL_MODULE: &str = vaeljs_builtins::telemetry::OTEL_ESM_SOURCE;

/// The canonical module specifier for the `cron` built-in.
///
/// Only `vael:cron` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const CRON_SPECIFIER: &str = "vael:cron";

/// The ECMAScript module source served for [`CRON_SPECIFIER`].
///
/// It re-exports `cron`, `next`, and `CronError` from the public `cron` module
/// object, so the module and `Vael.getBuiltInModule("vael:cron")` share
/// identity. The functions call host ops registered by [`crate::cron`];
/// scheduling uses the runtime's own Tokio timer and a pending op keeps the
/// event loop alive until the job is disposed.
const CRON_MODULE: &str = include_str!("builtins/cron.esm.js");

/// The canonical module specifier for the `crypto` built-in.
///
/// Only `vael:crypto` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const CRYPTO_SPECIFIER: &str = "vael:crypto";

/// The ECMAScript module source served for [`CRYPTO_SPECIFIER`].
///
/// It re-exports the function objects from the public `crypto` module object,
/// so the module and `Vael.getBuiltInModule("vael:crypto")` share identity. The
/// functions call host ops registered by [`crate::crypto`],
/// [`crate::crypto_cipher`], [`crate::crypto_hash`], and
/// [`crate::crypto_shamir`].
const CRYPTO_MODULE: &str = include_str!("builtins/crypto.esm.js");

/// The canonical module specifier for the `db` built-in.
///
/// Only `vael:db` resolves to this URL. With `vael-db` off, the specifier is
/// absent from the name and source tables and the loader rejects it.
#[cfg(feature = "vael-db")]
pub(crate) const DB_SPECIFIER: &str = vaeljs_builtins::db::SPECIFIER;

/// The ECMAScript module source served for [`DB_SPECIFIER`].
#[cfg(feature = "vael-db")]
const DB_MODULE: &str = vaeljs_builtins::db::ESM_SOURCE;

/// The canonical module specifier for the `db/migrate` built-in.
///
/// Only `vael:db/migrate` resolves to this URL. With `vael-db` off, the
/// specifier is absent from the name and source tables and the loader rejects it.
#[cfg(feature = "vael-db")]
pub(crate) const DB_MIGRATE_SPECIFIER: &str = vaeljs_builtins::db::MIGRATE_SPECIFIER;

/// The ECMAScript module source served for [`DB_MIGRATE_SPECIFIER`].
#[cfg(feature = "vael-db")]
const DB_MIGRATE_MODULE: &str = vaeljs_builtins::db::MIGRATE_ESM_SOURCE;

/// The canonical module specifier for the `redis` built-in.
#[cfg(feature = "vael-redis")]
pub(crate) const REDIS_SPECIFIER: &str = "vael:redis";

/// The ECMAScript module source served for [`REDIS_SPECIFIER`].
#[cfg(feature = "vael-redis")]
const REDIS_MODULE: &str = include_str!("builtins/redis.esm.js");

/// The canonical module specifier for the `nats` built-in.
#[cfg(feature = "vael-nats")]
pub(crate) const NATS_SPECIFIER: &str = "vael:nats";

/// The ECMAScript module source served for [`NATS_SPECIFIER`].
#[cfg(feature = "vael-nats")]
const NATS_MODULE: &str = include_str!("builtins/nats.esm.js");

/// The canonical module specifier for the `amqp` built-in.
#[cfg(feature = "vael-amqp")]
pub(crate) const AMQP_SPECIFIER: &str = "vael:amqp";

/// The ECMAScript module source served for [`AMQP_SPECIFIER`].
#[cfg(feature = "vael-amqp")]
const AMQP_MODULE: &str = include_str!("builtins/amqp.esm.js");

/// The canonical module specifier for the `dotenv` built-in.
#[cfg(feature = "vael-dotenv")]
pub(crate) const DOTENV_SPECIFIER: &str = vaeljs_std::dotenv::SPECIFIER;

/// The ECMAScript module source served for [`DOTENV_SPECIFIER`].
#[cfg(feature = "vael-dotenv")]
const DOTENV_MODULE: &str = include_str!("builtins/dotenv.esm.js");

/// The canonical module specifier for the `config` built-in.
#[cfg(feature = "vael-config")]
pub(crate) const CONFIG_SPECIFIER: &str = vaeljs_std::config::SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_SPECIFIER`].
#[cfg(feature = "vael-config")]
const CONFIG_MODULE: &str = include_str!("builtins/config.esm.js");
/// The canonical module specifier for the `config/keepass` built-in.
#[cfg(all(
    feature = "vael-config",
    feature = "config-keepass",
    not(target_arch = "wasm32")
))]
pub(crate) const CONFIG_KEEPASS_SPECIFIER: &str = vaeljs_std::config::KEEPASS_SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_KEEPASS_SPECIFIER`].
#[cfg(all(
    feature = "vael-config",
    feature = "config-keepass",
    not(target_arch = "wasm32")
))]
const CONFIG_KEEPASS_MODULE: &str = include_str!("builtins/config-keepass.esm.js");
/// The canonical module specifier for the `config/dotenv` built-in.
#[cfg(feature = "vael-config")]
pub(crate) const CONFIG_DOTENV_SPECIFIER: &str = vaeljs_std::config::DOTENV_SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_DOTENV_SPECIFIER`].
#[cfg(feature = "vael-config")]
const CONFIG_DOTENV_MODULE: &str = include_str!("builtins/config-dotenv.esm.js");
/// The canonical module specifier for the `config/env` built-in.
#[cfg(feature = "vael-config")]
pub(crate) const CONFIG_ENV_SPECIFIER: &str = vaeljs_std::config::ENV_SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_ENV_SPECIFIER`].
#[cfg(feature = "vael-config")]
const CONFIG_ENV_MODULE: &str = include_str!("builtins/config-env.esm.js");
/// The canonical module specifier for the `config/json` built-in.
#[cfg(feature = "vael-config")]
pub(crate) const CONFIG_JSON_SPECIFIER: &str = vaeljs_std::config::JSON_SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_JSON_SPECIFIER`].
#[cfg(feature = "vael-config")]
const CONFIG_JSON_MODULE: &str = include_str!("builtins/config-json.esm.js");
/// The canonical module specifier for the `config/jsonc` built-in.
#[cfg(feature = "vael-config")]
pub(crate) const CONFIG_JSONC_SPECIFIER: &str = vaeljs_std::config::JSONC_SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_JSONC_SPECIFIER`].
#[cfg(feature = "vael-config")]
const CONFIG_JSONC_MODULE: &str = include_str!("builtins/config-jsonc.esm.js");
/// The canonical module specifier for the `config/map` built-in.
#[cfg(feature = "vael-config")]
pub(crate) const CONFIG_MAP_SPECIFIER: &str = vaeljs_std::config::MAP_SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_MAP_SPECIFIER`].
#[cfg(feature = "vael-config")]
const CONFIG_MAP_MODULE: &str = include_str!("builtins/config-map.esm.js");
/// The canonical module specifier for the `config/toml` built-in.
#[cfg(feature = "vael-config")]
pub(crate) const CONFIG_TOML_SPECIFIER: &str = vaeljs_std::config::TOML_SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_TOML_SPECIFIER`].
#[cfg(feature = "vael-config")]
const CONFIG_TOML_MODULE: &str = include_str!("builtins/config-toml.esm.js");
/// The canonical module specifier for the `config/yaml` built-in.
#[cfg(feature = "vael-config")]
pub(crate) const CONFIG_YAML_SPECIFIER: &str = vaeljs_std::config::YAML_SPECIFIER;
/// The ECMAScript module source served for [`CONFIG_YAML_SPECIFIER`].
#[cfg(feature = "vael-config")]
const CONFIG_YAML_MODULE: &str = include_str!("builtins/config-yaml.esm.js");

/// The canonical module specifier for the `vael:os/env` built-in.
#[cfg(feature = "vael-env")]
pub(crate) const ENV_SPECIFIER: &str = vaeljs_std::env::SPECIFIER;

/// The ECMAScript module source served for [`ENV_SPECIFIER`].
#[cfg(feature = "vael-env")]
const ENV_MODULE: &str = include_str!("builtins/env.esm.js");

/// The canonical module specifier for the `error` built-in.
#[cfg(feature = "vael-error")]
pub(crate) const ERROR_SPECIFIER: &str = vaeljs_builtins::error::SPECIFIER;

/// The ECMAScript module source served for [`ERROR_SPECIFIER`].
#[cfg(feature = "vael-error")]
const ERROR_MODULE: &str = vaeljs_builtins::error::ESM_SOURCE;

/// The canonical module specifier for the `exec` built-in.
///
/// Only `vael:exec` resolves to this URL. With `vael-exec` off, the specifier is
/// absent from the name and source tables and the loader rejects it.
#[cfg(feature = "vael-exec")]
pub(crate) const EXEC_SPECIFIER: &str = vaeljs_std::exec::SPECIFIER;

/// The ECMAScript module source served for [`EXEC_SPECIFIER`].
#[cfg(feature = "vael-exec")]
const EXEC_MODULE: &str = include_str!("builtins/exec.esm.js");

/// The canonical `vael:exec/script` specifier (native only).
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_SCRIPT_SPECIFIER: &str = "vael:exec/script";

/// The ECMAScript module source served for [`EXEC_SCRIPT_SPECIFIER`].
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_SCRIPT_MODULE: &str = include_str!("builtins/exec-script.esm.js");

/// Runner subpath specifiers and ESM sources (native only).
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_SH_SPECIFIER: &str = "vael:exec/sh";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_SH_MODULE: &str = include_str!("builtins/exec-sh.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_BASH_SPECIFIER: &str = "vael:exec/bash";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_BASH_MODULE: &str = include_str!("builtins/exec-bash.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_PWSH_SPECIFIER: &str = "vael:exec/pwsh";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_PWSH_MODULE: &str = include_str!("builtins/exec-pwsh.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_POWERSHELL_SPECIFIER: &str = "vael:exec/powershell";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_POWERSHELL_MODULE: &str = include_str!("builtins/exec-powershell.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_CMD_SPECIFIER: &str = "vael:exec/cmd";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_CMD_MODULE: &str = include_str!("builtins/exec-cmd.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_PYTHON_SPECIFIER: &str = "vael:exec/python";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_PYTHON_MODULE: &str = include_str!("builtins/exec-python.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_UV_SPECIFIER: &str = "vael:exec/uv";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_UV_MODULE: &str = include_str!("builtins/exec-uv.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_NODE_SPECIFIER: &str = "vael:exec/node";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_NODE_MODULE: &str = include_str!("builtins/exec-node.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_DENO_SPECIFIER: &str = "vael:exec/deno";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_DENO_MODULE: &str = include_str!("builtins/exec-deno.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_BUN_SPECIFIER: &str = "vael:exec/bun";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_BUN_MODULE: &str = include_str!("builtins/exec-bun.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_GO_SPECIFIER: &str = "vael:exec/go";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_GO_MODULE: &str = include_str!("builtins/exec-go.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_DOTNET_SPECIFIER: &str = "vael:exec/dotnet";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_DOTNET_MODULE: &str = include_str!("builtins/exec-dotnet.esm.js");
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
pub(crate) const EXEC_RUBY_SPECIFIER: &str = "vael:exec/ruby";
#[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
const EXEC_RUBY_MODULE: &str = include_str!("builtins/exec-ruby.esm.js");

/// The canonical module specifier for the `fetch` built-in.
///
/// Only `vael:fetch` resolves to this URL. With `vael-fetch` off, the specifier is
/// absent from the name and source tables and the loader rejects it.
#[cfg(feature = "vael-fetch")]
pub(crate) const FETCH_SPECIFIER: &str = vaeljs_std::fetch::MODULE_SPECIFIER;

/// The ECMAScript module source served for [`FETCH_SPECIFIER`].
#[cfg(feature = "vael-fetch")]
const FETCH_MODULE: &str = include_str!("builtins/fetch.esm.js");

/// The canonical module specifier for the `s3` built-in.
#[cfg(feature = "vael-s3")]
pub(crate) const S3_SPECIFIER: &str = vaeljs_std::s3::MODULE_SPECIFIER;

/// The ECMAScript module source served for [`S3_SPECIFIER`].
#[cfg(feature = "vael-s3")]
const S3_MODULE: &str = include_str!("builtins/s3.esm.js");

/// The canonical module specifier for the `html` built-in.
///
/// Only `vael:html` resolves to this URL. With `vael-html` off, the specifier is
/// absent from the name and source tables and the loader rejects it.
#[cfg(feature = "vael-html")]
pub(crate) const HTML_SPECIFIER: &str = vaeljs_std::html::MODULE_SPECIFIER;

/// The ECMAScript module source served for [`HTML_SPECIFIER`].
#[cfg(feature = "vael-html")]
const HTML_MODULE: &str = include_str!("builtins/html.esm.js");

/// The canonical module specifier for the `fmt` built-in.
#[cfg(feature = "vael-fmt")]
pub(crate) const FMT_SPECIFIER: &str = vaeljs_builtins::fmt::SPECIFIER;

/// The ECMAScript module source served for [`FMT_SPECIFIER`].
#[cfg(feature = "vael-fmt")]
const FMT_MODULE: &str = vaeljs_builtins::fmt::ESM_SOURCE;

/// The canonical module specifier for the `fmt/bytes` subpath built-in.
#[cfg(feature = "vael-fmt")]
pub(crate) const FMT_BYTES_SPECIFIER: &str = vaeljs_builtins::fmt::BYTES_SPECIFIER;

/// The ECMAScript module source served for [`FMT_BYTES_SPECIFIER`].
#[cfg(feature = "vael-fmt")]
const FMT_BYTES_MODULE: &str = vaeljs_builtins::fmt::BYTES_ESM_SOURCE;

/// The canonical module specifier for the `fmt/duration` subpath built-in.
#[cfg(feature = "vael-fmt")]
pub(crate) const FMT_DURATION_SPECIFIER: &str = vaeljs_builtins::fmt::DURATION_SPECIFIER;

/// The ECMAScript module source served for [`FMT_DURATION_SPECIFIER`].
#[cfg(feature = "vael-fmt")]
const FMT_DURATION_MODULE: &str = vaeljs_builtins::fmt::DURATION_ESM_SOURCE;

/// The canonical module specifier for the `fmt/inspect` subpath built-in.
#[cfg(feature = "vael-fmt")]
pub(crate) const FMT_INSPECT_SPECIFIER: &str = vaeljs_builtins::fmt::INSPECT_SPECIFIER;

/// The ECMAScript module source served for [`FMT_INSPECT_SPECIFIER`].
#[cfg(feature = "vael-fmt")]
const FMT_INSPECT_MODULE: &str = vaeljs_builtins::fmt::INSPECT_ESM_SOURCE;

/// The canonical module specifier for the `fmt/printf` subpath built-in.
#[cfg(feature = "vael-fmt")]
pub(crate) const FMT_PRINTF_SPECIFIER: &str = vaeljs_builtins::fmt::PRINTF_SPECIFIER;

/// The ECMAScript module source served for [`FMT_PRINTF_SPECIFIER`].
#[cfg(feature = "vael-fmt")]
const FMT_PRINTF_MODULE: &str = vaeljs_builtins::fmt::PRINTF_ESM_SOURCE;

/// The canonical module specifier for the `fmt/strip-ansi-code` subpath built-in.
#[cfg(feature = "vael-fmt")]
pub(crate) const FMT_STRIP_ANSI_CODE_SPECIFIER: &str =
    vaeljs_builtins::fmt::STRIP_ANSI_CODE_SPECIFIER;

/// The ECMAScript module source served for [`FMT_STRIP_ANSI_CODE_SPECIFIER`].
#[cfg(feature = "vael-fmt")]
const FMT_STRIP_ANSI_CODE_MODULE: &str = vaeljs_builtins::fmt::STRIP_ANSI_CODE_ESM_SOURCE;

/// The canonical module specifier for the `fs` built-in.
///
/// Only `vael:fs` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const FS_SPECIFIER: &str = vaeljs_std::fs::SPECIFIER;

/// The ECMAScript module source served for [`FS_SPECIFIER`].
///
/// It re-exports the function objects from the public `fs` module object, so
/// the module and `Vael.getBuiltInModule("vael:fs")` share identity. The functions
/// call host ops registered by [`crate::fs`].
const FS_MODULE: &str = vaeljs_builtins::fs::ESM_JS;

/// The canonical module specifier for the `fs/acl` built-in.
pub(crate) const FS_ACL_SPECIFIER: &str = vaeljs_std::fs::acl::SPECIFIER;

/// The ECMAScript module source served for [`FS_ACL_SPECIFIER`].
const FS_ACL_MODULE: &str = include_str!("builtins/fs-acl.esm.js");

/// The canonical module specifier for the `http` built-in.
///
/// Only `vael:http` resolves to this URL. With `vael-http` off, the specifier is
/// absent from the name and source tables and the loader rejects it.
#[cfg(feature = "vael-http")]
pub(crate) const HTTP_SPECIFIER: &str = "vael:http";

/// The ECMAScript module source served for [`HTTP_SPECIFIER`].
#[cfg(feature = "vael-http")]
const HTTP_MODULE: &str = include_str!("builtins/http.esm.js");

/// The canonical module specifier for the `os` built-in.
///
/// Only `vael:os` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const OS_SPECIFIER: &str = vaeljs_builtins::os::SPECIFIER;

/// The ECMAScript module source served for [`OS_SPECIFIER`].
///
/// Re-exports the twelve build-target constants (`platform`, `arch`,
/// `WINDOWS`, `LINUX`, `DARWIN`, `FREEBSD`, `UNIX`, `EOL`, `PATH_SEP`,
/// `DIR_SEP`, `DEV_NULL`, `EXE_EXT`) from the public `os` module object, so
/// the module and `Vael.getBuiltInModule("vael:os")` share identity.
const OS_MODULE: &str = include_str!("builtins/os.esm.js");

/// The canonical module specifier for the `os/dirs` built-in.
pub(crate) const OS_DIRS_SPECIFIER: &str = "vael:os/dirs";

/// The ECMAScript module source served for [`OS_DIRS_SPECIFIER`].
const OS_DIRS_MODULE: &str = include_str!("builtins/os-dirs.esm.js");

/// The canonical module specifier for the `os/release` built-in.
pub(crate) const OS_RELEASE_SPECIFIER: &str = "vael:os/release";

/// The ECMAScript module source served for [`OS_RELEASE_SPECIFIER`].
const OS_RELEASE_MODULE: &str = include_str!("builtins/os-release.esm.js");

/// The canonical module specifier for the `os/user` built-in.
pub(crate) const OS_USER_SPECIFIER: &str = "vael:os/user";

/// The ECMAScript module source served for [`OS_USER_SPECIFIER`].
const OS_USER_MODULE: &str = include_str!("builtins/os-user.esm.js");

/// The canonical module specifier for the `os/signals` built-in.
pub(crate) const OS_SIGNALS_SPECIFIER: &str = "vael:os/signals";

/// The ECMAScript module source served for [`OS_SIGNALS_SPECIFIER`].
const OS_SIGNALS_MODULE: &str = include_str!("builtins/os-signals.esm.js");

/// The canonical module specifier for the `os/sysinfo` built-in.
pub(crate) const OS_SYSINFO_SPECIFIER: &str = "vael:os/sysinfo";

/// The ECMAScript module source served for [`OS_SYSINFO_SPECIFIER`].
const OS_SYSINFO_MODULE: &str = include_str!("builtins/os-sysinfo.esm.js");

/// The canonical module specifier for the `os/proc` built-in.
pub(crate) const OS_PROC_SPECIFIER: &str = "vael:os/proc";

/// The ECMAScript module source served for [`OS_PROC_SPECIFIER`].
const OS_PROC_MODULE: &str = include_str!("builtins/os-proc.esm.js");

/// The canonical module specifier for the `ssh` built-in.
///
/// Only `vael:ssh` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const SSH_SPECIFIER: &str = "vael:ssh";

/// The ECMAScript module source served for [`SSH_SPECIFIER`].
///
/// It re-exports `connect`, `connectSync`, and the documented limits from the
/// public `ssh` module object, so the module and
/// `Vael.getBuiltInModule("vael:ssh")` share identity. `connect` and
/// `connectSync` call host ops registered by [`crate::ssh`]; they require an
/// explicit host-key pin or `known_hosts` document and never accept an unknown
/// host key.
const SSH_MODULE: &str = include_str!("builtins/ssh.esm.js");

/// The canonical module specifier for the `stdio` built-in.
///
/// Only `vael:stdio` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) use vaeljs_builtins::stdio::SPECIFIER as STDIO_SPECIFIER;

/// The ECMAScript module source served for [`STDIO_SPECIFIER`].
///
/// It re-exports the classes, constant, and shared stream objects from the
/// public `stdio` module object, so the module and
/// `Vael.getBuiltInModule("vael:stdio")` share identity. The stream methods call
/// host ops registered by [`crate::stdio`].
const STDIO_MODULE: &str = include_str!("builtins/stdio.esm.js");

/// The canonical module specifier for the `path` built-in.
///
/// Only `vael:path` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const PATH_SPECIFIER: &str = vaeljs_builtins::path::SPECIFIER;

/// The ECMAScript module source served for [`PATH_SPECIFIER`].
///
/// It re-exports the frozen POSIX and Windows namespaces, their functions, and
/// the host-selected aliases from the public `path` module object, so the module
/// and `Vael.getBuiltInModule("vael:path")` share identity. The functions are
/// lexical; their host ops report the build dialect and the process working
/// directory, the latter only when an operation lacks an explicit absolute base.
const PATH_MODULE: &str = vaeljs_builtins::path::ESM_SOURCE;

/// The canonical module specifier for the `slices` built-in.
///
/// Only `vael:slices` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It requires `vael-chars` because `CharSlice` captures
/// `chars.toUpper` and `chars.toLower`. It is not a `file:` URL and is never
/// read from disk. With `vael-slices` off, the specifier is absent from the name
/// and source tables and the loader rejects it.
#[cfg(feature = "vael-slices")]
pub(crate) const SLICES_SPECIFIER: &str = vaeljs_builtins::slices::SPECIFIER;

/// The canonical module specifier for the `resilience` built-in.
#[cfg(feature = "vael-resilience")]
pub(crate) const RESILIENCE_SPECIFIER: &str = vaeljs_builtins::resilience::SPECIFIER;

/// The ECMAScript module source served for [`RESILIENCE_SPECIFIER`].
#[cfg(feature = "vael-resilience")]
const RESILIENCE_MODULE: &str = vaeljs_builtins::resilience::ESM_SOURCE;

/// The canonical module specifier for the `resilience/http` built-in.
#[cfg(feature = "vael-resilience")]
pub(crate) const RESILIENCE_HTTP_SPECIFIER: &str = vaeljs_builtins::resilience::HTTP_SPECIFIER;

/// The ECMAScript module source served for [`RESILIENCE_HTTP_SPECIFIER`].
#[cfg(feature = "vael-resilience")]
const RESILIENCE_HTTP_MODULE: &str = vaeljs_builtins::resilience::HTTP_ESM_SOURCE;

/// The canonical module specifier for the `results` built-in.
#[cfg(feature = "vael-results")]
pub(crate) const RESULTS_SPECIFIER: &str = vaeljs_builtins::results::SPECIFIER;

/// The ECMAScript module source served for [`RESULTS_SPECIFIER`].
#[cfg(feature = "vael-results")]
const RESULTS_MODULE: &str = vaeljs_builtins::results::ESM_SOURCE;

/// The ECMAScript module source served for [`SLICES_SPECIFIER`].
///
/// It re-exports the view classes and factories from the public `slices` module
/// object, so each named export is the same function or class object as the
/// matching registry property. The ES module namespace is a separate object from
/// the registry object. The implementations are plain ECMAScript in
/// [`vael_shim`]; no host op is called. Views alias the caller's Array or typed
/// array; they are not copies, a sandbox, or a cross-realm/cross-thread
/// zero-copy mechanism.
#[cfg(feature = "vael-slices")]
const SLICES_MODULE: &str = vaeljs_builtins::slices::ESM_SOURCE;

/// The canonical module specifier for the `strings` built-in.
///
/// Only `vael:strings` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one native module instance
/// for every importer. It is not a `file:` URL and is never read from disk. The
/// module is registered natively by `crate::strings::install`; the loader's
/// source table returns only an empty deduplication sentinel. With
/// `vael-strings` off, the specifier is absent from the name table and the
/// loader rejects it.
#[cfg(feature = "vael-strings")]
pub(crate) const STRINGS_SPECIFIER: &str = "vael:strings";

/// The canonical module specifier for the `template` built-in.
///
/// Only `vael:template` resolves to this URL. It is the canonical and only
/// module specifier for this built-in, so the engine caches one module instance
/// for every importer. It is not a `file:` URL and is never read from disk.
/// With `vael-template` off, the specifier is absent from the name and source
/// tables and the loader rejects it.
#[cfg(feature = "vael-template")]
pub(crate) const TEMPLATE_SPECIFIER: &str = "vael:template";

/// The ECMAScript module source served for [`TEMPLATE_SPECIFIER`].
#[cfg(feature = "vael-template")]
const TEMPLATE_MODULE: &str = include_str!("builtins/template.esm.js");

#[cfg(feature = "vael-darwin")]
pub(crate) const DARWIN_KEYCHAIN_SPECIFIER: &str = "vael:darwin/keychain";
#[cfg(feature = "vael-darwin")]
const DARWIN_KEYCHAIN_MODULE: &str = include_str!("builtins/darwin-keychain.esm.js");
#[cfg(feature = "vael-darwin")]
pub(crate) const DARWIN_LAUNCHD_SPECIFIER: &str = "vael:darwin/launchd";
#[cfg(feature = "vael-darwin")]
const DARWIN_LAUNCHD_MODULE: &str = include_str!("builtins/darwin-launchd.esm.js");
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(crate) const DARWIN_PLIST_SPECIFIER: &str = "vael:darwin/plist";
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
const DARWIN_PLIST_MODULE: &str = include_str!("builtins/darwin-plist.esm.js");

#[cfg(feature = "vael-freebsd")]
pub(crate) const FREEBSD_JAILS_SPECIFIER: &str = "vael:freebsd/jails";
#[cfg(feature = "vael-freebsd")]
const FREEBSD_JAILS_MODULE: &str = include_str!("builtins/freebsd-jails.esm.js");
#[cfg(feature = "vael-freebsd")]
pub(crate) const FREEBSD_RC_SPECIFIER: &str = "vael:freebsd/rc";
#[cfg(feature = "vael-freebsd")]
const FREEBSD_RC_MODULE: &str = include_str!("builtins/freebsd-rc.esm.js");

#[cfg(feature = "vael-linux")]
pub(crate) const LINUX_KEYRING_SPECIFIER: &str = "vael:linux/keyring";
#[cfg(feature = "vael-linux")]
const LINUX_KEYRING_MODULE: &str = include_str!("builtins/linux-keyring.esm.js");
#[cfg(feature = "vael-linux")]
pub(crate) const LINUX_LIBSECRET_SPECIFIER: &str = "vael:linux/libsecret";
#[cfg(feature = "vael-linux")]
const LINUX_LIBSECRET_MODULE: &str = include_str!("builtins/linux-libsecret.esm.js");
#[cfg(feature = "vael-linux")]
pub(crate) const LINUX_MOUNTS_SPECIFIER: &str = "vael:linux/mounts";
#[cfg(feature = "vael-linux")]
const LINUX_MOUNTS_MODULE: &str = include_str!("builtins/linux-mounts.esm.js");
#[cfg(feature = "vael-linux")]
pub(crate) const LINUX_SYSTEMD_SPECIFIER: &str = "vael:linux/systemd";
#[cfg(feature = "vael-linux")]
const LINUX_SYSTEMD_MODULE: &str = include_str!("builtins/linux-systemd.esm.js");

#[cfg(feature = "vael-os-facades")]
pub(crate) const OS_KEYRING_SPECIFIER: &str = "vael:os/keyring";
#[cfg(feature = "vael-os-facades")]
const OS_KEYRING_MODULE: &str = include_str!("builtins/os-keyring.esm.js");
#[cfg(feature = "vael-os-facades")]
pub(crate) const OS_SERVICE_SPECIFIER: &str = "vael:os/service";
#[cfg(feature = "vael-os-facades")]
const OS_SERVICE_MODULE: &str = include_str!("builtins/os-service.esm.js");

#[cfg(feature = "vael-unix")]
pub(crate) const UNIX_RLIMIT_SPECIFIER: &str = "vael:unix/rlimit";
#[cfg(feature = "vael-unix")]
const UNIX_RLIMIT_MODULE: &str = include_str!("builtins/unix-rlimit.esm.js");
#[cfg(feature = "vael-unix")]
pub(crate) const UNIX_SIGNALS_SPECIFIER: &str = "vael:unix/signals";
#[cfg(feature = "vael-unix")]
const UNIX_SIGNALS_MODULE: &str = include_str!("builtins/unix-signals.esm.js");
#[cfg(feature = "vael-unix")]
pub(crate) const UNIX_USER_SPECIFIER: &str = "vael:unix/user";
#[cfg(feature = "vael-unix")]
const UNIX_USER_MODULE: &str = include_str!("builtins/unix-user.esm.js");

#[cfg(feature = "vael-win32")]
pub(crate) const WIN32_ACCOUNTS_SPECIFIER: &str = "vael:win32/accounts";
#[cfg(feature = "vael-win32")]
const WIN32_ACCOUNTS_MODULE: &str = include_str!("builtins/win32-accounts.esm.js");
#[cfg(feature = "vael-win32")]
pub(crate) const WIN32_CRED_SPECIFIER: &str = "vael:win32/cred";
#[cfg(feature = "vael-win32")]
const WIN32_CRED_MODULE: &str = include_str!("builtins/win32-cred.esm.js");
#[cfg(feature = "vael-win32")]
pub(crate) const WIN32_ENV_SPECIFIER: &str = "vael:win32/env";
#[cfg(feature = "vael-win32")]
const WIN32_ENV_MODULE: &str = include_str!("builtins/win32-env.esm.js");
#[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
pub(crate) const WIN32_PE_SPECIFIER: &str = "vael:win32/pe";
#[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
const WIN32_PE_MODULE: &str = include_str!("builtins/win32-pe.esm.js");
#[cfg(feature = "vael-win32")]
pub(crate) const WIN32_REGISTRY_SPECIFIER: &str = "vael:win32/registry";
#[cfg(feature = "vael-win32")]
const WIN32_REGISTRY_MODULE: &str = include_str!("builtins/win32-registry.esm.js");
#[cfg(feature = "vael-win32")]
pub(crate) const WIN32_SCHEDULER_SPECIFIER: &str = "vael:win32/scheduler";
#[cfg(feature = "vael-win32")]
const WIN32_SCHEDULER_MODULE: &str = include_str!("builtins/win32-scheduler.esm.js");
#[cfg(feature = "vael-win32")]
pub(crate) const WIN32_SERVICE_SPECIFIER: &str = "vael:win32/service";
#[cfg(feature = "vael-win32")]
const WIN32_SERVICE_MODULE: &str = include_str!("builtins/win32-service.esm.js");
#[cfg(feature = "vael-win32")]
pub(crate) const WIN32_SHORTCUT_SPECIFIER: &str = "vael:win32/shortcut";
#[cfg(feature = "vael-win32")]
const WIN32_SHORTCUT_MODULE: &str = include_str!("builtins/win32-shortcut.esm.js");

/// The canonical module specifier for the `test` built-in.
///
/// Only `vael:test` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const TEST_SPECIFIER: &str = "vael:test";

/// The ECMAScript module source served for [`TEST_SPECIFIER`].
///
/// It re-exports the callable `test` function and the runner helpers from the
/// public `test` module object, so the module and
/// `Vael.getBuiltInModule("vael:test")` share identity. The factory
/// implementation and this ESM wrapper live in `vaeljs_builtins::test`;
/// [`vael_shim`] supplies V8's print, timer, rejection-handler, and event-loop
/// hooks.
const TEST_MODULE: &str = vaeljs_builtins::test::ESM_SOURCE;

/// The canonical module specifier for the `uuid` built-in.
///
/// Only `vael:uuid` resolves to this URL. It is the canonical and only module
/// specifier for this built-in, so the engine caches one module instance for
/// every importer. It is not a `file:` URL and is never read from disk.
pub(crate) const UUID_SPECIFIER: &str = vaeljs_builtins::uuid::SPECIFIER;

/// The ECMAScript module source served for [`UUID_SPECIFIER`].
///
/// It re-exports the version 4 and version 7 generators from the public `uuid`
/// module object, so the module and `Vael.getBuiltInModule("vael:uuid")` share
/// identity. The functions call host ops registered by [`crate::uuid`]; they
/// draw from the operating system CSPRNG and return canonical lowercase text.
const UUID_MODULE: &str = include_str!("builtins/uuid.esm.js");

/// The canonical module specifier for the version 4 UUID built-in.
///
/// Only `vael:uuid/v4` resolves to this URL. It is a thin module over the
/// same function as `uuid.v4`, with that function as both the named
/// `v4` export and the default export. It is not read from disk.
pub(crate) const UUID_V4_SPECIFIER: &str = vaeljs_builtins::uuid::V4_SPECIFIER;

/// The ECMAScript module source served for [`UUID_V4_SPECIFIER`].
///
/// It re-exports `uuid.v4` as the named `v4` export and as the default export,
/// so both exports share one function object.
const UUID_V4_MODULE: &str = include_str!("builtins/uuid-v4.esm.js");

/// The canonical module specifier for the version 7 UUID built-in.
///
/// Only `vael:uuid/v7` resolves to this URL. It is a thin module over the
/// same function as `uuid.v7`, with that function as both the named
/// `v7` export and the default export. It is not read from disk.
pub(crate) const UUID_V7_SPECIFIER: &str = vaeljs_builtins::uuid::V7_SPECIFIER;

/// The ECMAScript module source served for [`UUID_V7_SPECIFIER`].
///
/// It re-exports `uuid.v7` as the named `v7` export and as the default export,
/// so both exports share one function object.
const UUID_V7_MODULE: &str = include_str!("builtins/uuid-v7.esm.js");

/// Registry name and canonical specifier for each implemented built-in module.
///
/// The loader serves one module instance per canonical specifier, and the error
/// messages list the same table, so adding a module in one place is enough. A
/// registry name is the bare key used internally; it is not an import
/// specifier and `Vael.getBuiltInModule` requires the canonical form.
const BUILTINS: &[(&str, &str)] = &[
    ("age", AGE_SPECIFIER),
    #[cfg(feature = "vael-amqp")]
    ("amqp", AMQP_SPECIFIER),
    #[cfg(feature = "vael-ansi")]
    ("ansi", ANSI_SPECIFIER),
    #[cfg(feature = "vael-archive")]
    ("archive", ARCHIVE_SPECIFIER),
    ("assert", ASSERT_SPECIFIER),
    #[cfg(feature = "vael-chars")]
    ("chars", CHARS_SPECIFIER),
    #[cfg(feature = "vael-concurrency")]
    ("concurrency", CONCURRENCY_SPECIFIER),
    #[cfg(feature = "vael-config")]
    ("config", CONFIG_SPECIFIER),
    #[cfg(feature = "vael-config")]
    ("config/dotenv", CONFIG_DOTENV_SPECIFIER),
    #[cfg(feature = "vael-config")]
    ("config/env", CONFIG_ENV_SPECIFIER),
    #[cfg(feature = "vael-config")]
    ("config/json", CONFIG_JSON_SPECIFIER),
    #[cfg(feature = "vael-config")]
    ("config/jsonc", CONFIG_JSONC_SPECIFIER),
    #[cfg(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    ))]
    ("config/keepass", CONFIG_KEEPASS_SPECIFIER),
    #[cfg(feature = "vael-config")]
    ("config/map", CONFIG_MAP_SPECIFIER),
    #[cfg(feature = "vael-config")]
    ("config/toml", CONFIG_TOML_SPECIFIER),
    #[cfg(feature = "vael-config")]
    ("config/yaml", CONFIG_YAML_SPECIFIER),
    ("console", CONSOLE_SPECIFIER),
    ("cron", CRON_SPECIFIER),
    ("crypto", CRYPTO_SPECIFIER),
    #[cfg(feature = "vael-darwin")]
    ("darwin/keychain", DARWIN_KEYCHAIN_SPECIFIER),
    #[cfg(feature = "vael-darwin")]
    ("darwin/launchd", DARWIN_LAUNCHD_SPECIFIER),
    #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
    ("darwin/plist", DARWIN_PLIST_SPECIFIER),
    #[cfg(feature = "vael-db")]
    ("db", DB_SPECIFIER),
    #[cfg(feature = "vael-db")]
    ("db/migrate", DB_MIGRATE_SPECIFIER),
    #[cfg(feature = "vael-dotenv")]
    ("dotenv", DOTENV_SPECIFIER),
    #[cfg(feature = "vael-error")]
    ("error", ERROR_SPECIFIER),
    #[cfg(feature = "vael-exec")]
    ("exec", EXEC_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/script", EXEC_SCRIPT_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/sh", EXEC_SH_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/bash", EXEC_BASH_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/pwsh", EXEC_PWSH_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/powershell", EXEC_POWERSHELL_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/cmd", EXEC_CMD_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/python", EXEC_PYTHON_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/uv", EXEC_UV_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/node", EXEC_NODE_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/deno", EXEC_DENO_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/bun", EXEC_BUN_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/go", EXEC_GO_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/dotnet", EXEC_DOTNET_SPECIFIER),
    #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
    ("exec/ruby", EXEC_RUBY_SPECIFIER),
    #[cfg(feature = "vael-fetch")]
    ("fetch", FETCH_SPECIFIER),
    #[cfg(feature = "vael-fmt")]
    ("fmt", FMT_SPECIFIER),
    #[cfg(feature = "vael-fmt")]
    ("fmt/bytes", FMT_BYTES_SPECIFIER),
    #[cfg(feature = "vael-fmt")]
    ("fmt/duration", FMT_DURATION_SPECIFIER),
    #[cfg(feature = "vael-fmt")]
    ("fmt/inspect", FMT_INSPECT_SPECIFIER),
    #[cfg(feature = "vael-fmt")]
    ("fmt/printf", FMT_PRINTF_SPECIFIER),
    #[cfg(feature = "vael-fmt")]
    ("fmt/strip-ansi-code", FMT_STRIP_ANSI_CODE_SPECIFIER),
    #[cfg(feature = "vael-freebsd")]
    ("freebsd/jails", FREEBSD_JAILS_SPECIFIER),
    #[cfg(feature = "vael-freebsd")]
    ("freebsd/rc", FREEBSD_RC_SPECIFIER),
    ("fs", FS_SPECIFIER),
    ("fs/acl", FS_ACL_SPECIFIER),
    #[cfg(feature = "vael-html")]
    ("html", HTML_SPECIFIER),
    #[cfg(feature = "vael-http")]
    ("http", HTTP_SPECIFIER),
    #[cfg(feature = "vael-keepass")]
    ("keepass", KEEPASS_SPECIFIER),
    #[cfg(feature = "vael-linux")]
    ("linux/keyring", LINUX_KEYRING_SPECIFIER),
    #[cfg(feature = "vael-linux")]
    ("linux/libsecret", LINUX_LIBSECRET_SPECIFIER),
    #[cfg(feature = "vael-linux")]
    ("linux/mounts", LINUX_MOUNTS_SPECIFIER),
    #[cfg(feature = "vael-linux")]
    ("linux/systemd", LINUX_SYSTEMD_SPECIFIER),
    #[cfg(feature = "vael-log")]
    ("log", LOG_SPECIFIER),
    #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
    ("log/file", LOG_FILE_SPECIFIER),
    #[cfg(feature = "vael-log")]
    ("log/json", LOG_JSON_SPECIFIER),
    #[cfg(feature = "vael-metrics")]
    ("metrics", METRICS_SPECIFIER),
    #[cfg(feature = "vael-nats")]
    ("nats", NATS_SPECIFIER),
    ("os", OS_SPECIFIER),
    ("os/dirs", OS_DIRS_SPECIFIER),
    #[cfg(feature = "vael-env")]
    ("os/env", ENV_SPECIFIER),
    #[cfg(feature = "vael-os-facades")]
    ("os/keyring", OS_KEYRING_SPECIFIER),
    ("os/proc", OS_PROC_SPECIFIER),
    ("os/release", OS_RELEASE_SPECIFIER),
    #[cfg(feature = "vael-os-facades")]
    ("os/service", OS_SERVICE_SPECIFIER),
    ("os/signals", OS_SIGNALS_SPECIFIER),
    ("os/sysinfo", OS_SYSINFO_SPECIFIER),
    ("os/user", OS_USER_SPECIFIER),
    #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
    ("otel", OTEL_SPECIFIER),
    ("path", PATH_SPECIFIER),
    #[cfg(feature = "vael-redis")]
    ("redis", REDIS_SPECIFIER),
    #[cfg(feature = "vael-resilience")]
    ("resilience", RESILIENCE_SPECIFIER),
    #[cfg(feature = "vael-resilience")]
    ("resilience/http", RESILIENCE_HTTP_SPECIFIER),
    #[cfg(feature = "vael-results")]
    ("results", RESULTS_SPECIFIER),
    #[cfg(feature = "vael-s3")]
    ("s3", S3_SPECIFIER),
    #[cfg(feature = "vael-slices")]
    ("slices", SLICES_SPECIFIER),
    ("ssh", SSH_SPECIFIER),
    ("stdio", STDIO_SPECIFIER),
    #[cfg(feature = "vael-strings")]
    ("strings", STRINGS_SPECIFIER),
    #[cfg(feature = "vael-template")]
    ("template", TEMPLATE_SPECIFIER),
    ("test", TEST_SPECIFIER),
    #[cfg(feature = "vael-trace")]
    ("trace", TRACE_SPECIFIER),
    #[cfg(feature = "vael-unix")]
    ("unix/rlimit", UNIX_RLIMIT_SPECIFIER),
    #[cfg(feature = "vael-unix")]
    ("unix/signals", UNIX_SIGNALS_SPECIFIER),
    #[cfg(feature = "vael-unix")]
    ("unix/user", UNIX_USER_SPECIFIER),
    ("uuid", UUID_SPECIFIER),
    ("uuid/v4", UUID_V4_SPECIFIER),
    ("uuid/v7", UUID_V7_SPECIFIER),
    #[cfg(feature = "vael-win32")]
    ("win32/accounts", WIN32_ACCOUNTS_SPECIFIER),
    #[cfg(feature = "vael-win32")]
    ("win32/cred", WIN32_CRED_SPECIFIER),
    #[cfg(feature = "vael-win32")]
    ("win32/env", WIN32_ENV_SPECIFIER),
    #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
    ("win32/pe", WIN32_PE_SPECIFIER),
    #[cfg(feature = "vael-win32")]
    ("win32/registry", WIN32_REGISTRY_SPECIFIER),
    #[cfg(feature = "vael-win32")]
    ("win32/scheduler", WIN32_SCHEDULER_SPECIFIER),
    #[cfg(feature = "vael-win32")]
    ("win32/service", WIN32_SERVICE_SPECIFIER),
    #[cfg(feature = "vael-win32")]
    ("win32/shortcut", WIN32_SHORTCUT_SPECIFIER),
];

/// Returns the canonical specifier for a built-in registry name, or `None`.
///
/// This accepts the bare registry name. It is used to match the path of a
/// `vael:` URL, not to accept a bare import specifier. `Vael.getBuiltInModule`
/// takes the canonical specifier instead.
pub(crate) fn resolve_name(name: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .find(|(registry, _)| *registry == name)
        .map(|(_, canonical)| *canonical)
}

/// Returns the canonical specifier for an import specifier, or `None`.
///
/// Only the exact canonical `vael:` specifier is accepted. A bare name is not a
/// built-in module specifier, so a relative, absolute, package, or `node:`
/// specifier is never intercepted. Scheme case folding is handled by the loader
/// through the URL parser.
pub(crate) fn resolve(specifier: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .map(|(_, canonical)| *canonical)
        .find(|canonical| *canonical == specifier)
}

/// Returns whether `name` is a bare registry name for an implemented module.
///
/// The loader uses this only to explain a rejected bare specifier. It never
/// turns the name into a built-in module.
pub(crate) fn is_registry_name(name: &str) -> bool {
    BUILTINS.iter().any(|(registry, _)| *registry == name)
}

/// Returns the module source for a resolved built-in specifier, or `None`.
pub(crate) fn source(specifier: &Url) -> Option<&'static str> {
    match specifier.as_str() {
        AGE_SPECIFIER => Some(AGE_MODULE),
        #[cfg(feature = "vael-amqp")]
        AMQP_SPECIFIER => Some(AMQP_MODULE),
        #[cfg(feature = "vael-ansi")]
        ANSI_SPECIFIER => Some(ANSI_MODULE),
        #[cfg(feature = "vael-archive")]
        ARCHIVE_SPECIFIER => Some(ARCHIVE_MODULE),
        ASSERT_SPECIFIER => Some(ASSERT_MODULE),
        // `vael:chars` is registered natively before the shim runs. The loader
        // still has to answer a load request for it, so it returns an empty
        // sentinel; the module map deduplicates onto the already-registered
        // native module and never compiles this source.
        #[cfg(feature = "vael-chars")]
        CHARS_SPECIFIER => Some(""),
        #[cfg(feature = "vael-concurrency")]
        CONCURRENCY_SPECIFIER => Some(CONCURRENCY_MODULE),
        CONSOLE_SPECIFIER => Some(CONSOLE_MODULE),
        CRON_SPECIFIER => Some(CRON_MODULE),
        CRYPTO_SPECIFIER => Some(CRYPTO_MODULE),
        #[cfg(feature = "vael-darwin")]
        DARWIN_KEYCHAIN_SPECIFIER => Some(DARWIN_KEYCHAIN_MODULE),
        #[cfg(feature = "vael-darwin")]
        DARWIN_LAUNCHD_SPECIFIER => Some(DARWIN_LAUNCHD_MODULE),
        #[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
        DARWIN_PLIST_SPECIFIER => Some(DARWIN_PLIST_MODULE),
        #[cfg(feature = "vael-db")]
        DB_SPECIFIER => Some(DB_MODULE),
        #[cfg(feature = "vael-db")]
        DB_MIGRATE_SPECIFIER => Some(DB_MIGRATE_MODULE),
        #[cfg(feature = "vael-config")]
        CONFIG_SPECIFIER => Some(CONFIG_MODULE),
        #[cfg(feature = "vael-config")]
        CONFIG_DOTENV_SPECIFIER => Some(CONFIG_DOTENV_MODULE),
        #[cfg(feature = "vael-config")]
        CONFIG_ENV_SPECIFIER => Some(CONFIG_ENV_MODULE),
        #[cfg(feature = "vael-config")]
        CONFIG_JSON_SPECIFIER => Some(CONFIG_JSON_MODULE),
        #[cfg(feature = "vael-config")]
        CONFIG_JSONC_SPECIFIER => Some(CONFIG_JSONC_MODULE),
        #[cfg(all(
            feature = "vael-config",
            feature = "config-keepass",
            not(target_arch = "wasm32")
        ))]
        CONFIG_KEEPASS_SPECIFIER => Some(CONFIG_KEEPASS_MODULE),
        #[cfg(feature = "vael-config")]
        CONFIG_MAP_SPECIFIER => Some(CONFIG_MAP_MODULE),
        #[cfg(feature = "vael-config")]
        CONFIG_TOML_SPECIFIER => Some(CONFIG_TOML_MODULE),
        #[cfg(feature = "vael-config")]
        CONFIG_YAML_SPECIFIER => Some(CONFIG_YAML_MODULE),
        #[cfg(feature = "vael-dotenv")]
        DOTENV_SPECIFIER => Some(DOTENV_MODULE),
        #[cfg(feature = "vael-env")]
        ENV_SPECIFIER => Some(ENV_MODULE),
        #[cfg(feature = "vael-error")]
        ERROR_SPECIFIER => Some(ERROR_MODULE),
        #[cfg(feature = "vael-exec")]
        EXEC_SPECIFIER => Some(EXEC_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_SCRIPT_SPECIFIER => Some(EXEC_SCRIPT_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_SH_SPECIFIER => Some(EXEC_SH_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_BASH_SPECIFIER => Some(EXEC_BASH_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_PWSH_SPECIFIER => Some(EXEC_PWSH_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_POWERSHELL_SPECIFIER => Some(EXEC_POWERSHELL_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_CMD_SPECIFIER => Some(EXEC_CMD_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_PYTHON_SPECIFIER => Some(EXEC_PYTHON_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_UV_SPECIFIER => Some(EXEC_UV_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_NODE_SPECIFIER => Some(EXEC_NODE_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_DENO_SPECIFIER => Some(EXEC_DENO_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_BUN_SPECIFIER => Some(EXEC_BUN_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_GO_SPECIFIER => Some(EXEC_GO_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_DOTNET_SPECIFIER => Some(EXEC_DOTNET_MODULE),
        #[cfg(all(feature = "vael-exec", not(target_arch = "wasm32")))]
        EXEC_RUBY_SPECIFIER => Some(EXEC_RUBY_MODULE),
        #[cfg(feature = "vael-fetch")]
        FETCH_SPECIFIER => Some(FETCH_MODULE),
        #[cfg(feature = "vael-s3")]
        S3_SPECIFIER => Some(S3_MODULE),
        #[cfg(feature = "vael-fmt")]
        FMT_SPECIFIER => Some(FMT_MODULE),
        #[cfg(feature = "vael-fmt")]
        FMT_BYTES_SPECIFIER => Some(FMT_BYTES_MODULE),
        #[cfg(feature = "vael-fmt")]
        FMT_DURATION_SPECIFIER => Some(FMT_DURATION_MODULE),
        #[cfg(feature = "vael-fmt")]
        FMT_INSPECT_SPECIFIER => Some(FMT_INSPECT_MODULE),
        #[cfg(feature = "vael-fmt")]
        FMT_PRINTF_SPECIFIER => Some(FMT_PRINTF_MODULE),
        #[cfg(feature = "vael-fmt")]
        FMT_STRIP_ANSI_CODE_SPECIFIER => Some(FMT_STRIP_ANSI_CODE_MODULE),
        #[cfg(feature = "vael-freebsd")]
        FREEBSD_JAILS_SPECIFIER => Some(FREEBSD_JAILS_MODULE),
        #[cfg(feature = "vael-freebsd")]
        FREEBSD_RC_SPECIFIER => Some(FREEBSD_RC_MODULE),
        FS_SPECIFIER => Some(FS_MODULE),
        FS_ACL_SPECIFIER => Some(FS_ACL_MODULE),
        #[cfg(feature = "vael-html")]
        HTML_SPECIFIER => Some(HTML_MODULE),
        #[cfg(feature = "vael-http")]
        HTTP_SPECIFIER => Some(HTTP_MODULE),
        #[cfg(feature = "vael-keepass")]
        KEEPASS_SPECIFIER => Some(KEEPASS_MODULE),
        #[cfg(feature = "vael-linux")]
        LINUX_KEYRING_SPECIFIER => Some(LINUX_KEYRING_MODULE),
        #[cfg(feature = "vael-linux")]
        LINUX_LIBSECRET_SPECIFIER => Some(LINUX_LIBSECRET_MODULE),
        #[cfg(feature = "vael-linux")]
        LINUX_MOUNTS_SPECIFIER => Some(LINUX_MOUNTS_MODULE),
        #[cfg(feature = "vael-linux")]
        LINUX_SYSTEMD_SPECIFIER => Some(LINUX_SYSTEMD_MODULE),
        #[cfg(feature = "vael-log")]
        LOG_SPECIFIER => Some(LOG_MODULE),
        #[cfg(feature = "vael-log")]
        LOG_JSON_SPECIFIER => Some(LOG_JSON_MODULE),
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        LOG_FILE_SPECIFIER => Some(LOG_FILE_MODULE),
        #[cfg(feature = "vael-metrics")]
        METRICS_SPECIFIER => Some(METRICS_MODULE),
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        OTEL_SPECIFIER => Some(OTEL_MODULE),
        #[cfg(feature = "vael-nats")]
        NATS_SPECIFIER => Some(NATS_MODULE),
        OS_SPECIFIER => Some(OS_MODULE),
        OS_DIRS_SPECIFIER => Some(OS_DIRS_MODULE),
        #[cfg(feature = "vael-os-facades")]
        OS_KEYRING_SPECIFIER => Some(OS_KEYRING_MODULE),
        OS_PROC_SPECIFIER => Some(OS_PROC_MODULE),
        OS_RELEASE_SPECIFIER => Some(OS_RELEASE_MODULE),
        #[cfg(feature = "vael-os-facades")]
        OS_SERVICE_SPECIFIER => Some(OS_SERVICE_MODULE),
        OS_SIGNALS_SPECIFIER => Some(OS_SIGNALS_MODULE),
        OS_SYSINFO_SPECIFIER => Some(OS_SYSINFO_MODULE),
        OS_USER_SPECIFIER => Some(OS_USER_MODULE),
        PATH_SPECIFIER => Some(PATH_MODULE),
        #[cfg(feature = "vael-redis")]
        REDIS_SPECIFIER => Some(REDIS_MODULE),
        #[cfg(feature = "vael-resilience")]
        RESILIENCE_SPECIFIER => Some(RESILIENCE_MODULE),
        #[cfg(feature = "vael-resilience")]
        RESILIENCE_HTTP_SPECIFIER => Some(RESILIENCE_HTTP_MODULE),
        #[cfg(feature = "vael-results")]
        RESULTS_SPECIFIER => Some(RESULTS_MODULE),
        #[cfg(feature = "vael-slices")]
        SLICES_SPECIFIER => Some(SLICES_MODULE),
        SSH_SPECIFIER => Some(SSH_MODULE),
        STDIO_SPECIFIER => Some(STDIO_MODULE),
        // `vael:strings` is registered natively before the shim runs. The loader
        // still has to answer a load request for it, so it returns an empty
        // sentinel; the module map deduplicates onto the already-registered
        // native module and never compiles this source.
        #[cfg(feature = "vael-strings")]
        STRINGS_SPECIFIER => Some(""),
        #[cfg(feature = "vael-template")]
        TEMPLATE_SPECIFIER => Some(TEMPLATE_MODULE),
        #[cfg(feature = "vael-trace")]
        TRACE_SPECIFIER => Some(TRACE_MODULE),
        TEST_SPECIFIER => Some(TEST_MODULE),
        #[cfg(feature = "vael-unix")]
        UNIX_RLIMIT_SPECIFIER => Some(UNIX_RLIMIT_MODULE),
        #[cfg(feature = "vael-unix")]
        UNIX_SIGNALS_SPECIFIER => Some(UNIX_SIGNALS_MODULE),
        #[cfg(feature = "vael-unix")]
        UNIX_USER_SPECIFIER => Some(UNIX_USER_MODULE),
        UUID_SPECIFIER => Some(UUID_MODULE),
        UUID_V4_SPECIFIER => Some(UUID_V4_MODULE),
        UUID_V7_SPECIFIER => Some(UUID_V7_MODULE),
        #[cfg(feature = "vael-win32")]
        WIN32_ACCOUNTS_SPECIFIER => Some(WIN32_ACCOUNTS_MODULE),
        #[cfg(feature = "vael-win32")]
        WIN32_CRED_SPECIFIER => Some(WIN32_CRED_MODULE),
        #[cfg(feature = "vael-win32")]
        WIN32_ENV_SPECIFIER => Some(WIN32_ENV_MODULE),
        #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
        WIN32_PE_SPECIFIER => Some(WIN32_PE_MODULE),
        #[cfg(feature = "vael-win32")]
        WIN32_REGISTRY_SPECIFIER => Some(WIN32_REGISTRY_MODULE),
        #[cfg(feature = "vael-win32")]
        WIN32_SCHEDULER_SPECIFIER => Some(WIN32_SCHEDULER_MODULE),
        #[cfg(feature = "vael-win32")]
        WIN32_SERVICE_SPECIFIER => Some(WIN32_SERVICE_MODULE),
        #[cfg(feature = "vael-win32")]
        WIN32_SHORTCUT_SPECIFIER => Some(WIN32_SHORTCUT_MODULE),
        _ => None,
    }
}

/// Human-readable list of implemented built-in specifiers, for error messages.
pub(crate) fn implemented_specifiers() -> String {
    BUILTINS
        .iter()
        .map(|(_, canonical)| *canonical)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Returns all canonical built-in specifiers enabled in this build.
pub(crate) fn active_specifiers() -> Vec<&'static str> {
    BUILTINS.iter().map(|(_, canonical)| *canonical).collect()
}

#[cfg(test)]
mod tests {
    use super::OS_ARCH_TOKEN;
    use super::OS_DARWIN_TOKEN;
    use super::OS_DEV_NULL_TOKEN;
    use super::OS_DIR_SEP_TOKEN;
    use super::OS_EOL_TOKEN;
    use super::OS_EXE_EXT_TOKEN;
    use super::OS_FREEBSD_TOKEN;
    use super::OS_LINUX_TOKEN;
    use super::OS_PATH_SEP_TOKEN;
    use super::OS_PLATFORM_TOKEN;
    use super::OS_UNIX_TOKEN;
    use super::OS_WINDOWS_TOKEN;
    use super::implemented_specifiers;
    use super::is_registry_name;
    use super::resolve;
    use super::resolve_name;
    use super::vael_shim;
    use super::{
        ANSI_REGISTRY_TOKEN, ARCHIVE_REGISTRY_TOKEN, CONCURRENCY_REGISTRY_TOKEN,
        DARWIN_REGISTRY_TOKEN, DB_REGISTRY_TOKEN, DOTENV_REGISTRY_TOKEN, ENV_REGISTRY_TOKEN,
        ERROR_REGISTRY_TOKEN, EXEC_REGISTRY_TOKEN, FETCH_REGISTRY_TOKEN, FMT_REGISTRY_TOKEN,
        FREEBSD_REGISTRY_TOKEN, HTML_REGISTRY_TOKEN, LAZY_FACTORIES_TOKEN, LINUX_REGISTRY_TOKEN,
        NATIVE_ENTRIES_TOKEN, NATIVE_STRINGS_TOKEN, OS_FACADES_KEYRING_REGISTRY_TOKEN,
        OS_FACADES_SERVICE_REGISTRY_TOKEN, RESILIENCE_REGISTRY_TOKEN, RESULTS_REGISTRY_TOKEN,
        S3_REGISTRY_TOKEN, SLICES_REGISTRY_TOKEN, TEMPLATE_REGISTRY_TOKEN, UNIX_REGISTRY_TOKEN,
        WIN32_REGISTRY_TOKEN,
    };
    use deno_core::url::Url;

    /// The shim is not valid JavaScript until the twelve `os` placeholders are
    /// replaced, so a missing substitution must fail here rather than at the
    /// first `Runtime::new`.
    /// Only the canonical `vael:` specifier is an import specifier. A bare
    /// registry name is not, and case folding belongs to the URL parser in the
    /// loader rather than to this exact lookup.
    #[test]
    fn only_canonical_specifiers_resolve() {
        assert_eq!(resolve("vael:age"), Some("vael:age"));
        assert_eq!(resolve("vael:uuid/v4"), Some("vael:uuid/v4"));
        assert_eq!(resolve("age"), None);
        assert_eq!(resolve("uuid/v4"), None);
        assert_eq!(resolve("VAEL:age"), None);
        assert_eq!(resolve("vael:nope"), None);
        assert_eq!(resolve("./age.js"), None);
    }

    /// The registry keeps bare names as internal keys only. Error reporting can
    /// suggest the canonical spelling without ever treating the bare name as a
    /// module.
    #[test]
    fn bare_registry_names_are_internal_keys_only() {
        assert_eq!(resolve_name("age"), Some("vael:age"));
        assert_eq!(resolve_name("uuid/v7"), Some("vael:uuid/v7"));
        assert_eq!(resolve_name("vael:age"), None);
        assert!(is_registry_name("age"));
        assert!(!is_registry_name("vael:age"));
        assert!(!is_registry_name("lodash"));
    }

    /// Error messages list canonical specifiers only, never the internal bare
    /// registry names that a detached package resolver could later own.
    #[test]
    fn implemented_specifiers_lists_canonical_names_only() {
        let list = implemented_specifiers();
        let expected_prefix = match (
            cfg!(feature = "vael-amqp"),
            cfg!(feature = "vael-ansi"),
            cfg!(feature = "vael-archive"),
        ) {
            (true, true, true) => "vael:age, vael:amqp, vael:ansi, vael:archive, vael:assert",
            (true, true, false) => "vael:age, vael:amqp, vael:ansi, vael:assert",
            (true, false, true) => "vael:age, vael:amqp, vael:archive, vael:assert",
            (true, false, false) => "vael:age, vael:amqp, vael:assert",
            (false, true, true) => "vael:age, vael:ansi, vael:archive, vael:assert",
            (false, true, false) => "vael:age, vael:ansi, vael:assert",
            (false, false, true) => "vael:age, vael:archive, vael:assert",
            (false, false, false) => "vael:age, vael:assert",
        };
        assert!(list.starts_with(expected_prefix));
        assert!(list.ends_with(if cfg!(feature = "vael-win32") {
            "vael:win32/shortcut"
        } else {
            "vael:uuid/v4, vael:uuid/v7"
        }));
        assert!(!list.contains(", age"));
    }

    #[test]
    fn shim_substitutes_the_build_target_constants() {
        let shim = vael_shim();
        assert!(!shim.contains(OS_PLATFORM_TOKEN));
        assert!(!shim.contains(OS_ARCH_TOKEN));
        assert!(!shim.contains(OS_WINDOWS_TOKEN));
        assert!(!shim.contains(OS_LINUX_TOKEN));
        assert!(!shim.contains(OS_DARWIN_TOKEN));
        assert!(!shim.contains(OS_FREEBSD_TOKEN));
        assert!(!shim.contains(OS_UNIX_TOKEN));
        assert!(!shim.contains(OS_EOL_TOKEN));
        assert!(!shim.contains(OS_PATH_SEP_TOKEN));
        assert!(!shim.contains(OS_DIR_SEP_TOKEN));
        assert!(!shim.contains(OS_DEV_NULL_TOKEN));
        assert!(!shim.contains(OS_EXE_EXT_TOKEN));
        assert!(!shim.contains(LAZY_FACTORIES_TOKEN));
        assert!(!shim.contains(ANSI_REGISTRY_TOKEN));
        assert!(!shim.contains(ARCHIVE_REGISTRY_TOKEN));
        assert!(!shim.contains(FMT_REGISTRY_TOKEN));
        assert!(!shim.contains(NATIVE_ENTRIES_TOKEN));
        assert!(!shim.contains(NATIVE_STRINGS_TOKEN));
        assert!(!shim.contains(SLICES_REGISTRY_TOKEN));
        assert!(!shim.contains(DB_REGISTRY_TOKEN));
        assert!(!shim.contains(ENV_REGISTRY_TOKEN));
        assert!(!shim.contains(DOTENV_REGISTRY_TOKEN));
        assert!(!shim.contains(EXEC_REGISTRY_TOKEN));
        assert!(!shim.contains(FETCH_REGISTRY_TOKEN));
        assert!(!shim.contains(S3_REGISTRY_TOKEN));
        assert!(!shim.contains(HTML_REGISTRY_TOKEN));
        assert!(!shim.contains(TEMPLATE_REGISTRY_TOKEN));
        assert!(!shim.contains(UNIX_REGISTRY_TOKEN));
        assert!(!shim.contains(LINUX_REGISTRY_TOKEN));
        assert!(!shim.contains(DARWIN_REGISTRY_TOKEN));
        assert!(!shim.contains(FREEBSD_REGISTRY_TOKEN));
        assert!(!shim.contains(OS_FACADES_KEYRING_REGISTRY_TOKEN));
        assert!(!shim.contains(OS_FACADES_SERVICE_REGISTRY_TOKEN));
        assert!(!shim.contains(WIN32_REGISTRY_TOKEN));
        assert!(!shim.contains(ERROR_REGISTRY_TOKEN));
        assert!(!shim.contains(RESULTS_REGISTRY_TOKEN));
        assert!(!shim.contains(CONCURRENCY_REGISTRY_TOKEN));
        assert!(!shim.contains(RESILIENCE_REGISTRY_TOKEN));
        assert!(
            shim.contains(&format!(
                "platform: \"{}\"",
                vaeljs_builtins::os::platform()
            )),
            "platform literal is missing from the shim"
        );
        assert!(
            shim.contains(&format!("arch: \"{}\"", vaeljs_builtins::os::arch())),
            "arch literal is missing from the shim"
        );

        #[cfg(feature = "vael-chars")]
        {
            assert!(
                shim.contains("...globalThis.__vaelNativeBuiltins,"),
                "the native chars entries were not spliced into the registry"
            );
            assert!(
                !shim.contains("const chars = "),
                "a JavaScript chars implementation was spliced in"
            );
            assert!(
                !shim.contains("function isChar("),
                "a JavaScript chars implementation is present"
            );
        }
        #[cfg(not(feature = "vael-chars"))]
        {
            assert!(
                !shim.contains("...globalThis.__vaelNativeBuiltins,"),
                "the disabled chars registry entry is present"
            );
            assert!(
                !shim.contains("const chars = "),
                "the disabled chars declaration is present"
            );
            assert!(
                !shim.contains("function isChar("),
                "the disabled chars implementation is present"
            );
        }

        #[cfg(feature = "vael-strings")]
        {
            assert!(
                shim.contains("...globalThis.__vaelNativeStrings,"),
                "the native strings entry was not spliced into the registry"
            );
            assert!(
                !shim.contains("const strings = Object.freeze("),
                "a JavaScript strings implementation was spliced in"
            );
            assert!(
                !shim.contains("function equalFold("),
                "a JavaScript strings implementation is present"
            );
        }
        #[cfg(not(feature = "vael-strings"))]
        {
            assert!(
                !shim.contains("globalThis.__vaelNativeStrings"),
                "the disabled strings registry entry is present"
            );
            assert!(
                !shim.contains("const strings = Object.freeze("),
                "the disabled strings declaration is present"
            );
            assert!(
                !shim.contains("function equalFold("),
                "the disabled strings implementation is present"
            );
        }

        #[cfg(feature = "vael-slices")]
        {
            let slices_src = super::lazy_vael_factory_source("slices").expect("slices factory");
            assert!(
                slices_src.contains("function createVaelSlices(host)"),
                "the slices implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:slices\", null],"),
                "the slices registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-slices"))]
        {
            assert!(
                super::lazy_vael_factory_source("slices").is_none(),
                "the disabled slices factory is present"
            );
            assert!(
                !shim.contains("function createVaelSlices(host)"),
                "the disabled slices implementation is present"
            );
            assert!(
                !shim.contains("class CharSlice"),
                "the disabled slices source is present"
            );
            assert!(
                !shim.contains("[\"vael:slices\","),
                "the disabled slices registry entry is present"
            );
        }

        #[cfg(feature = "vael-db")]
        {
            let db_src = super::lazy_vael_factory_source("db").expect("db factory");
            assert!(
                db_src.contains("op_vael_db_open"),
                "the db implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:db\", null],"),
                "the db registry entry is missing"
            );
            assert!(
                db_src.contains("op_vael_db_migrate_up"),
                "the db/migrate implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:db/migrate\", null],"),
                "the db/migrate registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-db"))]
        {
            assert!(
                super::lazy_vael_factory_source("db").is_none(),
                "the disabled db factory is present"
            );
            assert!(
                !shim.contains("[\"vael:db\","),
                "the disabled db registry entry is present"
            );
            assert!(
                !shim.contains("[\"vael:db/migrate\","),
                "the disabled db/migrate registry entry is present"
            );
        }

        #[cfg(feature = "vael-exec")]
        {
            let exec_src = super::lazy_vael_factory_source("exec").expect("exec factory");
            assert!(
                exec_src.contains("op_vael_exec_output_sync"),
                "the exec implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:exec\", null],"),
                "the exec registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-exec"))]
        {
            assert!(
                super::lazy_vael_factory_source("exec").is_none(),
                "the disabled exec factory is present"
            );
            assert!(
                !shim.contains("[\"vael:exec\","),
                "the disabled exec registry entry is present"
            );
        }

        #[cfg(feature = "vael-fetch")]
        {
            let fetch_src = super::lazy_vael_factory_source("fetch").expect("fetch factory");
            assert!(
                fetch_src.contains("op_vael_fetch_sync"),
                "the fetch implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:fetch\", null],"),
                "the fetch registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-fetch"))]
        {
            assert!(
                super::lazy_vael_factory_source("fetch").is_none(),
                "the disabled fetch factory is present"
            );
            assert!(
                !shim.contains("[\"vael:fetch\","),
                "the disabled fetch registry entry is present"
            );
        }

        #[cfg(feature = "vael-ansi")]
        {
            let ansi_src = super::lazy_vael_factory_source("ansi").expect("ansi factory");
            assert!(
                ansi_src.contains("op_vael_ansi_is_stdout_tty"),
                "the ansi implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:ansi\", null],"),
                "the ansi registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-ansi"))]
        {
            assert!(
                super::lazy_vael_factory_source("ansi").is_none(),
                "the disabled ansi factory is present"
            );
            assert!(
                !shim.contains("[\"vael:ansi\","),
                "the disabled ansi registry entry is present"
            );
        }

        #[cfg(feature = "vael-fmt")]
        {
            let fmt_src = super::lazy_vael_factory_source("fmt").expect("fmt factory");
            assert!(
                fmt_src.contains("op_vael_fmt_write_stdout"),
                "the fmt implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:fmt\", null],"),
                "the fmt registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-fmt"))]
        {
            assert!(
                super::lazy_vael_factory_source("fmt").is_none(),
                "the disabled fmt factory is present"
            );
            assert!(
                !shim.contains("[\"vael:fmt\","),
                "the disabled fmt registry entry is present"
            );
        }

        #[cfg(feature = "vael-error")]
        {
            let error_src = super::lazy_vael_factory_source("error").expect("error factory");
            assert!(
                error_src.contains("installVaelError"),
                "the error implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:error\", null],"),
                "the error registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-error"))]
        {
            assert!(
                super::lazy_vael_factory_source("error").is_none(),
                "the disabled error factory is present"
            );
            assert!(
                !shim.contains("[\"vael:error\","),
                "the disabled error registry entry is present"
            );
        }

        #[cfg(feature = "vael-results")]
        {
            let results_src = super::lazy_vael_factory_source("results").expect("results factory");
            assert!(
                results_src.contains("installVaelResults"),
                "the results implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:results\", null],"),
                "the results registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-results"))]
        {
            assert!(
                super::lazy_vael_factory_source("results").is_none(),
                "the disabled results factory is present"
            );
            assert!(
                !shim.contains("[\"vael:results\","),
                "the disabled results registry entry is present"
            );
        }

        #[cfg(feature = "vael-concurrency")]
        {
            let conc_src =
                super::lazy_vael_factory_source("concurrency").expect("concurrency factory");
            assert!(
                conc_src.contains("installVaelConcurrency"),
                "the concurrency implementation is missing"
            );
            assert!(
                shim.contains("[\"vael:concurrency\", null],"),
                "the concurrency registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-concurrency"))]
        {
            assert!(
                super::lazy_vael_factory_source("concurrency").is_none(),
                "the disabled concurrency factory is present"
            );
            assert!(
                !shim.contains("[\"vael:concurrency\","),
                "the disabled concurrency registry entry is present"
            );
        }

        #[cfg(feature = "vael-resilience")]
        {
            let res_src =
                super::lazy_vael_factory_source("resilience").expect("resilience factory");
            assert!(
                res_src.contains("installVaelResilience"),
                "the resilience implementation is missing"
            );
            assert!(
                res_src.contains("op_vael_monotonic_now_ms"),
                "the resilience clock op is missing"
            );
            assert!(
                shim.contains("[\"vael:resilience\", null],"),
                "the resilience registry entry is missing"
            );
            assert!(
                shim.contains("[\"vael:resilience/http\", null],"),
                "the resilience/http registry entry is missing"
            );
        }
        #[cfg(not(feature = "vael-resilience"))]
        {
            assert!(
                super::lazy_vael_factory_source("resilience").is_none(),
                "the disabled resilience factory is present"
            );
            assert!(
                !shim.contains("[\"vael:resilience\","),
                "the disabled resilience registry entry is present"
            );
            assert!(
                !shim.contains("[\"vael:resilience/http\","),
                "the disabled resilience/http registry entry is present"
            );
        }
    }

    /// A disabled module must be absent from both the name table the loader
    /// consults and the source table it serves. The enabled module is present.
    #[test]
    fn module_tables_follow_the_chars_strings_and_slices_features() {
        let chars = Url::parse("vael:chars").expect("valid chars specifier");
        let strings = Url::parse("vael:strings").expect("valid strings specifier");
        let slices = Url::parse("vael:slices").expect("valid slices specifier");
        let db = Url::parse("vael:db").expect("valid db specifier");
        let db_migrate = Url::parse("vael:db/migrate").expect("valid db/migrate specifier");

        #[cfg(feature = "vael-chars")]
        {
            assert_eq!(super::resolve("vael:chars"), Some(super::CHARS_SPECIFIER));
            assert_eq!(super::source(&chars), Some(""));
            assert!(super::implemented_specifiers().contains("vael:chars"));
        }
        #[cfg(not(feature = "vael-chars"))]
        {
            assert_eq!(super::resolve("vael:chars"), None);
            assert!(super::source(&chars).is_none());
            assert!(!super::implemented_specifiers().contains("vael:chars"));
        }

        #[cfg(feature = "vael-strings")]
        {
            assert_eq!(
                super::resolve("vael:strings"),
                Some(super::STRINGS_SPECIFIER)
            );
            assert_eq!(super::source(&strings), Some(""));
            assert!(super::implemented_specifiers().contains("vael:strings"));
        }
        #[cfg(not(feature = "vael-strings"))]
        {
            assert_eq!(super::resolve("vael:strings"), None);
            assert!(super::source(&strings).is_none());
            assert!(!super::implemented_specifiers().contains("vael:strings"));
        }

        #[cfg(feature = "vael-slices")]
        {
            assert_eq!(super::resolve("vael:slices"), Some(super::SLICES_SPECIFIER));
            assert!(super::source(&slices).is_some());
            assert!(super::implemented_specifiers().contains("vael:slices"));
        }
        #[cfg(not(feature = "vael-slices"))]
        {
            assert_eq!(super::resolve("vael:slices"), None);
            assert!(super::source(&slices).is_none());
            assert!(!super::implemented_specifiers().contains("vael:slices"));
        }

        #[cfg(feature = "vael-db")]
        {
            assert_eq!(super::resolve("vael:db"), Some(super::DB_SPECIFIER));
            assert!(super::source(&db).is_some());
            assert!(super::implemented_specifiers().contains("vael:db"));
            assert_eq!(
                super::resolve("vael:db/migrate"),
                Some(super::DB_MIGRATE_SPECIFIER)
            );
            assert!(super::source(&db_migrate).is_some());
            assert!(super::implemented_specifiers().contains("vael:db/migrate"));
        }
        #[cfg(not(feature = "vael-db"))]
        {
            assert_eq!(super::resolve("vael:db"), None);
            assert!(super::source(&db).is_none());
            assert!(!super::implemented_specifiers().contains("vael:db"));
            assert_eq!(super::resolve("vael:db/migrate"), None);
            assert!(super::source(&db_migrate).is_none());
            assert!(!super::implemented_specifiers().contains("vael:db/migrate"));
        }

        let ansi = Url::parse("vael:ansi").expect("valid ansi specifier");
        #[cfg(feature = "vael-ansi")]
        {
            assert_eq!(super::resolve("vael:ansi"), Some(super::ANSI_SPECIFIER));
            assert!(super::source(&ansi).is_some());
            assert!(super::implemented_specifiers().contains("vael:ansi"));
        }
        #[cfg(not(feature = "vael-ansi"))]
        {
            assert_eq!(super::resolve("vael:ansi"), None);
            assert!(super::source(&ansi).is_none());
            assert!(!super::implemented_specifiers().contains("vael:ansi"));
        }

        let archive = Url::parse("vael:archive").expect("valid archive specifier");
        #[cfg(feature = "vael-archive")]
        {
            assert_eq!(
                super::resolve("vael:archive"),
                Some(super::ARCHIVE_SPECIFIER)
            );
            assert!(super::source(&archive).is_some());
            assert!(super::implemented_specifiers().contains("vael:archive"));
        }
        #[cfg(not(feature = "vael-archive"))]
        {
            assert_eq!(super::resolve("vael:archive"), None);
            assert!(super::source(&archive).is_none());
            assert!(!super::implemented_specifiers().contains("vael:archive"));
        }

        let fmt_specs = [
            "vael:fmt",
            "vael:fmt/bytes",
            "vael:fmt/duration",
            "vael:fmt/inspect",
            "vael:fmt/printf",
            "vael:fmt/strip-ansi-code",
        ];
        for spec in fmt_specs {
            let url = Url::parse(spec).expect("valid fmt specifier");
            #[cfg(feature = "vael-fmt")]
            {
                assert_eq!(super::resolve(spec), Some(spec));
                assert!(super::source(&url).is_some());
                assert!(super::implemented_specifiers().contains(spec));
            }
            #[cfg(not(feature = "vael-fmt"))]
            {
                assert_eq!(super::resolve(spec), None);
                assert!(super::source(&url).is_none());
                assert!(!super::implemented_specifiers().contains(spec));
            }
        }

        let error_url = Url::parse("vael:error").expect("valid error specifier");
        #[cfg(feature = "vael-error")]
        {
            assert_eq!(super::resolve("vael:error"), Some(super::ERROR_SPECIFIER));
            assert_eq!(super::resolve_name("error"), Some(super::ERROR_SPECIFIER));
            assert!(super::source(&error_url).is_some());
            assert!(super::implemented_specifiers().contains("vael:error"));
        }
        #[cfg(not(feature = "vael-error"))]
        {
            assert_eq!(super::resolve("vael:error"), None);
            assert_eq!(super::resolve_name("error"), None);
            assert!(super::source(&error_url).is_none());
            assert!(!super::implemented_specifiers().contains("vael:error"));
        }

        let results_url = Url::parse("vael:results").expect("valid results specifier");
        #[cfg(feature = "vael-results")]
        {
            assert_eq!(
                super::resolve("vael:results"),
                Some(super::RESULTS_SPECIFIER)
            );
            assert_eq!(
                super::resolve_name("results"),
                Some(super::RESULTS_SPECIFIER)
            );
            assert!(super::source(&results_url).is_some());
            assert!(super::implemented_specifiers().contains("vael:results"));
        }
        #[cfg(not(feature = "vael-results"))]
        {
            assert_eq!(super::resolve("vael:results"), None);
            assert_eq!(super::resolve_name("results"), None);
            assert!(super::source(&results_url).is_none());
            assert!(!super::implemented_specifiers().contains("vael:results"));
        }

        let concurrency_url = Url::parse("vael:concurrency").expect("valid concurrency specifier");
        #[cfg(feature = "vael-concurrency")]
        {
            assert_eq!(
                super::resolve("vael:concurrency"),
                Some(super::CONCURRENCY_SPECIFIER)
            );
            assert_eq!(
                super::resolve_name("concurrency"),
                Some(super::CONCURRENCY_SPECIFIER)
            );
            assert!(super::source(&concurrency_url).is_some());
            assert!(super::implemented_specifiers().contains("vael:concurrency"));
        }
        #[cfg(not(feature = "vael-concurrency"))]
        {
            assert_eq!(super::resolve("vael:concurrency"), None);
            assert_eq!(super::resolve_name("concurrency"), None);
            assert!(super::source(&concurrency_url).is_none());
            assert!(!super::implemented_specifiers().contains("vael:concurrency"));
        }

        let resilience_url = Url::parse("vael:resilience").expect("valid resilience specifier");
        let resilience_http_url =
            Url::parse("vael:resilience/http").expect("valid resilience/http specifier");
        #[cfg(feature = "vael-resilience")]
        {
            assert_eq!(
                super::resolve("vael:resilience"),
                Some(super::RESILIENCE_SPECIFIER)
            );
            assert_eq!(
                super::resolve_name("resilience"),
                Some(super::RESILIENCE_SPECIFIER)
            );
            assert!(super::source(&resilience_url).is_some());
            assert!(super::implemented_specifiers().contains("vael:resilience"));
            assert_eq!(
                super::resolve("vael:resilience/http"),
                Some(super::RESILIENCE_HTTP_SPECIFIER)
            );
            assert_eq!(
                super::resolve_name("resilience/http"),
                Some(super::RESILIENCE_HTTP_SPECIFIER)
            );
            assert!(super::source(&resilience_http_url).is_some());
            assert!(super::implemented_specifiers().contains("vael:resilience/http"));
        }
        #[cfg(not(feature = "vael-resilience"))]
        {
            assert_eq!(super::resolve("vael:resilience"), None);
            assert_eq!(super::resolve_name("resilience"), None);
            assert!(super::source(&resilience_url).is_none());
            assert!(!super::implemented_specifiers().contains("vael:resilience"));
            assert_eq!(super::resolve("vael:resilience/http"), None);
            assert_eq!(super::resolve_name("resilience/http"), None);
            assert!(super::source(&resilience_http_url).is_none());
            assert!(!super::implemented_specifiers().contains("vael:resilience/http"));
        }
    }
}
