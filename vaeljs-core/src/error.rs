//! Errors returned by the embedding API.
//!
//! Match on the variants to decide how to react. The message text is for people
//! and may change, so it is not part of the contract.

use std::io;
use std::path::PathBuf;

/// A failure while preparing or running a JavaScript program.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The entry file could not be made absolute or read as UTF-8 text.
    ///
    /// The common causes are a missing file, a directory in place of a file, and
    /// a file that is not valid UTF-8 (reported as
    /// [`std::io::ErrorKind::InvalidData`]).
    #[error("cannot read `{}`: {source}", path.display())]
    Entry {
        /// The path the caller passed to [`crate::Runtime::run_file`].
        path: PathBuf,
        /// The operating-system error.
        #[source]
        source: io::Error,
    },

    /// The entry file is not a format this runtime executes.
    ///
    /// vaeljs runs ECMAScript modules and erasable TypeScript. JSX and TSX,
    /// CommonJS (`.cjs` and `.cts`), declaration files, JSON, WebAssembly, and
    /// native-addon entry files are rejected with a reason rather than parsed as
    /// JavaScript.
    #[error("cannot run `{}`: {reason}", path.display())]
    UnsupportedEntry {
        /// The path the caller passed to [`crate::Runtime::run_file`].
        path: PathBuf,
        /// Why the entry file is not executed.
        reason: String,
    },

    /// The entry file is TypeScript that cannot be reduced to ECMAScript.
    ///
    /// The erasable subset is supported. Invalid TypeScript, and valid TypeScript
    /// that needs a transform (for example an `enum`, a `namespace`, or a
    /// parameter property), is rejected with the stripper's reason. This is not a
    /// type error: type stripping does not type check.
    ///
    /// The failure happens before V8 loads the module, so the runtime remains
    /// unused and can run another entry module. A `.ts` file imported by a
    /// running module fails as [`Error::Core`] instead, and that load consumes the
    /// runtime.
    #[error("cannot compile `{}`: {reason}", path.display())]
    TypeScript {
        /// The path the caller passed to [`crate::Runtime::run_file`].
        path: PathBuf,
        /// Why the file could not be reduced to ECMAScript.
        reason: String,
    },

    /// A remote entry module was requested from a runtime without remote
    /// loading enabled.
    ///
    /// Remote loading is opt-in: create the runtime with
    /// [`crate::Runtime::with_remote`] and an explicit
    /// [`crate::RemoteOptions`]. A remote import from an already-running module
    /// fails as [`Error::Core`] with a message instead.
    #[error(
        "remote module loading is disabled; create the Runtime with Runtime::with_remote to enable it"
    )]
    RemoteDisabled,

    /// The remote entry module could not be fetched or is not a format this
    /// runtime executes.
    ///
    /// This covers an invalid or non-HTTPS URL, a URL with credentials, a
    /// network or TLS failure, an HTTP error status, a redirect that violates
    /// the policy, a body above the configured limit, and an unsupported module
    /// extension. The failure happens before V8 loads the module, so the
    /// runtime remains unused. A remote module imported by a running module
    /// fails as [`Error::Core`] instead.
    #[error("cannot load `{url}`: {reason}")]
    RemoteEntry {
        /// The requested URL without credentials, a query, or a fragment.
        ///
        /// A query can contain a signed token, so it is not included in an
        /// error message.
        url: String,
        /// Why the remote entry module is not executed.
        reason: String,
    },

    /// The remote entry module is TypeScript that cannot be reduced to
    /// ECMAScript.
    ///
    /// This has the same meaning as [`Error::TypeScript`] for a URL entry. The
    /// runtime remains unused, because the failure happens before V8 loads the
    /// module.
    #[error("cannot compile `{url}`: {reason}")]
    RemoteTypeScript {
        /// The requested URL without credentials, a query, or a fragment.
        url: String,
        /// Why the module could not be reduced to ECMAScript.
        reason: String,
    },

    /// The native built-in surface could not be installed.
    ///
    /// This is an internal construction failure (for example a V8 allocation
    /// failure while creating the native `vael:chars` functions), not a problem
    /// in the program being run. The runtime cannot be used.
    #[error("cannot install the native built-in surface: {0}")]
    NativeBuiltins(String),

    /// V8 rejected the module while loading, linking, or evaluating it.
    ///
    /// This covers module resolution, import loading, syntax errors, uncaught
    /// exceptions, and rejected top-level promises. The display text carries
    /// V8's stack when one is available.
    #[error(transparent)]
    Core(#[from] deno_core::error::CoreError),

    /// The internal Tokio driver runtime could not be created.
    ///
    /// [`crate::Runtime::new`] starts one worker thread to service V8's delayed
    /// foreground tasks. This error means the operating system refused to start
    /// it, so no isolate was created.
    #[error("cannot start the async executor: {0}")]
    Executor(#[source] io::Error),

    /// A blocking [`crate::Runtime`] method (`run_file`, `run_url`,
    /// `run_source`, `run_tests`, `load_file`, `load_source`, `call_function`,
    /// or `call_export`) was called from inside an active Tokio runtime.
    ///
    /// Blocking on a second runtime from an asynchronous context would panic, so
    /// the call fails instead. Use the corresponding `*_async` counterpart
    /// (`run_file_async`, `run_url_async`, `run_source_async`, `run_tests_async`,
    /// `load_file_async`, `load_source_async`, `call_function_async`, or
    /// `call_export_async`) there.
    #[error(
        "cannot call blocking Runtime method inside a Tokio runtime; use its `*_async` counterpart instead"
    )]
    BlockingInAsyncContext,

    /// The runtime was already consumed by a single-shot run or `process.exit()`,
    /// or a single-shot run was attempted after starting a multi-turn session.
    ///
    /// Single-shot execution ([`crate::Runtime::run_file`],
    /// [`crate::Runtime::run_url`], [`crate::Runtime::run_source`]) runs at
    /// most one entry module; a failed or cancelled load consumes it too because
    /// V8's module map can hold partial state. Multi-turn sessions
    /// ([`crate::Runtime::load_file`], [`crate::Runtime::load_source`],
    /// [`crate::Runtime::call_function`], [`crate::Runtime::call_export`], and
    /// their `*_async` counterparts) remain reusable until `process.exit()` runs,
    /// but cannot transition back to single-shot `run_*`. Create a new runtime
    /// instead.
    #[error("this Runtime has already been consumed or exited; create a new Runtime")]
    RuntimeConsumed,

    /// The `test` runner returned an unusable report or failed unexpectedly.
    ///
    /// This is a runner fault, not a test failure. Test failures are reported in
    /// [`crate::TestReport`] and make the command exit non-zero; this variant
    /// means the counts could not be trusted, so they are not returned.
    #[error("test runner failed: {0}")]
    TestRunner(String),

    /// A registered embedder [`crate::HostModule`] failed validation.
    #[error(transparent)]
    HostModule(#[from] vaeljs_module_policy::host::HostModuleValidationError),

    /// Execution aborted because the isolate exceeded the configured V8 heap limit.
    #[error("V8 heap memory limit exceeded")]
    MemoryLimitExceeded,

    /// A [`crate::JsFunctionHandle`] was invalid, already released, or belonged
    /// to a different [`crate::Runtime`].
    #[error("invalid or released JS function handle: {0}")]
    InvalidFunctionHandle(u64),

    /// An exported function requested via [`crate::Runtime::call_export`] was not
    /// present on the loaded module namespace.
    #[error("export `{export}` not found on module `{module}`")]
    ExportNotFound {
        /// Canonical specifier of the loaded module.
        module: String,
        /// Requested export name.
        export: String,
    },

    /// Marshaling a value across the JS <-> Rust [`crate::HostValue`] boundary failed.
    #[error("host value marshaling failed: {0}")]
    HostMarshal(String),
}
