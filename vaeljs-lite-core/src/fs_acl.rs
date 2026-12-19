//! Native `vael:fs/acl` synchronous bindings for QuickJS.
//!
//! All POSIX mode, POSIX.1e ACL, extended attribute (`xattr`), and Windows
//! DACL logic lives in [`vaeljs_std::fs::acl`]. This module wires synchronous
//! host functions into `fs_acl.js` (primordial-safe `AclError` class and
//! wrappers) and exports one frozen registry object shared across
//! `Vael.getBuiltInModule("vael:fs/acl")` and `import ... from "vael:fs/acl"`.

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, TypedArray, Value,
    function::Rest, module::ModuleDef, object::Property, qjs,
};
use vaeljs_std::fs::acl::{self, AclEntry, AclError, AclInfo, AclScheme, ModeInfo, SetAclOptions};

use crate::native::{
    define_own_method, freeze_native, new_null_proto_object, own_array_element, parse_options,
    set_null_proto, with_uint8_array_bytes,
};

/// Canonical module specifier for `vael:fs/acl`.
pub(super) const SPECIFIER: &str = acl::SPECIFIER;

/// Exact sorted named exports of `vael:fs/acl`.
pub(super) const EXPORTS: &[&str] = &[
    "AclError",
    "capabilities",
    "getAclSync",
    "getModeSync",
    "getXattrSync",
    "listXattrsSync",
    "removeXattrSync",
    "setAclSync",
    "setModeSync",
    "setXattrSync",
];

const FACTORY_SOURCE: &str = concat!("(\n", include_str!("fs_acl.js"), "\n)");
const MAX_ACL_ENTRIES: usize = 4096;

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

fn ok_result<'js>(ctx: &Ctx<'js>, value: impl rquickjs::IntoJs<'js>) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "ok", true)?;
    define_prop(&obj, "value", value)?;
    Ok(obj)
}

fn ok_unit<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    ok_result(ctx, Value::new_undefined(ctx.clone()))
}

fn err_permission<'js>(ctx: &Ctx<'js>, verb: &str) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "ok", false)?;
    define_prop(&obj, "code", "VAEL_PERMISSION_DENIED")?;
    define_prop(&obj, "message", format!("Permission denied: {verb}"))?;
    Ok(obj)
}

/// Checked-mode ACL path gate: resolves/anchors the path in Rust and
/// policy-checks it (`Read` for getters, `Metadata` for setters).
/// Returns `Ok(Ok(resolved))`, `Ok(Err(verb))` on denial, or propagates
/// a QuickJS error.
fn acl_checked_path<'js>(
    ctx: &Ctx<'js>,
    verb: vaeljs_module_policy::permissions::FsVerb,
    path: &str,
    follow_symlinks: bool,
    operation: &str,
) -> Result<std::result::Result<String, &'static str>> {
    let snap = crate::perm_state::snapshot(ctx);
    if snap.fast_path {
        return Ok(Ok(path.to_owned()));
    }
    match crate::perm_state::check_fs_host_snapshot_checked(
        &snap,
        verb,
        path,
        !follow_symlinks,
        "vael:fs/acl",
        operation,
    ) {
        Ok(resolved) => Ok(Ok(resolved.to_string_lossy().into_owned())),
        Err(denied) => Ok(Err(denied.verb.name())),
    }
}

fn err_result<'js>(ctx: &Ctx<'js>, err: &AclError) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "ok", false)?;
    define_prop(&obj, "code", err.code().as_str())?;
    define_prop(&obj, "message", err.to_string())?;
    Ok(obj)
}

/// Creates the frozen public registry object for `vael:fs/acl`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(FACTORY_SOURCE)?;
    let host = new_null_proto_object(ctx)?;
    define_own_method(
        ctx,
        &host,
        "capabilities",
        Function::new(ctx.clone(), host_capabilities)?,
        0,
    )?;
    define_own_method(
        ctx,
        &host,
        "getModeSync",
        Function::new(ctx.clone(), host_get_mode_sync)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "setModeSync",
        Function::new(ctx.clone(), host_set_mode_sync)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "getAclSync",
        Function::new(ctx.clone(), host_get_acl_sync)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "setAclSync",
        Function::new(ctx.clone(), host_set_acl_sync)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "listXattrsSync",
        Function::new(ctx.clone(), host_list_xattrs_sync)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "getXattrSync",
        Function::new(ctx.clone(), host_get_xattr_sync)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "setXattrSync",
        Function::new(ctx.clone(), host_set_xattr_sync)?,
        4,
    )?;
    define_own_method(
        ctx,
        &host,
        "removeXattrSync",
        Function::new(ctx.clone(), host_remove_xattr_sync)?,
        3,
    )?;
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

fn read_strict_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    surrogate_reason: &str,
) -> Result<std::result::Result<String, AclError>> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let js_str =
        JsString::from_value(value.clone()).map_err(|_| Exception::throw_type(ctx, type_msg))?;
    match js_str.to_string() {
        Ok(text) => Ok(Ok(text)),
        Err(rquickjs::Error::FromJs { .. } | rquickjs::Error::Utf8(_)) => {
            Ok(Err(AclError::invalid_argument(surrogate_reason)))
        }
        Err(other) => Err(other),
    }
}

fn read_path<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
) -> Result<std::result::Result<String, AclError>> {
    read_strict_string(
        ctx,
        value,
        type_msg,
        "path contains an unpaired UTF-16 surrogate",
    )
}

fn read_xattr_name<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<std::result::Result<String, AclError>> {
    read_strict_string(
        ctx,
        value,
        "name must be a string",
        "attribute name contains an unpaired UTF-16 surrogate",
    )
}

fn opt_bool<'js>(ctx: &Ctx<'js>, val: &Value<'js>, target: &mut bool, msg: &str) -> Result<()> {
    if val.is_undefined() {
        return Ok(());
    }
    let Some(b) = val.as_bool() else {
        return Err(Exception::throw_type(ctx, msg));
    };
    *target = b;
    Ok(())
}

fn parse_follow_symlinks_options<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<bool> {
    let mut follow_symlinks = false;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "followSymlinks" => opt_bool(
                ctx,
                val,
                &mut follow_symlinks,
                "options.followSymlinks must be a boolean",
            ),
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;
    Ok(follow_symlinks)
}

fn parse_set_acl_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
) -> Result<std::result::Result<SetAclOptions, AclError>> {
    let mut opts = SetAclOptions::default();
    let mut scheme_val: Option<Value<'js>> = None;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "followSymlinks" => opt_bool(
                ctx,
                val,
                &mut opts.follow_symlinks,
                "options.followSymlinks must be a boolean",
            ),
            "replace" => opt_bool(
                ctx,
                val,
                &mut opts.replace,
                "options.replace must be a boolean",
            ),
            "scheme" => {
                if !val.is_undefined() {
                    scheme_val = Some(val.clone());
                }
                Ok(())
            }
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;

    if let Some(val) = scheme_val {
        let raw = match read_strict_string(
            ctx,
            &val,
            "options.scheme must be a string",
            "options.scheme contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(err) => return Ok(Err(err)),
        };
        opts.scheme = Some(match raw.as_str() {
            "posix" => AclScheme::Posix,
            "windows" => AclScheme::Windows,
            _ => {
                return Ok(Err(AclError::invalid_argument(
                    "options.scheme must be 'posix' or 'windows'",
                )));
            }
        });
    }

    Ok(Ok(opts))
}

fn read_u32_exact<'js>(ctx: &Ctx<'js>, val: &Value<'js>, name: &str) -> Result<u32> {
    if !val.is_number() {
        return Err(Exception::throw_type(
            ctx,
            &format!("{name} must be a number"),
        ));
    }
    let Some(num) = val.as_number() else {
        return Err(Exception::throw_type(
            ctx,
            &format!("{name} must be a number"),
        ));
    };
    if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > f64::from(u32::MAX) {
        return Err(Exception::throw_range(
            ctx,
            &format!("{name} must be an unsigned 32-bit integer"),
        ));
    }
    Ok(num as u32)
}

fn parse_acl_entry<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<std::result::Result<AclEntry, AclError>> {
    if value.is_undefined() {
        return Err(Exception::throw_type(
            ctx,
            "each ACL entry must be a plain object",
        ));
    }
    let mut principal_val: Option<Value<'js>> = None;
    let mut allow = true;
    let mut read: Option<bool> = None;
    let mut write: Option<bool> = None;
    let mut execute: Option<bool> = None;
    let mut raw_mask: Option<u32> = None;

    parse_options(
        ctx,
        Some(value),
        "each ACL entry must be a plain object",
        |ctx, key, val| match key {
            "principal" => {
                if !val.is_undefined() {
                    principal_val = Some(val.clone());
                }
                Ok(())
            }
            "allow" => opt_bool(ctx, val, &mut allow, "entry.allow must be a boolean"),
            "read" => {
                let mut b = false;
                opt_bool(ctx, val, &mut b, "entry.read must be a boolean")?;
                if !val.is_undefined() {
                    read = Some(b);
                }
                Ok(())
            }
            "write" => {
                let mut b = false;
                opt_bool(ctx, val, &mut b, "entry.write must be a boolean")?;
                if !val.is_undefined() {
                    write = Some(b);
                }
                Ok(())
            }
            "execute" => {
                let mut b = false;
                opt_bool(ctx, val, &mut b, "entry.execute must be a boolean")?;
                if !val.is_undefined() {
                    execute = Some(b);
                }
                Ok(())
            }
            "rawMask" => {
                if !val.is_undefined() && !val.is_null() {
                    raw_mask = Some(read_u32_exact(ctx, val, "entry.rawMask")?);
                }
                Ok(())
            }
            _ => Err(Exception::throw_type(ctx, "unknown ACL entry key")),
        },
    )?;

    let principal_val = principal_val
        .ok_or_else(|| Exception::throw_type(ctx, "entry.principal must be a string"))?;
    let principal = match read_strict_string(
        ctx,
        &principal_val,
        "entry.principal must be a string",
        "entry.principal contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) => s,
        Err(err) => return Ok(Err(err)),
    };
    let read = read.ok_or_else(|| Exception::throw_type(ctx, "entry.read must be a boolean"))?;
    let write = write.ok_or_else(|| Exception::throw_type(ctx, "entry.write must be a boolean"))?;
    let execute =
        execute.ok_or_else(|| Exception::throw_type(ctx, "entry.execute must be a boolean"))?;

    Ok(Ok(AclEntry {
        principal,
        allow,
        read,
        write,
        execute,
        raw_mask,
    }))
}

fn opt_u32_to_js<'js>(ctx: &Ctx<'js>, val: Option<u32>) -> Value<'js> {
    match val {
        Some(v) => Value::new_number(ctx.clone(), f64::from(v)),
        None => Value::new_null(ctx.clone()),
    }
}

fn mode_info_to_js<'js>(ctx: &Ctx<'js>, info: ModeInfo) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "mode", f64::from(info.mode))?;
    define_prop(&obj, "permissions", f64::from(info.permissions))?;
    define_prop(&obj, "owner", opt_u32_to_js(ctx, info.owner))?;
    define_prop(&obj, "group", opt_u32_to_js(ctx, info.group))?;
    define_prop(&obj, "readonly", info.readonly)?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

fn acl_entry_to_js<'js>(ctx: &Ctx<'js>, entry: AclEntry) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "principal", entry.principal.as_str())?;
    define_prop(&obj, "allow", entry.allow)?;
    define_prop(&obj, "read", entry.read)?;
    define_prop(&obj, "write", entry.write)?;
    define_prop(&obj, "execute", entry.execute)?;
    define_prop(&obj, "rawMask", opt_u32_to_js(ctx, entry.raw_mask))?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

fn acl_info_to_js<'js>(ctx: &Ctx<'js>, info: AclInfo) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "scheme", info.scheme.as_str())?;
    define_prop(&obj, "mode", opt_u32_to_js(ctx, info.mode))?;
    let entries = Array::new(ctx.clone())?;
    for (idx, entry) in info.entries.into_iter().enumerate() {
        let js_entry = acl_entry_to_js(ctx, entry)?;
        entries.as_object().prop(
            idx as u32,
            Property::from(js_entry)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    freeze_native(ctx, entries.as_object())?;
    define_prop(&obj, "entries", entries)?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

fn host_capabilities<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(
            &ctx,
            "capabilities takes no arguments",
        ));
    }
    let caps = acl::capabilities();
    let obj = Object::new(ctx.clone())?;
    set_null_proto(&ctx, &obj)?;
    define_prop(&obj, "platform", caps.platform)?;
    define_prop(&obj, "posixMode", caps.posix_mode)?;
    define_prop(&obj, "posixAcl", caps.posix_acl)?;
    define_prop(&obj, "xattr", caps.xattr)?;
    define_prop(&obj, "windowsDacl", caps.windows_dacl)?;
    freeze_native(&ctx, &obj)?;
    Ok(obj)
}

fn host_get_mode_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "getModeSync takes one or two arguments",
        ));
    }
    let path = match read_path(&ctx, &args.0[0], "path must be a string")? {
        Ok(p) => p,
        Err(err) => return err_result(&ctx, &err),
    };
    let follow_symlinks = parse_follow_symlinks_options(&ctx, args.0.get(1))?;

    let path = match acl_checked_path(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        follow_symlinks,
        "getMode",
    )? {
        Ok(p) => p,
        Err(verb) => return err_permission(&ctx, verb),
    };
    match acl::get_mode(path, follow_symlinks) {
        Ok(info) => {
            let js_info = mode_info_to_js(&ctx, info)?;
            ok_result(&ctx, js_info)
        }
        Err(err) => err_result(&ctx, &err),
    }
}

fn host_set_mode_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "setModeSync takes two or three arguments",
        ));
    }
    let path = match read_path(&ctx, &args.0[0], "path must be a string")? {
        Ok(p) => p,
        Err(err) => return err_result(&ctx, &err),
    };
    let mode = read_u32_exact(&ctx, &args.0[1], "mode")?;
    let follow_symlinks = parse_follow_symlinks_options(&ctx, args.0.get(2))?;

    let path = match acl_checked_path(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        follow_symlinks,
        "setMode",
    )? {
        Ok(p) => p,
        Err(verb) => return err_permission(&ctx, verb),
    };
    match acl::set_mode(path, mode, follow_symlinks) {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_result(&ctx, &err),
    }
}

fn host_get_acl_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "getAclSync takes one or two arguments",
        ));
    }
    let path = match read_path(&ctx, &args.0[0], "path must be a string")? {
        Ok(p) => p,
        Err(err) => return err_result(&ctx, &err),
    };
    let follow_symlinks = parse_follow_symlinks_options(&ctx, args.0.get(1))?;

    let path = match acl_checked_path(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        follow_symlinks,
        "getAcl",
    )? {
        Ok(p) => p,
        Err(verb) => return err_permission(&ctx, verb),
    };
    match acl::get_acl(path, follow_symlinks) {
        Ok(info) => {
            let js_info = acl_info_to_js(&ctx, info)?;
            ok_result(&ctx, js_info)
        }
        Err(err) => err_result(&ctx, &err),
    }
}

fn host_set_acl_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "setAclSync takes two or three arguments",
        ));
    }
    let path = match read_path(&ctx, &args.0[0], "path must be a string")? {
        Ok(p) => p,
        Err(err) => return err_result(&ctx, &err),
    };
    let arr_val = &args.0[1];
    if !arr_val.is_object() || arr_val.is_proxy() || !unsafe { qjs::JS_IsArray(arr_val.as_raw()) } {
        return Err(Exception::throw_type(&ctx, "entries must be an array"));
    }
    let arr = arr_val
        .as_array()
        .ok_or_else(|| Exception::throw_type(&ctx, "entries must be an array"))?;

    if arr.len() > MAX_ACL_ENTRIES {
        return err_result(
            &ctx,
            &AclError::limit_exceeded("ACL entry count exceeds 4096 limit"),
        );
    }

    let mut entries = Vec::with_capacity(arr.len());
    for i in 0..arr.len() as u32 {
        let Some(elem) = own_array_element(&ctx, arr, i, "entry element must not use an accessor")?
        else {
            return Err(Exception::throw_type(
                &ctx,
                "each ACL entry must be a plain object",
            ));
        };
        match parse_acl_entry(&ctx, &elem)? {
            Ok(entry) => entries.push(entry),
            Err(err) => return err_result(&ctx, &err),
        }
    }

    let opts = match parse_set_acl_options(&ctx, args.0.get(2))? {
        Ok(opts) => opts,
        Err(err) => return err_result(&ctx, &err),
    };

    let follow = opts.follow_symlinks;
    let path = match acl_checked_path(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        follow,
        "setAcl",
    )? {
        Ok(p) => p,
        Err(verb) => return err_permission(&ctx, verb),
    };
    match acl::set_acl(path, &entries, opts) {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_result(&ctx, &err),
    }
}

fn host_list_xattrs_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "listXattrsSync takes one or two arguments",
        ));
    }
    let path = match read_path(&ctx, &args.0[0], "path must be a string")? {
        Ok(p) => p,
        Err(err) => return err_result(&ctx, &err),
    };
    let follow_symlinks = parse_follow_symlinks_options(&ctx, args.0.get(1))?;

    let path = match acl_checked_path(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        follow_symlinks,
        "listXattrs",
    )? {
        Ok(p) => p,
        Err(verb) => return err_permission(&ctx, verb),
    };
    match acl::list_xattrs(path, follow_symlinks) {
        Ok(names) => {
            let out = Array::new(ctx.clone())?;
            for (idx, name) in names.into_iter().enumerate() {
                out.as_object().prop(
                    idx as u32,
                    Property::from(name.as_str())
                        .writable()
                        .enumerable()
                        .configurable(),
                )?;
            }
            ok_result(&ctx, out)
        }
        Err(err) => err_result(&ctx, &err),
    }
}

fn host_get_xattr_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "getXattrSync takes two or three arguments",
        ));
    }
    let path = match read_path(&ctx, &args.0[0], "path must be a string")? {
        Ok(p) => p,
        Err(err) => return err_result(&ctx, &err),
    };
    let name = match read_xattr_name(&ctx, &args.0[1])? {
        Ok(n) => n,
        Err(err) => return err_result(&ctx, &err),
    };
    let follow_symlinks = parse_follow_symlinks_options(&ctx, args.0.get(2))?;

    let path = match acl_checked_path(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Read,
        &path,
        follow_symlinks,
        "getXattr",
    )? {
        Ok(p) => p,
        Err(verb) => return err_permission(&ctx, verb),
    };
    match acl::get_xattr(path, &name, follow_symlinks) {
        Ok(Some(bytes)) => {
            let ta = TypedArray::<u8>::new(ctx.clone(), bytes)?;
            ok_result(&ctx, ta)
        }
        Ok(None) => ok_result(&ctx, Value::new_null(ctx.clone())),
        Err(err) => err_result(&ctx, &err),
    }
}

fn host_set_xattr_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 3 || args.0.len() > 4 {
        return Err(Exception::throw_type(
            &ctx,
            "setXattrSync takes three or four arguments",
        ));
    }
    let path = match read_path(&ctx, &args.0[0], "path must be a string")? {
        Ok(p) => p,
        Err(err) => return err_result(&ctx, &err),
    };
    let name = match read_xattr_name(&ctx, &args.0[1])? {
        Ok(n) => n,
        Err(err) => return err_result(&ctx, &err),
    };
    let val = &args.0[2];
    let bytes = if val.is_string() {
        let text = match read_strict_string(
            &ctx,
            val,
            "value must be a Uint8Array or string",
            "attribute value contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(err) => return err_result(&ctx, &err),
        };
        if text.len() > acl::MAX_XATTR_SIZE {
            None
        } else {
            Some(text.into_bytes())
        }
    } else {
        // Pure-Rust alloc-failure marker inside the callback; the JS
        // RangeError is built only after the `&[u8]` borrow ends.
        enum CopyBytesError {
            AllocFailed,
        }
        let copied =
            with_uint8_array_bytes(&ctx, val, "value must be a Uint8Array or string", |slice| {
                if slice.len() > acl::MAX_XATTR_SIZE {
                    return Ok(Ok(None));
                }
                let mut out = Vec::new();
                if out.try_reserve_exact(slice.len()).is_err() {
                    return Ok(Err(CopyBytesError::AllocFailed));
                }
                out.extend_from_slice(slice);
                Ok(Ok(Some(out)))
            })?;
        match copied {
            Ok(bytes) => bytes,
            Err(CopyBytesError::AllocFailed) => {
                return Err(Exception::throw_range(
                    &ctx,
                    "value exceeds allocation limit",
                ));
            }
        }
    };

    let follow_symlinks = parse_follow_symlinks_options(&ctx, args.0.get(3))?;
    let Some(bytes) = bytes else {
        return err_result(
            &ctx,
            &AclError::limit_exceeded("extended attribute value exceeds 64 KiB limit"),
        );
    };

    let path = match acl_checked_path(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        follow_symlinks,
        "setXattr",
    )? {
        Ok(p) => p,
        Err(verb) => return err_permission(&ctx, verb),
    };
    match acl::set_xattr(path, &name, &bytes, follow_symlinks) {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_result(&ctx, &err),
    }
}

fn host_remove_xattr_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "removeXattrSync takes two or three arguments",
        ));
    }
    let path = match read_path(&ctx, &args.0[0], "path must be a string")? {
        Ok(p) => p,
        Err(err) => return err_result(&ctx, &err),
    };
    let name = match read_xattr_name(&ctx, &args.0[1])? {
        Ok(n) => n,
        Err(err) => return err_result(&ctx, &err),
    };
    let follow_symlinks = parse_follow_symlinks_options(&ctx, args.0.get(2))?;

    let path = match acl_checked_path(
        &ctx,
        vaeljs_module_policy::permissions::FsVerb::Metadata,
        &path,
        follow_symlinks,
        "removeXattr",
    )? {
        Ok(p) => p,
        Err(verb) => return err_permission(&ctx, verb),
    };
    match acl::remove_xattr(path, &name, follow_symlinks) {
        Ok(()) => ok_unit(&ctx),
        Err(err) => err_result(&ctx, &err),
    }
}

/// The native QuickJS module served for `vael:fs/acl`.
pub(super) struct FsAclModule;

impl ModuleDef for FsAclModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SPECIFIER, EXPORTS, false)
    }
}
