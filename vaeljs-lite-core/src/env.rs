//! Native `vael:env` bindings for QuickJS.
//!
//! Uses host process environment natively and an isolated per-runtime
//! [`MemoryEnvStore`] on `wasm32` or `virtual-fs` sandboxes. Command
//! substitution in `expandAsync` dispatches onto `HostReactor` on native
//! builds and fails closed with `VAEL_UNSUPPORTED_PLATFORM` on `wasm32` /
//! `virtual-fs`.

use std::cell::RefCell;
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};

use rquickjs::{
    Array, Class, Constructor, Ctx, Function, JsLifetime, Object, Promise, Result,
    String as JsString, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::Rest,
    module::ModuleDef,
    object::Property,
};
use serde_json::{Value as JsonValue, json};
#[cfg(not(target_arch = "wasm32"))]
use vaeljs_std::env::execute_command_substitution_isolated;
#[cfg(not(target_arch = "wasm32"))]
use vaeljs_std::env::process;
use vaeljs_std::env::{
    AllowedCommand, CommandSegment, CommandSubstitutionOptions, EnvDiff, MemoryEnvStore,
    StdEnvError, TemplateNode, execute_command_substitution, parse_shell, parse_template,
    validate_key, validate_value,
};

use crate::native::{define_own_prop, freeze_native, new_null_proto_object, set_null_proto};

/// Canonical module specifier for `vael:env`.
pub(super) const SPECIFIER: &str = vaeljs_std::env::SPECIFIER;

/// Exact sorted named exports of `vael:env`.
pub(super) const EXPORTS: &[&str] = &[
    "EnvDiff",
    "UnpermittedCommandError",
    "appendPath",
    "expand",
    "expandAsync",
    "get",
    "getPath",
    "has",
    "hasPath",
    "home",
    "hostname",
    "joinPath",
    "merge",
    "os",
    "path",
    "prependPath",
    "proxy",
    "remove",
    "removePath",
    "replacePath",
    "set",
    "setPath",
    "shell",
    "splitPath",
    "toObject",
    "union",
    "user",
];

const FACTORY_SOURCE: &str = concat!("(\n", include_str!("env.js"), "\n)");

struct EnvDiffBrand(RefCell<EnvDiff>);

impl<'js> Trace<'js> for EnvDiffBrand {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for EnvDiffBrand {
    type Changed<'to> = EnvDiffBrand;
}

impl<'js> JsClass<'js> for EnvDiffBrand {
    const NAME: &'static str = "EnvDiffHandle";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

fn define_prop<'js>(
    object: &Object<'js>,
    key: &str,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    object.prop(
        key,
        Property::from(value).writable().enumerable().configurable(),
    )
}

fn ok_result<'js>(ctx: &Ctx<'js>, value: impl rquickjs::IntoJs<'js>) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "ok", true)?;
    define_prop(&obj, "value", value)?;
    Ok(obj)
}

fn ok_unit<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "ok", true)?;
    Ok(obj)
}

fn err_type<'js>(ctx: &Ctx<'js>, message: &str) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "ok", false)?;
    define_prop(&obj, "name", "TypeError")?;
    define_prop(&obj, "message", message)?;
    Ok(obj)
}

fn err_env<'js>(ctx: &Ctx<'js>, err: &StdEnvError) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "ok", false)?;
    match err {
        StdEnvError::UnpermittedCommand { command } => {
            define_prop(&obj, "name", "UnpermittedCommandError")?;
            define_prop(&obj, "code", err.code().as_str())?;
            define_prop(&obj, "message", err.to_string())?;
            define_prop(&obj, "command", command.as_str())?;
        }
        StdEnvError::InvalidOption { .. } => {
            define_prop(&obj, "name", "TypeError")?;
            define_prop(&obj, "code", err.code().as_str())?;
            define_prop(&obj, "message", err.to_string())?;
        }
        _ => {
            define_prop(&obj, "name", "Error")?;
            define_prop(&obj, "code", err.code().as_str())?;
            define_prop(&obj, "message", err.to_string())?;
        }
    }
    Ok(obj)
}

fn read_strict_string(value: &Value<'_>) -> Option<String> {
    value.as_string().and_then(|s| s.to_string().ok())
}

fn use_memory_store(ctx: &Ctx<'_>) -> bool {
    if cfg!(target_arch = "wasm32") {
        return true;
    }
    ctx.userdata::<super::vael::VaelState>()
        .is_some_and(|s| s.in_virtual_fs || s.is_worker)
}

fn command_substitution_unsupported(ctx: &Ctx<'_>) -> bool {
    cfg!(target_arch = "wasm32")
        || ctx
            .userdata::<super::vael::VaelState>()
            .is_some_and(|s| s.in_virtual_fs)
}

#[cfg(not(target_arch = "wasm32"))]
fn is_worker_store(ctx: &Ctx<'_>) -> bool {
    ctx.userdata::<super::vael::VaelState>()
        .is_some_and(|s| s.is_worker)
}

fn with_env_store<R>(
    ctx: &Ctx<'_>,
    f: impl FnOnce(&mut super::vael::SharedEnvStore) -> R,
) -> Result<R> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut guard = state.env_store.borrow_mut();
    Ok(f(&mut guard))
}

fn with_memory_store<R>(ctx: &Ctx<'_>, f: impl FnOnce(&mut MemoryEnvStore) -> R) -> Result<R> {
    with_env_store(ctx, |s| f(&mut s.memory))
}

fn opt_str_to_js<'js>(ctx: &Ctx<'js>, val: Option<String>) -> Result<Value<'js>> {
    match val {
        Some(s) => Ok(JsString::from_str(ctx.clone(), &s)?.into_value()),
        None => Ok(Value::new_undefined(ctx.clone())),
    }
}

fn host_get<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(key) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let val = if use_memory_store(&ctx) {
        with_env_store(&ctx, |s| s.get_vael(&key))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::get(&key)
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    };
    ok_result(&ctx, opt_str_to_js(&ctx, val)?)
}

fn host_set<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(key) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let Some(val) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "value must be a string");
    };
    let res = if use_memory_store(&ctx) {
        with_env_store(&ctx, |s| s.set_vael(&key, &val))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::set(&key, &val)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_has<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(key) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let found = if use_memory_store(&ctx) {
        with_env_store(&ctx, |s| s.has_vael(&key))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::has(&key)
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    };
    ok_result(&ctx, found)
}

fn host_remove<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(key) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let res = if use_memory_store(&ctx) {
        with_env_store(&ctx, |s| s.remove_vael(&key))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::remove(&key)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_to_object<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let map: Vec<(String, String)> = if use_memory_store(&ctx) {
        with_env_store(&ctx, |s| s.to_object_vael())?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::to_object().into_iter().collect()
        }
        #[cfg(target_arch = "wasm32")]
        {
            Default::default()
        }
    };
    let obj = Object::new(ctx.clone())?;
    for (k, v) in &map {
        define_prop(&obj, k, v.as_str())?;
    }
    ok_result(&ctx, obj)
}

fn host_merge<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(raw) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "entries must be valid");
    };
    let Ok(entries) = serde_json::from_str::<Vec<(String, Option<String>)>>(&raw) else {
        return err_type(&ctx, "invalid merge entries");
    };
    let res = if use_memory_store(&ctx) {
        with_env_store(&ctx, |s| s.merge_vael(&entries))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::merge(&entries)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_union<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(raw) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "entries must be valid");
    };
    let Ok(entries) = serde_json::from_str::<Vec<(String, Option<String>)>>(&raw) else {
        return err_type(&ctx, "invalid union entries");
    };
    let res = if use_memory_store(&ctx) {
        with_env_store(&ctx, |s| s.union_vael(&entries))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::union(&entries)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn convenience_call<'js>(
    ctx: Ctx<'js>,
    mem_fn: fn(&MemoryEnvStore) -> Option<String>,
    #[cfg(not(target_arch = "wasm32"))] proc_fn: fn() -> Option<String>,
) -> Result<Object<'js>> {
    let val = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| mem_fn(m))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            proc_fn()
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    };
    ok_result(&ctx, opt_str_to_js(&ctx, val)?)
}

fn host_home<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    convenience_call(
        ctx,
        MemoryEnvStore::home,
        #[cfg(not(target_arch = "wasm32"))]
        process::home,
    )
}

fn host_hostname<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    convenience_call(
        ctx,
        MemoryEnvStore::hostname,
        #[cfg(not(target_arch = "wasm32"))]
        process::hostname,
    )
}

fn host_shell<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    convenience_call(
        ctx,
        MemoryEnvStore::shell,
        #[cfg(not(target_arch = "wasm32"))]
        process::shell,
    )
}

fn host_os<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    convenience_call(
        ctx,
        MemoryEnvStore::os,
        #[cfg(not(target_arch = "wasm32"))]
        process::os,
    )
}

fn host_user<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    convenience_call(
        ctx,
        MemoryEnvStore::user,
        #[cfg(not(target_arch = "wasm32"))]
        process::user,
    )
}

fn host_path<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let val = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.path())?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::path()
        }
        #[cfg(target_arch = "wasm32")]
        {
            String::new()
        }
    };
    ok_result(&ctx, val)
}

fn host_set_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(val) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "value must be a string");
    };
    let res = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.set_path(&val))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::set_path(&val)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_split_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let opt = match args.0.first() {
        None => None,
        Some(v) if v.is_undefined() => None,
        Some(v) => match read_strict_string(v) {
            Some(s) => Some(s),
            None => return err_type(&ctx, "value must be a string"),
        },
    };
    let parts = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.split_path(opt.as_deref()))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::split_path(opt.as_deref())
        }
        #[cfg(target_arch = "wasm32")]
        {
            Vec::new()
        }
    };
    let arr = Array::new(ctx.clone())?;
    for (idx, part) in parts.iter().enumerate() {
        arr.set(idx, part.as_str())?;
    }
    ok_result(&ctx, arr)
}

fn host_join_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(arr) = args.0.first().and_then(|v| v.as_array()).cloned() else {
        return err_type(&ctx, "entries must be an array of strings");
    };
    let len = arr.len();
    let mut entries = Vec::with_capacity(len.min(1024));
    for i in 0..len {
        let val: Value<'js> = arr.get(i)?;
        let Some(s) = read_strict_string(&val) else {
            return err_type(&ctx, "entries must be an array of strings");
        };
        entries.push(s);
    }
    let res = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.join_path(&entries))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::join_path(&entries)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(String::new())
        }
    };
    match res {
        Ok(joined) => ok_result(&ctx, joined),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_prepend_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(entry) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "entry must be a string");
    };
    let res = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.prepend_path(&entry))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::prepend_path(&entry)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_append_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(entry) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "entry must be a string");
    };
    let res = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.append_path(&entry))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::append_path(&entry)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_has_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(entry) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "entry must be a string");
    };
    let found = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.has_path(&entry))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::has_path(&entry)
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    };
    ok_result(&ctx, found)
}

fn host_remove_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(entry) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "entry must be a string");
    };
    let res = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.remove_path(&entry))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::remove_path(&entry)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_replace_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(old_entry) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "oldEntry must be a string");
    };
    let Some(new_entry) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "newEntry must be a string");
    };
    let res = if use_memory_store(&ctx) {
        with_memory_store(&ctx, |m| m.replace_path(&old_entry, &new_entry))?
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            process::replace_path(&old_entry, &new_entry)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(())
        }
    };
    match res {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_env(&ctx, &err),
    }
}

fn template_nodes_to_json(nodes: &[TemplateNode]) -> JsonValue {
    JsonValue::Array(nodes.iter().map(template_node_to_json).collect())
}

fn template_node_to_json(node: &TemplateNode) -> JsonValue {
    match node {
        TemplateNode::Literal(text) => json!({ "kind": "literal", "text": text }),
        TemplateNode::WinVar(name) => json!({ "kind": "winVar", "name": name }),
        TemplateNode::Var { name, op, operand } => json!({
            "kind": "var",
            "name": name,
            "op": op.as_str(),
            "operand": template_nodes_to_json(operand),
        }),
        TemplateNode::Command { raw, words } => {
            let json_words: Vec<JsonValue> = words
                .iter()
                .map(|word| {
                    let segs: Vec<JsonValue> = word
                        .iter()
                        .map(|seg| match seg {
                            CommandSegment::Literal(text) => {
                                json!({ "kind": "literal", "text": text })
                            }
                            CommandSegment::Expandable(nodes) => {
                                json!({ "kind": "expandable", "nodes": template_nodes_to_json(nodes) })
                            }
                        })
                        .collect();
                    JsonValue::Array(segs)
                })
                .collect();
            json!({
                "kind": "command",
                "raw": raw,
                "words": json_words,
            })
        }
    }
}

fn host_parse_template<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(template) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "template must be a string");
    };
    let windows_vars = args.0.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
    let cmds_enabled = args.0.get(2).and_then(|v| v.as_bool()).unwrap_or(false);
    match parse_template(&template, windows_vars, cmds_enabled) {
        Ok(nodes) => ok_result(&ctx, template_nodes_to_json(&nodes).to_string()),
        Err(err) => err_env(&ctx, &err),
    }
}

struct WireCommandRequest {
    argv: Vec<String>,
    raw: String,
    opts: CommandSubstitutionOptions,
    extra_env: BTreeMap<String, String>,
}

impl WireCommandRequest {
    fn from_json_str(raw_json: &str) -> std::result::Result<Self, StdEnvError> {
        let root: JsonValue =
            serde_json::from_str(raw_json).map_err(|_| StdEnvError::InvalidOption {
                message: "invalid command payload".to_owned(),
            })?;
        let obj = root.as_object().ok_or_else(|| StdEnvError::InvalidOption {
            message: "invalid command payload".to_owned(),
        })?;
        let argv = obj
            .get("argv")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| StdEnvError::InvalidOption {
                message: "invalid command payload".to_owned(),
            })?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| StdEnvError::InvalidOption {
                        message: "invalid command payload".to_owned(),
                    })
            })
            .collect::<std::result::Result<Vec<String>, _>>()?;
        let raw = obj
            .get("raw")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| StdEnvError::InvalidOption {
                message: "invalid command payload".to_owned(),
            })?
            .to_owned();
        let enabled = obj
            .get("enabled")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        let shell = obj
            .get("shell")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        let timeout_ms = match obj.get("timeoutMs") {
            None => vaeljs_std::env::DEFAULT_COMMAND_TIMEOUT_MS,
            Some(v) => v.as_u64().ok_or_else(|| StdEnvError::InvalidOption {
                message: "invalid command payload".to_owned(),
            })?,
        };
        let max_size = match obj.get("maxSize") {
            None => vaeljs_std::env::DEFAULT_COMMAND_MAX_SIZE,
            Some(v) => v
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| StdEnvError::InvalidOption {
                    message: "invalid command payload".to_owned(),
                })?,
        };
        let allowed = match obj.get("allowed") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::Array(arr)) => {
                let mut rules = Vec::with_capacity(arr.len());
                for item in arr {
                    match item {
                        JsonValue::String(s) => rules.push(AllowedCommand::Program(s.clone())),
                        JsonValue::Array(prefix) => {
                            let toks = prefix
                                .iter()
                                .map(|t| {
                                    t.as_str().map(str::to_owned).ok_or_else(|| {
                                        StdEnvError::InvalidOption {
                                            message: "invalid command payload".to_owned(),
                                        }
                                    })
                                })
                                .collect::<std::result::Result<Vec<String>, _>>()?;
                            rules.push(AllowedCommand::Prefix(toks));
                        }
                        _ => {
                            return Err(StdEnvError::InvalidOption {
                                message: "invalid command payload".to_owned(),
                            });
                        }
                    }
                }
                Some(rules)
            }
            Some(_) => {
                return Err(StdEnvError::InvalidOption {
                    message: "invalid command payload".to_owned(),
                });
            }
        };
        let mut extra_env = BTreeMap::new();
        if let Some(env_obj) = obj.get("extraEnv").and_then(JsonValue::as_object) {
            for (k, v) in env_obj {
                let Some(s) = v.as_str() else {
                    return Err(StdEnvError::InvalidOption {
                        message: "invalid command payload".to_owned(),
                    });
                };
                extra_env.insert(k.clone(), s.to_owned());
            }
        }
        let opts = CommandSubstitutionOptions {
            enabled,
            allowed,
            shell,
            timeout_ms,
            max_size,
        };
        opts.validate()?;
        Ok(Self {
            argv,
            raw,
            opts,
            extra_env,
        })
    }
}

fn host_exec_command_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(raw) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "invalid command payload");
    };
    if command_substitution_unsupported(&ctx) {
        return err_env(
            &ctx,
            &StdEnvError::UnsupportedPlatform {
                message: "Command substitution is not supported on this platform.".to_owned(),
            },
        );
    }
    let req = match WireCommandRequest::from_json_str(&raw) {
        Ok(r) => r,
        Err(err) => return err_env(&ctx, &err),
    };
    #[cfg(not(target_arch = "wasm32"))]
    let result = if is_worker_store(&ctx) {
        let base_env = with_env_store(&ctx, |s| s.command_base_env())?;
        execute_command_substitution_isolated(
            &req.argv,
            &req.raw,
            &req.opts,
            &base_env,
            &req.extra_env,
        )
    } else {
        execute_command_substitution(&req.argv, &req.raw, &req.opts, &req.extra_env)
    };
    #[cfg(target_arch = "wasm32")]
    let result = execute_command_substitution(&req.argv, &req.raw, &req.opts, &req.extra_env);
    match result {
        Ok(out) => ok_result(&ctx, out),
        Err(err) => err_env(&ctx, &err),
    }
}

fn host_exec_command_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let Some(raw) = args.0.first().and_then(read_strict_string) else {
        let (promise, resolve, _reject) = Promise::new(&ctx)?;
        let json_str = serde_json::to_string(&json!({
            "ok": false,
            "name": "TypeError",
            "message": "invalid command payload"
        }))
        .unwrap_or_default();
        resolve.call::<_, ()>((json_str,))?;
        return Ok(promise.into_value());
    };

    if command_substitution_unsupported(&ctx) {
        let (promise, resolve, _reject) = Promise::new(&ctx)?;
        let json_str = serde_json::to_string(&json!({
            "ok": false,
            "name": "Error",
            "code": "VAEL_UNSUPPORTED_PLATFORM",
            "message": "Command substitution is not supported on this platform."
        }))
        .unwrap_or_default();
        resolve.call::<_, ()>((json_str,))?;
        return Ok(promise.into_value());
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = raw;
        let (promise, resolve, _reject) = Promise::new(&ctx)?;
        let json_str = serde_json::to_string(&json!({
            "ok": false,
            "name": "Error",
            "code": "VAEL_UNSUPPORTED_PLATFORM",
            "message": "Command substitution is not supported on wasm32."
        }))
        .unwrap_or_default();
        resolve.call::<_, ()>((json_str,))?;
        return Ok(promise.into_value());
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let req = match WireCommandRequest::from_json_str(&raw) {
            Ok(r) => r,
            Err(err) => {
                let (promise, resolve, _reject) = Promise::new(&ctx)?;
                let json_str = serialize_env_outcome(Err(err));
                resolve.call::<_, ()>((json_str,))?;
                return Ok(promise.into_value());
            }
        };

        let worker_base_env = if is_worker_store(&ctx) {
            Some(with_env_store(&ctx, |s| s.command_base_env())?)
        } else {
            None
        };
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let mut reactor = state.reactor.borrow_mut();
        let completions = reactor.completions_handle();
        let (op_id, promise) = reactor.create_promise(
            &ctx,
            false,
            Some(crate::reactor::CancelHandle::Flag(Arc::clone(&cancel))),
        )?;
        let job = Box::new(move || {
            if cancel_worker.load(Ordering::Acquire) {
                return;
            }
            let res = match worker_base_env.as_ref() {
                Some(base_env) => execute_command_substitution_isolated(
                    &req.argv,
                    &req.raw,
                    &req.opts,
                    base_env,
                    &req.extra_env,
                ),
                None => {
                    execute_command_substitution(&req.argv, &req.raw, &req.opts, &req.extra_env)
                }
            };
            let serialized = serialize_env_outcome(res);
            completions.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    let s = JsString::from_str(ctx.clone(), &serialized)?.into_value();
                    Ok(crate::reactor::JsOutcome::Resolve(s))
                }),
            );
        });
        if let Err(err) = reactor.spawn_worker(job) {
            let _ = reactor.cancel_op(op_id);
            let msg = match err {
                crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
                crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
            };
            let (p2, resolve, _reject) = Promise::new(&ctx)?;
            let serialized = serialize_env_outcome(Err(StdEnvError::CommandSpawn {
                reason: msg.to_owned(),
            }));
            resolve.call::<_, ()>((serialized,))?;
            return Ok(p2.into_value());
        }
        Ok(promise.into_value())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn serialize_env_outcome(res: std::result::Result<String, StdEnvError>) -> String {
    match res {
        Ok(val) => json!({ "ok": true, "value": val }).to_string(),
        Err(StdEnvError::UnpermittedCommand { command }) => json!({
            "ok": false,
            "name": "UnpermittedCommandError",
            "code": "VAEL_ENV_UNPERMITTED_COMMAND",
            "message": "Command substitution is not permitted.",
            "command": command,
        })
        .to_string(),
        Err(ref err @ StdEnvError::InvalidOption { .. }) => json!({
            "ok": false,
            "name": "TypeError",
            "code": err.code().as_str(),
            "message": err.to_string(),
        })
        .to_string(),
        Err(ref err) => json!({
            "ok": false,
            "name": "Error",
            "code": err.code().as_str(),
            "message": err.to_string(),
        })
        .to_string(),
    }
}

fn host_diff_create<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let cls = Class::instance(ctx.clone(), EnvDiffBrand(RefCell::new(EnvDiff::new())))?;
    ok_result(&ctx, cls)
}

fn host_diff_set<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = args
        .0
        .first()
        .and_then(|v| v.as_object())
        .and_then(Class::<EnvDiffBrand>::from_object)
    else {
        return err_type(&ctx, "invalid EnvDiff receiver");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let Some(val) = args.0.get(2).and_then(read_strict_string) else {
        return err_type(&ctx, "value must be a string");
    };
    if let Err(err) = validate_key(&key).and_then(|()| validate_value(&val)) {
        return err_env(&ctx, &err);
    }
    if let Err(err) = cls.borrow().0.borrow_mut().set(key, val) {
        return err_env(&ctx, &StdEnvError::from(err));
    }
    ok_unit(&ctx)
}

fn host_diff_unset<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = args
        .0
        .first()
        .and_then(|v| v.as_object())
        .and_then(Class::<EnvDiffBrand>::from_object)
    else {
        return err_type(&ctx, "invalid EnvDiff receiver");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    if let Err(err) = cls.borrow().0.borrow_mut().unset(key) {
        return err_env(&ctx, &StdEnvError::from(err));
    }
    ok_unit(&ctx)
}

fn host_diff_path_prepend<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = args
        .0
        .first()
        .and_then(|v| v.as_object())
        .and_then(Class::<EnvDiffBrand>::from_object)
    else {
        return err_type(&ctx, "invalid EnvDiff receiver");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let Some(entry) = args.0.get(2).and_then(read_strict_string) else {
        return err_type(&ctx, "entry must be a string");
    };
    if let Err(err) = validate_key(&key).and_then(|()| validate_value(&entry)) {
        return err_env(&ctx, &err);
    }
    if let Err(err) = cls.borrow().0.borrow_mut().path_prepend(key, entry) {
        return err_env(&ctx, &StdEnvError::from(err));
    }
    ok_unit(&ctx)
}

fn host_diff_path_append<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = args
        .0
        .first()
        .and_then(|v| v.as_object())
        .and_then(Class::<EnvDiffBrand>::from_object)
    else {
        return err_type(&ctx, "invalid EnvDiff receiver");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let Some(entry) = args.0.get(2).and_then(read_strict_string) else {
        return err_type(&ctx, "entry must be a string");
    };
    if let Err(err) = validate_key(&key).and_then(|()| validate_value(&entry)) {
        return err_env(&ctx, &err);
    }
    if let Err(err) = cls.borrow().0.borrow_mut().path_append(key, entry) {
        return err_env(&ctx, &StdEnvError::from(err));
    }
    ok_unit(&ctx)
}

fn host_diff_render<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = args
        .0
        .first()
        .and_then(|v| v.as_object())
        .and_then(Class::<EnvDiffBrand>::from_object)
    else {
        return err_type(&ctx, "invalid EnvDiff receiver");
    };
    let Some(shell_name) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "shell must be a string");
    };
    let shell = match parse_shell(&shell_name) {
        Ok(s) => s,
        Err(err) => return err_env(&ctx, &err),
    };
    // `EnvDiff::render` returns `Result` in neotales-env 0.1.
    let rendered = match cls
        .borrow()
        .0
        .borrow()
        .render(shell)
        .map_err(StdEnvError::from)
    {
        Ok(rendered) => rendered,
        Err(err) => return err_env(&ctx, &err),
    };
    ok_result(&ctx, rendered)
}

/// Creates the frozen public registry object for `vael:env`.
pub(super) fn object<'js>(ctx: &Ctx<'js>, in_virtual_fs: bool) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(FACTORY_SOURCE)?;
    let host = new_null_proto_object(ctx)?;
    define_own_prop(ctx, &host, "get", Function::new(ctx.clone(), host_get)?)?;
    define_own_prop(ctx, &host, "set", Function::new(ctx.clone(), host_set)?)?;
    define_own_prop(ctx, &host, "has", Function::new(ctx.clone(), host_has)?)?;
    define_own_prop(
        ctx,
        &host,
        "remove",
        Function::new(ctx.clone(), host_remove)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "toObject",
        Function::new(ctx.clone(), host_to_object)?,
    )?;
    define_own_prop(ctx, &host, "merge", Function::new(ctx.clone(), host_merge)?)?;
    define_own_prop(ctx, &host, "union", Function::new(ctx.clone(), host_union)?)?;
    define_own_prop(ctx, &host, "home", Function::new(ctx.clone(), host_home)?)?;
    define_own_prop(
        ctx,
        &host,
        "hostname",
        Function::new(ctx.clone(), host_hostname)?,
    )?;
    define_own_prop(ctx, &host, "shell", Function::new(ctx.clone(), host_shell)?)?;
    define_own_prop(ctx, &host, "os", Function::new(ctx.clone(), host_os)?)?;
    define_own_prop(ctx, &host, "user", Function::new(ctx.clone(), host_user)?)?;
    define_own_prop(ctx, &host, "path", Function::new(ctx.clone(), host_path)?)?;
    define_own_prop(
        ctx,
        &host,
        "setPath",
        Function::new(ctx.clone(), host_set_path)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "splitPath",
        Function::new(ctx.clone(), host_split_path)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "joinPath",
        Function::new(ctx.clone(), host_join_path)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "prependPath",
        Function::new(ctx.clone(), host_prepend_path)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "appendPath",
        Function::new(ctx.clone(), host_append_path)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "hasPath",
        Function::new(ctx.clone(), host_has_path)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "removePath",
        Function::new(ctx.clone(), host_remove_path)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "replacePath",
        Function::new(ctx.clone(), host_replace_path)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "parseTemplate",
        Function::new(ctx.clone(), host_parse_template)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "execCommandSync",
        Function::new(ctx.clone(), host_exec_command_sync)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "execCommandAsync",
        Function::new(ctx.clone(), host_exec_command_async)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "commandsUnsupported",
        cfg!(target_arch = "wasm32") || in_virtual_fs,
    )?;
    define_own_prop(
        ctx,
        &host,
        "diffCreate",
        Function::new(ctx.clone(), host_diff_create)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "diffSet",
        Function::new(ctx.clone(), host_diff_set)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "diffUnset",
        Function::new(ctx.clone(), host_diff_unset)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "diffPathPrepend",
        Function::new(ctx.clone(), host_diff_path_prepend)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "diffPathAppend",
        Function::new(ctx.clone(), host_diff_path_append)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "diffRender",
        Function::new(ctx.clone(), host_diff_render)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "objectFreeze",
        super::vael::captured_object_freeze(ctx)?,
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
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

/// Native QuickJS module served for `vael:env`.
pub(super) struct EnvModule;

impl ModuleDef for EnvModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin_ref(ctx, exports, SPECIFIER, EXPORTS)
    }
}
