//! MySQL & MariaDB provider backed by `sqlx` (`mysql` + `runtime-tokio` + `tls-rustls-ring`).

use futures_util::StreamExt as _;
use neotales_dbapi::{
    DbError, DbType, ErrorKind as ProviderErrorKind, Parameter, Row, RowLimit, Value,
};
use sqlx::mysql::types::MySqlTime;
use sqlx::mysql::{
    MySqlArguments, MySqlConnectOptions, MySqlPool, MySqlPoolOptions, MySqlRow, MySqlSslMode,
};
use sqlx::pool::PoolConnection;
use sqlx::{Column as _, Row as _, TypeInfo as _, ValueRef as _};

use crate::bind::CompiledSql;
use crate::common::{BoundedRows, map_sqlx_common_error};
use crate::config::NetworkConfig;
use crate::error::Error;

/// Builds `MySqlConnectOptions` from a validated [`NetworkConfig`].
///
/// When `tls` is enabled, [`MySqlSslMode::VerifyIdentity`] is enforced so
/// server certificates and hostnames are verified fail-closed via `rustls` and
/// `webpki-roots`.
pub(crate) fn build_connect_options(config: &NetworkConfig) -> MySqlConnectOptions {
    let ssl_mode = if config.tls_enabled() {
        MySqlSslMode::VerifyIdentity
    } else {
        MySqlSslMode::Disabled
    };
    let mut options = MySqlConnectOptions::new()
        .host(config.host())
        .port(config.port())
        .database(config.database())
        .username(config.user())
        .ssl_mode(ssl_mode);
    if let Some(password) = config.password_secret() {
        options = options.password(password);
    }
    options
}

pub(crate) struct MySqlBackendPool {
    pool: MySqlPool,
}

impl MySqlBackendPool {
    pub(crate) async fn connect(config: &NetworkConfig) -> Result<Self, Error> {
        let options = build_connect_options(config);
        let pool = MySqlPoolOptions::new()
            .max_connections(config.max_connections())
            .acquire_timeout(config.connect_timeout())
            .connect_with(options)
            .await
            .map_err(map_error)?;
        Ok(Self { pool })
    }

    pub(crate) async fn execute(&self, compiled: &CompiledSql) -> Result<u64, Error> {
        execute_on(&self.pool, compiled).await
    }

    pub(crate) async fn fetch(
        &self,
        compiled: &CompiledSql,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        fetch_on(&self.pool, compiled, limit).await
    }

    pub(crate) async fn acquire(&self) -> Result<MySqlConnection, Error> {
        let conn = self.pool.acquire().await.map_err(map_error)?;
        Ok(MySqlConnection { conn: Some(conn) })
    }
}

pub(crate) struct MySqlConnection {
    conn: Option<PoolConnection<sqlx::MySql>>,
}

impl MySqlConnection {
    fn conn_mut(&mut self) -> Result<&mut PoolConnection<sqlx::MySql>, Error> {
        self.conn
            .as_mut()
            .ok_or_else(|| Error::from(DbError::new(ProviderErrorKind::Connection)))
    }

    fn invalidate(&mut self) {
        if let Some(mut conn) = self.conn.take() {
            conn.close_on_drop();
        }
    }

    pub(crate) async fn execute(&mut self, compiled: &CompiledSql) -> Result<u64, Error> {
        let result = {
            let conn = self.conn_mut()?;
            execute_on(&mut **conn, compiled).await
        };
        if result.is_err() {
            self.invalidate();
        }
        result
    }

    pub(crate) async fn fetch(
        &mut self,
        compiled: &CompiledSql,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        let result = {
            let conn = self.conn_mut()?;
            fetch_on(&mut **conn, compiled, limit).await
        };
        if result.is_err() {
            self.invalidate();
        }
        result
    }

    pub(crate) async fn begin(&mut self) -> Result<MySqlTransaction<'_>, Error> {
        {
            let conn = self.conn_mut()?;
            if let Err(err) = sqlx::Executor::execute(&mut **conn, sqlx::query("BEGIN")).await {
                self.invalidate();
                return Err(map_error(err));
            }
        }
        Ok(MySqlTransaction {
            conn: Some(self),
            poisoned: false,
        })
    }
}

pub(crate) struct MySqlTransaction<'a> {
    conn: Option<&'a mut MySqlConnection>,
    poisoned: bool,
}

impl Drop for MySqlTransaction<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            conn.invalidate();
        }
    }
}

impl MySqlTransaction<'_> {
    pub(crate) async fn execute(&mut self, compiled: &CompiledSql) -> Result<u64, Error> {
        if self.poisoned {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        }
        let Some(conn) = self.conn.as_mut() else {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        };
        let res = conn.execute(compiled).await;
        if res.is_err() {
            self.poisoned = true;
        }
        res
    }

    pub(crate) async fn fetch(
        &mut self,
        compiled: &CompiledSql,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        if self.poisoned {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        }
        let Some(conn) = self.conn.as_mut() else {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        };
        let res = conn.fetch(compiled, limit).await;
        if res.is_err() {
            self.poisoned = true;
        }
        res
    }

    pub(crate) async fn commit(mut self) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        }
        let Some(conn) = self.conn.take() else {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        };
        let mysql_conn = conn.conn_mut()?;
        if let Err(err) = sqlx::Executor::execute(&mut **mysql_conn, sqlx::query("COMMIT")).await {
            conn.invalidate();
            return Err(map_error(err));
        }
        Ok(())
    }

    pub(crate) async fn rollback(mut self) -> Result<(), Error> {
        let Some(conn) = self.conn.take() else {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        };
        let mysql_conn = conn.conn_mut()?;
        if let Err(err) = sqlx::Executor::execute(&mut **mysql_conn, sqlx::query("ROLLBACK")).await
        {
            conn.invalidate();
            return Err(map_error(err));
        }
        Ok(())
    }
}

fn bind_parameters<'q>(
    mut query: sqlx::query::Query<'q, sqlx::MySql, MySqlArguments>,
    params: &'q [Parameter],
) -> sqlx::query::Query<'q, sqlx::MySql, MySqlArguments> {
    for param in params {
        query = match param.value() {
            Value::Null(DbType::Bool) => query.bind(None::<bool>),
            Value::Null(DbType::I64) => query.bind(None::<i64>),
            Value::Null(DbType::F64) => query.bind(None::<f64>),
            Value::Null(DbType::Text) => query.bind(None::<&str>),
            Value::Null(DbType::Bytes) => query.bind(None::<&[u8]>),
            Value::Bool(v) => query.bind(*v),
            Value::I64(v) => query.bind(*v),
            Value::F64(v) => query.bind(*v),
            Value::Text(v) => query.bind(v.as_str()),
            Value::Bytes(v) => query.bind(v.as_slice()),
        };
    }
    query
}

async fn execute_on<'e, E>(executor: E, compiled: &'e CompiledSql) -> Result<u64, Error>
where
    E: sqlx::Executor<'e, Database = sqlx::MySql>,
{
    let query = bind_parameters(
        sqlx::query::<sqlx::MySql>(sqlx::AssertSqlSafe(compiled.sql())),
        compiled.parameters(),
    );
    let done = executor.execute(query).await.map_err(map_error)?;
    Ok(done.rows_affected())
}

async fn fetch_on<'e, E>(
    executor: E,
    compiled: &'e CompiledSql,
    limit: RowLimit,
) -> Result<Vec<Row>, Error>
where
    E: sqlx::Executor<'e, Database = sqlx::MySql>,
{
    let query = bind_parameters(
        sqlx::query::<sqlx::MySql>(sqlx::AssertSqlSafe(compiled.sql())),
        compiled.parameters(),
    );
    let mut stream = query.fetch(executor);
    let mut collector = BoundedRows::new(limit);
    while let Some(item) = stream.next().await {
        let mysql_row = item.map_err(map_error)?;
        let row = decode_mysql_row(&mysql_row).map_err(Error::from)?;
        collector.push(row).map_err(Error::from)?;
    }
    Ok(collector.into_vec())
}

fn decode_mysql_row(mysql_row: &MySqlRow) -> Result<Row, DbError> {
    let columns = mysql_row.columns();
    let mut cells = Vec::with_capacity(columns.len());
    for (idx, col) in columns.iter().enumerate() {
        let value = decode_mysql_cell(mysql_row, idx, col.type_info().name())?;
        cells.push((col.name().to_owned(), value));
    }
    Row::new(cells)
}

fn null_type_for_mysql(type_name: &str) -> DbType {
    match type_name {
        "BOOLEAN" => DbType::Bool,
        "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "BIGINT" | "TINYINT UNSIGNED"
        | "SMALLINT UNSIGNED" | "MEDIUMINT UNSIGNED" | "INT UNSIGNED" | "BIGINT UNSIGNED"
        | "YEAR" | "BIT" => DbType::I64,
        "FLOAT" | "DOUBLE" => DbType::F64,
        "BINARY" | "VARBINARY" | "TINYBLOB" | "BLOB" | "MEDIUMBLOB" | "LONGBLOB" | "GEOMETRY" => {
            DbType::Bytes
        }
        _ => DbType::Text,
    }
}

fn decode_mysql_cell(mysql_row: &MySqlRow, idx: usize, type_name: &str) -> Result<Value, DbError> {
    let raw = mysql_row.try_get_raw(idx).map_err(map_sqlx_to_db_error)?;
    if raw.is_null() {
        return Ok(Value::Null(null_type_for_mysql(type_name)));
    }

    match type_name {
        "BOOLEAN" => mysql_row
            .try_get::<bool, usize>(idx)
            .map(Value::Bool)
            .map_err(map_sqlx_to_db_error),
        "TINYINT" | "SMALLINT" | "MEDIUMINT" | "INT" | "BIGINT" | "YEAR" => mysql_row
            .try_get::<i64, usize>(idx)
            .map(Value::I64)
            .map_err(map_sqlx_to_db_error),
        "TINYINT UNSIGNED" | "SMALLINT UNSIGNED" | "MEDIUMINT UNSIGNED" | "INT UNSIGNED"
        | "BIGINT UNSIGNED" | "BIT" => {
            let value: u64 = mysql_row.try_get(idx).map_err(map_sqlx_to_db_error)?;
            i64::try_from(value)
                .map(Value::I64)
                .map_err(|_| DbError::new(ProviderErrorKind::Overflow))
        }
        "FLOAT" => {
            let v: f32 = mysql_row.try_get(idx).map_err(map_sqlx_to_db_error)?;
            let f = f64::from(v);
            if !f.is_finite() {
                return Err(DbError::new(ProviderErrorKind::Decode));
            }
            Ok(Value::F64(f))
        }
        "DOUBLE" => {
            let v: f64 = mysql_row.try_get(idx).map_err(map_sqlx_to_db_error)?;
            if !v.is_finite() {
                return Err(DbError::new(ProviderErrorKind::Decode));
            }
            Ok(Value::F64(v))
        }
        "BINARY" | "VARBINARY" | "TINYBLOB" | "BLOB" | "MEDIUMBLOB" | "LONGBLOB" | "GEOMETRY" => {
            mysql_row
                .try_get_unchecked::<Vec<u8>, usize>(idx)
                .map(Value::Bytes)
                .map_err(map_sqlx_to_db_error)
        }
        "CHAR" | "VARCHAR" | "TINYTEXT" | "TEXT" | "MEDIUMTEXT" | "LONGTEXT" | "ENUM" | "SET"
        | "JSON" | "DECIMAL" => mysql_row
            .try_get_unchecked::<String, usize>(idx)
            .map(Value::Text)
            .map_err(map_sqlx_to_db_error),
        "TIME" => mysql_row
            .try_get::<MySqlTime, usize>(idx)
            .map(|t| Value::Text(t.to_string()))
            .map_err(map_sqlx_to_db_error),
        "DATE" | "DATETIME" | "TIMESTAMP" => {
            let bytes = mysql_row
                .try_get_unchecked::<Vec<u8>, usize>(idx)
                .map_err(map_sqlx_to_db_error)?;
            if let Some(&len) = bytes.first()
                && matches!(len, 0 | 4 | 7 | 11)
                && bytes.len() == 1 + usize::from(len)
            {
                decode_mysql_binary_datetime(&bytes, type_name == "DATE")
            } else {
                let text = String::from_utf8(bytes)
                    .map_err(|_| DbError::new(ProviderErrorKind::Decode))?;
                Ok(Value::Text(text))
            }
        }
        _ => mysql_row
            .try_get_unchecked::<String, usize>(idx)
            .map(Value::Text)
            .or_else(|_| {
                mysql_row
                    .try_get_unchecked::<Vec<u8>, usize>(idx)
                    .map(Value::Bytes)
            })
            .map_err(map_sqlx_to_db_error),
    }
}

fn decode_mysql_binary_datetime(bytes: &[u8], date_only: bool) -> Result<Value, DbError> {
    let Some((&len, body)) = bytes.split_first() else {
        return Err(DbError::new(ProviderErrorKind::Decode));
    };
    if len == 0 {
        return Ok(Value::Null(DbType::Text));
    }
    if usize::from(len) != body.len() || body.len() < 4 {
        return Err(DbError::new(ProviderErrorKind::Decode));
    }
    let year = u16::from_le_bytes([body[0], body[1]]);
    let month = body[2];
    let day = body[3];
    if date_only || len == 4 {
        return Ok(Value::Text(format!("{year:04}-{month:02}-{day:02}")));
    }
    if body.len() < 7 {
        return Err(DbError::new(ProviderErrorKind::Decode));
    }
    let hour = body[4];
    let minute = body[5];
    let second = body[6];
    if len == 7 {
        return Ok(Value::Text(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}"
        )));
    }
    if body.len() < 11 {
        return Err(DbError::new(ProviderErrorKind::Decode));
    }
    let micros = u32::from_le_bytes([body[7], body[8], body[9], body[10]]);
    if micros == 0 {
        Ok(Value::Text(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}"
        )))
    } else {
        Ok(Value::Text(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}"
        )))
    }
}

pub(crate) fn classify_mysql_code(code: u32) -> ProviderErrorKind {
    match code {
        1048 | 1062 | 1216 | 1217 | 1451 | 1452 | 3819 | 4025 => ProviderErrorKind::Constraint,
        1205 | 1213 => ProviderErrorKind::Busy,
        1317 | 1969 | 3024 => ProviderErrorKind::Timeout,
        1054 | 1064 | 1146 | 1264 | 1265 | 1292 | 1366 | 1406 => ProviderErrorKind::InvalidArgument,
        1040 | 1042..=1045 | 2002..=2014 => ProviderErrorKind::Connection,
        _ => ProviderErrorKind::Connection,
    }
}

fn map_sqlx_to_db_error(error: sqlx::Error) -> DbError {
    let kind = match &error {
        sqlx::Error::Database(database) => {
            let base = map_sqlx_common_error(&error);
            if base == ProviderErrorKind::Constraint {
                ProviderErrorKind::Constraint
            } else if let Some(code) = database.code().and_then(|c| c.parse::<u32>().ok()) {
                classify_mysql_code(code)
            } else {
                ProviderErrorKind::Connection
            }
        }
        _ => map_sqlx_common_error(&error),
    };
    DbError::new(kind)
}

fn map_error(error: sqlx::Error) -> Error {
    Error::from(map_sqlx_to_db_error(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_enabled_sets_verify_identity_and_disabled_sets_disabled() {
        let secure = NetworkConfig::new("mysql.example", 3306, "app", "user")
            .password("secret-pass")
            .tls(true);
        assert!(matches!(
            build_connect_options(&secure).get_ssl_mode(),
            MySqlSslMode::VerifyIdentity
        ));

        let plain = NetworkConfig::new("mysql.example", 3306, "app", "user").tls(false);
        assert!(matches!(
            build_connect_options(&plain).get_ssl_mode(),
            MySqlSslMode::Disabled
        ));
    }

    #[test]
    fn mysql_error_code_classification_covers_core_categories() {
        assert_eq!(classify_mysql_code(1062), ProviderErrorKind::Constraint);
        assert_eq!(classify_mysql_code(1451), ProviderErrorKind::Constraint);
        assert_eq!(classify_mysql_code(1452), ProviderErrorKind::Constraint);
        assert_eq!(classify_mysql_code(1205), ProviderErrorKind::Busy);
        assert_eq!(classify_mysql_code(1213), ProviderErrorKind::Busy);
        assert_eq!(classify_mysql_code(3024), ProviderErrorKind::Timeout);
        assert_eq!(
            classify_mysql_code(1064),
            ProviderErrorKind::InvalidArgument
        );
        assert_eq!(classify_mysql_code(2006), ProviderErrorKind::Connection);
    }
}
