//! Native `vael:dotenv` bindings for QuickJS.
//!
//! Pure, zero-I/O dotenv parsing, document construction, key edits, and
//! serialization backed by [`vaeljs_std::dotenv`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rquickjs::{
    Array, Class, Constructor, Ctx, Function, JsLifetime, Object, Result, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::Rest,
    module::ModuleDef,
    object::Property,
    qjs,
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

const MAX_DOC_HANDLES: usize = 4_096;
const MAX_DOTENV_CONTENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_DOTENV_TOTAL_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct DotenvBudget {
    handles: usize,
    bytes: usize,
}

fn acquire_budget(budget: &Rc<RefCell<DotenvBudget>>, bytes: usize) -> bool {
    let mut state = budget.borrow_mut();
    if state.handles >= MAX_DOC_HANDLES {
        return false;
    }
    let Some(total) = state.bytes.checked_add(bytes) else {
        return false;
    };
    if total > MAX_DOTENV_TOTAL_BYTES {
        return false;
    }
    state.handles += 1;
    state.bytes = total;
    true
}

fn release_budget(budget: &Rc<RefCell<DotenvBudget>>, bytes: usize) {
    let mut state = budget.borrow_mut();
    state.handles = state.handles.saturating_sub(1);
    state.bytes = state.bytes.saturating_sub(bytes);
}

struct DotenvDocBrand(
    RefCell<DotenvDocument>,
    Rc<RefCell<DotenvBudget>>,
    Cell<usize>,
    Cell<bool>,
);

impl Drop for DotenvDocBrand {
    fn drop(&mut self) {
        if self.3.replace(true) {
            return;
        }
        let bytes = self.2.replace(0);
        release_budget(&self.1, bytes);
    }
}

fn reserve_budget(brand: &DotenvDocBrand, delta: usize) -> std::result::Result<(), &'static str> {
    if delta == 0 {
        return Ok(());
    }
    let mut budget = brand.1.borrow_mut();
    let Some(total) = budget.bytes.checked_add(delta) else {
        return Err("open DotenvDocument byte budget exceeds limit");
    };
    if total > MAX_DOTENV_TOTAL_BYTES {
        return Err("open DotenvDocument byte budget exceeds limit");
    }
    budget.bytes = total;
    Ok(())
}

fn release_reserved(brand: &DotenvDocBrand, delta: usize) {
    if delta == 0 {
        return;
    }
    let mut budget = brand.1.borrow_mut();
    budget.bytes = budget.bytes.saturating_sub(delta);
}

fn commit_doc_mutation(
    brand: &DotenvDocBrand,
    reserve: usize,
    mutate: impl FnOnce(&mut DotenvDocument) -> bool,
) -> std::result::Result<(), &'static str> {
    if brand.3.get() {
        return Err("invalid DotenvDocument handle");
    }
    // Clone overhead is reserved before the snapshot exists. The mutation
    // estimate covers duplicate rewrites and container growth; together they
    // are the conservative peak. Success reconciles to `byte_size()`.
    let clone_overhead = brand.0.borrow().byte_size();
    let peak = reserve.saturating_add(clone_overhead);
    reserve_budget(brand, peak)?;
    commit_doc_mutation_reserved(brand, peak, mutate)
}

/// Applies `mutate` after `peak` has already been reserved.
fn commit_doc_mutation_reserved(
    brand: &DotenvDocBrand,
    peak: usize,
    mutate: impl FnOnce(&mut DotenvDocument) -> bool,
) -> std::result::Result<(), &'static str> {
    if brand.3.get() {
        release_reserved(brand, peak);
        return Err("invalid DotenvDocument handle");
    }
    let mut doc = brand.0.borrow_mut();
    let snapshot = doc.clone();
    if !mutate(&mut doc) {
        *doc = snapshot;
        drop(doc);
        release_reserved(brand, peak);
        return Err("key must be a valid environment variable name");
    }
    let new_size = doc.byte_size();
    if new_size > MAX_DOTENV_CONTENT_BYTES {
        *doc = snapshot;
        drop(doc);
        release_reserved(brand, peak);
        return Err("dotenv content exceeds the maximum size");
    }
    release_reserved(brand, peak);
    let old = brand.2.get();
    let mut budget = brand.1.borrow_mut();
    if new_size > old {
        let Some(total) = budget.bytes.checked_add(new_size - old) else {
            drop(budget);
            *doc = snapshot;
            return Err("open DotenvDocument byte budget exceeds limit");
        };
        if total > MAX_DOTENV_TOTAL_BYTES {
            drop(budget);
            *doc = snapshot;
            return Err("open DotenvDocument byte budget exceeds limit");
        }
        budget.bytes = total;
    } else {
        budget.bytes = budget.bytes.saturating_sub(old - new_size);
    }
    drop(budget);
    brand.2.set(new_size);
    Ok(())
}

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

fn err_range<'js>(ctx: &Ctx<'js>, message: &str) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "ok", false)?;
    define_prop(&obj, "name", "RangeError")?;
    define_prop(&obj, "message", message)?;
    Ok(obj)
}

fn read_strict_string(value: &Value<'_>) -> Option<String> {
    if !value.is_string() {
        return None;
    }
    let ctx = value.ctx();
    let raw_ctx = ctx.as_raw().as_ptr();
    let mut len: qjs::size_t = 0;
    let ptr = unsafe { qjs::JS_ToCStringLenUTF16(raw_ctx, &mut len, value.as_raw()) };
    if ptr.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return None;
    }
    let unit_len = match usize::try_from(len) {
        Ok(length) => length,
        Err(_) => {
            unsafe { qjs::JS_FreeCStringUTF16(raw_ctx, ptr) };
            return None;
        }
    };
    let units = unsafe { std::slice::from_raw_parts(ptr, unit_len) };
    let mut out = String::with_capacity(unit_len.saturating_mul(3));
    for decoded in std::char::decode_utf16(units.iter().copied()) {
        out.push(decoded.unwrap_or('\u{FFFD}'));
    }
    unsafe { qjs::JS_FreeCStringUTF16(raw_ctx, ptr) };
    Some(out)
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
    if content.len() > MAX_DOTENV_CONTENT_BYTES {
        return err_range(&ctx, "dotenv content exceeds the maximum size");
    }
    let pairs = parse(&content);
    let json_str = serde_json::to_string(&pairs).unwrap_or_else(|_| "[]".to_owned());
    ok_result(&ctx, json_str)
}

fn host_parse_document<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
    budget: &Rc<RefCell<DotenvBudget>>,
) -> Result<Object<'js>> {
    let Some(content) = args.0.first().and_then(read_strict_string) else {
        return err_type(&ctx, "content must be a string");
    };
    if content.len() > MAX_DOTENV_CONTENT_BYTES {
        return err_range(&ctx, "dotenv content exceeds the maximum size");
    }
    let doc = parse_document(&content);
    let bytes = doc.byte_size();
    if !acquire_budget(budget, bytes) {
        return err_range(
            &ctx,
            "open DotenvDocument handle or byte budget exceeds limit",
        );
    }
    let brand = DotenvDocBrand(
        RefCell::new(doc),
        Rc::clone(budget),
        Cell::new(bytes),
        Cell::new(false),
    );
    match Class::instance(ctx.clone(), brand) {
        Ok(cls) => ok_result(&ctx, cls),
        Err(error) => {
            release_budget(budget, bytes);
            Err(error)
        }
    }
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

fn host_doc_create<'js>(ctx: Ctx<'js>, budget: &Rc<RefCell<DotenvBudget>>) -> Result<Object<'js>> {
    if !acquire_budget(budget, 0) {
        return err_range(
            &ctx,
            "open DotenvDocument handle or byte budget exceeds limit",
        );
    }
    let brand = DotenvDocBrand(
        RefCell::new(DotenvDocument::new()),
        Rc::clone(budget),
        Cell::new(0),
        Cell::new(false),
    );
    match Class::instance(ctx.clone(), brand) {
        Ok(cls) => ok_result(&ctx, cls),
        Err(error) => {
            release_budget(budget, 0);
            Err(error)
        }
    }
}

fn host_doc_close<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let brand = cls.borrow();
    if !brand.3.get() {
        let bytes = brand.2.replace(0);
        *brand.0.borrow_mut() = DotenvDocument::new();
        release_budget(&brand.1, bytes);
        brand.3.set(true);
    }
    ok_unit(&ctx)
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
    let reserve = {
        let guard = cls.borrow();
        guard.0.borrow().estimate_set_bytes(&key, &val)
    };
    if let Err(message) =
        commit_doc_mutation(&cls.borrow(), reserve, |doc| doc.set(&key, &val).is_ok())
    {
        return if message.contains("budget") || message.contains("maximum") {
            err_range(&ctx, message)
        } else {
            err_type(&ctx, message)
        };
    }
    ok_unit(&ctx)
}

fn host_doc_remove<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(key) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "key must be a string");
    };
    let mut removed = false;
    if let Err(message) = commit_doc_mutation(&cls.borrow(), 0, |doc| {
        removed = doc.remove(&key);
        true
    }) {
        return err_range(&ctx, message);
    }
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
    if let Err(message) = commit_doc_mutation(&cls.borrow(), 64, |doc| {
        doc.add_blank();
        true
    }) {
        return err_range(&ctx, message);
    }
    ok_unit(&ctx)
}

fn host_doc_add_comment<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(text) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "text must be a string");
    };
    if let Err(message) = commit_doc_mutation(&cls.borrow(), text.len().saturating_add(64), |doc| {
        doc.add_comment(&text);
        true
    }) {
        return err_range(&ctx, message);
    }
    ok_unit(&ctx)
}

fn host_doc_add_inline_comment<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(cls) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(text) = args.0.get(1).and_then(read_strict_string) else {
        return err_type(&ctx, "text must be a string");
    };
    if let Err(message) = commit_doc_mutation(&cls.borrow(), text.len().saturating_add(64), |doc| {
        doc.add_inline_comment(&text);
        true
    }) {
        return err_range(&ctx, message);
    }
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
    let reserve = {
        let guard = cls.borrow();
        guard.0.borrow().estimate_append_bytes(&key, &val)
    };
    if let Err(message) = commit_doc_mutation(&cls.borrow(), reserve, |doc| {
        doc.add_variable(&key, &val).is_ok()
    }) {
        return if message.contains("budget") || message.contains("maximum") {
            err_range(&ctx, message)
        } else {
            err_type(&ctx, message)
        };
    }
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
    let reserve = {
        let guard = cls.borrow();
        guard.0.borrow().estimate_append_bytes(&key, &val)
    };
    if let Err(message) = commit_doc_mutation(&cls.borrow(), reserve, |doc| {
        doc.add_exported_variable(&key, &val).is_ok()
    }) {
        return if message.contains("budget") || message.contains("maximum") {
            err_range(&ctx, message)
        } else {
            err_type(&ctx, message)
        };
    }
    ok_unit(&ctx)
}

fn host_doc_merge<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(target) = doc_handle(args.0.first()) else {
        return err_type(&ctx, "invalid DotenvDocument handle");
    };
    let Some(other) = doc_handle(args.0.get(1)) else {
        return err_type(&ctx, "other must be a DotenvDocument");
    };
    let same = std::ptr::eq(target.get_cell(), other.get_cell());
    // Reserve before either clone. Peak is the source snapshot (same-handle
    // or a detached other document) + the destination rollback clone taken
    // inside `commit_doc_mutation_reserved` + in-place growth. `merge`
    // borrows the snapshot and allocates no pair vector on top of that.
    let peak = if same {
        let guard = target.borrow();
        let doc = guard.0.borrow();
        let bytes = doc.byte_size();
        bytes
            .saturating_mul(2)
            .saturating_add(doc.estimate_merge_bytes(&doc))
    } else {
        let target_guard = target.borrow();
        let other_guard = other.borrow();
        let dst = target_guard.0.borrow();
        let src = other_guard.0.borrow();
        dst.byte_size()
            .saturating_add(src.byte_size())
            .saturating_add(dst.estimate_merge_bytes(&src))
    };
    if let Err(message) = reserve_budget(&target.borrow(), peak) {
        return err_range(&ctx, message);
    }
    let snapshot = other.borrow().0.borrow().clone();
    if let Err(message) = commit_doc_mutation_reserved(&target.borrow(), peak, |doc| {
        doc.merge(&snapshot);
        true
    }) {
        return err_range(&ctx, message);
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
    let doc_budget = Rc::new(RefCell::new(DotenvBudget::default()));
    match env_obj {
        Some(e) => define_own_prop(ctx, &host, "env", e.clone())?,
        None => define_own_prop(ctx, &host, "env", Value::new_null(ctx.clone()))?,
    }
    define_own_prop(ctx, &host, "parse", Function::new(ctx.clone(), host_parse)?)?;
    let parse_doc_budget = Rc::clone(&doc_budget);
    define_own_prop(
        ctx,
        &host,
        "parseDocument",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_parse_document(ctx, args, &parse_doc_budget)
        })?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "stringifyPairs",
        Function::new(ctx.clone(), host_stringify_pairs)?,
    )?;
    let create_budget = Rc::clone(&doc_budget);
    define_own_prop(
        ctx,
        &host,
        "docCreate",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            host_doc_create(ctx, &create_budget)
        })?,
    )?;
    define_own_prop(
        ctx,
        &host,
        "docClose",
        Function::new(ctx.clone(), host_doc_close)?,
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
    let intrinsics = crate::vael::captured_boot_intrinsics(ctx)?;
    for name in [
        "objectKeys",
        "objectGetPrototypeOf",
        "objectGetOwnPropertyDescriptor",
        "objectGetOwnPropertyNames",
        "objectGetOwnPropertySymbols",
        "objectDefineProperty",
        "objectCreate",
        "hasOwn",
        "arrayIsArray",
        "stringCharCodeAt",
        "stringToUpperCase",
        "stringIndexOf",
        "objectFreeze",
        "jsonParse",
        "jsonStringify",
        "isProxy",
        "objectPrototype",
        "arrayPrototype",
        "Error",
        "TypeError",
        "RangeError",
        "Map",
        "mapGet",
        "mapSet",
        "mapHas",
        "mapDelete",
        "reflectApply",
        "Symbol",
        "symbolDispose",
        "numberToString",
    ] {
        let value: Value<'_> = intrinsics.get(name)?;
        define_own_prop(ctx, &host, name, value)?;
    }
    let brand = crate::vael::captured_expand_limit_brand(ctx)?;
    let is_expand_limit: Value<'_> = brand.get("isExpandLimitError")?;
    define_own_prop(ctx, &host, "isExpandLimitError", is_expand_limit)?;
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
