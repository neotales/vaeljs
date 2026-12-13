# vaeljs-napi

Experimental Node-API bridge for **trusted local `.node` files** on VaelJS's
V8 runtime. The `native-addons` Cargo feature is off by default. Build with
`cargo build -p vaeljs --features native-addons`; run a trusted local script
with `vjs --allow-native script.mjs`. You can call `process.dlopen` or use
confined CommonJS `require('./addon.node')` from a file under the working
directory. Bare `--allow-native` is a grant to the entire script graph, not a
sandbox or an integrity check. Native code, dependencies, and constructors
have full process authority, bypass heap limits, and may crash or hang vjs.

The prototype reports Node-API 1 and exercises selected later APIs. It is not
a Node.js conformance claim. Addons declaring a higher ABI level are rejected;
add-ons without the optional version getter may be tried but are not
guaranteed to work. npm materialization, selector grants, workers, libuv,
Node's async-hooks semantics, legacy V8 addons, and native ESM are not
supported.

Embedders must enable the feature and explicitly use
`RuntimeOptions::with_allow_native(true)`. Link the supplied export list into
the **final executable** (not a Rust library): a direct `vaeljs-napi`
dependency exposes `DEP_VAELJS_NODE_API_EXPORT_FLAG` to the executable's
Cargo build script. See `vaeljs/build.rs`. The runtime already does the
pre-dispose addon cleanup. Never use this option for untrusted scripts.

## Embedding build script

The bridge registers its public C ABI through a linker export list. Declare a
direct `vaeljs-napi` dependency and forward the flag from the final
executable's build script (a Rust library cannot forward it):

```rust
// build.rs
fn main() {
    if std::env::var_os("CARGO_FEATURE_NATIVE_ADDONS").is_some() {
        let flag = std::env::var("DEP_VAELJS_NODE_API_EXPORT_FLAG")
            .expect("vaeljs-napi export flag");
        println!("cargo:rustc-link-arg={flag}");
    }
}
```

Then build the bridge with `vaeljs_napi::extension(allowed, local_cjs_root)`.
Pass `true` only for an explicitly opted-in, trusted local run; pass
`Some(dir)` to confine `process.dlopen` to that canonical directory, or
`None` when the embedder accepts bare native access. Call
`vaeljs_napi::shutdown(&mut js_runtime)` exactly once before dropping the
runtime. `ABI_VERSION_STR` is the `process.versions.napi` value and is exposed
only while the grant is active.

The only public items are `ABI_VERSION_STR`, `extension`, and `shutdown`; all
ABI constants, types, and adapters are crate-internal.

## ABI and ownership

`exports.in` is the reviewed exact symbol set. Rust's retention function takes
each exported address and the build script uses the same list to create the
final linker table. The CLI integration tests compare executable exports
against it on Linux (dynamic ELF symbols via `nm -D`), macOS (Mach-O symbols
via `nm -gU`), and Windows MSVC (PE export directory). Feature-off builds
must export no Node-API symbols.

The runtime and CLI integration tests compile `.node` fixtures with system
`cc` on Linux and macOS. On Windows, run Cargo from an MSVC developer shell
so `cl.exe` and the Windows SDK are available. Unix fixtures bind by dynamic
lookup; Windows fixtures look up symbols in the running executable without
an import library. The tests exercise both an exported addon entry point
and constructor registration.

`function.rs`, `js_native_api.rs`, `lib.rs`, `node_api.rs`, `util.rs`, and
`value.rs` adapt MIT-licensed `deno_napi` 0.191.0 at Deno revision
`fe7ed012d92c642fd8e5607ac5a45d517538b5c5`; see `LICENSE-DENO.md`. The loader,
export plumbing, scope storage, async worker lifecycle and TSFN queue are
VaelJS-specific. No `deno_node`, Deno permissions or libuv are imported.

This code assumes a C addon obeys Node-API pointer and handle lifetimes:
live Env on its isolate thread, typed valid arguments/out-pointers, and no
use of local handles after their scope closes. `napi_value` wraps the
current V8 local slot, not the JS object's address. Cross-thread work does
not move V8 handles; its execution barrier keeps Env storage alive while
cooperative work returns. TSFN producers retain only a thread-safe queue
token; the owner retains JS handles. Shutdown wakes blocked producers,
waits on entered async execute callbacks, and drains owner finalizers before
V8 disposal. Backing-store releases after shutdown have a null Env. Native
libraries are never unloaded; previously resolved images stay pinned by
canonical path. Restart the host to upgrade local addons.
