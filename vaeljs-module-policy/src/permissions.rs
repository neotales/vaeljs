//! Engine-neutral runtime permission policy, selectors, CLI grammar, and
//! runtime revocation state.
//!
//! The module is pure Rust: no external dependencies, no I/O, no OS path
//! resolution, no JavaScript engine types, and no async runtime. It compiles
//! with `--no-default-features` and on `wasm32-unknown-unknown`, and preserves
//! `#![forbid(unsafe_code)]`.
//!
//! See the `permissions::types`, `permissions::matcher`, `permissions::rule`,
//! and `permissions::policy` submodules for the detailed contracts.

mod config;
mod matcher;
mod policy;
mod rule;
mod types;

pub use config::{
    EnvPermissionConfig, LauncherPermissionInputs, ManifestPermissionLayer, ManifestPermissionMode,
    ResolvedLauncherPermissions, compose_cli_permissions, parse_env_permissions,
};
pub use matcher::{
    CanonicalNpmPath, CanonicalPath, CanonicalVfsPath, EnvSelector, FfiSelector, FsSelector,
    HostPattern, NativeSelector, NetSelector, PathFlavor, Platform, RunSelector, Selector,
    SysSelector,
};
pub use policy::{
    PermissionEngine, PermissionEngineBuilder, PermissionLayer, PermissionPolicy, PermissionSet,
};
pub use rule::{PermissionRule, parse_cli_permission_flag, parse_cli_permission_flags};
pub use types::{
    DecisionBy, Domain, Effect, EntryKind, EnvPurpose, EnvStore, EnvVerb, EnvVerbSet, FfiVerb,
    FfiVerbSet, FileRole, FsVerb, FsVerbSet, Image, MAX_GLOB_SCALARS, MAX_REVOCATIONS,
    MAX_RULE_TEXT_BYTES, MAX_RULES_PER_LAYER, MAX_SELECTOR_BYTES, Mode, Namespace, NativeVerb,
    NativeVerbSet, NetVerb, NetVerbSet, PermissionAudit, PermissionDecision, PermissionDenied,
    PermissionDescriptor, PermissionDetail, PermissionDomain, PermissionError, PermissionEvent,
    PermissionHook, PermissionObserver, PermissionRequest, PermissionState, Phase, PolicyError,
    RunVerb, RunVerbSet, SysResource, SysVerb, SysVerbSet, Transport, VAEL_PERMISSION_DENIED_CODE,
    VAEL_PERMISSION_INVALID_CODE, VAEL_PERMISSION_LIMIT_CODE, VAEL_PERMISSIONS_LOCKED_CODE,
    VAEL_PERMISSIONS_SEALED_CODE, Verb, VerbSet,
};
