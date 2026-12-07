//! Native `vael:win32/*` bindings for the QuickJS runtime (`vaeljs-lite-core`).
//!
//! * `vael:win32/pe` (`parseVersionInfo`) is compiled under both `vael-win32-pe`
//!   and `vael-win32`, works on all hosts including `wasm32` and `virtual-fs`,
//!   and contains zero `unsafe` code when only `vael-win32-pe` is enabled.
//! * The 7 Win32 host integration modules (`cred`, `registry`, `env`,
//!   `accounts`, `shortcut`, `service`, `scheduler`) are compiled only under
//!   `#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]` and are
//!   never registered in `virtual-fs` or `wasm32` mode.

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use std::cell::RefCell;
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use std::collections::BTreeMap;
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use std::path::PathBuf;
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use std::rc::{Rc, Weak};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, Value, function::Rest,
    module::ModuleDef, object::Property,
};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use rquickjs::{
    Class, Constructor, JsLifetime, Persistent, TypedArray,
    class::{JsClass, Readable, Trace, Tracer},
    function::This,
    qjs,
};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::accounts::{
    CreateUserOptions, LocalGroupInfo, LocalGroupMember, LocalUserInfo, UpdateUserOptions,
};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::cred::{
    CredEntry, CredQuery, CredSecret, MAX_CREDENTIAL_BLOB_BYTES, Persistence, SaveSecretOptions,
};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::env::EnvScope;
use vaeljs_std::win32::pe::{self, PeError, PeVersionInfo};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::pe::{SignatureInfo, VerifySignatureOptions};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::registry::{
    KeyStat, RegValue, RegistryKey, RegistryPath, Rights, RootKey, Wow64View,
};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::scheduler::{
    RegisterTaskOptions, ScheduledTaskInfo, ScheduledTaskSummary, TaskTrigger,
};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::service::{
    CreateServiceOptions, MAX_WAIT_TIMEOUT_MS, ServiceConfig, ServiceStartType, ServiceState,
    ServiceStatus,
};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::shortcut::{CreateShortcutOptions, ShortcutInfo, ShortcutShowCmd};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use vaeljs_std::win32::{Win32Error, accounts, cred, env, registry, scheduler, service, shortcut};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use zeroize::Zeroizing;

use crate::native::{
    catch_to_rejected_promise, freeze_native, parse_options, set_null_proto, throw_coded_error,
    with_uint8_array_bytes_non_shared,
};
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
use crate::native::{make_coded_error, own_array_element, own_data_property_by_value};

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
const MAX_STRING_ARG_BYTES: usize = 2 * 1024 * 1024;
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
const MAX_REG_KEY_HANDLES: usize = 4_096;
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
const MAX_SERVICE_ARGS: usize = 256;
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
const MAX_MULTI_SZ_ENTRIES: usize = 16_384;

pub(super) const PE_SPECIFIER: &str = "vael:win32/pe";
pub(super) const PE_EXPORTS: &[&str] = &[
    "isAvailable",
    "parseVersionInfo",
    "readVersionInfo",
    "readVersionInfoSync",
    "verifySignature",
    "verifySignatureSync",
];

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const CRED_SPECIFIER: &str = "vael:win32/cred";
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const CRED_EXPORTS: &[&str] = &[
    "isAvailable",
    "getSecret",
    "getSecretSync",
    "getSecretString",
    "getSecretStringSync",
    "saveSecret",
    "saveSecretSync",
    "removeSecret",
    "removeSecretSync",
    "listSecrets",
    "listSecretsSync",
    "listAccounts",
    "listAccountsSync",
];

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const REGISTRY_SPECIFIER: &str = "vael:win32/registry";
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const REGISTRY_EXPORTS: &[&str] = &[
    "isAvailable",
    "parseRegistryPath",
    "getValue",
    "getValueSync",
    "setValue",
    "setValueSync",
    "deleteValue",
    "deleteValueSync",
    "deleteKey",
    "deleteKeySync",
    "deleteTree",
    "deleteTreeSync",
    "listKeys",
    "listKeysSync",
    "listValues",
    "listValuesSync",
    "statKey",
    "statKeySync",
    "openKey",
    "openKeySync",
    "createKey",
    "createKeySync",
];

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const ENV_SPECIFIER: &str = "vael:win32/env";
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const ENV_EXPORTS: &[&str] = &[
    "isAvailable",
    "get",
    "getSync",
    "set",
    "setSync",
    "setExpand",
    "setExpandSync",
    "remove",
    "removeSync",
    "list",
    "listSync",
    "getPath",
    "getPathSync",
    "appendPath",
    "appendPathSync",
    "prependPath",
    "prependPathSync",
    "removePath",
    "removePathSync",
    "broadcastChange",
    "broadcastChangeSync",
];

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const ACCOUNTS_SPECIFIER: &str = "vael:win32/accounts";
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const ACCOUNTS_EXPORTS: &[&str] = &[
    "isAvailable",
    "listUsers",
    "listUsersSync",
    "getUser",
    "getUserSync",
    "createUser",
    "createUserSync",
    "updateUser",
    "updateUserSync",
    "deleteUser",
    "deleteUserSync",
    "listGroups",
    "listGroupsSync",
    "getGroup",
    "getGroupSync",
    "createGroup",
    "createGroupSync",
    "deleteGroup",
    "deleteGroupSync",
    "listGroupMembers",
    "listGroupMembersSync",
    "addGroupMember",
    "addGroupMemberSync",
    "removeGroupMember",
    "removeGroupMemberSync",
];

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const SHORTCUT_SPECIFIER: &str = "vael:win32/shortcut";
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const SHORTCUT_EXPORTS: &[&str] =
    &["isAvailable", "create", "createSync", "read", "readSync"];

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const SERVICE_SPECIFIER: &str = "vael:win32/service";
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const SERVICE_EXPORTS: &[&str] = &[
    "isAvailable",
    "list",
    "listSync",
    "status",
    "statusSync",
    "config",
    "configSync",
    "start",
    "startSync",
    "stop",
    "stopSync",
    "restart",
    "restartSync",
    "create",
    "createSync",
    "deleteService",
    "deleteServiceSync",
    "setStartType",
    "setStartTypeSync",
    "waitForState",
    "waitForStateSync",
];

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const SCHEDULER_SPECIFIER: &str = "vael:win32/scheduler";
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) const SCHEDULER_EXPORTS: &[&str] = &[
    "isAvailable",
    "buildTaskXml",
    "parseTaskXml",
    "list",
    "listSync",
    "get",
    "getSync",
    "register",
    "registerSync",
    "registerXml",
    "registerXmlSync",
    "deleteTask",
    "deleteTaskSync",
    "run",
    "runSync",
    "stop",
    "stopSync",
    "setEnabled",
    "setEnabledSync",
];

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn init_reg_key_symbols<'js>(ctx: &Ctx<'js>) -> Result<(Value<'js>, Value<'js>)> {
    let symbol_obj: Object<'js> = ctx.globals().get("Symbol")?;
    let dispose: Value<'js> = symbol_obj.get("dispose")?;
    let dispose = if dispose.is_symbol() {
        dispose
    } else {
        let for_fn: Function<'js> = symbol_obj.get("for")?;
        for_fn.call(("Symbol.dispose",))?
    };
    let symbol_ctor: Function<'js> = ctx.globals().get("Symbol")?;
    let guard: Value<'js> = symbol_ctor.call(("vael.win32.RegistryKey.guard",))?;
    Ok((dispose, guard))
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
type RegKeySlot = Arc<Mutex<Option<RegistryKey>>>;

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
type RegKeyMap = BTreeMap<u64, RegKeySlot>;

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
struct InsertedRegKey {
    id: u64,
    slot: RegKeySlot,
    keys: Weak<RefCell<RegKeyMap>>,
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
struct RegKeyGuard {
    id: u64,
    slot: RegKeySlot,
    keys: Weak<RefCell<RegKeyMap>>,
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.slot.lock() {
            let _ = guard.take();
        }
        if let Some(keys) = self.keys.upgrade()
            && let Ok(mut map) = keys.try_borrow_mut()
        {
            map.remove(&self.id);
        }
    }
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
impl<'js> Trace<'js> for RegKeyGuard {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
unsafe impl<'js> JsLifetime<'js> for RegKeyGuard {
    type Changed<'to> = RegKeyGuard;
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
impl<'js> JsClass<'js> for RegKeyGuard {
    const NAME: &'static str = "RegistryKeyGuard";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) struct RegKeyTable {
    next_id: AtomicU64,
    keys: Rc<RefCell<RegKeyMap>>,
    dispose_symbol: Option<Persistent<Value<'static>>>,
    guard_symbol: Option<Persistent<Value<'static>>>,
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
impl RegKeyTable {
    pub(super) fn new(ctx: &Ctx<'_>, in_virtual_fs: bool) -> Result<Self> {
        let (dispose_symbol, guard_symbol) = if in_virtual_fs {
            (None, None)
        } else {
            let (dispose, guard) = init_reg_key_symbols(ctx)?;
            (
                Some(Persistent::save(ctx, dispose)),
                Some(Persistent::save(ctx, guard)),
            )
        };
        Ok(Self {
            next_id: AtomicU64::new(1),
            keys: Rc::new(RefCell::new(BTreeMap::new())),
            dispose_symbol,
            guard_symbol,
        })
    }

    fn insert(&self, ctx: &Ctx<'_>, key: RegistryKey) -> Result<InsertedRegKey> {
        if self.keys.borrow().len() >= MAX_REG_KEY_HANDLES {
            // Reclaim any unreachable JS RegistryKey handles before failing.
            unsafe { qjs::JS_RunGC(qjs::JS_GetRuntime(ctx.as_raw().as_ptr())) };
            if self.keys.borrow().len() >= MAX_REG_KEY_HANDLES {
                return Err(Exception::throw_range(
                    ctx,
                    "open RegistryKey handle count exceeds limit",
                ));
            }
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let slot = Arc::new(Mutex::new(Some(key)));
        self.keys.borrow_mut().insert(id, Arc::clone(&slot));
        Ok(InsertedRegKey {
            id,
            slot,
            keys: Rc::downgrade(&self.keys),
        })
    }

    fn remove(&self, id: u64) {
        self.keys.borrow_mut().remove(&id);
    }

    pub(super) fn clear(&mut self) {
        let taken = std::mem::take(&mut *self.keys.borrow_mut());
        for (_, slot) in taken {
            if let Ok(mut guard) = slot.lock() {
                let _ = guard.take();
            }
        }
        self.dispose_symbol = None;
        self.guard_symbol = None;
    }
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn parse_required_options<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    if val.is_undefined() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    parse_options(ctx, Some(val), type_msg, on_field)
}

fn define_prop<'js>(
    object: &Object<'js>,
    key: &str,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    object.prop(
        key,
        Property::from(value).writable().enumerable().configurable(),
    )
}

fn define_method<'js>(
    object: &Object<'js>,
    name: &str,
    func: Function<'js>,
    length: usize,
) -> Result<()> {
    let func = func.with_name(name)?.with_length(length)?;
    define_prop(object, name, func)
}

fn new_null_obj<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    Ok(obj)
}

fn freeze_obj<'js>(ctx: &Ctx<'js>, obj: Object<'js>) -> Result<Value<'js>> {
    freeze_native(ctx, &obj)?;
    Ok(obj.into_value())
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn set_opt_str<'js>(ctx: &Ctx<'js>, obj: &Object<'js>, key: &str, val: Option<&str>) -> Result<()> {
    match val {
        Some(s) => define_prop(obj, key, s),
        None => define_prop(obj, key, Value::new_null(ctx.clone())),
    }
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn set_opt_u64<'js>(ctx: &Ctx<'js>, obj: &Object<'js>, key: &str, val: Option<u64>) -> Result<()> {
    match val {
        Some(n) => define_prop(obj, key, n as f64),
        None => define_prop(obj, key, Value::new_null(ctx.clone())),
    }
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn strings_to_frozen_array<'js>(ctx: &Ctx<'js>, items: &[String]) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, item) in items.iter().enumerate() {
        arr.as_object().prop(
            idx as u32,
            Property::from(item.as_str())
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

fn read_strict_str<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    max_bytes: usize,
) -> Result<String> {
    if !val.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let s = JsString::from_value(val.clone())
        .and_then(|js| js.to_string())
        .map_err(|_| Exception::throw_type(ctx, type_msg))?;
    if s.len() > max_bytes {
        return Err(throw_coded_error(
            ctx,
            None,
            "VAEL_WIN32_LIMIT_EXCEEDED",
            "string argument exceeds maximum byte limit",
        ));
    }
    Ok(s)
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn read_opt_str<'js>(
    ctx: &Ctx<'js>,
    val: Option<&Value<'js>>,
    type_msg: &str,
    max_bytes: usize,
) -> Result<Option<String>> {
    match val {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => read_strict_str(ctx, v, type_msg, max_bytes).map(Some),
    }
}

fn read_strict_bool<'js>(ctx: &Ctx<'js>, val: &Value<'js>, type_msg: &str) -> Result<bool> {
    val.as_bool()
        .ok_or_else(|| Exception::throw_type(ctx, type_msg))
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn read_int_range<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    min: i64,
    max: i64,
    type_msg: &str,
    range_msg: &str,
) -> Result<i64> {
    let Some(num) = val.as_number() else {
        return Err(Exception::throw_type(ctx, type_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || num.abs() > MAX_SAFE_INTEGER_F64 {
        return Err(Exception::throw_range(ctx, range_msg));
    }
    let int_val = num as i64;
    if int_val < min || int_val > max {
        return Err(Exception::throw_range(ctx, range_msg));
    }
    Ok(int_val)
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn read_string_array<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    max_items: usize,
) -> Result<Vec<String>> {
    if val.is_proxy() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let Some(arr) = val.as_array() else {
        return Err(Exception::throw_type(ctx, type_msg));
    };
    let len = arr.len();
    if len > max_items {
        return Err(throw_coded_error(
            ctx,
            None,
            "VAEL_WIN32_LIMIT_EXCEEDED",
            "string array exceeds maximum entry limit",
        ));
    }
    let mut out = Vec::with_capacity(len);
    for idx in 0..len {
        let Some(elem) =
            own_array_element(ctx, arr, idx as u32, "array must not contain accessors")?
        else {
            return Err(Exception::throw_type(ctx, type_msg));
        };
        out.push(read_strict_str(ctx, &elem, type_msg, MAX_STRING_ARG_BYTES)?);
    }
    Ok(out)
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn throw_win32_err(ctx: &Ctx<'_>, err: &Win32Error) -> rquickjs::Error {
    throw_coded_error(ctx, None, err.code_str(), &err.to_string())
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn make_win32_err<'js>(ctx: &Ctx<'js>, err: &Win32Error) -> Result<Value<'js>> {
    make_coded_error(ctx, None, err.code_str(), &err.to_string())
}

fn pe_error_code(err: &PeError) -> &'static str {
    match err {
        PeError::TooLarge(_) => "VAEL_WIN32_LIMIT_EXCEEDED",
        PeError::MissingVersionResource => "VAEL_WIN32_NOT_FOUND",
        PeError::InvalidHeader(_) | PeError::InvalidVersionResource(_) => {
            "VAEL_WIN32_INVALID_ARGUMENT"
        }
    }
}

fn throw_pe_err(ctx: &Ctx<'_>, err: &PeError) -> rquickjs::Error {
    throw_coded_error(ctx, None, pe_error_code(err), &err.to_string())
}

fn throw_unsupported(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_coded_error(
        ctx,
        None,
        "VAEL_UNSUPPORTED_PLATFORM",
        "Win32 operation is not supported on this platform",
    )
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn run_async<'js, F, T>(
    ctx: &Ctx<'js>,
    work: F,
    convert: impl for<'c> FnOnce(&Ctx<'c>, T) -> Result<Value<'c>> + Send + 'static,
) -> Result<Value<'js>>
where
    F: FnOnce() -> std::result::Result<T, Win32Error> + Send + 'static,
    T: Send + 'static,
{
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut reactor = state.reactor.borrow_mut();
    let completions = reactor.completions_handle();
    let (op_id, promise) = reactor.create_promise(ctx, false, None)?;
    let job = Box::new(move || {
        let res = work();
        completions.push_resolve(
            op_id,
            Box::new(move |ctx| match res {
                Ok(val) => Ok(crate::reactor::JsOutcome::Resolve(convert(ctx, val)?)),
                Err(err) => Ok(crate::reactor::JsOutcome::Reject(make_win32_err(
                    ctx, &err,
                )?)),
            }),
        );
    });
    if let Err(err) = reactor.spawn_worker(job) {
        let _ = reactor.cancel_op(op_id);
        let msg = match err {
            crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
            crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
        };
        return Err(throw_coded_error(ctx, None, "VAEL_WIN32_SYSTEM", msg));
    }
    Ok(promise.into_value())
}

// ---------- vael:win32/pe (works on ALL OSes + wasm32 + virtual-fs) ----------

fn pe_version_to_js<'js>(ctx: &Ctx<'js>, info: &PeVersionInfo) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "machine", i32::from(info.machine))?;
    define_prop(&obj, "machineArch", info.machine_arch)?;
    define_prop(&obj, "subsystem", i32::from(info.subsystem))?;
    match &info.fixed {
        Some(f) => {
            let fixed = new_null_obj(ctx)?;
            define_prop(&fixed, "fileVersion", f.file_version_string())?;
            define_prop(&fixed, "productVersion", f.product_version_string())?;
            define_prop(&fixed, "fileFlags", f.file_flags as f64)?;
            define_prop(&fixed, "fileOs", f.file_os as f64)?;
            define_prop(&fixed, "fileType", f.file_type as f64)?;
            define_prop(&fixed, "fileSubtype", f.file_subtype as f64)?;
            define_prop(&obj, "fixed", freeze_obj(ctx, fixed)?)?;
        }
        None => {
            define_prop(&obj, "fixed", Value::new_null(ctx.clone()))?;
        }
    }
    let strings = new_null_obj(ctx)?;
    for (k, v) in &info.strings {
        define_prop(&strings, k, v.as_str())?;
    }
    define_prop(&obj, "strings", freeze_obj(ctx, strings)?)?;

    let tables = Array::new(ctx.clone())?;
    for (idx, tbl) in info.string_tables.iter().enumerate() {
        let tobj = new_null_obj(ctx)?;
        define_prop(&tobj, "languageCodepage", tbl.language_codepage.as_str())?;
        let entries = new_null_obj(ctx)?;
        for (k, v) in &tbl.entries {
            define_prop(&entries, k, v.as_str())?;
        }
        define_prop(&tobj, "entries", freeze_obj(ctx, entries)?)?;
        tables.as_object().prop(
            idx as u32,
            Property::from(freeze_obj(ctx, tobj)?)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    freeze_native(ctx, tables.as_object())?;
    define_prop(&obj, "stringTables", tables.into_value())?;
    freeze_obj(ctx, obj)
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn signature_to_js<'js>(ctx: &Ctx<'js>, sig: &SignatureInfo) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "valid", sig.valid)?;
    define_prop(&obj, "statusCode", sig.status_code)?;
    set_opt_str(ctx, &obj, "subject", sig.subject.as_deref())?;
    set_opt_str(ctx, &obj, "issuer", sig.issuer.as_deref())?;
    set_opt_str(ctx, &obj, "thumbprintSha1", sig.thumbprint_sha1.as_deref())?;
    freeze_obj(ctx, obj)
}

fn parse_verify_opts<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<(bool, bool)> {
    let mut revocation_check = true;
    let mut disable_weak_hashes = true;
    parse_options(ctx, val, "options must be a plain object", |ctx, k, v| {
        if v.is_undefined() {
            return Ok(());
        }
        match k {
            "revocationCheck" => {
                revocation_check =
                    read_strict_bool(ctx, v, "options.revocationCheck must be a boolean")?;
            }
            "disableWeakHashes" => {
                disable_weak_hashes =
                    read_strict_bool(ctx, v, "options.disableWeakHashes must be a boolean")?;
            }
            _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
        }
        Ok(())
    })?;
    Ok((revocation_check, disable_weak_hashes))
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn pe_host_allowed(ctx: &Ctx<'_>) -> bool {
    ctx.userdata::<super::vael::VaelState>()
        .is_some_and(|s| !s.in_virtual_fs)
}

#[cfg(not(all(feature = "vael-win32", not(target_arch = "wasm32"))))]
fn pe_host_allowed(_ctx: &Ctx<'_>) -> bool {
    false
}

pub(super) fn pe_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let is_available = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
            {
                Ok(pe_host_allowed(&ctx) && pe::is_available())
            }
            #[cfg(not(all(feature = "vael-win32", not(target_arch = "wasm32"))))]
            {
                Ok(false)
            }
        },
    )?;
    define_method(&obj, "isAvailable", is_available, 0)?;

    let parse_version_info = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseVersionInfo takes 1 argument",
                ));
            }
            let info = with_uint8_array_bytes_non_shared(
                &ctx,
                &args.0[0],
                "bytes must be a Uint8Array",
                |bytes| pe::parse_pe_version(bytes).map_err(|err| throw_pe_err(&ctx, &err)),
            )?;
            pe_version_to_js(&ctx, &info)
        },
    )?;
    define_method(&obj, "parseVersionInfo", parse_version_info, 1)?;

    let read_version_info = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(
                        ctx,
                        "readVersionInfo takes 1 argument",
                    ));
                }
                let path = read_strict_str(ctx, &args.0[0], "path must be a string", 1024 * 1024)?;
                if !pe_host_allowed(ctx) {
                    return Err(throw_unsupported(ctx));
                }
                #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
                {
                    run_async(
                        ctx,
                        move || pe::read_version_info(PathBuf::from(path).as_path()),
                        |ctx, info| pe_version_to_js(ctx, &info),
                    )
                }
                #[cfg(not(all(feature = "vael-win32", not(target_arch = "wasm32"))))]
                {
                    let _ = path;
                    Err(throw_unsupported(ctx))
                }
            })
        },
    )?;
    define_method(&obj, "readVersionInfo", read_version_info, 1)?;

    let read_version_info_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "readVersionInfoSync takes 1 argument",
                ));
            }
            let path = read_strict_str(&ctx, &args.0[0], "path must be a string", 1024 * 1024)?;
            if !pe_host_allowed(&ctx) {
                return Err(throw_unsupported(&ctx));
            }
            #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
            {
                let info = pe::read_version_info(PathBuf::from(path).as_path())
                    .map_err(|e| throw_win32_err(&ctx, &e))?;
                pe_version_to_js(&ctx, &info)
            }
            #[cfg(not(all(feature = "vael-win32", not(target_arch = "wasm32"))))]
            {
                let _ = path;
                Err(throw_unsupported(&ctx))
            }
        },
    )?;
    define_method(&obj, "readVersionInfoSync", read_version_info_sync, 1)?;

    let verify_signature = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.is_empty() || args.0.len() > 2 {
                    return Err(Exception::throw_type(
                        ctx,
                        "verifySignature takes 1 or 2 arguments",
                    ));
                }
                let path = read_strict_str(ctx, &args.0[0], "path must be a string", 1024 * 1024)?;
                let opts = parse_verify_opts(ctx, args.0.get(1))?;
                if !pe_host_allowed(ctx) {
                    return Err(throw_unsupported(ctx));
                }
                #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
                {
                    let vopts = VerifySignatureOptions {
                        revocation_check: opts.0,
                        disable_weak_hashes: opts.1,
                    };
                    run_async(
                        ctx,
                        move || pe::verify_signature(PathBuf::from(path).as_path(), vopts),
                        |ctx, sig| signature_to_js(ctx, &sig),
                    )
                }
                #[cfg(not(all(feature = "vael-win32", not(target_arch = "wasm32"))))]
                {
                    let _ = (path, opts);
                    Err(throw_unsupported(ctx))
                }
            })
        },
    )?;
    define_method(&obj, "verifySignature", verify_signature, 2)?;

    let verify_signature_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.is_empty() || args.0.len() > 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "verifySignatureSync takes 1 or 2 arguments",
                ));
            }
            let path = read_strict_str(&ctx, &args.0[0], "path must be a string", 1024 * 1024)?;
            let opts = parse_verify_opts(&ctx, args.0.get(1))?;
            if !pe_host_allowed(&ctx) {
                return Err(throw_unsupported(&ctx));
            }
            #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
            {
                let vopts = VerifySignatureOptions {
                    revocation_check: opts.0,
                    disable_weak_hashes: opts.1,
                };
                let sig = pe::verify_signature(PathBuf::from(path).as_path(), vopts)
                    .map_err(|e| throw_win32_err(&ctx, &e))?;
                signature_to_js(&ctx, &sig)
            }
            #[cfg(not(all(feature = "vael-win32", not(target_arch = "wasm32"))))]
            {
                let _ = (path, opts);
                Err(throw_unsupported(&ctx))
            }
        },
    )?;
    define_method(&obj, "verifySignatureSync", verify_signature_sync, 2)?;

    freeze_native(ctx, &obj)?;
    Ok(obj)
}

// ---------- Host-only 7 modules (cred, registry, env, accounts, shortcut, service, scheduler) ----------

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
mod host_modules {
    use super::*;

    // ---- vael:win32/cred helpers ----

    fn parse_cred_query<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<CredQuery> {
        let mut q = CredQuery::default();
        parse_required_options(ctx, val, "target must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "targetName" => {
                    q.target_name = Some(read_strict_str(
                        ctx,
                        v,
                        "targetName must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "service" => {
                    q.service = Some(read_strict_str(
                        ctx,
                        v,
                        "service must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "account" => {
                    q.account = Some(read_strict_str(
                        ctx,
                        v,
                        "account must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                _ => return Err(Exception::throw_type(ctx, "unknown property in target")),
            }
            Ok(())
        })?;
        Ok(q)
    }

    fn parse_save_secret_opts<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<SaveSecretOptions> {
        let mut opts = SaveSecretOptions::default();
        parse_required_options(ctx, val, "options must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "targetName" => {
                    opts.target_name = Some(read_strict_str(
                        ctx,
                        v,
                        "targetName must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "service" => {
                    opts.service = Some(read_strict_str(
                        ctx,
                        v,
                        "service must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "account" => {
                    opts.account = Some(read_strict_str(
                        ctx,
                        v,
                        "account must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "userName" => {
                    opts.user_name = Some(read_strict_str(
                        ctx,
                        v,
                        "userName must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "comment" => {
                    opts.comment = Some(read_strict_str(
                        ctx,
                        v,
                        "comment must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "persistence" => {
                    let s = read_strict_str(ctx, v, "persistence must be a string", 64)?;
                    opts.persistence = match s.as_str() {
                        "session" => Persistence::Session,
                        "local-machine" => Persistence::LocalMachine,
                        "enterprise" => Persistence::Enterprise,
                        _ => {
                            return Err(throw_coded_error(
                                ctx,
                                None,
                                "VAEL_WIN32_INVALID_ARGUMENT",
                                "persistence must be 'session', 'local-machine', or 'enterprise'",
                            ));
                        }
                    };
                }
                _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
            }
            Ok(())
        })?;
        Ok(opts)
    }

    fn read_secret_bytes<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Zeroizing<Vec<u8>>> {
        let bytes = if val.is_string() {
            read_strict_str(
                ctx,
                val,
                "secret must be a string or Uint8Array",
                MAX_CREDENTIAL_BLOB_BYTES + 1,
            )?
            .into_bytes()
        } else {
            with_uint8_array_bytes_non_shared(
                ctx,
                val,
                "secret must be a string or Uint8Array",
                |b| {
                    if b.len() > MAX_CREDENTIAL_BLOB_BYTES {
                        return Err(Exception::throw_range(
                            ctx,
                            "secret exceeds 2560 byte Credential Manager limit",
                        ));
                    }
                    Ok(b.to_vec())
                },
            )?
        };
        if bytes.len() > MAX_CREDENTIAL_BLOB_BYTES {
            return Err(Exception::throw_range(
                ctx,
                "secret exceeds 2560 byte Credential Manager limit",
            ));
        }
        Ok(Zeroizing::new(bytes))
    }

    fn cred_entry_to_js<'js>(ctx: &Ctx<'js>, e: &CredEntry) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "targetName", e.target_name.as_str())?;
        set_opt_str(ctx, &obj, "service", e.service.as_deref())?;
        set_opt_str(ctx, &obj, "account", e.account.as_deref())?;
        set_opt_str(ctx, &obj, "userName", e.user_name.as_deref())?;
        set_opt_str(ctx, &obj, "comment", e.comment.as_deref())?;
        define_prop(&obj, "persistence", e.persistence.as_str())?;
        set_opt_u64(ctx, &obj, "lastWrittenUnixMs", e.last_written_unix_ms)?;
        freeze_obj(ctx, obj)
    }

    fn cred_secret_to_js<'js>(ctx: &Ctx<'js>, opt: Option<CredSecret>) -> Result<Value<'js>> {
        let Some(s) = opt else {
            return Ok(Value::new_null(ctx.clone()));
        };
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "targetName", s.target_name.as_str())?;
        set_opt_str(ctx, &obj, "service", s.service.as_deref())?;
        set_opt_str(ctx, &obj, "account", s.account.as_deref())?;
        set_opt_str(ctx, &obj, "userName", s.user_name.as_deref())?;
        set_opt_str(ctx, &obj, "comment", s.comment.as_deref())?;
        define_prop(&obj, "persistence", s.persistence.as_str())?;
        let arr = TypedArray::<u8>::new_copy(ctx.clone(), s.secret.as_slice())?;
        define_prop(&obj, "secret", arr.into_value())?;
        set_opt_u64(ctx, &obj, "lastWrittenUnixMs", s.last_written_unix_ms)?;
        freeze_obj(ctx, obj)
    }

    pub(in super::super) fn cred_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
        let obj = new_null_obj(ctx)?;
        define_method(
            &obj,
            "isAvailable",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "isAvailable takes no arguments",
                        ));
                    }
                    Ok(cred::is_available())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "getSecret",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "getSecret takes 1 argument"));
                        }
                        let q = parse_cred_query(ctx, &a.0[0])?;
                        run_async(ctx, move || cred::get_secret(&q), cred_secret_to_js)
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getSecretSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "getSecretSync takes 1 argument",
                        ));
                    }
                    let q = parse_cred_query(&ctx, &a.0[0])?;
                    let res = cred::get_secret(&q).map_err(|e| throw_win32_err(&ctx, &e))?;
                    cred_secret_to_js(&ctx, res)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getSecretString",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "getSecretString takes 1 argument",
                            ));
                        }
                        let q = parse_cred_query(ctx, &a.0[0])?;
                        run_async(
                            ctx,
                            move || cred::get_secret_string(&q).map(|o| o.map(|z| z.to_string())),
                            |ctx, o| match o {
                                Some(s) => Ok(JsString::from_str(ctx.clone(), &s)?.into_value()),
                                None => Ok(Value::new_null(ctx.clone())),
                            },
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getSecretStringSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "getSecretStringSync takes 1 argument",
                        ));
                    }
                    let q = parse_cred_query(&ctx, &a.0[0])?;
                    match cred::get_secret_string(&q).map_err(|e| throw_win32_err(&ctx, &e))? {
                        Some(s) => Ok(JsString::from_str(ctx.clone(), &s)?.into_value()),
                        None => Ok(Value::new_null(ctx.clone())),
                    }
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "saveSecret",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(ctx, "saveSecret takes 2 arguments"));
                        }
                        let opts = parse_save_secret_opts(ctx, &a.0[0])?;
                        let sec = read_secret_bytes(ctx, &a.0[1])?;
                        run_async(
                            ctx,
                            move || cred::save_secret(&opts, &sec),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "saveSecretSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "saveSecretSync takes 2 arguments",
                        ));
                    }
                    let opts = parse_save_secret_opts(&ctx, &a.0[0])?;
                    let sec = read_secret_bytes(&ctx, &a.0[1])?;
                    cred::save_secret(&opts, &sec).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "removeSecret",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "removeSecret takes 1 argument",
                            ));
                        }
                        let q = parse_cred_query(ctx, &a.0[0])?;
                        run_async(
                            ctx,
                            move || cred::remove_secret(&q),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "removeSecretSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "removeSecretSync takes 1 argument",
                        ));
                    }
                    let q = parse_cred_query(&ctx, &a.0[0])?;
                    cred::remove_secret(&q).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "listSecrets",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() > 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "listSecrets takes at most 1 argument",
                            ));
                        }
                        let svc = read_opt_str(
                            ctx,
                            a.0.first(),
                            "service must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || cred::list_secrets(svc.as_deref()),
                            |ctx, items| {
                                let arr = Array::new(ctx.clone())?;
                                for (idx, item) in items.iter().enumerate() {
                                    arr.as_object().prop(
                                        idx as u32,
                                        Property::from(cred_entry_to_js(ctx, item)?)
                                            .writable()
                                            .enumerable()
                                            .configurable(),
                                    )?;
                                }
                                freeze_native(ctx, arr.as_object())?;
                                Ok(arr.into_value())
                            },
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "listSecretsSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() > 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listSecretsSync takes at most 1 argument",
                        ));
                    }
                    let svc = read_opt_str(
                        &ctx,
                        a.0.first(),
                        "service must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let items = cred::list_secrets(svc.as_deref())
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    let arr = Array::new(ctx.clone())?;
                    for (idx, item) in items.iter().enumerate() {
                        arr.as_object().prop(
                            idx as u32,
                            Property::from(cred_entry_to_js(&ctx, item)?)
                                .writable()
                                .enumerable()
                                .configurable(),
                        )?;
                    }
                    freeze_native(&ctx, arr.as_object())?;
                    Ok(arr.into_value())
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "listAccounts",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "listAccounts takes 1 argument",
                            ));
                        }
                        let svc = read_strict_str(
                            ctx,
                            &a.0[0],
                            "service must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || cred::list_accounts(&svc),
                            |ctx, items| strings_to_frozen_array(ctx, &items),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "listAccountsSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listAccountsSync takes 1 argument",
                        ));
                    }
                    let svc = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "service must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let items = cred::list_accounts(&svc).map_err(|e| throw_win32_err(&ctx, &e))?;
                    strings_to_frozen_array(&ctx, &items)
                },
            )?,
            1,
        )?;
        freeze_native(ctx, &obj)?;
        Ok(obj)
    }

    // ---- vael:win32/registry helpers ----

    fn parse_root_key<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<RootKey> {
        let s = read_strict_str(ctx, val, "root must be a string", 64)?;
        RootKey::parse(&s).map_err(|e| throw_win32_err(ctx, &e))
    }

    fn parse_wow64<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<Wow64View> {
        let s = read_strict_str(ctx, val, "options.view must be a string", 32)?;
        match s.as_str() {
            "default" => Ok(Wow64View::Default),
            "64" => Ok(Wow64View::View64),
            "32" => Ok(Wow64View::View32),
            _ => Err(throw_coded_error(
                ctx,
                None,
                "VAEL_WIN32_INVALID_ARGUMENT",
                "options.view must be 'default', '64', or '32'",
            )),
        }
    }

    fn parse_reg_view<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<Wow64View> {
        let mut view = Wow64View::Default;
        parse_options(ctx, val, "options must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "view" => view = parse_wow64(ctx, v)?,
                _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
            }
            Ok(())
        })?;
        Ok(view)
    }

    fn parse_open_key_opts<'js>(
        ctx: &Ctx<'js>,
        val: Option<&Value<'js>>,
    ) -> Result<(Rights, Wow64View)> {
        let mut rights = Rights::Read;
        let mut view = Wow64View::Default;
        parse_options(ctx, val, "options must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "view" => view = parse_wow64(ctx, v)?,
                "rights" => {
                    if v.is_string() {
                        let s = read_strict_str(ctx, v, "rights must be a string or integer", 32)?;
                        rights = match s.as_str() {
                            "read" => Rights::Read,
                            "write" => Rights::Write,
                            "all-access" => Rights::AllAccess,
                            _ => {
                                return Err(throw_coded_error(
                                    ctx,
                                    None,
                                    "VAEL_WIN32_INVALID_ARGUMENT",
                                    "invalid rights",
                                ));
                            }
                        };
                    } else if v.is_number() {
                        let n = read_int_range(
                            ctx,
                            v,
                            0,
                            i64::from(u32::MAX),
                            "rights must be a string or integer",
                            "rights mask must be u32",
                        )?;
                        rights = Rights::Raw(n as u32);
                    } else {
                        return Err(Exception::throw_type(
                            ctx,
                            "rights must be a string or integer",
                        ));
                    }
                }
                _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
            }
            Ok(())
        })?;
        Ok((rights, view))
    }

    fn read_u64_bigint<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<u64> {
        if !val.is_big_int() {
            return Err(Exception::throw_type(
                ctx,
                "RegValue.value for qword must be a bigint",
            ));
        }
        let raw = ctx.as_raw().as_ptr();
        let cstr = unsafe { qjs::JS_ToCString(raw, val.as_raw()) };
        if cstr.is_null() {
            return Err(Exception::throw_range(ctx, "qword value out of u64 range"));
        }
        let s = unsafe { std::ffi::CStr::from_ptr(cstr) }
            .to_string_lossy()
            .into_owned();
        unsafe { qjs::JS_FreeCString(raw, cstr) };
        s.parse::<u64>().map_err(|_| {
            Exception::throw_range(
                ctx,
                "qword value must be between 0n and 18446744073709551615n",
            )
        })
    }

    fn u64_to_bigint<'js>(ctx: &Ctx<'js>, val: u64) -> Result<Value<'js>> {
        let raw = unsafe { qjs::JS_NewBigUint64(ctx.as_raw().as_ptr(), val) };
        if unsafe { qjs::JS_IsException(raw) } {
            return Err(rquickjs::Error::Exception);
        }
        Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
    }

    fn parse_reg_value<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<RegValue> {
        let mut kind: Option<String> = None;
        let mut payload: Option<Value<'js>> = None;
        parse_required_options(ctx, val, "value must be a plain object", |ctx, k, v| {
            match k {
                "type" => kind = Some(read_strict_str(ctx, v, "value.type must be a string", 32)?),
                "value" => payload = Some(v.clone()),
                _ => return Err(Exception::throw_type(ctx, "unknown property in RegValue")),
            }
            Ok(())
        })?;
        let kind = kind.ok_or_else(|| Exception::throw_type(ctx, "RegValue.type is required"))?;
        let payload =
            payload.ok_or_else(|| Exception::throw_type(ctx, "RegValue.value is required"))?;
        match kind.as_str() {
            "sz" => Ok(RegValue::Sz(read_strict_str(
                ctx,
                &payload,
                "RegValue.value must be a string",
                MAX_STRING_ARG_BYTES,
            )?)),
            "expand-sz" => Ok(RegValue::ExpandSz(read_strict_str(
                ctx,
                &payload,
                "RegValue.value must be a string",
                MAX_STRING_ARG_BYTES,
            )?)),
            "multi-sz" => Ok(RegValue::MultiSz(read_string_array(
                ctx,
                &payload,
                "RegValue.value must be an array of strings",
                MAX_MULTI_SZ_ENTRIES,
            )?)),
            "binary" => with_uint8_array_bytes_non_shared(
                ctx,
                &payload,
                "RegValue.value must be a Uint8Array",
                |b| {
                    if b.len() > registry::MAX_REG_VALUE_BYTES {
                        return Err(throw_coded_error(
                            ctx,
                            None,
                            "VAEL_WIN32_LIMIT_EXCEEDED",
                            "binary value exceeds 16 MiB limit",
                        ));
                    }
                    Ok(RegValue::Binary(b.to_vec()))
                },
            ),
            "dword" => Ok(RegValue::Dword(read_int_range(
                ctx,
                &payload,
                0,
                i64::from(u32::MAX),
                "RegValue.value for dword must be a number",
                "dword value must be u32",
            )? as u32)),
            "qword" => Ok(RegValue::Qword(read_u64_bigint(ctx, &payload)?)),
            _ => Err(throw_coded_error(
                ctx,
                None,
                "VAEL_WIN32_INVALID_ARGUMENT",
                "invalid RegValue.type",
            )),
        }
    }

    fn reg_value_to_js<'js>(ctx: &Ctx<'js>, val: &RegValue) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        match val {
            RegValue::Sz(s) => {
                define_prop(&obj, "type", "sz")?;
                define_prop(&obj, "value", s.as_str())?;
            }
            RegValue::ExpandSz(s) => {
                define_prop(&obj, "type", "expand-sz")?;
                define_prop(&obj, "value", s.as_str())?;
            }
            RegValue::MultiSz(list) => {
                define_prop(&obj, "type", "multi-sz")?;
                define_prop(&obj, "value", strings_to_frozen_array(ctx, list)?)?;
            }
            RegValue::Binary(bytes) => {
                define_prop(&obj, "type", "binary")?;
                let arr = TypedArray::<u8>::new_copy(ctx.clone(), bytes)?;
                define_prop(&obj, "value", arr.into_value())?;
            }
            RegValue::Dword(n) => {
                define_prop(&obj, "type", "dword")?;
                define_prop(&obj, "value", f64::from(*n))?;
            }
            RegValue::Qword(n) => {
                define_prop(&obj, "type", "qword")?;
                define_prop(&obj, "value", u64_to_bigint(ctx, *n)?)?;
            }
        }
        freeze_obj(ctx, obj)
    }

    fn named_reg_values_to_js<'js>(
        ctx: &Ctx<'js>,
        items: &[(String, RegValue)],
    ) -> Result<Value<'js>> {
        let arr = Array::new(ctx.clone())?;
        for (idx, (name, val)) in items.iter().enumerate() {
            let item = new_null_obj(ctx)?;
            define_prop(&item, "name", name.as_str())?;
            define_prop(&item, "data", reg_value_to_js(ctx, val)?)?;
            arr.as_object().prop(
                idx as u32,
                Property::from(freeze_obj(ctx, item)?)
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
        }
        freeze_native(ctx, arr.as_object())?;
        Ok(arr.into_value())
    }

    fn key_stat_to_js<'js>(ctx: &Ctx<'js>, st: &KeyStat) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "subkeyCount", f64::from(st.subkey_count))?;
        define_prop(&obj, "valueCount", f64::from(st.value_count))?;
        define_prop(&obj, "maxSubkeyLen", f64::from(st.max_subkey_len))?;
        define_prop(&obj, "maxValueNameLen", f64::from(st.max_value_name_len))?;
        define_prop(&obj, "maxValueLen", f64::from(st.max_value_len))?;
        set_opt_u64(ctx, &obj, "lastWrittenUnixMs", st.last_written_unix_ms)?;
        freeze_obj(ctx, obj)
    }

    fn reg_path_to_js<'js>(ctx: &Ctx<'js>, p: &RegistryPath) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "root", p.root.as_str())?;
        define_prop(&obj, "subkey", p.subkey.as_str())?;
        freeze_obj(ctx, obj)
    }

    fn with_reg_slot<T>(
        slot: &Arc<Mutex<Option<RegistryKey>>>,
        f: impl FnOnce(&RegistryKey) -> std::result::Result<T, Win32Error>,
    ) -> std::result::Result<T, Win32Error> {
        let guard = slot.lock().map_err(|_| Win32Error::System {
            code: 0,
            message: "registry key lock poisoned".to_owned(),
        })?;
        let key = guard.as_ref().ok_or_else(|| {
            Win32Error::InvalidArgument("registry key handle is closed".to_owned())
        })?;
        f(key)
    }

    fn require_reg_key_receiver<'js>(
        ctx: &Ctx<'js>,
        this: &Value<'js>,
        expected_id: u64,
    ) -> Result<()> {
        const MSG: &str = "RegistryKey method called on incompatible receiver";
        if this.is_proxy() {
            return Err(Exception::throw_type(ctx, MSG));
        }
        let Some(this_obj) = this.as_object() else {
            return Err(Exception::throw_type(ctx, MSG));
        };
        let guard_sym = {
            let state = ctx
                .userdata::<crate::vael::VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            let table = state.win32_reg_keys.borrow();
            table
                .guard_symbol
                .as_ref()
                .map(|p| p.clone().restore(ctx))
                .transpose()?
        };
        let Some(guard_sym) = guard_sym else {
            return Err(Exception::throw_type(ctx, MSG));
        };
        let Some(guard_val) = own_data_property_by_value(ctx, this_obj.as_raw(), &guard_sym, MSG)?
        else {
            return Err(Exception::throw_type(ctx, MSG));
        };
        let Some(guard_cls) = guard_val
            .as_object()
            .and_then(Class::<RegKeyGuard>::from_object)
        else {
            return Err(Exception::throw_type(ctx, MSG));
        };
        if guard_cls.borrow().id != expected_id {
            return Err(Exception::throw_type(ctx, MSG));
        }
        Ok(())
    }

    fn register_reg_key<'js>(ctx: &Ctx<'js>, key: RegistryKey) -> Result<Value<'js>> {
        let (inserted, dispose_sym, guard_sym) = {
            let state = ctx
                .userdata::<crate::vael::VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            let table = state.win32_reg_keys.borrow();
            let inserted = table.insert(ctx, key)?;
            let dispose_sym = table
                .dispose_symbol
                .as_ref()
                .map(|p| p.clone().restore(ctx))
                .transpose()?;
            let guard_sym = table
                .guard_symbol
                .as_ref()
                .map(|p| p.clone().restore(ctx))
                .transpose()?;
            (inserted, dispose_sym, guard_sym)
        };
        let InsertedRegKey {
            id,
            slot,
            keys: weak_keys,
        } = inserted;
        let obj = new_null_obj(ctx)?;

        let closed_slot = Arc::clone(&slot);
        obj.prop(
            "closed",
            rquickjs::object::Accessor::from(move |_ctx: Ctx<'_>| -> bool {
                closed_slot.lock().map_or(true, |g| g.is_none())
            })
            .enumerable()
            .configurable(),
        )?;

        let close_slot = Arc::clone(&slot);
        let close_fn = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, this: This<Value<'js>>, a: Rest<Value<'js>>| -> Result<()> {
                if !a.0.is_empty() {
                    return Err(Exception::throw_type(&ctx, "close takes no arguments"));
                }
                require_reg_key_receiver(&ctx, &this.0, id)?;
                if let Ok(mut guard) = close_slot.lock() {
                    let _ = guard.take();
                }
                if let Some(st) = ctx.userdata::<crate::vael::VaelState>() {
                    st.win32_reg_keys.borrow().remove(id);
                }
                Ok(())
            },
        )?;
        define_method(&obj, "close", close_fn.clone(), 0)?;
        if let Some(dispose_sym) = dispose_sym {
            let atom = rquickjs::Atom::from_value(ctx.clone(), &dispose_sym)?;
            obj.prop(atom, Property::from(close_fn))?;
        }
        if let Some(guard_sym) = guard_sym {
            let guard = Class::instance(
                ctx.clone(),
                RegKeyGuard {
                    id,
                    slot: Arc::clone(&slot),
                    keys: weak_keys,
                },
            )?;
            let atom = rquickjs::Atom::from_value(ctx.clone(), &guard_sym)?;
            obj.prop(atom, Property::from(guard))?;
        }

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "getValue",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    let slot = Arc::clone(&s);
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() > 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "getValue takes at most 1 argument",
                            ));
                        }
                        require_reg_key_receiver(ctx, &this.0, id)?;
                        let name = read_opt_str(
                            ctx,
                            a.0.first(),
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || with_reg_slot(&slot, |k| k.get_value(name.as_deref())),
                            |ctx, o| match o {
                                Some(v) => reg_value_to_js(ctx, &v),
                                None => Ok(Value::new_null(ctx.clone())),
                            },
                        )
                    })
                },
            )?,
            1,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "getValueSync",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    if a.0.len() > 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "getValueSync takes at most 1 argument",
                        ));
                    }
                    require_reg_key_receiver(&ctx, &this.0, id)?;
                    let name = read_opt_str(
                        &ctx,
                        a.0.first(),
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    match with_reg_slot(&s, |k| k.get_value(name.as_deref()))
                        .map_err(|e| throw_win32_err(&ctx, &e))?
                    {
                        Some(v) => reg_value_to_js(&ctx, &v),
                        None => Ok(Value::new_null(ctx.clone())),
                    }
                },
            )?,
            1,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "setValue",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    let slot = Arc::clone(&s);
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(ctx, "setValue takes 2 arguments"));
                        }
                        require_reg_key_receiver(ctx, &this.0, id)?;
                        let name = read_opt_str(
                            ctx,
                            Some(&a.0[0]),
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let val = parse_reg_value(ctx, &a.0[1])?;
                        run_async(
                            ctx,
                            move || with_reg_slot(&slot, |k| k.set_value(name.as_deref(), &val)),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "setValueSync",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, this: This<Value<'js>>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "setValueSync takes 2 arguments",
                        ));
                    }
                    require_reg_key_receiver(&ctx, &this.0, id)?;
                    let name = read_opt_str(
                        &ctx,
                        Some(&a.0[0]),
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let val = parse_reg_value(&ctx, &a.0[1])?;
                    with_reg_slot(&s, |k| k.set_value(name.as_deref(), &val))
                        .map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "deleteValue",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    let slot = Arc::clone(&s);
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() > 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "deleteValue takes at most 1 argument",
                            ));
                        }
                        require_reg_key_receiver(ctx, &this.0, id)?;
                        let name = read_opt_str(
                            ctx,
                            a.0.first(),
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || with_reg_slot(&slot, |k| k.delete_value(name.as_deref())),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?,
            1,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "deleteValueSync",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, this: This<Value<'js>>, a: Rest<Value<'js>>| -> Result<bool> {
                    if a.0.len() > 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "deleteValueSync takes at most 1 argument",
                        ));
                    }
                    require_reg_key_receiver(&ctx, &this.0, id)?;
                    let name = read_opt_str(
                        &ctx,
                        a.0.first(),
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    with_reg_slot(&s, |k| k.delete_value(name.as_deref()))
                        .map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "listKeys",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    let slot = Arc::clone(&s);
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if !a.0.is_empty() {
                            return Err(Exception::throw_type(ctx, "listKeys takes no arguments"));
                        }
                        require_reg_key_receiver(ctx, &this.0, id)?;
                        run_async(
                            ctx,
                            move || with_reg_slot(&slot, RegistryKey::list_keys),
                            |ctx, items| strings_to_frozen_array(ctx, &items),
                        )
                    })
                },
            )?,
            0,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "listKeysSync",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listKeysSync takes no arguments",
                        ));
                    }
                    require_reg_key_receiver(&ctx, &this.0, id)?;
                    let items = with_reg_slot(&s, RegistryKey::list_keys)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    strings_to_frozen_array(&ctx, &items)
                },
            )?,
            0,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "listValues",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    let slot = Arc::clone(&s);
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if !a.0.is_empty() {
                            return Err(Exception::throw_type(
                                ctx,
                                "listValues takes no arguments",
                            ));
                        }
                        require_reg_key_receiver(ctx, &this.0, id)?;
                        run_async(
                            ctx,
                            move || with_reg_slot(&slot, RegistryKey::list_values),
                            |ctx, items| named_reg_values_to_js(ctx, &items),
                        )
                    })
                },
            )?,
            0,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "listValuesSync",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listValuesSync takes no arguments",
                        ));
                    }
                    require_reg_key_receiver(&ctx, &this.0, id)?;
                    let items = with_reg_slot(&s, RegistryKey::list_values)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    named_reg_values_to_js(&ctx, &items)
                },
            )?,
            0,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "stat",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    let slot = Arc::clone(&s);
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if !a.0.is_empty() {
                            return Err(Exception::throw_type(ctx, "stat takes no arguments"));
                        }
                        require_reg_key_receiver(ctx, &this.0, id)?;
                        run_async(
                            ctx,
                            move || with_reg_slot(&slot, RegistryKey::stat),
                            |ctx, st| key_stat_to_js(ctx, &st),
                        )
                    })
                },
            )?,
            0,
        )?;

        let s = Arc::clone(&slot);
        define_method(
            &obj,
            "statSync",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      this: This<Value<'js>>,
                      a: Rest<Value<'js>>|
                      -> Result<Value<'js>> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(&ctx, "statSync takes no arguments"));
                    }
                    require_reg_key_receiver(&ctx, &this.0, id)?;
                    let st = with_reg_slot(&s, RegistryKey::stat)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    key_stat_to_js(&ctx, &st)
                },
            )?,
            0,
        )?;

        freeze_obj(ctx, obj)
    }

    pub(in super::super) fn registry_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
        let obj = new_null_obj(ctx)?;
        define_method(
            &obj,
            "isAvailable",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "isAvailable takes no arguments",
                        ));
                    }
                    Ok(registry::is_available())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "parseRegistryPath",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "parseRegistryPath takes 1 argument",
                        ));
                    }
                    let path = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "path must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let parsed = registry::parse_registry_path(&path)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    reg_path_to_js(&ctx, &parsed)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getValue",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 4 {
                            return Err(Exception::throw_type(
                                ctx,
                                "getValue takes 2 to 4 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let name = read_opt_str(
                            ctx,
                            a.0.get(2),
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let view = parse_reg_view(ctx, a.0.get(3))?;
                        run_async(
                            ctx,
                            move || registry::get_value(root, &sub, name.as_deref(), view),
                            |ctx, o| match o {
                                Some(v) => reg_value_to_js(ctx, &v),
                                None => Ok(Value::new_null(ctx.clone())),
                            },
                        )
                    })
                },
            )?,
            4,
        )?;
        define_method(
            &obj,
            "getValueSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() < 2 || a.0.len() > 4 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "getValueSync takes 2 to 4 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let name = read_opt_str(
                        &ctx,
                        a.0.get(2),
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let view = parse_reg_view(&ctx, a.0.get(3))?;
                    match registry::get_value(root, &sub, name.as_deref(), view)
                        .map_err(|e| throw_win32_err(&ctx, &e))?
                    {
                        Some(v) => reg_value_to_js(&ctx, &v),
                        None => Ok(Value::new_null(ctx.clone())),
                    }
                },
            )?,
            4,
        )?;
        define_method(
            &obj,
            "setValue",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 4 || a.0.len() > 5 {
                            return Err(Exception::throw_type(
                                ctx,
                                "setValue takes 4 or 5 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let name = read_opt_str(
                            ctx,
                            Some(&a.0[2]),
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let val = parse_reg_value(ctx, &a.0[3])?;
                        let view = parse_reg_view(ctx, a.0.get(4))?;
                        run_async(
                            ctx,
                            move || registry::set_value(root, &sub, name.as_deref(), &val, view),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            5,
        )?;
        define_method(
            &obj,
            "setValueSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() < 4 || a.0.len() > 5 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "setValueSync takes 4 or 5 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let name = read_opt_str(
                        &ctx,
                        Some(&a.0[2]),
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let val = parse_reg_value(&ctx, &a.0[3])?;
                    let view = parse_reg_view(&ctx, a.0.get(4))?;
                    registry::set_value(root, &sub, name.as_deref(), &val, view)
                        .map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            5,
        )?;
        define_method(
            &obj,
            "deleteValue",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 4 {
                            return Err(Exception::throw_type(
                                ctx,
                                "deleteValue takes 2 to 4 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let name = read_opt_str(
                            ctx,
                            a.0.get(2),
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let view = parse_reg_view(ctx, a.0.get(3))?;
                        run_async(
                            ctx,
                            move || registry::delete_value(root, &sub, name.as_deref(), view),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?,
            4,
        )?;
        define_method(
            &obj,
            "deleteValueSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if a.0.len() < 2 || a.0.len() > 4 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "deleteValueSync takes 2 to 4 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let name = read_opt_str(
                        &ctx,
                        a.0.get(2),
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let view = parse_reg_view(&ctx, a.0.get(3))?;
                    registry::delete_value(root, &sub, name.as_deref(), view)
                        .map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            4,
        )?;
        define_method(
            &obj,
            "deleteKey",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "deleteKey takes 2 or 3 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let view = parse_reg_view(ctx, a.0.get(2))?;
                        run_async(
                            ctx,
                            move || registry::delete_key(root, &sub, view),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "deleteKeySync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "deleteKeySync takes 2 or 3 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let view = parse_reg_view(&ctx, a.0.get(2))?;
                    registry::delete_key(root, &sub, view).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "deleteTree",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "deleteTree takes 2 or 3 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let view = parse_reg_view(ctx, a.0.get(2))?;
                        run_async(
                            ctx,
                            move || registry::delete_tree(root, &sub, view),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "deleteTreeSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "deleteTreeSync takes 2 or 3 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let view = parse_reg_view(&ctx, a.0.get(2))?;
                    registry::delete_tree(root, &sub, view).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "listKeys",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "listKeys takes 2 or 3 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let view = parse_reg_view(ctx, a.0.get(2))?;
                        run_async(
                            ctx,
                            move || registry::list_keys(root, &sub, view),
                            |ctx, items| strings_to_frozen_array(ctx, &items),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "listKeysSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listKeysSync takes 2 or 3 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let view = parse_reg_view(&ctx, a.0.get(2))?;
                    let items = registry::list_keys(root, &sub, view)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    strings_to_frozen_array(&ctx, &items)
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "listValues",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "listValues takes 2 or 3 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let view = parse_reg_view(ctx, a.0.get(2))?;
                        run_async(
                            ctx,
                            move || registry::list_values(root, &sub, view),
                            |ctx, items| named_reg_values_to_js(ctx, &items),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "listValuesSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listValuesSync takes 2 or 3 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let view = parse_reg_view(&ctx, a.0.get(2))?;
                    let items = registry::list_values(root, &sub, view)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    named_reg_values_to_js(&ctx, &items)
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "statKey",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "statKey takes 2 or 3 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let view = parse_reg_view(ctx, a.0.get(2))?;
                        run_async(
                            ctx,
                            move || registry::stat_key(root, &sub, view),
                            |ctx, st| key_stat_to_js(ctx, &st),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "statKeySync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "statKeySync takes 2 or 3 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let view = parse_reg_view(&ctx, a.0.get(2))?;
                    let st = registry::stat_key(root, &sub, view)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    key_stat_to_js(&ctx, &st)
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "openKey",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "openKey takes 2 or 3 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let (rights, view) = parse_open_key_opts(ctx, a.0.get(2))?;
                        run_async(
                            ctx,
                            move || registry::open_key(root, &sub, rights, view),
                            register_reg_key,
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "openKeySync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "openKeySync takes 2 or 3 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let (rights, view) = parse_open_key_opts(&ctx, a.0.get(2))?;
                    let key = registry::open_key(root, &sub, rights, view)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    register_reg_key(&ctx, key)
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "createKey",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "createKey takes 2 or 3 arguments",
                            ));
                        }
                        let root = parse_root_key(ctx, &a.0[0])?;
                        let sub = read_strict_str(
                            ctx,
                            &a.0[1],
                            "subkey must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let (rights, view) = parse_open_key_opts(ctx, a.0.get(2))?;
                        run_async(
                            ctx,
                            move || registry::create_key(root, &sub, rights, view),
                            |ctx, (key, created)| {
                                let res = new_null_obj(ctx)?;
                                define_prop(&res, "key", register_reg_key(ctx, key)?)?;
                                define_prop(&res, "created", created)?;
                                freeze_obj(ctx, res)
                            },
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "createKeySync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "createKeySync takes 2 or 3 arguments",
                        ));
                    }
                    let root = parse_root_key(&ctx, &a.0[0])?;
                    let sub = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "subkey must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let (rights, view) = parse_open_key_opts(&ctx, a.0.get(2))?;
                    let (key, created) = registry::create_key(root, &sub, rights, view)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    let res = new_null_obj(&ctx)?;
                    define_prop(&res, "key", register_reg_key(&ctx, key)?)?;
                    define_prop(&res, "created", created)?;
                    freeze_obj(&ctx, res)
                },
            )?,
            3,
        )?;
        freeze_native(ctx, &obj)?;
        Ok(obj)
    }

    // ---- vael:win32/env helpers ----

    fn parse_env_scope<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<EnvScope> {
        let s = read_strict_str(ctx, val, "scope must be a string", 32)?;
        match s.as_str() {
            "user" => Ok(EnvScope::User),
            "machine" => Ok(EnvScope::Machine),
            _ => Err(throw_coded_error(
                ctx,
                None,
                "VAEL_WIN32_INVALID_ARGUMENT",
                "scope must be 'user' or 'machine'",
            )),
        }
    }

    pub(in super::super) fn env_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
        let obj = new_null_obj(ctx)?;
        define_method(
            &obj,
            "isAvailable",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "isAvailable takes no arguments",
                        ));
                    }
                    Ok(env::is_available())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "get",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(ctx, "get takes 2 arguments"));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        let name = read_strict_str(
                            ctx,
                            &a.0[1],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || env::get(sc, &name),
                            |ctx, o| match o {
                                Some(s) => Ok(JsString::from_str(ctx.clone(), &s)?.into_value()),
                                None => Ok(Value::new_null(ctx.clone())),
                            },
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "getSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(&ctx, "getSync takes 2 arguments"));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let name = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    match env::get(sc, &name).map_err(|e| throw_win32_err(&ctx, &e))? {
                        Some(s) => Ok(JsString::from_str(ctx.clone(), &s)?.into_value()),
                        None => Ok(Value::new_null(ctx.clone())),
                    }
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "set",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 3 {
                            return Err(Exception::throw_type(ctx, "set takes 3 arguments"));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        let name = read_strict_str(
                            ctx,
                            &a.0[1],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let val = read_strict_str(
                            ctx,
                            &a.0[2],
                            "value must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || env::set(sc, &name, &val),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "setSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 3 {
                        return Err(Exception::throw_type(&ctx, "setSync takes 3 arguments"));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let name = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let val = read_strict_str(
                        &ctx,
                        &a.0[2],
                        "value must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    env::set(sc, &name, &val).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "setExpand",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 3 {
                            return Err(Exception::throw_type(ctx, "setExpand takes 3 arguments"));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        let name = read_strict_str(
                            ctx,
                            &a.0[1],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let val = read_strict_str(
                            ctx,
                            &a.0[2],
                            "value must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || env::set_expand(sc, &name, &val),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "setExpandSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "setExpandSync takes 3 arguments",
                        ));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let name = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let val = read_strict_str(
                        &ctx,
                        &a.0[2],
                        "value must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    env::set_expand(sc, &name, &val).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "remove",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(ctx, "remove takes 2 arguments"));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        let name = read_strict_str(
                            ctx,
                            &a.0[1],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || env::remove(sc, &name),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "removeSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(&ctx, "removeSync takes 2 arguments"));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let name = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    env::remove(sc, &name).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "list",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "list takes 1 argument"));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        run_async(
                            ctx,
                            move || env::list(sc),
                            |ctx, map| {
                                let obj = new_null_obj(ctx)?;
                                for (k, v) in map {
                                    define_prop(&obj, &k, v.as_str())?;
                                }
                                freeze_obj(ctx, obj)
                            },
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "listSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "listSync takes 1 argument"));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let map = env::list(sc).map_err(|e| throw_win32_err(&ctx, &e))?;
                    let res = new_null_obj(&ctx)?;
                    for (k, v) in map {
                        define_prop(&res, &k, v.as_str())?;
                    }
                    freeze_obj(&ctx, res)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getPath",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "getPath takes 1 argument"));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        run_async(
                            ctx,
                            move || env::get_path(sc),
                            |ctx, items| strings_to_frozen_array(ctx, &items),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getPathSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "getPathSync takes 1 argument"));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let items = env::get_path(sc).map_err(|e| throw_win32_err(&ctx, &e))?;
                    strings_to_frozen_array(&ctx, &items)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "appendPath",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(ctx, "appendPath takes 2 arguments"));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        let entry = read_strict_str(
                            ctx,
                            &a.0[1],
                            "entry must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || env::append_path(sc, &entry),
                            |ctx, items| strings_to_frozen_array(ctx, &items),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "appendPathSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "appendPathSync takes 2 arguments",
                        ));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let entry = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "entry must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let items =
                        env::append_path(sc, &entry).map_err(|e| throw_win32_err(&ctx, &e))?;
                    strings_to_frozen_array(&ctx, &items)
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "prependPath",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                "prependPath takes 2 arguments",
                            ));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        let entry = read_strict_str(
                            ctx,
                            &a.0[1],
                            "entry must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || env::prepend_path(sc, &entry),
                            |ctx, items| strings_to_frozen_array(ctx, &items),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "prependPathSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "prependPathSync takes 2 arguments",
                        ));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let entry = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "entry must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let items =
                        env::prepend_path(sc, &entry).map_err(|e| throw_win32_err(&ctx, &e))?;
                    strings_to_frozen_array(&ctx, &items)
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "removePath",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(ctx, "removePath takes 2 arguments"));
                        }
                        let sc = parse_env_scope(ctx, &a.0[0])?;
                        let entry = read_strict_str(
                            ctx,
                            &a.0[1],
                            "entry must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || env::remove_path(sc, &entry),
                            |ctx, items| strings_to_frozen_array(ctx, &items),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "removePathSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "removePathSync takes 2 arguments",
                        ));
                    }
                    let sc = parse_env_scope(&ctx, &a.0[0])?;
                    let entry = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "entry must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let items =
                        env::remove_path(sc, &entry).map_err(|e| throw_win32_err(&ctx, &e))?;
                    strings_to_frozen_array(&ctx, &items)
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "broadcastChange",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() > 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "broadcastChange takes at most 1 argument",
                            ));
                        }
                        let ms = match a.0.first() {
                            Some(v) if !v.is_undefined() => read_int_range(
                                ctx,
                                v,
                                0,
                                i64::from(u32::MAX),
                                "timeoutMs must be a number",
                                "timeoutMs out of range",
                            )? as u32,
                            _ => env::DEFAULT_BROADCAST_TIMEOUT_MS,
                        };
                        run_async(
                            ctx,
                            move || env::broadcast_change(ms),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "broadcastChangeSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() > 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "broadcastChangeSync takes at most 1 argument",
                        ));
                    }
                    let ms = match a.0.first() {
                        Some(v) if !v.is_undefined() => read_int_range(
                            &ctx,
                            v,
                            0,
                            i64::from(u32::MAX),
                            "timeoutMs must be a number",
                            "timeoutMs out of range",
                        )? as u32,
                        _ => env::DEFAULT_BROADCAST_TIMEOUT_MS,
                    };
                    env::broadcast_change(ms).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        freeze_native(ctx, &obj)?;
        Ok(obj)
    }

    // ---- vael:win32/accounts helpers ----

    fn user_to_js<'js>(ctx: &Ctx<'js>, u: &LocalUserInfo) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "name", u.name.as_str())?;
        set_opt_str(ctx, &obj, "fullName", u.full_name.as_deref())?;
        set_opt_str(ctx, &obj, "comment", u.comment.as_deref())?;
        set_opt_str(ctx, &obj, "homeDir", u.home_dir.as_deref())?;
        define_prop(&obj, "disabled", u.disabled)?;
        define_prop(&obj, "passwordCantChange", u.password_cant_change)?;
        define_prop(&obj, "dontExpirePassword", u.dont_expire_password)?;
        define_prop(&obj, "lockout", u.lockout)?;
        define_prop(&obj, "passwordAgeSecs", f64::from(u.password_age_secs))?;
        define_prop(&obj, "privilege", f64::from(u.privilege))?;
        freeze_obj(ctx, obj)
    }

    fn parse_create_user_opts<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<CreateUserOptions> {
        let mut name: Option<String> = None;
        let mut password: Option<Zeroizing<String>> = None;
        let mut full_name: Option<String> = None;
        let mut comment: Option<String> = None;
        let mut home_dir: Option<String> = None;
        let mut disabled = false;
        let mut dont_expire_password = false;
        parse_required_options(ctx, val, "options must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "name" => {
                    name = Some(read_strict_str(
                        ctx,
                        v,
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "password" => {
                    password = Some(Zeroizing::new(read_strict_str(
                        ctx,
                        v,
                        "password must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?))
                }
                "fullName" => {
                    full_name = Some(read_strict_str(
                        ctx,
                        v,
                        "fullName must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "comment" => {
                    comment = Some(read_strict_str(
                        ctx,
                        v,
                        "comment must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "homeDir" => {
                    home_dir = Some(read_strict_str(
                        ctx,
                        v,
                        "homeDir must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "disabled" => disabled = read_strict_bool(ctx, v, "disabled must be a boolean")?,
                "dontExpirePassword" => {
                    dont_expire_password =
                        read_strict_bool(ctx, v, "dontExpirePassword must be a boolean")?
                }
                _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
            }
            Ok(())
        })?;
        Ok(CreateUserOptions {
            name: name.ok_or_else(|| Exception::throw_type(ctx, "options.name is required"))?,
            password: password
                .ok_or_else(|| Exception::throw_type(ctx, "options.password is required"))?,
            full_name,
            comment,
            home_dir,
            disabled,
            dont_expire_password,
        })
    }

    fn parse_update_user_opts<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<UpdateUserOptions> {
        let mut opts = UpdateUserOptions::default();
        parse_required_options(ctx, val, "options must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "password" => {
                    opts.password = Some(Zeroizing::new(read_strict_str(
                        ctx,
                        v,
                        "password must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?))
                }
                "comment" => {
                    opts.comment = Some(read_strict_str(
                        ctx,
                        v,
                        "comment must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "homeDir" => {
                    opts.home_dir = Some(read_strict_str(
                        ctx,
                        v,
                        "homeDir must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "disabled" => {
                    opts.disabled = Some(read_strict_bool(ctx, v, "disabled must be a boolean")?)
                }
                _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
            }
            Ok(())
        })?;
        Ok(opts)
    }

    fn group_to_js<'js>(ctx: &Ctx<'js>, g: &LocalGroupInfo) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "name", g.name.as_str())?;
        set_opt_str(ctx, &obj, "comment", g.comment.as_deref())?;
        freeze_obj(ctx, obj)
    }

    fn members_to_js<'js>(ctx: &Ctx<'js>, items: &[LocalGroupMember]) -> Result<Value<'js>> {
        let arr = Array::new(ctx.clone())?;
        for (idx, m) in items.iter().enumerate() {
            let obj = new_null_obj(ctx)?;
            define_prop(&obj, "domainAndName", m.domain_and_name.as_str())?;
            arr.as_object().prop(
                idx as u32,
                Property::from(freeze_obj(ctx, obj)?)
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
        }
        freeze_native(ctx, arr.as_object())?;
        Ok(arr.into_value())
    }

    pub(in super::super) fn accounts_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
        let obj = new_null_obj(ctx)?;
        define_method(
            &obj,
            "isAvailable",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "isAvailable takes no arguments",
                        ));
                    }
                    Ok(accounts::is_available())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "listUsers",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if !a.0.is_empty() {
                            return Err(Exception::throw_type(ctx, "listUsers takes no arguments"));
                        }
                        run_async(ctx, accounts::list_users, |ctx, users| {
                            let arr = Array::new(ctx.clone())?;
                            for (idx, u) in users.iter().enumerate() {
                                arr.as_object().prop(
                                    idx as u32,
                                    Property::from(user_to_js(ctx, u)?)
                                        .writable()
                                        .enumerable()
                                        .configurable(),
                                )?;
                            }
                            freeze_native(ctx, arr.as_object())?;
                            Ok(arr.into_value())
                        })
                    })
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "listUsersSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listUsersSync takes no arguments",
                        ));
                    }
                    let users = accounts::list_users().map_err(|e| throw_win32_err(&ctx, &e))?;
                    let arr = Array::new(ctx.clone())?;
                    for (idx, u) in users.iter().enumerate() {
                        arr.as_object().prop(
                            idx as u32,
                            Property::from(user_to_js(&ctx, u)?)
                                .writable()
                                .enumerable()
                                .configurable(),
                        )?;
                    }
                    freeze_native(&ctx, arr.as_object())?;
                    Ok(arr.into_value())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "getUser",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "getUser takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || accounts::get_user(&name),
                            |ctx, o| match o {
                                Some(u) => user_to_js(ctx, &u),
                                None => Ok(Value::new_null(ctx.clone())),
                            },
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getUserSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "getUserSync takes 1 argument"));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    match accounts::get_user(&name).map_err(|e| throw_win32_err(&ctx, &e))? {
                        Some(u) => user_to_js(&ctx, &u),
                        None => Ok(Value::new_null(ctx.clone())),
                    }
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "createUser",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "createUser takes 1 argument"));
                        }
                        let opts = parse_create_user_opts(ctx, &a.0[0])?;
                        run_async(
                            ctx,
                            move || accounts::create_user(&opts),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "createUserSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "createUserSync takes 1 argument",
                        ));
                    }
                    let opts = parse_create_user_opts(&ctx, &a.0[0])?;
                    accounts::create_user(&opts).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "updateUser",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(ctx, "updateUser takes 2 arguments"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let opts = parse_update_user_opts(ctx, &a.0[1])?;
                        run_async(
                            ctx,
                            move || accounts::update_user(&name, &opts),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "updateUserSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "updateUserSync takes 2 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let opts = parse_update_user_opts(&ctx, &a.0[1])?;
                    accounts::update_user(&name, &opts).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "deleteUser",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "deleteUser takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || accounts::delete_user(&name),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "deleteUserSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "deleteUserSync takes 1 argument",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    accounts::delete_user(&name).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "listGroups",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if !a.0.is_empty() {
                            return Err(Exception::throw_type(
                                ctx,
                                "listGroups takes no arguments",
                            ));
                        }
                        run_async(ctx, accounts::list_groups, |ctx, groups| {
                            let arr = Array::new(ctx.clone())?;
                            for (idx, g) in groups.iter().enumerate() {
                                arr.as_object().prop(
                                    idx as u32,
                                    Property::from(group_to_js(ctx, g)?)
                                        .writable()
                                        .enumerable()
                                        .configurable(),
                                )?;
                            }
                            freeze_native(ctx, arr.as_object())?;
                            Ok(arr.into_value())
                        })
                    })
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "listGroupsSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listGroupsSync takes no arguments",
                        ));
                    }
                    let groups = accounts::list_groups().map_err(|e| throw_win32_err(&ctx, &e))?;
                    let arr = Array::new(ctx.clone())?;
                    for (idx, g) in groups.iter().enumerate() {
                        arr.as_object().prop(
                            idx as u32,
                            Property::from(group_to_js(&ctx, g)?)
                                .writable()
                                .enumerable()
                                .configurable(),
                        )?;
                    }
                    freeze_native(&ctx, arr.as_object())?;
                    Ok(arr.into_value())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "getGroup",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "getGroup takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || accounts::get_group(&name),
                            |ctx, o| match o {
                                Some(g) => group_to_js(ctx, &g),
                                None => Ok(Value::new_null(ctx.clone())),
                            },
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getGroupSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "getGroupSync takes 1 argument"));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    match accounts::get_group(&name).map_err(|e| throw_win32_err(&ctx, &e))? {
                        Some(g) => group_to_js(&ctx, &g),
                        None => Ok(Value::new_null(ctx.clone())),
                    }
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "createGroup",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.is_empty() || a.0.len() > 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                "createGroup takes 1 or 2 arguments",
                            ));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let comment = read_opt_str(
                            ctx,
                            a.0.get(1),
                            "comment must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || accounts::create_group(&name, comment.as_deref()),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "createGroupSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.is_empty() || a.0.len() > 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "createGroupSync takes 1 or 2 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let comment = read_opt_str(
                        &ctx,
                        a.0.get(1),
                        "comment must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    accounts::create_group(&name, comment.as_deref())
                        .map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "deleteGroup",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "deleteGroup takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || accounts::delete_group(&name),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "deleteGroupSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "deleteGroupSync takes 1 argument",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    accounts::delete_group(&name).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "listGroupMembers",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "listGroupMembers takes 1 argument",
                            ));
                        }
                        let group = read_strict_str(
                            ctx,
                            &a.0[0],
                            "group must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || accounts::list_group_members(&group),
                            |ctx, m| members_to_js(ctx, &m),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "listGroupMembersSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "listGroupMembersSync takes 1 argument",
                        ));
                    }
                    let group = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "group must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let m = accounts::list_group_members(&group)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    members_to_js(&ctx, &m)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "addGroupMember",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                "addGroupMember takes 2 arguments",
                            ));
                        }
                        let g = read_strict_str(
                            ctx,
                            &a.0[0],
                            "group must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let m = read_strict_str(
                            ctx,
                            &a.0[1],
                            "member must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || accounts::add_group_member(&g, &m),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "addGroupMemberSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "addGroupMemberSync takes 2 arguments",
                        ));
                    }
                    let g = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "group must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let m = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "member must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    accounts::add_group_member(&g, &m).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "removeGroupMember",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                "removeGroupMember takes 2 arguments",
                            ));
                        }
                        let g = read_strict_str(
                            ctx,
                            &a.0[0],
                            "group must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let m = read_strict_str(
                            ctx,
                            &a.0[1],
                            "member must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || accounts::remove_group_member(&g, &m),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "removeGroupMemberSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "removeGroupMemberSync takes 2 arguments",
                        ));
                    }
                    let g = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "group must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let m = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "member must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    accounts::remove_group_member(&g, &m).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        freeze_native(ctx, &obj)?;
        Ok(obj)
    }

    // ---- vael:win32/shortcut helpers ----

    fn parse_create_shortcut_opts<'js>(
        ctx: &Ctx<'js>,
        val: &Value<'js>,
    ) -> Result<CreateShortcutOptions> {
        let mut lnk_path: Option<PathBuf> = None;
        let mut target: Option<String> = None;
        let mut arguments: Option<String> = None;
        let mut working_dir: Option<String> = None;
        let mut description: Option<String> = None;
        let mut icon_location: Option<String> = None;
        let mut icon_index = 0i32;
        let mut hotkey = 0u16;
        let mut show_cmd = ShortcutShowCmd::Normal;
        parse_required_options(ctx, val, "options must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "lnkPath" => {
                    lnk_path = Some(PathBuf::from(read_strict_str(
                        ctx,
                        v,
                        "lnkPath must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?))
                }
                "target" => {
                    target = Some(read_strict_str(
                        ctx,
                        v,
                        "target must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "arguments" => {
                    arguments = Some(read_strict_str(
                        ctx,
                        v,
                        "arguments must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "workingDir" => {
                    working_dir = Some(read_strict_str(
                        ctx,
                        v,
                        "workingDir must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "description" => {
                    description = Some(read_strict_str(
                        ctx,
                        v,
                        "description must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "iconLocation" => {
                    icon_location = Some(read_strict_str(
                        ctx,
                        v,
                        "iconLocation must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "iconIndex" => {
                    icon_index = read_int_range(
                        ctx,
                        v,
                        i64::from(i32::MIN),
                        i64::from(i32::MAX),
                        "iconIndex must be a number",
                        "iconIndex out of i32 range",
                    )? as i32
                }
                "hotkey" => {
                    hotkey = read_int_range(
                        ctx,
                        v,
                        0,
                        i64::from(u16::MAX),
                        "hotkey must be a number",
                        "hotkey must be u16",
                    )? as u16
                }
                "showCmd" => {
                    let s = read_strict_str(ctx, v, "showCmd must be a string", 32)?;
                    show_cmd = match s.as_str() {
                        "normal" => ShortcutShowCmd::Normal,
                        "maximized" => ShortcutShowCmd::Maximized,
                        "minimized" => ShortcutShowCmd::Minimized,
                        _ => {
                            return Err(throw_coded_error(
                                ctx,
                                None,
                                "VAEL_WIN32_INVALID_ARGUMENT",
                                "showCmd must be 'normal', 'maximized', or 'minimized'",
                            ));
                        }
                    };
                }
                _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
            }
            Ok(())
        })?;
        Ok(CreateShortcutOptions {
            lnk_path: lnk_path
                .ok_or_else(|| Exception::throw_type(ctx, "options.lnkPath is required"))?,
            target: target
                .ok_or_else(|| Exception::throw_type(ctx, "options.target is required"))?,
            arguments,
            working_dir,
            description,
            icon_location,
            icon_index,
            hotkey,
            show_cmd,
        })
    }

    fn shortcut_to_js<'js>(ctx: &Ctx<'js>, s: &ShortcutInfo) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "path", s.path.as_str())?;
        define_prop(&obj, "target", s.target.as_str())?;
        define_prop(&obj, "arguments", s.arguments.as_str())?;
        define_prop(&obj, "workingDir", s.working_dir.as_str())?;
        define_prop(&obj, "description", s.description.as_str())?;
        define_prop(&obj, "iconLocation", s.icon_location.as_str())?;
        define_prop(&obj, "iconIndex", s.icon_index)?;
        define_prop(&obj, "hotkey", i32::from(s.hotkey))?;
        let cmd = match s.show_cmd {
            ShortcutShowCmd::Normal => "normal",
            ShortcutShowCmd::Maximized => "maximized",
            ShortcutShowCmd::Minimized => "minimized",
        };
        define_prop(&obj, "showCmd", cmd)?;
        freeze_obj(ctx, obj)
    }

    pub(in super::super) fn shortcut_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
        let obj = new_null_obj(ctx)?;
        define_method(
            &obj,
            "isAvailable",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "isAvailable takes no arguments",
                        ));
                    }
                    Ok(shortcut::is_available())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "create",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "create takes 1 argument"));
                        }
                        let opts = parse_create_shortcut_opts(ctx, &a.0[0])?;
                        run_async(
                            ctx,
                            move || shortcut::create(&opts),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "createSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "createSync takes 1 argument"));
                    }
                    let opts = parse_create_shortcut_opts(&ctx, &a.0[0])?;
                    shortcut::create(&opts).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "read",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "read takes 1 argument"));
                        }
                        let path = read_strict_str(
                            ctx,
                            &a.0[0],
                            "lnkPath must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || shortcut::read(PathBuf::from(path).as_path()),
                            |ctx, s| shortcut_to_js(ctx, &s),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "readSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "readSync takes 1 argument"));
                    }
                    let path = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "lnkPath must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let s = shortcut::read(PathBuf::from(path).as_path())
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    shortcut_to_js(&ctx, &s)
                },
            )?,
            1,
        )?;
        freeze_native(ctx, &obj)?;
        Ok(obj)
    }

    // ---- vael:win32/service helpers ----

    fn parse_start_type<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<ServiceStartType> {
        let s = read_strict_str(ctx, val, "startType must be a string", 32)?;
        match s.as_str() {
            "boot" => Ok(ServiceStartType::Boot),
            "system" => Ok(ServiceStartType::System),
            "auto" => Ok(ServiceStartType::Auto),
            "demand" => Ok(ServiceStartType::Demand),
            "disabled" => Ok(ServiceStartType::Disabled),
            _ => Err(throw_coded_error(
                ctx,
                None,
                "VAEL_WIN32_INVALID_ARGUMENT",
                "invalid startType",
            )),
        }
    }

    fn parse_service_state<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<ServiceState> {
        let s = read_strict_str(ctx, val, "targetState must be a string", 32)?;
        match s.as_str() {
            "stopped" => Ok(ServiceState::Stopped),
            "start-pending" => Ok(ServiceState::StartPending),
            "stop-pending" => Ok(ServiceState::StopPending),
            "running" => Ok(ServiceState::Running),
            "continue-pending" => Ok(ServiceState::ContinuePending),
            "pause-pending" => Ok(ServiceState::PausePending),
            "paused" => Ok(ServiceState::Paused),
            _ => Err(throw_coded_error(
                ctx,
                None,
                "VAEL_WIN32_INVALID_ARGUMENT",
                "invalid targetState",
            )),
        }
    }

    fn parse_create_service_opts<'js>(
        ctx: &Ctx<'js>,
        val: &Value<'js>,
    ) -> Result<CreateServiceOptions> {
        let mut name: Option<String> = None;
        let mut display_name: Option<String> = None;
        let mut binary_path: Option<String> = None;
        let mut start_type = ServiceStartType::Demand;
        let mut account: Option<String> = None;
        let mut password: Option<Zeroizing<String>> = None;
        parse_required_options(ctx, val, "options must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "name" => {
                    name = Some(read_strict_str(
                        ctx,
                        v,
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "displayName" => {
                    display_name = Some(read_strict_str(
                        ctx,
                        v,
                        "displayName must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "binaryPath" => {
                    binary_path = Some(read_strict_str(
                        ctx,
                        v,
                        "binaryPath must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "startType" => start_type = parse_start_type(ctx, v)?,
                "account" => {
                    account = Some(read_strict_str(
                        ctx,
                        v,
                        "account must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "password" => {
                    password = Some(Zeroizing::new(read_strict_str(
                        ctx,
                        v,
                        "password must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?))
                }
                _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
            }
            Ok(())
        })?;
        Ok(CreateServiceOptions {
            name: name.ok_or_else(|| Exception::throw_type(ctx, "options.name is required"))?,
            display_name,
            binary_path: binary_path
                .ok_or_else(|| Exception::throw_type(ctx, "options.binaryPath is required"))?,
            start_type,
            account,
            password,
        })
    }

    fn service_status_to_js<'js>(ctx: &Ctx<'js>, s: &ServiceStatus) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "name", s.name.as_str())?;
        set_opt_str(ctx, &obj, "displayName", s.display_name.as_deref())?;
        define_prop(&obj, "state", s.state.as_str())?;
        define_prop(&obj, "serviceType", f64::from(s.service_type))?;
        define_prop(&obj, "controlsAccepted", f64::from(s.controls_accepted))?;
        define_prop(&obj, "win32ExitCode", f64::from(s.win32_exit_code))?;
        define_prop(&obj, "serviceExitCode", f64::from(s.service_exit_code))?;
        define_prop(&obj, "checkPoint", f64::from(s.check_point))?;
        define_prop(&obj, "waitHintMs", f64::from(s.wait_hint_ms))?;
        set_opt_u64(ctx, &obj, "pid", s.pid.map(u64::from))?;
        freeze_obj(ctx, obj)
    }

    fn service_config_to_js<'js>(ctx: &Ctx<'js>, cfg: &ServiceConfig) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "name", cfg.name.as_str())?;
        define_prop(&obj, "displayName", cfg.display_name.as_str())?;
        define_prop(&obj, "binaryPath", cfg.binary_path.as_str())?;
        define_prop(&obj, "startType", cfg.start_type.as_str())?;
        define_prop(&obj, "errorControl", f64::from(cfg.error_control))?;
        define_prop(&obj, "serviceType", f64::from(cfg.service_type))?;
        set_opt_str(ctx, &obj, "loadOrderGroup", cfg.load_order_group.as_deref())?;
        set_opt_str(ctx, &obj, "account", cfg.account.as_deref())?;
        freeze_obj(ctx, obj)
    }

    pub(in super::super) fn service_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
        let obj = new_null_obj(ctx)?;
        define_method(
            &obj,
            "isAvailable",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "isAvailable takes no arguments",
                        ));
                    }
                    Ok(service::is_available())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "list",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if !a.0.is_empty() {
                            return Err(Exception::throw_type(ctx, "list takes no arguments"));
                        }
                        run_async(ctx, service::list, |ctx, list| {
                            let arr = Array::new(ctx.clone())?;
                            for (idx, s) in list.iter().enumerate() {
                                arr.as_object().prop(
                                    idx as u32,
                                    Property::from(service_status_to_js(ctx, s)?)
                                        .writable()
                                        .enumerable()
                                        .configurable(),
                                )?;
                            }
                            freeze_native(ctx, arr.as_object())?;
                            Ok(arr.into_value())
                        })
                    })
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "listSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(&ctx, "listSync takes no arguments"));
                    }
                    let list = service::list().map_err(|e| throw_win32_err(&ctx, &e))?;
                    let arr = Array::new(ctx.clone())?;
                    for (idx, s) in list.iter().enumerate() {
                        arr.as_object().prop(
                            idx as u32,
                            Property::from(service_status_to_js(&ctx, s)?)
                                .writable()
                                .enumerable()
                                .configurable(),
                        )?;
                    }
                    freeze_native(&ctx, arr.as_object())?;
                    Ok(arr.into_value())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "status",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "status takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || service::status(&name),
                            |ctx, s| service_status_to_js(ctx, &s),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "statusSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "statusSync takes 1 argument"));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let s = service::status(&name).map_err(|e| throw_win32_err(&ctx, &e))?;
                    service_status_to_js(&ctx, &s)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "config",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "config takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || service::config(&name),
                            |ctx, c| service_config_to_js(ctx, &c),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "configSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "configSync takes 1 argument"));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let c = service::config(&name).map_err(|e| throw_win32_err(&ctx, &e))?;
                    service_config_to_js(&ctx, &c)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "start",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.is_empty() || a.0.len() > 2 {
                            return Err(Exception::throw_type(ctx, "start takes 1 or 2 arguments"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let args = match a.0.get(1) {
                            Some(v) if !v.is_undefined() => read_string_array(
                                ctx,
                                v,
                                "args must be an array of strings",
                                MAX_SERVICE_ARGS,
                            )?,
                            _ => Vec::new(),
                        };
                        run_async(
                            ctx,
                            move || {
                                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                                service::start(&name, &refs)
                            },
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "startSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.is_empty() || a.0.len() > 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "startSync takes 1 or 2 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let args = match a.0.get(1) {
                        Some(v) if !v.is_undefined() => read_string_array(
                            &ctx,
                            v,
                            "args must be an array of strings",
                            MAX_SERVICE_ARGS,
                        )?,
                        _ => Vec::new(),
                    };
                    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                    service::start(&name, &refs).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "stop",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "stop takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || service::stop(&name),
                            |ctx, s| service_status_to_js(ctx, &s),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "stopSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "stopSync takes 1 argument"));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let s = service::stop(&name).map_err(|e| throw_win32_err(&ctx, &e))?;
                    service_status_to_js(&ctx, &s)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "restart",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.is_empty() || a.0.len() > 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                "restart takes 1 or 2 arguments",
                            ));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let ms = match a.0.get(1) {
                            Some(v) if !v.is_undefined() => read_int_range(
                                ctx,
                                v,
                                0,
                                i64::from(MAX_WAIT_TIMEOUT_MS),
                                "timeoutMs must be a number",
                                "timeoutMs must be between 0 and 300000",
                            )? as u32,
                            _ => 30_000,
                        };
                        run_async(
                            ctx,
                            move || service::restart(&name, ms),
                            |ctx, s| service_status_to_js(ctx, &s),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "restartSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.is_empty() || a.0.len() > 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "restartSync takes 1 or 2 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let ms = match a.0.get(1) {
                        Some(v) if !v.is_undefined() => read_int_range(
                            &ctx,
                            v,
                            0,
                            i64::from(MAX_WAIT_TIMEOUT_MS),
                            "timeoutMs must be a number",
                            "timeoutMs must be between 0 and 300000",
                        )? as u32,
                        _ => 30_000,
                    };
                    let s = service::restart(&name, ms).map_err(|e| throw_win32_err(&ctx, &e))?;
                    service_status_to_js(&ctx, &s)
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "create",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "create takes 1 argument"));
                        }
                        let opts = parse_create_service_opts(ctx, &a.0[0])?;
                        run_async(
                            ctx,
                            move || service::create(&opts),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "createSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "createSync takes 1 argument"));
                    }
                    let opts = parse_create_service_opts(&ctx, &a.0[0])?;
                    service::create(&opts).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "deleteService",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                "deleteService takes 1 argument",
                            ));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || service::delete(&name),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "deleteServiceSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "deleteServiceSync takes 1 argument",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    service::delete(&name).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "setStartType",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                "setStartType takes 2 arguments",
                            ));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let st = parse_start_type(ctx, &a.0[1])?;
                        run_async(
                            ctx,
                            move || service::set_start_type(&name, st),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "setStartTypeSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "setStartTypeSync takes 2 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let st = parse_start_type(&ctx, &a.0[1])?;
                    service::set_start_type(&name, st).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "waitForState",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "waitForState takes 2 or 3 arguments",
                            ));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let st = parse_service_state(ctx, &a.0[1])?;
                        let ms = match a.0.get(2) {
                            Some(v) if !v.is_undefined() => read_int_range(
                                ctx,
                                v,
                                0,
                                i64::from(MAX_WAIT_TIMEOUT_MS),
                                "timeoutMs must be a number",
                                "timeoutMs must be between 0 and 300000",
                            )? as u32,
                            _ => 30_000,
                        };
                        run_async(
                            ctx,
                            move || service::wait_for_state(&name, st, ms),
                            |ctx, s| service_status_to_js(ctx, &s),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "waitForStateSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "waitForStateSync takes 2 or 3 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let st = parse_service_state(&ctx, &a.0[1])?;
                    let ms = match a.0.get(2) {
                        Some(v) if !v.is_undefined() => read_int_range(
                            &ctx,
                            v,
                            0,
                            i64::from(MAX_WAIT_TIMEOUT_MS),
                            "timeoutMs must be a number",
                            "timeoutMs must be between 0 and 300000",
                        )? as u32,
                        _ => 30_000,
                    };
                    let s = service::wait_for_state(&name, st, ms)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    service_status_to_js(&ctx, &s)
                },
            )?,
            3,
        )?;
        freeze_native(ctx, &obj)?;
        Ok(obj)
    }

    // ---- vael:win32/scheduler helpers ----

    fn parse_trigger<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<TaskTrigger> {
        let mut kind: Option<String> = None;
        let mut start_boundary: Option<String> = None;
        let mut interval_days: Option<u32> = None;
        let mut weeks_interval: Option<u32> = None;
        let mut user_id: Option<String> = None;
        parse_required_options(ctx, val, "trigger must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "kind" => {
                    kind = Some(read_strict_str(
                        ctx,
                        v,
                        "trigger.kind must be a string",
                        32,
                    )?)
                }
                "startBoundary" => {
                    start_boundary = Some(read_strict_str(
                        ctx,
                        v,
                        "trigger.startBoundary must be a string",
                        128,
                    )?)
                }
                "intervalDays" => {
                    interval_days = Some(read_int_range(
                        ctx,
                        v,
                        1,
                        i64::from(u32::MAX),
                        "trigger.intervalDays must be a number",
                        "intervalDays must be >= 1",
                    )? as u32)
                }
                "weeksInterval" => {
                    weeks_interval = Some(read_int_range(
                        ctx,
                        v,
                        1,
                        i64::from(u32::MAX),
                        "trigger.weeksInterval must be a number",
                        "weeksInterval must be >= 1",
                    )? as u32)
                }
                "userId" => {
                    user_id = Some(read_strict_str(
                        ctx,
                        v,
                        "trigger.userId must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                _ => return Err(Exception::throw_type(ctx, "unknown property in trigger")),
            }
            Ok(())
        })?;
        match kind.as_deref() {
            Some("once") => Ok(TaskTrigger::Once {
                start_boundary: start_boundary.ok_or_else(|| {
                    Exception::throw_type(ctx, "trigger.startBoundary is required")
                })?,
            }),
            Some("daily") => Ok(TaskTrigger::Daily {
                start_boundary: start_boundary.ok_or_else(|| {
                    Exception::throw_type(ctx, "trigger.startBoundary is required")
                })?,
                interval_days: interval_days.unwrap_or(1),
            }),
            Some("weekly") => Ok(TaskTrigger::Weekly {
                start_boundary: start_boundary.ok_or_else(|| {
                    Exception::throw_type(ctx, "trigger.startBoundary is required")
                })?,
                weeks_interval: weeks_interval.unwrap_or(1),
            }),
            Some("at-logon") => Ok(TaskTrigger::AtLogon { user_id }),
            Some("at-startup") => Ok(TaskTrigger::AtStartup),
            _ => Err(throw_coded_error(
                ctx,
                None,
                "VAEL_WIN32_INVALID_ARGUMENT",
                "invalid trigger.kind",
            )),
        }
    }

    fn parse_register_task_opts<'js>(
        ctx: &Ctx<'js>,
        val: &Value<'js>,
    ) -> Result<RegisterTaskOptions> {
        let mut name: Option<String> = None;
        let mut command: Option<String> = None;
        let mut arguments: Option<String> = None;
        let mut working_dir: Option<String> = None;
        let mut description: Option<String> = None;
        let mut author: Option<String> = None;
        let mut user_id: Option<String> = None;
        let mut run_level_highest = false;
        let mut enabled = true;
        let mut trigger: Option<TaskTrigger> = None;
        parse_required_options(ctx, val, "options must be a plain object", |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "name" => {
                    name = Some(read_strict_str(
                        ctx,
                        v,
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "command" => {
                    command = Some(read_strict_str(
                        ctx,
                        v,
                        "command must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "arguments" => {
                    arguments = Some(read_strict_str(
                        ctx,
                        v,
                        "arguments must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "workingDir" => {
                    working_dir = Some(read_strict_str(
                        ctx,
                        v,
                        "workingDir must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "description" => {
                    description = Some(read_strict_str(
                        ctx,
                        v,
                        "description must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "author" => {
                    author = Some(read_strict_str(
                        ctx,
                        v,
                        "author must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "userId" => {
                    user_id = Some(read_strict_str(
                        ctx,
                        v,
                        "userId must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                "runLevelHighest" => {
                    run_level_highest =
                        read_strict_bool(ctx, v, "runLevelHighest must be a boolean")?
                }
                "enabled" => enabled = read_strict_bool(ctx, v, "enabled must be a boolean")?,
                "trigger" => trigger = Some(parse_trigger(ctx, v)?),
                _ => return Err(Exception::throw_type(ctx, "unknown property in options")),
            }
            Ok(())
        })?;
        Ok(RegisterTaskOptions {
            name: name.ok_or_else(|| Exception::throw_type(ctx, "options.name is required"))?,
            command: command
                .ok_or_else(|| Exception::throw_type(ctx, "options.command is required"))?,
            arguments,
            working_dir,
            description,
            author,
            user_id,
            run_level_highest,
            enabled,
            trigger: trigger
                .ok_or_else(|| Exception::throw_type(ctx, "options.trigger is required"))?,
        })
    }

    fn parse_register_force<'js>(ctx: &Ctx<'js>, val: Option<&Value<'js>>) -> Result<bool> {
        let mut force = true;
        parse_options(
            ctx,
            val,
            "registerOptions must be a plain object",
            |ctx, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "force" => {
                        force = read_strict_bool(ctx, v, "registerOptions.force must be a boolean")?
                    }
                    _ => {
                        return Err(Exception::throw_type(
                            ctx,
                            "unknown property in registerOptions",
                        ));
                    }
                }
                Ok(())
            },
        )?;
        Ok(force)
    }

    fn task_summaries_to_js<'js>(
        ctx: &Ctx<'js>,
        items: &[ScheduledTaskSummary],
    ) -> Result<Value<'js>> {
        let arr = Array::new(ctx.clone())?;
        for (idx, t) in items.iter().enumerate() {
            let obj = new_null_obj(ctx)?;
            define_prop(&obj, "name", t.name.as_str())?;
            set_opt_str(ctx, &obj, "nextRunTime", t.next_run_time.as_deref())?;
            set_opt_str(ctx, &obj, "status", t.status.as_deref())?;
            arr.as_object().prop(
                idx as u32,
                Property::from(freeze_obj(ctx, obj)?)
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
        }
        freeze_native(ctx, arr.as_object())?;
        Ok(arr.into_value())
    }

    fn task_info_to_js<'js>(ctx: &Ctx<'js>, t: &ScheduledTaskInfo) -> Result<Value<'js>> {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "name", t.name.as_str())?;
        set_opt_str(ctx, &obj, "command", t.command.as_deref())?;
        set_opt_str(ctx, &obj, "arguments", t.arguments.as_deref())?;
        set_opt_str(ctx, &obj, "workingDir", t.working_dir.as_deref())?;
        set_opt_str(ctx, &obj, "description", t.description.as_deref())?;
        set_opt_str(ctx, &obj, "author", t.author.as_deref())?;
        set_opt_str(ctx, &obj, "userId", t.user_id.as_deref())?;
        define_prop(&obj, "enabled", t.enabled)?;
        define_prop(&obj, "runLevelHighest", t.run_level_highest)?;
        define_prop(&obj, "rawXml", t.raw_xml.as_str())?;
        freeze_obj(ctx, obj)
    }

    pub(in super::super) fn scheduler_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
        let obj = new_null_obj(ctx)?;
        define_method(
            &obj,
            "isAvailable",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<bool> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(
                            &ctx,
                            "isAvailable takes no arguments",
                        ));
                    }
                    Ok(scheduler::is_available())
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "buildTaskXml",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<String> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "buildTaskXml takes 1 argument"));
                    }
                    let opts = parse_register_task_opts(&ctx, &a.0[0])?;
                    scheduler::build_task_xml(&opts).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "parseTaskXml",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "parseTaskXml takes 2 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let xml = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "xml must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let info = scheduler::parse_task_xml(&name, &xml)
                        .map_err(|e| throw_win32_err(&ctx, &e))?;
                    task_info_to_js(&ctx, &info)
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "list",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if !a.0.is_empty() {
                            return Err(Exception::throw_type(ctx, "list takes no arguments"));
                        }
                        run_async(ctx, scheduler::list, |ctx, items| {
                            task_summaries_to_js(ctx, &items)
                        })
                    })
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "listSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if !a.0.is_empty() {
                        return Err(Exception::throw_type(&ctx, "listSync takes no arguments"));
                    }
                    let items = scheduler::list().map_err(|e| throw_win32_err(&ctx, &e))?;
                    task_summaries_to_js(&ctx, &items)
                },
            )?,
            0,
        )?;
        define_method(
            &obj,
            "get",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "get takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || scheduler::get(&name),
                            |ctx, info| task_info_to_js(ctx, &info),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "getSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "getSync takes 1 argument"));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let info = scheduler::get(&name).map_err(|e| throw_win32_err(&ctx, &e))?;
                    task_info_to_js(&ctx, &info)
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "register",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.is_empty() || a.0.len() > 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                "register takes 1 or 2 arguments",
                            ));
                        }
                        let opts = parse_register_task_opts(ctx, &a.0[0])?;
                        let force = parse_register_force(ctx, a.0.get(1))?;
                        run_async(
                            ctx,
                            move || scheduler::register(&opts, force),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "registerSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.is_empty() || a.0.len() > 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "registerSync takes 1 or 2 arguments",
                        ));
                    }
                    let opts = parse_register_task_opts(&ctx, &a.0[0])?;
                    let force = parse_register_force(&ctx, a.0.get(1))?;
                    scheduler::register(&opts, force).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "registerXml",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() < 2 || a.0.len() > 3 {
                            return Err(Exception::throw_type(
                                ctx,
                                "registerXml takes 2 or 3 arguments",
                            ));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let xml = read_strict_str(
                            ctx,
                            &a.0[1],
                            "xml must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let force = parse_register_force(ctx, a.0.get(2))?;
                        run_async(
                            ctx,
                            move || scheduler::register_xml(&name, &xml, force),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "registerXmlSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() < 2 || a.0.len() > 3 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "registerXmlSync takes 2 or 3 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let xml = read_strict_str(
                        &ctx,
                        &a.0[1],
                        "xml must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let force = parse_register_force(&ctx, a.0.get(2))?;
                    scheduler::register_xml(&name, &xml, force)
                        .map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            3,
        )?;
        define_method(
            &obj,
            "deleteTask",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "deleteTask takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || scheduler::delete(&name),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "deleteTaskSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "deleteTaskSync takes 1 argument",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    scheduler::delete(&name).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "run",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "run takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || scheduler::run(&name),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "runSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "runSync takes 1 argument"));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    scheduler::run(&name).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "stop",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 1 {
                            return Err(Exception::throw_type(ctx, "stop takes 1 argument"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        run_async(
                            ctx,
                            move || scheduler::stop(&name),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "stopSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 1 {
                        return Err(Exception::throw_type(&ctx, "stopSync takes 1 argument"));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    scheduler::stop(&name).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            1,
        )?;
        define_method(
            &obj,
            "setEnabled",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if a.0.len() != 2 {
                            return Err(Exception::throw_type(ctx, "setEnabled takes 2 arguments"));
                        }
                        let name = read_strict_str(
                            ctx,
                            &a.0[0],
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?;
                        let en = read_strict_bool(ctx, &a.0[1], "enabled must be a boolean")?;
                        run_async(
                            ctx,
                            move || scheduler::set_enabled(&name, en),
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?,
            2,
        )?;
        define_method(
            &obj,
            "setEnabledSync",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, a: Rest<Value<'js>>| -> Result<()> {
                    if a.0.len() != 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            "setEnabledSync takes 2 arguments",
                        ));
                    }
                    let name = read_strict_str(
                        &ctx,
                        &a.0[0],
                        "name must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?;
                    let en = read_strict_bool(&ctx, &a.0[1], "enabled must be a boolean")?;
                    scheduler::set_enabled(&name, en).map_err(|e| throw_win32_err(&ctx, &e))
                },
            )?,
            2,
        )?;
        freeze_native(ctx, &obj)?;
        Ok(obj)
    }
}

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
pub(super) use host_modules::{
    accounts_object, cred_object, env_object, registry_object, scheduler_object, service_object,
    shortcut_object,
};

macro_rules! win32_module_def {
    ($name:ident, $spec:ident, $exports:ident, $field:ident) => {
        pub(super) struct $name;

        impl ModuleDef for $name {
            fn declare<'js>(decl: &rquickjs::module::Declarations<'js>) -> Result<()> {
                for name in $exports {
                    decl.declare(*name)?;
                }
                Ok(())
            }

            fn evaluate<'js>(
                ctx: &Ctx<'js>,
                exports: &rquickjs::module::Exports<'js>,
            ) -> Result<()> {
                let state = ctx
                    .userdata::<super::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let Some(obj) = state.$field.as_ref() else {
                    return Err(throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNSUPPORTED_PLATFORM",
                        concat!(
                            "module ",
                            stringify!($spec),
                            " is unavailable in this sandbox"
                        ),
                    ));
                };
                let object = obj.clone().restore(ctx)?;
                for name in $exports {
                    let val: Value<'js> = object.get(*name)?;
                    exports.export(*name, val)?;
                }
                Ok(())
            }
        }
    };
}

win32_module_def!(Win32PeModule, PE_SPECIFIER, PE_EXPORTS, win32_pe);

#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
win32_module_def!(Win32CredModule, CRED_SPECIFIER, CRED_EXPORTS, win32_cred);
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
win32_module_def!(
    Win32RegistryModule,
    REGISTRY_SPECIFIER,
    REGISTRY_EXPORTS,
    win32_registry
);
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
win32_module_def!(Win32EnvModule, ENV_SPECIFIER, ENV_EXPORTS, win32_env);
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
win32_module_def!(
    Win32AccountsModule,
    ACCOUNTS_SPECIFIER,
    ACCOUNTS_EXPORTS,
    win32_accounts
);
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
win32_module_def!(
    Win32ShortcutModule,
    SHORTCUT_SPECIFIER,
    SHORTCUT_EXPORTS,
    win32_shortcut
);
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
win32_module_def!(
    Win32ServiceModule,
    SERVICE_SPECIFIER,
    SERVICE_EXPORTS,
    win32_service
);
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
win32_module_def!(
    Win32SchedulerModule,
    SCHEDULER_SPECIFIER,
    SCHEDULER_EXPORTS,
    win32_scheduler
);
