//! V8 import-attribute loads.
//!
//! `deno_core` keys the module map by `(specifier, RequestedModuleType)` derived
//! from the [`ModuleType`] the loader returns. JSON, text, and bytes therefore
//! use the native module types, not a JavaScript synthetic module, so they do
//! not alias a script import of the same URL.

use deno_core::ModuleSource;
use deno_core::ModuleSourceCode;
use deno_core::ModuleType;
use deno_core::RequestedModuleType;
use deno_core::url::Url;
use vaeljs_module_policy::import_attr::{
    ImportAttrError, ImportAttrKind, allow_json_body, enforce_size, is_json_path,
    missing_json_attribute, refuse_json_as_javascript, require_utf8, strip_utf8_bom, validate_json,
};

/// The attribute requested by the engine, or why it is not a supported type.
pub(crate) enum RequestedAttr {
    /// No `type` attribute.
    None,
    /// `json`, `text`, or `bytes`.
    Typed(ImportAttrKind),
    /// `with { type: "css" }` and every other unknown type.
    Unsupported(String),
}

/// Classifies `deno_core`'s requested module type.
pub(crate) fn requested_attr(requested: &RequestedModuleType) -> RequestedAttr {
    match requested {
        RequestedModuleType::None => RequestedAttr::None,
        RequestedModuleType::Json => RequestedAttr::Typed(ImportAttrKind::Json),
        RequestedModuleType::Text => RequestedAttr::Typed(ImportAttrKind::Text),
        RequestedModuleType::Bytes => RequestedAttr::Typed(ImportAttrKind::Bytes),
        RequestedModuleType::Other(kind) => RequestedAttr::Unsupported(kind.to_string()),
    }
}

/// Error for an unsupported `type` value that reached the loader.
pub(crate) fn unsupported_type_reason(kind: &str) -> String {
    format!(
        "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED: import attribute `type: \"{kind}\"` is not supported"
    )
}

/// Refuses a JavaScript load of a `.json` path or a JSON content type.
pub(crate) fn refuse_untyped_json(path: &str, content_type: Option<&str>) -> Result<(), String> {
    refuse_json_as_javascript(content_type).map_err(error_message)?;
    if is_json_path(path) {
        return Err(error_message(missing_json_attribute()));
    }
    Ok(())
}

/// Builds a native JSON, text, or bytes [`ModuleSource`].
///
/// `path_for_policy` is the URL path or file name used for the `.json`
/// extension check. `content_type` is the final response type when the bytes
/// came from HTTPS; locked and local loads pass `None`.
pub(crate) fn attribute_module_source(
    specifier: &Url,
    kind: ImportAttrKind,
    bytes: Vec<u8>,
    content_type: Option<&str>,
    path_for_policy: &str,
) -> Result<ModuleSource, String> {
    attribute_module_source_redirect(specifier, None, kind, bytes, content_type, path_for_policy)
}

/// Like [`attribute_module_source`], registering `found` as the module's final URL.
pub(crate) fn attribute_module_source_redirect(
    specifier: &Url,
    found: Option<&Url>,
    kind: ImportAttrKind,
    bytes: Vec<u8>,
    content_type: Option<&str>,
    path_for_policy: &str,
) -> Result<ModuleSource, String> {
    enforce_size(bytes.len()).map_err(error_message)?;
    let (module_type, code) = match kind {
        ImportAttrKind::Json => {
            allow_json_body(path_for_policy, content_type).map_err(error_message)?;
            let text = require_utf8(&bytes).map_err(error_message)?;
            let text = strip_utf8_bom(text);
            validate_json(text).map_err(error_message)?;
            (
                ModuleType::Json,
                ModuleSourceCode::String(text.to_owned().into()),
            )
        }
        ImportAttrKind::Text => {
            let text = require_utf8(&bytes).map_err(error_message)?;
            (
                ModuleType::Text,
                ModuleSourceCode::String(text.to_owned().into()),
            )
        }
        ImportAttrKind::Bytes => (
            ModuleType::Bytes,
            ModuleSourceCode::Bytes(bytes.into_boxed_slice().into()),
        ),
    };
    if let Some(found) = found.filter(|found| *found != specifier) {
        Ok(ModuleSource::new_with_redirect(
            module_type,
            code,
            specifier,
            found,
            None,
        ))
    } else {
        Ok(ModuleSource::new(module_type, code, specifier, None))
    }
}

fn error_message(error: ImportAttrError) -> String {
    error.message
}
