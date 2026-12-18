//! Portable parameter binding.
//!
//! Callers write either named `@name` placeholders or anonymous `?`
//! placeholders. [`compile`] scans the SQL with a lexical scanner, replaces
//! placeholders with the target driver's positional form, and produces the
//! ordered [`Parameter`] list. It never interpolates a value into SQL and it
//! never uses a regular expression.
//!
//! The scanner understands single-quoted strings, double-quoted identifiers,
//! backtick and bracket identifiers, line and block comments, PostgreSQL dollar
//! quoting, and the operator sequences that contain `@` or `?`. It is not a SQL
//! parser: anything it cannot classify unambiguously is rejected rather than
//! guessed.
//!
//! # Portable subset
//!
//! * Named placeholders are `@` followed by an ASCII letter or `_`, then ASCII
//!   letters, digits, or `_`. Names are case-sensitive.
//! * Positional placeholders are `?` with nothing after them. PostgreSQL does
//!   not accept this form because a bare `?` is its jsonb operator; use named
//!   placeholders there.
//! * Named and positional forms must not be mixed in one statement.
//! * `?NNN`, `:name`, and `$name` are rejected. Only PostgreSQL accepts a
//!   dollar-quoted string such as `$tag$ ... $tag$`.
//! * A statement separator `;` is accepted only when the rest of the text is
//!   whitespace, comments, and further semicolons. Multi-statement SQL and
//!   trigger bodies are rejected.
//! * `@>`, `<@`, `@@`, `@?`, `@-@`, `?|`, and `?&` are preserved as operators.
//!   `??` is rejected as ambiguous. A bare `@` is rejected.
//! * MySQL `/*! ... */` and MariaDB `/*M! ... */` executable comments are
//!   rejected in both the statement and the trailing-terminator scan.
//!
//! PostgreSQL uses `$1`, `$2`; MySQL and SQLite use `?`; Microsoft SQL Server
//! uses `@p1`, `@p2`. Providers are feature-gated (`sqlite` by default;
//! `postgres`, `mysql`, `mariadb`, and `mssql` opt-in).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use neotales_dbapi::query::{Ident, dialect_for};
use neotales_dbapi::{DbType, Dialect as ProviderDialect, Parameter, Value};

use crate::config::Driver;
use crate::error::Error;

/// SQL dialect used for lexical rules and the generated placeholder form.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dialect {
    /// SQLite.
    Sqlite,
    /// PostgreSQL.
    Postgres,
    /// MySQL or MariaDB.
    MySql,
    /// Microsoft SQL Server.
    Mssql,
}

impl Dialect {
    /// Returns the configuration driver for this dialect.
    ///
    /// PostgreSQL requires named `@name` parameters: a bare `?` is the jsonb
    /// existence operator there and is rejected as ambiguous.
    #[must_use]
    pub const fn driver(self) -> Driver {
        match self {
            Self::Sqlite => Driver::Sqlite,
            Self::Postgres => Driver::Postgres,
            Self::MySql => Driver::MySql,
            Self::Mssql => Driver::Mssql,
        }
    }
}

impl From<Driver> for Dialect {
    fn from(driver: Driver) -> Self {
        match driver {
            Driver::Sqlite => Self::Sqlite,
            Driver::Postgres => Self::Postgres,
            Driver::MySql | Driver::MariaDb => Self::MySql,
            Driver::Mssql => Self::Mssql,
        }
    }
}

/// One caller-supplied parameter value.
///
/// JSON parameters use `null`, booleans, signed 64-bit integers, finite
/// floating-point numbers, and strings. Bytes are available from the Rust API
/// only; JSON has no native byte sequence and this crate deliberately does not
/// invent a base64 encoding.
#[derive(Clone, Debug, PartialEq)]
pub enum Param {
    /// An untyped SQL null. SQLite binds SQL NULL; the declared type is `TEXT`.
    Null,
    /// A typed SQL null for providers that require one.
    TypedNull(DbType),
    /// A boolean.
    Bool(bool),
    /// A signed 64-bit integer.
    I64(i64),
    /// A finite 64-bit floating-point number.
    F64(f64),
    /// UTF-8 text.
    Text(String),
    /// Opaque bytes.
    Bytes(Vec<u8>),
    /// 128-bit UUID bytes.
    Uuid([u8; 16]),
    /// Calendar date as days since Unix epoch (`1970-01-01`).
    Date(i32),
    /// Timezone-naive timestamp as microseconds since `1970-01-01T00:00:00`.
    Timestamp(i64),
    /// Timezone-aware UTC timestamp as microseconds since `1970-01-01T00:00:00Z`.
    TimestampTz(i64),
    /// Validated base-10 decimal literal string.
    Decimal(String),
    /// Validated RFC 8259 JSON payload string.
    Json(String),
}

/// Maximum number of expanded parameters a single compilation may produce.
///
/// Named placeholders on SQLite/MySQL expand to one bound parameter per
/// occurrence, so repeating `@a` many times must fail closed long before the
/// expanded parameter list can amplify memory (a shared 16 MiB buffer
/// repeated 10,000 times would otherwise allocate ~160 GiB of clones).
pub const MAX_EXPANDED_PARAMS: usize = 32_768;

/// Maximum cumulative expanded parameter bytes a single compilation may
/// produce, counting every pushed parameter occurrence against the budget
/// (string/bytes payload length plus a fixed per-parameter overhead).
pub const MAX_EXPANDED_PARAM_BYTES: usize = 16 * 1024 * 1024;

/// Fixed per-parameter overhead charged against the expanded-byte budget.
const EXPANDED_PARAM_OVERHEAD: usize = 32;

/// Expanded-byte cost of one [`Param`] occurrence (payload plus overhead).
fn param_expanded_bytes(value: &Param) -> usize {
    let payload = match value {
        Param::Text(text) | Param::Decimal(text) | Param::Json(text) => text.len(),
        Param::Bytes(bytes) => bytes.len(),
        Param::Uuid(_) => 16,
        _ => 0,
    };
    payload.saturating_add(EXPANDED_PARAM_OVERHEAD)
}

/// Expanded-byte cost of one bound [`Value`] occurrence (payload plus
/// overhead); unknown future variants cost only the overhead.
fn value_expanded_bytes(value: &Value) -> usize {
    let payload = match value {
        Value::Text(text) | Value::Decimal(text) | Value::Json(text) => text.len(),
        Value::Bytes(bytes) => bytes.len(),
        Value::Uuid(_) => 16,
        _ => 0,
    };
    payload.saturating_add(EXPANDED_PARAM_OVERHEAD)
}

/// Re-checks the expanded-parameter caps over an already-compiled value
/// list. `op_vael_db_compile` (core/lite) calls this before handing
/// compiled `(sql, params)` to JS so the guard holds even if a future
/// compiler path forgets to charge during compilation.
///
/// # Errors
/// Returns [`crate::ErrorKind::Parameter`] when the count exceeds
/// [`MAX_EXPANDED_PARAMS`] or the cumulative expanded bytes exceed
/// [`MAX_EXPANDED_PARAM_BYTES`].
pub fn assert_expanded_params_within_caps(values: &[Value]) -> Result<(), Error> {
    if values.len() > MAX_EXPANDED_PARAMS {
        return Err(Error::parameter("expanded parameter count exceeds limit"));
    }
    let mut total = 0usize;
    for value in values {
        total = total
            .checked_add(value_expanded_bytes(value))
            .ok_or_else(|| Error::parameter("expanded parameter bytes exceed limit"))?;
        if total > MAX_EXPANDED_PARAM_BYTES {
            return Err(Error::parameter("expanded parameter bytes exceed limit"));
        }
    }
    Ok(())
}

impl Param {
    /// Converts a [`neotales_dbapi::Value`] into a [`Param`].
    #[must_use]
    pub fn from_value(value: Value) -> Self {
        match value {
            Value::Null(DbType::Untyped) => Self::Null,
            Value::Null(db_type) => Self::TypedNull(db_type),
            Value::Bool(v) => Self::Bool(v),
            Value::I64(v) => Self::I64(v),
            Value::F64(v) => Self::F64(v),
            Value::Text(v) => Self::Text(v),
            Value::Bytes(v) => Self::Bytes(v),
            Value::Uuid(v) => Self::Uuid(v),
            Value::Date(v) => Self::Date(v),
            Value::Timestamp(v) => Self::Timestamp(v),
            Value::TimestampTz(v) => Self::TimestampTz(v),
            Value::Decimal(v) => Self::Decimal(v),
            Value::Json(v) => Self::Json(v),
            // `Value` is `#[non_exhaustive]` in neotales-dbapi 0.1; future
            // variants degrade to an untyped null parameter.
            _ => Self::Null,
        }
    }

    pub(crate) fn to_parameter(&self) -> Result<Parameter, Error> {
        let (db_type, value) = match self {
            Self::Null => (DbType::Text, Value::Null(DbType::Text)),
            Self::TypedNull(db_type) => (*db_type, Value::Null(*db_type)),
            Self::Bool(value) => (DbType::Bool, Value::Bool(*value)),
            Self::I64(value) => (DbType::I64, Value::I64(*value)),
            Self::F64(value) => (DbType::F64, Value::F64(*value)),
            Self::Text(value) => (DbType::Text, Value::Text(value.clone())),
            Self::Bytes(value) => (DbType::Bytes, Value::Bytes(value.clone())),
            Self::Uuid(value) => (DbType::Uuid, Value::Uuid(*value)),
            Self::Date(value) => (DbType::Date, Value::Date(*value)),
            Self::Timestamp(value) => (DbType::Timestamp, Value::Timestamp(*value)),
            Self::TimestampTz(value) => (DbType::TimestampTz, Value::TimestampTz(*value)),
            Self::Decimal(value) => (DbType::Decimal, Value::Decimal(value.clone())),
            Self::Json(value) => (DbType::Json, Value::Json(value.clone())),
        };
        if db_type == DbType::Untyped {
            return Ok(Parameter::null_untyped());
        }
        Parameter::new(db_type, value)
            .map_err(|_| Error::parameter("parameter value is not supported"))
    }

    fn from_json(value: &serde_json::Value) -> Result<Self, Error> {
        match value {
            serde_json::Value::Null => Ok(Self::Null),
            serde_json::Value::Bool(value) => Ok(Self::Bool(*value)),
            serde_json::Value::Number(number) => {
                if let Some(value) = number.as_i64() {
                    Ok(Self::I64(value))
                } else if number.as_u64().is_some() {
                    Err(Error::parameter(
                        "integer parameter is outside the signed 64-bit range",
                    ))
                } else if let Some(value) = number.as_f64() {
                    if value.is_finite() {
                        Ok(Self::F64(value))
                    } else {
                        Err(Error::parameter("float parameter must be finite"))
                    }
                } else {
                    Err(Error::parameter("number parameter is not supported"))
                }
            }
            serde_json::Value::String(value) => Ok(Self::Text(value.clone())),
            serde_json::Value::Array(_) | serde_json::Value::Object(_) => Err(Error::parameter(
                "JSON parameter must be null, boolean, number, or string",
            )),
        }
    }
}

/// Ordered parameters for one statement.
#[derive(Clone, Debug, PartialEq)]
pub enum Params {
    /// Parameters bound to `?` placeholders in source order.
    Positional(Vec<Param>),
    /// Parameters bound to `@name` placeholders by exact name.
    Named(BTreeMap<String, Param>),
}

impl Default for Params {
    fn default() -> Self {
        Self::none()
    }
}

impl Params {
    /// Creates positional parameters in source order.
    #[must_use]
    pub fn positional(values: impl IntoIterator<Item = Param>) -> Self {
        Self::Positional(values.into_iter().collect())
    }

    /// Creates named parameters. A repeated name keeps the last value.
    #[must_use]
    pub fn named<I, K>(values: I) -> Self
    where
        I: IntoIterator<Item = (K, Param)>,
        K: Into<String>,
    {
        Self::Named(
            values
                .into_iter()
                .map(|(name, value)| (name.into(), value))
                .collect(),
        )
    }

    /// Creates an empty positional parameter list.
    #[must_use]
    pub const fn none() -> Self {
        Self::Positional(Vec::new())
    }

    /// Parses a JSON array as positional parameters or a JSON object as named
    /// parameters.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Parameter`] for malformed JSON, a top-level
    /// scalar, or a nested array/object value. Duplicate object keys follow
    /// `serde_json`'s last-value behavior.
    pub fn from_json(json: &str) -> Result<Self, Error> {
        let value: serde_json::Value = serde_json::from_str(json)
            .map_err(|_| Error::parameter("parameters are not valid JSON"))?;
        match value {
            serde_json::Value::Array(values) => {
                let mut parameters = Vec::with_capacity(values.len());
                for value in &values {
                    parameters.push(Param::from_json(value)?);
                }
                Ok(Self::Positional(parameters))
            }
            serde_json::Value::Object(values) => {
                let mut parameters = BTreeMap::new();
                for (name, value) in &values {
                    parameters.insert(name.clone(), Param::from_json(value)?);
                }
                Ok(Self::Named(parameters))
            }
            _ => Err(Error::parameter(
                "parameters must be a JSON array or object",
            )),
        }
    }

    /// Returns the number of supplied values.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Positional(values) => values.len(),
            Self::Named(values) => values.len(),
        }
    }

    /// Returns whether no values were supplied.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// SQL rewritten for one driver and its ordered parameters.
#[derive(Clone)]
pub struct CompiledSql {
    sql: String,
    parameters: Vec<Parameter>,
}

impl CompiledSql {
    /// Returns the rewritten SQL.
    #[must_use]
    pub fn sql(&self) -> &str {
        &self.sql
    }

    /// Returns the parameters in the order the generated placeholders expect.
    #[must_use]
    pub fn parameters(&self) -> &[Parameter] {
        &self.parameters
    }

    /// Consumes this value and returns the SQL and its parameters.
    #[must_use]
    pub fn into_parts(self) -> (String, Vec<Parameter>) {
        (self.sql, self.parameters)
    }
}

impl fmt::Debug for CompiledSql {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompiledSql")
            .field("sql_len", &self.sql.len())
            .field("parameter_count", &self.parameters.len())
            .finish_non_exhaustive()
    }
}

/// One segment of a structured SQL template or fragment.
#[derive(Clone, Debug, PartialEq)]
pub enum SqlSegment {
    /// Literal SQL text scanned according to statement lexical rules.
    Text(String),
    /// A single bound parameter (emitted as the dialect's native placeholder).
    Param(Param),
    /// A validated SQL identifier (optional table qualifier + column/object name),
    /// quoted using the target dialect's quoting rules.
    Ident {
        /// Optional table or schema qualifier.
        table: Option<String>,
        /// Column or identifier name.
        column: String,
    },
    /// An explicit raw SQL fragment whose `?` placeholders are bound to `params`,
    /// validated with raw-fragment rules (non-empty, no semicolons, balanced
    /// parentheses, exact `?` count).
    Raw {
        /// Raw SQL fragment with `?` placeholders.
        sql: String,
        /// Positional parameter values matching `?` in `sql`.
        params: Vec<Param>,
    },
}

const fn bind_dialect_for(provider_dialect: ProviderDialect) -> Result<Dialect, Error> {
    match provider_dialect {
        ProviderDialect::Sqlite | ProviderDialect::LibSql | ProviderDialect::D1 => {
            Ok(Dialect::Sqlite)
        }
        ProviderDialect::Postgres => Ok(Dialect::Postgres),
        ProviderDialect::MySql | ProviderDialect::MariaDb => Ok(Dialect::MySql),
        ProviderDialect::Mssql => Ok(Dialect::Mssql),
        ProviderDialect::ClickHouse => Err(Error::sql("unsupported SQL dialect")),
        // `Dialect` is `#[non_exhaustive]` in neotales-dbapi 0.1.
        _ => Err(Error::sql("unsupported SQL dialect")),
    }
}

/// Whether joining `prev` (already emitted) and `piece` (about to be emitted)
/// could merge two raw SQL tokens across the segment boundary.
fn raw_text_boundary_needs_separator(prev: &str, piece: &str) -> bool {
    let Some(last) = prev.chars().last() else {
        return false;
    };
    let Some(first) = piece.chars().next() else {
        return false;
    };
    if last.is_whitespace() || first.is_whitespace() {
        return false;
    }
    let last_token = last.is_alphanumeric() || last == '_' || last == '$';
    let first_token = first.is_alphanumeric() || first == '_' || first == '$';
    if last_token && first_token {
        return true;
    }
    // Comment openers formed across the boundary: `--`, `/*`, `//`.
    if (last == '-' && (first == '-' || first == '*'))
        || (last == '/' && (first == '*' || first == '/' || first == '-'))
    {
        return true;
    }
    // Placeholder prefixes (`$1`, `@p1`, `:name`, `?1`) formed across it.
    if matches!(last, '$' | '@' | ':' | '?') && first.is_ascii_alphanumeric() {
        return true;
    }
    // An escaped-quote pair (`''`, `""`, "``") formed across the boundary
    // would change string/identifier parsing.
    if last == first && matches!(last, '\'' | '"' | '`') {
        return true;
    }
    false
}

/// MySQL/MariaDB `--` join hazard: accumulated SQL ends with `--` outside
/// any string/comment and the next piece starts with ASCII whitespace or a
/// control character (or is empty, i.e. EOF). On the server that space
/// activates a `-- ` line comment, silently swallowing the rest of the
/// joined statement after the dashes.
///
/// `will_insert_separator` is the effective-boundary half of the check: a
/// separator space inserted because the raw boundary would otherwise merge
/// tokens (e.g. prev `--` + piece `-1` or `* 2`, where
/// [`raw_text_boundary_needs_separator`] reports true for the `-`/`*`
/// pair) turns `--` + ` ` + next into `-- `, which IS a MySQL/MariaDB line
/// comment. The hazard must therefore be evaluated AFTER deciding whether
/// a separator will be inserted, not only against the piece's raw first
/// character.
fn mysql_dash_join_hazard(
    prev: &str,
    piece: &str,
    prev_in_line_comment: bool,
    will_insert_separator: bool,
) -> bool {
    if prev_in_line_comment || !prev.ends_with("--") {
        return false;
    }
    if will_insert_separator {
        return true;
    }
    match piece.as_bytes().first() {
        None => true,
        Some(byte) => byte.is_ascii_whitespace() || *byte < 0x20 || *byte == 0x7f,
    }
}

/// Appends a raw-text `piece`, inserting one separating space when the
/// boundary with the previously emitted raw text could merge tokens.
///
/// # Errors
/// Returns [`crate::ErrorKind::Parameter`] for a MySQL/MariaDB `--` join
/// hazard (see [`mysql_dash_join_hazard`]): inserting a separator there
/// would *create* the comment, so the join is rejected outright.
fn push_raw_piece(
    out: &mut String,
    piece: &str,
    prev_was_raw_text: bool,
    dialect: Dialect,
    prev_in_line_comment: bool,
) -> Result<(), Error> {
    let needs_separator = prev_was_raw_text && raw_text_boundary_needs_separator(out, piece);
    if dialect == Dialect::MySql
        && prev_was_raw_text
        && mysql_dash_join_hazard(out, piece, prev_in_line_comment, needs_separator)
    {
        return Err(Error::parameter(
            "raw SQL segment boundary would activate a MySQL `-- ` line comment across segments",
        ));
    }
    if needs_separator {
        out.push(' ');
    }
    out.push_str(piece);
    Ok(())
}

/// Compiles structured SQL segments (from `sql\`...\`` templates) into native SQL
/// and ordered parameters for `provider_dialect`.
///
/// # Errors
/// Returns [`crate::ErrorKind::Sql`] for invalid SQL, multi-statement input,
/// invalid identifiers, or unbalanced parentheses in `Raw` segments, and
/// [`crate::ErrorKind::Parameter`] for parameter count or value errors.
pub fn compile_segments(
    segments: &[SqlSegment],
    provider_dialect: ProviderDialect,
) -> Result<CompiledSql, Error> {
    let dialect = bind_dialect_for(provider_dialect)?;
    let sql_dialect = dialect_for(provider_dialect);
    let max_params = provider_dialect
        .max_parameters()
        .and_then(|n| usize::try_from(n).ok());

    let mut out = String::new();
    let mut parameters: Vec<Parameter> = Vec::new();
    let mut has_code = false;
    let mut saw_terminator = false;
    let mut in_line_comment = false;
    let mut raw_unclosed_line_comment = false;
    // Cumulative expanded-parameter bytes across every segment (the
    // amplification guard shared with `Compiler::charge_expanded`).
    let mut segment_expanded_bytes = 0usize;
    // Whether the previous emitted segment was raw text (Text/Raw). Adjacent
    // raw text pieces must not merge across the boundary into a comment
    // (`-` + `-`, `/` + `*`), a string delimiter, or a placeholder
    // (`$` + `1`, `?` + `1`, `:`/`@` + name).
    let mut prev_was_raw_text = false;

    for segment in segments {
        if raw_unclosed_line_comment && !matches!(segment, SqlSegment::Text(t) if t.is_empty()) {
            return Err(Error::sql(
                "raw SQL fragment must not end with an unclosed line comment",
            ));
        }
        match segment {
            SqlSegment::Text(text) => {
                if text.as_bytes().contains(&0) {
                    return Err(Error::sql("SQL must not contain NUL"));
                }
                if text.is_empty() {
                    continue;
                }
                let empty_params = Params::none();
                let mut compiler = Compiler {
                    sql: text,
                    bytes: text.as_bytes(),
                    dialect,
                    mssql_uppercase: true,
                    params: &empty_params,
                    out: String::with_capacity(text.len()),
                    parameters: Vec::new(),
                    named_indices: BTreeMap::new(),
                    used_names: BTreeSet::new(),
                    next_positional: 0,
                    has_code: false,
                    raw_mode: false,
                    allow_unused: false,
                    paren_depth: None,
                    start_index: parameters.len(),
                    saw_terminator,
                    in_line_comment,
                    expanded_bytes: 0,
                };
                if saw_terminator {
                    let check_start = if in_line_comment {
                        let end = compiler.find_line_comment_end(0);
                        if end == text.len() {
                            push_raw_piece(&mut out, text, prev_was_raw_text, dialect, true)?;
                            prev_was_raw_text = true;
                            continue;
                        }
                        compiler.in_line_comment = false;
                        end
                    } else {
                        0
                    };
                    if !compiler.rest_is_terminator(check_start)? {
                        return Err(Error::sql("multiple SQL statements are not supported"));
                    }
                    let prev_in_line_comment = in_line_comment;
                    in_line_comment = compiler.in_line_comment;
                    push_raw_piece(
                        &mut out,
                        text,
                        prev_was_raw_text,
                        dialect,
                        prev_in_line_comment,
                    )?;
                    prev_was_raw_text = true;
                    continue;
                }
                compiler.run()?;
                saw_terminator = compiler.saw_terminator;
                let prev_in_line_comment = in_line_comment;
                in_line_comment = compiler.in_line_comment;
                if compiler.has_code {
                    has_code = true;
                }
                push_raw_piece(
                    &mut out,
                    &compiler.out,
                    prev_was_raw_text,
                    dialect,
                    prev_in_line_comment,
                )?;
                prev_was_raw_text = true;
            }
            SqlSegment::Param(param_val) => {
                if saw_terminator {
                    return Err(Error::sql("multiple SQL statements are not supported"));
                }
                if in_line_comment {
                    return Err(Error::sql(
                        "SQL interpolation cannot appear inside a line comment",
                    ));
                }
                if max_params.is_some_and(|max| parameters.len() >= max) {
                    return Err(Error::parameter("parameter count exceeds dialect limit"));
                }
                if parameters.len() >= MAX_EXPANDED_PARAMS {
                    return Err(Error::parameter("expanded parameter count exceeds limit"));
                }
                segment_expanded_bytes = segment_expanded_bytes
                    .checked_add(param_expanded_bytes(param_val))
                    .ok_or_else(|| Error::parameter("expanded parameter bytes exceed limit"))?;
                if segment_expanded_bytes > MAX_EXPANDED_PARAM_BYTES {
                    return Err(Error::parameter("expanded parameter bytes exceed limit"));
                }
                let param = param_val.to_parameter()?;
                let idx = parameters.len() + 1;
                sql_dialect
                    .write_placeholder(&mut out, idx, param.value())
                    .map_err(Error::from)?;
                parameters.push(param);
                has_code = true;
                prev_was_raw_text = false;
            }
            SqlSegment::Ident { table, column } => {
                if saw_terminator {
                    return Err(Error::sql("multiple SQL statements are not supported"));
                }
                if in_line_comment {
                    return Err(Error::sql(
                        "SQL interpolation cannot appear inside a line comment",
                    ));
                }
                if let Some(table_name) = table {
                    let t_ident = Ident::new(table_name).map_err(Error::from)?;
                    sql_dialect.write_quoted_ident(&mut out, t_ident.as_str());
                    out.push('.');
                }
                let c_ident = Ident::new(column).map_err(Error::from)?;
                sql_dialect.write_quoted_ident(&mut out, c_ident.as_str());
                has_code = true;
                prev_was_raw_text = false;
            }
            SqlSegment::Raw { sql, params } => {
                if saw_terminator {
                    return Err(Error::sql("multiple SQL statements are not supported"));
                }
                if in_line_comment {
                    return Err(Error::sql(
                        "SQL interpolation cannot appear inside a line comment",
                    ));
                }
                let (compiled, ended_in_line_comment) =
                    compile_raw_fragment_internal(sql, params, provider_dialect, parameters.len())?;
                if max_params.is_some_and(|max| parameters.len() + compiled.parameters.len() > max)
                {
                    return Err(Error::parameter("parameter count exceeds dialect limit"));
                }
                if parameters.len() + compiled.parameters.len() > MAX_EXPANDED_PARAMS {
                    return Err(Error::parameter("expanded parameter count exceeds limit"));
                }
                for compiled_param in &compiled.parameters {
                    segment_expanded_bytes = segment_expanded_bytes
                        .checked_add(value_expanded_bytes(compiled_param.value()))
                        .ok_or_else(|| Error::parameter("expanded parameter bytes exceed limit"))?;
                    if segment_expanded_bytes > MAX_EXPANDED_PARAM_BYTES {
                        return Err(Error::parameter("expanded parameter bytes exceed limit"));
                    }
                }
                push_raw_piece(
                    &mut out,
                    &compiled.sql,
                    prev_was_raw_text,
                    dialect,
                    in_line_comment,
                )?;
                prev_was_raw_text = true;
                parameters.extend(compiled.parameters);
                in_line_comment = ended_in_line_comment;
                raw_unclosed_line_comment = ended_in_line_comment;
                has_code = true;
            }
        }
    }

    if !has_code {
        return Err(Error::sql("SQL contains no statement"));
    }
    // Trailing `--` at EOF under MySQL/MariaDB: reject rather than emit SQL
    // whose final dashes may be read as opening a line comment.
    if dialect == Dialect::MySql && mysql_dash_join_hazard(&out, "", in_line_comment, false) {
        return Err(Error::parameter(
            "raw SQL must not end with a trailing `--` under MySQL/MariaDB",
        ));
    }
    Ok(CompiledSql {
        sql: out,
        parameters,
    })
}

/// Validates and compiles a raw SQL fragment with `?` placeholders, forbidding
/// semicolons and unbalanced parentheses.
///
/// # Errors
/// Returns [`crate::ErrorKind::Sql`] for empty/NUL SQL, semicolons, or
/// unbalanced parentheses, and [`crate::ErrorKind::Parameter`] for parameter errors.
pub fn compile_raw_fragment_for_dialect(
    sql: &str,
    params: &[Param],
    provider_dialect: ProviderDialect,
    start_index: usize,
) -> Result<CompiledSql, Error> {
    compile_raw_fragment_internal(sql, params, provider_dialect, start_index)
        .map(|(compiled, _)| compiled)
}

fn compile_raw_fragment_internal(
    sql: &str,
    params: &[Param],
    provider_dialect: ProviderDialect,
    start_index: usize,
) -> Result<(CompiledSql, bool), Error> {
    if sql.is_empty() || sql.as_bytes().contains(&0) {
        return Err(Error::sql("raw SQL fragment must be non-empty without NUL"));
    }
    let dialect = bind_dialect_for(provider_dialect)?;
    let positional = Params::Positional(params.to_vec());
    let mut compiler = Compiler {
        sql,
        bytes: sql.as_bytes(),
        dialect,
        mssql_uppercase: true,
        params: &positional,
        out: String::with_capacity(sql.len() + 4),
        parameters: Vec::with_capacity(params.len()),
        named_indices: BTreeMap::new(),
        used_names: BTreeSet::new(),
        next_positional: 0,
        has_code: false,
        raw_mode: true,
        allow_unused: false,
        paren_depth: Some(0),
        start_index,
        saw_terminator: false,
        in_line_comment: false,
        expanded_bytes: 0,
    };
    compiler.run()?;
    compiler.finish()?;
    Ok((
        CompiledSql {
            sql: compiler.out,
            parameters: compiler.parameters,
        },
        compiler.in_line_comment,
    ))
}

/// Compiles portable placeholders into a driver-specific statement.
///
/// # Errors
/// Returns [`crate::ErrorKind::Sql`] for text outside the portable subset and
/// [`crate::ErrorKind::Parameter`] for a missing, unused, or invalid parameter.
/// No value is ever inserted into the SQL.
pub fn compile(sql: &str, params: &Params, dialect: Dialect) -> Result<CompiledSql, Error> {
    compile_inner(sql, params, dialect, false, false)
}

/// Compiles portable placeholders, optionally ignoring supplied parameters that
/// the statement does not reference.
///
/// Missing parameters are still an error. Only the unused-parameter check in
/// `finish` is relaxed when `allow_unused` is true; raw SQL fragments always
/// keep the strict exact-count check.
///
/// # Errors
/// Returns [`crate::ErrorKind::Sql`] for text outside the portable subset and
/// [`crate::ErrorKind::Parameter`] for a missing or invalid parameter.
pub fn compile_with_unused_params(
    sql: &str,
    params: &Params,
    dialect: Dialect,
    allow_unused: bool,
) -> Result<CompiledSql, Error> {
    compile_inner(sql, params, dialect, false, allow_unused)
}

#[cfg(feature = "mssql")]
pub(crate) fn compile_mssql_tds_with_unused(
    sql: &str,
    params: &Params,
    allow_unused: bool,
) -> Result<CompiledSql, Error> {
    compile_inner(sql, params, Dialect::Mssql, true, allow_unused)
}

fn compile_inner(
    sql: &str,
    params: &Params,
    dialect: Dialect,
    mssql_uppercase: bool,
    allow_unused: bool,
) -> Result<CompiledSql, Error> {
    if sql.as_bytes().contains(&0) {
        return Err(Error::sql("SQL must not contain NUL"));
    }
    let mut compiler = Compiler {
        sql,
        bytes: sql.as_bytes(),
        dialect,
        mssql_uppercase,
        params,
        out: String::with_capacity(sql.len()),
        parameters: Vec::new(),
        named_indices: BTreeMap::new(),
        used_names: BTreeSet::new(),
        next_positional: 0,
        has_code: false,
        raw_mode: false,
        allow_unused,
        paren_depth: None,
        start_index: 0,
        saw_terminator: false,
        in_line_comment: false,
        expanded_bytes: 0,
    };
    compiler.run()?;
    compiler.finish()?;
    Ok(CompiledSql {
        sql: compiler.out,
        parameters: compiler.parameters,
    })
}

struct Compiler<'a> {
    sql: &'a str,
    bytes: &'a [u8],
    dialect: Dialect,
    mssql_uppercase: bool,
    params: &'a Params,
    out: String,
    parameters: Vec<Parameter>,
    named_indices: BTreeMap<String, usize>,
    used_names: BTreeSet<String>,
    next_positional: usize,
    has_code: bool,
    raw_mode: bool,
    allow_unused: bool,
    paren_depth: Option<usize>,
    start_index: usize,
    saw_terminator: bool,
    in_line_comment: bool,
    expanded_bytes: usize,
}

/// How a quoted string interprets backslashes.
#[derive(Clone, Copy)]
enum StringEscape {
    /// Backslash is an ordinary character.
    Literal,
    /// Backslash always escapes the next character.
    Escape,
    /// The server setting decides; scan both ways and require the same end.
    ServerDependent,
}

impl Compiler<'_> {
    fn run(&mut self) -> Result<(), Error> {
        let mut index = 0;
        if self.in_line_comment {
            let end = self.find_line_comment_end(0);
            self.out.push_str(&self.sql[..end]);
            if end == self.bytes.len() {
                return Ok(());
            }
            self.in_line_comment = false;
            index = end;
        }
        while index < self.bytes.len() {
            let byte = self.bytes[index];
            match byte {
                b'\'' => {
                    let escape = self.string_escape(index, b'\'');
                    index = self.copy_string(index, b'\'', escape)?;
                }
                b'"' => {
                    if self.dialect == Dialect::Postgres && self.unicode_escape_prefix(index) {
                        return Err(Error::sql(
                            "PostgreSQL U& quoted identifiers are not supported",
                        ));
                    }
                    let escape = self.string_escape(index, b'"');
                    index = self.copy_string(index, b'"', escape)?;
                }
                b'`' => {
                    if matches!(self.dialect, Dialect::Sqlite | Dialect::MySql) {
                        index = self.copy_string(index, b'`', StringEscape::Literal)?;
                    } else {
                        return Err(Error::sql("backtick quoting is not valid for this dialect"));
                    }
                }
                b'[' => {
                    if matches!(self.dialect, Dialect::Sqlite | Dialect::Mssql) {
                        index = self.copy_bracket(index)?;
                    } else {
                        self.out.push('[');
                        self.has_code = true;
                        index += 1;
                    }
                }
                b'-' if self.bytes.get(index + 1) == Some(&b'-')
                    && self.mysql_dash_starts_comment(index) =>
                {
                    index = self.copy_line_comment(index);
                }
                b'/' if self.bytes.get(index + 1) == Some(&b'*') => {
                    index = self.copy_block_comment(index)?;
                }
                b'#' if self.dialect == Dialect::MySql => {
                    index = self.copy_line_comment(index);
                }
                b'$' => index = self.copy_dollar(index)?,
                b'<' if self.bytes.get(index + 1) == Some(&b'@') => {
                    self.out.push_str("<@");
                    self.has_code = true;
                    index += 2;
                }
                b':' => {
                    if self.bytes.get(index + 1) == Some(&b':') {
                        self.out.push_str("::");
                        self.has_code = true;
                        index += 2;
                    } else {
                        return Err(Error::sql(":name parameters are not portable"));
                    }
                }
                b'(' => {
                    if let Some(depth) = &mut self.paren_depth {
                        *depth += 1;
                    }
                    self.out.push('(');
                    self.has_code = true;
                    index += 1;
                }
                b')' => {
                    if let Some(depth) = &mut self.paren_depth {
                        if *depth == 0 {
                            return Err(Error::sql(
                                "unbalanced closing parenthesis in SQL fragment",
                            ));
                        }
                        *depth -= 1;
                    }
                    self.out.push(')');
                    self.has_code = true;
                    index += 1;
                }
                b'@' => index = self.handle_at(index)?,
                b'?' => index = self.handle_question(index)?,
                b';' => {
                    if self.raw_mode {
                        return Err(Error::sql(
                            "semicolons are not allowed in raw SQL fragments",
                        ));
                    }
                    if self.rest_is_terminator(index + 1)? {
                        self.out.push_str(&self.sql[index..]);
                        self.saw_terminator = true;
                        return Ok(());
                    }
                    return Err(Error::sql("multiple SQL statements are not supported"));
                }
                byte if self.dialect == Dialect::Postgres && is_pg_ident_start(byte) => {
                    let start = index;
                    index += 1;
                    while index < self.bytes.len() && is_pg_ident_cont(self.bytes[index]) {
                        index += 1;
                    }
                    self.push_code(&self.sql[start..index]);
                }
                _ => {
                    let start = index;
                    while index < self.bytes.len()
                        && !is_special(self.bytes[index])
                        && !(self.dialect == Dialect::Postgres
                            && is_pg_ident_start(self.bytes[index]))
                    {
                        index += 1;
                    }
                    if index == start {
                        index += 1;
                    }
                    self.push_code(&self.sql[start..index]);
                }
            }
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), Error> {
        if !self.has_code {
            return Err(Error::sql("SQL contains no statement"));
        }
        if self.paren_depth.is_some_and(|depth| depth != 0) {
            return Err(Error::sql("unbalanced opening parenthesis in SQL fragment"));
        }
        if self.allow_unused && !self.raw_mode {
            return Ok(());
        }
        match self.params {
            Params::Positional(values) if self.next_positional < values.len() => {
                Err(Error::parameter("not all positional parameters were used"))
            }
            Params::Named(values) if values.keys().any(|name| !self.used_names.contains(name)) => {
                Err(Error::parameter("not all named parameters were used"))
            }
            Params::Positional(_) | Params::Named(_) => Ok(()),
        }
    }

    fn push_code(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if text.chars().any(|character| !character.is_whitespace()) {
            self.has_code = true;
        }
        self.out.push_str(text);
    }

    fn string_escape(&self, index: usize, delimiter: u8) -> StringEscape {
        match (self.dialect, delimiter) {
            (Dialect::MySql, b'\'' | b'"') => StringEscape::ServerDependent,
            (Dialect::Postgres, b'\'') if self.e_string_prefix(index) => StringEscape::Escape,
            (Dialect::Postgres, b'\'') => StringEscape::ServerDependent,
            (Dialect::Postgres, b'"') | (Dialect::Sqlite | Dialect::Mssql, _) => {
                StringEscape::Literal
            }
            (Dialect::MySql, _) | (Dialect::Postgres, _) => StringEscape::Literal,
        }
    }

    fn e_string_prefix(&self, index: usize) -> bool {
        if self.dialect != Dialect::Postgres {
            return false;
        }
        let previous = index.checked_sub(1).and_then(|value| self.bytes.get(value));
        let before_previous = index.checked_sub(2).and_then(|value| self.bytes.get(value));
        matches!(previous, Some(b'E' | b'e'))
            && before_previous.is_none_or(|byte| !is_pg_ident_cont(*byte))
    }

    fn unicode_escape_prefix(&self, index: usize) -> bool {
        if self.dialect != Dialect::Postgres {
            return false;
        }
        let previous = index.checked_sub(1).and_then(|value| self.bytes.get(value));
        let before_previous = index.checked_sub(2).and_then(|value| self.bytes.get(value));
        matches!(previous, Some(b'&'))
            && matches!(before_previous, Some(b'U' | b'u'))
            && index
                .checked_sub(3)
                .and_then(|value| self.bytes.get(value))
                .is_none_or(|byte| !is_pg_ident_cont(*byte))
    }

    fn copy_string(
        &mut self,
        start: usize,
        delimiter: u8,
        escape: StringEscape,
    ) -> Result<usize, Error> {
        let end = match escape {
            StringEscape::Literal => self.scan_string(start, delimiter, false)?,
            StringEscape::Escape => self.scan_string(start, delimiter, true)?,
            StringEscape::ServerDependent => {
                let literal = self.scan_string(start, delimiter, false);
                let escaped = self.scan_string(start, delimiter, true);
                match (literal, escaped) {
                    (Ok(literal), Ok(escaped)) if literal == escaped => literal,
                    (Ok(_), Ok(_)) | (Ok(_), Err(_)) | (Err(_), Ok(_)) => {
                        return Err(Error::sql(
                            "string boundary depends on the server escape mode; use an explicit escape form or bind the value as a parameter",
                        ));
                    }
                    (Err(_), Err(_)) => {
                        return Err(Error::sql("unterminated SQL string"));
                    }
                }
            }
        };
        self.out.push_str(&self.sql[start..end]);
        self.has_code = true;
        Ok(end)
    }

    fn scan_string(
        &self,
        start: usize,
        delimiter: u8,
        backslash_escape: bool,
    ) -> Result<usize, Error> {
        let mut index = start + 1;
        while index < self.bytes.len() {
            let byte = self.bytes[index];
            if backslash_escape && byte == b'\\' {
                index += 2;
                if index > self.bytes.len() {
                    return Err(Error::sql("unterminated SQL string"));
                }
            } else if byte == delimiter {
                if self.bytes.get(index + 1) == Some(&delimiter) {
                    index += 2;
                } else {
                    return Ok(index + 1);
                }
            } else {
                index += 1;
            }
        }
        Err(Error::sql("unterminated SQL string"))
    }

    fn copy_bracket(&mut self, start: usize) -> Result<usize, Error> {
        let mut index = start + 1;
        while index < self.bytes.len() {
            if self.bytes[index] == b']' {
                if self.dialect == Dialect::Mssql && self.bytes.get(index + 1) == Some(&b']') {
                    index += 2;
                } else {
                    let end = index + 1;
                    self.out.push_str(&self.sql[start..end]);
                    self.has_code = true;
                    return Ok(end);
                }
            } else {
                index += 1;
            }
        }
        Err(Error::sql("unterminated quoted identifier"))
    }

    fn find_line_comment_end(&self, start: usize) -> usize {
        self.bytes[start..]
            .iter()
            .position(|byte| {
                *byte == b'\n'
                    || (matches!(self.dialect, Dialect::Postgres | Dialect::Mssql)
                        && *byte == b'\r')
            })
            .map_or(self.bytes.len(), |offset| start + offset)
    }

    fn copy_line_comment(&mut self, start: usize) -> usize {
        let end = self.find_line_comment_end(start);
        self.out.push_str(&self.sql[start..end]);
        if end == self.bytes.len() {
            self.in_line_comment = true;
        }
        end
    }

    fn copy_block_comment(&mut self, start: usize) -> Result<usize, Error> {
        if self.executable_comment(start) {
            return Err(Error::sql(
                "MySQL/MariaDB executable comments are not supported",
            ));
        }
        let mut depth = 1usize;
        let mut index = start + 2;
        while index < self.bytes.len() {
            if self.bytes[index] == b'*' && self.bytes.get(index + 1) == Some(&b'/') {
                depth -= 1;
                index += 2;
                if depth == 0 {
                    self.out.push_str(&self.sql[start..index]);
                    return Ok(index);
                }
            } else if matches!(self.dialect, Dialect::Postgres | Dialect::Mssql)
                && self.bytes[index] == b'/'
                && self.bytes.get(index + 1) == Some(&b'*')
            {
                depth += 1;
                index += 2;
            } else {
                index += 1;
            }
        }
        Err(Error::sql("unterminated SQL comment"))
    }

    fn copy_dollar(&mut self, start: usize) -> Result<usize, Error> {
        if self.dialect != Dialect::Postgres {
            return Err(Error::sql("$name parameters are not portable"));
        }
        let mut index = start + 1;
        let tag = if self.bytes.get(index) == Some(&b'$') {
            index += 1;
            "$$"
        } else {
            let Some(first) = self.bytes.get(index).copied() else {
                return Err(Error::sql("dollar-quoted string is unterminated"));
            };
            if !is_ident_start(first) {
                return Err(Error::sql("$name parameters are not portable"));
            }
            while index < self.bytes.len() && is_ident_byte(self.bytes[index]) {
                index += 1;
            }
            if self.bytes.get(index) != Some(&b'$') {
                return Err(Error::sql("$name parameters are not portable"));
            }
            index += 1;
            &self.sql[start..index]
        };
        match self.sql[index..].find(tag) {
            Some(offset) => {
                let end = index + offset + tag.len();
                self.out.push_str(&self.sql[start..end]);
                self.has_code = true;
                Ok(end)
            }
            None => Err(Error::sql("dollar-quoted string is unterminated")),
        }
    }

    fn handle_at(&mut self, index: usize) -> Result<usize, Error> {
        match self.bytes.get(index + 1).copied() {
            Some(b'>' | b'@' | b'?') => {
                self.out.push_str(&self.sql[index..index + 2]);
                self.has_code = true;
                Ok(index + 2)
            }
            Some(b'-') if self.bytes.get(index + 2) == Some(&b'@') => {
                self.out.push_str(&self.sql[index..index + 3]);
                self.has_code = true;
                Ok(index + 3)
            }
            Some(byte) if is_ident_start(byte) => {
                let name_start = index + 1;
                let mut name_end = name_start;
                while name_end < self.bytes.len() && is_ident_byte(self.bytes[name_end]) {
                    name_end += 1;
                }
                if let Some(character) = self.sql[name_end..].chars().next()
                    && (character.is_alphanumeric() || character == '_' || character == '$')
                {
                    return Err(Error::sql(
                        "named parameter names must contain only ASCII letters, digits, and underscores",
                    ));
                }
                self.bind_named(&self.sql[name_start..name_end])?;
                Ok(name_end)
            }
            Some(_) | None => Err(Error::sql("bare @ is ambiguous")),
        }
    }

    fn handle_question(&mut self, index: usize) -> Result<usize, Error> {
        match self.bytes.get(index + 1).copied() {
            Some(b'|' | b'&') if self.dialect == Dialect::Postgres => {
                self.out.push_str(&self.sql[index..index + 2]);
                self.has_code = true;
                Ok(index + 2)
            }
            Some(b'?' | b'|' | b'&') => {
                Err(Error::sql("? operator or escaped placeholder is ambiguous"))
            }
            Some(byte) if byte.is_ascii_digit() => {
                Err(Error::sql("?NNN placeholders are not portable"))
            }
            _ => {
                // PostgreSQL has a bare `?` jsonb operator, so a bare `?`
                // cannot be unambiguously read as a positional placeholder in
                // standalone SQL statements. Inside raw fragments, `?` is
                // explicitly the fragment parameter marker.
                if self.dialect == Dialect::Postgres && !self.raw_mode {
                    return Err(Error::sql(
                        "bare ? is ambiguous for PostgreSQL; use named @parameters",
                    ));
                }
                self.bind_positional()?;
                self.has_code = true;
                Ok(index + 1)
            }
        }
    }

    /// Charges one about-to-be-pushed parameter occurrence against the
    /// expanded count/byte caps BEFORE the value is cloned, so repeated
    /// `@name` occurrences of a large shared buffer fail closed instead
    /// of amplifying allocation.
    fn charge_expanded(&mut self, bytes: usize) -> Result<(), Error> {
        if self.parameters.len() >= MAX_EXPANDED_PARAMS {
            return Err(Error::parameter("expanded parameter count exceeds limit"));
        }
        self.expanded_bytes = self
            .expanded_bytes
            .checked_add(bytes)
            .ok_or_else(|| Error::parameter("expanded parameter bytes exceed limit"))?;
        if self.expanded_bytes > MAX_EXPANDED_PARAM_BYTES {
            return Err(Error::parameter("expanded parameter bytes exceed limit"));
        }
        Ok(())
    }

    fn bind_named(&mut self, name: &str) -> Result<(), Error> {
        let Params::Named(values) = self.params else {
            return Err(Error::parameter(
                "SQL uses named placeholders but positional parameters were supplied",
            ));
        };
        let value = values
            .get(name)
            .ok_or_else(|| Error::parameter("a named placeholder has no supplied value"))?;
        match self.dialect {
            Dialect::Sqlite | Dialect::MySql => {
                // One expanded parameter per occurrence: charge BEFORE
                // cloning the (potentially large) value.
                self.charge_expanded(param_expanded_bytes(value))?;
                let parameter = value.to_parameter()?;
                self.out.push('?');
                self.parameters.push(parameter);
            }
            Dialect::Postgres | Dialect::Mssql => {
                let next_index = self
                    .start_index
                    .checked_add(self.parameters.len())
                    .and_then(|value| value.checked_add(1))
                    .ok_or_else(|| Error::parameter("parameter index overflow"))?;
                let index = *self
                    .named_indices
                    .entry(name.to_owned())
                    .or_insert(next_index);
                push_indexed(&mut self.out, self.dialect, index, self.mssql_uppercase);
                if index == next_index {
                    self.charge_expanded(param_expanded_bytes(value))?;
                    let parameter = value.to_parameter()?;
                    self.parameters.push(parameter);
                }
            }
        }
        self.used_names.insert(name.to_owned());
        Ok(())
    }

    fn bind_positional(&mut self) -> Result<(), Error> {
        let Params::Positional(values) = self.params else {
            return Err(Error::parameter(
                "SQL uses positional placeholders but named parameters were supplied",
            ));
        };
        let value = values.get(self.next_positional).ok_or_else(|| {
            Error::parameter("SQL contains more placeholders than supplied parameters")
        })?;
        self.next_positional += 1;
        self.charge_expanded(param_expanded_bytes(value))?;
        let parameter = value.to_parameter()?;
        match self.dialect {
            Dialect::Sqlite | Dialect::MySql => self.out.push('?'),
            Dialect::Postgres | Dialect::Mssql => {
                let index = self
                    .start_index
                    .checked_add(self.parameters.len())
                    .and_then(|value| value.checked_add(1))
                    .ok_or_else(|| Error::parameter("parameter index overflow"))?;
                push_indexed(&mut self.out, self.dialect, index, self.mssql_uppercase);
            }
        }
        self.parameters.push(parameter);
        Ok(())
    }

    fn rest_is_terminator(&mut self, start: usize) -> Result<bool, Error> {
        let mut index = start;
        while index < self.bytes.len() {
            match self.bytes[index] {
                b';' => index += 1,
                byte if byte.is_ascii_whitespace() => index += 1,
                b'-' if self.bytes.get(index + 1) == Some(&b'-')
                    && self.mysql_dash_starts_comment(index) =>
                {
                    index = self.find_line_comment_end(index);
                    if index == self.bytes.len() {
                        self.in_line_comment = true;
                    }
                }
                b'/' if self.bytes.get(index + 1) == Some(&b'*') => {
                    if self.executable_comment(index) {
                        return Err(Error::sql(
                            "MySQL/MariaDB executable comments are not supported",
                        ));
                    }
                    let Some(offset) = self.bytes[index + 2..]
                        .windows(2)
                        .position(|window| window == b"*/")
                    else {
                        return Err(Error::sql("unterminated SQL comment"));
                    };
                    index += offset + 4;
                }
                b'#' if self.dialect == Dialect::MySql => {
                    index = self.bytes[index..]
                        .iter()
                        .position(|byte| *byte == b'\n')
                        .map_or(self.bytes.len(), |offset| index + offset);
                    if index == self.bytes.len() {
                        self.in_line_comment = true;
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    fn executable_comment(&self, index: usize) -> bool {
        if self.dialect != Dialect::MySql {
            return false;
        }
        self.bytes.get(index + 2) == Some(&b'!')
            || (self.bytes.get(index + 2) == Some(&b'M')
                && self.bytes.get(index + 3) == Some(&b'!'))
    }

    fn mysql_dash_starts_comment(&self, index: usize) -> bool {
        if self.dialect != Dialect::MySql {
            return true;
        }
        matches!(
            self.bytes.get(index + 2),
            Some(byte) if byte.is_ascii_whitespace() || *byte < 0x20 || *byte == 0x7f
        )
    }
}

fn push_indexed(out: &mut String, dialect: Dialect, index: usize, mssql_uppercase: bool) {
    match dialect {
        Dialect::Postgres => {
            out.push('$');
            out.push_str(&index.to_string());
        }
        Dialect::Mssql => {
            out.push_str(if mssql_uppercase { "@P" } else { "@p" });
            out.push_str(&index.to_string());
        }
        Dialect::Sqlite | Dialect::MySql => out.push('?'),
    }
}

fn is_special(byte: u8) -> bool {
    matches!(
        byte,
        b'\''
            | b'"'
            | b'`'
            | b'['
            | b'<'
            | b'-'
            | b'/'
            | b'#'
            | b'$'
            | b':'
            | b'@'
            | b'?'
            | b';'
            | b'('
            | b')'
    )
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_pg_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

fn is_pg_ident_cont(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_parameter_amplification_is_capped() {
        // Repeating one named placeholder bound to a large buffer must
        // fail closed at the expanded-byte cap instead of cloning the
        // buffer once per occurrence (the OOM amplification guard).
        let big = vec![0u8; 1024 * 1024];
        let mut params = std::collections::BTreeMap::new();
        params.insert("a".to_owned(), Param::Bytes(big));
        let named = Params::Named(params);
        // 32 occurrences of a 1 MiB buffer exceed the 16 MiB cap.
        let sql = format!("SELECT {}", "@a, ".repeat(32));
        let err = compile_with_unused_params(&sql, &named, Dialect::Sqlite, false)
            .expect_err("amplified named parameter must fail closed");
        assert_eq!(err.kind(), crate::error::ErrorKind::Parameter);

        // The same guard applies through the plain compile entry point
        // and to a single over-cap expansion via segments.
        let err = compile(&sql, &named, Dialect::MySql)
            .expect_err("amplification must fail on MySQL too");
        assert_eq!(err.kind(), crate::error::ErrorKind::Parameter);

        // A small repetition stays within the caps and expands fully.
        let small_sql = format!("SELECT {}", "@a, ".repeat(4));
        let compiled = compile(&small_sql, &named, Dialect::Sqlite)
            .expect("small repetition within caps compiles");
        assert_eq!(compiled.parameters().len(), 4);

        // Postgres/MSSQL dedupe repeated named parameters to one bound
        // value, so the same SQL compiles but still respects the caps
        // when many distinct large parameters are bound.
        let compiled = compile(&sql, &named, Dialect::Postgres)
            .expect("postgres dedupes named occurrences to one parameter");
        assert_eq!(compiled.parameters().len(), 1);

        // Count cap: more than MAX_EXPANDED_PARAMS tiny occurrences fail.
        let mut tiny = std::collections::BTreeMap::new();
        tiny.insert("a".to_owned(), Param::I64(1));
        let tiny_params = Params::Named(tiny);
        let many_sql = format!("SELECT {}", "@a, ".repeat(MAX_EXPANDED_PARAMS + 1));
        let err = compile(&many_sql, &tiny_params, Dialect::Sqlite)
            .expect_err("over-count expansion must fail");
        assert_eq!(err.kind(), crate::error::ErrorKind::Parameter);
    }

    #[test]
    fn huge_start_index_errors_instead_of_overflowing() {
        let err = compile_raw_fragment_for_dialect(
            "?",
            &[Param::I64(1)],
            ProviderDialect::Postgres,
            usize::MAX,
        )
        .expect_err("huge start_index must error, not wrap/panic");
        assert_eq!(err.kind(), crate::error::ErrorKind::Parameter);
    }

    #[test]
    fn raw_fragment_start_index_offsets_postgres_placeholders() {
        let compiled =
            compile_raw_fragment_for_dialect("?", &[Param::I64(1)], ProviderDialect::Postgres, 41)
                .expect("raw fragment compiles");
        assert_eq!(compiled.sql(), "$42");
    }

    #[test]
    fn adjacent_text_segments_cannot_merge_into_comment() {
        let segments = [
            SqlSegment::Text("SELECT 1 -".to_owned()),
            SqlSegment::Text("- 2".to_owned()),
        ];
        let compiled =
            compile_segments(&segments, ProviderDialect::Sqlite).expect("segments compile");
        assert!(
            !compiled.sql().contains("--"),
            "boundary must not form a line comment: {}",
            compiled.sql()
        );
        assert!(
            compiled.sql().contains("- -"),
            "boundary separator inserted: {}",
            compiled.sql()
        );
    }

    #[test]
    fn adjacent_text_segments_cannot_merge_into_placeholder() {
        // Adjacent identifier characters across a boundary must not merge
        // into one token (the same separator logic also keeps `$`/`?`/`@`
        // placeholder prefixes apart from a following digit/name). A lone
        // trailing `$` cannot be used here: it is a dollar-quote start and
        // is rejected by the scanner itself.
        let segments = [
            SqlSegment::Text("SELECT a".to_owned()),
            SqlSegment::Text("b FROM t".to_owned()),
        ];
        let compiled =
            compile_segments(&segments, ProviderDialect::Sqlite).expect("segments compile");
        assert!(
            compiled.sql().contains("a b"),
            "boundary separator inserted: {}",
            compiled.sql()
        );
    }

    #[test]
    fn mysql_trailing_dashdash_before_whitespace_segment_is_rejected() {
        for dialect in [ProviderDialect::MySql, ProviderDialect::MariaDb] {
            let segments = [
                SqlSegment::Text("SELECT 1 --".to_owned()),
                SqlSegment::Text(" FROM t".to_owned()),
            ];
            let err = compile_segments(&segments, dialect)
                .expect_err("joining `--` + leading whitespace must fail closed");
            assert_eq!(
                err.kind(),
                crate::error::ErrorKind::Parameter,
                "{dialect:?}"
            );

            let raw_segments = [
                SqlSegment::Raw {
                    sql: "SELECT 1 --".to_owned(),
                    params: Vec::new(),
                },
                SqlSegment::Text("\tFROM t".to_owned()),
            ];
            let err = compile_segments(&raw_segments, dialect)
                .expect_err("raw trailing `--` + whitespace text must fail closed");
            assert_eq!(
                err.kind(),
                crate::error::ErrorKind::Parameter,
                "{dialect:?}"
            );
        }
        // Non-MySQL dialects keep their existing `--` comment semantics.
        let segments = [
            SqlSegment::Text("SELECT 1 --".to_owned()),
            SqlSegment::Text(" FROM t".to_owned()),
        ];
        assert!(
            compile_segments(&segments, ProviderDialect::Sqlite).is_ok(),
            "sqlite `--` handling unchanged"
        );
    }

    #[test]
    fn mysql_dashdash_separator_join_hazard_is_rejected() {
        // R4: `--` + `-1` and `--` + `* 2` would, without the guard, get a
        // separator space inserted (raw boundary merges `-`+`-` / `-`+`*`),
        // producing `-- -1` / `-- * 2` -- a MySQL/MariaDB line comment. The
        // hazard must be judged on the effective (separator-inserted)
        // boundary, so both joins reject on MySQL and MariaDB.
        for dialect in [ProviderDialect::MySql, ProviderDialect::MariaDb] {
            for piece in ["-1", "* 2"] {
                let segments = [
                    SqlSegment::Text("SELECT 1 --".to_owned()),
                    SqlSegment::Text(piece.to_owned()),
                ];
                let err = compile_segments(&segments, dialect)
                    .expect_err("`--` + separator-triggering piece must fail closed");
                assert_eq!(
                    err.kind(),
                    crate::error::ErrorKind::Parameter,
                    "{dialect:?}"
                );
            }
            // A raw fragment ending in `--` joined to a `-` piece likewise.
            let segments = [
                SqlSegment::Raw {
                    sql: "SELECT 1 --".to_owned(),
                    params: Vec::new(),
                },
                SqlSegment::Text("- 2".to_owned()),
            ];
            let err = compile_segments(&segments, dialect)
                .expect_err("raw `--` + `-` piece must fail closed");
            assert_eq!(
                err.kind(),
                crate::error::ErrorKind::Parameter,
                "{dialect:?}"
            );
        }
        // Legitimate non-comment expressions still compile: a single `-`
        // followed by `-` gets a separating space (`- -`), forming no
        // comment, and `--1` (no separator, no whitespace) is not a
        // MySQL comment either.
        for dialect in [ProviderDialect::MySql, ProviderDialect::MariaDb] {
            let segments = [
                SqlSegment::Text("SELECT 1 -".to_owned()),
                SqlSegment::Text("- 2".to_owned()),
            ];
            let compiled = compile_segments(&segments, dialect)
                .expect("single-dash boundary must still compile");
            assert!(compiled.sql().contains("- -"), "{}", compiled.sql());
            let segments = [
                SqlSegment::Text("SELECT 1 --".to_owned()),
                SqlSegment::Text("1".to_owned()),
            ];
            assert!(
                compile_segments(&segments, dialect).is_ok(),
                "`--` + digit without separator must compile"
            );
        }
        // Non-MySQL dialects are unaffected by the inserted-separator hazard.
        let segments = [
            SqlSegment::Text("SELECT 1 --".to_owned()),
            SqlSegment::Text("-1".to_owned()),
        ];
        assert!(
            compile_segments(&segments, ProviderDialect::Sqlite).is_ok(),
            "sqlite `--` + `-1` handling unchanged"
        );
    }
}
