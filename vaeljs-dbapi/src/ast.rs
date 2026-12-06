//! Engine-neutral SQL AST and dialect compiler for `vael:db` query builders and `sql` fragments.
//!
//! Each JavaScript runtime (`vaeljs-core` on V8, `vaeljs-lite-core` on QuickJS)
//! decodes its native JS AST objects into [`ParsedJsQuery`] while enforcing
//! engine-level plain-object and proxy guards, then hands the owned,
//! `Send + Sync` AST to [`compile`] once the target [`ProviderDialect`] is
//! known. Keeping all SQL AST types, bounds, dialect mappings, and
//! [`neotales_dbapi::query`] rendering in one crate guarantees identical SQL
//! generation across runtimes.

use std::collections::BTreeSet;
use std::error::Error as StdError;
use std::fmt;

use neotales_dbapi::query::{
    ColumnRef, Delete, Expr, Ident, Insert, JoinKind, LockMode, OrderBy, OrderDir, Query, Select,
    SelectItem, TableRef, Update, dialect_for,
};
use neotales_dbapi::{Dialect as ProviderDialect, InvalidArgumentReason, Value};

use crate::{Error, Param, SqlSegment, compile_raw_fragment_for_dialect, compile_segments};

/// Maximum AST nesting depth accepted from JavaScript query builders.
pub const MAX_AST_DEPTH: usize = 128;

/// Maximum total AST nodes accepted for a single query.
pub const MAX_AST_NODES: usize = 4_096;

/// Maximum parameter references accepted for a single AST query.
pub const MAX_AST_PARAMS: usize = 4_096;

/// Maximum dialect overrides accepted on a `byDialect` expression node.
pub const MAX_BY_DIALECT_OVERRIDES: usize = 32;

/// Errors returned when validating or compiling a [`ParsedJsQuery`] AST.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AstError {
    /// An engine-neutral AST invariant or structural parameter check failed.
    InvalidParam {
        /// Fixed, redacted error description.
        message: &'static str,
        /// Optional provider invalid-argument classification (for example `ExpressionTooDeep`).
        reason: Option<InvalidArgumentReason>,
    },
    /// A SQL, dialect, or query-builder validation error from `vaeljs_dbapi`.
    Db(Error),
}

impl AstError {
    /// Creates an `InvalidParam` AST error with a fixed, redacted message.
    #[must_use]
    pub const fn invalid_param(message: &'static str) -> Self {
        Self::InvalidParam {
            message,
            reason: None,
        }
    }

    /// Creates the `ExpressionTooDeep` error returned when AST nesting exceeds [`MAX_AST_DEPTH`].
    #[must_use]
    pub const fn too_deep() -> Self {
        Self::InvalidParam {
            message: "query AST exceeds maximum nesting depth",
            reason: Some(InvalidArgumentReason::ExpressionTooDeep),
        }
    }
}

impl From<Error> for AstError {
    fn from(error: Error) -> Self {
        Self::Db(error)
    }
}

impl From<neotales_dbapi::DbError> for AstError {
    fn from(error: neotales_dbapi::DbError) -> Self {
        Self::Db(Error::from(error))
    }
}

impl fmt::Display for AstError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidParam { message, .. } => write!(formatter, "AST error: {message}"),
            Self::Db(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

impl StdError for AstError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::InvalidParam { .. } => None,
            Self::Db(error) => Some(error),
        }
    }
}

/// Table reference in a query AST, with optional schema and alias.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsTableRef {
    /// Table identifier.
    pub name: String,
    /// Optional schema identifier.
    pub schema: Option<String>,
    /// Optional table alias.
    pub alias: Option<String>,
}

/// Projection item in a `SELECT` or `RETURNING` clause.
#[derive(Clone, Debug, PartialEq)]
pub enum JsSelectItem {
    /// Unqualified `*`.
    Star,
    /// Table-qualified `table.*`.
    TableStar(String),
    /// Expression projection with an optional `AS alias`.
    Expr {
        /// Projected expression.
        expr: JsExpr,
        /// Optional column alias.
        alias: Option<String>,
    },
}

/// One segment of a `sql` tagged-template fragment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsSqlSegment {
    /// Literal SQL text segment.
    Text(String),
    /// Parameter slot referencing `ParsedJsQuery::params` by index.
    Param(usize),
    /// Quoted identifier (`column` or `table.column`).
    Ident {
        /// Optional table qualifier.
        table: Option<String>,
        /// Column identifier.
        column: String,
    },
    /// Raw SQL sub-fragment with its own parameter indices.
    Raw {
        /// Raw SQL fragment text.
        sql: String,
        /// Indices into `ParsedJsQuery::params` bound to `?` placeholders in `sql`.
        param_indices: Vec<usize>,
    },
}

/// Binary operator for [`JsExpr::Binary`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsBinOp {
    /// `=`.
    Eq,
    /// `!=` / `<>`.
    Ne,
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
    /// `LIKE`.
    Like,
    /// `NOT LIKE`.
    NotLike,
    /// `ILIKE`.
    ILike,
    /// `NOT ILIKE`.
    NotILike,
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `/`.
    Div,
}

/// Expression AST node decoded from JavaScript query builders.
#[derive(Clone, Debug, PartialEq)]
pub enum JsExpr {
    /// Column reference (`column` or `table.column`).
    Col {
        /// Optional table qualifier.
        table: Option<String>,
        /// Column identifier.
        column: String,
    },
    /// Parameter slot referencing `ParsedJsQuery::params` by index.
    Param(usize),
    /// SQL `NULL` literal.
    Null,
    /// `*` wildcard argument (for example inside `COUNT(*)`).
    Wildcard,
    /// `EXCLUDED.<column>` reference inside upsert `DO UPDATE` / `ON DUPLICATE KEY UPDATE`.
    Excluded(String),
    /// Binary expression (`left op right`).
    Binary {
        /// Binary operator.
        op: JsBinOp,
        /// Left operand.
        left: Box<Self>,
        /// Right operand.
        right: Box<Self>,
    },
    /// Conjunction (`a AND b AND ...`).
    And(Vec<Self>),
    /// Disjunction (`a OR b OR ...`).
    Or(Vec<Self>),
    /// Logical negation (`NOT expr`).
    Not(Box<Self>),
    /// Arithmetic negation (`-expr`).
    Neg(Box<Self>),
    /// `expr IS NULL`.
    IsNull(Box<Self>),
    /// `expr IS NOT NULL`.
    IsNotNull(Box<Self>),
    /// `expr [NOT] IN (...)` list predicate.
    InList {
        /// Left-hand expression.
        expr: Box<Self>,
        /// Candidate expressions.
        list: Vec<Self>,
        /// When `true`, renders `NOT IN`.
        negated: bool,
    },
    /// `expr [NOT] IN (SELECT ...)` subquery predicate.
    InSubquery {
        /// Left-hand expression.
        expr: Box<Self>,
        /// Subquery `SELECT`.
        query: Box<JsSelect>,
        /// When `true`, renders `NOT IN`.
        negated: bool,
    },
    /// `expr [NOT] BETWEEN low AND high`.
    Between {
        /// Target expression.
        expr: Box<Self>,
        /// Lower bound expression.
        low: Box<Self>,
        /// Upper bound expression.
        high: Box<Self>,
        /// When `true`, renders `NOT BETWEEN`.
        negated: bool,
    },
    /// SQL function call `name([DISTINCT] args...)`.
    Func {
        /// Function identifier.
        name: String,
        /// Function arguments.
        args: Vec<Self>,
        /// When `true`, renders `DISTINCT` before arguments.
        distinct: bool,
    },
    /// Searched `CASE WHEN ... THEN ... [ELSE ...] END`.
    Case {
        /// Ordered `(when, then)` branches.
        when_then: Vec<(Self, Self)>,
        /// Optional `ELSE` expression.
        else_expr: Option<Box<Self>>,
    },
    /// Scalar subquery `(SELECT ...)`.
    Subquery(Box<JsSelect>),
    /// `EXISTS (SELECT ...)`.
    Exists(Box<JsSelect>),
    /// Raw expression fragment with indexed and/or inline parameters.
    Raw {
        /// Raw SQL fragment text.
        sql: String,
        /// Indices into `ParsedJsQuery::params`.
        param_indices: Vec<usize>,
        /// Inline parameter values appended after `param_indices`.
        inline_params: Vec<Value>,
    },
    /// Nested `sql` tagged-template fragment used as an expression.
    SqlFragment(Vec<JsSqlSegment>),
    /// Dialect-specialized expression with optional fallback and per-dialect overrides.
    ByDialect {
        /// Default fallback expression when no override matches the target dialect.
        default: Option<Box<Self>>,
        /// Dialect-specific overrides as `(dialect_name, expr)` pairs.
        overrides: Vec<(String, Self)>,
    },
}

/// `JOIN` clause in a [`JsSelect`].
#[derive(Clone, Debug, PartialEq)]
pub struct JsJoinClause {
    /// Join kind (`INNER`, `LEFT`, `RIGHT`, `FULL`, `CROSS`).
    pub kind: JoinKind,
    /// Joined table reference.
    pub table: JsTableRef,
    /// Optional `ON` predicate.
    pub on: Option<JsExpr>,
}

/// Common Table Expression (`WITH [RECURSIVE] name AS (SELECT ...)`).
#[derive(Clone, Debug, PartialEq)]
pub struct JsCte {
    /// CTE name.
    pub name: String,
    /// Whether `WITH RECURSIVE` is required.
    pub recursive: bool,
    /// CTE body query.
    pub query: Box<JsSelect>,
}

/// `ORDER BY` term in a [`JsSelect`].
#[derive(Clone, Debug, PartialEq)]
pub struct JsOrderBy {
    /// Ordering expression.
    pub expr: JsExpr,
    /// Sort direction.
    pub dir: OrderDir,
    /// Optional `NULLS FIRST` (`Some(true)`) or `NULLS LAST` (`Some(false)`).
    pub nulls_first: Option<bool>,
}

/// Compound set operation kind between two `SELECT` queries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsSetOpKind {
    /// `UNION`.
    Union,
    /// `UNION ALL`.
    UnionAll,
    /// `INTERSECT`.
    Intersect,
    /// `EXCEPT`.
    Except,
}

/// `SELECT` query AST.
#[derive(Clone, Debug, PartialEq)]
pub struct JsSelect {
    /// `WITH` CTEs.
    pub ctes: Vec<JsCte>,
    /// `SELECT DISTINCT`.
    pub distinct: bool,
    /// Projected select items.
    pub items: Vec<JsSelectItem>,
    /// Optional `FROM` table.
    pub from: Option<JsTableRef>,
    /// `JOIN` clauses.
    pub joins: Vec<JsJoinClause>,
    /// Optional `WHERE` predicate.
    pub where_expr: Option<JsExpr>,
    /// `GROUP BY` expressions.
    pub group_by: Vec<JsExpr>,
    /// Optional `HAVING` predicate.
    pub having: Option<JsExpr>,
    /// `ORDER BY` items.
    pub order_by: Vec<JsOrderBy>,
    /// Optional `LIMIT`.
    pub limit: Option<u64>,
    /// Optional `OFFSET`.
    pub offset: Option<u64>,
    /// Optional row-locking mode (`FOR UPDATE`, `FOR SHARE`, etc.).
    pub lock: Option<LockMode>,
    /// Compound set operations (`UNION`, `UNION ALL`, `INTERSECT`, `EXCEPT`).
    pub set_ops: Vec<(JsSetOpKind, JsSelect)>,
}

/// Conflict-handling strategy on an [`JsInsert`].
#[derive(Clone, Debug, PartialEq)]
pub enum JsOnConflict {
    /// `ON CONFLICT (...) DO NOTHING`.
    Ignore {
        /// Conflict target column names.
        target: Vec<String>,
    },
    /// `ON CONFLICT (...) DO UPDATE SET ...`.
    Update {
        /// Conflict target column names.
        target: Vec<String>,
        /// Columns updated from `EXCLUDED.<column>`.
        columns: Vec<String>,
        /// Explicit `(column, expr)` update assignments.
        set: Vec<(String, JsExpr)>,
    },
    /// MySQL/MariaDB `INSERT IGNORE`.
    InsertIgnore,
    /// MySQL/MariaDB `ON DUPLICATE KEY UPDATE ...`.
    OnDuplicateKeyUpdate {
        /// Columns updated from `VALUES(column)` / alias.
        columns: Vec<String>,
        /// Explicit `(column, expr)` update assignments.
        set: Vec<(String, JsExpr)>,
    },
}

/// `INSERT` query AST.
#[derive(Clone, Debug, PartialEq)]
pub struct JsInsert {
    /// Target table.
    pub table: JsTableRef,
    /// Target column names.
    pub columns: Vec<String>,
    /// Value rows to insert.
    pub rows: Vec<Vec<JsExpr>>,
    /// Optional conflict-handling clause.
    pub on_conflict: Option<JsOnConflict>,
    /// Optional `RETURNING` projection items.
    pub returning: Vec<JsSelectItem>,
}

/// `UPDATE` query AST.
#[derive(Clone, Debug, PartialEq)]
pub struct JsUpdate {
    /// Target table.
    pub table: JsTableRef,
    /// `(column, value)` assignments.
    pub assignments: Vec<(String, JsExpr)>,
    /// Optional `WHERE` predicate.
    pub where_expr: Option<JsExpr>,
    /// Explicit opt-in allowing an unfiltered `UPDATE` without `WHERE`.
    pub unfiltered: bool,
    /// Optional `RETURNING` projection items.
    pub returning: Vec<JsSelectItem>,
}

/// `DELETE` query AST.
#[derive(Clone, Debug, PartialEq)]
pub struct JsDelete {
    /// Target table.
    pub table: JsTableRef,
    /// Optional `WHERE` predicate.
    pub where_expr: Option<JsExpr>,
    /// Explicit opt-in allowing an unfiltered `DELETE` without `WHERE`.
    pub unfiltered: bool,
    /// Optional `RETURNING` projection items.
    pub returning: Vec<JsSelectItem>,
}

/// Top-level decoded query AST before dialect compilation.
#[derive(Clone, Debug, PartialEq)]
pub enum ParsedJsAst {
    /// A `SELECT` query.
    Select(JsSelect),
    /// An `INSERT` statement.
    Insert(JsInsert),
    /// An `UPDATE` statement.
    Update(JsUpdate),
    /// A `DELETE` statement.
    Delete(JsDelete),
    /// A top-level `sql` tagged-template fragment.
    SqlFragment(Vec<JsSqlSegment>),
}

/// Owned, `Send + Sync` decoded AST paired with its parameter table.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedJsQuery {
    /// Decoded query AST.
    pub ast: ParsedJsAst,
    /// Flat parameter values indexed by [`JsExpr::Param`] and [`JsSqlSegment::Param`].
    pub params: Vec<Value>,
}

/// Dialect-compiled query AST ready for execution or SQL rendering.
pub enum CompiledJsQuery {
    /// Compiled `SELECT` AST.
    Select(Select),
    /// Compiled `INSERT` AST.
    Insert(Insert),
    /// Compiled `UPDATE` AST.
    Update(Update),
    /// Compiled `DELETE` AST.
    Delete(Delete),
    /// Compiled top-level SQL segments.
    SqlSegments(Vec<SqlSegment>),
}

impl CompiledJsQuery {
    /// Returns the underlying [`Query`] trait object for `SELECT`/`INSERT`/`UPDATE`/`DELETE`,
    /// or `None` for [`CompiledJsQuery::SqlSegments`].
    #[must_use]
    pub fn as_query(&self) -> Option<&dyn Query> {
        match self {
            Self::Select(q) => Some(q),
            Self::Insert(q) => Some(q),
            Self::Update(q) => Some(q),
            Self::Delete(q) => Some(q),
            Self::SqlSegments(_) => None,
        }
    }
}

/// Parses a dialect string (`sqlite`, `postgres`, `mysql`, `mariadb`, or `mssql`) into [`ProviderDialect`].
///
/// # Errors
/// Returns [`AstError::InvalidParam`] when `name` is not one of the five supported dialects.
pub fn provider_dialect_from_str(name: &str) -> Result<ProviderDialect, AstError> {
    match name {
        "sqlite" => Ok(ProviderDialect::Sqlite),
        "postgres" => Ok(ProviderDialect::Postgres),
        "mysql" => Ok(ProviderDialect::MySql),
        "mariadb" => Ok(ProviderDialect::MariaDb),
        "mssql" => Ok(ProviderDialect::Mssql),
        _ => Err(AstError::invalid_param(
            "dialect must be sqlite, postgres, mysql, mariadb, or mssql",
        )),
    }
}

/// Parses a binary operator token from JS query AST nodes into [`JsBinOp`].
///
/// # Errors
/// Returns [`AstError::InvalidParam`] for unknown operator names.
pub fn decode_bin_op(op: &str) -> Result<JsBinOp, AstError> {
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
        _ => Err(AstError::invalid_param(
            "unknown binary expression operator",
        )),
    }
}

/// Parses a join kind string (`inner`, `left`, `right`, `full`, `cross`) into [`JoinKind`].
///
/// # Errors
/// Returns [`AstError::InvalidParam`] for unknown join kinds.
pub fn decode_join_kind(kind: &str) -> Result<JoinKind, AstError> {
    match kind {
        "inner" => Ok(JoinKind::Inner),
        "left" => Ok(JoinKind::Left),
        "right" => Ok(JoinKind::Right),
        "full" => Ok(JoinKind::Full),
        "cross" => Ok(JoinKind::Cross),
        _ => Err(AstError::invalid_param("unknown join kind")),
    }
}

/// Parses a row-locking mode string (`forUpdate`, `forShare`, `skipLocked`, `nowait`) into [`LockMode`].
///
/// # Errors
/// Returns [`AstError::InvalidParam`] for unknown lock modes.
pub fn decode_lock_mode(mode: &str) -> Result<LockMode, AstError> {
    match mode {
        "forUpdate" | "update" => Ok(LockMode::ForUpdate),
        "forShare" | "share" => Ok(LockMode::ForShare),
        "skipLocked" => Ok(LockMode::ForUpdateSkipLocked),
        "nowait" => Ok(LockMode::ForUpdateNoWait),
        _ => Err(AstError::invalid_param("unknown select lock mode")),
    }
}

/// Parses a compound set operation string (`union`, `unionAll`, `intersect`, `except`) into [`JsSetOpKind`].
///
/// # Errors
/// Returns [`AstError::InvalidParam`] for unknown set operation kinds.
pub fn decode_set_op_kind(op: &str) -> Result<JsSetOpKind, AstError> {
    match op {
        "union" => Ok(JsSetOpKind::Union),
        "unionAll" => Ok(JsSetOpKind::UnionAll),
        "intersect" => Ok(JsSetOpKind::Intersect),
        "except" => Ok(JsSetOpKind::Except),
        _ => Err(AstError::invalid_param("unknown setOp kind")),
    }
}

struct CompileBudget {
    depth: usize,
    nodes: usize,
}

impl CompileBudget {
    const fn new() -> Self {
        Self { depth: 0, nodes: 0 }
    }

    fn enter(&mut self) -> Result<(), AstError> {
        if self.depth >= MAX_AST_DEPTH {
            return Err(AstError::too_deep());
        }
        if self.nodes >= MAX_AST_NODES {
            return Err(AstError::invalid_param(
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

    fn bump_node(&mut self) -> Result<(), AstError> {
        if self.nodes >= MAX_AST_NODES {
            return Err(AstError::invalid_param(
                "query AST exceeds maximum node limit",
            ));
        }
        self.nodes += 1;
        Ok(())
    }
}

impl ParsedJsQuery {
    /// Compiles this decoded query AST for `dialect`.
    ///
    /// # Errors
    /// Returns [`AstError`] if depth/node bounds, parameter indices, identifiers,
    /// dialect rules, or SQL fragment validations fail.
    pub fn compile(self, dialect: ProviderDialect) -> Result<CompiledJsQuery, AstError> {
        compile(self, dialect)
    }
}

/// Compiles a [`ParsedJsQuery`] for `dialect`, enforcing AST depth/node bounds
/// and validating all identifiers, parameter references, and SQL fragments.
///
/// # Errors
/// Returns [`AstError`] if depth/node bounds, parameter indices, identifiers,
/// dialect rules, or SQL fragment validations fail.
pub fn compile(
    query: ParsedJsQuery,
    dialect: ProviderDialect,
) -> Result<CompiledJsQuery, AstError> {
    if query.params.len() > MAX_AST_PARAMS {
        return Err(AstError::invalid_param(
            "query parameter count exceeds limit",
        ));
    }
    let params = &query.params;
    let mut budget = CompileBudget::new();
    match query.ast {
        ParsedJsAst::Select(sel) => {
            compile_select_inner(sel, params, dialect, &mut budget).map(CompiledJsQuery::Select)
        }
        ParsedJsAst::Insert(ins) => {
            compile_insert_inner(ins, params, dialect, &mut budget).map(CompiledJsQuery::Insert)
        }
        ParsedJsAst::Update(upd) => {
            compile_update_inner(upd, params, dialect, &mut budget).map(CompiledJsQuery::Update)
        }
        ParsedJsAst::Delete(del) => {
            compile_delete_inner(del, params, dialect, &mut budget).map(CompiledJsQuery::Delete)
        }
        ParsedJsAst::SqlFragment(segs) => {
            compile_js_segments_inner(&segs, params, &mut budget).map(CompiledJsQuery::SqlSegments)
        }
    }
}

/// Compiles a [`JsTableRef`] into a validated [`TableRef`].
///
/// # Errors
/// Returns [`AstError`] when table, schema, or alias identifiers are invalid.
pub fn compile_table_ref(t: JsTableRef) -> Result<TableRef, AstError> {
    let mut table = match t.schema {
        Some(schema) => TableRef::with_schema(schema, t.name)?,
        None => TableRef::new(t.name)?,
    };
    if let Some(alias) = t.alias {
        table = table.alias(alias)?;
    }
    Ok(table)
}

/// Compiles a [`JsSelectItem`] into a [`SelectItem`] for `dialect`.
///
/// # Errors
/// Returns [`AstError`] if identifiers, parameter indices, expressions, or bounds fail.
pub fn compile_select_item(
    item: JsSelectItem,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<SelectItem, AstError> {
    let mut budget = CompileBudget::new();
    compile_select_item_inner(item, params, dialect, &mut budget)
}

fn compile_select_item_inner(
    item: JsSelectItem,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<SelectItem, AstError> {
    budget.enter()?;
    let res = match item {
        JsSelectItem::Star => Ok(SelectItem::Star),
        JsSelectItem::TableStar(tbl) => Ok(SelectItem::TableStar(Ident::new(tbl)?)),
        JsSelectItem::Expr { expr, alias } => {
            let compiled_expr = compile_expr_inner(expr, params, dialect, budget)?;
            match alias {
                Some(a) => compiled_expr.alias(a).map_err(AstError::from),
                None => Ok(SelectItem::from(compiled_expr)),
            }
        }
    };
    budget.exit();
    res
}

fn lookup_param(params: &[Value], idx: usize) -> Result<Value, AstError> {
    params
        .get(idx)
        .cloned()
        .ok_or_else(|| AstError::invalid_param("AST parameter index is out of bounds"))
}

/// Compiles a slice of [`JsSqlSegment`] into [`SqlSegment`]s using `params`.
///
/// # Errors
/// Returns [`AstError`] if any parameter index is out of bounds or node limits are exceeded.
pub fn compile_js_segments(
    segments: &[JsSqlSegment],
    params: &[Value],
) -> Result<Vec<SqlSegment>, AstError> {
    let mut budget = CompileBudget::new();
    compile_js_segments_inner(segments, params, &mut budget)
}

fn compile_js_segments_inner(
    segments: &[JsSqlSegment],
    params: &[Value],
    budget: &mut CompileBudget,
) -> Result<Vec<SqlSegment>, AstError> {
    if segments.len() > MAX_AST_NODES {
        return Err(AstError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
    let mut out = Vec::with_capacity(segments.len());
    for seg in segments {
        budget.bump_node()?;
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

/// Compiles a nested `sql` fragment into an [`Expr::raw`] node, rejecting
/// semicolons, unbalanced parentheses, and unclosed line comments across
/// segment boundaries.
///
/// # Errors
/// Returns [`AstError`] if identifiers, parameter indices, or SQL fragment checks fail.
pub fn compile_sql_fragment_to_expr(
    segments: Vec<JsSqlSegment>,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Expr, AstError> {
    let mut budget = CompileBudget::new();
    compile_sql_fragment_to_expr_inner(segments, params, dialect, &mut budget)
}

fn compile_sql_fragment_to_expr_inner(
    segments: Vec<JsSqlSegment>,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    let seg_count = segments.len();
    if seg_count > MAX_AST_NODES {
        return Err(AstError::invalid_param(
            "query AST exceeds maximum node limit",
        ));
    }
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
        budget.bump_node()?;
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
                    let t_id = Ident::new(tbl.clone())?;
                    sql_dialect.write_quoted_ident(&mut raw_sql, t_id.as_str());
                    raw_sql.push('.');
                }
                let c_id = Ident::new(column.clone())?;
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
        compile_segments(&check_segments, dialect)?;
        let check_all = vec![Param::Bool(false); raw_values.len()];
        compile_raw_fragment_for_dialect(&raw_sql, &check_all, dialect, 0)?;
    }
    Ok(Expr::raw(raw_sql, raw_values))
}

/// Compiles a [`JsExpr`] into a [`neotales_dbapi::query::Expr`] for `dialect`.
///
/// # Errors
/// Returns [`AstError`] if depth/node bounds, parameter indices, identifiers,
/// dialect names, or raw fragments fail validation.
pub fn compile_expr(
    expr: JsExpr,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Expr, AstError> {
    let mut budget = CompileBudget::new();
    compile_expr_inner(expr, params, dialect, &mut budget)
}

#[inline(never)]
fn compile_expr_binary(
    op: JsBinOp,
    left: JsExpr,
    right: JsExpr,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    let lhs = compile_expr_inner(left, params, dialect, budget)?;
    let rhs = compile_expr_inner(right, params, dialect, budget)?;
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

#[inline(never)]
fn compile_expr_list(
    items: Vec<JsExpr>,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Vec<Expr>, AstError> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(compile_expr_inner(item, params, dialect, budget)?);
    }
    Ok(out)
}

#[inline(never)]
fn compile_expr_case(
    when_then: Vec<(JsExpr, JsExpr)>,
    else_expr: Option<Box<JsExpr>>,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    let mut arms = Vec::with_capacity(when_then.len());
    for (w, t) in when_then {
        budget.bump_node()?;
        arms.push((
            compile_expr_inner(w, params, dialect, budget)?,
            compile_expr_inner(t, params, dialect, budget)?,
        ));
    }
    let else_node = match else_expr {
        Some(e) => Some(compile_expr_inner(*e, params, dialect, budget)?),
        None => None,
    };
    Ok(Expr::case(arms, else_node))
}

#[inline(never)]
fn compile_expr_by_dialect(
    default: Option<Box<JsExpr>>,
    overrides: Vec<(String, JsExpr)>,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    if overrides.len() > MAX_BY_DIALECT_OVERRIDES {
        return Err(AstError::invalid_param(
            "byDialect overrides exceed dialect count",
        ));
    }
    let def = match default {
        Some(d) => Some(compile_expr_inner(*d, params, dialect, budget)?),
        None => None,
    };
    let mut compiled_overrides = Vec::with_capacity(overrides.len());
    for (d_str, expr) in overrides {
        budget.bump_node()?;
        let d = provider_dialect_from_str(&d_str)?;
        compiled_overrides.push((d, compile_expr_inner(expr, params, dialect, budget)?));
    }
    Ok(Expr::by_dialect(def, compiled_overrides))
}

#[inline(never)]
fn compile_expr_col(table: Option<String>, column: String) -> Result<Expr, AstError> {
    let col_ref = match table {
        Some(t) => ColumnRef::qualified(t, column)?,
        None => ColumnRef::new(column)?,
    };
    Ok(Expr::col(col_ref))
}

#[inline(never)]
fn compile_expr_in_list(
    expr: JsExpr,
    list: Vec<JsExpr>,
    negated: bool,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    let lhs = compile_expr_inner(expr, params, dialect, budget)?;
    let compiled_list = compile_expr_list(list, params, dialect, budget)?;
    Ok(if negated {
        lhs.not_in_list(compiled_list)
    } else {
        lhs.in_list(compiled_list)
    })
}

#[inline(never)]
fn compile_expr_in_subquery(
    expr: JsExpr,
    query: JsSelect,
    negated: bool,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    let lhs = compile_expr_inner(expr, params, dialect, budget)?;
    let select = compile_select_inner(query, params, dialect, budget)?;
    Ok(if negated {
        lhs.not_in_subquery(select)
    } else {
        lhs.in_subquery(select)
    })
}

#[inline(never)]
fn compile_expr_between(
    expr: JsExpr,
    low: JsExpr,
    high: JsExpr,
    negated: bool,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    let target = compile_expr_inner(expr, params, dialect, budget)?;
    let lo = compile_expr_inner(low, params, dialect, budget)?;
    let hi = compile_expr_inner(high, params, dialect, budget)?;
    Ok(if negated {
        target.not_between(lo, hi)
    } else {
        target.between(lo, hi)
    })
}

#[inline(never)]
fn compile_expr_func(
    name: String,
    args: Vec<JsExpr>,
    distinct: bool,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    let compiled_args = compile_expr_list(args, params, dialect, budget)?;
    if distinct {
        Expr::func_distinct(name, compiled_args).map_err(AstError::from)
    } else {
        Expr::func(name, compiled_args).map_err(AstError::from)
    }
}

#[inline(never)]
fn compile_expr_raw(
    sql: String,
    param_indices: Vec<usize>,
    inline_params: Vec<Value>,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Expr, AstError> {
    let mut values = Vec::with_capacity(param_indices.len() + inline_params.len());
    for idx in param_indices {
        values.push(lookup_param(params, idx)?);
    }
    values.extend(inline_params);
    let check = vec![Param::Bool(false); values.len()];
    compile_raw_fragment_for_dialect(&sql, &check, dialect, 0)?;
    Ok(Expr::raw(sql, values))
}

#[inline(never)]
fn compile_expr_subquery(
    select: JsSelect,
    exists: bool,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    let compiled = compile_select_inner(select, params, dialect, budget)?;
    Ok(if exists {
        Expr::exists(compiled)
    } else {
        Expr::subquery(compiled)
    })
}

fn compile_expr_inner(
    expr: JsExpr,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Expr, AstError> {
    budget.enter()?;
    let res = match expr {
        JsExpr::Col { table, column } => compile_expr_col(table, column),
        JsExpr::Param(idx) => Ok(Expr::Param(lookup_param(params, idx)?)),
        JsExpr::Null => Ok(Expr::Null),
        JsExpr::Wildcard => Ok(Expr::Wildcard),
        JsExpr::Excluded(col) => Ok(Expr::Excluded(Ident::new(col)?)),
        JsExpr::Binary { op, left, right } => {
            compile_expr_binary(op, *left, *right, params, dialect, budget)
        }
        JsExpr::And(items) => Ok(Expr::And(compile_expr_list(
            items, params, dialect, budget,
        )?)),
        JsExpr::Or(items) => Ok(Expr::Or(compile_expr_list(items, params, dialect, budget)?)),
        JsExpr::Not(inner) => Ok(compile_expr_inner(*inner, params, dialect, budget)?.negate()),
        JsExpr::Neg(inner) => Ok(compile_expr_inner(*inner, params, dialect, budget)?.arith_neg()),
        JsExpr::IsNull(inner) => Ok(compile_expr_inner(*inner, params, dialect, budget)?.is_null()),
        JsExpr::IsNotNull(inner) => {
            Ok(compile_expr_inner(*inner, params, dialect, budget)?.is_not_null())
        }
        JsExpr::InList {
            expr,
            list,
            negated,
        } => compile_expr_in_list(*expr, list, negated, params, dialect, budget),
        JsExpr::InSubquery {
            expr,
            query,
            negated,
        } => compile_expr_in_subquery(*expr, *query, negated, params, dialect, budget),
        JsExpr::Between {
            expr,
            low,
            high,
            negated,
        } => compile_expr_between(*expr, *low, *high, negated, params, dialect, budget),
        JsExpr::Func {
            name,
            args,
            distinct,
        } => compile_expr_func(name, args, distinct, params, dialect, budget),
        JsExpr::Case {
            when_then,
            else_expr,
        } => compile_expr_case(when_then, else_expr, params, dialect, budget),
        JsExpr::Subquery(select) => compile_expr_subquery(*select, false, params, dialect, budget),
        JsExpr::Exists(select) => compile_expr_subquery(*select, true, params, dialect, budget),
        JsExpr::Raw {
            sql,
            param_indices,
            inline_params,
        } => compile_expr_raw(sql, param_indices, inline_params, params, dialect),
        JsExpr::SqlFragment(segs) => {
            compile_sql_fragment_to_expr_inner(segs, params, dialect, budget)
        }
        JsExpr::ByDialect { default, overrides } => {
            compile_expr_by_dialect(default, overrides, params, dialect, budget)
        }
    };
    budget.exit();
    res
}

/// Compiles a [`JsSelect`] AST into a [`Select`] for `dialect`.
///
/// # Errors
/// Returns [`AstError`] if depth/node bounds, parameter indices, identifiers, or expressions fail.
pub fn compile_select(
    js: JsSelect,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Select, AstError> {
    let mut budget = CompileBudget::new();
    compile_select_inner(js, params, dialect, &mut budget)
}

fn compile_select_inner(
    js: JsSelect,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Select, AstError> {
    budget.enter()?;
    let res = compile_select_dispatch(js, params, dialect, budget);
    budget.exit();
    res
}

fn compile_select_dispatch(
    js: JsSelect,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Select, AstError> {
    let mut select = Select::new();

    for cte in js.ctes {
        budget.bump_node()?;
        let cte_query = compile_select_inner(*cte.query, params, dialect, budget)?;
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
        select = select.select_item(compile_select_item_inner(item, params, dialect, budget)?);
    }

    if let Some(from) = js.from {
        budget.bump_node()?;
        select = select.from(compile_table_ref(from)?);
    }

    for join in js.joins {
        budget.bump_node()?;
        budget.bump_node()?;
        let table = compile_table_ref(join.table)?;
        let on = match join.on {
            Some(expr) => Some(compile_expr_inner(expr, params, dialect, budget)?),
            None => None,
        };
        select = select.join(join.kind, table, on);
    }

    if let Some(where_expr) = js.where_expr {
        select = select.where_expr(compile_expr_inner(where_expr, params, dialect, budget)?);
    }

    for gb in js.group_by {
        select = select.group_by(compile_expr_inner(gb, params, dialect, budget)?);
    }

    if let Some(having) = js.having {
        select = select.having(compile_expr_inner(having, params, dialect, budget)?);
    }

    for ob in js.order_by {
        budget.bump_node()?;
        let expr = compile_expr_inner(ob.expr, params, dialect, budget)?;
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
        budget.bump_node()?;
        let rhs_compiled = compile_select_inner(rhs, params, dialect, budget)?;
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
    budget: &mut CompileBudget,
) -> Result<Vec<(Ident, Expr)>, AstError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(columns.len() + set.len());
    for col in columns {
        budget.bump_node()?;
        let id = Ident::new(col)?;
        if !seen.insert(id.as_str().to_owned()) {
            return Err(AstError::invalid_param(
                "duplicate column in conflict update",
            ));
        }
        let rhs = Expr::Excluded(id.clone());
        out.push((id, rhs));
    }
    for (col, expr) in set {
        let id = Ident::new(col)?;
        if !seen.insert(id.as_str().to_owned()) {
            return Err(AstError::invalid_param(
                "duplicate column in conflict update",
            ));
        }
        out.push((id, compile_expr_inner(expr, params, dialect, budget)?));
    }
    Ok(out)
}

/// Compiles a [`JsInsert`] AST into an [`Insert`] for `dialect`.
///
/// # Errors
/// Returns [`AstError`] if depth/node bounds, parameter indices, identifiers, row arity, or conflict clauses fail.
pub fn compile_insert(
    js: JsInsert,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Insert, AstError> {
    let mut budget = CompileBudget::new();
    compile_insert_inner(js, params, dialect, &mut budget)
}

fn compile_insert_inner(
    js: JsInsert,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Insert, AstError> {
    budget.enter()?;
    let res = (|| {
        budget.bump_node()?;
        let table = compile_table_ref(js.table)?;
        let mut insert = Insert::into(table);
        if !js.columns.is_empty() {
            for _ in 0..js.columns.len() {
                budget.bump_node()?;
            }
            insert = insert.columns(js.columns);
        }
        for row in js.rows {
            let mut compiled_row = Vec::with_capacity(row.len());
            for cell in row {
                compiled_row.push(compile_expr_inner(cell, params, dialect, budget)?);
            }
            insert = insert.values_row(compiled_row)?;
        }

        if let Some(oc) = js.on_conflict {
            insert = match oc {
                JsOnConflict::Ignore { target } => {
                    for _ in 0..target.len() {
                        budget.bump_node()?;
                    }
                    insert.on_conflict_do_nothing(target)
                }
                JsOnConflict::Update {
                    target,
                    columns,
                    set,
                } => {
                    for _ in 0..target.len() {
                        budget.bump_node()?;
                    }
                    if set.is_empty() {
                        for _ in 0..columns.len() {
                            budget.bump_node()?;
                        }
                        insert.on_conflict(target).do_update_excluded(columns)
                    } else {
                        let assignments =
                            build_conflict_assignments(columns, set, params, dialect, budget)?;
                        insert.on_conflict(target).do_update(assignments)
                    }
                }
                JsOnConflict::InsertIgnore => insert.insert_ignore(),
                JsOnConflict::OnDuplicateKeyUpdate { columns, set } => {
                    if set.is_empty() {
                        for _ in 0..columns.len() {
                            budget.bump_node()?;
                        }
                        insert.on_duplicate_key_update_excluded(columns)
                    } else {
                        let assignments =
                            build_conflict_assignments(columns, set, params, dialect, budget)?;
                        insert.on_duplicate_key_update(assignments)
                    }
                }
            };
        }

        if !js.returning.is_empty() {
            let mut items = Vec::with_capacity(js.returning.len());
            for item in js.returning {
                items.push(compile_select_item_inner(item, params, dialect, budget)?);
            }
            insert = insert.returning(items);
        }

        Ok(insert)
    })();
    budget.exit();
    res
}

/// Compiles a [`JsUpdate`] AST into an [`Update`] for `dialect`.
///
/// # Errors
/// Returns [`AstError`] if depth/node bounds, parameter indices, identifiers, or expressions fail.
pub fn compile_update(
    js: JsUpdate,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Update, AstError> {
    let mut budget = CompileBudget::new();
    compile_update_inner(js, params, dialect, &mut budget)
}

fn compile_update_inner(
    js: JsUpdate,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Update, AstError> {
    budget.enter()?;
    let res = (|| {
        budget.bump_node()?;
        let table = compile_table_ref(js.table)?;
        let mut update = Update::table(table);
        for (col, val) in js.assignments {
            budget.bump_node()?;
            let compiled_val = compile_expr_inner(val, params, dialect, budget)?;
            update = update.set(col, compiled_val);
        }
        if let Some(where_expr) = js.where_expr {
            update = update.where_expr(compile_expr_inner(where_expr, params, dialect, budget)?);
        }
        if js.unfiltered {
            update = update.unfiltered();
        }
        if !js.returning.is_empty() {
            let mut items = Vec::with_capacity(js.returning.len());
            for item in js.returning {
                items.push(compile_select_item_inner(item, params, dialect, budget)?);
            }
            update = update.returning(items);
        }
        Ok(update)
    })();
    budget.exit();
    res
}

/// Compiles a [`JsDelete`] AST into a [`Delete`] for `dialect`.
///
/// # Errors
/// Returns [`AstError`] if depth/node bounds, parameter indices, identifiers, or expressions fail.
pub fn compile_delete(
    js: JsDelete,
    params: &[Value],
    dialect: ProviderDialect,
) -> Result<Delete, AstError> {
    let mut budget = CompileBudget::new();
    compile_delete_inner(js, params, dialect, &mut budget)
}

fn compile_delete_inner(
    js: JsDelete,
    params: &[Value],
    dialect: ProviderDialect,
    budget: &mut CompileBudget,
) -> Result<Delete, AstError> {
    budget.enter()?;
    let res = (|| {
        budget.bump_node()?;
        let table = compile_table_ref(js.table)?;
        let mut delete = Delete::from(table);
        if let Some(where_expr) = js.where_expr {
            delete = delete.where_expr(compile_expr_inner(where_expr, params, dialect, budget)?);
        }
        if js.unfiltered {
            delete = delete.unfiltered();
        }
        if !js.returning.is_empty() {
            let mut items = Vec::with_capacity(js.returning.len());
            for item in js.returning {
                items.push(compile_select_item_inner(item, params, dialect, budget)?);
            }
            delete = delete.returning(items);
        }
        Ok(delete)
    })();
    budget.exit();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    fn render_query(
        query: ParsedJsQuery,
        dialect: ProviderDialect,
    ) -> Result<(String, Vec<Value>), AstError> {
        let compiled = compile(query, dialect)?;
        match compiled {
            CompiledJsQuery::SqlSegments(segs) => {
                let built = compile_segments(&segs, dialect)?;
                let (sql, params) = built.into_parts();
                Ok((sql, params.into_iter().map(|p| p.value().clone()).collect()))
            }
            other => {
                let built = other
                    .as_query()
                    .expect("compiled query")
                    .render(dialect)
                    .map_err(AstError::from)?;
                let (sql, params) = built.into_parts();
                Ok((sql, params.into_iter().map(|p| p.value().clone()).collect()))
            }
        }
    }

    fn simple_select() -> JsSelect {
        JsSelect {
            ctes: Vec::new(),
            distinct: false,
            items: vec![JsSelectItem::Expr {
                expr: JsExpr::Col {
                    table: Some("u".to_owned()),
                    column: "id".to_owned(),
                },
                alias: None,
            }],
            from: Some(JsTableRef {
                name: "users".to_owned(),
                schema: None,
                alias: Some("u".to_owned()),
            }),
            joins: Vec::new(),
            where_expr: Some(JsExpr::Binary {
                op: JsBinOp::Eq,
                left: Box::new(JsExpr::Col {
                    table: Some("u".to_owned()),
                    column: "tenant_id".to_owned(),
                }),
                right: Box::new(JsExpr::Param(0)),
            }),
            group_by: Vec::new(),
            having: None,
            order_by: vec![JsOrderBy {
                expr: JsExpr::Col {
                    table: Some("u".to_owned()),
                    column: "id".to_owned(),
                },
                dir: OrderDir::Asc,
                nulls_first: None,
            }],
            limit: Some(10),
            offset: Some(5),
            lock: None,
            set_ops: Vec::new(),
        }
    }

    #[test]
    fn select_compiles_for_all_four_dialects() {
        let cases = [
            (
                ProviderDialect::Sqlite,
                r#"SELECT "u"."id" FROM "users" AS "u" WHERE ("u"."tenant_id" = ?) ORDER BY "u"."id" ASC LIMIT 10 OFFSET 5"#,
            ),
            (
                ProviderDialect::Postgres,
                r#"SELECT "u"."id" FROM "users" AS "u" WHERE ("u"."tenant_id" = $1) ORDER BY "u"."id" ASC LIMIT 10 OFFSET 5"#,
            ),
            (
                ProviderDialect::MySql,
                "SELECT `u`.`id` FROM `users` AS `u` WHERE (`u`.`tenant_id` = ?) ORDER BY `u`.`id` ASC LIMIT 10 OFFSET 5",
            ),
            (
                ProviderDialect::Mssql,
                r#"SELECT [u].[id] FROM [users] AS [u] WHERE ([u].[tenant_id] = @P1) ORDER BY [u].[id] ASC OFFSET 5 ROWS FETCH NEXT 10 ROWS ONLY"#,
            ),
        ];

        for (dialect, expected_sql) in cases {
            let query = ParsedJsQuery {
                ast: ParsedJsAst::Select(simple_select()),
                params: vec![Value::I64(42)],
            };
            let (sql, bound) = render_query(query, dialect).expect("select renders");
            assert_eq!(sql, expected_sql, "dialect {dialect:?}");
            assert_eq!(bound, vec![Value::I64(42)]);
        }
    }

    #[test]
    fn insert_update_delete_and_by_dialect_compile_across_dialects() {
        let by_dialect = JsExpr::ByDialect {
            default: Some(Box::new(JsExpr::Func {
                name: "COALESCE".to_owned(),
                args: vec![
                    JsExpr::Col {
                        table: None,
                        column: "nick".to_owned(),
                    },
                    JsExpr::Param(0),
                ],
                distinct: false,
            })),
            overrides: vec![(
                "postgres".to_owned(),
                JsExpr::Func {
                    name: "LOWER".to_owned(),
                    args: vec![JsExpr::Col {
                        table: None,
                        column: "nick".to_owned(),
                    }],
                    distinct: false,
                },
            )],
        };

        let sel_pg = ParsedJsQuery {
            ast: ParsedJsAst::Select(JsSelect {
                items: vec![JsSelectItem::Expr {
                    expr: by_dialect.clone(),
                    alias: Some("display".to_owned()),
                }],
                from: Some(JsTableRef {
                    name: "users".to_owned(),
                    schema: None,
                    alias: None,
                }),
                where_expr: None,
                order_by: Vec::new(),
                limit: None,
                offset: None,
                ..simple_select()
            }),
            params: vec![Value::Text("anon".to_owned())],
        };
        let (pg_sql, pg_params) = render_query(sel_pg, ProviderDialect::Postgres).expect("pg");
        assert_eq!(pg_sql, r#"SELECT LOWER("nick") AS "display" FROM "users""#);
        assert!(pg_params.is_empty());

        let sel_sqlite = ParsedJsQuery {
            ast: ParsedJsAst::Select(JsSelect {
                items: vec![JsSelectItem::Expr {
                    expr: by_dialect,
                    alias: Some("display".to_owned()),
                }],
                from: Some(JsTableRef {
                    name: "users".to_owned(),
                    schema: None,
                    alias: None,
                }),
                where_expr: None,
                order_by: Vec::new(),
                limit: None,
                offset: None,
                ..simple_select()
            }),
            params: vec![Value::Text("anon".to_owned())],
        };
        let (sqlite_sql, sqlite_params) =
            render_query(sel_sqlite, ProviderDialect::Sqlite).expect("sqlite");
        assert_eq!(
            sqlite_sql,
            r#"SELECT COALESCE("nick", ?) AS "display" FROM "users""#
        );
        assert_eq!(sqlite_params, vec![Value::Text("anon".to_owned())]);

        let insert_pg = ParsedJsQuery {
            ast: ParsedJsAst::Insert(JsInsert {
                table: JsTableRef {
                    name: "users".to_owned(),
                    schema: None,
                    alias: None,
                },
                columns: vec!["id".to_owned(), "name".to_owned()],
                rows: vec![vec![JsExpr::Param(0), JsExpr::Param(1)]],
                on_conflict: Some(JsOnConflict::Update {
                    target: vec!["id".to_owned()],
                    columns: vec!["name".to_owned()],
                    set: Vec::new(),
                }),
                returning: vec![JsSelectItem::Star],
            }),
            params: vec![Value::I64(1), Value::Text("alice".to_owned())],
        };
        let (ins_sql, ins_params) =
            render_query(insert_pg, ProviderDialect::Postgres).expect("pg insert");
        assert_eq!(
            ins_sql,
            r#"INSERT INTO "users" ("id", "name") VALUES ($1, $2) ON CONFLICT ("id") DO UPDATE SET "name" = "excluded"."name" RETURNING *"#
        );
        assert_eq!(
            ins_params,
            vec![Value::I64(1), Value::Text("alice".to_owned())]
        );

        let update_mssql = ParsedJsQuery {
            ast: ParsedJsAst::Update(JsUpdate {
                table: JsTableRef {
                    name: "users".to_owned(),
                    schema: None,
                    alias: None,
                },
                assignments: vec![("name".to_owned(), JsExpr::Param(0))],
                where_expr: Some(JsExpr::Binary {
                    op: JsBinOp::Eq,
                    left: Box::new(JsExpr::Col {
                        table: None,
                        column: "id".to_owned(),
                    }),
                    right: Box::new(JsExpr::Param(1)),
                }),
                unfiltered: false,
                returning: Vec::new(),
            }),
            params: vec![Value::Text("bob".to_owned()), Value::I64(7)],
        };
        let (upd_sql, upd_params) =
            render_query(update_mssql, ProviderDialect::Mssql).expect("mssql update");
        assert_eq!(
            upd_sql,
            r#"UPDATE [users] SET [name] = @P1 WHERE ([id] = @P2)"#
        );
        assert_eq!(
            upd_params,
            vec![Value::Text("bob".to_owned()), Value::I64(7)]
        );

        let delete_mysql = ParsedJsQuery {
            ast: ParsedJsAst::Delete(JsDelete {
                table: JsTableRef {
                    name: "users".to_owned(),
                    schema: None,
                    alias: None,
                },
                where_expr: Some(JsExpr::Binary {
                    op: JsBinOp::Eq,
                    left: Box::new(JsExpr::Col {
                        table: None,
                        column: "id".to_owned(),
                    }),
                    right: Box::new(JsExpr::Param(0)),
                }),
                unfiltered: false,
                returning: Vec::new(),
            }),
            params: vec![Value::I64(7)],
        };
        let (del_sql, del_params) =
            render_query(delete_mysql, ProviderDialect::MySql).expect("mysql delete");
        assert_eq!(del_sql, "DELETE FROM `users` WHERE (`id` = ?)");
        assert_eq!(del_params, vec![Value::I64(7)]);
    }

    #[test]
    fn enforces_ast_depth_and_node_limits_without_v8() {
        let mut expr = JsExpr::Col {
            table: None,
            column: "id".to_owned(),
        };
        for _ in 0..MAX_AST_DEPTH {
            expr = JsExpr::Not(Box::new(expr));
        }
        let deep_query = ParsedJsQuery {
            ast: ParsedJsAst::Select(JsSelect {
                where_expr: Some(expr),
                ..simple_select()
            }),
            params: Vec::new(),
        };
        let err = compile(deep_query, ProviderDialect::Sqlite)
            .err()
            .expect("deep AST must fail");
        assert_eq!(err, AstError::too_deep());

        let wide_items = vec![
            JsSelectItem::Expr {
                expr: JsExpr::Col {
                    table: None,
                    column: "id".to_owned(),
                },
                alias: None,
            };
            MAX_AST_NODES + 1
        ];
        let wide_query = ParsedJsQuery {
            ast: ParsedJsAst::Select(JsSelect {
                items: wide_items,
                ..simple_select()
            }),
            params: Vec::new(),
        };
        let err = compile(wide_query, ProviderDialect::Sqlite)
            .err()
            .expect("wide AST must fail");
        assert_eq!(
            err,
            AstError::invalid_param("query AST exceeds maximum node limit")
        );
    }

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
        assert!(matches!(err, AstError::Db(e) if e.kind() == ErrorKind::Sql));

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
        assert!(matches!(err, AstError::Db(e) if e.kind() == ErrorKind::Sql));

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
        assert!(matches!(err, AstError::Db(e) if e.kind() == ErrorKind::Sql));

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
        assert!(matches!(err, AstError::Db(e) if e.kind() == ErrorKind::Sql));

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

    #[test]
    fn validates_param_bounds_conflict_duplicates_and_dialects() {
        let oob = ParsedJsQuery {
            ast: ParsedJsAst::Select(simple_select()),
            params: Vec::new(),
        };
        let err = compile(oob, ProviderDialect::Sqlite)
            .err()
            .expect("missing param must fail");
        assert_eq!(
            err,
            AstError::invalid_param("AST parameter index is out of bounds")
        );

        let dup_conflict = ParsedJsQuery {
            ast: ParsedJsAst::Insert(JsInsert {
                table: JsTableRef {
                    name: "users".to_owned(),
                    schema: None,
                    alias: None,
                },
                columns: vec!["id".to_owned(), "name".to_owned()],
                rows: vec![vec![JsExpr::Param(0), JsExpr::Param(1)]],
                on_conflict: Some(JsOnConflict::Update {
                    target: vec!["id".to_owned()],
                    columns: vec!["name".to_owned()],
                    set: vec![("name".to_owned(), JsExpr::Param(1))],
                }),
                returning: Vec::new(),
            }),
            params: vec![Value::I64(1), Value::Text("a".to_owned())],
        };
        let err = compile(dup_conflict, ProviderDialect::Sqlite)
            .err()
            .expect("duplicate conflict column must fail");
        assert_eq!(
            err,
            AstError::invalid_param("duplicate column in conflict update")
        );

        assert_eq!(
            provider_dialect_from_str("sqlite").unwrap(),
            ProviderDialect::Sqlite
        );
        assert_eq!(
            provider_dialect_from_str("postgres").unwrap(),
            ProviderDialect::Postgres
        );
        assert_eq!(
            provider_dialect_from_str("mysql").unwrap(),
            ProviderDialect::MySql
        );
        assert_eq!(
            provider_dialect_from_str("mariadb").unwrap(),
            ProviderDialect::MariaDb
        );
        assert_eq!(
            provider_dialect_from_str("mssql").unwrap(),
            ProviderDialect::Mssql
        );
        assert!(provider_dialect_from_str("oracle").is_err());
    }
}
