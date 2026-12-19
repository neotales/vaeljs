//! Runs ECMAScript and erasable TypeScript modules on V8 through Deno's Rust bindings.
//!
//! [`Runtime`] supports both single-shot execution ([`Runtime::run_file`],
//! [`Runtime::run_url`], [`Runtime::run_source`], plus `*_async` counterparts,
//! which consume the runtime after one entry module and return
//! [`Error::RuntimeConsumed`] on subsequent runs) and multi-turn sessions
//! ([`Runtime::load_file`], [`Runtime::load_source`], [`Runtime::call_function`],
//! [`Runtime::call_export`], and their `*_async` counterparts, which keep the
//! isolate open across turns until [`Runtime`] is dropped or `process.exit()`
//! runs).
//!
//! [`Runtime::new`] is local-only with zero implicit `vael.jsonc` discovery.
//! [`Runtime::with_import_resolver`] and [`Runtime::with_options`] (via
//! [`RuntimeOptions`]) opt in to an explicit `vaeljs_manifest::ImportResolver`
//! for `imports` and `workspaces` resolution from local `file:` modules.
//! [`Runtime::with_remote`] (or [`RuntimeOptions::with_remote`]) adds an
//! explicit opt-in for HTTPS modules: it accepts an HTTPS entry through
//! [`Runtime::run_url`] and lets any module import an absolute `https:` URL.
//! Remote modules keep the requested URL as their identity, resolve their
//! relative imports against it, and cannot import `file:`. Only `https:` is a
//! remote transport; redirects must stay credential-free HTTPS and within the
//! configured limit. The client sends no ambient credentials and reads no proxy
//! environment. It is not SSRF protection and not a sandbox: remote code runs
//! with the process's authority. Downloads are cached in one user-profile
//! package cache, `$XDG_CACHE_HOME/vaeljs/packages` or
//! `$HOME/.cache/vaeljs/packages`, keyed by a hash of the canonical URL
//! including its query; entries are written atomically, verify a body length
//! and SHA-256 digest, and revalidate with HTTP validators and upstream
//! `Age`/`Date`. There is no lockfile, signature, or content-addressed store.
//! [`RemoteOptions`] sets the per-module deadline, body, aggregate byte,
//! module-count, and redirect limits, and the cache directory.
//!
//! With remote loading enabled, `jsr:@scope/name[@constraint][/subpath]` imports
//! resolve through the public JSR registry. The package's `meta.json` selects an
//! exact version, the version metadata resolves the entrypoint through the
//! package exports, and every file is checked against the version manifest's
//! length and SHA-256 before it is type-stripped and executed. That check proves
//! consistency with the retrieved metadata; it is not a publisher signature,
//! and the cache is not an authentication boundary. The same HTTPS
//! client, redirect policy, deadlines, and user cache are used, and metadata and
//! files are cached by URL. A `jsr:` import with remote loading disabled is
//! rejected. A direct `https://jsr.io/...` import from a local or ordinary
//! remote module is an ordinary HTTPS module, not a `jsr:` import; an explicit
//! jsr.io URL imported inside a JSR graph is verified against the manifest. If
//! the same canonical URL is already pending from a `jsr:` resolution
//! (including a bare `import.meta.resolve` or a failed verified load), a later
//! direct load of that URL takes the verified path because the original
//! specifier is not recoverable at load time; that is conservative
//! verification, not a bypass. Inside JSR packages, there is no lockfile,
//! publisher signature, dist-tag, private registry, `npm:`, `node:`, or
//! import-map support; a JSR package that imports those specifiers fails at
//! resolution. Resolution is synchronous,
//! so the first metadata request for a package or version blocks the isolate
//! thread.
//!
//! With remote loading enabled, `gh:owner/repo@ref/path` and
//! `github:owner/repo@ref/path` are accepted as an entry or an import, including
//! from a verified `jsr:` module. Each is validated and normalized to one
//! credential-free `https://raw.githubusercontent.com/owner/repo/ref/path` URL,
//! then loaded as that HTTPS module, so the same limits, redirect policy, cache,
//! identity, and relative-import base apply. The legacy
//! `gh:owner/repo/path/@ref` spelling is also accepted. The reference is one
//! path segment: a tag, a branch, or a commit SHA, but not a branch name
//! containing `/`. Percent signs, `..` segments, backslashes, queries, and
//! fragments are rejected. GitHub is not an allowlist: any `https:` URL is still
//! allowed, and remote code is not sandboxed.
//!
//! It provides the `age`, `ansi`, `archive` (when `vael-archive` is enabled),
//! `assert`, `chars`, `console`, `cron`, `crypto`, `db` (when `vael-db` is
//! enabled), `exec` (when `vael-exec` is enabled), `fetch` (when `vael-fetch`
//! is enabled), `fmt` (when `vael-fmt` is enabled), `fs`, `fs/acl`, `http`
//! (when `vael-http` is enabled), `os`, `os/dirs`, `path`, `slices`, `ssh`,
//! `stdio`, `strings`, `template` (when `vael-template` is enabled), `test`,
//! and `uuid` built-in modules through `Vael.getBuiltInModule("vael:name")`
//! and their canonical `vael:*` module specifiers (including `vael:fmt/*` and
//! `vael:uuid/v4`, `vael:uuid/v7` subpaths; plus `node:*` compatibility modules
//! when `node-compat` is enabled). A bare name is not a built-in module
//! specifier and does not resolve. The global `Vael` reports `engine`
//! `"vael"`; `Vael.getBuiltInModulesList` returns one frozen array of the
//! enabled canonical `vael:*` specifiers.
//!
//! `cron` parses standard five-field UTC cron expressions and runs a callback
//! on the schedule. `cron(expression, callback, options?)` returns a frozen
//! controller whose `dispose()` and, when the engine provides it,
//! `[Symbol.dispose]` cancel the job; `next(expression, after?)` returns the
//! next occurrence as a `Date`, or `null` when the expression has none in the
//! 100-year search window or the next occurrence is outside the JavaScript
//! `Date` range. The first tick is strictly after registration. One callback
//! runs at a time: an occurrence that arrives while the previous callback is
//! still running is skipped and reported, as is a run that wakes so late that
//! the following occurrence is already due. The wait re-reads the host wall
//! clock at least once a minute and does not dispatch before the due time, so a
//! backward clock adjustment postpones a tick; a forward jump is noticed within
//! a minute and can make a tick late. Callback failures are reported and do not
//! stop the schedule. An undisposed job keeps the isolate alive; disposing
//! cancels the pending sleep but does not interrupt a callback that is already
//! running. Times are UTC only: there is no local-time, DST, or
//! time-zone option, and this is not Deno's `Deno.cron`, Bun's `Bun.cron`,
//! `node-cron`, or a compatibility layer for any of them. See
//! `vaeljs-core/src/cron.rs` for the grammar, the POSIX day-of-month/day-of-week
//! rule, and the scheduler's liveness contract.
//!
//! `assert` is a synchronous assertion surface inspired by Node's
//! `assert/strict` and Deno's `@std/assert`. The registry object is the
//! callable `assert` function itself; `equals` is strict structural equality,
//! `strictEquals` is `Object.is` identity, and `notEquals`, `notStrictEquals`,
//! `ok`, `fail`, `throws`, `doesNotThrow`, `rejects`, and `doesNotReject` are
//! available both as named exports and as properties of the callable. Failures
//! throw `AssertionError`, an `Error` subclass with `name`, `code`
//! `"VAEL_ASSERT"`, `operator`, and the `actual`/`expected` values when present.
//! Structural equality requires matching prototypes and compares own enumerable
//! string and symbol properties plus built-in state for Dates, RegExps, Maps,
//! Sets, ArrayBuffers, DataViews, typed arrays, boxed primitives, and Errors;
//! cycles are handled, Maps and Sets are order-insensitive, `NaN` equals `NaN`,
//! and `-0` differs from `0`. Functions and genuine native Promises, WeakMaps,
//! WeakSets, and WeakRefs compare by identity. There is no `assertEquals`,
//! `deepEqual`, or `strictEqual`, and this is not a Node or Deno compatibility
//! layer. `assert` calls one private host op to observe a genuine native
//! Promise's settlement; the op reads no file, environment, or network.
//! `throws`/`doesNotThrow` take synchronous callbacks; a genuine native Promise
//! return, checked by the engine's internal slot rather than its prototype, is
//! a `TypeError` that points at `rejects`/`doesNotReject`, which return Promises
//! and assimilate a thenable by reading `then` once. A `rejects` rejection reason
//! that is itself a thenable is subject to native Promise assimilation in the
//! returned Promise.
//!
//! `test` is a small registration-based runner inspired by Node's
//! `node:test`. `test(name, fn)` accepts a synchronous or async callback, and
//! `test(name)` registers a pending test that fails the run. The CLI runs the
//! queue after the entry module settles, so tests registered after a top-level
//! await are included, and it gives each file a fresh [`Runtime`]. `run()`
//! returns cumulative counts and throws `TestFailureError` (`code`
//! `"VAEL_TEST_FAILURES"`) whenever that cumulative report has a failure, unless
//! called with `{ throwOnFailure: false }`, which is what the host does. The
//! host also passes `{ settle: true }` for a bounded event-loop settle check; a
//! user call inside top-level await must leave `settle` false because it would
//! see its own pending module evaluation. A
//! rejected Promise, a rejected thenable, a timeout, a generator object, an
//! unhandled rejection, and event-loop work that remains after a bounded settle
//! window are failures. The default per-test timeout is 30 seconds and can be
//! set with `{ timeout }`. A native Promise, including a subclass with throwing
//! `then`, `constructor`, or `Symbol.species` getters, is observed through V8's
//! internal Promise state rather than those properties. A non-native thenable
//! is read once, called once, and its first settlement wins; nested promises and
//! thenables are assimilated recursively, with cycle and chain-length guards.
//! Identity is checked before a later `then` read, so a stateful getter is read
//! once and cannot turn its own cycle into a plain value.
//! The module is available as `test` and `vael:test`;
//! `node:` modules, including `node:test`, remain rejected while no explicit
//! Node-module opt-in exists. It is not Node's `node:test`: there are no
//! subtests, hooks, mocks, snapshots, tags, filters, retries, or parallel
//! tests, and `test()` returns `undefined`. Tests in one file share one realm
//! and its mutable state, so this is not isolation or a sandbox.
//!
//! `age` is synchronous binary age v1 encryption for X25519 recipients. It
//! exposes `generateIdentity`, `identityToRecipient`, `encrypt`, and `decrypt`.
//! It uses the MIT-licensed `neotales-age` crate, returns `Uint8Array` bytes,
//! takes identities and recipients as their standard Bech32 text, and reports
//! failures with stable `VAEL_AGE_*` codes. ASCII armor, passphrases, SSH keys,
//! plugins, and post-quantum recipients are not exposed. It is not a sandbox,
//! does not manage keys for the caller, and does not promise zeroization. See
//! `vaeljs-core/src/age.rs` for the backend decision, limits, and error contract.
//!
//! `crypto` adds AES-256-GCM authenticated encryption with a fresh per-message
//! nonce, an authenticated envelope, and documented size bounds; bounded
//! stateful AES-256-CBC and AES-256-GCM ciphers; SHA-2 hashing, HMAC, PBKDF2,
//! and bcrypt; and GF(256) Shamir secret sharing. It exposes
//! `generateEnvelopeKey`, `randomBytes`, `encrypt`, `decrypt`,
//! `createEncryptor`, `createDecryptor`, incremental `createHash` and
//! `createHmac` (with explicit `close()`/`dispose()` and a per-runtime
//! open-object cap), one-shot `hashAsync` and `hmacAsync`, synchronous
//! `pbkdf2`, `bcryptHash`, and `bcryptVerify`, the asynchronous `pbkdf2Async`,
//! `bcryptHashAsync`, and `bcryptVerifyAsync`, and `shamirSplit`,
//! `shamirCombine`, `shamirSplitAsync`, and `shamirCombineAsync`. The envelope
//! and cipher functions are synchronous and return `Uint8Array` values; cipher
//! `update` also accepts a UTF-8 string.
//! `createEncryptor`/`createDecryptor` accept `aes-256-cbc` or `aes-256-gcm`,
//! buffer bounded input across `update`, and produce output at `final`; GCM
//! decryptors require `setAuthTag` before `final`, and GCM plaintext is never
//! returned from `update`. CBC is explicitly unauthenticated and uses strict
//! PKCS#7 padding unless `setAutoPadding(false)` is used. This is
//! Node-`createCipheriv`-inspired, not Node-compatible, and the cipher API has
//! no Promise form. `createHash`/`createHmac` are synchronous incremental
//! objects over `sha256`, `sha384`, and `sha512`; `pbkdf2` accepts the same
//! three names. `hashAsync`/`hmacAsync`/`pbkdf2Async`/`bcryptHashAsync`/
//! `bcryptVerifyAsync` and `shamirSplitAsync`/`shamirCombineAsync` return a
//! `Promise` resolved by the runtime's bounded blocking pool, not a
//! `Promise.resolve` wrapper around blocking work.
//! Bcrypt emits `$2b$`, verifies `$2a$`, `$2b$`, and `$2y$`, rejects passwords
//! over 72 bytes, defaults to cost 10, and never verifies a hash whose encoded
//! cost is above 16. Random values come from the operating system CSPRNG. The
//! name `generateKey` is deliberately reserved for a future Node-compatible
//! surface and is not exported. It is not a sandbox, it does not manage keys for
//! the caller, and it does not promise zeroization. The envelope layout, error
//! codes, and limits are documented in `vaeljs-core/src/crypto.rs`; the stateful
//! CBC/GCM lifecycle, padding, tag/AAD handling, buffering, and resource caps
//! are documented in `vaeljs-core/src/crypto_cipher.rs`; the hash algorithms,
//! encodings, lifecycle, asynchronous executor condition, and bounds are
//! documented in `vaeljs-core/src/crypto_hash.rs`; PBKDF2 and bcrypt are
//! documented in `vaeljs-core/src/crypto_hash/password.rs`; Shamir's GF(256)
//! encoding, one-based indexes, threshold and authenticity limitations,
//! bounds, memory policy, and interoperability are documented in
//! `vaeljs-core/src/crypto_shamir.rs`. Shamir shares are bytewise compatible
//! with the Neotales PLAB and rust-libraries encodings, are not authenticated,
//! and cannot detect a wrong reconstruction. `SharedArrayBuffer`-backed inputs
//! are rejected because a copy is not one coherent snapshot. Returned share and
//! secret bytes use V8 backing stores that are cleared when V8 releases them;
//! JavaScript-made copies remain outside that guarantee.
//!
//! `stdio` is a synchronous byte-stream foundation over bounded memory:
//! `Readable` reads from an owned snapshot of a `Uint8Array`, `Writable`
//! appends to an owned bounded buffer, and the shared `stdout` and `stderr`
//! writers write to the current process's standard output and standard error.
//! It exposes `Readable`, `Writable`, `stdin`, `stdout`, `stderr`, and `MAX_BYTES`.
//! Standard input is unavailable unless explicitly supplied with
//! [`RuntimeOptions::with_stdin`]. There is no file or arbitrary descriptor access. It is not
//! Node's `stream` or `process` module and not the WHATWG Streams API, and it
//! promises no such compatibility. There is no asynchronous or callback form:
//! `writeSync` on a host stream blocks the isolate until the operating system
//! accepts the bytes or reports an error. See `vaeljs-core/src/stdio.rs` for the
//! ownership, partial-read, end-of-file, close, error, and size contracts.
//!
//! `os` exposes frozen target strings `platform` (`"darwin"` on macOS,
//! `"linux"`, `"windows"`, etc.) and `arch` (`"amd64"`, `"arm64"`, `"386"`,
//! etc.) alongside `release()` probing host OS release metadata (`id`, `name`,
//! `prettyName`, `version`, `versionId`, `codename`, `build`, `edition`,
//! `variant`) via `vaeljs-std (os)`. The companion `os/dirs` module exposes
//! standard user directories, `xdgDirs()`, and `specialFolder()`. `vaeljs`
//! installs no `os` global. User, keyring, and scheduler surfaces are not
//! implemented.
//!
//! `uuid` generates RFC 9562 version 4 and version 7 UUIDs as canonical
//! lowercase text. `v4` is 122 random bits with no timestamp or order. `v7`
//! embeds the current Unix time in milliseconds in its first 48 bits, followed
//! by a random payload; values from different milliseconds sort by that
//! timestamp when the clock moves forward, but values within one millisecond
//! are randomly ordered and a backward clock step can break the order. The
//! module promises no monotonicity. Both functions are synchronous, take no
//! arguments, and draw entirely from the operating system CSPRNG through
//! fallible `getrandom`, with no insecure fallback. A time before the Unix epoch
//! or beyond the 48-bit field fails with `VAEL_UUID_CLOCK`; an entropy failure
//! fails with `VAEL_UUID_RANDOM`. The layout and formatting use the `uuid` crate's
//! `Builder`; its panic-on-entropy-failure convenience constructors are not
//! used. Parsing, validation, timestamp extraction, and versions other than 4
//! and 7 are not implemented. The `uuid/v4` and `uuid/v7` subpath modules
//! export the same functions as both the named and default export. See
//! `vaeljs-core/src/uuid.rs` for the bit layout, ordering limits, and error
//! contract.
//!
//! `strings` is a native Rust binding shared with VaelJS Lite through
//! `vaeljs-builtins`: folded matching (`equalFold`, `startsWithFold`,
//! `endsWithFold`, `indexOfFold`, `lastIndexOfFold`) and trimming of a
//! caller-supplied code point set (`trim`, `trimStart`, `trimEnd`). It operates
//! on UTF-16 code units and preserves lone surrogates. Folding is Unicode 16.0
//! simple case folding from a fixed table, so it ships a table instead of
//! following the V8 build, is locale-independent, and classifies the same input
//! the same way in both engines. It is not `toLowerCase()` comparison: `"K"`
//! equals U+212A KELVIN SIGN, `"s"` equals U+017F LONG S, `"I"` does not equal
//! U+0131 DOTLESS I, and `"ss"` does not equal `"ß"`. Indices are UTF-16 code
//! unit offsets like `String.prototype.indexOf`, and overlapping occurrences
//! are found. The KMP scan examines the text plus the search string linearly
//! over simple-fold equivalence and uses O(search) extra memory plus one fixed
//! 1024-code-unit window, so a repeated prefix cannot make the scan quadratic
//! and a small `fromIndex` does not copy the whole text. This is algorithmic
//! scan work: the binding bounds copied units and retained window memory, not
//! V8's internal time for traversing a rope inside `write_v2`.
//! `lastIndexOfFold` stops as soon as no match
//! can begin at or before its limit, so a small limit does not scan a long tail.
//! A lone surrogate is compared as itself and never matches half of a pair.
//! With no `chars`, trimming is exactly `String.prototype.trim`, so it uses
//! JavaScript's whitespace set rather than `vael:chars`' Go-derived `isSpace`.
//! The module does not coerce arguments and calls no host op; it adds no
//! capability beyond the strings it is given.
//!
//! `ssh` is an async-first and synchronous command-execution and SFTP slice
//! over the MIT-licensed `neotales-ssh` crate (wrapped by `vaeljs_std::ssh`):
//! `connect` / `connectSync` dial one host, complete the SSH handshake and
//! exactly one of password, in-memory-private-key, or explicit agent
//! authentication, `exec` / `execSync` run one command and capture bounded
//! stdout and its exit status until the channel closes, and `sftp` exposes
//! bounded remote filesystem operations (`stat`, `readDir`, `mkdir`, `remove`,
//! `rmdir`, `upload`, `download`, and their `*Sync` variants). Trust is
//! mandatory and fail-closed: exactly one of an explicit Ed25519 host-key
//! `Uint8Array` or an explicit `known_hosts` text is required, and there is no
//! unknown-host mode. In password and private-key modes the module reads no
//! file, environment variable, or agent. Explicit agent opt-in (`agent: true`
//! or `agentSocket`) contacts `agentSocket`, `SSH_AUTH_SOCK` (Unix), or the
//! Windows OpenSSH agent named pipe (`\\.\pipe\openssh-ssh-agent`) only after
//! the host key is trusted, tries at most 16 identities, and never forwards the
//! agent. Sessions are closed before `exec` / `execSync` returns, and a fatal
//! transport or timeout error closes the connection. It is not a shell, PTY,
//! SCP, port forwarder, or agent-forwarding client, and it is not a permission
//! system. Both async ops (offloaded onto a bounded SSH blocking pool) and
//! `*Sync` ops enforce documented deadlines. See `vaeljs-core/src/ssh.rs` for
//! the trust, credential, deadline, bound, and error contracts.
//!
//! `path` is lexical POSIX and Windows path manipulation adapted from NeoLiteJS
//! `vael:path` and `@neotales/path`. It exposes frozen `posix` and `win32`
//! namespaces plus host-selected `join`, `normalize`, `basename`, `dirname`,
//! `extname`, `isAbsolute`, `parse`, `format`, `common`, `resolve`, `relative`,
//! `toNamespacedPath`, `SEPARATOR`, `DELIMITER`, and `SEPARATOR_PATTERN`. The
//! only host read is the process working directory, and only when `resolve`,
//! `relative`, or Windows `toNamespacedPath` lacks a complete explicit base. It
//! does not read the filesystem, environment, network, or process table, and it
//! is not a containment check. Glob and file URL helpers are deliberately
//! absent. See `vaeljs-core/src/path.rs`, the path tests, and
//! `vaeljs-core/THIRD_PARTY_NOTICES.md` for the cwd, error, security, and
//! provenance contracts.
//!
//! An ES module namespace object is not the registry object. For `age`,
//! `assert`, `chars`, `cron`, `crypto`, `fs`, `http` (under `vael-http`),
//! `os`, `path`, `slices`, `ssh`, `stdio`, and `strings`, both paths expose the
//! same classes, functions, and shared stream objects;
//! the
//! namespace is a separate container over them. `chars`, `http`, `strings`, and
//! `slices` are present only when the `vael-chars`, `vael-http`, `vael-strings`, and
//! `vael-slices` features are enabled; a default V8 build enables all four, and
//! `vael-slices` implies `vael-chars`. For
//! `assert`, the registry
//! object is the callable function, and the module also has a default export
//! whose value is that function. For `console`, the registry object is the
//! console object the runtime installed, and the default export's value is that
//! object.
//! The named exports are that
//! object's method values when the module is
//! evaluated, so a method replaced before then is what they capture; later
//! replacements are not followed. Neither path follows a replacement of the
//! whole `globalThis.console` property. It does not provide other `vael:` or
//! `node:` import specifiers; `node:` modules, including `node:test`, remain
//! rejected while no explicit Node-module opt-in exists. With the default `npm`
//! feature enabled (opt-outable at compile time and via [`NpmOptions`]), local
//! modules also support `npm:` specifiers, nearest `package.json`
//! `dependencies`/`devDependencies`/`#imports`, and `vael.lock` v1 via `CasStore`
//! without `node_modules` or install scripts. CommonJS (`.cjs` and
//! `.cts` files), remote imports unless [`Runtime::with_remote`] enabled them,
//! and a permission system are not implemented. `with { type: "json" | "text" | "bytes" }`
//! is implemented. See the
//! repository README for the full list of limits.
//!
//! A [`Runtime`] owns two Tokio runtimes: a multi-thread driver with one worker
//! thread for V8's delayed foreground tasks and `crypto`'s bounded blocking
//! pool, and a current-thread runtime that drives the isolate for `run_file`
//! and hosts deno_core's async-op driver. The isolate is created inside the
//! multi-thread driver's context and both runtimes live until the isolate is
//! gone, so `run_file` and `run_file_async` do not depend on an ambient Tokio
//! runtime. `run_file_async` can be polled on any executor. It does not offload
//! work: entry and imported files are read and type-stripped synchronously on
//! the polling thread, and module compilation and evaluation run there too.
//! Asynchronous `crypto` calls made through `run_file_async` need a Tokio
//! current-thread runtime to host deno_core's async-op driver; without one they
//! fail with `VAEL_CRYPTO_NO_EXECUTOR`. Cancelling the future after preflight
//! leaves the runtime consumed.
//!
//! Entry and imported `.ts`, `.mts`, and `.vts` files run by erasing TypeScript
//! syntax. Only the erasable subset is supported: constructs that need a
//! transform, such as `enum`, `namespace`, and parameter properties, are rejected
//! with a reason. There is no type checking, so a type error is not reported
//! and the program runs with its runtime values. `.tsx`, `.jsx`, `.cts`, and
//! declaration files are rejected by extension. Erased text is replaced by
//! spaces, so V8 stack traces point at the original TypeScript line and column.
//!
//! Module loading uses the process's filesystem authority and, when remote
//! loading is enabled, its network authority. vaeljs is not a sandbox and offers
//! no host allowlist or private-address protection.
//!
//! # Example
//!
//! ```no_run
//! use vaeljs_core::Runtime;
//!
//! # fn main() -> Result<(), vaeljs_core::Error> {
//! let mut runtime = Runtime::new()?;
//! runtime.run_file("hello.js")?;
//! # Ok(())
//! # }
//! ```
//!
//! To opt in to `vael.jsonc` `imports` and `workspaces`, depend on
//! `vaeljs-manifest` and construct an [`ImportResolver`] via
//! `discover_manifest`, `ImportResolver::from_manifest`, or `Workspace::load` +
//! `ImportResolver::from_workspace`:
//!
//! ```no_run
//! use vaeljs_core::{ImportResolver, Runtime};
//! use vaeljs_manifest::{Workspace, discover_manifest};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut runtime = match discover_manifest(".", None)? {
//!     Some(found) if !found.manifest.workspaces.is_empty() => {
//!         let ws = Workspace::load(&found.path)?;
//!         let active = ws.member_for_path("main.ts")?.map(|m| m.name());
//!         Runtime::with_import_resolver(ImportResolver::from_workspace(&ws, active)?)?
//!     }
//!     Some(found) => Runtime::with_import_resolver(ImportResolver::from_manifest(&found))?,
//!     None => Runtime::new()?,
//! };
//! runtime.run_file("main.ts")?;
//! # Ok(())
//! # }
//! ```

mod age;
#[cfg(any(
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-trace",
    feature = "vael-metrics"
))]
mod ansi_fmt;
#[cfg(feature = "vael-archive")]
mod archive;
mod assert;
mod builtins;
#[cfg(feature = "vael-chars")]
mod chars;
#[cfg(feature = "vael-config")]
mod config;
mod cron;
mod crypto;
mod crypto_blake;
mod crypto_cipher;
mod crypto_hash;
mod crypto_shamir;
#[cfg(feature = "vael-db")]
mod db;
#[cfg(feature = "vael-db")]
mod db_migrate;
#[cfg(feature = "vael-dotenv")]
mod dotenv;
#[cfg(feature = "vael-env")]
mod env;
mod error;
#[cfg(feature = "vael-exec")]
mod exec;
#[cfg(feature = "vael-exec")]
mod exec_budget;
#[cfg(feature = "vael-fetch")]
mod fetch;
#[cfg(feature = "vael-fetch")]
mod fetch_backing;
mod fs;
mod fs_acl;
mod host_bridge;
#[cfg(feature = "vael-html")]
mod html;
#[cfg(feature = "vael-http")]
mod http;
mod import_with;
#[cfg(feature = "vael-keepass")]
mod keepass;
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
mod otel;
#[cfg(feature = "vael-s3")]
mod s3;
mod utf8_view;
// The transport-backed loader for the private JSR resolver. `Runtime::new` does
// not install it, so a public `jsr:` import requires the remote-loading opt-in.
// The engine-neutral JSR core, remote transport, cache, and GitHub parser live
// in `vaeljs-remote`.
#[cfg(feature = "npm")]
mod github_pkg_loader;
mod jsr_loader;
mod loader;
#[cfg(any(feature = "vael-redis", feature = "vael-nats", feature = "vael-amqp"))]
mod messaging;
#[cfg(feature = "node-compat")]
mod node_child_spawn;
#[cfg(feature = "node-compat")]
mod node_compat;
#[cfg(feature = "node-compat")]
mod node_dgram;
#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
mod node_ffi;
#[cfg(all(feature = "node-http2", not(target_arch = "wasm32")))]
mod node_http2;
#[cfg(feature = "node-compat")]
mod node_net_tls_dns;
#[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
mod node_quic;
#[cfg(feature = "node-compat")]
mod node_vm;
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
mod npm_cjs;
#[cfg(feature = "npm")]
mod npm_loader;
mod nss_limit;
mod os;
mod path;
mod perm_state;
mod permissions_api;
#[cfg(any(
    feature = "node-compat",
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-freebsd",
    feature = "vael-os-facades",
    feature = "vael-win32",
    feature = "vael-win32-pe",
    feature = "vael-keepass",
    feature = "node-compat"
))]
mod plain_object;
#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
mod platform_os;
mod remote_redact;
#[cfg(feature = "vael-resilience")]
mod resilience_clock;
mod runtime;
#[cfg(feature = "vael-os-facades")]
mod secret_wipe;
mod ssh;
mod stdio;
#[cfg(feature = "vael-strings")]
mod strings;
#[cfg(feature = "vael-template")]
mod template;
mod typescript;
mod uuid;
mod web_platform;
#[cfg(feature = "vael-win32")]
mod win32;
#[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
mod win32_pe;
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
pub mod worker_threads;

pub use error::Error;
/// Shared engine-neutral embedder host plugin contract re-exported from `vaeljs-module-policy`.
pub mod host {
    pub use vaeljs_module_policy::host::*;
}
#[cfg(feature = "npm")]
pub use npm_loader::NpmOptions;
pub use runtime::LoadedModule;
#[cfg(all(feature = "repl", not(target_arch = "wasm32")))]
pub use runtime::ReplSession;
pub use runtime::Runtime;
pub use runtime::RuntimeOptions;
pub use runtime::TestReport;
pub use vaeljs_manifest::ImportResolver;
pub use vaeljs_module_policy::host::{
    HostAsyncFn, HostAsyncFuture, HostBigInt, HostCallContext, HostError, HostMarshalLimits,
    HostModule, HostModuleValidationError, HostSyncFn, HostValue, JsFunctionHandle,
};
/// Engine-neutral runtime permission policy re-exported from
/// `vaeljs-module-policy`. The same module (with nominal type identity) is
/// available from `vaeljs-lite-core` as well.
pub use vaeljs_module_policy::permissions;
pub use vaeljs_module_policy::permissions::{
    PermissionEngine, PermissionEngineBuilder, PermissionPolicy, PermissionRule,
};
#[cfg(feature = "node-compat")]
pub use vaeljs_node_core::sea::{SeaAssetError, SeaAssets};
pub use vaeljs_remote::RemoteOptions;

/// Test-only hooks. Compiled only with the off-by-default `test-support`
/// feature, which a normal build never enables.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub mod test_support {
    /// A scripted response for the test-only remote transport hook.
    ///
    /// Pass this type to [`crate::Runtime::with_remote_transport`] to drive
    /// remote loading without a network. It is not part of the stable API.
    pub use vaeljs_remote::TestRemoteResponse;

    /// Make the next required CLOSE reply fail as a transport error.
    ///
    /// This exercises the caller-facing path from `Connection::exec` through
    /// the host op and the JavaScript `closed` state without relying on a
    /// racy TCP reset. It has no effect unless the feature is enabled.
    pub fn fail_next_peer_close_reply() {
        vaeljs_std::ssh::test_support::fail_next_peer_close_reply();
    }

    /// Install a deterministic cwd sequence for `f` and return its call count.
    ///
    /// Used by the path tests to prove that `relative` takes one lazy cwd
    /// snapshot per call. Compiled only with `test-support`.
    pub use crate::path::with_cwd_sequence;

    /// Install a deterministic `vael:cron` clock on the current thread.
    ///
    /// The runtime and its host ops must stay on that thread, as
    /// [`crate::Runtime`] already requires. Compiled only with `test-support`;
    /// a normal build has no clock hook.
    pub use crate::cron::CronTestClock;

    /// Test-only gate that holds a real blocking hash worker after it starts.
    pub use crate::crypto_hash::CancellationGate;

    /// Install a cancellation gate for a runtime created inside `f`.
    pub use crate::crypto_hash::with_cancellation_gate;

    /// Make the next bcrypt salt draw fail with `VAEL_CRYPTO_RANDOM`.
    ///
    /// The injection is consumed exactly once and is compiled only with the
    /// off-by-default `test-support` feature. It exists so the synchronous and
    /// asynchronous error paths can be tested deterministically without a
    /// production hook.
    pub fn fail_next_bcrypt_random() {
        crate::crypto_hash::fail_next_bcrypt_random();
    }

    /// Make the next Shamir split's noise draw fail with `VAEL_CRYPTO_RANDOM`.
    ///
    /// The injection is consumed exactly once and is compiled only with the
    /// off-by-default `test-support` feature. It exists so the synchronous and
    /// asynchronous error paths can be tested deterministically without a
    /// production hook.
    pub fn fail_next_shamir_random() {
        crate::crypto_shamir::fail_next_shamir_random();
    }

    /// Return `(units, windows)` copied from V8 strings by the last
    /// `indexOfFold`/`lastIndexOfFold` calls.
    ///
    /// Used to prove that a small `fromIndex` reads a bounded prefix instead of
    /// copying the whole text. Compiled only with `test-support` and
    /// `vael-strings`.
    #[cfg(feature = "vael-strings")]
    pub fn strings_text_reads() -> (usize, usize) {
        crate::strings::test_reads()
    }

    /// Reset the streaming-search read counters on the current thread.
    #[cfg(feature = "vael-strings")]
    pub fn reset_strings_text_reads() {
        crate::strings::reset_test_reads();
    }

    /// Make the next UUID entropy draw fail with `VAEL_UUID_RANDOM`.
    ///
    /// The injection is consumed exactly once and is compiled only with the
    /// off-by-default `test-support` feature. It exists so the JavaScript error
    /// path can be tested deterministically without a production hook.
    pub fn fail_next_uuid_random() {
        crate::uuid::fail_next_uuid_random();
    }

    /// Count Shamir V8 backing stores cleared by the zeroizing deleter.
    ///
    /// Used to prove that dropped share arrays and secrets are cleared when
    /// V8 releases them. Compiled only with `test-support`.
    pub fn zeroized_shamir_buffers() -> usize {
        crate::crypto_shamir::zeroized_v8_buffers()
    }

    /// Count sensitive Shamir worker buffers cleared at the wipe boundary.
    ///
    /// The counter increments only after the full-capacity zeroization, so it
    /// proves an abandoned worker result reached the actual clearing code when
    /// the runtime was torn down.
    pub fn zeroized_shamir_worker_results() -> usize {
        crate::crypto_shamir::zeroized_worker_results()
    }
}

#[cfg(all(doctest, feature = "node-compat"))]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
