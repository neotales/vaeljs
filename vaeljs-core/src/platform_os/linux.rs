//! V8 ops for `vael:linux/libsecret`, `vael:linux/keyring`,
//! `vael:linux/systemd`, and `vael:linux/mounts`.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::linux::keyring::{self, KeyEntry, KeyringScope};
use vaeljs_std::linux::libsecret::{self, SecretEntry, SecretOptions};
use vaeljs_std::linux::mounts::{self, MountInfo};
use vaeljs_std::linux::systemd::{self, Scope, UnitStatus, UnitSummary};
use vaeljs_std::linux::{LinuxError, LinuxErrorCode};
use zeroize::Zeroizing;

use super::{
    BindingError, JsInput, JsOutcome, MAX_STRING_ARG_BYTES, OptStrArg, ParseV8Input,
    PlatformOsState, SecretBytesArg, StrArg, ToV8Payload, freeze_str_array, freeze_str_map,
    freeze_val, null_obj, parse_options_v8, read_int_range, read_str, run_blocking, set_i64_num,
    set_opt_str, set_opt_u64_num, set_prop, set_str, set_u64_num,
};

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
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "label" => {
                        opts.label = Some(read_str(
                            scope,
                            v,
                            "label must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "collection" => {
                        opts.collection = Some(read_str(
                            scope,
                            v,
                            "collection must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    _ => return Err(BindingError::Type("unknown property in LibsecretOptions")),
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
    }
}

struct KeyringScopeArg(Result<KeyringScope, LinuxError>);
impl ParseV8Input for KeyringScopeArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let s = read_str(scope, val, "scope must be a string", 32)?;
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
        let s = read_str(scope, val, "scope must be a string", 32)?;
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

#[op2]
fn op_vael_linux_libsecret_get_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(libsecret::get_secret(&svc, &acct))
}

#[op2]
async fn op_vael_linux_libsecret_get_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<Option<Zeroizing<Vec<u8>>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
        libsecret::get_secret(&svc, &acct)
    })
    .await
}

#[op2]
fn op_vael_linux_libsecret_get_secret_string_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(libsecret::get_secret_string(&svc, &acct))
}

#[op2]
async fn op_vael_linux_libsecret_get_secret_string(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<Option<Zeroizing<String>>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
        libsecret::get_secret_string(&svc, &acct)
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
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
        libsecret::save_secret(&svc, &acct, &sec, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_linux_libsecret_remove_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<bool> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(libsecret::remove_secret(&svc, &acct))
}

#[op2]
async fn op_vael_linux_libsecret_remove_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
) -> JsOutcome<bool> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let acct = match account.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
        libsecret::remove_secret(&svc, &acct)
    })
    .await
}

#[op2]
fn op_vael_linux_libsecret_list_secrets_sync(
    #[scoped] service: JsInput<OptStrArg>,
) -> JsOutcome<Vec<SecretEntry>> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(OptStrArg(svc)) => JsOutcome::from_res(libsecret::list_secrets(svc.as_deref())),
    }
}

#[op2]
async fn op_vael_linux_libsecret_list_secrets(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<OptStrArg>,
) -> JsOutcome<Vec<SecretEntry>> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(OptStrArg(svc)) => {
            run_blocking(state, LinuxErrorCode::System.as_str(), move || {
                libsecret::list_secrets(svc.as_deref())
            })
            .await
        }
    }
}

#[op2]
fn op_vael_linux_libsecret_list_accounts_sync(
    #[scoped] service: JsInput<StrArg>,
) -> JsOutcome<Vec<String>> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(svc)) => JsOutcome::from_res(libsecret::list_accounts(&svc)),
    }
}

#[op2]
async fn op_vael_linux_libsecret_list_accounts(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
) -> JsOutcome<Vec<String>> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(svc)) => {
            run_blocking(state, LinuxErrorCode::System.as_str(), move || {
                libsecret::list_accounts(&svc)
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
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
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
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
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
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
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
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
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
                run_blocking(state, LinuxErrorCode::System.as_str(), move || {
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
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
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
    run_blocking(state, LinuxErrorCode::System.as_str(), mounts::list).await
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
            run_blocking(state, LinuxErrorCode::System.as_str(), move || {
                mounts::find_mount(&pb)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_linux_mounts_parse(#[scoped] text: JsInput<StrArg>) -> JsOutcome<Vec<MountInfo>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(StrArg(t)) => JsOutcome::from_res(mounts::parse_mountinfo(&t)),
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
            run_blocking(state, LinuxErrorCode::System.as_str(), move || {
                systemd::notify(&s)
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
    run_blocking(state, LinuxErrorCode::System.as_str(), systemd::ready).await
}

#[op2]
fn op_vael_linux_systemd_reloading_sync() -> JsOutcome<bool> {
    JsOutcome::from_res(systemd::reloading())
}

#[op2]
async fn op_vael_linux_systemd_reloading(state: Rc<RefCell<OpState>>) -> JsOutcome<bool> {
    run_blocking(state, LinuxErrorCode::System.as_str(), systemd::reloading).await
}

#[op2]
fn op_vael_linux_systemd_stopping_sync() -> JsOutcome<bool> {
    JsOutcome::from_res(systemd::stopping())
}

#[op2]
async fn op_vael_linux_systemd_stopping(state: Rc<RefCell<OpState>>) -> JsOutcome<bool> {
    run_blocking(state, LinuxErrorCode::System.as_str(), systemd::stopping).await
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
            run_blocking(state, LinuxErrorCode::System.as_str(), move || {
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
    run_blocking(state, LinuxErrorCode::System.as_str(), systemd::watchdog).await
}

#[op2]
fn op_vael_linux_systemd_watchdog_usec() -> JsOutcome<Option<u64>> {
    JsOutcome::from_res(systemd::watchdog_usec())
}

#[op2]
fn op_vael_linux_systemd_list_sync(
    #[scoped] scope: JsInput<SystemdScopeArg>,
) -> JsOutcome<Vec<UnitSummary>> {
    match scope.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(sc) => JsOutcome::from_res(systemd::list(sc)),
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
async fn op_vael_linux_systemd_list(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<SystemdScopeArg>,
) -> JsOutcome<Vec<UnitSummary>> {
    match scope.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(sc) => {
                run_blocking(state, LinuxErrorCode::System.as_str(), move || {
                    systemd::list(sc)
                })
                .await
            }
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
fn op_vael_linux_systemd_unit_status_sync(
    #[scoped] scope: JsInput<SystemdScopeArg>,
    #[scoped] unit: JsInput<StrArg>,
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
    JsOutcome::from_res(systemd::unit_status(sc, &u))
}

#[op2]
async fn op_vael_linux_systemd_unit_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<SystemdScopeArg>,
    #[scoped] unit: JsInput<StrArg>,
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
    run_blocking(state, LinuxErrorCode::System.as_str(), move || {
        systemd::unit_status(sc, &u)
    })
    .await
}

macro_rules! systemd_unit_bool_op {
    ($sync_name:ident, $async_name:ident, $func:path) => {
        #[op2]
        fn $sync_name(
            #[scoped] scope: JsInput<SystemdScopeArg>,
            #[scoped] unit: JsInput<StrArg>,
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
            JsOutcome::from_res($func(sc, &u))
        }

        #[op2]
        async fn $async_name(
            state: Rc<RefCell<OpState>>,
            #[scoped] scope: JsInput<SystemdScopeArg>,
            #[scoped] unit: JsInput<StrArg>,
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
            run_blocking(state, LinuxErrorCode::System.as_str(), move || {
                $func(sc, &u)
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
            JsOutcome::from_res($func(sc, &u))
        }

        #[op2]
        async fn $async_name(
            state: Rc<RefCell<OpState>>,
            #[scoped] scope: JsInput<SystemdScopeArg>,
            #[scoped] unit: JsInput<StrArg>,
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
            run_blocking(state, LinuxErrorCode::System.as_str(), move || {
                $func(sc, &u)
            })
            .await
        }
    };
}

systemd_unit_bool_op!(
    op_vael_linux_systemd_is_active_sync,
    op_vael_linux_systemd_is_active,
    systemd::is_active
);
systemd_unit_bool_op!(
    op_vael_linux_systemd_is_enabled_sync,
    op_vael_linux_systemd_is_enabled,
    systemd::is_enabled
);
systemd_unit_void_op!(
    op_vael_linux_systemd_start_sync,
    op_vael_linux_systemd_start,
    systemd::start
);
systemd_unit_void_op!(
    op_vael_linux_systemd_stop_sync,
    op_vael_linux_systemd_stop,
    systemd::stop
);
systemd_unit_void_op!(
    op_vael_linux_systemd_restart_sync,
    op_vael_linux_systemd_restart,
    systemd::restart
);
systemd_unit_void_op!(
    op_vael_linux_systemd_reload_sync,
    op_vael_linux_systemd_reload,
    systemd::reload
);
systemd_unit_void_op!(
    op_vael_linux_systemd_enable_sync,
    op_vael_linux_systemd_enable,
    systemd::enable
);
systemd_unit_void_op!(
    op_vael_linux_systemd_disable_sync,
    op_vael_linux_systemd_disable,
    systemd::disable
);

#[op2]
fn op_vael_linux_systemd_daemon_reload_sync(
    #[scoped] scope: JsInput<SystemdScopeArg>,
) -> JsOutcome<()> {
    match scope.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(sc) => JsOutcome::from_res(systemd::daemon_reload(sc)),
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
async fn op_vael_linux_systemd_daemon_reload(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<SystemdScopeArg>,
) -> JsOutcome<()> {
    match scope.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(SystemdScopeArg(r)) => match r {
            Ok(sc) => {
                run_blocking(state, LinuxErrorCode::System.as_str(), move || {
                    systemd::daemon_reload(sc)
                })
                .await
            }
            Err(e) => JsOutcome(Err(e.into())),
        },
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
