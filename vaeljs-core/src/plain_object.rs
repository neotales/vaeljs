//! Shared strict plain-object brand check for V8 options objects.
//!
//! ONE helper used by every options parser (`platform_os`,
//! `win32`, `win32_pe`) so exotic objects are rejected identically
//! everywhere: brand predicates for the built-ins V8 exposes, plus
//! embedder/internal-field and constructor-name checks for the
//! brands V8 158 has no predicate for (array/string/regexp
//! iterators, `FinalizationRegistry`, ...). A prototype swap to
//! `null` or `Object.prototype` does not launder any of these.

#![forbid(unsafe_code)]

use std::cell::Cell;
use std::rc::Rc;

use deno_core::v8;
use deno_core::v8::ValueSerializerHelper as _;

/// Returns `true` iff `value` is a plain data object: an ordinary
/// object whose prototype is `Object.prototype` or `null`, with no
/// exotic brand, no API wrapper, and no internal fields.
///
/// Rejected brands include Date, RegExp, Map/Set (and their
/// iterators), Promise, ArrayBuffer/views, WeakMap/WeakSet,
/// WeakRef, boxed primitives, Errors, arguments objects, async /
/// generator functions and objects, array/string/regexp iterators,
/// `FinalizationRegistry`, typed arrays, DataView, Wasm objects,
/// module namespace objects, externals, proxies, arrays, and
/// functions. Array and string iterators have no `is_*_iterator`
/// predicate in v8 158; they are caught here by their internal
/// fields / constructor name where visible, and otherwise by the
/// structured-clone serializer probe in
/// `is_plain_object_post_validate_v8` (string iterators share the
/// `"Object"` constructor name even after
/// `Object.setPrototypeOf(iter, null)`, but the serializer rejects
/// those instance types before reading properties): callers run
/// BOTH checks — this fast check first, the post-validate probe
/// only at the end of validation — so
/// `Object.setPrototypeOf("abc"[Symbol.iterator](), null)` is
/// rejected overall.
#[cfg_attr(
    not(any(
        feature = "vael-unix",
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-freebsd",
        feature = "vael-os-facades",
        feature = "vael-win32",
        feature = "vael-win32-pe",
        feature = "vael-keepass"
    )),
    allow(dead_code)
)]
pub(crate) fn is_plain_object_v8(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> bool {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return false;
    }
    if value.is_date()
        || value.is_reg_exp()
        || value.is_map()
        || value.is_set()
        || value.is_promise()
        || value.is_array_buffer()
        || value.is_shared_array_buffer()
        || value.is_array_buffer_view()
        || value.is_weak_map()
        || value.is_weak_set()
        || value.is_native_error()
        || value.is_boolean_object()
        || value.is_number_object()
        || value.is_string_object()
        || value.is_symbol_object()
        || value.is_big_int_object()
        || value.is_arguments_object()
        || value.is_async_function()
        || value.is_generator_function()
        || value.is_generator_object()
        || value.is_map_iterator()
        || value.is_set_iterator()
        || value.is_weak_ref()
        || value.is_external()
        || value.is_wasm_memory_object()
        || value.is_wasm_module_object()
        || value.is_module_namespace_object()
        || value.is_typed_array()
        || value.is_data_view()
    {
        return false;
    }
    let Ok(obj) = v8::Local::<v8::Object>::try_from(value) else {
        return false;
    };
    // Embedder wrappers and objects with internal fields (array /
    // string / regexp iterators, MessagePorts, ...) are not plain
    // data, whatever their prototype was swapped to.
    if obj.is_api_wrapper() || obj.internal_field_count() > 0 {
        return false;
    }
    // v8 158 exposes no `is_finalization_registry` /
    // `is_array_iterator` / `is_string_iterator` predicates; the
    // constructor name reflects the internal class even when the
    // prototype was swapped to `null`/`Object.prototype`.
    let constructor_name = obj.get_constructor_name().to_rust_string_lossy(scope);
    if matches!(
        constructor_name.as_str(),
        "FinalizationRegistry"
            | "Array Iterator"
            | "ArrayIterator"
            | "String Iterator"
            | "StringIterator"
            | "RegExp Iterator"
            | "RegExpStringIterator"
            | "Map Iterator"
            | "Set Iterator"
    ) {
        return false;
    }
    // NOTE: no structured-clone serializer probe here. Running
    // `ValueSerializer` before the caller's own-key allowlist /
    // accessor rejection would execute user getters on `obj` (and
    // would reject perfectly plain objects merely for holding a
    // valid non-cloneable field like an `AbortSignal`). The
    // serializer brand probe moved to
    // `is_plain_object_post_validate_v8`, called ONLY at the END
    // of options validation — after prototype, brand, allowlist
    // and accessor checks have all passed with zero side effects.
    let Some(proto) = obj.get_prototype(scope) else {
        return false;
    };
    proto.is_null() || proto == plain_object_prototype_v8(scope)
}

/// Serializer delegate recording a data-clone rejection without
/// leaving a pending exception (mirrors `crypto_hash::password`).
#[cfg_attr(
    not(any(
        feature = "vael-unix",
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-freebsd",
        feature = "vael-os-facades",
        feature = "vael-win32",
        feature = "vael-win32-pe"
    )),
    allow(dead_code)
)]
struct CloneProbe {
    rejected: Rc<Cell<bool>>,
}

impl v8::ValueSerializerImpl for CloneProbe {
    fn throw_data_clone_error<'s>(
        &self,
        _scope: &mut v8::PinScope<'s, '_>,
        _message: v8::Local<'s, v8::String>,
    ) {
        self.rejected.set(true);
    }
}

/// Post-validation structured-clone brand probe. MUST be called
/// only at the END of options validation (see
/// `is_plain_object_v8`): after the prototype check, the fast
/// zero-side-effect brand/internal-field/constructor checks, and
/// the caller's own-property allowlist + accessor rejection —
/// i.e. when `object` provably has no getters of its own and a
/// bounded, allowlisted key set, so the serializer can never run
/// a user getter on `object` itself.
///
/// Returns `true` iff `object` ITSELF is a plain JSObject, by
/// inspecting V8's serialized bytes:
///
/// * If the serializer rejects `object` itself (e.g. a
///   null-prototype `StringIterator` sharing the `"Object"`
///   constructor name), V8 rejects BEFORE emitting the
///   `kBeginJSObject` (`0x6F`) tag: the bytes are just the
///   `[0xFF, version]` header (`len <= 2`).
/// * If `object` IS a plain JSObject but serialization fails on a
///   nested property value (e.g. a valid non-cloneable field like
///   `signal: AbortSignal`), the bytes already begin with
///   `[0xFF, version, 0x6F, ...]` — the top-level object was a
///   plain object, so it is ACCEPTED here (the nested value is
///   validated separately by the caller's field handlers).
#[cfg_attr(
    not(any(
        feature = "vael-unix",
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-freebsd",
        feature = "vael-os-facades",
        feature = "vael-win32",
        feature = "vael-win32-pe"
    )),
    allow(dead_code)
)]
pub(crate) fn is_plain_object_post_validate_v8(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
) -> bool {
    let rejected = Rc::new(Cell::new(false));
    let serializer = v8::ValueSerializer::new(
        scope,
        Box::new(CloneProbe {
            rejected: Rc::clone(&rejected),
        }),
    );
    // Write the header EXPLICITLY first: the wire buffer then
    // deterministically begins `[0xFF, version, ...]` even when
    // `write_value` rejects the top-level object itself (bytes are
    // exactly `[0xFF, version]`, len == 2), and begins
    // `[0xFF, version, 0x6F, ...]` when the top level is a plain
    // JSObject whose NESTED value is rejected (e.g. a valid
    // non-cloneable `signal: AbortSignal`, or `{fn, sym}`) —
    // `0x6F` is emitted before the serializer touches the nested
    // value. Without this, lazy header emission can leave the
    // BeginJSObject check below dependent on rejection timing.
    serializer.write_header();
    let wrote = serializer.write_value(scope.get_current_context(), object.into());
    let mut bytes = serializer.release();
    let plain_top_level =
        (!rejected.get() && wrote == Some(true)) || (bytes.len() > 2 && bytes[2] == 0x6F);
    zeroize::Zeroize::zeroize(&mut bytes);
    plain_top_level
}
/// The prototype of a fresh plain object (`Object.prototype`).
pub(crate) fn plain_object_prototype_v8<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> v8::Local<'s, v8::Value> {
    v8::Object::new(scope)
        .get_prototype(scope)
        .unwrap_or_else(|| v8::null(scope).into())
}

#[cfg(test)]
mod tests {
    use super::is_plain_object_post_validate_v8;
    use deno_core::v8;

    fn eval_object<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        source: &str,
    ) -> v8::Local<'s, v8::Object> {
        let code = v8::String::new(scope, source).expect("source string");
        let script = v8::Script::compile(scope, code, None).expect("script must compile");
        let value = script.run(scope).expect("script must run");
        v8::Local::<v8::Object>::try_from(value).expect("script result must be an object")
    }

    #[test]
    fn post_validate_probe_accepts_plain_top_level_with_nested_non_cloneable() {
        // R11-06 direct test: `write_header()` emits
        // `[0xFF, version, 0x6F, ...]` BEFORE the serializer touches
        // a nested non-cloneable value, so a plain top-level object
        // holding `{ fn, sym }` (and an AbortSignal when the host
        // globals provide one) MUST return true.
        let _ensure_v8 = crate::Runtime::new().expect("initialize v8 platform");
        // V8 may post delayed tasks while bootstrapping; enter a
        // current-thread runtime before creating the JsRuntime so the
        // embedder can honor them instead of aborting. `rt`/`_guard`
        // are declared before `js`, so `js` drops before the guard.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let _guard = rt.enter();
        let mut js = deno_core::JsRuntime::new(Default::default());
        deno_core::scope!(scope, &mut js);

        let with_fn_sym = eval_object(scope, "({ fn: () => {}, sym: Symbol() })");
        assert!(
            is_plain_object_post_validate_v8(scope, with_fn_sym),
            "plain object with nested fn/sym must be accepted as plain top-level"
        );

        // AbortSignal variant, exercised whenever the runtime
        // globals expose AbortController (full vaeljs Runtime
        // does; the JS integration tests cover it end-to-end).
        let typeof_controller = {
            let code = v8::String::new(scope, "typeof AbortController").expect("source string");
            let script = v8::Script::compile(scope, code, None).expect("compile typeof");
            let value = script.run(scope).expect("run typeof");
            value
                .to_string(scope)
                .expect("typeof result")
                .to_rust_string_lossy(scope)
        };
        if typeof_controller == "function" {
            let with_signal = eval_object(scope, "({ signal: new AbortController().signal })");
            assert!(
                is_plain_object_post_validate_v8(scope, with_signal),
                "plain object with nested AbortSignal must be accepted as plain top-level"
            );
        }

        // A null-prototype string iterator is rejected at the TOP
        // level: after write_header the buffer is exactly
        // `[0xFF, version]` (len == 2), so the probe returns false.
        let iter = eval_object(
            scope,
            "Object.setPrototypeOf(\"abc\"[Symbol.iterator](), null)",
        );
        assert!(
            !is_plain_object_post_validate_v8(scope, iter),
            "null-prototype string iterator must be rejected as non-plain"
        );
    }
}
