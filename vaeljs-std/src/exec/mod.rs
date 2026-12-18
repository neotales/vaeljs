//! Engine-neutral process execution, `PATH` lookup, and advisory file locking core for `vael:exec`.
//!
//! This crate powers both the V8 runtime (`vaeljs-core`) and the QuickJS runtime
//! (`vaeljs-lite-core`) with zero Tokio, zero Hyper, and zero JavaScript engine
//! dependencies.
//!
//! # Security and resource contract
//!
//! * **Argv-only execution**: [`CommandSpec`] never invokes a shell (`sh -c` or
//!   `cmd.exe /c`). Program names, arguments, working directories, and environment
//!   keys/values are validated against NUL bytes and invalid structure before spawn.
//! * **Safe Windows `PATH` resolution**: Bare program names on Windows are resolved
//!   against `PATH` + `PATHEXT` while skipping empty or relative `PATH` entries
//!   and never implicitly searching the current working directory.
//! * **Bounded concurrent stdio**: [`exec_sync`] drains `stdout` and `stderr` on
//!   concurrent bounded threads up to [`CommandSpec::get_max_output_bytes`] (default
//!   16 MiB, hard cap 64 MiB), failing with [`ExecErrorCode::OutputTooLarge`] on
//!   overflow and enforcing `timeout` via `kill_signal` -> `SIGKILL` escalation.
//! * **Safe advisory file locking**: [`FileLock::acquire`] rejects symbolic-link
//!   targets (`O_NOFOLLOW` on Unix) and uses safe `std::fs::File` advisory locks.
//! * **Process-tree containment**: Unix children call `setpgid(0, 0)` and kills
//!   signal the process group (`kill(-pgid)` with `pgid > 1`). Windows children
//!   are assigned to a Job Object killed on timeout, dispose, and job-handle close.
//! * **Real pipes**: captured stdio uses anonymous pipes (`pipe2` / `CreatePipe`),
//!   not socketpairs, so children observe `S_ISFIFO` on stdout/stderr.
//! * **Minimal audited `unsafe`**: Crate root uses `#![deny(unsafe_code)]`. `unsafe`
//!   is confined to process-group signaling, `pipe2`/`poll`, and the Windows Job
//!   Object FFI. Group signals reject `pgid <= 1` so `kill(-1)` is unreachable.
//!
//! # Example
//!
//! ```
//! use vaeljs_std::exec::{CommandSpec, ExecErrorCode, FileLock, LockOptions};
//!
//! let err = CommandSpec::new("").unwrap_err();
//! assert_eq!(err.code(), ExecErrorCode::InvalidArgument);
//!
//! let dir = tempfile::tempdir().unwrap();
//! let lock = FileLock::acquire(&dir.path().join("app.lock"), &LockOptions::default()).unwrap();
//! lock.unlock().unwrap();
//! ```

mod contain;
mod error;
mod lock;
mod process;
#[cfg(not(target_arch = "wasm32"))]
pub mod runners;
#[cfg(not(target_arch = "wasm32"))]
pub mod script;
mod split;
mod types;
mod which;

#[cfg(feature = "env")]
pub(crate) use contain::lock_process_spawn;
pub use contain::{
    OutputBudgetHold, PROCESS_OUTPUT_BUDGET, cancel_thread_io, charge_captured_chunk,
    current_exec_thread_id, discard_uncharged_capture, interruptible_io, output_budget_in_use,
    read_cancellable, release_output_budget, write_cancellable,
};
pub use error::{ExecError, ExecErrorCode};
pub use lock::{FileLock, LockMode, LockOptions};
pub use process::{SpawnedChild, TerminationGuard, exec_sync, run_sync, spawn};
#[cfg(not(target_arch = "wasm32"))]
pub use runners::{
    MAX_RUNNER_ARGS, MAX_RUNNER_SOURCE_BYTES, MAX_RUNNER_TOTAL_ARGV_BYTES, PreparedRunnerCommand,
    RunnerInputKind, ScriptRunner, apply_prepared, exec_prepared_sync, prepare_runner_command,
    prepare_runner_command_with_spec, preview_runner_command, run_prepared_sync, spawn_prepared,
};
#[cfg(not(target_arch = "wasm32"))]
pub use script::{
    MAX_SCRIPT_FILE_BYTES, MAX_SCRIPT_SOURCE_BYTES, MAX_SCRIPT_TIMEOUT, ScriptExecution,
    ScriptOptions, exec_script, exec_script_file, parse_script, read_script_file,
};
pub use split::{MAX_COMMAND_LINE_ARGS, MAX_COMMAND_LINE_BYTES, split_command_line};
pub use types::{
    CommandOutput, CommandSpec, CommandStatus, DEFAULT_KILL_GRACE, DEFAULT_MAX_OUTPUT_BYTES,
    MAX_OUTPUT_BYTES, Signal, StdioMode,
};
pub use which::{
    env_var, expand_env_path, is_executable_file, which, which_all, which_all_with_path,
    which_with_path,
};

/// The canonical `vael:exec` import specifier and module registry key.
pub const SPECIFIER: &str = "vael:exec";

/// The named exports of the `vael:exec` JavaScript module, in property order.
pub const EXPORTS: &[&str] = &[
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
];

/// The canonical `vael:exec/script` import specifier and module registry key.
#[cfg(not(target_arch = "wasm32"))]
pub const SCRIPT_SPECIFIER: &str = "vael:exec/script";

/// The named exports of the `vael:exec/script` JavaScript module, in property order.
#[cfg(not(target_arch = "wasm32"))]
pub const SCRIPT_EXPORTS: &[&str] = &[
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
];

/// The named exports of every `vael:exec/<runner>` JavaScript module, in property order.
#[cfg(not(target_arch = "wasm32"))]
pub const RUNNER_EXPORTS: &[&str] = &[
    "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
];
