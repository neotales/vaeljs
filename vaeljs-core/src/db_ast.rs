//! Strict V8 plain-object AST decoder for `vael:db` query builders and `sql` fragments.
//!
//! Decodes frozen JS query descriptors synchronously in `FromV8` into owned,
//! `Send + Sync` intermediate ASTs while enforcing strict bounds (`MAX_AST_DEPTH`,
//! `MAX_AST_NODES`) and rejecting proxies, accessor getters, sparse arrays, and
//! non-plain objects without invoking user JS traps. Once the target
//! [`ProviderDialect`] is known, [`ParsedJsQuery::compile`] constructs the
//! corresponding [`neotales_dbapi::query`] AST (`Select`, `Insert`, `Update`,
//! `Delete`) or [`vaeljs_dbapi::SqlSegment`] list as the single compiler truth.

use std::collections::BTreeSet;

use deno_core::v8;
use vaeljs_dbapi::query::{
    ColumnRef, Delete, Expr, Ident, Insert, JoinKind, LockMode, OrderBy, OrderDir, Query, Select,
    SelectItem, TableRef, Update, dialect_for,
};
use vaeljs_dbapi::{
    Param, ProviderDialect, SqlSegment, Value, compile_raw_fragment_for_dialect, compile_segments,
};

use super::{
    DbErrorCode, DbOpError, MAX_DB_PARAMS, MAX_SAFE_INTEGER_F64, MAX_SQL_LEN, copy_v8_string,
    descriptor_data_value, is_plain_object_cached, js_value_to_value_cached, own_array_element,
    provider_dialect_from_str,
};

/// Maximum AST nesting depth accepted from JavaScript.
pub(super) const MAX_AST_DEPTH: usize = 128;

/// Maximum total AST nodes accepted for a single query.
pub(super) const MAX_AST_NODES: usize = 4_096;

#[derive(Clone, Debug)]
pub(super) struct JsTableRef {
    pub(super) name: String,
    pub(super) schema: Option<String>,
    pub(super) alias: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) enum JsSelectItem {
    Star,
    TableStar(String),
    Expr { expr: JsExpr, alias: Option<String> },
}

#[derive(Clone, Debug)]
pub(super) enum JsSqlSegment {
    Text(String),
    Param(usize),
    Ident {
        table: Option<String>,
        column: String,
    },
    Raw {
        sql: String,
        param_indices: Vec<usize>,
    },
}

#[derive(Clone, Debug)]
pub(super) enum JsExpr {
    Col {
        table: Option<String>,
        column: String,
    },
    Param(usize),
    Null,
    Wildcard,
    Excluded(String),
    Binary {
        op: JsBinOp,
        left: Box<Self>,
        right: Box<Self>,
    },
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
    Neg(Box<Self>),
    IsNull(Box<Self>),
    IsNotNull(Box<Self>),
    InList {
        expr: Box<Self>,
        list: Vec<Self>,
        negated: bool,
    },
    InSubquery {
        expr: Box<Self>,
        query: Box<JsSelect>,
        negated: bool,
    },
    Between {
        expr: Box<Self>,
        low: Box<Self>,
        high: Box<Self>,
        negated: bool,
    },
    Func {
        name: String,
        args: Vec<Self>,
        distinct: bool,
    },
    Case {
        when_then: Vec<(Self, Self)>,
        else_expr: Option<Box<Self>>,
    },
    Subquery(Box<JsSelect>),
    Exists(Box<JsSelect>),
    Raw {
        sql: String,
        param_indices: Vec<usize>,
        inline_params: Vec<Value>,
    },
    SqlFragment(Vec<JsSqlSegment>),
    ByDialect {
        default: Option<Box<Self>>,
        overrides: Vec<(String, Self)>,
    },
}

#[derive(Clone, Copy, Debug)]
pub(super) enum JsBinOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Like,
    NotLike,
    ILike,
    NotILike,
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Debug)]
pub(super) struct JsJoinClause {
    pub(super) kind: JoinKind,
    pub(super) table: JsTableRef,
    pub(super) on: Option<JsExpr>,
}

#[derive(Clone, Debug)]
pub(super) struct JsCte {
    pub(super) name: String,
    pub(super) recursive: bool,
    pub(super) query: Box<JsSelect>,
}

#[derive(Clone, Debug)]
pub(super) struct JsOrderBy {
    pub(super) expr: JsExpr,
    pub(super) dir: OrderDir,
    pub(super) nulls_first: Option<bool>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum JsSetOpKind {
    Union,
    UnionAll,
    Intersect,
    Except,
}

#[derive(Clone, Debug)]
pub(super) struct JsSelect {
    pub(super) ctes: Vec<JsCte>,
    pub(super) distinct: bool,
    pub(super) items: Vec<JsSelectItem>,
    pub(super) from: Option<JsTableRef>,
    pub(super) joins: Vec<JsJoinClause>,
    pub(super) where_expr: Option<JsExpr>,
    pub(super) group_by: Vec<JsExpr>,
    pub(super) having: Option<JsExpr>,
    pub(super) order_by: Vec<JsOrderBy>,
    pub(super) limit: Option<u64>,
    pub(super) offset: Option<u64>,
    pub(super) lock: Option<LockMode>,
    pub(super) set_ops: Vec<(JsSetOpKind, JsSelect)>,
}

#[derive(Clone, Debug)]
pub(super) enum JsOnConflict {
    Ignore {
        target: Vec<String>,
    },
    Update {
        target: Vec<String>,
        columns: Vec<String>,
        set: Vec<(String, JsExpr)>,
    },
    InsertIgnore,
    OnDuplicateKeyUpdate {
        columns: Vec<String>,
        set: Vec<(String, JsExpr)>,
    },
}

#[derive(Clone, Debug)]
pub(super) struct JsInsert {
    pub(super) table: JsTableRef,
    pub(super) columns: Vec<String>,
    pub(super) rows: Vec<Vec<JsExpr>>,
    pub(super) on_conflict: Option<JsOnConflict>,
    pub(super) returning: Vec<JsSelectItem>,
}

#[derive(Clone, Debug)]
pub(super) struct JsUpdate {
    pub(super) table: JsTableRef,
    pub(super) assignments: Vec<(String, JsExpr)>,
    pub(super) where_expr: Option<JsExpr>,
    pub(super) unfiltered: bool,
    pub(super) returning: Vec<JsSelectItem>,
}

#[derive(Clone, Debug)]
pub(super) struct JsDelete {
    pub(super) table: JsTableRef,
    pub(super) where_expr: Option<JsExpr>,
    pub(super) unfiltered: bool,
    pub(super) returning: Vec<JsSelectItem>,
}

#[derive(Clone, Debug)]
pub(super) enum ParsedJsAst {
    Select(JsSelect),
    Insert(JsInsert),
    Update(JsUpdate),
    Delete(JsDelete),
    SqlFragment(Vec<JsSqlSegment>),
}

#[derive(Clone, Debug)]
pub(super) struct ParsedJsQuery {
    pub(super) ast: ParsedJsAst,
    pub(super) params: Vec<Value>,
}

pub(super) enum CompiledJsQuery {
    Select(Select),
    Insert(Insert),
    Update(Update),
    Delete(Delete),
    SqlSegments(Vec<SqlSegment>),
}

impl CompiledJsQuery {
    pub(super) fn as_query(&self) -> Option<&dyn Query> {
        match self {
            Self::Select(q) => Some(q),
            Self::Insert(q) => Some(q),
            Self::Update(q) => Some(q),
            Self::Delete(q) => Some(q),
            Self::SqlSegments(_) => None,
        }
    }
}

const fn too_deep_error() -> DbOpError {
    DbOpError {
        code: DbErrorCode::InvalidParam,
        message: "query AST exceeds maximum nesting depth",
        database_kind: Some("InvalidArgument"),
        reason: Some("ExpressionTooDeep"),
        constraint_kind: None,
    }
}

fn from_query_err(err: impl Into<vaeljs_dbapi::Error>) -> DbOpError {
    DbOpError::from(err.into())
}

struct AstDecoder<'s> {
    depth: usize,
    nodes: usize,
    param_refs: usize,
    cached_object_proto: Option<v8::Local<'s, v8::Value>>,
}

impl<'s> AstDecoder<'s> {
    const fn new() -> Self {
        Self {
            depth: 0,
            nodes: 0,
            param_refs: 0,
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

fn read_v8_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    err_msg: &'static str,
) -> Result<String, DbOpError> {
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(DbOpError::invalid_param(err_msg));
    };
    if string.utf8_length(scope) > MAX_SQL_LEN {
        return Err(DbOpError::invalid_param("AST string exceeds 4 MiB limit"));
    }
    copy_v8_string(scope, string, DbErrorCode::InvalidParam, err_msg)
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
    for idx in 0..len_u32 {
        let item = own_array_element(scope, array, idx)?;
        out.push(js_value_to_value_cached(scope, item, &mut cached_proto)?);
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

fn decode_bin_op(op: &str) -> Result<JsBinOp, DbOpError> {
    match op {
        "eq" | "=" | "==" => Ok(JsBinOp::Eq),
        "ne" | "!=" | "<>" => Ok(JsBinOp::Ne),
        "lt" | "<" => Ok(JsBinOp::Lt),
        "lte" | "le" | "<=" => Ok(JsBinOp::Le),
        "gt" | ">" => Ok(JsBinOp::Gt),
        "gte" | "ge" | ">=" => Ok(JsBinOp::Ge),
        "like" => Ok(JsBinOp::Like),
        "notLike" => Ok(JsBinOp::NotLike),
        "ilike" | "iLike" => Ok(JsBinOp::ILike),
        "notIlike" | "notILike" => Ok(JsBinOp::NotILike),
        "add" | "+" => Ok(JsBinOp::Add),
        "sub" | "-" => Ok(JsBinOp::Sub),
        "mul" | "*" => Ok(JsBinOp::Mul),
        "div" | "/" => Ok(JsBinOp::Div),
        _ => Err(DbOpError::invalid_param(
            "unknown binary expression operator",
        )),
    }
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
    let op = decode_bin_op(&op_str)?;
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
        if len as usize > 32 {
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
                let kind = match kind_str.as_str() {
                    "inner" => JoinKind::Inner,
                    "left" => JoinKind::Left,
                    "right" => JoinKind::Right,
                    "full" => JoinKind::Full,
                    "cross" => JoinKind::Cross,
                    _ => return Err(DbOpError::invalid_param("unknown join kind")),
                };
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
                Some("forUpdate" | "update") => Some(LockMode::ForUpdate),
                Some("forShare" | "share") => Some(LockMode::ForShare),
                Some("skipLocked") => Some(LockMode::ForUpdateSkipLocked),
                Some("nowait") => Some(LockMode::ForUpdateNoWait),
                Some(_) => return Err(DbOpError::invalid_param("unknown select lock mode")),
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
                let op_kind = match op_str.as_str() {
                    "union" => JsSetOpKind::Union,
                    "unionAll" => JsSetOpKind::UnionAll,
                    "intersect" => JsSetOpKind::Intersect,
                    "except" => JsSetOpKind::Except,
                    _ => return Err(DbOpError::invalid_param("unknown setOp kind")),
                };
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

impl ParsedJsQuery {
    pub(super) fn compile(self, dialect: ProviderDialect) -> Result<CompiledJsQuery, DbOpError> {
        let params = &self.params;
        match self.ast {
            ParsedJsAst::Select(sel) => {
                compile_select(sel, params, dialect).map(CompiledJsQuery::Select)
            }
            ParsedJsAst::Insert(ins) => {
                compile_insert(ins, params, dialect).map(CompiledJsQuery::Insert)
            }
            ParsedJsAst::Update(upd) => {
                compile_update(upd, params, dialect).map(CompiledJsQuery::Update)
            }
            ParsedJsAst::Delete(del) => {
                compile_delete(del, params, dialect).map(CompiledJsQuery::Delete)
            }
            ParsedJsAst::SqlFragment(segs) => {
                compile_js_segments(&segs, params).map(CompiledJsQuery::SqlSegments)
            }
        }
    }
}

fn compile_table_ref(t: JsTableRef) -> Result<TableRef, DbOpError> {
    let mut table = match t.schema {
        Some(schema) => TableRef::with_schema(schema, t.name).map_err(from_query_err)?,
        None => TableRef::new(t.name).map_err(from_query_err)?,
    };
    if let Some(alias) = t.alias {
        table = table.alias(alias).map_err(from_query_err)?;
    }
    Ok(table)
}

fn compile_select_item(
    item: JsSelectItem,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<SelectItem, DbOpError> {
    match item {
        JsSelectItem::Star => Ok(SelectItem::Star),
        JsSelectItem::TableStar(tbl) => Ok(SelectItem::TableStar(
            Ident::new(tbl).map_err(from_query_err)?,
        )),
        JsSelectItem::Expr { expr, alias } => {
            let compiled_expr = compile_expr(expr, params, dialect)?;
            match alias {
                Some(a) => compiled_expr.alias(a).map_err(from_query_err),
                None => Ok(SelectItem::from(compiled_expr)),
            }
        }
    }
}

fn lookup_param(params: &[Value], idx: usize) -> Result<Value, DbOpError> {
    params
        .get(idx)
        .cloned()
        .ok_or_else(|| DbOpError::invalid_param("AST parameter index is out of bounds"))
}

fn compile_js_segments(
    segments: &[JsSqlSegment],
    params: &[Value],
) -> Result<Vec<SqlSegment>, DbOpError> {
    let mut out = Vec::with_capacity(segments.len());
    for seg in segments {
        match seg {
            JsSqlSegment::Text(text) => out.push(SqlSegment::Text(text.clone())),
            JsSqlSegment::Param(idx) => {
                let val = lookup_param(params, *idx)?;
                out.push(SqlSegment::Param(Param::from_value(val)));
            }
            JsSqlSegment::Ident { table, column } => {
                out.push(SqlSegment::Ident {
                    table: table.clone(),
                    column: column.clone(),
                });
            }
            JsSqlSegment::Raw { sql, param_indices } => {
                let mut raw_params = Vec::with_capacity(param_indices.len());
                for &idx in param_indices {
                    raw_params.push(Param::from_value(lookup_param(params, idx)?));
                }
                out.push(SqlSegment::Raw {
                    sql: sql.clone(),
                    params: raw_params,
                });
            }
        }
    }
    Ok(out)
}

fn compile_sql_fragment_to_expr(
    segments: Vec<JsSqlSegment>,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Expr, DbOpError> {
    let seg_count = segments.len();
    let is_single_raw =
        seg_count == 1 && matches!(segments.first(), Some(JsSqlSegment::Raw { .. }));
    let sql_dialect = dialect_for(dialect);
    let mut raw_sql = String::new();
    let mut raw_values = Vec::new();
    let mut check_segments = if is_single_raw {
        Vec::new()
    } else {
        Vec::with_capacity(seg_count)
    };
    for seg in segments {
        match seg {
            JsSqlSegment::Text(text) => {
                if !is_single_raw {
                    check_segments.push(SqlSegment::Text(text.clone()));
                }
                raw_sql.push_str(&text);
            }
            JsSqlSegment::Param(idx) => {
                raw_sql.push('?');
                raw_values.push(lookup_param(params, idx)?);
                if !is_single_raw {
                    check_segments.push(SqlSegment::Param(Param::Bool(false)));
                }
            }
            JsSqlSegment::Ident { table, column } => {
                if let Some(tbl) = &table {
                    let t_id = Ident::new(tbl.clone()).map_err(from_query_err)?;
                    sql_dialect.write_quoted_ident(&mut raw_sql, t_id.as_str());
                    raw_sql.push('.');
                }
                let c_id = Ident::new(column.clone()).map_err(from_query_err)?;
                sql_dialect.write_quoted_ident(&mut raw_sql, c_id.as_str());
                if !is_single_raw {
                    check_segments.push(SqlSegment::Ident { table, column });
                }
            }
            JsSqlSegment::Raw { sql, param_indices } => {
                for &idx in &param_indices {
                    raw_values.push(lookup_param(params, idx)?);
                }
                // Validate raw sub-fragment individually so semicolons and
                // unbalanced parentheses inside `sql.raw(...)` always fail closed.
                let check_params = vec![Param::Bool(false); param_indices.len()];
                compile_raw_fragment_for_dialect(&sql, &check_params, dialect, 0)?;
                if !is_single_raw {
                    check_segments.push(SqlSegment::Raw {
                        sql: sql.clone(),
                        params: check_params,
                    });
                }
                raw_sql.push_str(&sql);
            }
        }
    }
    if !is_single_raw {
        // Reject interpolations inside unclosed `--` / `#` line comments across
        // segment boundaries (matching `vaeljs_dbapi::compile_segments`), then
        // validate the assembled expression as a raw fragment (no `;`, balanced `()`).
        compile_segments(&check_segments, dialect).map_err(from_query_err)?;
        let check_all = vec![Param::Bool(false); raw_values.len()];
        compile_raw_fragment_for_dialect(&raw_sql, &check_all, dialect, 0)?;
    }
    Ok(Expr::raw(raw_sql, raw_values))
}

fn compile_expr(
    expr: JsExpr,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Expr, DbOpError> {
    match expr {
        JsExpr::Col { table, column } => {
            let col_ref = match table {
                Some(t) => ColumnRef::qualified(t, column).map_err(from_query_err)?,
                None => ColumnRef::new(column).map_err(from_query_err)?,
            };
            Ok(Expr::col(col_ref))
        }
        JsExpr::Param(idx) => Ok(Expr::Param(lookup_param(params, idx)?)),
        JsExpr::Null => Ok(Expr::Null),
        JsExpr::Wildcard => Ok(Expr::Wildcard),
        JsExpr::Excluded(col) => Ok(Expr::Excluded(Ident::new(col).map_err(from_query_err)?)),
        JsExpr::Binary { op, left, right } => {
            let lhs = compile_expr(*left, params, dialect)?;
            let rhs = compile_expr(*right, params, dialect)?;
            Ok(match op {
                JsBinOp::Eq => lhs.eq(rhs),
                JsBinOp::Ne => lhs.ne(rhs),
                JsBinOp::Lt => lhs.lt(rhs),
                JsBinOp::Le => lhs.le(rhs),
                JsBinOp::Gt => lhs.gt(rhs),
                JsBinOp::Ge => lhs.ge(rhs),
                JsBinOp::Like => lhs.like(rhs),
                JsBinOp::NotLike => lhs.not_like(rhs),
                JsBinOp::ILike => lhs.ilike(rhs),
                JsBinOp::NotILike => lhs.ilike(rhs).negate(),
                JsBinOp::Add => lhs.plus(rhs),
                JsBinOp::Sub => lhs.minus(rhs),
                JsBinOp::Mul => lhs.times(rhs),
                JsBinOp::Div => lhs.divided_by(rhs),
            })
        }
        JsExpr::And(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(compile_expr(item, params, dialect)?);
            }
            Ok(Expr::And(out))
        }
        JsExpr::Or(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(compile_expr(item, params, dialect)?);
            }
            Ok(Expr::Or(out))
        }
        JsExpr::Not(inner) => Ok(compile_expr(*inner, params, dialect)?.negate()),
        JsExpr::Neg(inner) => Ok(compile_expr(*inner, params, dialect)?.arith_neg()),
        JsExpr::IsNull(inner) => Ok(compile_expr(*inner, params, dialect)?.is_null()),
        JsExpr::IsNotNull(inner) => Ok(compile_expr(*inner, params, dialect)?.is_not_null()),
        JsExpr::InList {
            expr,
            list,
            negated,
        } => {
            let lhs = compile_expr(*expr, params, dialect)?;
            let mut compiled_list = Vec::with_capacity(list.len());
            for item in list {
                compiled_list.push(compile_expr(item, params, dialect)?);
            }
            Ok(if negated {
                lhs.not_in_list(compiled_list)
            } else {
                lhs.in_list(compiled_list)
            })
        }
        JsExpr::InSubquery {
            expr,
            query,
            negated,
        } => {
            let lhs = compile_expr(*expr, params, dialect)?;
            let select = compile_select(*query, params, dialect)?;
            Ok(if negated {
                lhs.not_in_subquery(select)
            } else {
                lhs.in_subquery(select)
            })
        }
        JsExpr::Between {
            expr,
            low,
            high,
            negated,
        } => {
            let target = compile_expr(*expr, params, dialect)?;
            let lo = compile_expr(*low, params, dialect)?;
            let hi = compile_expr(*high, params, dialect)?;
            Ok(if negated {
                target.not_between(lo, hi)
            } else {
                target.between(lo, hi)
            })
        }
        JsExpr::Func {
            name,
            args,
            distinct,
        } => {
            let mut compiled_args = Vec::with_capacity(args.len());
            for arg in args {
                compiled_args.push(compile_expr(arg, params, dialect)?);
            }
            if distinct {
                Expr::func_distinct(name, compiled_args).map_err(from_query_err)
            } else {
                Expr::func(name, compiled_args).map_err(from_query_err)
            }
        }
        JsExpr::Case {
            when_then,
            else_expr,
        } => {
            let mut arms = Vec::with_capacity(when_then.len());
            for (w, t) in when_then {
                arms.push((
                    compile_expr(w, params, dialect)?,
                    compile_expr(t, params, dialect)?,
                ));
            }
            let else_node = match else_expr {
                Some(e) => Some(compile_expr(*e, params, dialect)?),
                None => None,
            };
            Ok(Expr::case(arms, else_node))
        }
        JsExpr::Subquery(select) => Ok(Expr::subquery(compile_select(*select, params, dialect)?)),
        JsExpr::Exists(select) => Ok(Expr::exists(compile_select(*select, params, dialect)?)),
        JsExpr::Raw {
            sql,
            param_indices,
            inline_params,
        } => {
            let mut values = Vec::with_capacity(param_indices.len() + inline_params.len());
            for idx in param_indices {
                values.push(lookup_param(params, idx)?);
            }
            values.extend(inline_params);
            let check = vec![Param::Bool(false); values.len()];
            compile_raw_fragment_for_dialect(&sql, &check, dialect, 0)?;
            Ok(Expr::raw(sql, values))
        }
        JsExpr::SqlFragment(segs) => compile_sql_fragment_to_expr(segs, params, dialect),
        JsExpr::ByDialect { default, overrides } => {
            let def = match default {
                Some(d) => Some(compile_expr(*d, params, dialect)?),
                None => None,
            };
            let mut compiled_overrides = Vec::with_capacity(overrides.len());
            for (d_str, expr) in overrides {
                let d = provider_dialect_from_str(&d_str)?;
                compiled_overrides.push((d, compile_expr(expr, params, dialect)?));
            }
            Ok(Expr::by_dialect(def, compiled_overrides))
        }
    }
}

fn compile_select(
    js: JsSelect,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Select, DbOpError> {
    let mut select = Select::new();

    for cte in js.ctes {
        let cte_query = compile_select(*cte.query, params, dialect)?;
        select = if cte.recursive {
            select.with_recursive_cte(cte.name, cte_query)
        } else {
            select.with_cte(cte.name, cte_query)
        };
    }

    if js.distinct {
        select = select.distinct();
    }

    for item in js.items {
        select = select.select_item(compile_select_item(item, params, dialect)?);
    }

    if let Some(from) = js.from {
        select = select.from(compile_table_ref(from)?);
    }

    for join in js.joins {
        let table = compile_table_ref(join.table)?;
        let on = match join.on {
            Some(expr) => Some(compile_expr(expr, params, dialect)?),
            None => None,
        };
        select = select.join(join.kind, table, on);
    }

    if let Some(where_expr) = js.where_expr {
        select = select.where_expr(compile_expr(where_expr, params, dialect)?);
    }

    for gb in js.group_by {
        select = select.group_by(compile_expr(gb, params, dialect)?);
    }

    if let Some(having) = js.having {
        select = select.having(compile_expr(having, params, dialect)?);
    }

    for ob in js.order_by {
        let expr = compile_expr(ob.expr, params, dialect)?;
        let mut order = match ob.dir {
            OrderDir::Asc => OrderBy::asc(expr),
            OrderDir::Desc => OrderBy::desc(expr),
        };
        match ob.nulls_first {
            Some(true) => order = order.nulls_first(),
            Some(false) => order = order.nulls_last(),
            None => {}
        }
        select = select.order_by(order);
    }

    if let Some(limit) = js.limit {
        select = select.limit(limit);
    }
    if let Some(offset) = js.offset {
        select = select.offset(offset);
    }
    if let Some(lock) = js.lock {
        select = select.lock(lock);
    }

    for (op, rhs) in js.set_ops {
        let rhs_compiled = compile_select(rhs, params, dialect)?;
        select = match op {
            JsSetOpKind::Union => select.union(rhs_compiled),
            JsSetOpKind::UnionAll => select.union_all(rhs_compiled),
            JsSetOpKind::Intersect => select.intersect(rhs_compiled),
            JsSetOpKind::Except => select.except(rhs_compiled),
        };
    }

    Ok(select)
}

fn build_conflict_assignments(
    columns: Vec<String>,
    set: Vec<(String, JsExpr)>,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Vec<(Ident, Expr)>, DbOpError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(columns.len() + set.len());
    for col in columns {
        let id = Ident::new(col).map_err(from_query_err)?;
        if !seen.insert(id.as_str().to_owned()) {
            return Err(DbOpError::invalid_param(
                "duplicate column in conflict update",
            ));
        }
        let rhs = Expr::Excluded(id.clone());
        out.push((id, rhs));
    }
    for (col, expr) in set {
        let id = Ident::new(col).map_err(from_query_err)?;
        if !seen.insert(id.as_str().to_owned()) {
            return Err(DbOpError::invalid_param(
                "duplicate column in conflict update",
            ));
        }
        out.push((id, compile_expr(expr, params, dialect)?));
    }
    Ok(out)
}

fn compile_insert(
    js: JsInsert,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Insert, DbOpError> {
    let table = compile_table_ref(js.table)?;
    let mut insert = Insert::into(table);
    if !js.columns.is_empty() {
        insert = insert.columns(js.columns);
    }
    for row in js.rows {
        let mut compiled_row = Vec::with_capacity(row.len());
        for cell in row {
            compiled_row.push(compile_expr(cell, params, dialect)?);
        }
        insert = insert.values_row(compiled_row).map_err(from_query_err)?;
    }

    if let Some(oc) = js.on_conflict {
        insert = match oc {
            JsOnConflict::Ignore { target } => insert.on_conflict_do_nothing(target),
            JsOnConflict::Update {
                target,
                columns,
                set,
            } => {
                if set.is_empty() {
                    insert.on_conflict(target).do_update_excluded(columns)
                } else {
                    let assignments = build_conflict_assignments(columns, set, params, dialect)?;
                    insert.on_conflict(target).do_update(assignments)
                }
            }
            JsOnConflict::InsertIgnore => insert.insert_ignore(),
            JsOnConflict::OnDuplicateKeyUpdate { columns, set } => {
                if set.is_empty() {
                    insert.on_duplicate_key_update_excluded(columns)
                } else {
                    let assignments = build_conflict_assignments(columns, set, params, dialect)?;
                    insert.on_duplicate_key_update(assignments)
                }
            }
        };
    }

    if !js.returning.is_empty() {
        let mut items = Vec::with_capacity(js.returning.len());
        for item in js.returning {
            items.push(compile_select_item(item, params, dialect)?);
        }
        insert = insert.returning(items);
    }

    Ok(insert)
}

fn compile_update(
    js: JsUpdate,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Update, DbOpError> {
    let table = compile_table_ref(js.table)?;
    let mut update = Update::table(table);
    for (col, val) in js.assignments {
        let compiled_val = compile_expr(val, params, dialect)?;
        update = update.set(col, compiled_val);
    }
    if let Some(where_expr) = js.where_expr {
        update = update.where_expr(compile_expr(where_expr, params, dialect)?);
    }
    if js.unfiltered {
        update = update.unfiltered();
    }
    if !js.returning.is_empty() {
        let mut items = Vec::with_capacity(js.returning.len());
        for item in js.returning {
            items.push(compile_select_item(item, params, dialect)?);
        }
        update = update.returning(items);
    }
    Ok(update)
}

fn compile_delete(
    js: JsDelete,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Delete, DbOpError> {
    let table = compile_table_ref(js.table)?;
    let mut delete = Delete::from(table);
    if let Some(where_expr) = js.where_expr {
        delete = delete.where_expr(compile_expr(where_expr, params, dialect)?);
    }
    if js.unfiltered {
        delete = delete.unfiltered();
    }
    if !js.returning.is_empty() {
        let mut items = Vec::with_capacity(js.returning.len());
        for item in js.returning {
            items.push(compile_select_item(item, params, dialect)?);
        }
        delete = delete.returning(items);
    }
    Ok(delete)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expr_sql_fragment_rejects_unclosed_line_comments_across_segments() {
        // `--` before Ident
        let err = compile_sql_fragment_to_expr(
            vec![
                JsSqlSegment::Text("score = 1 -- ".to_owned()),
                JsSqlSegment::Ident {
                    table: None,
                    column: "id".to_owned(),
                },
                JsSqlSegment::Text("\n".to_owned()),
            ],
            &[],
            ProviderDialect::Sqlite,
        )
        .expect_err("ident after unclosed -- must fail");
        assert_eq!(err.code, DbErrorCode::Sql);

        // `--` before Param
        let err = compile_sql_fragment_to_expr(
            vec![
                JsSqlSegment::Text("score = 1 -- ".to_owned()),
                JsSqlSegment::Param(0),
                JsSqlSegment::Text("\n".to_owned()),
            ],
            &[Value::I64(42)],
            ProviderDialect::Postgres,
        )
        .expect_err("param after unclosed -- must fail");
        assert_eq!(err.code, DbErrorCode::Sql);

        // `#` before Ident on MySQL
        let err = compile_sql_fragment_to_expr(
            vec![
                JsSqlSegment::Text("score = 1 # ".to_owned()),
                JsSqlSegment::Ident {
                    table: None,
                    column: "id".to_owned(),
                },
                JsSqlSegment::Text("\n".to_owned()),
            ],
            &[],
            ProviderDialect::MySql,
        )
        .expect_err("ident after unclosed # must fail on MySQL");
        assert_eq!(err.code, DbErrorCode::Sql);

        // Raw ending with unclosed line comment followed by another segment
        let err = compile_sql_fragment_to_expr(
            vec![
                JsSqlSegment::Raw {
                    sql: "1 = 1 -- note".to_owned(),
                    param_indices: vec![],
                },
                JsSqlSegment::Text(" AND 1 = 1".to_owned()),
            ],
            &[],
            ProviderDialect::Sqlite,
        )
        .expect_err("raw ending in unclosed line comment followed by text must fail");
        assert_eq!(err.code, DbErrorCode::Sql);

        // Valid trailing line comment at end of fragment with no following interpolation succeeds
        assert!(
            compile_sql_fragment_to_expr(
                vec![
                    JsSqlSegment::Text("score = ".to_owned()),
                    JsSqlSegment::Param(0),
                    JsSqlSegment::Text(" -- trailing note".to_owned()),
                ],
                &[Value::I64(1)],
                ProviderDialect::Sqlite,
            )
            .is_ok()
        );
    }
}
