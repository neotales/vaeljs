//! Native `vael:config` / `vael:config/keepass` bindings for QuickJS.
//!
//! The shared JS facade (in `vaeljs-std`) resolves custom JS providers and
//! passes one JSON descriptor string to the native load host functions; all
//! loading lives in [`vaeljs_std::config`] (zero Tokio).
//!
//! Isolation: each host call captures a
//! [`vaeljs_std::config::ConfigRuntime`] from the QuickJS context — the
//! per-runtime environment store snapshot when this is a worker or a
//! virtual-fs runtime, and the virtual-fs contents when virtual-fs is
//! active. Isolated ports are authoritative: env/dotenv interpolation
//! never falls back to the host process, and file sources never bypass
//! the virtual filesystem into host paths.
//!
//! The async host dispatches native loading onto the `HostReactor`
//! worker pool (zero Tokio), including for captured virtual-fs
//! snapshots, so parsing never blocks the JS thread on native builds.

#[cfg(feature = "virtual-fs")]
use std::sync::Arc;

use rquickjs::{
    Array, Ctx, Function, Object, Promise, Result, String as JsString, Value, function::Rest,
    module::ModuleDef,
};

use crate::native::{define_own_prop, freeze_native, new_null_proto_object};

/// Canonical specifier for `vael:config`.
pub(super) const SPECIFIER: &str = vaeljs_std::config::SPECIFIER;
/// Canonical specifier for `vael:config/keepass`.
#[cfg(all(
    feature = "vael-config",
    feature = "config-keepass",
    not(target_arch = "wasm32")
))]
pub(super) const KEEPASS_SPECIFIER: &str = vaeljs_std::config::KEEPASS_SPECIFIER;
/// Canonical specifier for `vael:config/dotenv`.
#[cfg(feature = "vael-config")]
pub(super) const DOTENV_SPECIFIER: &str = vaeljs_std::config::DOTENV_SPECIFIER;
/// Canonical specifier for `vael:config/env`.
#[cfg(feature = "vael-config")]
pub(super) const ENV_SPECIFIER: &str = vaeljs_std::config::ENV_SPECIFIER;
/// Canonical specifier for `vael:config/json`.
#[cfg(feature = "vael-config")]
pub(super) const JSON_SPECIFIER: &str = vaeljs_std::config::JSON_SPECIFIER;
/// Canonical specifier for `vael:config/jsonc`.
#[cfg(feature = "vael-config")]
pub(super) const JSONC_SPECIFIER: &str = vaeljs_std::config::JSONC_SPECIFIER;
/// Canonical specifier for `vael:config/map`.
#[cfg(feature = "vael-config")]
pub(super) const MAP_SPECIFIER: &str = vaeljs_std::config::MAP_SPECIFIER;
/// Canonical specifier for `vael:config/toml`.
#[cfg(feature = "vael-config")]
pub(super) const TOML_SPECIFIER: &str = vaeljs_std::config::TOML_SPECIFIER;
/// Canonical specifier for `vael:config/yaml`.
#[cfg(feature = "vael-config")]
pub(super) const YAML_SPECIFIER: &str = vaeljs_std::config::YAML_SPECIFIER;

/// Captures the runtime isolation ports from the QuickJS context.
fn capture_runtime(ctx: &Ctx<'_>) -> vaeljs_std::config::ConfigRuntime {
    #[allow(unused_mut, reason = "ports are feature-gated")]
    let mut runtime = vaeljs_std::config::ConfigRuntime::process();
    let Some(state) = ctx.userdata::<crate::vael::VaelState>() else {
        // Missing permission state fails closed to an empty environment.
        return if crate::perm_state::snapshot(ctx).fast_path {
            runtime
        } else {
            vaeljs_std::config::ConfigRuntime::with_env(Vec::new())
        };
    };
    #[allow(unused_mut, reason = "virtual-fs detection is feature-gated")]
    let mut isolated_env = state.is_worker || state.in_virtual_fs;
    #[cfg(feature = "virtual-fs")]
    if state.virtual_fs.is_some() {
        isolated_env = true;
    }
    // Whenever isolation is active the env port is authoritative — even
    // in minimal builds with no env-store feature compiled in, where it
    // defaults to an empty map so host variables can never leak through.
    #[cfg(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    ))]
    if isolated_env {
        runtime.env = Some(state.env_store.borrow().entries_snapshot());
    }
    #[cfg(not(any(
        feature = "vael-env",
        feature = "node-compat",
        feature = "vael-ansi",
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    )))]
    if isolated_env {
        runtime.env = Some(Vec::new());
    }
    let _ = isolated_env;
    #[cfg(feature = "virtual-fs")]
    if let Some(vfs) = &state.virtual_fs {
        let snapshot = vfs.borrow().snapshot();
        runtime.files = Some(Arc::new(snapshot));
    }
    if !state.permission_fast_path {
        // Checked mode: filter the captured environment through
        // `env:read` (fail closed per key).
        let snap = crate::perm_state::PermSnapshot {
            engine: std::sync::Arc::clone(&state.permissions),
            cwd: state.permission_cwd.clone(),
            fast_path: false,
        };
        #[allow(unused_mut)]
        let mut entries = runtime.env.clone().unwrap_or_default();
        if runtime.env.is_none() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                entries = vaeljs_std::env::process::to_object().into_iter().collect();
            }
        }
        runtime.env = Some(
            entries
                .into_iter()
                .filter(|(key, _)| {
                    crate::perm_state::check_env_snapshot(
                        &snap,
                        vaeljs_module_policy::permissions::EnvVerb::Read,
                        key,
                        "vael:config",
                        "load",
                    )
                    .is_ok()
                })
                .collect(),
        );
    }
    runtime
}

/// Whether the JSON load descriptor references any host-file source.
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

fn config_checked_host_file_denied(ctx: &Ctx<'_>, input: &str) -> bool {
    !crate::perm_state::snapshot(ctx).fast_path && config_input_has_host_file_source(input)
}

fn host_load<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<String> {
    let Some(input) = args.0.first().and_then(|v| v.as_string()) else {
        return Ok("{\"ok\":false,\"code\":\"VAEL_CONFIG_INVALID_OPTION\",\"message\":\"config load input must be a string\"}".to_owned());
    };
    let text = input.to_string()?;
    if config_checked_host_file_denied(&ctx, &text) {
        return Ok(CONFIG_PERMISSION_DENIED_ENVELOPE.to_owned());
    }
    let runtime = capture_runtime(&ctx);
    Ok(vaeljs_std::config::load_envelope_with_runtime(
        &text, &runtime,
    ))
}

fn host_load_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let Some(input) = args.0.first().and_then(|v| v.as_string()) else {
        let (promise, resolve, _reject) = Promise::new(&ctx)?;
        let msg = JsString::from_str(
            ctx.clone(),
            "{\"ok\":false,\"code\":\"VAEL_CONFIG_INVALID_OPTION\",\"message\":\"config load input must be a string\"}",
        )?
        .into_value();
        resolve.call::<_, ()>((msg,))?;
        return Ok(promise.into_value());
    };
    let text = input.to_string()?;
    if config_checked_host_file_denied(&ctx, &text) {
        let (promise, resolve, _reject) = Promise::new(&ctx)?;
        let msg = JsString::from_str(ctx.clone(), CONFIG_PERMISSION_DENIED_ENVELOPE)?.into_value();
        resolve.call::<_, ()>((msg,))?;
        return Ok(promise.into_value());
    }
    let runtime = capture_runtime(&ctx);
    #[cfg(target_arch = "wasm32")]
    {
        let out = vaeljs_std::config::load_envelope_with_runtime(&text, &runtime);
        let (promise, resolve, _reject) = Promise::new(&ctx)?;
        resolve.call::<_, ()>((JsString::from_str(ctx.clone(), &out)?.into_value(),))?;
        return Ok(promise.into_value());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut reactor = state.reactor.borrow_mut();
        let completions = reactor.completions_handle();
        let (op_id, promise) = reactor.create_promise(&ctx, false, None)?;
        let job_text = text.clone();
        let job_runtime = runtime.clone();
        let job = Box::new(move || {
            let serialized =
                vaeljs_std::config::load_envelope_with_runtime(&job_text, &job_runtime);
            completions.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    let s = JsString::from_str(ctx.clone(), &serialized)?.into_value();
                    Ok(crate::reactor::JsOutcome::Resolve(s))
                }),
            );
        });
        // Dispatch off-thread even for captured virtual-fs snapshots:
        // worker dispatch is forced past the allow-host-workers gate so
        // parsing/KDF work never falls back to blocking the JS thread.
        // If no pool can be created at all, resolve with a sanitized
        // error envelope instead of computing synchronously.
        if reactor.spawn_worker_forced(job).is_err() {
            let _ = reactor.cancel_op(op_id);
            let out = "{\"ok\":false,\"code\":\"VAEL_CONFIG_PROVIDER_ERROR\",\"message\":\"config load worker unavailable\"}";
            let (p2, resolve, _reject) = Promise::new(&ctx)?;
            resolve.call::<_, ()>((JsString::from_str(ctx.clone(), out)?.into_value(),))?;
            return Ok(p2.into_value());
        }
        Ok(promise.into_value())
    }
}

fn host_providers<'js>(ctx: Ctx<'js>) -> Result<Array<'js>> {
    let arr = Array::new(ctx)?;
    for (i, p) in vaeljs_std::config::enabled_providers().iter().enumerate() {
        arr.set(i, *p)?;
    }
    Ok(arr)
}

fn eval_factory<'js>(ctx: &Ctx<'js>, source: &str) -> Result<Function<'js>> {
    let wrapped = format!("(\n{source}\n)");
    ctx.eval(wrapped.as_str())
}

/// Defines the bootstrap-captured bound intrinsics on a host bag.
///
/// Every value comes from the frozen bootstrap intrinsics bag captured
/// before user code ran (`captured_boot_intrinsics`), never from the
/// mutable globals, so pre-import replacement of `globalThis` properties
/// or prototypes cannot redirect the config facades. A few bag keys use
/// different names than the host keys and are mapped explicitly
/// (`objectPrototype` -> `objectProto`, `toNativeNumber` -> `Number`).
fn define_intrinsics<'js>(ctx: &Ctx<'js>, host: &Object<'js>) -> Result<()> {
    if let Ok(bag) = super::vael::captured_boot_intrinsics(ctx) {
        const PAIRS: &[(&str, &str)] = &[
            ("weakMapGet", "weakMapGet"),
            ("weakMapSet", "weakMapSet"),
            ("weakMapHas", "weakMapHas"),
            ("weakMapDelete", "weakMapDelete"),
            ("objectCreate", "objectCreate"),
            ("objectDefineProperty", "objectDefineProperty"),
            ("objectKeys", "objectKeys"),
            (
                "objectGetOwnPropertyDescriptor",
                "objectGetOwnPropertyDescriptor",
            ),
            ("objectGetPrototypeOf", "objectGetPrototypeOf"),
            ("objectPrototype", "objectProto"),
            ("arrayIsArray", "arrayIsArray"),
            ("jsonParse", "jsonParse"),
            ("jsonStringify", "jsonStringify"),
            ("toNativeNumber", "Number"),
            ("numberIsFinite", "numberIsFinite"),
            ("numberIsInteger", "numberIsInteger"),
            ("numberIsSafeInteger", "numberIsSafeInteger"),
            ("maxSafeInteger", "maxSafeInteger"),
            ("BigInt", "BigInt"),
            ("String", "String"),
            ("Set", "Set"),
            ("setHas", "setHas"),
            ("setAdd", "setAdd"),
            ("setDelete", "setDelete"),
            ("stringSplit", "stringSplit"),
            ("stringIncludes", "stringIncludes"),
            ("stringCharCodeAt", "stringCharCodeAt"),
            ("stringSlice", "stringSlice"),
            ("arrayJoin", "arrayJoin"),
            ("arrayPush", "arrayPush"),
            ("Promise", "Promise"),
            ("Error", "Error"),
        ];
        for &(bag_name, host_name) in PAIRS {
            if let Ok(v) = bag.get::<_, Value<'js>>(bag_name) {
                define_own_prop(ctx, host, host_name, v)?;
            }
        }
    }
    Ok(())
}

/// Returns the bootstrap-captured `WeakMap` constructor value, falling
/// back to the global only if the captured bag is unavailable.
fn captured_weak_map<'js>(ctx: &Ctx<'js>) -> Option<Value<'js>> {
    if let Ok(bag) = super::vael::captured_boot_intrinsics(ctx)
        && let Ok(v) = bag.get::<_, Value<'js>>("makeWeakMap")
    {
        return Some(v);
    }
    ctx.globals().get::<_, Value<'js>>("WeakMap").ok()
}

/// Returns the private shared KeePass credential bridge (a `WeakMap`)
/// for this runtime, creating it on first use. The same map is handed to
/// both the `vael:config` and `vael:config/keepass` facade host bags at
/// bootstrap; it is never reachable from user code.
#[cfg(all(
    feature = "vael-config",
    feature = "config-keepass",
    not(target_arch = "wasm32")
))]
fn keepass_creds_value<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    use rquickjs::Persistent;
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    if let Some(existing) = state.config_keepass_creds.borrow().as_ref() {
        return Ok(existing.clone().restore(ctx)?.into_value());
    }
    // Use the bootstrap-captured `WeakMap` constructor, never a late
    // lookup of the mutable `globalThis.WeakMap`, so pre-import intrinsic
    // replacement cannot substitute the private credential map.
    let bag = super::vael::captured_boot_intrinsics(ctx)?;
    let ctor_val: Value<'_> = bag.get("makeWeakMap")?;
    let ctor = ctor_val.as_constructor().ok_or(rquickjs::Error::Unknown)?;
    let obj: Object<'_> = ctor.construct(())?;
    let mut guard = state.config_keepass_creds.borrow_mut();
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.clone().restore(ctx)?.into_value());
    }
    *guard = Some(Persistent::save(ctx, obj.clone()));
    Ok(obj.into_value())
}

/// Creates the frozen public registry object for `vael:config`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory = eval_factory(ctx, vaeljs_std::config::JS_FACADE)?;
    let host = new_null_proto_object(ctx)?;
    define_own_prop(
        ctx,
        &host,
        "loadNative",
        Function::new(ctx.clone(), host_load)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "loadNativeAsync",
        Function::new(ctx.clone(), host_load_async)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "isProxy",
        Function::new(ctx.clone(), |v: Value<'_>| v.is_proxy())?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "enabledProviders",
        Function::new(ctx.clone(), host_providers)?.call::<_, Value<'js>>(())?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "jsonParse",
        super::vael::captured_json_parse(ctx)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "jsonStringify",
        super::vael::captured_json_stringify(ctx)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectFreeze",
        super::vael::captured_object_freeze(ctx)?,
    )?;
    define_intrinsics(ctx, &host)?;
    // Forward the bootstrap-captured inspect symbol (derived through
    // the captured bound `Symbol.for`) so the facade never reads the
    // live global `Symbol` during lazy initialization.
    if let Ok(bag) = super::vael::captured_boot_intrinsics(ctx)
        && let Ok(symbol_for) = bag.get::<_, Function<'js>>("symbolFor")
        && let Ok(inspect_sym) = symbol_for.call::<_, Value<'js>>(("nodejs.util.inspect.custom",))
    {
        define_own_prop(ctx, &host, "inspectSym", inspect_sym)?;
    }
    #[cfg(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    ))]
    define_own_prop(ctx, &host, "keepassCreds", keepass_creds_value(ctx)?)?;
    if let Some(weak_map) = captured_weak_map(ctx) {
        define_own_prop(ctx, &host, "WeakMap", weak_map)?;
    }
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

/// Creates the frozen public registry object for `vael:config/keepass`.
#[cfg(all(
    feature = "vael-config",
    feature = "config-keepass",
    not(target_arch = "wasm32")
))]
pub(super) fn keepass_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory = eval_factory(ctx, vaeljs_std::config::JS_KEEPASS_FACADE)?;
    let host = new_null_proto_object(ctx)?;
    define_own_prop(
        ctx,
        &host,
        "objectFreeze",
        super::vael::captured_object_freeze(ctx)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "isProxy",
        Function::new(ctx.clone(), |v: Value<'_>| v.is_proxy())?,
    )?;
    define_intrinsics(ctx, &host)?;
    define_own_prop(ctx, &host, "keepassCreds", keepass_creds_value(ctx)?)?;
    if let Ok(Some(main)) = super::vael::resolve_builtin(ctx, SPECIFIER)
        && let Ok(main_obj) = Object::from_value(main)
        && let Ok(config_error) = main_obj.get::<_, Value<'js>>("ConfigError")
    {
        define_own_prop(ctx, &host, "ConfigError", config_error)?;
    }
    if let Some(weak_map) = captured_weak_map(ctx) {
        define_own_prop(ctx, &host, "WeakMap", weak_map)?;
    }
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

/// Creates the frozen public registry object for a per-provider
/// `vael:config/*` subpath, re-exporting the exact same function object
/// as `vael:config`. The caller must have ensured the main `vael:config`
/// object is cached first so function identity is preserved.
#[cfg(feature = "vael-config")]
pub(super) fn subpath_object<'js>(ctx: &Ctx<'js>, export_name: &str) -> Result<Object<'js>> {
    let main = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        match state.config.borrow().as_ref() {
            Some(existing) => existing.clone().restore(ctx)?,
            None => object(ctx)?,
        }
    };
    let value: Value<'js> = main.get(export_name)?;
    let out = new_null_proto_object(ctx)?;
    define_own_prop(ctx, &out, export_name, value)?;
    freeze_native(ctx, &out)?;
    Ok(out)
}

/// Native QuickJS module served for `vael:config`.
pub(super) struct ConfigModule;

impl ModuleDef for ConfigModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(ctx, exports, SPECIFIER, vaeljs_std::config::EXPORTS)
    }
}

/// Native QuickJS module served for `vael:config/keepass`.
#[cfg(all(
    feature = "vael-config",
    feature = "config-keepass",
    not(target_arch = "wasm32")
))]
pub(super) struct ConfigKeepassModule;

#[cfg(all(
    feature = "vael-config",
    feature = "config-keepass",
    not(target_arch = "wasm32")
))]
impl ModuleDef for ConfigKeepassModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::KEEPASS_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            KEEPASS_SPECIFIER,
            vaeljs_std::config::KEEPASS_EXPORTS,
        )
    }
}

/// Native QuickJS module served for `vael:config/dotenv`.
#[cfg(feature = "vael-config")]
pub(super) struct ConfigDotenvModule;

#[cfg(feature = "vael-config")]
impl ModuleDef for ConfigDotenvModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::DOTENV_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            DOTENV_SPECIFIER,
            vaeljs_std::config::DOTENV_EXPORTS,
        )
    }
}

/// Native QuickJS module served for `vael:config/env`.
#[cfg(feature = "vael-config")]
pub(super) struct ConfigEnvModule;

#[cfg(feature = "vael-config")]
impl ModuleDef for ConfigEnvModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::ENV_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            ENV_SPECIFIER,
            vaeljs_std::config::ENV_EXPORTS,
        )
    }
}

/// Native QuickJS module served for `vael:config/json`.
#[cfg(feature = "vael-config")]
pub(super) struct ConfigJsonModule;

#[cfg(feature = "vael-config")]
impl ModuleDef for ConfigJsonModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::JSON_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            JSON_SPECIFIER,
            vaeljs_std::config::JSON_EXPORTS,
        )
    }
}

/// Native QuickJS module served for `vael:config/jsonc`.
#[cfg(feature = "vael-config")]
pub(super) struct ConfigJsoncModule;

#[cfg(feature = "vael-config")]
impl ModuleDef for ConfigJsoncModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::JSONC_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            JSONC_SPECIFIER,
            vaeljs_std::config::JSONC_EXPORTS,
        )
    }
}

/// Native QuickJS module served for `vael:config/map`.
#[cfg(feature = "vael-config")]
pub(super) struct ConfigMapModule;

#[cfg(feature = "vael-config")]
impl ModuleDef for ConfigMapModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::MAP_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            MAP_SPECIFIER,
            vaeljs_std::config::MAP_EXPORTS,
        )
    }
}

/// Native QuickJS module served for `vael:config/toml`.
#[cfg(feature = "vael-config")]
pub(super) struct ConfigTomlModule;

#[cfg(feature = "vael-config")]
impl ModuleDef for ConfigTomlModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::TOML_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            TOML_SPECIFIER,
            vaeljs_std::config::TOML_EXPORTS,
        )
    }
}

/// Native QuickJS module served for `vael:config/yaml`.
#[cfg(feature = "vael-config")]
pub(super) struct ConfigYamlModule;

#[cfg(feature = "vael-config")]
impl ModuleDef for ConfigYamlModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::config::YAML_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(
            ctx,
            exports,
            YAML_SPECIFIER,
            vaeljs_std::config::YAML_EXPORTS,
        )
    }
}
