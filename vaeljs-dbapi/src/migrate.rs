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
#[cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use std::time::Duration;

#[cfg(any(feature = "mysql", feature = "mariadb"))]
use neotales_dbapi::{DbType, Parameter, Pool as _, QueryOptions, RowLimit, Value};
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
}

impl MigrateError {
    #[must_use]
    const fn new(code: MigrateErrorCode, message: &'static str) -> Self {
        Self {
            code,
            message,
            database_kind: None,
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

/// Source of migrations passed to runner functions.
pub enum MigrationSource<'a> {
    /// Load and validate migrations from a directory path.
    Dir(&'a Path),
    /// Use pre-loaded migrations (re-validated in Rust).
    Loaded(&'a [MigrationDef]),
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

/// Baseline input for [`flatten`].
pub enum FlattenBaseline<'a> {
    File(&'a Path),
    Loaded(&'a MigrationDef),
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

fn read_bounded_sql_file(canonical_dir: &Path, path: &Path) -> Result<String, MigrateError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| MigrateError::io("could not stat migration file"))?;

    if meta.file_type().is_symlink() {
        let target = fs::canonicalize(path)
            .map_err(|_| MigrateError::invalid("migration symlink target could not be resolved"))?;
        if !target.starts_with(canonical_dir) {
            return Err(MigrateError::invalid(
                "migration symlink escapes the migrations directory",
            ));
        }
        let target_meta = fs::metadata(&target)
            .map_err(|_| MigrateError::io("could not inspect migration symlink target"))?;
        if !target_meta.is_file() {
            return Err(MigrateError::invalid(
                "migration symlink does not target a regular file",
            ));
        }
        if target_meta.len() > MAX_MIGRATION_FILE_BYTES as u64 {
            return Err(MigrateError::invalid("migration file exceeds 4 MiB limit"));
        }
    } else if !meta.is_file() {
        return Err(MigrateError::invalid(
            "migration entry is not a regular file",
        ));
    } else if meta.len() > MAX_MIGRATION_FILE_BYTES as u64 {
        return Err(MigrateError::invalid("migration file exceeds 4 MiB limit"));
    }

    let file = File::open(path).map_err(|_| MigrateError::io("could not open migration file"))?;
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

    let read_dir = fs::read_dir(&canonical_dir)
        .map_err(|_| MigrateError::io("could not read migrations directory"))?;

    struct PendingPair {
        name: String,
        up: Option<String>,
        down: Option<String>,
        single: Option<(String, Option<String>)>,
    }

    let mut by_version: BTreeMap<u64, PendingPair> = BTreeMap::new();
    let mut entry_count = 0usize;

    for entry_res in read_dir {
        entry_count += 1;
        if entry_count > MAX_MIGRATION_FILES {
            return Err(MigrateError::invalid(
                "migrations directory exceeds 1,024 file limit",
            ));
        }
        let entry = entry_res.map_err(|_| MigrateError::io("could not read directory entry"))?;
        let file_name_os = entry.file_name();
        let Some(file_name) = file_name_os.to_str() else {
            return Err(MigrateError::invalid(
                "migration filename is not valid UTF-8",
            ));
        };
        let Some((version, name, kind)) = parse_migration_filename(file_name)? else {
            continue;
        };
        let path = entry.path();
        let content = read_bounded_sql_file(&canonical_dir, &path)?;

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
    }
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

        // Verify caller-supplied checksum hasn't been tampered with before applying bindings
        // if it wasn't already bound.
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
        if !def.checksum.is_empty() && raw_mig.checksum() != def.checksum {
            return Err(MigrateError::invalid(
                "loaded migration checksum does not match its SQL definition",
            ));
        }

        let (bound_up, bound_down, bound_driver) = match def.bound_driver {
            Some(already_driver) => {
                if already_driver != driver {
                    return Err(MigrateError::config(
                        "loaded migration bindings were compiled for a different dialect",
                    ));
                }
                (def.up_sql.clone(), def.down_sql.clone(), Some(driver))
            }
            None => {
                let up = apply_bindings_to_sql(&def.up_sql, &binding_ids, dialect)?;
                let down = def
                    .down_sql
                    .as_deref()
                    .map(|s| apply_bindings_to_sql(s, &binding_ids, dialect))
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
            }
        };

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
        },
        PgErr::UnsupportedVersion => MigrateError::unsupported(
            "PostgreSQL server major version is below supported minimum (13+)",
        ),
        PgErr::Database(db) | PgErr::Acquire(db) | PgErr::Begin(db) | PgErr::Lock(db) => {
            MigrateError {
                code: MigrateErrorCode::Database,
                message: "PostgreSQL migration database operation failed",
                database_kind: Some(db.kind()),
            }
        }
        PgErr::LockTimeout => MigrateError::new(
            MigrateErrorCode::LockTimeout,
            "timed out waiting for PostgreSQL migration advisory lock",
        ),
    }
}

#[cfg(feature = "mysql")]
fn map_mysql_dirty(d: &neotales_migration_mysql::DirtyState) -> DirtyInfo {
    DirtyInfo {
        direction: match d.direction() {
            neotales_migration_mysql::DirtyDirection::Up => PlanDirection::Up,
            neotales_migration_mysql::DirtyDirection::Down => PlanDirection::Down,
        },
        stage: match d.stage() {
            neotales_migration_mysql::DirtyStage::Started => "started",
            neotales_migration_mysql::DirtyStage::ScriptDone => "script_done",
            neotales_migration_mysql::DirtyStage::ScriptFailed => "script_failed",
        },
        version: d.version(),
        checksum: d.checksum().to_owned(),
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
        },
        MyErr::Dirty(_) => MigrateError::new(
            MigrateErrorCode::Dirty,
            "MySQL migration ledger is dirty; inspect schema and run reconcile",
        ),
        MyErr::Failed(_, db) => MigrateError {
            code: MigrateErrorCode::Dirty,
            message: "MySQL migration script failed and left ledger dirty; inspect schema and run reconcile",
            database_kind: Some(db.kind()),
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
            }
        }
    }
}

#[cfg(feature = "mariadb")]
fn map_mariadb_dirty(d: &neotales_migration_mariadb::DirtyState) -> DirtyInfo {
    DirtyInfo {
        direction: match d.direction() {
            neotales_migration_mariadb::DirtyDirection::Up => PlanDirection::Up,
            neotales_migration_mariadb::DirtyDirection::Down => PlanDirection::Down,
        },
        stage: match d.stage() {
            neotales_migration_mariadb::DirtyStage::Started => "started",
            neotales_migration_mariadb::DirtyStage::ScriptDone => "script_done",
            neotales_migration_mariadb::DirtyStage::ScriptFailed => "script_failed",
        },
        version: d.version(),
        checksum: d.checksum().to_owned(),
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
        },
        MdErr::Dirty(_) => MigrateError::new(
            MigrateErrorCode::Dirty,
            "MariaDB migration ledger is dirty; inspect schema and run reconcile",
        ),
        MdErr::Failed(_, db) => MigrateError {
            code: MigrateErrorCode::Dirty,
            message: "MariaDB migration script failed and left ledger dirty; inspect schema and run reconcile",
            database_kind: Some(db.kind()),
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
            }
        }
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
        },
        MsErr::UnsupportedVersion => {
            MigrateError::unsupported("SQL Server major version is below supported minimum (14+)")
        }
        MsErr::Database(db) | MsErr::Acquire(db) | MsErr::Begin(db) => MigrateError {
            code: MigrateErrorCode::Database,
            message: "SQL Server migration database operation failed",
            database_kind: Some(db.kind()),
        },
        MsErr::LockTimeout => MigrateError::new(
            MigrateErrorCode::LockTimeout,
            "timed out waiting for SQL Server migration application lock",
        ),
    }
}

#[cfg(any(feature = "mysql", feature = "mariadb"))]
async fn read_mysql_family_persisted(
    pool: &neotales_dbapi_mysql::MySqlPoolProvider,
    database: &str,
    table: &str,
    module: &str,
    fingerprint: String,
) -> Result<PersistedHistory, MigrateError> {
    let mut session = pool.acquire_async().await.map_err(|e| MigrateError {
        code: MigrateErrorCode::Database,
        message: "failed to acquire MySQL session for ledger inspection",
        database_kind: Some(e.kind()),
    })?;
    let mod_param = Parameter::new(DbType::Text, Value::Text(module.to_owned()))
        .map_err(|_| MigrateError::config("invalid module parameter"))?;
    let rows = session
        .fetch_all_async(
            &format!(
                "SELECT version, checksum FROM `{database}`.`{table}` WHERE module = ? ORDER BY version ASC"
            ),
            QueryOptions::new()
                .bind(mod_param.clone())
                .limit(RowLimit::new(MAX_MIGRATION_FILES + 1, 1024 * 1024).expect("valid limit")),
        )
        .await
        .map_err(|e| MigrateError {
            code: MigrateErrorCode::Database,
            message: "failed to read migration ledger rows",
            database_kind: Some(e.kind()),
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
        applied.push(Applied { version, checksum });
    }

    let meta_rows = session
        .fetch_all_async(
            &format!(
                "SELECT barrier_version, barrier_checksum FROM `{database}`.`{table}_meta` WHERE module = ?"
            ),
            QueryOptions::new()
                .bind(mod_param)
                .limit(RowLimit::new(1, 4096).expect("valid limit")),
        )
        .await
        .map_err(|e| MigrateError {
            code: MigrateErrorCode::Database,
            message: "failed to read migration meta row",
            database_kind: Some(e.kind()),
        })?;
    let barrier = if let Some(meta_row) = meta_rows.first() {
        let bv = meta_row
            .get::<Option<i64>>("barrier_version")
            .map_err(|_| MigrateError::drift("invalid barrier version in meta"))?;
        let bc = meta_row
            .get::<Option<String>>("barrier_checksum")
            .map_err(|_| MigrateError::drift("invalid barrier checksum in meta"))?;
        match (bv, bc) {
            (Some(v), Some(c)) => Some(Applied {
                version: u64::try_from(v)
                    .map_err(|_| MigrateError::drift("negative barrier version in meta"))?,
                checksum: c,
            }),
            (None, None) => None,
            _ => return Err(MigrateError::drift("inconsistent barrier columns in meta")),
        }
    } else {
        None
    };

    Ok(PersistedHistory {
        applied,
        binding_fingerprint: fingerprint,
        barrier,
    })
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
            let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            let Some(state) = backend
                .state(pool.as_ref(), &opts.module)
                .await
                .map_err(map_mysql_err)?
            else {
                return Ok((None, None));
            };
            let dirty = state.dirty().map(map_mysql_dirty);
            let history = read_mysql_family_persisted(
                pool.as_ref(),
                database,
                &opts.table,
                &opts.module,
                state.fingerprint().to_owned(),
            )
            .await?;
            Ok((Some(history), dirty))
        }
        #[cfg(feature = "mariadb")]
        BackendHandle::MariaDb(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
            let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mariadb::MariaDbBackend::new(
                database,
                &opts.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mariadb_err)?;
            let Some(state) = backend
                .state(pool.as_ref(), &opts.module)
                .await
                .map_err(map_mariadb_err)?
            else {
                return Ok((None, None));
            };
            let dirty = state.dirty().map(map_mariadb_dirty);
            // Note: MariaDbPoolProvider does not expose inner MySqlPoolProvider directly,
            // so read via Pool trait (`pool.as_ref().acquire_async()`) with the validated
            // identifiers.
            let history = read_pool_mysql_persisted(
                pool.as_ref(),
                database,
                &opts.table,
                &opts.module,
                state.fingerprint().to_owned(),
            )
            .await?;
            Ok((Some(history), dirty))
        }
        #[cfg(feature = "mariadb")]
        BackendHandle::MariaDbPlaintext(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
            let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            let Some(state) = backend
                .state(pool.as_ref(), &opts.module)
                .await
                .map_err(map_mysql_err)?
            else {
                return Ok((None, None));
            };
            let dirty = state.dirty().map(map_mysql_dirty);
            let history = read_mysql_family_persisted(
                pool.as_ref(),
                database,
                &opts.table,
                &opts.module,
                state.fingerprint().to_owned(),
            )
            .await?;
            Ok((Some(history), dirty))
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

#[cfg(feature = "mariadb")]
async fn read_pool_mysql_persisted(
    pool: &dyn neotales_dbapi::Pool,
    database: &str,
    table: &str,
    module: &str,
    fingerprint: String,
) -> Result<PersistedHistory, MigrateError> {
    let mut session = pool.acquire_async().await.map_err(|e| MigrateError {
        code: MigrateErrorCode::Database,
        message: "failed to acquire MariaDB session for ledger inspection",
        database_kind: Some(e.kind()),
    })?;
    let mod_param = Parameter::new(DbType::Text, Value::Text(module.to_owned()))
        .map_err(|_| MigrateError::config("invalid module parameter"))?;
    let rows = session
        .fetch_all_async(
            &format!(
                "SELECT version, checksum FROM `{database}`.`{table}` WHERE module = ? ORDER BY version ASC"
            ),
            QueryOptions::new()
                .bind(mod_param.clone())
                .limit(RowLimit::new(MAX_MIGRATION_FILES + 1, 1024 * 1024).expect("valid limit")),
        )
        .await
        .map_err(|e| MigrateError {
            code: MigrateErrorCode::Database,
            message: "failed to read migration ledger rows",
            database_kind: Some(e.kind()),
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
        applied.push(Applied { version, checksum });
    }

    let meta_rows = session
        .fetch_all_async(
            &format!(
                "SELECT barrier_version, barrier_checksum FROM `{database}`.`{table}_meta` WHERE module = ?"
            ),
            QueryOptions::new()
                .bind(mod_param)
                .limit(RowLimit::new(1, 4096).expect("valid limit")),
        )
        .await
        .map_err(|e| MigrateError {
            code: MigrateErrorCode::Database,
            message: "failed to read migration meta row",
            database_kind: Some(e.kind()),
        })?;
    let barrier = if let Some(meta_row) = meta_rows.first() {
        let bv = meta_row
            .get::<Option<i64>>("barrier_version")
            .map_err(|_| MigrateError::drift("invalid barrier version in meta"))?;
        let bc = meta_row
            .get::<Option<String>>("barrier_checksum")
            .map_err(|_| MigrateError::drift("invalid barrier checksum in meta"))?;
        match (bv, bc) {
            (Some(v), Some(c)) => Some(Applied {
                version: u64::try_from(v)
                    .map_err(|_| MigrateError::drift("negative barrier version in meta"))?,
                checksum: c,
            }),
            (None, None) => None,
            _ => return Err(MigrateError::drift("inconsistent barrier columns in meta")),
        }
    } else {
        None
    };

    Ok(PersistedHistory {
        applied,
        binding_fingerprint: fingerprint,
        barrier,
    })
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
    let owned = OwnedTarget::resolve(target).await?;
    let db = owned.db();
    let driver = db.driver();

    let defs = resolve_source(source, &opts.bindings, opts.baseline_version, Some(driver))?;
    let compiled = compile_migrations(defs, driver, &opts.bindings)?;

    let (persisted_opt, dirty) = inspect_target_persisted(db, opts).await?;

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
        binding_fingerprint: compiled.binding_fingerprint,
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
    let owned = OwnedTarget::resolve(target).await?;
    let db = owned.db();
    let driver = db.driver();

    let defs = resolve_source(
        source,
        &opts.common.bindings,
        opts.common.baseline_version,
        Some(driver),
    )?;
    let compiled = compile_migrations(defs, driver, &opts.common.bindings)?;

    let (persisted_opt, dirty) = inspect_target_persisted(db, &opts.common).await?;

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
    let owned = OwnedTarget::resolve(target).await?;
    let db = owned.db();
    let driver = db.driver();

    let defs = resolve_source(
        source,
        &opts.common.bindings,
        opts.common.baseline_version,
        Some(driver),
    )?;
    let compiled = compile_migrations(defs, driver, &opts.common.bindings)?;

    let (persisted_opt, dirty) = inspect_target_persisted(db, &opts.common).await?;

    if dirty.is_some() {
        return Err(MigrateError::new(
            MigrateErrorCode::Dirty,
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
    let prefix_migrations =
        Migrations::new(compiled.native[..target_len].to_vec()).map_err(MigrateError::from)?;

    let newly_applied: Vec<MigrationSummary> = compiled.items[applied_len..target_len]
        .iter()
        .map(|d| MigrationSummary {
            version: d.version,
            name: d.name.clone(),
            checksum: d.checksum.clone(),
        })
        .collect();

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
                .up_with_pool(
                    pool.as_ref(),
                    &opts.common.module,
                    &prefix_migrations,
                    &compiled.binding_fingerprint,
                    &objects,
                )
                .await
                .map_err(map_sqlite_err)?;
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
                .up(
                    pool.as_ref(),
                    &opts.common.module,
                    &prefix_migrations,
                    &compiled.binding_fingerprint,
                    &objects,
                )
                .await
                .map_err(map_postgres_err)?;
        }
        #[cfg(feature = "mysql")]
        BackendHandle::MySql(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MySQL database name is unavailable"))?;
            let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
            let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.common.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            backend
                .up(
                    pool.as_ref(),
                    &opts.common.module,
                    &prefix_migrations,
                    &compiled.binding_fingerprint,
                    &objects,
                )
                .await
                .map_err(map_mysql_err)?;
        }
        #[cfg(feature = "mariadb")]
        BackendHandle::MariaDb(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
            let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
            let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mariadb::MariaDbBackend::new(
                database,
                &opts.common.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mariadb_err)?;
            backend
                .up(
                    pool.as_ref(),
                    &opts.common.module,
                    &prefix_migrations,
                    &compiled.binding_fingerprint,
                    &objects,
                )
                .await
                .map_err(map_mariadb_err)?;
        }
        #[cfg(feature = "mariadb")]
        BackendHandle::MariaDbPlaintext(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
            let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
            let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.common.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            backend
                .up(
                    pool.as_ref(),
                    &opts.common.module,
                    &prefix_migrations,
                    &compiled.binding_fingerprint,
                    &objects,
                )
                .await
                .map_err(map_mysql_err)?;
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
            backend
                .up(
                    pool.as_ref(),
                    &opts.common.module,
                    &prefix_migrations,
                    &compiled.binding_fingerprint,
                    &objects,
                )
                .await
                .map_err(map_mssql_err)?;
        }
    }

    let current_version = if target_len == 0 {
        None
    } else {
        Some(compiled.items[target_len - 1].version)
    };

    Ok(MigrationApplyResult {
        driver,
        direction: PlanDirection::Up,
        applied: newly_applied,
        current_version,
        applied_count: target_len,
    })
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
    let owned = OwnedTarget::resolve(target).await?;
    let db = owned.db();
    let driver = db.driver();

    let defs = resolve_source(
        source,
        &opts.common.bindings,
        opts.common.baseline_version,
        Some(driver),
    )?;
    let compiled = compile_migrations(defs, driver, &opts.common.bindings)?;

    let (persisted_opt, dirty) = inspect_target_persisted(db, &opts.common).await?;

    if dirty.is_some() {
        return Err(MigrateError::new(
            MigrateErrorCode::Dirty,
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
    let current_version = if remaining_count == 0 {
        None
    } else {
        Some(prior_applied[remaining_count - 1].version)
    };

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
                .down_with_pool(
                    pool.as_ref(),
                    &opts.common.module,
                    &compiled.migrations,
                    &compiled.binding_fingerprint,
                    count,
                    &objects,
                )
                .await
                .map_err(map_sqlite_err)?;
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
                .down(
                    pool.as_ref(),
                    &opts.common.module,
                    &compiled.migrations,
                    &compiled.binding_fingerprint,
                    count,
                    &objects,
                )
                .await
                .map_err(map_postgres_err)?;
        }
        #[cfg(feature = "mysql")]
        BackendHandle::MySql(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MySQL database name is unavailable"))?;
            let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
            let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.common.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            backend
                .down(
                    pool.as_ref(),
                    &opts.common.module,
                    &compiled.migrations,
                    &compiled.binding_fingerprint,
                    count,
                    &objects,
                )
                .await
                .map_err(map_mysql_err)?;
        }
        #[cfg(feature = "mariadb")]
        BackendHandle::MariaDb(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
            let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
            let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mariadb::MariaDbBackend::new(
                database,
                &opts.common.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mariadb_err)?;
            backend
                .down(
                    pool.as_ref(),
                    &opts.common.module,
                    &compiled.migrations,
                    &compiled.binding_fingerprint,
                    count,
                    &objects,
                )
                .await
                .map_err(map_mariadb_err)?;
        }
        #[cfg(feature = "mariadb")]
        BackendHandle::MariaDbPlaintext(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
            let objects = parse_unqualified_objects(&opts.common.managed_objects)?;
            let secs = opts.common.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.common.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            backend
                .down(
                    pool.as_ref(),
                    &opts.common.module,
                    &compiled.migrations,
                    &compiled.binding_fingerprint,
                    count,
                    &objects,
                )
                .await
                .map_err(map_mysql_err)?;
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
            backend
                .down(
                    pool.as_ref(),
                    &opts.common.module,
                    &compiled.migrations,
                    &compiled.binding_fingerprint,
                    count,
                    &objects,
                )
                .await
                .map_err(map_mssql_err)?;
        }
    }

    Ok(MigrationApplyResult {
        driver,
        direction: PlanDirection::Down,
        applied: reverted,
        current_version,
        applied_count: remaining_count,
    })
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
        let defs = resolve_source(source, &opts.bindings, opts.baseline_version, None)?;
        let driver = defs
            .iter()
            .find_map(|d| d.bound_driver)
            .unwrap_or(Driver::Sqlite);
        let compiled = compile_migrations(defs, driver, &opts.bindings)?;
        return Ok(MigrationVerifyResult {
            valid: true,
            driver: None,
            local_count: compiled.items.len(),
            applied_count: 0,
            pending_count: compiled.items.len(),
            binding_fingerprint: compiled.binding_fingerprint,
        });
    };

    let owned = OwnedTarget::resolve(tgt).await?;
    let db = owned.db();
    let driver = db.driver();

    let defs = resolve_source(source, &opts.bindings, opts.baseline_version, Some(driver))?;
    let compiled = compile_migrations(defs, driver, &opts.bindings)?;

    let (persisted_opt, dirty) = inspect_target_persisted(db, opts).await?;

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
        binding_fingerprint: compiled.binding_fingerprint,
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
    let owned = OwnedTarget::resolve(target).await?;
    let db = owned.db();
    let driver = db.driver();

    if !matches!(driver, Driver::MySql | Driver::MariaDb) {
        return Err(MigrateError::unsupported(
            "reconcile is only supported on MySQL and MariaDB",
        ));
    }

    let defs = resolve_source(source, &opts.bindings, opts.baseline_version, Some(driver))?;
    let compiled = compile_migrations(defs, driver, &opts.bindings)?;

    #[cfg(any(feature = "mysql", feature = "mariadb"))]
    match db.backend_handle() {
        #[cfg(feature = "mysql")]
        BackendHandle::MySql(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MySQL database name is unavailable"))?;
            let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            let my_outcome = match outcome {
                ReconcileOutcome::Applied => neotales_migration_mysql::ReconcileOutcome::Applied,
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
            let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mariadb::MariaDbBackend::new(
                database,
                &opts.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mariadb_err)?;
            let md_outcome = match outcome {
                ReconcileOutcome::Applied => neotales_migration_mariadb::ReconcileOutcome::Applied,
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
        #[cfg(feature = "mariadb")]
        BackendHandle::MariaDbPlaintext(pool) => {
            let database = db
                .database_name()
                .ok_or_else(|| MigrateError::config("MariaDB database name is unavailable"))?;
            let secs = opts.lock_timeout_ms.div_ceil(1_000).max(1);
            let backend = neotales_migration_mysql::MySqlBackend::new(
                database,
                &opts.table,
                Duration::from_secs(secs),
            )
            .map_err(map_mysql_err)?;
            let my_outcome = match outcome {
                ReconcileOutcome::Applied => neotales_migration_mysql::ReconcileOutcome::Applied,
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
        _ => Err(MigrateError::unsupported(
            "reconcile is only supported on MySQL and MariaDB",
        )),
    }

    #[cfg(not(any(feature = "mysql", feature = "mariadb")))]
    {
        let _ = (compiled, outcome);
        Err(MigrateError::driver_unavailable())
    }
}

fn load_single_baseline_file(path: &Path) -> Result<MigrationDef, MigrateError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| MigrateError::io("baseline migration file does not exist"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(MigrateError::invalid(
            "baseline migration path must be a regular non-symlink file",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| MigrateError::invalid("baseline migration path has no parent directory"))?;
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
    let owned = OwnedTarget::resolve(target).await?;
    let db = owned.db();
    let driver = db.driver();

    if !matches!(driver, Driver::Sqlite | Driver::Postgres) {
        return Err(MigrateError::unsupported(
            "flatten is only supported on SQLite and PostgreSQL",
        ));
    }

    let baseline_def = match opts.baseline {
        FlattenBaseline::File(path) => load_single_baseline_file(path)?,
        FlattenBaseline::Loaded(def) => {
            let mut d = def.clone();
            d.baseline = true;
            d.down_sql = None;
            d
        }
    };

    let mut legacy_defs = resolve_source(opts.legacy, &opts.common.bindings, None, Some(driver))?;
    if let Some(max_ver) = opts.legacy_max_version {
        legacy_defs.retain(|d| d.version <= max_ver);
    } else {
        legacy_defs.retain(|d| d.version < baseline_def.version);
    }
    for d in &mut legacy_defs {
        d.baseline = false;
    }

    let compiled_legacy = compile_migrations(legacy_defs, driver, &opts.common.bindings)?;

    let dialect = to_migration_dialect(driver);
    let binding_ids = validate_binding_map(&opts.common.bindings)?;
    let bound_baseline_up = match baseline_def.bound_driver {
        Some(d) if d == driver => baseline_def.up_sql.clone(),
        Some(_) => {
            return Err(MigrateError::config(
                "baseline migration bindings were compiled for a different dialect",
            ));
        }
        None => apply_bindings_to_sql(&baseline_def.up_sql, &binding_ids, dialect)?,
    };
    let baseline_mig = Migration::new(
        baseline_def.version,
        baseline_def.name.clone(),
        bound_baseline_up,
        None,
    )
    .map_err(MigrateError::from)?
    .into_baseline();

    let manifest =
        FlattenManifest::new(compiled_legacy.native, baseline_mig).map_err(MigrateError::from)?;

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
                    compiled_legacy.binding_fingerprint,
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
                    &compiled_legacy.binding_fingerprint,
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
        let _ = manifest;
        Err(MigrateError::driver_unavailable())
    }
}
