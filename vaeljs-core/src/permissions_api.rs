//! Private host ops behind the frozen `Vael.permissions` ambient facade.
//!
//! The JavaScript facade in `builtins/vael.js` captures these ops at
//! bootstrap and passes the guest-supplied descriptor object through
//! untouched. All validation happens here in Rust: the value must be a
//! non-proxy plain object (Object.prototype or null prototype), every own
//! property must be an enumerable-or-not data property named `domain`,
//! `verb`, or `target`, accessor descriptors are rejected without invoking
//! getters, and only those own data values are read. Results are returned
//! as JSON envelopes; the facade turns failures into `TypeError` / coded
//! `Error` throws and deep-freezes successful snapshots.

use deno_core::{OpState, op2, v8};
use vaeljs_module_policy::permissions::{
    PermissionDomain, PermissionError, PermissionState, VAEL_PERMISSION_INVALID_CODE,
    VAEL_PERMISSION_LIMIT_CODE, VAEL_PERMISSIONS_SEALED_CODE, Verb,
};

use crate::perm_state::{PermissionRuntimeState, engine_from_state};

/// A validated query/revocation descriptor decoded from the guest object.
struct Descriptor {
    domain: PermissionDomain,
    verb: Option<Verb>,
    verb_name: Option<String>,
    target: Option<String>,
}

enum DescriptorError {
    Invalid,
}

/// Reads an own data property value without invoking getters or walking
/// the prototype chain: inspection goes through
/// `get_own_property_descriptor` and the descriptor's own `"value"`
/// property only, so a polluted `Object.prototype` can never break or
/// redirect descriptor parsing.
fn own_data_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: &v8::Object,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key: v8::Local<'s, v8::Name> = v8::String::new(scope, name)?.into();
    let descriptor_value = object.get_own_property_descriptor(scope, key)?;
    if descriptor_value.is_undefined() {
        return None;
    }
    let descriptor = v8::Local::<v8::Object>::try_from(descriptor_value).ok()?;
    let value_key: v8::Local<'s, v8::Name> = v8::String::new(scope, "value")?.into();
    if !descriptor.has_own_property(scope, value_key)? {
        return None;
    }
    descriptor.get(scope, value_key.into())
}

/// Reads one own field of a fresh property-descriptor object.
/// Outer `None` means the field is absent; `Some(None)` means present
/// with an `undefined` value; `Some(Some(value))` is a present value.
fn descriptor_field<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    descriptor: &v8::Object,
    name: &str,
) -> Result<Option<Option<v8::Local<'s, v8::Value>>>, DescriptorError> {
    let key: v8::Local<'s, v8::Name> = v8::String::new(scope, name)
        .ok_or(DescriptorError::Invalid)?
        .into();
    match descriptor.has_own_property(scope, key) {
        Some(true) => Ok(Some(own_data_value(scope, descriptor, name))),
        _ => Ok(None),
    }
}

/// Strict V8 string conversion rejecting lone UTF-16 surrogates (matching
/// the QuickJS surface) instead of lossily replacing them.
fn strict_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<String, DescriptorError> {
    let text = v8::Local::<v8::String>::try_from(value).map_err(|_| DescriptorError::Invalid)?;
    let length = text.utf8_length(scope);
    let capacity = length.checked_add(4).ok_or(DescriptorError::Invalid)?;
    let mut buffer: Vec<u8> = Vec::new();
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| DescriptorError::Invalid)?;
    buffer.resize(capacity, 0);
    let mut processed = 0usize;
    let written = text.write_utf8_v2(
        scope,
        &mut buffer,
        v8::WriteFlags::default(),
        Some(&mut processed),
    );
    buffer.truncate(written);
    if processed != text.length() {
        return Err(DescriptorError::Invalid);
    }
    String::from_utf8(buffer).map_err(|_| DescriptorError::Invalid)
}

fn parse_descriptor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Descriptor, DescriptorError> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(DescriptorError::Invalid);
    }
    let object = v8::Local::<v8::Object>::try_from(value).map_err(|_| DescriptorError::Invalid)?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(DescriptorError::Invalid);
    };
    if !prototype.is_null() {
        let fresh_prototype = v8::Object::new(scope)
            .get_prototype(scope)
            .unwrap_or_else(|| v8::null(scope).into());
        if prototype != fresh_prototype {
            return Err(DescriptorError::Invalid);
        }
    }

    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(DescriptorError::Invalid);
    };

    let mut domain_text: Option<String> = None;
    let mut verb_text: Option<String> = None;
    let mut target_text: Option<String> = None;

    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(DescriptorError::Invalid);
        };
        if name_value.is_symbol() {
            return Err(DescriptorError::Invalid);
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(DescriptorError::Invalid);
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(DescriptorError::Invalid);
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(DescriptorError::Invalid);
        };
        let has_accessor = |field: Option<Option<v8::Local<'s, v8::Value>>>| matches!(field, Some(Some(value)) if !value.is_undefined());
        if has_accessor(descriptor_field(scope, &descriptor, "get")?)
            || has_accessor(descriptor_field(scope, &descriptor, "set")?)
        {
            return Err(DescriptorError::Invalid);
        }
        let key = strict_string(scope, name_value)?;
        if !matches!(key.as_str(), "domain" | "verb" | "target") {
            return Err(DescriptorError::Invalid);
        }
        let Some(field_value) = descriptor_field(scope, &descriptor, "value")? else {
            // Accessor shape without an own data value, or a hole: reject.
            return Err(DescriptorError::Invalid);
        };
        let Some(field_value) = field_value else {
            return Err(DescriptorError::Invalid);
        };
        if field_value.is_undefined() {
            // Present with an `undefined` value: `verb`/`target` treat it
            // as omitted (accepted on both engines); `domain` rejects.
            if key != "domain" {
                continue;
            }
            return Err(DescriptorError::Invalid);
        }
        let text = strict_string(scope, field_value)?;
        match key.as_str() {
            "domain" => domain_text = Some(text),
            "verb" => verb_text = Some(text),
            _ => target_text = Some(text),
        }
    }

    let Some(domain_text) = domain_text else {
        return Err(DescriptorError::Invalid);
    };
    let domain = PermissionDomain::parse(&domain_text).map_err(|_| DescriptorError::Invalid)?;
    let verb = match &verb_text {
        Some(text) => Some(
            domain
                .parse_verb(text)
                .map_err(|_| DescriptorError::Invalid)?,
        ),
        None => None,
    };
    Ok(Descriptor {
        domain,
        verb,
        verb_name: verb_text,
        target: target_text,
    })
}

fn status_json(
    descriptor: &Descriptor,
    state: PermissionState,
    locked: bool,
    sealed: bool,
    revision: &str,
) -> String {
    let mut out = String::from("{\"descriptor\":{\"domain\":");
    out.push_str(&json_string(descriptor.domain.as_str()));
    if let Some(verb_name) = &descriptor.verb_name {
        out.push_str(",\"verb\":");
        out.push_str(&json_string(verb_name));
    }
    if let Some(target) = &descriptor.target {
        out.push_str(",\"target\":");
        out.push_str(&json_string(target));
    }
    out.push_str("},\"state\":");
    out.push_str(&json_string(state.as_str()));
    out.push_str(&format!(
        ",\"locked\":{},\"sealed\":{},\"revision\":{}}}",
        locked,
        sealed,
        json_string(revision)
    ));
    out
}

fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn failure_json(kind: &str, code: &str, message: &str) -> String {
    format!(
        "{{\"ok\":false,\"kind\":{},\"code\":{},\"message\":{}}}",
        json_string(kind),
        json_string(code),
        json_string(message)
    )
}

fn permission_error_kind(error: &PermissionError) -> (&'static str, &'static str) {
    match error {
        PermissionError::Sealed => ("Error", VAEL_PERMISSIONS_SEALED_CODE),
        PermissionError::LimitExceeded => ("Error", VAEL_PERMISSION_LIMIT_CODE),
        _ => ("TypeError", VAEL_PERMISSION_INVALID_CODE),
    }
}

/// `action` 0 queries, 1 revokes. Always returns a JSON envelope string.
#[op2]
#[string]
fn op_vael_permissions_call<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    descriptor: v8::Local<'s, v8::Value>,
    #[smi] action: u32,
) -> String {
    let engine = engine_from_state(state);
    let base = state
        .try_borrow::<PermissionRuntimeState>()
        .map(|state| state.startup_cwd.clone())
        .unwrap_or_else(crate::perm_state::startup_cwd_fallback);
    let descriptor = match parse_descriptor(scope, descriptor) {
        Ok(descriptor) => descriptor,
        Err(DescriptorError::Invalid) => {
            return failure_json(
                "TypeError",
                VAEL_PERMISSION_INVALID_CODE,
                "invalid permission descriptor",
            );
        }
    };
    if action == 1 && engine.is_sealed() {
        return failure_json(
            "Error",
            VAEL_PERMISSIONS_SEALED_CODE,
            "permission revocation is sealed",
        );
    }
    let result = if action == 1 {
        engine.revoke_scope(
            descriptor.domain,
            descriptor.verb,
            descriptor.target.as_deref(),
            &base,
        )
    } else {
        engine.query(
            descriptor.domain,
            descriptor.verb,
            descriptor.target.as_deref(),
            &base,
        )
    };
    match result {
        Ok(perm_state) => format!(
            "{{\"ok\":true,\"status\":{}}}",
            status_json(
                &descriptor,
                perm_state,
                engine.is_locked(),
                engine.is_sealed(),
                &engine.revision_string(),
            )
        ),
        Err(error) => {
            let (kind, code) = permission_error_kind(&error);
            failure_json(kind, code, error.message())
        }
    }
}

#[op2]
#[string]
fn op_vael_permissions_lock(state: &mut OpState) -> String {
    let engine = engine_from_state(state);
    engine.lock();
    json_string("locked")
}

#[op2]
#[string]
fn op_vael_permissions_seal(state: &mut OpState) -> String {
    let engine = engine_from_state(state);
    engine.seal();
    json_string("sealed")
}

#[op2]
#[string]
fn op_vael_permissions_is_locked(state: &mut OpState) -> String {
    if engine_from_state(state).is_locked() {
        "true".to_owned()
    } else {
        "false".to_owned()
    }
}

#[op2]
#[string]
fn op_vael_permissions_is_sealed(state: &mut OpState) -> String {
    if engine_from_state(state).is_sealed() {
        "true".to_owned()
    } else {
        "false".to_owned()
    }
}

deno_core::extension!(
    vaeljs_permissions_api,
    ops = [
        op_vael_permissions_call,
        op_vael_permissions_lock,
        op_vael_permissions_seal,
        op_vael_permissions_is_locked,
        op_vael_permissions_is_sealed,
    ],
    docs = "Private host ops behind the frozen `Vael.permissions` facade."
);
