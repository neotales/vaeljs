//! Native tests against the current process namespace and libffi closures.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use vaeljs_ffi::callback::RetBuf;
use vaeljs_ffi::memory;
use vaeljs_ffi::{
    FfiArg, FfiError, FfiRuntime, FfiSignature, FfiType, FfiValue, MAX_OPEN_LIBRARIES,
};

fn signature(arguments: &[FfiType], return_type: FfiType) -> FfiSignature {
    FfiSignature {
        arguments: arguments.to_vec(),
        return_type,
    }
}

/// Exported name of the C `time` function.
///
/// `ucrtbase.dll` (and `msvcrt.dll`) do not export `time`: MSVC headers
/// implement it as an inline wrapper around `_time64`, whose `__time64_t`
/// argument/result are 64-bit just like `time_t` on 64-bit Unix. The other
/// CRT symbols exercised here (`strlen`, `abs`, `qsort`) are real exports
/// of both DLLs and need no renaming.
#[cfg(windows)]
const TIME_SYMBOL: &str = "_time64";
#[cfg(not(windows))]
const TIME_SYMBOL: &str = "time";

/// Opens a C runtime handle portably.
///
/// `open(None)` opens the current process (executable) on every platform, but
/// on Windows the executable does not export CRT symbols such as `strlen`.
/// Fall back to the Universal CRT, then the legacy CRT, validating `strlen`
/// before accepting a handle.
fn open_libc(runtime: &FfiRuntime) -> u64 {
    #[cfg(windows)]
    {
        for candidate in ["ucrtbase.dll", "msvcrt.dll"] {
            if let Ok(handle) = runtime.open(Some(candidate)) {
                if runtime.symbol(handle, "strlen").is_ok() {
                    return handle;
                }
                let _ = runtime.close(handle);
            }
        }
    }
    runtime.open(None).expect("current process namespace")
}

#[test]
fn process_namespace_strlen_abs_and_time() {
    let runtime = FfiRuntime::new(true);
    // `open(None)` must still open the executable itself and return a usable
    // handle on every platform (even where it exports no CRT symbols).
    let self_handle = runtime.open(None).expect("current process namespace");
    runtime.close(self_handle).expect("close self");

    let library = open_libc(&runtime);

    let strlen = runtime.symbol(library, "strlen").expect("strlen");
    let value = runtime
        .call(
            &signature(&[FfiType::String], FfiType::Int32),
            strlen,
            &[FfiArg::String("vaeljs".to_owned())],
        )
        .expect("strlen call");
    assert_eq!(value, FfiValue::I64(6));

    let abs = runtime.symbol(library, "abs").expect("abs");
    let value = runtime
        .call(
            &signature(&[FfiType::Int32], FfiType::Int32),
            abs,
            &[FfiArg::I64(-42)],
        )
        .expect("abs call");
    assert_eq!(value, FfiValue::I64(42));

    let time = runtime.symbol(library, TIME_SYMBOL).expect("time");
    let value = runtime
        .call(
            &signature(&[FfiType::Pointer], FfiType::Int64),
            time,
            &[FfiArg::Pointer(0)],
        )
        .expect("time call");
    assert!(matches!(value, FfiValue::I64(seconds) if seconds > 1_600_000_000));

    runtime.close(library).expect("close");
}

#[test]
fn scalar_memory_reads_and_writes_are_bounded() {
    let runtime = FfiRuntime::new(true);
    let mut bytes = [0u8; 64];
    let pointer = bytes.as_mut_ptr() as usize as u64;

    runtime
        .write_scalar(pointer, 0, FfiType::Int8, FfiValue::I64(-7))
        .unwrap();
    runtime
        .write_scalar(pointer, 1, FfiType::Uint8, FfiValue::U64(250))
        .unwrap();
    runtime
        .write_scalar(pointer, 2, FfiType::Int16, FfiValue::I64(-1234))
        .unwrap();
    runtime
        .write_scalar(pointer, 4, FfiType::Uint16, FfiValue::U64(65_000))
        .unwrap();
    runtime
        .write_scalar(pointer, 8, FfiType::Int32, FfiValue::I64(-123_456))
        .unwrap();
    runtime
        .write_scalar(pointer, 12, FfiType::Uint32, FfiValue::U64(4_000_000_000))
        .unwrap();
    runtime
        .write_scalar(pointer, 16, FfiType::Int64, FfiValue::I64(-9_000_000_000))
        .unwrap();
    runtime
        .write_scalar(pointer, 24, FfiType::Uint64, FfiValue::U64(u64::MAX))
        .unwrap();
    runtime
        .write_scalar(pointer, 32, FfiType::Float32, FfiValue::F64(1.5))
        .unwrap();
    runtime
        .write_scalar(pointer, 40, FfiType::Float64, FfiValue::F64(-2.25))
        .unwrap();

    assert_eq!(
        runtime.read_scalar(pointer, 0, FfiType::Int8).unwrap(),
        FfiValue::I64(-7)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 1, FfiType::Uint8).unwrap(),
        FfiValue::U64(250)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 2, FfiType::Int16).unwrap(),
        FfiValue::I64(-1234)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 4, FfiType::Uint16).unwrap(),
        FfiValue::U64(65_000)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 8, FfiType::Int32).unwrap(),
        FfiValue::I64(-123_456)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 12, FfiType::Uint32).unwrap(),
        FfiValue::U64(4_000_000_000)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 16, FfiType::Int64).unwrap(),
        FfiValue::I64(-9_000_000_000)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 24, FfiType::Uint64).unwrap(),
        FfiValue::U64(u64::MAX)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 32, FfiType::Float32).unwrap(),
        FfiValue::F64(1.5)
    );
    assert_eq!(
        runtime.read_scalar(pointer, 40, FfiType::Float64).unwrap(),
        FfiValue::F64(-2.25)
    );

    let out_of_range = runtime
        .write_scalar(pointer, 0, FfiType::Int8, FfiValue::I64(128))
        .unwrap_err();
    assert_eq!(out_of_range.code(), "ERR_OUT_OF_RANGE");
    assert_eq!(memory::read_i8(0, 0).unwrap_err(), FfiError::InvalidPointer);
    assert!(memory::read_bytes(pointer, memory::MAX_TRANSFER_BYTES + 1).is_err());
}

#[test]
fn cstring_reads_stop_at_the_cap_and_null_is_none() {
    let runtime = FfiRuntime::new(true);
    let bytes = b"hello\0";
    let pointer = bytes.as_ptr() as usize as u64;
    assert_eq!(
        runtime.to_string(pointer, 32).unwrap(),
        Some("hello".to_owned())
    );
    assert_eq!(runtime.to_string(0, 32).unwrap(), None);
    assert!(runtime.to_string(pointer, 4).is_err());

    let unterminated = [0x41u8; 8];
    let pointer = unterminated.as_ptr() as usize as u64;
    assert!(runtime.to_string(pointer, 8).is_err());
}

#[test]
fn export_bytes_copies_and_rejects_null() {
    let runtime = FfiRuntime::new(true);
    let mut target = [0u8; 4];
    let pointer = target.as_mut_ptr() as usize as u64;
    runtime.export_bytes(pointer, &[1, 2, 3, 4]).unwrap();
    assert_eq!(target, [1, 2, 3, 4]);
    assert_eq!(
        runtime.export_bytes(0, &[1]).unwrap_err(),
        FfiError::InvalidPointer
    );
}

#[test]
fn qsort_callback_sorts_with_an_owner_thread_closure() {
    let runtime = FfiRuntime::new(true);
    let library = open_libc(&runtime);
    let qsort = runtime.symbol(library, "qsort").unwrap();

    let values = Arc::new(AtomicUsize::new(0));
    let values_for_handler = Arc::clone(&values);
    let callback = runtime
        .register_callback(
            Some(library),
            signature(&[FfiType::Pointer, FfiType::Pointer], FfiType::Int32),
            Box::new(move |args: &[FfiValue]| {
                values_for_handler.fetch_add(1, Ordering::AcqRel);
                let a = match args[0] {
                    FfiValue::Pointer(value) => memory::read_i64(value, 0)?,
                    _ => 0,
                };
                let b = match args[1] {
                    FfiValue::Pointer(value) => memory::read_i64(value, 0)?,
                    _ => 0,
                };
                Ok(FfiValue::I64(a.cmp(&b) as i64))
            }),
        )
        .expect("register callback");

    let mut data = [5i64, 3, 1, 4, 2];
    let pointer = data.as_mut_ptr() as usize as u64;
    runtime
        .call(
            &signature(
                &[
                    FfiType::Buffer,
                    FfiType::Uint64,
                    FfiType::Uint64,
                    FfiType::Pointer,
                ],
                FfiType::Void,
            ),
            qsort,
            &[
                FfiArg::Pointer(pointer),
                FfiArg::U64(5),
                FfiArg::U64(8),
                FfiArg::Pointer(callback),
            ],
        )
        .expect("qsort");
    assert_eq!(data, [1, 2, 3, 4, 5]);
    assert!(values.load(Ordering::Acquire) > 0);

    runtime.unregister_callback(callback).unwrap();
    assert_eq!(runtime.active_callbacks(), 0);
    runtime.close(library).unwrap();
}

#[test]
fn foreign_thread_callback_calls_are_rejected_without_touching_the_handler() {
    let runtime = FfiRuntime::new(true);
    let handler_calls = Arc::new(AtomicUsize::new(0));
    let handler_calls_for_handler = Arc::clone(&handler_calls);
    let code = runtime
        .register_callback(
            None,
            signature(&[FfiType::Int32], FfiType::Int32),
            Box::new(move |args: &[FfiValue]| {
                handler_calls_for_handler.fetch_add(1, Ordering::AcqRel);
                Ok(FfiValue::I64(match args[0] {
                    FfiValue::I64(value) => value + 1,
                    _ => 0,
                }))
            }),
        )
        .unwrap();

    let thread_code = code;
    let result = std::thread::spawn(move || {
        // SAFETY: the test registers this exact `(int32) -> int32` signature.
        let callback: extern "C" fn(i32) -> i32 =
            unsafe { std::mem::transmute(thread_code as usize as *const ()) };
        callback(41)
    })
    .join()
    .unwrap();
    assert_eq!(result, 0);
    assert_eq!(handler_calls.load(Ordering::Acquire), 0);
    assert_eq!(runtime.callback_wrong_thread_calls(), 1);

    runtime.unregister_callback(code).unwrap();
}

#[test]
fn unregistered_closure_is_retired_and_returns_zero() {
    let runtime = FfiRuntime::new(true);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_handler = Arc::clone(&calls);
    let code = runtime
        .register_callback(
            None,
            signature(&[FfiType::Int32], FfiType::Int32),
            Box::new(move |args: &[FfiValue]| {
                calls_for_handler.fetch_add(1, Ordering::AcqRel);
                Ok(FfiValue::I64(match args[0] {
                    FfiValue::I64(value) => value * 2,
                    _ => 0,
                }))
            }),
        )
        .unwrap();

    // SAFETY: the test registered this exact signature.
    let callback: extern "C" fn(i32) -> i32 =
        unsafe { std::mem::transmute(code as usize as *const ()) };
    assert_eq!(callback(21), 42);
    runtime.unregister_callback(code).unwrap();
    assert_eq!(callback(21), 0);
    assert_eq!(calls.load(Ordering::Acquire), 1);
}

#[test]
fn library_and_callback_bounds_are_enforced() {
    let runtime = FfiRuntime::new(true);
    let mut handles = Vec::new();
    for _ in 0..MAX_OPEN_LIBRARIES {
        handles.push(runtime.open(None).unwrap());
    }
    assert!(matches!(
        runtime.open(None).unwrap_err(),
        FfiError::TooManyLibraries
    ));
    for handle in handles {
        runtime.close(handle).unwrap();
    }

    let mut callbacks = Vec::new();
    for _ in 0..vaeljs_ffi::MAX_ACTIVE_CALLBACKS {
        callbacks.push(
            runtime
                .register_callback(
                    None,
                    signature(&[], FfiType::Void),
                    Box::new(|_| Ok(FfiValue::Void)),
                )
                .unwrap(),
        );
    }
    assert!(matches!(
        runtime
            .register_callback(
                None,
                signature(&[], FfiType::Void),
                Box::new(|_| Ok(FfiValue::Void)),
            )
            .unwrap_err(),
        FfiError::TooManyCallbacks
    ));
    for code in callbacks {
        runtime.unregister_callback(code).unwrap();
    }
}

#[test]
fn closing_a_library_invalidates_its_callbacks() {
    let runtime = FfiRuntime::new(true);
    let library = runtime.open(None).unwrap();
    let code = runtime
        .register_callback(
            Some(library),
            signature(&[], FfiType::Int32),
            Box::new(|_| Ok(FfiValue::I64(7))),
        )
        .unwrap();
    let removed = runtime.close(library).unwrap();
    assert_eq!(removed, vec![code]);
    assert_eq!(runtime.active_callbacks(), 0);
    assert!(matches!(
        runtime.unregister_callback(code),
        Err(FfiError::InvalidArgValue(_))
    ));
}

#[test]
fn access_denied_is_reported_by_every_native_entry_point() {
    let runtime = FfiRuntime::new(false);
    assert!(matches!(
        runtime.open(None).unwrap_err(),
        FfiError::AccessDenied(_)
    ));
    assert!(matches!(
        runtime.read_scalar(1, 0, FfiType::Uint8).unwrap_err(),
        FfiError::AccessDenied(_)
    ));
    assert!(matches!(
        runtime
            .register_callback(
                None,
                signature(&[], FfiType::Void),
                Box::new(|_| Ok(FfiValue::Void))
            )
            .unwrap_err(),
        FfiError::AccessDenied(_)
    ));
}

#[test]
fn ret_buffer_is_aligned_for_libffi() {
    assert_eq!(std::mem::align_of::<RetBuf>(), 16);
    assert_eq!(std::mem::size_of::<RetBuf>(), 16);
}

#[test]
fn callback_can_unregister_itself_without_a_borrow_panic() {
    use std::cell::Cell;

    let runtime = FfiRuntime::new(true);
    let runtime_pointer = &runtime as *const FfiRuntime;
    let code_cell = std::rc::Rc::new(Cell::new(0u64));
    let code_for_handler = std::rc::Rc::clone(&code_cell);
    let code = runtime
        .register_callback(
            None,
            signature(&[], FfiType::Int32),
            Box::new(move |_| {
                // Mirrors JS calling `lib.unregisterCallback(self)` from inside
                // the callback: the trampoline must not hold the slot borrow.
                let runtime = unsafe { &*runtime_pointer };
                runtime.unregister_callback(code_for_handler.get()).unwrap();
                Ok(FfiValue::I64(7))
            }),
        )
        .expect("register callback");
    code_cell.set(code);

    // SAFETY: the test registered this exact `() -> int32` signature.
    let callback: extern "C" fn() -> i32 =
        unsafe { std::mem::transmute(code as usize as *const ()) };
    assert_eq!(callback(), 7);
    assert_eq!(runtime.active_callbacks(), 0);
    assert_eq!(callback(), 0);
}

#[test]
fn callback_can_close_its_library_without_unloading_running_code() {
    use std::cell::Cell;

    let runtime = FfiRuntime::new(true);
    let library = open_libc(&runtime);
    let qsort = runtime.symbol(library, "qsort").unwrap();
    let runtime_pointer = &runtime as *const FfiRuntime;
    let calls = std::rc::Rc::new(Cell::new(0usize));
    let calls_for_handler = std::rc::Rc::clone(&calls);
    let callback = runtime
        .register_callback(
            Some(library),
            signature(&[FfiType::Pointer, FfiType::Pointer], FfiType::Int32),
            Box::new(move |_| {
                let runtime = unsafe { &*runtime_pointer };
                if calls_for_handler.get() == 0 {
                    // Closing the library that is currently executing qsort
                    // must only mark it closed; `dlclose` is deferred until the
                    // outermost call returns.
                    runtime.close(library).expect("deferred close");
                }
                calls_for_handler.set(calls_for_handler.get() + 1);
                Ok(FfiValue::I64(0))
            }),
        )
        .unwrap();

    let mut data = [3i64, 1, 2];
    let pointer = data.as_mut_ptr() as usize as u64;
    runtime
        .call(
            &signature(
                &[
                    FfiType::Buffer,
                    FfiType::Uint64,
                    FfiType::Uint64,
                    FfiType::Pointer,
                ],
                FfiType::Void,
            ),
            qsort,
            &[
                FfiArg::Pointer(pointer),
                FfiArg::U64(3),
                FfiArg::U64(8),
                FfiArg::Pointer(callback),
            ],
        )
        .expect("qsort with close inside callback");
    assert!(calls.get() > 0);
    assert_eq!(runtime.active_callbacks(), 0);
    assert!(matches!(
        runtime.symbol(library, "qsort"),
        Err(FfiError::LibraryClosed)
    ));
}

#[test]
fn cstring_scan_of_a_zero_cap_is_rejected() {
    let runtime = FfiRuntime::new(true);
    let bytes = b"x\0";
    let pointer = bytes.as_ptr() as usize as u64;
    assert!(runtime.to_string(pointer, 0).is_err());
    assert!(runtime.to_string(pointer, 1).is_err());
    assert_eq!(runtime.to_string(pointer, 2).unwrap(), Some("x".to_owned()));
}

#[test]
fn callback_slots_are_reused_after_unregister() {
    // NFFI-10: the retained cap must not be a cumulative lifetime cap.
    // Registering/unregistering far beyond the old 4096 cumulative bound
    // reuses the freed slot (same signature) and stays bounded.
    use vaeljs_ffi::callback::CallbackRegistry;
    let mut registry = CallbackRegistry::new();
    let sig = || signature(&[], FfiType::Void);
    for _ in 0..5000 {
        let code = registry
            .register(sig(), None, Box::new(|_| Ok(FfiValue::Void)))
            .unwrap();
        assert!(registry.unregister(code));
    }
    assert_eq!(registry.active_len(), 0);
    assert_eq!(
        registry.allocated_len(),
        1,
        "same-signature slots must be pooled, not retained forever"
    );
}

#[test]
fn char_reads_follow_platform_signedness() {
    // NFFI-05: plain C `char` is unsigned on AAPCS64 Linux targets and
    // signed elsewhere; a 0xC8 byte must read accordingly on this target.
    let runtime = FfiRuntime::new(true);
    let bytes = [200u8];
    let pointer = bytes.as_ptr() as usize as u64;
    let value = runtime.read_scalar(pointer, 0, FfiType::Char).unwrap();
    if vaeljs_ffi::types::CHAR_UNSIGNED {
        assert_eq!(value, FfiValue::U64(200));
    } else {
        assert_eq!(value, FfiValue::I64(-56));
    }
}

#[test]
fn uint64_scalar_writes_use_the_full_width() {
    let runtime = FfiRuntime::new(true);
    let mut bytes = [0u8; 8];
    let pointer = bytes.as_mut_ptr() as usize as u64;
    runtime
        .write_scalar(
            pointer,
            0,
            FfiType::Uint64,
            FfiValue::U64(0x1122_3344_5566_7788),
        )
        .unwrap();
    assert_eq!(
        runtime.read_scalar(pointer, 0, FfiType::Uint64).unwrap(),
        FfiValue::U64(0x1122_3344_5566_7788)
    );
}
