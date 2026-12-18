//! V8 ops for `vael:linux/libsecret`, `vael:linux/keyring`,
//! `vael:linux/systemd`, and `vael:linux/mounts`.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::linux::keyring::{self, KeyEntry, KeyringScope};
use vaeljs_std::linux::libsecret::{self, LookupOptions, SecretEntry, SecretOptions};
use vaeljs_std::linux::mounts::{self, MountInfo};
use vaeljs_std::linux::systemd::{self, Scope, SystemctlOptions, UnitStatus, UnitSummary};
use vaeljs_std::linux::{LinuxError, LinuxErrorCode};
use zeroize::Zeroizing;

use super::{
    BindingError, JsInput, JsOutcome, MAX_SECRET_ARG_BYTES, MAX_STRING_ARG_BYTES, ParseV8Input,
    PlatformOsState, ToV8Payload, freeze_str_array, freeze_str_map, freeze_val, null_obj,
    parse_options_v8, read_int_range, read_str_with_code, read_uint8_array_with_code,
    run_blocking_gated, set_i64_num, set_opt_str, set_opt_u64_num, set_prop, set_str, set_u64_num,
    shield_then,
};

/// Reads a string with `VAEL_LINUX_*` codes so unpaired surrogates and
/// oversized inputs surface as `VAEL_LINUX_INVALID_INPUT` /
/// `VAEL_LINUX_LIMIT_EXCEEDED`, matching Lite.
fn read_linux_str_v8<'s>(
    scope: &v8::PinScope<'s, '_>,
    val: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<String, BindingError> {
    read_str_with_code(
        scope,
        val,
        type_msg,
        max_bytes,
        LinuxErrorCode::LimitExceeded.as_str(),
        LinuxErrorCode::InvalidInput.as_str(),
    )
}

/// Admission deadline computed at JS call time (BEFORE enqueue):
/// `None` uses `default_ms`, `Some(0)` applies the bounded 24-hour
/// ceiling, and explicit values are capped at the same ceiling so
/// `Instant` arithmetic can never overflow. Queueing counts
/// against this deadline.
fn call_deadline(timeout_ms: Option<u64>, default_ms: u64) -> std::time::Instant {
    const CEILING_MS: u64 = 86_400_000;
    let ms = match timeout_ms {
        None => default_ms.min(CEILING_MS),
        Some(0) => CEILING_MS,
        Some(ms) => ms.min(CEILING_MS),
    };
    std::time::Instant::now() + std::time::Duration::from_millis(ms)
}

/// Whole milliseconds remaining until `deadline` (rounded UP so a
/// sub-millisecond remainder never becomes an accidental `0`
/// "unbounded" downstream).
fn remaining_ms(deadline: std::time::Instant) -> u64 {
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    let ms = remaining.as_micros().div_ceil(1000);
    u64::try_from(ms).unwrap_or(u64::MAX)
}

/// Rewrites a caller timeout to the REMAINING budget at execution
/// start, so admission queueing counts against the caller's
/// timeout in the std layer too. `Some(0)` (unbounded in std) is
/// passed through unchanged. An EXPIRED budget is an error, never
/// rewritten to `0` (which backends treat as "infinite timeout").
///
/// # Errors
///
/// Returns [`LinuxError::Timeout`] when the deadline has already
/// passed at execution start.
fn apply_remaining_timeout(
    timeout_ms: &mut Option<u64>,
    deadline: std::time::Instant,
) -> Result<(), LinuxError> {
    if matches!(*timeout_ms, Some(0)) {
        return Ok(());
    }
    if std::time::Instant::now() >= deadline {
        return Err(LinuxError::Timeout(
            "timed out waiting for a Linux command slot",
        ));
    }
    let remaining = remaining_ms(deadline);
    if remaining == 0 {
        return Err(LinuxError::Timeout(
            "timed out waiting for a Linux command slot",
        ));
    }
    *timeout_ms = Some(remaining);
    Ok(())
}

/// Bounded Linux async runner (4 in-flight / 64 queued, deadline
/// across admission AND execution) — see `run_blocking_gated`.
async fn run_linux_gated<F, T, E>(
    state: Rc<RefCell<OpState>>,
    deadline: std::time::Instant,
    work: F,
) -> JsOutcome<T>
where
    F: FnOnce(std::time::Instant) -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<BindingError> + Send + 'static,
{
    run_blocking_gated(
        state,
        LinuxErrorCode::System.as_str(),
        LinuxErrorCode::Timeout.as_str(),
        LinuxErrorCode::LimitExceeded.as_str(),
        deadline,
        work,
    )
    .await
}

struct StrArg(String);
impl ParseV8Input for StrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_linux_str_v8(
            scope,
            val,
            "argument must be a string",
            MAX_STRING_ARG_BYTES,
        )
        .map(Self)
    }
}

struct OptStrArg(Option<String>);
impl ParseV8Input for OptStrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_undefined() || val.is_null() {
            Ok(Self(None))
        } else {
            read_linux_str_v8(
                scope,
                val,
                "argument must be a string",
                MAX_STRING_ARG_BYTES,
            )
            .map(Some)
            .map(Self)
        }
    }
}

struct SecretBytesArg(Zeroizing<Vec<u8>>);
impl ParseV8Input for SecretBytesArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_string() {
            let s = read_linux_str_v8(
                scope,
                val,
                "secret must be a string or Uint8Array",
                MAX_SECRET_ARG_BYTES,
            )?;
            return Ok(Self(Zeroizing::new(s.into_bytes())));
        }
        read_uint8_array_with_code(
            scope,
            val,
            "secret must be a string or Uint8Array",
            MAX_SECRET_ARG_BYTES,
            LinuxErrorCode::LimitExceeded.as_str(),
        )
        .map(|b| Self(Zeroizing::new(b)))
    }
}

struct LibsecretOptsArg(SecretOptions);
impl ParseV8Input for LibsecretOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut opts = SecretOptions::default();
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            &["label", "collection", "timeoutMs"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "label" => {
                        opts.label = Some(read_linux_str_v8(
                            scope,
                            v,
                            "label must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "collection" => {
                        opts.collection = Some(read_linux_str_v8(
                            scope,
                            v,
                            "collection must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "timeoutMs" => {
                        let n = read_int_range(
                            scope,
                            v,
                            0,
                            9_007_199_254_740_991,
                            "timeoutMs must be a number",
                            "timeoutMs must be a non-negative integer",
                        )?;
                        opts.timeout_ms = Some(u64::try_from(n).unwrap_or(0));
                    }
                    _ => return Err(BindingError::Type("unknown property in LibsecretOptions")),
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
    }
}

struct LookupOptsArg(LookupOptions);
impl ParseV8Input for LookupOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut opts = LookupOptions::default();
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            &["collection", "timeoutMs"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "collection" => {
                        opts.collection = Some(read_linux_str_v8(
                            scope,
                            v,
                            "collection must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "timeoutMs" => {
                        let n = read_int_range(
                            scope,
                            v,
                            0,
                            9_007_199_254_740_991,
                            "timeoutMs must be a number",
                            "timeoutMs must be a non-negative integer",
                        )?;
                        opts.timeout_ms = Some(u64::try_from(n).unwrap_or(0));
                    }
                    _ => {
                        return Err(BindingError::Type(
                            "unknown property in LibsecretLookupOptions",
                        ));
                    }
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
    }
}

struct SystemdOptsArg(SystemctlOptions);
impl ParseV8Input for SystemdOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut opts = SystemctlOptions::default();
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            &["timeoutMs"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "timeoutMs" => {
                        let n = read_int_range(
                            scope,
                            v,
                            0,
                            9_007_199_254_740_991,
                            "timeoutMs must be a number",
                            "timeoutMs must be a non-negative integer",
                        )?;
                        opts.timeout_ms = Some(u64::try_from(n).unwrap_or(0));
                    }
                    _ => return Err(BindingError::Type("unknown property in SystemctlOptions")),
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
    }
}

struct MountinfoArg(String);
impl ParseV8Input for MountinfoArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_str_with_code(
            scope,
            val,
            "mountinfo text must be a string",
            mounts::MAX_MOUNTINFO_BYTES,
            LinuxErrorCode::LimitExceeded.as_str(),
            LinuxErrorCode::InvalidInput.as_str(),
        )
        .map(Self)
    }
}

struct KeyringScopeArg(Result<KeyringScope, LinuxError>);
impl ParseV8Input for KeyringScopeArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let s = read_linux_str_v8(scope, val, "scope must be a string", 32)?;
        let parsed = match s.as_str() {
            "session" => Ok(KeyringScope::Session),
            "user" => Ok(KeyringScope::User),
            "process" => Ok(KeyringScope::Process),
            _ => Err(LinuxError::InvalidInput(
                "keyring scope must be 'session', 'user', or 'process'",
            )),
        };
        Ok(Self(parsed))
    }
}

struct SystemdScopeArg(Result<Scope, LinuxError>);
impl ParseV8Input for SystemdScopeArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let s = read_linux_str_v8(scope, val, "scope must be a string", 32)?;
        let parsed = match s.as_str() {
            "system" => Ok(Scope::System),
            "user" => Ok(Scope::User),
            _ => Err(LinuxError::InvalidInput(
                "systemd scope must be 'system' or 'user'",
            )),
        };
        Ok(Self(parsed))
    }
}

struct TimeoutU32Arg(u32);
impl ParseV8Input for TimeoutU32Arg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let n = read_int_range(
            scope,
            val,
            0,
            i64::from(u32::MAX),
            "timeoutSeconds must be a number",
            "timeoutSeconds must be a non-negative 32-bit integer",
        )?;
        Ok(Self(n as u32))
    }
}

impl ToV8Payload for Vec<SecretEntry> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|e| {
                let obj = null_obj(scope);
                set_str(scope, obj, "service", &e.service);
                set_str(scope, obj, "account", &e.account);
                set_opt_str(scope, obj, "label", e.label.as_deref());
                set_opt_u64_num(scope, obj, "created", e.created);
                set_opt_u64_num(scope, obj, "modified", e.modified);
                freeze_val(scope, obj)
            })
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

impl ToV8Payload for Vec<KeyEntry> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|k| {
                let obj = null_obj(scope);
                set_i64_num(scope, obj, "id", i64::from(k.id));
                set_str(scope, obj, "keyType", &k.key_type);
                set_u64_num(scope, obj, "uid", u64::from(k.uid));
                set_u64_num(scope, obj, "gid", u64::from(k.gid));
                set_u64_num(scope, obj, "permissions", u64::from(k.permissions));
                set_str(scope, obj, "description", &k.description);
                set_opt_str(scope, obj, "service", k.service.as_deref());
                set_opt_str(scope, obj, "account", k.account.as_deref());
                freeze_val(scope, obj)
            })
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

fn mount_info_to_v8<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    m: &MountInfo,
) -> v8::Local<'a, v8::Value> {
    let obj = null_obj(scope);
    set_u64_num(scope, obj, "mountId", m.mount_id);
    set_u64_num(scope, obj, "parentId", m.parent_id);
    set_u64_num(scope, obj, "major", u64::from(m.major));
    set_u64_num(scope, obj, "minor", u64::from(m.minor));
    set_str(scope, obj, "root", &m.root);
    set_str(scope, obj, "mountPoint", &m.mount_point);
    let opts = freeze_str_array(scope, &m.mount_options);
    set_prop(scope, obj, "mountOptions", opts);
    let opt_fields = freeze_str_array(scope, &m.optional_fields);
    set_prop(scope, obj, "optionalFields", opt_fields);
    set_str(scope, obj, "fsType", &m.fs_type);
    set_str(scope, obj, "source", &m.source);
    let super_opts = freeze_str_array(scope, &m.super_options);
    set_prop(scope, obj, "superOptions", super_opts);
    freeze_val(scope, obj)
}

impl ToV8Payload for Vec<MountInfo> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<_> = self.iter().map(|m| mount_info_to_v8(scope, m)).collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

impl ToV8Payload for Option<MountInfo> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            Some(m) => mount_info_to_v8(scope, &m),
            None => v8::null(scope).into(),
        })
    }
}

impl ToV8Payload for Vec<UnitSummary> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|u| {
                let obj = null_obj(scope);
                set_str(scope, obj, "unit", &u.unit);
                set_str(scope, obj, "load", &u.load);
                set_str(scope, obj, "active", &u.active);
                set_str(scope, obj, "sub", &u.sub);
                set_str(scope, obj, "description", &u.description);
                freeze_val(scope, obj)
            })
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

impl ToV8Payload for UnitStatus {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let obj = null_obj(scope);
        set_str(scope, obj, "id", &self.id);
        set_str(scope, obj, "loadState", &self.load_state);
        set_str(scope, obj, "activeState", &self.active_state);
        set_str(scope, obj, "subState", &self.sub_state);
        set_opt_str(scope, obj, "unitFileState", self.unit_file_state.as_deref());
        set_str(scope, obj, "description", &self.description);
        set_opt_u64_num(scope, obj, "mainPid", self.main_pid.map(u64::from));
        set_opt_str(scope, obj, "result", self.result.as_deref());
        let props = freeze_str_map(scope, &self.properties);
        set_prop(scope, obj, "properties", props);
        Ok(freeze_val(scope, obj))
    }
}

// ---------- vael:linux/libsecret ----------

#[op2(fast)]
fn op_vael_linux_libsecret_is_available() -> bool {
    libsecret::is_available()
}

#[op2(fast)]
fn op_vael_linux_libsecret_probe() -> bool {
    libsecret::probe()
}

#[op2]
async fn op_vael_linux_libsecret_probe_async(state: Rc<RefCell<OpState>>) -> JsOutcome<bool> {
    run_linux_gated(state, call_deadline(Some(10_000), 10_000), |deadline| {
        // The enqueue-time absolute deadline only (never a fresh 5s
        // probe timeout after admission consumed part of it).
        Ok::<bool, LinuxError>(libsecret::probe_with_deadline(deadline))
    })
    .await
}

#[op2]
fn op_vael_linux_libsecret_get_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(LookupOptsArg(o)) => o,
    };
    JsOutcome::from_res(libsecret::get_secret_with_options(&svc, &acct, Some(&opts)))
}

#[op2]
async fn op_vael_linux_libsecret_get_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(LookupOptsArg(o)) => o,
    };
    let linux_deadline = call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
    run_linux_gated(state, linux_deadline, move |deadline| {
        let mut opts = opts;
        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
        libsecret::get_secret_with_options(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_linux_libsecret_get_secret_string_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(LookupOptsArg(o)) => o,
    };
    JsOutcome::from_res(libsecret::get_secret_string_with_options(
        &svc,
        &acct,
        Some(&opts),
    ))
}

#[op2]
async fn op_vael_linux_libsecret_get_secret_string(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(LookupOptsArg(o)) => o,
    };
    let linux_deadline = call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
    run_linux_gated(state, linux_deadline, move |deadline| {
        let mut opts = opts;
        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
        libsecret::get_secret_string_with_options(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_linux_libsecret_save_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] secret: JsInput<SecretBytesArg>,
    #[scoped] options: JsInput<LibsecretOptsArg>,
) -> JsOutcome<()> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let sec = match secret.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SecretBytesArg(b)) => b,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(LibsecretOptsArg(o)) => o,
    };
    JsOutcome::from_res(libsecret::save_secret(&svc, &acct, &sec, Some(&opts)))
}

#[op2]
async fn op_vael_linux_libsecret_save_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] secret: JsInput<SecretBytesArg>,
    #[scoped] options: JsInput<LibsecretOptsArg>,
) -> JsOutcome<()> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let sec = match secret.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SecretBytesArg(b)) => b,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(LibsecretOptsArg(o)) => o,
    };
    let linux_deadline = call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
    run_linux_gated(state, linux_deadline, move |deadline| {
        let mut opts = opts;
        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
        libsecret::save_secret(&svc, &acct, &sec, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_linux_libsecret_remove_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<bool> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(LookupOptsArg(o)) => o,
    };
    JsOutcome::from_res(libsecret::remove_secret_with_options(
        &svc,
        &acct,
        Some(&opts),
    ))
}

#[op2]
async fn op_vael_linux_libsecret_remove_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<bool> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(LookupOptsArg(o)) => o,
    };
    let linux_deadline = call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
    run_linux_gated(state, linux_deadline, move |deadline| {
        let mut opts = opts;
        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
        libsecret::remove_secret_with_options(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_linux_libsecret_list_secrets_sync(
    #[scoped] service: JsInput<OptStrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<Vec<SecretEntry>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptStrArg(s)) => s,
    };
    match options.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(LookupOptsArg(opts)) => JsOutcome::from_res(libsecret::list_secrets_with_options(
            svc.as_deref(),
            Some(&opts),
        )),
    }
}

#[op2]
async fn op_vael_linux_libsecret_list_secrets(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<OptStrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<Vec<SecretEntry>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptStrArg(s)) => s,
    };
    match options.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(LookupOptsArg(opts)) => {
            let linux_deadline = call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
            run_linux_gated(state, linux_deadline, move |deadline| {
                let mut opts = opts;
                apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                libsecret::list_secrets_with_options(svc.as_deref(), Some(&opts))
            })
            .await
        }
    }
}

#[op2]
fn op_vael_linux_libsecret_list_accounts_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<Vec<String>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    match options.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(LookupOptsArg(opts)) => {
            JsOutcome::from_res(libsecret::list_accounts_with_options(&svc, Some(&opts)))
        }
    }
}

#[op2]
async fn op_vael_linux_libsecret_list_accounts(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] options: JsInput<LookupOptsArg>,
) -> JsOutcome<Vec<String>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    match options.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(LookupOptsArg(opts)) => {
            let linux_deadline = call_deadline(opts.timeout_ms, libsecret::DEFAULT_TIMEOUT_MS);
            run_linux_gated(state, linux_deadline, move |deadline| {
                let mut opts = opts;
                apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                libsecret::list_accounts_with_options(&svc, Some(&opts))
            })
            .await
        }
    }
}

// ---------- vael:linux/keyring ----------

#[op2(fast)]
fn op_vael_linux_keyring_is_available() -> bool {
    keyring::is_available()
}

#[op2]
fn op_vael_linux_keyring_get_secret_sync(
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(keyring::get_secret(sc, &svc, &acct))
}

#[op2]
async fn op_vael_linux_keyring_get_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    // Process-scope keys live on the calling thread's kernel
    // credentials (lazily materialized per-thread): run them HERE
    // on the isolate thread, never on a blocking worker, so async
    // and sync process-scope calls share one process keyring.
    if sc == KeyringScope::Process {
        return JsOutcome::from_res(keyring::get_secret(sc, &svc, &acct));
    }
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, move |_deadline| {
        keyring::get_secret(sc, &svc, &acct)
    })
    .await
}

#[op2]
fn op_vael_linux_keyring_get_secret_string_sync(
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(keyring::get_secret_string(sc, &svc, &acct))
}

#[op2]
async fn op_vael_linux_keyring_get_secret_string(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    if sc == KeyringScope::Process {
        return JsOutcome::from_res(keyring::get_secret_string(sc, &svc, &acct));
    }
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, move |_deadline| {
        keyring::get_secret_string(sc, &svc, &acct)
    })
    .await
}

#[op2]
fn op_vael_linux_keyring_save_secret_sync(
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] secret: JsInput<SecretBytesArg>,
) -> JsOutcome<()> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let sec = match secret.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SecretBytesArg(b)) => b,
    };
    JsOutcome::from_res(keyring::save_secret(sc, &svc, &acct, &sec))
}

#[op2]
async fn op_vael_linux_keyring_save_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] secret: JsInput<SecretBytesArg>,
) -> JsOutcome<()> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let sec = match secret.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SecretBytesArg(b)) => b,
    };
    if sc == KeyringScope::Process {
        return JsOutcome::from_res(keyring::save_secret(sc, &svc, &acct, &sec));
    }
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, move |_deadline| {
        keyring::save_secret(sc, &svc, &acct, &sec)
    })
    .await
}

#[op2]
fn op_vael_linux_keyring_remove_secret_sync(
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<bool> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(keyring::remove_secret(sc, &svc, &acct))
}

#[op2]
async fn op_vael_linux_keyring_remove_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<bool> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    if sc == KeyringScope::Process {
        return JsOutcome::from_res(keyring::remove_secret(sc, &svc, &acct));
    }
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, move |_deadline| {
        keyring::remove_secret(sc, &svc, &acct)
    })
    .await
}

#[op2]
fn op_vael_linux_keyring_list_keys_sync(
    #[scoped] scope: JsInput<KeyringScopeArg>,
) -> JsOutcome<Vec<KeyEntry>> {
    match scope.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(sc) => JsOutcome::from_res(keyring::list_keys(sc)),
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
async fn op_vael_linux_keyring_list_keys(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<KeyringScopeArg>,
) -> JsOutcome<Vec<KeyEntry>> {
    match scope.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(sc) => {
                if sc == KeyringScope::Process {
                    return JsOutcome::from_res(keyring::list_keys(sc));
                }
                let linux_deadline = call_deadline(None, 30_000);
                run_linux_gated(state, linux_deadline, move |_deadline| {
                    keyring::list_keys(sc)
                })
                .await
            }
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
fn op_vael_linux_keyring_set_timeout_sync(
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] timeout_seconds: JsInput<TimeoutU32Arg>,
) -> JsOutcome<()> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let secs = match timeout_seconds.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(TimeoutU32Arg(t)) => t,
    };
    JsOutcome::from_res(keyring::set_timeout(sc, &svc, &acct, secs))
}

#[op2]
async fn op_vael_linux_keyring_set_timeout(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<KeyringScopeArg>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] timeout_seconds: JsInput<TimeoutU32Arg>,
) -> JsOutcome<()> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let secs = match timeout_seconds.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(TimeoutU32Arg(t)) => t,
    };
    if sc == KeyringScope::Process {
        return JsOutcome::from_res(keyring::set_timeout(sc, &svc, &acct, secs));
    }
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, move |_deadline| {
        keyring::set_timeout(sc, &svc, &acct, secs)
    })
    .await
}

// ---------- vael:linux/mounts ----------

#[op2(fast)]
fn op_vael_linux_mounts_is_available() -> bool {
    mounts::is_available()
}

#[op2]
fn op_vael_linux_mounts_list_sync() -> JsOutcome<Vec<MountInfo>> {
    JsOutcome::from_res(mounts::list())
}

#[op2]
async fn op_vael_linux_mounts_list(state: Rc<RefCell<OpState>>) -> JsOutcome<Vec<MountInfo>> {
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, |_deadline| mounts::list()).await
}

#[op2]
fn op_vael_linux_mounts_find_mount_sync(
    #[scoped] path: JsInput<StrArg>,
) -> JsOutcome<Option<MountInfo>> {
    match path.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(p)) => JsOutcome::from_res(mounts::find_mount(&PathBuf::from(p))),
    }
}

#[op2]
async fn op_vael_linux_mounts_find_mount(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: JsInput<StrArg>,
) -> JsOutcome<Option<MountInfo>> {
    match path.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(p)) => {
            let pb = PathBuf::from(p);
            let linux_deadline = call_deadline(None, 30_000);
            run_linux_gated(state, linux_deadline, move |_deadline| {
                mounts::find_mount(&pb)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_linux_mounts_parse(#[scoped] text: JsInput<MountinfoArg>) -> JsOutcome<Vec<MountInfo>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(MountinfoArg(t)) => JsOutcome::from_res(mounts::parse_mountinfo(&t)),
    }
}

// ---------- vael:linux/systemd ----------

#[op2(fast)]
fn op_vael_linux_systemd_is_available() -> bool {
    systemd::is_available()
}

#[op2]
fn op_vael_linux_systemd_notify_sync(#[scoped] msg: JsInput<StrArg>) -> JsOutcome<bool> {
    match msg.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => JsOutcome::from_res(systemd::notify(&s)),
    }
}

#[op2]
async fn op_vael_linux_systemd_notify(
    state: Rc<RefCell<OpState>>,
    #[scoped] msg: JsInput<StrArg>,
) -> JsOutcome<bool> {
    match msg.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => {
            let linux_deadline = call_deadline(None, 30_000);
            run_linux_gated(state, linux_deadline, move |_deadline| systemd::notify(&s)).await
        }
    }
}

#[op2]
fn op_vael_linux_systemd_notify_raw_sync(#[scoped] msg: JsInput<StrArg>) -> JsOutcome<bool> {
    match msg.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => JsOutcome::from_res(systemd::notify_raw(&s)),
    }
}

#[op2]
async fn op_vael_linux_systemd_notify_raw(
    state: Rc<RefCell<OpState>>,
    #[scoped] msg: JsInput<StrArg>,
) -> JsOutcome<bool> {
    match msg.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => {
            let linux_deadline = call_deadline(None, 30_000);
            run_linux_gated(state, linux_deadline, move |_deadline| {
                systemd::notify_raw(&s)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_linux_systemd_ready_sync() -> JsOutcome<bool> {
    JsOutcome::from_res(systemd::ready())
}

#[op2]
async fn op_vael_linux_systemd_ready(state: Rc<RefCell<OpState>>) -> JsOutcome<bool> {
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, |_deadline| systemd::ready()).await
}

#[op2]
fn op_vael_linux_systemd_reloading_sync() -> JsOutcome<bool> {
    JsOutcome::from_res(systemd::reloading())
}

#[op2]
async fn op_vael_linux_systemd_reloading(state: Rc<RefCell<OpState>>) -> JsOutcome<bool> {
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, |_deadline| systemd::reloading()).await
}

#[op2]
fn op_vael_linux_systemd_stopping_sync() -> JsOutcome<bool> {
    JsOutcome::from_res(systemd::stopping())
}

#[op2]
async fn op_vael_linux_systemd_stopping(state: Rc<RefCell<OpState>>) -> JsOutcome<bool> {
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, |_deadline| systemd::stopping()).await
}

#[op2]
fn op_vael_linux_systemd_notify_status_sync(#[scoped] msg: JsInput<StrArg>) -> JsOutcome<bool> {
    match msg.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => JsOutcome::from_res(systemd::notify_status(&s)),
    }
}

#[op2]
async fn op_vael_linux_systemd_notify_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] msg: JsInput<StrArg>,
) -> JsOutcome<bool> {
    match msg.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(s)) => {
            let linux_deadline = call_deadline(None, 30_000);
            run_linux_gated(state, linux_deadline, move |_deadline| {
                systemd::notify_status(&s)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_linux_systemd_watchdog_sync() -> JsOutcome<bool> {
    JsOutcome::from_res(systemd::watchdog())
}

#[op2]
async fn op_vael_linux_systemd_watchdog(state: Rc<RefCell<OpState>>) -> JsOutcome<bool> {
    let linux_deadline = call_deadline(None, 30_000);
    run_linux_gated(state, linux_deadline, |_deadline| systemd::watchdog()).await
}

#[op2]
fn op_vael_linux_systemd_watchdog_usec() -> JsOutcome<Option<u64>> {
    JsOutcome::from_res(systemd::watchdog_usec())
}

#[op2]
fn op_vael_linux_systemd_list_sync(
    #[scoped] scope: JsInput<SystemdScopeArg>,
    #[scoped] options: JsInput<SystemdOptsArg>,
) -> JsOutcome<Vec<UnitSummary>> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    match options.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(SystemdOptsArg(opts)) => JsOutcome::from_res(systemd::list_with_options(sc, opts)),
    }
}

#[op2]
async fn op_vael_linux_systemd_list(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<SystemdScopeArg>,
    #[scoped] options: JsInput<SystemdOptsArg>,
) -> JsOutcome<Vec<UnitSummary>> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    match options.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(SystemdOptsArg(opts)) => {
            let linux_deadline =
                call_deadline(opts.timeout_ms, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
            run_linux_gated(state, linux_deadline, move |deadline| {
                let mut opts = opts;
                apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                systemd::list_with_options(sc, opts)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_linux_systemd_unit_status_sync(
    #[scoped] scope: JsInput<SystemdScopeArg>,
    #[scoped] unit: JsInput<StrArg>,
    #[scoped] options: JsInput<SystemdOptsArg>,
) -> JsOutcome<UnitStatus> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let u = match unit.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SystemdOptsArg(o)) => o,
    };
    JsOutcome::from_res(systemd::status_with_options(sc, &u, opts))
}

#[op2]
async fn op_vael_linux_systemd_unit_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<SystemdScopeArg>,
    #[scoped] unit: JsInput<StrArg>,
    #[scoped] options: JsInput<SystemdOptsArg>,
) -> JsOutcome<UnitStatus> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let u = match unit.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SystemdOptsArg(o)) => o,
    };
    let linux_deadline = call_deadline(opts.timeout_ms, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
    run_linux_gated(state, linux_deadline, move |deadline| {
        let mut opts = opts;
        apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
        systemd::status_with_options(sc, &u, opts)
    })
    .await
}

macro_rules! systemd_unit_bool_op {
    ($sync_name:ident, $async_name:ident, $func:path) => {
        #[op2]
        fn $sync_name(
            #[scoped] scope: JsInput<SystemdScopeArg>,
            #[scoped] unit: JsInput<StrArg>,
            #[scoped] options: JsInput<SystemdOptsArg>,
        ) -> JsOutcome<bool> {
            let sc = match scope.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(SystemdScopeArg(r)) => match r {
                    Ok(v) => v,
                    Err(e) => return JsOutcome(Err(e.into())),
                },
            };
            let u = match unit.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(StrArg(s)) => s,
            };
            let opts = match options.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(SystemdOptsArg(o)) => o,
            };
            JsOutcome::from_res($func(sc, &u, opts))
        }

        #[op2]
        async fn $async_name(
            state: Rc<RefCell<OpState>>,
            #[scoped] scope: JsInput<SystemdScopeArg>,
            #[scoped] unit: JsInput<StrArg>,
            #[scoped] options: JsInput<SystemdOptsArg>,
        ) -> JsOutcome<bool> {
            let sc = match scope.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(SystemdScopeArg(r)) => match r {
                    Ok(v) => v,
                    Err(e) => return JsOutcome(Err(e.into())),
                },
            };
            let u = match unit.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(StrArg(s)) => s,
            };
            let opts = match options.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(SystemdOptsArg(o)) => o,
            };
            let linux_deadline =
                call_deadline(opts.timeout_ms, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
            run_linux_gated(state, linux_deadline, move |deadline| {
                let mut opts = opts;
                apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                $func(sc, &u, opts)
            })
            .await
        }
    };
}

macro_rules! systemd_unit_void_op {
    ($sync_name:ident, $async_name:ident, $func:path) => {
        #[op2]
        fn $sync_name(
            #[scoped] scope: JsInput<SystemdScopeArg>,
            #[scoped] unit: JsInput<StrArg>,
            #[scoped] options: JsInput<SystemdOptsArg>,
        ) -> JsOutcome<()> {
            let sc = match scope.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(SystemdScopeArg(r)) => match r {
                    Ok(v) => v,
                    Err(e) => return JsOutcome(Err(e.into())),
                },
            };
            let u = match unit.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(StrArg(s)) => s,
            };
            let opts = match options.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(SystemdOptsArg(o)) => o,
            };
            JsOutcome::from_res($func(sc, &u, opts))
        }

        #[op2]
        async fn $async_name(
            state: Rc<RefCell<OpState>>,
            #[scoped] scope: JsInput<SystemdScopeArg>,
            #[scoped] unit: JsInput<StrArg>,
            #[scoped] options: JsInput<SystemdOptsArg>,
        ) -> JsOutcome<()> {
            let sc = match scope.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(SystemdScopeArg(r)) => match r {
                    Ok(v) => v,
                    Err(e) => return JsOutcome(Err(e.into())),
                },
            };
            let u = match unit.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(StrArg(s)) => s,
            };
            let opts = match options.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(SystemdOptsArg(o)) => o,
            };
            let linux_deadline =
                call_deadline(opts.timeout_ms, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
            run_linux_gated(state, linux_deadline, move |deadline| {
                let mut opts = opts;
                apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                $func(sc, &u, opts)
            })
            .await
        }
    };
}

systemd_unit_bool_op!(
    op_vael_linux_systemd_is_active_sync,
    op_vael_linux_systemd_is_active,
    systemd::is_active_with_options
);
systemd_unit_bool_op!(
    op_vael_linux_systemd_is_enabled_sync,
    op_vael_linux_systemd_is_enabled,
    systemd::is_enabled_with_options
);
systemd_unit_void_op!(
    op_vael_linux_systemd_start_sync,
    op_vael_linux_systemd_start,
    systemd::start_with_options
);
systemd_unit_void_op!(
    op_vael_linux_systemd_stop_sync,
    op_vael_linux_systemd_stop,
    systemd::stop_with_options
);
systemd_unit_void_op!(
    op_vael_linux_systemd_restart_sync,
    op_vael_linux_systemd_restart,
    systemd::restart_with_options
);
systemd_unit_void_op!(
    op_vael_linux_systemd_reload_sync,
    op_vael_linux_systemd_reload,
    systemd::reload_with_options
);
systemd_unit_void_op!(
    op_vael_linux_systemd_enable_sync,
    op_vael_linux_systemd_enable,
    systemd::enable_with_options
);
systemd_unit_void_op!(
    op_vael_linux_systemd_disable_sync,
    op_vael_linux_systemd_disable,
    systemd::disable_with_options
);

#[op2]
fn op_vael_linux_systemd_daemon_reload_sync(
    #[scoped] scope: JsInput<SystemdScopeArg>,
    #[scoped] options: JsInput<SystemdOptsArg>,
) -> JsOutcome<()> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    match options.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(SystemdOptsArg(opts)) => {
            JsOutcome::from_res(systemd::daemon_reload_with_options(sc, opts))
        }
    }
}

#[op2]
async fn op_vael_linux_systemd_daemon_reload(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<SystemdScopeArg>,
    #[scoped] options: JsInput<SystemdOptsArg>,
) -> JsOutcome<()> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    match options.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(SystemdOptsArg(opts)) => {
            let linux_deadline =
                call_deadline(opts.timeout_ms, systemd::DEFAULT_COMMAND_TIMEOUT_MS);
            run_linux_gated(state, linux_deadline, move |deadline| {
                let mut opts = opts;
                apply_remaining_timeout(&mut opts.timeout_ms, deadline)?;
                systemd::daemon_reload_with_options(sc, opts)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_linux_systemd_parse_show(#[scoped] text: JsInput<StrArg>) -> JsOutcome<UnitStatus> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(t)) => JsOutcome(Ok(systemd::parse_systemctl_show(&t))),
    }
}

#[op2]
fn op_vael_linux_systemd_parse_list(
    #[scoped] text: JsInput<StrArg>,
) -> JsOutcome<Vec<UnitSummary>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(t)) => JsOutcome(Ok(systemd::parse_systemctl_list(&t))),
    }
}

deno_core::extension!(
    vaeljs_linux,
    ops = [
        op_vael_linux_libsecret_is_available,
        op_vael_linux_libsecret_probe,
        op_vael_linux_libsecret_probe_async,
        op_vael_linux_libsecret_get_secret_sync,
        op_vael_linux_libsecret_get_secret,
        op_vael_linux_libsecret_get_secret_string_sync,
        op_vael_linux_libsecret_get_secret_string,
        op_vael_linux_libsecret_save_secret_sync,
        op_vael_linux_libsecret_save_secret,
        op_vael_linux_libsecret_remove_secret_sync,
        op_vael_linux_libsecret_remove_secret,
        op_vael_linux_libsecret_list_secrets_sync,
        op_vael_linux_libsecret_list_secrets,
        op_vael_linux_libsecret_list_accounts_sync,
        op_vael_linux_libsecret_list_accounts,
        op_vael_linux_keyring_is_available,
        op_vael_linux_keyring_get_secret_sync,
        op_vael_linux_keyring_get_secret,
        op_vael_linux_keyring_get_secret_string_sync,
        op_vael_linux_keyring_get_secret_string,
        op_vael_linux_keyring_save_secret_sync,
        op_vael_linux_keyring_save_secret,
        op_vael_linux_keyring_remove_secret_sync,
        op_vael_linux_keyring_remove_secret,
        op_vael_linux_keyring_list_keys_sync,
        op_vael_linux_keyring_list_keys,
        op_vael_linux_keyring_set_timeout_sync,
        op_vael_linux_keyring_set_timeout,
        op_vael_linux_mounts_is_available,
        op_vael_linux_mounts_list_sync,
        op_vael_linux_mounts_list,
        op_vael_linux_mounts_find_mount_sync,
        op_vael_linux_mounts_find_mount,
        op_vael_linux_mounts_parse,
        op_vael_linux_systemd_is_available,
        op_vael_linux_systemd_notify_sync,
        op_vael_linux_systemd_notify,
        op_vael_linux_systemd_notify_raw_sync,
        op_vael_linux_systemd_notify_raw,
        op_vael_linux_systemd_ready_sync,
        op_vael_linux_systemd_ready,
        op_vael_linux_systemd_reloading_sync,
        op_vael_linux_systemd_reloading,
        op_vael_linux_systemd_stopping_sync,
        op_vael_linux_systemd_stopping,
        op_vael_linux_systemd_notify_status_sync,
        op_vael_linux_systemd_notify_status,
        op_vael_linux_systemd_watchdog_sync,
        op_vael_linux_systemd_watchdog,
        op_vael_linux_systemd_watchdog_usec,
        op_vael_linux_systemd_list_sync,
        op_vael_linux_systemd_list,
        op_vael_linux_systemd_unit_status_sync,
        op_vael_linux_systemd_unit_status,
        op_vael_linux_systemd_is_active_sync,
        op_vael_linux_systemd_is_active,
        op_vael_linux_systemd_is_enabled_sync,
        op_vael_linux_systemd_is_enabled,
        op_vael_linux_systemd_start_sync,
        op_vael_linux_systemd_start,
        op_vael_linux_systemd_stop_sync,
        op_vael_linux_systemd_stop,
        op_vael_linux_systemd_restart_sync,
        op_vael_linux_systemd_restart,
        op_vael_linux_systemd_reload_sync,
        op_vael_linux_systemd_reload,
        op_vael_linux_systemd_enable_sync,
        op_vael_linux_systemd_enable,
        op_vael_linux_systemd_disable_sync,
        op_vael_linux_systemd_disable,
        op_vael_linux_systemd_daemon_reload_sync,
        op_vael_linux_systemd_daemon_reload,
        op_vael_linux_systemd_parse_show,
        op_vael_linux_systemd_parse_list,
    ],
    state = |state| {
        state.put(PlatformOsState::capture());
    },
    docs = "Linux host ops behind `vael:linux/libsecret`, `vael:linux/keyring`, `vael:linux/mounts`, and `vael:linux/systemd`."
);
