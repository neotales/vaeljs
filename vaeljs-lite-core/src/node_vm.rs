//! Same-runtime QuickJS contexts, without initializing any Vael host bindings.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};

use rquickjs::{
    Array, Context, Ctx, Error, Function, Object, Persistent, Result, String as JsString, Value,
    qjs,
};
use rquickjs::{
    function::{Args, This},
    object::Property,
};
use vaeljs_node_core::vm::{
    Deadlines, MAX_CONTEXTS, MAX_METADATA_BYTES, MAX_PARAMETERS, MAX_SANDBOX_KEYS,
    MAX_SCRIPT_BYTES, ORIGIN_PREFIX,
};

use crate::node_compat::throw_with_code;

type Roots = Persistent<Function<'static>>;

struct Realm {
    sandbox: Persistent<Object<'static>>,
    before: Option<Roots>,
    after: Option<Roots>,
    constructor: Roots,
    owner: Context,
}

/// Runtime userdata contains only an identity (not a strong root into QuickJS).
struct MainContext(NonNull<qjs::JSContext>);

// SAFETY: the pointer is only compared for identity; it does not borrow a
// Ctx or a JS value, and the parent context is held by Runtime.
unsafe impl<'js> rquickjs::JsLifetime<'js> for MainContext {
    type Changed<'to> = MainContext;
}

pub(super) struct VmState {
    runtime: rquickjs::Runtime,
    main: NonNull<qjs::JSContext>,
    main_constructor: RefCell<Option<Roots>>,
    stack_getter: RefCell<Option<Roots>>,
    realms: RefCell<Vec<Rc<Realm>>>,
    pending_realms: Cell<usize>,
    next_origin: Cell<u64>,
    deadlines: Rc<RefCell<Deadlines>>,
    external_interrupt: Box<dyn Fn() -> bool>,
}

impl VmState {
    pub(super) fn new(
        runtime: &rquickjs::Runtime,
        context: &Context,
        deadlines: Rc<RefCell<Deadlines>>,
        external_interrupt: Box<dyn Fn() -> bool>,
    ) -> Self {
        Self {
            runtime: runtime.clone(),
            main: context.as_raw(),
            main_constructor: RefCell::new(None),
            stack_getter: RefCell::new(None),
            realms: RefCell::default(),
            pending_realms: Cell::new(0),
            next_origin: Cell::new(0),
            deadlines,
            external_interrupt,
        }
    }

    pub(super) fn clear(&self) {
        self.realms.borrow_mut().clear();
        self.main_constructor.borrow_mut().take();
        self.stack_getter.borrow_mut().take();
    }

    fn find<'js>(&self, ctx: &Ctx<'js>, target: &Value<'js>) -> Option<Rc<Realm>> {
        self.realms.borrow().iter().find_map(|realm| {
            let sandbox = realm.sandbox.clone().restore(ctx).ok()?;
            (sandbox.as_value() == target).then(|| Rc::clone(realm))
        })
    }

    fn target<'js>(&self, ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Option<Rc<Realm>>> {
        if value.is_null() {
            Ok(None)
        } else {
            self.find(ctx, value).map(Some).ok_or_else(|| {
                coded(
                    ctx,
                    "ERR_INVALID_ARG_TYPE",
                    "Expected a contextified sandbox",
                )
            })
        }
    }

    fn create<'js>(&self, parent: &Ctx<'js>, sandbox: Value<'js>) -> Result<Object<'js>> {
        if let Some(existing) = self.find(parent, &sandbox) {
            return existing.sandbox.clone().restore(parent);
        }
        let _frame = self.enter(parent, 0)?;
        let pending = self.pending_realms.get();
        if self.realms.borrow().len() + pending >= MAX_CONTEXTS {
            return Err(coded(
                parent,
                "ERR_VM_CONTEXT_LIMIT",
                "Too many VM context allocations",
            ));
        }
        let sandbox = if sandbox.is_null() {
            None
        } else {
            Some(sandbox.into_object().ok_or_else(|| {
                coded(parent, "ERR_INVALID_ARG_TYPE", "Expected a sandbox object")
            })?)
        };
        self.pending_realms.set(pending + 1);
        struct Reservation<'a>(&'a Cell<usize>, usize);
        impl Drop for Reservation<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let _reservation = Reservation(&self.pending_realms, pending);
        let owner = new_realm(parent, &self.runtime)?;
        let guest = enter(parent, owner.as_raw());
        let global = guest.globals();
        // QuickJS-NG ships a few optional web conveniences with its standard
        // context. Guests get ECMAScript intrinsics, not the web surface.
        for key in [
            "atob",
            "btoa",
            "DOMException",
            "performance",
            "queueMicrotask",
        ] {
            global.remove(key)?;
        }
        let constructor = Persistent::save(&guest, global.get::<_, Function>("Function")?);
        let (sandbox, before, after) = if let Some(sandbox) = sandbox {
            let bootstrap: Function = eval(
                &guest,
                include_bytes!("node_vm_bridge.js"),
                &self.origin(parent)?,
                false,
            )?
            .into_function()
            .ok_or(Error::Unknown)?;
            let bridge: Object = bootstrap.call((sandbox.clone(), MAX_SANDBOX_KEYS))?;
            let before = Persistent::save(&guest, bridge.get::<_, Function>("before")?);
            let after = Persistent::save(&guest, bridge.get::<_, Function>("after")?);
            (sandbox, Some(before), Some(after))
        } else {
            (global, None, None)
        };
        // Sandbox proxies can reenter context creation through their traps.
        // Keep the first successfully contextified identity if that happens.
        if self.find(parent, sandbox.as_value()).is_some() {
            return Ok(sandbox);
        }
        self.realms.borrow_mut().push(Rc::new(Realm {
            sandbox: Persistent::save(parent, sandbox.clone()),
            before,
            after,
            constructor,
            owner,
        }));
        Ok(sandbox)
    }

    fn origin(&self, ctx: &Ctx<'_>) -> Result<std::ffi::CString> {
        let serial = self.next_origin.get();
        self.next_origin.set(
            serial
                .checked_add(1)
                .ok_or_else(|| coded(ctx, "ERR_OUT_OF_RANGE", "VM origin counter exhausted"))?,
        );
        Ok(std::ffi::CString::new(format!("{ORIGIN_PREFIX}{serial}"))
            .expect("numeric resource name"))
    }

    fn enter<'a>(&'a self, ctx: &Ctx<'_>, timeout: u32) -> Result<Frame<'a>> {
        let index = self.deadlines.borrow_mut().push(timeout);
        let index =
            index.ok_or_else(|| coded(ctx, "ERR_VM_RECURSION", "Too many nested VM calls"))?;
        Ok(Frame {
            deadlines: &self.deadlines,
            index,
            popped: false,
        })
    }

    fn stack_getter<'js>(&self, ctx: &Ctx<'js>) -> Result<Function<'js>> {
        let root = self.stack_getter.borrow().clone().ok_or(Error::Unknown)?;
        root.restore(ctx)
    }
}

struct Frame<'a> {
    deadlines: &'a RefCell<Deadlines>,
    index: usize,
    popped: bool,
}

impl Frame<'_> {
    fn pop(&mut self) -> bool {
        self.popped = true;
        self.deadlines.borrow_mut().pop(self.index)
    }
}

impl Drop for Frame<'_> {
    fn drop(&mut self) {
        if !self.popped {
            self.pop();
        }
    }
}

fn coded(ctx: &Ctx<'_>, code: &'static str, message: &str) -> Error {
    throw_with_code(ctx, None, Some(code), message)
}

fn new_realm(parent: &Ctx<'_>, runtime: &rquickjs::Runtime) -> Result<Context> {
    // SAFETY: the caller holds the parent's runtime lock through the active
    // Ctx. JS_NewContext takes no Rust lock and transfers one owned reference.
    let context = unsafe {
        NonNull::new(qjs::JS_NewContext(qjs::JS_GetRuntime(
            parent.as_raw().as_ptr(),
        )))
    }
    .ok_or(Error::Allocation)?;
    // SAFETY: the supplied runtime is the one that created parent; from_raw
    // takes the sole context reference and installs rquickjs' ContextOpaque.
    Ok(unsafe { Context::from_raw(context, runtime.clone()) })
}

fn enter<'js>(parent: &Ctx<'js>, raw: NonNull<qjs::JSContext>) -> Ctx<'js> {
    // SAFETY: raw is rooted by the runtime (main) or a locally held Realm;
    // Ctx::from_raw duplicates its reference with the active lock lifetime.
    unsafe {
        assert_eq!(
            qjs::JS_GetRuntime(parent.as_raw().as_ptr()),
            qjs::JS_GetRuntime(raw.as_ptr())
        );
        Ctx::from_raw(raw)
    }
}

fn bounded<'js>(
    ctx: &Ctx<'js>,
    value: JsString<'js>,
    limit: usize,
) -> Result<rquickjs::CString<'js>> {
    // SAFETY: reading the virtual own length of a primitive string cannot
    // run JS. Check the UTF-16 lower bound before allocating a UTF-8 copy.
    let length = unsafe {
        let raw = qjs::JS_GetPropertyStr(
            ctx.as_raw().as_ptr(),
            value.as_value().as_raw(),
            c"length".as_ptr(),
        );
        Value::from_raw(ctx.clone(), raw)
    };
    if length.is_exception() {
        return Err(Error::Exception);
    }
    let too_large = || {
        coded(
            ctx,
            "ERR_OUT_OF_RANGE",
            "VM source or metadata exceeds its byte limit",
        )
    };
    if length.as_int().is_none_or(|length| length as usize > limit) {
        return Err(too_large());
    }
    let text = value.to_cstring()?;
    if text.len() > limit {
        Err(too_large())
    } else {
        Ok(text)
    }
}

fn eval<'js>(
    ctx: &Ctx<'js>,
    code: &[u8],
    origin: &std::ffi::CStr,
    check: bool,
) -> Result<Value<'js>> {
    // Unlike CString::new, this preserves embedded NULs for the parser.
    let mut input = Vec::with_capacity(code.len() + 1);
    input.extend_from_slice(code);
    input.push(0);
    let flags = qjs::JS_EVAL_TYPE_GLOBAL
        | if check {
            qjs::JS_EVAL_FLAG_COMPILE_ONLY
        } else {
            0
        };
    // SAFETY: input and origin are NUL-terminated, live through JS_Eval, and
    // the returned owned value is transferred to Value exactly once.
    let value = unsafe {
        let raw = qjs::JS_Eval(
            ctx.as_raw().as_ptr(),
            input.as_ptr().cast(),
            code.len() as _,
            origin.as_ptr(),
            flags as i32,
        );
        Value::from_raw(ctx.clone(), raw)
    };
    if value.is_exception() {
        Err(Error::Exception)
    } else {
        Ok(value)
    }
}

fn sync(ctx: &Ctx<'_>, root: Option<&Roots>) -> Result<()> {
    if let Some(root) = root {
        root.clone().restore(ctx)?.call::<_, ()>(())?;
    }
    Ok(())
}

fn evaluate<'js>(
    ctx: &Ctx<'js>,
    code: &[u8],
    origin: &std::ffi::CStr,
    realm: Option<&Realm>,
) -> Result<Value<'js>> {
    sync(ctx, realm.and_then(|realm| realm.before.as_ref()))?;
    let after = realm.and_then(|realm| realm.after.as_ref());
    match eval(ctx, code, origin, false) {
        Ok(value) => {
            sync(ctx, after)?;
            Ok(value)
        }
        Err(Error::Exception) if after.is_some() => {
            let error = ctx.catch();
            // SAFETY: error is live under this runtime lock.
            if !unsafe { qjs::JS_IsUncatchableError(error.as_raw()) } && sync(ctx, after).is_err() {
                // Cleanup must not replace the original script exception.
                // An uncatchable cleanup interruption still belongs to the
                // runtime and must be propagated.
                let cleanup = ctx.catch();
                if unsafe { qjs::JS_IsUncatchableError(cleanup.as_raw()) } {
                    return Err(ctx.throw(cleanup));
                }
            }
            Err(ctx.throw(error))
        }
        Err(error) => Err(error),
    }
}

struct DisplayOptions<'js> {
    filename: JsString<'js>,
    line: i32,
    column: i32,
    enabled: bool,
}

impl<'js> DisplayOptions<'js> {
    fn read(ctx: &Ctx<'js>, filename: JsString<'js>, options: Array<'js>) -> Result<Self> {
        bounded(ctx, filename.clone(), MAX_METADATA_BYTES)?;
        Ok(Self {
            filename,
            line: options.get(0)?,
            column: options.get(1)?,
            enabled: options.get(2)?,
        })
    }

    fn annotate<T>(
        &self,
        vm: &VmState,
        ctx: &Ctx<'js>,
        result: Result<T>,
        resource: &str,
        wrapper_lines: i64,
    ) -> Result<T> {
        if !self.enabled || !matches!(result, Err(Error::Exception)) || !ctx.has_exception() {
            return result;
        }
        let error = ctx.catch();
        // SAFETY: this is the live exception from this entered runtime.
        if unsafe { qjs::JS_IsError(error.as_raw()) && !qjs::JS_IsUncatchableError(error.as_raw()) }
            && let Some(object) = error.as_object()
            && let Err(Error::Exception) = self.attach(vm, ctx, object, resource, wrapper_lines)
        {
            // Never replace the original exception with a diagnostic error.
            ctx.catch();
        }
        Err(ctx.throw(error))
    }

    fn attach(
        &self,
        vm: &VmState,
        ctx: &Ctx<'js>,
        error: &Object<'js>,
        resource: &str,
        wrapper_lines: i64,
    ) -> Result<()> {
        if has_own(ctx, error, c"vmLocation")? {
            return Ok(());
        }
        // QuickJS stores genuine Errors' stack in [[ErrorData]]. Call the
        // boot-captured native accessor, not any user-supplied `.stack`.
        let stack: Value = vm.stack_getter(ctx)?.call((This(error.clone()),))?;
        let Some(stack) = stack.into_string() else {
            return Ok(());
        };
        let stack = bounded(ctx, stack, 16 * 1024)?.validate()?;
        let frame = stack.as_str().lines().find_map(|line| {
            let frame = line.trim().strip_prefix("at ")?;
            let source = frame
                .rsplit_once(" (")
                .and_then(|(_, suffix)| suffix.strip_suffix(')'))
                .unwrap_or(frame);
            let (line, column) = source
                .strip_prefix(resource)?
                .strip_prefix(':')?
                .split_once(':')?;
            Some((
                i64::from(line.parse::<i32>().ok()?),
                i64::from(column.parse::<i32>().ok()?),
            ))
        });
        if let Some((line, column)) = frame {
            let line = line - wrapper_lines;
            let location = Object::new(ctx.clone())?;
            location.prop(
                "filename",
                Property::from(self.filename.clone()).enumerable(),
            )?;
            location.prop(
                "line",
                Property::from((line + i64::from(self.line)) as f64).enumerable(),
            )?;
            let column = column + if line == 1 { i64::from(self.column) } else { 0 };
            location.prop("column", Property::from(column as f64).enumerable())?;
            error.prop("vmLocation", Property::from(location).configurable())?;
        }
        Ok(())
    }
}

/// Keep the diagnostic read separate from authorization and avoid running an
/// accessor installed on the error or its prototypes.
fn has_own(ctx: &Ctx<'_>, object: &Object<'_>, key: &std::ffi::CStr) -> Result<bool> {
    // SAFETY: caller passed a real Error, not a Proxy. We only need property
    // presence, not descriptor values; the created atom is freed once.
    unsafe {
        let raw = ctx.as_raw().as_ptr();
        let atom = qjs::JS_NewAtom(raw, key.as_ptr());
        if atom == qjs::JS_ATOM_NULL {
            return Err(Error::Exception);
        }
        let status =
            qjs::JS_GetOwnProperty(raw, std::ptr::null_mut(), object.as_value().as_raw(), atom);
        qjs::JS_FreeAtom(raw, atom);
        if status < 0 {
            Err(Error::Exception)
        } else {
            Ok(status > 0)
        }
    }
}

fn state(ctx: &Ctx<'_>, handle: &Weak<VmState>) -> Result<Rc<VmState>> {
    handle
        .upgrade()
        .ok_or_else(|| coded(ctx, "ERR_INVALID_STATE", "VM runtime has closed"))
}

pub(super) fn install<'js>(ctx: &Ctx<'js>, host: &Object<'js>, vm: &Rc<VmState>) -> Result<()> {
    ctx.store_userdata(MainContext(ctx.as_raw()))
        .map_err(|_| Error::Unknown)?;
    *vm.main_constructor.borrow_mut() = Some(Persistent::save(
        ctx,
        ctx.globals().get::<_, Function>("Function")?,
    ));
    *vm.stack_getter.borrow_mut() = Some(Persistent::save(
        ctx,
        ctx.eval::<Function, _>("Object.getOwnPropertyDescriptor(Error.prototype, 'stack').get")?,
    ));

    let handle = Rc::downgrade(vm);
    host.set(
        "vmIsContext",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, value: Value<'js>| {
            Ok::<_, Error>(state(&ctx, &handle)?.find(&ctx, &value).is_some())
        })?,
    )?;
    let handle = Rc::downgrade(vm);
    host.set(
        "vmCreate",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  sandbox: Value<'js>,
                  name: JsString<'js>,
                  origin: JsString<'js>| {
                bounded(&ctx, name, MAX_METADATA_BYTES)?;
                bounded(&ctx, origin, MAX_METADATA_BYTES)?;
                state(&ctx, &handle)?.create(&ctx, sandbox)
            },
        )?,
    )?;
    let handle = Rc::downgrade(vm);
    host.set(
        "vmCheck",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  source: JsString<'js>,
                  display: JsString<'js>,
                  options: Array<'js>| {
                let vm = state(&ctx, &handle)?;
                let _frame = vm.enter(&ctx, 0)?;
                let display = DisplayOptions::read(&ctx, display, options)?;
                let code = bounded(&ctx, source, MAX_SCRIPT_BYTES)?;
                let target = enter(&ctx, vm.main);
                let origin = vm.origin(&ctx)?;
                let result = eval(&target, code.as_bytes(), &origin, true);
                display.annotate(&vm, &target, result, origin.to_str().unwrap(), 0)?;
                Ok::<_, Error>(())
            },
        )?,
    )?;
    let handle = Rc::downgrade(vm);
    host.set(
        "vmRun",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  source: JsString<'js>,
                  display: JsString<'js>,
                  options: Array<'js>,
                  target: Value<'js>,
                  timeout: u32| {
                let vm = state(&ctx, &handle)?;
                let display = DisplayOptions::read(&ctx, display, options)?;
                let code = bounded(&ctx, source, MAX_SCRIPT_BYTES)?;
                let realm = vm.target(&ctx, &target)?;
                let guest = enter(
                    &ctx,
                    realm.as_ref().map_or(vm.main, |realm| realm.owner.as_raw()),
                );
                let origin = vm.origin(&ctx)?;
                let mut frame = vm.enter(&ctx, timeout)?;
                let result = evaluate(&guest, code.as_bytes(), &origin, realm.as_deref());
                if frame.pop() && !(vm.external_interrupt)() {
                    if guest.has_exception() {
                        guest.catch();
                    }
                    return Err(coded(
                        &ctx,
                        "ERR_SCRIPT_EXECUTION_TIMEOUT",
                        "Script execution timed out",
                    ));
                }
                display.annotate(&vm, &guest, result, origin.to_str().unwrap(), 0)
            },
        )?,
    )?;
    let handle = Rc::downgrade(vm);
    host.set(
        "vmCompileFunction",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  body: JsString<'js>,
                  display: JsString<'js>,
                  options: Array<'js>,
                  target: Value<'js>,
                  params: Array<'js>,
                  extensions: Array<'js>| {
                let vm = state(&ctx, &handle)?;
                let _frame = vm.enter(&ctx, 0)?;
                let display = DisplayOptions::read(&ctx, display, options)?;
                let mut remaining =
                    MAX_SCRIPT_BYTES - bounded(&ctx, body.clone(), MAX_SCRIPT_BYTES)?.len();
                if !extensions.is_empty() {
                    return Err(coded(
                        &ctx,
                        "ERR_NOT_IMPLEMENTED",
                        "QuickJS does not support context extensions",
                    ));
                }
                let count = params.len();
                if count > MAX_PARAMETERS {
                    return Err(coded(
                        &ctx,
                        "ERR_OUT_OF_RANGE",
                        "Too many VM function parameters",
                    ));
                }
                let realm = vm.target(&ctx, &target)?;
                let guest = enter(
                    &ctx,
                    realm.as_ref().map_or(vm.main, |realm| realm.owner.as_raw()),
                );
                sync(
                    &guest,
                    realm.as_ref().and_then(|realm| realm.before.as_ref()),
                )?;
                let root = match &realm {
                    Some(realm) => realm.constructor.clone(),
                    None => vm.main_constructor.borrow().clone().ok_or(Error::Unknown)?,
                };
                let constructor = root.restore(&guest)?;
                let mut args = Args::new(guest.clone(), count + 1);
                for index in 0..count {
                    let param = params.get::<JsString>(index)?;
                    remaining -= bounded(&ctx, param.clone(), remaining)?.len();
                    args.push_arg(param)?;
                }
                args.push_arg(body)?;
                // QuickJS records Function bodies as <input>. The loader and CJS
                // authorization treat that engine resource as untrusted.
                let result = constructor.call_arg::<Function>(args);
                // The intrinsic Function constructor adds two wrapper lines
                // before the user's body. Only diagnostic positions use this.
                display.annotate(&vm, &guest, result, "<input>", 2)
            },
        )?,
    )?;
    Ok(())
}

pub(super) fn foreign_context(ctx: &Ctx<'_>) -> bool {
    ctx.userdata::<MainContext>()
        .is_some_and(|main| main.0 != ctx.as_raw())
}

pub(super) fn import_denied(ctx: &Ctx<'_>) -> Error {
    coded(
        ctx,
        "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING",
        "Dynamic import is not available to VM code",
    )
}
