//! Native `vael:html` bindings for QuickJS (`vaeljs-lite-core`).
//!
//! Backed by [`vaeljs_std::html::HtmlStore`] with zero Tokio, zero C FFI beyond
//! QuickJS itself, and deterministic cleanup via `dispose()`,
//! `[Symbol.dispose]()`, and `rquickjs::Class` `Drop` guards. Works identically
//! on native targets, `virtual-fs`, and `wasm32`.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use rquickjs::{
    Array, Class, Constructor, Ctx, Exception, Function, JsLifetime, Object, Persistent, Result,
    Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::{Rest, This},
    module::ModuleDef,
    object::{Accessor, Property},
    qjs,
};
use vaeljs_std::html::{
    DEFAULT_MAX_HTML_BYTES, DocId, HtmlError, HtmlStore, MAX_ALLOWED_HTML_BYTES,
    MAX_ALLOWED_HTML_DEPTH, MAX_ALLOWED_HTML_NODES, MAX_QUERY_RESULTS, NodeId, ParseOptions,
};

use crate::native::{freeze_native, parse_options, set_null_proto};

/// Canonical module specifier for `vael:html`.
pub(super) const SPECIFIER: &str = vaeljs_std::html::MODULE_SPECIFIER;

/// Exact sorted named exports of `vael:html`.
pub(super) const EXPORTS: &[&str] = &[
    "ClassList",
    "HtmlDocument",
    "HtmlElement",
    "HtmlError",
    "parse",
    "parseFragment",
];

const HTML_ERROR_CTOR_SOURCE: &str = r#"((makeError, makeTypeError, makeString, defineProperty, freeze) => {
    function isHtmlErrorCode(code) {
        switch (code) {
            case "VAEL_HTML_DISPOSED":
            case "VAEL_HTML_INVALID_DOCUMENT":
            case "VAEL_HTML_INVALID_NODE":
            case "VAEL_HTML_INVALID_SELECTOR":
            case "VAEL_HTML_INVALID_URL":
            case "VAEL_HTML_INVALID_OPTION":
            case "VAEL_HTML_INVALID_ATTRIBUTE":
            case "VAEL_HTML_TOO_LARGE":
            case "VAEL_HTML_TOO_MANY_DOCUMENTS":
            case "VAEL_HTML_LIMIT_EXCEEDED":
                return true;
            default:
                return false;
        }
    }
    class HtmlError extends makeError {
        constructor(code, message) {
            if (typeof code !== "string" || !isHtmlErrorCode(code)) {
                throw new makeTypeError("HtmlError code must be a valid VAEL_HTML_* code");
            }
            const msg = message === undefined
                ? ""
                : typeof message === "string"
                    ? message
                    : makeString(message);
            super(msg);
            defineProperty(this, "name", {
                __proto__: null,
                value: "HtmlError",
                writable: true,
                enumerable: false,
                configurable: true,
            });
            defineProperty(this, "code", {
                __proto__: null,
                value: code,
                writable: false,
                enumerable: true,
                configurable: true,
            });
        }
    }
    freeze(HtmlError.prototype);
    freeze(HtmlError);
    return HtmlError;
})(Error, TypeError, String, Object.defineProperty, Object.freeze)"#;

const PRIVATE_CTOR_FACTORY_SOURCE: &str = r#"((makeTypeError, defineProperty, freeze) => (name, proto) => {
    const ctor = function () {
        throw new makeTypeError(name + " cannot be constructed directly");
    };
    defineProperty(ctor, "name", {
        __proto__: null,
        value: name,
        writable: false,
        enumerable: false,
        configurable: true,
    });
    defineProperty(ctor, "prototype", {
        __proto__: null,
        value: proto,
        writable: false,
        enumerable: false,
        configurable: false,
    });
    defineProperty(proto, "constructor", {
        __proto__: null,
        value: ctor,
        writable: true,
        enumerable: false,
        configurable: true,
    });
    freeze(proto);
    freeze(ctor);
    return ctor;
})(TypeError, Object.defineProperty, Object.freeze)"#;

struct HtmlDocHandle {
    doc_id: DocId,
    store: Weak<RefCell<HtmlStore>>,
}

impl Drop for HtmlDocHandle {
    fn drop(&mut self) {
        if let Some(store) = self.store.upgrade()
            && let Ok(mut guard) = store.try_borrow_mut()
        {
            guard.dispose(self.doc_id);
        }
    }
}

impl<'js> Trace<'js> for HtmlDocHandle {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for HtmlDocHandle {
    type Changed<'to> = HtmlDocHandle;
}

impl<'js> JsClass<'js> for HtmlDocHandle {
    const NAME: &'static str = "HtmlDocument";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

struct HtmlElementHandle {
    doc_id: DocId,
    node_id: NodeId,
}

impl<'js> Trace<'js> for HtmlElementHandle {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for HtmlElementHandle {
    type Changed<'to> = HtmlElementHandle;
}

impl<'js> JsClass<'js> for HtmlElementHandle {
    const NAME: &'static str = "HtmlElement";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

struct ClassListHandle {
    doc_id: DocId,
    node_id: NodeId,
}

impl<'js> Trace<'js> for ClassListHandle {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for ClassListHandle {
    type Changed<'to> = ClassListHandle;
}

impl<'js> JsClass<'js> for ClassListHandle {
    const NAME: &'static str = "ClassList";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

pub(super) struct HtmlInit<'js> {
    pub(super) module: Object<'js>,
    pub(super) doc_proto: Persistent<Object<'static>>,
    pub(super) elem_proto: Persistent<Object<'static>>,
    pub(super) class_list_proto: Persistent<Object<'static>>,
    pub(super) error_factory: Persistent<Function<'static>>,
}

fn symbol_dispose<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    super::vael::symbol_dispose(ctx)
}

fn symbol_iterator<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    super::vael::symbol_iterator(ctx)
}

fn throw_html_coded(ctx: &Ctx<'_>, code: &str, message: &str) -> rquickjs::Error {
    let factory = ctx.userdata::<super::vael::VaelState>().and_then(|s| {
        s.html_error_factory
            .borrow()
            .as_ref()
            .map(|f| f.clone().restore(ctx))
    });
    if let Some(Ok(factory_fn)) = factory
        && let Ok(err_val) = factory_fn.call::<_, Value<'_>>((code, message))
    {
        return ctx.throw(err_val);
    }
    Exception::throw_message(ctx, message)
}

fn throw_html_err(ctx: &Ctx<'_>, err: &HtmlError) -> rquickjs::Error {
    throw_html_coded(ctx, err.code().as_str(), &err.to_string())
}

fn read_strict_string(ctx: &Ctx<'_>, value: &Value<'_>, msg: &str) -> Result<String> {
    // HTML-05: lone surrogates become U+FFFD, matching V8's lossy conversion.
    read_limited_string(ctx, value, None, msg)
}

fn read_limited_string(
    ctx: &Ctx<'_>,
    value: &Value<'_>,
    limit: Option<usize>,
    msg: &str,
) -> Result<String> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, msg));
    }
    let Some(js_string) = value.as_string() else {
        return Err(Exception::throw_type(ctx, msg));
    };
    // HTML-08: inspect the WTF-8 byte length before building a Rust `String`.
    let cstring = js_string
        .clone()
        .to_cstring()
        .map_err(|_| Exception::throw_type(ctx, msg))?;
    if let Some(limit) = limit
        && cstring.as_bytes().len() > limit
    {
        return Err(throw_html_err(
            ctx,
            &HtmlError::TooLarge {
                bytes: cstring.as_bytes().len(),
                limit,
            },
        ));
    }
    Ok(String::from_utf8_lossy(cstring.as_bytes()).into_owned())
}

fn read_arg_string(ctx: &Ctx<'_>, args: &[Value<'_>], idx: usize, msg: &str) -> Result<String> {
    let Some(val) = args.get(idx) else {
        return Err(Exception::throw_type(ctx, msg));
    };
    read_strict_string(ctx, val, msg)
}

fn require_doc(ctx: &Ctx<'_>, this: &Value<'_>) -> Result<DocId> {
    let cls = this
        .as_object()
        .and_then(Class::<HtmlDocHandle>::from_object)
        .ok_or_else(|| Exception::throw_type(ctx, "Invalid HtmlDocument receiver"))?;
    Ok(cls.borrow().doc_id)
}

fn require_elem(ctx: &Ctx<'_>, this: &Value<'_>) -> Result<(DocId, NodeId)> {
    let cls = this
        .as_object()
        .and_then(Class::<HtmlElementHandle>::from_object)
        .ok_or_else(|| Exception::throw_type(ctx, "Invalid HtmlElement receiver"))?;
    let b = cls.borrow();
    ensure_live(ctx, b.doc_id)?;
    Ok((b.doc_id, b.node_id))
}

fn require_class_list(ctx: &Ctx<'_>, this: &Value<'_>) -> Result<(DocId, NodeId)> {
    let cls = this
        .as_object()
        .and_then(Class::<ClassListHandle>::from_object)
        .ok_or_else(|| Exception::throw_type(ctx, "Invalid ClassList receiver"))?;
    let b = cls.borrow();
    ensure_live(ctx, b.doc_id)?;
    Ok((b.doc_id, b.node_id))
}

fn ensure_live(ctx: &Ctx<'_>, doc_id: DocId) -> Result<()> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    if state.html_store.borrow().is_disposed(doc_id) {
        return Err(throw_html_err(ctx, &HtmlError::Disposed));
    }
    Ok(())
}

fn with_store<R>(
    ctx: &Ctx<'_>,
    f: impl FnOnce(&HtmlStore) -> std::result::Result<R, HtmlError>,
) -> Result<R> {
    let store = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        Rc::clone(&state.html_store)
    };
    let guard = store.borrow();
    f(&guard).map_err(|e| throw_html_err(ctx, &e))
}

fn with_store_mut<R>(
    ctx: &Ctx<'_>,
    f: impl FnOnce(&mut HtmlStore) -> std::result::Result<R, HtmlError>,
) -> Result<R> {
    let store = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        Rc::clone(&state.html_store)
    };
    let mut guard = store.borrow_mut();
    f(&mut guard).map_err(|e| throw_html_err(ctx, &e))
}

fn wrap_doc<'js>(ctx: &Ctx<'js>, doc_id: DocId) -> Result<Value<'js>> {
    let (proto, store) = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let proto = state
            .html_doc_proto
            .borrow()
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?;
        (proto, Rc::downgrade(&state.html_store))
    };
    let cls = Class::instance_proto(HtmlDocHandle { doc_id, store }, proto)?;
    freeze_native(ctx, &cls)?;
    Ok(cls.into_value())
}

fn wrap_elem<'js>(ctx: &Ctx<'js>, doc_id: DocId, node_id: NodeId) -> Result<Value<'js>> {
    let proto = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .html_elem_proto
            .borrow()
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    let cls = Class::instance_proto(HtmlElementHandle { doc_id, node_id }, proto)?;
    freeze_native(ctx, &cls)?;
    Ok(cls.into_value())
}

fn wrap_opt_elem<'js>(
    ctx: &Ctx<'js>,
    doc_id: DocId,
    node_id: Option<NodeId>,
) -> Result<Value<'js>> {
    match node_id {
        Some(n) => wrap_elem(ctx, doc_id, n),
        None => Ok(Value::new_null(ctx.clone())),
    }
}

fn wrap_elems<'js>(ctx: &Ctx<'js>, doc_id: DocId, node_ids: &[NodeId]) -> Result<Value<'js>> {
    let proto = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .html_elem_proto
            .borrow()
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    let arr = Array::new(ctx.clone())?;
    for (idx, &node_id) in node_ids.iter().enumerate() {
        let cls = Class::instance_proto(HtmlElementHandle { doc_id, node_id }, proto.clone())?;
        freeze_native(ctx, &cls)?;
        arr.set(idx, cls)?;
    }
    Ok(arr.into_value())
}

fn wrap_class_list<'js>(ctx: &Ctx<'js>, doc_id: DocId, node_id: NodeId) -> Result<Value<'js>> {
    let proto = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .html_class_list_proto
            .borrow()
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    let cls = Class::instance_proto(ClassListHandle { doc_id, node_id }, proto)?;
    freeze_native(ctx, &cls)?;
    Ok(cls.into_value())
}

fn opt_str_to_js<'js>(ctx: &Ctx<'js>, val: Option<String>) -> Result<Value<'js>> {
    match val {
        Some(s) => Ok(rquickjs::String::from_str(ctx.clone(), &s)?.into_value()),
        None => Ok(Value::new_null(ctx.clone())),
    }
}

fn strings_to_array<'js>(ctx: &Ctx<'js>, items: &[String]) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, item) in items.iter().enumerate() {
        arr.set(idx, item.as_str())?;
    }
    Ok(arr.into_value())
}

fn read_parse_options<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<ParseOptions> {
    let mut opts = ParseOptions::default();
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, k, v| match k {
            "baseUrl" => {
                if v.is_undefined() {
                    return Ok(());
                }
                opts.base_url = Some(read_strict_string(
                    ctx,
                    v,
                    "options.baseUrl must be a string",
                )?);
                Ok(())
            }
            "maxBytes" => {
                if v.is_undefined() {
                    return Ok(());
                }
                if !v.is_number() {
                    return Err(Exception::throw_type(
                        ctx,
                        "options.maxBytes must be a number",
                    ));
                }
                let Some(n) = v.as_number() else {
                    return Err(Exception::throw_type(
                        ctx,
                        "options.maxBytes must be a number",
                    ));
                };
                if !n.is_finite() || n.fract() != 0.0 || n <= 0.0 {
                    return Err(throw_html_coded(
                        ctx,
                        "VAEL_HTML_INVALID_OPTION",
                        "maxBytes must be a positive integer",
                    ));
                }
                #[allow(clippy::cast_precision_loss)]
                if n > MAX_ALLOWED_HTML_BYTES as f64 {
                    return Err(throw_html_coded(
                        ctx,
                        "VAEL_HTML_INVALID_OPTION",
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
                opts.max_nodes = read_positive_option(
                    ctx,
                    v,
                    "maxNodes",
                    MAX_ALLOWED_HTML_NODES,
                    "maxNodes exceeds MAX_ALLOWED_HTML_NODES (8000000)",
                )?;
                Ok(())
            }
            "maxDepth" => {
                opts.max_depth = read_positive_option(
                    ctx,
                    v,
                    "maxDepth",
                    MAX_ALLOWED_HTML_DEPTH,
                    "maxDepth exceeds MAX_ALLOWED_HTML_DEPTH (4096)",
                )?;
                Ok(())
            }
            "maxQueryResults" => {
                opts.max_query_results = read_positive_option(
                    ctx,
                    v,
                    "maxQueryResults",
                    MAX_QUERY_RESULTS,
                    "maxQueryResults exceeds MAX_QUERY_RESULTS (1000000)",
                )?;
                Ok(())
            }
            _ => Err(Exception::throw_type(ctx, "unknown option in ParseOptions")),
        },
    )?;
    Ok(opts)
}

fn read_positive_option(
    ctx: &Ctx<'_>,
    v: &Value<'_>,
    name: &str,
    ceiling: usize,
    ceiling_msg: &str,
) -> Result<Option<usize>> {
    if v.is_undefined() {
        return Ok(None);
    }
    if !v.is_number() {
        return Err(Exception::throw_type(
            ctx,
            &format!("options.{name} must be a number"),
        ));
    }
    let Some(n) = v.as_number() else {
        return Err(Exception::throw_type(
            ctx,
            &format!("options.{name} must be a number"),
        ));
    };
    if !n.is_finite() || n.fract() != 0.0 || n <= 0.0 {
        return Err(throw_html_coded(
            ctx,
            "VAEL_HTML_INVALID_OPTION",
            &format!("{name} must be a positive integer"),
        ));
    }
    #[allow(clippy::cast_precision_loss)]
    if n > ceiling as f64 {
        return Err(throw_html_coded(
            ctx,
            "VAEL_HTML_INVALID_OPTION",
            ceiling_msg,
        ));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Some(n as usize))
}

fn parse_impl<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
    is_fragment: bool,
    fn_name: &str,
) -> Result<Value<'js>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            &format!("{fn_name} takes 1 or 2 arguments"),
        ));
    }
    let opts = read_parse_options(&ctx, args.0.get(1))?;
    let limit = opts.max_bytes.unwrap_or(DEFAULT_MAX_HTML_BYTES);
    let Some(html_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "html must be a string"));
    };
    let html = read_limited_string(&ctx, html_val, Some(limit), "html must be a string")?;
    let store = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        Rc::clone(&state.html_store)
    };
    let first = {
        let mut guard = store.borrow_mut();
        if is_fragment {
            guard.parse_fragment(&html, opts.clone())
        } else {
            guard.parse(&html, opts.clone())
        }
    };
    let doc_id = match first {
        Ok(id) => id,
        Err(HtmlError::TooManyDocuments { .. }) => {
            // Reclaim any unreachable JS HtmlDocument handles before failing.
            unsafe { qjs::JS_RunGC(qjs::JS_GetRuntime(ctx.as_raw().as_ptr())) };
            let mut guard = store.borrow_mut();
            let retry = if is_fragment {
                guard.parse_fragment(&html, opts)
            } else {
                guard.parse(&html, opts)
            };
            retry.map_err(|e| throw_html_err(&ctx, &e))?
        }
        Err(err) => return Err(throw_html_err(&ctx, &err)),
    };
    wrap_doc(&ctx, doc_id)
}

fn parse_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    parse_impl(ctx, args, false, "parse")
}

fn parse_fragment_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    parse_impl(ctx, args, true, "parseFragment")
}

// -----------------------------------------------------------------------------
// HtmlDocument methods & getters
// -----------------------------------------------------------------------------

fn doc_title<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let doc_id = require_doc(&ctx, &this.0)?;
    with_store(&ctx, |s| s.title(doc_id))
}

fn doc_head<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let doc_id = require_doc(&ctx, &this.0)?;
    let node = with_store_mut(&ctx, |s| s.head(doc_id))?;
    wrap_opt_elem(&ctx, doc_id, node)
}

fn doc_body<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let doc_id = require_doc(&ctx, &this.0)?;
    let node = with_store_mut(&ctx, |s| s.body(doc_id))?;
    wrap_opt_elem(&ctx, doc_id, node)
}

fn doc_document_element<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let doc_id = require_doc(&ctx, &this.0)?;
    let node = with_store_mut(&ctx, |s| s.document_element(doc_id))?;
    wrap_opt_elem(&ctx, doc_id, node)
}

fn doc_base_uri<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let doc_id = require_doc(&ctx, &this.0)?;
    let uri = with_store(&ctx, |s| s.base_uri(doc_id))?;
    opt_str_to_js(&ctx, uri)
}

fn doc_outer_html<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let doc_id = require_doc(&ctx, &this.0)?;
    with_store(&ctx, |s| s.doc_outer_html(doc_id))
}

fn doc_text_content<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let doc_id = require_doc(&ctx, &this.0)?;
    with_store(&ctx, |s| s.doc_text_content(doc_id))
}

fn doc_disposed<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<bool> {
    let doc_id = require_doc(&ctx, &this.0)?;
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let disposed = state.html_store.borrow().is_disposed(doc_id);
    Ok(disposed)
}

fn doc_query_selector<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "querySelector takes 1 argument",
        ));
    }
    let doc_id = require_doc(&ctx, &this.0)?;
    ensure_live(&ctx, doc_id)?;
    let sel = read_arg_string(&ctx, &args.0, 0, "selector must be a string")?;
    let node = with_store_mut(&ctx, |s| s.query_selector(doc_id, None, &sel))?;
    wrap_opt_elem(&ctx, doc_id, node)
}

fn doc_query_selector_all<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "querySelectorAll takes 1 argument",
        ));
    }
    let doc_id = require_doc(&ctx, &this.0)?;
    ensure_live(&ctx, doc_id)?;
    let sel = read_arg_string(&ctx, &args.0, 0, "selector must be a string")?;
    let nodes = with_store_mut(&ctx, |s| s.query_selector_all(doc_id, None, &sel))?;
    wrap_elems(&ctx, doc_id, &nodes)
}

fn doc_get_element_by_id<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "getElementById takes 1 argument",
        ));
    }
    let doc_id = require_doc(&ctx, &this.0)?;
    ensure_live(&ctx, doc_id)?;
    let id = read_arg_string(&ctx, &args.0, 0, "id must be a string")?;
    let node = with_store_mut(&ctx, |s| s.get_element_by_id(doc_id, &id))?;
    wrap_opt_elem(&ctx, doc_id, node)
}

fn doc_get_elements_by_tag_name<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "getElementsByTagName takes 1 argument",
        ));
    }
    let doc_id = require_doc(&ctx, &this.0)?;
    ensure_live(&ctx, doc_id)?;
    let tag = read_arg_string(&ctx, &args.0, 0, "tagName must be a string")?;
    let nodes = with_store_mut(&ctx, |s| s.get_elements_by_tag_name(doc_id, None, &tag))?;
    wrap_elems(&ctx, doc_id, &nodes)
}

fn doc_get_elements_by_class_name<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "getElementsByClassName takes 1 argument",
        ));
    }
    let doc_id = require_doc(&ctx, &this.0)?;
    ensure_live(&ctx, doc_id)?;
    let names = read_arg_string(&ctx, &args.0, 0, "classNames must be a string")?;
    let nodes = with_store_mut(&ctx, |s| s.get_elements_by_class_name(doc_id, None, &names))?;
    wrap_elems(&ctx, doc_id, &nodes)
}

fn doc_dispose<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<()> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "dispose takes no arguments"));
    }
    let doc_id = require_doc(&ctx, &this.0)?;
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.html_store.borrow_mut().dispose(doc_id);
    Ok(())
}

// -----------------------------------------------------------------------------
// HtmlElement getters, setters & methods
// -----------------------------------------------------------------------------

fn el_tag_name<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.tag_name(d, n))
}

fn el_local_name<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.local_name(d, n))
}

fn el_id<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.id(d, n))
}

fn el_set_id<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, val: Value<'js>) -> Result<()> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let id = read_strict_string(&ctx, &val, "id must be a string")?;
    with_store_mut(&ctx, |s| s.set_id(d, n, &id))
}

fn el_class_name<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.class_name(d, n))
}

fn el_set_class_name<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, val: Value<'js>) -> Result<()> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let name = read_strict_string(&ctx, &val, "className must be a string")?;
    with_store_mut(&ctx, |s| s.set_class_name(d, n, &name))
}

fn el_class_list<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    wrap_class_list(&ctx, d, n)
}

fn el_dataset<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let entries = with_store(&ctx, |s| s.dataset(d, n))?;
    let obj = Object::new(ctx.clone())?;
    for (k, v) in &entries {
        obj.prop(
            k.as_str(),
            Property::from(v.as_str()).enumerable().configurable(),
        )?;
    }
    freeze_native(&ctx, &obj)?;
    Ok(obj.into_value())
}

fn el_text_content<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.text_content(d, n))
}

fn el_own_text<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.own_text(d, n))
}

fn el_inner_html<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.inner_html(d, n))
}

fn el_outer_html<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.outer_html(d, n))
}

fn el_parent_element<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let parent = with_store_mut(&ctx, |s| s.parent_element(d, n))?;
    wrap_opt_elem(&ctx, d, parent)
}

fn el_children<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let children = with_store_mut(&ctx, |s| s.children(d, n))?;
    wrap_elems(&ctx, d, &children)
}

fn el_first_element_child<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let child = with_store_mut(&ctx, |s| s.first_element_child(d, n))?;
    wrap_opt_elem(&ctx, d, child)
}

fn el_last_element_child<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let child = with_store_mut(&ctx, |s| s.last_element_child(d, n))?;
    wrap_opt_elem(&ctx, d, child)
}

fn el_next_element_sibling<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let sib = with_store_mut(&ctx, |s| s.next_element_sibling(d, n))?;
    wrap_opt_elem(&ctx, d, sib)
}

fn el_previous_element_sibling<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let (d, n) = require_elem(&ctx, &this.0)?;
    let sib = with_store_mut(&ctx, |s| s.previous_element_sibling(d, n))?;
    wrap_opt_elem(&ctx, d, sib)
}

fn el_get_attribute<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "getAttribute takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let name = read_arg_string(&ctx, &args.0, 0, "attribute name must be a string")?;
    let val = with_store(&ctx, |s| s.get_attribute(d, n, &name))?;
    opt_str_to_js(&ctx, val)
}

fn el_set_attribute<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<()> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "setAttribute takes 2 arguments",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let name = read_arg_string(&ctx, &args.0, 0, "attribute name must be a string")?;
    let val = read_arg_string(&ctx, &args.0, 1, "attribute value must be a string")?;
    with_store_mut(&ctx, |s| s.set_attribute(d, n, &name, &val))
}

fn el_remove_attribute<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "removeAttribute takes 1 argument",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let name = read_arg_string(&ctx, &args.0, 0, "attribute name must be a string")?;
    with_store_mut(&ctx, |s| s.remove_attribute(d, n, &name))
}

fn el_has_attribute<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<bool> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "hasAttribute takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let name = read_arg_string(&ctx, &args.0, 0, "attribute name must be a string")?;
    with_store(&ctx, |s| s.has_attribute(d, n, &name))
}

fn el_get_attribute_names<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(
            &ctx,
            "getAttributeNames takes no arguments",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let names = with_store(&ctx, |s| s.get_attribute_names(d, n))?;
    strings_to_array(&ctx, &names)
}

fn el_resolve_url<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() > 1 {
        return Err(Exception::throw_type(
            &ctx,
            "resolveUrl takes at most 1 argument",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let attr = match args.0.first() {
        Some(v) if !v.is_undefined() => Some(read_strict_string(
            &ctx,
            v,
            "attribute name must be a string",
        )?),
        _ => None,
    };
    let resolved = with_store(&ctx, |s| s.resolve_url(d, n, attr.as_deref()))?;
    opt_str_to_js(&ctx, resolved)
}

fn el_query_selector<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "querySelector takes 1 argument",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let sel = read_arg_string(&ctx, &args.0, 0, "selector must be a string")?;
    let found = with_store_mut(&ctx, |s| s.query_selector(d, Some(n), &sel))?;
    wrap_opt_elem(&ctx, d, found)
}

fn el_query_selector_all<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "querySelectorAll takes 1 argument",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let sel = read_arg_string(&ctx, &args.0, 0, "selector must be a string")?;
    let found = with_store_mut(&ctx, |s| s.query_selector_all(d, Some(n), &sel))?;
    wrap_elems(&ctx, d, &found)
}

fn el_get_elements_by_tag_name<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "getElementsByTagName takes 1 argument",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let tag = read_arg_string(&ctx, &args.0, 0, "tagName must be a string")?;
    let found = with_store_mut(&ctx, |s| s.get_elements_by_tag_name(d, Some(n), &tag))?;
    wrap_elems(&ctx, d, &found)
}

fn el_get_elements_by_class_name<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "getElementsByClassName takes 1 argument",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let names = read_arg_string(&ctx, &args.0, 0, "classNames must be a string")?;
    let found = with_store_mut(&ctx, |s| s.get_elements_by_class_name(d, Some(n), &names))?;
    wrap_elems(&ctx, d, &found)
}

fn el_closest<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "closest takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let sel = read_arg_string(&ctx, &args.0, 0, "selector must be a string")?;
    let found = with_store_mut(&ctx, |s| s.closest(d, n, &sel))?;
    wrap_opt_elem(&ctx, d, found)
}

fn el_matches<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<bool> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "matches takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let sel = read_arg_string(&ctx, &args.0, 0, "selector must be a string")?;
    with_store(&ctx, |s| s.matches(d, n, &sel))
}

fn el_is_same_node<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<bool> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "isSameNode takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let Some(other_val) = args.0.first() else {
        return Ok(false);
    };
    if other_val.is_null() || other_val.is_undefined() {
        return Ok(false);
    }
    let Some(other_obj) = other_val.as_object() else {
        return Ok(false);
    };
    let Some(other_cls) = Class::<HtmlElementHandle>::from_object(other_obj) else {
        return Ok(false);
    };
    let other_ref = other_cls.borrow();
    Ok(other_ref.doc_id == d && other_ref.node_id == n)
}

fn el_remove<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<()> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "remove takes no arguments"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store_mut(&ctx, |s| s.remove(d, n))
}

fn el_replace_with<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "replaceWith takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.require_live(d, n))?;
    let html = read_limited_string(
        &ctx,
        &args.0[0],
        Some(MAX_ALLOWED_HTML_BYTES),
        "html must be a string",
    )?;
    with_store_mut(&ctx, |s| s.replace_with(d, n, &html))
}

fn el_append<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "append takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.require_live(d, n))?;
    let html = read_limited_string(
        &ctx,
        &args.0[0],
        Some(MAX_ALLOWED_HTML_BYTES),
        "html must be a string",
    )?;
    with_store_mut(&ctx, |s| s.append(d, n, &html))
}

fn el_prepend<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "prepend takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.require_live(d, n))?;
    let html = read_limited_string(
        &ctx,
        &args.0[0],
        Some(MAX_ALLOWED_HTML_BYTES),
        "html must be a string",
    )?;
    with_store_mut(&ctx, |s| s.prepend(d, n, &html))
}

fn el_append_text<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "appendText takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.require_live(d, n))?;
    let text = read_limited_string(
        &ctx,
        &args.0[0],
        Some(MAX_ALLOWED_HTML_BYTES),
        "text must be a string",
    )?;
    with_store_mut(&ctx, |s| s.append_text(d, n, &text))
}

fn el_prepend_text<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "prependText takes 1 argument"));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.require_live(d, n))?;
    let text = read_limited_string(
        &ctx,
        &args.0[0],
        Some(MAX_ALLOWED_HTML_BYTES),
        "text must be a string",
    )?;
    with_store_mut(&ctx, |s| s.prepend_text(d, n, &text))
}

fn el_set_text_content<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "setTextContent takes 1 argument",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    with_store(&ctx, |s| s.require_live(d, n))?;
    let text = read_limited_string(
        &ctx,
        &args.0[0],
        Some(MAX_ALLOWED_HTML_BYTES),
        "text must be a string",
    )?;
    with_store_mut(&ctx, |s| s.set_text_content(d, n, &text))
}

fn el_resolve_safe_url<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() > 1 {
        return Err(Exception::throw_type(
            &ctx,
            "resolveSafeUrl takes at most 1 argument",
        ));
    }
    let (d, n) = require_elem(&ctx, &this.0)?;
    let attr = match args.0.first() {
        Some(v) if !v.is_undefined() => Some(read_strict_string(
            &ctx,
            v,
            "attribute name must be a string",
        )?),
        _ => None,
    };
    let resolved = with_store(&ctx, |s| s.resolve_safe_url(d, n, attr.as_deref()))?;
    opt_str_to_js(&ctx, resolved)
}

// -----------------------------------------------------------------------------
// ClassList getters & methods
// -----------------------------------------------------------------------------

fn cl_length<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<f64> {
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let tokens = with_store(&ctx, |s| s.class_list(d, n))?;
    #[allow(clippy::cast_precision_loss)]
    Ok(tokens.len() as f64)
}

fn cl_value<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<String> {
    // HTML-17: `value` is the normalized token list, matching `toString()`.
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let tokens = with_store(&ctx, |s| s.class_list(d, n))?;
    Ok(tokens.join(" "))
}

fn cl_contains<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<bool> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "contains takes 1 argument"));
    }
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let mut budget = 0usize;
    let tok = read_budgeted_token(&ctx, &args.0[0], &mut budget, "token must be a string")?;
    with_store(&ctx, |s| s.class_list_contains(d, n, &tok))
}

fn cl_add<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<()> {
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let owned = read_class_tokens(&ctx, &args.0)?;
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    with_store_mut(&ctx, |s| s.class_list_add(d, n, &refs))
}

fn cl_remove<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<()> {
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let owned = read_class_tokens(&ctx, &args.0)?;
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    with_store_mut(&ctx, |s| s.class_list_remove(d, n, &refs))
}

fn read_budgeted_token<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    budget: &mut usize,
    msg: &str,
) -> Result<String> {
    let Some(js) = value.as_string() else {
        return Err(Exception::throw_type(ctx, msg));
    };
    // Every UTF-16 code unit encodes to at least one UTF-8 byte. Reject before
    // to_cstring allocates a buffer larger than the remaining budget.
    let remaining = 1_048_576usize.saturating_sub(*budget);
    let utf16_len = crate::native::js_string_utf16_len(ctx, value).unwrap_or(usize::MAX);
    if utf16_len > remaining {
        return Err(throw_html_err(
            ctx,
            &HtmlError::TooLarge {
                bytes: budget.saturating_add(utf16_len),
                limit: 1_048_576,
            },
        ));
    }
    let cstr = js.clone().to_cstring()?;
    let next = budget.saturating_add(cstr.len());
    if next > 1_048_576 {
        return Err(throw_html_err(
            ctx,
            &HtmlError::TooLarge {
                bytes: next,
                limit: 1_048_576,
            },
        ));
    }
    *budget = next;
    std::str::from_utf8(cstr.as_bytes())
        .map(str::to_owned)
        .map_err(|_| Exception::throw_type(ctx, msg))
}

fn read_class_tokens<'js>(ctx: &Ctx<'js>, args: &[Value<'js>]) -> Result<Vec<String>> {
    if args.len() > 4_096 {
        return Err(throw_html_err(
            ctx,
            &HtmlError::TooLarge {
                bytes: args.len(),
                limit: 4_096,
            },
        ));
    }
    let mut owned = Vec::with_capacity(args.len());
    let mut bytes = 0usize;
    for val in args {
        owned.push(read_budgeted_token(
            ctx,
            val,
            &mut bytes,
            "classList tokens must be strings",
        )?);
    }
    Ok(owned)
}

fn cl_toggle<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<bool> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(&ctx, "toggle takes 1 or 2 arguments"));
    }
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let mut budget = 0usize;
    let tok = read_budgeted_token(&ctx, &args.0[0], &mut budget, "token must be a string")?;
    let force = match args.0.get(1) {
        Some(v) if !v.is_undefined() => Some(
            v.as_bool()
                .ok_or_else(|| Exception::throw_type(&ctx, "force must be a boolean"))?,
        ),
        _ => None,
    };
    with_store_mut(&ctx, |s| s.class_list_toggle(d, n, &tok, force))
}

fn cl_replace<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<bool> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(&ctx, "replace takes 2 arguments"));
    }
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let mut budget = 0usize;
    let old_tok = read_budgeted_token(&ctx, &args.0[0], &mut budget, "oldToken must be a string")?;
    let new_tok = read_budgeted_token(&ctx, &args.0[1], &mut budget, "newToken must be a string")?;
    with_store_mut(&ctx, |s| s.class_list_replace(d, n, &old_tok, &new_tok))
}

fn cl_item<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(&ctx, "item takes 1 argument"));
    }
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let idx_val = args.0.first().ok_or(rquickjs::Error::Unknown)?;
    if !idx_val.is_number() {
        return Err(Exception::throw_type(&ctx, "index must be a number"));
    }
    let num = idx_val
        .as_number()
        .ok_or_else(|| Exception::throw_type(&ctx, "index must be a number"))?;
    let list = with_store(&ctx, |s| s.class_list(d, n))?;
    if !num.is_finite() || num.fract() != 0.0 || num < 0.0 {
        return Ok(Value::new_null(ctx));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let idx = num as usize;
    match list.get(idx) {
        Some(tok) => Ok(rquickjs::String::from_str(ctx, tok)?.into_value()),
        None => Ok(Value::new_null(ctx)),
    }
}

fn cl_to_array<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "toArray takes no arguments"));
    }
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let list = with_store(&ctx, |s| s.class_list(d, n))?;
    strings_to_array(&ctx, &list)
}

fn cl_to_string<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<String> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "toString takes no arguments"));
    }
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let list = with_store(&ctx, |s| s.class_list(d, n))?;
    Ok(list.join(" "))
}

fn cl_iterator<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(
            &ctx,
            "ClassList[Symbol.iterator] takes no arguments",
        ));
    }
    let (d, n) = require_class_list(&ctx, &this.0)?;
    let list = with_store(&ctx, |s| s.class_list(d, n))?;
    let arr = strings_to_array(&ctx, &list)?;
    let values_fn = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .html_array_values
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(&ctx)?
    };
    values_fn.call((This(arr),))
}

// -----------------------------------------------------------------------------
// Prototype & module assembly
// -----------------------------------------------------------------------------

fn define_proto_method<'js, F, P>(
    ctx: &Ctx<'js>,
    proto: &Object<'js>,
    name: &str,
    func: F,
    length: usize,
) -> Result<()>
where
    F: rquickjs::function::IntoJsFunc<'js, P> + 'js,
{
    let f = Function::new(ctx.clone(), func)?
        .with_name(name)?
        .with_length(length)?;
    proto.prop(name, Property::from(f).writable().configurable())
}

fn build_doc_proto<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let proto = Object::new(ctx.clone())?;
    proto.prop("title", Accessor::new_get(doc_title).configurable())?;
    proto.prop("head", Accessor::new_get(doc_head).configurable())?;
    proto.prop("body", Accessor::new_get(doc_body).configurable())?;
    proto.prop(
        "documentElement",
        Accessor::new_get(doc_document_element).configurable(),
    )?;
    proto.prop("baseURI", Accessor::new_get(doc_base_uri).configurable())?;
    proto.prop(
        "outerHTML",
        Accessor::new_get(doc_outer_html).configurable(),
    )?;
    proto.prop(
        "textContent",
        Accessor::new_get(doc_text_content).configurable(),
    )?;
    proto.prop("disposed", Accessor::new_get(doc_disposed).configurable())?;

    define_proto_method(ctx, &proto, "querySelector", doc_query_selector, 1)?;
    define_proto_method(ctx, &proto, "querySelectorAll", doc_query_selector_all, 1)?;
    define_proto_method(ctx, &proto, "getElementById", doc_get_element_by_id, 1)?;
    define_proto_method(
        ctx,
        &proto,
        "getElementsByTagName",
        doc_get_elements_by_tag_name,
        1,
    )?;
    define_proto_method(
        ctx,
        &proto,
        "getElementsByClassName",
        doc_get_elements_by_class_name,
        1,
    )?;

    let dispose_fn = Function::new(ctx.clone(), doc_dispose)?
        .with_name("dispose")?
        .with_length(0)?;
    proto.prop(
        "dispose",
        Property::from(dispose_fn.clone()).writable().configurable(),
    )?;
    let dispose_sym = symbol_dispose(ctx)?;
    let atom = rquickjs::Atom::from_value(ctx.clone(), &dispose_sym)?;
    proto.prop(atom, Property::from(dispose_fn))?;
    Ok(proto)
}

fn build_elem_proto<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let proto = Object::new(ctx.clone())?;
    proto.prop("tagName", Accessor::new_get(el_tag_name).configurable())?;
    proto.prop("localName", Accessor::new_get(el_local_name).configurable())?;
    proto.prop("id", Accessor::new(el_id, el_set_id).configurable())?;
    proto.prop(
        "className",
        Accessor::new(el_class_name, el_set_class_name).configurable(),
    )?;
    proto.prop("classList", Accessor::new_get(el_class_list).configurable())?;
    proto.prop("dataset", Accessor::new_get(el_dataset).configurable())?;
    proto.prop(
        "textContent",
        Accessor::new_get(el_text_content).configurable(),
    )?;
    proto.prop("ownText", Accessor::new_get(el_own_text).configurable())?;
    proto.prop("innerHTML", Accessor::new_get(el_inner_html).configurable())?;
    proto.prop("outerHTML", Accessor::new_get(el_outer_html).configurable())?;
    proto.prop(
        "parentElement",
        Accessor::new_get(el_parent_element).configurable(),
    )?;
    proto.prop("children", Accessor::new_get(el_children).configurable())?;
    proto.prop(
        "firstElementChild",
        Accessor::new_get(el_first_element_child).configurable(),
    )?;
    proto.prop(
        "lastElementChild",
        Accessor::new_get(el_last_element_child).configurable(),
    )?;
    proto.prop(
        "nextElementSibling",
        Accessor::new_get(el_next_element_sibling).configurable(),
    )?;
    proto.prop(
        "previousElementSibling",
        Accessor::new_get(el_previous_element_sibling).configurable(),
    )?;

    define_proto_method(ctx, &proto, "getAttribute", el_get_attribute, 1)?;
    define_proto_method(ctx, &proto, "setAttribute", el_set_attribute, 2)?;
    define_proto_method(ctx, &proto, "removeAttribute", el_remove_attribute, 1)?;
    define_proto_method(ctx, &proto, "hasAttribute", el_has_attribute, 1)?;
    define_proto_method(ctx, &proto, "getAttributeNames", el_get_attribute_names, 0)?;
    define_proto_method(ctx, &proto, "resolveUrl", el_resolve_url, 0)?;
    define_proto_method(ctx, &proto, "querySelector", el_query_selector, 1)?;
    define_proto_method(ctx, &proto, "querySelectorAll", el_query_selector_all, 1)?;
    define_proto_method(
        ctx,
        &proto,
        "getElementsByTagName",
        el_get_elements_by_tag_name,
        1,
    )?;
    define_proto_method(
        ctx,
        &proto,
        "getElementsByClassName",
        el_get_elements_by_class_name,
        1,
    )?;
    define_proto_method(ctx, &proto, "closest", el_closest, 1)?;
    define_proto_method(ctx, &proto, "matches", el_matches, 1)?;
    define_proto_method(ctx, &proto, "isSameNode", el_is_same_node, 1)?;
    define_proto_method(ctx, &proto, "remove", el_remove, 0)?;
    define_proto_method(ctx, &proto, "replaceWith", el_replace_with, 1)?;
    define_proto_method(ctx, &proto, "append", el_append, 1)?;
    define_proto_method(ctx, &proto, "prepend", el_prepend, 1)?;
    define_proto_method(ctx, &proto, "appendText", el_append_text, 1)?;
    define_proto_method(ctx, &proto, "prependText", el_prepend_text, 1)?;
    define_proto_method(ctx, &proto, "setTextContent", el_set_text_content, 1)?;
    define_proto_method(ctx, &proto, "resolveSafeUrl", el_resolve_safe_url, 0)?;
    Ok(proto)
}

fn build_class_list_proto<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let proto = Object::new(ctx.clone())?;
    proto.prop("length", Accessor::new_get(cl_length).configurable())?;
    proto.prop("value", Accessor::new_get(cl_value).configurable())?;
    define_proto_method(ctx, &proto, "contains", cl_contains, 1)?;
    define_proto_method(ctx, &proto, "add", cl_add, 0)?;
    define_proto_method(ctx, &proto, "remove", cl_remove, 0)?;
    define_proto_method(ctx, &proto, "toggle", cl_toggle, 1)?;
    define_proto_method(ctx, &proto, "replace", cl_replace, 2)?;
    define_proto_method(ctx, &proto, "item", cl_item, 1)?;
    define_proto_method(ctx, &proto, "toArray", cl_to_array, 0)?;
    define_proto_method(ctx, &proto, "toString", cl_to_string, 0)?;

    let iter_fn = Function::new(ctx.clone(), cl_iterator)?
        .with_name("[Symbol.iterator]")?
        .with_length(0)?;
    let iter_sym = symbol_iterator(ctx)?;
    let atom = rquickjs::Atom::from_value(ctx.clone(), &iter_sym)?;
    proto.prop(atom, Property::from(iter_fn).writable().configurable())?;
    Ok(proto)
}

/// Creates the frozen public registry object and prototype/factory handles for `vael:html`.
pub(super) fn init<'js>(ctx: &Ctx<'js>) -> Result<HtmlInit<'js>> {
    let html_error_ctor: Function<'js> = ctx.eval(HTML_ERROR_CTOR_SOURCE)?;
    let error_factory_maker: Function<'js> =
        ctx.eval("((Ctor) => (code, msg) => new Ctor(code, msg))")?;
    let error_factory: Function<'js> = error_factory_maker.call((html_error_ctor.clone(),))?;

    let private_ctor_maker: Function<'js> = ctx.eval(PRIVATE_CTOR_FACTORY_SOURCE)?;
    let doc_proto = build_doc_proto(ctx)?;
    let elem_proto = build_elem_proto(ctx)?;
    let class_list_proto = build_class_list_proto(ctx)?;

    let doc_ctor: Function<'js> = private_ctor_maker.call(("HtmlDocument", doc_proto.clone()))?;
    let elem_ctor: Function<'js> = private_ctor_maker.call(("HtmlElement", elem_proto.clone()))?;
    let class_list_ctor: Function<'js> =
        private_ctor_maker.call(("ClassList", class_list_proto.clone()))?;

    let module = Object::new(ctx.clone())?;
    set_null_proto(ctx, &module)?;
    let parse_f = Function::new(ctx.clone(), parse_fn)?
        .with_name("parse")?
        .with_length(1)?;
    let parse_frag_f = Function::new(ctx.clone(), parse_fragment_fn)?
        .with_name("parseFragment")?
        .with_length(1)?;

    module.prop("parse", Property::from(parse_f).enumerable())?;
    module.prop("parseFragment", Property::from(parse_frag_f).enumerable())?;
    module.prop("HtmlDocument", Property::from(doc_ctor).enumerable())?;
    module.prop("HtmlElement", Property::from(elem_ctor).enumerable())?;
    module.prop("ClassList", Property::from(class_list_ctor).enumerable())?;
    module.prop("HtmlError", Property::from(html_error_ctor).enumerable())?;
    freeze_native(ctx, &module)?;

    Ok(HtmlInit {
        module,
        doc_proto: Persistent::save(ctx, doc_proto),
        elem_proto: Persistent::save(ctx, elem_proto),
        class_list_proto: Persistent::save(ctx, class_list_proto),
        error_factory: Persistent::save(ctx, error_factory),
    })
}

/// Native QuickJS module served for `vael:html`.
pub(super) struct HtmlModule;

impl ModuleDef for HtmlModule {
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
