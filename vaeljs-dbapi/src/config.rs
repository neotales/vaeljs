//! Strict JSON configuration.
//!
//! The parser is intentionally conservative: the top-level document must be an
//! object, `driver` must be one of five exact lower-case names, every field is
//! type-checked, out-of-range numbers are rejected, and unknown fields are an
//! error rather than being ignored. Error values contain a fixed description
//! and never echo a configuration value.
//!
//! SQLite is enabled by default (`sqlite`). Network providers (`postgres`,
//! `mysql`, `mariadb`, and `mssql`) are opt-in via Cargo features; when a
//! driver's feature is not enabled, [`crate::Db::open`] parses and validates the
//! configuration and returns [`crate::ErrorKind::DriverUnavailable`] without
//! opening a socket.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value as JsonValue};

use crate::error::Error;

/// Maximum accepted connection pool size.
const MAX_CONNECTIONS: u32 = 1_024;

/// Default SQLite lock wait in milliseconds, matching the provider default.
const DEFAULT_BUSY_TIMEOUT_MS: u64 = 5_000;

/// Default pool size across drivers.
const DEFAULT_MAX_CONNECTIONS: u32 = 5;

/// Default network connect/acquire timeout in milliseconds (15 seconds).
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 15_000;

/// Maximum accepted network connect/acquire timeout in milliseconds (300 seconds).
const MAX_CONNECT_TIMEOUT_MS: u64 = 300_000;

/// A database family understood by the configuration schema.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Driver {
    /// SQLite, the only provider linked by default.
    Sqlite,
    /// PostgreSQL.
    Postgres,
    /// MySQL.
    MySql,
    /// MariaDB (uses the MySQL wire protocol and SQL dialect).
    MariaDb,
    /// Microsoft SQL Server.
    Mssql,
}

impl Driver {
    /// Returns the exact lower-case name used in JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
            Self::MariaDb => "mariadb",
            Self::Mssql => "mssql",
        }
    }

    /// Returns the conventional port for a network driver.
    ///
    /// SQLite has no network port; this returns `None`.
    #[must_use]
    pub const fn default_port(self) -> Option<u16> {
        match self {
            Self::Sqlite => None,
            Self::Postgres => Some(5_432),
            Self::MySql | Self::MariaDb => Some(3_306),
            Self::Mssql => Some(1_433),
        }
    }
}

impl fmt::Display for Driver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A secret string whose `Debug` output is redacted and whose buffer is wiped
/// on drop.
///
/// There is deliberately no `Display`, `Serialize`, or public accessor. A
/// provider in this crate may read the value; callers outside it cannot.
/// Best-effort zeroing wipes the owned byte buffer on `Drop` without adding an
/// external crate dependency.
#[derive(Clone)]
struct Secret(Vec<u8>);

impl Secret {
    fn new(value: String) -> Self {
        Self(value.into_bytes())
    }

    pub(crate) fn expose(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    #[cfg(test)]
    pub(crate) fn as_str_for_test(&self) -> &str {
        self.expose()
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.0);
    }
}

fn zeroize_bytes(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(bytes);
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

/// Configuration for a file-backed SQLite pool.
#[derive(Clone)]
pub struct SqliteConfig {
    database: PathBuf,
    busy_timeout: Duration,
    max_connections: u32,
}

impl SqliteConfig {
    /// Creates configuration with the provider defaults: a five-second lock
    /// wait and five pooled connections.
    #[must_use]
    pub fn new(database: impl Into<PathBuf>) -> Self {
        Self {
            database: database.into(),
            busy_timeout: Duration::from_millis(DEFAULT_BUSY_TIMEOUT_MS),
            max_connections: DEFAULT_MAX_CONNECTIONS,
        }
    }

    /// Replaces the SQLite busy-handler wait bound.
    ///
    /// Zero and values above SQLite's supported millisecond range are rejected
    /// by [`crate::Db::open`].
    #[must_use]
    pub fn with_busy_timeout(mut self, timeout: Duration) -> Self {
        self.busy_timeout = timeout;
        self
    }

    /// Replaces the maximum pooled connection count.
    ///
    /// Zero and values above 1,024 are rejected by [`crate::Db::open`].
    #[must_use]
    pub fn with_max_connections(mut self, count: u32) -> Self {
        self.max_connections = count;
        self
    }

    /// Returns the database path.
    #[must_use]
    pub fn database(&self) -> &Path {
        &self.database
    }

    /// Returns the configured busy-handler wait bound.
    #[must_use]
    pub const fn busy_timeout(&self) -> Duration {
        self.busy_timeout
    }

    /// Returns the configured maximum connection count.
    #[must_use]
    pub const fn max_connections(&self) -> u32 {
        self.max_connections
    }

    pub(crate) fn validate(&self) -> Result<(), Error> {
        let bytes = self.database.as_os_str().as_encoded_bytes();
        if bytes.is_empty() || bytes.contains(&0) {
            return Err(Error::config(
                "database must be a non-empty path without NUL",
            ));
        }
        if bytes.len() >= 5 && bytes[..5].eq_ignore_ascii_case(b"file:") {
            return Err(Error::config(
                "SQLite file: URIs are not permitted; pass a plain file path or :memory:",
            ));
        }
        let is_win_extended = bytes.starts_with(br"\\?\") || bytes.starts_with(b"//?/");
        if !is_win_extended && bytes.contains(&b'?') {
            return Err(Error::config(
                "SQLite URI query strings are not permitted in database paths",
            ));
        }
        let timeout_ms = self.busy_timeout.as_millis();
        if timeout_ms == 0 || timeout_ms > i32::MAX as u128 {
            return Err(Error::config(
                "busy_timeout must be between 1 millisecond and the SQLite maximum",
            ));
        }
        if self.max_connections == 0 || self.max_connections > MAX_CONNECTIONS {
            return Err(Error::config("max_connections must be between 1 and 1024"));
        }
        Ok(())
    }
}

impl fmt::Debug for SqliteConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SqliteConfig")
            .field("database", &"[redacted]")
            .field("busy_timeout", &self.busy_timeout)
            .field("max_connections", &self.max_connections)
            .finish()
    }
}

/// Transport security mode for network database drivers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TlsMode {
    /// Require TLS >= 1.2 with fail-closed certificate chain and hostname verification.
    VerifyFull,
    /// Require TLS encryption without verifying the server certificate chain or hostname.
    ///
    /// Note: PostgreSQL rejects insecure TLS with `InvalidArgument`.
    Insecure,
    /// Connect over plaintext TCP without TLS.
    Plaintext,
}

/// Configuration for a network database driver (`postgres`, `mysql`, `mariadb`,
/// or `mssql`).
///
/// The password is never displayed or exposed by a public accessor.
#[derive(Clone)]
pub struct NetworkConfig {
    host: String,
    port: u16,
    database: String,
    user: String,
    password: Option<Secret>,
    tls_mode: TlsMode,
    ca_file: Option<PathBuf>,
    max_connections: u32,
    connect_timeout: Duration,
}

impl NetworkConfig {
    /// Creates network configuration with safe defaults (`tls: true` /
    /// [`TlsMode::VerifyFull`], `max_connections: 5`, `connect_timeout: 15s`).
    /// The [`DbConfig`] variant supplies the driver; there is no second driver
    /// field that could disagree with it.
    #[must_use]
    pub fn new(
        host: impl Into<String>,
        port: u16,
        database: impl Into<String>,
        user: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            database: database.into(),
            user: user.into(),
            password: None,
            tls_mode: TlsMode::VerifyFull,
            ca_file: None,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            connect_timeout: Duration::from_millis(DEFAULT_CONNECT_TIMEOUT_MS),
        }
    }

    /// Sets the password. Its value is redacted from `Debug`.
    #[must_use]
    pub fn password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(Secret::new(password.into()));
        self
    }

    /// Requests verified TLS (`true` -> [`TlsMode::VerifyFull`]) or disables
    /// transport security (`false` -> [`TlsMode::Plaintext`]).
    #[must_use]
    pub const fn tls(mut self, enabled: bool) -> Self {
        self.tls_mode = if enabled {
            TlsMode::VerifyFull
        } else {
            TlsMode::Plaintext
        };
        self
    }

    /// Sets the explicit transport security mode.
    #[must_use]
    pub const fn with_tls_mode(mut self, mode: TlsMode) -> Self {
        self.tls_mode = mode;
        self
    }

    /// Sets an explicit PEM CA certificate bundle path for [`TlsMode::VerifyFull`].
    #[must_use]
    pub fn with_ca_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.ca_file = Some(path.into());
        self
    }

    /// Replaces the maximum pooled connection count (`1..=1024`).
    #[must_use]
    pub const fn with_max_connections(mut self, count: u32) -> Self {
        self.max_connections = count;
        self
    }

    /// Replaces the connect/acquire timeout (`1ms..=300_000ms`).
    #[must_use]
    pub const fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Returns the host name.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Returns the port.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Returns the database name.
    #[must_use]
    pub fn database(&self) -> &str {
        &self.database
    }

    /// Returns the user name.
    #[must_use]
    pub fn user(&self) -> &str {
        &self.user
    }

    /// Reports whether a password was supplied without returning it.
    #[must_use]
    pub const fn has_password(&self) -> bool {
        self.password.is_some()
    }

    /// Returns whether transport security was requested (`VerifyFull` or `Insecure`).
    #[must_use]
    pub const fn tls_enabled(&self) -> bool {
        !matches!(self.tls_mode, TlsMode::Plaintext)
    }

    /// Returns the configured transport security mode.
    #[must_use]
    pub const fn tls_mode(&self) -> TlsMode {
        self.tls_mode
    }

    /// Returns the configured PEM CA bundle path, if any.
    #[must_use]
    pub fn ca_file(&self) -> Option<&Path> {
        self.ca_file.as_deref()
    }

    /// Returns the configured maximum pooled connection count.
    #[must_use]
    pub const fn max_connections(&self) -> u32 {
        self.max_connections
    }

    /// Returns the configured connect/acquire timeout.
    #[must_use]
    pub const fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    #[cfg(any(
        feature = "postgres",
        feature = "mysql",
        feature = "mariadb",
        feature = "mssql"
    ))]
    pub(crate) fn password_secret(&self) -> Option<&str> {
        self.password.as_ref().map(Secret::expose)
    }

    pub(crate) fn validate(&self) -> Result<(), Error> {
        if !valid_text(&self.host) {
            return Err(Error::config("host must be a non-empty string without NUL"));
        }
        if self.port == 0 {
            return Err(Error::config("port must be between 1 and 65535"));
        }
        if !valid_text(&self.database) {
            return Err(Error::config(
                "database must be a non-empty string without NUL",
            ));
        }
        if !valid_text(&self.user) {
            return Err(Error::config("user must be a non-empty string without NUL"));
        }
        if let Some(password) = &self.password
            && password.expose().contains('\0')
        {
            return Err(Error::config("password must not contain NUL"));
        }
        if let Some(ca_file) = &self.ca_file {
            let bytes = ca_file.as_os_str().as_encoded_bytes();
            if bytes.is_empty() || bytes.contains(&0) {
                return Err(Error::config(
                    "ca_file must be a non-empty path without NUL",
                ));
            }
            if self.tls_mode != TlsMode::VerifyFull {
                return Err(Error::config("ca_file requires verify_full TLS mode"));
            }
        }
        if self.max_connections == 0 || self.max_connections > MAX_CONNECTIONS {
            return Err(Error::config("max_connections must be between 1 and 1024"));
        }
        let timeout_ms = self.connect_timeout.as_millis();
        if timeout_ms == 0 || timeout_ms > u128::from(MAX_CONNECT_TIMEOUT_MS) {
            return Err(Error::config(
                "connect_timeout_ms must be between 1 and 300000",
            ));
        }
        Ok(())
    }
}

impl fmt::Debug for NetworkConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NetworkConfig")
            .field("host", &"[redacted]")
            .field("port", &self.port)
            .field("database", &"[redacted]")
            .field("user", &"[redacted]")
            .field("has_password", &self.has_password())
            .field("tls_mode", &self.tls_mode)
            .field("has_ca_file", &self.ca_file.is_some())
            .field("max_connections", &self.max_connections)
            .field("connect_timeout", &self.connect_timeout)
            .finish()
    }
}

/// Validated configuration for one database.
#[derive(Clone)]
pub enum DbConfig {
    /// File-backed SQLite.
    Sqlite(SqliteConfig),
    /// PostgreSQL.
    Postgres(NetworkConfig),
    /// MySQL.
    MySql(NetworkConfig),
    /// MariaDB.
    MariaDb(NetworkConfig),
    /// Microsoft SQL Server.
    Mssql(NetworkConfig),
}

impl DbConfig {
    /// Creates SQLite configuration.
    #[must_use]
    pub const fn sqlite(config: SqliteConfig) -> Self {
        Self::Sqlite(config)
    }

    /// Creates PostgreSQL configuration.
    #[must_use]
    pub const fn postgres(config: NetworkConfig) -> Self {
        Self::Postgres(config)
    }

    /// Creates MySQL configuration.
    #[must_use]
    pub const fn mysql(config: NetworkConfig) -> Self {
        Self::MySql(config)
    }

    /// Creates MariaDB configuration.
    #[must_use]
    pub const fn mariadb(config: NetworkConfig) -> Self {
        Self::MariaDb(config)
    }

    /// Creates Microsoft SQL Server configuration.
    #[must_use]
    pub const fn mssql(config: NetworkConfig) -> Self {
        Self::Mssql(config)
    }

    /// Returns the configured driver.
    #[must_use]
    pub const fn driver(&self) -> Driver {
        match self {
            Self::Sqlite(_) => Driver::Sqlite,
            Self::Postgres(_) => Driver::Postgres,
            Self::MySql(_) => Driver::MySql,
            Self::MariaDb(_) => Driver::MariaDb,
            Self::Mssql(_) => Driver::Mssql,
        }
    }

    /// Returns the SQLite options, if this is a SQLite configuration.
    #[must_use]
    pub const fn sqlite_options(&self) -> Option<&SqliteConfig> {
        match self {
            Self::Sqlite(config) => Some(config),
            Self::Postgres(_) | Self::MySql(_) | Self::MariaDb(_) | Self::Mssql(_) => None,
        }
    }

    /// Returns the network options, if this is a network configuration.
    #[must_use]
    pub const fn network_options(&self) -> Option<&NetworkConfig> {
        match self {
            Self::Sqlite(_) => None,
            Self::Postgres(config)
            | Self::MySql(config)
            | Self::MariaDb(config)
            | Self::Mssql(config) => Some(config),
        }
    }

    /// Parses a strict JSON configuration document.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Config`] for malformed JSON, a non-object
    /// document, a missing or unknown driver, an unknown field, a wrong field
    /// type, or a value outside its accepted range. The error never contains a
    /// configuration value.
    pub fn from_json(json: &str) -> Result<Self, Error> {
        let value: JsonValue = serde_json::from_str(json)
            .map_err(|_| Error::config("configuration is not valid JSON"))?;
        let object = value
            .as_object()
            .ok_or_else(|| Error::config("configuration must be a JSON object"))?;
        let driver = object
            .get("driver")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| Error::config("configuration requires a string driver"))?;
        let config = match driver {
            "sqlite" => Self::parse_sqlite(object)?,
            "postgres" => Self::parse_network(object, Driver::Postgres)?,
            "mysql" => Self::parse_network(object, Driver::MySql)?,
            "mariadb" => Self::parse_network(object, Driver::MariaDb)?,
            "mssql" => Self::parse_network(object, Driver::Mssql)?,
            _ => return Err(Error::config("driver is not recognized")),
        };
        config.validate()?;
        Ok(config)
    }

    /// Validates this configuration without opening a connection.
    ///
    /// # Errors
    /// Returns [`crate::ErrorKind::Config`] when a value is out of range.
    pub fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Sqlite(config) => config.validate(),
            Self::Postgres(config)
            | Self::MySql(config)
            | Self::MariaDb(config)
            | Self::Mssql(config) => config.validate(),
        }
    }

    fn parse_sqlite(object: &Map<String, JsonValue>) -> Result<Self, Error> {
        ensure_only(
            object,
            &["driver", "database", "busy_timeout_ms", "max_connections"],
        )?;
        let database = required_text(object, "database")?;
        let busy_timeout_ms =
            optional_u64(object, "busy_timeout_ms")?.unwrap_or(DEFAULT_BUSY_TIMEOUT_MS);
        let max_connections =
            optional_u64(object, "max_connections")?.unwrap_or(u64::from(DEFAULT_MAX_CONNECTIONS));
        let max_connections = u32::try_from(max_connections)
            .map_err(|_| Error::config("max_connections must fit in 32 bits"))?;
        Ok(Self::Sqlite(
            SqliteConfig::new(database)
                .with_busy_timeout(Duration::from_millis(busy_timeout_ms))
                .with_max_connections(max_connections),
        ))
    }

    fn parse_network(object: &Map<String, JsonValue>, driver: Driver) -> Result<Self, Error> {
        ensure_only(
            object,
            &[
                "driver",
                "host",
                "port",
                "database",
                "user",
                "password",
                "tls",
                "tls_mode",
                "ca_file",
                "max_connections",
                "connect_timeout_ms",
            ],
        )?;
        let host = required_text(object, "host")?;
        let database = required_text(object, "database")?;
        let user = required_text(object, "user")?;
        let default_port = driver
            .default_port()
            .ok_or_else(|| Error::config("driver has no network port"))?;
        let port = match optional_u64(object, "port")? {
            Some(port) => u16::try_from(port)
                .map_err(|_| Error::config("port must be between 1 and 65535"))?,
            None => default_port,
        };
        let password = match object.get("password") {
            Some(JsonValue::String(value)) => Some(Secret::new(value.clone())),
            Some(_) => return Err(Error::config("password must be a string")),
            None => None,
        };
        let tls_bool = match object.get("tls") {
            Some(JsonValue::Bool(value)) => Some(*value),
            Some(_) => return Err(Error::config("tls must be a boolean")),
            None => None,
        };
        let tls_mode_explicit = match object.get("tls_mode") {
            Some(JsonValue::String(value)) => Some(match value.as_str() {
                "verify_full" => TlsMode::VerifyFull,
                "insecure" => TlsMode::Insecure,
                "plaintext" => TlsMode::Plaintext,
                _ => {
                    return Err(Error::config(
                        "tls_mode must be verify_full, insecure, or plaintext",
                    ));
                }
            }),
            Some(_) => return Err(Error::config("tls_mode must be a string")),
            None => None,
        };
        let tls_mode = match (tls_bool, tls_mode_explicit) {
            (Some(false), Some(TlsMode::VerifyFull | TlsMode::Insecure))
            | (Some(true), Some(TlsMode::Plaintext)) => {
                return Err(Error::config("tls and tls_mode conflict"));
            }
            (_, Some(mode)) => mode,
            (Some(true), None) | (None, None) => TlsMode::VerifyFull,
            (Some(false), None) => TlsMode::Plaintext,
        };
        let ca_file = match object.get("ca_file") {
            Some(JsonValue::String(value)) => Some(PathBuf::from(value)),
            Some(_) => return Err(Error::config("ca_file must be a string")),
            None => None,
        };
        let max_connections =
            optional_u64(object, "max_connections")?.unwrap_or(u64::from(DEFAULT_MAX_CONNECTIONS));
        let max_connections = u32::try_from(max_connections)
            .map_err(|_| Error::config("max_connections must fit in 32 bits"))?;
        let connect_timeout_ms =
            optional_u64(object, "connect_timeout_ms")?.unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS);
        let mut config = NetworkConfig::new(host, port, database, user)
            .with_tls_mode(tls_mode)
            .with_max_connections(max_connections)
            .with_connect_timeout(Duration::from_millis(connect_timeout_ms));
        config.password = password;
        config.ca_file = ca_file;
        let config = match driver {
            Driver::Postgres => Self::Postgres(config),
            Driver::MySql => Self::MySql(config),
            Driver::MariaDb => Self::MariaDb(config),
            Driver::Mssql => Self::Mssql(config),
            Driver::Sqlite => return Err(Error::config("driver has no network port")),
        };
        Ok(config)
    }
}

impl fmt::Debug for DbConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DbConfig")
            .field("driver", &self.driver())
            .finish_non_exhaustive()
    }
}

fn ensure_only(object: &Map<String, JsonValue>, allowed: &[&str]) -> Result<(), Error> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::config("configuration contains an unknown field"));
    }
    Ok(())
}

fn required_text(object: &Map<String, JsonValue>, key: &'static str) -> Result<String, Error> {
    match object.get(key) {
        Some(JsonValue::String(value)) if valid_text(value) => Ok(value.clone()),
        Some(JsonValue::String(_)) | None => Err(Error::config(match key {
            "database" => "database must be a non-empty string without NUL",
            "host" => "host must be a non-empty string without NUL",
            "user" => "user must be a non-empty string without NUL",
            _ => "configuration field must be a non-empty string without NUL",
        })),
        Some(_) => Err(Error::config("configuration field has the wrong type")),
    }
}

fn optional_u64(object: &Map<String, JsonValue>, key: &'static str) -> Result<Option<u64>, Error> {
    match object.get(key) {
        Some(JsonValue::Number(number)) => number
            .as_u64()
            .map(Some)
            .ok_or_else(|| Error::config("configuration number must be an unsigned integer")),
        Some(_) => Err(Error::config("configuration field has the wrong type")),
        None => Ok(None),
    }
}

fn valid_text(value: &str) -> bool {
    !value.is_empty() && !value.contains('\0')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_debug_is_redacted_and_drop_zeroizes_bytes() {
        let secret = Secret::new("hunter2".to_owned());
        assert_eq!(format!("{secret:?}"), "[redacted]");
        assert_eq!(secret.as_str_for_test(), "hunter2");
        assert_eq!(secret.expose(), "hunter2");

        let mut buf = b"hunter2".to_vec();
        zeroize_bytes(&mut buf);
        assert!(buf.iter().all(|&b| b == 0));
    }
}
