//! V8/`deno_core` host ops for `vael:dotenv`.
//!
//! All source-preserving dotenv parsing, document construction, key edits,
//! removal, and serialization live in [`vaeljs_std::dotenv`]. This module
//! validates V8 arguments strictly, stores `DotenvDocument` handles in
//! `ResourceTable` under a per-runtime cap, and returns null-prototype outcome
//! objects to `builtins/dotenv.js`.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use deno_core::{OpState, Resource, ResourceId, op2, v8};
use serde_json::{Value as JsonValue, json};
use vaeljs_std::dotenv::{
    DotenvDocument, DotenvInvalid, DotenvNode, DotenvSpan, parse, parse_document, stringify_pairs,
};

const MAX_DOC_HANDLES: usize = 4_096;
const MAX_DOTENV_CONTENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_DOTENV_TOTAL_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct DotenvHandleCount {
    handles: usize,
    bytes: usize,
}

struct DotenvDocResource {
    doc: RefCell<DotenvDocument>,
    charged_bytes: Cell<usize>,
    budget: Rc<RefCell<DotenvHandleCount>>,
    released: Cell<bool>,
}

impl Drop for DotenvDocResource {
    fn drop(&mut self) {
        if self.released.replace(true) {
            return;
        }
        let bytes = self.charged_bytes.replace(0);
        let mut budget = self.budget.borrow_mut();
        budget.handles = budget.handles.saturating_sub(1);
        budget.bytes = budget.bytes.saturating_sub(bytes);
    }
}

impl Resource for DotenvDocResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::dotenv::DotenvDocument".into()
    }
}

fn budget_handle(state: &mut OpState) -> Rc<RefCell<DotenvHandleCount>> {
    if let Some(existing) = state.try_borrow::<Rc<RefCell<DotenvHandleCount>>>() {
        return Rc::clone(existing);
    }
    let budget = Rc::new(RefCell::new(DotenvHandleCount::default()));
    state.put(Rc::clone(&budget));
    budget
}

fn reserve_budget(resource: &DotenvDocResource, delta: usize) -> Result<(), DotenvBindingError> {
    if delta == 0 {
        return Ok(());
    }
    let mut budget = resource.budget.borrow_mut();
    let Some(total) = budget.bytes.checked_add(delta) else {
        return Err(DotenvBindingError::Range(
            "open DotenvDocument byte budget exceeds limit",
        ));
    };
    if total > MAX_DOTENV_TOTAL_BYTES {
        return Err(DotenvBindingError::Range(
            "open DotenvDocument byte budget exceeds limit",
        ));
    }
    budget.bytes = total;
    Ok(())
}

fn release_reserved(resource: &DotenvDocResource, delta: usize) {
    if delta == 0 {
        return;
    }
    let mut budget = resource.budget.borrow_mut();
    budget.bytes = budget.bytes.saturating_sub(delta);
}

fn commit_doc_mutation(
    resource: &DotenvDocResource,
    reserve: usize,
    mutate: impl FnOnce(&mut DotenvDocument) -> Result<(), DotenvBindingError>,
) -> Result<(), DotenvBindingError> {
    if resource.released.get() {
        return Err(DotenvBindingError::Type("invalid DotenvDocument handle"));
    }
    // Clone overhead is reserved before the snapshot exists. The mutation
    // estimate covers duplicate rewrites and container growth; together they
    // are the conservative peak. Success reconciles to `byte_size()`.
    let clone_overhead = resource.doc.borrow().byte_size();
    let peak = reserve.saturating_add(clone_overhead);
    reserve_budget(resource, peak)?;
    commit_doc_mutation_reserved(resource, peak, mutate)
}

/// Applies `mutate` after `peak` has already been reserved.
///
/// Callers that must clone a source document first reserve source + destination
/// + scratch, then clone, then call this so neither clone precedes the reservation.
fn commit_doc_mutation_reserved(
    resource: &DotenvDocResource,
    peak: usize,
    mutate: impl FnOnce(&mut DotenvDocument) -> Result<(), DotenvBindingError>,
) -> Result<(), DotenvBindingError> {
    if resource.released.get() {
        release_reserved(resource, peak);
        return Err(DotenvBindingError::Type("invalid DotenvDocument handle"));
    }
    let mut doc = resource.doc.borrow_mut();
    let snapshot = doc.clone();
    if let Err(error) = mutate(&mut doc) {
        *doc = snapshot;
        drop(doc);
        release_reserved(resource, peak);
        return Err(error);
    }
    let new_size = doc.byte_size();
    if new_size > MAX_DOTENV_CONTENT_BYTES {
        *doc = snapshot;
        drop(doc);
        release_reserved(resource, peak);
        return Err(DotenvBindingError::Range(
            "dotenv content exceeds the maximum size",
        ));
    }
    release_reserved(resource, peak);
    let old = resource.charged_bytes.get();
    let mut budget = resource.budget.borrow_mut();
    if new_size > old {
        let delta = new_size - old;
        let Some(total) = budget.bytes.checked_add(delta) else {
            drop(budget);
            *doc = snapshot;
            return Err(DotenvBindingError::Range(
                "open DotenvDocument byte budget exceeds limit",
            ));
        };
        if total > MAX_DOTENV_TOTAL_BYTES {
            drop(budget);
            *doc = snapshot;
            return Err(DotenvBindingError::Range(
                "open DotenvDocument byte budget exceeds limit",
            ));
        }
        budget.bytes = total;
    } else {
        budget.bytes = budget.bytes.saturating_sub(old - new_size);
    }
    drop(budget);
    resource.charged_bytes.set(new_size);
    Ok(())
}

#[derive(Debug)]
enum DotenvBindingError {
    Type(&'static str),
    Range(&'static str),
}

fn acquire_doc_slot(state: &mut OpState, bytes: usize) -> Result<(), DotenvBindingError> {
    let budget = budget_handle(state);
    let guard = budget.borrow();
    let handles = guard.handles;
    let used_bytes = guard.bytes;
    drop(guard);
    if handles >= MAX_DOC_HANDLES {
        return Err(DotenvBindingError::Range(
            "open DotenvDocument handle count exceeds limit",
        ));
    }
    let total = used_bytes
        .checked_add(bytes)
        .ok_or(DotenvBindingError::Range(
            "open DotenvDocument byte budget exceeds limit",
        ))?;
    if total > MAX_DOTENV_TOTAL_BYTES {
        return Err(DotenvBindingError::Range(
            "open DotenvDocument byte budget exceeds limit",
        ));
    }
    let budget = budget_handle(state);
    let mut slot = budget.borrow_mut();
    slot.handles = handles + 1;
    slot.bytes = total;
    Ok(())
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
    err: &DotenvBindingError,
) {
    set_bool(scope, object, "ok", false);
    match err {
        DotenvBindingError::Type(msg) => {
            set_string(scope, object, "name", "TypeError");
            set_string(scope, object, "message", msg);
        }
        DotenvBindingError::Range(msg) => {
            set_string(scope, object, "name", "RangeError");
            set_string(scope, object, "message", msg);
        }
    }
}

fn outcome_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<v8::Local<'s, v8::Value>, DotenvBindingError>,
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
    result: Result<(), DotenvBindingError>,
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
) -> Result<v8::Local<'s, v8::Value>, DotenvBindingError> {
    v8::String::new(scope, s)
        .map(Into::into)
        .ok_or(DotenvBindingError::Range(
            "string exceeds V8 maximum length",
        ))
}

fn read_strict_string(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    msg: &'static str,
) -> Result<String, DotenvBindingError> {
    let s = v8::Local::<v8::String>::try_from(value).map_err(|_| DotenvBindingError::Type(msg))?;
    Ok(s.to_rust_string_lossy(scope))
}

fn span_to_json(span: DotenvSpan) -> JsonValue {
    json!({
        "line": span.line,
        "column": span.column,
        "endLine": span.end_line,
        "endColumn": span.end_column,
    })
}

fn node_to_json(node: &DotenvNode) -> JsonValue {
    match node {
        DotenvNode::Blank { span } => json!({
            "kind": "blank",
            "span": span_to_json(*span),
        }),
        DotenvNode::Comment { text, span } => json!({
            "kind": "comment",
            "text": text,
            "span": span_to_json(*span),
        }),
        DotenvNode::Assignment {
            exported,
            key,
            value,
            quote,
            inline_comment,
            span,
        } => json!({
            "kind": "assignment",
            "exported": exported,
            "key": key,
            "value": value,
            "quote": quote.as_str(),
            "inlineComment": inline_comment,
            "span": span_to_json(*span),
        }),
        DotenvNode::Invalid {
            text,
            message,
            span,
        } => json!({
            "kind": "invalid",
            "text": text,
            "message": message,
            "span": span_to_json(*span),
        }),
    }
}

fn invalid_to_json(inv: &DotenvInvalid) -> JsonValue {
    json!({
        "message": inv.message,
        "span": span_to_json(inv.span),
    })
}

#[op2]
fn op_vael_dotenv_parse<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    content: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let content = read_strict_string(scope, content, "content must be a string")?;
        if content.len() > MAX_DOTENV_CONTENT_BYTES {
            return Err(DotenvBindingError::Range(
                "dotenv content exceeds the maximum size",
            ));
        }
        let pairs = parse(&content);
        let json_str = serde_json::to_string(&pairs)
            .map_err(|_| DotenvBindingError::Range("failed to serialize parsed pairs"))?;
        v8_string(scope, &json_str)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_parse_document<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    content: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let content = read_strict_string(scope, content, "content must be a string")?;
        if content.len() > MAX_DOTENV_CONTENT_BYTES {
            return Err(DotenvBindingError::Range(
                "dotenv content exceeds the maximum size",
            ));
        }
        let doc = parse_document(&content);
        let bytes = doc.byte_size();
        if bytes > MAX_DOTENV_CONTENT_BYTES {
            return Err(DotenvBindingError::Range(
                "dotenv content exceeds the maximum size",
            ));
        }
        acquire_doc_slot(state, bytes)?;
        let budget = budget_handle(state);
        let rid = state.resource_table.add(DotenvDocResource {
            doc: RefCell::new(doc),
            charged_bytes: Cell::new(bytes),
            budget,
            released: Cell::new(false),
        });
        Ok(v8::Integer::new_from_unsigned(scope, rid).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_stringify_pairs<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    pairs_json: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let json_str = read_strict_string(scope, pairs_json, "data must be an object")?;
        let pairs: Vec<(String, String)> = serde_json::from_str(&json_str)
            .map_err(|_| DotenvBindingError::Type("invalid data"))?;
        let out = stringify_pairs(&pairs);
        v8_string(scope, &out)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_create<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        acquire_doc_slot(state, 0)?;
        let budget = budget_handle(state);
        let rid = state.resource_table.add(DotenvDocResource {
            doc: RefCell::new(DotenvDocument::new()),
            charged_bytes: Cell::new(0),
            budget,
            released: Cell::new(false),
        });
        Ok(v8::Integer::new_from_unsigned(scope, rid).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_length<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        #[allow(clippy::cast_precision_loss)]
        let len = resource.doc.borrow().len() as f64;
        Ok(v8::Number::new(scope, len).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_source<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let doc = resource.doc.borrow();
        v8_string(scope, doc.source())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_at<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    index: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let num = v8::Local::<v8::Number>::try_from(index)
            .map_err(|_| DotenvBindingError::Type("index must be an integer"))?
            .value();
        if !num.is_finite() || num.fract() != 0.0 {
            return Err(DotenvBindingError::Type("index must be an integer"));
        }
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        if num < 0.0 {
            return Ok(v8::undefined(scope).into());
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let idx = num as usize;
        match resource.doc.borrow().at(idx) {
            Some(node) => {
                let s = node_to_json(&node).to_string();
                v8_string(scope, &s)
            }
            None => Ok(v8::undefined(scope).into()),
        }
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_nodes<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let nodes = resource.doc.borrow().nodes();
        let arr = JsonValue::Array(nodes.iter().map(node_to_json).collect());
        v8_string(scope, &arr.to_string())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_get<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let doc = resource.doc.borrow();
        match doc.get(&key) {
            Some(val) => v8_string(scope, val),
            None => Ok(v8::undefined(scope).into()),
        }
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_has<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let found = resource.doc.borrow().has(&key);
        Ok(v8::Boolean::new(scope, found).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_set<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let value = read_strict_string(scope, value, "value must be a string")?;
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let reserve = resource.doc.borrow().estimate_set_bytes(&key, &value);
        commit_doc_mutation(&resource, reserve, |doc| {
            doc.set(&key, &value).map_err(|_| {
                DotenvBindingError::Type("key must be a valid environment variable name")
            })
        })?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_remove<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let mut removed = false;
        commit_doc_mutation(&resource, 0, |doc| {
            removed = doc.remove(&key);
            Ok(())
        })?;
        Ok(v8::Boolean::new(scope, removed).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_keys<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let keys = resource.doc.borrow().keys();
        let mut elems = Vec::with_capacity(keys.len());
        for k in &keys {
            elems.push(v8_string(scope, k)?);
        }
        Ok(v8::Array::new_with_elements(scope, &elems).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_comments<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let comments = resource.doc.borrow().comments();
        let mut elems = Vec::with_capacity(comments.len());
        for c in &comments {
            elems.push(v8_string(scope, c)?);
        }
        Ok(v8::Array::new_with_elements(scope, &elems).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_add_blank<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        commit_doc_mutation(&resource, 64, |doc| {
            doc.add_blank();
            Ok(())
        })?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_add_comment<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    text: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let text = read_strict_string(scope, text, "text must be a string")?;
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        commit_doc_mutation(&resource, text.len().saturating_add(64), |doc| {
            doc.add_comment(&text);
            Ok(())
        })?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_add_inline_comment<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    text: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let text = read_strict_string(scope, text, "text must be a string")?;
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        commit_doc_mutation(&resource, text.len().saturating_add(64), |doc| {
            doc.add_inline_comment(&text);
            Ok(())
        })?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_add_variable<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let value = read_strict_string(scope, value, "value must be a string")?;
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let reserve = resource.doc.borrow().estimate_append_bytes(&key, &value);
        commit_doc_mutation(&resource, reserve, |doc| {
            doc.add_variable(&key, &value).map_err(|_| {
                DotenvBindingError::Type("key must be a valid environment variable name")
            })
        })?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_add_exported_variable<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    key: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let key = read_strict_string(scope, key, "key must be a string")?;
        let value = read_strict_string(scope, value, "value must be a string")?;
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let reserve = resource.doc.borrow().estimate_append_bytes(&key, &value);
        commit_doc_mutation(&resource, reserve, |doc| {
            doc.add_exported_variable(&key, &value).map_err(|_| {
                DotenvBindingError::Type("key must be a valid environment variable name")
            })
        })?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_merge<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
    #[smi] other_id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let target = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let other = state
            .resource_table
            .get::<DotenvDocResource>(other_id)
            .map_err(|_| DotenvBindingError::Type("other must be a DotenvDocument"))?;
        // Reserve before either clone. Peak is the source snapshot (same-handle
        // or a detached other document) + the destination rollback clone taken
        // inside `commit_doc_mutation_reserved` + in-place growth. `merge`
        // borrows the snapshot and allocates no pair vector on top of that.
        let peak = if id == other_id {
            let doc = target.doc.borrow();
            let bytes = doc.byte_size();
            bytes
                .saturating_mul(2)
                .saturating_add(doc.estimate_merge_bytes(&doc))
        } else {
            let dst = target.doc.borrow();
            let src = other.doc.borrow();
            dst.byte_size()
                .saturating_add(src.byte_size())
                .saturating_add(dst.estimate_merge_bytes(&src))
        };
        reserve_budget(&target, peak)?;
        let snapshot = other.doc.borrow().clone();
        commit_doc_mutation_reserved(&target, peak, |doc| {
            doc.merge(&snapshot);
            Ok(())
        })?;
        Ok(())
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_first_invalid<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        match resource.doc.borrow().first_invalid() {
            Some(inv) => v8_string(scope, &invalid_to_json(&inv).to_string()),
            None => Ok(v8::undefined(scope).into()),
        }
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_to_pairs<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let pairs = resource.doc.borrow().to_pairs();
        let json_str = serde_json::to_string(&pairs)
            .map_err(|_| DotenvBindingError::Range("failed to serialize pairs"))?;
        v8_string(scope, &json_str)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_to_string<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let text = resource.doc.borrow().to_string();
        v8_string(scope, &text)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_dotenv_doc_to_exports<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let resource = state
            .resource_table
            .get::<DotenvDocResource>(id)
            .map_err(|_| DotenvBindingError::Type("invalid DotenvDocument handle"))?;
        let text = resource.doc.borrow().to_exports();
        v8_string(scope, &text)
    })();
    outcome_value(scope, res)
}

#[op2(fast)]
fn op_vael_dotenv_doc_release(state: &mut OpState, #[smi] id: ResourceId) {
    // Drop releases exactly `charged_bytes` and zeroes it, so a second close
    // cannot subtract the charge again.
    let _ = state.resource_table.take::<DotenvDocResource>(id);
}

deno_core::extension!(
    vaeljs_dotenv,
    ops = [
        op_vael_dotenv_parse,
        op_vael_dotenv_parse_document,
        op_vael_dotenv_stringify_pairs,
        op_vael_dotenv_doc_create,
        op_vael_dotenv_doc_length,
        op_vael_dotenv_doc_source,
        op_vael_dotenv_doc_at,
        op_vael_dotenv_doc_nodes,
        op_vael_dotenv_doc_get,
        op_vael_dotenv_doc_has,
        op_vael_dotenv_doc_set,
        op_vael_dotenv_doc_remove,
        op_vael_dotenv_doc_keys,
        op_vael_dotenv_doc_comments,
        op_vael_dotenv_doc_add_blank,
        op_vael_dotenv_doc_add_comment,
        op_vael_dotenv_doc_add_inline_comment,
        op_vael_dotenv_doc_add_variable,
        op_vael_dotenv_doc_add_exported_variable,
        op_vael_dotenv_doc_merge,
        op_vael_dotenv_doc_first_invalid,
        op_vael_dotenv_doc_to_pairs,
        op_vael_dotenv_doc_to_string,
        op_vael_dotenv_doc_to_exports,
        op_vael_dotenv_doc_release,
    ],
    docs = "Pure dotenv parsing, document editing, and serialization ops behind `Vael.getBuiltInModule(\"vael:dotenv\")`."
);
