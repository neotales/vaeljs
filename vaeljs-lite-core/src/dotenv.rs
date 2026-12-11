//! Native `vael:dotenv` bindings for QuickJS.
//!
//! Pure, zero-I/O dotenv parsing, document construction, key edits, and
//! serialization backed by [`vaeljs_std::dotenv`].

use std::cell::RefCell;

use rquickjs::{
    Array, Class, Constructor, Ctx, Function, JsLifetime, Object, Result, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::Rest,
    module::ModuleDef,
    object::Property,
};
use serde_json::{Value as JsonValue, json};
use vaeljs_std::dotenv::{
    DotenvDocument, DotenvInvalid, DotenvNode, DotenvSpan, parse, parse_document, stringify_pairs,
};

use crate::native::{define_own_prop, freeze_native, new_null_proto_object, set_null_proto};

/// Canonical module specifier for `vael:dotenv`.
pub(super) const SPECIFIER: &str = vaeljs_std::dotenv::SPECIFIER;

/// Exact sorted named exports of `vael:dotenv`.
pub(super) const EXPORTS: &[&str] = &[
    "DotenvDocument",
    "expand",
    "load",
    "parse",
    "parseDocument",
    "stringify",
    "stringifyDocument",
];

const FACTORY_SOURCE: &str = concat!("(\n", include_str!("dotenv.js"), "\n)");

struct DotenvDocBrand(RefCell<DotenvDocument>);

impl<'js> Trace<'js> for DotenvDocBrand {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for DotenvDocBrand {
    type Changed<'to> = DotenvDocBrand;
}

impl<'js> JsClass<'js> for DotenvDocBrand {
    const NAME: &'static str = "DotenvDocumentHandle";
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

fn read_strict_string(value: &Value<'_>) -> Option<String> {
    value.as_string().and_then(|s| s.to_string().ok())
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

fn host_parse<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(content) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "content must be a string");
    };
    let pairs = parse(&content);
    let json_str = serde_json::to_string(&pairs).unwrap_or_else(|_| "[]".to_owned());
    ok_result(&ctx, json_str)
}

fn host_parse_document<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(content) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "content must be a string");
    };
    let doc = parse_document(&content);
    let cls = Class::instance(ctx.clone(), DotenvDocBrand(RefCell::new(doc)))?;
    ok_result(&ctx, cls)
}

fn host_stringify_pairs<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(raw) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "data must be an object");
    };
    let Ok(pairs) = serde_json::from_str::<Vec<(String, String)>>(&raw) else {
        return err_type(&ctx, "invalid data");
    };
    ok_result(&ctx, stringify_pairs(&pairs))
}

fn host_doc_create<'js>(ctx: Ctx<'js>) -> Result<Object<'js>> {
    let cls = Class::instance(
        ctx.clone(),
        DotenvDocBrand(RefCell::new(DotenvDocument::new())),
    )?;
    ok_result(&ctx, cls)
}

fn doc_handle<'js>(val: Option<&Value<'js>>) -> Option<Class<'js, DotenvDocBrand>> {
    val.and_then(|v| v.as_object())
        .and_then(Class::<DotenvDocBrand>::from_object)
}

fn host_doc_length<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    #[allow(clippy::cast_precision_loss)]
    let len = cls.borrow().0.borrow().len() as f64;
    ok_result(&ctx, len)
}

fn host_doc_source<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let src = cls.borrow().0.borrow().source().to_owned();
    ok_result(&ctx, src)
}

fn host_doc_at<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(num) = args.0.get(1).and_then(|v| v.as_number()) else {
        return err_type(&ctx, "index must be an integer");
    };
    if !num.is_finite() || num.fract() != 0.0 {
        return err_type(&ctx, "index must be an integer");
    }
    if num < 0.0 {
        return ok_result(&ctx, Value::new_undefined(ctx.clone()));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let idx = num as usize;
    let node = cls.borrow().0.borrow().at(idx);
    match node {
        Some(n) => ok_result(&ctx, node_to_json(&n).to_string()),
        None => ok_result(&ctx, Value::new_undefined(ctx.clone())),
    }
}

fn host_doc_nodes<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let nodes = cls.borrow().0.borrow().nodes();
    let arr = JsonValue::Array(nodes.iter().map(node_to_json).collect());
    ok_result(&ctx, arr.to_string())
}

fn host_doc_get<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let val = cls.borrow().0.borrow().get(&key).map(str::to_owned);
    match val {
        Some(v) => ok_result(&ctx, v),
        None => ok_result(&ctx, Value::new_undefined(ctx.clone())),
    }
}

fn host_doc_has<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let found = cls.borrow().0.borrow().has(&key);
    ok_result(&ctx, found)
}

fn host_doc_set<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let Some(val) = args.0.get(2).and_then(read_strict_string) else {
        return err_type(&ctx, "value must be a string");
    };
    cls.borrow().0.borrow_mut().set(&key, &val);
    ok_unit(&ctx)
}

fn host_doc_remove<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let removed = cls.borrow().0.borrow_mut().remove(&key);
    ok_result(&ctx, removed)
}

fn host_doc_keys<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let keys = cls.borrow().0.borrow().keys();
    let arr = Array::new(ctx.clone())?;
    for (idx, k) in keys.iter().enumerate() {
        arr.set(idx, k.as_str())?;
    }
    ok_result(&ctx, arr)
}

fn host_doc_comments<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let comments = cls.borrow().0.borrow().comments();
    let arr = Array::new(ctx.clone())?;
    for (idx, c) in comments.iter().enumerate() {
        arr.set(idx, c.as_str())?;
    }
    ok_result(&ctx, arr)
}

fn host_doc_add_blank<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    cls.borrow().0.borrow_mut().add_blank();
    ok_unit(&ctx)
}

fn host_doc_add_comment<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(text) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "text must be a string");
    };
    cls.borrow().0.borrow_mut().add_comment(&text);
    ok_unit(&ctx)
}

fn host_doc_add_inline_comment<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(text) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "text must be a string");
    };
    cls.borrow().0.borrow_mut().add_inline_comment(&text);
    ok_unit(&ctx)
}

fn host_doc_add_variable<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let Some(val) = args.0.get(2).and_then(read_strict_string) else {
        return err_type(&ctx, "value must be a string");
    };
    cls.borrow().0.borrow_mut().add_variable(&key, &val);
    ok_unit(&ctx)
}

fn host_doc_add_exported_variable<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let Some(val) = args.0.get(2).and_then(read_strict_string) else {
        return err_type(&ctx, "value must be a string");
    };
    cls.borrow()
        .0
        .borrow_mut()
        .add_exported_variable(&key, &val);
    ok_unit(&ctx)
}

fn host_doc_merge<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(target) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(other) = doc_handle(args.0.get(1)) else {
        return err_type(&ctx, "other must be a DotenvDocument");
    };
    if target.borrow().0.as_ptr() == other.borrow().0.as_ptr() {
        let snapshot = other.borrow().0.borrow().clone();
        target.borrow().0.borrow_mut().merge(&snapshot);
    } else {
        let other_borrow = other.borrow();
        let other_ref = other_borrow.0.borrow();
        target.borrow().0.borrow_mut().merge(&other_ref);
    }
    ok_unit(&ctx)
}

fn host_doc_first_invalid<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let inv = cls.borrow().0.borrow().first_invalid();
    match inv {
        Some(i) => ok_result(&ctx, invalid_to_json(&i).to_string()),
        None => ok_result(&ctx, Value::new_undefined(ctx.clone())),
    }
}

fn host_doc_to_pairs<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let pairs = cls.borrow().0.borrow().to_pairs();
    let json_str = serde_json::to_string(&pairs).unwrap_or_else(|_| "[]".to_owned());
    ok_result(&ctx, json_str)
}

fn host_doc_to_string<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let text = cls.borrow().0.borrow().to_string();
    ok_result(&ctx, text)
}

fn host_doc_to_exports<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let text = cls.borrow().0.borrow().to_exports();
    ok_result(&ctx, text)
}

/// Creates the frozen public registry object for `vael:dotenv`.
pub(super) fn object<'js>(ctx: &Ctx<'js>, env_obj: Option<&Object<'js>>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(FACTORY_SOURCE)?;
    let host = new_null_proto_object(ctx)?;
    match env_obj {
        Some(e) => define_own_prop(ctx, &host, "env", e.clone())?,
        None => define_own_prop(ctx, &host, "env", Value::new_null(ctx.clone()))?,
    }
    define_own_prop(ctx, &host, "parse", Function::new(ctx.clone(), host_parse)?)?;
    define_own_prop(
        ctx,
        &host,
        "parseDocument",
        Function::new(ctx.clone(), host_parse_document)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "stringifyPairs",
        Function::new(ctx.clone(), host_stringify_pairs)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docCreate",
        Function::new(ctx.clone(), host_doc_create)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docLength",
        Function::new(ctx.clone(), host_doc_length)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docSource",
        Function::new(ctx.clone(), host_doc_source)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docAt",
        Function::new(ctx.clone(), host_doc_at)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docNodes",
        Function::new(ctx.clone(), host_doc_nodes)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docGet",
        Function::new(ctx.clone(), host_doc_get)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docHas",
        Function::new(ctx.clone(), host_doc_has)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docSet",
        Function::new(ctx.clone(), host_doc_set)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docRemove",
        Function::new(ctx.clone(), host_doc_remove)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docKeys",
        Function::new(ctx.clone(), host_doc_keys)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docComments",
        Function::new(ctx.clone(), host_doc_comments)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docAddBlank",
        Function::new(ctx.clone(), host_doc_add_blank)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docAddComment",
        Function::new(ctx.clone(), host_doc_add_comment)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docAddInlineComment",
        Function::new(ctx.clone(), host_doc_add_inline_comment)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docAddVariable",
        Function::new(ctx.clone(), host_doc_add_variable)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docAddExportedVariable",
        Function::new(ctx.clone(), host_doc_add_exported_variable)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docMerge",
        Function::new(ctx.clone(), host_doc_merge)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docFirstInvalid",
        Function::new(ctx.clone(), host_doc_first_invalid)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docToPairs",
        Function::new(ctx.clone(), host_doc_to_pairs)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docToString",
        Function::new(ctx.clone(), host_doc_to_string)?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docToExports",
        Function::new(ctx.clone(), host_doc_to_exports)?,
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

/// Native QuickJS module served for `vael:dotenv`.
pub(super) struct DotenvModule;

impl ModuleDef for DotenvModule {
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
