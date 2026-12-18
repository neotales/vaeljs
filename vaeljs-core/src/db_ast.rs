//! Strict V8 plain-object AST decoder for `vael:db` query builders and `sql` fragments.
//!
//! Decodes frozen JS query descriptors synchronously in `FromV8` into owned,
//! `Send + Sync` intermediate ASTs while enforcing strict bounds (`MAX_AST_DEPTH`,
//! `MAX_AST_NODES`) and rejecting proxies, accessor getters, sparse arrays, and
//! non-plain objects without invoking user JS traps. Once the target
//! [`ProviderDialect`] is known, [`ParsedJsQuery::compile`] constructs the
//! corresponding [`neotales_dbapi::query`] AST (`Select`, `Insert`, `Update`,
//! `Delete`) or [`vaeljs_dbapi::SqlSegment`] list as the single compiler truth.

use deno_core::v8;
use vaeljs_dbapi::Value;
use vaeljs_dbapi::ast::{
    AstError, JsCte, JsDelete, JsExpr, JsInsert, JsJoinClause, JsOnConflict, JsOrderBy, JsSelect,
    JsSelectItem, JsSqlSegment, JsTableRef, JsUpdate, MAX_AST_DEPTH, MAX_AST_NODES,
    MAX_BY_DIALECT_OVERRIDES, ParsedJsAst, decode_bin_op, decode_join_kind, decode_lock_mode,
    decode_set_op_kind,
};
use vaeljs_dbapi::query::OrderDir;

use super::{
    DbErrorCode, DbOpError, MAX_BIND_BYTES, MAX_DB_PARAMS, MAX_SAFE_INTEGER_F64, MAX_SQL_LEN,
    copy_v8_string, copy_v8_string_counted, descriptor_data_value, is_plain_object_cached,
    js_value_to_value_cached, own_array_element,
};

fn too_deep_error() -> DbOpError {
    DbOpError::from(AstError::too_deep())
}

struct AstDecoder<'s> {
    depth: usize,
    nodes: usize,
    param_refs: usize,
    /// R14: aggregate bind bytes charged by inline (raw-segment)
    // parameter decodes sharing this AST decode.
    bind_bytes: usize,
    cached_object_proto: Option<v8::Local<'s, v8::Value>>,
}

impl<'s> AstDecoder<'s> {
    const fn new() -> Self {
        Self {
            depth: 0,
            nodes: 0,
            param_refs: 0,
            bind_bytes: 0,
            cached_object_proto: None,
        }
    }

    fn enter(&mut self) -> Result<(), DbOpError> {
        if self.depth >= MAX_AST_DEPTH {
            return Err(too_deep_error());
        }
        if self.nodes >= MAX_AST_NODES {
            return Err(DbOpError::invalid_param(
                "query AST exceeds maximum node limit",
            ));
        }
        self.depth += 1;
        self.nodes += 1;
        Ok(())
    }

    fn exit(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn bump_node(&mut self) -> Result<(), DbOpError> {
        if self.nodes >= MAX_AST_NODES {
            return Err(DbOpError::invalid_param(
                "query AST exceeds maximum node limit",
            ));
        }
        self.nodes += 1;
        Ok(())
    }

    fn bump_params(&mut self, count: usize) -> Result<(), DbOpError> {
        self.param_refs = self
            .param_refs
            .checked_add(count)
            .filter(|&n| n <= MAX_DB_PARAMS)
            .ok_or_else(|| DbOpError::invalid_param("query parameter count exceeds limit"))?;
        Ok(())
    }
}

fn require_plain_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    decoder: &mut AstDecoder<'s>,
    context: &'static str,
) -> Result<v8::Local<'s, v8::Object>, DbOpError> {
    if value.is_proxy() || !value.is_object() {
        return Err(DbOpError::invalid_param(context));
    }
    let object =
        v8::Local::<v8::Object>::try_from(value).map_err(|_| DbOpError::invalid_param(context))?;
    if !is_plain_object_cached(scope, object, value, &mut decoder.cached_object_proto) {
        return Err(DbOpError::invalid_param(context));
    }
    Ok(object)
}

fn require_array<'s>(
    value: v8::Local<'s, v8::Value>,
    context: &'static str,
) -> Result<v8::Local<'s, v8::Array>, DbOpError> {
    if value.is_proxy() || !value.is_array() {
        return Err(DbOpError::invalid_param(context));
    }
    v8::Local::<v8::Array>::try_from(value).map_err(|_| DbOpError::invalid_param(context))
}

fn optional_prop<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, DbOpError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(DbOpError::invalid_param(
            "AST property name allocation failed",
        ));
    };
    let key_name: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key_name) {
        Some(true) => {
            let val = descriptor_data_value(scope, object, key_name)?;
            if val.is_undefined() {
                Ok(None)
            } else {
                Ok(Some(val))
            }
        }
        Some(false) => Ok(None),
        None => Err(DbOpError::invalid_param("failed to inspect AST property")),
    }
}

fn required_prop<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    err_msg: &'static str,
) -> Result<v8::Local<'s, v8::Value>, DbOpError> {
    optional_prop(scope, object, name)?.ok_or_else(|| DbOpError::invalid_param(err_msg))
}

fn read_v8_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    err_msg: &'static str,
) -> Result<String, DbOpError> {
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(DbOpError::invalid_param(err_msg));
    };
    // R15 O(1) precheck: `length()` never flattens, and UTF-8 bytes
    // >= UTF-16 units always, so this rejects BEFORE any transcoding
    // runs on an oversized string.
    if string.length() > MAX_SQL_LEN {
        return Err(DbOpError::invalid_param("AST string exceeds 4 MiB limit"));
    }
    // R15: reuse the counted helper seeded so its remaining budget
    // is exactly `MAX_SQL_LEN`. It counts UTF-8 bytes via bounded
    // `[u16; 4096]` `write_v2` chunks without `utf8_length` (which
    // flattens ropes) and rejects over-cap strings BEFORE the output
    // `String` is allocated; map its aggregate-limit error back to
    // the AST limit message.
    let mut bind_bytes = MAX_BIND_BYTES.saturating_sub(MAX_SQL_LEN);
    copy_v8_string_counted(
        scope,
        string,
        DbErrorCode::InvalidParam,
        err_msg,
        &mut bind_bytes,
    )
    .map_err(|err| {
        if err.message == "aggregate parameter bytes exceed aggregate bind byte limit" {
            DbOpError::invalid_param("AST string exceeds 4 MiB limit")
        } else {
            err
        }
    })
}

fn required_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    err_msg: &'static str,
) -> Result<String, DbOpError> {
    let val = required_prop(scope, object, name, err_msg)?;
    read_v8_string(scope, val, err_msg)
}

fn optional_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    err_msg: &'static str,
) -> Result<Option<String>, DbOpError> {
    match optional_prop(scope, object, name)? {
        Some(val) => read_v8_string(scope, val, err_msg).map(Some),
        None => Ok(None),
    }
}

fn optional_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    err_msg: &'static str,
) -> Result<Option<bool>, DbOpError> {
    match optional_prop(scope, object, name)? {
        Some(val) => {
            if !val.is_boolean() {
                return Err(DbOpError::invalid_param(err_msg));
            }
            Ok(Some(val.boolean_value(scope)))
        }
        None => Ok(None),
    }
}

fn read_non_neg_u64(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    err_msg: &'static str,
) -> Result<u64, DbOpError> {
    if !value.is_number() {
        return Err(DbOpError::invalid_param(err_msg));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(DbOpError::invalid_param(err_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || !(0.0..=MAX_SAFE_INTEGER_F64).contains(&num) {
        return Err(DbOpError::invalid_param(err_msg));
    }
    Ok(num as u64)
}

fn read_index_usize(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    err_msg: &'static str,
) -> Result<usize, DbOpError> {
    let n = read_non_neg_u64(scope, value, err_msg)?;
    usize::try_from(n).map_err(|_| DbOpError::invalid_param(err_msg))
}

fn read_string_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    decoder: &mut AstDecoder<'s>,
    err_msg: &'static str,
) -> Result<Vec<String>, DbOpError> {
    let array = require_array(value, err_msg)?;
    let len = array.length();
    if len as usize > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(len as usize)
        .map_err(|_| DbOpError::invalid_param("AST array allocation failed"))?;
    for i in 0..len {
        decoder.bump_node()?;
        let item = own_array_element(scope, array, i)?;
        out.push(read_v8_string(scope, item, err_msg)?);
    }
    Ok(out)
}

fn own_enumerable_string_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
) -> Result<Vec<(v8::Local<'s, v8::String>, String)>, DbOpError> {
    let Some(keys) = object.get_own_property_names(
        scope,
        v8::GetPropertyNamesArgs {
            mode: v8::KeyCollectionMode::OwnOnly,
            property_filter: v8::PropertyFilter::ONLY_ENUMERABLE | v8::PropertyFilter::SKIP_SYMBOLS,
            index_filter: v8::IndexFilter::IncludeIndices,
            key_conversion: v8::KeyConversionMode::ConvertToString,
        },
    ) else {
        return Err(DbOpError::invalid_param("failed to enumerate AST keys"));
    };
    let len = keys.length();
    if len as usize > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let mut out = Vec::with_capacity(len as usize);
    for idx in 0..len {
        let Some(k_val) = keys.get_index(scope, idx) else {
            return Err(DbOpError::invalid_param("failed to read AST key"));
        };
        let Ok(k_str) = v8::Local::<v8::String>::try_from(k_val) else {
            return Err(DbOpError::invalid_param("AST key must be a string"));
        };
        let name = copy_v8_string(
            scope,
            k_str,
            DbErrorCode::InvalidParam,
            "AST key must be valid UTF-8",
        )?;
        out.push((k_str, name));
    }
    Ok(out)
}

pub(super) fn decode_value_list<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Vec<Value>, DbOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(Vec::new());
    }
    let array = require_array(value, "query parameters must be an array")?;
    let len_u32 = array.length();
    let len = len_u32 as usize;
    if len > MAX_DB_PARAMS {
        return Err(DbOpError::invalid_param(
            "query parameter count exceeds limit",
        ));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| DbOpError::invalid_param("query parameter allocation failed"))?;
    let mut cached_proto = None;
    // R14: aggregate bind-byte budget for this parameter list,
    // charged per payload BEFORE its native copy.
    let mut bind_bytes: usize = 0;
    for idx in 0..len_u32 {
        let item = own_array_element(scope, array, idx)?;
        out.push(js_value_to_value_cached(
            scope,
            item,
            &mut cached_proto,
            &mut bind_bytes,
        )?);
    }
    Ok(out)
}

pub(super) fn decode_ast<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<ParsedJsAst, DbOpError> {
    let mut decoder = AstDecoder::new();
    let obj = require_plain_object(
        scope,
        value,
        &mut decoder,
        "query AST must be a plain object",
    )?;
    let kind = required_string(scope, obj, "kind", "query AST requires a string kind")?;
    match kind.as_str() {
        "select" => decode_select(scope, obj, &mut decoder).map(ParsedJsAst::Select),
        "insert" => decode_insert(scope, obj, &mut decoder).map(ParsedJsAst::Insert),
        "update" => decode_update(scope, obj, &mut decoder).map(ParsedJsAst::Update),
        "delete" => decode_delete(scope, obj, &mut decoder).map(ParsedJsAst::Delete),
        "sql_fragment" => {
            decode_sql_segments(scope, obj, &mut decoder).map(ParsedJsAst::SqlFragment)
        }
        _ => Err(DbOpError::invalid_param("unknown query AST kind")),
    }
}

fn decode_table_ref<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsTableRef, DbOpError> {
    decoder.bump_node()?;
    if value.is_string() {
        let name = read_v8_string(scope, value, "table name must be a string")?;
        return Ok(JsTableRef {
            name,
            schema: None,
            alias: None,
        });
    }
    let obj = require_plain_object(
        scope,
        value,
        decoder,
        "table reference must be a string or plain object",
    )?;
    let name = required_string(scope, obj, "name", "table reference requires a string name")?;
    let schema = optional_string(scope, obj, "schema", "table schema must be a string")?;
    let alias = optional_string(scope, obj, "as", "table alias must be a string")?;
    Ok(JsTableRef {
        name,
        schema,
        alias,
    })
}

fn decode_select_item<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsSelectItem, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        if value.is_string() {
            let col = read_v8_string(scope, value, "select column must be a string")?;
            return Ok(JsSelectItem::Expr {
                expr: JsExpr::Col {
                    table: None,
                    column: col,
                },
                alias: None,
            });
        }
        let obj =
            require_plain_object(scope, value, decoder, "select item must be a plain object")?;
        let kind = required_string(scope, obj, "kind", "select item requires a string kind")?;
        match kind.as_str() {
            "star" => Ok(JsSelectItem::Star),
            "tableStar" => {
                let table =
                    required_string(scope, obj, "table", "tableStar requires a string table")?;
                Ok(JsSelectItem::TableStar(table))
            }
            "expr" => {
                let expr_val = required_prop(scope, obj, "expr", "select item requires expr")?;
                let expr = decode_expr(scope, expr_val, decoder)?;
                let alias = optional_string(scope, obj, "alias", "select alias must be a string")?;
                Ok(JsSelectItem::Expr { expr, alias })
            }
            "col" => {
                let column = required_string(scope, obj, "column", "column ref requires column")?;
                let table =
                    optional_string(scope, obj, "table", "column ref table must be a string")?;
                let alias = optional_string(scope, obj, "alias", "select alias must be a string")?;
                Ok(JsSelectItem::Expr {
                    expr: JsExpr::Col { table, column },
                    alias,
                })
            }
            _ => Err(DbOpError::invalid_param("unknown select item kind")),
        }
    })();
    decoder.exit();
    res
}

fn decode_select_items<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    decoder: &mut AstDecoder<'s>,
) -> Result<Vec<JsSelectItem>, DbOpError> {
    let array = require_array(value, "select items must be an array")?;
    let len = array.length();
    if len as usize > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        let item = own_array_element(scope, array, i)?;
        out.push(decode_select_item(scope, item, decoder)?);
    }
    Ok(out)
}

fn decode_sql_segments<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<Vec<JsSqlSegment>, DbOpError> {
    let seg_val = required_prop(scope, obj, "segments", "sql fragment requires segments")?;
    let array = require_array(seg_val, "sql fragment segments must be an array")?;
    let len = array.length();
    if len as usize > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        decoder.bump_node()?;
        let item = own_array_element(scope, array, i)?;
        let seg_obj =
            require_plain_object(scope, item, decoder, "sql segment must be a plain object")?;
        let kind = required_string(scope, seg_obj, "kind", "sql segment requires kind")?;
        match kind.as_str() {
            "text" => {
                let text = required_string(scope, seg_obj, "text", "text segment requires string")?;
                out.push(JsSqlSegment::Text(text));
            }
            "param" => {
                decoder.bump_params(1)?;
                let idx_val =
                    required_prop(scope, seg_obj, "index", "param segment requires index")?;
                let idx = read_index_usize(scope, idx_val, "param index must be an integer")?;
                out.push(JsSqlSegment::Param(idx));
            }
            "ident" => {
                let column =
                    required_string(scope, seg_obj, "column", "ident segment requires column")?;
                let table = optional_string(
                    scope,
                    seg_obj,
                    "table",
                    "ident segment table must be a string",
                )?;
                out.push(JsSqlSegment::Ident { table, column });
            }
            "raw" => {
                let sql = required_string(scope, seg_obj, "sql", "raw segment requires sql")?;
                let mut param_indices = Vec::new();
                if let Some(p_val) = optional_prop(scope, seg_obj, "paramIndices")? {
                    let p_arr = require_array(p_val, "raw segment paramIndices must be an array")?;
                    let p_len = p_arr.length();
                    decoder.bump_params(p_len as usize)?;
                    param_indices
                        .try_reserve_exact(p_len as usize)
                        .map_err(|_| {
                            DbOpError::invalid_param("query parameter allocation failed")
                        })?;
                    for j in 0..p_len {
                        let iv = own_array_element(scope, p_arr, j)?;
                        param_indices.push(read_index_usize(
                            scope,
                            iv,
                            "raw param index must be an integer",
                        )?);
                    }
                }
                out.push(JsSqlSegment::Raw { sql, param_indices });
            }
            _ => return Err(DbOpError::invalid_param("unknown sql segment kind")),
        }
    }
    Ok(out)
}

fn decode_expr_list<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    decoder: &mut AstDecoder<'s>,
    err_msg: &'static str,
) -> Result<Vec<JsExpr>, DbOpError> {
    let array = require_array(value, err_msg)?;
    let len = array.length();
    if len as usize > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        let item = own_array_element(scope, array, i)?;
        out.push(decode_expr(scope, item, decoder)?);
    }
    Ok(out)
}

#[derive(Clone, Copy)]
enum ExprKindTag {
    Col,
    Param,
    Null,
    Wildcard,
    Excluded,
    Binary,
    And,
    Or,
    Not,
    Neg,
    IsNull,
    IsNotNull,
    In,
    NotIn,
    InSubquery,
    NotInSubquery,
    Between,
    Func,
    Case,
    Subquery,
    Exists,
    Raw,
    SqlFragment,
    ByDialect,
}

#[inline(never)]
fn read_expr_kind<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
) -> Result<ExprKindTag, DbOpError> {
    let kind =
        if let Some(k) = optional_string(scope, obj, "kind", "expression kind must be a string")? {
            k
        } else if let Some(vk) = optional_string(
            scope,
            obj,
            "__vaelDbKind",
            "expression kind must be a string",
        )? {
            match vk.as_str() {
                "column" => "col".to_owned(),
                "sql_fragment" => "sql_fragment".to_owned(),
                _ => return Err(DbOpError::invalid_param("unknown expression AST kind")),
            }
        } else {
            return Err(DbOpError::invalid_param(
                "expression AST node requires kind",
            ));
        };

    match kind.as_str() {
        "col" => Ok(ExprKindTag::Col),
        "param" => Ok(ExprKindTag::Param),
        "null" => Ok(ExprKindTag::Null),
        "wildcard" => Ok(ExprKindTag::Wildcard),
        "excluded" => Ok(ExprKindTag::Excluded),
        "binary" => Ok(ExprKindTag::Binary),
        "and" => Ok(ExprKindTag::And),
        "or" => Ok(ExprKindTag::Or),
        "not" => Ok(ExprKindTag::Not),
        "neg" => Ok(ExprKindTag::Neg),
        "isNull" => Ok(ExprKindTag::IsNull),
        "isNotNull" => Ok(ExprKindTag::IsNotNull),
        "in" => Ok(ExprKindTag::In),
        "notIn" => Ok(ExprKindTag::NotIn),
        "inSubquery" => Ok(ExprKindTag::InSubquery),
        "notInSubquery" => Ok(ExprKindTag::NotInSubquery),
        "between" => Ok(ExprKindTag::Between),
        "func" => Ok(ExprKindTag::Func),
        "case" => Ok(ExprKindTag::Case),
        "subquery" => Ok(ExprKindTag::Subquery),
        "exists" => Ok(ExprKindTag::Exists),
        "raw" => Ok(ExprKindTag::Raw),
        "sql_fragment" => Ok(ExprKindTag::SqlFragment),
        "byDialect" => Ok(ExprKindTag::ByDialect),
        _ => Err(DbOpError::invalid_param("unknown expression AST kind")),
    }
}

#[inline(never)]
fn decode_expr_col<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
) -> Result<JsExpr, DbOpError> {
    let column = required_string(scope, obj, "column", "column expression requires column")?;
    let table = optional_string(
        scope,
        obj,
        "table",
        "column expression table must be a string",
    )?;
    Ok(JsExpr::Col { table, column })
}

#[inline(never)]
fn decode_expr_unary_child<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    err_msg: &'static str,
) -> Result<v8::Local<'s, v8::Value>, DbOpError> {
    required_prop(scope, obj, "expr", err_msg)
}

#[inline(never)]
fn decode_expr_binary<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsExpr, DbOpError> {
    let op_str = required_string(scope, obj, "op", "binary expression requires op")?;
    let op = decode_bin_op(&op_str).map_err(DbOpError::from)?;
    let left_val = required_prop(scope, obj, "left", "binary expression requires left")?;
    let right_val = required_prop(scope, obj, "right", "binary expression requires right")?;
    let left = decode_expr(scope, left_val, decoder)?;
    let right = decode_expr(scope, right_val, decoder)?;
    Ok(JsExpr::Binary {
        op,
        left: Box::new(left),
        right: Box::new(right),
    })
}

#[inline(never)]
fn decode_expr_in_list<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
    negated: bool,
) -> Result<JsExpr, DbOpError> {
    let expr_val = required_prop(scope, obj, "expr", "in expression requires expr")?;
    let list_val = required_prop(scope, obj, "list", "in expression requires list")?;
    let expr = decode_expr(scope, expr_val, decoder)?;
    let list = decode_expr_list(scope, list_val, decoder, "in list must be an array")?;
    Ok(JsExpr::InList {
        expr: Box::new(expr),
        list,
        negated,
    })
}

#[inline(never)]
fn decode_expr_in_subquery<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
    negated: bool,
) -> Result<JsExpr, DbOpError> {
    let expr_val = required_prop(scope, obj, "expr", "inSubquery expression requires expr")?;
    let query_val = required_prop(scope, obj, "query", "inSubquery expression requires query")?;
    let expr = decode_expr(scope, expr_val, decoder)?;
    let query_obj =
        require_plain_object(scope, query_val, decoder, "subquery must be a select AST")?;
    let select = decode_select(scope, query_obj, decoder)?;
    Ok(JsExpr::InSubquery {
        expr: Box::new(expr),
        query: Box::new(select),
        negated,
    })
}

#[inline(never)]
fn decode_expr_between<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsExpr, DbOpError> {
    let expr_val = required_prop(scope, obj, "expr", "between expression requires expr")?;
    let low_val = required_prop(scope, obj, "low", "between expression requires low")?;
    let high_val = required_prop(scope, obj, "high", "between expression requires high")?;
    let negated =
        optional_bool(scope, obj, "negated", "between negated must be a boolean")?.unwrap_or(false);
    Ok(JsExpr::Between {
        expr: Box::new(decode_expr(scope, expr_val, decoder)?),
        low: Box::new(decode_expr(scope, low_val, decoder)?),
        high: Box::new(decode_expr(scope, high_val, decoder)?),
        negated,
    })
}

#[inline(never)]
fn decode_expr_func<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsExpr, DbOpError> {
    let name = required_string(scope, obj, "name", "func expression requires name")?;
    let args = match optional_prop(scope, obj, "args")? {
        Some(args_val) => decode_expr_list(scope, args_val, decoder, "func args must be an array")?,
        None => Vec::new(),
    };
    let distinct =
        optional_bool(scope, obj, "distinct", "func distinct must be a boolean")?.unwrap_or(false);
    Ok(JsExpr::Func {
        name,
        args,
        distinct,
    })
}

#[inline(never)]
fn decode_expr_case<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsExpr, DbOpError> {
    let wt_val = required_prop(scope, obj, "whenThen", "case expression requires whenThen")?;
    let wt_arr = require_array(wt_val, "case whenThen must be an array")?;
    let len = wt_arr.length();
    if len as usize > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let mut when_then = Vec::with_capacity(len as usize);
    for i in 0..len {
        decoder.bump_node()?;
        let arm_val = own_array_element(scope, wt_arr, i)?;
        let arm_obj = require_plain_object(
            scope,
            arm_val,
            decoder,
            "case branch must be a plain object",
        )?;
        let when_val = required_prop(scope, arm_obj, "when", "case branch requires when")?;
        let then_val = required_prop(scope, arm_obj, "then", "case branch requires then")?;
        when_then.push((
            decode_expr(scope, when_val, decoder)?,
            decode_expr(scope, then_val, decoder)?,
        ));
    }
    let else_expr = match optional_prop(scope, obj, "elseExpr")? {
        Some(e_val) => Some(Box::new(decode_expr(scope, e_val, decoder)?)),
        None => None,
    };
    Ok(JsExpr::Case {
        when_then,
        else_expr,
    })
}

#[inline(never)]
fn decode_expr_raw<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsExpr, DbOpError> {
    let sql = required_string(scope, obj, "sql", "raw expression requires sql")?;
    let mut param_indices = Vec::new();
    if let Some(p_val) = optional_prop(scope, obj, "paramIndices")? {
        let p_arr = require_array(p_val, "raw paramIndices must be an array")?;
        let p_len = p_arr.length();
        decoder.bump_params(p_len as usize)?;
        param_indices
            .try_reserve_exact(p_len as usize)
            .map_err(|_| DbOpError::invalid_param("query parameter allocation failed"))?;
        for i in 0..p_len {
            let iv = own_array_element(scope, p_arr, i)?;
            param_indices.push(read_index_usize(
                scope,
                iv,
                "raw param index must be an integer",
            )?);
        }
    }
    let mut inline_params = Vec::new();
    if let Some(p_val) = optional_prop(scope, obj, "params")? {
        let p_arr = require_array(p_val, "query parameters must be an array")?;
        let p_len = p_arr.length();
        decoder.bump_params(p_len as usize)?;
        inline_params
            .try_reserve_exact(p_len as usize)
            .map_err(|_| DbOpError::invalid_param("query parameter allocation failed"))?;
        for i in 0..p_len {
            let item = own_array_element(scope, p_arr, i)?;
            inline_params.push(js_value_to_value_cached(
                scope,
                item,
                &mut decoder.cached_object_proto,
                &mut decoder.bind_bytes,
            )?);
        }
    }
    Ok(JsExpr::Raw {
        sql,
        param_indices,
        inline_params,
    })
}

#[inline(never)]
fn decode_expr_by_dialect<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsExpr, DbOpError> {
    let default = match optional_prop(scope, obj, "default")? {
        Some(d_val) => Some(Box::new(decode_expr(scope, d_val, decoder)?)),
        None => None,
    };
    let mut overrides = Vec::new();
    if let Some(ov_val) = optional_prop(scope, obj, "overrides")? {
        let ov_arr = require_array(ov_val, "byDialect overrides must be an array")?;
        let len = ov_arr.length();
        if len as usize > MAX_BY_DIALECT_OVERRIDES {
            return Err(DbOpError::invalid_param(
                "byDialect overrides exceed dialect count",
            ));
        }
        for i in 0..len {
            decoder.bump_node()?;
            let entry_val = own_array_element(scope, ov_arr, i)?;
            let entry_obj = require_plain_object(
                scope,
                entry_val,
                decoder,
                "byDialect override must be a plain object",
            )?;
            let dialect = required_string(
                scope,
                entry_obj,
                "dialect",
                "byDialect override requires dialect",
            )?;
            let expr_val =
                required_prop(scope, entry_obj, "expr", "byDialect override requires expr")?;
            overrides.push((dialect, decode_expr(scope, expr_val, decoder)?));
        }
    }
    Ok(JsExpr::ByDialect { default, overrides })
}

#[inline(never)]
fn decode_expr<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsExpr, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let obj = require_plain_object(
            scope,
            value,
            decoder,
            "expression AST node must be a plain object",
        )?;
        let tag = read_expr_kind(scope, obj)?;
        match tag {
            ExprKindTag::Col => decode_expr_col(scope, obj),
            ExprKindTag::Param => {
                decoder.bump_params(1)?;
                let idx_val =
                    required_prop(scope, obj, "index", "param expression requires index")?;
                let idx =
                    read_index_usize(scope, idx_val, "param index must be a non-negative integer")?;
                Ok(JsExpr::Param(idx))
            }
            ExprKindTag::Null => Ok(JsExpr::Null),
            ExprKindTag::Wildcard => Ok(JsExpr::Wildcard),
            ExprKindTag::Excluded => Ok(JsExpr::Excluded(required_string(
                scope,
                obj,
                "column",
                "excluded expression requires column",
            )?)),
            ExprKindTag::Binary => decode_expr_binary(scope, obj, decoder),
            ExprKindTag::And => {
                let items_val =
                    required_prop(scope, obj, "items", "and expression requires items")?;
                Ok(JsExpr::And(decode_expr_list(
                    scope,
                    items_val,
                    decoder,
                    "and items must be an array",
                )?))
            }
            ExprKindTag::Or => {
                let items_val = required_prop(scope, obj, "items", "or expression requires items")?;
                Ok(JsExpr::Or(decode_expr_list(
                    scope,
                    items_val,
                    decoder,
                    "or items must be an array",
                )?))
            }
            ExprKindTag::Not => {
                let child = decode_expr_unary_child(scope, obj, "not expression requires expr")?;
                Ok(JsExpr::Not(Box::new(decode_expr(scope, child, decoder)?)))
            }
            ExprKindTag::Neg => {
                let child = decode_expr_unary_child(scope, obj, "neg expression requires expr")?;
                Ok(JsExpr::Neg(Box::new(decode_expr(scope, child, decoder)?)))
            }
            ExprKindTag::IsNull => {
                let child = decode_expr_unary_child(scope, obj, "isNull expression requires expr")?;
                Ok(JsExpr::IsNull(Box::new(decode_expr(
                    scope, child, decoder,
                )?)))
            }
            ExprKindTag::IsNotNull => {
                let child =
                    decode_expr_unary_child(scope, obj, "isNotNull expression requires expr")?;
                Ok(JsExpr::IsNotNull(Box::new(decode_expr(
                    scope, child, decoder,
                )?)))
            }
            ExprKindTag::In => decode_expr_in_list(scope, obj, decoder, false),
            ExprKindTag::NotIn => decode_expr_in_list(scope, obj, decoder, true),
            ExprKindTag::InSubquery => decode_expr_in_subquery(scope, obj, decoder, false),
            ExprKindTag::NotInSubquery => decode_expr_in_subquery(scope, obj, decoder, true),
            ExprKindTag::Between => decode_expr_between(scope, obj, decoder),
            ExprKindTag::Func => decode_expr_func(scope, obj, decoder),
            ExprKindTag::Case => decode_expr_case(scope, obj, decoder),
            ExprKindTag::Subquery => {
                let query_val =
                    required_prop(scope, obj, "query", "subquery expression requires query")?;
                let query_obj = require_plain_object(
                    scope,
                    query_val,
                    decoder,
                    "subquery must be a select AST",
                )?;
                Ok(JsExpr::Subquery(Box::new(decode_select(
                    scope, query_obj, decoder,
                )?)))
            }
            ExprKindTag::Exists => {
                let query_val =
                    required_prop(scope, obj, "query", "exists expression requires query")?;
                let query_obj =
                    require_plain_object(scope, query_val, decoder, "exists must be a select AST")?;
                Ok(JsExpr::Exists(Box::new(decode_select(
                    scope, query_obj, decoder,
                )?)))
            }
            ExprKindTag::Raw => decode_expr_raw(scope, obj, decoder),
            ExprKindTag::SqlFragment => Ok(JsExpr::SqlFragment(decode_sql_segments(
                scope, obj, decoder,
            )?)),
            ExprKindTag::ByDialect => decode_expr_by_dialect(scope, obj, decoder),
        }
    })();
    decoder.exit();
    res
}

fn decode_select<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsSelect, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let mut ctes = Vec::new();
        if let Some(ctes_val) = optional_prop(scope, obj, "ctes")? {
            let arr = require_array(ctes_val, "ctes must be an array")?;
            let len = arr.length();
            if len as usize > MAX_AST_NODES {
                return Err(DbOpError::invalid_param(
                    "query AST exceeds maximum node limit",
                ));
            }
            for i in 0..len {
                decoder.bump_node()?;
                let item = own_array_element(scope, arr, i)?;
                let cte_obj =
                    require_plain_object(scope, item, decoder, "CTE must be a plain object")?;
                let name = required_string(scope, cte_obj, "name", "CTE requires a string name")?;
                let recursive = optional_bool(
                    scope,
                    cte_obj,
                    "recursive",
                    "CTE recursive must be a boolean",
                )?
                .unwrap_or(false);
                let q_val = required_prop(scope, cte_obj, "query", "CTE requires query")?;
                let q_obj =
                    require_plain_object(scope, q_val, decoder, "CTE query must be a select AST")?;
                let query = decode_select(scope, q_obj, decoder)?;
                ctes.push(JsCte {
                    name,
                    recursive,
                    query: Box::new(query),
                });
            }
        }

        let distinct = optional_bool(scope, obj, "distinct", "select distinct must be a boolean")?
            .unwrap_or(false);

        let items = match optional_prop(scope, obj, "items")? {
            Some(items_val) => decode_select_items(scope, items_val, decoder)?,
            None => Vec::new(),
        };

        let from = match optional_prop(scope, obj, "from")? {
            Some(from_val) => Some(decode_table_ref(scope, from_val, decoder)?),
            None => None,
        };

        let mut joins = Vec::new();
        if let Some(joins_val) = optional_prop(scope, obj, "joins")? {
            let arr = require_array(joins_val, "joins must be an array")?;
            let len = arr.length();
            if len as usize > MAX_AST_NODES {
                return Err(DbOpError::invalid_param(
                    "query AST exceeds maximum node limit",
                ));
            }
            for i in 0..len {
                decoder.bump_node()?;
                let item = own_array_element(scope, arr, i)?;
                let j_obj =
                    require_plain_object(scope, item, decoder, "join must be a plain object")?;
                let kind_str = required_string(scope, j_obj, "kind", "join requires kind")?;
                let kind = decode_join_kind(&kind_str).map_err(DbOpError::from)?;
                let tbl_val = required_prop(scope, j_obj, "table", "join requires table")?;
                let table = decode_table_ref(scope, tbl_val, decoder)?;
                let on = match optional_prop(scope, j_obj, "on")? {
                    Some(on_val) => Some(decode_expr(scope, on_val, decoder)?),
                    None => None,
                };
                joins.push(JsJoinClause { kind, table, on });
            }
        }

        let where_expr = match optional_prop(scope, obj, "where")? {
            Some(w_val) => Some(decode_expr(scope, w_val, decoder)?),
            None => None,
        };

        let group_by = match optional_prop(scope, obj, "groupBy")? {
            Some(gb_val) => decode_expr_list(scope, gb_val, decoder, "groupBy must be an array")?,
            None => Vec::new(),
        };

        let having = match optional_prop(scope, obj, "having")? {
            Some(h_val) => Some(decode_expr(scope, h_val, decoder)?),
            None => None,
        };

        let mut order_by = Vec::new();
        if let Some(ob_val) = optional_prop(scope, obj, "orderBy")? {
            let arr = require_array(ob_val, "orderBy must be an array")?;
            let len = arr.length();
            if len as usize > MAX_AST_NODES {
                return Err(DbOpError::invalid_param(
                    "query AST exceeds maximum node limit",
                ));
            }
            for i in 0..len {
                decoder.bump_node()?;
                let item = own_array_element(scope, arr, i)?;
                let ob_obj = require_plain_object(
                    scope,
                    item,
                    decoder,
                    "orderBy item must be a plain object",
                )?;
                let expr_val = required_prop(scope, ob_obj, "expr", "orderBy item requires expr")?;
                let expr = decode_expr(scope, expr_val, decoder)?;
                let dir =
                    match optional_string(scope, ob_obj, "dir", "orderBy dir must be asc or desc")?
                        .as_deref()
                    {
                        None | Some("asc") => OrderDir::Asc,
                        Some("desc") => OrderDir::Desc,
                        Some(_) => {
                            return Err(DbOpError::invalid_param(
                                "orderBy dir must be asc or desc",
                            ));
                        }
                    };
                let nulls_first = match optional_string(
                    scope,
                    ob_obj,
                    "nulls",
                    "orderBy nulls must be first or last",
                )?
                .as_deref()
                {
                    None => None,
                    Some("first") => Some(true),
                    Some("last") => Some(false),
                    Some(_) => {
                        return Err(DbOpError::invalid_param(
                            "orderBy nulls must be first or last",
                        ));
                    }
                };
                order_by.push(JsOrderBy {
                    expr,
                    dir,
                    nulls_first,
                });
            }
        }

        let limit = match optional_prop(scope, obj, "limit")? {
            Some(l_val) => Some(read_non_neg_u64(
                scope,
                l_val,
                "limit must be a non-negative integer",
            )?),
            None => None,
        };

        let offset = match optional_prop(scope, obj, "offset")? {
            Some(o_val) => Some(read_non_neg_u64(
                scope,
                o_val,
                "offset must be a non-negative integer",
            )?),
            None => None,
        };

        let lock =
            match optional_string(scope, obj, "lock", "lock mode must be a string")?.as_deref() {
                None => None,
                Some(mode) => Some(decode_lock_mode(mode).map_err(DbOpError::from)?),
            };

        let mut set_ops = Vec::new();
        if let Some(so_val) = optional_prop(scope, obj, "setOps")? {
            let arr = require_array(so_val, "setOps must be an array")?;
            let len = arr.length();
            if len as usize > MAX_AST_NODES {
                return Err(DbOpError::invalid_param(
                    "query AST exceeds maximum node limit",
                ));
            }
            for i in 0..len {
                decoder.bump_node()?;
                let item = own_array_element(scope, arr, i)?;
                let so_obj = require_plain_object(
                    scope,
                    item,
                    decoder,
                    "setOp item must be a plain object",
                )?;
                let op_str = required_string(scope, so_obj, "op", "setOp requires op")?;
                let op_kind = decode_set_op_kind(&op_str).map_err(DbOpError::from)?;
                let q_val = required_prop(scope, so_obj, "query", "setOp requires query")?;
                let q_obj = require_plain_object(
                    scope,
                    q_val,
                    decoder,
                    "setOp query must be a select AST",
                )?;
                let query = decode_select(scope, q_obj, decoder)?;
                set_ops.push((op_kind, query));
            }
        }

        Ok(JsSelect {
            ctes,
            distinct,
            items,
            from,
            joins,
            where_expr,
            group_by,
            having,
            order_by,
            limit,
            offset,
            lock,
            set_ops,
        })
    })();
    decoder.exit();
    res
}

fn decode_conflict_set_map<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<Vec<(String, JsExpr)>, DbOpError> {
    let mut out = Vec::new();
    for (k_str, name) in own_enumerable_string_keys(scope, obj)? {
        let val = descriptor_data_value(scope, obj, k_str.into())?;
        let expr = decode_expr(scope, val, decoder)?;
        out.push((name, expr));
    }
    Ok(out)
}

fn decode_insert<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsInsert, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let tbl_val = required_prop(scope, obj, "table", "insert AST requires table")?;
        let table = decode_table_ref(scope, tbl_val, decoder)?;

        let columns = match optional_prop(scope, obj, "columns")? {
            Some(c_val) => read_string_array(
                scope,
                c_val,
                decoder,
                "insert columns must be a string array",
            )?,
            None => Vec::new(),
        };

        let rows_val = required_prop(scope, obj, "rows", "insert AST requires rows")?;
        let rows_arr = require_array(rows_val, "insert rows must be an array")?;
        let r_len = rows_arr.length();
        if r_len as usize > MAX_AST_NODES {
            return Err(DbOpError::invalid_param(
                "query AST exceeds maximum node limit",
            ));
        }
        let mut rows = Vec::with_capacity(r_len as usize);
        for i in 0..r_len {
            let row_val = own_array_element(scope, rows_arr, i)?;
            rows.push(decode_expr_list(
                scope,
                row_val,
                decoder,
                "insert row must be an array of expressions",
            )?);
        }

        let on_conflict = match optional_prop(scope, obj, "onConflict")? {
            Some(oc_val) => {
                let oc_obj = require_plain_object(
                    scope,
                    oc_val,
                    decoder,
                    "onConflict must be a plain object",
                )?;
                let mode = required_string(scope, oc_obj, "mode", "onConflict requires mode")?;
                match mode.as_str() {
                    "ignore" => {
                        let target = match optional_prop(scope, oc_obj, "target")? {
                            Some(t_val) => read_string_array(
                                scope,
                                t_val,
                                decoder,
                                "onConflict target must be a string array",
                            )?,
                            None => Vec::new(),
                        };
                        Some(JsOnConflict::Ignore { target })
                    }
                    "update" => {
                        let t_val = required_prop(
                            scope,
                            oc_obj,
                            "target",
                            "onConflict update requires target",
                        )?;
                        let target = read_string_array(
                            scope,
                            t_val,
                            decoder,
                            "onConflict target must be a string array",
                        )?;
                        let columns = match optional_prop(scope, oc_obj, "columns")? {
                            Some(c_val) => read_string_array(
                                scope,
                                c_val,
                                decoder,
                                "onConflict columns must be a string array",
                            )?,
                            None => Vec::new(),
                        };
                        let set = match optional_prop(scope, oc_obj, "set")? {
                            Some(s_val) => {
                                let s_obj = require_plain_object(
                                    scope,
                                    s_val,
                                    decoder,
                                    "onConflict set must be a plain object",
                                )?;
                                decode_conflict_set_map(scope, s_obj, decoder)?
                            }
                            None => Vec::new(),
                        };
                        Some(JsOnConflict::Update {
                            target,
                            columns,
                            set,
                        })
                    }
                    "insertIgnore" => Some(JsOnConflict::InsertIgnore),
                    "onDuplicateKeyUpdate" => {
                        let columns = match optional_prop(scope, oc_obj, "columns")? {
                            Some(c_val) => read_string_array(
                                scope,
                                c_val,
                                decoder,
                                "onDuplicateKeyUpdate columns must be a string array",
                            )?,
                            None => Vec::new(),
                        };
                        let set = match optional_prop(scope, oc_obj, "set")? {
                            Some(s_val) => {
                                let s_obj = require_plain_object(
                                    scope,
                                    s_val,
                                    decoder,
                                    "onDuplicateKeyUpdate set must be a plain object",
                                )?;
                                decode_conflict_set_map(scope, s_obj, decoder)?
                            }
                            None => Vec::new(),
                        };
                        Some(JsOnConflict::OnDuplicateKeyUpdate { columns, set })
                    }
                    _ => return Err(DbOpError::invalid_param("unknown onConflict mode")),
                }
            }
            None => None,
        };

        let returning = match optional_prop(scope, obj, "returning")? {
            Some(ret_val) => decode_select_items(scope, ret_val, decoder)?,
            None => Vec::new(),
        };

        Ok(JsInsert {
            table,
            columns,
            rows,
            on_conflict,
            returning,
        })
    })();
    decoder.exit();
    res
}

fn decode_update<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsUpdate, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let tbl_val = required_prop(scope, obj, "table", "update AST requires table")?;
        let table = decode_table_ref(scope, tbl_val, decoder)?;

        let assign_val =
            required_prop(scope, obj, "assignments", "update AST requires assignments")?;
        let assign_arr = require_array(assign_val, "update assignments must be an array")?;
        let len = assign_arr.length();
        if len as usize > MAX_AST_NODES {
            return Err(DbOpError::invalid_param(
                "query AST exceeds maximum node limit",
            ));
        }
        let mut assignments = Vec::with_capacity(len as usize);
        for i in 0..len {
            decoder.bump_node()?;
            let item = own_array_element(scope, assign_arr, i)?;
            let a_obj = require_plain_object(
                scope,
                item,
                decoder,
                "update assignment must be a plain object",
            )?;
            let col = required_string(scope, a_obj, "column", "update assignment requires column")?;
            let val = required_prop(scope, a_obj, "value", "update assignment requires value")?;
            let expr = decode_expr(scope, val, decoder)?;
            assignments.push((col, expr));
        }

        let where_expr = match optional_prop(scope, obj, "where")? {
            Some(w_val) => Some(decode_expr(scope, w_val, decoder)?),
            None => None,
        };
        let unfiltered = optional_bool(
            scope,
            obj,
            "unfiltered",
            "update unfiltered must be a boolean",
        )?
        .unwrap_or(false);
        let returning = match optional_prop(scope, obj, "returning")? {
            Some(ret_val) => decode_select_items(scope, ret_val, decoder)?,
            None => Vec::new(),
        };

        Ok(JsUpdate {
            table,
            assignments,
            where_expr,
            unfiltered,
            returning,
        })
    })();
    decoder.exit();
    res
}

fn decode_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    decoder: &mut AstDecoder<'s>,
) -> Result<JsDelete, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let tbl_val = required_prop(scope, obj, "table", "delete AST requires table")?;
        let table = decode_table_ref(scope, tbl_val, decoder)?;

        let where_expr = match optional_prop(scope, obj, "where")? {
            Some(w_val) => Some(decode_expr(scope, w_val, decoder)?),
            None => None,
        };
        let unfiltered = optional_bool(
            scope,
            obj,
            "unfiltered",
            "delete unfiltered must be a boolean",
        )?
        .unwrap_or(false);
        let returning = match optional_prop(scope, obj, "returning")? {
            Some(ret_val) => decode_select_items(scope, ret_val, decoder)?,
            None => Vec::new(),
        };

        Ok(JsDelete {
            table,
            where_expr,
            unfiltered,
            returning,
        })
    })();
    decoder.exit();
    res
}
