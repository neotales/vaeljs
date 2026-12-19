//! Import-attribute policy shared by the V8 and QuickJS runtimes.
//!
//! `with { type: "json" | "text" | "bytes" }` is the only supported attribute
//! bag. Unknown keys and unknown type values fail closed. JSON modules are
//! default-export only and must be requested explicitly; a `.json` file loaded
//! as JavaScript is refused so JSON is never executed as script.
//!
//! This module performs no I/O and has no engine dependency. Each runtime reads
//! bytes under its own confinement rules and then calls these helpers.

use std::path::Path;

/// Maximum bytes accepted for a `json`, `text`, or `bytes` import.
pub const MAX_ATTRIBUTE_MODULE_BYTES: usize = 16 * 1024 * 1024;

/// Node-compatible code for a JSON import that omitted `with { type: "json" }`.
pub const ERR_IMPORT_ATTRIBUTE_MISSING: &str = "ERR_IMPORT_ATTRIBUTE_MISSING";

/// Node-compatible code for a `type` that does not match the file.
pub const ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE: &str = "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE";

/// Code for an attribute key or `type` value vaeljs does not implement.
pub const ERR_IMPORT_ATTRIBUTE_UNSUPPORTED: &str = "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED";

/// Module representation requested by `with { type: ... }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportAttrKind {
    /// Parsed JSON default export. Only `.json` files, or a remote body whose
    /// content type is JSON.
    Json,
    /// UTF-8 text default export. The file is not executed.
    Text,
    /// Raw-byte `Uint8Array` default export. UTF-8 is not required.
    Bytes,
}

impl ImportAttrKind {
    /// The `type` attribute value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::Bytes => "bytes",
        }
    }
}

/// Why an attribute bag or typed load was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportAttrError {
    /// Stable code included in the diagnostic.
    pub code: &'static str,
    /// Human-readable reason. It always contains [`Self::code`].
    pub message: String,
}

impl ImportAttrError {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self {
            code,
            message: format!("{code}: {detail}"),
        }
    }

    /// Stable machine-readable code.
    ///
    /// Match on this, not on [`std::fmt::Display`]. [`std::fmt::Display`] repeats
    /// the code and then the cause. There is no separate
    /// [`std::error::Error::source`].
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl std::fmt::Display for ImportAttrError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

/// [`ImportAttrError::code`] is the stable machine-readable code.
///
/// [`std::fmt::Display`] carries the cause, including that code. There is no
/// separate [`std::error::Error::source`]; callers that need a chain match on
/// [`ImportAttrError::code`] and display [`ImportAttrError`] itself.
impl std::error::Error for ImportAttrError {}

/// Parses a `type` attribute value.
///
/// Unknown values fail closed. The comparison is case-sensitive, matching
/// Node.js (`"JSON"` is not `"json"`).
pub fn parse_type_value(value: &str) -> Result<ImportAttrKind, ImportAttrError> {
    match value {
        "json" => Ok(ImportAttrKind::Json),
        "text" => Ok(ImportAttrKind::Text),
        "bytes" => Ok(ImportAttrKind::Bytes),
        other => Err(ImportAttrError::new(
            ERR_IMPORT_ATTRIBUTE_UNSUPPORTED,
            format!("import attribute `type: \"{other}\"` is not supported"),
        )),
    }
}

/// Validates one attribute bag.
///
/// An empty bag is `Ok(None)`. The only accepted key is `type`, and its value
/// must be `json`, `text`, or `bytes`. Any other key fails closed even when
/// `type` is also present.
pub fn validate_attributes<'a>(
    keys: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<Option<ImportAttrKind>, ImportAttrError> {
    let mut kind = None;
    let mut saw_type = false;
    for (key, value) in keys {
        if key != "type" {
            return Err(ImportAttrError::new(
                ERR_IMPORT_ATTRIBUTE_UNSUPPORTED,
                format!("import attribute `{key}` is not supported"),
            ));
        }
        if saw_type {
            return Err(ImportAttrError::new(
                ERR_IMPORT_ATTRIBUTE_UNSUPPORTED,
                "import attribute `type` is duplicated",
            ));
        }
        saw_type = true;
        kind = Some(parse_type_value(value)?);
    }
    Ok(kind)
}

/// Refuses import attributes on built-in and host specifiers.
///
/// `vael:` and `node:` are matched case-insensitively on the scheme. A
/// `vael-host-native:` specifier is internal and is also refused, as is
/// `vael-npm-cjs:` (the internal confined-CommonJS runtime), so a typed
/// `import("vael-npm-cjs:runtime", { with: { type: "text" } })` is
/// always rejected instead of falling through to filesystem probing.
pub fn reject_builtin_attribute(
    specifier: &str,
    kind: ImportAttrKind,
) -> Result<(), ImportAttrError> {
    if is_builtin_or_host_specifier(specifier) {
        return Err(ImportAttrError::new(
            ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE,
            format!(
                "import attribute `type: \"{}\"` is not supported on `{specifier}`",
                kind.as_str()
            ),
        ));
    }
    Ok(())
}

/// Returns whether `specifier` names a built-in or internal host module.
#[must_use]
pub fn is_builtin_or_host_specifier(specifier: &str) -> bool {
    scheme_is(specifier, "vael")
        || scheme_is(specifier, "node")
        || scheme_is(specifier, "vael-host-native")
        || scheme_is(specifier, "vael-npm-cjs")
}

fn scheme_is(specifier: &str, scheme: &str) -> bool {
    let Some((head, _)) = specifier.split_once(':') else {
        return false;
    };
    head.eq_ignore_ascii_case(scheme)
}

/// Diagnostic for importing `.json` without `with { type: "json" }`.
#[must_use]
pub fn missing_json_attribute() -> ImportAttrError {
    ImportAttrError::new(
        ERR_IMPORT_ATTRIBUTE_MISSING,
        "JSON modules require an import attribute `with { type: \"json\" }`",
    )
}

/// Diagnostic when `type: "json"` is applied to a non-JSON file.
#[must_use]
pub fn json_type_incompatible(path: &str) -> ImportAttrError {
    ImportAttrError::new(
        ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE,
        format!(
            "`type: \"json\"` cannot load `{path}`; only a `.json` file, or a remote JSON content type, is a JSON module"
        ),
    )
}

/// Returns whether a file name is a `.json` module, case-insensitively.
#[must_use]
pub fn is_json_path(path: &str) -> bool {
    extension(path).is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

/// Returns whether an npm package-relative path may be resolved as an
/// import-attribute asset (`.json`, `.wasm`, or an extension that is not an
/// executable or known-rejected module name).
///
/// Declaration files, CommonJS, JSX, and native addons stay on the ordinary
/// classifier so those resolve errors do not move. `.wasm` resolves as an
/// asset so `with { type: "bytes" }` can read the verified bytes; an untyped
/// import still fails closed at classification. `.js` and `.ts` already
/// resolve as modules; `text` and `bytes` are applied at load.
#[must_use]
pub fn is_import_attribute_asset(path: &Path) -> bool {
    if is_declaration_name(path) {
        return false;
    }
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    !matches!(
        extension.to_ascii_lowercase().as_str(),
        "js" | "mjs" | "cjs" | "vjs" | "ts" | "mts" | "cts" | "vts" | "jsx" | "tsx" | "node"
    )
}

fn is_declaration_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".d.ts")
        || lower.ends_with(".d.mts")
        || lower.ends_with(".d.vts")
        || lower.ends_with(".d.cts")
}

fn extension(path: &str) -> Option<&str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let (_stem, ext) = name.rsplit_once('.')?;
    if ext.is_empty() || ext.contains(':') {
        return None;
    }
    Some(ext)
}

/// Refuses a body that exceeds [`MAX_ATTRIBUTE_MODULE_BYTES`].
pub fn enforce_size(len: usize) -> Result<(), ImportAttrError> {
    if len > MAX_ATTRIBUTE_MODULE_BYTES {
        return Err(ImportAttrError::new(
            ERR_IMPORT_ATTRIBUTE_UNSUPPORTED,
            format!(
                "the module is {len} bytes, over the {MAX_ATTRIBUTE_MODULE_BYTES}-byte import attribute limit"
            ),
        ));
    }
    Ok(())
}

/// Requires UTF-8 and the size cap. Used by `json` and `text`.
pub fn require_utf8(bytes: &[u8]) -> Result<&str, ImportAttrError> {
    enforce_size(bytes.len())?;
    std::str::from_utf8(bytes).map_err(|_| {
        ImportAttrError::new(
            ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE,
            "the module is not valid UTF-8",
        )
    })
}

/// Strips a leading UTF-8 BOM. JSON.parse and V8's JSON parser disagree on a
/// BOM, so both engines see the same text.
#[must_use]
pub fn strip_utf8_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Returns whether `text` is a single JSON value.
///
/// The check matches `JSON.parse`: duplicate keys are accepted, `__proto__` is
/// an ordinary key, U+2028 and U+2029 may appear unescaped in strings, and
/// trailing commas are rejected. Depth is capped so a hostile document cannot
/// overflow the native stack.
pub fn validate_json(text: &str) -> Result<(), ImportAttrError> {
    let text = strip_utf8_bom(text);
    let mut parser = JsonParser {
        bytes: text.as_bytes(),
        index: 0,
        depth: 0,
    };
    parser.skip_ws();
    if parser.eof() {
        return Err(invalid_json());
    }
    parser.value()?;
    parser.skip_ws();
    if !parser.eof() {
        return Err(invalid_json());
    }
    Ok(())
}

fn invalid_json() -> ImportAttrError {
    ImportAttrError::new("SyntaxError", "invalid JSON")
}

const MAX_JSON_DEPTH: u32 = 256;

struct JsonParser<'a> {
    bytes: &'a [u8],
    index: usize,
    depth: u32,
}

impl<'a> JsonParser<'a> {
    fn eof(&self) -> bool {
        self.index >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.index += 1;
        Some(byte)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.index += 1;
        }
    }

    fn enter(&mut self) -> Result<(), ImportAttrError> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(invalid_json());
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn value(&mut self) -> Result<(), ImportAttrError> {
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string(),
            Some(b't') => self.literal(b"true"),
            Some(b'f') => self.literal(b"false"),
            Some(b'n') => self.literal(b"null"),
            Some(b'-') | Some(b'0'..=b'9') => self.number(),
            _ => Err(invalid_json()),
        }
    }

    fn object(&mut self) -> Result<(), ImportAttrError> {
        self.enter()?;
        self.bump();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.bump();
            self.leave();
            return Ok(());
        }
        loop {
            if self.peek() != Some(b'"') {
                return Err(invalid_json());
            }
            self.string()?;
            self.skip_ws();
            if self.bump() != Some(b':') {
                return Err(invalid_json());
            }
            self.skip_ws();
            self.value()?;
            self.skip_ws();
            match self.bump() {
                Some(b'}') => {
                    self.leave();
                    return Ok(());
                }
                Some(b',') => {
                    self.skip_ws();
                    if self.peek() == Some(b'}') {
                        return Err(invalid_json());
                    }
                }
                _ => return Err(invalid_json()),
            }
        }
    }

    fn array(&mut self) -> Result<(), ImportAttrError> {
        self.enter()?;
        self.bump();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.bump();
            self.leave();
            return Ok(());
        }
        loop {
            self.value()?;
            self.skip_ws();
            match self.bump() {
                Some(b']') => {
                    self.leave();
                    return Ok(());
                }
                Some(b',') => {
                    self.skip_ws();
                    if self.peek() == Some(b']') {
                        return Err(invalid_json());
                    }
                }
                _ => return Err(invalid_json()),
            }
        }
    }

    fn string(&mut self) -> Result<(), ImportAttrError> {
        if self.bump() != Some(b'"') {
            return Err(invalid_json());
        }
        while let Some(byte) = self.bump() {
            match byte {
                b'"' => return Ok(()),
                b'\\' => match self.bump() {
                    Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {}
                    Some(b'u') => {
                        for _ in 0..4 {
                            match self.bump() {
                                Some(b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F') => {}
                                _ => return Err(invalid_json()),
                            }
                        }
                    }
                    _ => return Err(invalid_json()),
                },
                0x00..=0x1f => return Err(invalid_json()),
                _ => {}
            }
        }
        Err(invalid_json())
    }

    fn literal(&mut self, expected: &[u8]) -> Result<(), ImportAttrError> {
        for byte in expected {
            if self.bump() != Some(*byte) {
                return Err(invalid_json());
            }
        }
        Ok(())
    }

    fn number(&mut self) -> Result<(), ImportAttrError> {
        if self.peek() == Some(b'-') {
            self.bump();
        }
        match self.bump() {
            Some(b'0') => {}
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.bump();
                }
            }
            _ => return Err(invalid_json()),
        }
        if self.peek() == Some(b'.') {
            self.bump();
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(invalid_json());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.bump();
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.bump();
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.bump();
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(invalid_json());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.bump();
            }
        }
        Ok(())
    }
}

/// Whether a remote `Content-Type` (without parameters) is JSON.
///
/// The media type is compared with ASCII case-folding after parameters are
/// stripped. `Application/JSON` and `application/problem+JSON` are JSON.
#[must_use]
pub fn content_type_is_json(content_type: &str) -> bool {
    let media = media_type(content_type);
    media == "application/json" || media == "text/json" || media.ends_with("+json")
}

/// Whether a remote `Content-Type` is HTML.
///
/// The comparison is ASCII case-insensitive. `Text/HTML` is HTML.
#[must_use]
pub fn content_type_is_html(content_type: &str) -> bool {
    let media = media_type(content_type);
    media == "text/html" || media == "application/xhtml+xml"
}

/// Whether a remote `Content-Type` is JavaScript.
///
/// The comparison is ASCII case-insensitive. `Application/JavaScript` is
/// JavaScript.
#[must_use]
pub fn content_type_is_javascript(content_type: &str) -> bool {
    matches!(
        media_type(content_type).as_str(),
        "text/javascript"
            | "application/javascript"
            | "application/ecmascript"
            | "text/ecmascript"
            | "application/x-javascript"
    )
}

/// Media type with parameters stripped and ASCII-lowercased.
///
/// HTTP media types are case-insensitive. Leading and trailing whitespace on
/// the type token is ignored. `Application/JSON; charset=UTF-8` is
/// `application/json`.
fn media_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// Decides whether a remote or locked body may be imported as JSON.
///
/// A JSON content type is accepted. A `.json` path is accepted only when the
/// content type is absent or is neither HTML nor JavaScript. Anything else is
/// refused, and a JSON content type must never be evaluated as script.
pub fn allow_json_body(path: &str, content_type: Option<&str>) -> Result<(), ImportAttrError> {
    if let Some(content_type) = content_type.filter(|value| !value.is_empty()) {
        if content_type_is_json(content_type) {
            return Ok(());
        }
        if is_json_path(path)
            && !content_type_is_html(content_type)
            && !content_type_is_javascript(content_type)
        {
            return Ok(());
        }
        return Err(json_type_incompatible(path));
    }
    if is_json_path(path) {
        return Ok(());
    }
    Err(json_type_incompatible(path))
}

/// Refuses to evaluate a body as JavaScript when its content type is JSON.
pub fn refuse_json_as_javascript(content_type: Option<&str>) -> Result<(), ImportAttrError> {
    if content_type.is_some_and(content_type_is_json) {
        return Err(ImportAttrError::new(
            ERR_IMPORT_ATTRIBUTE_MISSING,
            "a JSON content type cannot be executed as JavaScript; import it with `with { type: \"json\" }`",
        ));
    }
    Ok(())
}

/// Synthetic ESM whose default export is the file text.
///
/// The text is a string literal. Evaluation does not look up `JSON`,
/// `Uint8Array`, or any other mutable global. JSON and bytes are not emitted
/// this way: those values are built by the host with the engine's native
/// parser and typed-array constructor.
#[must_use]
pub fn synthetic_text_module(text: &str) -> String {
    format!("export default {};\n", crate::js_string_literal(text))
}

/// Prefix that separates a typed module from a JavaScript module of the same
/// path in a name-keyed module table.
///
/// QuickJS records import attributes on the module, but `import.meta` looks
/// the module up by name alone (`js_find_loaded_module_by_name`). A text import
/// and a script import of the same file must not share that name. The prefix
/// uses private-use characters, not NUL: QuickJS module names are C strings, so
/// a NUL would truncate the name. A specifier that already contains the prefix
/// is rejected, and a filesystem path or `file:`/`https:`/`npm:` URL we mint
/// cannot start with it.
pub const TYPED_MODULE_SENTINEL: &str = "\u{E000}vaeljs-typed\u{E001}";

/// Returns the internal module name for a typed load of `canonical`.
#[must_use]
pub fn typed_module_name(kind: ImportAttrKind, canonical: &str) -> String {
    format!(
        "{TYPED_MODULE_SENTINEL}{}\u{E001}{canonical}",
        kind.as_str()
    )
}

/// Splits a name produced by [`typed_module_name`].
#[must_use]
pub fn split_typed_module_name(name: &str) -> Option<(ImportAttrKind, &str)> {
    let rest = name.strip_prefix(TYPED_MODULE_SENTINEL)?;
    let (kind, canonical) = rest.split_once('\u{E001}')?;
    let kind = parse_type_value(kind).ok()?;
    Some((kind, canonical))
}

/// Rejects a specifier that already contains the internal sentinel.
pub fn reject_forged_typed_name(specifier: &str) -> Result<(), ImportAttrError> {
    if specifier.contains(TYPED_MODULE_SENTINEL) {
        return Err(ImportAttrError::new(
            ERR_IMPORT_ATTRIBUTE_UNSUPPORTED,
            "the module specifier is not a valid import target",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_type_json_text_bytes_are_accepted() {
        assert_eq!(
            validate_attributes([("type", "json")]).unwrap(),
            Some(ImportAttrKind::Json)
        );
        assert_eq!(
            validate_attributes([("type", "text")]).unwrap(),
            Some(ImportAttrKind::Text)
        );
        assert_eq!(
            validate_attributes([("type", "bytes")]).unwrap(),
            Some(ImportAttrKind::Bytes)
        );
        assert_eq!(validate_attributes([]).unwrap(), None);
        assert!(validate_attributes([("type", "css")]).is_err());
        assert!(validate_attributes([("type", "JSON")]).is_err());
        assert!(validate_attributes([("foo", "bar")]).is_err());
        assert!(validate_attributes([("type", "json"), ("extra", "1")]).is_err());
    }

    #[test]
    fn json_text_accepts_proto_and_rejects_trailing_comma() {
        validate_json(r#"{"__proto__":{"admin":true},"ok":1}"#).unwrap();
        validate_json("\"\u{2028}\"").unwrap();
        validate_json("[0,1,2]").unwrap();
        assert!(validate_json("").is_err());
        assert!(validate_json("{").is_err());
        assert!(validate_json("[1,]").is_err());
        assert!(validate_json("{\"a\":1,}").is_err());
        assert!(validate_json("1 2").is_err());
    }

    #[test]
    fn json_content_type_policy() {
        assert!(content_type_is_json("application/json"));
        assert!(content_type_is_json("application/json; charset=utf-8"));
        assert!(content_type_is_json("text/json"));
        assert!(content_type_is_json("application/vnd.api+json"));
        assert!(content_type_is_json("application/ld+json"));
        assert!(content_type_is_json("Application/JSON"));
        assert!(content_type_is_json("application/problem+JSON"));
        assert!(content_type_is_json("  Application/JSON ; charset=UTF-8"));
        assert!(!content_type_is_json("text/javascript"));
        assert!(!content_type_is_json("Text/JavaScript"));
        assert!(!content_type_is_json("text/html"));
        assert!(!content_type_is_json("Text/HTML"));
        assert!(content_type_is_html("Text/HTML"));
        assert!(content_type_is_html("text/html; charset=utf-8"));
        assert!(content_type_is_javascript("Application/JavaScript"));
        assert!(!content_type_is_javascript("Application/JSON"));
        allow_json_body("/x.json", None).unwrap();
        allow_json_body("/x.js", Some("application/json")).unwrap();
        allow_json_body("/x.js", Some("Application/JSON")).unwrap();
        allow_json_body("/x.json", Some("text/plain")).unwrap();
        assert!(allow_json_body("/x.json", Some("text/html")).is_err());
        assert!(allow_json_body("/x.json", Some("Text/HTML")).is_err());
        assert!(allow_json_body("/x.json", Some("text/javascript")).is_err());
        assert!(allow_json_body("/x.json", Some("Application/JavaScript")).is_err());
        assert!(allow_json_body("/x.js", None).is_err());
        assert!(refuse_json_as_javascript(Some("application/json;charset=utf-8")).is_err());
        assert!(refuse_json_as_javascript(Some("Application/JSON")).is_err());
        refuse_json_as_javascript(Some("text/javascript")).unwrap();
        refuse_json_as_javascript(Some("Text/HTML")).unwrap();
        refuse_json_as_javascript(None).unwrap();
    }

    #[test]
    fn content_type_policy_covers_scripted_header_cases() {
        // typed_ok is `with { type: "json" }`. Untyped import fails closed for
        // every row: a `.json` path needs the attribute, and a JSON content
        // type must not be executed as JavaScript.
        let cases = [
            ("/data.json", "text/html", false),
            ("/data.json", "Text/HTML", false),
            ("/mod.js", "application/json", true),
            ("/mod.js", "Application/JSON", true),
        ];
        for (path, content_type, typed_ok) in cases {
            assert_eq!(
                allow_json_body(path, Some(content_type)).is_ok(),
                typed_ok,
                "typed {path} {content_type}"
            );
            assert!(
                refuse_json_as_javascript(Some(content_type)).is_err() || is_json_path(path),
                "untyped {path} {content_type} must fail closed"
            );
        }
    }

    #[test]
    fn import_attr_error_is_an_error_and_code_is_the_match_key() {
        let error = missing_json_attribute();
        let as_error: &dyn std::error::Error = &error;
        assert!(as_error.source().is_none());
        assert_eq!(error.code(), ERR_IMPORT_ATTRIBUTE_MISSING);
        assert!(error.to_string().contains(error.code()));
    }

    #[test]
    fn typed_names_round_trip_and_cannot_be_split_from_a_path() {
        let name = typed_module_name(ImportAttrKind::Text, "/tmp/mod.js");
        assert_eq!(
            split_typed_module_name(&name),
            Some((ImportAttrKind::Text, "/tmp/mod.js"))
        );
        assert!(split_typed_module_name("/tmp/mod.js").is_none());
        assert!(reject_forged_typed_name(&name).is_err());
    }

    #[test]
    fn npm_cjs_runtime_specifier_rejects_import_attributes() {
        // R3-L2: the internal CJS runtime is a host specifier, so a
        // typed import of it fails closed at attribute validation and
        // never reaches filesystem probing.
        for specifier in ["vael-npm-cjs:runtime", "VAEL-NPM-CJS:runtime"] {
            assert!(is_builtin_or_host_specifier(specifier), "{specifier}");
            for kind in [
                ImportAttrKind::Json,
                ImportAttrKind::Text,
                ImportAttrKind::Bytes,
            ] {
                assert!(
                    reject_builtin_attribute(specifier, kind).is_err(),
                    "{specifier} {kind:?}"
                );
            }
        }
        assert!(reject_builtin_attribute("npm:example@1.0.0", ImportAttrKind::Text).is_ok());
        assert!(reject_builtin_attribute("./data.txt", ImportAttrKind::Text).is_ok());
    }

    #[test]
    fn asset_extensions_exclude_executable_and_known_rejects() {
        assert!(is_import_attribute_asset(Path::new("boxes.json")));
        assert!(is_import_attribute_asset(Path::new("note.txt")));
        assert!(is_import_attribute_asset(Path::new("file.bin")));
        assert!(is_import_attribute_asset(Path::new("mod.wasm")));
        assert!(!is_import_attribute_asset(Path::new("mod.js")));
        assert!(!is_import_attribute_asset(Path::new("types.d.ts")));
        assert!(!is_import_attribute_asset(Path::new("addon.node")));
        assert!(!is_import_attribute_asset(Path::new("extensionless")));
    }
}
