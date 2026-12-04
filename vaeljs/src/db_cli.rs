//! `vjs db migrate` CLI subcommand parser, configuration resolver, and runner.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value as JsonValue, json};
use vaeljs_dbapi::migrate::{
    DEFAULT_LOCK_TIMEOUT_MS, DEFAULT_MODULE, DownOptions, FlattenBaseline, FlattenOptions,
    LoadOptions, MigrateError, MigrateErrorCode, MigrateOptions, MigrationApplyResult,
    MigrationPlan, MigrationSource, MigrationStatus, MigrationTarget, MigrationVerifyResult,
    PlanDirection, PlanOptions, ReconcileOutcome, ScaffoldOptions, ScaffoldedMigration, UpOptions,
    down, flatten, load_migrations_dir, plan, reconcile, scaffold_migration, status, up, verify,
};
use vaeljs_dbapi::{Db, DbConfig, Driver, NetworkConfig, SqliteConfig, TlsMode, parse_dsn};
use vaeljs_manifest::{
    DbConfig as ManifestDbConfig, DbDriver, DbTlsMode, Manifest, discover_manifest,
};
use zeroize::Zeroizing;

use crate::{ConfigChoice, EXIT_RUNTIME_FAILURE, EXIT_STARTUP_FAILURE};

/// Maximum bytes read from `--password-file` (`64 KiB`).
const MAX_PASSWORD_FILE_BYTES: usize = 64 * 1024;

/// Top-level `vjs db ...` commands.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DbCommand {
    DbHelp,
    MigrateHelp,
    SubcommandHelp(MigrateSubcommand),
    Migrate(Box<MigrateRequest>),
}

/// Supported `vjs db migrate` subcommands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MigrateSubcommand {
    New,
    Status,
    Plan,
    Verify,
    Up,
    Down,
    Reset,
    Flatten,
    Reconcile,
}

/// Parsed `vjs db migrate <subcommand>` request.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MigrateRequest {
    New {
        name: String,
        dir: Option<PathBuf>,
        single_file: bool,
        no_down: bool,
        json: bool,
        config: ConfigChoice,
    },
    Status {
        common: CommonCliOptions,
        json: bool,
    },
    Plan {
        common: CommonCliOptions,
        direction: PlanDirArg,
        step: Option<usize>,
        to: Option<u64>,
        show_sql: bool,
        json: bool,
    },
    Verify {
        common: CommonCliOptions,
        offline: bool,
        json: bool,
    },
    Up {
        common: CommonCliOptions,
        step: Option<usize>,
        to: Option<u64>,
        dry_run: bool,
        json: bool,
    },
    Down {
        common: CommonCliOptions,
        step: Option<usize>,
        to: Option<u64>,
        dry_run: bool,
        json: bool,
    },
    Reset {
        common: CommonCliOptions,
        yes: bool,
        dry_run: bool,
        json: bool,
    },
    Flatten {
        common: CommonCliOptions,
        baseline: PathBuf,
        legacy_max: Option<u64>,
        yes: bool,
        json: bool,
    },
    Reconcile {
        common: CommonCliOptions,
        outcome: ReconcileArg,
        yes: bool,
        json: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanDirArg {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReconcileArg {
    Applied,
    Reverted,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum UrlSource {
    Literal(Zeroizing<String>),
    Env(String),
}

impl fmt::Debug for UrlSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Literal(_) => f.debug_tuple("Literal").field(&"<redacted>").finish(),
            Self::Env(var) => f.debug_tuple("Env").field(var).finish(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PasswordSource {
    Env(String),
    File(PathBuf),
}

/// Common CLI overrides shared across DB-targeting `migrate` subcommands.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CommonCliOptions {
    pub config: ConfigChoice,
    pub url: Option<UrlSource>,
    pub driver: Option<Driver>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: Option<String>,
    pub user: Option<String>,
    pub password: Option<PasswordSource>,
    pub tls: Option<bool>,
    pub tls_mode: Option<TlsMode>,
    pub ca_file: Option<PathBuf>,
    pub dir: Option<PathBuf>,
    pub table: Option<String>,
    pub schema: Option<String>,
    pub module: Option<String>,
    pub lock_timeout_ms: Option<u64>,
    pub baseline_version: Option<u64>,
    pub managed_objects: Option<Vec<String>>,
    pub bindings: BTreeMap<String, String>,
}

impl CommonCliOptions {
    fn new(config: ConfigChoice) -> Self {
        Self {
            config,
            url: None,
            driver: None,
            host: None,
            port: None,
            database: None,
            user: None,
            password: None,
            tls: None,
            tls_mode: None,
            ca_file: None,
            dir: None,
            table: None,
            schema: None,
            module: None,
            lock_timeout_ms: None,
            baseline_version: None,
            managed_objects: None,
            bindings: BTreeMap::new(),
        }
    }

    fn has_any_connection_override(&self) -> bool {
        self.url.is_some()
            || self.driver.is_some()
            || self.host.is_some()
            || self.port.is_some()
            || self.database.is_some()
            || self.user.is_some()
            || self.password.is_some()
            || self.tls.is_some()
            || self.tls_mode.is_some()
            || self.ca_file.is_some()
    }
}

/// Parses arguments after `vjs db`.
pub(crate) fn parse_db_args(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let Some(first) = args.first() else {
        return Err("missing `db` subcommand; expected `migrate`".to_string());
    };
    let Some(first_str) = first.to_str() else {
        return Err("`db` subcommand must be valid UTF-8".to_string());
    };
    match first_str {
        "-h" | "--help" if args.len() == 1 => Ok(DbCommand::DbHelp),
        "-h" | "--help" => Err(format!(
            "unexpected argument `{}`",
            args[1].to_string_lossy()
        )),
        "migrate" => parse_migrate_args(&args[1..], config),
        other if other.starts_with('-') => Err(format!("unknown option `{other}`")),
        other => Err(format!(
            "unknown `db` subcommand `{other}`; expected `migrate`"
        )),
    }
}

fn parse_migrate_args(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let Some(first) = args.first() else {
        return Err("missing `db migrate` subcommand".to_string());
    };
    let Some(first_str) = first.to_str() else {
        return Err("`db migrate` subcommand must be valid UTF-8".to_string());
    };
    let sub = match first_str {
        "-h" | "--help" if args.len() == 1 => return Ok(DbCommand::MigrateHelp),
        "-h" | "--help" => {
            return Err(format!(
                "unexpected argument `{}`",
                args[1].to_string_lossy()
            ));
        }
        "new" => MigrateSubcommand::New,
        "status" => MigrateSubcommand::Status,
        "plan" => MigrateSubcommand::Plan,
        "verify" => MigrateSubcommand::Verify,
        "up" => MigrateSubcommand::Up,
        "down" => MigrateSubcommand::Down,
        "reset" => MigrateSubcommand::Reset,
        "flatten" => MigrateSubcommand::Flatten,
        "reconcile" => MigrateSubcommand::Reconcile,
        other if other.starts_with('-') => return Err(format!("unknown option `{other}`")),
        other => return Err(format!("unknown `db migrate` subcommand `{other}`")),
    };

    let rest = &args[1..];
    if rest.len() == 1 && matches!(rest[0].to_str(), Some("-h" | "--help")) {
        return Ok(DbCommand::SubcommandHelp(sub));
    }

    match sub {
        MigrateSubcommand::New => parse_migrate_new(rest, config),
        MigrateSubcommand::Status => parse_migrate_status(rest, config),
        MigrateSubcommand::Plan => parse_migrate_plan(rest, config),
        MigrateSubcommand::Verify => parse_migrate_verify(rest, config),
        MigrateSubcommand::Up => parse_migrate_up(rest, config),
        MigrateSubcommand::Down => parse_migrate_down(rest, config),
        MigrateSubcommand::Reset => parse_migrate_reset(rest, config),
        MigrateSubcommand::Flatten => parse_migrate_flatten(rest, config),
        MigrateSubcommand::Reconcile => parse_migrate_reconcile(rest, config),
    }
}

fn reject_password_flag(arg: &str) -> Result<(), String> {
    if arg == "--password" || arg.starts_with("--password=") {
        return Err(
            "`--password` on the command line is not permitted; use `--password-env <VAR>`, `--password-file <PATH>`, or `VAELJS_DB_PASSWORD`"
                .to_string(),
        );
    }
    Ok(())
}

fn take_flag_value<'a>(
    args: &'a [OsString],
    index: &mut usize,
    flag: &str,
) -> Result<&'a OsString, String> {
    let val = args
        .get(*index + 1)
        .ok_or_else(|| format!("`{flag}` requires a value"))?;
    if val.is_empty() {
        return Err(format!("`{flag}` requires a non-empty value"));
    }
    *index += 2;
    Ok(val)
}

fn take_flag_str<'a>(
    args: &'a [OsString],
    index: &mut usize,
    flag: &str,
) -> Result<&'a str, String> {
    let os = take_flag_value(args, index, flag)?;
    os.to_str()
        .ok_or_else(|| format!("`{flag}` value must be valid UTF-8"))
}

enum FlagMatch<'a> {
    Separate,
    Inline(&'a str),
}

fn match_value_flag<'a>(arg: &'a str, flag: &str) -> Option<Result<FlagMatch<'a>, String>> {
    if arg == flag {
        Some(Ok(FlagMatch::Separate))
    } else if let Some(rest) = arg.strip_prefix(flag).and_then(|s| s.strip_prefix('=')) {
        if rest.is_empty() {
            Some(Err(format!("`{flag}` requires a non-empty value")))
        } else {
            Some(Ok(FlagMatch::Inline(rest)))
        }
    } else {
        None
    }
}

fn read_value_for_flag(
    args: &[OsString],
    index: &mut usize,
    arg: &str,
    flag: &str,
) -> Result<Option<String>, String> {
    let Some(matched) = match_value_flag(arg, flag) else {
        return Ok(None);
    };
    match matched? {
        FlagMatch::Separate => {
            let s = take_flag_str(args, index, flag)?;
            Ok(Some(s.to_owned()))
        }
        FlagMatch::Inline(val) => {
            *index += 1;
            Ok(Some(val.to_owned()))
        }
    }
}

fn read_path_for_flag(
    args: &[OsString],
    index: &mut usize,
    arg: &str,
    flag: &str,
) -> Result<Option<PathBuf>, String> {
    let Some(matched) = match_value_flag(arg, flag) else {
        return Ok(None);
    };
    match matched? {
        FlagMatch::Separate => {
            let os = take_flag_value(args, index, flag)?;
            Ok(Some(PathBuf::from(os)))
        }
        FlagMatch::Inline(val) => {
            *index += 1;
            Ok(Some(PathBuf::from(val)))
        }
    }
}

fn set_once<T>(slot: &mut Option<T>, value: T, flag: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("`{flag}` cannot be specified more than once"));
    }
    *slot = Some(value);
    Ok(())
}

fn is_valid_migration_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() || name.len() > 128 {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn parse_migrate_new(args: &[OsString], mut config: ConfigChoice) -> Result<DbCommand, String> {
    let mut dir: Option<PathBuf> = None;
    let mut single_file = false;
    let mut no_down = false;
    let mut json = false;
    let mut name: Option<String> = None;
    let mut after_double_dash = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate new` arguments must be valid UTF-8".to_string());
        };
        if !after_double_dash {
            if value == "-h" || value == "--help" {
                return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::New));
            }
            reject_password_flag(value)?;
            if value == "--" {
                after_double_dash = true;
                index += 1;
                continue;
            }
            if value == "--single-file" {
                single_file = true;
                index += 1;
                continue;
            }
            if value == "--no-down" {
                no_down = true;
                index += 1;
                continue;
            }
            if value == "--json" {
                json = true;
                index += 1;
                continue;
            }
            if value == "--no-config" {
                config.set_disabled()?;
                index += 1;
                continue;
            }
            if let Some(path) = read_path_for_flag(args, &mut index, value, "--config")? {
                config.set_explicit(path)?;
                continue;
            }
            if let Some(d) = read_path_for_flag(args, &mut index, value, "--dir")? {
                set_once(&mut dir, d, "--dir")?;
                continue;
            }
            if value.starts_with('-') {
                return Err(format!("unknown option `{value}`"));
            }
        }

        if name.is_some() {
            return Err(format!("unexpected argument `{value}`"));
        }
        name = Some(value.to_owned());
        index += 1;
    }

    let Some(name) = name else {
        return Err("`db migrate new` requires a migration `<name>`".to_string());
    };
    if !is_valid_migration_name(&name) {
        return Err(
            "migration name must start with an ASCII alphanumeric character and contain only [a-zA-Z0-9_-] (<= 128 bytes)"
                .to_string(),
        );
    }

    Ok(DbCommand::Migrate(Box::new(MigrateRequest::New {
        name,
        dir,
        single_file,
        no_down,
        json,
        config,
    })))
}

/// Attempts to consume one common DB/ledger flag at `args[*index]`.
/// Returns `Ok(true)` if consumed, `Ok(false)` if not a common flag.
fn try_parse_common_flag(
    args: &[OsString],
    index: &mut usize,
    value: &str,
    common: &mut CommonCliOptions,
) -> Result<bool, String> {
    reject_password_flag(value)?;

    if value == "--no-config" {
        common.config.set_disabled()?;
        *index += 1;
        return Ok(true);
    }
    if let Some(path) = read_path_for_flag(args, index, value, "--config")? {
        common.config.set_explicit(path)?;
        return Ok(true);
    }
    if let Some(dsn) = read_value_for_flag(args, index, value, "--url")? {
        if common.url.is_some() {
            return Err("`--url` and `--url-env` cannot be combined or repeated".to_string());
        }
        if url_has_inline_password(&dsn) {
            return Err(
                "`--url` must not contain an inline password on argv; pass `--url-env`, `--password-env`, `--password-file`, or set `DATABASE_URL`/`VAELJS_DB_PASSWORD`"
                    .to_string(),
            );
        }
        common.url = Some(UrlSource::Literal(Zeroizing::new(dsn)));
        return Ok(true);
    }
    if let Some(var) = read_value_for_flag(args, index, value, "--url-env")? {
        if common.url.is_some() {
            return Err("`--url` and `--url-env` cannot be combined or repeated".to_string());
        }
        validate_env_var_name(&var, "--url-env")?;
        common.url = Some(UrlSource::Env(var));
        return Ok(true);
    }
    if let Some(raw_driver) = read_value_for_flag(args, index, value, "--driver")? {
        let driver = parse_driver_str(&raw_driver)?;
        set_once(&mut common.driver, driver, "--driver")?;
        return Ok(true);
    }
    if let Some(host) = read_value_for_flag(args, index, value, "--host")? {
        set_once(&mut common.host, host, "--host")?;
        return Ok(true);
    }
    if let Some(raw_port) = read_value_for_flag(args, index, value, "--port")? {
        let port = parse_port_str(&raw_port, "`--port`")?;
        set_once(&mut common.port, port, "--port")?;
        return Ok(true);
    }
    if let Some(database) = read_value_for_flag(args, index, value, "--database")? {
        set_once(&mut common.database, database, "--database")?;
        return Ok(true);
    }
    if let Some(user) = read_value_for_flag(args, index, value, "--user")? {
        set_once(&mut common.user, user, "--user")?;
        return Ok(true);
    }
    if let Some(var) = read_value_for_flag(args, index, value, "--password-env")? {
        if common.password.is_some() {
            return Err(
                "`--password-env` and `--password-file` cannot be combined or repeated".to_string(),
            );
        }
        validate_env_var_name(&var, "--password-env")?;
        common.password = Some(PasswordSource::Env(var));
        return Ok(true);
    }
    if let Some(path) = read_path_for_flag(args, index, value, "--password-file")? {
        if common.password.is_some() {
            return Err(
                "`--password-env` and `--password-file` cannot be combined or repeated".to_string(),
            );
        }
        common.password = Some(PasswordSource::File(path));
        return Ok(true);
    }
    if value == "--tls" {
        if common.tls == Some(false) {
            return Err("`--tls` and `--no-tls` cannot be used together".to_string());
        }
        if common.tls_mode == Some(TlsMode::Plaintext) {
            return Err("`--tls` conflicts with `--tls-mode plaintext`".to_string());
        }
        common.tls = Some(true);
        *index += 1;
        return Ok(true);
    }
    if value == "--no-tls" {
        if common.tls == Some(true) {
            return Err("`--tls` and `--no-tls` cannot be used together".to_string());
        }
        if matches!(
            common.tls_mode,
            Some(TlsMode::VerifyFull | TlsMode::Insecure)
        ) {
            return Err("`--no-tls` conflicts with `--tls-mode`".to_string());
        }
        common.tls = Some(false);
        *index += 1;
        return Ok(true);
    }
    if let Some(raw_mode) = read_value_for_flag(args, index, value, "--tls-mode")? {
        let mode = parse_tls_mode_str(&raw_mode)?;
        if (common.tls == Some(false) && mode != TlsMode::Plaintext)
            || (common.tls == Some(true) && mode == TlsMode::Plaintext)
        {
            return Err("`--tls`/`--no-tls` conflicts with `--tls-mode`".to_string());
        }
        set_once(&mut common.tls_mode, mode, "--tls-mode")?;
        return Ok(true);
    }
    if let Some(ca_file) = read_path_for_flag(args, index, value, "--ca-file")? {
        set_once(&mut common.ca_file, ca_file, "--ca-file")?;
        return Ok(true);
    }
    if let Some(dir) = read_path_for_flag(args, index, value, "--dir")? {
        set_once(&mut common.dir, dir, "--dir")?;
        return Ok(true);
    }
    if let Some(table) = read_value_for_flag(args, index, value, "--table")? {
        set_once(&mut common.table, table, "--table")?;
        return Ok(true);
    }
    if let Some(schema) = read_value_for_flag(args, index, value, "--schema")? {
        set_once(&mut common.schema, schema, "--schema")?;
        return Ok(true);
    }
    if let Some(module) = read_value_for_flag(args, index, value, "--module")? {
        set_once(&mut common.module, module, "--module")?;
        return Ok(true);
    }
    if let Some(raw_ms) = read_value_for_flag(args, index, value, "--lock-timeout-ms")? {
        let ms = parse_lock_timeout_str(&raw_ms, "`--lock-timeout-ms`")?;
        set_once(&mut common.lock_timeout_ms, ms, "--lock-timeout-ms")?;
        return Ok(true);
    }
    if let Some(raw_bv) = read_value_for_flag(args, index, value, "--baseline-version")? {
        let v = parse_version_str(&raw_bv, "--baseline-version")?;
        if v == 0 {
            return Err("`--baseline-version` must be at least 1".to_string());
        }
        set_once(&mut common.baseline_version, v, "--baseline-version")?;
        return Ok(true);
    }
    if let Some(raw_objs) = read_value_for_flag(args, index, value, "--managed-objects")? {
        let objs = parse_managed_objects_csv(&raw_objs)?;
        set_once(&mut common.managed_objects, objs, "--managed-objects")?;
        return Ok(true);
    }
    if let Some(raw_bind) = read_value_for_flag(args, index, value, "--bind")? {
        let (k, v) = parse_bind_pair(&raw_bind)?;
        if common.bindings.contains_key(&k) {
            return Err(format!("duplicate `--bind` key `{k}`"));
        }
        common.bindings.insert(k, v);
        return Ok(true);
    }
    Ok(false)
}

fn url_has_inline_password(raw: &str) -> bool {
    if let Some(scheme_sep) = raw.find("://") {
        let rest = &raw[scheme_sep + 3..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some((userinfo, _host)) = authority.split_once('@')
            && userinfo.contains(':')
        {
            return true;
        }
    }
    parse_dsn(raw).is_ok_and(|cfg| {
        cfg.network_options()
            .is_some_and(NetworkConfig::has_password)
    })
}

fn validate_common_cli_tls(common: &CommonCliOptions) -> Result<(), String> {
    if common.url.is_some()
        && (common.driver.is_some()
            || common.host.is_some()
            || common.port.is_some()
            || common.database.is_some()
            || common.user.is_some())
    {
        return Err(
            "`--url`/`--url-env` cannot be combined with `--driver`, `--host`, `--port`, `--database`, or `--user`"
                .to_string(),
        );
    }
    if common.ca_file.is_some()
        && (common.tls == Some(false)
            || matches!(
                common.tls_mode,
                Some(TlsMode::Insecure | TlsMode::Plaintext)
            ))
    {
        return Err("`--ca-file` requires `verifyFull` TLS mode".to_string());
    }
    Ok(())
}

fn parse_migrate_status(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let mut common = CommonCliOptions::new(config);
    let mut json = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate status` options must be valid UTF-8".to_string());
        };
        if value == "-h" || value == "--help" {
            return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::Status));
        }
        if try_parse_common_flag(args, &mut index, value, &mut common)? {
            continue;
        }
        if value == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    validate_common_cli_tls(&common)?;
    Ok(DbCommand::Migrate(Box::new(MigrateRequest::Status {
        common,
        json,
    })))
}

fn parse_migrate_plan(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let mut common = CommonCliOptions::new(config);
    let mut direction: Option<PlanDirArg> = None;
    let mut step: Option<usize> = None;
    let mut to: Option<u64> = None;
    let mut show_sql = false;
    let mut json = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate plan` options must be valid UTF-8".to_string());
        };
        if value == "-h" || value == "--help" {
            return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::Plan));
        }
        if try_parse_common_flag(args, &mut index, value, &mut common)? {
            continue;
        }
        if let Some(raw_dir) = read_value_for_flag(args, &mut index, value, "--direction")? {
            let parsed = match raw_dir.as_str() {
                "up" => PlanDirArg::Up,
                "down" => PlanDirArg::Down,
                _ => return Err("`--direction` must be `up` or `down`".to_string()),
            };
            set_once(&mut direction, parsed, "--direction")?;
            continue;
        }
        if let Some(raw_step) = read_value_for_flag(args, &mut index, value, "--step")? {
            let n = parse_step_str(&raw_step)?;
            set_once(&mut step, n, "--step")?;
            continue;
        }
        if let Some(raw_to) = read_value_for_flag(args, &mut index, value, "--to")? {
            let v = parse_version_str(&raw_to, "--to")?;
            set_once(&mut to, v, "--to")?;
            continue;
        }
        if value == "--show-sql" {
            show_sql = true;
            index += 1;
            continue;
        }
        if value == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    if step.is_some() && to.is_some() {
        return Err("`--step` and `--to` cannot be used together".to_string());
    }
    let dir = direction.unwrap_or(PlanDirArg::Up);
    if dir == PlanDirArg::Up && to == Some(0) {
        return Err("`--to` version for `up` must be at least 1".to_string());
    }
    validate_common_cli_tls(&common)?;

    Ok(DbCommand::Migrate(Box::new(MigrateRequest::Plan {
        common,
        direction: dir,
        step,
        to,
        show_sql,
        json,
    })))
}

fn parse_migrate_verify(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let mut common = CommonCliOptions::new(config);
    let mut offline = false;
    let mut json = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate verify` options must be valid UTF-8".to_string());
        };
        if value == "-h" || value == "--help" {
            return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::Verify));
        }
        if try_parse_common_flag(args, &mut index, value, &mut common)? {
            continue;
        }
        if value == "--offline" {
            offline = true;
            index += 1;
            continue;
        }
        if value == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    validate_common_cli_tls(&common)?;
    Ok(DbCommand::Migrate(Box::new(MigrateRequest::Verify {
        common,
        offline,
        json,
    })))
}

fn parse_migrate_up(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let mut common = CommonCliOptions::new(config);
    let mut step: Option<usize> = None;
    let mut to: Option<u64> = None;
    let mut dry_run = false;
    let mut json = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate up` options must be valid UTF-8".to_string());
        };
        if value == "-h" || value == "--help" {
            return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::Up));
        }
        if try_parse_common_flag(args, &mut index, value, &mut common)? {
            continue;
        }
        if let Some(raw_step) = read_value_for_flag(args, &mut index, value, "--step")? {
            let n = parse_step_str(&raw_step)?;
            set_once(&mut step, n, "--step")?;
            continue;
        }
        if let Some(raw_to) = read_value_for_flag(args, &mut index, value, "--to")? {
            let v = parse_version_str(&raw_to, "--to")?;
            if v == 0 {
                return Err("`--to` version for `up` must be at least 1".to_string());
            }
            set_once(&mut to, v, "--to")?;
            continue;
        }
        if value == "--dry-run" {
            dry_run = true;
            index += 1;
            continue;
        }
        if value == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    if step.is_some() && to.is_some() {
        return Err("`--step` and `--to` cannot be used together".to_string());
    }
    validate_common_cli_tls(&common)?;

    Ok(DbCommand::Migrate(Box::new(MigrateRequest::Up {
        common,
        step,
        to,
        dry_run,
        json,
    })))
}

fn parse_migrate_down(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let mut common = CommonCliOptions::new(config);
    let mut step: Option<usize> = None;
    let mut to: Option<u64> = None;
    let mut dry_run = false;
    let mut json = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate down` options must be valid UTF-8".to_string());
        };
        if value == "-h" || value == "--help" {
            return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::Down));
        }
        if try_parse_common_flag(args, &mut index, value, &mut common)? {
            continue;
        }
        if let Some(raw_step) = read_value_for_flag(args, &mut index, value, "--step")? {
            let n = parse_step_str(&raw_step)?;
            set_once(&mut step, n, "--step")?;
            continue;
        }
        if let Some(raw_to) = read_value_for_flag(args, &mut index, value, "--to")? {
            let v = parse_version_str(&raw_to, "--to")?;
            set_once(&mut to, v, "--to")?;
            continue;
        }
        if value == "--dry-run" {
            dry_run = true;
            index += 1;
            continue;
        }
        if value == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    if step.is_some() && to.is_some() {
        return Err("`--step` and `--to` cannot be used together".to_string());
    }
    validate_common_cli_tls(&common)?;

    Ok(DbCommand::Migrate(Box::new(MigrateRequest::Down {
        common,
        step,
        to,
        dry_run,
        json,
    })))
}

fn parse_migrate_reset(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let mut common = CommonCliOptions::new(config);
    let mut yes = false;
    let mut dry_run = false;
    let mut json = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate reset` options must be valid UTF-8".to_string());
        };
        if value == "-h" || value == "--help" {
            return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::Reset));
        }
        if try_parse_common_flag(args, &mut index, value, &mut common)? {
            continue;
        }
        if value == "--yes" {
            yes = true;
            index += 1;
            continue;
        }
        if value == "--dry-run" {
            dry_run = true;
            index += 1;
            continue;
        }
        if value == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    if !yes {
        return Err(
            "`db migrate reset` requires `--yes` to confirm rolling back all applied migrations"
                .to_string(),
        );
    }
    validate_common_cli_tls(&common)?;

    Ok(DbCommand::Migrate(Box::new(MigrateRequest::Reset {
        common,
        yes,
        dry_run,
        json,
    })))
}

fn parse_migrate_flatten(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let mut common = CommonCliOptions::new(config);
    let mut baseline: Option<PathBuf> = None;
    let mut legacy_max: Option<u64> = None;
    let mut yes = false;
    let mut json = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate flatten` options must be valid UTF-8".to_string());
        };
        if value == "-h" || value == "--help" {
            return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::Flatten));
        }
        if try_parse_common_flag(args, &mut index, value, &mut common)? {
            continue;
        }
        if let Some(path) = read_path_for_flag(args, &mut index, value, "--baseline")? {
            set_once(&mut baseline, path, "--baseline")?;
            continue;
        }
        if let Some(raw_max) = read_value_for_flag(args, &mut index, value, "--legacy-max")? {
            let v = parse_version_str(&raw_max, "--legacy-max")?;
            if v == 0 {
                return Err("`--legacy-max` must be at least 1".to_string());
            }
            set_once(&mut legacy_max, v, "--legacy-max")?;
            continue;
        }
        if value == "--yes" {
            yes = true;
            index += 1;
            continue;
        }
        if value == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    if !yes {
        return Err(
            "`db migrate flatten` requires `--yes` to confirm compacting legacy migrations into a baseline"
                .to_string(),
        );
    }
    let Some(baseline) = baseline else {
        return Err("`db migrate flatten` requires `--baseline <file>`".to_string());
    };
    validate_common_cli_tls(&common)?;

    Ok(DbCommand::Migrate(Box::new(MigrateRequest::Flatten {
        common,
        baseline,
        legacy_max,
        yes,
        json,
    })))
}

fn parse_migrate_reconcile(args: &[OsString], config: ConfigChoice) -> Result<DbCommand, String> {
    let mut common = CommonCliOptions::new(config);
    let mut outcome: Option<ReconcileArg> = None;
    let mut yes = false;
    let mut json = false;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`db migrate reconcile` options must be valid UTF-8".to_string());
        };
        if value == "-h" || value == "--help" {
            return Ok(DbCommand::SubcommandHelp(MigrateSubcommand::Reconcile));
        }
        if try_parse_common_flag(args, &mut index, value, &mut common)? {
            continue;
        }
        if let Some(raw_outcome) = read_value_for_flag(args, &mut index, value, "--outcome")? {
            let parsed = match raw_outcome.as_str() {
                "applied" => ReconcileArg::Applied,
                "reverted" => ReconcileArg::Reverted,
                _ => return Err("`--outcome` must be `applied` or `reverted`".to_string()),
            };
            set_once(&mut outcome, parsed, "--outcome")?;
            continue;
        }
        if value == "--yes" {
            yes = true;
            index += 1;
            continue;
        }
        if value == "--json" {
            json = true;
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    if !yes {
        return Err(
            "`db migrate reconcile` requires `--yes` to confirm manual dirty-state reconciliation"
                .to_string(),
        );
    }
    let Some(outcome) = outcome else {
        return Err("`db migrate reconcile` requires `--outcome <applied|reverted>`".to_string());
    };
    validate_common_cli_tls(&common)?;

    Ok(DbCommand::Migrate(Box::new(MigrateRequest::Reconcile {
        common,
        outcome,
        yes,
        json,
    })))
}

fn validate_env_var_name(name: &str, flag: &str) -> Result<(), String> {
    let mut bytes = name.bytes();
    let valid = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid {
        return Err(format!(
            "`{flag}` must be a valid environment variable name"
        ));
    }
    Ok(())
}

fn parse_driver_str(raw: &str) -> Result<Driver, String> {
    match raw {
        "sqlite" => Ok(Driver::Sqlite),
        "postgres" => Ok(Driver::Postgres),
        "mysql" => Ok(Driver::MySql),
        "mariadb" => Ok(Driver::MariaDb),
        "mssql" => Ok(Driver::Mssql),
        _ => Err(
            "invalid driver: expected `sqlite`, `postgres`, `mysql`, `mariadb`, or `mssql`"
                .to_string(),
        ),
    }
}

fn parse_port_str(raw: &str, label: &str) -> Result<u16, String> {
    let port = raw
        .parse::<u16>()
        .map_err(|_| format!("invalid {label}: expected an integer in 1..=65535"))?;
    if port == 0 {
        return Err(format!("invalid {label}: expected an integer in 1..=65535"));
    }
    Ok(port)
}

fn parse_tls_mode_str(raw: &str) -> Result<TlsMode, String> {
    match raw {
        "verifyFull" | "verify_full" | "verify-full" => Ok(TlsMode::VerifyFull),
        "insecure" => Ok(TlsMode::Insecure),
        "plaintext" => Ok(TlsMode::Plaintext),
        _ => Err("invalid TLS mode: expected `verifyFull`, `insecure`, or `plaintext`".to_string()),
    }
}

fn parse_lock_timeout_str(raw: &str, label: &str) -> Result<u64, String> {
    let ms = raw
        .parse::<u64>()
        .map_err(|_| format!("invalid {label}: expected an integer in 1..={}", i32::MAX))?;
    if ms == 0 || ms > i32::MAX as u64 {
        return Err(format!(
            "invalid {label}: expected an integer in 1..={}",
            i32::MAX
        ));
    }
    Ok(ms)
}

fn parse_step_str(raw: &str) -> Result<usize, String> {
    let n = raw
        .parse::<usize>()
        .map_err(|_| "invalid `--step`: expected a positive integer".to_string())?;
    if n == 0 {
        return Err("invalid `--step`: must be at least 1".to_string());
    }
    Ok(n)
}

fn parse_version_str(raw: &str, flag: &str) -> Result<u64, String> {
    let v = raw
        .parse::<u64>()
        .map_err(|_| format!("invalid `{flag}`: expected an unsigned integer"))?;
    if v > i64::MAX as u64 {
        return Err(format!("invalid `{flag}`: version exceeds i64::MAX"));
    }
    Ok(v)
}

fn parse_managed_objects_csv(raw: &str) -> Result<Vec<String>, String> {
    if raw.is_empty() {
        return Err("`--managed-objects` requires at least one object name".to_string());
    }
    let mut out = Vec::new();
    for item in raw.split(',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return Err("`--managed-objects` contains an empty entry".to_string());
        }
        if trimmed.split('.').count() > 2 || trimmed.split('.').any(str::is_empty) {
            return Err(
                "`--managed-objects` entries must be `table` or `schema.table`".to_string(),
            );
        }
        out.push(trimmed.to_owned());
    }
    if out.len() > 1_024 {
        return Err("`--managed-objects` exceeds 1,024 entries".to_string());
    }
    Ok(out)
}

fn parse_bind_pair(raw: &str) -> Result<(String, String), String> {
    let Some((key, ident)) = raw.split_once('=') else {
        return Err("`--bind` requires `<key=ident>`".to_string());
    };
    if key.is_empty()
        || key.len() > 128
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("`--bind` key must be non-empty ASCII [A-Za-z0-9_]".to_string());
    }
    let valid_ident = !ident.is_empty()
        && ident.len() <= 63
        && ident.is_ascii()
        && ident
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_lowercase() || (i > 0 && b.is_ascii_digit()));
    if !valid_ident {
        return Err("`--bind` identifier must match [a-z_][a-z0-9_]* (<= 63 bytes)".to_string());
    }
    Ok((key.to_owned(), ident.to_owned()))
}

struct LoadedManifest {
    dir: PathBuf,
    manifest: Manifest,
}

fn load_manifest_for_db(choice: &ConfigChoice) -> Result<Option<LoadedManifest>, String> {
    match choice {
        ConfigChoice::Disabled => Ok(None),
        ConfigChoice::Explicit(path) => {
            let manifest = Manifest::from_path(path)
                .map_err(|err| format!("cannot load manifest `{}`: {err}", path.display()))?;
            let canonical = std::fs::canonicalize(path)
                .map_err(|err| format!("cannot resolve manifest `{}`: {err}", path.display()))?;
            let dir = canonical
                .parent()
                .ok_or_else(|| format!("manifest `{}` has no parent directory", path.display()))?
                .to_path_buf();
            Ok(Some(LoadedManifest { dir, manifest }))
        }
        ConfigChoice::Auto => {
            let cwd = std::env::current_dir()
                .map_err(|err| format!("cannot determine current directory: {err}"))?;
            let discovered = discover_manifest(&cwd, None)
                .map_err(|err| format!("cannot load manifest: {err}"))?;
            Ok(discovered.map(|d| LoadedManifest {
                dir: d.dir,
                manifest: d.manifest,
            }))
        }
    }
}

#[derive(Default)]
struct EnvOverrides {
    url: Option<Zeroizing<String>>,
    driver: Option<Driver>,
    host: Option<String>,
    port: Option<u16>,
    database: Option<String>,
    user: Option<String>,
    password: Option<Zeroizing<String>>,
    tls: Option<bool>,
    tls_mode: Option<TlsMode>,
    ca_file: Option<PathBuf>,
    dir: Option<PathBuf>,
    table: Option<String>,
    schema: Option<String>,
    module: Option<String>,
    lock_timeout_ms: Option<u64>,
    baseline_version: Option<u64>,
}

impl EnvOverrides {
    fn from_env(read_url: bool) -> Result<Self, String> {
        let mut out = Self::default();
        if read_url {
            if let Some(val) = read_nonempty_env("VAELJS_DB_URL")? {
                out.url = Some(Zeroizing::new(val));
            } else if let Some(val) = read_nonempty_env("DATABASE_URL")? {
                out.url = Some(Zeroizing::new(val));
            }
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_DRIVER")? {
            out.driver = Some(parse_driver_str(&val)?);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_HOST")? {
            out.host = Some(val);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_PORT")? {
            out.port = Some(parse_port_str(&val, "VAELJS_DB_PORT")?);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_NAME")? {
            out.database = Some(val);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_USER")? {
            out.user = Some(val);
        }
        if let Some(val) = read_nonempty_env_allow_empty_check("VAELJS_DB_PASSWORD")? {
            out.password = Some(Zeroizing::new(val));
        }
        if let Some(val) = std::env::var_os("VAELJS_DB_TLS") {
            out.tls = Some(crate::parse_boolean_env("VAELJS_DB_TLS", &val)?);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_TLS_MODE")? {
            out.tls_mode = Some(parse_tls_mode_str(&val)?);
        }
        if (out.tls == Some(false)
            && matches!(out.tls_mode, Some(TlsMode::VerifyFull | TlsMode::Insecure)))
            || (out.tls == Some(true) && out.tls_mode == Some(TlsMode::Plaintext))
        {
            return Err("VAELJS_DB_TLS and VAELJS_DB_TLS_MODE conflict".to_string());
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_CA_FILE")? {
            out.ca_file = Some(PathBuf::from(val));
        }
        if out.ca_file.is_some()
            && (out.tls == Some(false)
                || matches!(out.tls_mode, Some(TlsMode::Insecure | TlsMode::Plaintext)))
        {
            return Err("VAELJS_DB_CA_FILE requires `verifyFull` TLS mode".to_string());
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_DIR")? {
            out.dir = Some(PathBuf::from(val));
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_TABLE")? {
            out.table = Some(val);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_SCHEMA")? {
            out.schema = Some(val);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_MODULE")? {
            out.module = Some(val);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_LOCK_TIMEOUT_MS")? {
            out.lock_timeout_ms = Some(parse_lock_timeout_str(&val, "VAELJS_DB_LOCK_TIMEOUT_MS")?);
        }
        if let Some(val) = read_nonempty_env("VAELJS_DB_BASELINE_VERSION")? {
            let v = parse_version_str(&val, "VAELJS_DB_BASELINE_VERSION")?;
            if v == 0 {
                return Err("VAELJS_DB_BASELINE_VERSION must be at least 1".to_string());
            }
            out.baseline_version = Some(v);
        }
        Ok(out)
    }

    fn has_any_connection_override(&self) -> bool {
        self.url.is_some()
            || self.driver.is_some()
            || self.host.is_some()
            || self.port.is_some()
            || self.database.is_some()
            || self.user.is_some()
            || self.password.is_some()
            || self.tls.is_some()
            || self.tls_mode.is_some()
            || self.ca_file.is_some()
    }
}

fn read_nonempty_env(name: &str) -> Result<Option<String>, String> {
    let Some(raw) = std::env::var_os(name) else {
        return Ok(None);
    };
    let Some(text) = raw.to_str() else {
        return Err(format!(
            "invalid {name}: environment variable must be valid UTF-8"
        ));
    };
    if text.is_empty() {
        return Err(format!(
            "invalid {name}: environment variable must not be empty"
        ));
    }
    if text.contains('\0') {
        return Err(format!(
            "invalid {name}: environment variable must not contain NUL"
        ));
    }
    Ok(Some(text.to_owned()))
}

fn read_nonempty_env_allow_empty_check(name: &str) -> Result<Option<String>, String> {
    read_nonempty_env(name)
}

#[cfg(unix)]
const fn o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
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
            target_arch = "riscv64",
            target_arch = "s390x"
        )
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        all(
            any(target_os = "linux", target_os = "android"),
            any(
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "powerpc",
                target_arch = "powerpc64",
                target_arch = "m68k",
                target_arch = "x86",
                target_arch = "x86_64",
                target_arch = "riscv64",
                target_arch = "s390x"
            )
        )
    )))]
    {
        0
    }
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

fn open_regular_nofollow(path: &Path) -> Result<(File, fs::Metadata), String> {
    let pre_meta = fs::symlink_metadata(path)
        .map_err(|_| "`--password-file` could not be accessed".to_string())?;
    if is_symlink_or_reparse(&pre_meta) || !pre_meta.is_file() {
        return Err("`--password-file` must point to a regular non-symlink file".to_string());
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
        .map_err(|_| "`--password-file` could not be opened".to_string())?;
    let post_meta = file
        .metadata()
        .map_err(|_| "`--password-file` could not be inspected".to_string())?;
    if is_symlink_or_reparse(&post_meta) || !post_meta.is_file() {
        return Err("`--password-file` must point to a regular non-symlink file".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (post_meta.dev(), post_meta.ino()) {
            return Err("`--password-file` changed concurrently during open".to_string());
        }
    }
    Ok((file, post_meta))
}

fn read_password_file(path: &Path) -> Result<Zeroizing<String>, String> {
    let (file, meta) = open_regular_nofollow(path)?;
    if meta.len() > MAX_PASSWORD_FILE_BYTES as u64 {
        return Err("`--password-file` exceeds maximum size limit".to_string());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_PASSWORD_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "`--password-file` could not be read".to_string())?;
    if bytes.len() > MAX_PASSWORD_FILE_BYTES {
        return Err("`--password-file` exceeds maximum size limit".to_string());
    }
    let raw = std::str::from_utf8(&bytes)
        .map_err(|_| "`--password-file` must contain valid UTF-8".to_string())?;
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("`--password-file` must be non-empty and free of NUL bytes".to_string());
    }
    Ok(Zeroizing::new(trimmed.to_owned()))
}

fn resolve_migrations_dir(
    cli_dir: Option<&Path>,
    env_dir: Option<&Path>,
    loaded: Option<&LoadedManifest>,
) -> PathBuf {
    if let Some(d) = cli_dir {
        return d.to_path_buf();
    }
    if let Some(d) = env_dir {
        return d.to_path_buf();
    }
    if let Some(lm) = loaded
        && let Some(md) = lm
            .manifest
            .db
            .as_ref()
            .and_then(|db| db.migrations_dir.as_deref())
    {
        let p = Path::new(md);
        return if p.is_relative() {
            lm.dir.join(p)
        } else {
            p.to_path_buf()
        };
    }
    PathBuf::from("./migrations")
}

fn resolve_migrate_options(
    cli: &CommonCliOptions,
    env: &EnvOverrides,
    loaded: Option<&LoadedManifest>,
) -> MigrateOptions {
    let db_block = loaded.and_then(|l| l.manifest.db.as_ref());

    let table = cli
        .table
        .clone()
        .or_else(|| env.table.clone())
        .or_else(|| db_block.and_then(|db| db.table.clone()))
        .unwrap_or_else(|| vaeljs_dbapi::migrate::DEFAULT_LEDGER_TABLE.to_owned());

    let schema = cli
        .schema
        .clone()
        .or_else(|| env.schema.clone())
        .or_else(|| db_block.and_then(|db| db.schema.clone()));

    let module = cli
        .module
        .clone()
        .or_else(|| env.module.clone())
        .or_else(|| db_block.and_then(|db| db.module.clone()))
        .unwrap_or_else(|| DEFAULT_MODULE.to_owned());

    let lock_timeout_ms = cli
        .lock_timeout_ms
        .or(env.lock_timeout_ms)
        .or_else(|| db_block.and_then(|db| db.lock_timeout_ms))
        .unwrap_or(DEFAULT_LOCK_TIMEOUT_MS);

    let baseline_version = cli
        .baseline_version
        .or(env.baseline_version)
        .or_else(|| db_block.and_then(|db| db.baseline_version));

    let managed_objects = cli
        .managed_objects
        .clone()
        .or_else(|| db_block.map(|db| db.managed_objects.clone()))
        .unwrap_or_default();

    let mut bindings = db_block.map(|db| db.bindings.clone()).unwrap_or_default();
    for (k, v) in &cli.bindings {
        bindings.insert(k.clone(), v.clone());
    }

    MigrateOptions {
        table,
        schema,
        module,
        lock_timeout_ms,
        managed_objects,
        bindings,
        baseline_version,
    }
}

fn manifest_driver_to_dbapi(driver: DbDriver) -> Driver {
    match driver {
        DbDriver::Sqlite => Driver::Sqlite,
        DbDriver::Postgres => Driver::Postgres,
        DbDriver::MySql => Driver::MySql,
        DbDriver::MariaDb => Driver::MariaDb,
        DbDriver::Mssql => Driver::Mssql,
    }
}

fn manifest_tls_mode(db: &ManifestDbConfig) -> Option<TlsMode> {
    match (db.tls, db.tls_mode) {
        (_, Some(DbTlsMode::VerifyFull)) | (Some(true), None) => Some(TlsMode::VerifyFull),
        (_, Some(DbTlsMode::Insecure)) => Some(TlsMode::Insecure),
        (_, Some(DbTlsMode::Plaintext)) | (Some(false), None) => Some(TlsMode::Plaintext),
        (None, None) => None,
    }
}

fn layer_tls_mode(tls: Option<bool>, mode: Option<TlsMode>) -> Option<TlsMode> {
    match (tls, mode) {
        (_, Some(m)) => Some(m),
        (Some(true), None) => Some(TlsMode::VerifyFull),
        (Some(false), None) => Some(TlsMode::Plaintext),
        (None, None) => None,
    }
}

fn resolve_relative_manifest_path(loaded: &LoadedManifest, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_relative() {
        loaded.dir.join(p)
    } else {
        p.to_path_buf()
    }
}

fn resolve_db_config(
    cli: &CommonCliOptions,
    env: &EnvOverrides,
    loaded: Option<&LoadedManifest>,
) -> Result<Option<DbConfig>, String> {
    let manifest_db = loaded.and_then(|l| l.manifest.db.as_ref());

    let base_dsn: Option<DbConfig> = if let Some(url_src) = &cli.url {
        let dsn: Zeroizing<String> = match url_src {
            UrlSource::Literal(s) => {
                if url_has_inline_password(s) {
                    return Err(
                        "`--url` must not contain an inline password on argv; pass `--url-env`, `--password-env`, `--password-file`, or set `DATABASE_URL`/`VAELJS_DB_PASSWORD`"
                            .to_string(),
                    );
                }
                s.clone()
            }
            UrlSource::Env(var) => Zeroizing::new(read_nonempty_env(var)?.ok_or_else(|| {
                format!("environment variable `{var}` referenced by `--url-env` is not set")
            })?),
        };
        Some(parse_dsn(&dsn).map_err(|err| format!("{err}"))?)
    } else if cli.driver.is_none()
        && let Some(env_url) = &env.url
    {
        let parsed = parse_dsn(env_url).map_err(|err| format!("{err}"))?;
        if env.driver.is_none_or(|d| d == parsed.driver()) {
            Some(parsed)
        } else {
            None
        }
    } else {
        None
    };

    let resolved_driver = cli
        .driver
        .or(env.driver)
        .or_else(|| base_dsn.as_ref().map(DbConfig::driver))
        .or_else(|| manifest_db.and_then(|db| db.driver.map(manifest_driver_to_dbapi)));

    let Some(driver) = resolved_driver else {
        let manifest_has_conn = manifest_db.is_some_and(|db| {
            db.host.is_some()
                || db.port.is_some()
                || db.database.is_some()
                || db.user.is_some()
                || db.password_env.is_some()
                || db.tls.is_some()
                || db.tls_mode.is_some()
                || db.ca_file.is_some()
        });
        if cli.has_any_connection_override()
            || env.has_any_connection_override()
            || manifest_has_conn
        {
            return Err("missing database driver; specify `--driver`, `--url`, `VAELJS_DB_DRIVER`, or `db.driver` in `vael.jsonc`".to_string());
        }
        return Ok(None);
    };

    if driver == Driver::Sqlite {
        let base_sqlite = base_dsn.as_ref().and_then(DbConfig::sqlite_options);
        let manifest_sqlite_db = loaded.and_then(|lm| {
            lm.manifest.db.as_ref().and_then(|db| {
                db.database.as_deref().map(|raw| {
                    if raw == ":memory:" {
                        PathBuf::from(raw)
                    } else {
                        resolve_relative_manifest_path(lm, raw)
                    }
                })
            })
        });

        let database_path = cli
            .database
            .as_deref()
            .map(PathBuf::from)
            .or_else(|| env.database.as_deref().map(PathBuf::from))
            .or_else(|| base_sqlite.map(|s| s.database().to_path_buf()))
            .or(manifest_sqlite_db)
            .ok_or_else(|| {
                "SQLite configuration requires `--database`, `--url`, `VAELJS_DB_NAME`, or `db.database` in `vael.jsonc`".to_string()
            })?;

        let mut cfg = SqliteConfig::new(database_path);
        if let Some(base) = base_sqlite {
            cfg = cfg
                .with_busy_timeout(base.busy_timeout())
                .with_max_connections(base.max_connections());
        }
        let db_cfg = DbConfig::sqlite(cfg);
        db_cfg.validate().map_err(|err| format!("{err}"))?;
        return Ok(Some(db_cfg));
    }

    // Network drivers: Postgres, MySql, MariaDb, Mssql
    let base_net = base_dsn
        .as_ref()
        .filter(|cfg| cfg.driver() == driver)
        .and_then(DbConfig::network_options);

    let cli_tls = layer_tls_mode(cli.tls, cli.tls_mode);
    let env_tls = layer_tls_mode(env.tls, env.tls_mode);
    let manifest_tls = manifest_db.and_then(manifest_tls_mode);

    let has_non_password_override = cli.host.is_some()
        || cli.port.is_some()
        || cli.database.is_some()
        || cli.user.is_some()
        || cli_tls.is_some()
        || cli.ca_file.is_some()
        || env.host.is_some()
        || env.port.is_some()
        || env.database.is_some()
        || env.user.is_some()
        || env_tls.is_some()
        || env.ca_file.is_some();

    let cli_password: Option<Zeroizing<String>> = match &cli.password {
        Some(PasswordSource::Env(var)) => Some(Zeroizing::new(
            read_nonempty_env(var)?.ok_or_else(|| {
                format!("environment variable `{var}` referenced by `--password-env` is not set")
            })?,
        )),
        Some(PasswordSource::File(path)) => Some(read_password_file(path)?),
        None => None,
    };
    let has_password_override = cli_password.is_some() || env.password.is_some();
    let manifest_has_net_policy =
        manifest_db.is_some_and(|m| m.ca_file.is_some() || m.password_env.is_some());

    if base_net.is_some()
        && !has_non_password_override
        && !has_password_override
        && !manifest_has_net_policy
    {
        return Ok(Some(
            base_dsn.expect("base_dsn present when base_net is Some"),
        ));
    }

    if base_net.is_some_and(NetworkConfig::has_password)
        && (has_non_password_override || manifest_has_net_policy)
        && !has_password_override
    {
        return Err(
            "cannot override connection fields on a password-bearing DSN without also specifying `--password-env`, `--password-file`, or `VAELJS_DB_PASSWORD`"
                .to_string(),
        );
    }

    let host = cli
        .host
        .clone()
        .or_else(|| env.host.clone())
        .or_else(|| base_net.map(|n| n.host().to_owned()))
        .or_else(|| manifest_db.and_then(|db| db.host.clone()))
        .ok_or_else(|| {
            "network database configuration requires `--host`, `VAELJS_DB_HOST`, or `db.host`"
                .to_string()
        })?;

    let port = cli
        .port
        .or(env.port)
        .or_else(|| base_net.map(NetworkConfig::port))
        .or_else(|| manifest_db.and_then(|db| db.port))
        .or_else(|| driver.default_port())
        .ok_or_else(|| "database driver requires a port".to_string())?;

    let database = cli
        .database
        .clone()
        .or_else(|| env.database.clone())
        .or_else(|| base_net.map(|n| n.database().to_owned()))
        .or_else(|| manifest_db.and_then(|db| db.database.clone()))
        .ok_or_else(|| "network database configuration requires `--database`, `VAELJS_DB_NAME`, or `db.database`".to_string())?;

    let user = cli
        .user
        .clone()
        .or_else(|| env.user.clone())
        .or_else(|| base_net.map(|n| n.user().to_owned()))
        .or_else(|| manifest_db.and_then(|db| db.user.clone()))
        .ok_or_else(|| {
            "network database configuration requires `--user`, `VAELJS_DB_USER`, or `db.user`"
                .to_string()
        })?;

    let tls_mode = cli_tls
        .or(env_tls)
        .or_else(|| base_net.map(NetworkConfig::tls_mode))
        .or(manifest_tls)
        .unwrap_or(TlsMode::VerifyFull);

    let ca_file = cli
        .ca_file
        .clone()
        .or_else(|| env.ca_file.clone())
        .or_else(|| {
            base_net
                .and_then(NetworkConfig::ca_file)
                .map(Path::to_path_buf)
        })
        .or_else(|| {
            loaded.and_then(|lm| {
                lm.manifest
                    .db
                    .as_ref()
                    .and_then(|db| db.ca_file.as_deref())
                    .map(|raw| resolve_relative_manifest_path(lm, raw))
            })
        });

    if ca_file.is_some() && tls_mode != TlsMode::VerifyFull {
        return Err("`caFile` / `--ca-file` requires `verifyFull` TLS mode".to_string());
    }

    let password: Option<Zeroizing<String>> =
        if let Some(pw) = cli_password {
            Some(pw)
        } else if let Some(pw) = &env.password {
            Some(pw.clone())
        } else if let Some(env_name) = manifest_db.and_then(|db| db.password_env.as_deref()) {
            Some(Zeroizing::new(read_nonempty_env(env_name)?.ok_or_else(|| {
            format!("environment variable `{env_name}` referenced by `db.passwordEnv` is not set")
        })?))
        } else {
            None
        };

    let mut net = NetworkConfig::new(host, port, database, user).with_tls_mode(tls_mode);
    if let Some(base) = base_net {
        net = net
            .with_max_connections(base.max_connections())
            .with_connect_timeout(base.connect_timeout());
    }
    if let Some(pw) = password {
        net = net.password(pw.as_str());
    }
    if let Some(ca) = ca_file {
        net = net.with_ca_file(ca);
    }

    let cfg = match driver {
        Driver::Postgres => DbConfig::postgres(net),
        Driver::MySql => DbConfig::mysql(net),
        Driver::MariaDb => DbConfig::mariadb(net),
        Driver::Mssql => DbConfig::mssql(net),
        Driver::Sqlite => unreachable!("SQLite handled earlier"),
    };
    cfg.validate().map_err(|err| format!("{err}"))?;
    Ok(Some(cfg))
}

fn migrate_error_exit_code(err: MigrateError) -> u8 {
    match err.code() {
        MigrateErrorCode::Config => EXIT_STARTUP_FAILURE,
        _ => EXIT_RUNTIME_FAILURE,
    }
}

/// Executes a parsed `vjs db ...` command and returns the process exit code.
pub(crate) fn run_db_command(prog_name: &str, command: DbCommand) -> ExitCode {
    match command {
        DbCommand::DbHelp => {
            print!("{}", db_help(prog_name));
            ExitCode::SUCCESS
        }
        DbCommand::MigrateHelp => {
            print!("{}", db_migrate_help(prog_name));
            ExitCode::SUCCESS
        }
        DbCommand::SubcommandHelp(sub) => {
            print!("{}", subcommand_help(prog_name, sub));
            ExitCode::SUCCESS
        }
        DbCommand::Migrate(req) => run_migrate_request(prog_name, *req),
    }
}

fn run_migrate_request(prog_name: &str, req: MigrateRequest) -> ExitCode {
    match req {
        MigrateRequest::New {
            name,
            dir,
            single_file,
            no_down,
            json,
            config,
        } => {
            let loaded = match load_manifest_for_db(&config) {
                Ok(m) => m,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let env_dir = match read_nonempty_env("VAELJS_DB_DIR") {
                Ok(val) => val.map(PathBuf::from),
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let target_dir =
                resolve_migrations_dir(dir.as_deref(), env_dir.as_deref(), loaded.as_ref());
            let opts = ScaffoldOptions {
                single_file,
                no_down,
            };
            match scaffold_migration(&target_dir, &name, &opts) {
                Ok(res) => {
                    if json {
                        print_json(&scaffold_json(&res, single_file));
                    } else {
                        for p in &res.created_paths {
                            println!("created {}", p.display());
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    let code = match err.code() {
                        MigrateErrorCode::Config | MigrateErrorCode::InvalidMigration => {
                            EXIT_STARTUP_FAILURE
                        }
                        _ => EXIT_RUNTIME_FAILURE,
                    };
                    exit_err(prog_name, err.code().as_str(), &err.to_string(), code, json)
                }
            }
        }
        MigrateRequest::Status { common, json } => {
            let (cfg, dir, opts) = match resolve_runtime_inputs(&common, true) {
                Ok(v) => v,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let Some(cfg) = cfg else {
                return exit_err(
                    prog_name,
                    "config",
                    "missing database configuration; pass `--url`, `--driver`, set `DATABASE_URL`/`VAELJS_DB_URL`, or configure `db` in `vael.jsonc`",
                    EXIT_STARTUP_FAILURE,
                    json,
                );
            };
            run_async_migrate(prog_name, json, async {
                let res = status(
                    MigrationTarget::Config(&cfg),
                    MigrationSource::Dir(&dir),
                    &opts,
                )
                .await?;
                if json {
                    print_json(&status_json(&res));
                } else {
                    print_status_text(&res);
                }
                Ok(())
            })
        }
        MigrateRequest::Plan {
            common,
            direction,
            step,
            to,
            show_sql,
            json,
        } => {
            let (cfg, dir, opts) = match resolve_runtime_inputs(&common, true) {
                Ok(v) => v,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let Some(cfg) = cfg else {
                return exit_err(
                    prog_name,
                    "config",
                    "missing database configuration; pass `--url`, `--driver`, set `DATABASE_URL`/`VAELJS_DB_URL`, or configure `db` in `vael.jsonc`",
                    EXIT_STARTUP_FAILURE,
                    json,
                );
            };
            let plan_opts = PlanOptions {
                common: opts,
                direction: match direction {
                    PlanDirArg::Up => PlanDirection::Up,
                    PlanDirArg::Down => PlanDirection::Down,
                },
                step,
                to,
            };
            run_async_migrate(prog_name, json, async {
                let res = plan(
                    MigrationTarget::Config(&cfg),
                    MigrationSource::Dir(&dir),
                    &plan_opts,
                )
                .await?;
                if json {
                    print_json(&plan_json(&res, true, show_sql));
                } else {
                    print_plan_text(&res, false, show_sql);
                }
                Ok(())
            })
        }
        MigrateRequest::Verify {
            common,
            offline,
            json,
        } => {
            let (cfg, dir, opts) = match resolve_runtime_inputs(&common, !offline) {
                Ok(v) => v,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            run_async_migrate(prog_name, json, async {
                let target = if offline {
                    None
                } else {
                    cfg.as_ref().map(MigrationTarget::Config)
                };
                let res = verify(MigrationSource::Dir(&dir), target, &opts).await?;
                if json {
                    print_json(&verify_json(&res, offline || cfg.is_none()));
                } else {
                    print_verify_text(&res, offline || cfg.is_none());
                }
                Ok(())
            })
        }
        MigrateRequest::Up {
            common,
            step,
            to,
            dry_run,
            json,
        } => {
            let (cfg, dir, opts) = match resolve_runtime_inputs(&common, true) {
                Ok(v) => v,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let Some(cfg) = cfg else {
                return exit_err(
                    prog_name,
                    "config",
                    "missing database configuration; pass `--url`, `--driver`, set `DATABASE_URL`/`VAELJS_DB_URL`, or configure `db` in `vael.jsonc`",
                    EXIT_STARTUP_FAILURE,
                    json,
                );
            };
            run_async_migrate(prog_name, json, async {
                if dry_run {
                    let plan_opts = PlanOptions {
                        common: opts,
                        direction: PlanDirection::Up,
                        step,
                        to,
                    };
                    let res = plan(
                        MigrationTarget::Config(&cfg),
                        MigrationSource::Dir(&dir),
                        &plan_opts,
                    )
                    .await?;
                    if json {
                        print_json(&plan_json(&res, true, false));
                    } else {
                        print_plan_text(&res, true, false);
                    }
                } else {
                    let up_opts = UpOptions {
                        common: opts,
                        step,
                        to,
                    };
                    let res = up(
                        MigrationTarget::Config(&cfg),
                        MigrationSource::Dir(&dir),
                        &up_opts,
                    )
                    .await?;
                    if json {
                        print_json(&apply_json(&res));
                    } else {
                        print_apply_text(&res);
                    }
                }
                Ok(())
            })
        }
        MigrateRequest::Down {
            common,
            step,
            to,
            dry_run,
            json,
        } => {
            let (cfg, dir, opts) = match resolve_runtime_inputs(&common, true) {
                Ok(v) => v,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let Some(cfg) = cfg else {
                return exit_err(
                    prog_name,
                    "config",
                    "missing database configuration; pass `--url`, `--driver`, set `DATABASE_URL`/`VAELJS_DB_URL`, or configure `db` in `vael.jsonc`",
                    EXIT_STARTUP_FAILURE,
                    json,
                );
            };
            run_async_migrate(prog_name, json, async {
                if dry_run {
                    let plan_opts = PlanOptions {
                        common: opts,
                        direction: PlanDirection::Down,
                        step,
                        to,
                    };
                    let res = plan(
                        MigrationTarget::Config(&cfg),
                        MigrationSource::Dir(&dir),
                        &plan_opts,
                    )
                    .await?;
                    if json {
                        print_json(&plan_json(&res, true, false));
                    } else {
                        print_plan_text(&res, true, false);
                    }
                } else {
                    let down_opts = DownOptions {
                        common: opts,
                        step,
                        to,
                    };
                    let res = down(
                        MigrationTarget::Config(&cfg),
                        MigrationSource::Dir(&dir),
                        &down_opts,
                    )
                    .await?;
                    if json {
                        print_json(&apply_json(&res));
                    } else {
                        print_apply_text(&res);
                    }
                }
                Ok(())
            })
        }
        MigrateRequest::Reset {
            common,
            yes: _,
            dry_run,
            json,
        } => {
            let (cfg, dir, opts) = match resolve_runtime_inputs(&common, true) {
                Ok(v) => v,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let Some(cfg) = cfg else {
                return exit_err(
                    prog_name,
                    "config",
                    "missing database configuration; pass `--url`, `--driver`, set `DATABASE_URL`/`VAELJS_DB_URL`, or configure `db` in `vael.jsonc`",
                    EXIT_STARTUP_FAILURE,
                    json,
                );
            };
            run_async_migrate(prog_name, json, async {
                let defs = load_migrations_dir(
                    &dir,
                    &LoadOptions {
                        bindings: opts.bindings.clone(),
                        baseline_version: opts.baseline_version,
                        dialect: Some(cfg.driver()),
                    },
                )?;
                let emit_empty = |st: &MigrationStatus| {
                    if dry_run {
                        let empty_plan = MigrationPlan {
                            driver: st.driver,
                            direction: PlanDirection::Down,
                            current_version: st.current_version,
                            target_version: None,
                            steps: Vec::new(),
                        };
                        if json {
                            print_json(&plan_json(&empty_plan, true, false));
                        } else {
                            print_plan_text(&empty_plan, true, false);
                        }
                    } else {
                        let empty_apply = MigrationApplyResult {
                            driver: st.driver,
                            direction: PlanDirection::Down,
                            applied: Vec::new(),
                            current_version: None,
                            applied_count: 0,
                        };
                        if json {
                            print_json(&apply_json(&empty_apply));
                        } else {
                            print_apply_text(&empty_apply);
                        }
                    }
                };
                let reset_target = opts.baseline_version.unwrap_or(0);

                if cfg.driver() == Driver::Sqlite {
                    let st = status(
                        MigrationTarget::Config(&cfg),
                        MigrationSource::Loaded(&defs),
                        &opts,
                    )
                    .await?;
                    if st.dirty.is_some() {
                        return Err(MigrateError::dirty_ledger());
                    }
                    if !st.initialized || st.applied.is_empty() {
                        emit_empty(&st);
                        return Ok(());
                    }
                    if dry_run {
                        let plan_opts = PlanOptions {
                            common: opts,
                            direction: PlanDirection::Down,
                            step: None,
                            to: Some(reset_target),
                        };
                        let res = plan(
                            MigrationTarget::Config(&cfg),
                            MigrationSource::Loaded(&defs),
                            &plan_opts,
                        )
                        .await?;
                        if json {
                            print_json(&plan_json(&res, true, false));
                        } else {
                            print_plan_text(&res, true, false);
                        }
                    } else {
                        let down_opts = DownOptions {
                            common: opts,
                            step: None,
                            to: Some(reset_target),
                        };
                        let res = down(
                            MigrationTarget::Config(&cfg),
                            MigrationSource::Loaded(&defs),
                            &down_opts,
                        )
                        .await?;
                        if json {
                            print_json(&apply_json(&res));
                        } else {
                            print_apply_text(&res);
                        }
                    }
                    return Ok(());
                }

                let db = Db::open(&cfg).await.map_err(MigrateError::from)?;
                let inner_res = async {
                    let st = status(
                        MigrationTarget::Db(&db),
                        MigrationSource::Loaded(&defs),
                        &opts,
                    )
                    .await?;
                    if st.dirty.is_some() {
                        return Err(MigrateError::dirty_ledger());
                    }
                    if !st.initialized || st.applied.is_empty() {
                        emit_empty(&st);
                        return Ok(());
                    }
                    if dry_run {
                        let plan_opts = PlanOptions {
                            common: opts,
                            direction: PlanDirection::Down,
                            step: None,
                            to: Some(reset_target),
                        };
                        let res = plan(
                            MigrationTarget::Db(&db),
                            MigrationSource::Loaded(&defs),
                            &plan_opts,
                        )
                        .await?;
                        if json {
                            print_json(&plan_json(&res, true, false));
                        } else {
                            print_plan_text(&res, true, false);
                        }
                    } else {
                        let down_opts = DownOptions {
                            common: opts,
                            step: None,
                            to: Some(reset_target),
                        };
                        let res = down(
                            MigrationTarget::Db(&db),
                            MigrationSource::Loaded(&defs),
                            &down_opts,
                        )
                        .await?;
                        if json {
                            print_json(&apply_json(&res));
                        } else {
                            print_apply_text(&res);
                        }
                    }
                    Ok(())
                }
                .await;
                db.close().await;
                inner_res
            })
        }
        MigrateRequest::Flatten {
            common,
            baseline,
            legacy_max,
            yes: _,
            json,
        } => {
            let (cfg, dir, opts) = match resolve_runtime_inputs(&common, true) {
                Ok(v) => v,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let Some(cfg) = cfg else {
                return exit_err(
                    prog_name,
                    "config",
                    "missing database configuration; pass `--url`, `--driver`, set `DATABASE_URL`/`VAELJS_DB_URL`, or configure `db` in `vael.jsonc`",
                    EXIT_STARTUP_FAILURE,
                    json,
                );
            };
            let driver = cfg.driver();
            let module = opts.module.clone();
            let table = opts.table.clone();
            run_async_migrate(prog_name, json, async {
                flatten(
                    MigrationTarget::Config(&cfg),
                    FlattenOptions {
                        common: opts,
                        legacy: MigrationSource::Dir(&dir),
                        legacy_max_version: legacy_max,
                        baseline: FlattenBaseline::File(&baseline),
                    },
                )
                .await?;
                if json {
                    print_json(&json!({
                        "driver": driver.as_str(),
                        "module": module,
                        "table": table,
                        "flattened": true,
                    }));
                } else {
                    println!(
                        "flattened legacy migrations into baseline (driver={}, module={}, table={})",
                        driver.as_str(),
                        module,
                        table
                    );
                }
                Ok(())
            })
        }
        MigrateRequest::Reconcile {
            common,
            outcome,
            yes: _,
            json,
        } => {
            let (cfg, dir, opts) = match resolve_runtime_inputs(&common, true) {
                Ok(v) => v,
                Err(msg) => return exit_err(prog_name, "config", &msg, EXIT_STARTUP_FAILURE, json),
            };
            let Some(cfg) = cfg else {
                return exit_err(
                    prog_name,
                    "config",
                    "missing database configuration; pass `--url`, `--driver`, set `DATABASE_URL`/`VAELJS_DB_URL`, or configure `db` in `vael.jsonc`",
                    EXIT_STARTUP_FAILURE,
                    json,
                );
            };
            let driver = cfg.driver();
            let module = opts.module.clone();
            let table = opts.table.clone();
            let outcome_val = match outcome {
                ReconcileArg::Applied => ReconcileOutcome::Applied,
                ReconcileArg::Reverted => ReconcileOutcome::Reverted,
            };
            let outcome_str = match outcome {
                ReconcileArg::Applied => "applied",
                ReconcileArg::Reverted => "reverted",
            };
            run_async_migrate(prog_name, json, async {
                reconcile(
                    MigrationTarget::Config(&cfg),
                    MigrationSource::Dir(&dir),
                    outcome_val,
                    &opts,
                )
                .await?;
                if json {
                    print_json(&json!({
                        "driver": driver.as_str(),
                        "module": module,
                        "table": table,
                        "outcome": outcome_str,
                        "reconciled": true,
                    }));
                } else {
                    println!(
                        "reconciled dirty migration state as {outcome_str} (driver={}, module={}, table={})",
                        driver.as_str(),
                        module,
                        table
                    );
                }
                Ok(())
            })
        }
    }
}

fn resolve_runtime_inputs(
    common: &CommonCliOptions,
    resolve_connection: bool,
) -> Result<(Option<DbConfig>, PathBuf, MigrateOptions), String> {
    let loaded = load_manifest_for_db(&common.config)?;
    let env = EnvOverrides::from_env(resolve_connection)?;
    let cfg = if resolve_connection {
        resolve_db_config(common, &env, loaded.as_ref())?
    } else {
        None
    };
    let dir = resolve_migrations_dir(common.dir.as_deref(), env.dir.as_deref(), loaded.as_ref());
    let opts = resolve_migrate_options(common, &env, loaded.as_ref());
    let _ = Duration::from_millis(opts.lock_timeout_ms);
    Ok((cfg, dir, opts))
}

fn run_async_migrate<F>(prog_name: &str, json: bool, fut: F) -> ExitCode
where
    F: std::future::Future<Output = Result<(), MigrateError>>,
{
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            return exit_err(
                prog_name,
                "runtime",
                &format!("failed to start async runtime: {err}"),
                EXIT_RUNTIME_FAILURE,
                json,
            );
        }
    };
    match rt.block_on(fut) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => exit_err(
            prog_name,
            err.code().as_str(),
            &err.to_string(),
            migrate_error_exit_code(err),
            json,
        ),
    }
}

fn exit_err(prog_name: &str, err_code: &str, message: &str, code: u8, json: bool) -> ExitCode {
    if json {
        eprintln!(
            "{}",
            json!({
                "ok": false,
                "code": err_code,
                "error": message,
            })
        );
    } else {
        eprintln!("{prog_name}: {message}");
    }
    ExitCode::from(code)
}

fn print_json(value: &JsonValue) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("JSON serialization is infallible")
    );
}

fn scaffold_json(res: &ScaffoldedMigration, single_file: bool) -> JsonValue {
    let paths: Vec<String> = res
        .created_paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    json!({
        "version": res.version,
        "name": res.name,
        "format": if single_file { "single" } else { "paired" },
        "createdPaths": paths,
    })
}

fn status_json(res: &MigrationStatus) -> JsonValue {
    let applied: Vec<JsonValue> = res
        .applied
        .iter()
        .map(|a| {
            json!({
                "version": a.version,
                "name": a.name,
                "checksum": a.checksum,
            })
        })
        .collect();
    let pending: Vec<JsonValue> = res
        .pending
        .iter()
        .map(|p| {
            json!({
                "version": p.version,
                "name": p.name,
                "checksum": p.checksum,
                "hasDown": p.has_down,
                "baseline": p.baseline,
            })
        })
        .collect();
    let drift = res.drift.as_ref().map(|d| {
        json!({
            "kind": d.kind,
            "message": d.message,
        })
    });
    let dirty = res.dirty.as_ref().map(|d| {
        json!({
            "direction": d.direction.as_str(),
            "stage": d.stage,
            "version": d.version,
            "checksum": d.checksum,
        })
    });
    json!({
        "driver": res.driver.as_str(),
        "module": res.module,
        "table": res.table,
        "initialized": res.initialized,
        "healthy": res.healthy,
        "currentVersion": res.current_version,
        "bindingFingerprint": res.binding_fingerprint,
        "applied": applied,
        "pending": pending,
        "drift": drift,
        "dirty": dirty,
    })
}

fn plan_json(res: &MigrationPlan, dry_run: bool, show_sql: bool) -> JsonValue {
    let steps: Vec<JsonValue> = res
        .steps
        .iter()
        .map(|s| {
            if show_sql {
                let mut obj = json!({
                    "version": s.version,
                    "name": s.name,
                    "checksum": s.checksum,
                    "sql": s.sql,
                });
                if let Some(batches) = &s.batches {
                    obj["batches"] = json!(batches);
                }
                obj
            } else {
                json!({
                    "version": s.version,
                    "name": s.name,
                    "checksum": s.checksum,
                })
            }
        })
        .collect();
    json!({
        "driver": res.driver.as_str(),
        "direction": res.direction.as_str(),
        "dryRun": dry_run,
        "currentVersion": res.current_version,
        "targetVersion": res.target_version,
        "steps": steps,
    })
}

fn verify_json(res: &MigrationVerifyResult, offline: bool) -> JsonValue {
    json!({
        "valid": res.valid,
        "offline": offline,
        "driver": res.driver.map(Driver::as_str),
        "localCount": res.local_count,
        "appliedCount": res.applied_count,
        "pendingCount": res.pending_count,
        "bindingFingerprint": res.binding_fingerprint,
    })
}

fn apply_json(res: &MigrationApplyResult) -> JsonValue {
    let applied: Vec<JsonValue> = res
        .applied
        .iter()
        .map(|m| {
            json!({
                "version": m.version,
                "name": m.name,
                "checksum": m.checksum,
            })
        })
        .collect();
    json!({
        "driver": res.driver.as_str(),
        "direction": res.direction.as_str(),
        "dryRun": false,
        "currentVersion": res.current_version,
        "appliedCount": res.applied_count,
        "applied": applied,
    })
}

fn print_status_text(res: &MigrationStatus) {
    println!(
        "driver: {}  module: {}  table: {}  initialized: {}  healthy: {}",
        res.driver.as_str(),
        res.module,
        res.table,
        res.initialized,
        res.healthy
    );
    match res.current_version {
        Some(v) => println!("current version: {v}"),
        None => println!("current version: none"),
    }
    println!("applied ({}):", res.applied.len());
    for a in &res.applied {
        let name = a.name.as_deref().unwrap_or("<unknown>");
        println!("  {:04} {name}  {}", a.version, a.checksum);
    }
    println!("pending ({}):", res.pending.len());
    for p in &res.pending {
        println!(
            "  {:04} {}  {}{}  {}",
            p.version,
            p.name,
            if p.has_down {
                "reversible"
            } else {
                "irreversible"
            },
            if p.baseline { " [baseline]" } else { "" },
            p.checksum
        );
    }
    if let Some(d) = &res.drift {
        println!("drift: {} ({})", d.kind, d.message);
    }
    if let Some(d) = &res.dirty {
        println!(
            "dirty: direction={} stage={} version={} checksum={}",
            d.direction.as_str(),
            d.stage,
            d.version,
            d.checksum
        );
    }
}

fn print_plan_text(res: &MigrationPlan, dry_run: bool, show_sql: bool) {
    let label = if dry_run { "dry-run " } else { "" };
    println!(
        "{label}plan ({}, {}): {} step(s)",
        res.driver.as_str(),
        res.direction.as_str(),
        res.steps.len()
    );
    for step in &res.steps {
        println!("  {:04} {}  {}", step.version, step.name, step.checksum);
        if show_sql {
            if let Some(batches) = &step.batches {
                for (idx, batch) in batches.iter().enumerate() {
                    println!("    -- batch {} --", idx + 1);
                    for line in batch.lines() {
                        println!("    {line}");
                    }
                }
            } else {
                for line in step.sql.lines() {
                    println!("    {line}");
                }
            }
        }
    }
}

fn print_verify_text(res: &MigrationVerifyResult, offline: bool) {
    let target_label = match res.driver {
        Some(d) => d.as_str(),
        None if offline => "offline",
        None => "local",
    };
    println!(
        "verified ({target_label}): valid={} local={} applied={} pending={}",
        res.valid, res.local_count, res.applied_count, res.pending_count
    );
}

fn print_apply_text(res: &MigrationApplyResult) {
    let verb = match res.direction {
        PlanDirection::Up => "applied",
        PlanDirection::Down => "reverted",
    };
    println!(
        "{verb} {} migration(s) ({})",
        res.applied.len(),
        res.driver.as_str()
    );
    for item in &res.applied {
        println!("  {:04} {}  {}", item.version, item.name, item.checksum);
    }
    match res.current_version {
        Some(v) => println!("current version: {v}"),
        None => println!("current version: none"),
    }
}

fn db_help(prog_name: &str) -> String {
    format!(
        "\
vaeljs {}
Database tools for VaelJS.

Usage:
  {prog_name} db <subcommand> [options]

Subcommands:
  migrate              manage SQL database migrations

Options:
  -h, --help           show this help
",
        env!("CARGO_PKG_VERSION")
    )
}

fn db_migrate_help(prog_name: &str) -> String {
    format!(
        "\
vaeljs {}
Manage deterministic SQL database migrations.

Usage:
  {prog_name} db migrate <subcommand> [options]

Subcommands:
  new <name>           create sequential migration files (0001_name.up.sql/.down.sql)
  status               show applied, pending, drift, and dirty state (read-only)
  plan                 validate checksums and preview planned up/down steps
  verify               verify local migration files (and DB ledger when configured)
  up                   apply pending migrations
  down                 roll back applied migrations (defaults to --step 1)
  reset                roll back all applied migrations down to baseline (requires --yes)
  flatten              compact legacy applied migrations into a baseline (requires --yes)
  reconcile            resolve MySQL/MariaDB dirty migration state (requires --yes)

Common Options:
  --config <path>      use an explicit vael.jsonc manifest instead of discovery
  --no-config          disable vael.jsonc manifest discovery
  --url <dsn>          database DSN (sqlite:, postgres://, mysql://, mariadb://, mssql://)
  --url-env <VAR>      read database DSN from environment variable VAR
  --driver <name>      sqlite | postgres | mysql | mariadb | mssql
  --host <host>        database host
  --port <port>        database port
  --database <name>    database name or SQLite file path
  --user <user>        database user name
  --password-env <VAR> read database password from environment variable VAR
  --password-file <P>  read database password from file P
  --tls / --no-tls     enable verified TLS or use plaintext TCP
  --tls-mode <mode>    verifyFull | insecure | plaintext
  --ca-file <path>     PEM CA certificate bundle for verifyFull TLS
  --dir <path>              migrations directory (default ./migrations)
  --table <name>            ledger table name (default _vael_migrations)
  --schema <name>           ledger/default schema (Postgres: public, MSSQL: dbo)
  --module <name>           module identity in multi-module ledger (default app)
  --baseline-version <n>    version marked as flatten baseline (or VAELJS_DB_BASELINE_VERSION / db.baselineVersion)
  --lock-timeout-ms N       migration lock wait timeout in milliseconds (default 30000)
  --managed-objects L       comma-separated managed object names (table or schema.table)
  --bind <key=ident>        identifier binding (repeatable)
  --json                    emit JSON on stdout (errors as JSON on stderr)
  -h, --help                show this help (or run `{prog_name} db migrate <subcommand> --help`)

Environment & Config Precedence:
  CLI flags > VAELJS_DB_URL / DATABASE_URL / VAELJS_DB_* > vael.jsonc `db` section.
  Plaintext `--password` on argv and plaintext secrets in vael.jsonc are forbidden.

Exit Codes:
  0  success
  1  migration, ledger, drift, or database error
  2  CLI usage, manifest, configuration, or missing confirmation (`--yes`) error
",
        env!("CARGO_PKG_VERSION")
    )
}

fn subcommand_help(prog_name: &str, sub: MigrateSubcommand) -> String {
    let ver = env!("CARGO_PKG_VERSION");
    match sub {
        MigrateSubcommand::New => format!(
            "\
vaeljs {ver}
Create the next sequential migration files.

Usage:
  {prog_name} db migrate new <name> [options]

Options:
  --dir <path>         migrations directory (default from vael.jsonc or ./migrations)
  --single-file        create NNNN_name.sql with `-- migrate:up` / `-- migrate:down`
  --no-down            omit .down.sql / `-- migrate:down` section
  --config <path>      use an explicit vael.jsonc manifest instead of discovery
  --no-config          disable vael.jsonc manifest discovery
  --json               emit JSON output
  -h, --help           show this help
"
        ),
        MigrateSubcommand::Status => format!(
            "\
vaeljs {ver}
Inspect applied, pending, drift, and dirty migration state without modifying the database.

Usage:
  {prog_name} db migrate status [options]

Options:
  [common options]     see `{prog_name} db migrate --help`
  --json               emit JSON output
  -h, --help           show this help
"
        ),
        MigrateSubcommand::Plan => format!(
            "\
vaeljs {ver}
Validate checksums and preview planned migration steps without executing SQL writes.

Usage:
  {prog_name} db migrate plan [options]

Options:
  --direction <up|down>  plan direction (default `up`)
  --step <n>             limit to n migrations
  --to <version>         target migration version
  --show-sql             include rendered SQL (and MSSQL batches) in output
  --json                 emit JSON output
  [common options]       see `{prog_name} db migrate --help`
  -h, --help             show this help
"
        ),
        MigrateSubcommand::Verify => format!(
            "\
vaeljs {ver}
Verify local migration files and optionally validate consistency with the database ledger.

Usage:
  {prog_name} db migrate verify [options]

Options:
  --offline            verify local migration files only without connecting to a database
  --json               emit JSON output
  [common options]     see `{prog_name} db migrate --help`
  -h, --help           show this help
"
        ),
        MigrateSubcommand::Up => format!(
            "\
vaeljs {ver}
Apply pending migrations.

Usage:
  {prog_name} db migrate up [options]

Options:
  --step <n>           apply at most n pending migrations
  --to <version>       apply pending migrations up to <version>
  --dry-run            validate and preview without modifying the database
  --json               emit JSON output
  [common options]     see `{prog_name} db migrate --help`
  -h, --help           show this help
"
        ),
        MigrateSubcommand::Down => format!(
            "\
vaeljs {ver}
Roll back applied migrations (defaults to `--step 1`).

Usage:
  {prog_name} db migrate down [options]

Options:
  --step <n>           roll back n applied migrations (default 1)
  --to <version>       roll back migrations down to <version> (`0` rolls back all)
  --dry-run            validate and preview without modifying the database
  --json               emit JSON output
  [common options]     see `{prog_name} db migrate --help`
  -h, --help           show this help
"
        ),
        MigrateSubcommand::Reset => format!(
            "\
vaeljs {ver}
Roll back all applied migrations down to baseline (no-op on empty/uninitialized databases).

Usage:
  {prog_name} db migrate reset --yes [options]

Options:
  --yes                required confirmation flag
  --dry-run            validate and preview without modifying the database
  --json               emit JSON output
  [common options]     see `{prog_name} db migrate --help`
  -h, --help           show this help
"
        ),
        MigrateSubcommand::Flatten => format!(
            "\
vaeljs {ver}
Compact applied legacy migrations into an irreversible baseline (SQLite and PostgreSQL only).

Usage:
  {prog_name} db migrate flatten --baseline <file> --yes [options]

Options:
  --baseline <file>    baseline migration SQL file (.up.sql or .sql)
  --legacy-max <ver>   maximum legacy migration version to compact
  --yes                required confirmation flag
  --json               emit JSON output
  [common options]     see `{prog_name} db migrate --help`
  -h, --help           show this help
"
        ),
        MigrateSubcommand::Reconcile => format!(
            "\
vaeljs {ver}
Resolve a dirty migration marker on MySQL or MariaDB after operator verification.

Usage:
  {prog_name} db migrate reconcile --outcome <applied|reverted> --yes [options]

Options:
  --outcome <state>    `applied` or `reverted`
  --yes                required confirmation flag
  --json               emit JSON output
  [common options]     see `{prog_name} db migrate --help`
  -h, --help           show this help
"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os_args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn rejects_password_on_argv_without_echoing_secret() {
        for argv in [
            ["migrate", "status", "--password", "super-secret-value"].as_slice(),
            ["migrate", "status", "--password=super-secret-value"].as_slice(),
            ["migrate", "new", "init", "--password=leak"].as_slice(),
        ] {
            let err = parse_db_args(&os_args(argv), ConfigChoice::Auto).expect_err("must reject");
            assert!(err.contains("--password-env"), "{err}");
            assert!(err.contains("--password-file"), "{err}");
            assert!(err.contains("VAELJS_DB_PASSWORD"), "{err}");
            assert!(!err.contains("super-secret-value"), "{err}");
            assert!(!err.contains("leak"), "{err}");
        }
    }

    #[test]
    fn destructive_commands_require_yes_flag() {
        let reset_err = parse_db_args(&os_args(&["migrate", "reset"]), ConfigChoice::Auto)
            .expect_err("reset requires --yes");
        assert!(reset_err.contains("--yes"), "{reset_err}");

        let flatten_err = parse_db_args(
            &os_args(&["migrate", "flatten", "--baseline", "0001_base.up.sql"]),
            ConfigChoice::Auto,
        )
        .expect_err("flatten requires --yes");
        assert!(flatten_err.contains("--yes"), "{flatten_err}");

        let reconcile_err = parse_db_args(
            &os_args(&["migrate", "reconcile", "--outcome", "applied"]),
            ConfigChoice::Auto,
        )
        .expect_err("reconcile requires --yes");
        assert!(reconcile_err.contains("--yes"), "{reconcile_err}");
    }

    #[test]
    fn parses_repeatable_binds_and_managed_objects() {
        let cmd = parse_db_args(
            &os_args(&[
                "migrate",
                "up",
                "--bind",
                "app_schema=billing",
                "--bind=audit_table=audit_log",
                "--managed-objects",
                "users,public.orders",
                "--step=2",
                "--dry-run",
                "--json",
            ]),
            ConfigChoice::Auto,
        )
        .expect("parse up");

        match cmd {
            DbCommand::Migrate(req) => match *req {
                MigrateRequest::Up {
                    common,
                    step,
                    to,
                    dry_run,
                    json,
                } => {
                    assert_eq!(step, Some(2));
                    assert_eq!(to, None);
                    assert!(dry_run);
                    assert!(json);
                    assert_eq!(
                        common.bindings.get("app_schema").map(String::as_str),
                        Some("billing")
                    );
                    assert_eq!(
                        common.bindings.get("audit_table").map(String::as_str),
                        Some("audit_log")
                    );
                    assert_eq!(
                        common.managed_objects,
                        Some(vec!["users".to_owned(), "public.orders".to_owned()])
                    );
                }
                other => panic!("unexpected request: {other:?}"),
            },
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn rejects_conflicting_flags() {
        for argv in [
            ["migrate", "up", "--step", "1", "--to", "2"].as_slice(),
            ["migrate", "down", "--step", "0"].as_slice(),
            ["migrate", "up", "--to", "0"].as_slice(),
            ["migrate", "status", "--tls", "--no-tls"].as_slice(),
            ["migrate", "status", "--tls", "--tls-mode", "plaintext"].as_slice(),
            ["migrate", "status", "--no-tls", "--ca-file", "./ca.pem"].as_slice(),
            [
                "migrate",
                "status",
                "--url",
                "sqlite::memory:",
                "--url-env",
                "DB",
            ]
            .as_slice(),
            [
                "migrate",
                "status",
                "--password-env",
                "PW",
                "--password-file",
                "./pw",
            ]
            .as_slice(),
            ["migrate", "status", "--config", "a.jsonc", "--no-config"].as_slice(),
            ["migrate", "new", "../bad"].as_slice(),
            [
                "migrate",
                "status",
                "--url",
                "postgres://alice:secret123@db.internal/app",
            ]
            .as_slice(),
            [
                "migrate",
                "status",
                "--url",
                "sqlite::memory:",
                "--driver",
                "postgres",
            ]
            .as_slice(),
            [
                "migrate",
                "status",
                "--url-env",
                "DATABASE_URL",
                "--host",
                "db.internal",
            ]
            .as_slice(),
            ["migrate", "status", "--baseline-version", "0"].as_slice(),
        ] {
            parse_db_args(&os_args(argv), ConfigChoice::Auto).expect_err(&format!("{argv:?}"));
        }
    }

    #[test]
    fn url_source_debug_redacts_literal_and_parses_baseline_version() {
        let src = UrlSource::Literal(Zeroizing::new("postgres://user@host.secret/db".to_owned()));
        let dbg = format!("{src:?}");
        assert!(!dbg.contains("host.secret"), "{dbg}");
        assert!(dbg.contains("<redacted>"), "{dbg}");

        let cmd = parse_db_args(
            &os_args(&["migrate", "status", "--baseline-version", "3"]),
            ConfigChoice::Auto,
        )
        .expect("baseline-version");
        match cmd {
            DbCommand::Migrate(req) => match *req {
                MigrateRequest::Status { common, .. } => {
                    assert_eq!(common.baseline_version, Some(3));
                }
                other => panic!("unexpected: {other:?}"),
            },
            other => panic!("unexpected: {other:?}"),
        }
    }
}
