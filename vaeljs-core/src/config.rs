//! V8 host ops for `vael:config` / `vael:config/keepass`.
//!
//! The shared JS facade (in `vaeljs-std`) resolves custom JS providers,
//! then passes one JSON descriptor string to `op_vael_config_load`. All
//! loading, merging, provenance, and secret marking lives in
//! [`vaeljs_std::config`]; these ops return its JSON envelope verbatim.
//!
//! Isolation: each op captures a [`vaeljs_std::config::ConfigRuntime`]
//! from `OpState`. When a worker environment store is installed, its
//! snapshot is the authoritative environment for env/dotenv sources —
//! the host process environment is never consulted. The async op
//! dispatches the native load onto Tokio's blocking pool so file I/O
//! and KeePass KDF work do not block the JS thread or timers.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};

/// Captures the runtime isolation port from `OpState`: a worker-purpose
/// environment store, when present, is authoritative for this load.
/// In checked mode the captured environment is filtered through
/// `env:read`, and missing permission state fails closed to an empty
/// environment (the host process environment is never consulted).
fn capture_runtime(state: &OpState) -> vaeljs_std::config::ConfigRuntime {
    let perm_fast = state
        .try_borrow::<crate::perm_state::PermissionRuntimeState>()
        .is_some_and(|perm| perm.is_unrestricted_fast_path());
    if perm_fast {
        #[cfg(any(
            feature = "vael-env",
            feature = "node-compat",
            feature = "vael-ansi",
            feature = "vael-fmt"
        ))]
        {
            if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
                return vaeljs_std::config::ConfigRuntime::with_env(store.entries_snapshot());
            }
        }
        return vaeljs_std::config::ConfigRuntime::process();
    }
    // Checked (or missing state): isolated, permission-filtered env. A
    // worker store, when installed, is authoritative (even when empty);
    // otherwise the process environment entries are the candidate set.
    #[allow(unused_mut)]
    let mut entries: Vec<(String, String)> = Vec::new();
    #[allow(unused_mut)]
    let mut has_store = false;
    #[cfg(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt"
    ))]
    {
        if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            entries = store.entries_snapshot();
            has_store = true;
        }
    }
    if !has_store {
        #[cfg(not(target_arch = "wasm32"))]
        {
            entries = vaeljs_std::env::process::to_object().into_iter().collect();
        }
    }
    let _ = has_store;
    let engine = state
        .try_borrow::<crate::perm_state::PermissionRuntimeState>()
        .map(|perm| std::sync::Arc::clone(&perm.engine));
    let filtered = match engine {
        Some(engine) => entries
            .into_iter()
            .filter(|(key, _)| {
                crate::perm_state::check_env(
                    &engine,
                    vaeljs_module_policy::permissions::EnvVerb::Read,
                    key,
                    "vael:config",
                    "load",
                )
                .is_ok()
            })
            .collect(),
        None => Vec::new(),
    };
    vaeljs_std::config::ConfigRuntime::with_env(filtered)
}

/// Whether the JSON load descriptor references any host-file source
/// (file kinds or any source carrying a `path`). Such backends are not
/// yet permission-mediated, so checked mode fails closed for them.
fn config_input_has_host_file_source(input: &str) -> bool {
    // Fail closed: an unparseable descriptor is treated as a host-file
    // source so checked mode denies it instead of loading blind.
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(input) else {
        return true;
    };
    let Some(sources) = parsed.get("sources").and_then(|v| v.as_array()) else {
        return false;
    };
    sources.iter().any(|source| {
        let Some(obj) = source.as_object() else {
            return false;
        };
        if obj.contains_key("path") {
            return true;
        }
        matches!(
            obj.get("kind").and_then(|v| v.as_str()),
            Some("json" | "jsonc" | "yaml" | "toml" | "dotenv" | "keepass" | "file")
        )
    })
}

const CONFIG_PERMISSION_DENIED_ENVELOPE: &str = "{\"ok\":false,\"code\":\"VAEL_PERMISSION_DENIED\",\"message\":\"Permission denied: vael:config host-file sources are not mediated in checked mode\"}";

fn config_checked_host_file_denied(state: &OpState, input: &str) -> bool {
    let fast = state
        .try_borrow::<crate::perm_state::PermissionRuntimeState>()
        .is_some_and(|perm| perm.is_unrestricted_fast_path());
    !fast && config_input_has_host_file_source(input)
}

/// Loads configuration sources described by `input` (JSON) and returns the
/// JSON envelope (`{ok:true,...}` or a sanitized `ConfigError` object).
/// Synchronous: native loading runs on the calling thread.
#[op2]
#[string]
fn op_vael_config_load(state: &mut OpState, #[string] input: String) -> String {
    if config_checked_host_file_denied(state, &input) {
        return CONFIG_PERMISSION_DENIED_ENVELOPE.to_owned();
    }
    let runtime = capture_runtime(state);
    vaeljs_std::config::load_envelope_with_runtime(&input, &runtime)
}

/// Asynchronous variant: native loading (file I/O, KeePass KDF) runs on
/// Tokio's blocking pool; the returned promise resolves to the envelope.
#[op2]
#[string]
async fn op_vael_config_load_async(state: Rc<RefCell<OpState>>, #[string] input: String) -> String {
    let runtime = {
        let borrowed = state.borrow();
        if config_checked_host_file_denied(&borrowed, &input) {
            return CONFIG_PERMISSION_DENIED_ENVELOPE.to_owned();
        }
        capture_runtime(&borrowed)
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        match tokio::task::spawn_blocking(move || {
            vaeljs_std::config::load_envelope_with_runtime(&input, &runtime)
        })
        .await
        {
            Ok(out) => out,
            Err(_) => "{\"ok\":false,\"code\":\"VAEL_CONFIG_PROVIDER_ERROR\",\"message\":\"config load worker failed\"}".to_owned(),
        }
    } else {
        vaeljs_std::config::load_envelope_with_runtime(&input, &runtime)
    }
}

/// Providers compiled into this build as a JSON array string, forwarded to
/// the JS facade so a compiled-out builtin fails with
/// `VAEL_CONFIG_PROVIDER_DISABLED`.
#[op2]
#[string]
fn op_vael_config_providers() -> String {
    let providers = vaeljs_std::config::enabled_providers();
    serde_json::to_string(&providers).unwrap_or_else(|_| "[]".to_owned())
}

/// Engine-native Proxy detection for the facade's plain-object guard
/// (avoids invoking proxy traps during validation).
#[op2(fast)]
fn op_vael_config_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_proxy()
}

deno_core::extension!(
    vaeljs_config,
    ops = [
        op_vael_config_load,
        op_vael_config_load_async,
        op_vael_config_providers,
        op_vael_config_is_proxy
    ],
    docs = "Layered configuration loading behind `vael:config` and `vael:config/keepass`."
);
