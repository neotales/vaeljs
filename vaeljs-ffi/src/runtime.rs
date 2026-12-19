//! Engine-neutral FFI runtime: libraries, calls, scalar memory helpers, and
//! callback ownership.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::ptr;
use std::rc::Rc;

use libffi::middle::{Arg, Cif, CodePtr, Ret};

use crate::callback::{CallbackHandler, CallbackRegistry, RetBuf};
use crate::error::{FfiError, Result};
use crate::library::LibraryRegistry;
use crate::memory;
use crate::types::{CHAR_UNSIGNED, FfiArg, FfiSignature, FfiType, FfiValue};

/// Maximum distinct signatures kept in the prepared-CIF cache. The cache
/// is cleared wholesale when full, so a workload with more live
/// signatures simply re-prepares (NFFI-11).
const MAX_CACHED_CIFS: usize = 512;

/// Combined native FFI state owned by one JavaScript isolate.
pub struct FfiRuntime {
    libraries: RefCell<LibraryRegistry>,
    callbacks: RefCell<CallbackRegistry>,
    /// Prepared libffi CIFs keyed by signature, shared by every call with
    /// that signature instead of re-running `ffi_prep_cif` per call
    /// (NFFI-11).
    cif_cache: RefCell<HashMap<FfiSignature, Rc<Cif>>>,
    /// Number of native calls currently on the stack. Libraries closed while
    /// nonzero are unloaded only after the outermost call returns.
    call_depth: std::cell::Cell<usize>,
    allow: bool,
}

impl std::fmt::Debug for FfiRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiRuntime")
            .field("allow", &self.allow)
            .field("libraries", &self.libraries.borrow().len())
            .field("callbacks", &self.callbacks.borrow().active_len())
            .finish()
    }
}

impl FfiRuntime {
    /// Creates a runtime. `allow` is the sandbox/policy decision made by the
    /// embedder; every entry point except the platform suffix checks it.
    #[must_use]
    pub fn new(allow: bool) -> Self {
        Self {
            libraries: RefCell::new(LibraryRegistry::new()),
            callbacks: RefCell::new(CallbackRegistry::new()),
            cif_cache: RefCell::new(HashMap::new()),
            call_depth: std::cell::Cell::new(0),
            allow,
        }
    }

    /// Returns whether native FFI access is allowed by the embedder policy.
    #[must_use]
    pub fn is_allowed(&self) -> bool {
        self.allow
    }

    /// Enforces the embedder policy.
    ///
    /// # Errors
    ///
    /// Returns [`FfiError::AccessDenied`] when the runtime disabled FFI.
    pub fn check_access(&self) -> Result<()> {
        if self.allow {
            Ok(())
        } else {
            Err(FfiError::AccessDenied(
                "Access to native FFI has been denied by runtime policy".to_owned(),
            ))
        }
    }

    /// Opens a library through the bounded registry.
    ///
    /// `dlopen` (library constructors) runs outside every `RefCell`
    /// borrow: a constructor may invoke a retained JS closure, which may
    /// re-enter FFI ops; holding the libraries borrow across it would
    /// panic inside foreign frames (NFFI-01).
    pub fn open(&self, path: Option<&str>) -> Result<u64> {
        self.check_access()?;
        if self.libraries.borrow().len() >= crate::MAX_OPEN_LIBRARIES {
            return Err(FfiError::TooManyLibraries);
        }
        let library = LibraryRegistry::load(path)?;
        // Two statements (H2): the `RefMut<LibraryRegistry>` temporary
        // drops at the end of this statement, BEFORE `drop(library)`
        // (dlclose) in the match below can re-enter FFI ops.
        let inserted = self.libraries.borrow_mut().insert_new(library);
        match inserted {
            Ok(handle) => Ok(handle),
            Err((error, library)) => {
                drop(library);
                Err(error)
            }
        }
    }

    /// Closes a library and invalidates every callback owned by it. Returns
    /// the code pointers that were unregistered so the engine can release its
    /// event-loop keepalive.
    ///
    /// Ordering (NFFI-02): callbacks are invalidated *before* the library
    /// is unloaded, and `dlclose` runs outside every borrow (NFFI-01), so
    /// a destructor that invokes a retained closure observes it as dead
    /// and cannot panic a registry borrow.
    ///
    /// A close issued from inside a native call (for example from a callback
    /// running in a library being closed) is deferred: the handle becomes
    /// invalid immediately, but `dlclose` runs only after the outermost call
    /// unwinds.
    pub fn close(&self, handle: u64) -> Result<Vec<u64>> {
        self.check_access()?;
        let deferred = self.call_depth.get() > 0;
        // Invalidate first: every owned callback is dead before any
        // destructor runs.
        let removed = self.callbacks.borrow_mut().remove_by_owner(handle);
        let library = self.libraries.borrow_mut().take(handle)?;
        if deferred {
            self.libraries.borrow_mut().retire_or_return(library, true);
        } else {
            // `dlclose` here, with no borrow held.
            drop(library);
        }
        Ok(removed)
    }

    /// Resolves a symbol through a library handle.
    pub fn symbol(&self, handle: u64, name: &str) -> Result<u64> {
        self.check_access()?;
        self.libraries.borrow().symbol(handle, name)
    }

    /// Calls a native function through libffi.
    ///
    /// This method takes `&self` and does not borrow the registries, so a C
    /// function may synchronously re-enter JavaScript, call other FFI ops, and
    /// unregister its own callback without a `RefCell` collision.
    ///
    /// # Errors
    ///
    /// Returns a coded [`FfiError`] for a null target, an argument count/type
    /// mismatch, an out-of-range integer, or a libffi setup failure.
    pub fn call(
        &self,
        signature: &FfiSignature,
        target: u64,
        arguments: &[FfiArg],
    ) -> Result<FfiValue> {
        self.call_depth.set(self.call_depth.get().saturating_add(1));
        let outcome = self.call_inner(signature, target, arguments);
        self.call_depth.set(self.call_depth.get().saturating_sub(1));
        if self.call_depth.get() == 0 {
            // Drop libraries whose `close()` was deferred by a callback.
            // Take them out under a short borrow and `dlclose` outside it:
            // destructors may re-enter JS (NFFI-01).
            let retired = self.libraries.borrow_mut().take_retired();
            drop(retired);
        }
        outcome
    }

    fn call_inner(
        &self,
        signature: &FfiSignature,
        target: u64,
        arguments: &[FfiArg],
    ) -> Result<FfiValue> {
        self.check_access()?;
        if target == 0 {
            return Err(FfiError::InvalidPointer);
        }
        if arguments.len() != signature.arguments.len() {
            return Err(FfiError::InvalidArgValue(format!(
                "Invalid argument count: expected {}, got {}",
                signature.arguments.len(),
                arguments.len()
            )));
        }
        if signature.arguments.len() > crate::MAX_CALL_ARGUMENTS {
            return Err(FfiError::OutOfRange(format!(
                "FFI call declares more than {} arguments",
                crate::MAX_CALL_ARGUMENTS
            )));
        }

        let cif = self.cached_cif(signature)?;

        // Every argument is stored in 16-byte aligned scratch memory. The
        // vector never grows after the pointers below are taken. The
        // buffer comes from a per-thread pool so the hot path does not
        // allocate per call (NFFI-11); nested calls check out distinct
        // buffers re-entrantly.
        let mut storage = checkout_arg_storage(arguments.len());
        let mut cstrings: Vec<CString> = Vec::new();
        for (index, (ty, argument)) in signature.arguments.iter().zip(arguments).enumerate() {
            let ty = *ty;
            match ty {
                FfiType::Void => {
                    return Err(FfiError::InvalidArgValue(
                        "A function argument must not be 'void'".to_owned(),
                    ));
                }
                FfiType::Pointer | FfiType::Buffer | FfiType::ArrayBuffer | FfiType::Function => {
                    let FfiArg::Pointer(value) = argument else {
                        return Err(invalid_argument_type(index, ty));
                    };
                    // SAFETY: scratch storage is aligned and 16 bytes wide.
                    unsafe {
                        ptr::write_unaligned(
                            storage[index].0.as_mut_ptr() as *mut *mut c_void,
                            *value as usize as *mut c_void,
                        );
                    }
                }
                FfiType::String => {
                    let FfiArg::String(value) = argument else {
                        return Err(invalid_argument_type(index, ty));
                    };
                    let cstring = CString::new(value.as_str()).map_err(|_| {
                        FfiError::InvalidArgValue(format!(
                            "Argument {index} must not contain null bytes"
                        ))
                    })?;
                    cstrings.push(cstring);
                    let pointer = cstrings.last().expect("just pushed").as_ptr() as *const c_char;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(
                            storage[index].0.as_mut_ptr() as *mut *const c_char,
                            pointer,
                        );
                    }
                }
                FfiType::Bool => {
                    let value = expect_bool(argument, index)?;
                    // SAFETY: see above.
                    unsafe { ptr::write_unaligned(storage[index].0.as_mut_ptr(), value) };
                }
                FfiType::Char if CHAR_UNSIGNED => {
                    let value = expect_u64(argument, index)?;
                    let value = u8::try_from(value).map_err(|_| out_of_range(index, ty))?;
                    // SAFETY: see above.
                    unsafe { ptr::write_unaligned(storage[index].0.as_mut_ptr(), value) };
                }
                FfiType::Char | FfiType::Int8 => {
                    let value = expect_i64(argument, index)?;
                    let value = i8::try_from(value).map_err(|_| out_of_range(index, ty))?;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut i8, value)
                    };
                }
                FfiType::Uint8 => {
                    let value = expect_u64(argument, index)?;
                    let value = u8::try_from(value).map_err(|_| out_of_range(index, ty))?;
                    // SAFETY: see above.
                    unsafe { ptr::write_unaligned(storage[index].0.as_mut_ptr(), value) };
                }
                FfiType::Int16 => {
                    let value = expect_i64(argument, index)?;
                    let value = i16::try_from(value).map_err(|_| out_of_range(index, ty))?;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut i16, value)
                    };
                }
                FfiType::Uint16 => {
                    let value = expect_u64(argument, index)?;
                    let value = u16::try_from(value).map_err(|_| out_of_range(index, ty))?;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut u16, value)
                    };
                }
                FfiType::Int32 => {
                    let value = expect_i64(argument, index)?;
                    let value = i32::try_from(value).map_err(|_| out_of_range(index, ty))?;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut i32, value)
                    };
                }
                FfiType::Uint32 => {
                    let value = expect_u64(argument, index)?;
                    let value = u32::try_from(value).map_err(|_| out_of_range(index, ty))?;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut u32, value)
                    };
                }
                FfiType::Int64 => {
                    let value = expect_i64(argument, index)?;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut i64, value)
                    };
                }
                FfiType::Uint64 => {
                    let value = expect_u64(argument, index)?;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut u64, value)
                    };
                }
                FfiType::Float | FfiType::Float32 => {
                    let value = expect_f64(argument, index)? as f32;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut f32, value)
                    };
                }
                FfiType::Double | FfiType::Float64 => {
                    let value = expect_f64(argument, index)?;
                    // SAFETY: see above.
                    unsafe {
                        ptr::write_unaligned(storage[index].0.as_mut_ptr() as *mut f64, value)
                    };
                }
            }
        }

        let arguments: Vec<Arg<'_>> = storage.iter().map(Arg::new).collect();
        let mut return_buf = RetBuf::default();
        let return_pointer = if signature.return_type == FfiType::Void {
            Ret::void()
        } else {
            Ret::new(&mut return_buf)
        };
        let code = CodePtr::from_ptr(target as usize as *const c_void);
        // SAFETY: the caller supplied a function address and a signature it
        // promises matches the C function. The FFI capability is explicitly
        // unsafe; all argument storage is correctly typed above.
        unsafe { cif.call_return_into(code, &arguments, return_pointer) };

        let outcome = read_return(signature.return_type, &return_buf);
        checkin_arg_storage(storage);
        Ok(outcome)
    }

    /// Returns the prepared CIF for `signature`, building and caching it
    /// on first use (NFFI-11).
    fn cached_cif(&self, signature: &FfiSignature) -> Result<Rc<Cif>> {
        if let Some(cif) = self.cif_cache.borrow().get(signature) {
            return Ok(Rc::clone(cif));
        }
        let cif = Rc::new(
            Cif::try_new(signature.ffi_argument_types(), signature.ffi_return_type())
                .map_err(|error| FfiError::CallFailed(format!("libffi: {error:?}")))?,
        );
        let mut cache = self.cif_cache.borrow_mut();
        if cache.len() >= MAX_CACHED_CIFS {
            cache.clear();
        }
        cache.insert(signature.clone(), Rc::clone(&cif));
        Ok(cif)
    }

    /// Reads one scalar value from `pointer + offset`.
    pub fn read_scalar(&self, pointer: u64, offset: u64, ty: FfiType) -> Result<FfiValue> {
        self.check_access()?;
        Ok(match ty {
            FfiType::Void => {
                return Err(FfiError::InvalidArgValue(
                    "Cannot read a 'void' value".to_owned(),
                ));
            }
            FfiType::Pointer
            | FfiType::Buffer
            | FfiType::ArrayBuffer
            | FfiType::Function
            | FfiType::String => FfiValue::Pointer(memory::read_pointer(pointer, offset)?),
            FfiType::Bool => FfiValue::Bool(memory::read_u8(pointer, offset)? != 0),
            FfiType::Char if CHAR_UNSIGNED => {
                FfiValue::U64(u64::from(memory::read_u8(pointer, offset)?))
            }
            FfiType::Char | FfiType::Int8 => {
                FfiValue::I64(i64::from(memory::read_i8(pointer, offset)?))
            }
            FfiType::Uint8 => FfiValue::U64(u64::from(memory::read_u8(pointer, offset)?)),
            FfiType::Int16 => FfiValue::I64(i64::from(memory::read_i16(pointer, offset)?)),
            FfiType::Uint16 => FfiValue::U64(u64::from(memory::read_u16(pointer, offset)?)),
            FfiType::Int32 => FfiValue::I64(i64::from(memory::read_i32(pointer, offset)?)),
            FfiType::Uint32 => FfiValue::U64(u64::from(memory::read_u32(pointer, offset)?)),
            FfiType::Int64 => FfiValue::I64(memory::read_i64(pointer, offset)?),
            FfiType::Uint64 => FfiValue::U64(memory::read_u64(pointer, offset)?),
            FfiType::Float | FfiType::Float32 => {
                FfiValue::F64(f64::from(memory::read_f32(pointer, offset)?))
            }
            FfiType::Double | FfiType::Float64 => FfiValue::F64(memory::read_f64(pointer, offset)?),
        })
    }

    /// Writes one scalar value at `pointer + offset`.
    pub fn write_scalar(
        &self,
        pointer: u64,
        offset: u64,
        ty: FfiType,
        value: FfiValue,
    ) -> Result<()> {
        self.check_access()?;
        match ty {
            FfiType::Void => Err(FfiError::InvalidArgValue(
                "Cannot write a 'void' value".to_owned(),
            )),
            FfiType::Pointer
            | FfiType::Buffer
            | FfiType::ArrayBuffer
            | FfiType::Function
            | FfiType::String => {
                let FfiValue::Pointer(value) = value else {
                    return Err(write_type_error(ty));
                };
                memory::write_pointer(pointer, offset, value)
            }
            FfiType::Bool => {
                let value = matches!(value, FfiValue::Bool(true))
                    || matches!(value, FfiValue::I64(v) if v != 0)
                    || matches!(value, FfiValue::U64(v) if v != 0);
                memory::write_u8(pointer, offset, u8::from(value))
            }
            FfiType::Char if CHAR_UNSIGNED => {
                let value = expect_value_u64(value, ty)?;
                memory::write_u8(
                    pointer,
                    offset,
                    u8::try_from(value).map_err(|_| write_out_of_range(ty))?,
                )
            }
            FfiType::Char | FfiType::Int8 => {
                let value = expect_value_i64(value, ty)?;
                memory::write_i8(
                    pointer,
                    offset,
                    i8::try_from(value).map_err(|_| write_out_of_range(ty))?,
                )
            }
            FfiType::Uint8 => {
                let value = expect_value_u64(value, ty)?;
                memory::write_u8(
                    pointer,
                    offset,
                    u8::try_from(value).map_err(|_| write_out_of_range(ty))?,
                )
            }
            FfiType::Int16 => {
                let value = expect_value_i64(value, ty)?;
                memory::write_i16(
                    pointer,
                    offset,
                    i16::try_from(value).map_err(|_| write_out_of_range(ty))?,
                )
            }
            FfiType::Uint16 => {
                let value = expect_value_u64(value, ty)?;
                memory::write_u16(
                    pointer,
                    offset,
                    u16::try_from(value).map_err(|_| write_out_of_range(ty))?,
                )
            }
            FfiType::Int32 => {
                let value = expect_value_i64(value, ty)?;
                memory::write_i32(
                    pointer,
                    offset,
                    i32::try_from(value).map_err(|_| write_out_of_range(ty))?,
                )
            }
            FfiType::Uint32 => {
                let value = expect_value_u64(value, ty)?;
                memory::write_u32(
                    pointer,
                    offset,
                    u32::try_from(value).map_err(|_| write_out_of_range(ty))?,
                )
            }
            FfiType::Int64 => {
                let value = expect_value_i64(value, ty)?;
                memory::write_i64(pointer, offset, value)
            }
            FfiType::Uint64 => {
                let value = expect_value_u64(value, ty)?;
                memory::write_u64(pointer, offset, value)
            }
            FfiType::Float | FfiType::Float32 => {
                let value = expect_value_f64(value, ty)? as f32;
                memory::write_f32(pointer, offset, value)
            }
            FfiType::Double | FfiType::Float64 => {
                let value = expect_value_f64(value, ty)?;
                memory::write_f64(pointer, offset, value)
            }
        }
    }

    /// Copies JavaScript bytes into a native address.
    pub fn export_bytes(&self, pointer: u64, bytes: &[u8]) -> Result<()> {
        self.check_access()?;
        memory::write_bytes(pointer, bytes)
    }

    /// Reads a NUL-terminated C string.
    pub fn to_string(&self, pointer: u64, max_len: usize) -> Result<Option<String>> {
        self.check_access()?;
        memory::read_cstring(pointer, max_len)
    }

    /// Copies a bounded native range into a new byte vector.
    pub fn read_bytes(&self, pointer: u64, length: usize) -> Result<Vec<u8>> {
        self.check_access()?;
        memory::read_bytes(pointer, length)
    }

    /// Registers a libffi closure owned by `owner` (or unowned for
    /// [`FfiRuntime::open`] handles used through `registerCallback`).
    pub fn register_callback(
        &self,
        owner: Option<u64>,
        signature: FfiSignature,
        handler: CallbackHandler,
    ) -> Result<u64> {
        self.check_access()?;
        self.callbacks
            .borrow_mut()
            .register(signature, owner, handler)
    }

    /// Unregisters one callback.
    pub fn unregister_callback(&self, code: u64) -> Result<()> {
        self.check_access()?;
        if self.callbacks.borrow_mut().unregister(code) {
            Ok(())
        } else {
            Err(FfiError::InvalidArgValue("Callback not found".to_owned()))
        }
    }

    /// Updates the ref count of one callback.
    pub fn set_callback_ref(&self, code: u64, enabled: bool) -> Result<usize> {
        self.check_access()?;
        self.callbacks.borrow_mut().set_ref(code, enabled)
    }

    /// Returns the ref count of one callback.
    #[must_use]
    pub fn callback_ref_count(&self, code: u64) -> Option<usize> {
        self.callbacks.borrow().ref_count(code)
    }

    /// Returns the number of foreign-thread closure calls observed.
    #[must_use]
    pub fn callback_wrong_thread_calls(&self) -> usize {
        self.callbacks.borrow().wrong_thread_calls()
    }

    /// Returns the number of active callbacks.
    #[must_use]
    pub fn active_callbacks(&self) -> usize {
        self.callbacks.borrow().active_len()
    }

    /// Returns the number of open libraries.
    #[must_use]
    pub fn open_libraries(&self) -> usize {
        self.libraries.borrow().len()
    }

    /// Drops all callback handlers so no engine root outlives its isolate.
    ///
    /// Called by the runtimes before engine teardown. The libffi trampolines
    /// remain allocated and return zero for any stale C pointer.
    pub fn shutdown(&self) {
        self.callbacks.borrow_mut().clear_handlers();
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct ArgStorage([u8; 16]);

thread_local! {
    /// Per-thread pool of argument scratch buffers. A stack (not a single
    /// slot) so a callback that re-enters FFI checks out a *different*
    /// buffer while the outer call's buffer is still live (NFFI-11).
    static ARG_STORAGE_POOL: RefCell<Vec<Vec<ArgStorage>>> = const { RefCell::new(Vec::new()) };
}

fn checkout_arg_storage(count: usize) -> Vec<ArgStorage> {
    let mut storage = ARG_STORAGE_POOL
        .with(|pool| pool.borrow_mut().pop())
        .unwrap_or_default();
    storage.clear();
    storage.resize(count, ArgStorage::default());
    storage
}

fn checkin_arg_storage(mut storage: Vec<ArgStorage>) {
    storage.clear();
    ARG_STORAGE_POOL.with(|pool| {
        let mut pool = pool.borrow_mut();
        if pool.len() < 8 {
            pool.push(storage);
        }
    });
}

/// Largest integer exactly representable as a JavaScript `number` (2^53 - 1).
const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

fn invalid_argument_type(index: usize, ty: FfiType) -> FfiError {
    FfiError::InvalidArgValue(format!("Argument {index} must be a {} value", ty.as_str()))
}

fn out_of_range(index: usize, ty: FfiType) -> FfiError {
    FfiError::OutOfRange(format!(
        "Argument {index} is outside the range of {}",
        ty.as_str()
    ))
}

fn write_type_error(ty: FfiType) -> FfiError {
    FfiError::InvalidArgValue(format!("Value must be a {}", ty.as_str()))
}

fn write_out_of_range(ty: FfiType) -> FfiError {
    FfiError::OutOfRange(format!("Value is outside the range of {}", ty.as_str()))
}

fn expect_bool(argument: &FfiArg, index: usize) -> Result<u8> {
    match argument {
        FfiArg::Bool(value) => Ok(u8::from(*value)),
        FfiArg::I64(value) if (*value == 0 || *value == 1) => Ok(*value as u8),
        FfiArg::U64(value) if (*value == 0 || *value == 1) => Ok(*value as u8),
        _ => Err(invalid_argument_type(index, FfiType::Bool)),
    }
}

fn expect_i64(argument: &FfiArg, index: usize) -> Result<i64> {
    match argument {
        FfiArg::I64(value) => Ok(*value),
        FfiArg::U64(value) => {
            i64::try_from(*value).map_err(|_| out_of_range(index, FfiType::Int64))
        }
        _ => Err(invalid_argument_type(index, FfiType::Int64)),
    }
}

fn expect_u64(argument: &FfiArg, index: usize) -> Result<u64> {
    match argument {
        FfiArg::U64(value) => Ok(*value),
        FfiArg::I64(value) => {
            u64::try_from(*value).map_err(|_| out_of_range(index, FfiType::Uint64))
        }
        _ => Err(invalid_argument_type(index, FfiType::Uint64)),
    }
}

fn expect_f64(argument: &FfiArg, index: usize) -> Result<f64> {
    match argument {
        FfiArg::F32(value) => Ok(f64::from(*value)),
        FfiArg::F64(value) => Ok(*value),
        FfiArg::I64(value) => Ok(*value as f64),
        FfiArg::U64(value) => Ok(*value as f64),
        _ => Err(invalid_argument_type(index, FfiType::Double)),
    }
}

fn expect_value_i64(value: FfiValue, ty: FfiType) -> Result<i64> {
    match value {
        FfiValue::I64(value) => Ok(value),
        FfiValue::U64(value) => i64::try_from(value).map_err(|_| write_out_of_range(ty)),
        FfiValue::Bool(value) => Ok(i64::from(value)),
        FfiValue::F64(value)
            if value.is_finite() && value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER_F64 =>
        {
            Ok(value as i64)
        }
        _ => Err(write_type_error(ty)),
    }
}

fn expect_value_u64(value: FfiValue, ty: FfiType) -> Result<u64> {
    match value {
        FfiValue::U64(value) => Ok(value),
        FfiValue::I64(value) => u64::try_from(value).map_err(|_| write_out_of_range(ty)),
        FfiValue::Bool(value) => Ok(u64::from(value)),
        FfiValue::F64(value)
            if value.is_finite()
                && value.fract() == 0.0
                && (0.0..=MAX_SAFE_INTEGER_F64).contains(&value) =>
        {
            Ok(value as u64)
        }
        _ => Err(write_type_error(ty)),
    }
}

fn expect_value_f64(value: FfiValue, ty: FfiType) -> Result<f64> {
    match value {
        FfiValue::F64(value) => Ok(value),
        FfiValue::I64(value) => Ok(value as f64),
        FfiValue::U64(value) => Ok(value as f64),
        FfiValue::Bool(value) => Ok(f64::from(u8::from(value))),
        _ => Err(write_type_error(ty)),
    }
}

fn read_return(ty: FfiType, buffer: &RetBuf) -> FfiValue {
    let pointer = buffer.0.as_ptr();
    match ty {
        FfiType::Void => FfiValue::Void,
        FfiType::Pointer
        | FfiType::Buffer
        | FfiType::ArrayBuffer
        | FfiType::Function
        | FfiType::String => {
            // SAFETY: libffi wrote a pointer-sized value into the aligned
            // buffer for a pointer return type.
            let value = unsafe { ptr::read_unaligned(pointer as *const *const c_void) };
            FfiValue::Pointer(value as usize as u64)
        }
        FfiType::Bool => {
            // SAFETY: libffi wrote one byte.
            FfiValue::Bool(unsafe { *pointer } != 0)
        }
        FfiType::Char if CHAR_UNSIGNED => {
            // SAFETY: libffi wrote one byte.
            FfiValue::U64(u64::from(unsafe { *pointer }))
        }
        FfiType::Char | FfiType::Int8 => {
            // SAFETY: libffi wrote one byte.
            FfiValue::I64(i64::from(unsafe { *(pointer as *const i8) }))
        }
        FfiType::Uint8 => {
            // SAFETY: libffi wrote one byte.
            FfiValue::U64(u64::from(unsafe { *pointer }))
        }
        FfiType::Int16 => {
            // SAFETY: libffi wrote two bytes.
            FfiValue::I64(i64::from(unsafe { *(pointer as *const i16) }))
        }
        FfiType::Uint16 => {
            // SAFETY: libffi wrote two bytes.
            FfiValue::U64(u64::from(unsafe { *(pointer as *const u16) }))
        }
        FfiType::Int32 => {
            // SAFETY: libffi wrote four bytes.
            FfiValue::I64(i64::from(unsafe { *(pointer as *const i32) }))
        }
        FfiType::Uint32 => {
            // SAFETY: libffi wrote four bytes.
            FfiValue::U64(u64::from(unsafe { *(pointer as *const u32) }))
        }
        FfiType::Int64 => {
            // SAFETY: libffi wrote eight bytes.
            FfiValue::I64(unsafe { *(pointer as *const i64) })
        }
        FfiType::Uint64 => {
            // SAFETY: libffi wrote eight bytes.
            FfiValue::U64(unsafe { *(pointer as *const u64) })
        }
        FfiType::Float | FfiType::Float32 => {
            // SAFETY: libffi wrote four bytes.
            FfiValue::F64(f64::from(unsafe { *(pointer as *const f32) }))
        }
        FfiType::Double | FfiType::Float64 => {
            // SAFETY: libffi wrote eight bytes.
            FfiValue::F64(unsafe { *(pointer as *const f64) })
        }
    }
}
