//! V8/`deno_core` host ops for `vael:html`.
//!
//! All HTML5 parsing, CSS selector querying, DOM traversal, `dataset`
//! conversion, URL resolution, and bounded mutation live in
//! [`vaeljs_std::html`]. This module validates V8 arguments strictly,
//! manages per-runtime [`HtmlStore`] document/element handles in `OpState`,
//! and returns null-prototype outcome objects to `builtins/html.js`.

#![forbid(unsafe_code)]

use deno_core::{OpState, op2, v8};
use vaeljs_std::html::{
    DEFAULT_MAX_HTML_BYTES, DocId, HtmlError, HtmlStore, MAX_ALLOWED_HTML_BYTES, NodeId,
    ParseOptions,
};

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

#[derive(Default)]
struct HtmlState(HtmlStore);

#[derive(Debug)]
enum BindingError {
    Type(&'static str),
    InvalidOption(&'static str),
    Html(HtmlError),
}

impl From<HtmlError> for BindingError {
    fn from(err: HtmlError) -> Self {
        Self::Html(err)
    }
}

fn with_store<R>(
    state: &mut OpState,
    f: impl FnOnce(&mut HtmlStore) -> Result<R, BindingError>,
) -> Result<R, BindingError> {
    if !state.has::<HtmlState>() {
        state.put(HtmlState::default());
    }
    let html_state = state.borrow_mut::<HtmlState>();
    f(&mut html_state.0)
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
    err: &BindingError,
) {
    set_bool(scope, object, "ok", false);
    match err {
        BindingError::Type(msg) => {
            set_string(scope, object, "name", "TypeError");
            set_string(scope, object, "message", msg);
        }
        BindingError::InvalidOption(msg) => {
            set_string(scope, object, "name", "HtmlError");
            set_string(scope, object, "code", "VAEL_HTML_INVALID_OPTION");
            set_string(scope, object, "message", msg);
        }
        BindingError::Html(html_err) => {
            set_string(scope, object, "name", "HtmlError");
            set_string(scope, object, "code", html_err.code().as_str());
            set_string(scope, object, "message", &html_err.to_string());
        }
    }
}

fn outcome_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<v8::Local<'s, v8::Value>, BindingError>,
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
    result: Result<(), BindingError>,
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
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    v8::String::new(scope, s)
        .map(Into::into)
        .ok_or(BindingError::Html(HtmlError::TooLarge {
            bytes: s.len(),
            limit: MAX_ALLOWED_HTML_BYTES,
        }))
}

fn v8_opt_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    s: Option<String>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    match s {
        Some(text) => v8_string(scope, &text),
        None => Ok(v8::null(scope).into()),
    }
}

#[allow(clippy::cast_precision_loss)]
fn v8_opt_node_id<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    id: Option<NodeId>,
) -> v8::Local<'s, v8::Value> {
    match id {
        Some(n) => v8::Number::new(scope, n as f64).into(),
        None => v8::null(scope).into(),
    }
}

#[allow(clippy::cast_precision_loss)]
fn v8_node_id_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    ids: &[NodeId],
) -> v8::Local<'s, v8::Value> {
    let elems: Vec<v8::Local<'s, v8::Value>> = ids
        .iter()
        .map(|&id| v8::Number::new(scope, id as f64).into())
        .collect();
    v8::Array::new_with_elements(scope, &elems).into()
}

fn v8_string_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    items: &[String],
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let mut elems = Vec::with_capacity(items.len());
    for item in items {
        elems.push(v8_string(scope, item)?);
    }
    Ok(v8::Array::new_with_elements(scope, &elems).into())
}

fn read_strict_string(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    msg: &'static str,
) -> Result<String, BindingError> {
    if !value.is_string() {
        return Err(BindingError::Type(msg));
    }
    let s = v8::Local::<v8::String>::try_from(value).map_err(|_| BindingError::Type(msg))?;
    Ok(s.to_rust_string_lossy(scope))
}

fn read_html_string(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    limit: usize,
) -> Result<String, BindingError> {
    if !value.is_string() {
        return Err(BindingError::Type("html must be a string"));
    }
    let s = v8::Local::<v8::String>::try_from(value)
        .map_err(|_| BindingError::Type("html must be a string"))?;
    let bytes = s.utf8_length(scope);
    if bytes > limit {
        return Err(BindingError::Html(HtmlError::TooLarge { bytes, limit }));
    }
    Ok(s.to_rust_string_lossy(scope))
}

fn ensure_doc_live(state: &mut OpState, id: DocId) -> Result<(), BindingError> {
    if with_store(state, |store| Ok(store.is_disposed(id)))? {
        return Err(BindingError::Html(HtmlError::Disposed));
    }
    Ok(())
}

fn read_handle_id(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    msg: &'static str,
) -> Result<u64, BindingError> {
    if !value.is_number() {
        return Err(BindingError::Type(msg));
    }
    let n = value.number_value(scope).ok_or(BindingError::Type(msg))?;
    if !n.is_finite() || n.fract() != 0.0 || n < 1.0 || n > MAX_SAFE_INTEGER_F64 {
        return Err(BindingError::Type(msg));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(n as u64)
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let probe = v8::Object::new(scope);
    probe
        .get_prototype(scope)
        .ok_or(BindingError::Type("options must be a plain object"))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    desc: v8::Local<'s, v8::Object>,
    field: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, BindingError> {
    let key = v8::String::new(scope, field)
        .ok_or(BindingError::Type("options must be a plain object"))?;
    let has = desc.has_own_property(scope, key.into()).unwrap_or(false);
    if !has {
        return Ok(None);
    }
    Ok(desc.get(scope, key.into()))
}

fn own_descriptor_bool(
    scope: &v8::PinScope<'_, '_>,
    desc: v8::Local<'_, v8::Object>,
    field: &str,
) -> Result<bool, BindingError> {
    let Some(val) = own_descriptor_field(scope, desc, field)? else {
        return Ok(false);
    };
    Ok(val.boolean_value(scope))
}

fn parse_options_v8<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    if value.is_undefined() {
        return Ok(());
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(BindingError::Type("options must be a plain object"));
    }
    let Ok(obj) = v8::Local::<v8::Object>::try_from(value) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    let Some(proto) = obj.get_prototype(scope) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    if !proto.is_null() && proto != plain_object_prototype(scope)? {
        return Err(BindingError::Type("options must be a plain object"));
    }
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = obj.get_own_property_names(scope, args) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    for i in 0..names.length() {
        let Some(name_val) = names.get_index(scope, i) else {
            return Err(BindingError::Type("options must be a plain object"));
        };
        if name_val.is_symbol() {
            return Err(BindingError::Type(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_val) else {
            return Err(BindingError::Type("options must be a plain object"));
        };
        let Some(desc_val) = obj.get_own_property_descriptor(scope, name) else {
            return Err(BindingError::Type("options must be a plain object"));
        };
        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
            return Err(BindingError::Type("options must be a plain object"));
        };
        if !own_descriptor_bool(scope, desc, "enumerable")? {
            return Err(BindingError::Type(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, desc, "get")?.is_some()
            || own_descriptor_field(scope, desc, "set")?.is_some()
        {
            return Err(BindingError::Type(
                "options must not contain accessor properties",
            ));
        }
        let field_val = own_descriptor_field(scope, desc, "value")?
            .unwrap_or_else(|| v8::undefined(scope).into());
        let key = name.to_rust_string_lossy(scope);
        on_field(scope, &key, field_val)?;
    }
    Ok(())
}

fn read_parse_options(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<ParseOptions, BindingError> {
    let mut opts = ParseOptions::default();
    parse_options_v8(scope, value, |scope, key, field| match key {
        "baseUrl" => {
            if field.is_undefined() {
                return Ok(());
            }
            if !field.is_string() {
                return Err(BindingError::Type("options.baseUrl must be a string"));
            }
            let s = v8::Local::<v8::String>::try_from(field)
                .map_err(|_| BindingError::Type("options.baseUrl must be a string"))?;
            opts.base_url = Some(s.to_rust_string_lossy(scope));
            Ok(())
        }
        "maxBytes" => {
            if field.is_undefined() {
                return Ok(());
            }
            if !field.is_number() {
                return Err(BindingError::Type("options.maxBytes must be a number"));
            }
            let n = field
                .number_value(scope)
                .ok_or(BindingError::Type("options.maxBytes must be a number"))?;
            if !n.is_finite() || n.fract() != 0.0 || n <= 0.0 {
                return Err(BindingError::InvalidOption(
                    "maxBytes must be a positive integer",
                ));
            }
            #[allow(clippy::cast_precision_loss)]
            if n > MAX_ALLOWED_HTML_BYTES as f64 {
                return Err(BindingError::InvalidOption(
                    "maxBytes exceeds MAX_ALLOWED_HTML_BYTES (64 MiB)",
                ));
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                opts.max_bytes = Some(n as usize);
            }
            Ok(())
        }
        "maxNodes" => {
            opts.max_nodes = read_positive_usize(
                scope,
                field,
                "maxNodes",
                vaeljs_std::html::MAX_ALLOWED_HTML_NODES,
                "maxNodes exceeds MAX_ALLOWED_HTML_NODES (8000000)",
            )?;
            Ok(())
        }
        "maxDepth" => {
            opts.max_depth = read_positive_usize(
                scope,
                field,
                "maxDepth",
                vaeljs_std::html::MAX_ALLOWED_HTML_DEPTH,
                "maxDepth exceeds MAX_ALLOWED_HTML_DEPTH (4096)",
            )?;
            Ok(())
        }
        "maxQueryResults" => {
            opts.max_query_results = read_positive_usize(
                scope,
                field,
                "maxQueryResults",
                vaeljs_std::html::MAX_QUERY_RESULTS,
                "maxQueryResults exceeds MAX_QUERY_RESULTS (1000000)",
            )?;
            Ok(())
        }
        _ => Err(BindingError::Type("unknown option in ParseOptions")),
    })?;
    Ok(opts)
}

fn read_positive_usize(
    scope: &v8::PinScope<'_, '_>,
    field: v8::Local<'_, v8::Value>,
    name: &str,
    ceiling: usize,
    ceiling_msg: &'static str,
) -> Result<Option<usize>, BindingError> {
    if field.is_undefined() {
        return Ok(None);
    }
    if !field.is_number() {
        return Err(BindingError::Type("options value must be a number"));
    }
    let n = field
        .number_value(scope)
        .ok_or(BindingError::Type("options value must be a number"))?;
    if !n.is_finite() || n.fract() != 0.0 || n <= 0.0 {
        return Err(BindingError::InvalidOption(
            "parse option must be a positive integer",
        ));
    }
    let _ = name;
    #[allow(clippy::cast_precision_loss)]
    if n > ceiling as f64 {
        return Err(BindingError::InvalidOption(ceiling_msg));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Some(n as usize))
}

fn parse_into_store(
    store: &mut HtmlStore,
    html: &str,
    opts: &ParseOptions,
    is_fragment: bool,
) -> Result<DocId, HtmlError> {
    if is_fragment {
        store.parse_fragment(html, opts.clone())
    } else {
        store.parse(html, opts.clone())
    }
}

#[allow(clippy::cast_precision_loss)]
fn parse_impl<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    html_val: v8::Local<'s, v8::Value>,
    opts_val: v8::Local<'s, v8::Value>,
    is_fragment: bool,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let opts = read_parse_options(scope, opts_val)?;
        let limit = opts.max_bytes.unwrap_or(DEFAULT_MAX_HTML_BYTES);
        let html = read_html_string(scope, html_val, limit)?;
        let doc_id = with_store(state, |store| {
            parse_into_store(store, &html, &opts, is_fragment).map_err(Into::into)
        })?;
        Ok(v8::Number::new(scope, doc_id as f64).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_parse<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    html: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    parse_impl(state, scope, html, options, false)
}

#[op2]
fn op_vael_html_parse_fragment<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    html: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    parse_impl(state, scope, html, options, true)
}

#[op2(fast)]
fn op_vael_html_doc_dispose(state: &mut OpState, doc_id: f64) {
    if doc_id.is_finite() && doc_id.fract() == 0.0 && (1.0..=MAX_SAFE_INTEGER_F64).contains(&doc_id)
    {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let id: DocId = doc_id as u64;
        let _ = with_store(state, |store| {
            store.dispose(id);
            Ok(())
        });
    }
}

#[op2(fast)]
fn op_vael_html_doc_is_disposed(state: &mut OpState, doc_id: f64) -> bool {
    if !doc_id.is_finite()
        || doc_id.fract() != 0.0
        || !(1.0..=MAX_SAFE_INTEGER_F64).contains(&doc_id)
    {
        return false;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let id: DocId = doc_id as u64;
    state
        .try_borrow::<HtmlState>()
        .is_some_and(|s| s.0.is_disposed(id))
}

#[op2]
fn op_vael_html_doc_title<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        let text = with_store(state, |store| Ok(store.title(id)?))?;
        v8_string(scope, &text)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_head<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        let node = with_store(state, |store| Ok(store.head(id)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_body<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        let node = with_store(state, |store| Ok(store.body(id)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_document_element<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        let node = with_store(state, |store| Ok(store.document_element(id)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_base_uri<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        let uri = with_store(state, |store| Ok(store.base_uri(id)?))?;
        v8_opt_string(scope, uri)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_outer_html<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        let html = with_store(state, |store| Ok(store.doc_outer_html(id)?))?;
        v8_string(scope, &html)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_text_content<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        let text = with_store(state, |store| Ok(store.doc_text_content(id)?))?;
        v8_string(scope, &text)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_query_selector<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    selector: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        ensure_doc_live(state, id)?;
        let sel = read_strict_string(scope, selector, "selector must be a string")?;
        let node = with_store(state, |store| Ok(store.query_selector(id, None, &sel)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_query_selector_all<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    selector: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        ensure_doc_live(state, id)?;
        let sel = read_strict_string(scope, selector, "selector must be a string")?;
        let nodes = with_store(state, |store| Ok(store.query_selector_all(id, None, &sel)?))?;
        Ok(v8_node_id_array(scope, &nodes))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_get_element_by_id<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    elem_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        ensure_doc_live(state, id)?;
        let target_id = read_strict_string(scope, elem_id, "id must be a string")?;
        let node = with_store(state, |store| Ok(store.get_element_by_id(id, &target_id)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_get_elements_by_tag_name<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    tag_name: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        ensure_doc_live(state, id)?;
        let tag = read_strict_string(scope, tag_name, "tagName must be a string")?;
        let nodes = with_store(state, |store| {
            Ok(store.get_elements_by_tag_name(id, None, &tag)?)
        })?;
        Ok(v8_node_id_array(scope, &nodes))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_doc_get_elements_by_class_name<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    class_names: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let id = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
        ensure_doc_live(state, id)?;
        let names = read_strict_string(scope, class_names, "classNames must be a string")?;
        let nodes = with_store(state, |store| {
            Ok(store.get_elements_by_class_name(id, None, &names)?)
        })?;
        Ok(v8_node_id_array(scope, &nodes))
    })();
    outcome_value(scope, res)
}

fn read_el_ids(
    state: &mut OpState,
    scope: &mut v8::PinScope<'_, '_>,
    doc_id: v8::Local<'_, v8::Value>,
    node_id: v8::Local<'_, v8::Value>,
) -> Result<(DocId, NodeId), BindingError> {
    let d = read_handle_id(scope, doc_id, "invalid HtmlDocument handle")?;
    let n = read_handle_id(scope, node_id, "invalid HtmlElement handle")?;
    if with_store(state, |store| Ok(store.is_disposed(d)))? {
        return Err(BindingError::Html(HtmlError::Disposed));
    }
    Ok((d, n))
}

#[op2]
fn op_vael_html_el_tag_name<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = with_store(state, |store| Ok(store.tag_name(d, n)?))?;
        v8_string(scope, &val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_local_name<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = with_store(state, |store| Ok(store.local_name(d, n)?))?;
        v8_string(scope, &val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_id<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = with_store(state, |store| Ok(store.id(d, n)?))?;
        v8_string(scope, &val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_set_id<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = read_strict_string(scope, value, "id must be a string")?;
        with_store(state, |store| Ok(store.set_id(d, n, &val)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_class_name<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = with_store(state, |store| Ok(store.class_name(d, n)?))?;
        v8_string(scope, &val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_set_class_name<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = read_strict_string(scope, value, "className must be a string")?;
        with_store(state, |store| Ok(store.set_class_name(d, n, &val)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_dataset<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let entries = with_store(state, |store| Ok(store.dataset(d, n)?))?;
        let mut elems = Vec::with_capacity(entries.len() * 2);
        for (k, v) in &entries {
            elems.push(v8_string(scope, k)?);
            elems.push(v8_string(scope, v)?);
        }
        Ok(v8::Array::new_with_elements(scope, &elems).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_text_content<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = with_store(state, |store| Ok(store.text_content(d, n)?))?;
        v8_string(scope, &val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_own_text<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = with_store(state, |store| Ok(store.own_text(d, n)?))?;
        v8_string(scope, &val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_inner_html<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = with_store(state, |store| Ok(store.inner_html(d, n)?))?;
        v8_string(scope, &val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_outer_html<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let val = with_store(state, |store| Ok(store.outer_html(d, n)?))?;
        v8_string(scope, &val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_parent_element<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let node = with_store(state, |store| Ok(store.parent_element(d, n)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_children<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let nodes = with_store(state, |store| Ok(store.children(d, n)?))?;
        Ok(v8_node_id_array(scope, &nodes))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_first_element_child<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let node = with_store(state, |store| Ok(store.first_element_child(d, n)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_last_element_child<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let node = with_store(state, |store| Ok(store.last_element_child(d, n)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_next_element_sibling<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let node = with_store(state, |store| Ok(store.next_element_sibling(d, n)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_previous_element_sibling<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let node = with_store(state, |store| Ok(store.previous_element_sibling(d, n)?))?;
        Ok(v8_opt_node_id(scope, node))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_get_attribute<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    name: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let attr = read_strict_string(scope, name, "attribute name must be a string")?;
        let val = with_store(state, |store| Ok(store.get_attribute(d, n, &attr)?))?;
        v8_opt_string(scope, val)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_set_attribute<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    name: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let attr = read_strict_string(scope, name, "attribute name must be a string")?;
        let val = read_strict_string(scope, value, "attribute value must be a string")?;
        with_store(state, |store| Ok(store.set_attribute(d, n, &attr, &val)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_remove_attribute<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    name: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let attr = read_strict_string(scope, name, "attribute name must be a string")?;
        with_store(state, |store| Ok(store.remove_attribute(d, n, &attr)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_has_attribute<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    name: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let attr = read_strict_string(scope, name, "attribute name must be a string")?;
        let has = with_store(state, |store| Ok(store.has_attribute(d, n, &attr)?))?;
        Ok(v8::Boolean::new(scope, has).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_get_attribute_names<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let names = with_store(state, |store| Ok(store.get_attribute_names(d, n)?))?;
        v8_string_array(scope, &names)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_resolve_url<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    attr: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let attr_opt = if attr.is_undefined() {
            None
        } else {
            Some(read_strict_string(
                scope,
                attr,
                "attribute name must be a string",
            )?)
        };
        let resolved = with_store(state, |store| {
            Ok(store.resolve_url(d, n, attr_opt.as_deref())?)
        })?;
        v8_opt_string(scope, resolved)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_query_selector<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    selector: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let sel = read_strict_string(scope, selector, "selector must be a string")?;
        let found = with_store(state, |store| Ok(store.query_selector(d, Some(n), &sel)?))?;
        Ok(v8_opt_node_id(scope, found))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_query_selector_all<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    selector: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let sel = read_strict_string(scope, selector, "selector must be a string")?;
        let nodes = with_store(state, |store| {
            Ok(store.query_selector_all(d, Some(n), &sel)?)
        })?;
        Ok(v8_node_id_array(scope, &nodes))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_get_elements_by_tag_name<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    tag_name: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let tag = read_strict_string(scope, tag_name, "tagName must be a string")?;
        let nodes = with_store(state, |store| {
            Ok(store.get_elements_by_tag_name(d, Some(n), &tag)?)
        })?;
        Ok(v8_node_id_array(scope, &nodes))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_get_elements_by_class_name<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    class_names: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let names = read_strict_string(scope, class_names, "classNames must be a string")?;
        let nodes = with_store(state, |store| {
            Ok(store.get_elements_by_class_name(d, Some(n), &names)?)
        })?;
        Ok(v8_node_id_array(scope, &nodes))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_closest<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    selector: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let sel = read_strict_string(scope, selector, "selector must be a string")?;
        let found = with_store(state, |store| Ok(store.closest(d, n, &sel)?))?;
        Ok(v8_opt_node_id(scope, found))
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_matches<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    selector: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let sel = read_strict_string(scope, selector, "selector must be a string")?;
        let matched = with_store(state, |store| Ok(store.matches(d, n, &sel)?))?;
        Ok(v8::Boolean::new(scope, matched).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_remove<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        with_store(state, |store| Ok(store.remove(d, n)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_replace_with<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    html: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        with_store(state, |store| Ok(store.require_live(d, n)?))?;
        let frag = read_html_string(scope, html, MAX_ALLOWED_HTML_BYTES)?;
        with_store(state, |store| Ok(store.replace_with(d, n, &frag)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_append<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    html: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        with_store(state, |store| Ok(store.require_live(d, n)?))?;
        let frag = read_html_string(scope, html, MAX_ALLOWED_HTML_BYTES)?;
        with_store(state, |store| Ok(store.append(d, n, &frag)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_append_text<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    text: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        with_store(state, |store| Ok(store.require_live(d, n)?))?;
        let text = read_html_string(scope, text, MAX_ALLOWED_HTML_BYTES)?;
        with_store(state, |store| Ok(store.append_text(d, n, &text)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_prepend_text<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    text: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        with_store(state, |store| Ok(store.require_live(d, n)?))?;
        let text = read_html_string(scope, text, MAX_ALLOWED_HTML_BYTES)?;
        with_store(state, |store| Ok(store.prepend_text(d, n, &text)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_set_text_content<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    text: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        with_store(state, |store| Ok(store.require_live(d, n)?))?;
        let text = read_html_string(scope, text, MAX_ALLOWED_HTML_BYTES)?;
        with_store(state, |store| Ok(store.set_text_content(d, n, &text)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_el_resolve_safe_url<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    attr: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let attr_opt = if attr.is_undefined() {
            None
        } else {
            Some(read_strict_string(
                scope,
                attr,
                "attribute name must be a string",
            )?)
        };
        let resolved = with_store(state, |store| {
            Ok(store.resolve_safe_url(d, n, attr_opt.as_deref())?)
        })?;
        v8_opt_string(scope, resolved)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_el_prepend<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    html: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        with_store(state, |store| Ok(store.require_live(d, n)?))?;
        let frag = read_html_string(scope, html, MAX_ALLOWED_HTML_BYTES)?;
        with_store(state, |store| Ok(store.prepend(d, n, &frag)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_class_list<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let tokens = with_store(state, |store| Ok(store.class_list(d, n)?))?;
        v8_string_array(scope, &tokens)
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_class_list_contains<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    token: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let tok = read_strict_string(scope, token, "token must be a string")?;
        let contains = with_store(state, |store| Ok(store.class_list_contains(d, n, &tok)?))?;
        Ok(v8::Boolean::new(scope, contains).into())
    })();
    outcome_value(scope, res)
}

fn read_budgeted_token(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    budget: &mut usize,
    msg: &'static str,
) -> Result<String, BindingError> {
    if !value.is_string() {
        return Err(BindingError::Type(msg));
    }
    let s = v8::Local::<v8::String>::try_from(value).map_err(|_| BindingError::Type(msg))?;
    let len = s.utf8_length(scope);
    let next = budget.saturating_add(len);
    if next > 1_048_576 {
        return Err(BindingError::Html(HtmlError::TooLarge {
            bytes: next,
            limit: 1_048_576,
        }));
    }
    *budget = next;
    Ok(s.to_rust_string_lossy(scope))
}

fn read_token_vec(
    scope: &mut v8::PinScope<'_, '_>,
    tokens_val: v8::Local<'_, v8::Value>,
) -> Result<Vec<String>, BindingError> {
    if !tokens_val.is_array() {
        return Err(BindingError::Type("tokens must be an array of strings"));
    }
    let arr = v8::Local::<v8::Array>::try_from(tokens_val)
        .map_err(|_| BindingError::Type("tokens must be an array of strings"))?;
    let len = arr.length() as usize;
    if len > 4_096 {
        return Err(BindingError::Html(HtmlError::TooLarge {
            bytes: len,
            limit: 4_096,
        }));
    }
    let mut tokens = Vec::with_capacity(len.min(1024));
    let mut bytes = 0usize;
    for i in 0..arr.length() {
        if tokens.len() >= 4_096 {
            return Err(BindingError::Html(HtmlError::TooLarge {
                bytes: tokens.len().saturating_add(1),
                limit: 4_096,
            }));
        }
        let item = arr
            .get_index(scope, i)
            .ok_or(BindingError::Type("classList tokens must be strings"))?;
        if !item.is_string() {
            return Err(BindingError::Type("classList tokens must be strings"));
        }
        let s = v8::Local::<v8::String>::try_from(item)
            .map_err(|_| BindingError::Type("classList tokens must be strings"))?;
        let len = s.utf8_length(scope);
        let next = bytes.saturating_add(len);
        if next > 1_048_576 {
            return Err(BindingError::Html(HtmlError::TooLarge {
                bytes: next,
                limit: 1_048_576,
            }));
        }
        bytes = next;
        tokens.push(s.to_rust_string_lossy(scope));
    }
    Ok(tokens)
}

#[op2]
fn op_vael_html_class_list_add<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    tokens: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let owned = read_token_vec(scope, tokens)?;
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        with_store(state, |store| Ok(store.class_list_add(d, n, &refs)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_class_list_remove<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    tokens: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let owned = read_token_vec(scope, tokens)?;
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        with_store(state, |store| Ok(store.class_list_remove(d, n, &refs)?))
    })();
    outcome_unit(scope, res)
}

#[op2]
fn op_vael_html_class_list_toggle<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    token: v8::Local<'s, v8::Value>,
    force: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let mut budget = 0usize;
        let tok = read_budgeted_token(scope, token, &mut budget, "token must be a string")?;
        let force_opt = if force.is_undefined() {
            None
        } else if force.is_boolean() {
            Some(force.boolean_value(scope))
        } else {
            return Err(BindingError::Type("force must be a boolean"));
        };
        let present = with_store(state, |store| {
            Ok(store.class_list_toggle(d, n, &tok, force_opt)?)
        })?;
        Ok(v8::Boolean::new(scope, present).into())
    })();
    outcome_value(scope, res)
}

#[op2]
fn op_vael_html_class_list_replace<'s>(
    state: &mut OpState,
    scope: &mut v8::PinScope<'s, '_>,
    doc_id: v8::Local<'s, v8::Value>,
    node_id: v8::Local<'s, v8::Value>,
    old_token: v8::Local<'s, v8::Value>,
    new_token: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let res = (|| {
        let (d, n) = read_el_ids(state, scope, doc_id, node_id)?;
        let mut budget = 0usize;
        let old_tok =
            read_budgeted_token(scope, old_token, &mut budget, "oldToken must be a string")?;
        let new_tok =
            read_budgeted_token(scope, new_token, &mut budget, "newToken must be a string")?;
        let replaced = with_store(state, |store| {
            Ok(store.class_list_replace(d, n, &old_tok, &new_tok)?)
        })?;
        Ok(v8::Boolean::new(scope, replaced).into())
    })();
    outcome_value(scope, res)
}

deno_core::extension!(
    vaeljs_html,
    ops = [
        op_vael_html_parse,
        op_vael_html_parse_fragment,
        op_vael_html_doc_dispose,
        op_vael_html_doc_is_disposed,
        op_vael_html_doc_title,
        op_vael_html_doc_head,
        op_vael_html_doc_body,
        op_vael_html_doc_document_element,
        op_vael_html_doc_base_uri,
        op_vael_html_doc_outer_html,
        op_vael_html_doc_text_content,
        op_vael_html_doc_query_selector,
        op_vael_html_doc_query_selector_all,
        op_vael_html_doc_get_element_by_id,
        op_vael_html_doc_get_elements_by_tag_name,
        op_vael_html_doc_get_elements_by_class_name,
        op_vael_html_el_tag_name,
        op_vael_html_el_local_name,
        op_vael_html_el_id,
        op_vael_html_el_set_id,
        op_vael_html_el_class_name,
        op_vael_html_el_set_class_name,
        op_vael_html_el_dataset,
        op_vael_html_el_text_content,
        op_vael_html_el_own_text,
        op_vael_html_el_inner_html,
        op_vael_html_el_outer_html,
        op_vael_html_el_parent_element,
        op_vael_html_el_children,
        op_vael_html_el_first_element_child,
        op_vael_html_el_last_element_child,
        op_vael_html_el_next_element_sibling,
        op_vael_html_el_previous_element_sibling,
        op_vael_html_el_get_attribute,
        op_vael_html_el_set_attribute,
        op_vael_html_el_remove_attribute,
        op_vael_html_el_has_attribute,
        op_vael_html_el_get_attribute_names,
        op_vael_html_el_resolve_url,
        op_vael_html_el_query_selector,
        op_vael_html_el_query_selector_all,
        op_vael_html_el_get_elements_by_tag_name,
        op_vael_html_el_get_elements_by_class_name,
        op_vael_html_el_closest,
        op_vael_html_el_matches,
        op_vael_html_el_remove,
        op_vael_html_el_replace_with,
        op_vael_html_el_append,
        op_vael_html_el_prepend,
        op_vael_html_el_append_text,
        op_vael_html_el_prepend_text,
        op_vael_html_el_set_text_content,
        op_vael_html_el_resolve_safe_url,
        op_vael_html_class_list,
        op_vael_html_class_list_contains,
        op_vael_html_class_list_add,
        op_vael_html_class_list_remove,
        op_vael_html_class_list_toggle,
        op_vael_html_class_list_replace,
    ],
    docs = "Synchronous HTML5 parsing, CSS selector querying, and DOM manipulation ops behind `Vael.getBuiltInModule(\"vael:html\")`.",
);
