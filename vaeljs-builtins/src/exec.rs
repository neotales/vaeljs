//! Engine-neutral descriptors for `vael:exec/script` and the 13
//! `vael:exec/<runner>` subpaths.
//!
//! The implementations live in each engine's `exec` factory (sharing the
//! `vael:exec` `Output`/`CommandError` classes) over `vaeljs-std` Rust ops.
//! These descriptors only carry the canonical specifiers and exact export
//! inventories. Native only: absent on `wasm32`.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:exec/script` specifier.
#[cfg(not(target_arch = "wasm32"))]
pub const SCRIPT_SPECIFIER: &str = "vael:exec/script";

/// The named exports of `vael:exec/script`, in property order.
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

/// The named exports of every `vael:exec/<runner>` module, in property order.
#[cfg(not(target_arch = "wasm32"))]
pub const RUNNER_EXPORTS: &[&str] = &[
    "cmd", "exec", "execSync", "file", "inline", "run", "runSync", "script", "spawn",
];

/// Descriptor for `vael:exec/script`.
#[cfg(not(target_arch = "wasm32"))]
pub const SCRIPT_MODULE: BuiltinModule = BuiltinModule {
    specifier: SCRIPT_SPECIFIER,
    exports: SCRIPT_EXPORTS,
    backend: Backend::Ecmascript,
};

/// The 13 runner subpath names, in canonical order.
#[cfg(not(target_arch = "wasm32"))]
pub const RUNNER_NAMES: &[&str] = &[
    "sh",
    "bash",
    "pwsh",
    "powershell",
    "cmd",
    "python",
    "uv",
    "node",
    "deno",
    "bun",
    "go",
    "dotnet",
    "ruby",
];

/// Descriptor for `vael:exec/sh`.
#[cfg(not(target_arch = "wasm32"))]
pub const SH_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/sh",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/bash`.
#[cfg(not(target_arch = "wasm32"))]
pub const BASH_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/bash",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/pwsh`.
#[cfg(not(target_arch = "wasm32"))]
pub const PWSH_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/pwsh",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/powershell`.
#[cfg(not(target_arch = "wasm32"))]
pub const POWERSHELL_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/powershell",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/cmd`.
#[cfg(not(target_arch = "wasm32"))]
pub const CMD_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/cmd",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/python`.
#[cfg(not(target_arch = "wasm32"))]
pub const PYTHON_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/python",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/uv`.
#[cfg(not(target_arch = "wasm32"))]
pub const UV_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/uv",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/node`.
#[cfg(not(target_arch = "wasm32"))]
pub const NODE_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/node",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/deno`.
#[cfg(not(target_arch = "wasm32"))]
pub const DENO_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/deno",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/bun`.
#[cfg(not(target_arch = "wasm32"))]
pub const BUN_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/bun",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/go`.
#[cfg(not(target_arch = "wasm32"))]
pub const GO_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/go",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/dotnet`.
#[cfg(not(target_arch = "wasm32"))]
pub const DOTNET_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/dotnet",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};
/// Descriptor for `vael:exec/ruby`.
#[cfg(not(target_arch = "wasm32"))]
pub const RUBY_MODULE: BuiltinModule = BuiltinModule {
    specifier: "vael:exec/ruby",
    exports: RUNNER_EXPORTS,
    backend: Backend::Ecmascript,
};

/// All 13 runner descriptors, in canonical order.
#[cfg(not(target_arch = "wasm32"))]
pub const RUNNER_MODULES: &[BuiltinModule] = &[
    SH_MODULE,
    BASH_MODULE,
    PWSH_MODULE,
    POWERSHELL_MODULE,
    CMD_MODULE,
    PYTHON_MODULE,
    UV_MODULE,
    NODE_MODULE,
    DENO_MODULE,
    BUN_MODULE,
    GO_MODULE,
    DOTNET_MODULE,
    RUBY_MODULE,
];
