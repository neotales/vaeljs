//! Async migration ops for `vael:db/migrate` on QuickJS.
//!
//! Strictly decodes QuickJS inputs (rejecting proxies, accessor getters,
//! prototype properties, unknown option keys, and oversized collections) and
//! delegates all directory loading, DSN parsing, dialect identifier binding,
//! and multi-driver ledger operations to [`vaeljs_dbapi::migrate`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Function, Object, Result as QjsResult, Value};
use vaeljs_dbapi::migrate::{
    DownOptions, FlattenBaseline, FlattenOptions, LoadOptions, MAX_MIGRATION_FILE_BYTES,
    MAX_MIGRATION_FILES, MAX_TOTAL_MIGRATION_BYTES, MigrateError, MigrateOptions,
    MigrationApplyResult, MigrationDef, MigrationFormat, MigrationPlan, MigrationSource,
    MigrationStatus, MigrationTarget, MigrationVerifyResult, PlanDirection, PlanOptions,
    PreparedFlattenBaseline, PreparedMigrations, ReconcileOutcome, UpOptions, down, flatten,
    load_migrations_dir, load_single_baseline_file, plan, prepare_flatten_inputs,
    prepare_migrations, reconcile, split_migration_batches, split_migration_statements, status, up,
    verify,
};
use vaeljs_dbapi::{Db, DbConfig, Driver, parse_dsn};
use zeroize::Zeroizing;

use super::{
    DbErrorCode, DbOpError, MAX_CONFIG_JSON_LEN, MAX_SAFE_INTEGER_F64, ZeroizeJson, get_db,
    js_bigint_to_i64, js_config_to_json, normalize_config_json, null_proto_response,
    own_array_element, own_enumerable_string_entries, provider_kind_str, read_js_string,
    resolved_promise, set, set_string, spawn_db_op, u64_to_js, zeroize_json_value,
};

const MAX_BINDINGS: usize = 256;
const MAX_MANAGED_OBJECTS: usize = 1_024;

/// Migration directory/baseline host-file loading is not
/// permission-mediated: in checked mode (including missing permission
/// state) it fails closed with `VAEL_PERMISSION_DENIED`. Already-loaded
/// (in-memory) migration sources remain available.
fn migrate_host_file_denied(ctx: &Ctx<'_>) -> bool {
    !crate::perm_state::snapshot(ctx).fast_path
}

#[derive(Clone, Copy, Debug)]
struct MigrateOpError {
    code: &'static str,
    message: &'static str,
    database_kind: Option<&'static str>,
    reason: Option<&'static str>,
    constraint_kind: Option<&'static str>,
}

impl MigrateOpError {
    const fn invalid_param(message: &'static str) -> Self {
        Self {
            code: "INVALID_PARAM",
            message,
            database_kind: None,
            reason: None,
            constraint_kind: None,
        }
    }

    const fn config(message: &'static str) -> Self {
        Self {
            code: "CONFIG",
            message,
            database_kind: None,
            reason: None,
            constraint_kind: None,
        }
    }

    const fn permission_denied() -> Self {
        Self {
            code: "VAEL_PERMISSION_DENIED",
            message: "Permission denied: vael:db/migrate host-file sources are not mediated in checked mode",
            database_kind: None,
            reason: None,
            constraint_kind: None,
        }
    }

    const fn invalid_migration(message: &'static str) -> Self {
        Self {
            code: "MIGRATION_INVALID",
            message,
            database_kind: None,
            reason: None,
            constraint_kind: None,
        }
    }
}

impl From<DbOpError> for MigrateOpError {
    fn from(err: DbOpError) -> Self {
        Self {
            code: match err.code {
                DbErrorCode::Config => "CONFIG",
                DbErrorCode::DriverUnavailable => "DRIVER_UNAVAILABLE",
                DbErrorCode::Sql => "SQL",
                DbErrorCode::Parameter => "PARAMETER",
                DbErrorCode::Cardinality => "CARDINALITY",
                DbErrorCode::Database => "DATABASE",
                DbErrorCode::Closed => "CLOSED",
                DbErrorCode::InvalidParam => "INVALID_PARAM",
                DbErrorCode::PermissionDenied => "VAEL_PERMISSION_DENIED",
            },
            message: err.message,
            database_kind: err.database_kind,
            reason: err.reason,
            constraint_kind: err.constraint_kind,
        }
    }
}

impl From<MigrateError> for MigrateOpError {
    fn from(err: MigrateError) -> Self {
        Self {
            code: err.code().as_str(),
            message: err.message(),
            database_kind: err.database_kind().map(provider_kind_str),
            reason: err.reason().map(super::reason_str),
            constraint_kind: err.constraint_kind().map(super::constraint_kind_str),
        }
    }
}

fn own_plain_keys<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    err_msg: &'static str,
) -> Result<Vec<(String, Value<'js>)>, MigrateOpError> {
    Ok(own_enumerable_string_entries(
        ctx,
        value,
        DbErrorCode::InvalidParam,
        err_msg,
    )?)
}

fn read_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    err_msg: &'static str,
) -> Result<String, MigrateOpError> {
    Ok(read_js_string(
        ctx,
        value,
        DbErrorCode::InvalidParam,
        err_msg,
    )?)
}

fn read_migration_sql<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    err_msg: &'static str,
) -> Result<String, MigrateOpError> {
    let s = read_string(ctx, value, err_msg)?;
    if s.len() > MAX_MIGRATION_FILE_BYTES {
        return Err(MigrateOpError::invalid_migration(
            "migration SQL exceeds 4 MiB limit",
        ));
    }
    Ok(s)
}

fn read_bool(value: &Value<'_>, err_msg: &'static str) -> Result<bool, MigrateOpError> {
    value
        .as_bool()
        .ok_or_else(|| MigrateOpError::invalid_param(err_msg))
}

fn read_u64_range<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    min: u64,
    max: u64,
    err_msg: &'static str,
) -> Result<u64, MigrateOpError> {
    if value.is_big_int() {
        let i = js_bigint_to_i64(ctx, value).map_err(|_| MigrateOpError::invalid_param(err_msg))?;
        let v = u64::try_from(i).map_err(|_| MigrateOpError::invalid_param(err_msg))?;
        if v < min || v > max {
            return Err(MigrateOpError::invalid_param(err_msg));
        }
        return Ok(v);
    }
    if let Some(i) = value.as_int() {
        let v = u64::try_from(i).map_err(|_| MigrateOpError::invalid_param(err_msg))?;
        if v < min || v > max {
            return Err(MigrateOpError::invalid_param(err_msg));
        }
        return Ok(v);
    }
    let Some(num) = value.as_float() else {
        return Err(MigrateOpError::invalid_param(err_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || !(0.0..=MAX_SAFE_INTEGER_F64).contains(&num) {
        return Err(MigrateOpError::invalid_param(err_msg));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let int_val = num as u64;
    if int_val < min || int_val > max {
        return Err(MigrateOpError::invalid_param(err_msg));
    }
    Ok(int_val)
}

fn parse_driver_str(s: &str) -> Result<Driver, MigrateOpError> {
    match s {
        "sqlite" => Ok(Driver::Sqlite),
        "postgres" => Ok(Driver::Postgres),
        "mysql" => Ok(Driver::MySql),
        "mariadb" => Ok(Driver::MariaDb),
        "mssql" => Ok(Driver::Mssql),
        _ => Err(MigrateOpError::invalid_param(
            "dialect must be sqlite, postgres, mysql, mariadb, or mssql",
        )),
    }
}

const fn driver_str(driver: Driver) -> &'static str {
    driver.as_str()
}

#[derive(Clone)]
enum DecodedTarget {
    Handle(u32),
    Dsn(Zeroizing<String>),
    Config(DbConfig),
}

fn decode_target<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<DecodedTarget, MigrateOpError> {
    let entries = own_plain_keys(ctx, value, "target envelope must be a plain object")?;
    let mut kind: Option<String> = None;
    let mut id: Option<u32> = None;
    let mut dsn: Option<Zeroizing<String>> = None;
    let mut cfg_val: Option<Value<'_>> = None;

    for (k, v) in entries {
        match k.as_str() {
            "kind" => kind = Some(read_string(ctx, &v, "target kind must be a string")?),
            "id" => {
                let raw = read_u64_range(ctx, &v, 0, u64::from(u32::MAX), "invalid handle id")?;
                id = Some(raw as u32);
            }
            "dsn" => {
                dsn = Some(Zeroizing::new(read_string(
                    ctx,
                    &v,
                    "DSN must be a string",
                )?));
            }
            "config" => cfg_val = Some(v),
            _ => return Err(MigrateOpError::invalid_param("unknown target envelope key")),
        }
    }

    match kind.as_deref() {
        Some("handle") => {
            let rid = id.ok_or_else(|| MigrateOpError::invalid_param("missing handle id"))?;
            Ok(DecodedTarget::Handle(rid))
        }
        Some("dsn") => {
            let raw = dsn.ok_or_else(|| MigrateOpError::invalid_param("missing DSN string"))?;
            Ok(DecodedTarget::Dsn(raw))
        }
        Some("config") => {
            let v = cfg_val.ok_or_else(|| MigrateOpError::invalid_param("missing DbConfig"))?;
            let mut json = ZeroizeJson(js_config_to_json(ctx, &v, 0)?);
            let raw = Zeroizing::new(
                serde_json::to_string(&json.0)
                    .map_err(|_| MigrateOpError::config("DbConfig could not be serialized"))?,
            );
            zeroize_json_value(&mut json.0);
            if raw.len() > MAX_CONFIG_JSON_LEN {
                return Err(MigrateOpError::config("DbConfig exceeds 64 KiB limit"));
            }
            let normalized = normalize_config_json(&raw)?;
            let cfg = DbConfig::from_json(&normalized).map_err(MigrateError::from)?;
            Ok(DecodedTarget::Config(cfg))
        }
        _ => Err(MigrateOpError::invalid_param(
            "target must be a Database handle, DbConfig object, or DSN string",
        )),
    }
}

fn decode_optional_target<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<Option<DecodedTarget>, MigrateOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    decode_target(ctx, value).map(Some)
}

fn decode_bindings<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<BTreeMap<String, String>, MigrateOpError> {
    let entries = own_plain_keys(ctx, value, "bindings must be a plain object")?;
    if entries.len() > MAX_BINDINGS {
        return Err(MigrateOpError::invalid_param(
            "bindings exceeds 256 entry limit",
        ));
    }
    let mut out = BTreeMap::new();
    for (k, v) in entries {
        if v.is_undefined() {
            continue;
        }
        let val = read_string(ctx, &v, "binding target identifier must be a string")?;
        out.insert(k, val);
    }
    Ok(out)
}

fn decode_managed_objects<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<Vec<String>, MigrateOpError> {
    if value.is_proxy() || !value.is_array() {
        return Err(MigrateOpError::invalid_param(
            "managedObjects must be an array of strings",
        ));
    }
    let arr = value.clone().into_array().ok_or_else(|| {
        MigrateOpError::invalid_param("managedObjects must be an array of strings")
    })?;
    let len = arr.len();
    if len > MAX_MANAGED_OBJECTS {
        return Err(MigrateOpError::invalid_param(
            "managedObjects exceeds 1,024 entry limit",
        ));
    }
    let len_u32 = u32::try_from(len)
        .map_err(|_| MigrateOpError::invalid_param("managedObjects exceeds 1,024 entry limit"))?;
    let mut out = Vec::with_capacity(len);
    for idx in 0..len_u32 {
        let item = own_array_element(ctx, &arr, idx)?;
        let s = read_string(ctx, &item, "managedObjects entries must be strings")?;
        out.push(s);
    }
    Ok(out)
}

fn decode_loaded_migration<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<MigrationDef, MigrateOpError> {
    let entries = own_plain_keys(ctx, value, "LoadedMigration entry must be a plain object")?;
    let mut version: Option<u64> = None;
    let mut name: Option<String> = None;
    let mut up_sql: Option<String> = None;
    let mut down_sql: Option<String> = None;
    let mut checksum: Option<String> = None;
    let mut has_down: Option<bool> = None;
    let mut baseline = false;
    let mut format = MigrationFormat::Paired;
    let mut bound_driver: Option<Driver> = None;

    for (k, v) in entries {
        match k.as_str() {
            "version" => {
                version = Some(read_u64_range(
                    ctx,
                    &v,
                    1,
                    i64::MAX as u64,
                    "migration version must be an integer in 1..=i64::MAX",
                )?);
            }
            "name" => name = Some(read_string(ctx, &v, "migration name must be a string")?),
            "upSql" => up_sql = Some(read_migration_sql(ctx, &v, "upSql must be a string")?),
            "downSql" => {
                if !v.is_null() && !v.is_undefined() {
                    down_sql = Some(read_migration_sql(
                        ctx,
                        &v,
                        "downSql must be a string or null",
                    )?);
                }
            }
            "checksum" => {
                if !v.is_undefined() {
                    checksum = Some(read_string(ctx, &v, "checksum must be a string")?);
                }
            }
            "hasDown" => {
                if !v.is_undefined() {
                    has_down = Some(read_bool(&v, "hasDown must be a boolean")?);
                }
            }
            "baseline" => {
                if !v.is_undefined() {
                    baseline = read_bool(&v, "baseline must be a boolean")?;
                }
            }
            "format" => {
                if !v.is_undefined() {
                    let raw = read_string(ctx, &v, "format must be 'paired' or 'single'")?;
                    format = match raw.as_str() {
                        "paired" => MigrationFormat::Paired,
                        "single" => MigrationFormat::SingleFile,
                        _ => {
                            return Err(MigrateOpError::invalid_param(
                                "format must be 'paired' or 'single'",
                            ));
                        }
                    };
                }
            }
            "boundDriver" => {
                if !v.is_null() && !v.is_undefined() {
                    let raw = read_string(ctx, &v, "boundDriver must be a valid dialect or null")?;
                    bound_driver = Some(parse_driver_str(&raw)?);
                }
            }
            _ => {
                return Err(MigrateOpError::invalid_param(
                    "LoadedMigration contains an unknown property",
                ));
            }
        }
    }

    let version =
        version.ok_or_else(|| MigrateOpError::invalid_param("LoadedMigration requires version"))?;
    let name =
        name.ok_or_else(|| MigrateOpError::invalid_param("LoadedMigration requires name"))?;
    let up_sql =
        up_sql.ok_or_else(|| MigrateOpError::invalid_param("LoadedMigration requires upSql"))?;

    if let Some(hd) = has_down
        && hd != down_sql.is_some()
    {
        return Err(MigrateOpError::invalid_param(
            "LoadedMigration hasDown disagrees with downSql",
        ));
    }

    Ok(MigrationDef {
        version,
        name,
        up_sql,
        down_sql,
        checksum: checksum.unwrap_or_default(),
        baseline,
        format,
        bound_driver,
    })
}

enum DecodedSource {
    Dir(PathBuf),
    Loaded(Vec<MigrationDef>),
}

fn decode_source<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<DecodedSource, MigrateOpError> {
    if value.is_proxy() {
        return Err(MigrateOpError::invalid_param(
            "migrations must not be a Proxy",
        ));
    }
    if value.is_string() {
        let dir = read_string(ctx, value, "migrations directory must be a string")?;
        if dir.is_empty() || dir.contains('\0') {
            return Err(MigrateOpError::invalid_param(
                "migrations directory must be a non-empty string without NUL",
            ));
        }
        return Ok(DecodedSource::Dir(PathBuf::from(dir)));
    }
    if value.is_array() {
        let arr = value.clone().into_array().ok_or_else(|| {
            MigrateOpError::invalid_param("migrations must be a directory string or array")
        })?;
        let len = arr.len();
        if len > MAX_MIGRATION_FILES {
            return Err(MigrateOpError::invalid_param(
                "migrations array exceeds 1,024 entry limit",
            ));
        }
        let len_u32 = u32::try_from(len).map_err(|_| {
            MigrateOpError::invalid_param("migrations array exceeds 1,024 entry limit")
        })?;
        let mut defs = Vec::with_capacity(len);
        let mut total_bytes = 0usize;
        for idx in 0..len_u32 {
            let item = own_array_element(ctx, &arr, idx)?;
            let def = decode_loaded_migration(ctx, &item)?;
            let entry_bytes = def
                .up_sql
                .len()
                .checked_add(def.down_sql.as_ref().map_or(0, String::len))
                .ok_or_else(|| {
                    MigrateOpError::invalid_migration("migrations exceed 32 MiB aggregate limit")
                })?;
            total_bytes = total_bytes
                .checked_add(entry_bytes)
                .filter(|&n| n <= MAX_TOTAL_MIGRATION_BYTES)
                .ok_or_else(|| {
                    MigrateOpError::invalid_migration("migrations exceed 32 MiB aggregate limit")
                })?;
            defs.push(def);
        }
        return Ok(DecodedSource::Loaded(defs));
    }
    Err(MigrateOpError::invalid_param(
        "migrations must be a directory path string or LoadedMigration[]",
    ))
}

fn decode_dir<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<PathBuf, MigrateOpError> {
    let dir = read_string(ctx, value, "migrations directory must be a string")?;
    if dir.is_empty() || dir.contains('\0') {
        return Err(MigrateOpError::invalid_param(
            "migrations directory must be a non-empty string without NUL",
        ));
    }
    Ok(PathBuf::from(dir))
}

fn decode_load_opts<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<LoadOptions, MigrateOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(LoadOptions::default());
    }
    let entries = own_plain_keys(ctx, value, "loadMigrations options must be a plain object")?;
    let mut opts = LoadOptions::default();
    for (k, v) in entries {
        if v.is_undefined() {
            continue;
        }
        match k.as_str() {
            "bindings" => opts.bindings = decode_bindings(ctx, &v)?,
            "baselineVersion" => {
                if !v.is_null() {
                    opts.baseline_version = Some(read_u64_range(
                        ctx,
                        &v,
                        1,
                        i64::MAX as u64,
                        "baselineVersion must be an integer >= 1",
                    )?);
                }
            }
            "dialect" => {
                if !v.is_null() {
                    let s = read_string(ctx, &v, "dialect must be a string")?;
                    opts.dialect = Some(parse_driver_str(&s)?);
                }
            }
            _ => {
                return Err(MigrateOpError::invalid_param(
                    "loadMigrations options contains an unknown property",
                ));
            }
        }
    }
    Ok(opts)
}

fn apply_common_option_entry<'js>(
    ctx: &Ctx<'js>,
    opts: &mut MigrateOptions,
    key: &str,
    val: &Value<'js>,
) -> Result<bool, MigrateOpError> {
    match key {
        "table" => {
            opts.table = read_string(ctx, val, "table must be a string")?;
            Ok(true)
        }
        "schema" => {
            if !val.is_null() {
                opts.schema = Some(read_string(ctx, val, "schema must be a string")?);
            }
            Ok(true)
        }
        "module" => {
            opts.module = read_string(ctx, val, "module must be a string")?;
            Ok(true)
        }
        "lockTimeoutMs" => {
            opts.lock_timeout_ms = read_u64_range(
                ctx,
                val,
                1,
                i32::MAX as u64,
                "lockTimeoutMs must be an integer in 1..=i32::MAX",
            )?;
            Ok(true)
        }
        "managedObjects" => {
            opts.managed_objects = decode_managed_objects(ctx, val)?;
            Ok(true)
        }
        "bindings" => {
            opts.bindings = decode_bindings(ctx, val)?;
            Ok(true)
        }
        "baselineVersion" => {
            if !val.is_null() {
                opts.baseline_version = Some(read_u64_range(
                    ctx,
                    val,
                    1,
                    i64::MAX as u64,
                    "baselineVersion must be an integer >= 1",
                )?);
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn decode_migrate_opts<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<MigrateOptions, MigrateOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(MigrateOptions::default());
    }
    let entries = own_plain_keys(ctx, value, "migration options must be a plain object")?;
    let mut opts = MigrateOptions::default();
    for (k, v) in entries {
        if v.is_undefined() {
            continue;
        }
        if !apply_common_option_entry(ctx, &mut opts, &k, &v)? {
            return Err(MigrateOpError::invalid_param(
                "migration options contains an unknown property",
            ));
        }
    }
    Ok(opts)
}

fn decode_plan_opts<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<PlanOptions, MigrateOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(PlanOptions::default());
    }
    let entries = own_plain_keys(ctx, value, "plan options must be a plain object")?;
    let mut opts = PlanOptions::default();
    for (k, v) in entries {
        if v.is_undefined() {
            continue;
        }
        if apply_common_option_entry(ctx, &mut opts.common, &k, &v)? {
            continue;
        }
        match k.as_str() {
            "direction" => {
                let s = read_string(ctx, &v, "direction must be 'up' or 'down'")?;
                opts.direction = match s.as_str() {
                    "up" => PlanDirection::Up,
                    "down" => PlanDirection::Down,
                    _ => {
                        return Err(MigrateOpError::invalid_param(
                            "direction must be 'up' or 'down'",
                        ));
                    }
                };
            }
            "step" => {
                let s = read_u64_range(
                    ctx,
                    &v,
                    1,
                    MAX_MIGRATION_FILES as u64,
                    "step must be an integer >= 1",
                )?;
                opts.step = Some(s as usize);
            }
            "to" => {
                opts.to = Some(read_u64_range(
                    ctx,
                    &v,
                    0,
                    i64::MAX as u64,
                    "to must be a non-negative integer version",
                )?);
            }
            _ => {
                return Err(MigrateOpError::invalid_param(
                    "plan options contains an unknown property",
                ));
            }
        }
    }
    Ok(opts)
}

fn decode_up_opts<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<UpOptions, MigrateOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(UpOptions::default());
    }
    let entries = own_plain_keys(ctx, value, "up options must be a plain object")?;
    let mut opts = UpOptions::default();
    for (k, v) in entries {
        if v.is_undefined() {
            continue;
        }
        if apply_common_option_entry(ctx, &mut opts.common, &k, &v)? {
            continue;
        }
        match k.as_str() {
            "step" => {
                let s = read_u64_range(
                    ctx,
                    &v,
                    1,
                    MAX_MIGRATION_FILES as u64,
                    "step must be an integer >= 1",
                )?;
                opts.step = Some(s as usize);
            }
            "to" => {
                opts.to = Some(read_u64_range(
                    ctx,
                    &v,
                    1,
                    i64::MAX as u64,
                    "to must be an integer >= 1",
                )?);
            }
            _ => {
                return Err(MigrateOpError::invalid_param(
                    "up options contains an unknown property",
                ));
            }
        }
    }
    Ok(opts)
}

fn decode_down_opts<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<DownOptions, MigrateOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(DownOptions::default());
    }
    let entries = own_plain_keys(ctx, value, "down options must be a plain object")?;
    let mut opts = DownOptions::default();
    for (k, v) in entries {
        if v.is_undefined() {
            continue;
        }
        if apply_common_option_entry(ctx, &mut opts.common, &k, &v)? {
            continue;
        }
        match k.as_str() {
            "step" => {
                let s = read_u64_range(
                    ctx,
                    &v,
                    1,
                    MAX_MIGRATION_FILES as u64,
                    "step must be an integer >= 1",
                )?;
                opts.step = Some(s as usize);
            }
            "to" => {
                opts.to = Some(read_u64_range(
                    ctx,
                    &v,
                    0,
                    i64::MAX as u64,
                    "to must be a non-negative integer version",
                )?);
            }
            _ => {
                return Err(MigrateOpError::invalid_param(
                    "down options contains an unknown property",
                ));
            }
        }
    }
    Ok(opts)
}

struct DecodedReconcile {
    source: DecodedSource,
    outcome: ReconcileOutcome,
    common: MigrateOptions,
}

fn decode_reconcile_opts<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<DecodedReconcile, MigrateOpError> {
    let entries = own_plain_keys(ctx, value, "reconcile options must be a plain object")?;
    let mut source: Option<DecodedSource> = None;
    let mut outcome: Option<ReconcileOutcome> = None;
    let mut common = MigrateOptions::default();

    for (k, v) in entries {
        if v.is_undefined() {
            continue;
        }
        if apply_common_option_entry(ctx, &mut common, &k, &v)? {
            continue;
        }
        match k.as_str() {
            "migrations" => source = Some(decode_source(ctx, &v)?),
            "outcome" => {
                let s = read_string(ctx, &v, "outcome must be 'applied' or 'reverted'")?;
                outcome = Some(match s.as_str() {
                    "applied" => ReconcileOutcome::Applied,
                    "reverted" | "notApplied" => ReconcileOutcome::Reverted,
                    _ => {
                        return Err(MigrateOpError::invalid_param(
                            "outcome must be 'applied' or 'reverted'",
                        ));
                    }
                });
            }
            _ => {
                return Err(MigrateOpError::invalid_param(
                    "reconcile options contains an unknown property",
                ));
            }
        }
    }

    let source =
        source.ok_or_else(|| MigrateOpError::invalid_param("reconcile requires `migrations`"))?;
    let outcome =
        outcome.ok_or_else(|| MigrateOpError::invalid_param("reconcile requires `outcome`"))?;
    Ok(DecodedReconcile {
        source,
        outcome,
        common,
    })
}

enum DecodedBaseline {
    File(PathBuf),
    Loaded(MigrationDef),
}

struct DecodedFlatten {
    legacy: DecodedSource,
    legacy_max_version: Option<u64>,
    baseline: DecodedBaseline,
    common: MigrateOptions,
}

fn decode_flatten_opts<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<DecodedFlatten, MigrateOpError> {
    let entries = own_plain_keys(ctx, value, "flatten options must be a plain object")?;
    let mut legacy: Option<DecodedSource> = None;
    let mut legacy_max_version: Option<u64> = None;
    let mut baseline: Option<DecodedBaseline> = None;
    let mut common = MigrateOptions::default();

    for (k, v) in entries {
        if v.is_undefined() {
            continue;
        }
        if apply_common_option_entry(ctx, &mut common, &k, &v)? {
            continue;
        }
        match k.as_str() {
            "migrations" | "legacy" => {
                if legacy.is_some() {
                    return Err(MigrateOpError::invalid_param(
                        "cannot specify both `migrations` and `legacy`",
                    ));
                }
                legacy = Some(decode_source(ctx, &v)?);
            }
            "legacyMaxVersion" => {
                if !v.is_null() {
                    legacy_max_version = Some(read_u64_range(
                        ctx,
                        &v,
                        1,
                        i64::MAX as u64,
                        "legacyMaxVersion must be an integer >= 1",
                    )?);
                }
            }
            "baseline" => {
                if v.is_string() {
                    let s = read_string(ctx, &v, "baseline file path must be a string")?;
                    if s.is_empty() || s.contains('\0') {
                        return Err(MigrateOpError::invalid_param(
                            "baseline file path must be non-empty without NUL",
                        ));
                    }
                    baseline = Some(DecodedBaseline::File(PathBuf::from(s)));
                } else {
                    let def = decode_loaded_migration(ctx, &v)?;
                    baseline = Some(DecodedBaseline::Loaded(def));
                }
            }
            _ => {
                return Err(MigrateOpError::invalid_param(
                    "flatten options contains an unknown property",
                ));
            }
        }
    }

    let legacy = legacy.ok_or_else(|| {
        MigrateOpError::invalid_param("flatten requires `migrations` (or `legacy`)")
    })?;
    let baseline =
        baseline.ok_or_else(|| MigrateOpError::invalid_param("flatten requires `baseline`"))?;
    Ok(DecodedFlatten {
        legacy,
        legacy_max_version,
        baseline,
        common,
    })
}

enum ResolvedTarget {
    OpenDb(Arc<Db>),
    Config(DbConfig),
}

fn resolve_target(ctx: &Ctx<'_>, decoded: DecodedTarget) -> Result<ResolvedTarget, MigrateOpError> {
    match decoded {
        DecodedTarget::Handle(rid) => Ok(ResolvedTarget::OpenDb(get_db(ctx, rid)?)),
        DecodedTarget::Dsn(dsn) => {
            let cfg = parse_dsn(&dsn).map_err(|e| MigrateOpError::config(e.detail()))?;
            Ok(ResolvedTarget::Config(cfg))
        }
        DecodedTarget::Config(cfg) => Ok(ResolvedTarget::Config(cfg)),
    }
}

impl ResolvedTarget {
    fn driver(&self) -> Driver {
        match self {
            Self::OpenDb(db) => db.driver(),
            Self::Config(cfg) => cfg.driver(),
        }
    }

    fn as_migration_target(&self) -> MigrationTarget<'_> {
        match self {
            Self::OpenDb(db) => MigrationTarget::Db(db.as_ref()),
            Self::Config(cfg) => MigrationTarget::Config(cfg),
        }
    }
}

async fn prepare_migrations_nonblocking(
    source: DecodedSource,
    bindings: BTreeMap<String, String>,
    baseline_version: Option<u64>,
    driver: Option<Driver>,
) -> Result<PreparedMigrations, MigrateOpError> {
    let joined = tokio::task::spawn_blocking(move || match source {
        DecodedSource::Dir(dir) => prepare_migrations(
            MigrationSource::Dir(&dir),
            &bindings,
            baseline_version,
            driver,
        ),
        DecodedSource::Loaded(defs) => prepare_migrations(
            MigrationSource::Loaded(&defs),
            &bindings,
            baseline_version,
            driver,
        ),
    })
    .await;
    match joined {
        Ok(Ok(prepared)) => Ok(prepared),
        Ok(Err(err)) => Err(err.into()),
        Err(_) => Err(MigrateOpError::config("migration preparation task failed")),
    }
}

async fn prepare_flatten_inputs_nonblocking(
    baseline: DecodedBaseline,
    legacy: DecodedSource,
    legacy_max_version: Option<u64>,
    bindings: BTreeMap<String, String>,
    driver: Driver,
) -> Result<(PreparedMigrations, PreparedFlattenBaseline), MigrateOpError> {
    let joined = tokio::task::spawn_blocking(move || {
        let base_src = match &baseline {
            DecodedBaseline::File(path) => FlattenBaseline::File(path),
            DecodedBaseline::Loaded(def) => FlattenBaseline::Loaded(def),
        };
        let legacy_src = match &legacy {
            DecodedSource::Dir(dir) => MigrationSource::Dir(dir),
            DecodedSource::Loaded(defs) => MigrationSource::Loaded(defs),
        };
        prepare_flatten_inputs(legacy_src, legacy_max_version, base_src, &bindings, driver)
    })
    .await;
    match joined {
        Ok(Ok(pair)) => Ok(pair),
        Ok(Err(err)) => Err(err.into()),
        Err(_) => Err(MigrateOpError::config(
            "migration flatten preparation task failed",
        )),
    }
}

/// One prepared migration returned by `op_vael_db_migrate_prepare`
/// (mirrors the V8 op): bound + checksummed by the Rust loader, split
/// into executable batches for the JS custom-provider runner.
struct PreparedOutcomeItem {
    version: u64,
    name: String,
    checksum: String,
    has_down: bool,
    baseline: bool,
    up_sql: String,
    down_sql: Option<String>,
    up_batches: Vec<String>,
    down_batches: Vec<String>,
    up_statements: Vec<Vec<String>>,
    down_statements: Vec<Vec<String>>,
}

/// Splits one bound migration script into per-batch statement lists in
/// Rust so the JS custom-provider runner never parses SQL.
fn split_prepared_statements(
    sql: &str,
    driver: Driver,
) -> Result<Vec<Vec<String>>, vaeljs_dbapi::migrate::MigrateError> {
    let dialect = vaeljs_dbapi::Dialect::from(driver);
    split_migration_batches(sql, driver)?
        .iter()
        .map(|batch| split_migration_statements(dialect, batch))
        .collect()
}

enum MigrateOpOutcome {
    Unit,
    Loaded(Vec<MigrationDef>),
    Prepared {
        driver: Driver,
        binding_fingerprint: String,
        items: Vec<PreparedOutcomeItem>,
    },
    Status(MigrationStatus),
    Plan(MigrationPlan),
    Apply(MigrationApplyResult),
    Verify(MigrationVerifyResult),
    Err(MigrateOpError),
}

fn set_u64<'js>(ctx: &Ctx<'js>, object: &Object<'js>, name: &str, value: u64) -> QjsResult<()> {
    let val = u64_to_js(ctx, value)?;
    set(ctx, object, name, val)
}

fn set_migrate_failure<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    err: MigrateOpError,
) -> QjsResult<()> {
    set(ctx, object, "ok", Value::new_bool(ctx.clone(), false))?;
    set_string(ctx, object, "name", "DbError")?;
    set_string(ctx, object, "code", err.code)?;
    set_string(ctx, object, "message", err.message)?;
    if let Some(kind) = err.database_kind {
        set_string(ctx, object, "databaseKind", kind)?;
    }
    if let Some(reason) = err.reason {
        set_string(ctx, object, "reason", reason)?;
    }
    if let Some(constraint_kind) = err.constraint_kind {
        set_string(ctx, object, "constraintKind", constraint_kind)?;
    }
    Ok(())
}

impl MigrateOpOutcome {
    fn into_js_value<'js>(self, ctx: &Ctx<'js>) -> QjsResult<Value<'js>> {
        let obj = null_proto_response(ctx)?;
        match self {
            Self::Unit => {
                set(ctx, &obj, "ok", Value::new_bool(ctx.clone(), true))?;
            }
            Self::Loaded(defs) => {
                let arr = Array::new(ctx.clone())?;
                for (idx, d) in defs.into_iter().enumerate() {
                    let item = Object::new(ctx.clone())?;
                    set_u64(ctx, &item, "version", d.version)?;
                    set_string(ctx, &item, "name", &d.name)?;
                    set_string(ctx, &item, "checksum", &d.checksum)?;
                    set(
                        ctx,
                        &item,
                        "hasDown",
                        Value::new_bool(ctx.clone(), d.has_down()),
                    )?;
                    set(
                        ctx,
                        &item,
                        "baseline",
                        Value::new_bool(ctx.clone(), d.baseline),
                    )?;
                    set_string(
                        ctx,
                        &item,
                        "format",
                        match d.format {
                            MigrationFormat::Paired => "paired",
                            MigrationFormat::SingleFile => "single",
                        },
                    )?;
                    set_string(ctx, &item, "upSql", &d.up_sql)?;
                    match &d.down_sql {
                        Some(down) => set_string(ctx, &item, "downSql", down)?,
                        None => set(ctx, &item, "downSql", Value::new_null(ctx.clone()))?,
                    }
                    match d.bound_driver {
                        Some(drv) => set_string(ctx, &item, "boundDriver", driver_str(drv))?,
                        None => set(ctx, &item, "boundDriver", Value::new_null(ctx.clone()))?,
                    }
                    arr.set(idx, item)?;
                }
                set(ctx, &obj, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &obj, "value", arr.into_value())?;
            }
            Self::Prepared {
                driver,
                binding_fingerprint,
                items,
            } => {
                let val = Object::new(ctx.clone())?;
                set_string(ctx, &val, "driver", driver_str(driver))?;
                set_string(ctx, &val, "bindingFingerprint", &binding_fingerprint)?;
                let migrations_arr = Array::new(ctx.clone())?;
                for (idx, item) in items.into_iter().enumerate() {
                    let entry = Object::new(ctx.clone())?;
                    set_u64(ctx, &entry, "version", item.version)?;
                    set_string(ctx, &entry, "name", &item.name)?;
                    set_string(ctx, &entry, "checksum", &item.checksum)?;
                    set(
                        ctx,
                        &entry,
                        "hasDown",
                        Value::new_bool(ctx.clone(), item.has_down),
                    )?;
                    set(
                        ctx,
                        &entry,
                        "baseline",
                        Value::new_bool(ctx.clone(), item.baseline),
                    )?;
                    set_string(ctx, &entry, "upSql", &item.up_sql)?;
                    match &item.down_sql {
                        Some(down_sql) => set_string(ctx, &entry, "downSql", down_sql)?,
                        None => set(ctx, &entry, "downSql", Value::new_null(ctx.clone()))?,
                    }
                    let up_arr = Array::new(ctx.clone())?;
                    for (b_idx, b) in item.up_batches.into_iter().enumerate() {
                        up_arr.set(b_idx, b)?;
                    }
                    set(ctx, &entry, "upBatches", up_arr.into_value())?;
                    let down_arr = Array::new(ctx.clone())?;
                    for (b_idx, b) in item.down_batches.into_iter().enumerate() {
                        down_arr.set(b_idx, b)?;
                    }
                    set(ctx, &entry, "downBatches", down_arr.into_value())?;
                    for (field, statement_batches) in [
                        ("upStatements", item.up_statements),
                        ("downStatements", item.down_statements),
                    ] {
                        let batches_arr = Array::new(ctx.clone())?;
                        for (batch_idx, batch) in statement_batches.into_iter().enumerate() {
                            let statements_arr = Array::new(ctx.clone())?;
                            for (stmt_idx, statement) in batch.into_iter().enumerate() {
                                statements_arr.set(stmt_idx, statement)?;
                            }
                            batches_arr.set(batch_idx, statements_arr)?;
                        }
                        set(ctx, &entry, field, batches_arr.into_value())?;
                    }
                    migrations_arr.set(idx, entry)?;
                }
                set(ctx, &val, "migrations", migrations_arr.into_value())?;
                set(ctx, &obj, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &obj, "value", val.into_value())?;
            }
            Self::Status(st) => {
                let val = Object::new(ctx.clone())?;
                set_string(ctx, &val, "driver", driver_str(st.driver))?;
                set_string(ctx, &val, "module", &st.module)?;
                set_string(ctx, &val, "table", &st.table)?;
                set(
                    ctx,
                    &val,
                    "initialized",
                    Value::new_bool(ctx.clone(), st.initialized),
                )?;
                set(
                    ctx,
                    &val,
                    "healthy",
                    Value::new_bool(ctx.clone(), st.healthy),
                )?;
                match st.current_version {
                    Some(v) => set_u64(ctx, &val, "currentVersion", v)?,
                    None => set(ctx, &val, "currentVersion", Value::new_null(ctx.clone()))?,
                }
                set_string(ctx, &val, "bindingFingerprint", &st.binding_fingerprint)?;

                let applied_arr = Array::new(ctx.clone())?;
                for (idx, a) in st.applied.into_iter().enumerate() {
                    let entry = Object::new(ctx.clone())?;
                    set_u64(ctx, &entry, "version", a.version)?;
                    match &a.name {
                        Some(n) => set_string(ctx, &entry, "name", n)?,
                        None => set(ctx, &entry, "name", Value::new_null(ctx.clone()))?,
                    }
                    set_string(ctx, &entry, "checksum", &a.checksum)?;
                    applied_arr.set(idx, entry)?;
                }
                set(ctx, &val, "applied", applied_arr.into_value())?;

                let pending_arr = Array::new(ctx.clone())?;
                for (idx, p) in st.pending.into_iter().enumerate() {
                    let entry = Object::new(ctx.clone())?;
                    set_u64(ctx, &entry, "version", p.version)?;
                    set_string(ctx, &entry, "name", &p.name)?;
                    set_string(ctx, &entry, "checksum", &p.checksum)?;
                    set(
                        ctx,
                        &entry,
                        "hasDown",
                        Value::new_bool(ctx.clone(), p.has_down),
                    )?;
                    set(
                        ctx,
                        &entry,
                        "baseline",
                        Value::new_bool(ctx.clone(), p.baseline),
                    )?;
                    pending_arr.set(idx, entry)?;
                }
                set(ctx, &val, "pending", pending_arr.into_value())?;

                match st.drift {
                    Some(d) => {
                        let d_obj = Object::new(ctx.clone())?;
                        set_string(ctx, &d_obj, "kind", d.kind)?;
                        set_string(ctx, &d_obj, "message", d.message)?;
                        set(ctx, &val, "drift", d_obj.into_value())?;
                    }
                    None => set(ctx, &val, "drift", Value::new_null(ctx.clone()))?,
                }

                match st.dirty {
                    Some(d) => {
                        let d_obj = Object::new(ctx.clone())?;
                        set_string(ctx, &d_obj, "direction", d.direction.as_str())?;
                        set_string(ctx, &d_obj, "stage", d.stage)?;
                        set_u64(ctx, &d_obj, "version", d.version)?;
                        set_string(ctx, &d_obj, "checksum", &d.checksum)?;
                        set(ctx, &val, "dirty", d_obj.into_value())?;
                    }
                    None => set(ctx, &val, "dirty", Value::new_null(ctx.clone()))?,
                }

                set(ctx, &obj, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &obj, "value", val.into_value())?;
            }
            Self::Plan(p) => {
                let val = Object::new(ctx.clone())?;
                set_string(ctx, &val, "driver", driver_str(p.driver))?;
                set_string(ctx, &val, "direction", p.direction.as_str())?;
                match p.current_version {
                    Some(v) => set_u64(ctx, &val, "currentVersion", v)?,
                    None => set(ctx, &val, "currentVersion", Value::new_null(ctx.clone()))?,
                }
                match p.target_version {
                    Some(v) => set_u64(ctx, &val, "targetVersion", v)?,
                    None => set(ctx, &val, "targetVersion", Value::new_null(ctx.clone()))?,
                }

                let steps_arr = Array::new(ctx.clone())?;
                for (idx, s) in p.steps.into_iter().enumerate() {
                    let step = Object::new(ctx.clone())?;
                    set_u64(ctx, &step, "version", s.version)?;
                    set_string(ctx, &step, "name", &s.name)?;
                    set_string(ctx, &step, "checksum", &s.checksum)?;
                    set_string(ctx, &step, "sql", &s.sql)?;
                    if let Some(batches) = s.batches {
                        let b_arr = Array::new(ctx.clone())?;
                        for (b_idx, b) in batches.into_iter().enumerate() {
                            b_arr.set(b_idx, b)?;
                        }
                        set(ctx, &step, "batches", b_arr.into_value())?;
                    }
                    steps_arr.set(idx, step)?;
                }
                set(ctx, &val, "steps", steps_arr.into_value())?;
                set(ctx, &obj, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &obj, "value", val.into_value())?;
            }
            Self::Apply(res) => {
                let val = Object::new(ctx.clone())?;
                set_string(ctx, &val, "driver", driver_str(res.driver))?;
                set_string(ctx, &val, "direction", res.direction.as_str())?;
                let applied_arr = Array::new(ctx.clone())?;
                for (idx, a) in res.applied.into_iter().enumerate() {
                    let entry = Object::new(ctx.clone())?;
                    set_u64(ctx, &entry, "version", a.version)?;
                    set_string(ctx, &entry, "name", &a.name)?;
                    set_string(ctx, &entry, "checksum", &a.checksum)?;
                    applied_arr.set(idx, entry)?;
                }
                set(ctx, &val, "applied", applied_arr.into_value())?;
                match res.current_version {
                    Some(v) => set_u64(ctx, &val, "currentVersion", v)?,
                    None => set(ctx, &val, "currentVersion", Value::new_null(ctx.clone()))?,
                }
                set_u64(ctx, &val, "appliedCount", res.applied_count as u64)?;
                set(ctx, &obj, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &obj, "value", val.into_value())?;
            }
            Self::Verify(v) => {
                let val = Object::new(ctx.clone())?;
                set(ctx, &val, "valid", Value::new_bool(ctx.clone(), v.valid))?;
                match v.driver {
                    Some(d) => set_string(ctx, &val, "driver", driver_str(d))?,
                    None => set(ctx, &val, "driver", Value::new_null(ctx.clone()))?,
                }
                set_u64(ctx, &val, "localCount", v.local_count as u64)?;
                set_u64(ctx, &val, "appliedCount", v.applied_count as u64)?;
                set_u64(ctx, &val, "pendingCount", v.pending_count as u64)?;
                set_string(ctx, &val, "bindingFingerprint", &v.binding_fingerprint)?;
                set(ctx, &obj, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &obj, "value", val.into_value())?;
            }
            Self::Err(err) => {
                set_migrate_failure(ctx, &obj, err)?;
            }
        }
        Ok(obj.into_value())
    }
}

fn immediate_err<'js>(ctx: &Ctx<'js>, err: MigrateOpError) -> QjsResult<Value<'js>> {
    let val = MigrateOpOutcome::Err(err).into_js_value(ctx)?;
    resolved_promise(ctx, val)
}

fn spawn_migrate_op<'js, F>(ctx: &Ctx<'js>, fut_fn: F) -> QjsResult<Value<'js>>
where
    F: std::future::Future<Output = MigrateOpOutcome> + Send + 'static,
{
    spawn_db_op(
        ctx,
        |_handle| fut_fn,
        |ctx, outcome| outcome.into_js_value(ctx),
    )
}

fn op_load<'js>(
    ctx: Ctx<'js>,
    dir: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let dir_val = dir.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let dir = match decode_dir(&ctx, &dir_val) {
        Ok(d) => d,
        Err(e) => return immediate_err(&ctx, e),
    };
    let opts = match decode_load_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    if migrate_host_file_denied(&ctx) {
        return immediate_err(&ctx, MigrateOpError::permission_denied());
    }
    spawn_migrate_op(&ctx, async move {
        let joined = tokio::task::spawn_blocking(move || load_migrations_dir(&dir, &opts)).await;
        match joined {
            Ok(Ok(defs)) => MigrateOpOutcome::Loaded(defs),
            Ok(Err(err)) => MigrateOpOutcome::Err(err.into()),
            Err(_) => MigrateOpOutcome::Err(MigrateOpError::config(
                "migration directory loading task failed",
            )),
        }
    })
}

/// Mirrors V8 `op_vael_db_migrate_prepare`: load, bind, hash, and
/// batch-split migrations for a fixed dialect for the JS
/// custom-provider migration runner.
fn op_prepare<'js>(
    ctx: Ctx<'js>,
    source: Opt<Value<'js>>,
    dialect: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let source_val = source
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let dialect_val = dialect
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let source = match decode_source(&ctx, &source_val) {
        Ok(s) => s,
        Err(e) => return immediate_err(&ctx, e),
    };
    if migrate_host_file_denied(&ctx) && matches!(source, DecodedSource::Dir(_)) {
        return immediate_err(&ctx, MigrateOpError::permission_denied());
    }
    let dialect_name = match read_js_string(
        &ctx,
        &dialect_val,
        DbErrorCode::InvalidParam,
        "dialect must be a string",
    ) {
        Ok(d) => d,
        Err(e) => return immediate_err(&ctx, e.into()),
    };
    let driver = match parse_driver_str(&dialect_name) {
        Ok(d) => d,
        Err(e) => return immediate_err(&ctx, e),
    };
    let load_opts = match decode_load_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    spawn_migrate_op(&ctx, async move {
        let prepared = match prepare_migrations_nonblocking(
            source,
            load_opts.bindings.clone(),
            load_opts.baseline_version,
            Some(driver),
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return MigrateOpOutcome::Err(e),
        };
        let mut items = Vec::with_capacity(prepared.items().len());
        for def in prepared.items() {
            let up_batches = match split_migration_batches(&def.up_sql, driver) {
                Ok(b) => b,
                Err(err) => return MigrateOpOutcome::Err(err.into()),
            };
            let down_batches = match &def.down_sql {
                Some(down_sql) => match split_migration_batches(down_sql, driver) {
                    Ok(b) => b,
                    Err(err) => return MigrateOpOutcome::Err(err.into()),
                },
                None => Vec::new(),
            };
            let up_statements = match split_prepared_statements(&def.up_sql, driver) {
                Ok(s) => s,
                Err(err) => return MigrateOpOutcome::Err(err.into()),
            };
            let down_statements = match &def.down_sql {
                Some(down_sql) => match split_prepared_statements(down_sql, driver) {
                    Ok(s) => s,
                    Err(err) => return MigrateOpOutcome::Err(err.into()),
                },
                None => Vec::new(),
            };
            items.push(PreparedOutcomeItem {
                version: def.version,
                name: def.name.clone(),
                checksum: def.checksum.clone(),
                has_down: def.has_down(),
                baseline: def.baseline,
                up_sql: def.up_sql.clone(),
                down_sql: def.down_sql.clone(),
                up_batches,
                down_batches,
                up_statements,
                down_statements,
            });
        }
        MigrateOpOutcome::Prepared {
            driver,
            binding_fingerprint: prepared.binding_fingerprint().to_owned(),
            items,
        }
    })
}

/// Mirrors V8 `op_vael_db_migrate_baseline`.
fn op_baseline<'js>(
    ctx: Ctx<'js>,
    path: Opt<Value<'js>>,
    dialect: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let path_val = path.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let dialect_val = dialect
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let path = match decode_dir(&ctx, &path_val) {
        Ok(p) => p,
        Err(e) => return immediate_err(&ctx, e),
    };
    let dialect_name = match read_js_string(
        &ctx,
        &dialect_val,
        DbErrorCode::InvalidParam,
        "dialect must be a string",
    ) {
        Ok(d) => d,
        Err(e) => return immediate_err(&ctx, e.into()),
    };
    let driver = match parse_driver_str(&dialect_name) {
        Ok(d) => d,
        Err(e) => return immediate_err(&ctx, e),
    };
    let load_opts = match decode_load_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    if migrate_host_file_denied(&ctx) {
        return immediate_err(&ctx, MigrateOpError::permission_denied());
    }
    spawn_migrate_op(&ctx, async move {
        let joined = tokio::task::spawn_blocking(move || {
            let def = load_single_baseline_file(&path)?;
            prepare_migrations(
                MigrationSource::Loaded(&[def]),
                &load_opts.bindings,
                None,
                Some(driver),
            )
        })
        .await;
        let prepared = match joined {
            Ok(Ok(p)) => p,
            Ok(Err(err)) => return MigrateOpOutcome::Err(err.into()),
            Err(_) => {
                return MigrateOpOutcome::Err(MigrateOpError::config(
                    "baseline migration preparation task failed",
                ));
            }
        };
        let mut items = Vec::with_capacity(prepared.items().len());
        for def in prepared.items() {
            let up_batches = match split_migration_batches(&def.up_sql, driver) {
                Ok(b) => b,
                Err(err) => return MigrateOpOutcome::Err(err.into()),
            };
            let up_statements = match split_prepared_statements(&def.up_sql, driver) {
                Ok(s) => s,
                Err(err) => return MigrateOpOutcome::Err(err.into()),
            };
            items.push(PreparedOutcomeItem {
                version: def.version,
                name: def.name.clone(),
                checksum: def.checksum.clone(),
                has_down: def.has_down(),
                baseline: true,
                up_sql: def.up_sql.clone(),
                down_sql: None,
                up_batches,
                down_batches: Vec::new(),
                up_statements,
                down_statements: Vec::new(),
            });
        }
        MigrateOpOutcome::Prepared {
            driver,
            binding_fingerprint: prepared.binding_fingerprint().to_owned(),
            items,
        }
    })
}

fn op_status<'js>(
    ctx: Ctx<'js>,
    target: Opt<Value<'js>>,
    source: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let target_val = target
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let source_val = source
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));

    let decoded_target = match decode_target(&ctx, &target_val) {
        Ok(t) => t,
        Err(e) => return immediate_err(&ctx, e),
    };
    let resolved = match resolve_target(&ctx, decoded_target) {
        Ok(r) => r,
        Err(e) => return immediate_err(&ctx, e),
    };
    let source = match decode_source(&ctx, &source_val) {
        Ok(s) => s,
        Err(e) => return immediate_err(&ctx, e),
    };
    let opts = match decode_migrate_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    spawn_migrate_op(&ctx, async move {
        let prepared = match prepare_migrations_nonblocking(
            source,
            opts.bindings.clone(),
            opts.baseline_version,
            Some(resolved.driver()),
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return MigrateOpOutcome::Err(e),
        };
        match status(
            resolved.as_migration_target(),
            MigrationSource::Prepared(&prepared),
            &opts,
        )
        .await
        {
            Ok(st) => MigrateOpOutcome::Status(st),
            Err(e) => MigrateOpOutcome::Err(e.into()),
        }
    })
}

fn op_plan<'js>(
    ctx: Ctx<'js>,
    target: Opt<Value<'js>>,
    source: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let target_val = target
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let source_val = source
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));

    let decoded_target = match decode_target(&ctx, &target_val) {
        Ok(t) => t,
        Err(e) => return immediate_err(&ctx, e),
    };
    let resolved = match resolve_target(&ctx, decoded_target) {
        Ok(r) => r,
        Err(e) => return immediate_err(&ctx, e),
    };
    let source = match decode_source(&ctx, &source_val) {
        Ok(s) => s,
        Err(e) => return immediate_err(&ctx, e),
    };
    let opts = match decode_plan_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    spawn_migrate_op(&ctx, async move {
        let prepared = match prepare_migrations_nonblocking(
            source,
            opts.common.bindings.clone(),
            opts.common.baseline_version,
            Some(resolved.driver()),
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return MigrateOpOutcome::Err(e),
        };
        match plan(
            resolved.as_migration_target(),
            MigrationSource::Prepared(&prepared),
            &opts,
        )
        .await
        {
            Ok(p) => MigrateOpOutcome::Plan(p),
            Err(e) => MigrateOpOutcome::Err(e.into()),
        }
    })
}

fn op_up<'js>(
    ctx: Ctx<'js>,
    target: Opt<Value<'js>>,
    source: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let target_val = target
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let source_val = source
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));

    let decoded_target = match decode_target(&ctx, &target_val) {
        Ok(t) => t,
        Err(e) => return immediate_err(&ctx, e),
    };
    let resolved = match resolve_target(&ctx, decoded_target) {
        Ok(r) => r,
        Err(e) => return immediate_err(&ctx, e),
    };
    let source = match decode_source(&ctx, &source_val) {
        Ok(s) => s,
        Err(e) => return immediate_err(&ctx, e),
    };
    let opts = match decode_up_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    spawn_migrate_op(&ctx, async move {
        let prepared = match prepare_migrations_nonblocking(
            source,
            opts.common.bindings.clone(),
            opts.common.baseline_version,
            Some(resolved.driver()),
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return MigrateOpOutcome::Err(e),
        };
        match up(
            resolved.as_migration_target(),
            MigrationSource::Prepared(&prepared),
            &opts,
        )
        .await
        {
            Ok(res) => MigrateOpOutcome::Apply(res),
            Err(e) => MigrateOpOutcome::Err(e.into()),
        }
    })
}

fn op_down<'js>(
    ctx: Ctx<'js>,
    target: Opt<Value<'js>>,
    source: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let target_val = target
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let source_val = source
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));

    let decoded_target = match decode_target(&ctx, &target_val) {
        Ok(t) => t,
        Err(e) => return immediate_err(&ctx, e),
    };
    let resolved = match resolve_target(&ctx, decoded_target) {
        Ok(r) => r,
        Err(e) => return immediate_err(&ctx, e),
    };
    let source = match decode_source(&ctx, &source_val) {
        Ok(s) => s,
        Err(e) => return immediate_err(&ctx, e),
    };
    let opts = match decode_down_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    spawn_migrate_op(&ctx, async move {
        let prepared = match prepare_migrations_nonblocking(
            source,
            opts.common.bindings.clone(),
            opts.common.baseline_version,
            Some(resolved.driver()),
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return MigrateOpOutcome::Err(e),
        };
        match down(
            resolved.as_migration_target(),
            MigrationSource::Prepared(&prepared),
            &opts,
        )
        .await
        {
            Ok(res) => MigrateOpOutcome::Apply(res),
            Err(e) => MigrateOpOutcome::Err(e.into()),
        }
    })
}

fn op_verify<'js>(
    ctx: Ctx<'js>,
    source: Opt<Value<'js>>,
    target: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let source_val = source
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let target_val = target
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));

    let source = match decode_source(&ctx, &source_val) {
        Ok(s) => s,
        Err(e) => return immediate_err(&ctx, e),
    };
    let decoded_target = match decode_optional_target(&ctx, &target_val) {
        Ok(t) => t,
        Err(e) => return immediate_err(&ctx, e),
    };
    let resolved = match decoded_target {
        Some(t) => match resolve_target(&ctx, t) {
            Ok(r) => Some(r),
            Err(e) => return immediate_err(&ctx, e),
        },
        None => None,
    };
    let opts = match decode_migrate_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    spawn_migrate_op(&ctx, async move {
        let prepared = match prepare_migrations_nonblocking(
            source,
            opts.bindings.clone(),
            opts.baseline_version,
            resolved.as_ref().map(ResolvedTarget::driver),
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return MigrateOpOutcome::Err(e),
        };
        match verify(
            MigrationSource::Prepared(&prepared),
            resolved.as_ref().map(ResolvedTarget::as_migration_target),
            &opts,
        )
        .await
        {
            Ok(res) => MigrateOpOutcome::Verify(res),
            Err(e) => MigrateOpOutcome::Err(e.into()),
        }
    })
}

fn op_reconcile<'js>(
    ctx: Ctx<'js>,
    target: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let target_val = target
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));

    let decoded_target = match decode_target(&ctx, &target_val) {
        Ok(t) => t,
        Err(e) => return immediate_err(&ctx, e),
    };
    let resolved = match resolve_target(&ctx, decoded_target) {
        Ok(r) => r,
        Err(e) => return immediate_err(&ctx, e),
    };
    let opts = match decode_reconcile_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    spawn_migrate_op(&ctx, async move {
        let driver = resolved.driver();
        if !matches!(driver, Driver::MySql | Driver::MariaDb) {
            return match reconcile(
                resolved.as_migration_target(),
                MigrationSource::Loaded(&[]),
                opts.outcome,
                &opts.common,
            )
            .await
            {
                Ok(()) => MigrateOpOutcome::Unit,
                Err(e) => MigrateOpOutcome::Err(e.into()),
            };
        }
        let prepared = match prepare_migrations_nonblocking(
            opts.source,
            opts.common.bindings.clone(),
            opts.common.baseline_version,
            Some(driver),
        )
        .await
        {
            Ok(p) => p,
            Err(e) => return MigrateOpOutcome::Err(e),
        };
        match reconcile(
            resolved.as_migration_target(),
            MigrationSource::Prepared(&prepared),
            opts.outcome,
            &opts.common,
        )
        .await
        {
            Ok(()) => MigrateOpOutcome::Unit,
            Err(e) => MigrateOpOutcome::Err(e.into()),
        }
    })
}

fn op_flatten<'js>(
    ctx: Ctx<'js>,
    target: Opt<Value<'js>>,
    opts: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let target_val = target
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let opts_val = opts.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));

    let decoded_target = match decode_target(&ctx, &target_val) {
        Ok(t) => t,
        Err(e) => return immediate_err(&ctx, e),
    };
    let resolved = match resolve_target(&ctx, decoded_target) {
        Ok(r) => r,
        Err(e) => return immediate_err(&ctx, e),
    };
    let opts = match decode_flatten_opts(&ctx, &opts_val) {
        Ok(o) => o,
        Err(e) => return immediate_err(&ctx, e),
    };
    if migrate_host_file_denied(&ctx)
        && (matches!(opts.baseline, DecodedBaseline::File(_))
            || matches!(opts.legacy, DecodedSource::Dir(_)))
    {
        return immediate_err(&ctx, MigrateOpError::permission_denied());
    }
    spawn_migrate_op(&ctx, async move {
        let driver = resolved.driver();
        if !matches!(driver, Driver::Sqlite | Driver::Postgres) {
            let placeholder_baseline = MigrationDef {
                version: 1,
                name: "baseline".to_owned(),
                up_sql: "SELECT 1;".to_owned(),
                down_sql: None,
                checksum: String::new(),
                baseline: true,
                format: MigrationFormat::Paired,
                bound_driver: None,
            };
            let flatten_opts = FlattenOptions {
                common: opts.common,
                legacy: MigrationSource::Loaded(&[]),
                legacy_max_version: opts.legacy_max_version,
                baseline: FlattenBaseline::Loaded(&placeholder_baseline),
            };
            return match flatten(resolved.as_migration_target(), flatten_opts).await {
                Ok(()) => MigrateOpOutcome::Unit,
                Err(e) => MigrateOpOutcome::Err(e.into()),
            };
        }
        let (prep_legacy, prep_baseline) = match prepare_flatten_inputs_nonblocking(
            opts.baseline,
            opts.legacy,
            opts.legacy_max_version,
            opts.common.bindings.clone(),
            driver,
        )
        .await
        {
            Ok(pair) => pair,
            Err(e) => return MigrateOpOutcome::Err(e),
        };
        let flatten_opts = FlattenOptions {
            common: opts.common,
            legacy: MigrationSource::Prepared(&prep_legacy),
            legacy_max_version: opts.legacy_max_version,
            baseline: FlattenBaseline::Prepared(&prep_baseline),
        };
        match flatten(resolved.as_migration_target(), flatten_opts).await {
            Ok(()) => MigrateOpOutcome::Unit,
            Err(e) => MigrateOpOutcome::Err(e.into()),
        }
    })
}

pub(super) fn register_ops<'js>(ctx: &Ctx<'js>, ops: &Object<'js>) -> QjsResult<()> {
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_load",
        Function::new(ctx.clone(), op_load)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_prepare",
        Function::new(ctx.clone(), op_prepare)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_baseline",
        Function::new(ctx.clone(), op_baseline)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_status",
        Function::new(ctx.clone(), op_status)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_plan",
        Function::new(ctx.clone(), op_plan)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_up",
        Function::new(ctx.clone(), op_up)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_down",
        Function::new(ctx.clone(), op_down)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_verify",
        Function::new(ctx.clone(), op_verify)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_reconcile",
        Function::new(ctx.clone(), op_reconcile)?,
    )?;
    crate::native::define_own_prop(
        ctx,
        ops,
        "op_vael_db_migrate_flatten",
        Function::new(ctx.clone(), op_flatten)?,
    )?;
    Ok(())
}
