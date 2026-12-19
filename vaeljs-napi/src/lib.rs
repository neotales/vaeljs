// Copyright 2018-2026 the Deno authors. MIT license.
//! Trusted local addon prototype. Not a sandbox.
#![allow(non_camel_case_types, non_upper_case_globals)]
#![allow(
    clippy::undocumented_unsafe_blocks,
    reason = "inherited Deno ABI code; see README safety model"
)]

use deno_core::{ExternalOpsTracker, OpState, V8CrossThreadTaskSpawner, V8TaskSpawner, op2, v8};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::{CStr, c_char, c_void},
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    rc::Rc,
    sync::{LazyLock, OnceLock},
};
use value::napi_value;
#[macro_use]
mod util;
mod async_work;
mod function;
mod js_native_api;
mod node_api;
mod scopes;
mod tsfn;
mod value;

/// Experimental ABI floor; this is not a claim of full Node.js conformance.
pub(crate) const ABI_VERSION: u32 = 1;

/// The Node-API version string reported by `process.versions.napi`.
///
/// `"1"` is the highest ABI version this bridge implements. VaelJS exposes it
/// only while native addons are authorized (`--allow-native` /
/// `RuntimeOptions::with_allow_native(true)`); it is absent otherwise and in
/// `node:worker_threads` runtimes.
pub const ABI_VERSION_STR: &str = "1";

macro_rules! exports {
    ($($module:ident::$symbol:ident,)*) => {
        // Every ABI wrapper must bind one of these markers at compile time.
        // The address array below checks the reverse direction.
        mod export_manifest {
            $(pub(super) const $symbol: () = ();)*
        }

        fn retain_exports() {
            // Observably reference every symbol, even with archive extraction and LTO.
            std::hint::black_box([$($module::$symbol as *const (),)*]);
        }
    }
}
include!("../exports.in");
pub(crate) type napi_status = i32;
pub(crate) type napi_env = *mut c_void;
pub(crate) type napi_callback_info = *mut c_void;
pub(crate) type napi_deferred = *mut c_void;
pub(crate) type napi_ref = *mut c_void;
pub(crate) type napi_threadsafe_function = *mut c_void;
pub(crate) type napi_handle_scope = *mut c_void;
pub(crate) type napi_callback_scope = *mut c_void;
pub(crate) type napi_escapable_handle_scope = *mut c_void;
pub(crate) type napi_async_work = *mut c_void;
pub(crate) type napi_async_context = *mut c_void;

pub(crate) const napi_ok: napi_status = 0;
pub(crate) const napi_invalid_arg: napi_status = 1;
pub(crate) const napi_object_expected: napi_status = 2;
pub(crate) const napi_string_expected: napi_status = 3;
pub(crate) const napi_name_expected: napi_status = 4;
pub(crate) const napi_function_expected: napi_status = 5;
pub(crate) const napi_number_expected: napi_status = 6;
pub(crate) const napi_boolean_expected: napi_status = 7;
pub(crate) const napi_array_expected: napi_status = 8;
pub(crate) const napi_generic_failure: napi_status = 9;
pub(crate) const napi_pending_exception: napi_status = 10;
pub(crate) const napi_cancelled: napi_status = 11;
pub(crate) const napi_escape_called_twice: napi_status = 12;
pub(crate) const napi_handle_scope_mismatch: napi_status = 13;
pub(crate) const napi_callback_scope_mismatch: napi_status = 14;
pub(crate) const napi_queue_full: napi_status = 15;
pub(crate) const napi_closing: napi_status = 16;
pub(crate) const napi_bigint_expected: napi_status = 17;
pub(crate) const napi_date_expected: napi_status = 18;
pub(crate) const napi_arraybuffer_expected: napi_status = 19;
pub(crate) const napi_detachable_arraybuffer_expected: napi_status = 20;
pub(crate) const napi_would_deadlock: napi_status = 21;
#[allow(dead_code, reason = "part of the Node-API ABI surface")]
pub(crate) const napi_no_external_buffers_allowed: napi_status = 22;
pub(crate) const napi_cannot_run_js: napi_status = 23;

pub(crate) static ERROR_MESSAGES: &[&CStr] = &[
    c"",
    c"Invalid argument",
    c"An object was expected",
    c"A string was expected",
    c"A string or symbol was expected",
    c"A function was expected",
    c"A number was expected",
    c"A boolean was expected",
    c"An array was expected",
    c"Unknown failure",
    c"An exception is pending",
    c"The async work item was cancelled",
    c"napi_escape_handle already called on scope",
    c"Invalid handle scope usage",
    c"Invalid callback scope usage",
    c"Thread-safe function queue is full",
    c"Thread-safe function handle is closing",
    c"A bigint was expected",
    c"A date was expected",
    c"An arraybuffer was expected",
    c"A detachable arraybuffer was expected",
    c"Main thread would deadlock",
    c"External buffers are not allowed",
    c"Cannot run JavaScript",
];

pub(crate) const NAPI_AUTO_LENGTH: usize = usize::MAX;

/// `nm_version` value used by Node-API (N-API) modules. Legacy V8/nan addons
/// registered via `node_module_register` use `NODE_MODULE_VERSION` instead.
pub(crate) const NAPI_MODULE_VERSION: i32 = 1;

thread_local! {
    // LoadLibrary initializers can call napi_module_register under the loader
    // lock. Keep this slot const-initialized and free of destructors or locks.
    static REGISTRATION: Cell<Registration> = const { Cell::new(Registration::Inactive) };
}

#[derive(Clone, Copy)]
enum Registration {
    Inactive,
    Empty,
    Addon(napi_addon_register_func),
    Invalid,
}

type napi_addon_register_func =
    unsafe extern "C" fn(env: napi_env, exports: napi_value) -> napi_value;

#[repr(C)]
#[derive(Clone)]
pub(crate) struct NapiModule {
    pub(crate) nm_version: i32,
    pub(crate) nm_flags: u32,
    nm_filename: *const c_char,
    pub(crate) nm_register_func: Option<napi_addon_register_func>,
    nm_modname: *const c_char,
    nm_priv: *mut c_void,
    reserved: [*mut c_void; 4],
}

pub(crate) type napi_valuetype = i32;

pub(crate) const napi_undefined: napi_valuetype = 0;
pub(crate) const napi_null: napi_valuetype = 1;
pub(crate) const napi_boolean: napi_valuetype = 2;
pub(crate) const napi_number: napi_valuetype = 3;
pub(crate) const napi_string: napi_valuetype = 4;
pub(crate) const napi_symbol: napi_valuetype = 5;
pub(crate) const napi_object: napi_valuetype = 6;
pub(crate) const napi_function: napi_valuetype = 7;
pub(crate) const napi_external: napi_valuetype = 8;
pub(crate) const napi_bigint: napi_valuetype = 9;

pub(crate) type napi_threadsafe_function_release_mode = i32;

#[allow(dead_code, reason = "part of the Node-API ABI surface")]
pub(crate) const napi_tsfn_release: napi_threadsafe_function_release_mode = 0;
pub(crate) const napi_tsfn_abort: napi_threadsafe_function_release_mode = 1;

pub(crate) type napi_threadsafe_function_call_mode = i32;

#[allow(dead_code, reason = "part of the Node-API ABI surface")]
pub(crate) const napi_tsfn_nonblocking: napi_threadsafe_function_call_mode = 0;
pub(crate) const napi_tsfn_blocking: napi_threadsafe_function_call_mode = 1;

pub(crate) type napi_key_collection_mode = i32;

pub(crate) const napi_key_include_prototypes: napi_key_collection_mode = 0;
pub(crate) const napi_key_own_only: napi_key_collection_mode = 1;

pub(crate) type napi_key_filter = i32;

#[allow(dead_code, reason = "part of the Node-API ABI surface")]
pub(crate) const napi_key_all_properties: napi_key_filter = 0;
pub(crate) const napi_key_writable: napi_key_filter = 1;
pub(crate) const napi_key_enumerable: napi_key_filter = 1 << 1;
pub(crate) const napi_key_configurable: napi_key_filter = 1 << 2;
pub(crate) const napi_key_skip_strings: napi_key_filter = 1 << 3;
pub(crate) const napi_key_skip_symbols: napi_key_filter = 1 << 4;

pub(crate) type napi_key_conversion = i32;

pub(crate) const napi_key_keep_numbers: napi_key_conversion = 0;
pub(crate) const napi_key_numbers_to_strings: napi_key_conversion = 1;

pub(crate) type napi_typedarray_type = i32;

pub(crate) const napi_int8_array: napi_typedarray_type = 0;
pub(crate) const napi_uint8_array: napi_typedarray_type = 1;
pub(crate) const napi_uint8_clamped_array: napi_typedarray_type = 2;
pub(crate) const napi_int16_array: napi_typedarray_type = 3;
pub(crate) const napi_uint16_array: napi_typedarray_type = 4;
pub(crate) const napi_int32_array: napi_typedarray_type = 5;
pub(crate) const napi_uint32_array: napi_typedarray_type = 6;
pub(crate) const napi_float32_array: napi_typedarray_type = 7;
pub(crate) const napi_float64_array: napi_typedarray_type = 8;
pub(crate) const napi_bigint64_array: napi_typedarray_type = 9;
pub(crate) const napi_biguint64_array: napi_typedarray_type = 10;
pub(crate) const napi_float16_array: napi_typedarray_type = 11;

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct napi_type_tag {
    pub(crate) lower: u64,
    pub(crate) upper: u64,
}

pub(crate) type napi_callback =
    unsafe extern "C" fn(env: napi_env, info: napi_callback_info) -> napi_value<'static>;

pub(crate) type napi_finalize =
    unsafe extern "C" fn(env: napi_env, data: *mut c_void, finalize_hint: *mut c_void);

pub(crate) type napi_async_execute_callback =
    unsafe extern "C" fn(env: napi_env, data: *mut c_void);

pub(crate) type napi_async_complete_callback =
    unsafe extern "C" fn(env: napi_env, status: napi_status, data: *mut c_void);

pub(crate) type napi_threadsafe_function_call_js = unsafe extern "C" fn(
    env: napi_env,
    js_callback: napi_value,
    context: *mut c_void,
    data: *mut c_void,
);

pub(crate) type napi_cleanup_hook = unsafe extern "C" fn(data: *mut c_void);

pub(crate) type napi_property_attributes = i32;

#[allow(dead_code, reason = "part of the Node-API ABI surface")]
pub(crate) const napi_default: napi_property_attributes = 0;
pub(crate) const napi_writable: napi_property_attributes = 1 << 0;
pub(crate) const napi_enumerable: napi_property_attributes = 1 << 1;
pub(crate) const napi_configurable: napi_property_attributes = 1 << 2;
pub(crate) const napi_static: napi_property_attributes = 1 << 10;
#[allow(dead_code, reason = "part of the Node-API ABI surface")]
pub(crate) const napi_default_method: napi_property_attributes = napi_writable | napi_configurable;
#[allow(dead_code, reason = "part of the Node-API ABI surface")]
pub(crate) const napi_default_jsproperty: napi_property_attributes =
    napi_enumerable | napi_configurable | napi_writable;

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub(crate) struct napi_property_descriptor<'a> {
    pub(crate) utf8name: *const c_char,
    pub(crate) name: napi_value<'a>,
    pub(crate) method: Option<napi_callback>,
    pub(crate) getter: Option<napi_callback>,
    pub(crate) setter: Option<napi_callback>,
    pub(crate) value: napi_value<'a>,
    pub(crate) attributes: napi_property_attributes,
    pub(crate) data: *mut c_void,
}

#[repr(C)]
#[derive(Debug)]
pub(crate) struct napi_extended_error_info {
    pub(crate) error_message: *const c_char,
    pub(crate) engine_reserved: *mut c_void,
    pub(crate) engine_error_code: i32,
    pub(crate) error_code: Cell<napi_status>,
}

#[repr(C)]
#[derive(Debug)]
pub(crate) struct napi_node_version {
    pub(crate) major: u32,
    pub(crate) minor: u32,
    pub(crate) patch: u32,
    pub(crate) release: *const c_char,
}

/// A pending NAPI finalizer callback to be called at environment shutdown.
/// This matches Node.js's behavior of tracking references with finalize
/// callbacks and calling them during `napi_env::DeleteMe()`.
pub(crate) struct PendingNapiFinalizer {
    /// Unique identity of this registration. Finalizers must be deregistered by
    /// id, never by `data`: several live registrations can share the same `data`
    /// pointer (addons routinely pass a null or repeated `native_object`), and
    /// removing an arbitrary entry with a matching `data` leaves the entry whose
    /// callback already ran behind, which then runs a second time at shutdown.
    ///
    /// `None` for entries in `RefTracker::gc_ready`: those were already
    /// deregistered by id when the GC handed them over, and are only waiting for
    /// a JS-safe point to run, so nothing can look them up again.
    pub(crate) id: Option<NapiFinalizerId>,
    pub(crate) env: napi_env,
    pub(crate) cb: napi_finalize,
    pub(crate) data: *mut c_void,
    pub(crate) hint: *mut c_void,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NapiFinalizerId(u64);

/// Tracked finalizer callbacks that should be called at shutdown.
/// Matches Node.js `finalizing_reflist` / `reflist` behavior.
#[derive(Default)]
pub(crate) struct RefTracker {
    next_id: u64,
    pending: Vec<PendingNapiFinalizer>,
    /// Finalizers whose objects have already been collected by the GC and are
    /// waiting to run at the next point where JavaScript execution is legal
    /// (see [`Env::defer_gc_finalizer`]). Kept separate from `pending` because
    /// these are already committed to run exactly once — they must not be
    /// confused with finalizers for objects that are still alive.
    gc_ready: Vec<PendingNapiFinalizer>,
    /// Whether an event-loop task has already been scheduled to drain
    /// `gc_ready`. Avoids scheduling one task per collected object when a single
    /// GC cycle reclaims many references at once.
    drain_requested: bool,
}

impl RefTracker {
    /// Removes and returns one finalizer still owed at environment teardown,
    /// preferring GC-collected entries.
    ///
    /// Teardown must pop one at a time rather than drain the whole tracker up
    /// front: an earlier finalizer may still call `napi_delete_reference` on a
    /// sibling, and `remove` can only unlink entries that remain in `pending`.
    /// Batch-draining would let a freed sibling be finalized a second time.
    pub(crate) fn pop_pending(&mut self) -> Option<PendingNapiFinalizer> {
        if let Some(finalizer) = self.gc_ready.pop() {
            if self.gc_ready.is_empty() {
                self.drain_requested = false;
            }
            return Some(finalizer);
        }
        self.pending.pop()
    }

    /// Queues a GC-collected finalizer to run at the next JS-safe point,
    /// returning `true` if the caller should schedule a fresh drain task (i.e.
    /// no drain was already pending).
    fn defer(&mut self, finalizer: PendingNapiFinalizer) -> bool {
        self.gc_ready.push(finalizer);
        let need_schedule = !self.drain_requested;
        self.drain_requested = true;
        need_schedule
    }

    /// Removes and returns the GC-collected finalizers ready to run, clearing
    /// the "drain requested" flag so that finalizers queued from here on
    /// schedule a new drain task.
    fn take_gc_ready(&mut self) -> Vec<PendingNapiFinalizer> {
        self.drain_requested = false;
        std::mem::take(&mut self.gc_ready)
    }

    fn add(
        &mut self,
        env: napi_env,
        cb: napi_finalize,
        data: *mut c_void,
        hint: *mut c_void,
    ) -> NapiFinalizerId {
        let id = NapiFinalizerId(self.next_id);
        self.next_id += 1;
        self.pending.push(PendingNapiFinalizer {
            id: Some(id),
            env,
            cb,
            data,
            hint,
        });
        id
    }

    /// Removes the entry with `id`, returning `true` if it was still pending.
    /// The return value lets the GC weak callback and env teardown coordinate
    /// the "run once" contract: whichever path removes the entry first runs the
    /// finalizer, and the other observes `false` and skips it.
    #[must_use = "the return value decides whether the finalizer may still \
                be run"]
    fn remove(&mut self, id: NapiFinalizerId) -> bool {
        if let Some(pos) = self.pending.iter().rposition(|f| f.id == Some(id)) {
            self.pending.remove(pos);
            true
        } else {
            false
        }
    }
}

pub(crate) struct NapiState {
    allowed: bool,
    closing: bool,
    /// Directory that confines [`op_vael_native_open`] paths when the CLI (or
    /// an embedder) opts into a local CommonJS root. `None` keeps the older
    /// trusted-path behavior for embedders that grant bare native access.
    local_cjs_root: Option<PathBuf>,
    // Thread safe functions.
    pub(crate) ref_tracker: Rc<RefCell<RefTracker>>,
    pub(crate) env_ptrs: Vec<*mut Env>,
    /// Per-isolate V8 Private key for napi_wrap/napi_unwrap.
    /// Node.js stores this per-isolate so that objects wrapped by one addon
    /// can be unwrapped by another. Lazily initialized on first addon load.
    pub(crate) napi_wrap: Option<v8::Global<v8::Private>>,
    /// Per-isolate V8 Private key for type tags.
    pub(crate) type_tag: Option<v8::Global<v8::Private>>,
    /// Isolate-wide N-API async-id counter shared by every `Env` in this
    /// isolate, so two `dlopen`'d addons can never collide on `async_id`.
    pub(crate) next_async_id: std::sync::Arc<std::sync::atomic::AtomicI64>,
}

#[repr(C)]
#[derive(Debug)]
pub(crate) struct InstanceData {
    pub(crate) data: *mut c_void,
    pub(crate) finalize_cb: Option<napi_finalize>,
    pub(crate) finalize_hint: *mut c_void,
}

#[repr(C)]
#[derive(Debug)]
/// Env that is shared between all contexts in same native module.
pub(crate) struct EnvShared {
    pub(crate) instance_data: Option<InstanceData>,
    pub(crate) napi_wrap: v8::Global<v8::Private>,
    pub(crate) type_tag: v8::Global<v8::Private>,
}

impl EnvShared {
    pub(crate) fn new(
        napi_wrap: v8::Global<v8::Private>,
        type_tag: v8::Global<v8::Private>,
    ) -> Self {
        Self {
            instance_data: None,
            napi_wrap,
            type_tag,
        }
    }
}

#[repr(C)]
pub(crate) struct Env {
    context: NonNull<v8::Context>,
    pub(crate) isolate_ptr: v8::UnsafeRawIsolatePtr,
    scopes: scopes::Scopes,
    work: HashMap<usize, async_work::Work>,
    workers: std::sync::Arc<async_work::Workers>,
    tsfns: HashMap<usize, tsfn::Function>,
    next_id: usize,
    closing: bool,
    owner_thread: std::thread::ThreadId,
    refs: std::collections::HashSet<*mut js_native_api::Reference>,
    /// Live callback trackers keyed by `CallbackInfo` address. Entries are
    /// removed (and their boxes freed) by a V8 weak finalizer when the
    /// owning function/template is collected; shutdown drains the rest.
    callbacks: HashMap<usize, NonNull<function::CallbackTracker>>,
    /// Live external trackers keyed by `ExternalWrapper` address; same
    /// weak-finalizer reclamation as `callbacks`.
    externals: HashMap<usize, NonNull<js_native_api::ExternalTracker>>,
    deferred: HashMap<usize, v8::Global<v8::PromiseResolver>>,
    /// Live `NapiAsyncContext` boxes, keyed by address, so teardown can drop
    /// their V8 globals before the isolate is disposed.
    async_contexts: Vec<usize>,
    /// Live `NapiCallbackScope` boxes, reclaimed at teardown.
    callback_scope_boxes: Vec<usize>,
    backings: std::sync::Arc<deno_core::parking_lot::Mutex<util::BackingFinalizers>>,
    pub(crate) open_callback_scopes: usize,
    shared: EnvShared,
    pub(crate) async_work_sender: V8CrossThreadTaskSpawner,
    /// Same-thread event-loop task queue, used to run GC-collected finalizers at
    /// the next JS-safe point (see [`Env::defer_gc_finalizer`]).
    gc_finalizer_spawner: V8TaskSpawner,
    cleanup_hooks: Vec<(napi_cleanup_hook, *mut c_void)>,
    ref_tracker: Rc<RefCell<RefTracker>>,
    external_ops_tracker: ExternalOpsTracker,
    pub(crate) last_error: napi_extended_error_info,
    pub(crate) last_exception: Option<v8::Global<v8::Value>>,
    pub(crate) global: v8::Global<v8::Object>,
    pub(crate) create_buffer: v8::Global<v8::Function>,
    pub(crate) is_buffer: Option<v8::Global<v8::Function>>,
    pub(crate) report_error: v8::Global<v8::Function>,
    pub(crate) async_hooks_init: v8::Global<v8::Function>,
    pub(crate) async_hooks_before: v8::Global<v8::Function>,
    pub(crate) async_hooks_after: v8::Global<v8::Function>,
    pub(crate) async_hooks_destroy: v8::Global<v8::Function>,
    pub(crate) next_async_id: std::sync::Arc<std::sync::atomic::AtomicI64>,
}

impl Env {
    #[allow(clippy::too_many_arguments, reason = "construction")]
    pub(crate) fn new(
        isolate_ptr: v8::UnsafeRawIsolatePtr,
        context: v8::Global<v8::Context>,
        global: v8::Global<v8::Object>,
        create_buffer: v8::Global<v8::Function>,
        report_error: v8::Global<v8::Function>,
        async_hooks_init: v8::Global<v8::Function>,
        async_hooks_before: v8::Global<v8::Function>,
        async_hooks_after: v8::Global<v8::Function>,
        async_hooks_destroy: v8::Global<v8::Function>,
        sender: V8CrossThreadTaskSpawner,
        gc_finalizer_spawner: V8TaskSpawner,
        shared: EnvShared,
        ref_tracker: Rc<RefCell<RefTracker>>,
        external_ops_tracker: ExternalOpsTracker,
        next_async_id: std::sync::Arc<std::sync::atomic::AtomicI64>,
    ) -> Self {
        Self {
            isolate_ptr,
            context: context.into_raw(),
            global,
            create_buffer,
            is_buffer: None,
            report_error,
            async_hooks_init,
            async_hooks_before,
            async_hooks_after,
            async_hooks_destroy,
            next_async_id,
            shared,
            scopes: scopes::Scopes::default(),
            work: HashMap::new(),
            workers: Default::default(),
            tsfns: HashMap::new(),
            next_id: 0,
            closing: false,
            owner_thread: std::thread::current().id(),
            refs: Default::default(),
            callbacks: HashMap::new(),
            externals: HashMap::new(),
            deferred: HashMap::new(),
            async_contexts: Vec::new(),
            callback_scope_boxes: Vec::new(),
            backings: Default::default(),
            open_callback_scopes: 0,
            async_work_sender: sender,
            gc_finalizer_spawner,
            cleanup_hooks: Vec::new(),
            ref_tracker,
            external_ops_tracker,
            last_error: napi_extended_error_info {
                error_message: std::ptr::null(),
                engine_reserved: std::ptr::null_mut(),
                engine_error_code: 0,
                error_code: Cell::new(napi_ok),
            },
            last_exception: None,
        }
    }

    pub(crate) fn shared(&self) -> &EnvShared {
        &self.shared
    }

    pub(crate) fn shared_mut(&mut self) -> &mut EnvShared {
        &mut self.shared
    }

    fn next_handle(&mut self) -> Option<usize> {
        self.next_id = self.next_id.checked_add(1)?;
        Some(self.next_id)
    }

    #[inline]
    pub(crate) fn isolate(&mut self) -> &mut v8::Isolate {
        // SAFETY: Lifetime of `Isolate` is longer than `Env`.
        unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut_unchecked(&mut self.isolate_ptr) }
    }

    pub(crate) fn context<'s>(&'s self) -> v8::Local<'s, v8::Context> {
        // SAFETY: `v8::Local` is always non-null pointer; the `PinScope<'_, '_>` is
        // already on the stack, but we don't have access to it.
        unsafe { std::mem::transmute::<NonNull<v8::Context>, v8::Local<v8::Context>>(self.context) }
    }

    fn add_cleanup_hook(&mut self, hook: napi_cleanup_hook, data: *mut c_void) -> napi_status {
        let hooks = &mut self.cleanup_hooks;
        if hooks
            .iter()
            .any(|pair| std::ptr::fn_addr_eq(pair.0, hook) && pair.1 == data)
        {
            return napi_invalid_arg;
        }
        hooks.push((hook, data));
        napi_ok
    }

    fn remove_cleanup_hook(&mut self, hook: napi_cleanup_hook, data: *mut c_void) -> napi_status {
        let hooks = &mut self.cleanup_hooks;
        match hooks
            .iter()
            .rposition(|&pair| std::ptr::fn_addr_eq(pair.0, hook) && pair.1 == data)
        {
            Some(index) => {
                hooks.remove(index);
                napi_ok
            }
            None => napi_invalid_arg,
        }
    }

    pub(crate) fn add_ref_finalizer(
        &self,
        env: napi_env,
        cb: napi_finalize,
        data: *mut c_void,
        hint: *mut c_void,
    ) -> NapiFinalizerId {
        self.ref_tracker.borrow_mut().add(env, cb, data, hint)
    }

    /// Deregisters a shutdown finalizer entry, returning `true` if it was still
    /// pending (see `RefTracker::remove`).
    #[must_use = "the return value decides whether the finalizer may still \
                be run"]
    pub(crate) fn remove_ref_finalizer(&self, id: NapiFinalizerId) -> bool {
        self.ref_tracker.borrow_mut().remove(id)
    }

    /// Queues a GC-collected reference's finalizer to run at the next JS-safe
    /// point on the event loop, the way Node drains finalizers from a
    /// `SetImmediate` rather than from the GC.
    ///
    /// napi finalizers are allowed to call back into JavaScript (e.g.
    /// `napi_call_function`), but V8's second-pass weak callback — where the GC
    /// hands us collected references — runs inside a
    /// `DisallowJavascriptExecutionScope`, so calling into JS there aborts the
    /// process (#36568). A V8 `RequestInterrupt` is not enough either: it is
    /// serviced from the stack guard, which V8 also checks while unwinding a GC,
    /// so the drain can still land inside the disallowed scope. The same-thread
    /// [`V8TaskSpawner`] instead runs the drain from `dispatch_task_spawner`
    /// during an event-loop poll, with a real context scope and a microtask
    /// checkpoint — a genuinely JS-safe point.
    ///
    /// This is *not* the cross-thread spawner that #33260 used and #34023
    /// reverted: that hazard was a finalizer running twice, which the
    /// `reset()` / `was_pending` run-once handshake (#36499) now prevents
    /// independently. The task only pushes onto an isolate-local queue on the
    /// isolate thread.
    ///
    /// Takes the `Env` as a raw pointer rather than `&mut self` on purpose: the
    /// caller (the GC weak callback) already holds a `*mut Env`, and the queued
    /// finalizer will mutate the `Env` through it long after this call returns.
    /// Round-tripping that pointer through a reference here would hand the
    /// finalizer a pointer derived from a borrow that has since ended.
    ///
    /// # Safety
    ///
    /// `env_ptr` must point to a live `Env` owned by this isolate's thread.
    pub(crate) unsafe fn defer_gc_finalizer(
        env_ptr: *mut Env,
        cb: napi_finalize,
        data: *mut c_void,
        hint: *mut c_void,
    ) {
        // SAFETY: the caller guarantees `env_ptr` is live. This shared borrow only
        // reads the two `Rc` fields and ends before this function returns, well
        // before the deferred finalizer can mutate the `Env`.
        let env = unsafe { &*env_ptr };
        let need_schedule = env.ref_tracker.borrow_mut().defer(PendingNapiFinalizer {
            // GC-ready entries were already deregistered by id, and nothing can
            // look them up again.
            id: None,
            env: env_ptr as napi_env,
            cb,
            data,
            hint,
        });
        // Only the first finalizer of a GC batch schedules a drain; the rest ride
        // along on the same task (see `RefTracker::defer`).
        if need_schedule {
            let tracker = env.ref_tracker.clone();
            env.gc_finalizer_spawner.spawn(move |scope| {
                drain_gc_finalizers(scope, &tracker);
            });
        }
    }
}

/// Runs the GC-collected finalizers queued by [`Env::defer_gc_finalizer`].
/// Invoked from the event-loop task queue, so JavaScript execution is legal
/// here and finalizers may call back into JS.
fn drain_gc_finalizers(scope: &mut v8::PinScope, tracker: &RefCell<RefTracker>) {
    // Take the batch before running anything: a finalizer may call
    // `napi_delete_reference` (re-borrowing the tracker) or defer more
    // finalizers (which then schedule their own task).
    let ready = tracker.borrow_mut().take_gc_ready();
    for f in ready {
        // Backstop `TryCatch`: each napi entry point already traps its callback's
        // exceptions into `env.last_exception`, but keep one here so a finalizer
        // that still lets a throw escape cannot corrupt the shared event-loop
        // `HandleScope` (`V8TaskSpawner::spawn`'s contract). Recreating it per
        // finalizer clears any caught exception before the next one runs.
        owner_callback(scope, f.env.cast(), || {
            // SAFETY: Env, data and hint came from the live reference tracker.
            unsafe { (f.cb)(f.env, f.data, f.hint) };
        });
    }
}

fn owner_callback(scope: &mut v8::PinScope, env: *mut Env, callback: impl FnOnce()) {
    v8::tc_scope!(tc, scope);
    // SAFETY: callers are owner-thread dispatch points with an entered isolate
    // and an Env that cannot be disposed before this invocation returns.
    let guard = unsafe { scopes::CallbackScopes::begin(env) };
    callback();
    drop(guard);
    // SAFETY: the foreign callback has returned and no longer borrows Env.
    let exception = unsafe { &mut *env }.last_exception.take();
    if exception.is_some() || tc.has_caught() {
        log::error!("Uncaught exception in native addon callback");
    }
}

deno_core::extension!(vaeljs_native_addons,
    ops = [op_vael_native_open],
    options = { allowed: bool, local_cjs_root: Option<PathBuf> },
    state = |state, options| {
        retain_exports();
        state.put(NapiState {
            allowed: options.allowed,
            closing: false,
            local_cjs_root: options.local_cjs_root,
            ref_tracker: Rc::default(),
            env_ptrs: Vec::new(),
            napi_wrap: None,
            type_tag: None,
            next_async_id: std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1)),
        });
    },
);

/// Builds the Node-API bridge extension.
///
/// # Contract
///
/// * `allowed` is the host's explicit grant. When `false`, `process.dlopen`
///   and `.node` CommonJS loads fail closed with `ERR_NATIVE_DENIED`.
/// * `local_cjs_root` confines `process.dlopen` to a canonical directory
///   subtree when the host opted into a local CommonJS root. Passing `None`
///   keeps the trusted-path behavior for embedders that already grant native
///   access; the CLI always supplies its `--local-cjs-root` (or `.`).
/// * The extension is only additive when the `native-addons` Cargo feature is
///   enabled. The final executable must link the export manifest produced by
///   this crate's build script (`DEP_VAELJS_NODE_API_EXPORT_FLAG`); see
///   `README.md`.
pub fn extension(allowed: bool, local_cjs_root: Option<PathBuf>) -> deno_core::Extension {
    vaeljs_native_addons::init(allowed, local_cjs_root)
}

#[derive(Clone, Copy, Debug, thiserror::Error, deno_error::JsError)]
#[class(generic)]
enum LoadError {
    #[error("ERR_NATIVE_DENIED: native addons require explicit host authorization")]
    Denied,
    #[error("ERR_NATIVE_PATH: expected an existing local .node regular file")]
    InvalidPath,
    #[error("ERR_NATIVE_LOAD: the OS refused to open the native addon")]
    Open,
    #[error("ERR_NATIVE_LOAD: too many distinct native addons are already loaded")]
    TooManyImages,
    #[error("ERR_NATIVE_MODULE: invalid or missing Node-API registration")]
    Registration,
    #[error("ERR_NATIVE_ABI: addon requests a Node-API version above the prototype floor")]
    Version,
    #[error("ERR_NATIVE_MODULE: native addon registration failed")]
    Initialization,
}

/// Cache key: the canonical path plus its inode identity. A path swapped to a
/// different file must not reuse a previously opened image.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ImageKey {
    path: PathBuf,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

/// A verified addon file. On Unix the descriptor stays open so the loader
/// can open it through the fd path instead of re-resolving the path
/// (closing the check-to-load TOCTOU window, NPROC-05). On Windows the open
/// handle is retained through the load and the path metadata is re-verified
/// immediately before loading.
struct VerifiedAddon {
    key: ImageKey,
    load_path: PathBuf,
    #[cfg(any(unix, windows))]
    file: Option<std::fs::File>,
    #[cfg(windows)]
    fingerprint: (u64, core::time::Duration, core::time::Duration),
}

/// A cached image. On Unix the verified descriptor is retained for the
/// process lifetime: the loader name is the fd path, and letting the
/// number be reused for a different addon would make `dlopen` return the
/// previously loaded library by name.
struct LoadedImage {
    init: Result<napi_addon_register_func, LoadError>,
    #[cfg(unix)]
    _file: Option<std::fs::File>,
    #[cfg(windows)]
    _held_open: bool,
}

static IMAGES: LazyLock<
    deno_core::parking_lot::Mutex<HashMap<ImageKey, std::sync::Arc<OnceLock<LoadedImage>>>>,
> = LazyLock::new(Default::default);

/// Maximum number of distinct addon images pinned for the process
/// lifetime. Successful loads must stay mapped (constructors may have
/// started threads), so the count is capped well before file-descriptor
/// exhaustion instead of growing without bound (NMOD-20).
const MAX_DISTINCT_IMAGES: usize = 128;

fn is_symlink_or_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

/// Script-name prefixes of internal runtime frames.
///
/// These frames are skipped while walking the stack, but they never count as
/// the trusted local caller that authorizes a native load.
fn is_internal_script_name(name: &str) -> bool {
    name.starts_with("<vaeljs:") || name.starts_with("ext:") || name.starts_with("node:")
}

/// Returns whether a trusted local script frame called into the native loader.
///
/// This is a strict positive allowlist, not a scheme blocklist. Every frame
/// must be a known internal runtime frame, a nameless V8 API callback from an
/// internal bootstrap (skipped, never counted), or a `file://` script, and at
/// least one `file://` frame must be present. Wasm, eval (`eval`, `new
/// Function`, and CJS module bodies), remote packages, `node:vm` scripts, and
/// unknown origins all fail closed. A truncated stack cannot prove the caller,
/// so a full 64-frame capture is denied too.
///
/// Requiring a local frame closes deferred dispatch: `queueMicrotask`,
/// `setTimeout`, and `process.nextTick` callbacks created in `npm://` or
/// `node:vm` run with no `file://` frame in the stack.
///
/// Confined CommonJS bodies are compiled by the token-gated CJS runtime
/// with a `ScriptOrigin` naming their canonical module id (a local path
/// inside `local_cjs_root`, or an `npm://` URL), so their frames are
/// neither eval frames nor `file://` scripts. A path frame counts as
/// trusted only when it lies inside that root; `npm://` (and every other
/// origin) still fails closed. Guest code cannot forge such a frame:
/// `node:vm` scripts carry the reserved `vael-vm:` origin and
/// `new Function` frames are eval frames, both rejected above.
fn native_call_is_local(scope: &mut v8::PinScope<'_, '_>, local_cjs_root: Option<&Path>) -> bool {
    const MAX_FRAMES: usize = 64;
    let Some(trace) = v8::StackTrace::current_stack_trace(scope, MAX_FRAMES) else {
        return false;
    };
    // A full capture may have been truncated, so the omitted frames are
    // unknown and the walk cannot prove provenance.
    if trace.get_frame_count() >= MAX_FRAMES {
        return false;
    }
    let mut saw_trusted_local = false;
    for index in 0..trace.get_frame_count() {
        let Some(frame) = trace.get_frame(scope, index) else {
            return false;
        };
        if frame.is_wasm() || frame.is_eval() {
            return false;
        }
        // `get_script_name` reads native frame metadata; it does not honor
        // `//# sourceURL=`. Frames without a script name are V8 API callbacks
        // from internal bootstraps (for example `Module._extensions[".node"]`):
        // they are skipped but never counted as the trusted local caller.
        let Some(script) = frame.get_script_name(scope) else {
            continue;
        };
        let name = script.to_rust_string_lossy(scope);
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if is_internal_script_name(name) {
            continue;
        }
        if name.starts_with("file://") {
            saw_trusted_local = true;
            continue;
        }
        // Confined-CJS origin: a canonical local path inside the root.
        if local_cjs_root.is_some_and(|root| is_local_cjs_frame(name, root)) {
            saw_trusted_local = true;
            continue;
        }
        return false;
    }
    saw_trusted_local
}

/// Whether `name` (a compiled CJS body's script origin) is a local path
/// inside `root`. Comparison is lexical: CJS origin names are canonical
/// ids minted by the confined resolver, and the root is canonicalized at
/// open. Windows verbatim prefixes are stripped on both sides so the
/// `path_id` form (`C:\...`) matches a `\\?\C:\...` root.
fn is_local_cjs_frame(name: &str, root: &Path) -> bool {
    let strip = |text: &str| -> String {
        match text.strip_prefix(r"\\?\") {
            Some(rest)
                if rest.len() >= 2
                    && rest.as_bytes()[0].is_ascii_alphabetic()
                    && rest.as_bytes()[1] == b':' =>
            {
                rest.to_owned()
            }
            _ => text.to_owned(),
        }
    };
    let name = strip(name).replace('\\', "/");
    // Canonicalize the root (L1): a relative (`.`) or symlinked root
    // (`/var` -> `/private/var`) must match canonical CJS origin names.
    let root_owned;
    let root = match root.canonicalize() {
        Ok(canonical) => {
            root_owned = canonical;
            root_owned.as_path()
        }
        Err(_) => root,
    };
    let root = strip(&root.to_string_lossy()).replace('\\', "/");
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return false;
    }
    name == root || name.starts_with(&format!("{root}/"))
}

/// Verifies `requested` is a local `.node` regular file inside the optional
/// confined root and returns a loader-ready descriptor.
///
/// A final-component symlink is refused even when its target is a valid
/// `.node` inside the root, matching confined `require()`
/// (`vaeljs-node-core/src/cjs_local.rs`). On Linux the file is opened with
/// `O_NOFOLLOW | O_CLOEXEC`, checked through the descriptor, and loaded through
/// `/proc/self/fd/<fd>` so a path swap between the check and `dlopen` cannot
/// substitute another file.
fn open_verified_addon(
    requested: &Path,
    local_cjs_root: Option<&Path>,
) -> Result<VerifiedAddon, LoadError> {
    if !is_addon_path(requested) {
        return Err(LoadError::InvalidPath);
    }
    let link_metadata = std::fs::symlink_metadata(requested).map_err(|_| LoadError::InvalidPath)?;
    if is_symlink_or_reparse(&link_metadata) {
        return Err(LoadError::InvalidPath);
    }
    // Resolve symlinked parent components, then re-check the final component.
    let canonical = requested
        .canonicalize()
        .map_err(|_| LoadError::InvalidPath)?;
    if !is_addon_path(&canonical) {
        return Err(LoadError::InvalidPath);
    }
    let canonical_metadata =
        std::fs::symlink_metadata(&canonical).map_err(|_| LoadError::InvalidPath)?;
    if is_symlink_or_reparse(&canonical_metadata) || !canonical_metadata.is_file() {
        return Err(LoadError::InvalidPath);
    }
    if let Some(root) = local_cjs_root {
        let root = root.canonicalize().map_err(|_| LoadError::InvalidPath)?;
        if !root.is_dir() || !canonical.starts_with(&root) {
            return Err(LoadError::InvalidPath);
        }
    }

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt as _;
        use std::os::unix::fs::OpenOptionsExt as _;

        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&canonical)
            .map_err(|_| LoadError::InvalidPath)?;
        let metadata = file.metadata().map_err(|_| LoadError::InvalidPath)?;
        if !metadata.is_file() || is_symlink_or_reparse(&metadata) {
            return Err(LoadError::InvalidPath);
        }
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        let fd_path = format!("/proc/self/fd/{fd}");
        // Bind the descriptor to the path that was checked: a parent directory
        // swapped after `canonicalize` shows up here as a different dentry.
        let walked = std::fs::read_link(&fd_path).map_err(|_| LoadError::InvalidPath)?;
        if walked != canonical {
            return Err(LoadError::InvalidPath);
        }
        Ok(VerifiedAddon {
            key: ImageKey {
                path: canonical,
                dev: metadata.dev(),
                ino: metadata.ino(),
            },
            load_path: PathBuf::from(fd_path),
            file: Some(file),
        })
    }

    #[cfg(all(not(target_os = "linux"), unix))]
    {
        use std::os::unix::fs::MetadataExt as _;
        use std::os::unix::fs::OpenOptionsExt as _;

        // Pin the inspected inode: open once with O_NOFOLLOW, verify the
        // descriptor is the same file canonicalize() approved, and load
        // through /dev/fd so a post-check path swap cannot substitute
        // another image (NPROC-05).
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&canonical)
            .map_err(|_| LoadError::InvalidPath)?;
        let metadata = file.metadata().map_err(|_| LoadError::InvalidPath)?;
        if !metadata.is_file()
            || is_symlink_or_reparse(&metadata)
            || metadata.dev() != canonical_metadata.dev()
            || metadata.ino() != canonical_metadata.ino()
        {
            return Err(LoadError::InvalidPath);
        }
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        Ok(VerifiedAddon {
            key: ImageKey {
                path: canonical,
                dev: metadata.dev(),
                ino: metadata.ino(),
            },
            load_path: PathBuf::from(format!("/dev/fd/{fd}")),
            file: Some(file),
        })
    }

    #[cfg(windows)]
    {
        fn fingerprint(
            metadata: &std::fs::Metadata,
        ) -> Result<(u64, core::time::Duration, core::time::Duration), LoadError> {
            let modified = metadata
                .modified()
                .map_err(|_| LoadError::InvalidPath)?
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map_err(|_| LoadError::InvalidPath)?;
            let created = metadata
                .created()
                .map_err(|_| LoadError::InvalidPath)?
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .map_err(|_| LoadError::InvalidPath)?;
            Ok((metadata.len(), modified, created))
        }
        // Hold the file with FILE_SHARE_READ-only sharing so no other
        // process can write, rename, or delete it between the fingerprint
        // verification and `load_image`.
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ: u32 = 1;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&canonical)
            .map_err(|_| LoadError::InvalidPath)?;
        let opened_metadata = file.metadata().map_err(|_| LoadError::InvalidPath)?;
        let pinned = fingerprint(&canonical_metadata)?;
        if !opened_metadata.is_file()
            || is_symlink_or_reparse(&opened_metadata)
            || fingerprint(&opened_metadata)? != pinned
        {
            return Err(LoadError::InvalidPath);
        }
        Ok(VerifiedAddon {
            key: ImageKey {
                path: canonical.clone(),
            },
            load_path: canonical,
            file: Some(file),
            fingerprint: pinned,
        })
    }

    #[cfg(not(any(unix, windows)))]
    {
        Ok(VerifiedAddon {
            key: ImageKey {
                path: canonical.clone(),
            },
            load_path: canonical,
        })
    }
}

#[cfg(windows)]
fn verify_windows_fingerprint(
    path: &Path,
    expected: (u64, core::time::Duration, core::time::Duration),
) -> Result<(), LoadError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| LoadError::InvalidPath)?;
    if is_symlink_or_reparse(&metadata) || !metadata.is_file() {
        return Err(LoadError::InvalidPath);
    }
    let modified = metadata
        .modified()
        .map_err(|_| LoadError::InvalidPath)?
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map_err(|_| LoadError::InvalidPath)?;
    let created = metadata
        .created()
        .map_err(|_| LoadError::InvalidPath)?
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map_err(|_| LoadError::InvalidPath)?;
    if metadata.len() == expected.0 && modified == expected.1 && created == expected.2 {
        Ok(())
    } else {
        Err(LoadError::InvalidPath)
    }
}

fn image(addon: VerifiedAddon) -> Result<napi_addon_register_func, LoadError> {
    // Don't recurse into OnceLock from a constructor. The map lock itself is
    // never held during dlopen or while calling addon code.
    if !matches!(REGISTRATION.get(), Registration::Inactive) {
        return Err(LoadError::Registration);
    }
    let VerifiedAddon {
        key,
        load_path,
        #[cfg(any(unix, windows))]
        file,
        #[cfg(windows)]
        fingerprint,
    } = addon;
    let entry = {
        let mut images = IMAGES.lock();
        if !images.contains_key(&key) && images.len() >= MAX_DISTINCT_IMAGES {
            return Err(LoadError::TooManyImages);
        }
        images.entry(key.clone()).or_default().clone()
    };
    let loaded = entry.get_or_init(|| {
        #[cfg(windows)]
        let init = {
            // Keep the verified handle open across the load.
            let _held = file.as_ref();
            verify_windows_fingerprint(&key.path, fingerprint).and_then(|()| load_image(&load_path))
        };
        #[cfg(not(windows))]
        let init = load_image(&load_path);
        LoadedImage {
            init,
            #[cfg(unix)]
            _file: file,
            #[cfg(windows)]
            _held_open: true,
        }
    });
    if matches!(loaded.init, Err(LoadError::Open | LoadError::InvalidPath)) {
        // Pre-map failures only (H1): `dlopen` never mapped the library
        // and `_file` was never leaked to the dynamic linker, so a
        // transient failure (for example a missing dependency installed
        // afterwards) must be retryable without restarting the process
        // (NMOD-20). `Version` / `Registration` failures stay pinned:
        // the library is already mapped and `_file`'s fd must stay open
        // (preventing `/proc/self/fd/<fd>` reuse) and count toward
        // `MAX_DISTINCT_IMAGES`. Successful images stay mapped too.
        let mut images = IMAGES.lock();
        if images
            .get(&key)
            .is_some_and(|existing| ptr::eq(existing.as_ref(), entry.as_ref()))
        {
            images.remove(&key);
        }
    }
    loaded.init
}

fn load_image(load_path: &Path) -> Result<napi_addon_register_func, LoadError> {
    REGISTRATION.set(Registration::Empty);
    // SAFETY: the opt-in trusts this local image and its constructors with
    // full process authority. The descriptor was verified with O_NOFOLLOW
    // (or canonical confinement off Linux) before this call.
    #[cfg(unix)]
    let library = unsafe {
        libloading::os::unix::Library::open(
            Some(load_path),
            libloading::os::unix::RTLD_NOW | libloading::os::unix::RTLD_LOCAL,
        )
    };
    #[cfg(windows)]
    let library = unsafe {
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS
        libloading::os::windows::Library::load_with_flags(load_path, 0x1100)
    };
    let registration = REGISTRATION.replace(Registration::Inactive);
    let library = library.map_err(|_| LoadError::Open)?;
    // Constructors have already run. Do not unload even on later rejection:
    // a constructor may have started threads or retained function pointers.
    let library = Box::leak(Box::new(library));
    // SAFETY: these exact symbols are part of the trusted addon C ABI; the
    // library has process lifetime, including subsequent isolate loads.
    unsafe {
        if let Ok(version) =
            library.get::<unsafe extern "C" fn() -> i32>(b"node_api_module_get_api_version_v1")
            && !(1..=ABI_VERSION as i32).contains(&version())
        {
            return Err(LoadError::Version);
        }
        match registration {
            Registration::Addon(init) => Ok(init),
            Registration::Empty => library
                .get::<napi_addon_register_func>(b"napi_register_module_v1")
                .map(|init| *init)
                .map_err(|_| LoadError::Registration),
            _ => Err(LoadError::Registration),
        }
    }
}

#[op2(reentrant)]
fn op_vael_native_open<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    isolate: &mut v8::Isolate,
    state: Rc<RefCell<OpState>>,
    #[string] filename: &str,
    exports: v8::Local<'s, v8::Object>,
    create_buffer: v8::Local<'s, v8::Function>,
    is_buffer: v8::Local<'s, v8::Function>,
    report_error: v8::Local<'s, v8::Function>,
    async_hooks_init: v8::Local<'s, v8::Function>,
    async_hooks_before: v8::Local<'s, v8::Function>,
    async_hooks_after: v8::Local<'s, v8::Function>,
    async_hooks_destroy: v8::Local<'s, v8::Function>,
) -> Result<v8::Local<'s, v8::Value>, LoadError> {
    let (sender, finalizer_sender, refs, tracker, local_cjs_root, next_async_id) = {
        let state = state.borrow();
        let napi = state.borrow::<NapiState>();
        if !napi.allowed || napi.closing {
            return Err(LoadError::Denied);
        }
        (
            state.borrow::<V8CrossThreadTaskSpawner>().clone(),
            state.borrow::<V8TaskSpawner>().clone(),
            napi.ref_tracker.clone(),
            state.external_ops_tracker.clone(),
            napi.local_cjs_root.clone(),
            napi.next_async_id.clone(),
        )
    };
    // Native loading is a local-file grant. Only a trusted local `file://`
    // frame may reach it: remote packages, `node:vm` scripts, eval, and
    // deferred callbacks that lost their local frame all fail closed.
    if !native_call_is_local(scope, local_cjs_root.as_deref()) {
        return Err(LoadError::Denied);
    }
    let addon = open_verified_addon(Path::new(filename), local_cjs_root.as_deref())?;
    let init = image(addon)?;

    let context = scope.get_current_context();
    let global = context.global(scope);
    let wrap_key;
    let tag_key;
    {
        let mut state = state.borrow_mut();
        let napi = state.borrow_mut::<NapiState>();
        wrap_key = napi
            .napi_wrap
            .get_or_insert_with(|| {
                let key = v8::Private::new(scope, None);
                v8::Global::new(scope, key)
            })
            .clone();
        tag_key = napi
            .type_tag
            .get_or_insert_with(|| {
                let key = v8::Private::new(scope, None);
                v8::Global::new(scope, key)
            })
            .clone();
    }
    let mut env = Env::new(
        // SAFETY: Env is isolate-local and shutdown runs before disposal.
        unsafe { isolate.as_raw_isolate_ptr() },
        v8::Global::new(scope, context),
        v8::Global::new(scope, global),
        v8::Global::new(scope, create_buffer),
        v8::Global::new(scope, report_error),
        v8::Global::new(scope, async_hooks_init),
        v8::Global::new(scope, async_hooks_before),
        v8::Global::new(scope, async_hooks_after),
        v8::Global::new(scope, async_hooks_destroy),
        sender,
        finalizer_sender,
        EnvShared::new(wrap_key, tag_key),
        refs,
        tracker,
        next_async_id,
    );
    env.is_buffer = Some(v8::Global::new(scope, is_buffer));
    let env = Box::into_raw(Box::new(env));
    state
        .borrow_mut()
        .borrow_mut::<NapiState>()
        .env_ptrs
        .push(env);
    // SAFETY: this image's register callback was validated above. Env and
    // exports belong to the active isolate and no OpState borrow is held.
    let guard = unsafe { scopes::CallbackScopes::begin(env) };
    let result = unsafe { init(env.cast(), exports.into()) };
    let balanced = guard.balanced();
    drop(guard);
    if !balanced {
        return Err(LoadError::Initialization);
    }
    // SAFETY: the callback has returned and Env stays owned by this isolate.
    if let Some(exception) = unsafe { &mut *env }.last_exception.take() {
        let exception = v8::Local::new(scope, exception);
        scope.throw_exception(exception);
        return Ok(v8::undefined(scope).into());
    }
    Ok(result.unwrap_or(exports.into()))
}

fn is_addon_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("node"))
}

/// Runs addon teardown on the isolate thread, before dropping V8.
///
/// # Contract
///
/// Call this exactly once from [`JsRuntime`](deno_core::JsRuntime) teardown,
/// after all event-loop work has stopped and before the isolate is disposed.
/// It:
///
/// * closes TSFN producers and waits for entered async-execute callbacks;
/// * drains work completions, cleanup hooks, and reference finalizers one at a
///   time (so a finalizer may still delete a sibling reference);
/// * runs `napi_set_instance_data` finalizers; and
/// * reclaims tracked `NapiAsyncContext`/`NapiCallbackScope` state and drops
///   every remaining V8 global while the isolate is still alive.
///
/// Calling it twice is harmless: the second call finds no registered `Env`.
pub fn shutdown(runtime: &mut deno_core::JsRuntime) {
    let (refs, envs) = {
        let state = runtime.op_state();
        let mut state = state.borrow_mut();
        let Some(napi) = state.try_borrow_mut::<NapiState>() else {
            return;
        };
        napi.closing = true;
        (napi.ref_tracker.clone(), std::mem::take(&mut napi.env_ptrs))
    };
    if envs.is_empty() {
        return;
    }
    deno_core::scope!(scope, runtime);
    for &env in &envs {
        // SAFETY: Env is live and exclusively driven by this isolate. Close
        // TSFN queues before waiting, to wake blocked native producers.
        unsafe {
            (*env).closing = true;
            tsfn::close_producers(env);
        }
    }
    for &env in &envs {
        // SAFETY: after the barrier no worker can use Env or work data.
        unsafe {
            (*env).workers.shutdown();
            async_work::finish_all(scope, env);
            tsfn::finish_all(scope, env);
            let backings = (*env).backings.clone();
            util::drain_backings(scope, env, &backings, true);
        }
    }
    for &env in envs.iter().rev() {
        // SAFETY: the Env belongs to this isolate and is not borrowed during
        // the callbacks. Pop each entry first so hooks may remove others.
        while let Some((hook, data)) = unsafe { (*env).cleanup_hooks.pop() } {
            owner_callback(scope, env, || unsafe { hook(data) });
        }
    }
    // Pop one finalizer at a time. An earlier finalizer may delete a sibling
    // reference, and `remove` must still see that sibling in `pending` so it is
    // never dispatched twice (use-after-free after the addon frees its data).
    loop {
        let Some(f) = refs.borrow_mut().pop_pending() else {
            break;
        };
        owner_callback(scope, f.env.cast(), || {
            // SAFETY: the tracker removed this exact entry before dispatch.
            unsafe { (f.cb)(f.env, f.data, f.hint) };
        });
    }
    for &env in &envs {
        // SAFETY: this pointer was allocated by this isolate, is unique, and
        // the shared instance data is taken once before calling foreign code.
        unsafe {
            if let Some(data) = (*env).shared_mut().instance_data.take()
                && let Some(callback) = data.finalize_cb
            {
                owner_callback(scope, env, || {
                    callback(env.cast(), data.data, data.finalize_hint)
                });
            }
        }
    }
    for env in envs {
        // SAFETY: all callbacks/work have been drained. Remove weak handles
        // while Env is live, and reclaim globals before isolate disposal.
        // V8 will not invoke the remaining JS functions during disposal.
        unsafe {
            js_native_api::drop_references(env);
            let mut env = Box::from_raw(env);
            // Addons may leave an async context or callback scope un-destroyed.
            // Drop those boxes now so their V8 globals never outlive the
            // isolate (dropping a Global after disposal is undefined).
            while let Some(addr) = env.async_contexts.pop() {
                drop(Box::from_raw(addr as *mut node_api::NapiAsyncContext));
            }
            while let Some(addr) = env.callback_scope_boxes.pop() {
                drop(Box::from_raw(addr as *mut node_api::NapiCallbackScope));
            }
            for (_, tracker) in env.callbacks.drain() {
                let tracker = Box::from_raw(tracker.as_ptr());
                drop(Box::from_raw(tracker.info));
            }
            for (_, tracker) in env.externals.drain() {
                let tracker = Box::from_raw(tracker.as_ptr());
                drop(Box::from_raw(tracker.wrapper));
            }
            let context = env.context;
            drop(v8::Global::from_raw(env.isolate(), context));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn init(_: napi_env, exports: napi_value) -> napi_value {
        exports
    }

    #[test]
    fn constructor_registration_is_thread_local_validated_and_unambiguous() {
        let module = NapiModule {
            nm_version: NAPI_MODULE_VERSION,
            nm_flags: 0,
            nm_filename: ptr::null(),
            nm_register_func: Some(init),
            nm_modname: ptr::null(),
            nm_priv: ptr::null_mut(),
            reserved: [ptr::null_mut(); 4],
        };
        REGISTRATION.set(Registration::Empty);
        assert!(
            std::thread::spawn(|| matches!(REGISTRATION.get(), Registration::Inactive))
                .join()
                .unwrap()
        );
        // SAFETY: both calls receive the same valid, stack-live C descriptor.
        unsafe { node_api::napi_module_register(&module) };
        assert!(matches!(REGISTRATION.get(), Registration::Addon(_)));
        unsafe { node_api::napi_module_register(&module) };
        assert!(matches!(
            REGISTRATION.replace(Registration::Inactive),
            Registration::Invalid
        ));
    }

    unsafe extern "C" fn noop_finalize(_: napi_env, _: *mut c_void, _: *mut c_void) {}

    #[test]
    fn deleting_a_sibling_ref_during_teardown_never_refinalizes_it() {
        let mut tracker = RefTracker::default();
        let first = tracker.add(
            ptr::null_mut(),
            noop_finalize,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        let sibling = tracker.add(
            ptr::null_mut(),
            noop_finalize,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        // Teardown pops one entry at a time. A finalizer that deletes its still
        // pending sibling must unlink it from the tracker before its turn.
        assert_eq!(
            tracker.pop_pending().and_then(|finalizer| finalizer.id),
            Some(sibling)
        );
        assert!(tracker.remove(first), "sibling was still pending");
        assert!(
            tracker.pop_pending().is_none(),
            "a removed sibling must never be dispatched a second time"
        );
    }
}
