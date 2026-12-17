//! RFC 9562 version 4 and version 7 UUID generation for `vael:uuid` on V8.
//!
//! The core RFC 9562 implementation, fallible `getrandom` + `uuid::Builder`
//! handling, version 7 clock bounds, and stable error codes live in the
//! engine-neutral [`vaeljs_builtins::uuid`] module. This file registers the two
//! private V8 host ops (`op_vael_uuid_v4` and `op_vael_uuid_v7`) and converts
//! results into null-prototype response objects for [`crate::builtins`].

use deno_core::{OpState, op2, v8};
use vaeljs_builtins::uuid::{UuidError, UuidErrorCode};

/// Test-only, deterministically consumed injection for the next UUID entropy
/// draw. It is compiled only with the off-by-default `test-support` feature, so
/// a normal build has no injection point.
#[cfg(feature = "test-support")]
static FAIL_NEXT_UUID_RANDOM: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "test-support")]
pub(super) fn fail_next_uuid_random() {
    FAIL_NEXT_UUID_RANDOM.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(feature = "test-support")]
fn take_uuid_random_failure() -> bool {
    FAIL_NEXT_UUID_RANDOM.swap(false, std::sync::atomic::Ordering::SeqCst)
}

#[cfg(feature = "test-support")]
fn fill_random_or_inject(bytes: &mut [u8]) -> Result<(), UuidError> {
    if take_uuid_random_failure() {
        return Err(UuidError::unexpected_random());
    }
    vaeljs_builtins::uuid::fill_random(bytes)
}

fn generate_v4() -> Result<String, UuidError> {
    #[cfg(feature = "test-support")]
    {
        vaeljs_builtins::uuid::v4_with_entropy(fill_random_or_inject)
    }
    #[cfg(not(feature = "test-support"))]
    {
        vaeljs_builtins::uuid::v4()
    }
}

fn generate_v7() -> Result<String, UuidError> {
    #[cfg(feature = "test-support")]
    {
        vaeljs_builtins::uuid::v7_now_with_entropy(fill_random_or_inject)
    }
    #[cfg(not(feature = "test-support"))]
    {
        vaeljs_builtins::uuid::v7()
    }
}

/// Creates the null-prototype result object the JavaScript wrapper reads.
///
/// A null prototype means a script cannot intercept these property writes or
/// reads through `Object.prototype`.
fn response<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

/// Per-isolate interned `"ok"` / `"value"` key strings used by every
/// successful response object, avoiding two key-string allocations per call.
struct UuidKeyCache {
    ok: v8::Global<v8::String>,
    value: v8::Global<v8::String>,
}

fn cached_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
) -> Option<(v8::Local<'s, v8::String>, v8::Local<'s, v8::String>)> {
    if state.try_borrow::<UuidKeyCache>().is_none() {
        let ok = v8::String::new(scope, "ok")?;
        let value = v8::String::new(scope, "value")?;
        state.put(UuidKeyCache {
            ok: v8::Global::new(scope, ok),
            value: v8::Global::new(scope, value),
        });
    }
    let cache = state.try_borrow::<UuidKeyCache>()?;
    Some((
        v8::Local::new(scope, &cache.ok),
        v8::Local::new(scope, &cache.value),
    ))
}

fn set_with_key<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: v8::Local<'s, v8::String>,
    value: v8::Local<'s, v8::Value>,
) -> bool {
    object
        .create_data_property(scope, key.into(), value)
        .unwrap_or(false)
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) -> bool {
    let Some(key) = v8::String::new(scope, name) else {
        return false;
    };
    object
        .create_data_property(scope, key.into(), value)
        .unwrap_or(false)
}

fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) -> bool {
    let Some(value) = v8::String::new(scope, value) else {
        return false;
    };
    set(scope, object, name, value.into())
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: UuidError,
) -> bool {
    let mut ok = set(scope, object, "ok", v8::Boolean::new(scope, false).into());
    ok = set_string(scope, object, "name", "Error") && ok;
    ok = set_string(scope, object, "code", error.code().as_str()) && ok;
    ok = set_string(scope, object, "message", error.code().message()) && ok;
    // Only a fixed diagnostic is exposed. `diagnostic` never returns the
    // `getrandom` Display text, entropy bytes, or a clock value.
    if let Some(cause) = error.diagnostic() {
        ok = set_string(scope, object, "cause", &cause) && ok;
    }
    ok
}

/// Last-resort fallback when even building the coded response object fails.
///
/// If V8 itself cannot allocate the message or error object, an uncoded `Error`
/// is thrown because no property can be attached; otherwise the fallback keeps
/// the stable `VAEL_UUID_INTERNAL` code property.
fn throw_internal<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
    let message = v8::String::new(scope, UuidErrorCode::Internal.message())
        .unwrap_or_else(|| v8::String::empty(scope));
    let exception = v8::Exception::error(scope, message);
    if let (Ok(error), Some(key), Some(value)) = (
        v8::Local::<v8::Object>::try_from(exception),
        v8::String::new(scope, "code"),
        v8::String::new(scope, UuidErrorCode::Internal.as_str()),
    ) {
        let _ =
            error.define_own_property(scope, key.into(), value.into(), v8::PropertyAttribute::NONE);
    }
    scope.throw_exception(exception);
    v8::undefined(scope).into()
}

/// Turns a Rust string result into `{ ok: true, value }` or `{ ok: false, ... }`.
/// Any failed property creation falls back to a coded internal failure so the
/// JavaScript wrapper never observes an uncoded `Error`.
fn outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    result: Result<String, UuidError>,
) -> v8::Local<'s, v8::Value> {
    match result {
        Ok(value) => {
            let object = response(scope);
            let Some(value_string) =
                v8::String::new_from_one_byte(scope, value.as_bytes(), v8::NewStringType::Normal)
            else {
                let failure = response(scope);
                if set_failure(scope, failure, UuidError::internal()) {
                    return failure.into();
                }
                return throw_internal(scope);
            };
            let Some((ok_key, value_key)) = cached_keys(scope, state) else {
                let failure = response(scope);
                if set_failure(scope, failure, UuidError::internal()) {
                    return failure.into();
                }
                return throw_internal(scope);
            };
            let ok = set_with_key(scope, object, ok_key, v8::Boolean::new(scope, true).into())
                && set_with_key(scope, object, value_key, value_string.into());
            if ok {
                return object.into();
            }
            let failure = response(scope);
            if set_failure(scope, failure, UuidError::internal()) {
                failure.into()
            } else {
                throw_internal(scope)
            }
        }
        Err(error) => {
            let object = response(scope);
            if set_failure(scope, object, error) {
                object.into()
            } else {
                throw_internal(scope)
            }
        }
    }
}

#[op2]
fn op_vael_uuid_v4<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    outcome(scope, state, generate_v4())
}

#[op2]
fn op_vael_uuid_v7<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    outcome(scope, state, generate_v7())
}

deno_core::extension!(
    vaeljs_uuid,
    ops = [op_vael_uuid_v4, op_vael_uuid_v7],
    docs =
        "RFC 9562 UUID version 4 and 7 generation behind `Vael.getBuiltInModule(\"vael:uuid\")`."
);

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn shared_generators_return_canonical_uuids() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for text in [generate_v4().unwrap(), generate_v7().unwrap()] {
            assert_eq!(text.len(), 36);
        }
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn injected_entropy_failure_is_single_shot() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        fail_next_uuid_random();
        let error = generate_v4().expect_err("injected random failure");
        assert_eq!(error.code(), UuidErrorCode::Random);
        assert_eq!(
            error.diagnostic().as_deref(),
            Some("getrandom: unexpected error")
        );
        assert!(generate_v4().is_ok());
    }
}
