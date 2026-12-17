//! V8 ops for cross-platform facades `vael:os/keyring` and
//! `vael:os/service`.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;

use deno_core::{OpState, op2, v8};
use vaeljs_std::os_facades::keyring::{
    self, KeyringBackend, KeyringEntry, KeyringError, KeyringErrorCode, KeyringOptions,
};
use vaeljs_std::os_facades::service::{
    self, ServiceError, ServiceErrorCode, ServiceInfo, ServiceScope, ServiceState,
};
use zeroize::Zeroizing;

use super::{
    BindingError, JsInput, JsOutcome, MAX_STRING_ARG_BYTES, OptStrArg, ParseV8Input,
    PlatformOsState, SecretBytesArg, StrArg, ToV8Payload, freeze_val, null_obj, parse_options_v8,
    read_str, run_blocking, set_opt_bool, set_opt_str, set_opt_u64_num, set_str, shield_then,
};

struct KeyringOptsArg(Result<KeyringOptions, KeyringError>);
impl ParseV8Input for KeyringOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut opts = KeyringOptions::default();
        let mut invalid: Option<KeyringError> = None;
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            &["backend", "label", "comment", "accessGroup"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "backend" => {
                        let b = read_str(scope, v, "backend must be a string", 64)?;
                        match b.as_str() {
                            "auto" => opts.backend = KeyringBackend::Auto,
                            "libsecret" => opts.backend = KeyringBackend::Libsecret,
                            "linux-kernel" => opts.backend = KeyringBackend::LinuxKernel,
                            "darwin-keychain" => opts.backend = KeyringBackend::DarwinKeychain,
                            "win32-cred" => opts.backend = KeyringBackend::Win32Cred,
                            _ => {
                                invalid =
                                    Some(KeyringError::InvalidInput("unknown keyring backend"));
                            }
                        }
                    }
                    "label" => {
                        opts.label = Some(read_str(
                            scope,
                            v,
                            "label must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "comment" => {
                        opts.comment = Some(read_str(
                            scope,
                            v,
                            "comment must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "accessGroup" => {
                        opts.access_group = Some(read_str(
                            scope,
                            v,
                            "accessGroup must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    _ => return Err(BindingError::Type("unknown property in KeyringOptions")),
                }
                Ok(())
            },
        )?;
        if let Some(err) = invalid {
            Ok(Self(Err(err)))
        } else {
            Ok(Self(Ok(opts)))
        }
    }
}

fn parse_scope_str(s: &str) -> Result<ServiceScope, ServiceError> {
    match s {
        "system" => Ok(ServiceScope::System),
        "user" => Ok(ServiceScope::User),
        _ => Err(ServiceError::InvalidInput(
            "service scope must be 'system' or 'user'",
        )),
    }
}

struct ServiceScopeArg(Result<ServiceScope, ServiceError>);
impl ParseV8Input for ServiceScopeArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let s = read_str(scope, val, "scope must be a string", 32)?;
        Ok(Self(parse_scope_str(&s)))
    }
}

struct OptServiceScopeArg(Result<ServiceScope, ServiceError>);
impl ParseV8Input for OptServiceScopeArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_undefined() {
            Ok(Self(Ok(ServiceScope::System)))
        } else {
            let s = read_str(scope, val, "scope must be a string", 32)?;
            Ok(Self(parse_scope_str(&s)))
        }
    }
}

impl ToV8Payload for Vec<KeyringEntry> {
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
                freeze_val(scope, obj)
            })
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

fn service_state_str(state: ServiceState) -> &'static str {
    match state {
        ServiceState::Active => "active",
        ServiceState::Inactive => "inactive",
        ServiceState::Failed => "failed",
        ServiceState::Activating => "activating",
        ServiceState::Deactivating => "deactivating",
        ServiceState::Unknown => "unknown",
    }
}

fn service_info_to_v8<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    info: &ServiceInfo,
) -> v8::Local<'a, v8::Value> {
    let obj = null_obj(scope);
    set_str(scope, obj, "name", &info.name);
    set_opt_str(scope, obj, "description", info.description.as_deref());
    set_str(scope, obj, "state", service_state_str(info.state));
    set_opt_bool(scope, obj, "enabled", info.enabled);
    set_opt_u64_num(scope, obj, "pid", info.pid.map(u64::from));
    freeze_val(scope, obj)
}

impl ToV8Payload for Vec<ServiceInfo> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<_> = self.iter().map(|i| service_info_to_v8(scope, i)).collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

impl ToV8Payload for ServiceInfo {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(service_info_to_v8(scope, &self))
    }
}

// ---------- vael:os/keyring ----------

#[op2(fast)]
fn op_vael_os_keyring_is_available() -> bool {
    keyring::is_available()
}

/// Zeroes the exact byte range of a non-shared `Uint8Array` in the backing store.
///
/// Rejects non-`Uint8Array` values, `SharedArrayBuffer` views, detached buffers,
/// and resizable buffers. The write does not call JavaScript and does not read
/// `.constructor` or `.buffer`.
#[op2]
fn op_vael_os_keyring_wipe_secret(
    scope: &mut v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
) -> JsOutcome<()> {
    match crate::secret_wipe::wipe_uint8_array(scope, val) {
        Ok(()) => JsOutcome(Ok(())),
        Err(message) => JsOutcome(Err(BindingError::Type(message))),
    }
}

#[op2]
async fn op_vael_os_keyring_is_available_async(state: Rc<RefCell<OpState>>) -> JsOutcome<bool> {
    run_blocking(state, KeyringErrorCode::System.as_str(), || {
        Ok::<bool, vaeljs_std::os_facades::keyring::KeyringError>(keyring::is_available())
    })
    .await
}

#[op2]
fn op_vael_os_keyring_get_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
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
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    JsOutcome::from_res(keyring::get_secret(&svc, &acct, Some(&opts)))
}

#[op2]
async fn op_vael_os_keyring_get_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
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
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    run_blocking(state, KeyringErrorCode::System.as_str(), move || {
        keyring::get_secret(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_os_keyring_get_secret_string_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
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
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    JsOutcome::from_res(keyring::get_secret_string(&svc, &acct, Some(&opts)))
}

#[op2]
async fn op_vael_os_keyring_get_secret_string(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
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
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    run_blocking(state, KeyringErrorCode::System.as_str(), move || {
        keyring::get_secret_string(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_os_keyring_save_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] secret: JsInput<SecretBytesArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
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
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    JsOutcome::from_res(keyring::save_secret(&svc, &acct, &sec, Some(&opts)))
}

#[op2]
async fn op_vael_os_keyring_save_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] secret: JsInput<SecretBytesArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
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
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    run_blocking(state, KeyringErrorCode::System.as_str(), move || {
        keyring::save_secret(&svc, &acct, &sec, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_os_keyring_remove_secret_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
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
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    JsOutcome::from_res(keyring::remove_secret(&svc, &acct, Some(&opts)))
}

#[op2]
async fn op_vael_os_keyring_remove_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] account: JsInput<StrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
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
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    run_blocking(state, KeyringErrorCode::System.as_str(), move || {
        keyring::remove_secret(&svc, &acct, Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_os_keyring_list_secrets_sync(
    #[scoped] service: JsInput<OptStrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
) -> JsOutcome<Vec<KeyringEntry>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptStrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    JsOutcome::from_res(keyring::list_secrets(svc.as_deref(), Some(&opts)))
}

#[op2]
async fn op_vael_os_keyring_list_secrets(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<OptStrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
) -> JsOutcome<Vec<KeyringEntry>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(OptStrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    run_blocking(state, KeyringErrorCode::System.as_str(), move || {
        keyring::list_secrets(svc.as_deref(), Some(&opts))
    })
    .await
}

#[op2]
fn op_vael_os_keyring_list_accounts_sync(
    #[scoped] service: JsInput<StrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
) -> JsOutcome<Vec<String>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    JsOutcome::from_res(keyring::list_accounts(&svc, Some(&opts)))
}

#[op2]
async fn op_vael_os_keyring_list_accounts(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<StrArg>,
    #[scoped] options: JsInput<KeyringOptsArg>,
) -> JsOutcome<Vec<String>> {
    let svc = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    let opts = match options.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(KeyringOptsArg(r)) => match r {
            Ok(o) => o,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    run_blocking(state, KeyringErrorCode::System.as_str(), move || {
        keyring::list_accounts(&svc, Some(&opts))
    })
    .await
}

// ---------- vael:os/service ----------

#[op2(fast)]
fn op_vael_os_service_is_available() -> bool {
    service::is_available()
}

#[op2]
fn op_vael_os_service_list_sync(
    #[scoped] scope: JsInput<OptServiceScopeArg>,
) -> JsOutcome<Vec<ServiceInfo>> {
    match scope.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(OptServiceScopeArg(r)) => match r {
            Ok(sc) => JsOutcome::from_res(service::run_sync(move || service::list(sc))),
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
async fn op_vael_os_service_list(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<OptServiceScopeArg>,
) -> JsOutcome<Vec<ServiceInfo>> {
    match scope.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(OptServiceScopeArg(r)) => match r {
            Ok(sc) => {
                run_blocking(state, ServiceErrorCode::System.as_str(), move || {
                    service::list(sc)
                })
                .await
            }
            Err(e) => JsOutcome(Err(e.into())),
        },
    }
}

#[op2]
fn op_vael_os_service_status_sync(
    #[scoped] scope: JsInput<ServiceScopeArg>,
    #[scoped] name: JsInput<StrArg>,
) -> JsOutcome<ServiceInfo> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(ServiceScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let n = match name.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    JsOutcome::from_res(service::run_sync(move || service::status(sc, &n)))
}

#[op2]
async fn op_vael_os_service_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: JsInput<ServiceScopeArg>,
    #[scoped] name: JsInput<StrArg>,
) -> JsOutcome<ServiceInfo> {
    let sc = match scope.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(ServiceScopeArg(r)) => match r {
            Ok(v) => v,
            Err(e) => return JsOutcome(Err(e.into())),
        },
    };
    let n = match name.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(StrArg(s)) => s,
    };
    run_blocking(state, ServiceErrorCode::System.as_str(), move || {
        service::status(sc, &n)
    })
    .await
}

macro_rules! os_service_bool_op {
    ($sync_name:ident, $async_name:ident, $func:path) => {
        #[op2]
        fn $sync_name(
            #[scoped] scope: JsInput<ServiceScopeArg>,
            #[scoped] name: JsInput<StrArg>,
        ) -> JsOutcome<bool> {
            let sc = match scope.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(ServiceScopeArg(r)) => match r {
                    Ok(v) => v,
                    Err(e) => return JsOutcome(Err(e.into())),
                },
            };
            let n = match name.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(StrArg(s)) => s,
            };
            JsOutcome::from_res(service::run_sync(move || $func(sc, &n)))
        }

        #[op2]
        async fn $async_name(
            state: Rc<RefCell<OpState>>,
            #[scoped] scope: JsInput<ServiceScopeArg>,
            #[scoped] name: JsInput<StrArg>,
        ) -> JsOutcome<bool> {
            let sc = match scope.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(ServiceScopeArg(r)) => match r {
                    Ok(v) => v,
                    Err(e) => return JsOutcome(Err(e.into())),
                },
            };
            let n = match name.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(StrArg(s)) => s,
            };
            run_blocking(state, ServiceErrorCode::System.as_str(), move || {
                $func(sc, &n)
            })
            .await
        }
    };
}

macro_rules! os_service_void_op {
    ($sync_name:ident, $async_name:ident, $func:path) => {
        #[op2]
        fn $sync_name(
            #[scoped] scope: JsInput<ServiceScopeArg>,
            #[scoped] name: JsInput<StrArg>,
        ) -> JsOutcome<()> {
            let sc = match scope.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(ServiceScopeArg(r)) => match r {
                    Ok(v) => v,
                    Err(e) => return JsOutcome(Err(e.into())),
                },
            };
            let n = match name.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(StrArg(s)) => s,
            };
            JsOutcome::from_res(service::run_sync(move || $func(sc, &n)))
        }

        #[op2]
        async fn $async_name(
            state: Rc<RefCell<OpState>>,
            #[scoped] scope: JsInput<ServiceScopeArg>,
            #[scoped] name: JsInput<StrArg>,
        ) -> JsOutcome<()> {
            let sc = match scope.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(ServiceScopeArg(r)) => match r {
                    Ok(v) => v,
                    Err(e) => return JsOutcome(Err(e.into())),
                },
            };
            let n = match name.into_result() {
                Err(e) => return JsOutcome(Err(e)),
                Ok(StrArg(s)) => s,
            };
            run_blocking(state, ServiceErrorCode::System.as_str(), move || {
                $func(sc, &n)
            })
            .await
        }
    };
}

os_service_bool_op!(
    op_vael_os_service_is_active_sync,
    op_vael_os_service_is_active,
    service::is_active
);
os_service_bool_op!(
    op_vael_os_service_is_enabled_sync,
    op_vael_os_service_is_enabled,
    service::is_enabled
);
os_service_void_op!(
    op_vael_os_service_start_sync,
    op_vael_os_service_start,
    service::start
);
os_service_void_op!(
    op_vael_os_service_stop_sync,
    op_vael_os_service_stop,
    service::stop
);
os_service_void_op!(
    op_vael_os_service_restart_sync,
    op_vael_os_service_restart,
    service::restart
);
os_service_void_op!(
    op_vael_os_service_reload_sync,
    op_vael_os_service_reload,
    service::reload
);
os_service_void_op!(
    op_vael_os_service_enable_sync,
    op_vael_os_service_enable,
    service::enable
);
os_service_void_op!(
    op_vael_os_service_disable_sync,
    op_vael_os_service_disable,
    service::disable
);

deno_core::extension!(
    vaeljs_os_facades,
    ops = [
        op_vael_os_keyring_is_available,
        op_vael_os_keyring_is_available_async,
        op_vael_os_keyring_wipe_secret,
        op_vael_os_keyring_get_secret_sync,
        op_vael_os_keyring_get_secret,
        op_vael_os_keyring_get_secret_string_sync,
        op_vael_os_keyring_get_secret_string,
        op_vael_os_keyring_save_secret_sync,
        op_vael_os_keyring_save_secret,
        op_vael_os_keyring_remove_secret_sync,
        op_vael_os_keyring_remove_secret,
        op_vael_os_keyring_list_secrets_sync,
        op_vael_os_keyring_list_secrets,
        op_vael_os_keyring_list_accounts_sync,
        op_vael_os_keyring_list_accounts,
        op_vael_os_service_is_available,
        op_vael_os_service_list_sync,
        op_vael_os_service_list,
        op_vael_os_service_status_sync,
        op_vael_os_service_status,
        op_vael_os_service_is_active_sync,
        op_vael_os_service_is_active,
        op_vael_os_service_is_enabled_sync,
        op_vael_os_service_is_enabled,
        op_vael_os_service_start_sync,
        op_vael_os_service_start,
        op_vael_os_service_stop_sync,
        op_vael_os_service_stop,
        op_vael_os_service_restart_sync,
        op_vael_os_service_restart,
        op_vael_os_service_reload_sync,
        op_vael_os_service_reload,
        op_vael_os_service_enable_sync,
        op_vael_os_service_enable,
        op_vael_os_service_disable_sync,
        op_vael_os_service_disable,
    ],
    state = |state| {
        state.put(PlatformOsState::capture());
    },
    docs = "Cross-platform OS facade ops behind `vael:os/keyring` and `vael:os/service`."
);
