//! V8 host op for `vael:config` / `vael:config/keepass`.
//!
//! The shared JS facade (in `vaeljs-std`) resolves custom JS providers,
//! then passes one JSON descriptor string to `op_vael_config_load`. All
//! loading, merging, provenance, and secret marking lives in
//! [`vaeljs_std::config`]; this op returns its JSON envelope verbatim.

#![forbid(unsafe_code)]

use deno_core::op2;

/// Loads configuration sources described by `input` (JSON) and returns the
/// JSON envelope (`{ok:true,...}` or a sanitized `ConfigError` object).
#[op2]
#[string]
fn op_vael_config_load(#[string] input: String) -> String {
    vaeljs_std::config::load_envelope(&input)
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

deno_core::extension!(
    vaeljs_config,
    ops = [op_vael_config_load, op_vael_config_providers],
    docs = "Layered configuration loading behind `vael:config` and `vael:config/keepass`."
);
