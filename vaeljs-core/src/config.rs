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
fn capture_runtime(state: &OpState) -> vaeljs_std::config::ConfigRuntime {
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
    let _ = state;
    vaeljs_std::config::ConfigRuntime::process()
}

/// Loads configuration sources described by `input` (JSON) and returns the
/// JSON envelope (`{ok:true,...}` or a sanitized `ConfigError` object).
/// Synchronous: native loading runs on the calling thread.
#[op2]
#[string]
fn op_vael_config_load(state: &mut OpState, #[string] input: String) -> String {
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
