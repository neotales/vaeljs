//! Async migration ops for `vael:db/migrate` on V8.
//!
//! Strictly decodes V8 inputs (rejecting proxies, accessor getters, prototype
//! properties, unknown option keys, and oversized collections) and delegates
//! all directory loading, DSN parsing, dialect identifier binding, and
//! multi-driver ledger operations to [`vaeljs_dbapi::migrate`].

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use deno_core::FromV8;
use deno_core::OpState;
use deno_core::ResourceId;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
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

use crate::db::{
    DbErrorCode, DbOpError, MAX_CONFIG_JSON_LEN, MAX_SAFE_INTEGER_F64, ZeroizeJson,
    constraint_kind_str, copy_v8_string, ensure_tokio_runtime, get_db, normalize_config_json,
    own_array_element, own_plain_entries, provider_kind_str, reason_str, response, set, set_string,
    u64_to_v8, v8_config_to_json, zeroize_json_value,
};

const MAX_BINDINGS: usize = 256;
const MAX_MANAGED_OBJECTS: usize = 1_024;

/// Migration directory/baseline host-file loading is not
/// permission-mediated: in checked mode (including missing permission
/// state) it fails closed with `VAEL_PERMISSION_DENIED`. Already-loaded
/// (in-memory) migration sources remain available.
fn migrate_host_file_denied(state: &Rc<RefCell<OpState>>) -> bool {
    !matches!(
        state
            .borrow()
            .try_borrow::<crate::perm_state::PermissionRuntimeState>(),
        Some(perm) if perm.is_unrestricted_fast_path()
    )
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
            reason: err.reason().map(reason_str),
            constraint_kind: err.constraint_kind().map(constraint_kind_str),
        }
    }
}

fn own_plain_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    err_msg: &'static str,
) -> Result<Vec<(String, v8::Local<'s, v8::Value>)>, MigrateOpError> {
    Ok(own_plain_entries(
        scope,
        value,
        DbErrorCode::InvalidParam,
        err_msg,
        &mut None,
    )?)
}

fn read_string<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    err_msg: &'static str,
) -> Result<String, MigrateOpError> {
    let Ok(s) = v8::Local::<v8::String>::try_from(value) else {
        return Err(MigrateOpError::invalid_param(err_msg));
    };
    Ok(copy_v8_string(
        scope,
        s,
        DbErrorCode::InvalidParam,
        err_msg,
    )?)
}

fn read_migration_sql<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    err_msg: &'static str,
) -> Result<String, MigrateOpError> {
    let Ok(s) = v8::Local::<v8::String>::try_from(value) else {
        return Err(MigrateOpError::invalid_param(err_msg));
    };
    if s.utf8_length(scope) > MAX_MIGRATION_FILE_BYTES {
        return Err(MigrateOpError::invalid_migration(
            "migration SQL exceeds 4 MiB limit",
        ));
    }
    Ok(copy_v8_string(
        scope,
        s,
        DbErrorCode::InvalidParam,
        err_msg,
    )?)
}

fn read_bool(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    err_msg: &'static str,
) -> Result<bool, MigrateOpError> {
    if !value.is_boolean() {
        return Err(MigrateOpError::invalid_param(err_msg));
    }
    Ok(value.boolean_value(scope))
}

fn read_u64_range(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    min: u64,
    max: u64,
    err_msg: &'static str,
) -> Result<u64, MigrateOpError> {
    if value.is_big_int() {
        let bi = v8::Local::<v8::BigInt>::try_from(value)
            .map_err(|_| MigrateOpError::invalid_param(err_msg))?;
        let (v, lossless) = bi.u64_value();
        if !lossless || v < min || v > max {
            return Err(MigrateOpError::invalid_param(err_msg));
        }
        return Ok(v);
    }
    if !value.is_number() {
        return Err(MigrateOpError::invalid_param(err_msg));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(MigrateOpError::invalid_param(err_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || !(0.0..=MAX_SAFE_INTEGER_F64).contains(&num) {
        return Err(MigrateOpError::invalid_param(err_msg));
    }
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
    Handle(ResourceId),
    Dsn(Zeroizing<String>),
    Config(DbConfig),
}

fn decode_target<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    value: v8::Local<'a, v8::Value>,
) -> Result<DecodedTarget, MigrateOpError> {
    let entries = own_plain_keys(scope, value, "target envelope must be a plain object")?;
    let mut kind: Option<String> = None;
    let mut id: Option<ResourceId> = None;
    let mut dsn: Option<Zeroizing<String>> = None;
    let mut cfg_val: Option<v8::Local<'_, v8::Value>> = None;

    for (k, v) in entries {
        match k.as_str() {
            "kind" => kind = Some(read_string(scope, v, "target kind must be a string")?),
            "id" => {
                let raw = read_u64_range(scope, v, 0, u32::MAX as u64, "invalid handle id")?;
                id = Some(raw as ResourceId);
            }
            "dsn" => {
                dsn = Some(Zeroizing::new(read_string(
                    scope,
                    v,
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
            let mut json = ZeroizeJson(v8_config_to_json(scope, v, 0)?);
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

struct MigrateTargetInput(Result<DecodedTarget, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateTargetInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(decode_target(scope, value)))
    }
}

struct MigrateOptionalTargetInput(Result<Option<DecodedTarget>, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateOptionalTargetInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() || value.is_null() {
            return Ok(Self(Ok(None)));
        }
        Ok(Self(decode_target(scope, value).map(Some)))
    }
}

fn decode_bindings<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    value: v8::Local<'a, v8::Value>,
) -> Result<BTreeMap<String, String>, MigrateOpError> {
    let entries = own_plain_keys(scope, value, "bindings must be a plain object")?;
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
        let val = read_string(scope, v, "binding target identifier must be a string")?;
        out.insert(k, val);
    }
    Ok(out)
}

fn decode_managed_objects(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Vec<String>, MigrateOpError> {
    if value.is_proxy() || !value.is_array() {
        return Err(MigrateOpError::invalid_param(
            "managedObjects must be an array of strings",
        ));
    }
    let arr = v8::Local::<v8::Array>::try_from(value)
        .map_err(|_| MigrateOpError::invalid_param("managedObjects must be an array of strings"))?;
    let len = arr.length();
    if len as usize > MAX_MANAGED_OBJECTS {
        return Err(MigrateOpError::invalid_param(
            "managedObjects exceeds 1,024 entry limit",
        ));
    }
    let mut out = Vec::with_capacity(len as usize);
    for idx in 0..len {
        let item = own_array_element(scope, arr, idx)?;
        let s = read_string(scope, item, "managedObjects entries must be strings")?;
        out.push(s);
    }
    Ok(out)
}

fn decode_loaded_migration<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    value: v8::Local<'a, v8::Value>,
) -> Result<MigrationDef, MigrateOpError> {
    let entries = own_plain_keys(scope, value, "LoadedMigration entry must be a plain object")?;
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
                    scope,
                    v,
                    1,
                    i64::MAX as u64,
                    "migration version must be an integer in 1..=i64::MAX",
                )?);
            }
            "name" => name = Some(read_string(scope, v, "migration name must be a string")?),
            "upSql" => up_sql = Some(read_migration_sql(scope, v, "upSql must be a string")?),
            "downSql" => {
                if !v.is_null() && !v.is_undefined() {
                    down_sql = Some(read_migration_sql(
                        scope,
                        v,
                        "downSql must be a string or null",
                    )?);
                }
            }
            "checksum" => {
                if !v.is_undefined() {
                    checksum = Some(read_string(scope, v, "checksum must be a string")?);
                }
            }
            "hasDown" => {
                if !v.is_undefined() {
                    has_down = Some(read_bool(scope, v, "hasDown must be a boolean")?);
                }
            }
            "baseline" => {
                if !v.is_undefined() {
                    baseline = read_bool(scope, v, "baseline must be a boolean")?;
                }
            }
            "format" => {
                if !v.is_undefined() {
                    let raw = read_string(scope, v, "format must be 'paired' or 'single'")?;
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
                    let raw = read_string(scope, v, "boundDriver must be a valid dialect or null")?;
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

fn decode_source<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    value: v8::Local<'a, v8::Value>,
) -> Result<DecodedSource, MigrateOpError> {
    if value.is_proxy() {
        return Err(MigrateOpError::invalid_param(
            "migrations must not be a Proxy",
        ));
    }
    if value.is_string() {
        let dir = read_string(scope, value, "migrations directory must be a string")?;
        if dir.is_empty() || dir.contains('\0') {
            return Err(MigrateOpError::invalid_param(
                "migrations directory must be a non-empty string without NUL",
            ));
        }
        return Ok(DecodedSource::Dir(PathBuf::from(dir)));
    }
    if value.is_array() {
        let arr = v8::Local::<v8::Array>::try_from(value).map_err(|_| {
            MigrateOpError::invalid_param("migrations must be a directory string or array")
        })?;
        let len = arr.length();
        if len as usize > MAX_MIGRATION_FILES {
            return Err(MigrateOpError::invalid_param(
                "migrations array exceeds 1,024 entry limit",
            ));
        }
        let mut defs = Vec::with_capacity(len as usize);
        let mut total_bytes = 0usize;
        for idx in 0..len {
            let item = own_array_element(scope, arr, idx)?;
            let def = decode_loaded_migration(scope, item)?;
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

struct MigrateDirInput(Result<PathBuf, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateDirInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        let res = (|| {
            let dir = read_string(scope, value, "migrations directory must be a string")?;
            if dir.is_empty() || dir.contains('\0') {
                return Err(MigrateOpError::invalid_param(
                    "migrations directory must be a non-empty string without NUL",
                ));
            }
            Ok(PathBuf::from(dir))
        })();
        Ok(Self(res))
    }
}

struct MigrateLoadOptsInput(Result<LoadOptions, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateLoadOptsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() || value.is_null() {
            return Ok(Self(Ok(LoadOptions::default())));
        }
        let res = (|| {
            let entries = own_plain_keys(
                scope,
                value,
                "loadMigrations options must be a plain object",
            )?;
            let mut opts = LoadOptions::default();
            for (k, v) in entries {
                if v.is_undefined() {
                    continue;
                }
                match k.as_str() {
                    "bindings" => opts.bindings = decode_bindings(scope, v)?,
                    "baselineVersion" => {
                        if !v.is_null() {
                            opts.baseline_version = Some(read_u64_range(
                                scope,
                                v,
                                1,
                                i64::MAX as u64,
                                "baselineVersion must be an integer >= 1",
                            )?);
                        }
                    }
                    "dialect" => {
                        if !v.is_null() {
                            let s = read_string(scope, v, "dialect must be a string")?;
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
        })();
        Ok(Self(res))
    }
}

/// Options accepted by `op_vael_db_migrate_prepare`: the binding map and
/// optional baseline version, decoded with the same strictness as
/// `loadMigrations` options.
struct MigratePrepareOptsInput(Result<(BTreeMap<String, String>, Option<u64>), MigrateOpError>);

impl<'a> FromV8<'a> for MigratePrepareOptsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() || value.is_null() {
            return Ok(Self(Ok((BTreeMap::new(), None))));
        }
        let res = (|| {
            let entries = own_plain_keys(scope, value, "prepare options must be a plain object")?;
            let mut bindings = BTreeMap::new();
            let mut baseline_version: Option<u64> = None;
            for (k, v) in entries {
                if v.is_undefined() {
                    continue;
                }
                match k.as_str() {
                    "bindings" => bindings = decode_bindings(scope, v)?,
                    "baselineVersion" => {
                        if !v.is_null() {
                            baseline_version = Some(read_u64_range(
                                scope,
                                v,
                                1,
                                i64::MAX as u64,
                                "baselineVersion must be an integer >= 1",
                            )?);
                        }
                    }
                    _ => {
                        return Err(MigrateOpError::invalid_param(
                            "prepare options contains an unknown property",
                        ));
                    }
                }
            }
            Ok((bindings, baseline_version))
        })();
        Ok(Self(res))
    }
}

/// Dialect string decoded for `op_vael_db_migrate_prepare`.
struct MigrateDialectInput(Result<String, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateDialectInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(read_string(scope, value, "dialect must be a string")))
    }
}

struct MigrateSourceInput(Result<DecodedSource, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateSourceInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(decode_source(scope, value)))
    }
}

fn apply_common_option_entry<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    opts: &mut MigrateOptions,
    key: &str,
    val: v8::Local<'a, v8::Value>,
) -> Result<bool, MigrateOpError> {
    match key {
        "table" => {
            opts.table = read_string(scope, val, "table must be a string")?;
            Ok(true)
        }
        "schema" => {
            if !val.is_null() {
                opts.schema = Some(read_string(scope, val, "schema must be a string")?);
            }
            Ok(true)
        }
        "module" => {
            opts.module = read_string(scope, val, "module must be a string")?;
            Ok(true)
        }
        "lockTimeoutMs" => {
            opts.lock_timeout_ms = read_u64_range(
                scope,
                val,
                1,
                i32::MAX as u64,
                "lockTimeoutMs must be an integer in 1..=i32::MAX",
            )?;
            Ok(true)
        }
        "managedObjects" => {
            opts.managed_objects = decode_managed_objects(scope, val)?;
            Ok(true)
        }
        "bindings" => {
            opts.bindings = decode_bindings(scope, val)?;
            Ok(true)
        }
        "baselineVersion" => {
            if !val.is_null() {
                opts.baseline_version = Some(read_u64_range(
                    scope,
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

struct MigrateOptsInput(Result<MigrateOptions, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateOptsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() || value.is_null() {
            return Ok(Self(Ok(MigrateOptions::default())));
        }
        let res = (|| {
            let entries = own_plain_keys(scope, value, "migration options must be a plain object")?;
            let mut opts = MigrateOptions::default();
            for (k, v) in entries {
                if v.is_undefined() {
                    continue;
                }
                if !apply_common_option_entry(scope, &mut opts, &k, v)? {
                    return Err(MigrateOpError::invalid_param(
                        "migration options contains an unknown property",
                    ));
                }
            }
            Ok(opts)
        })();
        Ok(Self(res))
    }
}

struct MigratePlanOptsInput(Result<PlanOptions, MigrateOpError>);

impl<'a> FromV8<'a> for MigratePlanOptsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() || value.is_null() {
            return Ok(Self(Ok(PlanOptions::default())));
        }
        let res = (|| {
            let entries = own_plain_keys(scope, value, "plan options must be a plain object")?;
            let mut opts = PlanOptions::default();
            for (k, v) in entries {
                if v.is_undefined() {
                    continue;
                }
                if apply_common_option_entry(scope, &mut opts.common, &k, v)? {
                    continue;
                }
                match k.as_str() {
                    "direction" => {
                        let s = read_string(scope, v, "direction must be 'up' or 'down'")?;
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
                            scope,
                            v,
                            1,
                            MAX_MIGRATION_FILES as u64,
                            "step must be an integer >= 1",
                        )?;
                        opts.step = Some(s as usize);
                    }
                    "to" => {
                        opts.to = Some(read_u64_range(
                            scope,
                            v,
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
        })();
        Ok(Self(res))
    }
}

struct MigrateUpOptsInput(Result<UpOptions, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateUpOptsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() || value.is_null() {
            return Ok(Self(Ok(UpOptions::default())));
        }
        let res = (|| {
            let entries = own_plain_keys(scope, value, "up options must be a plain object")?;
            let mut opts = UpOptions::default();
            for (k, v) in entries {
                if v.is_undefined() {
                    continue;
                }
                if apply_common_option_entry(scope, &mut opts.common, &k, v)? {
                    continue;
                }
                match k.as_str() {
                    "step" => {
                        let s = read_u64_range(
                            scope,
                            v,
                            1,
                            MAX_MIGRATION_FILES as u64,
                            "step must be an integer >= 1",
                        )?;
                        opts.step = Some(s as usize);
                    }
                    "to" => {
                        opts.to = Some(read_u64_range(
                            scope,
                            v,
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
        })();
        Ok(Self(res))
    }
}

struct MigrateDownOptsInput(Result<DownOptions, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateDownOptsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() || value.is_null() {
            return Ok(Self(Ok(DownOptions::default())));
        }
        let res = (|| {
            let entries = own_plain_keys(scope, value, "down options must be a plain object")?;
            let mut opts = DownOptions::default();
            for (k, v) in entries {
                if v.is_undefined() {
                    continue;
                }
                if apply_common_option_entry(scope, &mut opts.common, &k, v)? {
                    continue;
                }
                match k.as_str() {
                    "step" => {
                        let s = read_u64_range(
                            scope,
                            v,
                            1,
                            MAX_MIGRATION_FILES as u64,
                            "step must be an integer >= 1",
                        )?;
                        opts.step = Some(s as usize);
                    }
                    "to" => {
                        opts.to = Some(read_u64_range(
                            scope,
                            v,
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
        })();
        Ok(Self(res))
    }
}

struct DecodedReconcile {
    source: DecodedSource,
    outcome: ReconcileOutcome,
    common: MigrateOptions,
}

struct MigrateReconcileOptsInput(Result<DecodedReconcile, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateReconcileOptsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        let res = (|| {
            let entries = own_plain_keys(scope, value, "reconcile options must be a plain object")?;
            let mut source: Option<DecodedSource> = None;
            let mut outcome: Option<ReconcileOutcome> = None;
            let mut common = MigrateOptions::default();

            for (k, v) in entries {
                if v.is_undefined() {
                    continue;
                }
                if apply_common_option_entry(scope, &mut common, &k, v)? {
                    continue;
                }
                match k.as_str() {
                    "migrations" => source = Some(decode_source(scope, v)?),
                    "outcome" => {
                        let s = read_string(scope, v, "outcome must be 'applied' or 'reverted'")?;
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

            let source = source
                .ok_or_else(|| MigrateOpError::invalid_param("reconcile requires `migrations`"))?;
            let outcome = outcome
                .ok_or_else(|| MigrateOpError::invalid_param("reconcile requires `outcome`"))?;
            Ok(DecodedReconcile {
                source,
                outcome,
                common,
            })
        })();
        Ok(Self(res))
    }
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

struct MigrateFlattenOptsInput(Result<DecodedFlatten, MigrateOpError>);

impl<'a> FromV8<'a> for MigrateFlattenOptsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        let res = (|| {
            let entries = own_plain_keys(scope, value, "flatten options must be a plain object")?;
            let mut legacy: Option<DecodedSource> = None;
            let mut legacy_max_version: Option<u64> = None;
            let mut baseline: Option<DecodedBaseline> = None;
            let mut common = MigrateOptions::default();

            for (k, v) in entries {
                if v.is_undefined() {
                    continue;
                }
                if apply_common_option_entry(scope, &mut common, &k, v)? {
                    continue;
                }
                match k.as_str() {
                    "migrations" | "legacy" => {
                        if legacy.is_some() {
                            return Err(MigrateOpError::invalid_param(
                                "cannot specify both `migrations` and `legacy`",
                            ));
                        }
                        legacy = Some(decode_source(scope, v)?);
                    }
                    "legacyMaxVersion" => {
                        if !v.is_null() {
                            legacy_max_version = Some(read_u64_range(
                                scope,
                                v,
                                1,
                                i64::MAX as u64,
                                "legacyMaxVersion must be an integer >= 1",
                            )?);
                        }
                    }
                    "baseline" => {
                        if v.is_string() {
                            let s = read_string(scope, v, "baseline file path must be a string")?;
                            if s.is_empty() || s.contains('\0') {
                                return Err(MigrateOpError::invalid_param(
                                    "baseline file path must be non-empty without NUL",
                                ));
                            }
                            baseline = Some(DecodedBaseline::File(PathBuf::from(s)));
                        } else {
                            let def = decode_loaded_migration(scope, v)?;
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
            let baseline = baseline
                .ok_or_else(|| MigrateOpError::invalid_param("flatten requires `baseline`"))?;
            Ok(DecodedFlatten {
                legacy,
                legacy_max_version,
                baseline,
                common,
            })
        })();
        Ok(Self(res))
    }
}

enum ResolvedTarget {
    OpenDb(Arc<Db>),
    Config(DbConfig),
}

fn resolve_target(
    state: &Rc<RefCell<OpState>>,
    decoded: DecodedTarget,
) -> Result<ResolvedTarget, MigrateOpError> {
    match decoded {
        DecodedTarget::Handle(rid) => Ok(ResolvedTarget::OpenDb(get_db(state, rid)?)),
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

/// One prepared migration returned by `op_vael_db_migrate_prepare`:
/// bound + checksummed by the Rust loader, split into executable
/// batches the JS custom-provider migration runner can execute
/// through a vanilla-JS `Database` handle.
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

fn set_u64<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: u64,
) -> Result<(), JsErrorBox> {
    let val = u64_to_v8(scope, value);
    set(scope, object, name, val)
}

fn set_migrate_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    err: MigrateOpError,
) -> Result<(), JsErrorBox> {
    set(scope, object, "ok", v8::Boolean::new(scope, false).into())?;
    set_string(scope, object, "name", "DbError")?;
    set_string(scope, object, "code", err.code)?;
    set_string(scope, object, "message", err.message)?;
    if let Some(kind) = err.database_kind {
        set_string(scope, object, "databaseKind", kind)?;
    }
    if let Some(reason) = err.reason {
        set_string(scope, object, "reason", reason)?;
    }
    if let Some(constraint_kind) = err.constraint_kind {
        set_string(scope, object, "constraintKind", constraint_kind)?;
    }
    Ok(())
}

impl<'a> ToV8<'a> for MigrateOpOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let obj = response(scope);
        match self {
            Self::Unit => {
                set(scope, obj, "ok", v8::Boolean::new(scope, true).into())?;
            }
            Self::Loaded(defs) => {
                let mut js_items = Vec::with_capacity(defs.len());
                for d in defs {
                    let item = v8::Object::new(scope);
                    set_u64(scope, item, "version", d.version)?;
                    set_string(scope, item, "name", &d.name)?;
                    set_string(scope, item, "checksum", &d.checksum)?;
                    set(
                        scope,
                        item,
                        "hasDown",
                        v8::Boolean::new(scope, d.has_down()).into(),
                    )?;
                    set(
                        scope,
                        item,
                        "baseline",
                        v8::Boolean::new(scope, d.baseline).into(),
                    )?;
                    set_string(
                        scope,
                        item,
                        "format",
                        match d.format {
                            MigrationFormat::Paired => "paired",
                            MigrationFormat::SingleFile => "single",
                        },
                    )?;
                    set_string(scope, item, "upSql", &d.up_sql)?;
                    match &d.down_sql {
                        Some(down) => set_string(scope, item, "downSql", down)?,
                        None => set(scope, item, "downSql", v8::null(scope).into())?,
                    }
                    match d.bound_driver {
                        Some(drv) => set_string(scope, item, "boundDriver", driver_str(drv))?,
                        None => set(scope, item, "boundDriver", v8::null(scope).into())?,
                    }
                    js_items.push(item.into());
                }
                let arr = v8::Array::new_with_elements(scope, &js_items);
                set(scope, obj, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, obj, "value", arr.into())?;
            }
            Self::Prepared {
                driver,
                binding_fingerprint,
                items,
            } => {
                let val = v8::Object::new(scope);
                set_string(scope, val, "driver", driver_str(driver))?;
                set_string(scope, val, "bindingFingerprint", &binding_fingerprint)?;
                let mut items_js = Vec::with_capacity(items.len());
                for item in items {
                    let entry = v8::Object::new(scope);
                    set_u64(scope, entry, "version", item.version)?;
                    set_string(scope, entry, "name", &item.name)?;
                    set_string(scope, entry, "checksum", &item.checksum)?;
                    set(
                        scope,
                        entry,
                        "hasDown",
                        v8::Boolean::new(scope, item.has_down).into(),
                    )?;
                    set(
                        scope,
                        entry,
                        "baseline",
                        v8::Boolean::new(scope, item.baseline).into(),
                    )?;
                    set_string(scope, entry, "upSql", &item.up_sql)?;
                    match &item.down_sql {
                        Some(down_sql) => set_string(scope, entry, "downSql", down_sql)?,
                        None => set(scope, entry, "downSql", v8::null(scope).into())?,
                    }
                    for (field, batches) in [
                        ("upBatches", &item.up_batches),
                        ("downBatches", &item.down_batches),
                    ] {
                        let mut js_batches = Vec::with_capacity(batches.len());
                        let mut failed = false;
                        for b in batches {
                            match v8::String::new(scope, b) {
                                Some(b_str) => js_batches.push(b_str.into()),
                                None => {
                                    failed = true;
                                    break;
                                }
                            }
                        }
                        if failed {
                            set_migrate_failure(
                                scope,
                                obj,
                                MigrateOpError::invalid_migration(
                                    "prepared batch SQL could not be allocated in V8",
                                ),
                            )?;
                            return Ok(obj.into());
                        }
                        let batches_arr = v8::Array::new_with_elements(scope, &js_batches);
                        set(scope, entry, field, batches_arr.into())?;
                    }
                    for (field, statement_batches) in [
                        ("upStatements", &item.up_statements),
                        ("downStatements", &item.down_statements),
                    ] {
                        let mut js_batches = Vec::with_capacity(statement_batches.len());
                        let mut failed = false;
                        for batch in statement_batches {
                            let mut js_statements = Vec::with_capacity(batch.len());
                            for statement in batch {
                                match v8::String::new(scope, statement) {
                                    Some(s_str) => js_statements.push(s_str.into()),
                                    None => {
                                        failed = true;
                                        break;
                                    }
                                }
                            }
                            if failed {
                                break;
                            }
                            js_batches
                                .push(v8::Array::new_with_elements(scope, &js_statements).into());
                        }
                        if failed {
                            set_migrate_failure(
                                scope,
                                obj,
                                MigrateOpError::invalid_migration(
                                    "prepared statement SQL could not be allocated in V8",
                                ),
                            )?;
                            return Ok(obj.into());
                        }
                        let batches_arr = v8::Array::new_with_elements(scope, &js_batches);
                        set(scope, entry, field, batches_arr.into())?;
                    }
                    items_js.push(entry.into());
                }
                let items_arr = v8::Array::new_with_elements(scope, &items_js);
                set(scope, val, "migrations", items_arr.into())?;
                set(scope, obj, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, obj, "value", val.into())?;
            }
            Self::Status(st) => {
                let val = v8::Object::new(scope);
                set_string(scope, val, "driver", driver_str(st.driver))?;
                set_string(scope, val, "module", &st.module)?;
                set_string(scope, val, "table", &st.table)?;
                set(
                    scope,
                    val,
                    "initialized",
                    v8::Boolean::new(scope, st.initialized).into(),
                )?;
                set(
                    scope,
                    val,
                    "healthy",
                    v8::Boolean::new(scope, st.healthy).into(),
                )?;
                match st.current_version {
                    Some(v) => set_u64(scope, val, "currentVersion", v)?,
                    None => set(scope, val, "currentVersion", v8::null(scope).into())?,
                }
                set_string(scope, val, "bindingFingerprint", &st.binding_fingerprint)?;

                let mut applied_js = Vec::with_capacity(st.applied.len());
                for a in st.applied {
                    let entry = v8::Object::new(scope);
                    set_u64(scope, entry, "version", a.version)?;
                    match &a.name {
                        Some(n) => set_string(scope, entry, "name", n)?,
                        None => set(scope, entry, "name", v8::null(scope).into())?,
                    }
                    set_string(scope, entry, "checksum", &a.checksum)?;
                    applied_js.push(entry.into());
                }
                let applied_arr = v8::Array::new_with_elements(scope, &applied_js);
                set(scope, val, "applied", applied_arr.into())?;

                let mut pending_js = Vec::with_capacity(st.pending.len());
                for p in st.pending {
                    let entry = v8::Object::new(scope);
                    set_u64(scope, entry, "version", p.version)?;
                    set_string(scope, entry, "name", &p.name)?;
                    set_string(scope, entry, "checksum", &p.checksum)?;
                    set(
                        scope,
                        entry,
                        "hasDown",
                        v8::Boolean::new(scope, p.has_down).into(),
                    )?;
                    set(
                        scope,
                        entry,
                        "baseline",
                        v8::Boolean::new(scope, p.baseline).into(),
                    )?;
                    pending_js.push(entry.into());
                }
                let pending_arr = v8::Array::new_with_elements(scope, &pending_js);
                set(scope, val, "pending", pending_arr.into())?;

                match st.drift {
                    Some(d) => {
                        let d_obj = v8::Object::new(scope);
                        set_string(scope, d_obj, "kind", d.kind)?;
                        set_string(scope, d_obj, "message", d.message)?;
                        set(scope, val, "drift", d_obj.into())?;
                    }
                    None => set(scope, val, "drift", v8::null(scope).into())?,
                }

                match st.dirty {
                    Some(d) => {
                        let d_obj = v8::Object::new(scope);
                        set_string(scope, d_obj, "direction", d.direction.as_str())?;
                        set_string(scope, d_obj, "stage", d.stage)?;
                        set_u64(scope, d_obj, "version", d.version)?;
                        set_string(scope, d_obj, "checksum", &d.checksum)?;
                        set(scope, val, "dirty", d_obj.into())?;
                    }
                    None => set(scope, val, "dirty", v8::null(scope).into())?,
                }

                set(scope, obj, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, obj, "value", val.into())?;
            }
            Self::Plan(p) => {
                let val = v8::Object::new(scope);
                set_string(scope, val, "driver", driver_str(p.driver))?;
                set_string(scope, val, "direction", p.direction.as_str())?;
                match p.current_version {
                    Some(v) => set_u64(scope, val, "currentVersion", v)?,
                    None => set(scope, val, "currentVersion", v8::null(scope).into())?,
                }
                match p.target_version {
                    Some(v) => set_u64(scope, val, "targetVersion", v)?,
                    None => set(scope, val, "targetVersion", v8::null(scope).into())?,
                }

                let mut steps_js = Vec::with_capacity(p.steps.len());
                for s in p.steps {
                    let step = v8::Object::new(scope);
                    set_u64(scope, step, "version", s.version)?;
                    set_string(scope, step, "name", &s.name)?;
                    set_string(scope, step, "checksum", &s.checksum)?;
                    set_string(scope, step, "sql", &s.sql)?;
                    if let Some(batches) = s.batches {
                        let mut b_js = Vec::with_capacity(batches.len());
                        for b in batches {
                            let Some(b_str) = v8::String::new(scope, &b) else {
                                set_migrate_failure(
                                    scope,
                                    obj,
                                    MigrateOpError::invalid_migration(
                                        "planned batch SQL could not be allocated in V8",
                                    ),
                                )?;
                                return Ok(obj.into());
                            };
                            b_js.push(b_str.into());
                        }
                        let b_arr = v8::Array::new_with_elements(scope, &b_js);
                        set(scope, step, "batches", b_arr.into())?;
                    }
                    steps_js.push(step.into());
                }
                let steps_arr = v8::Array::new_with_elements(scope, &steps_js);
                set(scope, val, "steps", steps_arr.into())?;

                set(scope, obj, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, obj, "value", val.into())?;
            }
            Self::Apply(res) => {
                let val = v8::Object::new(scope);
                set_string(scope, val, "driver", driver_str(res.driver))?;
                set_string(scope, val, "direction", res.direction.as_str())?;
                let mut applied_js = Vec::with_capacity(res.applied.len());
                for a in res.applied {
                    let entry = v8::Object::new(scope);
                    set_u64(scope, entry, "version", a.version)?;
                    set_string(scope, entry, "name", &a.name)?;
                    set_string(scope, entry, "checksum", &a.checksum)?;
                    applied_js.push(entry.into());
                }
                let arr = v8::Array::new_with_elements(scope, &applied_js);
                set(scope, val, "applied", arr.into())?;
                match res.current_version {
                    Some(v) => set_u64(scope, val, "currentVersion", v)?,
                    None => set(scope, val, "currentVersion", v8::null(scope).into())?,
                }
                set_u64(scope, val, "appliedCount", res.applied_count as u64)?;
                set(scope, obj, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, obj, "value", val.into())?;
            }
            Self::Verify(v) => {
                let val = v8::Object::new(scope);
                set(scope, val, "valid", v8::Boolean::new(scope, v.valid).into())?;
                match v.driver {
                    Some(d) => set_string(scope, val, "driver", driver_str(d))?,
                    None => set(scope, val, "driver", v8::null(scope).into())?,
                }
                set_u64(scope, val, "localCount", v.local_count as u64)?;
                set_u64(scope, val, "appliedCount", v.applied_count as u64)?;
                set_u64(scope, val, "pendingCount", v.pending_count as u64)?;
                set_string(scope, val, "bindingFingerprint", &v.binding_fingerprint)?;
                set(scope, obj, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, obj, "value", val.into())?;
            }
            Self::Err(err) => {
                set_migrate_failure(scope, obj, err)?;
            }
        }
        Ok(obj.into())
    }
}

#[op2]
async fn op_vael_db_migrate_load(
    state: Rc<RefCell<OpState>>,
    #[scoped] dir: MigrateDirInput,
    #[scoped] opts: MigrateLoadOptsInput,
) -> MigrateOpOutcome {
    if migrate_host_file_denied(&state) {
        return MigrateOpOutcome::Err(MigrateOpError::permission_denied());
    }
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let dir = match dir.0 {
        Ok(d) => d,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let joined = tokio::task::spawn_blocking(move || load_migrations_dir(&dir, &opts)).await;
    match joined {
        Ok(Ok(defs)) => MigrateOpOutcome::Loaded(defs),
        Ok(Err(err)) => MigrateOpOutcome::Err(err.into()),
        Err(_) => MigrateOpOutcome::Err(MigrateOpError::config(
            "migration directory loading task failed",
        )),
    }
}

/// Loads, binds, hashes, and batch-splits migrations for a fixed
/// dialect and returns the structured prepared set. Used by the JS
/// migration runner for custom (vanilla-JS) database providers so the
/// deterministic Rust loader / binder / checksum / splitter stays the
/// single source of truth while ledger execution runs through the
/// custom `Database` handle in JS.
#[op2]
async fn op_vael_db_migrate_prepare(
    state: Rc<RefCell<OpState>>,
    #[scoped] source: MigrateSourceInput,
    #[scoped] dialect: MigrateDialectInput,
    #[scoped] opts: MigratePrepareOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let source = match source.0 {
        Ok(s) => s,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    if migrate_host_file_denied(&state) && matches!(source, DecodedSource::Dir(_)) {
        return MigrateOpOutcome::Err(MigrateOpError::permission_denied());
    }
    let dialect_name = match dialect.0 {
        Ok(d) => d,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let driver = match parse_driver_str(&dialect_name) {
        Ok(d) => d,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let (bindings, baseline_version) = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let prepared = match prepare_migrations_nonblocking(
        source,
        bindings,
        baseline_version,
        Some(driver),
    )
    .await
    {
        Ok(p) => p,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    // Batch splitting is pure CPU work on already-loaded strings; do it
    // inline after the blocking preparation task has joined.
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
}

/// Loads a single baseline migration file, binds/hashes it for
/// `dialect`, and returns it as a one-item prepared set. Used by the
/// JS custom-provider `flatten()` runner so baseline files keep the
/// exact Rust loader semantics (symlink/size/filename checks).
#[op2]
async fn op_vael_db_migrate_baseline(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: MigrateDirInput,
    #[scoped] dialect: MigrateDialectInput,
    #[scoped] opts: MigratePrepareOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    if migrate_host_file_denied(&state) {
        return MigrateOpOutcome::Err(MigrateOpError::permission_denied());
    }
    let path = match path.0 {
        Ok(p) => p,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let dialect_name = match dialect.0 {
        Ok(d) => d,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let driver = match parse_driver_str(&dialect_name) {
        Ok(d) => d,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let (bindings, _baseline_version) = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let joined = tokio::task::spawn_blocking(move || {
        let def = load_single_baseline_file(&path)?;
        prepare_migrations(
            MigrationSource::Loaded(&[def]),
            &bindings,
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
}

#[op2]
async fn op_vael_db_migrate_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] target: MigrateTargetInput,
    #[scoped] source: MigrateSourceInput,
    #[scoped] opts: MigrateOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let decoded_target = match target.0 {
        Ok(t) => t,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let resolved = match resolve_target(&state, decoded_target) {
        Ok(r) => r,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let source = match source.0 {
        Ok(s) => s,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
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
}

#[op2]
async fn op_vael_db_migrate_plan(
    state: Rc<RefCell<OpState>>,
    #[scoped] target: MigrateTargetInput,
    #[scoped] source: MigrateSourceInput,
    #[scoped] opts: MigratePlanOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let decoded_target = match target.0 {
        Ok(t) => t,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let resolved = match resolve_target(&state, decoded_target) {
        Ok(r) => r,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let source = match source.0 {
        Ok(s) => s,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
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
}

#[op2]
async fn op_vael_db_migrate_up(
    state: Rc<RefCell<OpState>>,
    #[scoped] target: MigrateTargetInput,
    #[scoped] source: MigrateSourceInput,
    #[scoped] opts: MigrateUpOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let decoded_target = match target.0 {
        Ok(t) => t,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let resolved = match resolve_target(&state, decoded_target) {
        Ok(r) => r,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let source = match source.0 {
        Ok(s) => s,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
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
}

#[op2]
async fn op_vael_db_migrate_down(
    state: Rc<RefCell<OpState>>,
    #[scoped] target: MigrateTargetInput,
    #[scoped] source: MigrateSourceInput,
    #[scoped] opts: MigrateDownOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let decoded_target = match target.0 {
        Ok(t) => t,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let resolved = match resolve_target(&state, decoded_target) {
        Ok(r) => r,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let source = match source.0 {
        Ok(s) => s,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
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
}

#[op2]
async fn op_vael_db_migrate_verify(
    state: Rc<RefCell<OpState>>,
    #[scoped] source: MigrateSourceInput,
    #[scoped] target: MigrateOptionalTargetInput,
    #[scoped] opts: MigrateOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let source = match source.0 {
        Ok(s) => s,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let decoded_target = match target.0 {
        Ok(t) => t,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let resolved = match decoded_target {
        Some(t) => match resolve_target(&state, t) {
            Ok(r) => Some(r),
            Err(e) => return MigrateOpOutcome::Err(e),
        },
        None => None,
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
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
}

#[op2]
async fn op_vael_db_migrate_reconcile(
    state: Rc<RefCell<OpState>>,
    #[scoped] target: MigrateTargetInput,
    #[scoped] opts: MigrateReconcileOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let decoded_target = match target.0 {
        Ok(t) => t,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let resolved = match resolve_target(&state, decoded_target) {
        Ok(r) => r,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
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
}

#[op2]
async fn op_vael_db_migrate_flatten(
    state: Rc<RefCell<OpState>>,
    #[scoped] target: MigrateTargetInput,
    #[scoped] opts: MigrateFlattenOptsInput,
) -> MigrateOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return MigrateOpOutcome::Err(err.into());
    }
    let decoded_target = match target.0 {
        Ok(t) => t,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let resolved = match resolve_target(&state, decoded_target) {
        Ok(r) => r,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(e) => return MigrateOpOutcome::Err(e),
    };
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
    if migrate_host_file_denied(&state)
        && (matches!(opts.baseline, DecodedBaseline::File(_))
            || matches!(opts.legacy, DecodedSource::Dir(_)))
    {
        return MigrateOpOutcome::Err(MigrateOpError::permission_denied());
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
}

deno_core::extension!(
    vaeljs_db_migrate,
    ops = [
        op_vael_db_migrate_load,
        op_vael_db_migrate_prepare,
        op_vael_db_migrate_baseline,
        op_vael_db_migrate_status,
        op_vael_db_migrate_plan,
        op_vael_db_migrate_up,
        op_vael_db_migrate_down,
        op_vael_db_migrate_verify,
        op_vael_db_migrate_reconcile,
        op_vael_db_migrate_flatten,
    ],
    docs = "Async SQL migration ops behind `Vael.getBuiltInModule(\"vael:db/migrate\")`."
);
