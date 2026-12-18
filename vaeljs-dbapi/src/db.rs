//! The connection facade.
//!
//! [`Db`] owns a provider pool. [`Connection`] borrows one exclusive session
//! from it, and [`Transaction`] borrows a connection. Rows and values are the
//! published [`neotales_dbapi`] types, so provider-neutral code does not need a
//! second value model.

use std::fmt;
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use std::sync::Arc;
use std::time::Duration;

use neotales_dbapi::{
    Dialect as ProviderDialect, Row, RowLimit,
    query::{BuiltQuery, Query},
};
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use neotales_dbapi::{
    Pool as DbPool, QueryOptions, Session as DbSession, Transaction as DbTransaction, TxOptions,
    Value as ProviderValue,
};

use crate::Params;
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use crate::bind::{CompiledSql, compile_segments, compile_with_unused_params};
use crate::bind::{Dialect, SqlSegment};
#[cfg(feature = "sqlite")]
use crate::config::SqlitePragmas;
use crate::config::{DbConfig, Driver};
use crate::error::Error;

#[cfg(feature = "mariadb")]
use neotales_dbapi_mariadb::MariaDbPoolProvider;
#[cfg(feature = "mssql")]
use neotales_dbapi_mssql::MssqlPoolProvider;
#[cfg(any(feature = "mysql", feature = "mariadb"))]
use neotales_dbapi_mysql::MySqlPoolProvider;
#[cfg(feature = "postgres")]
use neotales_dbapi_postgres::PostgresPool;
#[cfg(feature = "sqlite")]
use neotales_dbapi_sqlite::{SqliteConfig as ProviderSqliteConfig, SqlitePoolProvider};

#[cfg(feature = "sqlite")]
use crate::sqlite_mem::InMemoryPoolHandle;

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
pub(crate) enum BackendHandle {
    #[cfg(feature = "sqlite")]
    Sqlite(Arc<SqlitePoolProvider>),
    #[cfg(feature = "sqlite")]
    SqliteMem(InMemoryPoolHandle),
    #[cfg(feature = "postgres")]
    Postgres(Arc<PostgresPool>),
    #[cfg(feature = "mysql")]
    MySql(Arc<MySqlPoolProvider>),
    #[cfg(feature = "mariadb")]
    MariaDb(Arc<MariaDbPoolProvider>),
    #[cfg(feature = "mssql")]
    Mssql(Arc<MssqlPoolProvider>),
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
impl BackendHandle {
    fn as_pool(&self) -> &dyn DbPool {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(p) => p.as_ref(),
            #[cfg(feature = "sqlite")]
            Self::SqliteMem(p) => p,
            #[cfg(feature = "postgres")]
            Self::Postgres(p) => p.as_ref(),
            #[cfg(feature = "mysql")]
            Self::MySql(p) => p.as_ref(),
            #[cfg(feature = "mariadb")]
            Self::MariaDb(p) => p.as_ref(),
            #[cfg(feature = "mssql")]
            Self::Mssql(p) => p.as_ref(),
        }
    }
}

const fn provider_dialect_for(driver: Driver) -> ProviderDialect {
    match driver {
        Driver::Sqlite => ProviderDialect::Sqlite,
        Driver::Postgres => ProviderDialect::Postgres,
        Driver::MySql => ProviderDialect::MySql,
        Driver::MariaDb => ProviderDialect::MariaDb,
        Driver::Mssql => ProviderDialect::Mssql,
    }
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn compile_statement(
    driver: Driver,
    dialect: Dialect,
    sql: &str,
    params: &Params,
) -> Result<CompiledSql, Error> {
    compile_statement_with_unused(driver, dialect, sql, params, false)
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn compile_statement_with_unused(
    driver: Driver,
    dialect: Dialect,
    sql: &str,
    params: &Params,
    allow_unused: bool,
) -> Result<CompiledSql, Error> {
    #[cfg(feature = "mssql")]
    if driver == Driver::Mssql {
        return crate::bind::compile_mssql_tds_with_unused(sql, params, allow_unused);
    }
    #[cfg(feature = "mssql")]
    let _ = driver;
    let _ = allow_unused;
    #[cfg(not(feature = "mssql"))]
    let _ = driver;
    compile_with_unused_params(sql, params, dialect, allow_unused)
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn build_ast_execute_options(
    provider_dialect: ProviderDialect,
    query: &dyn Query,
    timeout: Option<Duration>,
) -> Result<(String, QueryOptions), Error> {
    let built = query.render(provider_dialect).map_err(Error::from)?;
    let (sql, mut options) = built.into_sql_and_options();
    if let Some(duration) = timeout {
        options = options.timeout(duration);
    }
    Ok((sql, options))
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn build_ast_fetch_options(
    provider_dialect: ProviderDialect,
    query: &dyn Query,
    limit: RowLimit,
    timeout: Option<Duration>,
) -> Result<(String, QueryOptions), Error> {
    let (sql, mut options) = build_ast_execute_options(provider_dialect, query, timeout)?;
    options = options.limit(limit);
    Ok((sql, options))
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
struct TopLevelLimitSpan {
    start: usize,
    end: usize,
    limit: Option<u64>,
    offset: Option<u64>,
    has_order_by: bool,
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
struct ClampedSqlDialect {
    inner: &'static dyn neotales_dbapi::query::SqlDialect,
    last_top_level: std::sync::Mutex<Option<TopLevelLimitSpan>>,
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
impl ClampedSqlDialect {
    fn new(provider_dialect: ProviderDialect) -> Self {
        Self {
            inner: neotales_dbapi::query::dialect_for(provider_dialect),
            last_top_level: std::sync::Mutex::new(None),
        }
    }
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn skip_quoted_delim(bytes: &[u8], start: usize, delim: u8, backslash_escape: bool) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if backslash_escape && bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == delim {
            if bytes.get(i + 1) == Some(&delim) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn skip_non_code_token(bytes: &[u8], i: usize, dialect: ProviderDialect) -> Option<usize> {
    match bytes[i] {
        b'\'' => {
            let e_prefix = dialect == ProviderDialect::Postgres
                && i > 0
                && matches!(bytes[i - 1], b'E' | b'e')
                && (i < 2 || !(bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'_'));
            Some(skip_quoted_delim(bytes, i, b'\'', e_prefix))
        }
        b'"' => Some(skip_quoted_delim(bytes, i, b'"', false)),
        b'`' => Some(skip_quoted_delim(bytes, i, b'`', false)),
        b'[' if matches!(dialect, ProviderDialect::Mssql | ProviderDialect::Sqlite) => {
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == b']' {
                    if dialect == ProviderDialect::Mssql && bytes.get(j + 1) == Some(&b']') {
                        j += 2;
                        continue;
                    }
                    return Some(j + 1);
                }
                j += 1;
            }
            Some(bytes.len())
        }
        b'-' if bytes.get(i + 1) == Some(&b'-')
            && (!matches!(dialect, ProviderDialect::MySql | ProviderDialect::MariaDb)
                || bytes.get(i + 2).is_none_or(|b| *b <= b' ')) =>
        {
            let mut j = i + 2;
            let stop_cr = matches!(dialect, ProviderDialect::Postgres | ProviderDialect::Mssql);
            while j < bytes.len() && bytes[j] != b'\n' && !(stop_cr && bytes[j] == b'\r') {
                j += 1;
            }
            Some(j)
        }
        b'#' if matches!(dialect, ProviderDialect::MySql | ProviderDialect::MariaDb) => {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            Some(j)
        }
        b'/' if bytes.get(i + 1) == Some(&b'*') => {
            let nested = matches!(dialect, ProviderDialect::Postgres | ProviderDialect::Mssql);
            let mut depth = 1usize;
            let mut j = i + 2;
            while j < bytes.len() {
                if bytes[j] == b'*' && bytes.get(j + 1) == Some(&b'/') {
                    depth -= 1;
                    j += 2;
                    if depth == 0 {
                        return Some(j);
                    }
                } else if nested && bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'*') {
                    depth += 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            Some(bytes.len())
        }
        _ => None,
    }
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn top_level_paren_depth(sql: &str, dialect: ProviderDialect) -> i32 {
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut depth = 0i32;
    while i < bytes.len() {
        if let Some(next) = skip_non_code_token(bytes, i, dialect) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn find_top_level_select_insertion(sql: &str, dialect: ProviderDialect) -> Option<usize> {
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut depth = 0i32;
    let mut last_top_select_end = None;
    while i < bytes.len() {
        if let Some(next) = skip_non_code_token(bytes, i, dialect) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            _ if depth == 0 && bytes[i..].starts_with(b"SELECT ") => {
                let mut pos = i + "SELECT ".len();
                if bytes[pos..].starts_with(b"DISTINCT ") {
                    pos += "DISTINCT ".len();
                }
                last_top_select_end = Some(pos);
                i = pos;
            }
            _ => i += 1,
        }
    }
    last_top_select_end
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
impl neotales_dbapi::query::SqlDialect for ClampedSqlDialect {
    fn dialect(&self) -> ProviderDialect {
        self.inner.dialect()
    }
    fn quote_ident(&self, ident: &str) -> String {
        self.inner.quote_ident(ident)
    }
    fn write_quoted_ident(&self, out: &mut String, ident: &str) {
        self.inner.write_quoted_ident(out, ident);
    }
    fn placeholder(
        &self,
        index: usize,
        value: &neotales_dbapi::Value,
    ) -> Result<String, neotales_dbapi::DbError> {
        self.inner.placeholder(index, value)
    }
    fn write_placeholder(
        &self,
        out: &mut String,
        index: usize,
        value: &neotales_dbapi::Value,
    ) -> Result<(), neotales_dbapi::DbError> {
        self.inner.write_placeholder(out, index, value)
    }
    fn supports_ilike(&self) -> bool {
        self.inner.supports_ilike()
    }
    fn supports_returning(&self) -> bool {
        self.inner.supports_returning()
    }
    fn supports_update_returning(&self) -> bool {
        self.inner.supports_update_returning()
    }
    fn supports_nulls_order(&self) -> bool {
        self.inner.supports_nulls_order()
    }
    fn supports_on_conflict(&self) -> bool {
        self.inner.supports_on_conflict()
    }
    fn supports_mysql_upsert(&self) -> bool {
        self.inner.supports_mysql_upsert()
    }
    fn write_excluded_column(
        &self,
        out: &mut String,
        col: &str,
    ) -> Result<(), neotales_dbapi::DbError> {
        self.inner.write_excluded_column(out, col)
    }
    fn supports_lock(&self, mode: neotales_dbapi::query::LockMode) -> bool {
        self.inner.supports_lock(mode)
    }
    fn supports_update_delete(&self) -> bool {
        self.inner.supports_update_delete()
    }
    fn supports_update_delete_alias(&self) -> bool {
        self.inner.supports_update_delete_alias()
    }
    fn supports_with_recursive(&self) -> bool {
        self.inner.supports_with_recursive()
    }
    fn supports_compound_parens(&self) -> bool {
        self.inner.supports_compound_parens()
    }
    fn supports_full_join(&self) -> bool {
        self.inner.supports_full_join()
    }
    fn uses_select_top(&self) -> bool {
        self.inner.uses_select_top()
    }
    fn bitwise_style(
        &self,
        op: neotales_dbapi::query::BinOp,
    ) -> Result<Option<&'static str>, neotales_dbapi::DbError> {
        self.inner.bitwise_style(op)
    }
    fn write_limit_offset(
        &self,
        out: &mut String,
        limit: Option<u64>,
        offset: Option<u64>,
        has_order_by: bool,
    ) -> Result<(), neotales_dbapi::DbError> {
        let start = out.len();
        self.inner
            .write_limit_offset(out, limit, offset, has_order_by)?;
        let end = out.len();
        if top_level_paren_depth(out, self.inner.dialect()) == 0 {
            let mut slot = self
                .last_top_level
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *slot = Some(TopLevelLimitSpan {
                start,
                end,
                limit,
                offset,
                has_order_by,
            });
        }
        Ok(())
    }
    fn write_lock(
        &self,
        out: &mut String,
        mode: neotales_dbapi::query::LockMode,
    ) -> Result<(), neotales_dbapi::DbError> {
        self.inner.write_lock(out, mode)
    }
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn build_ast_clamped_fetch_options(
    provider_dialect: ProviderDialect,
    query: &dyn Query,
    limit: RowLimit,
    timeout: Option<Duration>,
    max_rows: u64,
) -> Result<(String, QueryOptions), Error> {
    let clamped = ClampedSqlDialect::new(provider_dialect);
    let built = query.render_with(&clamped).map_err(Error::from)?;
    let last_top = clamped
        .last_top_level
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let (mut sql, mut options) = built.into_sql_and_options();

    if let Some(TopLevelLimitSpan {
        start,
        end,
        limit: orig_limit,
        offset,
        has_order_by,
    }) = last_top
    {
        let target_limit = orig_limit.map_or(max_rows, |n| n.min(max_rows));
        if clamped.inner.uses_select_top() {
            if offset.is_some() {
                if orig_limit != Some(target_limit) {
                    let mut replacement = String::new();
                    clamped
                        .inner
                        .write_limit_offset(
                            &mut replacement,
                            Some(target_limit),
                            offset,
                            has_order_by,
                        )
                        .map_err(Error::from)?;
                    sql.replace_range(start..end, &replacement);
                }
            } else if orig_limit != Some(target_limit)
                && let Some(pos) = find_top_level_select_insertion(&sql, provider_dialect)
            {
                if let Some(orig) = orig_limit {
                    let existing_top = format!("TOP ({orig}) ");
                    if sql[pos..].starts_with(&existing_top) {
                        sql.replace_range(
                            pos..pos + existing_top.len(),
                            &format!("TOP ({target_limit}) "),
                        );
                    }
                } else {
                    sql.insert_str(pos, &format!("TOP ({target_limit}) "));
                }
            }
        } else if orig_limit != Some(target_limit) {
            let mut replacement = String::new();
            clamped
                .inner
                .write_limit_offset(&mut replacement, Some(target_limit), offset, has_order_by)
                .map_err(Error::from)?;
            sql.replace_range(start..end, &replacement);
        }
    }

    if let Some(duration) = timeout {
        options = options.timeout(duration);
    }
    options = options.limit(limit);
    Ok((sql, options))
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn build_ast_exists_options(
    provider_dialect: ProviderDialect,
    query: &dyn Query,
    limit: RowLimit,
    timeout: Option<Duration>,
) -> Result<(String, QueryOptions), Error> {
    let built = query
        .render_exists_with(neotales_dbapi::query::dialect_for(provider_dialect))
        .map_err(Error::from)?;
    let (sql, mut options) = built.into_sql_and_options();
    if let Some(duration) = timeout {
        options = options.timeout(duration);
    }
    options = options.limit(limit);
    Ok((sql, options))
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn build_segments_options(
    provider_dialect: ProviderDialect,
    segments: &[SqlSegment],
    limit: Option<RowLimit>,
    timeout: Option<Duration>,
) -> Result<(String, QueryOptions), Error> {
    let compiled = compile_segments(segments, provider_dialect)?;
    let (sql, parameters) = compiled.into_parts();
    let mut options = QueryOptions::new().bind_vec(parameters);
    if let Some(limit) = limit {
        options = options.limit(limit);
    }
    if let Some(duration) = timeout {
        options = options.timeout(duration);
    }
    Ok((sql, options))
}

/// Fetch-shaping mode for [`render_ast_query_for_mode`]: the SQL-level
/// counterpart of the native `query_first_ast` / `query_one_ast` /
/// `query_strict_one_ast` / `exists_ast` operations, for embedders (the
/// JS custom-provider compiler) that render SQL + parameters without
/// executing it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AstFetchMode {
    /// Render the query unchanged.
    #[default]
    All,
    /// Clamp the top-level limit to one row (`LIMIT 1` / `TOP (1)`).
    First,
    /// Clamp the top-level limit to two rows so cardinality overflow is
    /// detectable by the caller.
    One,
    /// Render an existence probe (`SELECT 1 WHERE EXISTS (...)`).
    Exists,
}

impl AstFetchMode {
    /// Parses a fetch mode from its wire name (`query`, `first`, `one`,
    /// `exists`).
    #[must_use]
    pub fn from_wire_name(name: &str) -> Option<Self> {
        match name {
            "query" => Some(Self::All),
            "first" => Some(Self::First),
            "one" => Some(Self::One),
            "exists" => Some(Self::Exists),
            _ => None,
        }
    }
}

/// Renders `query` for `provider_dialect` under `mode` into SQL plus
/// ordered bound values, using exactly the native clamped-fetch and
/// exists-probe rendering helpers. The row/byte limits used for the
/// internal `QueryOptions` are the compile-time maxima; execution-time
/// enforcement belongs to the caller that runs the SQL.
///
/// # Errors
/// Returns the underlying render error.
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
pub fn render_ast_query_for_mode(
    provider_dialect: ProviderDialect,
    query: &dyn Query,
    mode: AstFetchMode,
) -> Result<(String, Vec<ProviderValue>), Error> {
    let (sql, options) = match mode {
        AstFetchMode::All => {
            let built = query.render(provider_dialect).map_err(Error::from)?;
            built.into_sql_and_options()
        }
        AstFetchMode::First => build_ast_clamped_fetch_options(
            provider_dialect,
            query,
            RowLimit::new(1, 33_554_432)?,
            None,
            1,
        )?,
        AstFetchMode::One => build_ast_clamped_fetch_options(
            provider_dialect,
            query,
            RowLimit::new(2, 33_554_432)?,
            None,
            2,
        )?,
        AstFetchMode::Exists => {
            build_ast_exists_options(provider_dialect, query, RowLimit::new(1, 33_554_432)?, None)?
        }
    };
    let values = options
        .parameters
        .iter()
        .map(|parameter| parameter.value().clone())
        .collect();
    Ok((sql, values))
}

fn take_single_row(mut rows: Vec<Row>) -> Result<Option<Row>, Error> {
    match rows.len() {
        0 => Ok(None),
        1 => Ok(rows.pop()),
        _ => Err(Error::cardinality()),
    }
}

/// A provider pool with one configured driver.
///
/// SQLite (`sqlite`) is linked by default. PostgreSQL (`postgres`), MySQL
/// (`mysql`), MariaDB (`mariadb`), and Microsoft SQL Server (`mssql`) are
/// opt-in Cargo features; opening a driver whose feature is not linked returns
/// [`crate::ErrorKind::DriverUnavailable`] without attempting a connection.
pub struct Db {
    driver: Driver,
    dialect: Dialect,
    provider_dialect: ProviderDialect,
    database_name: Option<String>,
    max_connections: u32,
    #[cfg(any(
        feature = "sqlite",
        feature = "postgres",
        feature = "mysql",
        feature = "mariadb",
        feature = "mssql"
    ))]
    backend: BackendHandle,
}

impl Db {
    /// Opens a pool from validated configuration.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Config`] for invalid values,
    /// [`crate::ErrorKind::DriverUnavailable`] when the driver has no linked
    /// provider, or [`crate::ErrorKind::Database`] when the provider cannot
    /// open the database.
    pub async fn open(config: &DbConfig) -> Result<Self, Error> {
        config.validate()?;
        match config {
            DbConfig::Sqlite(options) => {
                #[cfg(feature = "sqlite")]
                {
                    if options.database() == std::path::Path::new(":memory:") {
                        if options.max_connections() != 1 {
                            return Err(Error::from(neotales_dbapi::DbError::new(
                                neotales_dbapi::ErrorKind::InvalidArgument,
                            )));
                        }
                        let provider = InMemoryPoolHandle::open_with_pragmas(
                            options.busy_timeout(),
                            options.pragmas().clone(),
                        )
                        .map_err(Error::from)?;
                        return Ok(Self {
                            driver: Driver::Sqlite,
                            dialect: Dialect::Sqlite,
                            provider_dialect: ProviderDialect::Sqlite,
                            database_name: None,
                            max_connections: options.max_connections(),
                            backend: BackendHandle::SqliteMem(provider),
                        });
                    }
                    let provider = SqlitePoolProvider::connect(
                        ProviderSqliteConfig::new(options.database())
                            .busy_timeout(options.busy_timeout())
                            .max_connections(options.max_connections()),
                    )
                    .await
                    .map_err(Error::from)?;
                    let db = Self {
                        driver: Driver::Sqlite,
                        dialect: Dialect::Sqlite,
                        provider_dialect: ProviderDialect::Sqlite,
                        database_name: None,
                        max_connections: options.max_connections(),
                        backend: BackendHandle::Sqlite(Arc::new(provider)),
                    };
                    // File-backed pools own per-connection setup inside the
                    // provider; apply the allowlisted `options` pragmas
                    // through the pool so the persistent journal mode (and
                    // the pooled connection's session pragmas) reflect the
                    // configuration. The in-memory path above applies the
                    // same pragmas deterministically on its single
                    // connection in the worker.
                    db.apply_sqlite_pragmas(options.pragmas()).await?;
                    Ok(db)
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    let _ = options;
                    Err(Error::driver_unavailable())
                }
            }
            DbConfig::Postgres(options) => {
                #[cfg(feature = "postgres")]
                {
                    let pool = crate::postgres::connect_postgres(options).await?;
                    Ok(Self {
                        driver: Driver::Postgres,
                        dialect: Dialect::Postgres,
                        provider_dialect: ProviderDialect::Postgres,
                        database_name: Some(options.database().to_owned()),
                        max_connections: options.max_connections(),
                        backend: BackendHandle::Postgres(pool),
                    })
                }
                #[cfg(not(feature = "postgres"))]
                {
                    let _ = options;
                    Err(Error::driver_unavailable())
                }
            }
            DbConfig::MySql(options) => {
                #[cfg(feature = "mysql")]
                {
                    let pool = crate::mysql::connect_mysql(options).await?;
                    Ok(Self {
                        driver: Driver::MySql,
                        dialect: Dialect::MySql,
                        provider_dialect: ProviderDialect::MySql,
                        database_name: Some(options.database().to_owned()),
                        max_connections: options.max_connections(),
                        backend: BackendHandle::MySql(pool),
                    })
                }
                #[cfg(not(feature = "mysql"))]
                {
                    let _ = options;
                    Err(Error::driver_unavailable())
                }
            }
            DbConfig::MariaDb(options) => {
                #[cfg(feature = "mariadb")]
                {
                    let pool = crate::mysql::connect_mariadb(options).await?;
                    Ok(Self {
                        driver: Driver::MariaDb,
                        dialect: Dialect::MySql,
                        provider_dialect: ProviderDialect::MariaDb,
                        database_name: Some(options.database().to_owned()),
                        max_connections: options.max_connections(),
                        backend: BackendHandle::MariaDb(pool),
                    })
                }
                #[cfg(not(feature = "mariadb"))]
                {
                    let _ = options;
                    Err(Error::driver_unavailable())
                }
            }
            DbConfig::Mssql(options) => {
                #[cfg(feature = "mssql")]
                {
                    let pool = crate::mssql::connect_mssql(options).await?;
                    Ok(Self {
                        driver: Driver::Mssql,
                        dialect: Dialect::Mssql,
                        provider_dialect: ProviderDialect::Mssql,
                        database_name: Some(options.database().to_owned()),
                        max_connections: options.max_connections(),
                        backend: BackendHandle::Mssql(pool),
                    })
                }
                #[cfg(not(feature = "mssql"))]
                {
                    let _ = options;
                    Err(Error::driver_unavailable())
                }
            }
        }
    }

    /// Applies allowlisted SQLite `options` pragmas through a file-backed
    /// pool. Every interpolated value was matched against a fixed
    /// allowlist during configuration parsing (and is re-matched here),
    /// so no caller-supplied text can inject SQL.
    #[cfg(feature = "sqlite")]
    async fn apply_sqlite_pragmas(&self, pragmas: &SqlitePragmas) -> Result<(), Error> {
        // PRAGMA assignments return the new value as a row, so they go
        // through query() (execute() rejects result-returning statements).
        if let Some(mode) = pragmas.journal_mode() {
            let mode = match mode {
                "WAL" | "DELETE" | "TRUNCATE" | "PERSIST" | "MEMORY" | "OFF" => mode,
                _ => return Err(Error::config("options.journalMode is not recognized")),
            };
            self.query(&format!("PRAGMA journal_mode={mode}"), &Params::none())
                .await?;
        }
        if let Some(enabled) = pragmas.foreign_keys() {
            let value = if enabled { "ON" } else { "OFF" };
            self.query(&format!("PRAGMA foreign_keys={value}"), &Params::none())
                .await?;
        }
        if let Some(level) = pragmas.synchronous() {
            let level = match level {
                "OFF" | "NORMAL" | "FULL" | "EXTRA" => level,
                _ => return Err(Error::config("options.synchronous is not recognized")),
            };
            self.query(&format!("PRAGMA synchronous={level}"), &Params::none())
                .await?;
        }
        if let Some(size) = pragmas.cache_size() {
            self.query(&format!("PRAGMA cache_size={size}"), &Params::none())
                .await?;
        }
        Ok(())
    }

    /// Parses strict JSON configuration and opens a pool.
    ///
    /// # Errors
    /// Returns the same errors as [`DbConfig::from_json`] and [`Db::open`].
    pub async fn open_json(json: &str) -> Result<Self, Error> {
        Self::open(&DbConfig::from_json(json)?).await
    }

    /// Closes the pool and waits for background worker/connection cleanup.
    pub async fn close(self) {
        self.close_shared().await;
    }

    /// Initiates pool shutdown and waits for background worker/connection cleanup
    /// without consuming `self`.
    pub async fn close_shared(&self) {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let pool = self.backend.as_pool();
            pool.close();
            let _ = pool.wait_for_cleanup_async().await;
        }
    }

    /// Initiates pool shutdown without awaiting background worker/connection cleanup.
    pub fn initiate_close(&self) {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            self.backend.as_pool().close();
        }
    }

    /// Returns the configured driver.
    #[must_use]
    pub const fn driver(&self) -> Driver {
        self.driver
    }

    /// Returns the dialect used to compile portable placeholders.
    #[must_use]
    pub const fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// Returns the configured database name for network drivers (`None` for SQLite).
    #[must_use]
    pub fn database_name(&self) -> Option<&str> {
        self.database_name.as_deref()
    }

    /// Returns the configured connection-pool size (`:memory:` SQLite is `1`).
    #[must_use]
    pub const fn max_connections(&self) -> u32 {
        self.max_connections
    }

    #[cfg(any(
        feature = "sqlite",
        feature = "postgres",
        feature = "mysql",
        feature = "mariadb",
        feature = "mssql"
    ))]
    pub(crate) const fn backend_handle(&self) -> &BackendHandle {
        &self.backend
    }

    /// Returns the fine-grained `neotales_dbapi::Dialect` (distinguishing MariaDB from MySQL)
    /// for query AST rendering.
    #[must_use]
    pub const fn provider_dialect(&self) -> ProviderDialect {
        self.provider_dialect
    }

    /// Renders a [`Query`] AST into dialect-specific SQL and ordered parameters.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Database`] with the underlying `DbError` classification
    /// when rendering or dialect validation fails.
    pub fn render_query(&self, query: &dyn Query) -> Result<BuiltQuery, Error> {
        query.render(self.provider_dialect).map_err(Error::from)
    }

    /// Executes one statement and returns the affected-row count.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute(&self, sql: &str, params: &Params) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement(self.driver, self.dialect, sql, params)?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let options = QueryOptions::new().bind_vec(parameters);
            self.backend
                .as_pool()
                .execute_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and executes a [`Query`] AST and returns the affected-row count.
    ///
    /// # Errors
    /// Returns a rendering, validation, or provider error.
    pub async fn execute_query(
        &self,
        query: &dyn Query,
        timeout: Option<Duration>,
    ) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) = build_ast_execute_options(self.provider_dialect, query, timeout)?;
            self.backend
                .as_pool()
                .execute_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches one bounded batch using the default [`RowLimit`].
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query(&self, sql: &str, params: &Params) -> Result<Vec<Row>, Error> {
        self.query_with_limit(sql, params, RowLimit::default())
            .await
    }

    /// Fetches one bounded batch with an explicit limit.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_with_limit(
        &self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement(self.driver, self.dialect, sql, params)?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let options = QueryOptions::new().bind_vec(parameters).limit(limit);
            self.backend
                .as_pool()
                .fetch_all_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params, limit);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and fetches all bounded rows for a [`Query`] AST.
    ///
    /// # Errors
    /// Returns a rendering, limit, or provider error.
    pub async fn query_ast(
        &self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_fetch_options(self.provider_dialect, query, limit, timeout)?;
            self.backend
                .as_pool()
                .fetch_all_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches a statement whose result set must contain at most one row.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// the errors of [`Db::query`].
    pub async fn query_one(&self, sql: &str, params: &Params) -> Result<Option<Row>, Error> {
        take_single_row(self.query(sql, params).await?)
    }

    /// Renders and fetches a [`Query`] AST whose result set must contain at most one row.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// the errors of [`Db::query_ast`].
    pub async fn query_one_ast(
        &self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_clamped_fetch_options(self.provider_dialect, query, limit, timeout, 2)?;
            let rows = self
                .backend
                .as_pool()
                .fetch_all_async(&sql, options)
                .await
                .map_err(Error::from)?;
            take_single_row(rows)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and fetches at most the first row of a [`Query`] AST.
    ///
    /// # Errors
    /// Returns a rendering, limit, or provider error.
    pub async fn query_first_ast(
        &self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_clamped_fetch_options(self.provider_dialect, query, limit, timeout, 1)?;
            self.backend
                .as_pool()
                .fetch_first_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and fetches the single required row of a [`Query`] AST.
    ///
    /// # Errors
    /// Returns `NoRows`, `TooManyRows`, rendering, limit, or provider error.
    pub async fn query_strict_one_ast(
        &self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Row, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_clamped_fetch_options(self.provider_dialect, query, limit, timeout, 2)?;
            self.backend
                .as_pool()
                .fetch_one_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders an existence probe for a [`Query`] AST and returns whether at least one row matched.
    ///
    /// # Errors
    /// Returns a rendering, limit, or provider error.
    pub async fn exists_ast(
        &self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<bool, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_exists_options(self.provider_dialect, query, limit, timeout)?;
            Ok(self
                .backend
                .as_pool()
                .fetch_first_async(&sql, options)
                .await
                .map_err(Error::from)?
                .is_some())
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and executes structured SQL template segments.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute_segments(
        &self,
        segments: &[SqlSegment],
        timeout: Option<Duration>,
    ) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_segments_options(self.provider_dialect, segments, None, timeout)?;
            self.backend
                .as_pool()
                .execute_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (segments, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and fetches all bounded rows for structured SQL template segments.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_segments(
        &self,
        segments: &[SqlSegment],
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_segments_options(self.provider_dialect, segments, Some(limit), timeout)?;
            self.backend
                .as_pool()
                .fetch_all_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (segments, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and fetches at most the first row for structured SQL template segments.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_first_segments(
        &self,
        segments: &[SqlSegment],
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_segments_options(self.provider_dialect, segments, Some(limit), timeout)?;
            self.backend
                .as_pool()
                .fetch_first_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (segments, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and fetches the single required row for structured SQL template segments.
    ///
    /// # Errors
    /// Returns `NoRows`, `TooManyRows`, SQL, parameter, limit, or provider error.
    pub async fn query_strict_one_segments(
        &self,
        segments: &[SqlSegment],
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Row, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_segments_options(self.provider_dialect, segments, Some(limit), timeout)?;
            self.backend
                .as_pool()
                .fetch_one_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (segments, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and fetches at most one row (failing with `Cardinality` on >1 row)
    /// for structured SQL template segments.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`], SQL, parameter, limit, or provider error.
    pub async fn query_one_segments(
        &self,
        segments: &[SqlSegment],
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        take_single_row(self.query_segments(segments, limit, timeout).await?)
    }

    /// Executes one statement with an optional timeout override.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute_with_timeout(
        &self,
        sql: &str,
        params: &Params,
        timeout: Option<Duration>,
    ) -> Result<u64, Error> {
        self.execute_with_unused_params(sql, params, timeout, false)
            .await
    }

    /// Executes one statement with an optional timeout override, optionally
    /// ignoring parameters the statement does not reference.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute_with_unused_params(
        &self,
        sql: &str,
        params: &Params,
        timeout: Option<Duration>,
        allow_unused: bool,
    ) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement_with_unused(
                self.driver,
                self.dialect,
                sql,
                params,
                allow_unused,
            )?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let mut options = QueryOptions::new().bind_vec(parameters);
            if let Some(duration) = timeout {
                options = options.timeout(duration);
            }
            self.backend
                .as_pool()
                .execute_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params, timeout, allow_unused);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches one bounded batch with explicit limit and timeout overrides.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_with_options(
        &self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Vec<Row>, Error> {
        self.query_with_unused_params(sql, params, limit, timeout, false)
            .await
    }

    /// Fetches one bounded batch with explicit limit and timeout overrides,
    /// optionally ignoring parameters the statement does not reference.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_with_unused_params(
        &self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
        timeout: Option<Duration>,
        allow_unused: bool,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement_with_unused(
                self.driver,
                self.dialect,
                sql,
                params,
                allow_unused,
            )?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let mut options = QueryOptions::new().bind_vec(parameters).limit(limit);
            if let Some(duration) = timeout {
                options = options.timeout(duration);
            }
            self.backend
                .as_pool()
                .fetch_all_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params, limit, timeout, allow_unused);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches at most one row with explicit limit and timeout overrides.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// the errors of [`Db::query_with_options`].
    pub async fn query_one_with_options(
        &self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        take_single_row(self.query_with_options(sql, params, limit, timeout).await?)
    }

    /// Fetches at most one row with limit, timeout, and unused-parameter
    /// overrides.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// SQL, parameter, limit, or provider errors.
    pub async fn query_one_with_unused_params(
        &self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
        timeout: Option<Duration>,
        allow_unused: bool,
    ) -> Result<Option<Row>, Error> {
        take_single_row(
            self.query_with_unused_params(sql, params, limit, timeout, allow_unused)
                .await?,
        )
    }

    /// Acquires one exclusive connection from the pool.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::DriverUnavailable`] when no provider is
    /// linked, or [`crate::ErrorKind::Database`] when the pool cannot acquire
    /// a connection.
    pub async fn connection(&self) -> Result<Connection, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let session = self
                .backend
                .as_pool()
                .acquire_async()
                .await
                .map_err(Error::from)?;
            Ok(Connection {
                session,
                driver: self.driver,
                dialect: self.dialect,
                provider_dialect: self.provider_dialect,
            })
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            Err(Error::driver_unavailable())
        }
    }
}

impl fmt::Debug for Db {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Db")
            .field("driver", &self.driver)
            .finish_non_exhaustive()
    }
}

/// An exclusive session acquired from [`Db`].
///
/// Dropping a connection returns it to the pool unless a dispatched statement
/// failed or was interrupted, in which case the provider discards it.
pub struct Connection {
    #[cfg(any(
        feature = "sqlite",
        feature = "postgres",
        feature = "mysql",
        feature = "mariadb",
        feature = "mssql"
    ))]
    session: Box<dyn DbSession>,
    driver: Driver,
    dialect: Dialect,
    provider_dialect: ProviderDialect,
}

impl Connection {
    /// Returns the dialect used to compile portable placeholders.
    #[must_use]
    pub const fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// Returns the fine-grained `neotales_dbapi::Dialect` for query AST rendering.
    #[must_use]
    pub const fn provider_dialect(&self) -> ProviderDialect {
        self.provider_dialect
    }

    /// Renders a [`Query`] AST into dialect-specific SQL and ordered parameters.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Database`] when rendering or dialect validation fails.
    pub fn render_query(&self, query: &dyn Query) -> Result<BuiltQuery, Error> {
        query.render(self.provider_dialect).map_err(Error::from)
    }

    /// Executes one statement on this connection.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute(&mut self, sql: &str, params: &Params) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement(self.driver, self.dialect, sql, params)?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let options = QueryOptions::new().bind_vec(parameters);
            self.session
                .execute_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and executes a [`Query`] AST on this connection.
    ///
    /// # Errors
    /// Returns a rendering, validation, or provider error.
    pub async fn execute_query(
        &mut self,
        query: &dyn Query,
        timeout: Option<Duration>,
    ) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) = build_ast_execute_options(self.provider_dialect, query, timeout)?;
            self.session
                .execute_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches one bounded batch on this connection.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query(&mut self, sql: &str, params: &Params) -> Result<Vec<Row>, Error> {
        self.query_with_limit(sql, params, RowLimit::default())
            .await
    }

    /// Fetches one bounded batch with an explicit limit.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_with_limit(
        &mut self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement(self.driver, self.dialect, sql, params)?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let options = QueryOptions::new().bind_vec(parameters).limit(limit);
            self.session
                .fetch_all_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params, limit);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and fetches all bounded rows for a [`Query`] AST on this connection.
    ///
    /// # Errors
    /// Returns a rendering, limit, or provider error.
    pub async fn query_ast(
        &mut self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_fetch_options(self.provider_dialect, query, limit, timeout)?;
            self.session
                .fetch_all_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches at most one row and drains the bounded batch.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// the errors of [`Connection::query`].
    pub async fn query_one(&mut self, sql: &str, params: &Params) -> Result<Option<Row>, Error> {
        take_single_row(self.query(sql, params).await?)
    }

    /// Renders and fetches a [`Query`] AST whose result set must contain at most one row.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// the errors of [`Connection::query_ast`].
    pub async fn query_one_ast(
        &mut self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_clamped_fetch_options(self.provider_dialect, query, limit, timeout, 2)?;
            let rows = self
                .session
                .fetch_all_async(&sql, options)
                .await
                .map_err(Error::from)?;
            take_single_row(rows)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Begins a transaction that borrows this connection.
    ///
    /// # Errors
    /// Returns a provider error.
    pub async fn begin(&mut self) -> Result<Transaction<'_>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let tx = self
                .session
                .begin_async(TxOptions::default())
                .await
                .map_err(Error::from)?;
            Ok(Transaction {
                tx,
                driver: self.driver,
                dialect: self.dialect,
                provider_dialect: self.provider_dialect,
            })
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (self.driver, self.dialect, self.provider_dialect);
            Err(Error::driver_unavailable())
        }
    }
}

impl fmt::Debug for Connection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Connection")
            .field("dialect", &self.dialect)
            .field("provider_dialect", &self.provider_dialect)
            .finish_non_exhaustive()
    }
}

/// A transaction borrowed from a [`Connection`].
///
/// Dropping without [`Transaction::commit`] or [`Transaction::rollback`] leaves
/// cleanup to the provider, which must not return a possibly-active connection
/// to the pool.
pub struct Transaction<'a> {
    #[cfg(any(
        feature = "sqlite",
        feature = "postgres",
        feature = "mysql",
        feature = "mariadb",
        feature = "mssql"
    ))]
    tx: Box<dyn DbTransaction<'a> + 'a>,
    #[cfg(not(any(
        feature = "sqlite",
        feature = "postgres",
        feature = "mysql",
        feature = "mariadb",
        feature = "mssql"
    )))]
    _marker: std::marker::PhantomData<&'a ()>,
    driver: Driver,
    dialect: Dialect,
    provider_dialect: ProviderDialect,
}

impl Transaction<'_> {
    /// Returns the dialect used to compile portable placeholders.
    #[must_use]
    pub const fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// Returns the fine-grained `neotales_dbapi::Dialect` for query AST rendering.
    #[must_use]
    pub const fn provider_dialect(&self) -> ProviderDialect {
        self.provider_dialect
    }

    /// Renders a [`Query`] AST into dialect-specific SQL and ordered parameters.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Database`] when rendering or dialect validation fails.
    pub fn render_query(&self, query: &dyn Query) -> Result<BuiltQuery, Error> {
        query.render(self.provider_dialect).map_err(Error::from)
    }

    /// Executes one statement inside this transaction.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute(&mut self, sql: &str, params: &Params) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement(self.driver, self.dialect, sql, params)?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let options = QueryOptions::new().bind_vec(parameters);
            self.tx
                .execute_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and executes a [`Query`] AST inside this transaction.
    ///
    /// # Errors
    /// Returns a rendering, validation, or provider error.
    pub async fn execute_query(
        &mut self,
        query: &dyn Query,
        timeout: Option<Duration>,
    ) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) = build_ast_execute_options(self.provider_dialect, query, timeout)?;
            self.tx
                .execute_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches one bounded batch inside this transaction.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query(&mut self, sql: &str, params: &Params) -> Result<Vec<Row>, Error> {
        self.query_with_limit(sql, params, RowLimit::default())
            .await
    }

    /// Fetches one bounded batch with an explicit limit inside this transaction.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_with_limit(
        &mut self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement(self.driver, self.dialect, sql, params)?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let options = QueryOptions::new().bind_vec(parameters).limit(limit);
            self.tx
                .fetch_all_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params, limit);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and fetches all bounded rows for a [`Query`] AST inside this transaction.
    ///
    /// # Errors
    /// Returns a rendering, limit, or provider error.
    pub async fn query_ast(
        &mut self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_fetch_options(self.provider_dialect, query, limit, timeout)?;
            self.tx
                .fetch_all_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches at most one row and drains the bounded batch.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// the errors of [`Transaction::query`].
    pub async fn query_one(&mut self, sql: &str, params: &Params) -> Result<Option<Row>, Error> {
        take_single_row(self.query(sql, params).await?)
    }

    /// Renders and fetches a [`Query`] AST whose result set must contain at most one row.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// the errors of [`Transaction::query_ast`].
    pub async fn query_one_ast(
        &mut self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_clamped_fetch_options(self.provider_dialect, query, limit, timeout, 2)?;
            let rows = self
                .tx
                .fetch_all_async(&sql, options)
                .await
                .map_err(Error::from)?;
            take_single_row(rows)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and fetches at most the first row of a [`Query`] AST inside this transaction.
    ///
    /// # Errors
    /// Returns a rendering, limit, or provider error.
    pub async fn query_first_ast(
        &mut self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_clamped_fetch_options(self.provider_dialect, query, limit, timeout, 1)?;
            self.tx
                .fetch_first_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders and fetches the single required row of a [`Query`] AST inside this transaction.
    ///
    /// # Errors
    /// Returns `NoRows`, `TooManyRows`, rendering, limit, or provider error.
    pub async fn query_strict_one_ast(
        &mut self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Row, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_clamped_fetch_options(self.provider_dialect, query, limit, timeout, 2)?;
            self.tx
                .fetch_one_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Renders an existence probe for a [`Query`] AST inside this transaction.
    ///
    /// # Errors
    /// Returns a rendering, limit, or provider error.
    pub async fn exists_ast(
        &mut self,
        query: &dyn Query,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<bool, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_ast_exists_options(self.provider_dialect, query, limit, timeout)?;
            Ok(self
                .tx
                .fetch_first_async(&sql, options)
                .await
                .map_err(Error::from)?
                .is_some())
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (query, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and executes structured SQL template segments inside this transaction.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute_segments(
        &mut self,
        segments: &[SqlSegment],
        timeout: Option<Duration>,
    ) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_segments_options(self.provider_dialect, segments, None, timeout)?;
            self.tx
                .execute_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (segments, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and fetches all bounded rows for structured SQL template segments inside this transaction.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_segments(
        &mut self,
        segments: &[SqlSegment],
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_segments_options(self.provider_dialect, segments, Some(limit), timeout)?;
            self.tx
                .fetch_all_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (segments, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and fetches at most the first row for structured SQL template segments inside this transaction.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_first_segments(
        &mut self,
        segments: &[SqlSegment],
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_segments_options(self.provider_dialect, segments, Some(limit), timeout)?;
            self.tx
                .fetch_first_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (segments, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and fetches the single required row for structured SQL template segments inside this transaction.
    ///
    /// # Errors
    /// Returns `NoRows`, `TooManyRows`, SQL, parameter, limit, or provider error.
    pub async fn query_strict_one_segments(
        &mut self,
        segments: &[SqlSegment],
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Row, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let (sql, options) =
                build_segments_options(self.provider_dialect, segments, Some(limit), timeout)?;
            self.tx
                .fetch_one_async(&sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (segments, limit, timeout);
            Err(Error::driver_unavailable())
        }
    }

    /// Compiles and fetches at most one row (failing with `Cardinality` on >1 row)
    /// for structured SQL template segments inside this transaction.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`], SQL, parameter, limit, or provider error.
    pub async fn query_one_segments(
        &mut self,
        segments: &[SqlSegment],
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        take_single_row(self.query_segments(segments, limit, timeout).await?)
    }

    /// Executes one statement inside this transaction with an optional timeout override.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute_with_timeout(
        &mut self,
        sql: &str,
        params: &Params,
        timeout: Option<Duration>,
    ) -> Result<u64, Error> {
        self.execute_with_unused_params(sql, params, timeout, false)
            .await
    }

    /// Executes one statement inside this transaction with timeout and
    /// unused-parameter overrides.
    ///
    /// # Errors
    /// Returns a SQL, parameter, or provider error.
    pub async fn execute_with_unused_params(
        &mut self,
        sql: &str,
        params: &Params,
        timeout: Option<Duration>,
        allow_unused: bool,
    ) -> Result<u64, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement_with_unused(
                self.driver,
                self.dialect,
                sql,
                params,
                allow_unused,
            )?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let mut options = QueryOptions::new().bind_vec(parameters);
            if let Some(duration) = timeout {
                options = options.timeout(duration);
            }
            self.tx
                .execute_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params, timeout, allow_unused);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches one bounded batch inside this transaction with explicit limit and timeout overrides.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_with_options(
        &mut self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Vec<Row>, Error> {
        self.query_with_unused_params(sql, params, limit, timeout, false)
            .await
    }

    /// Fetches one bounded batch inside this transaction with limit, timeout,
    /// and unused-parameter overrides.
    ///
    /// # Errors
    /// Returns a SQL, parameter, limit, or provider error.
    pub async fn query_with_unused_params(
        &mut self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
        timeout: Option<Duration>,
        allow_unused: bool,
    ) -> Result<Vec<Row>, Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            let compiled = compile_statement_with_unused(
                self.driver,
                self.dialect,
                sql,
                params,
                allow_unused,
            )?;
            let (compiled_sql, parameters) = compiled.into_parts();
            let mut options = QueryOptions::new().bind_vec(parameters).limit(limit);
            if let Some(duration) = timeout {
                options = options.timeout(duration);
            }
            self.tx
                .fetch_all_async(&compiled_sql, options)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (sql, params, limit, timeout, allow_unused);
            Err(Error::driver_unavailable())
        }
    }

    /// Fetches at most one row inside this transaction with explicit limit and timeout overrides.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// the errors of [`Transaction::query_with_options`].
    pub async fn query_one_with_options(
        &mut self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
        timeout: Option<Duration>,
    ) -> Result<Option<Row>, Error> {
        take_single_row(self.query_with_options(sql, params, limit, timeout).await?)
    }

    /// Fetches at most one row inside this transaction with limit, timeout,
    /// and unused-parameter overrides.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Cardinality`] for more than one row, plus
    /// SQL, parameter, limit, or provider errors.
    pub async fn query_one_with_unused_params(
        &mut self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
        timeout: Option<Duration>,
        allow_unused: bool,
    ) -> Result<Option<Row>, Error> {
        take_single_row(
            self.query_with_unused_params(sql, params, limit, timeout, allow_unused)
                .await?,
        )
    }

    /// Creates a named SQL savepoint inside this transaction.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Database`] with `InvalidArgument` for an
    /// invalid savepoint identifier or `Unsupported` if savepoints are unavailable.
    pub async fn savepoint(&mut self, name: &str) -> Result<(), Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            self.tx.savepoint_async(name).await.map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = name;
            Err(Error::driver_unavailable())
        }
    }

    /// Releases a previously created SQL savepoint inside this transaction.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Database`] on invalid name or provider failure.
    pub async fn release_savepoint(&mut self, name: &str) -> Result<(), Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            self.tx
                .release_savepoint_async(name)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = name;
            Err(Error::driver_unavailable())
        }
    }

    /// Rolls back changes since the named SQL savepoint inside this transaction.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Database`] on invalid name or provider failure.
    pub async fn rollback_to_savepoint(&mut self, name: &str) -> Result<(), Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            self.tx
                .rollback_to_savepoint_async(name)
                .await
                .map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = name;
            Err(Error::driver_unavailable())
        }
    }

    /// Marks this transaction unusable so subsequent operations and commits fail
    /// closed and discard the underlying connection.
    pub fn poison(&mut self) {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        self.tx.poison();
    }

    /// Commits the transaction and returns the borrowed connection.
    ///
    /// # Errors
    /// Returns a provider error, including `CommitOutcomeUnknown`.
    pub async fn commit(self) -> Result<(), Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            self.tx.commit_async().await.map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (self.driver, self.dialect, self.provider_dialect);
            Err(Error::driver_unavailable())
        }
    }

    /// Rolls the transaction back and returns the borrowed connection.
    ///
    /// # Errors
    /// Returns a provider error.
    pub async fn rollback(self) -> Result<(), Error> {
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        {
            self.tx.rollback_async().await.map_err(Error::from)
        }
        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        {
            let _ = (self.driver, self.dialect, self.provider_dialect);
            Err(Error::driver_unavailable())
        }
    }
}

impl fmt::Debug for Transaction<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Transaction")
            .field("dialect", &self.dialect)
            .field("provider_dialect", &self.provider_dialect)
            .finish_non_exhaustive()
    }
}

#[allow(dead_code)]
const fn _assert_provider_dialect_mapping(driver: Driver) -> ProviderDialect {
    provider_dialect_for(driver)
}

#[cfg(all(
    test,
    any(
        feature = "sqlite",
        feature = "postgres",
        feature = "mysql",
        feature = "mariadb",
        feature = "mssql"
    )
))]
mod tests {
    use super::*;
    use neotales_dbapi::query::{Expr, Select};

    #[test]
    fn clamped_sql_scanner_ignores_parens_inside_comments() {
        for dialect in [
            ProviderDialect::Sqlite,
            ProviderDialect::Postgres,
            ProviderDialect::MySql,
            ProviderDialect::MariaDb,
            ProviderDialect::Mssql,
        ] {
            assert_eq!(
                top_level_paren_depth("SELECT * FROM t /* (comment) */", dialect),
                0
            );
            assert_eq!(
                top_level_paren_depth("-- (comment)\nSELECT * FROM t", dialect),
                0
            );
            assert!(
                find_top_level_select_insertion("/* SELECT ( */ SELECT a FROM t", dialect)
                    .is_some()
            );
            assert!(
                find_top_level_select_insertion("-- SELECT (\nSELECT a FROM t", dialect).is_some()
            );
        }
        assert_eq!(
            top_level_paren_depth("-- (comment)\rSELECT * FROM t", ProviderDialect::Postgres),
            0
        );
        assert_eq!(
            top_level_paren_depth("-- (comment)\rSELECT * FROM t", ProviderDialect::Mssql),
            0
        );
        assert_eq!(
            top_level_paren_depth("# (comment)\nSELECT * FROM t", ProviderDialect::MySql),
            0
        );
        assert_eq!(
            top_level_paren_depth("# (comment)\nSELECT * FROM t", ProviderDialect::MariaDb),
            0
        );
        assert_eq!(
            top_level_paren_depth("SELECT /* /* ( */ */ 1", ProviderDialect::Postgres),
            0
        );

        let q = Select::new()
            .from("t")
            .select(Expr::raw("1 -- (\n", vec![]));
        let (sql, _) = build_ast_clamped_fetch_options(
            ProviderDialect::Sqlite,
            &q,
            RowLimit::new(1, 1024).unwrap(),
            None,
            1,
        )
        .unwrap();
        assert!(
            sql.ends_with("LIMIT 1"),
            "expected LIMIT 1 clamp, got: {sql}"
        );

        let (mssql_sql, _) = build_ast_clamped_fetch_options(
            ProviderDialect::Mssql,
            &q,
            RowLimit::new(1, 1024).unwrap(),
            None,
            1,
        )
        .unwrap();
        assert!(
            mssql_sql.starts_with("SELECT TOP (1) "),
            "expected TOP (1) clamp, got: {mssql_sql}"
        );
    }
}
