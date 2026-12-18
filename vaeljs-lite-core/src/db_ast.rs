//! Strict QuickJS plain-object AST decoder for `vael:db` query builders and
//! `sql` fragments.
//!
//! Decodes frozen JS query descriptors synchronously into owned, `Send + Sync`
//! [`ParsedJsAst`] values while enforcing `MAX_AST_DEPTH`, `MAX_AST_NODES`, and
//! `MAX_DB_PARAMS`, and rejecting proxies, accessor getters, sparse arrays, and
//! non-plain objects without invoking user JS traps. All SQL compilation and
//! dialect rendering is delegated to [`vaeljs_dbapi::ast::compile`].

use rquickjs::{Ctx, Object, Value};
use vaeljs_dbapi::Value as DbValue;
use vaeljs_dbapi::ast::{
    AstError, JsCte, JsDelete, JsExpr, JsInsert, JsJoinClause, JsOnConflict, JsOrderBy, JsSelect,
    JsSelectItem, JsSqlSegment, JsTableRef, JsUpdate, MAX_AST_DEPTH, MAX_AST_NODES,
    MAX_BY_DIALECT_OVERRIDES, ParsedJsAst, decode_bin_op, decode_join_kind, decode_lock_mode,
    decode_set_op_kind,
};
use vaeljs_dbapi::query::OrderDir;

use super::{
    DbErrorCode, DbOpError, MAX_BIND_BYTES, MAX_DB_PARAMS, MAX_SAFE_INTEGER_F64, MAX_SQL_LEN,
    is_plain_object, js_string_utf16_len, js_value_to_value, own_array_element,
    own_data_property_opt, own_enumerable_string_entries, read_js_string_counted,
};

fn too_deep_error() -> DbOpError {
    DbOpError::from(AstError::too_deep())
}

struct AstDecoder {
    depth: usize,
    nodes: usize,
    param_refs: usize,
    /// R14: aggregate bind bytes charged by inline (raw-segment)
    // parameter decodes sharing this AST decode.
    bind_bytes: usize,
}

impl AstDecoder {
    const fn new() -> Self {
        Self {
            depth: 0,
            nodes: 0,
            param_refs: 0,
            bind_bytes: 0,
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

fn require_plain_object<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    context: &'static str,
) -> Result<Object<'js>, DbOpError> {
    if !is_plain_object(ctx, value) {
        return Err(DbOpError::invalid_param(context));
    }
    value
        .clone()
        .into_object()
        .ok_or_else(|| DbOpError::invalid_param(context))
}

fn require_array<'js>(
    value: &Value<'js>,
    context: &'static str,
) -> Result<rquickjs::Array<'js>, DbOpError> {
    if value.is_proxy() || !value.is_array() {
        return Err(DbOpError::invalid_param(context));
    }
    value
        .clone()
        .into_array()
        .ok_or_else(|| DbOpError::invalid_param(context))
}

fn optional_prop<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
) -> Result<Option<Value<'js>>, DbOpError> {
    own_data_property_opt(ctx, object.as_raw(), name)
}

fn required_prop<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    err_msg: &'static str,
) -> Result<Value<'js>, DbOpError> {
    optional_prop(ctx, object, name)?.ok_or_else(|| DbOpError::invalid_param(err_msg))
}

fn read_ast_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    err_msg: &'static str,
) -> Result<String, DbOpError> {
    if !value.is_string() {
        return Err(DbOpError::invalid_param(err_msg));
    }
    // R15 O(1) precheck: UTF-8 bytes >= UTF-16 units always, so a
    // length over the cap rejects BEFORE any UTF-8 copy is made.
    match js_string_utf16_len(ctx, value) {
        Some(len) if len > MAX_SQL_LEN => {
            return Err(DbOpError::invalid_param("AST string exceeds 4 MiB limit"));
        }
        Some(_) => {}
        None => return Err(DbOpError::invalid_param(err_msg)),
    }
    // R15: reuse the counted helper seeded so its remaining budget
    // is exactly `MAX_SQL_LEN`. It counts UTF-8 bytes via
    // `JS_ToCStringLenUTF16` and rejects over-cap strings BEFORE
    // `from_utf16_lossy` allocates the owned Rust `String`; map its
    // aggregate-limit error back to the AST limit message.
    let mut bind_bytes = MAX_BIND_BYTES.saturating_sub(MAX_SQL_LEN);
    read_js_string_counted(
        ctx,
        value,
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

fn required_string<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    err_msg: &'static str,
) -> Result<String, DbOpError> {
    let val = required_prop(ctx, object, name, err_msg)?;
    read_ast_string(ctx, &val, err_msg)
}

fn optional_string<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    err_msg: &'static str,
) -> Result<Option<String>, DbOpError> {
    match optional_prop(ctx, object, name)? {
        Some(val) => read_ast_string(ctx, &val, err_msg).map(Some),
        None => Ok(None),
    }
}

fn optional_bool<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    err_msg: &'static str,
) -> Result<Option<bool>, DbOpError> {
    match optional_prop(ctx, object, name)? {
        Some(val) => val
            .as_bool()
            .ok_or_else(|| DbOpError::invalid_param(err_msg))
            .map(Some),
        None => Ok(None),
    }
}

fn read_non_neg_u64(value: &Value<'_>, err_msg: &'static str) -> Result<u64, DbOpError> {
    if let Some(i) = value.as_int() {
        return u64::try_from(i).map_err(|_| DbOpError::invalid_param(err_msg));
    }
    let Some(num) = value.as_float() else {
        return Err(DbOpError::invalid_param(err_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || !(0.0..=MAX_SAFE_INTEGER_F64).contains(&num) {
        return Err(DbOpError::invalid_param(err_msg));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(num as u64)
}

fn read_index_usize(value: &Value<'_>, err_msg: &'static str) -> Result<usize, DbOpError> {
    let n = read_non_neg_u64(value, err_msg)?;
    usize::try_from(n).map_err(|_| DbOpError::invalid_param(err_msg))
}

fn read_string_array<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    decoder: &mut AstDecoder,
    err_msg: &'static str,
) -> Result<Vec<String>, DbOpError> {
    let array = require_array(value, err_msg)?;
    let len = array.len();
    if len > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let len_u32 = u32::try_from(len)
        .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| DbOpError::invalid_param("AST array allocation failed"))?;
    for i in 0..len_u32 {
        decoder.bump_node()?;
        let item = own_array_element(ctx, &array, i)?;
        out.push(read_ast_string(ctx, &item, err_msg)?);
    }
    Ok(out)
}

pub(super) fn decode_value_list<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<Vec<DbValue>, DbOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(Vec::new());
    }
    let array = require_array(value, "query parameters must be an array")?;
    let len = array.len();
    if len > MAX_DB_PARAMS {
        return Err(DbOpError::invalid_param(
            "query parameter count exceeds limit",
        ));
    }
    let len_u32 = u32::try_from(len)
        .map_err(|_| DbOpError::invalid_param("query parameter count exceeds limit"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| DbOpError::invalid_param("query parameter allocation failed"))?;
    // R14: aggregate bind-byte budget for this parameter list,
    // charged per payload BEFORE its native copy.
    let mut bind_bytes: usize = 0;
    for idx in 0..len_u32 {
        let item = own_array_element(ctx, &array, idx)?;
        out.push(js_value_to_value(ctx, &item, &mut bind_bytes)?);
    }
    Ok(out)
}

pub(super) fn decode_ast<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<ParsedJsAst, DbOpError> {
    let mut decoder = AstDecoder::new();
    let obj = require_plain_object(ctx, value, "query AST must be a plain object")?;
    let kind = required_string(ctx, &obj, "kind", "query AST requires a string kind")?;
    match kind.as_str() {
        "select" => decode_select(ctx, &obj, &mut decoder).map(ParsedJsAst::Select),
        "insert" => decode_insert(ctx, &obj, &mut decoder).map(ParsedJsAst::Insert),
        "update" => decode_update(ctx, &obj, &mut decoder).map(ParsedJsAst::Update),
        "delete" => decode_delete(ctx, &obj, &mut decoder).map(ParsedJsAst::Delete),
        "sql_fragment" => {
            decode_sql_segments(ctx, &obj, &mut decoder).map(ParsedJsAst::SqlFragment)
        }
        _ => Err(DbOpError::invalid_param("unknown query AST kind")),
    }
}

fn decode_table_ref<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsTableRef, DbOpError> {
    decoder.bump_node()?;
    if value.is_string() {
        let name = read_ast_string(ctx, value, "table name must be a string")?;
        return Ok(JsTableRef {
            name,
            schema: None,
            alias: None,
        });
    }
    let obj = require_plain_object(
        ctx,
        value,
        "table reference must be a string or plain object",
    )?;
    let name = required_string(ctx, &obj, "name", "table reference requires a string name")?;
    let schema = optional_string(ctx, &obj, "schema", "table schema must be a string")?;
    let alias = optional_string(ctx, &obj, "as", "table alias must be a string")?;
    Ok(JsTableRef {
        name,
        schema,
        alias,
    })
}

fn decode_select_item<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsSelectItem, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        if value.is_string() {
            let col = read_ast_string(ctx, value, "select column must be a string")?;
            return Ok(JsSelectItem::Expr {
                expr: JsExpr::Col {
                    table: None,
                    column: col,
                },
                alias: None,
            });
        }
        let obj = require_plain_object(ctx, value, "select item must be a plain object")?;
        let kind = required_string(ctx, &obj, "kind", "select item requires a string kind")?;
        match kind.as_str() {
            "star" => Ok(JsSelectItem::Star),
            "tableStar" => {
                let table =
                    required_string(ctx, &obj, "table", "tableStar requires a string table")?;
                Ok(JsSelectItem::TableStar(table))
            }
            "expr" => {
                let expr_val = required_prop(ctx, &obj, "expr", "select item requires expr")?;
                let expr = decode_expr(ctx, &expr_val, decoder)?;
                let alias = optional_string(ctx, &obj, "alias", "select alias must be a string")?;
                Ok(JsSelectItem::Expr { expr, alias })
            }
            "col" => {
                let column = required_string(ctx, &obj, "column", "column ref requires column")?;
                let table =
                    optional_string(ctx, &obj, "table", "column ref table must be a string")?;
                let alias = optional_string(ctx, &obj, "alias", "select alias must be a string")?;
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

fn decode_select_items<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    decoder: &mut AstDecoder,
) -> Result<Vec<JsSelectItem>, DbOpError> {
    let array = require_array(value, "select items must be an array")?;
    let len = array.len();
    if len > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let len_u32 = u32::try_from(len)
        .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len_u32 {
        let item = own_array_element(ctx, &array, i)?;
        out.push(decode_select_item(ctx, &item, decoder)?);
    }
    Ok(out)
}

fn decode_sql_segments<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<Vec<JsSqlSegment>, DbOpError> {
    let seg_val = required_prop(ctx, obj, "segments", "sql fragment requires segments")?;
    let array = require_array(&seg_val, "sql fragment segments must be an array")?;
    let len = array.len();
    if len > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let len_u32 = u32::try_from(len)
        .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len_u32 {
        decoder.bump_node()?;
        let item = own_array_element(ctx, &array, i)?;
        let seg_obj = require_plain_object(ctx, &item, "sql segment must be a plain object")?;
        let kind = required_string(ctx, &seg_obj, "kind", "sql segment requires kind")?;
        match kind.as_str() {
            "text" => {
                let text = required_string(ctx, &seg_obj, "text", "text segment requires string")?;
                out.push(JsSqlSegment::Text(text));
            }
            "param" => {
                decoder.bump_params(1)?;
                let idx_val =
                    required_prop(ctx, &seg_obj, "index", "param segment requires index")?;
                let idx = read_index_usize(&idx_val, "param index must be an integer")?;
                out.push(JsSqlSegment::Param(idx));
            }
            "ident" => {
                let column =
                    required_string(ctx, &seg_obj, "column", "ident segment requires column")?;
                let table = optional_string(
                    ctx,
                    &seg_obj,
                    "table",
                    "ident segment table must be a string",
                )?;
                out.push(JsSqlSegment::Ident { table, column });
            }
            "raw" => {
                let sql = required_string(ctx, &seg_obj, "sql", "raw segment requires sql")?;
                let mut param_indices = Vec::new();
                if let Some(p_val) = optional_prop(ctx, &seg_obj, "paramIndices")? {
                    let p_arr = require_array(&p_val, "raw segment paramIndices must be an array")?;
                    let p_len = p_arr.len();
                    decoder.bump_params(p_len)?;
                    let p_len_u32 = u32::try_from(p_len).map_err(|_| {
                        DbOpError::invalid_param("query parameter count exceeds limit")
                    })?;
                    param_indices.try_reserve_exact(p_len).map_err(|_| {
                        DbOpError::invalid_param("query parameter allocation failed")
                    })?;
                    for j in 0..p_len_u32 {
                        let iv = own_array_element(ctx, &p_arr, j)?;
                        param_indices
                            .push(read_index_usize(&iv, "raw param index must be an integer")?);
                    }
                }
                out.push(JsSqlSegment::Raw { sql, param_indices });
            }
            _ => return Err(DbOpError::invalid_param("unknown sql segment kind")),
        }
    }
    Ok(out)
}

fn decode_expr_list<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    decoder: &mut AstDecoder,
    err_msg: &'static str,
) -> Result<Vec<JsExpr>, DbOpError> {
    let array = require_array(value, err_msg)?;
    let len = array.len();
    if len > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let len_u32 = u32::try_from(len)
        .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len_u32 {
        let item = own_array_element(ctx, &array, i)?;
        out.push(decode_expr(ctx, &item, decoder)?);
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

fn read_expr_kind<'js>(ctx: &Ctx<'js>, obj: &Object<'js>) -> Result<ExprKindTag, DbOpError> {
    let kind =
        if let Some(k) = optional_string(ctx, obj, "kind", "expression kind must be a string")? {
            k
        } else if let Some(vk) =
            optional_string(ctx, obj, "__vaelDbKind", "expression kind must be a string")?
        {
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

fn decode_expr_binary<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsExpr, DbOpError> {
    let op_str = required_string(ctx, obj, "op", "binary expression requires op")?;
    let op = decode_bin_op(&op_str).map_err(DbOpError::from)?;
    let left_val = required_prop(ctx, obj, "left", "binary expression requires left")?;
    let right_val = required_prop(ctx, obj, "right", "binary expression requires right")?;
    let left = decode_expr(ctx, &left_val, decoder)?;
    let right = decode_expr(ctx, &right_val, decoder)?;
    Ok(JsExpr::Binary {
        op,
        left: Box::new(left),
        right: Box::new(right),
    })
}

fn decode_expr_in_list<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
    negated: bool,
) -> Result<JsExpr, DbOpError> {
    let expr_val = required_prop(ctx, obj, "expr", "in expression requires expr")?;
    let list_val = required_prop(ctx, obj, "list", "in expression requires list")?;
    let expr = decode_expr(ctx, &expr_val, decoder)?;
    let list = decode_expr_list(ctx, &list_val, decoder, "in list must be an array")?;
    Ok(JsExpr::InList {
        expr: Box::new(expr),
        list,
        negated,
    })
}

fn decode_expr_in_subquery<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
    negated: bool,
) -> Result<JsExpr, DbOpError> {
    let expr_val = required_prop(ctx, obj, "expr", "inSubquery expression requires expr")?;
    let query_val = required_prop(ctx, obj, "query", "inSubquery expression requires query")?;
    let expr = decode_expr(ctx, &expr_val, decoder)?;
    let query_obj = require_plain_object(ctx, &query_val, "subquery must be a select AST")?;
    let select = decode_select(ctx, &query_obj, decoder)?;
    Ok(JsExpr::InSubquery {
        expr: Box::new(expr),
        query: Box::new(select),
        negated,
    })
}

fn decode_expr_between<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsExpr, DbOpError> {
    let expr_val = required_prop(ctx, obj, "expr", "between expression requires expr")?;
    let low_val = required_prop(ctx, obj, "low", "between expression requires low")?;
    let high_val = required_prop(ctx, obj, "high", "between expression requires high")?;
    let negated =
        optional_bool(ctx, obj, "negated", "between negated must be a boolean")?.unwrap_or(false);
    Ok(JsExpr::Between {
        expr: Box::new(decode_expr(ctx, &expr_val, decoder)?),
        low: Box::new(decode_expr(ctx, &low_val, decoder)?),
        high: Box::new(decode_expr(ctx, &high_val, decoder)?),
        negated,
    })
}

fn decode_expr_func<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsExpr, DbOpError> {
    let name = required_string(ctx, obj, "name", "func expression requires name")?;
    let args = match optional_prop(ctx, obj, "args")? {
        Some(args_val) => decode_expr_list(ctx, &args_val, decoder, "func args must be an array")?,
        None => Vec::new(),
    };
    let distinct =
        optional_bool(ctx, obj, "distinct", "func distinct must be a boolean")?.unwrap_or(false);
    Ok(JsExpr::Func {
        name,
        args,
        distinct,
    })
}

fn decode_expr_case<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsExpr, DbOpError> {
    let wt_val = required_prop(ctx, obj, "whenThen", "case expression requires whenThen")?;
    let wt_arr = require_array(&wt_val, "case whenThen must be an array")?;
    let len = wt_arr.len();
    if len > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let len_u32 = u32::try_from(len)
        .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
    let mut when_then = Vec::with_capacity(len);
    for i in 0..len_u32 {
        decoder.bump_node()?;
        let arm_val = own_array_element(ctx, &wt_arr, i)?;
        let arm_obj = require_plain_object(ctx, &arm_val, "case branch must be a plain object")?;
        let when_val = required_prop(ctx, &arm_obj, "when", "case branch requires when")?;
        let then_val = required_prop(ctx, &arm_obj, "then", "case branch requires then")?;
        when_then.push((
            decode_expr(ctx, &when_val, decoder)?,
            decode_expr(ctx, &then_val, decoder)?,
        ));
    }
    let else_expr = match optional_prop(ctx, obj, "elseExpr")? {
        Some(e_val) => Some(Box::new(decode_expr(ctx, &e_val, decoder)?)),
        None => None,
    };
    Ok(JsExpr::Case {
        when_then,
        else_expr,
    })
}

fn decode_expr_raw<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsExpr, DbOpError> {
    let sql = required_string(ctx, obj, "sql", "raw expression requires sql")?;
    let mut param_indices = Vec::new();
    if let Some(p_val) = optional_prop(ctx, obj, "paramIndices")? {
        let p_arr = require_array(&p_val, "raw paramIndices must be an array")?;
        let p_len = p_arr.len();
        decoder.bump_params(p_len)?;
        let p_len_u32 = u32::try_from(p_len)
            .map_err(|_| DbOpError::invalid_param("query parameter count exceeds limit"))?;
        param_indices
            .try_reserve_exact(p_len)
            .map_err(|_| DbOpError::invalid_param("query parameter allocation failed"))?;
        for i in 0..p_len_u32 {
            let iv = own_array_element(ctx, &p_arr, i)?;
            param_indices.push(read_index_usize(&iv, "raw param index must be an integer")?);
        }
    }
    let mut inline_params = Vec::new();
    if let Some(p_val) = optional_prop(ctx, obj, "params")? {
        let p_arr = require_array(&p_val, "query parameters must be an array")?;
        let p_len = p_arr.len();
        decoder.bump_params(p_len)?;
        let p_len_u32 = u32::try_from(p_len)
            .map_err(|_| DbOpError::invalid_param("query parameter count exceeds limit"))?;
        inline_params
            .try_reserve_exact(p_len)
            .map_err(|_| DbOpError::invalid_param("query parameter allocation failed"))?;
        for i in 0..p_len_u32 {
            let item = own_array_element(ctx, &p_arr, i)?;
            inline_params.push(js_value_to_value(ctx, &item, &mut decoder.bind_bytes)?);
        }
    }
    Ok(JsExpr::Raw {
        sql,
        param_indices,
        inline_params,
    })
}

fn decode_expr_by_dialect<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsExpr, DbOpError> {
    let default = match optional_prop(ctx, obj, "default")? {
        Some(d_val) => Some(Box::new(decode_expr(ctx, &d_val, decoder)?)),
        None => None,
    };
    let mut overrides = Vec::new();
    if let Some(ov_val) = optional_prop(ctx, obj, "overrides")? {
        let ov_arr = require_array(&ov_val, "byDialect overrides must be an array")?;
        let len = ov_arr.len();
        if len > MAX_BY_DIALECT_OVERRIDES {
            return Err(DbOpError::invalid_param(
                "byDialect overrides exceed dialect count",
            ));
        }
        let len_u32 = u32::try_from(len)
            .map_err(|_| DbOpError::invalid_param("byDialect overrides exceed dialect count"))?;
        for i in 0..len_u32 {
            decoder.bump_node()?;
            let entry_val = own_array_element(ctx, &ov_arr, i)?;
            let entry_obj =
                require_plain_object(ctx, &entry_val, "byDialect override must be a plain object")?;
            let dialect = required_string(
                ctx,
                &entry_obj,
                "dialect",
                "byDialect override requires dialect",
            )?;
            let expr_val =
                required_prop(ctx, &entry_obj, "expr", "byDialect override requires expr")?;
            overrides.push((dialect, decode_expr(ctx, &expr_val, decoder)?));
        }
    }
    Ok(JsExpr::ByDialect { default, overrides })
}

fn decode_expr<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsExpr, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let obj = require_plain_object(ctx, value, "expression AST node must be a plain object")?;
        let tag = read_expr_kind(ctx, &obj)?;
        match tag {
            ExprKindTag::Col => {
                let column =
                    required_string(ctx, &obj, "column", "column expression requires column")?;
                let table = optional_string(
                    ctx,
                    &obj,
                    "table",
                    "column expression table must be a string",
                )?;
                Ok(JsExpr::Col { table, column })
            }
            ExprKindTag::Param => {
                decoder.bump_params(1)?;
                let idx_val = required_prop(ctx, &obj, "index", "param expression requires index")?;
                let idx = read_index_usize(&idx_val, "param index must be a non-negative integer")?;
                Ok(JsExpr::Param(idx))
            }
            ExprKindTag::Null => Ok(JsExpr::Null),
            ExprKindTag::Wildcard => Ok(JsExpr::Wildcard),
            ExprKindTag::Excluded => Ok(JsExpr::Excluded(required_string(
                ctx,
                &obj,
                "column",
                "excluded expression requires column",
            )?)),
            ExprKindTag::Binary => decode_expr_binary(ctx, &obj, decoder),
            ExprKindTag::And => {
                let items_val = required_prop(ctx, &obj, "items", "and expression requires items")?;
                Ok(JsExpr::And(decode_expr_list(
                    ctx,
                    &items_val,
                    decoder,
                    "and items must be an array",
                )?))
            }
            ExprKindTag::Or => {
                let items_val = required_prop(ctx, &obj, "items", "or expression requires items")?;
                Ok(JsExpr::Or(decode_expr_list(
                    ctx,
                    &items_val,
                    decoder,
                    "or items must be an array",
                )?))
            }
            ExprKindTag::Not => {
                let child = required_prop(ctx, &obj, "expr", "not expression requires expr")?;
                Ok(JsExpr::Not(Box::new(decode_expr(ctx, &child, decoder)?)))
            }
            ExprKindTag::Neg => {
                let child = required_prop(ctx, &obj, "expr", "neg expression requires expr")?;
                Ok(JsExpr::Neg(Box::new(decode_expr(ctx, &child, decoder)?)))
            }
            ExprKindTag::IsNull => {
                let child = required_prop(ctx, &obj, "expr", "isNull expression requires expr")?;
                Ok(JsExpr::IsNull(Box::new(decode_expr(ctx, &child, decoder)?)))
            }
            ExprKindTag::IsNotNull => {
                let child = required_prop(ctx, &obj, "expr", "isNotNull expression requires expr")?;
                Ok(JsExpr::IsNotNull(Box::new(decode_expr(
                    ctx, &child, decoder,
                )?)))
            }
            ExprKindTag::In => decode_expr_in_list(ctx, &obj, decoder, false),
            ExprKindTag::NotIn => decode_expr_in_list(ctx, &obj, decoder, true),
            ExprKindTag::InSubquery => decode_expr_in_subquery(ctx, &obj, decoder, false),
            ExprKindTag::NotInSubquery => decode_expr_in_subquery(ctx, &obj, decoder, true),
            ExprKindTag::Between => decode_expr_between(ctx, &obj, decoder),
            ExprKindTag::Func => decode_expr_func(ctx, &obj, decoder),
            ExprKindTag::Case => decode_expr_case(ctx, &obj, decoder),
            ExprKindTag::Subquery => {
                let query_val =
                    required_prop(ctx, &obj, "query", "subquery expression requires query")?;
                let query_obj =
                    require_plain_object(ctx, &query_val, "subquery must be a select AST")?;
                Ok(JsExpr::Subquery(Box::new(decode_select(
                    ctx, &query_obj, decoder,
                )?)))
            }
            ExprKindTag::Exists => {
                let query_val =
                    required_prop(ctx, &obj, "query", "exists expression requires query")?;
                let query_obj =
                    require_plain_object(ctx, &query_val, "exists must be a select AST")?;
                Ok(JsExpr::Exists(Box::new(decode_select(
                    ctx, &query_obj, decoder,
                )?)))
            }
            ExprKindTag::Raw => decode_expr_raw(ctx, &obj, decoder),
            ExprKindTag::SqlFragment => Ok(JsExpr::SqlFragment(decode_sql_segments(
                ctx, &obj, decoder,
            )?)),
            ExprKindTag::ByDialect => decode_expr_by_dialect(ctx, &obj, decoder),
        }
    })();
    decoder.exit();
    res
}

fn decode_select<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsSelect, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let mut ctes = Vec::new();
        if let Some(ctes_val) = optional_prop(ctx, obj, "ctes")? {
            let arr = require_array(&ctes_val, "ctes must be an array")?;
            let len = arr.len();
            if len > MAX_AST_NODES {
                return Err(DbOpError::invalid_param(
                    "query AST exceeds maximum node limit",
                ));
            }
            let len_u32 = u32::try_from(len)
                .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
            for i in 0..len_u32 {
                decoder.bump_node()?;
                let item = own_array_element(ctx, &arr, i)?;
                let cte_obj = require_plain_object(ctx, &item, "CTE must be a plain object")?;
                let name = required_string(ctx, &cte_obj, "name", "CTE requires a string name")?;
                let recursive = optional_bool(
                    ctx,
                    &cte_obj,
                    "recursive",
                    "CTE recursive must be a boolean",
                )?
                .unwrap_or(false);
                let q_val = required_prop(ctx, &cte_obj, "query", "CTE requires query")?;
                let q_obj = require_plain_object(ctx, &q_val, "CTE query must be a select AST")?;
                let query = decode_select(ctx, &q_obj, decoder)?;
                ctes.push(JsCte {
                    name,
                    recursive,
                    query: Box::new(query),
                });
            }
        }

        let distinct = optional_bool(ctx, obj, "distinct", "select distinct must be a boolean")?
            .unwrap_or(false);

        let items = match optional_prop(ctx, obj, "items")? {
            Some(items_val) => decode_select_items(ctx, &items_val, decoder)?,
            None => Vec::new(),
        };

        let from = match optional_prop(ctx, obj, "from")? {
            Some(from_val) => Some(decode_table_ref(ctx, &from_val, decoder)?),
            None => None,
        };

        let mut joins = Vec::new();
        if let Some(joins_val) = optional_prop(ctx, obj, "joins")? {
            let arr = require_array(&joins_val, "joins must be an array")?;
            let len = arr.len();
            if len > MAX_AST_NODES {
                return Err(DbOpError::invalid_param(
                    "query AST exceeds maximum node limit",
                ));
            }
            let len_u32 = u32::try_from(len)
                .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
            for i in 0..len_u32 {
                decoder.bump_node()?;
                let item = own_array_element(ctx, &arr, i)?;
                let j_obj = require_plain_object(ctx, &item, "join must be a plain object")?;
                let kind_str = required_string(ctx, &j_obj, "kind", "join requires kind")?;
                let kind = decode_join_kind(&kind_str).map_err(DbOpError::from)?;
                let tbl_val = required_prop(ctx, &j_obj, "table", "join requires table")?;
                let table = decode_table_ref(ctx, &tbl_val, decoder)?;
                let on = match optional_prop(ctx, &j_obj, "on")? {
                    Some(on_val) => Some(decode_expr(ctx, &on_val, decoder)?),
                    None => None,
                };
                joins.push(JsJoinClause { kind, table, on });
            }
        }

        let where_expr = match optional_prop(ctx, obj, "where")? {
            Some(w_val) => Some(decode_expr(ctx, &w_val, decoder)?),
            None => None,
        };

        let group_by = match optional_prop(ctx, obj, "groupBy")? {
            Some(gb_val) => decode_expr_list(ctx, &gb_val, decoder, "groupBy must be an array")?,
            None => Vec::new(),
        };

        let having = match optional_prop(ctx, obj, "having")? {
            Some(h_val) => Some(decode_expr(ctx, &h_val, decoder)?),
            None => None,
        };

        let mut order_by = Vec::new();
        if let Some(ob_val) = optional_prop(ctx, obj, "orderBy")? {
            let arr = require_array(&ob_val, "orderBy must be an array")?;
            let len = arr.len();
            if len > MAX_AST_NODES {
                return Err(DbOpError::invalid_param(
                    "query AST exceeds maximum node limit",
                ));
            }
            let len_u32 = u32::try_from(len)
                .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
            for i in 0..len_u32 {
                decoder.bump_node()?;
                let item = own_array_element(ctx, &arr, i)?;
                let ob_obj =
                    require_plain_object(ctx, &item, "orderBy item must be a plain object")?;
                let expr_val = required_prop(ctx, &ob_obj, "expr", "orderBy item requires expr")?;
                let expr = decode_expr(ctx, &expr_val, decoder)?;
                let dir =
                    match optional_string(ctx, &ob_obj, "dir", "orderBy dir must be asc or desc")?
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
                    ctx,
                    &ob_obj,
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

        let limit = match optional_prop(ctx, obj, "limit")? {
            Some(l_val) => Some(read_non_neg_u64(
                &l_val,
                "limit must be a non-negative integer",
            )?),
            None => None,
        };

        let offset = match optional_prop(ctx, obj, "offset")? {
            Some(o_val) => Some(read_non_neg_u64(
                &o_val,
                "offset must be a non-negative integer",
            )?),
            None => None,
        };

        let lock = match optional_string(ctx, obj, "lock", "lock mode must be a string")?.as_deref()
        {
            None => None,
            Some(mode) => Some(decode_lock_mode(mode).map_err(DbOpError::from)?),
        };

        let mut set_ops = Vec::new();
        if let Some(so_val) = optional_prop(ctx, obj, "setOps")? {
            let arr = require_array(&so_val, "setOps must be an array")?;
            let len = arr.len();
            if len > MAX_AST_NODES {
                return Err(DbOpError::invalid_param(
                    "query AST exceeds maximum node limit",
                ));
            }
            let len_u32 = u32::try_from(len)
                .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
            for i in 0..len_u32 {
                decoder.bump_node()?;
                let item = own_array_element(ctx, &arr, i)?;
                let so_obj = require_plain_object(ctx, &item, "setOp item must be a plain object")?;
                let op_str = required_string(ctx, &so_obj, "op", "setOp requires op")?;
                let op_kind = decode_set_op_kind(&op_str).map_err(DbOpError::from)?;
                let q_val = required_prop(ctx, &so_obj, "query", "setOp requires query")?;
                let q_obj = require_plain_object(ctx, &q_val, "setOp query must be a select AST")?;
                let query = decode_select(ctx, &q_obj, decoder)?;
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

fn decode_conflict_set_map<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    decoder: &mut AstDecoder,
    err_msg: &'static str,
) -> Result<Vec<(String, JsExpr)>, DbOpError> {
    let entries = own_enumerable_string_entries(ctx, value, DbErrorCode::InvalidParam, err_msg)?;
    if entries.len() > MAX_AST_NODES {
        return Err(DbOpError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let mut out = Vec::with_capacity(entries.len());
    for (name, val) in entries {
        let expr = decode_expr(ctx, &val, decoder)?;
        out.push((name, expr));
    }
    Ok(out)
}

fn decode_insert<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsInsert, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let tbl_val = required_prop(ctx, obj, "table", "insert AST requires table")?;
        let table = decode_table_ref(ctx, &tbl_val, decoder)?;

        let columns = match optional_prop(ctx, obj, "columns")? {
            Some(c_val) => read_string_array(
                ctx,
                &c_val,
                decoder,
                "insert columns must be a string array",
            )?,
            None => Vec::new(),
        };

        let rows_val = required_prop(ctx, obj, "rows", "insert AST requires rows")?;
        let rows_arr = require_array(&rows_val, "insert rows must be an array")?;
        let r_len = rows_arr.len();
        if r_len > MAX_AST_NODES {
            return Err(DbOpError::invalid_param(
                "query AST exceeds maximum node limit",
            ));
        }
        let r_len_u32 = u32::try_from(r_len)
            .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
        let mut rows = Vec::with_capacity(r_len);
        for i in 0..r_len_u32 {
            let row_val = own_array_element(ctx, &rows_arr, i)?;
            rows.push(decode_expr_list(
                ctx,
                &row_val,
                decoder,
                "insert row must be an array of expressions",
            )?);
        }

        let on_conflict = match optional_prop(ctx, obj, "onConflict")? {
            Some(oc_val) => {
                let oc_obj =
                    require_plain_object(ctx, &oc_val, "onConflict must be a plain object")?;
                let mode = required_string(ctx, &oc_obj, "mode", "onConflict requires mode")?;
                match mode.as_str() {
                    "ignore" => {
                        let target = match optional_prop(ctx, &oc_obj, "target")? {
                            Some(t_val) => read_string_array(
                                ctx,
                                &t_val,
                                decoder,
                                "onConflict target must be a string array",
                            )?,
                            None => Vec::new(),
                        };
                        Some(JsOnConflict::Ignore { target })
                    }
                    "update" => {
                        let t_val = required_prop(
                            ctx,
                            &oc_obj,
                            "target",
                            "onConflict update requires target",
                        )?;
                        let target = read_string_array(
                            ctx,
                            &t_val,
                            decoder,
                            "onConflict target must be a string array",
                        )?;
                        let columns = match optional_prop(ctx, &oc_obj, "columns")? {
                            Some(c_val) => read_string_array(
                                ctx,
                                &c_val,
                                decoder,
                                "onConflict columns must be a string array",
                            )?,
                            None => Vec::new(),
                        };
                        let set = match optional_prop(ctx, &oc_obj, "set")? {
                            Some(s_val) => decode_conflict_set_map(
                                ctx,
                                &s_val,
                                decoder,
                                "onConflict set must be a plain object",
                            )?,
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
                        let columns = match optional_prop(ctx, &oc_obj, "columns")? {
                            Some(c_val) => read_string_array(
                                ctx,
                                &c_val,
                                decoder,
                                "onDuplicateKeyUpdate columns must be a string array",
                            )?,
                            None => Vec::new(),
                        };
                        let set = match optional_prop(ctx, &oc_obj, "set")? {
                            Some(s_val) => decode_conflict_set_map(
                                ctx,
                                &s_val,
                                decoder,
                                "onDuplicateKeyUpdate set must be a plain object",
                            )?,
                            None => Vec::new(),
                        };
                        Some(JsOnConflict::OnDuplicateKeyUpdate { columns, set })
                    }
                    _ => return Err(DbOpError::invalid_param("unknown onConflict mode")),
                }
            }
            None => None,
        };

        let returning = match optional_prop(ctx, obj, "returning")? {
            Some(ret_val) => decode_select_items(ctx, &ret_val, decoder)?,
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

fn decode_update<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsUpdate, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let tbl_val = required_prop(ctx, obj, "table", "update AST requires table")?;
        let table = decode_table_ref(ctx, &tbl_val, decoder)?;

        let assign_val = required_prop(ctx, obj, "assignments", "update AST requires assignments")?;
        let assign_arr = require_array(&assign_val, "update assignments must be an array")?;
        let len = assign_arr.len();
        if len > MAX_AST_NODES {
            return Err(DbOpError::invalid_param(
                "query AST exceeds maximum node limit",
            ));
        }
        let len_u32 = u32::try_from(len)
            .map_err(|_| DbOpError::invalid_param("query AST exceeds maximum node limit"))?;
        let mut assignments = Vec::with_capacity(len);
        for i in 0..len_u32 {
            decoder.bump_node()?;
            let item = own_array_element(ctx, &assign_arr, i)?;
            let a_obj =
                require_plain_object(ctx, &item, "update assignment must be a plain object")?;
            let col = required_string(ctx, &a_obj, "column", "update assignment requires column")?;
            let val = required_prop(ctx, &a_obj, "value", "update assignment requires value")?;
            let expr = decode_expr(ctx, &val, decoder)?;
            assignments.push((col, expr));
        }

        let where_expr = match optional_prop(ctx, obj, "where")? {
            Some(w_val) => Some(decode_expr(ctx, &w_val, decoder)?),
            None => None,
        };
        let unfiltered = optional_bool(
            ctx,
            obj,
            "unfiltered",
            "update unfiltered must be a boolean",
        )?
        .unwrap_or(false);
        let returning = match optional_prop(ctx, obj, "returning")? {
            Some(ret_val) => decode_select_items(ctx, &ret_val, decoder)?,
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

fn decode_delete<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    decoder: &mut AstDecoder,
) -> Result<JsDelete, DbOpError> {
    decoder.enter()?;
    let res = (|| {
        let tbl_val = required_prop(ctx, obj, "table", "delete AST requires table")?;
        let table = decode_table_ref(ctx, &tbl_val, decoder)?;

        let where_expr = match optional_prop(ctx, obj, "where")? {
            Some(w_val) => Some(decode_expr(ctx, &w_val, decoder)?),
            None => None,
        };
        let unfiltered = optional_bool(
            ctx,
            obj,
            "unfiltered",
            "delete unfiltered must be a boolean",
        )?
        .unwrap_or(false);
        let returning = match optional_prop(ctx, obj, "returning")? {
            Some(ret_val) => decode_select_items(ctx, &ret_val, decoder)?,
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
