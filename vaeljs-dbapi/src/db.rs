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
};

use crate::Params;
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use crate::bind::{CompiledSql, compile, compile_segments};
use crate::bind::{Dialect, SqlSegment};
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
    #[cfg(feature = "postgres")]
    Postgres(Arc<PostgresPool>),
    #[cfg(feature = "mysql")]
    MySql(Arc<MySqlPoolProvider>),
    #[cfg(feature = "mariadb")]
    MariaDb(Arc<MariaDbPoolProvider>),
    #[cfg(feature = "mariadb")]
    MariaDbPlaintext(Arc<MySqlPoolProvider>),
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
            #[cfg(feature = "postgres")]
            Self::Postgres(p) => p.as_ref(),
            #[cfg(feature = "mysql")]
            Self::MySql(p) => p.as_ref(),
            #[cfg(feature = "mariadb")]
            Self::MariaDb(p) => p.as_ref(),
            #[cfg(feature = "mariadb")]
            Self::MariaDbPlaintext(p) => p.as_ref(),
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
    #[cfg(feature = "mssql")]
    if driver == Driver::Mssql {
        return crate::bind::compile_mssql_tds(sql, params);
    }
    let _ = driver;
    compile(sql, params, dialect)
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
                    let provider = SqlitePoolProvider::connect(
                        ProviderSqliteConfig::new(options.database())
                            .busy_timeout(options.busy_timeout())
                            .max_connections(options.max_connections()),
                    )
                    .await
                    .map_err(Error::from)?;
                    Ok(Self {
                        driver: Driver::Sqlite,
                        dialect: Dialect::Sqlite,
                        provider_dialect: ProviderDialect::Sqlite,
                        database_name: None,
                        backend: BackendHandle::Sqlite(Arc::new(provider)),
                    })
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
                    let backend = match crate::mysql::connect_mariadb(options).await? {
                        crate::mysql::MariaDbProviderHandle::MariaDb(p) => {
                            BackendHandle::MariaDb(p)
                        }
                        crate::mysql::MariaDbProviderHandle::MySqlPlaintextFallback(p) => {
                            BackendHandle::MariaDbPlaintext(p)
                        }
                    };
                    Ok(Self {
                        driver: Driver::MariaDb,
                        dialect: Dialect::MySql,
                        provider_dialect: ProviderDialect::MariaDb,
                        database_name: Some(options.database().to_owned()),
                        backend,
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

    /// Parses strict JSON configuration and opens a pool.
    ///
    /// # Errors
    /// Returns the same errors as [`DbConfig::from_json`] and [`Db::open`].
    pub async fn open_json(json: &str) -> Result<Self, Error> {
        Self::open(&DbConfig::from_json(json)?).await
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
        take_single_row(self.query_ast(query, limit, timeout).await?)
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
                build_ast_fetch_options(self.provider_dialect, query, limit, timeout)?;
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
                build_ast_fetch_options(self.provider_dialect, query, limit, timeout)?;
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
            let _ = (sql, params, timeout);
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
            let _ = (sql, params, limit, timeout);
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
        take_single_row(self.query_ast(query, limit, timeout).await?)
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
        take_single_row(self.query_ast(query, limit, timeout).await?)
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
                build_ast_fetch_options(self.provider_dialect, query, limit, timeout)?;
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
                build_ast_fetch_options(self.provider_dialect, query, limit, timeout)?;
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
            let _ = (sql, params, timeout);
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
            let _ = (sql, params, limit, timeout);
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
