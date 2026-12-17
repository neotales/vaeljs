//! V8/`deno_core` host ops for `vael:os/env`.
//!
//! All process environment access, `PATH` composition, template AST parsing,
//! bounded command substitution, and [`EnvDiff`] rendering live in
//! [`vaeljs_std::env`]. This module validates V8 arguments strictly, offloads
//! async command substitutions onto `tokio::task::spawn_blocking`, manages
//! `EnvDiff` handles in `ResourceTable`, and returns null-prototype outcome
//! objects to `builtins/env.js`.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use deno_core::{OpState, Resource, ResourceId, op2, v8};
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};
use vaeljs_std::env::{
    AllowedCommand, CommandSegment, CommandSubstitutionOptions, EnvDiff, StdEnvError, TemplateNode,
    execute_command_substitution, execute_command_substitution_isolated, parse_shell,
    parse_template, process, validate_key, validate_value,
};

const MAX_DIFF_HANDLES: usize = 4_096;

#[derive(Default)]
struct EnvDiffHandleCount(usize);

struct EnvDiffResource {
    diff: RefCell<EnvDiff>,
}

impl Resource for EnvDiffResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::env::EnvDiff".into()
    }
}

struct EnvState {
    driver: Option<tokio::runtime::Handle>,
}

impl EnvState {
    fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

fn unavailable_store_error() -> EnvBindingError {
    EnvBindingError::Env(StdEnvError::UnsupportedPlatform {
        message: "runtime environment store is unavailable".to_owned(),
    })
}

#[derive(Debug)]
enum EnvBindingError {
    Type(&'static str),
    Range(&'static str),
    Env(StdEnvError),
}

impl From<StdEnvError> for EnvBindingError {
    fn from(err: StdEnvError) -> Self {
        Self::Env(err)
    }
}

fn acquire_diff_slot(state: &mut OpState) -> Result<(), EnvBindingError> {
    let count = if let Some(c) = state.try_borrow::<EnvDiffHandleCount>() {
        c.0
    } else {
        state.put(EnvDiffHandleCount::default());
        0
    };
    if count >= MAX_DIFF_HANDLES {
        return Err(EnvBindingError::Range(
            "open EnvDiff handle count exceeds limit",
        ));
    }
    state.borrow_mut::<EnvDiffHandleCount>().0 = count + 1;
    Ok(())
}

fn release_diff_slot(state: &mut OpState) {
    if let Some(c) = state.try_borrow_mut::<EnvDiffHandleCount>() {
        c.0 = c.0.saturating_sub(1);
    }
}

fn spawn_blocking_work<F, R>(
    state: &Rc<RefCell<OpState>>,
    work: F,
) -> Result<tokio::task::JoinHandle<R>, EnvBindingError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        return Ok(tokio::task::spawn_blocking(work));
    }
    let driver = state
        .borrow()
        .try_borrow::<EnvState>()
        .and_then(|s| s.driver.clone());
    if let Some(driver) = driver {
        return Ok(driver.spawn_blocking(work));
    }
    Err(EnvBindingError::Env(StdEnvError::CommandSpawn {
        reason: "async command substitution requires a Tokio runtime".to_owned(),
    }))
}

fn response_obj<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let Some(key) = v8::String::new(scope, name) else {
        return;
    };
    object.create_data_property(scope, key.into(), value);
}

fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) {
    let Some(value) = v8::String::new(scope, value) else {
        return;
    };
    set(scope, object, name, value.into());
}

fn set_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: bool,
) {
    set(scope, object, name, v8::Boolean::new(scope, value).into());
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    err: &EnvBindingError,
) {
    set_bool(scope, object, "ok", false);
    match err {
        EnvBindingError::Type(msg) => {
            set_string(scope, object, "name", "TypeError");
            set_string(scope, object, "message", msg);
        }
        EnvBindingError::Range(msg) => {
            set_string(scope, object, "name", "RangeError");
            set_string(scope, object, "message", msg);
        }
        EnvBindingError::Env(env_err) => {
            if let StdEnvError::UnpermittedCommand { command } = env_err {
                set_string(scope, object, "name", "UnpermittedCommandError");
                set_string(scope, object, "code", env_err.code().as_str());
                set_string(scope, object, "message", &env_err.to_string());
                set_string(scope, object, "command", command);
            } else if matches!(env_err, StdEnvError::InvalidOption { .. }) {
                set_string(scope, object, "name", "TypeError");
                set_string(scope, object, "code", env_err.code().as_str());
                set_string(scope, object, "message", &env_err.to_string());
            } else {
                set_string(scope, object, "name", "Error");
                set_string(scope, object, "code", env_err.code().as_str());
                set_string(scope, object, "message", &env_err.to_string());
            }
        }
    }
}

fn outcome_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<v8::Local<'s, v8::Value>, EnvBindingError>,
) -> v8::Local<'s, v8::Value> {
    let object = response_obj(scope);
    match result {
        Ok(value) => {
            set_bool(scope, object, "ok", true);
            set(scope, object, "value", value);
        }
        Err(ref err) => set_failure(scope, object, err),
    }
    object.into()
}

fn outcome_unit<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<(), EnvBindingError>,
) -> v8::Local<'s, v8::Value> {
    let object = response_obj(scope);
    match result {
        Ok(()) => set_bool(scope, object, "ok", true),
        Err(ref err) => set_failure(scope, object, err),
    }
    object.into()
}

fn v8_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    s: &str,
) -> Result<v8::Local<'s, v8::Value>, EnvBindingError> {
    v8::String::new(scope, s)
        .map(Into::into)
        .ok_or(EnvBindingError::Range("string exceeds V8 maximum length"))
}

fn read_strict_string(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    msg: &'static str,
) -> Result<String, EnvBindingError> {
    let s = v8::Local::<v8::String>::try_from(value).map_err(|_| EnvBindingError::Type(msg))?;
    Ok(s.to_rust_string_lossy(scope))
}

fn opt_string_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    val: Option<String>,
) -> Result<v8::Local<'s, v8::Value>, EnvBindingError> {
    match val {
        Some(s) => v8_string(scope, &s),
        None => Ok(v8::undefined(scope).into()),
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

#[derive(Deserialize)]
#[serde(untagged)]
enum WireAllowed {
    Program(String),
    Prefix(Vec<String>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireCommandRequest {
    argv: Vec<String>,
    raw: String,
    enabled: bool,
    allowed: Option<Vec<WireAllowed>>,
    shell: bool,
    timeout_ms: u64,
    max_size: usize,
    extra_env: BTreeMap<String, String>,
}

struct PreparedCommand {
    argv: Vec<String>,
    raw: String,
    opts: CommandSubstitutionOptions,
    extra_env: BTreeMap<String, String>,
}

impl WireCommandRequest {
    fn into_parts(self) -> Result<PreparedCommand, EnvBindingError> {
        let allowed = self.allowed.map(|entries| {
            entries
                .into_iter()
                .map(|e| match e {
                    WireAllowed::Program(p) => AllowedCommand::Program(p),
                    WireAllowed::Prefix(p) => AllowedCommand::Prefix(p),
                })
                .collect()
        });
        let opts = CommandSubstitutionOptions {
            enabled: self.enabled,
            allowed,
            shell: self.shell,
            timeout_ms: self.timeout_ms,
            max_size: self.max_size,
        };
        opts.validate()?;
        Ok(PreparedCommand {
            argv: self.argv,
            raw: self.raw,
            opts,
            extra_env: self.extra_env,
        })
    }
}

#[op2]
fn op_vael_env_get<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    key: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let val = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            Some(store) => store.vael_get(&key),
            None => process::get(&key),
        };
        opt_string_to_v8(scope, val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_set<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    key: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let value = read_strict_string(scope, value, "value must be a string")?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_set(&key, &value)?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_has<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    key: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let found = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            Some(store) => store.vael_has(&key),
            None => process::get(&key).is_some(),
        };
        Ok(v8::Boolean::new(scope, found).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_remove<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    key: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_remove(&key)?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_to_object<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let vars: Vec<(String, String)> = match state.try_borrow::<crate::runtime::WorkerEnvStore>()
        {
            Some(store) => store.vael_to_object(),
            None => process::to_object().into_iter().collect(),
        };
        let prototype = v8::null(scope);
        let obj = v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[]);
        for (k, v) in &vars {
            let Some(k_v8) = v8::String::new(scope, k) else {
                return Err(EnvBindingError::Range("key exceeds V8 maximum length"));
            };
            let Some(v_v8) = v8::String::new(scope, v) else {
                return Err(EnvBindingError::Range("value exceeds V8 maximum length"));
            };
            obj.create_data_property(scope, k_v8.into(), v_v8.into());
        }
        Ok(obj.into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_merge<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    entries_json: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let json_str = read_strict_string(scope, entries_json, "entries must be valid")?;
        let entries: Vec<(String, Option<String>)> = serde_json::from_str(&json_str)
            .map_err(|_| EnvBindingError::Type("invalid merge entries"))?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_merge(&entries)?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_union<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    entries_json: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let json_str = read_strict_string(scope, entries_json, "entries must be valid")?;
        let entries: Vec<(String, Option<String>)> = serde_json::from_str(&json_str)
            .map_err(|_| EnvBindingError::Type("invalid union entries"))?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_union(&entries)?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_home<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let val = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        Some(store) => store.vael_with_memory(vaeljs_std::env::MemoryEnvStore::home),
        None => process::home(),
    };
    let res = opt_string_to_v8(scope, val);
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_hostname<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let val = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        Some(store) => store.vael_with_memory(vaeljs_std::env::MemoryEnvStore::hostname),
        None => process::hostname(),
    };
    let res = opt_string_to_v8(scope, val);
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_shell<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let val = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        Some(store) => store.vael_with_memory(vaeljs_std::env::MemoryEnvStore::shell),
        None => process::shell(),
    };
    let res = opt_string_to_v8(scope, val);
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_os<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let val = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        Some(store) => store.vael_with_memory(vaeljs_std::env::MemoryEnvStore::os),
        None => process::os(),
    };
    let res = opt_string_to_v8(scope, val);
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_user<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let val = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        Some(store) => store.vael_with_memory(vaeljs_std::env::MemoryEnvStore::user),
        None => process::user(),
    };
    let res = opt_string_to_v8(scope, val);
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let val = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        Some(store) => store.vael_with_memory(vaeljs_std::env::MemoryEnvStore::path),
        None => process::path(),
    };
    let res = v8_string(scope, &val);
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_set_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let value = read_strict_string(scope, value, "value must be a string")?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_update_path(|m| m.set_path(&value))?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_split_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let opt = if value.is_undefined() {
            None
        } else {
            Some(read_strict_string(scope, value, "value must be a string")?)
        };
        let parts = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            Some(store) => store.vael_with_memory(|m| m.split_path(opt.as_deref())),
            None => process::split_path(opt.as_deref()),
        };
        let mut elems = Vec::with_capacity(parts.len());
        for part in &parts {
            elems.push(v8_string(scope, part)?);
        }
        Ok(v8::Array::new_with_elements(scope, &elems).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_join_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    entries: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let arr = v8::Local::<v8::Array>::try_from(entries)
            .map_err(|_| EnvBindingError::Type("entries must be an array of strings"))?;
        let len = arr.length();
        let mut list = Vec::with_capacity((len as usize).min(1024));
        for i in 0..len {
            let item = arr
                .get_index(scope, i)
                .ok_or(EnvBindingError::Type("entries must be an array of strings"))?;
            list.push(read_strict_string(
                scope,
                item,
                "entries must be an array of strings",
            )?);
        }
        let joined = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            Some(store) => store.vael_with_memory(|m| m.join_path(&list))?,
            None => process::join_path(&list)?,
        };
        v8_string(scope, &joined)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_prepend_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    entry: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let entry = read_strict_string(scope, entry, "entry must be a string")?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_update_path(|m| m.prepend_path(&entry))?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_append_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    entry: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let entry = read_strict_string(scope, entry, "entry must be a string")?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_update_path(|m| m.append_path(&entry))?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_has_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    entry: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let entry = read_strict_string(scope, entry, "entry must be a string")?;
        let found = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            Some(store) => store.vael_with_memory(|m| m.has_path(&entry)),
            None => process::has_path(&entry),
        };
        Ok(v8::Boolean::new(scope, found).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_remove_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    entry: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let entry = read_strict_string(scope, entry, "entry must be a string")?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_update_path(|m| m.remove_path(&entry))?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_replace_path<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    old_entry: v8::Local<'s, v8::Value>,
    new_entry: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let old_entry = read_strict_string(scope, old_entry, "oldEntry must be a string")?;
        let new_entry = read_strict_string(scope, new_entry, "newEntry must be a string")?;
        let store = state
            .try_borrow::<crate::runtime::WorkerEnvStore>()
            .ok_or_else(unavailable_store_error)?;
        store.vael_update_path(|m| m.replace_path(&old_entry, &new_entry))?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_parse_template<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    template: v8::Local<'s, v8::Value>,
    windows_variables: bool,
    commands_enabled: bool,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let template_val = v8::Local::<v8::String>::try_from(template)
            .map_err(|_| EnvBindingError::Type("template must be a string"))?;
        const MAX_TEMPLATE_UNITS: usize = 1024 * 1024;
        if template_val.length() > MAX_TEMPLATE_UNITS
            || template_val.utf8_length(scope) > MAX_TEMPLATE_UNITS
        {
            return Err(EnvBindingError::Range("template exceeds maximum length"));
        }
        let template = template_val.to_rust_string_lossy(scope);
        let ast = parse_template(&template, windows_variables, commands_enabled)?;
        let json_str = template_nodes_to_json(&ast).to_string();
        v8_string(scope, &json_str)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_exec_command_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    payload_json: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let json_str = read_strict_string(scope, payload_json, "invalid command payload")?;
        let req: WireCommandRequest = serde_json::from_str(&json_str)
            .map_err(|_| EnvBindingError::Type("invalid command payload"))?;
        let PreparedCommand {
            argv,
            raw,
            opts,
            extra_env,
        } = req.into_parts()?;
        let output = match state.try_borrow::<crate::runtime::WorkerEnvStore>() {
            Some(store) => {
                let base_env = store.vael_command_base_env();
                execute_command_substitution_isolated(&argv, &raw, &opts, &base_env, &extra_env)?
            }
            None => execute_command_substitution(&argv, &raw, &opts, &extra_env)?,
        };
        v8_string(scope, &output)
    })();
    outcome_value(scope, res)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AsyncCommandOutcome {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
}

impl AsyncCommandOutcome {
    fn from_result(res: Result<String, EnvBindingError>) -> Self {
        match res {
            Ok(val) => Self {
                ok: true,
                value: Some(val),
                name: None,
                code: None,
                message: None,
                command: None,
            },
            Err(EnvBindingError::Type(msg)) => Self {
                ok: false,
                value: None,
                name: Some("TypeError"),
                code: None,
                message: Some(msg.to_owned()),
                command: None,
            },
            Err(EnvBindingError::Range(msg)) => Self {
                ok: false,
                value: None,
                name: Some("RangeError"),
                code: None,
                message: Some(msg.to_owned()),
                command: None,
            },
            Err(EnvBindingError::Env(env_err)) => {
                let code = env_err.code().as_str();
                let message = env_err.to_string();
                match env_err {
                    StdEnvError::UnpermittedCommand { command } => Self {
                        ok: false,
                        value: None,
                        name: Some("UnpermittedCommandError"),
                        code: Some(code),
                        message: Some(message),
                        command: Some(command),
                    },
                    StdEnvError::InvalidOption { .. } => Self {
                        ok: false,
                        value: None,
                        name: Some("TypeError"),
                        code: Some(code),
                        message: Some(message),
                        command: None,
                    },
                    _ => Self {
                        ok: false,
                        value: None,
                        name: Some("Error"),
                        code: Some(code),
                        message: Some(message),
                        command: None,
                    },
                }
            }
        }
    }
}

#[op2]
#[string]
async fn op_vael_env_exec_command_async(
    state: Rc<RefCell<OpState>>,
    #[string] payload_json: String,
) -> String {
    let outcome = match serde_json::from_str::<WireCommandRequest>(&payload_json) {
        Err(_) => {
            AsyncCommandOutcome::from_result(Err(EnvBindingError::Type("invalid command payload")))
        }
        Ok(req) => match req.into_parts() {
            Err(err) => AsyncCommandOutcome::from_result(Err(err)),
            Ok(PreparedCommand {
                argv,
                raw,
                opts,
                extra_env,
            }) => {
                let worker_base_env = {
                    let guard = state.borrow();
                    guard
                        .try_borrow::<crate::runtime::WorkerEnvStore>()
                        .map(crate::runtime::WorkerEnvStore::vael_command_base_env)
                };
                match spawn_blocking_work(&state, move || {
                    match worker_base_env.as_ref() {
                        Some(base_env) => execute_command_substitution_isolated(
                            &argv, &raw, &opts, base_env, &extra_env,
                        ),
                        None => execute_command_substitution(&argv, &raw, &opts, &extra_env),
                    }
                    .map_err(EnvBindingError::Env)
                }) {
                    Err(err) => AsyncCommandOutcome::from_result(Err(err)),
                    Ok(handle) => match handle.await {
                        Ok(res) => AsyncCommandOutcome::from_result(res),
                        Err(join_err) => AsyncCommandOutcome::from_result(Err(
                            EnvBindingError::Env(StdEnvError::CommandSpawn {
                                reason: format!("worker panicked: {join_err}"),
                            }),
                        )),
                    },
                }
            }
        },
    };
    serde_json::to_string(&outcome).unwrap_or_else(|_| {
        "{\"ok\":false,\"name\":\"Error\",\"code\":\"VAEL_ENV_COMMAND_FAILED\",\"message\":\"failed to serialize command outcome\"}".to_owned()
    })
}

#[op2]
fn op_vael_env_diff_create<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        acquire_diff_slot(state)?;
        let rid = state.resource_table.add(EnvDiffResource {
            diff: RefCell::new(EnvDiff::new()),
        });
        Ok(v8::Integer::new_from_unsigned(scope, rid).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_env_diff_set<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let value = read_strict_string(scope, value, "value must be a string")?;
        validate_key(&key)?;
        validate_value(&value)?;
        let resource = state
            .resource_table
            .get::<EnvDiffResource>(id)
            .map_err(|_| EnvBindingError::Type("invalid EnvDiff handle"))?;
        resource
            .diff
            .borrow_mut()
            .set(key, value)
            .map_err(StdEnvError::from)?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_diff_unset<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        validate_key(&key)?;
        let resource = state
            .resource_table
            .get::<EnvDiffResource>(id)
            .map_err(|_| EnvBindingError::Type("invalid EnvDiff handle"))?;
        resource
            .diff
            .borrow_mut()
            .unset(key)
            .map_err(StdEnvError::from)?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_diff_path_prepend<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
    entry: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let entry = read_strict_string(scope, entry, "entry must be a string")?;
        validate_key(&key)?;
        validate_value(&entry)?;
        let resource = state
            .resource_table
            .get::<EnvDiffResource>(id)
            .map_err(|_| EnvBindingError::Type("invalid EnvDiff handle"))?;
        resource
            .diff
            .borrow_mut()
            .path_prepend(key, entry)
            .map_err(StdEnvError::from)?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_diff_path_append<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
    entry: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let entry = read_strict_string(scope, entry, "entry must be a string")?;
        validate_key(&key)?;
        validate_value(&entry)?;
        let resource = state
            .resource_table
            .get::<EnvDiffResource>(id)
            .map_err(|_| EnvBindingError::Type("invalid EnvDiff handle"))?;
        resource
            .diff
            .borrow_mut()
            .path_append(key, entry)
            .map_err(StdEnvError::from)?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_env_diff_render<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    shell: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let shell_name = read_strict_string(scope, shell, "shell must be a string")?;
        // Unrecognized shell names map to Error with code `VAEL_ENV_INVALID_SHELL`.
        let shell = parse_shell(&shell_name)?;
        let resource = state
            .resource_table
            .get::<EnvDiffResource>(id)
            .map_err(|_| EnvBindingError::Type("invalid EnvDiff handle"))?;
        // `EnvDiff::render` returns `Result` in neotales-env 0.1.
        let rendered = resource
            .diff
            .borrow()
            .render(shell)
            .map_err(StdEnvError::from)?;
        v8_string(scope, &rendered)
    })();
    outcome_value(scope, res)
}

#[op2(fast)]
fn op_vael_env_diff_release(state: &mut OpState, #[smi] id: ResourceId) {
    if state.resource_table.take::<EnvDiffResource>(id).is_ok() {
        release_diff_slot(state);
    }
}

deno_core::extension!(
    vaeljs_env,
    ops = [
        op_vael_env_get,
        op_vael_env_set,
        op_vael_env_has,
        op_vael_env_remove,
        op_vael_env_to_object,
        op_vael_env_merge,
        op_vael_env_union,
        op_vael_env_home,
        op_vael_env_hostname,
        op_vael_env_shell,
        op_vael_env_os,
        op_vael_env_user,
        op_vael_env_path,
        op_vael_env_set_path,
        op_vael_env_split_path,
        op_vael_env_join_path,
        op_vael_env_prepend_path,
        op_vael_env_append_path,
        op_vael_env_has_path,
        op_vael_env_remove_path,
        op_vael_env_replace_path,
        op_vael_env_parse_template,
        op_vael_env_exec_command_sync,
        op_vael_env_exec_command_async,
        op_vael_env_diff_create,
        op_vael_env_diff_set,
        op_vael_env_diff_unset,
        op_vael_env_diff_path_prepend,
        op_vael_env_diff_path_append,
        op_vael_env_diff_render,
        op_vael_env_diff_release,
    ],
    state = |state| {
        state.put(EnvState::capture());
    },
    docs = "Environment, PATH, expansion, and shell diff ops behind `Vael.getBuiltInModule(\"vael:os/env\")`."
);
