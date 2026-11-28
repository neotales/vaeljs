//! Native `vael:ssh` bindings for QuickJS.
//!
//! All core SSH transport, mandatory host-key / `known_hosts` verification,
//! credential validation & `Zeroizing` wiping, bounded deadlines, handle
//! lifecycle, and `VAEL_SSH_*` error codes live in [`vaeljs_ssh_core`]. This
//! module builds one frozen registry object per context with the exports in
//! [`vaeljs_ssh_core::EXPORTS`] and shares that exact `connect` function across
//! `Vael.getBuiltInModule("vael:ssh")` and `import ... from "vael:ssh"`.

use std::path::Path;
use std::time::Duration;

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, TypedArray, Value,
    function::Rest,
    module::ModuleDef,
    object::{Accessor, Property},
    qjs,
};
use vaeljs_ssh_core::{
    AuthConfig, ConnectOptions, DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_EXEC_TIMEOUT_MS,
    DEFAULT_SFTP_MAX_BYTES, DEFAULT_SFTP_TIMEOUT_MS, HARD_MAX_SFTP_BYTES, HostTrust,
    MAX_AGENT_SOCKET_BYTES, MAX_COMMAND_BYTES, MAX_CONNECT_TIMEOUT_MS, MAX_EXEC_TIMEOUT_MS,
    MAX_HOST_BYTES, MAX_HOST_KEY_BYTES, MAX_KNOWN_HOSTS_BYTES, MAX_OUTPUT_BYTES,
    MAX_PASSPHRASE_BYTES, MAX_PASSWORD_BYTES, MAX_PRIVATE_KEY_BYTES, MAX_SFTP_DIR_ENTRIES,
    MAX_SFTP_PATH_BYTES, MAX_SFTP_TIMEOUT_MS, MAX_USERNAME_BYTES, SftpDirEntry, SftpStat,
    SftpTransferOptions, SftpTransferResult, SshError, Zeroizing, validate_host, validate_username,
};

use crate::native::{
    freeze_native, parse_options, set_null_proto, throw_coded_error, with_uint8_array_bytes_ex,
};

/// Creates the frozen public registry object for `vael:ssh`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set(
        "connect",
        Function::new(ctx.clone(), connect)?
            .with_name("connect")?
            .with_length(1)?,
    )?;
    object.set("MAX_COMMAND_BYTES", MAX_COMMAND_BYTES as f64)?;
    object.set("MAX_OUTPUT_BYTES", MAX_OUTPUT_BYTES as f64)?;
    object.set(
        "DEFAULT_CONNECT_TIMEOUT_MS",
        DEFAULT_CONNECT_TIMEOUT_MS as f64,
    )?;
    object.set("DEFAULT_EXEC_TIMEOUT_MS", DEFAULT_EXEC_TIMEOUT_MS as f64)?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

fn throw_ssh_error(ctx: &Ctx<'_>, error: SshError) -> rquickjs::Error {
    throw_coded_error(
        ctx,
        Some("SshError"),
        error.code().as_str(),
        &error.to_string(),
    )
}

fn limit_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_ssh_error(
        ctx,
        SshError::limit("SSH data exceeds a documented size limit"),
    )
}

fn argument_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_ssh_error(ctx, SshError::argument("an SSH option is invalid"))
}

struct CStringGuard(*mut qjs::JSContext, *const std::ffi::c_char);

impl Drop for CStringGuard {
    fn drop(&mut self) {
        unsafe { qjs::JS_FreeCString(self.0, self.1) };
    }
}

fn read_string_inner<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max: usize,
    on_too_long: impl FnOnce(&Ctx<'js>) -> rquickjs::Error,
    convert: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let raw = ctx.as_raw().as_ptr();
    let mut len: qjs::size_t = 0;
    let ptr = unsafe { qjs::JS_ToCStringLen2(raw, &mut len, value.as_raw(), false) };
    if ptr.is_null() {
        if ctx.has_exception() {
            return Err(rquickjs::Error::Exception);
        }
        return Err(throw_ssh_error(ctx, SshError::internal()));
    }
    let _guard = CStringGuard(raw, ptr);
    let byte_len = len as usize;
    if byte_len > max {
        return Err(on_too_long(ctx));
    }
    // SAFETY: `ptr` points to a NUL-terminated buffer of `byte_len` bytes valid
    // until `_guard` drops and calls `JS_FreeCString`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, byte_len) };
    let text = std::str::from_utf8(bytes).map_err(|_| argument_error(ctx))?;
    convert(text)
}

fn copy_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max: usize,
) -> Result<String> {
    read_string_inner(ctx, value, type_msg, max, limit_error, |text| {
        let mut out = String::new();
        out.try_reserve_exact(text.len())
            .map_err(|_| limit_error(ctx))?;
        out.push_str(text);
        Ok(out)
    })
}

fn require_string_arg<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> Result<()> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    Ok(())
}

fn read_sftp_path<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    on_too_long: fn(&Ctx<'js>) -> rquickjs::Error,
    invalid_reason: &'static str,
) -> Result<String> {
    let text = read_string_inner(
        ctx,
        value,
        type_msg,
        MAX_SFTP_PATH_BYTES,
        on_too_long,
        |text| {
            let mut out = String::new();
            out.try_reserve_exact(text.len())
                .map_err(|_| limit_error(ctx))?;
            out.push_str(text);
            Ok(out)
        },
    )?;
    if text.is_empty() || text.as_bytes().contains(&0) {
        return Err(throw_ssh_error(ctx, SshError::argument(invalid_reason)));
    }
    Ok(text)
}

fn copy_remote_path<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<String> {
    const REASON: &str =
        "remotePath must be a non-empty path of at most 4096 bytes without NUL bytes";
    read_sftp_path(
        ctx,
        value,
        "remotePath must be a string",
        |ctx| throw_ssh_error(ctx, SshError::argument(REASON)),
        REASON,
    )
}

fn copy_local_path<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<String> {
    read_sftp_path(
        ctx,
        value,
        "localPath must be a string",
        limit_error,
        "localPath must be a non-empty path without NUL bytes",
    )
}

fn optional_string<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    copy_string(ctx, value, type_msg, max).map(Some)
}

fn required_string<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<String> {
    optional_string(ctx, value, type_msg, max)?.ok_or_else(|| Exception::throw_type(ctx, type_msg))
}

fn optional_secret_string<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<Option<Zeroizing<String>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    read_string_inner(ctx, value, type_msg, max, limit_error, |text| {
        let mut out = Zeroizing::new(String::new());
        out.try_reserve_exact(text.len())
            .map_err(|_| limit_error(ctx))?;
        out.push_str(text);
        Ok(Some(out))
    })
}

fn copy_bytes<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max: usize,
) -> Result<Vec<u8>> {
    with_uint8_array_bytes_ex(
        ctx,
        value,
        type_msg,
        |ctx| Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds"),
        |slice, is_shared| {
            if is_shared {
                return Err(Exception::throw_type(
                    ctx,
                    "SharedArrayBuffer-backed Uint8Array is not supported",
                ));
            }
            if slice.len() > max {
                return Err(limit_error(ctx));
            }
            let mut out = Vec::new();
            out.try_reserve_exact(slice.len())
                .map_err(|_| limit_error(ctx))?;
            out.extend_from_slice(slice);
            Ok(out)
        },
    )
}

fn optional_bytes<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<Option<Vec<u8>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    copy_bytes(ctx, value, type_msg, max).map(Some)
}

fn optional_secret_bytes<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    type_msg: &str,
    max: usize,
) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    with_uint8_array_bytes_ex(
        ctx,
        value,
        type_msg,
        |ctx| Exception::throw_type(ctx, "Uint8Array buffer is detached or out of bounds"),
        |slice, is_shared| {
            if is_shared {
                return Err(Exception::throw_type(
                    ctx,
                    "SharedArrayBuffer-backed Uint8Array is not supported",
                ));
            }
            if slice.len() > max {
                return Err(limit_error(ctx));
            }
            let mut out = Zeroizing::new(Vec::new());
            out.try_reserve_exact(slice.len())
                .map_err(|_| limit_error(ctx))?;
            out.extend_from_slice(slice);
            Ok(Some(out))
        },
    )
}

fn optional_bool<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    default: bool,
    type_msg: &str,
) -> Result<bool> {
    let Some(value) = value else {
        return Ok(default);
    };
    if value.is_undefined() {
        return Ok(default);
    }
    value
        .as_bool()
        .ok_or_else(|| Exception::throw_type(ctx, type_msg))
}

fn optional_int_range<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    default: u64,
    min: u64,
    max: u64,
    name: &str,
) -> Result<u64> {
    let Some(value) = value else {
        return Ok(default);
    };
    if value.is_undefined() {
        return Ok(default);
    }
    if !value.is_number() {
        return Err(Exception::throw_type(
            ctx,
            &format!("{name} must be a number"),
        ));
    }
    let Some(num) = value.as_number() else {
        return Err(Exception::throw_type(
            ctx,
            &format!("{name} must be a number"),
        ));
    };
    if !num.is_finite() || num.fract() != 0.0 || num < min as f64 || num > max as f64 {
        return Err(Exception::throw_range(
            ctx,
            &format!("{name} must be an integer between {min} and {max}"),
        ));
    }
    Ok(num as u64)
}

fn optional_mode<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<Option<u32>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    optional_int_range(ctx, Some(value), 0, 0, 0o7777, "mode").map(|v| Some(v as u32))
}

#[derive(Default)]
struct RawConnectFields<'js> {
    host: Option<Value<'js>>,
    port: Option<Value<'js>>,
    username: Option<Value<'js>>,
    password: Option<Value<'js>>,
    private_key: Option<Value<'js>>,
    agent: Option<Value<'js>>,
    agent_socket: Option<Value<'js>>,
    passphrase: Option<Value<'js>>,
    host_key: Option<Value<'js>>,
    known_hosts: Option<Value<'js>>,
    connect_timeout_ms: Option<Value<'js>>,
    exec_timeout_ms: Option<Value<'js>>,
    sftp_timeout_ms: Option<Value<'js>>,
}

fn parse_connect_options<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<ConnectOptions> {
    if value.is_undefined() {
        return Err(Exception::throw_type(
            ctx,
            "connect takes one options object",
        ));
    }
    let mut fields = RawConnectFields::default();
    parse_options(
        ctx,
        Some(value),
        "connect takes one options object",
        |ctx, key, val| {
            match key {
                "host" => fields.host = Some(val.clone()),
                "port" => fields.port = Some(val.clone()),
                "username" => fields.username = Some(val.clone()),
                "password" => fields.password = Some(val.clone()),
                "privateKey" => fields.private_key = Some(val.clone()),
                "agent" => fields.agent = Some(val.clone()),
                "agentSocket" => fields.agent_socket = Some(val.clone()),
                "passphrase" => fields.passphrase = Some(val.clone()),
                "hostKey" => fields.host_key = Some(val.clone()),
                "knownHosts" => fields.known_hosts = Some(val.clone()),
                "connectTimeoutMs" => fields.connect_timeout_ms = Some(val.clone()),
                "execTimeoutMs" => fields.exec_timeout_ms = Some(val.clone()),
                "sftpTimeoutMs" => fields.sftp_timeout_ms = Some(val.clone()),
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        &format!("unknown SSH option `{key}`"),
                    ));
                }
            }
            Ok(())
        },
    )?;

    let host = required_string(
        ctx,
        fields.host.as_ref(),
        "host must be a string",
        MAX_HOST_BYTES,
    )?;
    validate_host(&host).map_err(|e| throw_ssh_error(ctx, e))?;
    let port = optional_int_range(ctx, fields.port.as_ref(), 22, 1, 65535, "port")? as u16;
    let username = required_string(
        ctx,
        fields.username.as_ref(),
        "username must be a string",
        MAX_USERNAME_BYTES,
    )?;
    validate_username(&username).map_err(|e| throw_ssh_error(ctx, e))?;

    let password = optional_secret_string(
        ctx,
        fields.password.as_ref(),
        "password must be a string",
        MAX_PASSWORD_BYTES,
    )?;
    let private_key = optional_secret_bytes(
        ctx,
        fields.private_key.as_ref(),
        "privateKey must be a Uint8Array",
        MAX_PRIVATE_KEY_BYTES,
    )?;
    let agent_explicit_false = fields
        .agent
        .as_ref()
        .is_some_and(|v| v.as_bool() == Some(false));
    let agent = optional_bool(ctx, fields.agent.as_ref(), false, "agent must be a boolean")?;
    let agent_socket = optional_string(
        ctx,
        fields.agent_socket.as_ref(),
        "agentSocket must be a string",
        MAX_AGENT_SOCKET_BYTES,
    )?;
    let passphrase = optional_secret_string(
        ctx,
        fields.passphrase.as_ref(),
        "passphrase must be a string",
        MAX_PASSPHRASE_BYTES,
    )?;
    if agent_explicit_false && agent_socket.is_some() {
        return Err(throw_ssh_error(ctx, SshError::AuthMethod));
    }
    let auth = AuthConfig::from_parts_with_agent_socket(
        password,
        private_key,
        agent,
        agent_socket,
        passphrase,
    )
    .map_err(|e| throw_ssh_error(ctx, e))?;

    let host_key = optional_bytes(
        ctx,
        fields.host_key.as_ref(),
        "hostKey must be a Uint8Array",
        MAX_HOST_KEY_BYTES,
    )?;
    let known_hosts = optional_string(
        ctx,
        fields.known_hosts.as_ref(),
        "knownHosts must be a string",
        MAX_KNOWN_HOSTS_BYTES,
    )?;
    let trust = HostTrust::from_parts(host_key.as_deref(), known_hosts.as_deref())
        .map_err(|e| throw_ssh_error(ctx, e))?;

    let connect_timeout = Duration::from_millis(optional_int_range(
        ctx,
        fields.connect_timeout_ms.as_ref(),
        DEFAULT_CONNECT_TIMEOUT_MS,
        1,
        MAX_CONNECT_TIMEOUT_MS,
        "connectTimeoutMs",
    )?);
    let exec_timeout = Duration::from_millis(optional_int_range(
        ctx,
        fields.exec_timeout_ms.as_ref(),
        DEFAULT_EXEC_TIMEOUT_MS,
        1,
        MAX_EXEC_TIMEOUT_MS,
        "execTimeoutMs",
    )?);
    let sftp_timeout = Duration::from_millis(optional_int_range(
        ctx,
        fields.sftp_timeout_ms.as_ref(),
        DEFAULT_SFTP_TIMEOUT_MS,
        1,
        MAX_SFTP_TIMEOUT_MS,
        "sftpTimeoutMs",
    )?);

    Ok(ConnectOptions::new(host, port, username, auth, trust)
        .with_connect_timeout(connect_timeout)
        .with_exec_timeout(exec_timeout)
        .with_sftp_timeout(sftp_timeout))
}

fn connect<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "connect takes exactly one argument",
        ));
    }
    let options = parse_connect_options(&ctx, &args.0[0])?;
    let id = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut ssh_state = state.ssh_state.borrow_mut();
        ssh_state
            .connect(options)
            .map_err(|e| throw_ssh_error(&ctx, e))?
    };
    build_connection_object(&ctx, id)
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

fn define_sftp_method<'js, F, P>(
    ctx: &Ctx<'js>,
    sftp: &Object<'js>,
    name: &'static str,
    arity: usize,
    handler: F,
) -> Result<()>
where
    F: rquickjs::function::IntoJsFunc<'js, P> + 'js,
{
    let func = Function::new(ctx.clone(), handler)?
        .with_name(name)?
        .with_length(arity)?;
    define_prop(sftp, name, func)
}

fn build_sftp_object<'js>(ctx: &Ctx<'js>, id: u32) -> Result<Object<'js>> {
    let sftp = Object::new(ctx.clone())?;
    set_null_proto(ctx, &sftp)?;
    define_sftp_method(ctx, &sftp, "stat", 1, move |ctx: Ctx<'js>, args| {
        sftp_stat(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "readDir", 1, move |ctx: Ctx<'js>, args| {
        sftp_read_dir(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "mkdir", 1, move |ctx: Ctx<'js>, args| {
        sftp_mkdir(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "remove", 1, move |ctx: Ctx<'js>, args| {
        sftp_remove(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "rmdir", 1, move |ctx: Ctx<'js>, args| {
        sftp_rmdir(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "upload", 2, move |ctx: Ctx<'js>, args| {
        sftp_upload(&ctx, id, args)
    })?;
    define_sftp_method(ctx, &sftp, "download", 2, move |ctx: Ctx<'js>, args| {
        sftp_download(&ctx, id, args)
    })?;
    freeze_native(ctx, &sftp)?;
    Ok(sftp)
}

fn build_connection_object<'js>(ctx: &Ctx<'js>, id: u32) -> Result<Object<'js>> {
    let conn = Object::new(ctx.clone())?;
    let exec_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
        exec_connection(&ctx, id, args)
    })?
    .with_name("exec")?
    .with_length(1)?;
    let close_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
        close_connection(&ctx, id, args)
    })?
    .with_name("close")?
    .with_length(0)?;
    let sftp_obj = build_sftp_object(ctx, id)?;
    conn.prop("exec", Property::from(exec_fn).writable().configurable())?;
    conn.prop("close", Property::from(close_fn).writable().configurable())?;
    conn.prop(
        "closed",
        Accessor::from(move |ctx: Ctx<'js>| is_connection_closed(&ctx, id)).configurable(),
    )?;
    conn.prop("sftp", Property::from(sftp_obj).writable().configurable())?;
    freeze_native(ctx, &conn)?;
    Ok(conn)
}

fn ensure_connection_open(ctx: &Ctx<'_>, id: u32) -> Result<()> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    if !state.ssh_state.borrow().is_open(id) {
        return Err(throw_ssh_error(ctx, SshError::Closed));
    }
    Ok(())
}

fn opt_u32_to_js<'js>(ctx: &Ctx<'js>, value: Option<u32>) -> Value<'js> {
    match value {
        Some(v) => Value::new_number(ctx.clone(), f64::from(v)),
        None => Value::new_null(ctx.clone()),
    }
}

const MAX_SAFE_INTEGER_U64: u64 = 9_007_199_254_740_991;

fn sftp_stat_to_js<'js>(ctx: &Ctx<'js>, stat: SftpStat) -> Result<Object<'js>> {
    if stat.size > MAX_SAFE_INTEGER_U64 {
        return Err(limit_error(ctx));
    }
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "size", stat.size as f64)?;
    define_prop(&obj, "isFile", stat.is_file)?;
    define_prop(&obj, "isDir", stat.is_dir)?;
    define_prop(&obj, "isSymlink", stat.is_symlink)?;
    define_prop(&obj, "permissions", opt_u32_to_js(ctx, stat.permissions))?;
    define_prop(&obj, "uid", opt_u32_to_js(ctx, stat.uid))?;
    define_prop(&obj, "gid", opt_u32_to_js(ctx, stat.gid))?;
    define_prop(&obj, "atime", opt_u32_to_js(ctx, stat.atime))?;
    define_prop(&obj, "mtime", opt_u32_to_js(ctx, stat.mtime))?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

fn sftp_dir_entries_to_js<'js>(ctx: &Ctx<'js>, entries: Vec<SftpDirEntry>) -> Result<Array<'js>> {
    if entries.len() > MAX_SFTP_DIR_ENTRIES {
        return Err(limit_error(ctx));
    }
    let array = Array::new(ctx.clone())?;
    for (idx, entry) in entries.into_iter().enumerate() {
        let item = Object::new(ctx.clone())?;
        set_null_proto(ctx, &item)?;
        define_prop(&item, "name", entry.name.as_str())?;
        define_prop(&item, "longName", entry.long_name.as_str())?;
        let stat = sftp_stat_to_js(ctx, entry.stat)?;
        define_prop(&item, "stat", stat)?;
        freeze_native(ctx, &item)?;
        array.as_object().prop(
            idx as u32,
            Property::from(item).writable().enumerable().configurable(),
        )?;
    }
    freeze_native(ctx, array.as_object())?;
    Ok(array)
}

fn sftp_transfer_result_to_js<'js>(
    ctx: &Ctx<'js>,
    result: SftpTransferResult,
) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "bytesTransferred", result.bytes_transferred as f64)?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

fn sftp_stat<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            ctx,
            "sftp.stat takes exactly one argument",
        ));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    let stat = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut ssh_state = state.ssh_state.borrow_mut();
        ssh_state
            .sftp_stat(id, &remote_path)
            .map_err(|e| throw_ssh_error(ctx, e))?
    };
    sftp_stat_to_js(ctx, stat)
}

fn sftp_read_dir<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            ctx,
            "sftp.readDir takes one or two arguments",
        ));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    let mut max_entries_val: Option<Value<'js>> = None;
    parse_options(
        ctx,
        args.0.get(1),
        "sftp.readDir options must be a plain object",
        |ctx, key, val| {
            match key {
                "maxEntries" => max_entries_val = Some(val.clone()),
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        &format!("unknown SFTP readDir option `{key}`"),
                    ));
                }
            }
            Ok(())
        },
    )?;
    let max_entries = match max_entries_val {
        Some(ref val) if !val.is_undefined() => Some(optional_int_range(
            ctx,
            Some(val),
            MAX_SFTP_DIR_ENTRIES as u64,
            1,
            MAX_SFTP_DIR_ENTRIES as u64,
            "maxEntries",
        )? as usize),
        _ => None,
    };
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    let entries = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut ssh_state = state.ssh_state.borrow_mut();
        ssh_state
            .sftp_read_dir(id, &remote_path, max_entries)
            .map_err(|e| throw_ssh_error(ctx, e))?
    };
    sftp_dir_entries_to_js(ctx, entries)
}

fn sftp_mkdir<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            ctx,
            "sftp.mkdir takes one or two arguments",
        ));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    let mut mode_val: Option<Value<'js>> = None;
    parse_options(
        ctx,
        args.0.get(1),
        "sftp.mkdir options must be a plain object",
        |ctx, key, val| {
            match key {
                "mode" => mode_val = Some(val.clone()),
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        &format!("unknown SFTP mkdir option `{key}`"),
                    ));
                }
            }
            Ok(())
        },
    )?;
    let mode = optional_mode(ctx, mode_val.as_ref())?;
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut ssh_state = state.ssh_state.borrow_mut();
    ssh_state
        .sftp_mkdir(id, &remote_path, mode)
        .map_err(|e| throw_ssh_error(ctx, e))
}

fn sftp_remove<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            ctx,
            "sftp.remove takes exactly one argument",
        ));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut ssh_state = state.ssh_state.borrow_mut();
    ssh_state
        .sftp_remove(id, &remote_path)
        .map_err(|e| throw_ssh_error(ctx, e))
}

fn sftp_rmdir<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            ctx,
            "sftp.rmdir takes exactly one argument",
        ));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut ssh_state = state.ssh_state.borrow_mut();
    ssh_state
        .sftp_rmdir(id, &remote_path)
        .map_err(|e| throw_ssh_error(ctx, e))
}

fn sftp_upload<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            ctx,
            "sftp.upload takes two or three arguments",
        ));
    }
    require_string_arg(ctx, &args.0[0], "localPath must be a string")?;
    require_string_arg(ctx, &args.0[1], "remotePath must be a string")?;
    let mut max_bytes_val: Option<Value<'js>> = None;
    let mut overwrite_val: Option<Value<'js>> = None;
    let mut mode_val: Option<Value<'js>> = None;
    let mut follow_symlinks_val: Option<Value<'js>> = None;
    parse_options(
        ctx,
        args.0.get(2),
        "sftp.upload options must be a plain object",
        |ctx, key, val| {
            match key {
                "maxBytes" => max_bytes_val = Some(val.clone()),
                "overwrite" => overwrite_val = Some(val.clone()),
                "mode" => mode_val = Some(val.clone()),
                "followSymlinks" => follow_symlinks_val = Some(val.clone()),
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        &format!("unknown SFTP upload option `{key}`"),
                    ));
                }
            }
            Ok(())
        },
    )?;
    let transfer_opts = SftpTransferOptions {
        max_bytes: optional_int_range(
            ctx,
            max_bytes_val.as_ref(),
            DEFAULT_SFTP_MAX_BYTES,
            1,
            HARD_MAX_SFTP_BYTES,
            "maxBytes",
        )?,
        overwrite: optional_bool(
            ctx,
            overwrite_val.as_ref(),
            true,
            "overwrite must be a boolean",
        )?,
        mode: optional_mode(ctx, mode_val.as_ref())?,
        follow_symlinks: optional_bool(
            ctx,
            follow_symlinks_val.as_ref(),
            false,
            "followSymlinks must be a boolean",
        )?,
    };
    ensure_connection_open(ctx, id)?;
    let local_path = copy_local_path(ctx, &args.0[0])?;
    let remote_path = copy_remote_path(ctx, &args.0[1])?;
    let result = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut ssh_state = state.ssh_state.borrow_mut();
        ssh_state
            .sftp_upload(id, Path::new(&local_path), &remote_path, &transfer_opts)
            .map_err(|e| throw_ssh_error(ctx, e))?
    };
    sftp_transfer_result_to_js(ctx, result)
}

fn sftp_download<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            ctx,
            "sftp.download takes two or three arguments",
        ));
    }
    require_string_arg(ctx, &args.0[0], "remotePath must be a string")?;
    require_string_arg(ctx, &args.0[1], "localPath must be a string")?;
    let mut max_bytes_val: Option<Value<'js>> = None;
    let mut overwrite_val: Option<Value<'js>> = None;
    parse_options(
        ctx,
        args.0.get(2),
        "sftp.download options must be a plain object",
        |ctx, key, val| {
            match key {
                "maxBytes" => max_bytes_val = Some(val.clone()),
                "overwrite" => overwrite_val = Some(val.clone()),
                _ => {
                    return Err(Exception::throw_type(
                        ctx,
                        &format!("unknown SFTP download option `{key}`"),
                    ));
                }
            }
            Ok(())
        },
    )?;
    let transfer_opts = SftpTransferOptions {
        max_bytes: optional_int_range(
            ctx,
            max_bytes_val.as_ref(),
            DEFAULT_SFTP_MAX_BYTES,
            1,
            HARD_MAX_SFTP_BYTES,
            "maxBytes",
        )?,
        overwrite: optional_bool(
            ctx,
            overwrite_val.as_ref(),
            true,
            "overwrite must be a boolean",
        )?,
        ..SftpTransferOptions::default()
    };
    ensure_connection_open(ctx, id)?;
    let remote_path = copy_remote_path(ctx, &args.0[0])?;
    let local_path = copy_local_path(ctx, &args.0[1])?;
    let result = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut ssh_state = state.ssh_state.borrow_mut();
        ssh_state
            .sftp_download(id, &remote_path, Path::new(&local_path), &transfer_opts)
            .map_err(|e| throw_ssh_error(ctx, e))?
    };
    sftp_transfer_result_to_js(ctx, result)
}

fn read_command<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Vec<u8>> {
    if value.is_string() {
        return Ok(copy_string(
            ctx,
            value,
            "command must be a string or Uint8Array",
            MAX_COMMAND_BYTES,
        )?
        .into_bytes());
    }
    copy_bytes(
        ctx,
        value,
        "command must be a string or Uint8Array",
        MAX_COMMAND_BYTES,
    )
}

fn exec_connection<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            ctx,
            "exec takes exactly one argument",
        ));
    }
    ensure_connection_open(ctx, id)?;
    let command = read_command(ctx, &args.0[0])?;
    let output = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut ssh_state = state.ssh_state.borrow_mut();
        ssh_state
            .exec(id, &command)
            .map_err(|e| throw_ssh_error(ctx, e))?
    };

    let stdout = match TypedArray::<u8>::new(ctx.clone(), output.stdout) {
        Ok(array) => array,
        Err(err) => {
            if let Some(state) = ctx.userdata::<super::vael::VaelState>() {
                state.ssh_state.borrow_mut().close(id);
            }
            return Err(err);
        }
    };
    let result = Object::new(ctx.clone())?;
    result.prop(
        "stdout",
        Property::from(stdout)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    result.prop(
        "status",
        Property::from(f64::from(output.status))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(result)
}

fn close_connection<'js>(ctx: &Ctx<'js>, id: u32, args: Rest<Value<'js>>) -> Result<()> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(ctx, "close takes no arguments"));
    }
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.ssh_state.borrow_mut().close(id);
    Ok(())
}

fn is_connection_closed(ctx: &Ctx<'_>, id: u32) -> Result<bool> {
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let is_open = state.ssh_state.borrow().is_open(id);
    Ok(!is_open)
}

/// The native QuickJS module served for `vael:ssh`.
pub(super) struct SshModule;

impl ModuleDef for SshModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_ssh_core::EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(ssh) = state.ssh.as_ref() else {
            return Err(rquickjs::Error::Unknown);
        };
        let object = ssh.clone().restore(ctx)?;
        for name in vaeljs_ssh_core::EXPORTS {
            let value: Value<'js> = object.get(*name)?;
            exports.export(*name, value)?;
        }
        Ok(())
    }
}
