# vaeljs-ffi

Native FFI backend for the VaelJS `node:ffi` built-in module.

`vaeljs-ffi` is the only workspace crate that links `libloading` and `libffi`.
It is engine-neutral: `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS) each
translate JavaScript values into `FfiArg`/`FfiValue` and supply a callback
closure. The crate has zero `v8`, `rquickjs`, `tokio`, `hyper`, or
`vaeljs-napi` dependencies, and it is compiled only on native targets.

## Safety model

`node:ffi` is an explicitly unsafe capability. Loading a shared library runs
native initialization code, and calling an arbitrary address can violate memory
safety. The crate still defends the engine boundary:

- open libraries (64), active callbacks (256), and byte transfers (64 MiB) are
  bounded;
- null pointers and pointer-arithmetic overflow are rejected;
- libffi closure trampolines check the owner thread before touching a
  JavaScript isolate, and a foreign-thread call writes zeroed return storage;
- unregistered closures are retained until runtime drop so a stale C pointer
  cannot become a use-after-free;
- closing a library invalidates every callback it owns;
- runtimes call `FfiRuntime::shutdown()` before engine teardown so V8 `Global`
  and QuickJS `Persistent` callback roots never outlive their isolate.

Embedders decide whether the capability is enabled at all through
`FfiRuntime::new(allow)`. Both runtimes wire that flag to their policy and
expose denial as `ERR_ACCESS_DENIED`.

## Example

```rust
use vaeljs_ffi::{FfiArg, FfiSignature, FfiType, FfiValue, FfiRuntime};

let runtime = FfiRuntime::new(true);
let library = runtime.open(None)?; // current process namespace
let strlen = runtime.symbol(library, "strlen")?;
let signature = FfiSignature {
    arguments: vec![FfiType::String],
    return_type: FfiType::Int32,
};
let value = runtime.call(&signature, strlen, &[FfiArg::String("vaeljs".to_owned())])?;
assert_eq!(value, FfiValue::I64(6));
runtime.close(library)?;
# Ok::<(), vaeljs_ffi::FfiError>(())
```

## Platform notes

- Linux/macOS use `RTLD_DEFAULT` for `new DynamicLibrary(null)`.
- Windows uses `GetModuleHandleExW(0, NULL, ...)`; CRT symbols may require an
  explicit `msvcrt.dll`/`ucrtbase.dll` path.
- `libffi-sys` bundles its C/assembly sources, so no system `libffi-dev`
  package is required.
- `wasm32` builds omit this crate entirely through the `node-ffi` Cargo feature
  and the target-specific dependency in both runtimes.

## License

MIT. See [LICENSE.md](LICENSE.md).
