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
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value as JsonValue};

use crate::error::Error;

/// Maximum accepted connection pool size.
const MAX_CONNECTIONS: u32 = 1_024;

/// Default SQLite lock wait in milliseconds, matching the provider default.
const DEFAULT_BUSY_TIMEOUT_MS: u64 = 5_000;

/// Default pool size across drivers.
const DEFAULT_MAX_CONNECTIONS: u32 = 5;

/// Maximum number of driver-specific `options` entries accepted on any
/// built-in driver configuration. Options may carry credentials, so the
/// bound also caps how much secret material a configuration can transport.
const MAX_DRIVER_OPTIONS_KEYS: usize = 64;

/// Maximum serialized size (16 KiB) of a driver-specific `options` object.
const MAX_DRIVER_OPTIONS_BYTES: usize = 16 * 1024;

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

/// Driver-specific `options` object. Option values may carry credentials,
/// so the map is held behind an `Arc` and every string value is
/// best-effort zeroized when the last owning configuration handle drops
/// (the shared map is only wiped once it is uniquely owned again).
#[derive(Clone)]
struct OptionsMap(Arc<Map<String, JsonValue>>);

impl OptionsMap {
    fn new(map: Map<String, JsonValue>) -> Self {
        Self(Arc::new(map))
    }

    fn as_map(&self) -> &Map<String, JsonValue> {
        &self.0
    }
}

impl Drop for OptionsMap {
    fn drop(&mut self) {
        if let Some(map) = Arc::get_mut(&mut self.0) {
            for value in map.values_mut() {
                zeroize_json_value(value);
            }
        }
    }
}

/// Best-effort zeroization of every string inside one options value:
/// the buffer is overwritten with same-length `0`s, cleared, and shrunk
/// before the owning allocation is released.
fn zeroize_json_value(value: &mut JsonValue) {
    match value {
        JsonValue::String(text) => {
            // Wipe the actual original backing buffer in place (via
            // `zeroize_bytes`) before releasing it: assigning a fresh
            // same-length string would leave the secret bytes in the
            // freed allocation untouched.
            let mut bytes = std::mem::take(text).into_bytes();
            zeroize_bytes(&mut bytes);
            drop(bytes);
        }
        JsonValue::Array(items) => {
            for item in items {
                zeroize_json_value(item);
            }
        }
        JsonValue::Object(object) => {
            for item in object.values_mut() {
                zeroize_json_value(item);
            }
        }
        _ => {}
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

/// Parsed driver-specific SQLite `options` applied as connection pragmas.
///
/// Every value comes from a fixed allowlist validated in
/// `SqliteConfig::apply_options`; the string fields are therefore always
/// one of the documented literals and can be interpolated into a
/// `PRAGMA` statement without injection risk.
#[derive(Clone, Debug, Default)]
pub struct SqlitePragmas {
    journal_mode: Option<String>,
    foreign_keys: Option<bool>,
    synchronous: Option<String>,
    cache_size: Option<i64>,
}

impl SqlitePragmas {
    /// Requested SQLite journal mode (`WAL`, `DELETE`, `TRUNCATE`,
    /// `PERSIST`, `MEMORY`, or `OFF`), if supplied via `options`.
    #[must_use]
    pub fn journal_mode(&self) -> Option<&str> {
        self.journal_mode.as_deref()
    }

    /// Requested `foreign_keys` pragma state, if supplied via `options`.
    #[must_use]
    pub const fn foreign_keys(&self) -> Option<bool> {
        self.foreign_keys
    }

    /// Requested SQLite `synchronous` level (`OFF`, `NORMAL`, `FULL`, or
    /// `EXTRA`), if supplied via `options`.
    #[must_use]
    pub fn synchronous(&self) -> Option<&str> {
        self.synchronous.as_deref()
    }

    /// Requested SQLite `cache_size` page count, if supplied via
    /// `options` (negative values are KiB, per SQLite semantics).
    #[must_use]
    pub const fn cache_size(&self) -> Option<i64> {
        self.cache_size
    }
}

/// Configuration for a file-backed SQLite pool.
#[derive(Clone)]
pub struct SqliteConfig {
    database: PathBuf,
    busy_timeout: Duration,
    max_connections: u32,
    pragmas: SqlitePragmas,
    // Arc-wrapped (and zeroized on last drop) to keep `DbConfig`
    // compact (large-enum-variant guard in downstream matches); the
    // map itself is immutable after parsing.
    options: OptionsMap,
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
            pragmas: SqlitePragmas::default(),
            options: OptionsMap::new(Map::new()),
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

    /// Returns the validated driver-specific `options` object.
    ///
    /// Option values may hold credentials; callers must never log them.
    /// The map is the parsed-and-validated copy retained from the JSON
    /// configuration, bounded to 64 keys / 16 KiB at parse time.
    #[must_use]
    pub fn options(&self) -> &Map<String, JsonValue> {
        self.options.as_map()
    }

    /// Returns the connection pragmas requested via `options`.
    #[must_use]
    pub const fn pragmas(&self) -> &SqlitePragmas {
        &self.pragmas
    }

    /// Validates and applies a driver-specific `options` value.
    ///
    /// Recognized SQLite options are `journalMode`, `foreignKeys`,
    /// `synchronous`, `busyTimeoutMs`, and `cacheSize`; anything else is
    /// rejected. Error details are fixed strings and never echo a value.
    pub(crate) fn apply_options(&mut self, value: &JsonValue) -> Result<(), Error> {
        let object = parse_driver_options(value)?;
        for (key, option_value) in &object {
            match key.as_str() {
                "journalMode" => {
                    let mode = option_value
                        .as_str()
                        .filter(|mode| {
                            matches!(
                                *mode,
                                "WAL" | "DELETE" | "TRUNCATE" | "PERSIST" | "MEMORY" | "OFF"
                            )
                        })
                        .ok_or_else(|| {
                            Error::config(
                                "options.journalMode must be WAL, DELETE, TRUNCATE, PERSIST, MEMORY, or OFF",
                            )
                        })?;
                    self.pragmas.journal_mode = Some(mode.to_owned());
                }
                "foreignKeys" => {
                    self.pragmas.foreign_keys =
                        Some(option_value.as_bool().ok_or_else(|| {
                            Error::config("options.foreignKeys must be a boolean")
                        })?);
                }
                "synchronous" => {
                    let level = option_value
                        .as_str()
                        .filter(|level| matches!(*level, "OFF" | "NORMAL" | "FULL" | "EXTRA"))
                        .ok_or_else(|| {
                            Error::config("options.synchronous must be OFF, NORMAL, FULL, or EXTRA")
                        })?;
                    self.pragmas.synchronous = Some(level.to_owned());
                }
                "busyTimeoutMs" => {
                    let ms = option_value.as_u64().ok_or_else(|| {
                        Error::config("options.busyTimeoutMs must be an unsigned integer")
                    })?;
                    if ms == 0 || ms > i32::MAX as u64 {
                        return Err(Error::config(
                            "options.busyTimeoutMs must be between 1 and the SQLite maximum",
                        ));
                    }
                    self.busy_timeout = Duration::from_millis(ms);
                }
                "cacheSize" => {
                    // JS-originated negative integers may arrive as a
                    // float-shaped JSON number; accept integral floats
                    // in the i64 range and reject everything else.
                    let size = option_value
                        .as_i64()
                        .or_else(|| {
                            option_value.as_f64().and_then(|f| {
                                if f.fract() == 0.0 && f >= i64::MIN as f64 && f <= i64::MAX as f64
                                {
                                    Some(f as i64)
                                } else {
                                    None
                                }
                            })
                        })
                        .ok_or_else(|| Error::config("options.cacheSize must be an integer"))?;
                    let valid = (-64_000..=-1).contains(&size) || (1..=10_000).contains(&size);
                    if !valid {
                        return Err(Error::config(
                            "options.cacheSize must be between -64000 and -1 or 1 and 10000",
                        ));
                    }
                    self.pragmas.cache_size = Some(size);
                }
                _ => return Err(Error::config("options contains an unknown field")),
            }
        }
        self.options = OptionsMap::new(object);
        Ok(())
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
        // Session-scoped pragmas (`foreign_keys`, `synchronous`,
        // `cache_size`, and `journal_mode` MEMORY/OFF) only exist on the
        // physical connection that executed them. The file-backed
        // upstream pool (`neotales-dbapi-sqlite`) exposes no
        // per-connection pragma hook for them, so on a multi-connection
        // pool they would silently apply to one pooled connection and
        // not its siblings/recycles. Fail closed instead: require a
        // single physical connection (or `:memory:`, whose single
        // worker connection applies them deterministically) until
        // upstream per-connection pool hooks exist. Database-persistent
        // journal modes (WAL/DELETE/TRUNCATE/PERSIST) and `busyTimeoutMs`
        // (applied per-connection by the upstream pool) are not gated.
        let is_memory = self.database == Path::new(":memory:");
        if !is_memory && self.max_connections > 1 {
            let session_scoped = self.pragmas.foreign_keys.is_some()
                || self.pragmas.synchronous.is_some()
                || self.pragmas.cache_size.is_some()
                || matches!(self.pragmas.journal_mode.as_deref(), Some("MEMORY" | "OFF"));
            if session_scoped {
                return Err(Error::config(
                    "session-scoped SQLite pragmas (foreignKeys, synchronous, cacheSize, journalMode MEMORY/OFF) require max_connections 1 for file-backed databases",
                ));
            }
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
            // Option values may be secrets; never echo them.
            .field("options", &"[redacted]")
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
    // Boxed to keep `NetworkConfig` (and therefore the `DbConfig`
    // enum) compact; see `WiredNetworkOptions`.
    wired_options: Option<Box<WiredNetworkOptions>>,
    options: OptionsMap,
}

/// Driver-specific network `options` fields that are genuinely wired
/// to the underlying driver configuration (see
/// `NetworkConfig::apply_options`). Boxed inside `NetworkConfig` so
/// the enum variant stays small.
#[derive(Clone, Default)]
struct WiredNetworkOptions {
    /// PostgreSQL-only `applicationName` option, wired to the upstream
    /// startup `application_name` parameter.
    application_name: Option<String>,
    /// PostgreSQL-only `statementTimeoutMs` option, wired as the
    /// `statement_timeout` startup parameter.
    statement_timeout_ms: Option<u64>,
    /// `trustServerCertificate` option: wired on every network driver by
    /// resolving the effective TLS mode (see `effective_tls_mode`).
    trust_server_certificate: Option<bool>,
    /// PostgreSQL-only `searchPath` option (validated comma-separated
    /// SQL identifiers, normalized without spaces), wired as the
    /// `search_path` startup parameter.
    search_path: Option<String>,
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
            wired_options: None,
            options: OptionsMap::new(Map::new()),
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

    fn wired_mut(&mut self) -> &mut WiredNetworkOptions {
        self.wired_options
            .get_or_insert_with(|| Box::new(WiredNetworkOptions::default()))
    }

    /// Returns the PostgreSQL `applicationName` option, if supplied.
    #[must_use]
    pub fn application_name(&self) -> Option<&str> {
        self.wired_options
            .as_deref()
            .and_then(|wired| wired.application_name.as_deref())
    }

    /// Returns the PostgreSQL `statementTimeoutMs` option, if supplied.
    #[must_use]
    pub fn statement_timeout_ms(&self) -> Option<u64> {
        self.wired_options
            .as_deref()
            .and_then(|wired| wired.statement_timeout_ms)
    }

    /// Returns the `trustServerCertificate` option, if supplied.
    #[must_use]
    pub fn trust_server_certificate(&self) -> Option<bool> {
        self.wired_options
            .as_deref()
            .and_then(|wired| wired.trust_server_certificate)
    }

    /// Returns the normalized PostgreSQL `searchPath` option, if supplied.
    #[must_use]
    pub fn search_path(&self) -> Option<&str> {
        self.wired_options
            .as_deref()
            .and_then(|wired| wired.search_path.as_deref())
    }

    /// Resolves the transport security mode actually wired to the
    /// driver: `trustServerCertificate: true` selects encrypted TLS
    /// without certificate verification, `false` selects verified TLS,
    /// and an absent option keeps the configured `tls_mode`.
    #[must_use]
    pub fn effective_tls_mode(&self) -> TlsMode {
        match self.trust_server_certificate() {
            Some(true) => TlsMode::Insecure,
            Some(false) => TlsMode::VerifyFull,
            None => self.tls_mode,
        }
    }

    /// Returns the validated driver-specific `options` object.
    ///
    /// Only genuinely wired keys are accepted (see `apply_options`);
    /// option values may hold credentials; callers must never log them.
    #[must_use]
    pub fn options(&self) -> &Map<String, JsonValue> {
        self.options.as_map()
    }

    /// Validates and applies a driver-specific `options` value for
    /// `driver`, failing closed on anything the underlying driver
    /// configuration cannot genuinely consume.
    ///
    /// Wired on every network driver: `connectTimeoutMs` (the shared
    /// connect/acquire timeout field) and `trustServerCertificate`
    /// (resolved through `effective_tls_mode`). Wired on PostgreSQL
    /// only: `applicationName`, `statementTimeoutMs`, and `searchPath`
    /// (startup parameters). Every other key — including `charset`,
    /// which no upstream network config exposes — is rejected rather
    /// than silently accepted and discarded. Error details are fixed
    /// strings and never echo a value.
    pub(crate) fn apply_options(&mut self, value: &JsonValue, driver: Driver) -> Result<(), Error> {
        let object = parse_driver_options(value)?;
        for (key, option_value) in &object {
            match key.as_str() {
                "applicationName" => {
                    if driver != Driver::Postgres {
                        return Err(Error::config(
                            "options.applicationName is not supported by this driver",
                        ));
                    }
                    self.wired_mut().application_name =
                        Some(validate_application_name(option_value)?);
                }
                "connectTimeoutMs" => {
                    let ms = option_value.as_u64().ok_or_else(|| {
                        Error::config("options.connectTimeoutMs must be an unsigned integer")
                    })?;
                    if ms == 0 || ms > MAX_CONNECT_TIMEOUT_MS {
                        return Err(Error::config(
                            "options.connectTimeoutMs must be between 1 and 300000",
                        ));
                    }
                    self.connect_timeout = Duration::from_millis(ms);
                }
                "statementTimeoutMs" => {
                    if driver != Driver::Postgres {
                        return Err(Error::config(
                            "options.statementTimeoutMs is not supported by this driver",
                        ));
                    }
                    let ms = option_value.as_u64().ok_or_else(|| {
                        Error::config("options.statementTimeoutMs must be an unsigned integer")
                    })?;
                    if ms > MAX_CONNECT_TIMEOUT_MS {
                        return Err(Error::config(
                            "options.statementTimeoutMs must be between 0 and 300000",
                        ));
                    }
                    self.wired_mut().statement_timeout_ms = Some(ms);
                }
                "trustServerCertificate" => {
                    let trust = option_value.as_bool().ok_or_else(|| {
                        Error::config("options.trustServerCertificate must be a boolean")
                    })?;
                    self.wired_mut().trust_server_certificate = Some(trust);
                }
                "charset" => {
                    return Err(Error::config(
                        "options.charset is not supported by this driver",
                    ));
                }
                "searchPath" => {
                    if driver != Driver::Postgres {
                        return Err(Error::config(
                            "options.searchPath is not supported by this driver",
                        ));
                    }
                    self.wired_mut().search_path = Some(validate_search_path(option_value)?);
                }
                _ => return Err(Error::config("options contains an unknown field")),
            }
        }
        self.options = OptionsMap::new(object);
        Ok(())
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
            if self.effective_tls_mode() != TlsMode::VerifyFull {
                return Err(Error::config("ca_file requires verify_full TLS mode"));
            }
        }
        if self.trust_server_certificate().is_some() && self.tls_mode == TlsMode::Plaintext {
            return Err(Error::config(
                "options.trustServerCertificate requires encrypted TLS, not plaintext",
            ));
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
            // Option values may be secrets; never echo them.
            .field("options", &"[redacted]")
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
            &[
                "driver",
                "database",
                "busy_timeout_ms",
                "max_connections",
                "options",
            ],
        )?;
        let database = required_text(object, "database")?;
        let busy_timeout_ms =
            optional_u64(object, "busy_timeout_ms")?.unwrap_or(DEFAULT_BUSY_TIMEOUT_MS);
        let max_connections =
            optional_u64(object, "max_connections")?.unwrap_or(u64::from(DEFAULT_MAX_CONNECTIONS));
        let max_connections = u32::try_from(max_connections)
            .map_err(|_| Error::config("max_connections must fit in 32 bits"))?;
        let mut config = SqliteConfig::new(database)
            .with_busy_timeout(Duration::from_millis(busy_timeout_ms))
            .with_max_connections(max_connections);
        if let Some(options) = object.get("options") {
            config.apply_options(options)?;
        }
        Ok(Self::Sqlite(config))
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
                "options",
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
        if let Some(options) = object.get("options") {
            config.apply_options(options, driver)?;
        }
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

/// Validates the generic shape of a driver-specific `options` value:
/// a JSON object with at most 64 keys whose serialized form fits in
/// 16 KiB. Arrays, scalars, and oversized objects are rejected with a
/// fixed message that never echoes a key or value (options may hold
/// credentials).
fn parse_driver_options(value: &JsonValue) -> Result<Map<String, JsonValue>, Error> {
    let object = value
        .as_object()
        .ok_or_else(|| Error::config("options must be a JSON object"))?;
    if object.len() > MAX_DRIVER_OPTIONS_KEYS {
        return Err(Error::config(
            "options exceeds the maximum number of fields",
        ));
    }
    let serialized_bytes = serde_json::to_string(value)
        .map(|text| text.len())
        .unwrap_or(usize::MAX);
    if serialized_bytes > MAX_DRIVER_OPTIONS_BYTES {
        return Err(Error::config("options exceeds the maximum size"));
    }
    Ok(object.clone())
}

/// Validates a PostgreSQL `applicationName`: 1..=63 bytes of printable
/// ASCII (0x20..=0x7E) only — no control characters, NUL, or non-ASCII —
/// so the value is always safe as a startup-parameter string.
fn validate_application_name(value: &JsonValue) -> Result<String, Error> {
    const MESSAGE: &str =
        "options.applicationName must be 1..=63 printable ASCII bytes without control characters";
    let text = value.as_str().ok_or_else(|| Error::config(MESSAGE))?;
    let bytes = text.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 63
        || !bytes.iter().all(|byte| (0x20..=0x7e).contains(byte))
    {
        return Err(Error::config(MESSAGE));
    }
    Ok(text.to_owned())
}

/// Validates a PostgreSQL `searchPath`: a comma-separated list of SQL
/// identifiers (`[A-Za-z_][A-Za-z0-9_]{0,62}` each, optional spaces
/// around commas), normalized to the same list without spaces. Anything
/// else (quotes, semicolons, comment markers, control characters) is
/// rejected, so the value can never break out of the startup parameter
/// it is interpolated into.
fn validate_search_path(value: &JsonValue) -> Result<String, Error> {
    const MESSAGE: &str = "options.searchPath must be a comma-separated list of SQL identifiers";
    let text = value.as_str().ok_or_else(|| Error::config(MESSAGE))?;
    if text.is_empty() || text.len() > 1024 {
        return Err(Error::config(MESSAGE));
    }
    let mut normalized = String::new();
    for segment in text.split(',') {
        let ident = segment.trim_matches(' ');
        let bytes = ident.as_bytes();
        let valid_ident = !bytes.is_empty()
            && bytes.len() <= 63
            && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
            && bytes[1..]
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
        if !valid_ident {
            return Err(Error::config(MESSAGE));
        }
        if !normalized.is_empty() {
            normalized.push(',');
        }
        normalized.push_str(ident);
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;

    #[test]
    fn sqlite_options_parse_allowlisted_pragmas() {
        let config = DbConfig::from_json(
            r#"{"driver":"sqlite","database":":memory:","options":{"journalMode":"WAL","foreignKeys":true,"synchronous":"NORMAL","busyTimeoutMs":1234,"cacheSize":-2000}}"#,
        )
        .expect("valid sqlite options");
        let sqlite = config.sqlite_options().expect("sqlite config");
        assert_eq!(sqlite.pragmas().journal_mode(), Some("WAL"));
        assert_eq!(sqlite.pragmas().foreign_keys(), Some(true));
        assert_eq!(sqlite.pragmas().synchronous(), Some("NORMAL"));
        assert_eq!(sqlite.pragmas().cache_size(), Some(-2000));
        assert_eq!(sqlite.busy_timeout(), Duration::from_millis(1234));
        assert_eq!(sqlite.options().len(), 5);
    }

    #[test]
    fn sqlite_options_reject_invalid_shapes_without_echoing_values() {
        for json in [
            r#"{"driver":"sqlite","database":":memory:","options":[]}"#,
            r#"{"driver":"sqlite","database":":memory:","options":"secret-token-value"}"#,
            r#"{"driver":"sqlite","database":":memory:","options":{"journalMode":"WAL; DROP TABLE t"}}"#,
            r#"{"driver":"sqlite","database":":memory:","options":{"journalMode":"wal"}}"#,
            r#"{"driver":"sqlite","database":":memory:","options":{"synchronous":"SOMETIMES"}}"#,
            r#"{"driver":"sqlite","database":":memory:","options":{"foreignKeys":"yes"}}"#,
            r#"{"driver":"sqlite","database":":memory:","options":{"busyTimeoutMs":0}}"#,
            r#"{"driver":"sqlite","database":":memory:","options":{"cacheSize":0}}"#,
            r#"{"driver":"sqlite","database":":memory:","options":{"unknownKey":1}}"#,
        ] {
            let err = DbConfig::from_json(json).expect_err("invalid options must reject");
            assert_eq!(err.kind(), ErrorKind::Config);
            assert!(
                !err.detail().contains("secret-token-value")
                    && !err.detail().contains("DROP TABLE"),
                "error detail must not echo option values: {}",
                err.detail()
            );
        }
    }

    #[test]
    fn driver_options_reject_oversized_objects() {
        let many: serde_json::Map<String, JsonValue> = (0..65)
            .map(|i| (format!("k{i}"), JsonValue::from(i)))
            .collect();
        let json = format!(
            r#"{{"driver":"sqlite","database":":memory:","options":{}}}"#,
            JsonValue::Object(many)
        );
        let err = DbConfig::from_json(&json).expect_err("65 options keys must reject");
        assert_eq!(err.kind(), ErrorKind::Config);

        let huge = serde_json::json!({ "foreignKeys": true, "pad": "x".repeat(20_000) });
        let json = format!(r#"{{"driver":"sqlite","database":":memory:","options":{huge}}}"#);
        let err = DbConfig::from_json(&json).expect_err("oversized options must reject");
        assert_eq!(err.kind(), ErrorKind::Config);
    }

    #[test]
    fn network_options_wire_only_genuinely_supported_keys() {
        let config = DbConfig::from_json(
            r#"{"driver":"postgres","host":"db.example","database":"app","user":"app","options":{"applicationName":"vael","connectTimeoutMs":2500,"statementTimeoutMs":5000,"trustServerCertificate":true,"searchPath":"app, public"}}"#,
        )
        .expect("valid postgres network options");
        let network = config.network_options().expect("network config");
        assert_eq!(network.options().len(), 5);
        assert_eq!(network.connect_timeout(), Duration::from_millis(2500));
        assert_eq!(network.application_name(), Some("vael"));
        assert_eq!(network.statement_timeout_ms(), Some(5000));
        assert_eq!(network.search_path(), Some("app,public"));
        assert_eq!(network.trust_server_certificate(), Some(true));
        assert_eq!(network.effective_tls_mode(), TlsMode::Insecure);
        // Debug must never echo option values.
        let debug = format!("{config:?}");
        assert!(!debug.contains("vael") && !debug.contains("searchPath"));
        let network_debug = format!("{:?}", network);
        assert!(!network_debug.contains("searchPath"));

        for json in [
            // Unwired/unknown keys fail closed on built-in drivers.
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"customDriverFlag":{"nested":true}}}"#,
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"charset":"UTF8"}}"#,
            r#"{"driver":"mysql","host":"h","database":"d","user":"u","options":{"charset":"utf8mb4"}}"#,
            r#"{"driver":"mysql","host":"h","database":"d","user":"u","options":{"applicationName":"vael"}}"#,
            r#"{"driver":"mariadb","host":"h","database":"d","user":"u","options":{"searchPath":"app"}}"#,
            r#"{"driver":"mssql","host":"h","database":"d","user":"u","options":{"statementTimeoutMs":5000}}"#,
            // Strict allowlists for the wired PostgreSQL keys.
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"applicationName":"vael\u0001app"}}"#,
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"applicationName":""}}"#,
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"searchPath":"app; DROP TABLE t"}}"#,
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"searchPath":"app, 1bad"}}"#,
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"searchPath":"app, \"x\""}}"#,
            // Pre-existing strictness.
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"connectTimeoutMs":0}}"#,
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"trustServerCertificate":"yes"}}"#,
            r#"{"driver":"postgres","host":"h","database":"d","user":"u","options":{"statementTimeoutMs":-1}}"#,
            r#"{"driver":"mssql","host":"h","database":"d","user":"u","options":[1,2]}"#,
        ] {
            let err = DbConfig::from_json(json).expect_err("invalid network options reject");
            assert_eq!(err.kind(), ErrorKind::Config, "{json}");
        }

        // trustServerCertificate resolves through the effective TLS mode
        // on every network driver, and conflicts with plaintext.
        let mssql = DbConfig::from_json(
            r#"{"driver":"mssql","host":"h","database":"d","user":"u","options":{"trustServerCertificate":false,"connectTimeoutMs":1000}}"#,
        )
        .expect("mssql trust options valid");
        assert_eq!(
            mssql
                .network_options()
                .expect("network")
                .effective_tls_mode(),
            TlsMode::VerifyFull
        );
        let err = DbConfig::from_json(
            r#"{"driver":"mysql","host":"h","database":"d","user":"u","tls":false,"options":{"trustServerCertificate":true}}"#,
        )
        .expect_err("trustServerCertificate with plaintext must reject");
        assert_eq!(err.kind(), ErrorKind::Config);
    }

    #[test]
    fn sqlite_session_scoped_pragmas_require_single_connection() {
        // File-backed default pool (5 connections): session-scoped
        // pragmas fail closed instead of silently applying to one
        // pooled connection only.
        for options in [
            r#"{"foreignKeys":true}"#,
            r#"{"synchronous":"NORMAL"}"#,
            r#"{"cacheSize":-2000}"#,
            r#"{"journalMode":"MEMORY"}"#,
            r#"{"journalMode":"OFF"}"#,
        ] {
            let json = format!(
                r#"{{"driver":"sqlite","database":"/tmp/vaeljs-gate.db","options":{options}}}"#
            );
            let err = DbConfig::from_json(&json)
                .expect_err("session-scoped pragma on multi-connection pool must reject");
            assert_eq!(err.kind(), ErrorKind::Config, "{options}");
        }
        // Single physical connection: applied deterministically.
        let single = DbConfig::from_json(
            r#"{"driver":"sqlite","database":"/tmp/vaeljs-gate.db","max_connections":1,"options":{"foreignKeys":true,"synchronous":"NORMAL","journalMode":"OFF"}}"#,
        )
        .expect("single-connection session pragmas valid");
        assert_eq!(
            single.sqlite_options().expect("sqlite").max_connections(),
            1
        );
        // Database-persistent journal modes and busyTimeoutMs (applied
        // per-connection upstream) are allowed on multi-connection pools.
        for options in [
            r#"{"journalMode":"WAL"}"#,
            r#"{"journalMode":"DELETE"}"#,
            r#"{"busyTimeoutMs":1234}"#,
        ] {
            let json = format!(
                r#"{{"driver":"sqlite","database":"/tmp/vaeljs-gate.db","options":{options}}}"#
            );
            DbConfig::from_json(&json).expect("persistent/multi-safe pragma valid");
        }
        // :memory: runs on a single worker connection, so session
        // pragmas are deterministic there too (max_connections is
        // separately required to be 1 at open time).
        DbConfig::from_json(
            r#"{"driver":"sqlite","database":":memory:","max_connections":1,"options":{"foreignKeys":true}}"#,
        )
        .expect("memory session pragmas valid");
    }

    #[test]
    fn sqlite_config_debug_redacts_options() {
        let config = DbConfig::from_json(
            r#"{"driver":"sqlite","database":":memory:","options":{"journalMode":"WAL"}}"#,
        )
        .expect("valid");
        let debug = format!("{:?}", config.sqlite_options().expect("sqlite"));
        assert!(!debug.contains("WAL"), "debug leaked options: {debug}");
    }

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
