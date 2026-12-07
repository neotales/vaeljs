//! V8/`deno_core` host ops for `vael:dotenv`.
//!
//! All source-preserving dotenv parsing, document construction, key edits,
//! removal, and serialization live in [`vaeljs_std::dotenv`]. This module
//! validates V8 arguments strictly, stores `DotenvDocument` handles in
//! `ResourceTable` under a per-runtime cap, and returns null-prototype outcome
//! objects to `builtins/dotenv.js`.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;

use deno_core::{OpState, Resource, ResourceId, op2, v8};
use serde_json::{Value as JsonValue, json};
use vaeljs_std::dotenv::{
    DotenvDocument, DotenvInvalid, DotenvNode, DotenvSpan, parse, parse_document, stringify_pairs,
};

const MAX_DOC_HANDLES: usize = 4_096;

#[derive(Default)]
struct DotenvHandleCount(usize);

struct DotenvDocResource {
    doc: RefCell<DotenvDocument>,
}

impl Resource for DotenvDocResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::dotenv::DotenvDocument".into()
    }
}

#[derive(Debug)]
enum DotenvBindingError {
    Type(&'static str),
    Range(&'static str),
}

fn acquire_doc_slot(state: &mut OpState) -> Result<(), DotenvBindingError> {
    let count = if let Some(c) = state.try_borrow::<DotenvHandleCount>() {
        c.0
    } else {
        state.put(DotenvHandleCount::default());
        0
    };
    if count >= MAX_DOC_HANDLES {
        return Err(DotenvBindingError::Range(
            "open DotenvDocument handle count exceeds limit",
        ));
    }
    state.borrow_mut::<DotenvHandleCount>().0 = count + 1;
    Ok(())
}

fn release_doc_slot(state: &mut OpState) {
    if let Some(c) = state.try_borrow_mut::<DotenvHandleCount>() {
        c.0 = c.0.saturating_sub(1);
    }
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
        let doc = parse_document(&content);
        acquire_doc_slot(state)?;
        let rid = state.resource_table.add(DotenvDocResource {
            doc: RefCell::new(doc),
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
        acquire_doc_slot(state)?;
        let rid = state.resource_table.add(DotenvDocResource {
            doc: RefCell::new(DotenvDocument::new()),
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
        resource.doc.borrow_mut().set(&key, &value);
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
        let removed = resource.doc.borrow_mut().remove(&key);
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
        resource.doc.borrow_mut().add_blank();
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
        resource.doc.borrow_mut().add_comment(&text);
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
        resource.doc.borrow_mut().add_inline_comment(&text);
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
        resource.doc.borrow_mut().add_variable(&key, &value);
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
        resource
            .doc
            .borrow_mut()
            .add_exported_variable(&key, &value);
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
        if id == other_id {
            let snapshot = other.doc.borrow().clone();
            target.doc.borrow_mut().merge(&snapshot);
        } else {
            let other_ref = other.doc.borrow();
            target.doc.borrow_mut().merge(&other_ref);
        }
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
    if state.resource_table.take::<DotenvDocResource>(id).is_ok() {
        release_doc_slot(state);
    }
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
