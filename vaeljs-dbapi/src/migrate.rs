//! Multi-driver deterministic SQL migration engine for `vaeljs-dbapi`.
//!
//! Wraps `neotales-migration` and `neotales-migration-{sqlite,postgres,mysql,mariadb,mssql}`
//! with:
//! - Strict migration directory loading (paired `NNNN_name.up.sql` / `.down.sql`
//!   and single-file `NNNN_name.sql` with `-- migrate:up` / `-- migrate:down`)
//! - Bounded file count (`<= 1_024`) and file size (`<= 4 MiB`), plus symlink-escape rejection
//! - Sequential migration file scaffolding (`scaffold_migration`)
//! - Dialect-specific `{{identifier}}` binding via `neotales_migration::bind_identifiers`
//! - Strictly read-only `status()` and `plan()` using upstream `inspect()` / `state()`
//! - Safe `--step` and `--to` prefix planning (always validates full history first)
//! - Redacted errors that never echo SQL, credentials, hosts, or file paths.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error as StdError;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(feature = "postgres")]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use std::time::Duration;

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb"
))]
use neotales_dbapi::Session;
#[cfg(any(feature = "sqlite", feature = "postgres"))]
use neotales_dbapi::{
    DbError as ProviderDbError, DbFuture, ErrorKind as ProviderErrorKind,
    QueryOptions as ProviderQueryOptions, RowLimit as ProviderRowLimit,
    Transaction as ProviderTransaction, TxOptions,
};
#[cfg(any(feature = "mysql", feature = "mariadb"))]
use neotales_dbapi::{DbType, Parameter, QueryOptions, RowLimit, Value};
#[cfg(feature = "sqlite")]
use neotales_dbapi::{ImmediateTransaction, SqlitePool};
#[cfg(any(feature = "mysql", feature = "mariadb"))]
use neotales_migration::Applied;
use neotales_migration::{
    Dialect as MigrationDialect, Error as CoreMigrationError, FlattenManifest, Identifier,
    Migration, Migrations, PersistedHistory, bind_identifiers, split_sql_server_batches,
};

use crate::config::{DbConfig, Driver};
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use crate::db::BackendHandle;
use crate::db::Db;
use crate::error::{Error as DbApiError, ErrorKind as DbApiErrorKind};

/// Maximum number of entries accepted inside a migrations directory.
pub const MAX_MIGRATION_FILES: usize = 1_024;

/// Maximum byte size of a single migration SQL file (`4 MiB`).
pub const MAX_MIGRATION_FILE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum aggregate byte size of all loaded migration SQL (`32 MiB`).
pub const MAX_TOTAL_MIGRATION_BYTES: usize = 32 * 1024 * 1024;

/// Default ledger table name across all drivers.
pub const DEFAULT_LEDGER_TABLE: &str = "_vael_migrations";

/// Default module identity in multi-module ledgers.
pub const DEFAULT_MODULE: &str = "app";

/// Default Postgres schema name.
pub const DEFAULT_POSTGRES_SCHEMA: &str = "public";

/// Default SQL Server schema name.
pub const DEFAULT_MSSQL_SCHEMA: &str = "dbo";

/// Default lock timeout in milliseconds (30 seconds).
pub const DEFAULT_LOCK_TIMEOUT_MS: u64 = 30_000;

/// Stable error codes for migration operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrateErrorCode {
    /// Invalid configuration, DSN, target, or option combination.
    Config,
    /// The requested database driver is not compiled into this build.
    DriverUnavailable,
    /// Invalid migration file, filename, directive, duplicate, size bound, or template binding.
    InvalidMigration,
    /// Migration history drift, checksum tamper, binding mismatch, or corrupt ledger.
    Drift,
    /// Non-transactional ledger has a dirty marker requiring explicit `reconcile`.
    Dirty,
    /// Rollback requested for a migration without down SQL.
    MissingDown,
    /// Rollback would cross the baseline barrier or exceed applied count.
    Baseline,
    /// Declared managed objects already exist for an unregistered module.
    UntrackedObjects,
    /// Rollback, flatten, or reconcile requested for an unregistered module.
    Unregistered,
    /// Reconcile requested on a clean (non-dirty) module.
    NotDirty,
    /// Timed out waiting for the migration advisory/application lock.
    LockTimeout,
    /// Operation or server version is unsupported for the target driver.
    Unsupported,
    /// Filesystem read/write failure (path is never echoed).
    Io,
    /// Underlying database operation failed (SQL and driver text are never echoed).
    Database,
}

impl MigrateErrorCode {
    /// Returns the screaming-snake-case code string exposed to JS and CLI callers.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Config => "CONFIG",
            Self::DriverUnavailable => "DRIVER_UNAVAILABLE",
            Self::InvalidMigration => "MIGRATION_INVALID",
            Self::Drift => "MIGRATION_DRIFT",
            Self::Dirty => "MIGRATION_DIRTY",
            Self::MissingDown => "MIGRATION_MISSING_DOWN",
            Self::Baseline => "MIGRATION_BASELINE",
            Self::UntrackedObjects => "MIGRATION_UNTRACKED_OBJECTS",
            Self::Unregistered => "MIGRATION_UNREGISTERED",
            Self::NotDirty => "MIGRATION_NOT_DIRTY",
            Self::LockTimeout => "MIGRATION_LOCK_TIMEOUT",
            Self::Unsupported => "UNSUPPORTED",
            Self::Io => "IO",
            Self::Database => "DATABASE",
        }
    }
}

/// Sanitized migration error. Never echoes SQL, credentials, hosts, or file paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MigrateError {
    code: MigrateErrorCode,
    message: &'static str,
    database_kind: Option<neotales_dbapi::ErrorKind>,
    reason: Option<neotales_dbapi::InvalidArgumentReason>,
    constraint_kind: Option<neotales_dbapi::ConstraintKind>,
}

impl MigrateError {
    #[must_use]
    const fn new(code: MigrateErrorCode, message: &'static str) -> Self {
        Self {
            code,
            message,
            database_kind: None,
            reason: None,
            constraint_kind: None,
        }
    }

    #[must_use]
    pub(crate) const fn config(message: &'static str) -> Self {
        Self::new(MigrateErrorCode::Config, message)
    }

    #[must_use]
    pub(crate) const fn invalid(message: &'static str) -> Self {
        Self::new(MigrateErrorCode::InvalidMigration, message)
    }

    #[must_use]
    pub(crate) const fn drift(message: &'static str) -> Self {
        Self::new(MigrateErrorCode::Drift, message)
    }

    #[must_use]
    pub(crate) const fn unsupported(message: &'static str) -> Self {
        Self::new(MigrateErrorCode::Unsupported, message)
    }

    #[must_use]
    pub(crate) const fn dirty(message: &'static str) -> Self {
        Self::new(MigrateErrorCode::Dirty, message)
    }

    /// Creates a standard dirty-ledger error prompting operator reconciliation.
    #[must_use]
    pub const fn dirty_ledger() -> Self {
        Self::new(
            MigrateErrorCode::Dirty,
            "migration ledger is dirty; inspect schema and run reconcile",
        )
    }

    #[allow(dead_code)]
    #[must_use]
    const fn driver_unavailable() -> Self {
        Self::new(
            MigrateErrorCode::DriverUnavailable,
            "the configured driver has no provider in this build",
        )
    }

    #[must_use]
    const fn io(message: &'static str) -> Self {
        Self::new(MigrateErrorCode::Io, message)
    }

    /// Returns the stable error code.
    #[must_use]
    pub const fn code(self) -> MigrateErrorCode {
        self.code
    }

    /// Returns the fixed, redacted error message.
    #[must_use]
    pub const fn message(self) -> &'static str {
        self.message
    }

    /// Returns the underlying provider category when the failure came from a database driver.
    #[must_use]
    pub const fn database_kind(self) -> Option<neotales_dbapi::ErrorKind> {
        self.database_kind
    }

    /// Returns the provider's static invalid-argument reason, if the failure
    /// carried one (DB-11: forwarded to JS `DbError.reason`).
    #[must_use]
    pub const fn reason(self) -> Option<neotales_dbapi::InvalidArgumentReason> {
        self.reason
    }

    /// Returns the provider's constraint classification, if any (DB-11:
    /// forwarded to JS `DbError.constraintKind`).
    #[must_use]
    pub const fn constraint_kind(self) -> Option<neotales_dbapi::ConstraintKind> {
        self.constraint_kind
    }
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "migration error ({}): {}",
            self.code.as_str(),
            self.message
        )
    }
}

impl StdError for MigrateError {}

impl From<DbApiError> for MigrateError {
    fn from(err: DbApiError) -> Self {
        let code = match err.kind() {
            DbApiErrorKind::Config => MigrateErrorCode::Config,
            DbApiErrorKind::DriverUnavailable => MigrateErrorCode::DriverUnavailable,
            DbApiErrorKind::Sql | DbApiErrorKind::Parameter | DbApiErrorKind::Cardinality => {
                MigrateErrorCode::InvalidMigration
            }
            DbApiErrorKind::Database => MigrateErrorCode::Database,
        };
        Self {
            code,
            message: err.detail(),
            database_kind: err.database_kind(),
            reason: err.reason(),
            constraint_kind: err.constraint_kind(),
        }
    }
}

impl From<CoreMigrationError> for MigrateError {
    fn from(err: CoreMigrationError) -> Self {
        match err {
            CoreMigrationError::InvalidDefinition => {
                Self::invalid("migration definition name or SQL is invalid or empty")
            }
            CoreMigrationError::Duplicate => Self::invalid("duplicate migration version or name"),
            CoreMigrationError::UnknownApplied => {
                Self::drift("database ledger contains an unknown applied migration")
            }
            CoreMigrationError::Modified => {
                Self::drift("migration checksum does not match persisted ledger")
            }
            CoreMigrationError::HistoryDrift => {
                Self::drift("migration version order drifted from persisted ledger")
            }
            CoreMigrationError::Baseline => Self::new(
                MigrateErrorCode::Baseline,
                "rollback exceeds applied count or crosses baseline barrier",
            ),
            CoreMigrationError::MissingDown => Self::new(
                MigrateErrorCode::MissingDown,
                "migration does not define down SQL",
            ),
            CoreMigrationError::InvalidIdentifier => Self::invalid(
                "binding identifier must be 1..=63 ASCII lowercase/digit/underscore characters",
            ),
            CoreMigrationError::InvalidTemplate => {
                Self::invalid("invalid SQL identifier binding template")
            }
            CoreMigrationError::InvalidLimit => Self::config("invalid migration concurrency limit"),
            CoreMigrationError::InvalidBaseline => {
                Self::invalid("invalid migration baseline position or definition")
            }
            CoreMigrationError::FlattenDrift => {
                Self::drift("persisted ledger does not match exact legacy flatten history")
            }
            CoreMigrationError::BindingDrift => {
                Self::drift("binding fingerprint does not match persisted ledger")
            }
            CoreMigrationError::IdentifierCollision => {
                Self::invalid("two identifier bindings resolve to the same target identifier")
            }
            CoreMigrationError::InvalidSchema => {
                Self::invalid("schema migration definition is invalid")
            }
            CoreMigrationError::UnsupportedSchema => {
                Self::invalid("schema migration uses a feature this dialect does not support")
            }
            // `Error` is `#[non_exhaustive]` in neotales-migration 0.1.
            _ => Self::invalid("migration core validation failed"),
        }
    }
}

/// Authoring format of a loaded migration file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrationFormat {
    /// `NNNN_name.up.sql` + optional `NNNN_name.down.sql`.
    Paired,
    /// `NNNN_name.sql` with `-- migrate:up` and optional `-- migrate:down`.
    SingleFile,
}

/// A validated migration definition loaded from disk or supplied programmatically.
///
/// `Debug` redacts SQL content.
#[derive(Clone, Eq, PartialEq)]
pub struct MigrationDef {
    pub version: u64,
    pub name: String,
    pub up_sql: String,
    pub down_sql: Option<String>,
    pub checksum: String,
    pub baseline: bool,
    pub format: MigrationFormat,
    /// When `Some(driver)`, `up_sql`/`down_sql`/`checksum` already had `bindings`
    /// applied for that exact driver.
    pub bound_driver: Option<Driver>,
}

impl MigrationDef {
    /// Returns whether down SQL is present.
    #[must_use]
    pub const fn has_down(&self) -> bool {
        self.down_sql.is_some()
    }
}

impl fmt::Debug for MigrationDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MigrationDef")
            .field("version", &self.version)
            .field("name", &self.name)
            .field("checksum", &self.checksum)
            .field("has_down", &self.has_down())
            .field("baseline", &self.baseline)
            .field("format", &self.format)
            .field("bound_driver", &self.bound_driver)
            .finish()
    }
}

/// Options for [`load_migrations_dir`].
#[derive(Clone, Debug, Default)]
pub struct LoadOptions {
    /// Optional `{{key}}` identifier bindings (`key -> sql_ident`).
    pub bindings: BTreeMap<String, String>,
    /// Optional version to mark as an irreversible flatten baseline.
    pub baseline_version: Option<u64>,
    /// Optional target dialect to eagerly apply `bindings` and compute dialect-bound checksums.
    pub dialect: Option<Driver>,
}

/// Options for [`scaffold_migration`].
#[derive(Clone, Debug, Default)]
pub struct ScaffoldOptions {
    /// Create a single `NNNN_name.sql` file with `-- migrate:up` / `-- migrate:down`.
    pub single_file: bool,
    /// Omit the down migration file / `-- migrate:down` section.
    pub no_down: bool,
}

/// Result returned by [`scaffold_migration`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScaffoldedMigration {
    pub version: u64,
    pub name: String,
    pub created_paths: Vec<PathBuf>,
}

/// Pre-compiled, pre-hashed migrations ready for non-blocking execution on an async runtime.
pub struct PreparedMigrations {
    driver: Driver,
    baseline_version: Option<u64>,
    compiled: Arc<CompiledMigrations>,
}

impl PreparedMigrations {
    /// Returns the resolved target driver these migrations were bound for.
    #[must_use]
    pub const fn driver(&self) -> Driver {
        self.driver
    }

    /// Returns the SHA-256 binding fingerprint for the bindings these
    /// migrations were compiled with (the `neotales-migration-v1` binding
    /// identity persisted in the ledger).
    #[must_use]
    pub fn binding_fingerprint(&self) -> &str {
        &self.compiled.binding_fingerprint
    }

    /// Returns the bound, hashed migration definitions in version order.
    #[must_use]
    pub fn items(&self) -> &[MigrationDef] {
        &self.compiled.items
    }
}

/// Splits one bound migration script into executable batches for
/// `driver`: SQL Server scripts split on `GO` directives; every other
/// dialect executes the script as a single batch.
///
/// # Errors
/// Returns [`MigrateErrorCode::InvalidMigration`] when SQL Server batch
/// splitting fails (unterminated quote/comment around a `GO` directive).
pub fn split_migration_batches(sql: &str, driver: Driver) -> Result<Vec<String>, MigrateError> {
    if driver == Driver::Mssql {
        split_sql_server_batches(sql)
            .map(|batches| batches.into_iter().map(str::to_owned).collect())
            .map_err(|_| {
                MigrateError::invalid(
                    "SQL Server batch splitting failed (check GO directives and quotes)",
                )
            })
    } else {
        Ok(vec![sql.to_owned()])
    }
}

/// Splits one migration batch into top-level statements for `dialect`.
///
/// This is the single statement splitter shared by every migration
/// runner (native and vanilla-JS custom providers): semicolons inside
/// string literals, quoted identifiers, comments, and PostgreSQL
/// dollar-quoted bodies never split. Dialect rules are honored exactly:
///
/// - single-quoted strings with `''` escapes, plus backslash escapes on
///   MySQL/MariaDB strings and PostgreSQL `E'…'`/`e'…'` strings;
/// - double-quoted identifiers with `""` escapes; backtick identifiers
///   only on MySQL/MariaDB and SQLite; `[…]` bracket identifiers only on
///   SQLite/MSSQL;
/// - on MSSQL the input is already one `GO`-separated batch (see
///   [`split_migration_batches`]): semicolons inside a batch are
///   statement terminators within that batch, not batch separators, so
///   the whole non-empty batch is returned intact as a single item;
/// - PostgreSQL dollar-quoting (`$$…$$`, `$tag$…$tag$`) only on Postgres;
/// - `--` line comments (whitespace/control/EOF required after `--` on
///   MySQL/MariaDB) and `#` line comments only on MySQL/MariaDB — never
///   on PostgreSQL (`#>`/`#>>` operators) or MSSQL (`#temp` tables);
/// - `/* … */` block comments with nesting on PostgreSQL and MSSQL.
///
/// # Errors
/// Returns [`MigrateErrorCode::InvalidMigration`] on an unterminated
/// string, quoted identifier, dollar-quoted body, or block comment:
/// splitting fails closed instead of guessing.
pub fn split_migration_statements(
    dialect: crate::Dialect,
    batch: &str,
) -> Result<Vec<String>, MigrateError> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Normal,
        Single,
        Double,
        Backtick,
        Bracket,
        Dollar,
        LineComment,
        BlockComment,
    }

    let bytes = batch.as_bytes();
    let len = bytes.len();
    let nesting_blocks = matches!(dialect, crate::Dialect::Postgres | crate::Dialect::Mssql);
    let mut state = State::Normal;
    let mut backslash_escapes = false;
    let mut block_depth = 0usize;
    let mut dollar_tag = String::new();
    let mut statements: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;

    // Pushes the slice `batch[start..end]` when it carries at least one
    // code token (segments holding only whitespace, semicolons, or
    // comments are dropped, so comment-only tails never reach a
    // provider as empty statements).
    fn push_statement(
        statements: &mut Vec<String>,
        batch: &str,
        start: usize,
        end: usize,
        dialect: crate::Dialect,
    ) -> Result<(), MigrateError> {
        let Some(statement) = batch.get(start..end) else {
            return Err(MigrateError::invalid(
                "migration statement is not valid UTF-8",
            ));
        };
        if segment_has_code(statement.as_bytes(), dialect) {
            statements.push(statement.to_owned());
        }
        Ok(())
    }

    while i < len {
        let byte = bytes[i];
        match state {
            State::Normal => match byte {
                b'\'' => {
                    backslash_escapes = dialect == crate::Dialect::MySql
                        || (dialect == crate::Dialect::Postgres && is_e_string_prefix(bytes, i));
                    state = State::Single;
                    i += 1;
                }
                b'"' => {
                    backslash_escapes = dialect == crate::Dialect::MySql;
                    state = State::Double;
                    i += 1;
                }
                b'`' if matches!(dialect, crate::Dialect::MySql | crate::Dialect::Sqlite) => {
                    state = State::Backtick;
                    i += 1;
                }
                b'[' if matches!(dialect, crate::Dialect::Sqlite | crate::Dialect::Mssql) => {
                    state = State::Bracket;
                    i += 1;
                }
                b'-' if bytes.get(i + 1) == Some(&b'-')
                    && dash_starts_line_comment(dialect, bytes, i) =>
                {
                    state = State::LineComment;
                    i += 2;
                }
                b'#' if dialect == crate::Dialect::MySql => {
                    state = State::LineComment;
                    i += 1;
                }
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    state = State::BlockComment;
                    block_depth = 1;
                    i += 2;
                }
                b'$' if dialect == crate::Dialect::Postgres => {
                    // A `$` immediately after an identifier/digit byte is
                    // part of that identifier (`foo$bar$`), never the
                    // start of a dollar-quoted string (matching the
                    // `bind.rs` identifier tokenizer). The previous byte
                    // being alphanumeric/`_`/`$`/non-ASCII means we are
                    // inside (or right after) an unquoted identifier.
                    let previous_is_ident = i > 0
                        && (bytes[i - 1].is_ascii_alphanumeric()
                            || bytes[i - 1] == b'_'
                            || bytes[i - 1] == b'$'
                            || bytes[i - 1] >= 0x80);
                    if previous_is_ident {
                        i += 1;
                    } else {
                        match parse_dollar_quote_tag(bytes, i) {
                            Some(tag_end) => {
                                dollar_tag = batch[i..tag_end].to_owned();
                                state = State::Dollar;
                                i = tag_end;
                            }
                            None => i += 1,
                        }
                    }
                }
                b';' if dialect == crate::Dialect::Mssql => {
                    // MSSQL batches were already split on `GO` by
                    // `split_migration_batches`; a semicolon inside one
                    // batch terminates a statement *within* the batch,
                    // it does not separate batches. Keep the whole
                    // batch intact (validated as a unit below).
                    i += 1;
                }
                b';' => {
                    push_statement(&mut statements, batch, start, i + 1, dialect)?;
                    i += 1;
                    start = i;
                }
                _ => i += 1,
            },
            State::Single | State::Double => {
                let quote = if state == State::Single { b'\'' } else { b'"' };
                if backslash_escapes && byte == b'\\' {
                    i = (i + 2).min(len);
                } else if byte == quote {
                    if bytes.get(i + 1) == Some(&quote) {
                        i += 2;
                    } else {
                        state = State::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            State::Backtick => {
                if byte == b'`' {
                    if bytes.get(i + 1) == Some(&b'`') {
                        i += 2;
                    } else {
                        state = State::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            State::Bracket => {
                if byte == b']' {
                    if bytes.get(i + 1) == Some(&b']') {
                        i += 2;
                    } else {
                        state = State::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            State::Dollar => {
                // Compare raw bytes, NEVER `batch[i..]`: `i` advances
                // one raw byte at a time and may sit inside a multi-byte
                // UTF-8 codepoint (e.g. `$$café$$`); slicing there would
                // panic. An ASCII `$` can never match inside a
                // multi-byte sequence (continuation bytes are >= 0x80).
                if bytes[i..].starts_with(dollar_tag.as_bytes()) {
                    i += dollar_tag.len();
                    state = State::Normal;
                } else {
                    i += 1;
                }
            }
            State::LineComment => {
                if byte == b'\n' || byte == b'\r' {
                    state = State::Normal;
                }
                i += 1;
            }
            State::BlockComment => {
                if byte == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    if nesting_blocks {
                        block_depth += 1;
                    }
                    i += 2;
                } else if byte == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    block_depth = block_depth.saturating_sub(1);
                    i += 2;
                    if block_depth == 0 {
                        state = State::Normal;
                    }
                } else {
                    i += 1;
                }
            }
        }
    }

    match state {
        State::Normal | State::LineComment => {}
        State::BlockComment => {
            return Err(MigrateError::invalid(
                "unterminated block comment in migration statement",
            ));
        }
        State::Dollar => {
            return Err(MigrateError::invalid(
                "unterminated dollar-quoted string in migration statement",
            ));
        }
        State::Single => {
            return Err(MigrateError::invalid(
                "unterminated string literal in migration statement",
            ));
        }
        State::Double | State::Backtick | State::Bracket => {
            return Err(MigrateError::invalid(
                "unterminated quoted identifier in migration statement",
            ));
        }
    }
    push_statement(&mut statements, batch, start, len, dialect)?;
    Ok(statements)
}

/// Whether a slice carries any code token once whitespace, semicolons,
/// and comments are stripped (dialect comment rules apply).
fn segment_has_code(bytes: &[u8], dialect: crate::Dialect) -> bool {
    let nesting_blocks = matches!(dialect, crate::Dialect::Postgres | crate::Dialect::Mssql);
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            byte if byte.is_ascii_whitespace() || byte == b';' => i += 1,
            b'-' if bytes.get(i + 1) == Some(&b'-')
                && dash_starts_line_comment(dialect, bytes, i) =>
            {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
            }
            b'#' if dialect == crate::Dialect::MySql => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
            }
            b'/' if dialect == crate::Dialect::MySql
                && bytes.get(i + 1) == Some(&b'*')
                && (bytes.get(i + 2) == Some(&b'!')
                    || (bytes.get(i + 2) == Some(&b'M') && bytes.get(i + 3) == Some(&b'!'))) =>
            {
                // MySQL/MariaDB conditional executable comments
                // (`/*!40101 SET ... */`, `/*M! ... */`) are executed
                // SQL, not comments: a segment holding only one must
                // never be dropped as comment-only.
                return true;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let mut depth = 1usize;
                i += 2;
                while i < bytes.len() && depth > 0 {
                    if nesting_blocks && bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            _ => return true,
        }
    }
    false
}

/// Whether the `'` at `quote_index` opens a PostgreSQL `E'…'` string:
/// immediately preceded by `e`/`E` that is not part of a longer
/// identifier.
fn is_e_string_prefix(bytes: &[u8], quote_index: usize) -> bool {
    if quote_index == 0 {
        return false;
    }
    let previous = bytes[quote_index - 1];
    if previous != b'e' && previous != b'E' {
        return false;
    }
    quote_index < 2 || !is_dollar_tag_byte(bytes[quote_index - 2], true)
}

/// Whether a `--` at `index` opens a line comment for `dialect`.
/// MySQL/MariaDB additionally require whitespace, a control character,
/// or EOF after the dashes (`--foo` is two minus operators there).
fn dash_starts_line_comment(dialect: crate::Dialect, bytes: &[u8], index: usize) -> bool {
    if dialect != crate::Dialect::MySql {
        return true;
    }
    match bytes.get(index + 2) {
        None => true,
        Some(byte) => byte.is_ascii_whitespace() || *byte < 0x20 || *byte == 0x7f,
    }
}

/// Parses a PostgreSQL dollar-quote opening tag (`$$` or `$tag$`) at
/// `index`, returning the offset just past the tag. The tag follows
/// identifier rules (letter/underscore/non-ASCII first, then letters,
/// digits, underscores, non-ASCII; never `$`).
fn parse_dollar_quote_tag(bytes: &[u8], index: usize) -> Option<usize> {
    let mut cursor = index + 1;
    match bytes.get(cursor) {
        Some(b'$') => Some(cursor + 1),
        Some(&first) if is_dollar_tag_byte(first, false) => {
            cursor += 1;
            while let Some(&byte) = bytes.get(cursor) {
                if !is_dollar_tag_byte(byte, true) {
                    break;
                }
                cursor += 1;
            }
            if bytes.get(cursor) == Some(&b'$') {
                Some(cursor + 1)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Dollar-quote tag byte class: `first` requires an identifier-start
/// byte; continuation bytes additionally allow digits.
fn is_dollar_tag_byte(byte: u8, continuation: bool) -> bool {
    byte.is_ascii_alphabetic()
        || byte == b'_'
        || byte >= 0x80
        || (continuation && byte.is_ascii_digit())
}

/// Source of migrations passed to runner functions.
pub enum MigrationSource<'a> {
    /// Load and validate migrations from a directory path.
    Dir(&'a Path),
    /// Use pre-loaded migrations (re-validated in Rust).
    Loaded(&'a [MigrationDef]),
    /// Use migrations already compiled/hashed on a blocking thread via [`prepare_migrations`].
    Prepared(&'a PreparedMigrations),
}

/// Target database for migration commands.
pub enum MigrationTarget<'a> {
    /// Reuse an already-open [`Db`] pool (required for `:memory:` SQLite).
    Db(&'a Db),
    /// Open a temporary pool from [`DbConfig`] for the duration of the call.
    Config(&'a DbConfig),
}

/// Options shared by `status`, `plan`, `up`, `down`, `verify`, `reconcile`, and `flatten`.
#[derive(Clone, Debug)]
pub struct MigrateOptions {
    /// Ledger table name (default `_vael_migrations`).
    pub table: String,
    /// Schema name for PostgreSQL (`public`) and SQL Server (`dbo`).
    pub schema: Option<String>,
    /// Logical module identity (default `"app"`).
    pub module: String,
    /// Lock wait timeout in milliseconds (default `30_000`).
    pub lock_timeout_ms: u64,
    /// Application object names checked during first module registration.
    pub managed_objects: Vec<String>,
    /// Optional `{{key}}` identifier bindings.
    pub bindings: BTreeMap<String, String>,
    /// Optional baseline version marker.
    pub baseline_version: Option<u64>,
}

impl Default for MigrateOptions {
    fn default() -> Self {
        Self {
            table: DEFAULT_LEDGER_TABLE.to_owned(),
            schema: None,
            module: DEFAULT_MODULE.to_owned(),
            lock_timeout_ms: DEFAULT_LOCK_TIMEOUT_MS,
            managed_objects: Vec::new(),
            bindings: BTreeMap::new(),
            baseline_version: None,
        }
    }
}

/// Direction for [`plan`] and [`MigrationApplyResult`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanDirection {
    Up,
    Down,
}

impl PlanDirection {
    /// Lowercase string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// Options for [`plan`].
#[derive(Clone, Debug)]
pub struct PlanOptions {
    pub common: MigrateOptions,
    pub direction: PlanDirection,
    pub step: Option<usize>,
    pub to: Option<u64>,
}

impl Default for PlanOptions {
    fn default() -> Self {
        Self {
            common: MigrateOptions::default(),
            direction: PlanDirection::Up,
            step: None,
            to: None,
        }
    }
}

/// Options for [`up`].
#[derive(Clone, Debug, Default)]
pub struct UpOptions {
    pub common: MigrateOptions,
    pub step: Option<usize>,
    pub to: Option<u64>,
}

/// Options for [`down`].
#[derive(Clone, Debug, Default)]
pub struct DownOptions {
    pub common: MigrateOptions,
    pub step: Option<usize>,
    pub to: Option<u64>,
}

/// Operator decision for MySQL/MariaDB dirty-ledger [`reconcile`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReconcileOutcome {
    /// The interrupted script's schema effect is present in the database.
    Applied,
    /// The interrupted script's schema effect is absent / was reverted.
    Reverted,
}

/// Dirty migration state reported on MySQL/MariaDB.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirtyInfo {
    pub direction: PlanDirection,
    pub stage: &'static str,
    pub version: u64,
    pub checksum: String,
}

/// Applied migration entry reported in [`MigrationStatus`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppliedMigrationInfo {
    pub version: u64,
    pub name: Option<String>,
    pub checksum: String,
}

/// Pending migration entry reported in [`MigrationStatus`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingMigrationInfo {
    pub version: u64,
    pub name: String,
    pub checksum: String,
    pub has_down: bool,
    pub baseline: bool,
}

/// Drift detail surfaced by read-only [`status`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DriftInfo {
    pub kind: &'static str,
    pub message: &'static str,
}

/// Result of read-only [`status`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationStatus {
    pub driver: Driver,
    pub module: String,
    pub table: String,
    pub initialized: bool,
    pub healthy: bool,
    pub current_version: Option<u64>,
    pub binding_fingerprint: String,
    pub applied: Vec<AppliedMigrationInfo>,
    pub pending: Vec<PendingMigrationInfo>,
    pub drift: Option<DriftInfo>,
    pub dirty: Option<DirtyInfo>,
}

/// One step in a dry-run [`MigrationPlan`].
#[derive(Clone, Eq, PartialEq)]
pub struct PlannedStep {
    pub version: u64,
    pub name: String,
    pub checksum: String,
    pub sql: String,
    pub batches: Option<Vec<String>>,
}

impl fmt::Debug for PlannedStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlannedStep")
            .field("version", &self.version)
            .field("name", &self.name)
            .field("checksum", &self.checksum)
            .field("batches_len", &self.batches.as_ref().map(Vec::len))
            .finish()
    }
}

/// Result of read-only dry-run [`plan`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationPlan {
    pub driver: Driver,
    pub direction: PlanDirection,
    pub current_version: Option<u64>,
    pub target_version: Option<u64>,
    pub steps: Vec<PlannedStep>,
}

/// Summary of an applied or reverted migration returned by [`up`] / [`down`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationSummary {
    pub version: u64,
    pub name: String,
    pub checksum: String,
}

/// Result of [`up`] or [`down`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationApplyResult {
    pub driver: Driver,
    pub direction: PlanDirection,
    pub applied: Vec<MigrationSummary>,
    pub current_version: Option<u64>,
    pub applied_count: usize,
}

/// Result of [`verify`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationVerifyResult {
    pub valid: bool,
    pub driver: Option<Driver>,
    pub local_count: usize,
    pub applied_count: usize,
    pub pending_count: usize,
    pub binding_fingerprint: String,
}

/// Pre-compiled, pre-hashed flatten baseline ready for non-blocking execution.
pub struct PreparedFlattenBaseline {
    driver: Driver,
    binding_fingerprint: String,
    baseline: Migration,
}

/// Baseline input for [`flatten`].
pub enum FlattenBaseline<'a> {
    File(&'a Path),
    Loaded(&'a MigrationDef),
    /// Use a baseline already loaded, bound, and hashed via [`prepare_flatten_inputs`].
    Prepared(&'a PreparedFlattenBaseline),
}

/// Options for [`flatten`].
pub struct FlattenOptions<'a> {
    pub common: MigrateOptions,
    pub legacy: MigrationSource<'a>,
    pub legacy_max_version: Option<u64>,
    pub baseline: FlattenBaseline<'a>,
}

const fn to_migration_dialect(driver: Driver) -> MigrationDialect {
    match driver {
        Driver::Sqlite => MigrationDialect::Sqlite,
        Driver::Postgres => MigrationDialect::PostgreSql,
        Driver::MySql | Driver::MariaDb => MigrationDialect::MySql,
        Driver::Mssql => MigrationDialect::Mssql,
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum FileKind {
    Up,
    Down,
    Single,
}

fn parse_migration_filename(
    filename: &str,
) -> Result<Option<(u64, String, FileKind)>, MigrateError> {
    let (stem, kind) = if let Some(s) = filename.strip_suffix(".up.sql") {
        (s, FileKind::Up)
    } else if let Some(s) = filename.strip_suffix(".down.sql") {
        (s, FileKind::Down)
    } else if let Some(s) = filename.strip_suffix(".sql") {
        (s, FileKind::Single)
    } else {
        return Ok(None);
    };

    let Some((ver_str, name)) = stem.split_once('_') else {
        return Err(MigrateError::invalid(
            "migration filename must match NNNN_name.{up.sql,down.sql,sql}",
        ));
    };

    if ver_str.is_empty() || !ver_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(MigrateError::invalid(
            "migration version prefix must contain ASCII digits only",
        ));
    }
    let version = ver_str
        .parse::<u64>()
        .map_err(|_| MigrateError::invalid("migration version overflows u64"))?;
    if version == 0 || version > i64::MAX as u64 {
        return Err(MigrateError::invalid(
            "migration version must be between 1 and i64::MAX",
        ));
    }

    if !is_valid_migration_name(name) {
        return Err(MigrateError::invalid(
            "migration name must start with alphanumeric and contain only [a-zA-Z0-9_-]",
        ));
    }

    Ok(Some((version, name.to_owned(), kind)))
}

fn is_valid_migration_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    if name.len() > 128 {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// Target-exact `open(2)` flag values, verified against libc 0.2.191
// (`unix/linux_like/linux/{gnu,musl}/b64/{aarch64,riscv64,s390x,loongarch64}/mod.rs`+`s390x.rs`,
// `unix/linux_like/linux/{gnu,musl}/b64/powerpc64`, `gnu/b32/{arm,riscv32}`,
// `musl/b32/{arm,riscv32}` (ohos dispatches to the musl modules),
// `unix/bsd/apple/mod.rs`, `unix/bsd/mod.rs` and
// `unix/bsd/freebsdlike/freebsd/mod.rs`). Linux kernel constants are NOT
// interchangeable across architectures: aarch64/arm/powerpc64 use the
// asm-generic values below while x86/x86_64/riscv32/riscv64/s390x/
// loongarch64 differ for `O_DIRECTORY` / `O_NOFOLLOW` (powerpc64 verified
// `0x4000`/`0x8000`; s390x and loongarch64 verified `0x10000`/`0x20000`;
// `O_CLOEXEC` is `0x80000` and `O_NONBLOCK` is `0x800` on every Linux arch
// listed here, gnu and musl alike). Any Unix target without verified
// constants fails closed at compile time instead of silently dropping a
// security flag.
#[cfg(all(
    unix,
    not(any(
        // Linux is admitted only for the verified `target_env` values
        // `gnu`, `musl`, and `ohos` (libc 0.2.191 dispatches `ohos` to the
        // musl modules). `uclibc` is deliberately NOT admitted: its
        // `dirent`/`ino_t`/`off_t` ABI in libc 0.2.191
        // (`unix/linux_like/linux/uclibc/mod.rs`) was not verified
        // 1-to-1 against the layouts below, so uclibc targets fail
        // closed here instead of silently using a wrong layout.
        all(
            target_os = "linux",
            any(
                target_env = "gnu",
                target_env = "musl",
                target_env = "ohos"
            ),
            any(
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "powerpc64",
                target_arch = "riscv32",
                target_arch = "riscv64",
                target_arch = "s390x",
                target_arch = "loongarch64"
            )
        ),
        all(
            target_os = "android",
            any(
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "powerpc64",
                target_arch = "riscv32",
                target_arch = "riscv64",
                target_arch = "s390x",
                target_arch = "loongarch64"
            )
        ),
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd"
    ))
))]
compile_error!(
    "vaeljs-dbapi migrate: unsupported Unix target for pinned directory enumeration (verified open-flag constants unavailable); failing closed"
);

/// `O_NOFOLLOW`: BSD (apple/freebsd) `0x100`; Linux
/// aarch64/arm/powerpc64 `0x8000`; Linux
/// x86/x86_64/riscv32/riscv64/s390x/loongarch64 `0x20000`.
#[cfg(unix)]
const fn o_nofollow_flag() -> i32 {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "powerpc64"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "riscv32",
            target_arch = "riscv64",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    ))]
    {
        0x20000
    }
}

/// `O_DIRECTORY`: Linux aarch64/arm/powerpc64 `0x4000`; Linux
/// x86/x86_64/riscv32/riscv64/s390x/loongarch64 `0x10000`; macOS/iOS
/// `0x100000`; FreeBSD `0x20000`.
#[cfg(unix)]
const fn o_directory_flag() -> i32 {
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "powerpc64"
        )
    ))]
    {
        0x4000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "riscv32",
            target_arch = "riscv64",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    ))]
    {
        0x1_0000
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        0x0010_0000
    }
    #[cfg(target_os = "freebsd")]
    {
        0x0002_0000
    }
}

/// `O_CLOEXEC`: Linux (all supported arches) `0x80000`; macOS/iOS
/// `0x1000000`; FreeBSD `0x100000`.
#[cfg(unix)]
const fn o_cloexec_flag() -> i32 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        0x8_0000
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        0x0100_0000
    }
    #[cfg(target_os = "freebsd")]
    {
        0x0010_0000
    }
}

/// `O_NONBLOCK`: Linux (all supported arches) `0x800`; BSD `0x4`.
#[cfg(unix)]
const fn o_nonblock_flag() -> i32 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        0x0800
    }
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    {
        0x0004
    }
}

/// `F_DUPFD_CLOEXEC` for duplicating the pinned directory fd:
/// Linux `1030`; macOS/iOS `67`; FreeBSD `17` (libc 0.2.191).
#[cfg(unix)]
const fn f_dupfd_cloexec_flag() -> i32 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        1030
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        67
    }
    #[cfg(target_os = "freebsd")]
    {
        17
    }
}

// `openat(2)` is variadic in C (`mode_t` is read only for O_CREAT/O_TMPFILE,
// neither of which we pass). Declaring the variadic form keeps the ABI exact
// on x86_64 and aarch64 (System V / AAPCS64 variadic argument passing).
#[cfg(unix)]
#[allow(unsafe_code)]
unsafe extern "C" {
    fn openat(
        dirfd: std::ffi::c_int,
        pathname: *const std::ffi::c_char,
        flags: std::ffi::c_int,
        ...
    ) -> std::ffi::c_int;
    fn fcntl(fd: std::ffi::c_int, cmd: std::ffi::c_int, ...) -> std::ffi::c_int;
    // Symbol names verified against libc 0.2.191 `src/unix/mod.rs`: on
    // macOS x86_64 (and i386) the 64-bit-inode variants carry the
    // `$INODE64` suffix; macOS aarch64 uses plain `readdir`/`fdopendir`
    // (already 64-bit inode layout); FreeBSD 12+ uses plain names (the
    // `@FBSD_1.0` versioned symbols are only for FreeBSD 10/11).
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "fdopendir$INODE64"
    )]
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86"),
        link_name = "fdopendir$INODE64$UNIX2003"
    )]
    fn fdopendir(fd: std::ffi::c_int) -> *mut std::ffi::c_void;
    #[cfg_attr(
        all(target_os = "macos", any(target_arch = "x86", target_arch = "x86_64")),
        link_name = "readdir$INODE64"
    )]
    fn readdir(dirp: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn closedir(dirp: *mut std::ffi::c_void) -> std::ffi::c_int;
}

// Thread-local `errno` accessors, declared directly (no `libc` dependency
// is added): glibc/musl (including ohos, which dispatches to the musl
// modules in libc) expose `__errno_location`; Bionic/Android exposes
// `__errno` (there is no `__errno_location` symbol on Android); macOS/iOS/
// FreeBSD expose `__error`. Used to tell a genuine `readdir` error apart
// from end-of-directory (see `read_pinned_dir_entry_names`).
#[cfg(all(unix, target_os = "android"))]
#[allow(unsafe_code)]
unsafe extern "C" {
    fn __errno() -> *mut std::ffi::c_int;
}
#[cfg(all(unix, target_os = "linux"))]
#[allow(unsafe_code)]
unsafe extern "C" {
    fn __errno_location() -> *mut std::ffi::c_int;
}
#[cfg(all(
    unix,
    any(target_os = "macos", target_os = "ios", target_os = "freebsd")
))]
#[allow(unsafe_code)]
unsafe extern "C" {
    fn __error() -> *mut std::ffi::c_int;
}

/// Pointer to the calling thread's `errno`, or null on Unix targets
/// without a declared accessor above (null is treated as "unknown",
/// preserving EOF semantics there).
#[cfg(unix)]
#[allow(unsafe_code)]
fn errno_ptr() -> *mut std::ffi::c_int {
    #[cfg(target_os = "android")]
    {
        // SAFETY: `__errno` always returns a valid pointer to thread-local
        // storage on Bionic/Android.
        unsafe { __errno() }
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `__errno_location` always returns a valid pointer to
        // thread-local storage on glibc/musl (including ohos).
        unsafe { __errno_location() }
    }
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    {
        // SAFETY: `__error` always returns a valid pointer to
        // thread-local storage on macOS/iOS/FreeBSD.
        unsafe { __error() }
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd"
    )))]
    {
        std::ptr::null_mut()
    }
}

/// Maps a null `readdir` result to an error: `readdir` returns null both
/// at end-of-directory (errno unchanged, i.e. 0 after the pre-call reset)
/// and on error (errno set). A non-zero errno is a real I/O failure, not
/// EOF, and must never be silently treated as the end of the listing.
#[cfg(unix)]
fn readdir_null_error(errno_value: std::ffi::c_int) -> Option<MigrateError> {
    if errno_value != 0 {
        Some(MigrateError::io("could not read migration directory entry"))
    } else {
        None
    }
}

/// `struct dirent` layouts returned by `readdir`, verified against
/// libc 0.2.191: the shared Linux `dirent` uses the target's
/// `ino_t`/`off_t` (`linux_l4re_shared.rs`), so the 64-bit layout
/// `ino64+off64+reclen:u16+type:u8` (`d_reclen` at 16, name at 19) applies
/// on every 64-bit Linux target, on all musl targets (musl `ino_t`/`off_t`
/// are `u64`/`i64` at any pointer width), on ohos at any pointer width
/// (libc dispatches `target_env = "ohos"` to the musl modules, so
/// `armv7-unknown-linux-ohos` is also 64-bit), on Android at any pointer
/// width (its `dirent` is explicitly `u64`/`i64`), on 32-bit
/// `riscv32` gnu (its `ino_t` is `__ino64_t` and `off_t` is `i64`), and
/// on the two gnu targets libc routes through its 64-bit modules
/// despite a 32-bit pointer width: GNU x32 (`x86_64`,
/// `target_pointer_width = "32"`, `gnu/b64/x86_64/x32.rs` is only the
/// syscall table — `ino_t`/`off_t` come from `gnu/b64/mod.rs` as
/// `u64`/`i64`) and GNU AArch64 ILP32 (`aarch64`,
/// `target_pointer_width = "32"`, `gnu/b64/aarch64/ilp32.rs` likewise
/// leaves `ino_t`/`off_t` at the `gnu/b64` `u64`/`i64`).
/// Only remaining true 32-bit gnu (`target_pointer_width = "32"`,
/// `target_env = "gnu"`, arch not `riscv32`/`x86_64`/`aarch64`) uses
/// 32-bit `ino`/`off`
/// (name at 11); macOS/iOS (`readdir$INODE64` on x86_64, plain `readdir`
/// on aarch64 -- both the 64-bit layout) is
/// `ino:u64+seekoff:u64+reclen:u16+namlen:u16+type:u8` (name at 21);
/// FreeBSD >= 12 is
/// `fileno:u64+off:u64+reclen:u16+type:u8+pad+namlen:u16+pad` (name at
/// 24). Offsets are derived with `offset_of!` over these `#[repr(C)]`
/// definitions so they cannot drift from the field order.
#[cfg(unix)]
#[allow(dead_code)]
#[repr(C)]
struct LinuxDirent64 {
    d_ino: u64,
    d_off: i64,
    d_reclen: u16,
    d_type: u8,
    d_name: [std::ffi::c_char; 256],
}

#[cfg(unix)]
#[allow(dead_code)]
#[repr(C)]
struct LinuxDirent32 {
    d_ino: u32,
    d_off: i32,
    d_reclen: u16,
    d_type: u8,
    d_name: [std::ffi::c_char; 256],
}

#[cfg(unix)]
#[allow(dead_code)]
#[repr(C)]
struct MacOsDirent {
    d_ino: u64,
    d_seekoff: u64,
    d_reclen: u16,
    d_namlen: u16,
    d_type: u8,
    d_name: [std::ffi::c_char; 1024],
}

#[cfg(unix)]
#[allow(dead_code)]
#[repr(C)]
struct FreeBsdDirent {
    d_fileno: u64,
    d_off: i64,
    d_reclen: u16,
    d_type: u8,
    d_pad0: u8,
    d_namlen: u16,
    d_pad1: u16,
    d_name: [std::ffi::c_char; 256],
}

/// Field offsets needed to bound `d_name` strictly inside one `readdir`
/// record. `namlen_offset` is `Some` only on BSD/macOS layouts, where
/// `d_namlen` is the exact name length excluding the NUL terminator.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirentLayout {
    name_offset: usize,
    reclen_offset: usize,
    namlen_offset: Option<usize>,
}

/// The `readdir` record layout for this target; see the `#[repr(C)]`
/// definitions above (verified against libc 0.2.191).
#[cfg(unix)]
fn dirent_layout() -> DirentLayout {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        DirentLayout {
            name_offset: std::mem::offset_of!(MacOsDirent, d_name),
            reclen_offset: std::mem::offset_of!(MacOsDirent, d_reclen),
            namlen_offset: Some(std::mem::offset_of!(MacOsDirent, d_namlen)),
        }
    }
    #[cfg(target_os = "freebsd")]
    {
        DirentLayout {
            name_offset: std::mem::offset_of!(FreeBsdDirent, d_name),
            reclen_offset: std::mem::offset_of!(FreeBsdDirent, d_reclen),
            namlen_offset: Some(std::mem::offset_of!(FreeBsdDirent, d_namlen)),
        }
    }
    // 64-bit layout on every Linux/Android target except remaining true
    // 32-bit gnu (below): all 64-bit targets, all musl (any pointer
    // width), all ohos (`target_os = "linux"`, `target_env = "ohos"`,
    // any pointer width), all Android (any pointer width), 32-bit
    // riscv32 gnu, GNU x32 (`x86_64` + 32-bit pointers + gnu), and GNU
    // AArch64 ILP32 (`aarch64` + 32-bit pointers + gnu) — the last two
    // use libc's `gnu/b64` `ino_t`/`off_t` (`u64`/`i64`) despite their
    // 32-bit pointer width, so they must NOT fall into the 32-bit
    // layout below.
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(all(
            target_os = "linux",
            target_pointer_width = "32",
            target_env = "gnu",
            not(target_arch = "riscv32"),
            not(target_arch = "x86_64"),
            not(target_arch = "aarch64")
        ))
    ))]
    {
        DirentLayout {
            name_offset: std::mem::offset_of!(LinuxDirent64, d_name),
            reclen_offset: std::mem::offset_of!(LinuxDirent64, d_reclen),
            namlen_offset: None,
        }
    }
    // Only remaining true 32-bit gnu uses 32-bit `ino_t`/`off_t` (see
    // module docs above; riscv32 gnu, GNU x32, and GNU AArch64 ILP32
    // are 64-bit in libc and are excluded here).
    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "32",
        target_env = "gnu",
        not(target_arch = "riscv32"),
        not(target_arch = "x86_64"),
        not(target_arch = "aarch64")
    ))]
    {
        DirentLayout {
            name_offset: std::mem::offset_of!(LinuxDirent32, d_name),
            reclen_offset: std::mem::offset_of!(LinuxDirent32, d_reclen),
            namlen_offset: None,
        }
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        // Unsupported Unix target: fall back to the 64-bit Linux layout
        // rather than failing to compile; record bounds are still
        // validated against `d_reclen` before any name byte is read.
        DirentLayout {
            name_offset: std::mem::offset_of!(LinuxDirent64, d_name),
            reclen_offset: std::mem::offset_of!(LinuxDirent64, d_reclen),
            namlen_offset: None,
        }
    }
}

/// Extracts the entry name from one live `readdir` record at
/// `entry_ptr`, bounded strictly by the record's own `d_reclen` (never
/// by scanning a fixed platform buffer past `d_name`):
///
/// - Only the initialized header fields (`d_reclen`, and `d_namlen` on
///   BSD/macOS) are read, via unaligned loads at their verified
///   `offset_of!` offsets. No Rust slice is ever constructed over the C
///   record: `struct dirent` padding and the bytes past the NUL
///   terminator are uninitialized, so forming `&[u8]` over the whole
///   record would be UB. Name bytes are instead read one byte at a time with raw
///   pointer `read()`s starting at `d_name`.
/// - BSD/macOS (`d_namlen` present): require
///   `d_reclen >= d_name_offset` and `d_namlen <= d_reclen -
///   d_name_offset`, read exactly `d_namlen` bytes, and reject embedded
///   NULs (`d_namlen` is the exact length excluding the terminator).
/// - Linux: require `d_reclen >= d_name_offset`, then read at most
///   `d_reclen - d_name_offset` bytes stopping immediately at the first
///   NUL (a missing NUL within that span is a corrupt record).
///
/// Any inconsistency is a corrupt record and yields
/// [`MigrateError::io`].
///
/// # Safety
/// `entry_ptr` must point at a live `readdir` record whose header
/// fields are initialized and whose storage is valid for at least
/// `d_reclen` bytes (as reported by the record itself after the header
/// load), until the next `readdir`/`closedir` call on its stream.
#[cfg(unix)]
#[allow(unsafe_code)]
fn parse_dirent_name_at(
    entry_ptr: *const u8,
    layout: DirentLayout,
) -> Result<Vec<u8>, MigrateError> {
    let corrupt = || MigrateError::io("could not read migration directory entry");
    // SAFETY: per the safety contract above, the `d_reclen` field at its
    // verified offset lies within the live (initialized) header.
    let reclen = unsafe {
        entry_ptr
            .add(layout.reclen_offset)
            .cast::<u16>()
            .read_unaligned()
    } as usize;
    if reclen < layout.name_offset {
        return Err(corrupt());
    }
    if let Some(namlen_offset) = layout.namlen_offset {
        // SAFETY: `d_namlen` is an initialized header field at its
        // verified offset, within the first `name_offset` bytes.
        let namlen =
            unsafe { entry_ptr.add(namlen_offset).cast::<u16>().read_unaligned() } as usize;
        if namlen > reclen - layout.name_offset {
            return Err(corrupt());
        }
        let mut name = Vec::with_capacity(namlen);
        for i in 0..namlen {
            // SAFETY: `name_offset + i < reclen` by the check above, so
            // this byte lies within the live record; `read` copies the
            // single initialized `u8` out without forming a slice over
            // any padding.
            let byte = unsafe { entry_ptr.add(layout.name_offset + i).read() };
            if byte == 0 {
                return Err(corrupt());
            }
            name.push(byte);
        }
        Ok(name)
    } else {
        let mut name = Vec::new();
        for i in 0..(reclen - layout.name_offset) {
            // SAFETY: `name_offset + i < reclen`, within the live record.
            let byte = unsafe { entry_ptr.add(layout.name_offset + i).read() };
            if byte == 0 {
                return Ok(name);
            }
            name.push(byte);
        }
        // No NUL terminator within `reclen - name_offset`: corrupt.
        Err(corrupt())
    }
}

/// Test-only slice wrapper over [`parse_dirent_name_at`]: validates
/// that the claimed `d_reclen` fits inside the (fully initialized)
/// test record before delegating, so the raw-pointer reads stay in
/// bounds. Production code calls `parse_dirent_name_at` directly on
/// the live `readdir` record and never forms a slice over it.
#[cfg(all(unix, test))]
fn parse_dirent_name(record: &[u8], layout: DirentLayout) -> Result<Vec<u8>, MigrateError> {
    let corrupt = || MigrateError::io("could not read migration directory entry");
    let reclen_bytes = record
        .get(layout.reclen_offset..layout.reclen_offset + 2)
        .ok_or_else(corrupt)?;
    let reclen = u16::from_ne_bytes([reclen_bytes[0], reclen_bytes[1]]) as usize;
    if reclen > record.len() {
        return Err(corrupt());
    }
    parse_dirent_name_at(record.as_ptr(), layout)
}

/// Opens (and pins) a migration directory itself. On Unix the returned
/// handle's fd is the directory identity: later `openat` calls against it
/// cannot be redirected by replacing any component of the directory path.
#[cfg(unix)]
fn open_pinned_dir(dir: &Path) -> Result<File, MigrateError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut opts = OpenOptions::new();
    opts.read(true);
    let mut flags = o_nofollow_flag();
    flags |= o_directory_flag();
    flags |= o_cloexec_flag();
    if flags != 0 {
        opts.custom_flags(flags);
    }
    let file = opts
        .open(dir)
        .map_err(|_| MigrateError::io("could not open migrations directory"))?;
    let meta = file
        .metadata()
        .map_err(|_| MigrateError::io("could not inspect migrations directory"))?;
    if !meta.is_dir() {
        return Err(MigrateError::invalid("migrations path is not a directory"));
    }
    Ok(file)
}

/// Opens one migration file through a pinned directory fd with
/// `O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK`, eliminating parent-directory
/// replacement races between the directory check and the file open.
#[cfg(unix)]
#[allow(unsafe_code)]
fn open_regular_nofollow_at(
    dir_file: &File,
    entry_name: &std::ffi::OsStr,
) -> Result<(File, fs::Metadata), MigrateError> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    let name_bytes: Vec<u8> = {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt as _;
            entry_name.as_bytes().to_vec()
        }
        #[cfg(not(unix))]
        {
            Vec::new()
        }
    };
    if name_bytes.is_empty() || name_bytes.contains(&0) || name_bytes.contains(&b'/') {
        return Err(MigrateError::invalid(
            "migration entry must be a regular non-symlink file",
        ));
    }
    let mut c_name = name_bytes;
    c_name.push(0);
    let mut flags = o_nofollow_flag();
    flags |= o_cloexec_flag();
    flags |= o_nonblock_flag();
    // O_RDONLY is 0 on all supported Unix targets. The trailing mode
    // argument is required by the variadic C ABI even though it is ignored
    // without O_CREAT/O_TMPFILE.
    let fd = unsafe {
        openat(
            dir_file.as_raw_fd(),
            c_name.as_ptr().cast::<std::ffi::c_char>(),
            flags,
            0 as std::ffi::c_int,
        )
    };
    if fd < 0 {
        // ELOOP (40 on Linux/BSD, 62 on macOS/BSD variants) means the entry
        // is a symlink rejected by O_NOFOLLOW: an invalid migration, not an
        // I/O failure.
        if matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(40 | 62)
        ) {
            return Err(MigrateError::invalid(
                "migration entry must be a regular non-symlink file",
            ));
        }
        return Err(MigrateError::io("could not open migration file"));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file
        .metadata()
        .map_err(|_| MigrateError::io("could not inspect migration file"))?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(MigrateError::invalid(
            "migration entry must be a regular non-symlink file",
        ));
    }
    Ok((file, meta))
}

/// RAII owner for a `DIR*` from `fdopendir`; always `closedir`s so the
/// duplicated directory fd cannot leak.
#[cfg(unix)]
struct DirGuard(*mut std::ffi::c_void);

#[cfg(unix)]
impl Drop for DirGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a live `DIR*` returned by `fdopendir` and
            // owned solely by this guard; `closedir` releases it (and the
            // fd it owns) exactly once.
            unsafe {
                closedir(self.0);
            }
        }
    }
}

/// Enumerates entry names directly from the pinned directory fd: the fd is
/// duplicated with `F_DUPFD_CLOEXEC`, identity-checked against the pinned
/// directory via `fstat` metadata (dev+ino), then handed to `fdopendir` /
/// `readdir`. The directory pathname is never re-opened for enumeration,
/// so replacing any path component after pinning cannot redirect the
/// listing.
#[cfg(unix)]
#[allow(unsafe_code)]
fn read_pinned_dir_entry_names(pinned_dir: &File) -> Result<Vec<std::ffi::OsString>, MigrateError> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _, IntoRawFd as _};
    use std::os::unix::ffi::OsStringExt as _;

    // SAFETY: `fcntl(F_DUPFD_CLOEXEC)` on a live directory fd returns a new
    // cloexec fd referring to the same open file description (or -1).
    let dup_fd = unsafe {
        fcntl(
            pinned_dir.as_raw_fd(),
            f_dupfd_cloexec_flag(),
            0 as std::ffi::c_int,
        )
    };
    if dup_fd < 0 {
        return Err(MigrateError::io("could not read migrations directory"));
    }
    let dup_file = unsafe { File::from_raw_fd(dup_fd) };
    let pinned_meta = pinned_dir
        .metadata()
        .map_err(|_| MigrateError::io("could not inspect migrations directory"))?;
    let dup_meta = dup_file
        .metadata()
        .map_err(|_| MigrateError::io("could not inspect migrations directory"))?;
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pinned_meta.dev(), pinned_meta.ino()) != (dup_meta.dev(), dup_meta.ino())
            || !dup_meta.is_dir()
        {
            return Err(MigrateError::io("could not read migrations directory"));
        }
    }
    // `fdopendir` takes ownership of the duplicated fd.
    let owned_fd = dup_file.into_raw_fd();
    // SAFETY: `owned_fd` is a live directory fd owned by this call;
    // `fdopendir` either takes ownership (closed by `closedir` in
    // `DirGuard`) or, on null return, leaves the fd open, so close it here
    // in that case only.
    let dirp = unsafe { fdopendir(owned_fd) };
    if dirp.is_null() {
        let borrowed = unsafe { File::from_raw_fd(owned_fd) };
        drop(borrowed);
        return Err(MigrateError::io("could not read migrations directory"));
    }
    let guard = DirGuard(dirp);
    let layout = dirent_layout();
    let err_ptr = errno_ptr();
    let mut names = Vec::new();
    loop {
        // Reset errno immediately before every call so a null return can
        // be classified: non-zero errno after the call is a genuine
        // `readdir` error, not end-of-directory.
        #[allow(unsafe_code)]
        if !err_ptr.is_null() {
            // SAFETY: `err_ptr` points at this thread's errno storage
            // (see `errno_ptr`); writing 0 before the call is the
            // documented `readdir` error-detection idiom.
            unsafe {
                *err_ptr = 0;
            }
        }
        // SAFETY: `guard.0` is a live `DIR*`; each `readdir` result points
        // into storage owned by the stream and stays valid until the next
        // `readdir`/`closedir` call, so the name bytes are copied out
        // immediately below before iterating.
        let entry = unsafe { readdir(guard.0) };
        if entry.is_null() {
            #[allow(unsafe_code)]
            let errno_value = if err_ptr.is_null() {
                0
            } else {
                // SAFETY: same thread-local errno storage as the reset
                // above; read before `closedir` (in `DirGuard::drop`)
                // can overwrite it.
                unsafe { *err_ptr }
            };
            if let Some(error) = readdir_null_error(errno_value) {
                return Err(error);
            }
            break;
        }
        // Bound the record strictly by its own `d_reclen`, read inside
        // `parse_dirent_name_at` with unaligned loads of the initialized
        // header fields only. No `&[u8]` is formed over the C record:
        // its padding bytes and the bytes past the NUL terminator are
        // uninitialized, so a slice over `[entry, entry + reclen)` would
        // be UB. Name bytes are copied out one at a time below, before
        // the next `readdir` call.
        // SAFETY: `entry` is a live record of at least the header size
        // whose storage stays valid until the next `readdir`/`closedir`
        // call on this stream; the name is fully copied out here.
        #[allow(unsafe_code)]
        let name_bytes = parse_dirent_name_at(entry.cast::<u8>(), layout)?;
        if name_bytes == b"." || name_bytes == b".." {
            continue;
        }
        // Enforce the file-count cap during enumeration, before any
        // unbounded allocation: the `(MAX + 1)`-th real entry fails here
        // instead of after collecting the whole (attacker-sized) listing.
        if names.len() >= MAX_MIGRATION_FILES {
            return Err(MigrateError::invalid(
                "migrations directory exceeds 1,024 file limit",
            ));
        }
        names.push(std::ffi::OsString::from_vec(name_bytes));
    }
    drop(guard);
    Ok(names)
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

#[cfg(not(unix))]
fn open_regular_nofollow(path: &Path) -> Result<(File, fs::Metadata), MigrateError> {
    let pre_meta = fs::symlink_metadata(path)
        .map_err(|_| MigrateError::io("could not stat migration file"))?;
    if is_symlink_or_reparse(&pre_meta) || !pre_meta.is_file() {
        return Err(MigrateError::invalid(
            "migration entry must be a regular non-symlink file",
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let flags = o_nofollow_flag();
        if flags != 0 {
            opts.custom_flags(flags);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts
        .open(path)
        .map_err(|_| MigrateError::io("could not open migration file"))?;
    let post_meta = file
        .metadata()
        .map_err(|_| MigrateError::io("could not inspect migration file"))?;
    if is_symlink_or_reparse(&post_meta) || !post_meta.is_file() {
        return Err(MigrateError::invalid(
            "migration entry must be a regular non-symlink file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (post_meta.dev(), post_meta.ino()) {
            return Err(MigrateError::invalid(
                "migration file changed concurrently during open",
            ));
        }
    }
    Ok((file, post_meta))
}

#[cfg(not(unix))]
fn read_bounded_sql_file(canonical_dir: &Path, path: &Path) -> Result<String, MigrateError> {
    let _ = canonical_dir;
    let (file, meta) = open_regular_nofollow(path)?;
    read_bounded_sql_opened(file, meta)
}

#[cfg(unix)]
fn read_bounded_sql_file_at(
    dir_file: &File,
    entry_name: &std::ffi::OsStr,
) -> Result<String, MigrateError> {
    let (file, meta) = open_regular_nofollow_at(dir_file, entry_name)?;
    read_bounded_sql_opened(file, meta)
}

fn read_bounded_sql_opened(file: File, meta: fs::Metadata) -> Result<String, MigrateError> {
    if meta.len() > MAX_MIGRATION_FILE_BYTES as u64 {
        return Err(MigrateError::invalid("migration file exceeds 4 MiB limit"));
    }

    let mut bytes = Vec::new();
    file.take(MAX_MIGRATION_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| MigrateError::io("could not read migration file"))?;
    if bytes.len() > MAX_MIGRATION_FILE_BYTES {
        return Err(MigrateError::invalid("migration file exceeds 4 MiB limit"));
    }
    if bytes.contains(&0) {
        return Err(MigrateError::invalid(
            "migration SQL must not contain NUL bytes",
        ));
    }
    String::from_utf8(bytes).map_err(|_| MigrateError::invalid("migration file is not valid UTF-8"))
}

fn parse_single_file_directives(content: &str) -> Result<(String, Option<String>), MigrateError> {
    #[derive(Clone, Copy, PartialEq)]
    enum Section {
        BeforeUp,
        Up,
        Down,
    }

    let mut section = Section::BeforeUp;
    let mut up_buf = String::new();
    let mut down_buf = String::new();
    let mut saw_down = false;

    for raw_line in content.split_inclusive('\n') {
        let trimmed = raw_line.trim();
        if trimmed == "-- migrate:up" {
            match section {
                Section::BeforeUp => section = Section::Up,
                Section::Up | Section::Down => {
                    return Err(MigrateError::invalid(
                        "duplicate or out-of-order `-- migrate:up` directive",
                    ));
                }
            }
            continue;
        }
        if trimmed == "-- migrate:down" {
            match section {
                Section::BeforeUp => {
                    return Err(MigrateError::invalid(
                        "`-- migrate:down` appeared before `-- migrate:up`",
                    ));
                }
                Section::Up => {
                    section = Section::Down;
                    saw_down = true;
                }
                Section::Down => {
                    return Err(MigrateError::invalid(
                        "duplicate `-- migrate:down` directive",
                    ));
                }
            }
            continue;
        }

        match section {
            Section::BeforeUp => {
                if !trimmed.is_empty() && !trimmed.starts_with("--") {
                    return Err(MigrateError::invalid(
                        "single-file migration contains SQL before `-- migrate:up`",
                    ));
                }
            }
            Section::Up => up_buf.push_str(raw_line),
            Section::Down => down_buf.push_str(raw_line),
        }
    }

    if section == Section::BeforeUp {
        return Err(MigrateError::invalid(
            "single-file migration is missing `-- migrate:up` directive",
        ));
    }
    if up_buf.trim().is_empty() {
        return Err(MigrateError::invalid("migration up SQL must not be empty"));
    }
    let down = if saw_down {
        if down_buf.trim().is_empty() {
            return Err(MigrateError::invalid(
                "`-- migrate:down` section must not be empty",
            ));
        }
        Some(down_buf)
    } else {
        None
    };

    Ok((up_buf, down))
}

fn validate_binding_map(
    bindings: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Identifier>, MigrateError> {
    let mut out = BTreeMap::new();
    let mut seen_targets = BTreeSet::new();
    for (k, v) in bindings {
        if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(MigrateError::invalid(
                "binding placeholder key must be non-empty ASCII [A-Za-z0-9_]",
            ));
        }
        let id = Identifier::new(v.clone()).map_err(MigrateError::from)?;
        if !seen_targets.insert(v.clone()) {
            return Err(MigrateError::from(CoreMigrationError::IdentifierCollision));
        }
        out.insert(k.clone(), id);
    }
    Ok(out)
}

fn compute_binding_fingerprint(
    bindings: &BTreeMap<String, Identifier>,
    dialect: MigrationDialect,
) -> Result<String, MigrateError> {
    if bindings.is_empty() {
        let (_, fp) = bind_identifiers("", bindings, dialect).map_err(MigrateError::from)?;
        return Ok(fp);
    }
    let synthetic: String = bindings
        .keys()
        .map(|k| format!("{{{{{k}}}}}"))
        .collect::<Vec<_>>()
        .join(" ");
    let (_, fp) = bind_identifiers(&synthetic, bindings, dialect).map_err(MigrateError::from)?;
    Ok(fp)
}

fn apply_bindings_to_sql(
    sql: &str,
    bindings: &BTreeMap<String, Identifier>,
    dialect: MigrationDialect,
) -> Result<String, MigrateError> {
    if bindings.is_empty() {
        if sql.contains("{{") {
            return Err(MigrateError::invalid(
                "migration SQL contains `{{...}}` placeholder without bindings",
            ));
        }
        return Ok(sql.to_owned());
    }
    if !sql.contains("{{") {
        return Ok(sql.to_owned());
    }

    // Collect only keys referenced as `{{key}}` in `sql` so migrations that do not
    // reference every binding key still validate cleanly while `bind_identifiers`
    // still rejects `{{key}}` in strings/comments or unknown `{{keys}}`.
    let mut used_subset = BTreeMap::new();
    for (k, v) in bindings {
        let needle = format!("{{{{{k}}}}}");
        if sql.contains(&needle) {
            used_subset.insert(k.clone(), v.clone());
        }
    }
    if used_subset.is_empty() {
        // Contains `{{` that is not a known key -> let `bind_identifiers` reject it.
        let (rendered, _) =
            bind_identifiers(sql, &BTreeMap::new(), dialect).map_err(MigrateError::from)?;
        return Ok(rendered);
    }
    let (rendered, _) = bind_identifiers(sql, &used_subset, dialect).map_err(MigrateError::from)?;
    Ok(rendered)
}

/// Loads and validates all migrations in `dir`.
///
/// # Errors
/// Returns [`MigrateError`] on missing/non-directory `dir`, symlink escapes,
/// file count (`> 1_024`) or size (`> 4 MiB`) limit violations, invalid filenames,
/// mixed single+paired versions, duplicate versions or names, invalid directives,
/// empty SQL, invalid baseline, or invalid binding templates.
pub fn load_migrations_dir(
    dir: &Path,
    opts: &LoadOptions,
) -> Result<Vec<MigrationDef>, MigrateError> {
    let meta = fs::symlink_metadata(dir)
        .map_err(|_| MigrateError::io("migrations directory does not exist"))?;
    if meta.file_type().is_symlink() {
        return Err(MigrateError::invalid(
            "migrations directory path must not be a symlink",
        ));
    }
    if !meta.is_dir() {
        return Err(MigrateError::invalid("migrations path is not a directory"));
    }
    let canonical_dir = fs::canonicalize(dir)
        .map_err(|_| MigrateError::io("could not resolve migrations directory"))?;

    #[cfg(unix)]
    let pinned_dir = open_pinned_dir(&canonical_dir)?;
    #[cfg(not(unix))]
    let _pinned_unneeded: Option<()> = None;

    // Enumerate from the pinned directory handle on Unix (never
    // re-opening the directory pathname); plain `read_dir` elsewhere.
    #[cfg(unix)]
    let entry_names = read_pinned_dir_entry_names(&pinned_dir)?;
    #[cfg(not(unix))]
    let entry_names: Vec<std::ffi::OsString> = {
        let read_dir = fs::read_dir(&canonical_dir)
            .map_err(|_| MigrateError::io("could not read migrations directory"))?;
        let mut names = Vec::new();
        for entry_res in read_dir {
            let entry =
                entry_res.map_err(|_| MigrateError::io("could not read directory entry"))?;
            // Enforce the file-count cap while streaming the listing,
            // before pushing into the Vec (mirrors the Unix path).
            if names.len() >= MAX_MIGRATION_FILES {
                return Err(MigrateError::invalid(
                    "migrations directory exceeds 1,024 file limit",
                ));
            }
            names.push(entry.file_name());
        }
        names
    };

    struct PendingPair {
        name: String,
        up: Option<String>,
        down: Option<String>,
        single: Option<(String, Option<String>)>,
    }

    let mut by_version: BTreeMap<u64, PendingPair> = BTreeMap::new();
    let mut entry_count = 0usize;
    let mut total_bytes = 0usize;

    for file_name_os in entry_names {
        entry_count += 1;
        if entry_count > MAX_MIGRATION_FILES {
            return Err(MigrateError::invalid(
                "migrations directory exceeds 1,024 file limit",
            ));
        }
        let Some(file_name) = file_name_os.to_str() else {
            return Err(MigrateError::invalid(
                "migration filename is not valid UTF-8",
            ));
        };
        let Some((version, name, kind)) = parse_migration_filename(file_name)? else {
            continue;
        };
        #[cfg(unix)]
        let content = read_bounded_sql_file_at(&pinned_dir, &file_name_os)?;
        #[cfg(not(unix))]
        let content = {
            let path = canonical_dir.join(&file_name_os);
            read_bounded_sql_file(&canonical_dir, &path)?
        };
        total_bytes = total_bytes
            .checked_add(content.len())
            .filter(|&n| n <= MAX_TOTAL_MIGRATION_BYTES)
            .ok_or_else(|| MigrateError::invalid("migrations exceed 32 MiB aggregate limit"))?;

        let slot = by_version.entry(version).or_insert_with(|| PendingPair {
            name: name.clone(),
            up: None,
            down: None,
            single: None,
        });

        if slot.name != name {
            return Err(MigrateError::invalid(
                "conflicting migration names for the same version",
            ));
        }

        match kind {
            FileKind::Single => {
                if slot.up.is_some() || slot.down.is_some() || slot.single.is_some() {
                    return Err(MigrateError::invalid(
                        "cannot mix single-file and paired migrations or duplicate version",
                    ));
                }
                let parsed = parse_single_file_directives(&content)?;
                slot.single = Some(parsed);
            }
            FileKind::Up => {
                if slot.single.is_some() || slot.up.is_some() {
                    return Err(MigrateError::invalid(
                        "duplicate `.up.sql` or mixed single-file migration for version",
                    ));
                }
                if content.trim().is_empty() {
                    return Err(MigrateError::invalid("migration up SQL must not be empty"));
                }
                slot.up = Some(content);
            }
            FileKind::Down => {
                if slot.single.is_some() || slot.down.is_some() {
                    return Err(MigrateError::invalid(
                        "duplicate `.down.sql` or mixed single-file migration for version",
                    ));
                }
                if content.trim().is_empty() {
                    return Err(MigrateError::invalid(
                        "migration down SQL must not be empty",
                    ));
                }
                slot.down = Some(content);
            }
        }
    }

    let binding_ids = validate_binding_map(&opts.bindings)?;
    let mut defs = Vec::with_capacity(by_version.len());
    let mut seen_names = BTreeSet::new();

    for (version, entry) in by_version {
        if !seen_names.insert(entry.name.clone()) {
            return Err(MigrateError::invalid("duplicate migration name"));
        }
        let (raw_up, raw_down, format) = if let Some((up, down)) = entry.single {
            (up, down, MigrationFormat::SingleFile)
        } else {
            let Some(up) = entry.up else {
                return Err(MigrateError::invalid(
                    "`.down.sql` file has no matching `.up.sql` file",
                ));
            };
            (up, entry.down, MigrationFormat::Paired)
        };

        let is_baseline = opts.baseline_version == Some(version);
        if is_baseline && !defs.is_empty() {
            return Err(MigrateError::from(CoreMigrationError::InvalidBaseline));
        }

        let (final_up, final_down, bound_driver) = if let Some(driver) = opts.dialect {
            let d = to_migration_dialect(driver);
            let up = apply_bindings_to_sql(&raw_up, &binding_ids, d)?;
            let down = raw_down
                .as_deref()
                .map(|s| apply_bindings_to_sql(s, &binding_ids, d))
                .transpose()?;
            (
                up,
                down,
                if binding_ids.is_empty() {
                    None
                } else {
                    Some(driver)
                },
            )
        } else {
            (raw_up, raw_down, None)
        };

        let mut mig = Migration::new(
            version,
            entry.name.clone(),
            final_up.clone(),
            final_down.clone(),
        )
        .map_err(MigrateError::from)?;
        if is_baseline {
            mig = mig.into_baseline();
        }
        defs.push(MigrationDef {
            version,
            name: entry.name,
            up_sql: final_up,
            down_sql: final_down,
            checksum: mig.checksum().to_owned(),
            baseline: is_baseline,
            format,
            bound_driver,
        });
    }

    if let Some(bv) = opts.baseline_version
        && !defs.iter().any(|d| d.version == bv)
    {
        return Err(MigrateError::from(CoreMigrationError::InvalidBaseline));
    }

    Ok(defs)
}

/// Creates the next sequential migration files inside `dir`.
///
/// # Errors
/// Returns [`MigrateError`] if `name` is invalid, `dir` contains invalid or
/// symlinking entries, or file creation fails.
pub fn scaffold_migration(
    dir: &Path,
    name: &str,
    opts: &ScaffoldOptions,
) -> Result<ScaffoldedMigration, MigrateError> {
    if !is_valid_migration_name(name) {
        return Err(MigrateError::invalid(
            "migration name must start with alphanumeric and contain only [a-zA-Z0-9_-]",
        ));
    }

    if dir.exists() {
        let meta = fs::symlink_metadata(dir)
            .map_err(|_| MigrateError::io("could not stat migrations directory"))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(MigrateError::invalid(
                "migrations target must be a real directory",
            ));
        }
    } else {
        fs::create_dir_all(dir)
            .map_err(|_| MigrateError::io("could not create migrations directory"))?;
    }

    let mut max_version = 0u64;
    let mut entry_count = 0usize;
    for entry_res in
        fs::read_dir(dir).map_err(|_| MigrateError::io("could not read migrations directory"))?
    {
        entry_count += 1;
        if entry_count > MAX_MIGRATION_FILES {
            return Err(MigrateError::invalid(
                "migrations directory exceeds 1,024 file limit",
            ));
        }
        let entry = entry_res.map_err(|_| MigrateError::io("could not read directory entry"))?;
        let Some(fname) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Some((version, _, _)) = parse_migration_filename(&fname)? {
            max_version = max_version.max(version);
        }
    }

    let next_version = max_version
        .checked_add(1)
        .filter(|&v| v <= i64::MAX as u64)
        .ok_or_else(|| MigrateError::invalid("migration version limit reached"))?;

    let prefix = format!("{next_version:04}_{name}");
    let mut created_paths = Vec::new();

    if opts.single_file {
        let path = dir.join(format!("{prefix}.sql"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| MigrateError::io("could not create migration file"))?;
        let body = if opts.no_down {
            "-- migrate:up\n-- Add up migration SQL here.\n"
        } else {
            "-- migrate:up\n-- Add up migration SQL here.\n\n-- migrate:down\n-- Add down migration SQL here.\n"
        };
        file.write_all(body.as_bytes())
            .map_err(|_| MigrateError::io("could not write migration file"))?;
        created_paths.push(path);
    } else {
        let up_path = dir.join(format!("{prefix}.up.sql"));
        let mut up_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&up_path)
            .map_err(|_| MigrateError::io("could not create up migration file"))?;
        up_file
            .write_all(b"-- Add up migration SQL here.\n")
            .map_err(|_| MigrateError::io("could not write up migration file"))?;
        created_paths.push(up_path);

        if !opts.no_down {
            let down_path = dir.join(format!("{prefix}.down.sql"));
            let mut down_file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&down_path)
                .map_err(|_| MigrateError::io("could not create down migration file"))?;
            down_file
                .write_all(b"-- Add down migration SQL here.\n")
                .map_err(|_| MigrateError::io("could not write down migration file"))?;
            created_paths.push(down_path);
        }
    }

    Ok(ScaffoldedMigration {
        version: next_version,
        name: name.to_owned(),
        created_paths,
    })
}

struct CompiledMigrations {
    items: Vec<MigrationDef>,
    native: Vec<Migration>,
    migrations: Migrations,
    binding_fingerprint: String,
}

fn resolve_source(
    source: MigrationSource<'_>,
    bindings: &BTreeMap<String, String>,
    baseline_version: Option<u64>,
    driver: Option<Driver>,
) -> Result<Vec<MigrationDef>, MigrateError> {
    match source {
        MigrationSource::Dir(dir) => load_migrations_dir(
            dir,
            &LoadOptions {
                bindings: bindings.clone(),
                baseline_version,
                dialect: driver,
            },
        ),
        MigrationSource::Loaded(defs) => {
            if defs.len() > MAX_MIGRATION_FILES {
                return Err(MigrateError::invalid("too many migrations supplied"));
            }
            let mut out = Vec::with_capacity(defs.len());
            for def in defs {
                let mut d = def.clone();
                if let Some(bv) = baseline_version {
                    d.baseline = d.version == bv;
                }
                out.push(d);
            }
            if let Some(bv) = baseline_version
                && !out.iter().any(|d| d.version == bv)
            {
                return Err(MigrateError::from(CoreMigrationError::InvalidBaseline));
            }
            Ok(out)
        }
        MigrationSource::Prepared(prepared) => Ok(prepared.compiled.items.clone()),
    }
}

/// Resolves, binds, hashes, and validates migrations synchronously.
///
/// Intended for offloading CPU-bound SHA-256 hashing and filesystem loading onto
/// a blocking worker thread before calling async migration runners with
/// [`MigrationSource::Prepared`].
///
/// # Errors
/// Returns [`MigrateError`] on invalid configuration, I/O failure, binding error,
/// or invalid migration SQL.
pub fn prepare_migrations(
    source: MigrationSource<'_>,
    bindings: &BTreeMap<String, String>,
    baseline_version: Option<u64>,
    driver: Option<Driver>,
) -> Result<PreparedMigrations, MigrateError> {
    let defs = resolve_source(source, bindings, baseline_version, driver)?;
    let resolved_driver = match driver {
        Some(d) => d,
        None => defs
            .iter()
            .find_map(|d| d.bound_driver)
            .unwrap_or(Driver::Sqlite),
    };
    let compiled = compile_migrations(defs, resolved_driver, bindings)?;
    Ok(PreparedMigrations {
        driver: resolved_driver,
        baseline_version,
        compiled: Arc::new(compiled),
    })
}

/// Resolves, binds, hashes, and validates flatten inputs synchronously.
///
/// Intended for offloading CPU-bound SHA-256 hashing and filesystem loading onto
/// a blocking worker thread before calling [`flatten`].
///
/// # Errors
/// Returns [`MigrateError`] on invalid configuration, I/O failure, binding error,
/// or invalid baseline/legacy SQL.
pub fn prepare_flatten_inputs(
    legacy: MigrationSource<'_>,
    legacy_max_version: Option<u64>,
    baseline: FlattenBaseline<'_>,
    bindings: &BTreeMap<String, String>,
    driver: Driver,
) -> Result<(PreparedMigrations, PreparedFlattenBaseline), MigrateError> {
    let baseline_mig = compile_flatten_baseline(baseline, bindings, driver)?;
    let baseline_ver = baseline_mig.version();
    let mut legacy_defs = resolve_source(legacy, bindings, None, Some(driver))?;
    if let Some(max_ver) = legacy_max_version {
        legacy_defs.retain(|d| d.version <= max_ver);
    } else {
        legacy_defs.retain(|d| d.version < baseline_ver);
    }
    for d in &mut legacy_defs {
        d.baseline = false;
    }
    let compiled_legacy = compile_migrations(legacy_defs, driver, bindings)?;
    let binding_fingerprint = compiled_legacy.binding_fingerprint.clone();
    Ok((
        PreparedMigrations {
            driver,
            baseline_version: None,
            compiled: Arc::new(compiled_legacy),
        },
        PreparedFlattenBaseline {
            driver,
            binding_fingerprint,
            baseline: baseline_mig,
        },
    ))
}

fn compile_flatten_baseline(
    baseline: FlattenBaseline<'_>,
    bindings: &BTreeMap<String, String>,
    driver: Driver,
) -> Result<Migration, MigrateError> {
    let dialect = to_migration_dialect(driver);
    let binding_ids = validate_binding_map(bindings)?;
    let expected_fp = compute_binding_fingerprint(&binding_ids, dialect)?;
    let baseline_def = match baseline {
        FlattenBaseline::Prepared(prep) => {
            if prep.driver != driver || prep.binding_fingerprint != expected_fp {
                return Err(MigrateError::config(
                    "prepared flatten baseline does not match target driver or bindings",
                ));
            }
            return Ok(prep.baseline.clone());
        }
        FlattenBaseline::File(path) => load_single_baseline_file(path)?,
        FlattenBaseline::Loaded(def) => {
            let mut d = def.clone();
            d.baseline = true;
            d.down_sql = None;
            d
        }
    };
    let bound_baseline_up = match baseline_def.bound_driver {
        Some(d) if d == driver => baseline_def.up_sql.clone(),
        Some(_) => {
            return Err(MigrateError::config(
                "baseline migration bindings were compiled for a different dialect",
            ));
        }
        None => apply_bindings_to_sql(&baseline_def.up_sql, &binding_ids, dialect)?,
    };
    let mig = Migration::new(
        baseline_def.version,
        baseline_def.name,
        bound_baseline_up,
        None,
    )
    .map_err(MigrateError::from)?
    .into_baseline();
    Ok(mig)
}

fn resolve_and_compile(
    source: MigrationSource<'_>,
    bindings: &BTreeMap<String, String>,
    baseline_version: Option<u64>,
    driver: Driver,
) -> Result<Arc<CompiledMigrations>, MigrateError> {
    if let MigrationSource::Prepared(prepared) = source {
        let dialect = to_migration_dialect(driver);
        let binding_ids = validate_binding_map(bindings)?;
        let expected_fp = compute_binding_fingerprint(&binding_ids, dialect)?;
        if prepared.driver != driver
            || prepared.baseline_version != baseline_version
            || prepared.compiled.binding_fingerprint != expected_fp
        {
            return Err(MigrateError::config(
                "prepared migrations do not match target driver or options",
            ));
        }
        return Ok(Arc::clone(&prepared.compiled));
    }
    let defs = resolve_source(source, bindings, baseline_version, Some(driver))?;
    Ok(Arc::new(compile_migrations(defs, driver, bindings)?))
}

fn compile_migrations(
    defs: Vec<MigrationDef>,
    driver: Driver,
    bindings: &BTreeMap<String, String>,
) -> Result<CompiledMigrations, MigrateError> {
    let dialect = to_migration_dialect(driver);
    let binding_ids = validate_binding_map(bindings)?;
    let binding_fingerprint = compute_binding_fingerprint(&binding_ids, dialect)?;

    let mut items = Vec::with_capacity(defs.len());
    let mut native = Vec::with_capacity(defs.len());
    let mut total_bytes = 0usize;

    for mut def in defs {
        if def.version == 0 || def.version > i64::MAX as u64 {
            return Err(MigrateError::invalid(
                "migration version must be between 1 and i64::MAX",
            ));
        }
        if !is_valid_migration_name(&def.name) {
            return Err(MigrateError::invalid("migration name is invalid"));
        }
        if def.up_sql.contains('\0') || def.down_sql.as_deref().is_some_and(|s| s.contains('\0')) {
            return Err(MigrateError::invalid(
                "migration SQL must not contain NUL bytes",
            ));
        }
        let down_len = def.down_sql.as_ref().map_or(0, String::len);
        if def.up_sql.len() > MAX_MIGRATION_FILE_BYTES || down_len > MAX_MIGRATION_FILE_BYTES {
            return Err(MigrateError::invalid("migration SQL exceeds 4 MiB limit"));
        }
        let entry_bytes = def
            .up_sql
            .len()
            .checked_add(down_len)
            .ok_or_else(|| MigrateError::invalid("migrations exceed 32 MiB aggregate limit"))?;
        total_bytes = total_bytes
            .checked_add(entry_bytes)
            .filter(|&n| n <= MAX_TOTAL_MIGRATION_BYTES)
            .ok_or_else(|| MigrateError::invalid("migrations exceed 32 MiB aggregate limit"))?;

        let (bound_up, bound_down, bound_driver, changed) = match def.bound_driver {
            Some(already_driver) => {
                if already_driver != driver {
                    return Err(MigrateError::config(
                        "loaded migration bindings were compiled for a different dialect",
                    ));
                }
                (
                    def.up_sql.clone(),
                    def.down_sql.clone(),
                    Some(driver),
                    false,
                )
            }
            None => {
                let up = apply_bindings_to_sql(&def.up_sql, &binding_ids, dialect)?;
                let down = def
                    .down_sql
                    .as_deref()
                    .map(|s| apply_bindings_to_sql(s, &binding_ids, dialect))
                    .transpose()?;
                let changed = up != def.up_sql || down != def.down_sql;
                (
                    up,
                    down,
                    if binding_ids.is_empty() {
                        None
                    } else {
                        Some(driver)
                    },
                    changed,
                )
            }
        };

        // Verify caller-supplied checksum hasn't been tampered with before applying bindings,
        // without double-hashing when bindings did not alter the SQL.
        if changed && !def.checksum.is_empty() {
            let mut raw_mig = Migration::new(
                def.version,
                def.name.clone(),
                def.up_sql.clone(),
                def.down_sql.clone(),
            )
            .map_err(MigrateError::from)?;
            if def.baseline {
                raw_mig = raw_mig.into_baseline();
            }
            if raw_mig.checksum() != def.checksum {
                return Err(MigrateError::invalid(
                    "loaded migration checksum does not match its SQL definition",
                ));
            }
        }

        let mut mig = Migration::new(
            def.version,
            def.name.clone(),
            bound_up.clone(),
            bound_down.clone(),
        )
        .map_err(MigrateError::from)?;
        if def.baseline {
            mig = mig.into_baseline();
        }
        if !changed && !def.checksum.is_empty() && mig.checksum() != def.checksum {
            return Err(MigrateError::invalid(
                "loaded migration checksum does not match its SQL definition",
            ));
        }

        def.up_sql = bound_up;
        def.down_sql = bound_down;
        def.checksum = mig.checksum().to_owned();
        def.bound_driver = bound_driver;

        native.push(mig);
        items.push(def);
    }

    let migrations = Migrations::new(native.clone()).map_err(MigrateError::from)?;
    items.sort_by_key(|d| d.version);

    Ok(CompiledMigrations {
        items,
        native,
        migrations,
        binding_fingerprint,
    })
}

impl MigrationTarget<'_> {
    #[must_use]
    const fn driver(&self) -> Driver {
        match self {
            Self::Db(db) => db.driver(),
            Self::Config(cfg) => cfg.driver(),
        }
    }
}

const fn ensure_driver_available(driver: Driver) -> Result<(), MigrateError> {
    let available = match driver {
        Driver::Sqlite => cfg!(feature = "sqlite"),
        Driver::Postgres => cfg!(feature = "postgres"),
        Driver::MySql => cfg!(feature = "mysql"),
        Driver::MariaDb => cfg!(feature = "mariadb"),
        Driver::Mssql => cfg!(feature = "mssql"),
    };
    if available {
        Ok(())
    } else {
        Err(MigrateError::driver_unavailable())
    }
}

#[cfg_attr(
    not(any(feature = "mysql", feature = "mariadb", test)),
    allow(dead_code)
)]
fn validate_mysql_database_name(database: &str) -> Result<(), MigrateError> {
    let bytes = database.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 64
        || !(bytes[0].is_ascii_lowercase() || bytes[0] == b'_')
        || !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
        || matches!(
            database,
            "mysql" | "information_schema" | "performance_schema" | "sys"
        )
    {
        return Err(MigrateError::config(
            "MySQL/MariaDB database identifier must match [a-z_][a-z0-9_]*, be <= 64 bytes, and not be a system schema",
        ));
    }
    Ok(())
}

enum OwnedTarget<'a> {
    Borrowed(&'a Db),
    Owned(Db),
}

impl<'a> OwnedTarget<'a> {
    async fn resolve(target: MigrationTarget<'a>) -> Result<Self, MigrateError> {
        match target {
            MigrationTarget::Db(db) => Ok(Self::Borrowed(db)),
            MigrationTarget::Config(cfg) => Ok(Self::Owned(Db::open(cfg).await?)),
        }
    }

    fn db(&self) -> &Db {
        match self {
            Self::Borrowed(db) => db,
            Self::Owned(db) => db,
        }
    }

    async fn finish(self) {
        if let Self::Owned(db) = self {
            db.close().await;
        }
    }
}

fn validate_common_options(opts: &MigrateOptions) -> Result<(), MigrateError> {
    if opts.module.is_empty() || opts.module.len() > 255 || opts.module.contains('\0') {
        return Err(MigrateError::config(
            "module must be 1..=255 bytes without NUL",
        ));
    }
    if opts.lock_timeout_ms == 0 || opts.lock_timeout_ms > i32::MAX as u64 {
        return Err(MigrateError::config(
            "lockTimeoutMs must be between 1 and i32::MAX",
        ));
    }
    if opts.table.is_empty()
        || opts.table.len() > 55
        || !opts.table.is_ascii()
        || !opts
            .table
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_lowercase() || (i > 0 && b.is_ascii_digit()))
    {
        return Err(MigrateError::config(
            "ledger table must match [a-z_][a-z0-9_]* and be <= 55 bytes",
        ));
    }
    if opts.managed_objects.len() > 1_024 {
        return Err(MigrateError::config("too many managedObjects entries"));
    }
    Ok(())
}

#[cfg(any(feature = "postgres", feature = "mssql"))]
fn parse_schema_qualified_objects<'a>(
    objects: &'a [String],
    default_schema: &'a str,
) -> Result<Vec<(&'a str, &'a str)>, MigrateError> {
    let mut out = Vec::with_capacity(objects.len());
    for obj in objects {
        if let Some((schema, name)) = obj.split_once('.') {
            if schema.is_empty() || name.is_empty() || name.contains('.') {
                return Err(MigrateError::config(
                    "managed object name must be `table` or `schema.table`",
                ));
            }
            out.push((schema, name));
        } else {
            if obj.is_empty() {
                return Err(MigrateError::config(
                    "managed object name must not be empty",
                ));
            }
            out.push((default_schema, obj.as_str()));
        }
    }
    Ok(out)
}

#[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
fn parse_unqualified_objects(objects: &[String]) -> Result<Vec<&str>, MigrateError> {
    let mut out = Vec::with_capacity(objects.len());
    for obj in objects {
        if obj.is_empty() || obj.contains('\0') {
            return Err(MigrateError::config("managed object name is invalid"));
        }
        out.push(obj.as_str());
    }
    Ok(out)
}

#[cfg(feature = "sqlite")]
fn map_sqlite_err(err: neotales_migration_sqlite::Error) -> MigrateError {
    match err {
        neotales_migration_sqlite::Error::Configuration => {
            MigrateError::config("invalid SQLite migration backend configuration")
        }
        neotales_migration_sqlite::Error::UntrackedObjects => MigrateError::new(
            MigrateErrorCode::UntrackedObjects,
            "a declared managed object already exists for an unregistered module",
        ),
        neotales_migration_sqlite::Error::History => {
            MigrateError::drift("SQLite migration history does not match definitions or is corrupt")
        }
        neotales_migration_sqlite::Error::Database => MigrateError::new(
            MigrateErrorCode::Database,
            "SQLite migration database operation failed",
        ),
        neotales_migration_sqlite::Error::Core => MigrateError::new(
            MigrateErrorCode::InvalidMigration,
            "SQLite migration rejected by core validation (missing down, drift, or baseline)",
        ),
        _ => MigrateError::new(
            MigrateErrorCode::Database,
            "SQLite migration database operation failed",
        ),
    }
}

#[cfg(feature = "postgres")]
fn map_postgres_err(err: neotales_migration_postgres::Error) -> MigrateError {
    use neotales_migration_postgres::{Error as PgErr, HistoryReason};
    match err {
        PgErr::Configuration => MigrateError::config("invalid PostgreSQL migration configuration"),
        PgErr::InvalidDefinitions => MigrateError::invalid(
            "PostgreSQL migration definitions contain invalid version or NUL SQL",
        ),
        PgErr::Migration(core) => MigrateError::from(core),
        PgErr::UntrackedObjects => MigrateError::new(
            MigrateErrorCode::UntrackedObjects,
            "a declared managed object already exists for an unregistered module",
        ),
        PgErr::History(reason) => match reason {
            HistoryReason::UnregisteredModule => MigrateError::new(
                MigrateErrorCode::Unregistered,
                "migration module is not registered",
            ),
            HistoryReason::BindingMismatch => {
                MigrateError::drift("binding fingerprint does not match registered module")
            }
            HistoryReason::PartialLedger
            | HistoryReason::UnownedLedger
            | HistoryReason::IncompatibleLedger
            | HistoryReason::InconsistentRows => {
                MigrateError::drift("PostgreSQL ledger history verification failed")
            }
            _ => MigrateError::drift("PostgreSQL ledger history verification failed"),
        },
        PgErr::UnsupportedVersion => MigrateError::unsupported(
            "PostgreSQL server major version is below supported minimum (13+)",
        ),
        PgErr::Database(db) | PgErr::Acquire(db) | PgErr::Begin(db) | PgErr::Lock(db) => {
            MigrateError {
                code: MigrateErrorCode::Database,
                message: "PostgreSQL migration database operation failed",
                database_kind: Some(db.kind()),
                reason: db.reason(),
                constraint_kind: db.constraint_kind(),
            }
        }
        PgErr::LockTimeout => MigrateError::new(
            MigrateErrorCode::LockTimeout,
            "timed out waiting for PostgreSQL migration advisory lock",
        ),
        _ => MigrateError::new(
            MigrateErrorCode::Database,
            "PostgreSQL migration database operation failed",
        ),
    }
}

#[cfg(feature = "mysql")]
fn map_mysql_err(err: neotales_migration_mysql::Error) -> MigrateError {
    use neotales_migration_mysql::{Error as MyErr, HistoryReason};
    match err {
        MyErr::Configuration => MigrateError::config("invalid MySQL migration configuration"),
        MyErr::InvalidDefinitions => {
            MigrateError::invalid("MySQL migration definitions contain invalid version or NUL SQL")
        }
        MyErr::Migration(core) => MigrateError::from(core),
        MyErr::UntrackedObjects => MigrateError::new(
            MigrateErrorCode::UntrackedObjects,
            "a declared managed object already exists for an unregistered module",
        ),
        MyErr::History(reason) => match reason {
            HistoryReason::UnregisteredModule => MigrateError::new(
                MigrateErrorCode::Unregistered,
                "migration module is not registered",
            ),
            HistoryReason::NotDirty => MigrateError::new(
                MigrateErrorCode::NotDirty,
                "migration module has no dirty marker to reconcile",
            ),
            HistoryReason::BindingMismatch => {
                MigrateError::drift("binding fingerprint does not match registered module")
            }
            HistoryReason::PartialLedger
            | HistoryReason::UnownedLedger
            | HistoryReason::IncompatibleLedger
            | HistoryReason::InconsistentRows => {
                MigrateError::drift("MySQL ledger history verification failed")
            }
            _ => MigrateError::drift("MySQL ledger history verification failed"),
        },
        MyErr::Dirty(_) => MigrateError::new(
            MigrateErrorCode::Dirty,
            "MySQL migration ledger is dirty; inspect schema and run reconcile",
        ),
        MyErr::Failed(_, db) => MigrateError {
            code: MigrateErrorCode::Dirty,
            message: "MySQL migration script failed and left ledger dirty; inspect schema and run reconcile",
            database_kind: Some(db.kind()),
            reason: db.reason(),
            constraint_kind: db.constraint_kind(),
        },
        MyErr::LockTimeout => MigrateError::new(
            MigrateErrorCode::LockTimeout,
            "timed out waiting for MySQL migration lock",
        ),
        MyErr::UnsupportedFlatten => MigrateError::unsupported(
            "flatten is unsupported on MySQL because DDL is not transactional",
        ),
        MyErr::Acquire(db) | MyErr::Lock(db) | MyErr::Release(db) | MyErr::Database(db) => {
            MigrateError {
                code: MigrateErrorCode::Database,
                message: "MySQL migration database operation failed",
                database_kind: Some(db.kind()),
                reason: db.reason(),
                constraint_kind: db.constraint_kind(),
            }
        }
        _ => MigrateError::new(
            MigrateErrorCode::Database,
            "MySQL migration database operation failed",
        ),
    }
}

#[cfg(feature = "mariadb")]
fn map_mariadb_err(err: neotales_migration_mariadb::Error) -> MigrateError {
    use neotales_migration_mariadb::{Error as MdErr, HistoryReason};
    match err {
        MdErr::Configuration => MigrateError::config("invalid MariaDB migration configuration"),
        MdErr::InvalidDefinitions => MigrateError::invalid(
            "MariaDB migration definitions contain invalid version or NUL SQL",
        ),
        MdErr::Migration(core) => MigrateError::from(core),
        MdErr::UntrackedObjects => MigrateError::new(
            MigrateErrorCode::UntrackedObjects,
            "a declared managed object already exists for an unregistered module",
        ),
        MdErr::History(reason) => match reason {
            HistoryReason::UnregisteredModule => MigrateError::new(
                MigrateErrorCode::Unregistered,
                "migration module is not registered",
            ),
            HistoryReason::NotDirty => MigrateError::new(
                MigrateErrorCode::NotDirty,
                "migration module has no dirty marker to reconcile",
            ),
            HistoryReason::BindingMismatch => {
                MigrateError::drift("binding fingerprint does not match registered module")
            }
            HistoryReason::PartialLedger
            | HistoryReason::UnownedLedger
            | HistoryReason::IncompatibleLedger
            | HistoryReason::InconsistentRows => {
                MigrateError::drift("MariaDB ledger history verification failed")
            }
            _ => MigrateError::drift("MariaDB ledger history verification failed"),
        },
        MdErr::Dirty(_) => MigrateError::new(
            MigrateErrorCode::Dirty,
            "MariaDB migration ledger is dirty; inspect schema and run reconcile",
        ),
        MdErr::Failed(_, db) => MigrateError {
            code: MigrateErrorCode::Dirty,
            message: "MariaDB migration script failed and left ledger dirty; inspect schema and run reconcile",
            database_kind: Some(db.kind()),
            reason: db.reason(),
            constraint_kind: db.constraint_kind(),
        },
        MdErr::LockTimeout => MigrateError::new(
            MigrateErrorCode::LockTimeout,
            "timed out waiting for MariaDB migration lock",
        ),
        MdErr::UnsupportedFlatten => MigrateError::unsupported(
            "flatten is unsupported on MariaDB because DDL is not transactional",
        ),
        MdErr::Acquire(db) | MdErr::Lock(db) | MdErr::Release(db) | MdErr::Database(db) => {
            MigrateError {
                code: MigrateErrorCode::Database,
                message: "MariaDB migration database operation failed",
                database_kind: Some(db.kind()),
                reason: db.reason(),
                constraint_kind: db.constraint_kind(),
            }
        }
        _ => MigrateError::new(
            MigrateErrorCode::Database,
            "MariaDB migration database operation failed",
        ),
    }
}

#[cfg(feature = "mssql")]
fn map_mssql_err(err: neotales_migration_mssql::Error) -> MigrateError {
    use neotales_migration_mssql::{Error as MsErr, HistoryReason};
    match err {
        MsErr::Configuration => MigrateError::config("invalid SQL Server migration configuration"),
        MsErr::InvalidDefinitions => MigrateError::invalid(
            "SQL Server migration definitions contain invalid version or NUL SQL",
        ),
        MsErr::Batch(_) => MigrateError::invalid(
            "SQL Server batch splitting failed (check GO directives and quotes)",
        ),
        MsErr::Migration(core) => MigrateError::from(core),
        MsErr::UntrackedObjects => MigrateError::new(
            MigrateErrorCode::UntrackedObjects,
            "a declared managed object already exists for an unregistered module",
        ),
        MsErr::History(reason) => match reason {
            HistoryReason::UnregisteredModule => MigrateError::new(
                MigrateErrorCode::Unregistered,
                "migration module is not registered",
            ),
            HistoryReason::BindingMismatch => {
                MigrateError::drift("binding fingerprint does not match registered module")
            }
            HistoryReason::PartialLedger
            | HistoryReason::IncompatibleLedger
            | HistoryReason::InconsistentRows => {
                MigrateError::drift("SQL Server ledger history verification failed")
            }
            _ => MigrateError::drift("SQL Server ledger history verification failed"),
        },
        MsErr::UnsupportedVersion => {
            MigrateError::unsupported("SQL Server major version is below supported minimum (14+)")
        }
        MsErr::Database(db) | MsErr::Acquire(db) | MsErr::Begin(db) => MigrateError {
            code: MigrateErrorCode::Database,
            message: "SQL Server migration database operation failed",
            database_kind: Some(db.kind()),
            reason: db.reason(),
            constraint_kind: db.constraint_kind(),
        },
        MsErr::LockTimeout => MigrateError::new(
            MigrateErrorCode::LockTimeout,
            "timed out waiting for SQL Server migration application lock",
        ),
        _ => MigrateError::new(
            MigrateErrorCode::Database,
            "SQL Server migration database operation failed",
        ),
    }
}

#[cfg(feature = "sqlite")]
struct ExpectedSqliteSnapshot<'a> {
    table: &'a str,
    module: &'a str,
    persisted: Option<&'a PersistedHistory>,
}

#[cfg(feature = "sqlite")]
struct VerifyingSqlitePool<'a> {
    inner: &'a dyn SqlitePool,
    expected: ExpectedSqliteSnapshot<'a>,
    drift_detected: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(feature = "sqlite")]
impl neotales_dbapi::Pool for VerifyingSqlitePool<'_> {
    fn capabilities(&self) -> neotales_dbapi::Capabilities {
        self.inner.capabilities()
    }

    fn dialect(&self) -> Option<neotales_dbapi::Dialect> {
        self.inner.dialect()
    }

    fn defaults(&self) -> neotales_dbapi::PoolDefaults {
        self.inner.defaults()
    }

    fn acquire_async(&self) -> DbFuture<'_, Box<dyn Session>> {
        self.inner.acquire_async()
    }
}

#[cfg(feature = "sqlite")]
impl SqlitePool for VerifyingSqlitePool<'_> {
    fn busy_timeout(&self) -> std::time::Duration {
        self.inner.busy_timeout()
    }

    fn acquire_sqlite_async(&self) -> DbFuture<'_, Box<dyn ImmediateTransaction>> {
        Box::pin(async move {
            let inner = self.inner.acquire_sqlite_async().await?;
            Ok(Box::new(VerifyingImmediateTx {
                inner,
                table: self.expected.table.to_owned(),
                module: self.expected.module.to_owned(),
                persisted: self.expected.persisted.cloned(),
                drift_detected: std::sync::Arc::clone(&self.drift_detected),
            }) as Box<dyn ImmediateTransaction>)
        })
    }
}

#[cfg(feature = "sqlite")]
struct VerifyingImmediateTx {
    inner: Box<dyn ImmediateTransaction>,
    table: String,
    module: String,
    persisted: Option<PersistedHistory>,
    drift_detected: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(feature = "sqlite")]
impl Session for VerifyingImmediateTx {
    fn dialect(&self) -> Option<neotales_dbapi::Dialect> {
        self.inner.dialect()
    }

    fn defaults(&self) -> neotales_dbapi::PoolDefaults {
        self.inner.defaults()
    }

    fn execute_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, u64> {
        self.inner.execute_async(sql, options)
    }

    fn fetch_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, Box<dyn neotales_dbapi::Reader + 'a>> {
        self.inner.fetch_async(sql, options)
    }

    fn execute_trusted_script_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, ()> {
        self.inner.execute_trusted_script_async(sql, options)
    }

    fn preflight_trusted_script(&self, sql: &str) -> Result<(), ProviderDbError> {
        self.inner.preflight_trusted_script(sql)
    }

    fn begin_async<'a>(
        &'a mut self,
        options: TxOptions,
    ) -> DbFuture<'a, Box<dyn ProviderTransaction<'a> + 'a>> {
        self.inner.begin_async(options)
    }
}

#[cfg(feature = "sqlite")]
impl ImmediateTransaction for VerifyingImmediateTx {
    fn begin_immediate_async<'a>(
        &'a mut self,
    ) -> DbFuture<'a, Box<dyn ProviderTransaction<'a> + 'a>> {
        Box::pin(async move {
            let mut tx = self.inner.begin_immediate_async().await?;
            match verify_sqlite_snapshot(
                &mut *tx,
                &self.table,
                &self.module,
                self.persisted.as_ref(),
            )
            .await
            {
                Ok(true) => Ok(tx),
                Ok(false) => {
                    self.drift_detected
                        .store(true, std::sync::atomic::Ordering::Release);
                    let _ = tx.rollback_async().await;
                    Err(ProviderDbError::new(ProviderErrorKind::InvalidArgument))
                }
                Err(err) => {
                    let _ = tx.rollback_async().await;
                    Err(err)
                }
            }
        })
    }
}

#[cfg(feature = "sqlite")]
async fn verify_sqlite_snapshot(
    tx: &mut (dyn ProviderTransaction<'_> + '_),
    table: &str,
    module: &str,
    expected: Option<&PersistedHistory>,
) -> Result<bool, ProviderDbError> {
    let meta_table = format!("{table}_modules");
    let tbl_param = neotales_dbapi::Parameter::new(
        neotales_dbapi::DbType::Text,
        neotales_dbapi::Value::Text(meta_table.clone()),
    )?;
    let exists_rows = tx
        .fetch_all_async(
            "SELECT 1 AS present FROM main.sqlite_master WHERE type='table' AND name=? COLLATE NOCASE",
            ProviderQueryOptions::new()
                .bind(tbl_param)
                .limit(ProviderRowLimit::new(1, 1024).expect("valid limit")),
        )
        .await?;
    let meta_exists = !exists_rows.is_empty();
    let mod_param = neotales_dbapi::Parameter::new(
        neotales_dbapi::DbType::Text,
        neotales_dbapi::Value::Text(module.to_owned()),
    )?;
    if !meta_exists {
        let hist_param = neotales_dbapi::Parameter::new(
            neotales_dbapi::DbType::Text,
            neotales_dbapi::Value::Text(table.to_owned()),
        )?;
        let hist_exists = !tx
            .fetch_all_async(
                "SELECT 1 AS present FROM main.sqlite_master WHERE type='table' AND name=? COLLATE NOCASE",
                ProviderQueryOptions::new()
                    .bind(hist_param)
                    .limit(ProviderRowLimit::new(1, 1024).expect("valid limit")),
            )
            .await?
            .is_empty();
        if hist_exists {
            return Ok(false);
        }
        return Ok(expected.is_none());
    }

    let meta_sql = format!(
        "SELECT fingerprint, barrier, barrier_checksum, applied_count, head_version, head_checksum \
         FROM main.\"{meta_table}\" WHERE module = ?"
    );
    let meta_rows = tx
        .fetch_all_async(
            &meta_sql,
            ProviderQueryOptions::new()
                .bind(mod_param.clone())
                .limit(ProviderRowLimit::new(1, 4096).expect("valid limit")),
        )
        .await?;

    let Some(expected) = expected else {
        if !meta_rows.is_empty() {
            return Ok(false);
        }
        let stray_sql =
            format!("SELECT 1 AS present FROM main.\"{table}\" WHERE module = ? LIMIT 1");
        let stray_rows = tx
            .fetch_all_async(
                &stray_sql,
                ProviderQueryOptions::new()
                    .bind(mod_param)
                    .limit(ProviderRowLimit::new(1, 1024).expect("valid limit")),
            )
            .await?;
        return Ok(stray_rows.is_empty());
    };

    let Some(row) = meta_rows.first() else {
        return Ok(false);
    };
    let fp = row.get::<String>("fingerprint")?;
    let applied_count = row.get::<i64>("applied_count")?;
    let barrier = row.get::<Option<i64>>("barrier")?;
    let barrier_checksum = row.get::<Option<String>>("barrier_checksum")?;
    let head_version = row.get::<Option<i64>>("head_version")?;
    let head_checksum = row.get::<Option<String>>("head_checksum")?;

    let expected_count = i64::try_from(expected.applied.len())
        .map_err(|_| ProviderDbError::new(ProviderErrorKind::Decode))?;
    let expected_barrier_ver = expected
        .barrier
        .as_ref()
        .map(|b| i64::try_from(b.version))
        .transpose()
        .map_err(|_| ProviderDbError::new(ProviderErrorKind::Decode))?;
    let expected_barrier_chk = expected.barrier.as_ref().map(|b| b.checksum.as_str());
    let expected_head_ver = expected
        .applied
        .last()
        .map(|a| i64::try_from(a.version))
        .transpose()
        .map_err(|_| ProviderDbError::new(ProviderErrorKind::Decode))?;
    let expected_head_chk = expected.applied.last().map(|a| a.checksum.as_str());

    Ok(fp == expected.binding_fingerprint
        && applied_count == expected_count
        && barrier == expected_barrier_ver
        && barrier_checksum.as_deref() == expected_barrier_chk
        && head_version == expected_head_ver
        && head_checksum.as_deref() == expected_head_chk)
}

#[cfg(feature = "sqlite")]
async fn inspect_sqlite_readonly(
    cfg: &crate::config::SqliteConfig,
    module: &str,
    table: &str,
    lock_timeout_ms: u64,
) -> Result<(Option<PersistedHistory>, Option<DirtyInfo>), MigrateError> {
    cfg.validate()?;
    if cfg.max_connections() == 0 {
        return Err(MigrateError::config("max_connections must be at least 1"));
    }
    if cfg.database() == Path::new(":memory:") {
        if cfg.max_connections() != 1 {
            return Err(MigrateError::config(
                "in-memory SQLite requires max_connections = 1",
            ));
        }
        return Ok((None, None));
    }
    match fs::symlink_metadata(cfg.database()) {
        Ok(meta) => {
            if !meta.is_file() && !meta.file_type().is_symlink() {
                return Err(MigrateError::config("SQLite database path is not a file"));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok((None, None));
        }
        Err(_) => {
            return Err(MigrateError::io("could not stat SQLite database file"));
        }
    }

    let backend = neotales_migration_sqlite::SqliteBackend::new(table, lock_timeout_ms)
        .map_err(map_sqlite_err)?;
    let ro_pool = crate::sqlite_mem::InMemoryPoolHandle::open_readonly_file(
        cfg.database(),
        cfg.busy_timeout(),
    )
    .map_err(DbApiError::from)?;
    let inspect_res = backend
        .inspect_with_pool(&ro_pool, module)
        .await
        .map_err(map_sqlite_err);
    neotales_dbapi::Pool::close(&ro_pool);
    let _ = neotales_dbapi::Pool::wait_for_cleanup_async(&ro_pool).await;
    Ok((inspect_res?, None))
}

#[cfg(feature = "postgres")]
struct VerifyingPostgresPool<'a> {
    inner: &'a dyn neotales_dbapi::Pool,
    schema: &'a str,
    table: &'a str,
    module: &'a str,
    expected: Option<&'a PersistedHistory>,
    verify_expected: bool,
    drift_detected: Arc<AtomicBool>,
    observed_before_count: Arc<AtomicUsize>,
}

#[cfg(feature = "postgres")]
impl neotales_dbapi::Pool for VerifyingPostgresPool<'_> {
    fn capabilities(&self) -> neotales_dbapi::Capabilities {
        self.inner.capabilities()
    }

    fn dialect(&self) -> Option<neotales_dbapi::Dialect> {
        self.inner.dialect()
    }

    fn defaults(&self) -> neotales_dbapi::PoolDefaults {
        self.inner.defaults()
    }

    fn close(&self) {
        self.inner.close();
    }

    fn wait_for_cleanup_async(&self) -> DbFuture<'_, ()> {
        self.inner.wait_for_cleanup_async()
    }

    fn acquire_async(&self) -> DbFuture<'_, Box<dyn Session>> {
        Box::pin(async move {
            let inner = self.inner.acquire_async().await?;
            Ok(Box::new(VerifyingPostgresSession {
                inner,
                schema: self.schema.to_owned(),
                table: self.table.to_owned(),
                module: self.module.to_owned(),
                expected: self.expected.cloned(),
                verify_expected: self.verify_expected,
                drift_detected: Arc::clone(&self.drift_detected),
                observed_before_count: Arc::clone(&self.observed_before_count),
            }) as Box<dyn Session>)
        })
    }
}

#[cfg(feature = "postgres")]
struct VerifyingPostgresSession {
    inner: Box<dyn Session>,
    schema: String,
    table: String,
    module: String,
    expected: Option<PersistedHistory>,
    verify_expected: bool,
    drift_detected: Arc<AtomicBool>,
    observed_before_count: Arc<AtomicUsize>,
}

#[cfg(feature = "postgres")]
impl Session for VerifyingPostgresSession {
    fn dialect(&self) -> Option<neotales_dbapi::Dialect> {
        self.inner.dialect()
    }

    fn defaults(&self) -> neotales_dbapi::PoolDefaults {
        self.inner.defaults()
    }

    fn execute_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, u64> {
        self.inner.execute_async(sql, options)
    }

    fn fetch_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, Box<dyn neotales_dbapi::Reader + 'a>> {
        self.inner.fetch_async(sql, options)
    }

    fn execute_trusted_script_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, ()> {
        self.inner.execute_trusted_script_async(sql, options)
    }

    fn preflight_trusted_script(&self, sql: &str) -> Result<(), ProviderDbError> {
        self.inner.preflight_trusted_script(sql)
    }

    fn begin_async<'a>(
        &'a mut self,
        options: TxOptions,
    ) -> DbFuture<'a, Box<dyn ProviderTransaction<'a> + 'a>> {
        Box::pin(async move {
            let inner = self.inner.begin_async(options).await?;
            Ok(Box::new(VerifyingPostgresTransaction {
                inner,
                schema: self.schema.clone(),
                table: self.table.clone(),
                module: self.module.clone(),
                expected: self.expected.clone(),
                verify_expected: self.verify_expected,
                verified: false,
                drift_detected: Arc::clone(&self.drift_detected),
                observed_before_count: Arc::clone(&self.observed_before_count),
            }) as Box<dyn ProviderTransaction<'a> + 'a>)
        })
    }
}

#[cfg(feature = "postgres")]
struct VerifyingPostgresTransaction<'session> {
    inner: Box<dyn ProviderTransaction<'session> + 'session>,
    schema: String,
    table: String,
    module: String,
    expected: Option<PersistedHistory>,
    verify_expected: bool,
    verified: bool,
    drift_detected: Arc<AtomicBool>,
    observed_before_count: Arc<AtomicUsize>,
}

#[cfg(feature = "postgres")]
impl<'session> ProviderTransaction<'session> for VerifyingPostgresTransaction<'session> {
    fn dialect(&self) -> Option<neotales_dbapi::Dialect> {
        self.inner.dialect()
    }

    fn defaults(&self) -> neotales_dbapi::PoolDefaults {
        self.inner.defaults()
    }

    fn execute_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, u64> {
        self.inner.execute_async(sql, options)
    }

    fn fetch_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, Box<dyn neotales_dbapi::Reader + 'a>> {
        Box::pin(async move {
            // `neotales_migration_postgres::PostgresBackend::run_locked` acquires
            // `pg_try_advisory_xact_lock` first and then immediately calls
            // `ensure_supported_version` (`SELECT pg_catalog.current_setting('server_version_num')...`).
            // Intercepting here guarantees the schema-wide advisory lock is held
            // before any ledger bootstrap, DDL, or migration SQL runs.
            if !self.verified
                && sql
                    == "SELECT pg_catalog.current_setting('server_version_num')::bigint AS version"
            {
                self.verified = true;
                match verify_postgres_snapshot(
                    &mut *self.inner,
                    &self.schema,
                    &self.table,
                    &self.module,
                    self.expected.as_ref(),
                    self.verify_expected,
                    &self.observed_before_count,
                )
                .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        self.drift_detected.store(true, Ordering::Release);
                        return Err(ProviderDbError::new(ProviderErrorKind::InvalidArgument));
                    }
                    Err(err) => return Err(err),
                }
            }
            self.inner.fetch_async(sql, options).await
        })
    }

    fn execute_trusted_script_async<'a>(
        &'a mut self,
        sql: &'a str,
        options: ProviderQueryOptions,
    ) -> DbFuture<'a, ()> {
        self.inner.execute_trusted_script_async(sql, options)
    }

    fn preflight_trusted_script(&self, sql: &str) -> Result<(), ProviderDbError> {
        self.inner.preflight_trusted_script(sql)
    }

    fn savepoint_async<'a>(&'a mut self, name: &'a str) -> DbFuture<'a, ()> {
        self.inner.savepoint_async(name)
    }

    fn release_savepoint_async<'a>(&'a mut self, name: &'a str) -> DbFuture<'a, ()> {
        self.inner.release_savepoint_async(name)
    }

    fn rollback_to_savepoint_async<'a>(&'a mut self, name: &'a str) -> DbFuture<'a, ()> {
        self.inner.rollback_to_savepoint_async(name)
    }

    fn poison(&mut self) {
        self.inner.poison();
    }

    fn commit_async(self: Box<Self>) -> DbFuture<'session, ()> {
        self.inner.commit_async()
    }

    fn rollback_async(self: Box<Self>) -> DbFuture<'session, ()> {
        self.inner.rollback_async()
    }
}

#[cfg(feature = "postgres")]
async fn pg_relation_kind(
    tx: &mut (dyn ProviderTransaction<'_> + '_),
    schema: &str,
    relation: &str,
) -> Result<Option<String>, ProviderDbError> {
    let schema_param = neotales_dbapi::Parameter::new(
        neotales_dbapi::DbType::Text,
        neotales_dbapi::Value::Text(schema.to_owned()),
    )?;
    let rel_param = neotales_dbapi::Parameter::new(
        neotales_dbapi::DbType::Text,
        neotales_dbapi::Value::Text(relation.to_owned()),
    )?;
    let rows = tx
        .fetch_all_async(
            "SELECT c.relkind::text AS kind FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2",
            ProviderQueryOptions::new()
                .bind_all(&[schema_param, rel_param])
                .limit(ProviderRowLimit::new(1, 64).expect("valid limit")),
        )
        .await?;
    rows.first()
        .map(|row| row.get::<String>("kind"))
        .transpose()
}

#[cfg(feature = "postgres")]
async fn verify_postgres_snapshot(
    tx: &mut (dyn ProviderTransaction<'_> + '_),
    schema: &str,
    table: &str,
    module: &str,
    expected: Option<&PersistedHistory>,
    verify_expected: bool,
    observed_before_count: &AtomicUsize,
) -> Result<bool, ProviderDbError> {
    let modules_table = format!("{table}_modules");
    let hist_kind = pg_relation_kind(tx, schema, table).await?;
    let mod_kind = pg_relation_kind(tx, schema, &modules_table).await?;
    match (hist_kind.as_deref(), mod_kind.as_deref()) {
        (None, None) => {
            observed_before_count.store(0, Ordering::Release);
            return Ok(!verify_expected || expected.is_none());
        }
        (Some("r"), Some("r")) => {}
        _ => {
            // Partial or incompatible ledger: let PostgresBackend::bootstrap fail if observe-only,
            // or fail closed as drift if verifying an expected snapshot.
            return Ok(!verify_expected);
        }
    }

    let mod_param = neotales_dbapi::Parameter::new(
        neotales_dbapi::DbType::Text,
        neotales_dbapi::Value::Text(module.to_owned()),
    )?;
    let meta_sql = format!(
        "SELECT fingerprint, applied_count, head_version, head_checksum \
         FROM \"{schema}\".\"{modules_table}\" WHERE module = $1"
    );
    let meta_rows = tx
        .fetch_all_async(
            &meta_sql,
            ProviderQueryOptions::new()
                .bind(mod_param.clone())
                .limit(ProviderRowLimit::new(1, 4096).expect("valid limit")),
        )
        .await?;

    let Some(row) = meta_rows.first() else {
        observed_before_count.store(0, Ordering::Release);
        if !verify_expected {
            return Ok(true);
        }
        if expected.is_some() {
            return Ok(false);
        }
        let stray_sql =
            format!("SELECT 1 AS present FROM \"{schema}\".\"{table}\" WHERE module = $1 LIMIT 1");
        let stray_rows = tx
            .fetch_all_async(
                &stray_sql,
                ProviderQueryOptions::new()
                    .bind(mod_param)
                    .limit(ProviderRowLimit::new(1, 1024).expect("valid limit")),
            )
            .await?;
        return Ok(stray_rows.is_empty());
    };

    let fp = row.get::<String>("fingerprint")?;
    let applied_count = row.get::<i64>("applied_count")?;
    let head_version = row.get::<Option<i64>>("head_version")?;
    let head_checksum = row.get::<Option<String>>("head_checksum")?;

    let observed_len = usize::try_from(applied_count)
        .map_err(|_| ProviderDbError::new(ProviderErrorKind::Decode))?;
    observed_before_count.store(observed_len, Ordering::Release);

    if !verify_expected {
        return Ok(true);
    }
    let Some(expected) = expected else {
        return Ok(false);
    };

    let expected_count = i64::try_from(expected.applied.len())
        .map_err(|_| ProviderDbError::new(ProviderErrorKind::Decode))?;
    let expected_head_ver = expected
        .applied
        .last()
        .map(|a| i64::try_from(a.version))
        .transpose()
        .map_err(|_| ProviderDbError::new(ProviderErrorKind::Decode))?;
    let expected_head_chk = expected.applied.last().map(|a| a.checksum.as_str());

    Ok(fp == expected.binding_fingerprint
        && applied_count == expected_count
        && head_version == expected_head_ver
        && head_checksum.as_deref() == expected_head_chk)
}

#[cfg(any(feature = "mysql", feature = "mariadb"))]
enum ConcreteMySqlSession {
    #[cfg(feature = "mysql")]
    MySql(neotales_dbapi_mysql::MySqlSession),
    #[cfg(feature = "mariadb")]
    MariaDb(neotales_dbapi_mariadb::MariaDbSession),
}

#[cfg(any(feature = "mysql", feature = "mariadb"))]
impl ConcreteMySqlSession {
    fn as_session_mut(&mut self) -> &mut dyn Session {
        match self {
            #[cfg(feature = "mysql")]
            Self::MySql(s) => s,
            #[cfg(feature = "mariadb")]
            Self::MariaDb(s) => s,
        }
    }

    fn discard(&mut self) {
        match self {
            #[cfg(feature = "mysql")]
            Self::MySql(s) => s.discard(),
            #[cfg(feature = "mariadb")]
            Self::MariaDb(s) => s.discard(),
        }
    }
}

#[cfg(any(feature = "mysql", feature = "mariadb"))]
struct MysqlDiscardOnDrop<'a> {
    session: &'a mut ConcreteMySqlSession,
    armed: bool,
}

#[cfg(any(feature = "mysql", feature = "mariadb"))]
impl<'a> MysqlDiscardOnDrop<'a> {
    fn new(session: &'a mut ConcreteMySqlSession) -> Self {
        Self {
            session,
            armed: true,
        }
    }

    fn session_mut(&mut self) -> &mut dyn Session {
        self.session.as_session_mut()
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

#[cfg(any(feature = "mysql", feature = "mariadb"))]
impl Drop for MysqlDiscardOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.session.discard();
        }
    }
}

#[cfg(any(feature = "mysql", feature = "mariadb"))]
async fn inspect_mysql_family_locked(
    mut session: ConcreteMySqlSession,
    lock_name: &str,
    database: &str,
    table: &str,
    module: &str,
    lock_timeout_secs: u64,
) -> Result<(Option<PersistedHistory>, Option<DirtyInfo>), MigrateError> {
    validate_mysql_database_name(database)?;
    let timeout_secs_i64 = i64::try_from(lock_timeout_secs)
        .map_err(|_| MigrateError::config("lockTimeoutMs exceeds MySQL/MariaDB lock range"))?;
    let mut guard = MysqlDiscardOnDrop::new(&mut session);

    let lock_param = Parameter::new(DbType::Text, Value::Text(lock_name.to_owned()))
        .map_err(|_| MigrateError::config("invalid lock parameter"))?;
    let timeout_param = Parameter::new(DbType::I64, Value::I64(timeout_secs_i64))
        .map_err(|_| MigrateError::config("invalid timeout parameter"))?;
    let lock_rows = guard
        .session_mut()
        .fetch_all_async(
            "SELECT GET_LOCK(?, ?) AS acquired",
            QueryOptions::new()
                .bind(lock_param.clone())
                .bind(timeout_param)
                .limit(RowLimit::new(1, 1024).expect("valid limit")),
        )
        .await
        .map_err(|e| MigrateError {
            code: MigrateErrorCode::Database,
            message: "failed to acquire MySQL/MariaDB migration lock",
            database_kind: Some(e.kind()),
            reason: e.reason(),
            constraint_kind: e.constraint_kind(),
        })?;
    let acquired = lock_rows
        .first()
        .and_then(|r| r.get_ordinal::<Option<i64>>(0).ok())
        .flatten();
    match acquired {
        Some(1) => {}
        Some(0) => {
            guard.disarm();
            return Err(MigrateError::new(
                MigrateErrorCode::LockTimeout,
                "timed out waiting for MySQL/MariaDB migration lock",
            ));
        }
        _ => {
            return Err(MigrateError::new(
                MigrateErrorCode::Database,
                "failed to acquire MySQL/MariaDB migration lock",
            ));
        }
    }

    let inspect_res: Result<(Option<PersistedHistory>, Option<DirtyInfo>), MigrateError> = async {
        let sess = guard.session_mut();
        let db_rows = sess
            .fetch_all_async(
                "SELECT DATABASE() AS db",
                QueryOptions::new().limit(RowLimit::new(1, 1024).expect("valid limit")),
            )
            .await
            .map_err(|e| MigrateError {
                code: MigrateErrorCode::Database,
                message: "failed to verify MySQL/MariaDB active database",
                database_kind: Some(e.kind()),
                reason: e.reason(),
                constraint_kind: e.constraint_kind(),
            })?;
        let active_db = db_rows
            .first()
            .and_then(|r| r.get_ordinal::<Option<String>>(0).ok())
            .flatten();
        if active_db.as_deref() != Some(database) {
            return Err(MigrateError::drift(
                "MySQL/MariaDB connection active database does not match target database",
            ));
        }

        let db_param = Parameter::new(DbType::Text, Value::Text(database.to_owned()))
            .map_err(|_| MigrateError::config("invalid database parameter"))?;
        let tbl_param = Parameter::new(DbType::Text, Value::Text(table.to_owned()))
            .map_err(|_| MigrateError::config("invalid table parameter"))?;
        let meta_tbl = format!("{table}_meta");
        let meta_tbl_param = Parameter::new(DbType::Text, Value::Text(meta_tbl))
            .map_err(|_| MigrateError::config("invalid meta table parameter"))?;

        let tbl_rows = sess
            .fetch_all_async(
                "SELECT CONVERT(table_name USING utf8mb4) AS table_name \
                 FROM information_schema.tables \
                 WHERE table_schema = ? AND table_name IN (?, ?)",
                QueryOptions::new()
                    .bind(db_param)
                    .bind(tbl_param)
                    .bind(meta_tbl_param)
                    .limit(RowLimit::new(2, 4096).expect("valid limit")),
            )
            .await
            .map_err(|e| MigrateError {
                code: MigrateErrorCode::Database,
                message: "failed to inspect MySQL/MariaDB ledger tables",
                database_kind: Some(e.kind()),
                reason: e.reason(),
                constraint_kind: e.constraint_kind(),
            })?;
        let mut has_history = false;
        let mut has_meta = false;
        for row in &tbl_rows {
            let name = row
                .get::<String>("table_name")
                .map_err(|_| MigrateError::drift("invalid ledger table metadata"))?;
            if name == table {
                has_history = true;
            } else if name == format!("{table}_meta") {
                has_meta = true;
            }
        }
        match (has_history, has_meta) {
            (false, false) => return Ok((None, None)),
            (true, false) | (false, true) => {
                return Err(MigrateError::drift(
                    "MySQL/MariaDB migration ledger is incomplete",
                ));
            }
            (true, true) => {}
        }

        let mod_param = Parameter::new(DbType::Text, Value::Text(module.to_owned()))
            .map_err(|_| MigrateError::config("invalid module parameter"))?;
        let meta_rows = sess
            .fetch_all_async(
                &format!(
                    "SELECT fingerprint, barrier_version, barrier_checksum, \
                            dirty_version, dirty_checksum, dirty_direction, dirty_stage \
                     FROM `{database}`.`{table}_meta` WHERE module = ?"
                ),
                QueryOptions::new()
                    .bind(mod_param.clone())
                    .limit(RowLimit::new(1, 4096).expect("valid limit")),
            )
            .await
            .map_err(|e| MigrateError {
                code: MigrateErrorCode::Database,
                message: "failed to read migration meta row",
                database_kind: Some(e.kind()),
                reason: e.reason(),
                constraint_kind: e.constraint_kind(),
            })?;

        let Some(meta_row) = meta_rows.first() else {
            let stray_rows = sess
                .fetch_all_async(
                    &format!("SELECT version FROM `{database}`.`{table}` WHERE module = ? LIMIT 1"),
                    QueryOptions::new()
                        .bind(mod_param)
                        .limit(RowLimit::new(1, 1024).expect("valid limit")),
                )
                .await
                .map_err(|e| MigrateError {
                    code: MigrateErrorCode::Database,
                    message: "failed to inspect migration ledger rows",
                    database_kind: Some(e.kind()),
                    reason: e.reason(),
                    constraint_kind: e.constraint_kind(),
                })?;
            if !stray_rows.is_empty() {
                return Err(MigrateError::drift("inconsistent migration ledger rows"));
            }
            return Ok((None, None));
        };

        let fingerprint = meta_row
            .get::<String>("fingerprint")
            .map_err(|_| MigrateError::drift("invalid binding fingerprint in meta"))?;
        let bv = meta_row
            .get::<Option<i64>>("barrier_version")
            .map_err(|_| MigrateError::drift("invalid barrier version in meta"))?;
        let bc = meta_row
            .get::<Option<String>>("barrier_checksum")
            .map_err(|_| MigrateError::drift("invalid barrier checksum in meta"))?;
        let barrier = match (bv, bc) {
            (Some(v), Some(c)) => Some(Applied {
                version: u64::try_from(v)
                    .map_err(|_| MigrateError::drift("negative barrier version in meta"))?,
                checksum: c,
            }),
            (None, None) => None,
            _ => return Err(MigrateError::drift("inconsistent barrier columns in meta")),
        };

        let dv = meta_row
            .get::<Option<i64>>("dirty_version")
            .map_err(|_| MigrateError::drift("invalid dirty version in meta"))?;
        let dc = meta_row
            .get::<Option<String>>("dirty_checksum")
            .map_err(|_| MigrateError::drift("invalid dirty checksum in meta"))?;
        let dd = meta_row
            .get::<Option<String>>("dirty_direction")
            .map_err(|_| MigrateError::drift("invalid dirty direction in meta"))?;
        let ds = meta_row
            .get::<Option<String>>("dirty_stage")
            .map_err(|_| MigrateError::drift("invalid dirty stage in meta"))?;
        let dirty = match (dv, dc, dd, ds) {
            (None, None, None, None) => None,
            (Some(v), Some(c), Some(dir), Some(stg)) => {
                let direction = match dir.as_str() {
                    "up" => PlanDirection::Up,
                    "down" => PlanDirection::Down,
                    _ => return Err(MigrateError::drift("invalid dirty direction in meta")),
                };
                let stage = match stg.as_str() {
                    "started" => "started",
                    "script_done" => "script_done",
                    "script_failed" => "script_failed",
                    _ => return Err(MigrateError::drift("invalid dirty stage in meta")),
                };
                Some(DirtyInfo {
                    direction,
                    stage,
                    version: u64::try_from(v)
                        .map_err(|_| MigrateError::drift("negative dirty version in meta"))?,
                    checksum: c,
                })
            }
            _ => return Err(MigrateError::drift("inconsistent dirty columns in meta")),
        };

        let rows = sess
            .fetch_all_async(
                &format!(
                    "SELECT version, checksum, fingerprint FROM `{database}`.`{table}` \
                     WHERE module = ? ORDER BY version ASC"
                ),
                QueryOptions::new().bind(mod_param).limit(
                    RowLimit::new(MAX_MIGRATION_FILES + 1, 1024 * 1024).expect("valid limit"),
                ),
            )
            .await
            .map_err(|e| MigrateError {
                code: MigrateErrorCode::Database,
                message: "failed to read migration ledger rows",
                database_kind: Some(e.kind()),
                reason: e.reason(),
                constraint_kind: e.constraint_kind(),
            })?;

        let mut applied = Vec::with_capacity(rows.len());
        for row in &rows {
            let ver_i64 = row
                .get::<i64>("version")
                .map_err(|_| MigrateError::drift("invalid version in ledger"))?;
            let version = u64::try_from(ver_i64)
                .map_err(|_| MigrateError::drift("negative version in ledger"))?;
            let checksum = row
                .get::<String>("checksum")
                .map_err(|_| MigrateError::drift("invalid checksum in ledger"))?;
            let row_fp = row
                .get::<String>("fingerprint")
                .map_err(|_| MigrateError::drift("invalid fingerprint in ledger"))?;
            if row_fp != fingerprint {
                return Err(MigrateError::drift("inconsistent fingerprint in ledger"));
            }
            applied.push(Applied { version, checksum });
        }
        if let Some(b) = &barrier
            && applied.first() != Some(b)
        {
            return Err(MigrateError::drift("barrier does not match applied ledger"));
        }

        Ok((
            Some(PersistedHistory {
                applied,
                binding_fingerprint: fingerprint,
                barrier,
            }),
            dirty,
        ))
    }
    .await;

    let release_res = guard
        .session_mut()
        .fetch_all_async(
            "SELECT RELEASE_LOCK(?) AS released",
            QueryOptions::new()
                .bind(lock_param)
                .limit(RowLimit::new(1, 1024).expect("valid limit")),
        )
        .await;
    let released_ok = match &release_res {
        Ok(rows) => {
            rows.first()
                .and_then(|r| r.get_ordinal::<Option<i64>>(0).ok())
                .flatten()
                == Some(1)
        }
        Err(_) => false,
    };
    if released_ok {
        guard.disarm();
    }
    drop(guard);

    let result = inspect_res?;
    if let Err(err) = release_res {
        return Err(MigrateError {
            code: MigrateErrorCode::Database,
            message: "failed to release MySQL/MariaDB migration lock",
            database_kind: Some(err.kind()),
            reason: err.reason(),
            constraint_kind: err.constraint_kind(),
        });
    }
    if !released_ok {
        return Err(MigrateError::new(
            MigrateErrorCode::Database,
            "failed to release MySQL/MariaDB migration lock",
        ));
    }
    Ok(result)
}

#[cfg(not(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
)))]
async fn inspect_target_persisted(
    _db: &Db,
    _opts: &MigrateOptions,
) -> Result<(Option<PersistedHistory>, Option<DirtyInfo>), MigrateError> {
    Err(MigrateError::driver_unavailable())
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
async fn inspect_target_persisted(
    db: &Db,
    opts: &MigrateOptions,
) -> Result<(Option<PersistedHistory>, Option<DirtyInfo>), MigrateError> {
    match db.backend_handle() {
        #[cfg(feature = "sqlite")]
        BackendHandle::Sqlite(pool) => {
            let backend =
                neotales_migration_sqlite::SqliteBackend::new(&opts.table, opts.lock_timeout_ms)
                    .map_err(map_sqlite_err)?;
            let history = backend
                .inspect_with_pool(pool.as_ref(), &opts.module)
                .await
                .map_err(map_sqlite_err)?;
            Ok((history, None))
        }
        #[cfg(feature = "sqlite")]
        BackendHandle::SqliteMem(pool) => {
            let backend =
                neotales_migration_sqlite::SqliteBackend::new(&opts.table, opts.lock_timeout_ms)
                    .map_err(map_sqlite_err)?;
            let history = backend
                .inspect_with_pool(pool, &opts.module)
                .await
                .map_err(map_sqlite_err)?;
            Ok((history, None))
        }
        #[cfg(feature = "postgres")]
        BackendHandle::Postgres(pool) => {
            let schema = opts.schema.as_deref().unwrap_or(DEFAULT_POSTGRES_SCHEMA);
            let backend = neotales_migration_postgres::PostgresBackend::new(
                schema,
                &opts.table,
                Duration::from_millis(opts.lock_timeout_ms),
            )
            .map_err(map_postgres_err)?;
            let history = backend
                .inspect(pool.as_ref(), &opts.module)
                .await
                .map_err(map_postgres_err)?;
            Ok((history, None))
        }
        #[cfg(feature = "mysql")]
        BackendHandle::MySql(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MySQL database name is unavailable"))?;
            validate_mysql_database_name(database)?;
            let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            let lock_name = backend.lock_name();
            let session = pool
                .acquire_mysql_session()
                .await
                .map_err(|e| MigrateError {
                    code: MigrateErrorCode::Database,
                    message: "failed to acquire MySQL session for ledger inspection",
                    database_kind: Some(e.kind()),
                    reason: e.reason(),
                    constraint_kind: e.constraint_kind(),
                })?;
            inspect_mysql_family_locked(
                ConcreteMySqlSession::MySql(session),
                &lock_name,
                database,
                &opts.table,
                &opts.module,
                secs,
            )
            .await
        }
        #[cfg(feature = "mariadb")]
        BackendHandle::MariaDb(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
            validate_mysql_database_name(database)?;
            let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mariadb::MariaDbBackend::new(
                database,
                &opts.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mariadb_err)?;
            let lock_name = backend.lock_name();
            let session = pool
                .acquire_mariadb_session()
                .await
                .map_err(|e| MigrateError {
                    code: MigrateErrorCode::Database,
                    message: "failed to acquire MariaDB session for ledger inspection",
                    database_kind: Some(e.kind()),
                    reason: e.reason(),
                    constraint_kind: e.constraint_kind(),
                })?;
            inspect_mysql_family_locked(
                ConcreteMySqlSession::MariaDb(session),
                &lock_name,
                database,
                &opts.table,
                &opts.module,
                secs,
            )
            .await
        }
        #[cfg(feature = "mssql")]
        BackendHandle::Mssql(pool) => {
            let schema = opts.schema.as_deref().unwrap_or(DEFAULT_MSSQL_SCHEMA);
            let backend = neotales_migration_mssql::SqlServerBackend::new(
                schema,
                &opts.table,
                Duration::from_millis(opts.lock_timeout_ms),
            )
            .map_err(map_mssql_err)?;
            let history = backend
                .inspect(pool.as_ref(), &opts.module)
                .await
                .map_err(map_mssql_err)?;
            Ok((history, None))
        }
    }
}

fn validate_full_and_plan_up(
    compiled: &CompiledMigrations,
    persisted: Option<&PersistedHistory>,
    step: Option<usize>,
    to: Option<u64>,
) -> Result<(usize, usize), MigrateError> {
    if step.is_some() && to.is_some() {
        return Err(MigrateError::config("cannot specify both `step` and `to`"));
    }
    if step == Some(0) {
        return Err(MigrateError::config("`step` must be at least 1"));
    }

    let applied_len = if let Some(h) = persisted {
        if h.binding_fingerprint != compiled.binding_fingerprint {
            return Err(MigrateError::from(CoreMigrationError::BindingDrift));
        }
        compiled
            .migrations
            .validate_persisted(h)
            .map_err(MigrateError::from)?;
        h.applied.len()
    } else {
        0
    };

    let target_len = if let Some(n) = step {
        applied_len.saturating_add(n).min(compiled.items.len())
    } else if let Some(target_ver) = to {
        if target_ver == 0 {
            return Err(MigrateError::config("target version must be >= 1"));
        }
        let pos = compiled
            .items
            .iter()
            .position(|m| m.version == target_ver)
            .ok_or_else(|| MigrateError::config("target version not found in migrations"))?;
        let current_head = persisted.and_then(|h| h.applied.last()).map(|a| a.version);
        if current_head.is_some_and(|hv| target_ver < hv) {
            return Err(MigrateError::config(
                "target version is below current applied version; use down() to revert",
            ));
        }
        pos + 1
    } else {
        compiled.items.len()
    };

    Ok((applied_len, target_len))
}

fn validate_full_and_plan_down(
    compiled: &CompiledMigrations,
    persisted: Option<&PersistedHistory>,
    step: Option<usize>,
    to: Option<u64>,
) -> Result<(usize, Vec<neotales_migration::Planned>), MigrateError> {
    if step.is_some() && to.is_some() {
        return Err(MigrateError::config("cannot specify both `step` and `to`"));
    }
    if step == Some(0) {
        return Err(MigrateError::config("`step` must be at least 1"));
    }

    let h = persisted.ok_or_else(|| {
        MigrateError::new(
            MigrateErrorCode::Unregistered,
            "migration module is not registered",
        )
    })?;
    if h.binding_fingerprint != compiled.binding_fingerprint {
        return Err(MigrateError::from(CoreMigrationError::BindingDrift));
    }
    let state = compiled
        .migrations
        .validate_persisted(h)
        .map_err(MigrateError::from)?;

    let count = if let Some(n) = step {
        n
    } else if let Some(target_ver) = to {
        if target_ver == 0 {
            h.applied.len()
        } else {
            let pos = h
                .applied
                .iter()
                .position(|a| a.version == target_ver)
                .ok_or_else(|| {
                    MigrateError::config(
                        "target version is not currently applied in database ledger",
                    )
                })?;
            h.applied.len() - (pos + 1)
        }
    } else {
        1
    };

    let planned = compiled
        .migrations
        .plan_down(&state, &compiled.binding_fingerprint, count)
        .map_err(MigrateError::from)?;
    Ok((count, planned))
}

fn validate_target_mysql_db(target: &MigrationTarget<'_>) -> Result<(), MigrateError> {
    if let MigrationTarget::Config(DbConfig::MySql(cfg) | DbConfig::MariaDb(cfg)) = target {
        validate_mysql_database_name(cfg.database())?;
    }
    Ok(())
}

fn validate_step_to_args(step: Option<usize>, to: Option<u64>) -> Result<(), MigrateError> {
    if step.is_some() && to.is_some() {
        return Err(MigrateError::config("cannot specify both `step` and `to`"));
    }
    if step == Some(0) {
        return Err(MigrateError::config("`step` must be at least 1"));
    }
    Ok(())
}

fn validate_managed_objects_for_driver(
    driver: Driver,
    opts: &MigrateOptions,
) -> Result<(), MigrateError> {
    match driver {
        Driver::Sqlite | Driver::MySql | Driver::MariaDb => {
            #[cfg(any(feature = "sqlite", feature = "mysql", feature = "mariadb"))]
            {
                parse_unqualified_objects(&opts.managed_objects)?;
            }
            let _ = opts;
            Ok(())
        }
        Driver::Postgres => {
            #[cfg(feature = "postgres")]
            {
                let schema = opts.schema.as_deref().unwrap_or(DEFAULT_POSTGRES_SCHEMA);
                parse_schema_qualified_objects(&opts.managed_objects, schema)?;
            }
            let _ = opts;
            Ok(())
        }
        Driver::Mssql => {
            #[cfg(feature = "mssql")]
            {
                let schema = opts.schema.as_deref().unwrap_or(DEFAULT_MSSQL_SCHEMA);
                parse_schema_qualified_objects(&opts.managed_objects, schema)?;
            }
            let _ = opts;
            Ok(())
        }
    }
}

async fn inspect_target_or_readonly(
    target: MigrationTarget<'_>,
    opts: &MigrateOptions,
) -> Result<(Option<PersistedHistory>, Option<DirtyInfo>), MigrateError> {
    match target {
        #[cfg(feature = "sqlite")]
        MigrationTarget::Config(DbConfig::Sqlite(sqlite_cfg)) => {
            inspect_sqlite_readonly(sqlite_cfg, &opts.module, &opts.table, opts.lock_timeout_ms)
                .await
        }
        _ => {
            let owned = OwnedTarget::resolve(target).await?;
            let res = inspect_target_persisted(owned.db(), opts).await;
            owned.finish().await;
            res
        }
    }
}

#[cfg(feature = "sqlite")]
async fn sqlite_up_verified(
    pool: &dyn SqlitePool,
    opts: &MigrateOptions,
    persisted: Option<&PersistedHistory>,
    prefix_migrations: &Migrations,
    binding_fingerprint: &str,
) -> Result<(), MigrateError> {
    let objects = parse_unqualified_objects(&opts.managed_objects)?;
    let backend = neotales_migration_sqlite::SqliteBackend::new(&opts.table, opts.lock_timeout_ms)
        .map_err(map_sqlite_err)?;
    let drift_detected = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let verifying = VerifyingSqlitePool {
        inner: pool,
        expected: ExpectedSqliteSnapshot {
            table: &opts.table,
            module: &opts.module,
            persisted,
        },
        drift_detected: std::sync::Arc::clone(&drift_detected),
    };
    let res = backend
        .up_with_pool(
            &verifying,
            &opts.module,
            prefix_migrations,
            binding_fingerprint,
            &objects,
        )
        .await;
    if drift_detected.load(std::sync::atomic::Ordering::Acquire) {
        return Err(MigrateError::drift(
            "SQLite migration ledger changed concurrently before lock acquisition",
        ));
    }
    res.map_err(map_sqlite_err)
}

#[cfg(feature = "sqlite")]
async fn sqlite_down_verified(
    pool: &dyn SqlitePool,
    opts: &MigrateOptions,
    persisted: Option<&PersistedHistory>,
    bounded_migrations: &Migrations,
    binding_fingerprint: &str,
    count: usize,
) -> Result<(), MigrateError> {
    let objects = parse_unqualified_objects(&opts.managed_objects)?;
    let backend = neotales_migration_sqlite::SqliteBackend::new(&opts.table, opts.lock_timeout_ms)
        .map_err(map_sqlite_err)?;
    let drift_detected = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let verifying = VerifyingSqlitePool {
        inner: pool,
        expected: ExpectedSqliteSnapshot {
            table: &opts.table,
            module: &opts.module,
            persisted,
        },
        drift_detected: std::sync::Arc::clone(&drift_detected),
    };
    let res = backend
        .down_with_pool(
            &verifying,
            &opts.module,
            bounded_migrations,
            binding_fingerprint,
            count,
            &objects,
        )
        .await;
    if drift_detected.load(std::sync::atomic::Ordering::Acquire) {
        return Err(MigrateError::drift(
            "SQLite migration ledger changed concurrently before lock acquisition",
        ));
    }
    res.map_err(map_sqlite_err)
}

/// Strictly read-only inspection of migration status.
///
/// Never creates ledger tables on an uninitialized database.
///
/// # Errors
/// Returns [`MigrateError`] on invalid config, unavailable driver, connection failure,
/// or corrupt ledger structure.
pub async fn status(
    target: MigrationTarget<'_>,
    source: MigrationSource<'_>,
    opts: &MigrateOptions,
) -> Result<MigrationStatus, MigrateError> {
    validate_common_options(opts)?;
    let driver = target.driver();
    ensure_driver_available(driver)?;
    validate_target_mysql_db(&target)?;

    let compiled = resolve_and_compile(source, &opts.bindings, opts.baseline_version, driver)?;

    let (persisted_opt, dirty) = inspect_target_or_readonly(target, opts).await?;

    let by_version: BTreeMap<u64, &MigrationDef> =
        compiled.items.iter().map(|d| (d.version, d)).collect();

    let (initialized, applied, pending, drift, current_version) = match persisted_opt {
        None => {
            let pending = compiled
                .items
                .iter()
                .map(|d| PendingMigrationInfo {
                    version: d.version,
                    name: d.name.clone(),
                    checksum: d.checksum.clone(),
                    has_down: d.has_down(),
                    baseline: d.baseline,
                })
                .collect();
            (false, Vec::new(), pending, None, None)
        }
        Some(h) => {
            let applied_infos: Vec<AppliedMigrationInfo> = h
                .applied
                .iter()
                .map(|a| AppliedMigrationInfo {
                    version: a.version,
                    name: by_version.get(&a.version).map(|d| d.name.clone()),
                    checksum: a.checksum.clone(),
                })
                .collect();
            let current_version = h.applied.last().map(|a| a.version);

            let drift = if h.binding_fingerprint != compiled.binding_fingerprint {
                Some(DriftInfo {
                    kind: "binding_drift",
                    message: "binding fingerprint does not match persisted ledger",
                })
            } else if let Err(err) = compiled.migrations.validate_persisted(&h) {
                let kind = match err {
                    CoreMigrationError::Modified => "modified",
                    CoreMigrationError::UnknownApplied => "unknown_applied",
                    CoreMigrationError::HistoryDrift => "history_drift",
                    CoreMigrationError::InvalidBaseline => "invalid_baseline",
                    CoreMigrationError::BindingDrift => "binding_drift",
                    _ => "drift",
                };
                let mapped = MigrateError::from(err);
                Some(DriftInfo {
                    kind,
                    message: mapped.message(),
                })
            } else {
                None
            };

            let applied_versions: BTreeSet<u64> = h.applied.iter().map(|a| a.version).collect();
            let pending = compiled
                .items
                .iter()
                .filter(|d| !applied_versions.contains(&d.version))
                .map(|d| PendingMigrationInfo {
                    version: d.version,
                    name: d.name.clone(),
                    checksum: d.checksum.clone(),
                    has_down: d.has_down(),
                    baseline: d.baseline,
                })
                .collect();

            (true, applied_infos, pending, drift, current_version)
        }
    };

    let healthy = drift.is_none() && dirty.is_none();

    Ok(MigrationStatus {
        driver,
        module: opts.module.clone(),
        table: opts.table.clone(),
        initialized,
        healthy,
        current_version,
        binding_fingerprint: compiled.binding_fingerprint.clone(),
        applied,
        pending,
        drift,
        dirty,
    })
}

/// Strictly read-only dry-run plan of pending `up` or `down` steps.
///
/// Validates the full local migration set against the database ledger first.
/// Never creates ledger tables or executes SQL writes.
///
/// # Errors
/// Returns [`MigrateError`] on drift, dirty ledger, missing down SQL, baseline
/// violations, invalid T-SQL `GO` batches, or database failures.
pub async fn plan(
    target: MigrationTarget<'_>,
    source: MigrationSource<'_>,
    opts: &PlanOptions,
) -> Result<MigrationPlan, MigrateError> {
    validate_common_options(&opts.common)?;
    validate_step_to_args(opts.step, opts.to)?;
    let driver = target.driver();
    ensure_driver_available(driver)?;
    validate_target_mysql_db(&target)?;

    let compiled = resolve_and_compile(
        source,
        &opts.common.bindings,
        opts.common.baseline_version,
        driver,
    )?;

    let (persisted_opt, dirty) = inspect_target_or_readonly(target, &opts.common).await?;

    if dirty.is_some() {
        return Err(MigrateError::new(
            MigrateErrorCode::Dirty,
            "migration ledger is dirty; inspect schema and run reconcile",
        ));
    }

    let current_version = persisted_opt
        .as_ref()
        .and_then(|h| h.applied.last())
        .map(|a| a.version);

    let mut steps = Vec::new();
    match opts.direction {
        PlanDirection::Up => {
            let (applied_len, target_len) =
                validate_full_and_plan_up(&compiled, persisted_opt.as_ref(), opts.step, opts.to)?;
            for def in &compiled.items[applied_len..target_len] {
                let batches = if driver == Driver::Mssql {
                    let b = split_sql_server_batches(&def.up_sql).map_err(|_| {
                        MigrateError::invalid(
                            "SQL Server batch splitting failed (check GO directives and quotes)",
                        )
                    })?;
                    Some(b.into_iter().map(str::to_owned).collect())
                } else {
                    None
                };
                steps.push(PlannedStep {
                    version: def.version,
                    name: def.name.clone(),
                    checksum: def.checksum.clone(),
                    sql: def.up_sql.clone(),
                    batches,
                });
            }
            let target_version = steps.last().map(|s| s.version).or(current_version);
            Ok(MigrationPlan {
                driver,
                direction: PlanDirection::Up,
                current_version,
                target_version,
                steps,
            })
        }
        PlanDirection::Down => {
            let (_, planned) =
                validate_full_and_plan_down(&compiled, persisted_opt.as_ref(), opts.step, opts.to)?;
            let by_version: BTreeMap<u64, &MigrationDef> =
                compiled.items.iter().map(|d| (d.version, d)).collect();
            for p in &planned {
                let def = by_version
                    .get(&p.version)
                    .ok_or_else(|| MigrateError::drift("unknown migration version"))?;
                let batches = if driver == Driver::Mssql {
                    let b = split_sql_server_batches(&p.sql).map_err(|_| {
                        MigrateError::invalid(
                            "SQL Server batch splitting failed (check GO directives and quotes)",
                        )
                    })?;
                    Some(b.into_iter().map(str::to_owned).collect())
                } else {
                    None
                };
                steps.push(PlannedStep {
                    version: def.version,
                    name: def.name.clone(),
                    checksum: def.checksum.clone(),
                    sql: p.sql.clone(),
                    batches,
                });
            }
            let applied = persisted_opt
                .as_ref()
                .map(|h| h.applied.as_slice())
                .unwrap_or(&[]);
            let remaining = applied.len().saturating_sub(steps.len());
            let target_version = if remaining == 0 {
                None
            } else {
                Some(applied[remaining - 1].version)
            };
            Ok(MigrationPlan {
                driver,
                direction: PlanDirection::Down,
                current_version,
                target_version,
                steps,
            })
        }
    }
}

fn migration_summaries(
    items: &[MigrationDef],
    start: usize,
    end: usize,
) -> Result<Vec<MigrationSummary>, MigrateError> {
    if start > end || end > items.len() {
        return Err(MigrateError::drift(
            "migration ledger changed concurrently during apply",
        ));
    }
    Ok(items[start..end]
        .iter()
        .map(|d| MigrationSummary {
            version: d.version,
            name: d.name.clone(),
            checksum: d.checksum.clone(),
        })
        .collect())
}

#[cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn post_state_up_summary(
    items: &[MigrationDef],
    before_len: usize,
    applied_count_i64: i64,
    head: Option<(i64, &str)>,
) -> Result<(Vec<MigrationSummary>, Option<u64>, usize), MigrateError> {
    let after_len = usize::try_from(applied_count_i64)
        .map_err(|_| MigrateError::drift("invalid applied_count returned by backend"))?;
    let newly_applied = migration_summaries(items, before_len, after_len)?;
    let current_version = head
        .map(|(v, _)| u64::try_from(v))
        .transpose()
        .map_err(|_| MigrateError::drift("invalid head version returned by backend"))?;
    Ok((newly_applied, current_version, after_len))
}

#[cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
fn post_state_down_summary(
    applied_count_i64: i64,
    head: Option<(i64, &str)>,
) -> Result<(Option<u64>, usize), MigrateError> {
    let after_len = usize::try_from(applied_count_i64)
        .map_err(|_| MigrateError::drift("invalid applied_count returned by backend"))?;
    let current_version = head
        .map(|(v, _)| u64::try_from(v))
        .transpose()
        .map_err(|_| MigrateError::drift("invalid head version returned by backend"))?;
    Ok((current_version, after_len))
}

/// Applies pending `up` migrations (all, `--step <n>`, or `--to <version>`).
///
/// Validates the full local migration set against persisted history first
/// before slicing any `--step` / `--to` prefix.
///
/// # Errors
/// Returns [`MigrateError`] on drift, dirty ledger, untracked objects, lock
/// timeout, invalid SQL/batches, or database failure.
pub async fn up(
    target: MigrationTarget<'_>,
    source: MigrationSource<'_>,
    opts: &UpOptions,
) -> Result<MigrationApplyResult, MigrateError> {
    validate_common_options(&opts.common)?;
    validate_step_to_args(opts.step, opts.to)?;
    let driver = target.driver();
    ensure_driver_available(driver)?;
    validate_target_mysql_db(&target)?;
    validate_managed_objects_for_driver(driver, &opts.common)?;

    let compiled = resolve_and_compile(
        source,
        &opts.common.bindings,
        opts.common.baseline_version,
        driver,
    )?;
    let is_unbounded = opts.step.is_none() && opts.to.is_none();

    let owned = OwnedTarget::resolve(target).await?;
    let res = async {
        let db = owned.db();

        // For unbounded Postgres `up`, skip unlocked `inspect_target_persisted` entirely:
        // `VerifyingPostgresPool` observes `before_len` inside the locked transaction,
        // and `PostgresBackend::up` validates & applies all pending migrations atomically.
        #[cfg(feature = "postgres")]
        if is_unbounded && let BackendHandle::Postgres(pool) = db.backend_handle() {
            let schema = opts
                .common
                .schema
                .as_deref()
                .unwrap_or(DEFAULT_POSTGRES_SCHEMA);
            let objects = parse_schema_qualified_objects(&opts.common.managed_objects, schema)?;
            let backend = neotales_migration_postgres::PostgresBackend::new(
                schema,
                &opts.common.table,
                Duration::from_millis(opts.common.lock_timeout_ms),
            )
            .map_err(map_postgres_err)?;
            let drift_detected = Arc::new(AtomicBool::new(false));
            let observed_before_count = Arc::new(AtomicUsize::new(0));
            let verifying = VerifyingPostgresPool {
                inner: pool.as_ref(),
                schema,
                table: &opts.common.table,
                module: &opts.common.module,
                expected: None,
                verify_expected: false,
                drift_detected: Arc::clone(&drift_detected),
                observed_before_count: Arc::clone(&observed_before_count),
            };
            let post_state = backend
                .up(
                    &verifying,
                    &opts.common.module,
                    &compiled.migrations,
                    &compiled.binding_fingerprint,
                    &objects,
                )
                .await
                .map_err(map_postgres_err)?;
            let before_len = observed_before_count.load(Ordering::Acquire);
            let (newly_applied, current_version, applied_count) = post_state_up_summary(
                &compiled.items,
                before_len,
                post_state.applied_count(),
                post_state.head(),
            )?;
            return Ok(MigrationApplyResult {
                driver,
                direction: PlanDirection::Up,
                applied: newly_applied,
                current_version,
                applied_count,
            });
        }

        let (persisted_opt, dirty) = inspect_target_persisted(db, &opts.common).await?;

        if dirty.is_some() {
            return Err(MigrateError::dirty(
                "migration ledger is dirty; inspect schema and run reconcile",
            ));
        }

        let (applied_len, target_len) =
            validate_full_and_plan_up(&compiled, persisted_opt.as_ref(), opts.step, opts.to)?;

        #[cfg_attr(
            not(any(
                feature = "sqlite",
                feature = "postgres",
                feature = "mysql",
                feature = "mariadb",
                feature = "mssql"
            )),
            allow(unused_variables)
        )]
        let prefix_migrations;
        #[cfg_attr(
            not(any(
                feature = "sqlite",
                feature = "postgres",
                feature = "mysql",
                feature = "mariadb",
                feature = "mssql"
            )),
            allow(unused_variables)
        )]
        let target_migrations: &Migrations = if is_unbounded {
            &compiled.migrations
        } else {
            prefix_migrations = Migrations::new(compiled.native[..target_len].to_vec())
                .map_err(MigrateError::from)?;
            &prefix_migrations
        };

        // Always invoke the backend even when `newly_applied` is empty so uninitialized
        // databases still perform registration / untracked-object / ledger validation
        // consistently (matching upstream `Migrations::plan_up` + backend `up`).
        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        let (newly_applied, current_version, applied_count) = match db.backend_handle() {
            #[cfg(feature = "sqlite")]
            BackendHandle::Sqlite(pool) => {
                sqlite_up_verified(
                    pool.as_ref(),
                    &opts.common,
                    persisted_opt.as_ref(),
                    target_migrations,
                    &compiled.binding_fingerprint,
                )
                .await?;
                let newly_applied = migration_summaries(&compiled.items, applied_len, target_len)?;
                let current_version = if target_len == 0 {
                    None
                } else {
                    Some(compiled.items[target_len - 1].version)
                };
                (newly_applied, current_version, target_len)
            }
            #[cfg(feature = "sqlite")]
            BackendHandle::SqliteMem(pool) => {
                sqlite_up_verified(
                    pool,
                    &opts.common,
                    persisted_opt.as_ref(),
                    target_migrations,
                    &compiled.binding_fingerprint,
                )
                .await?;
                let newly_applied = migration_summaries(&compiled.items, applied_len, target_len)?;
                let current_version = if target_len == 0 {
                    None
                } else {
                    Some(compiled.items[target_len - 1].version)
                };
                (newly_applied, current_version, target_len)
            }
            #[cfg(feature = "postgres")]
            BackendHandle::Postgres(pool) => {
                let schema = opts
                    .common
                    .schema
                    .as_deref()
                    .unwrap_or(DEFAULT_POSTGRES_SCHEMA);
                let objects = parse_schema_qualified_objects(&opts.common.managed_objects, schema)?;
                let backend = neotales_migration_postgres::PostgresBackend::new(
                    schema,
                    &opts.common.table,
                    Duration::from_millis(opts.common.lock_timeout_ms),
                )
                .map_err(map_postgres_err)?;
                let drift_detected = Arc::new(AtomicBool::new(false));
                let observed_before_count = Arc::new(AtomicUsize::new(0));
                let verifying = VerifyingPostgresPool {
                    inner: pool.as_ref(),
                    schema,
                    table: &opts.common.table,
                    module: &opts.common.module,
                    expected: persisted_opt.as_ref(),
                    verify_expected: true,
                    drift_detected: Arc::clone(&drift_detected),
                    observed_before_count,
                };
                let post_res = backend
                    .up(
                        &verifying,
                        &opts.common.module,
                        target_migrations,
                        &compiled.binding_fingerprint,
                        &objects,
                    )
                    .await;
                if drift_detected.load(Ordering::Acquire) {
                    return Err(MigrateError::drift(
                        "PostgreSQL migration ledger changed concurrently before lock acquisition",
                    ));
                }
                let post_state = post_res.map_err(map_postgres_err)?;
                post_state_up_summary(
                    &compiled.items,
                    applied_len,
                    post_state.applied_count(),
                    post_state.head(),
                )?
            }
            // Note: `neotales-migration-{mysql,mariadb,mssql}` 0.0.0-alpha.1 take concrete
            // pool providers (`&MySqlPoolProvider`, `&MariaDbPoolProvider`, `&MssqlPoolProvider`)
            // rather than `&dyn Pool`, so we cannot hook inside their lock acquisition;
            // unbounded `up` delegates full `&compiled.migrations` validation/execution directly
            // to the backend lock, bounded `up` caps the max target via `target_migrations`,
            // and results are derived from the backend's returned post-lock `ModuleState`.
            #[cfg(feature = "mysql")]
            BackendHandle::MySql(pool) => {
                let database = db
                    .database_name()
                    .ok_or_else(|| MigrateError::config("MySQL database name is unavailable"))?;
                validate_mysql_database_name(database)?;
                let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
                let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
                let backend = neotales_migration_mysql::MySqlBackend::new(
                    database,
                    &opts.common.table,
                    Duration::from_secs(secs),
                )
                .map_err(map_mysql_err)?;
                let post_state = backend
                    .up(
                        pool.as_ref(),
                        &opts.common.module,
                        target_migrations,
                        &compiled.binding_fingerprint,
                        &objects,
                    )
                    .await
                    .map_err(map_mysql_err)?;
                post_state_up_summary(
                    &compiled.items,
                    applied_len,
                    post_state.applied_count(),
                    post_state.head(),
                )?
            }
            #[cfg(feature = "mariadb")]
            BackendHandle::MariaDb(pool) => {
                let database = db
                    .database_name()
                    .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
                validate_mysql_database_name(database)?;
                let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
                let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
                let backend = neotales_migration_mariadb::MariaDbBackend::new(
                    database,
                    &opts.common.table,
                    Duration::from_secs(secs),
                )
                .map_err(map_mariadb_err)?;
                let post_state = backend
                    .up(
                        pool.as_ref(),
                        &opts.common.module,
                        target_migrations,
                        &compiled.binding_fingerprint,
                        &objects,
                    )
                    .await
                    .map_err(map_mariadb_err)?;
                post_state_up_summary(
                    &compiled.items,
                    applied_len,
                    post_state.applied_count(),
                    post_state.head(),
                )?
            }
            #[cfg(feature = "mssql")]
            BackendHandle::Mssql(pool) => {
                let schema = opts
                    .common
                    .schema
                    .as_deref()
                    .unwrap_or(DEFAULT_MSSQL_SCHEMA);
                let objects = parse_schema_qualified_objects(&opts.common.managed_objects, schema)?;
                let backend = neotales_migration_mssql::SqlServerBackend::new(
                    schema,
                    &opts.common.table,
                    Duration::from_millis(opts.common.lock_timeout_ms),
                )
                .map_err(map_mssql_err)?;
                let post_state = backend
                    .up(
                        pool.as_ref(),
                        &opts.common.module,
                        target_migrations,
                        &compiled.binding_fingerprint,
                        &objects,
                    )
                    .await
                    .map_err(map_mssql_err)?;
                post_state_up_summary(
                    &compiled.items,
                    applied_len,
                    post_state.applied_count(),
                    post_state.head(),
                )?
            }
        };

        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        let (newly_applied, current_version, applied_count) = {
            let newly_applied = migration_summaries(&compiled.items, applied_len, target_len)?;
            let current_version = if target_len == 0 {
                None
            } else {
                Some(compiled.items[target_len - 1].version)
            };
            (newly_applied, current_version, target_len)
        };

        Ok(MigrationApplyResult {
            driver,
            direction: PlanDirection::Up,
            applied: newly_applied,
            current_version,
            applied_count,
        })
    }
    .await;
    owned.finish().await;
    res
}

/// Reverts applied migrations (`--step <n>`, `--to <version>`, or default `1`).
///
/// # Errors
/// Returns [`MigrateError`] on unregistered module, drift, dirty ledger,
/// missing down SQL, baseline barrier violation, or database failure.
pub async fn down(
    target: MigrationTarget<'_>,
    source: MigrationSource<'_>,
    opts: &DownOptions,
) -> Result<MigrationApplyResult, MigrateError> {
    validate_common_options(&opts.common)?;
    validate_step_to_args(opts.step, opts.to)?;
    let driver = target.driver();
    ensure_driver_available(driver)?;
    validate_target_mysql_db(&target)?;
    validate_managed_objects_for_driver(driver, &opts.common)?;

    let compiled = resolve_and_compile(
        source,
        &opts.common.bindings,
        opts.common.baseline_version,
        driver,
    )?;

    let owned = OwnedTarget::resolve(target).await?;
    let res = async {
        let db = owned.db();
        let (persisted_opt, dirty) = inspect_target_persisted(db, &opts.common).await?;

        if dirty.is_some() {
            return Err(MigrateError::dirty(
                "migration ledger is dirty; inspect schema and run reconcile",
            ));
        }

        let (count, planned) =
            validate_full_and_plan_down(&compiled, persisted_opt.as_ref(), opts.step, opts.to)?;
        let prior_applied = persisted_opt
            .as_ref()
            .map(|h| h.applied.as_slice())
            .unwrap_or(&[]);
        let remaining_count = prior_applied.len().saturating_sub(count);
        let default_current_version = if remaining_count == 0 {
            None
        } else {
            Some(prior_applied[remaining_count - 1].version)
        };

        #[cfg_attr(
            not(any(
                feature = "sqlite",
                feature = "postgres",
                feature = "mysql",
                feature = "mariadb",
                feature = "mssql"
            )),
            allow(unused_variables)
        )]
        let bounded_migrations = Migrations::new(compiled.native[..prior_applied.len()].to_vec())
            .map_err(MigrateError::from)?;

        let by_version: BTreeMap<u64, &MigrationDef> =
            compiled.items.iter().map(|d| (d.version, d)).collect();
        let reverted: Vec<MigrationSummary> = planned
            .iter()
            .filter_map(|p| {
                by_version.get(&p.version).map(|d| MigrationSummary {
                    version: d.version,
                    name: d.name.clone(),
                    checksum: d.checksum.clone(),
                })
            })
            .collect();

        #[cfg(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        ))]
        let (current_version, applied_count) = match db.backend_handle() {
            #[cfg(feature = "sqlite")]
            BackendHandle::Sqlite(pool) => {
                sqlite_down_verified(
                    pool.as_ref(),
                    &opts.common,
                    persisted_opt.as_ref(),
                    &bounded_migrations,
                    &compiled.binding_fingerprint,
                    count,
                )
                .await?;
                (default_current_version, remaining_count)
            }
            #[cfg(feature = "sqlite")]
            BackendHandle::SqliteMem(pool) => {
                sqlite_down_verified(
                    pool,
                    &opts.common,
                    persisted_opt.as_ref(),
                    &bounded_migrations,
                    &compiled.binding_fingerprint,
                    count,
                )
                .await?;
                (default_current_version, remaining_count)
            }
            #[cfg(feature = "postgres")]
            BackendHandle::Postgres(pool) => {
                let schema = opts
                    .common
                    .schema
                    .as_deref()
                    .unwrap_or(DEFAULT_POSTGRES_SCHEMA);
                let objects = parse_schema_qualified_objects(&opts.common.managed_objects, schema)?;
                let backend = neotales_migration_postgres::PostgresBackend::new(
                    schema,
                    &opts.common.table,
                    Duration::from_millis(opts.common.lock_timeout_ms),
                )
                .map_err(map_postgres_err)?;
                let drift_detected = Arc::new(AtomicBool::new(false));
                let observed_before_count = Arc::new(AtomicUsize::new(0));
                let verifying = VerifyingPostgresPool {
                    inner: pool.as_ref(),
                    schema,
                    table: &opts.common.table,
                    module: &opts.common.module,
                    expected: persisted_opt.as_ref(),
                    verify_expected: true,
                    drift_detected: Arc::clone(&drift_detected),
                    observed_before_count,
                };
                let post_res = backend
                    .down(
                        &verifying,
                        &opts.common.module,
                        &bounded_migrations,
                        &compiled.binding_fingerprint,
                        count,
                        &objects,
                    )
                    .await;
                if drift_detected.load(Ordering::Acquire) {
                    return Err(MigrateError::drift(
                        "PostgreSQL migration ledger changed concurrently before lock acquisition",
                    ));
                }
                let post_state = post_res.map_err(map_postgres_err)?;
                post_state_down_summary(post_state.applied_count(), post_state.head())?
            }
            // Note: `neotales-migration-{mysql,mariadb}` 0.0.0-alpha.1 take concrete
            // `&MySqlPoolProvider` / `&MariaDbPoolProvider` and do not expose `&dyn Pool`
            // or a locked `down_to` method. For `--to` with `count > 1`, revert one step
            // at a time with locked re-inspection before each subsequent step so concurrent
            // writers cannot cause multi-step over-rollback past `--to`.
            #[cfg(feature = "mysql")]
            BackendHandle::MySql(pool) => {
                let database = db
                    .database_name()
                    .ok_or_else(|| MigrateError::config("MySQL database name is unavailable"))?;
                validate_mysql_database_name(database)?;
                let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
                let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
                let backend = neotales_migration_mysql::MySqlBackend::new(
                    database,
                    &opts.common.table,
                    Duration::from_secs(secs),
                )
                .map_err(map_mysql_err)?;
                let post_state = if opts.to.is_some() && count > 1 {
                    let lock_name = backend.lock_name();
                    let mut last_state = None;
                    for step_idx in 0..count {
                        let cur_len = prior_applied.len() - step_idx;
                        if step_idx > 0 {
                            let session =
                                pool.acquire_mysql_session().await.map_err(|e| MigrateError {
                                    code: MigrateErrorCode::Database,
                                    message: "failed to acquire MySQL session for ledger inspection",
                                    database_kind: Some(e.kind()),
                reason: e.reason(),
                constraint_kind: e.constraint_kind(),
                                })?;
                            let (cur_hist, cur_dirty) = inspect_mysql_family_locked(
                                ConcreteMySqlSession::MySql(session),
                                &lock_name,
                                database,
                                &opts.common.table,
                                &opts.common.module,
                                secs,
                            )
                            .await?;
                            if cur_dirty.is_some() {
                                return Err(MigrateError::dirty(
                                    "migration ledger became dirty during down",
                                ));
                            }
                            let Some(cur_hist) = cur_hist else {
                                return Err(MigrateError::drift(
                                    "MySQL migration ledger changed concurrently during down",
                                ));
                            };
                            if cur_hist.applied != prior_applied[..cur_len] {
                                return Err(MigrateError::drift(
                                    "MySQL migration ledger changed concurrently during down",
                                ));
                            }
                        }
                        let step_bounded = Migrations::new(compiled.native[..cur_len].to_vec())
                            .map_err(MigrateError::from)?;
                        last_state = Some(
                            backend
                                .down(
                                    pool.as_ref(),
                                    &opts.common.module,
                                    &step_bounded,
                                    &compiled.binding_fingerprint,
                                    1,
                                    &objects,
                                )
                                .await
                                .map_err(map_mysql_err)?,
                        );
                    }
                    last_state.expect("count > 1 executes at least one step")
                } else {
                    backend
                        .down(
                            pool.as_ref(),
                            &opts.common.module,
                            &bounded_migrations,
                            &compiled.binding_fingerprint,
                            count,
                            &objects,
                        )
                        .await
                        .map_err(map_mysql_err)?
                };
                post_state_down_summary(post_state.applied_count(), post_state.head())?
            }
            #[cfg(feature = "mariadb")]
            BackendHandle::MariaDb(pool) => {
                let database = db
                    .database_name()
                    .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
                validate_mysql_database_name(database)?;
                let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
                let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
                let backend = neotales_migration_mariadb::MariaDbBackend::new(
                    database,
                    &opts.common.table,
                    Duration::from_secs(secs),
                )
                .map_err(map_mariadb_err)?;
                let post_state = if opts.to.is_some() && count > 1 {
                    let lock_name = backend.lock_name();
                    let mut last_state = None;
                    for step_idx in 0..count {
                        let cur_len = prior_applied.len() - step_idx;
                        if step_idx > 0 {
                            let session =
                                pool.acquire_mariadb_session().await.map_err(|e| MigrateError {
                                    code: MigrateErrorCode::Database,
                                    message:
                                        "failed to acquire MariaDB session for ledger inspection",
                                    database_kind: Some(e.kind()),
                reason: e.reason(),
                constraint_kind: e.constraint_kind(),
                                })?;
                            let (cur_hist, cur_dirty) = inspect_mysql_family_locked(
                                ConcreteMySqlSession::MariaDb(session),
                                &lock_name,
                                database,
                                &opts.common.table,
                                &opts.common.module,
                                secs,
                            )
                            .await?;
                            if cur_dirty.is_some() {
                                return Err(MigrateError::dirty(
                                    "migration ledger became dirty during down",
                                ));
                            }
                            let Some(cur_hist) = cur_hist else {
                                return Err(MigrateError::drift(
                                    "MariaDB migration ledger changed concurrently during down",
                                ));
                            };
                            if cur_hist.applied != prior_applied[..cur_len] {
                                return Err(MigrateError::drift(
                                    "MariaDB migration ledger changed concurrently during down",
                                ));
                            }
                        }
                        let step_bounded = Migrations::new(compiled.native[..cur_len].to_vec())
                            .map_err(MigrateError::from)?;
                        last_state = Some(
                            backend
                                .down(
                                    pool.as_ref(),
                                    &opts.common.module,
                                    &step_bounded,
                                    &compiled.binding_fingerprint,
                                    1,
                                    &objects,
                                )
                                .await
                                .map_err(map_mariadb_err)?,
                        );
                    }
                    last_state.expect("count > 1 executes at least one step")
                } else {
                    backend
                        .down(
                            pool.as_ref(),
                            &opts.common.module,
                            &bounded_migrations,
                            &compiled.binding_fingerprint,
                            count,
                            &objects,
                        )
                        .await
                        .map_err(map_mariadb_err)?
                };
                post_state_down_summary(post_state.applied_count(), post_state.head())?
            }
            // Note: `neotales-migration-mssql` 0.0.0-alpha.1 takes `&MssqlPoolProvider`
            // (owning `sp_getapplock` internally without `&dyn Pool` or `down_to`),
            // so `down` executes atomically in a single transaction and reports
            // the returned post-lock `ModuleState`.
            #[cfg(feature = "mssql")]
            BackendHandle::Mssql(pool) => {
                let schema = opts
                    .common
                    .schema
                    .as_deref()
                    .unwrap_or(DEFAULT_MSSQL_SCHEMA);
                let objects = parse_schema_qualified_objects(&opts.common.managed_objects, schema)?;
                let backend = neotales_migration_mssql::SqlServerBackend::new(
                    schema,
                    &opts.common.table,
                    Duration::from_millis(opts.common.lock_timeout_ms),
                )
                .map_err(map_mssql_err)?;
                let post_state = backend
                    .down(
                        pool.as_ref(),
                        &opts.common.module,
                        &bounded_migrations,
                        &compiled.binding_fingerprint,
                        count,
                        &objects,
                    )
                    .await
                    .map_err(map_mssql_err)?;
                post_state_down_summary(post_state.applied_count(), post_state.head())?
            }
        };

        #[cfg(not(any(
            feature = "sqlite",
            feature = "postgres",
            feature = "mysql",
            feature = "mariadb",
            feature = "mssql"
        )))]
        let (current_version, applied_count) = (default_current_version, remaining_count);

        Ok(MigrationApplyResult {
            driver,
            direction: PlanDirection::Down,
            applied: reverted,
            current_version,
            applied_count,
        })
    }
    .await;
    owned.finish().await;
    res
}

/// Validates local migration files and optionally verifies consistency against a target database.
///
/// # Errors
/// Returns [`MigrateError`] on invalid local migrations, drift, or dirty ledger.
pub async fn verify(
    source: MigrationSource<'_>,
    target: Option<MigrationTarget<'_>>,
    opts: &MigrateOptions,
) -> Result<MigrationVerifyResult, MigrateError> {
    validate_common_options(opts)?;
    let Some(tgt) = target else {
        let compiled = match source {
            MigrationSource::Prepared(prepared) => {
                let dialect = to_migration_dialect(prepared.driver);
                let binding_ids = validate_binding_map(&opts.bindings)?;
                let expected_fp = compute_binding_fingerprint(&binding_ids, dialect)?;
                if prepared.baseline_version != opts.baseline_version
                    || prepared.compiled.binding_fingerprint != expected_fp
                {
                    return Err(MigrateError::config(
                        "prepared migrations do not match target options",
                    ));
                }
                Arc::clone(&prepared.compiled)
            }
            other => {
                let defs = resolve_source(other, &opts.bindings, opts.baseline_version, None)?;
                let driver = defs
                    .iter()
                    .find_map(|d| d.bound_driver)
                    .unwrap_or(Driver::Sqlite);
                Arc::new(compile_migrations(defs, driver, &opts.bindings)?)
            }
        };
        return Ok(MigrationVerifyResult {
            valid: true,
            driver: None,
            local_count: compiled.items.len(),
            applied_count: 0,
            pending_count: compiled.items.len(),
            binding_fingerprint: compiled.binding_fingerprint.clone(),
        });
    };

    let driver = tgt.driver();
    ensure_driver_available(driver)?;
    validate_target_mysql_db(&tgt)?;

    let compiled = resolve_and_compile(source, &opts.bindings, opts.baseline_version, driver)?;

    let (persisted_opt, dirty) = inspect_target_or_readonly(tgt, opts).await?;

    if dirty.is_some() {
        return Err(MigrateError::new(
            MigrateErrorCode::Dirty,
            "migration ledger is dirty; inspect schema and run reconcile",
        ));
    }

    let applied_count = if let Some(h) = persisted_opt {
        if h.binding_fingerprint != compiled.binding_fingerprint {
            return Err(MigrateError::from(CoreMigrationError::BindingDrift));
        }
        compiled
            .migrations
            .validate_persisted(&h)
            .map_err(MigrateError::from)?;
        h.applied.len()
    } else {
        0
    };

    Ok(MigrationVerifyResult {
        valid: true,
        driver: Some(driver),
        local_count: compiled.items.len(),
        applied_count,
        pending_count: compiled.items.len().saturating_sub(applied_count),
        binding_fingerprint: compiled.binding_fingerprint.clone(),
    })
}

/// Clears a MySQL or MariaDB dirty migration marker after manual operator inspection.
///
/// # Errors
/// Returns [`MigrateErrorCode::Unsupported`] on SQLite, PostgreSQL, and SQL Server.
pub async fn reconcile(
    target: MigrationTarget<'_>,
    source: MigrationSource<'_>,
    outcome: ReconcileOutcome,
    opts: &MigrateOptions,
) -> Result<(), MigrateError> {
    validate_common_options(opts)?;
    let driver = target.driver();
    ensure_driver_available(driver)?;

    if !matches!(driver, Driver::MySql | Driver::MariaDb) {
        return Err(MigrateError::unsupported(
            "reconcile is only supported on MySQL and MariaDB",
        ));
    }
    validate_target_mysql_db(&target)?;

    let compiled = resolve_and_compile(source, &opts.bindings, opts.baseline_version, driver)?;

    let owned = OwnedTarget::resolve(target).await?;
    let res = async {
        let db = owned.db();

        #[cfg(any(feature = "mysql", feature = "mariadb"))]
        match db.backend_handle() {
            #[cfg(feature = "mysql")]
            BackendHandle::MySql(pool) => {
                let database = db
                    .database_name()
                    .ok_or_else(|| MigrateError::config("MySQL database name is unavailable"))?;
                validate_mysql_database_name(database)?;
                let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
                let backend = neotales_migration_mysql::MySqlBackend::new(
                    database,
                    &opts.table,
                    Duration::from_secs(secs),
                )
                .map_err(map_mysql_err)?;
                let my_outcome = match outcome {
                    ReconcileOutcome::Applied => {
                        neotales_migration_mysql::ReconcileOutcome::Applied
                    }
                    ReconcileOutcome::Reverted => {
                        neotales_migration_mysql::ReconcileOutcome::NotApplied
                    }
                };
                backend
                    .reconcile(
                        pool.as_ref(),
                        &opts.module,
                        &compiled.migrations,
                        &compiled.binding_fingerprint,
                        my_outcome,
                    )
                    .await
                    .map_err(map_mysql_err)?;
                Ok(())
            }
            #[cfg(feature = "mariadb")]
            BackendHandle::MariaDb(pool) => {
                let database = db
                    .database_name()
                    .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
                validate_mysql_database_name(database)?;
                let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
                let backend = neotales_migration_mariadb::MariaDbBackend::new(
                    database,
                    &opts.table,
                    Duration::from_secs(secs),
                )
                .map_err(map_mariadb_err)?;
                let md_outcome = match outcome {
                    ReconcileOutcome::Applied => {
                        neotales_migration_mariadb::ReconcileOutcome::Applied
                    }
                    ReconcileOutcome::Reverted => {
                        neotales_migration_mariadb::ReconcileOutcome::NotApplied
                    }
                };
                backend
                    .reconcile(
                        pool.as_ref(),
                        &opts.module,
                        &compiled.migrations,
                        &compiled.binding_fingerprint,
                        md_outcome,
                    )
                    .await
                    .map_err(map_mariadb_err)?;
                Ok(())
            }
            _ => Err(MigrateError::unsupported(
                "reconcile is only supported on MySQL and MariaDB",
            )),
        }

        #[cfg(not(any(feature = "mysql", feature = "mariadb")))]
        {
            let _ = (db, compiled, outcome);
            Err(MigrateError::driver_unavailable())
        }
    }
    .await;
    owned.finish().await;
    res
}

/// Loads and validates a single baseline SQL file (`NNNN_name.up.sql` or `NNNN_name.sql`).
///
/// # Errors
/// Returns [`MigrateError`] on missing/non-regular file, symlink escapes,
/// size (`> 4 MiB`) limit violations, invalid filenames, invalid directives, or empty SQL.
pub fn load_single_baseline_file(path: &Path) -> Result<MigrationDef, MigrateError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| MigrateError::io("baseline migration file does not exist"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(MigrateError::invalid(
            "baseline migration path must be a regular non-symlink file",
        ));
    }
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let canonical_dir = fs::canonicalize(parent)
        .map_err(|_| MigrateError::io("could not resolve baseline parent directory"))?;
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| MigrateError::invalid("baseline filename is not valid UTF-8"))?;
    let Some((version, name, kind)) = parse_migration_filename(file_name)? else {
        return Err(MigrateError::invalid(
            "baseline filename must match NNNN_name.{up.sql,sql}",
        ));
    };
    #[cfg(unix)]
    let content = {
        let pinned_dir = open_pinned_dir(&canonical_dir)?;
        read_bounded_sql_file_at(
            &pinned_dir,
            path.file_name()
                .ok_or_else(|| MigrateError::invalid("baseline filename is not valid UTF-8"))?,
        )?
    };
    #[cfg(not(unix))]
    let content = read_bounded_sql_file(&canonical_dir, path)?;
    let (up_sql, format) = match kind {
        FileKind::Up => {
            if content.trim().is_empty() {
                return Err(MigrateError::invalid("baseline SQL must not be empty"));
            }
            (content, MigrationFormat::Paired)
        }
        FileKind::Single => {
            let (up, _) = parse_single_file_directives(&content)?;
            (up, MigrationFormat::SingleFile)
        }
        FileKind::Down => {
            return Err(MigrateError::invalid(
                "baseline file cannot be a `.down.sql` file",
            ));
        }
    };

    let mig = Migration::new(version, name.clone(), up_sql.clone(), None)
        .map_err(MigrateError::from)?
        .into_baseline();

    Ok(MigrationDef {
        version,
        name,
        up_sql,
        down_sql: None,
        checksum: mig.checksum().to_owned(),
        baseline: true,
        format,
        bound_driver: None,
    })
}

/// Atomically compacts applied legacy migrations into an irreversible baseline
/// on SQLite and PostgreSQL.
///
/// # Errors
/// Returns [`MigrateErrorCode::Unsupported`] on MySQL, MariaDB, and SQL Server,
/// or [`MigrateError`] on drift, invalid baseline, or database failure.
pub async fn flatten(
    target: MigrationTarget<'_>,
    opts: FlattenOptions<'_>,
) -> Result<(), MigrateError> {
    validate_common_options(&opts.common)?;
    let driver = target.driver();
    ensure_driver_available(driver)?;

    if !matches!(driver, Driver::Sqlite | Driver::Postgres) {
        return Err(MigrateError::unsupported(
            "flatten is only supported on SQLite and PostgreSQL",
        ));
    }
    validate_managed_objects_for_driver(driver, &opts.common)?;

    let baseline_mig = compile_flatten_baseline(opts.baseline, &opts.common.bindings, driver)?;
    let baseline_ver = baseline_mig.version();

    let (legacy_native, binding_fingerprint) = match opts.legacy {
        MigrationSource::Prepared(prep) => {
            let compiled_legacy = resolve_and_compile(
                MigrationSource::Prepared(prep),
                &opts.common.bindings,
                None,
                driver,
            )?;
            let max_ver = opts
                .legacy_max_version
                .unwrap_or(baseline_ver.saturating_sub(1));
            let legacy_native: Vec<Migration> = if opts.legacy_max_version.is_some() {
                compiled_legacy
                    .native
                    .iter()
                    .filter(|m| m.version() <= max_ver)
                    .cloned()
                    .collect()
            } else {
                compiled_legacy
                    .native
                    .iter()
                    .filter(|m| m.version() < baseline_ver)
                    .cloned()
                    .collect()
            };
            (legacy_native, compiled_legacy.binding_fingerprint.clone())
        }
        other => {
            let mut legacy_defs = resolve_source(other, &opts.common.bindings, None, Some(driver))?;
            if let Some(max_ver) = opts.legacy_max_version {
                legacy_defs.retain(|d| d.version <= max_ver);
            } else {
                legacy_defs.retain(|d| d.version < baseline_ver);
            }
            for d in &mut legacy_defs {
                d.baseline = false;
            }
            let compiled_legacy = compile_migrations(legacy_defs, driver, &opts.common.bindings)?;
            (compiled_legacy.native, compiled_legacy.binding_fingerprint)
        }
    };

    let manifest = FlattenManifest::new(legacy_native, baseline_mig).map_err(MigrateError::from)?;

    let owned = OwnedTarget::resolve(target).await?;
    let res = async {
        let db = owned.db();

        #[cfg(any(feature = "sqlite", feature = "postgres"))]
        match db.backend_handle() {
            #[cfg(feature = "sqlite")]
            BackendHandle::Sqlite(pool) => {
                let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
                let backend = neotales_migration_sqlite::SqliteBackend::new(
                    &opts.common.table,
                    opts.common.lock_timeout_ms,
                )
                .map_err(map_sqlite_err)?;
                backend
                    .flatten_with_pool(
                        pool.as_ref(),
                        &opts.common.module,
                        &manifest,
                        binding_fingerprint,
                        &objects,
                    )
                    .await
                    .map_err(map_sqlite_err)?;
                Ok(())
            }
            #[cfg(feature = "sqlite")]
            BackendHandle::SqliteMem(pool) => {
                let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
                let backend = neotales_migration_sqlite::SqliteBackend::new(
                    &opts.common.table,
                    opts.common.lock_timeout_ms,
                )
                .map_err(map_sqlite_err)?;
                backend
                    .flatten_with_pool(
                        pool,
                        &opts.common.module,
                        &manifest,
                        binding_fingerprint,
                        &objects,
                    )
                    .await
                    .map_err(map_sqlite_err)?;
                Ok(())
            }
            #[cfg(feature = "postgres")]
            BackendHandle::Postgres(pool) => {
                let schema = opts
                    .common
                    .schema
                    .as_deref()
                    .unwrap_or(DEFAULT_POSTGRES_SCHEMA);
                let objects = parse_schema_qualified_objects(&opts.common.managed_objects, schema)?;
                let backend = neotales_migration_postgres::PostgresBackend::new(
                    schema,
                    &opts.common.table,
                    Duration::from_millis(opts.common.lock_timeout_ms),
                )
                .map_err(map_postgres_err)?;
                backend
                    .flatten(
                        pool.as_ref(),
                        &opts.common.module,
                        &manifest,
                        &binding_fingerprint,
                        &objects,
                    )
                    .await
                    .map_err(map_postgres_err)?;
                Ok(())
            }
            #[cfg(any(feature = "mysql", feature = "mariadb", feature = "mssql"))]
            _ => Err(MigrateError::unsupported(
                "flatten is only supported on SQLite and PostgreSQL",
            )),
        }

        #[cfg(not(any(feature = "sqlite", feature = "postgres")))]
        {
            let _ = (db, manifest, binding_fingerprint);
            Err(MigrateError::driver_unavailable())
        }
    }
    .await;
    owned.finish().await;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statement_splitter_honors_dialect_rules() {
        use crate::Dialect;

        // PostgreSQL dollar-quoted function body: inner semicolons and
        // quotes never split.
        let sql = "CREATE FUNCTION f() RETURNS void AS $body$ BEGIN PERFORM 1; PERFORM 'x;y'; END; $body$ LANGUAGE plpgsql; SELECT 2;";
        let statements = split_migration_statements(Dialect::Postgres, sql).expect("pg split");
        assert_eq!(statements.len(), 2, "{statements:?}");
        assert!(statements[0].contains("$body$"), "{statements:?}");
        assert!(
            statements[1].trim().starts_with("SELECT 2"),
            "{statements:?}"
        );

        // PostgreSQL E-string: \' does not terminate the literal.
        let sql = r"SELECT E'foo\'; DROP TABLE t;'; SELECT 1;";
        let statements = split_migration_statements(Dialect::Postgres, sql).expect("pg e-string");
        assert_eq!(statements.len(), 2, "{statements:?}");
        assert!(statements[0].contains("DROP TABLE t;"), "{statements:?}");

        // PostgreSQL #> / #>> JSON operators are not comments.
        let sql = "SELECT data #> '{a}', data #>> '{b}' FROM t; SELECT 1;";
        let statements = split_migration_statements(Dialect::Postgres, sql).expect("pg json ops");
        assert_eq!(statements.len(), 2, "{statements:?}");

        // MSSQL: the input is already one GO-separated batch, so
        // semicolons inside it must NOT split it: the whole batch is
        // returned intact as a single item (#temp names are not
        // comments, nested block comments nest, and bracket
        // identifiers may contain ';').
        let sql = "SELECT * INTO #temp FROM t; /* outer /* inner ; */ still ; */ SELECT [semi;col] FROM t;";
        let statements = split_migration_statements(Dialect::Mssql, sql).expect("mssql split");
        assert_eq!(statements.len(), 1, "{statements:?}");
        assert_eq!(statements[0], sql, "{statements:?}");
        assert!(statements[0].contains("#temp"), "{statements:?}");
        assert!(statements[0].contains("[semi;col]"), "{statements:?}");

        // MySQL: `#` comments, `-- ` comments, backslash escapes, and
        // backtick identifiers containing ';'.
        let sql = "SELECT `a;b`, 'it\\'s;fine' FROM t; # comment ;\n-- trailing ;\nSELECT 2 --not-a-comment-minus;\nSELECT 3;";
        let statements = split_migration_statements(Dialect::MySql, sql).expect("mysql split");
        assert_eq!(statements.len(), 3, "{statements:?}");

        // MySQL `--foo` (no whitespace after --) is NOT a comment, so
        // the semicolon after it still splits.
        let sql = "SELECT 1 --foo; SELECT 2;";
        let statements = split_migration_statements(Dialect::MySql, sql).expect("mysql --foo");
        assert_eq!(statements.len(), 2, "{statements:?}");

        // SQLite: bracket identifiers and '' escapes.
        let sql = "SELECT [a;b] FROM t WHERE x = 'it''s;ok'; SELECT 2;";
        let statements = split_migration_statements(Dialect::Sqlite, sql).expect("sqlite split");
        assert_eq!(statements.len(), 2, "{statements:?}");
        assert!(statements[0].contains("[a;b]"), "{statements:?}");

        // PostgreSQL nested block comments and '' escapes.
        let sql = "SELECT /* a /* b ; */ c ; */ 'x'';y'; SELECT 2;";
        let statements = split_migration_statements(Dialect::Postgres, sql).expect("pg nested");
        assert_eq!(statements.len(), 2, "{statements:?}");

        // PostgreSQL dollar-quoted body holding multi-byte UTF-8 must
        // not panic (raw-byte comparison in State::Dollar).
        let sql = "SELECT $$café$$; SELECT 2;";
        let statements =
            split_migration_statements(Dialect::Postgres, sql).expect("pg utf8 dollar");
        assert_eq!(statements.len(), 2, "{statements:?}");
        assert!(statements[0].contains("café"), "{statements:?}");

        // PostgreSQL identifiers containing `$` never open a
        // dollar-quoted string.
        let sql = "SELECT foo$bar$ FROM t; SELECT 2;";
        let statements =
            split_migration_statements(Dialect::Postgres, sql).expect("pg ident dollar");
        assert_eq!(statements.len(), 2, "{statements:?}");
        assert!(statements[0].contains("foo$bar$"), "{statements:?}");

        // SQLite backtick identifiers may contain ';'.
        let sql = "CREATE TABLE `a;b` (id INT); SELECT 2;";
        let statements = split_migration_statements(Dialect::Sqlite, sql).expect("sqlite backtick");
        assert_eq!(statements.len(), 2, "{statements:?}");
        assert!(statements[0].contains("`a;b`"), "{statements:?}");

        // MSSQL: a procedure body inside one batch stays intact.
        let sql = "CREATE PROCEDURE p AS SELECT 1; SELECT 2;";
        let statements = split_migration_statements(Dialect::Mssql, sql).expect("mssql batch");
        assert_eq!(statements.len(), 1, "{statements:?}");
        assert_eq!(statements[0], sql, "{statements:?}");

        // MySQL conditional executable comments are code, not comments.
        let sql = "/*!40101 SET @x = 1 */; SELECT 2;";
        let statements =
            split_migration_statements(Dialect::MySql, sql).expect("mysql executable comment");
        assert_eq!(statements.len(), 2, "{statements:?}");
        assert!(statements[0].contains("/*!40101"), "{statements:?}");
        let statements = split_migration_statements(Dialect::MySql, "/*!40101 SET @x = 1 */;")
            .expect("mysql executable comment alone");
        assert_eq!(statements.len(), 1, "{statements:?}");
    }

    #[test]
    fn statement_splitter_rejects_unterminated_constructs() {
        use crate::Dialect;

        for (dialect, sql) in [
            (Dialect::Postgres, "SELECT 'unterminated"),
            (Dialect::Postgres, "SELECT E'esc\\'"),
            (Dialect::Postgres, "SELECT $$unterminated"),
            (Dialect::Postgres, "SELECT /* unterminated"),
            (Dialect::Postgres, "SELECT /* outer /* inner */"),
            (Dialect::MySql, "SELECT `unterminated"),
            (Dialect::MySql, "SELECT 'esc\\'"),
            (Dialect::Sqlite, "SELECT [unterminated"),
            (Dialect::Sqlite, "SELECT \"unterminated"),
            (Dialect::Mssql, "SELECT /* outer /* inner */"),
            (Dialect::Mssql, "SELECT N'unterminated"),
        ] {
            let err = split_migration_statements(dialect, sql)
                .expect_err("unterminated construct must fail closed");
            assert_eq!(err.code(), MigrateErrorCode::InvalidMigration, "{sql}");
        }

        // A line comment running to EOF is fine.
        let statements = split_migration_statements(Dialect::MySql, "SELECT 1; -- tail")
            .expect("line comment at EOF");
        assert_eq!(statements.len(), 1);
    }

    #[test]
    fn mysql_database_name_validation_rejects_unsafe_identifiers() {
        for ok in ["app", "app_db_1", "_internal"] {
            validate_mysql_database_name(ok).expect(ok);
        }
        for bad in [
            "",
            "bad`db",
            "bad; DROP TABLE x;--",
            "bad\0db",
            "BadUpper",
            "1starts_digit",
            "mysql",
            "information_schema",
            "performance_schema",
            "sys",
        ] {
            let err = validate_mysql_database_name(bad).expect_err(bad);
            assert_eq!(err.code(), MigrateErrorCode::Config, "{bad}");
        }
    }

    #[cfg(unix)]
    fn linux_layout() -> DirentLayout {
        DirentLayout {
            name_offset: std::mem::offset_of!(LinuxDirent64, d_name),
            reclen_offset: std::mem::offset_of!(LinuxDirent64, d_reclen),
            namlen_offset: None,
        }
    }

    #[cfg(unix)]
    fn macos_layout() -> DirentLayout {
        DirentLayout {
            name_offset: std::mem::offset_of!(MacOsDirent, d_name),
            reclen_offset: std::mem::offset_of!(MacOsDirent, d_reclen),
            namlen_offset: Some(std::mem::offset_of!(MacOsDirent, d_namlen)),
        }
    }

    #[cfg(unix)]
    fn put_u16(record: &mut [u8], offset: usize, value: u16) {
        record[offset..offset + 2].copy_from_slice(&value.to_ne_bytes());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dirent_layout_matches_libc_ino_off_width_for_this_target() {
        // Regression (R6): the selected layout must be exactly the one
        // libc 0.2.191's `ino_t`/`off_t` for this target imply. GNU x32
        // and GNU AArch64 ILP32 (32-bit pointers, gnu/b64 modules) and
        // riscv32 gnu take the 64-bit layout; only remaining true
        // 32-bit gnu takes the 32-bit layout. `uclibc` never reaches
        // this code (compile-time allowlist above excludes it).
        let layout = dirent_layout();
        let is_true_32bit_gnu = cfg!(all(
            target_pointer_width = "32",
            target_env = "gnu",
            not(target_arch = "riscv32"),
            not(target_arch = "x86_64"),
            not(target_arch = "aarch64")
        ));
        if is_true_32bit_gnu {
            assert_eq!(
                layout,
                DirentLayout {
                    name_offset: std::mem::offset_of!(LinuxDirent32, d_name),
                    reclen_offset: std::mem::offset_of!(LinuxDirent32, d_reclen),
                    namlen_offset: None,
                }
            );
            assert_eq!((layout.reclen_offset, layout.name_offset), (8, 11));
        } else {
            assert_eq!(
                layout,
                DirentLayout {
                    name_offset: std::mem::offset_of!(LinuxDirent64, d_name),
                    reclen_offset: std::mem::offset_of!(LinuxDirent64, d_reclen),
                    namlen_offset: None,
                }
            );
            assert_eq!((layout.reclen_offset, layout.name_offset), (16, 19));
        }
    }

    #[cfg(unix)]
    #[test]
    fn dirent_name_is_bounded_by_reclen_on_linux_layout() {
        let layout = linux_layout();
        // reclen = 19 (header) + 5 ("abc\0x"): the name is the prefix up
        // to the first NUL inside exactly the reclen-bounded slice.
        let mut record = vec![0u8; 24];
        put_u16(&mut record, layout.reclen_offset, 24);
        record[layout.name_offset..layout.name_offset + 3].copy_from_slice(b"abc");
        record[layout.name_offset + 4] = b'x';
        assert_eq!(
            parse_dirent_name(&record, layout).expect("valid record"),
            b"abc"
        );
        // No NUL within the reclen slice: corrupt record, not a scan
        // into whatever follows in memory.
        let mut record = vec![b'a'; 24];
        put_u16(&mut record, layout.reclen_offset, 24);
        assert!(parse_dirent_name(&record, layout).is_err());
        // reclen not past the name offset: corrupt.
        let mut record = vec![0u8; 24];
        put_u16(&mut record, layout.reclen_offset, layout.name_offset as u16);
        assert!(parse_dirent_name(&record, layout).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn dirent_name_uses_namlen_on_bsd_layout() {
        let layout = macos_layout();
        let namlen_offset = layout.namlen_offset.expect("namlen present");
        // reclen = 21 (header) + 3 ("abc"): exactly namlen bytes are read,
        // with no NUL terminator required inside the record.
        let mut record = vec![0u8; 24];
        put_u16(&mut record, layout.reclen_offset, 24);
        put_u16(&mut record, namlen_offset, 3);
        record[layout.name_offset..layout.name_offset + 3].copy_from_slice(b"abc");
        assert_eq!(
            parse_dirent_name(&record, layout).expect("valid record"),
            b"abc"
        );
        // namlen beyond reclen - name_offset: corrupt.
        let mut record = record.clone();
        put_u16(&mut record, namlen_offset, 4);
        assert!(parse_dirent_name(&record, layout).is_err());
        // Embedded NUL inside the namlen span: corrupt.
        let mut record = record.clone();
        put_u16(&mut record, namlen_offset, 3);
        record[layout.name_offset + 1] = 0;
        assert!(parse_dirent_name(&record, layout).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn readdir_null_with_errno_is_an_error_not_eof() {
        assert!(
            readdir_null_error(0).is_none(),
            "errno 0 after reset is EOF"
        );
        let err = readdir_null_error(5).expect("non-zero errno must surface");
        assert_eq!(err.code(), MigrateErrorCode::Io);
    }

    #[test]
    fn migration_file_limit_is_enforced_during_enumeration() {
        // 1,024 entries succeed (all skipped as non-migrations); the
        // 1,025th fails with the limit error during enumeration.
        let dir = tempfile::TempDir::new().expect("temp dir");
        for i in 0..MAX_MIGRATION_FILES {
            fs::write(dir.path().join(format!("notes{i}.txt")), b"x").expect("seed file");
        }
        let defs = load_migrations_dir(dir.path(), &LoadOptions::default())
            .expect("1,024 entries must load");
        assert!(defs.is_empty());
        fs::write(
            dir.path().join(format!("notes{MAX_MIGRATION_FILES}.txt")),
            b"x",
        )
        .expect("seed overflow file");
        let err = load_migrations_dir(dir.path(), &LoadOptions::default())
            .expect_err("1,025 entries must fail");
        assert!(
            err.to_string().contains("1,024"),
            "limit error expected, got: {err}"
        );
    }
}
