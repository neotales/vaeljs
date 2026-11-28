//! Microsoft SQL Server provider backed by `tiberius` (`rustls` + `rustls-webpki-roots`).

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::TryStreamExt as _;
use neotales_dbapi::{
    DbError, DbType, ErrorKind as ProviderErrorKind, Parameter, Row, RowLimit, Value,
};
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, Query, QueryItem};
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt as _};

use crate::Params;
use crate::bind::{CompiledSql, compile_mssql_tds};
use crate::common::{BoundedRows, civil_from_unix_days};
use crate::config::NetworkConfig;
use crate::error::Error;

/// Days between `0001-01-01` and Unix epoch (`1970-01-01`).
const YEAR_1_TO_UNIX_DAYS: i64 = 719_162;

/// Days between `1900-01-01` and Unix epoch (`1970-01-01`).
const YEAR_1900_TO_UNIX_DAYS: i64 = 25_567;

type MssqlTcpClient = Client<Compat<TcpStream>>;

fn normalize_host(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

/// Builds a `tiberius::Config` from a validated [`NetworkConfig`].
///
/// When `tls` is enabled, [`EncryptionLevel::Required`] and `webpki-roots`
/// verification are configured without calling `trust_cert()`, so certificate
/// and hostname verification are fail-closed.
pub(crate) fn build_tiberius_config(config: &NetworkConfig) -> Config {
    let mut cfg = Config::new();
    cfg.host(normalize_host(config.host()));
    cfg.port(config.port());
    cfg.database(config.database());
    cfg.authentication(AuthMethod::sql_server(
        config.user(),
        config.password_secret().unwrap_or(""),
    ));
    if config.tls_enabled() {
        cfg.encryption(EncryptionLevel::Required);
        cfg.trust_webpki_roots();
    } else {
        cfg.encryption(EncryptionLevel::NotSupported);
    }
    cfg.handshake_timeout(Some(config.connect_timeout()));
    cfg
}

async fn connect_client(
    cfg: &Config,
    host: &str,
    port: u16,
    deadline: tokio::time::Instant,
) -> Result<MssqlTcpClient, Error> {
    let connect_host = normalize_host(host);
    let tcp = tokio::time::timeout_at(deadline, TcpStream::connect((connect_host, port)))
        .await
        .map_err(|_| Error::from(DbError::new(ProviderErrorKind::Timeout)))?
        .map_err(map_io_error)?;
    let _ = tcp.set_nodelay(true);
    let client =
        tokio::time::timeout_at(deadline, Client::connect(cfg.clone(), tcp.compat_write()))
            .await
            .map_err(|_| Error::from(DbError::new(ProviderErrorKind::Timeout)))?
            .map_err(map_tiberius_error)?;
    Ok(client)
}

pub(crate) struct MssqlPool {
    config: Arc<Config>,
    host: String,
    port: u16,
    connect_timeout: Duration,
    semaphore: Arc<Semaphore>,
    idle: Arc<Mutex<Vec<MssqlTcpClient>>>,
}

impl MssqlPool {
    pub(crate) async fn connect(config: &NetworkConfig) -> Result<Self, Error> {
        let tiberius_config = build_tiberius_config(config);
        let connect_timeout = config.connect_timeout();
        let deadline = tokio::time::Instant::now() + connect_timeout;
        let initial_client =
            connect_client(&tiberius_config, config.host(), config.port(), deadline).await?;
        let max_connections = usize::try_from(config.max_connections()).unwrap_or(usize::MAX);
        let idle = Arc::new(Mutex::new(vec![initial_client]));
        Ok(Self {
            config: Arc::new(tiberius_config),
            host: config.host().to_owned(),
            port: config.port(),
            connect_timeout,
            semaphore: Arc::new(Semaphore::new(max_connections)),
            idle,
        })
    }

    pub(crate) async fn acquire(&self) -> Result<MssqlConnection, Error> {
        let deadline = tokio::time::Instant::now() + self.connect_timeout;
        let permit = tokio::time::timeout_at(deadline, Arc::clone(&self.semaphore).acquire_owned())
            .await
            .map_err(|_| Error::from(DbError::new(ProviderErrorKind::Timeout)))?
            .map_err(|_| Error::from(DbError::new(ProviderErrorKind::Connection)))?;

        let cached = self.idle.lock().ok().and_then(|mut guard| guard.pop());
        let client = match cached {
            Some(client) => client,
            None => connect_client(&self.config, &self.host, self.port, deadline).await?,
        };
        Ok(MssqlConnection {
            client: Some(client),
            _permit: permit,
            idle: Arc::clone(&self.idle),
        })
    }

    pub(crate) async fn execute(&self, sql: &str, params: &Params) -> Result<u64, Error> {
        let compiled = compile_mssql_tds(sql, params)?;
        let mut conn = self.acquire().await?;
        conn.execute_compiled(&compiled).await
    }

    pub(crate) async fn fetch(
        &self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        let compiled = compile_mssql_tds(sql, params)?;
        let mut conn = self.acquire().await?;
        conn.fetch_compiled(&compiled, limit).await
    }
}

pub(crate) struct MssqlConnection {
    client: Option<MssqlTcpClient>,
    _permit: OwnedSemaphorePermit,
    idle: Arc<Mutex<Vec<MssqlTcpClient>>>,
}

impl Drop for MssqlConnection {
    fn drop(&mut self) {
        if let Some(client) = self.client.take()
            && let Ok(mut guard) = self.idle.lock()
        {
            guard.push(client);
        }
    }
}

impl MssqlConnection {
    pub(crate) async fn execute(&mut self, sql: &str, params: &Params) -> Result<u64, Error> {
        let compiled = compile_mssql_tds(sql, params)?;
        self.execute_compiled(&compiled).await
    }

    pub(crate) async fn fetch(
        &mut self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        let compiled = compile_mssql_tds(sql, params)?;
        self.fetch_compiled(&compiled, limit).await
    }

    async fn execute_compiled(&mut self, compiled: &CompiledSql) -> Result<u64, Error> {
        // Take the client before awaiting so any error OR future cancellation
        // discards the connection instead of returning it to the idle pool.
        let mut client = self
            .client
            .take()
            .ok_or_else(|| Error::from(DbError::new(ProviderErrorKind::Connection)))?;
        let total = execute_on_client(&mut client, compiled).await?;
        self.client = Some(client);
        Ok(total)
    }

    async fn fetch_compiled(
        &mut self,
        compiled: &CompiledSql,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        let mut client = self
            .client
            .take()
            .ok_or_else(|| Error::from(DbError::new(ProviderErrorKind::Connection)))?;
        let rows = fetch_on_client(&mut client, compiled, limit).await?;
        self.client = Some(client);
        Ok(rows)
    }

    pub(crate) async fn begin(&mut self) -> Result<MssqlTransaction<'_>, Error> {
        let mut client = self
            .client
            .take()
            .ok_or_else(|| Error::from(DbError::new(ProviderErrorKind::Connection)))?;
        run_simple_statement(&mut client, "BEGIN TRANSACTION").await?;
        Ok(MssqlTransaction {
            conn: self,
            client: Some(client),
            poisoned: false,
        })
    }
}

pub(crate) struct MssqlTransaction<'a> {
    conn: &'a mut MssqlConnection,
    client: Option<MssqlTcpClient>,
    poisoned: bool,
}

impl MssqlTransaction<'_> {
    pub(crate) async fn execute(&mut self, sql: &str, params: &Params) -> Result<u64, Error> {
        let compiled = compile_mssql_tds(sql, params)?;
        if self.poisoned {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        }
        let Some(mut client) = self.client.take() else {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        };
        match execute_on_client(&mut client, &compiled).await {
            Ok(total) => {
                self.client = Some(client);
                Ok(total)
            }
            Err(err) => {
                self.poisoned = true;
                Err(err)
            }
        }
    }

    pub(crate) async fn fetch(
        &mut self,
        sql: &str,
        params: &Params,
        limit: RowLimit,
    ) -> Result<Vec<Row>, Error> {
        let compiled = compile_mssql_tds(sql, params)?;
        if self.poisoned {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        }
        let Some(mut client) = self.client.take() else {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        };
        match fetch_on_client(&mut client, &compiled, limit).await {
            Ok(rows) => {
                self.client = Some(client);
                Ok(rows)
            }
            Err(err) => {
                self.poisoned = true;
                Err(err)
            }
        }
    }

    pub(crate) async fn commit(mut self) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        }
        let Some(mut client) = self.client.take() else {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        };
        run_simple_statement(&mut client, "COMMIT TRANSACTION").await?;
        self.conn.client = Some(client);
        Ok(())
    }

    pub(crate) async fn rollback(mut self) -> Result<(), Error> {
        let Some(mut client) = self.client.take() else {
            return Err(Error::from(DbError::new(ProviderErrorKind::Connection)));
        };
        run_simple_statement(&mut client, "ROLLBACK TRANSACTION").await?;
        self.conn.client = Some(client);
        Ok(())
    }
}

fn build_query<'q>(sql: &'q str, params: &'q [Parameter]) -> Query<'q> {
    let mut query = Query::new(sql);
    for param in params {
        match param.value() {
            Value::Null(DbType::Bool) => query.bind(ColumnData::Bit(None)),
            Value::Null(DbType::I64) => query.bind(ColumnData::I64(None)),
            Value::Null(DbType::F64) => query.bind(ColumnData::F64(None)),
            Value::Null(DbType::Text) => query.bind(ColumnData::String(None)),
            Value::Null(DbType::Bytes) => query.bind(ColumnData::Binary(None)),
            Value::Bool(v) => query.bind(*v),
            Value::I64(v) => query.bind(*v),
            Value::F64(v) => query.bind(*v),
            Value::Text(v) => query.bind(v.as_str()),
            Value::Bytes(v) => query.bind(v.as_slice()),
        }
    }
    query
}

async fn run_simple_statement(client: &mut MssqlTcpClient, sql: &str) -> Result<(), Error> {
    let mut stream = client.simple_query(sql).await.map_err(map_tiberius_error)?;
    while stream
        .try_next()
        .await
        .map_err(map_tiberius_error)?
        .is_some()
    {}
    Ok(())
}

async fn execute_on_client(
    client: &mut MssqlTcpClient,
    compiled: &CompiledSql,
) -> Result<u64, Error> {
    let query = build_query(compiled.sql(), compiled.parameters());
    let result = query.execute(client).await.map_err(map_tiberius_error)?;
    Ok(result.total())
}

async fn fetch_on_client(
    client: &mut MssqlTcpClient,
    compiled: &CompiledSql,
    limit: RowLimit,
) -> Result<Vec<Row>, Error> {
    let query = build_query(compiled.sql(), compiled.parameters());
    let mut stream = query.query(client).await.map_err(map_tiberius_error)?;
    let mut collector = BoundedRows::new(limit);
    while let Some(item) = stream.try_next().await.map_err(map_tiberius_error)? {
        match item {
            QueryItem::Metadata(meta) => {
                if meta.result_index() >= limit.max_sets() {
                    return Err(Error::from(DbError::new(ProviderErrorKind::Overflow)));
                }
            }
            QueryItem::Row(tds_row) => {
                let row = decode_tiberius_row(tds_row).map_err(Error::from)?;
                collector.push(row).map_err(Error::from)?;
            }
        }
    }
    Ok(collector.into_vec())
}

fn decode_tiberius_row(tds_row: tiberius::Row) -> Result<Row, DbError> {
    let names: Vec<String> = tds_row
        .columns()
        .iter()
        .map(|col| col.name().to_owned())
        .collect();
    let mut cells = Vec::with_capacity(names.len());
    for (name, data) in names.into_iter().zip(tds_row) {
        let value = decode_column_data(data)?;
        cells.push((name, value));
    }
    Row::new(cells)
}

fn decode_column_data(data: ColumnData<'static>) -> Result<Value, DbError> {
    match data {
        ColumnData::Bit(Some(b)) => Ok(Value::Bool(b)),
        ColumnData::Bit(None) => Ok(Value::Null(DbType::Bool)),
        ColumnData::U8(Some(v)) => Ok(Value::I64(i64::from(v))),
        ColumnData::I16(Some(v)) => Ok(Value::I64(i64::from(v))),
        ColumnData::I32(Some(v)) => Ok(Value::I64(i64::from(v))),
        ColumnData::I64(Some(v)) => Ok(Value::I64(v)),
        ColumnData::U8(None)
        | ColumnData::I16(None)
        | ColumnData::I32(None)
        | ColumnData::I64(None) => Ok(Value::Null(DbType::I64)),
        ColumnData::F32(Some(v)) => {
            let f = f64::from(v);
            if !f.is_finite() {
                return Err(DbError::new(ProviderErrorKind::Decode));
            }
            Ok(Value::F64(f))
        }
        ColumnData::F64(Some(v)) => {
            if !v.is_finite() {
                return Err(DbError::new(ProviderErrorKind::Decode));
            }
            Ok(Value::F64(v))
        }
        ColumnData::F32(None) | ColumnData::F64(None) => Ok(Value::Null(DbType::F64)),
        ColumnData::String(Some(s)) => Ok(Value::Text(s.into_owned())),
        ColumnData::String(None) => Ok(Value::Null(DbType::Text)),
        ColumnData::Binary(Some(b)) => Ok(Value::Bytes(b.into_owned())),
        ColumnData::Binary(None) => Ok(Value::Null(DbType::Bytes)),
        ColumnData::Guid(Some(u)) => Ok(Value::Text(u.to_string())),
        ColumnData::Numeric(Some(n)) => Ok(Value::Text(n.to_string())),
        ColumnData::Xml(Some(x)) => Ok(Value::Text(x.into_owned().into_string())),
        ColumnData::Date(Some(d)) => {
            format_tds_date(i64::from(d.days()) - YEAR_1_TO_UNIX_DAYS).map(Value::Text)
        }
        ColumnData::Time(Some(t)) => Ok(Value::Text(format_tds_time(t.increments(), t.scale()))),
        ColumnData::DateTime(Some(dt)) => {
            let unix_days = i64::from(dt.days()) - YEAR_1900_TO_UNIX_DAYS;
            let date = format_tds_date(unix_days)?;
            let total_nanos = u64::from(dt.seconds_fragments()) * 1_000_000_000 / 300;
            Ok(Value::Text(format!(
                "{date}T{}",
                format_nanos_hms(total_nanos)
            )))
        }
        ColumnData::SmallDateTime(Some(dt)) => {
            let unix_days = i64::from(dt.days()) - YEAR_1900_TO_UNIX_DAYS;
            let date = format_tds_date(unix_days)?;
            let total_secs = u64::from(dt.seconds_fragments()) * 60;
            let hour = total_secs / 3_600;
            let minute = (total_secs % 3_600) / 60;
            let second = total_secs % 60;
            Ok(Value::Text(format!(
                "{date}T{hour:02}:{minute:02}:{second:02}"
            )))
        }
        ColumnData::DateTime2(Some(dt)) => {
            let unix_days = i64::from(dt.date().days()) - YEAR_1_TO_UNIX_DAYS;
            let date = format_tds_date(unix_days)?;
            let time = format_tds_time(dt.time().increments(), dt.time().scale());
            Ok(Value::Text(format!("{date}T{time}")))
        }
        ColumnData::DateTimeOffset(Some(dto)) => {
            let dt = dto.datetime2();
            let unix_days = i64::from(dt.date().days()) - YEAR_1_TO_UNIX_DAYS;
            let date = format_tds_date(unix_days)?;
            let time = format_tds_time(dt.time().increments(), dt.time().scale());
            let offset = dto.offset();
            let sign = if offset < 0 { '-' } else { '+' };
            let abs = offset.unsigned_abs();
            let oh = abs / 60;
            let om = abs % 60;
            Ok(Value::Text(format!("{date}T{time}{sign}{oh:02}:{om:02}")))
        }
        ColumnData::Guid(None)
        | ColumnData::Numeric(None)
        | ColumnData::Xml(None)
        | ColumnData::Date(None)
        | ColumnData::Time(None)
        | ColumnData::DateTime(None)
        | ColumnData::SmallDateTime(None)
        | ColumnData::DateTime2(None)
        | ColumnData::DateTimeOffset(None) => Ok(Value::Null(DbType::Text)),
    }
}

fn format_tds_date(unix_days: i64) -> Result<String, DbError> {
    let (year, month, day) =
        civil_from_unix_days(unix_days).ok_or_else(|| DbError::new(ProviderErrorKind::Decode))?;
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

fn format_tds_time(increments: u64, scale: u8) -> String {
    let pow = 9u32.saturating_sub(u32::from(scale));
    let total_nanos = increments.saturating_mul(10u64.saturating_pow(pow));
    format_nanos_hms(total_nanos)
}

fn format_nanos_hms(total_nanos: u64) -> String {
    let total_secs = total_nanos / 1_000_000_000;
    let nanos = total_nanos % 1_000_000_000;
    let hour = total_secs / 3_600;
    let minute = (total_secs % 3_600) / 60;
    let second = total_secs % 60;
    let mut out = format!("{hour:02}:{minute:02}:{second:02}");
    if nanos != 0 {
        let _ = write!(out, ".{nanos:09}");
        while out.ends_with('0') {
            out.pop();
        }
    }
    out
}

pub(crate) fn classify_mssql_code(code: u32) -> ProviderErrorKind {
    match code {
        515 | 547 | 2601 | 2627 => ProviderErrorKind::Constraint,
        1205 | 1222 => ProviderErrorKind::Busy,
        102 | 156 | 207 | 208 | 245 | 8114 | 8152 => ProviderErrorKind::InvalidArgument,
        _ => ProviderErrorKind::Connection,
    }
}

fn map_io_error(error: std::io::Error) -> Error {
    let kind = if error.kind() == std::io::ErrorKind::TimedOut {
        ProviderErrorKind::Timeout
    } else {
        ProviderErrorKind::Connection
    };
    Error::from(DbError::new(kind))
}

fn map_tiberius_error(error: tiberius::error::Error) -> Error {
    let kind = match error {
        tiberius::error::Error::Server(token_err) => classify_mssql_code(token_err.code()),
        tiberius::error::Error::Io {
            kind: std::io::ErrorKind::TimedOut,
            ..
        } => ProviderErrorKind::Timeout,
        tiberius::error::Error::Conversion(_)
        | tiberius::error::Error::Utf8
        | tiberius::error::Error::Utf16
        | tiberius::error::Error::ParseInt(_)
        | tiberius::error::Error::Encoding(_) => ProviderErrorKind::Decode,
        tiberius::error::Error::BulkInput(_) => ProviderErrorKind::InvalidArgument,
        _ => ProviderErrorKind::Connection,
    };
    Error::from(DbError::new(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_enabled_sets_required_and_fail_closed_trust() {
        let secure = NetworkConfig::new("mssql.example", 1433, "app", "sa")
            .password("secret-pass")
            .tls(true);
        let cfg = build_tiberius_config(&secure);
        let debug = format!("{cfg:?}");
        assert!(debug.contains("Required"), "{debug}");
        assert!(debug.contains("WebpkiRoots"), "{debug}");
        assert!(debug.contains("bypass: false"), "{debug}");

        let plain = NetworkConfig::new("mssql.example", 1433, "app", "sa").tls(false);
        let plain_cfg = build_tiberius_config(&plain);
        let plain_debug = format!("{plain_cfg:?}");
        assert!(plain_debug.contains("NotSupported"), "{plain_debug}");
    }

    #[test]
    fn mssql_error_code_classification_covers_core_categories() {
        assert_eq!(classify_mssql_code(2627), ProviderErrorKind::Constraint);
        assert_eq!(classify_mssql_code(2601), ProviderErrorKind::Constraint);
        assert_eq!(classify_mssql_code(547), ProviderErrorKind::Constraint);
        assert_eq!(classify_mssql_code(1205), ProviderErrorKind::Busy);
        assert_eq!(classify_mssql_code(1222), ProviderErrorKind::Busy);
        assert_eq!(classify_mssql_code(102), ProviderErrorKind::InvalidArgument);
        assert_eq!(classify_mssql_code(18456), ProviderErrorKind::Connection);
    }

    #[test]
    fn tds_dates_format_to_iso_strings() {
        assert_eq!(format_tds_date(0).unwrap(), "1970-01-01");
        assert_eq!(format_tds_date(-YEAR_1_TO_UNIX_DAYS).unwrap(), "0001-01-01");
        assert_eq!(
            format_tds_date(-YEAR_1900_TO_UNIX_DAYS).unwrap(),
            "1900-01-01"
        );
    }

    #[test]
    fn normalize_host_unbrackets_ipv6_literals() {
        assert_eq!(normalize_host("::1"), "::1");
        assert_eq!(normalize_host("[::1]"), "::1");
        assert_eq!(normalize_host("db.example"), "db.example");
    }
}
