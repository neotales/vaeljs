//! Engine-neutral core for `vael:config` and `vael:config/keepass`.
//!
//! Wraps `neotales-config` 0.1.0 (and, behind `config-keepass`,
//! `neotales-config-keepass` 0.1.0) behind a single JSON-in/JSON-out load:
//! engines pass a serialized source-descriptor array, this module loads,
//! merges in precedence order, tracks per-layer provenance and secret
//! paths, and returns the merged tree plus layer metadata. Secret values
//! travel only inside this envelope to the JS facade, which brands them
//! `SecretValue` and redacts every other surface.
//!
//! The wire protocol is an explicit structured-node tree: every node is
//! `{kind, value, secret, origin?}` where `kind` is one of
//! `null|bool|int|uint|float|string|datetime|array|map`. Map entries are
//! `[key, node]` pairs and integers are exact decimal strings, so ordinary
//! data keys (including literal `$vael_datetime` or dotted keys) can never
//! collide with protocol tags, and `i64`/`u64` values outside the JS safe
//! integer range round-trip losslessly. Every node carries its own
//! `secret` flag and (for the merged tree) its winning `origin`, so the
//! facade checks secrecy before descending instead of re-deriving it from
//! dotted path strings.
//!
//! Runtime isolation: engines inject a [`ConfigRuntime`] snapshot — an
//! optional isolated environment store and/or an optional virtual-file
//! map. When either is present it is authoritative: environment and
//! dotenv interpolation read exclusively from the injected store (never
//! the process environment), and file sources (including KeePass vault
//! and keyfile) read exclusively from the virtual map. Absent ports fall
//! back to the host process/file system (the trusted, non-isolated mode).
//!
//! Features (all opt-in, forwarded by the engines):
//! `config` (core), `config-env`, `config-dotenv`, `config-json`,
//! `config-jsonc`, `config-toml`, `config-yaml`, `config-keepass`.
//! A descriptor naming a compiled-out provider fails with
//! `VAEL_CONFIG_PROVIDER_DISABLED` naming the missing feature.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml",
    all(feature = "config-keepass", not(target_arch = "wasm32"))
))]
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::Arc;

use neotales_config::{Source, SourceError, Value};
use serde_json::{Map as JsonMap, Value as Json};

/// Default per-source file ceiling (4 MiB).
pub const DEFAULT_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Hard per-source file ceiling (16 MiB); larger requests are rejected.
pub const MAX_BYTES_CEILING: usize = 16 * 1024 * 1024;
/// Canonical specifier for `vael:config`.
pub const SPECIFIER: &str = "vael:config";
/// Canonical specifier for `vael:config/keepass`.
pub const KEEPASS_SPECIFIER: &str = "vael:config/keepass";
/// Named exports of `vael:config`, in order.
pub const EXPORTS: &[&str] = &[
    "ConfigError",
    "SecretValue",
    "ConfigSnapshot",
    "ConfigBuilder",
    "createBuilder",
    "buildConfig",
    "buildConfigSync",
    "map",
    "env",
    "dotenvFile",
    "jsonFile",
    "jsoncFile",
    "tomlFile",
    "yamlFile",
    "defineProvider",
];
/// Canonical specifier for `vael:config/dotenv`.
pub const DOTENV_SPECIFIER: &str = "vael:config/dotenv";
/// Canonical specifier for `vael:config/env`.
pub const ENV_SPECIFIER: &str = "vael:config/env";
/// Canonical specifier for `vael:config/json`.
pub const JSON_SPECIFIER: &str = "vael:config/json";
/// Canonical specifier for `vael:config/jsonc`.
pub const JSONC_SPECIFIER: &str = "vael:config/jsonc";
/// Canonical specifier for `vael:config/map`.
pub const MAP_SPECIFIER: &str = "vael:config/map";
/// Canonical specifier for `vael:config/toml`.
pub const TOML_SPECIFIER: &str = "vael:config/toml";
/// Canonical specifier for `vael:config/yaml`.
pub const YAML_SPECIFIER: &str = "vael:config/yaml";
/// Named exports of `vael:config/dotenv`.
pub const DOTENV_EXPORTS: &[&str] = &["dotenvFile"];
/// Named exports of `vael:config/env`.
pub const ENV_EXPORTS: &[&str] = &["env"];
/// Named exports of `vael:config/json`.
pub const JSON_EXPORTS: &[&str] = &["jsonFile"];
/// Named exports of `vael:config/jsonc`.
pub const JSONC_EXPORTS: &[&str] = &["jsoncFile"];
/// Named exports of `vael:config/map`.
pub const MAP_EXPORTS: &[&str] = &["map"];
/// Named exports of `vael:config/toml`.
pub const TOML_EXPORTS: &[&str] = &["tomlFile"];
/// Named exports of `vael:config/yaml`.
pub const YAML_EXPORTS: &[&str] = &["yamlFile"];
/// Named exports of `vael:config/keepass`.
pub const KEEPASS_EXPORTS: &[&str] = &["keepassFile"];
/// Shared JS facade source (a `createVaelConfig` factory function).
pub const JS_FACADE: &str = include_str!("facade.js");
/// Shared JS facade source for `vael:config/keepass` (a `createVaelConfigKeepass` factory).
pub const JS_KEEPASS_FACADE: &str = include_str!("keepass-facade.js");

/// Runtime-provided isolation ports for one load.
///
/// `env: Some(pairs)` means the runtime owns an isolated environment
/// store (for example a worker snapshot): environment sources and dotenv
/// interpolation read exclusively from `pairs` and never consult the host
/// process. `files: Some(map)` means a virtual filesystem is active (for
/// example Lite `virtual-fs`): every file source, KeePass vault, and
/// KeePass keyfile reads exclusively from `map` and never opens a host
/// path. `None` ports use the host process/filesystem.
#[derive(Clone, Default)]
pub struct ConfigRuntime {
    /// Isolated environment snapshot, when the runtime provides one.
    pub env: Option<Vec<(String, String)>>,
    /// Virtual filesystem contents (`/normalized/path` -> bytes), when active.
    pub files: Option<Arc<BTreeMap<String, Vec<u8>>>>,
}

impl ConfigRuntime {
    /// The trusted host runtime: process environment and host filesystem.
    #[must_use]
    pub fn process() -> Self {
        Self::default()
    }
    /// A runtime with an isolated environment store (host files remain available).
    #[must_use]
    pub fn with_env(env: Vec<(String, String)>) -> Self {
        Self {
            env: Some(env),
            files: None,
        }
    }
    /// A runtime with a virtual filesystem. The environment is isolated
    /// (empty unless the caller installs a store): a virtual-fs runtime
    /// must never fall back to the host process environment.
    #[must_use]
    pub fn with_files(files: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            env: Some(Vec::new()),
            files: Some(Arc::new(files)),
        }
    }
}

/// Providers compiled into this build, as JS-facing kind names.
#[must_use]
pub fn enabled_providers() -> Vec<&'static str> {
    #[allow(unused_mut, reason = "pushes are feature-gated")]
    let mut out = vec!["map"];
    #[cfg(feature = "config-env")]
    out.push("env");
    #[cfg(feature = "config-dotenv")]
    out.push("dotenv");
    #[cfg(feature = "config-json")]
    out.push("json");
    #[cfg(feature = "config-jsonc")]
    out.push("jsonc");
    #[cfg(feature = "config-toml")]
    out.push("toml");
    #[cfg(feature = "config-yaml")]
    out.push("yaml");
    #[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
    out.push("keepass");
    out
}

/// Core error with a stable `VAEL_CONFIG_*` code. Messages never echo values.
#[derive(Debug, Clone)]
pub struct ConfigCoreError {
    /// Stable machine code.
    pub code: &'static str,
    /// Sanitized human message.
    pub message: String,
    /// Source name when relevant.
    pub source_name: Option<String>,
}

impl ConfigCoreError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            source_name: None,
        }
    }
    fn with_source(code: &'static str, message: impl Into<String>, src: &str) -> Self {
        Self {
            code,
            message: message.into(),
            source_name: Some(src.to_owned()),
        }
    }
    /// Serializes to the JS envelope `{ok:false,name,message,code,sourceName?}`.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let mut m = JsonMap::new();
        m.insert("ok".into(), Json::Bool(false));
        m.insert("name".into(), Json::String("ConfigError".into()));
        m.insert("code".into(), Json::String(self.code.into()));
        m.insert("message".into(), Json::String(self.message.clone()));
        if let Some(s) = &self.source_name {
            m.insert("sourceName".into(), Json::String(s.clone()));
        }
        Json::Object(m)
    }
}

impl fmt::Display for ConfigCoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ConfigCoreError {}

type CoreResult<T> = Result<T, ConfigCoreError>;

fn invalid(message: &str) -> ConfigCoreError {
    ConfigCoreError::new("VAEL_CONFIG_INVALID_OPTION", message)
}
#[allow(
    dead_code,
    reason = "only referenced when a provider feature is compiled out"
)]
fn disabled(kind: &str) -> ConfigCoreError {
    let feature = format!("config-{kind}");
    ConfigCoreError::new(
        "VAEL_CONFIG_PROVIDER_DISABLED",
        format!("provider '{kind}' requires Cargo feature '{feature}', which is not compiled in"),
    )
}
fn provider_err(source: &str, what: &str) -> ConfigCoreError {
    ConfigCoreError::with_source(
        "VAEL_CONFIG_PROVIDER_ERROR",
        format!("source '{source}': {what}"),
        source,
    )
}

/// One loaded source layer, retained for provenance.
struct Layer {
    name: String,
    index: usize,
    value: Value,
    secret_all: bool,
    secret_paths: Vec<Vec<String>>,
    optional: bool,
}

/// Audited wrapper: records each source's loaded tree and rejects
/// dangerous keys from every provider uniformly, before merge.
struct Audited {
    inner: Arc<dyn Source>,
    name: String,
    optional: bool,
}
impl Source for Audited {
    fn load(&self) -> Result<Value, SourceError> {
        let _ = (self.name.as_str(), self.optional);
        let v = self.inner.load()?;
        reject_dangerous_keys(&v).map_err(|_| SourceError::invalid())?;
        Ok(v)
    }
    fn watch_paths(&self) -> Vec<PathBuf> {
        self.inner.watch_paths()
    }
}

/// The shared dangerous-key policy, applied to every provider's tree.
fn reject_dangerous_keys(v: &Value) -> CoreResult<()> {
    match v {
        Value::Map(m) => {
            for (k, val) in m {
                if matches!(k.as_str(), "__proto__" | "constructor" | "prototype") {
                    return Err(invalid("dangerous configuration key"));
                }
                reject_dangerous_keys(val)?;
            }
            Ok(())
        }
        Value::Array(a) => {
            for item in a {
                reject_dangerous_keys(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn get_str<'a>(o: &'a JsonMap<String, Json>, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Json::as_str)
}

/// Strict string option: absent/`null` is `None`; a non-string is an error.
fn opt_str(o: &JsonMap<String, Json>, k: &str) -> CoreResult<Option<String>> {
    match o.get(k) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(invalid("option must be a string")),
    }
}

/// Strict boolean option: absent/`null` is `None`; a non-boolean (such as
/// the string `"false"`) is rejected instead of failing open.
fn opt_bool(o: &JsonMap<String, Json>, k: &str) -> CoreResult<Option<bool>> {
    match o.get(k) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(invalid("option must be a boolean")),
    }
}

/// Strict string-array option distinguishing omission (`None`) from an
/// explicit empty list (`Some(vec![])`). Members must be non-empty strings.
#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
fn opt_strs(o: &JsonMap<String, Json>, k: &str) -> CoreResult<Option<Vec<String>>> {
    match o.get(k) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Array(a)) => {
            let mut out = Vec::with_capacity(a.len());
            for item in a {
                let Some(s) = item.as_str() else {
                    return Err(invalid("option must be an array of strings"));
                };
                if s.is_empty() {
                    return Err(invalid("option entries must not be empty"));
                }
                out.push(s.to_owned());
            }
            Ok(Some(out))
        }
        Some(_) => Err(invalid("option must be an array of strings")),
    }
}

/// Strict boolean option where an explicit `null` is rejected (it is
/// malformed input, not omission) — used for `interpolate`/`noInterpolate`.
#[cfg(feature = "config-dotenv")]
fn opt_bool_strict(o: &JsonMap<String, Json>, k: &str) -> CoreResult<Option<bool>> {
    match o.get(k) {
        None => Ok(None),
        Some(Json::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(invalid("option must be a boolean")),
    }
}

/// Strict string-array option where an explicit `null` is rejected — used
/// for `allow`/`allowlist`.
#[cfg(feature = "config-env")]
fn opt_strs_strict(o: &JsonMap<String, Json>, k: &str) -> CoreResult<Option<Vec<String>>> {
    match o.get(k) {
        None => Ok(None),
        Some(Json::Array(a)) => {
            let mut out = Vec::with_capacity(a.len());
            for item in a {
                let Some(s) = item.as_str() else {
                    return Err(invalid("option must be an array of strings"));
                };
                if s.is_empty() {
                    return Err(invalid("option entries must not be empty"));
                }
                out.push(s.to_owned());
            }
            Ok(Some(out))
        }
        Some(_) => Err(invalid("option must be an array of strings")),
    }
}

/// Parses `secretPaths`: each entry is either a dot-separated string or an
/// explicit array of literal path segments (so a key that itself contains
/// dots can be marked secret individually, e.g. `[["literal.dotted.key"]]`).
fn opt_secret_paths(o: &JsonMap<String, Json>, k: &str) -> CoreResult<Option<Vec<Vec<String>>>> {
    match o.get(k) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Array(a)) => {
            let mut out = Vec::with_capacity(a.len());
            for item in a {
                match item {
                    Json::String(s) => {
                        if s.is_empty() {
                            return Err(invalid("secretPaths entries must not be empty"));
                        }
                        out.push(s.split('.').map(str::to_owned).collect());
                    }
                    Json::Array(segs) => {
                        if segs.is_empty() {
                            return Err(invalid("secretPaths segment entries must not be empty"));
                        }
                        let mut pat = Vec::with_capacity(segs.len());
                        for seg in segs {
                            let Some(s) = seg.as_str() else {
                                return Err(invalid("secretPaths segments must be strings"));
                            };
                            pat.push(s.to_owned());
                        }
                        out.push(pat);
                    }
                    _ => return Err(invalid("secretPaths must be strings or segment arrays")),
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(invalid("secretPaths must be an array")),
    }
}

/// Serializes one secret pattern back to the envelope: a dot-joined string
/// when no segment contains a dot, otherwise the explicit segment array.
fn secret_pattern_json(segs: &[String]) -> Json {
    if segs.iter().any(|s| s.contains('.')) {
        Json::Array(segs.iter().map(|s| Json::String(s.clone())).collect())
    } else {
        Json::String(segs.join("."))
    }
}

/// Strict `vars`/`env` object: values must all be strings.
#[allow(
    dead_code,
    reason = "only referenced when config-env or config-dotenv is compiled in"
)]
fn opt_pairs(o: &JsonMap<String, Json>, k: &str) -> CoreResult<Option<Vec<(String, String)>>> {
    match o.get(k) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Object(m)) => {
            let mut out = Vec::with_capacity(m.len());
            for (key, val) in m {
                let Some(s) = val.as_str() else {
                    return Err(invalid("environment values must be strings"));
                };
                out.push((key.clone(), s.to_owned()));
            }
            Ok(Some(out))
        }
        Some(_) => Err(invalid("environment must be an object of strings")),
    }
}

fn max_bytes(o: &JsonMap<String, Json>, src: &str) -> CoreResult<usize> {
    match o.get("maxBytes") {
        None | Some(Json::Null) => Ok(DEFAULT_MAX_BYTES),
        Some(Json::Number(n)) => {
            let Some(v) = n.as_u64() else {
                return Err(invalid("maxBytes must be a non-negative integer"));
            };
            #[allow(clippy::cast_possible_truncation)]
            let v = v as usize;
            if v > MAX_BYTES_CEILING {
                return Err(ConfigCoreError::with_source(
                    "VAEL_CONFIG_LIMIT",
                    format!("source '{src}': maxBytes exceeds the 16 MiB ceiling"),
                    src,
                ));
            }
            if v == 0 {
                return Err(invalid("maxBytes must be positive"));
            }
            Ok(v)
        }
        Some(_) => Err(invalid("maxBytes must be a non-negative integer")),
    }
}

/// Converts a JSON value into a `neotales-config` `Value`, rejecting
/// prototype-polluting keys anywhere in the tree.
fn json_to_value(v: &Json, src: &str) -> CoreResult<Value> {
    Ok(match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Integer(i128::from(i))
            } else if let Some(u) = n.as_u64() {
                Value::Integer(u as i128)
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err(provider_err(src, "non-finite number"));
                }
                Value::Float(f)
            } else {
                return Err(provider_err(src, "invalid number"));
            }
        }
        Json::String(s) => Value::String(s.clone()),
        Json::Array(a) => {
            let mut out = Vec::with_capacity(a.len());
            for item in a {
                out.push(json_to_value(item, src)?);
            }
            Value::Array(out)
        }
        Json::Object(m) => {
            let mut out = BTreeMap::new();
            for (k, val) in m {
                if matches!(k.as_str(), "__proto__" | "constructor" | "prototype") {
                    return Err(ConfigCoreError::with_source(
                        "VAEL_CONFIG_INVALID_OPTION",
                        format!("source '{src}': key '{k}' is not allowed"),
                        src,
                    ));
                }
                out.insert(k.clone(), json_to_value(val, src)?);
            }
            Value::Map(out)
        }
    })
}

/// Decodes one explicit typed input node (the same shape the output wire
/// protocol uses: `{kind, value}`, maps as `[key, node]` pairs, integers as
/// exact decimal strings). Because the kind is explicit, ordinary map data
/// such as `{"$vael_i128": "42"}` can never collide with a bigint encoding,
/// and an out-of-range integer is rejected instead of changing type.
fn node_to_value(v: &Json, src: &str) -> CoreResult<Value> {
    let Some(obj) = v.as_object() else {
        return Err(invalid("config data node must be an object"));
    };
    let kind = get_str(obj, "kind").ok_or_else(|| invalid("config data node requires kind"))?;
    let value = obj
        .get("value")
        .ok_or_else(|| invalid("config data node requires value"))?;
    Ok(match kind {
        "null" => Value::Null,
        "bool" => Value::Bool(
            value
                .as_bool()
                .ok_or_else(|| invalid("bool node value must be a boolean"))?,
        ),
        "int" | "uint" => {
            let Some(text) = value.as_str() else {
                return Err(invalid("integer node value must be a decimal string"));
            };
            let parsed: i128 = text
                .parse()
                .map_err(|_| invalid("integer node value is out of range"))?;
            Value::Integer(parsed)
        }
        "float" => {
            let f = value
                .as_f64()
                .ok_or_else(|| invalid("float node value must be a number"))?;
            if !f.is_finite() || value.as_str().is_some() {
                return Err(provider_err(src, "non-finite number"));
            }
            // A JSON number that serde already rounded is still a float;
            // non-finite literals cannot appear in JSON input.
            Value::Float(f)
        }
        "string" => Value::String(
            value
                .as_str()
                .ok_or_else(|| invalid("string node value must be a string"))?
                .to_owned(),
        ),
        "datetime" => Value::DateTime(neotales_config::DateTime::new(
            value
                .as_str()
                .ok_or_else(|| invalid("datetime node value must be a string"))?
                .to_owned(),
        )),
        "array" => {
            let Some(items) = value.as_array() else {
                return Err(invalid("array node value must be an array"));
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(node_to_value(item, src)?);
            }
            Value::Array(out)
        }
        "map" => {
            let Some(entries) = value.as_array() else {
                return Err(invalid("map node value must be an array of pairs"));
            };
            let mut out = BTreeMap::new();
            for entry in entries {
                let Some(pair) = entry.as_array() else {
                    return Err(invalid("map node entries must be [key, node] pairs"));
                };
                if pair.len() != 2 {
                    return Err(invalid("map node entries must be [key, node] pairs"));
                }
                let Some(key) = pair[0].as_str() else {
                    return Err(invalid("map node keys must be strings"));
                };
                if matches!(key, "__proto__" | "constructor" | "prototype") {
                    return Err(ConfigCoreError::with_source(
                        "VAEL_CONFIG_INVALID_OPTION",
                        format!("source '{src}': key '{key}' is not allowed"),
                        src,
                    ));
                }
                if out
                    .insert(key.to_owned(), node_to_value(&pair[1], src)?)
                    .is_some()
                {
                    return Err(invalid("duplicate key in map node"));
                }
            }
            Value::Map(out)
        }
        _ => return Err(invalid("unknown config data node kind")),
    })
}

/// Converts map/custom input to a `Value`. Only an explicit `typedData`
/// field (sent by the JS facade) is decoded as a typed node tree; `data`
/// is always a plain JSON value, so an ordinary map such as
/// `{"kind": "x", "value": "y"}` under `data` can never trigger node
/// decoding for direct Rust callers.
fn map_data_to_value(desc: &JsonMap<String, Json>, src: &str) -> CoreResult<Value> {
    match (desc.get("typedData"), desc.get("data")) {
        (Some(_), Some(_)) => Err(invalid("map source must not set both data and typedData")),
        (Some(typed), None) => node_to_value(typed, src),
        (None, Some(data)) => json_to_value(data, src),
        (None, None) => Err(invalid("map requires data")),
    }
}

// ---------------------------------------------------------------------------
// Structured-node tree (the wire protocol)
// ---------------------------------------------------------------------------

/// One node of the structured wire tree.
#[derive(Clone)]
struct SNode {
    kind: &'static str,
    secret: bool,
    origin: Option<String>,
    origin_index: Option<usize>,
    payload: SPayload,
}

#[derive(Clone)]
enum SPayload {
    Null,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
    Array(Vec<SNode>),
    Map(Vec<(String, SNode)>),
}

impl SNode {
    fn to_json(&self) -> Json {
        let mut m = JsonMap::new();
        m.insert("kind".into(), Json::String(self.kind.into()));
        m.insert("secret".into(), Json::Bool(self.secret));
        if let Some(origin) = &self.origin {
            m.insert("origin".into(), Json::String(origin.clone()));
        }
        if let Some(idx) = self.origin_index {
            m.insert("originIndex".into(), Json::Number(usize_to_json(idx)));
        }
        let value = match &self.payload {
            SPayload::Null => Json::Null,
            SPayload::Bool(b) => Json::Bool(*b),
            SPayload::Int(i) => Json::String(i.to_string()),
            SPayload::Float(f) => serde_json::Number::from_f64(*f).map_or(Json::Null, Json::Number),
            SPayload::Str(s) => Json::String(s.clone()),
            SPayload::Array(items) => Json::Array(items.iter().map(SNode::to_json).collect()),
            SPayload::Map(entries) => Json::Array(
                entries
                    .iter()
                    .map(|(k, v)| Json::Array(vec![Json::String(k.clone()), v.to_json()]))
                    .collect(),
            ),
        };
        m.insert("value".into(), value);
        Json::Object(m)
    }
}

/// Whether segment path `segs` matches any secret pattern. Patterns are
/// dot-separated; a trailing `.*` matches the prefix itself and everything
/// beneath it. Matching is segment-wise, so a literal dotted key is one
/// segment and cannot alias a nested path.
fn segments_match(segs: &[String], patterns: &[Vec<String>]) -> bool {
    for pat in patterns {
        if pat.last().is_some_and(|last| last == "*") {
            let prefix = &pat[..pat.len() - 1];
            if segs.len() >= prefix.len()
                && segs
                    .iter()
                    .zip(prefix.iter())
                    .all(|(s, p)| s == p || p == "*")
            {
                return true;
            }
        } else if segs.len() == pat.len()
            && segs.iter().zip(pat.iter()).all(|(s, p)| s == p || p == "*")
        {
            return true;
        }
    }
    false
}

/// Builds a structured node from a config `Value`, stamping secrecy (with
/// ancestor inheritance) and, when `scrub` is set, replacing secret
/// scalar/array subtrees with a redacted string node (layer previews).
#[allow(clippy::too_many_arguments)]
fn build_snode(
    v: &Value,
    segs: &mut Vec<String>,
    inherited: bool,
    all: bool,
    patterns: &[Vec<String>],
    origin: &str,
    origin_index: usize,
    scrub: bool,
) -> SNode {
    let secret = inherited || all || segments_match(segs, patterns);
    if scrub && secret && !matches!(v, Value::Map(_)) {
        return SNode {
            kind: "string",
            secret: true,
            origin: Some(origin.to_owned()),
            origin_index: Some(origin_index),
            payload: SPayload::Str("[REDACTED]".into()),
        };
    }
    let (kind, payload) = match v {
        Value::Null => ("null", SPayload::Null),
        Value::Bool(b) => ("bool", SPayload::Bool(*b)),
        Value::Integer(i) => {
            let kind = if *i >= i128::from(i64::MIN) && *i <= i128::from(i64::MAX) {
                "int"
            } else {
                "uint"
            };
            (kind, SPayload::Int(*i))
        }
        Value::Float(f) => ("float", SPayload::Float(*f)),
        Value::String(s) => ("string", SPayload::Str(s.clone())),
        Value::DateTime(d) => ("datetime", SPayload::Str(d.as_str().to_owned())),
        Value::Array(a) => {
            let mut items = Vec::with_capacity(a.len());
            for (i, item) in a.iter().enumerate() {
                segs.push(i.to_string());
                let child = build_snode(
                    item,
                    segs,
                    secret,
                    all,
                    patterns,
                    origin,
                    origin_index,
                    scrub,
                );
                segs.pop();
                items.push(child);
            }
            ("array", SPayload::Array(items))
        }
        Value::Map(m) => {
            let mut entries = Vec::with_capacity(m.len());
            for (k, val) in m {
                segs.push(k.clone());
                let child = build_snode(
                    val,
                    segs,
                    secret,
                    all,
                    patterns,
                    origin,
                    origin_index,
                    scrub,
                );
                segs.pop();
                entries.push((k.clone(), child));
            }
            ("map", SPayload::Map(entries))
        }
        _ => ("null", SPayload::Null),
    };
    SNode {
        kind,
        secret,
        origin: Some(origin.to_owned()),
        origin_index: Some(origin_index),
        payload,
    }
}

/// Deep-merges `next` into `acc` following config semantics: maps merge
/// recursively, everything else replaces. A merged map container is secret
/// only when every contributing layer marks it secret (children keep their
/// own flags either way), and its origin is the last contributor.
fn merge_snode(acc: Option<SNode>, next: SNode, segs: &mut Vec<String>) -> SNode {
    let Some(mut acc) = acc else {
        return next;
    };
    if let (SPayload::Map(acc_entries), SPayload::Map(next_entries)) =
        (&mut acc.payload, &next.payload)
    {
        let next_entries = next_entries.clone();
        for (k, v) in next_entries {
            segs.push(k.clone());
            let merged_child =
                if let Some((_, existing)) = acc_entries.iter_mut().find(|(ek, _)| *ek == k) {
                    let taken = std::mem::replace(
                        existing,
                        SNode {
                            kind: "null",
                            secret: false,
                            origin: None,
                            origin_index: None,
                            payload: SPayload::Null,
                        },
                    );
                    merge_snode(Some(taken), v, segs)
                } else {
                    v
                };
            segs.pop();
            if let Some((_, existing)) = acc_entries.iter_mut().find(|(ek, _)| *ek == k) {
                *existing = merged_child;
            } else {
                acc_entries.push((k, merged_child));
            }
        }
        acc.secret = acc.secret && next.secret;
        acc.origin = next.origin;
        acc.origin_index = next.origin_index;
        acc
    } else {
        next
    }
}

/// Applies global secret patterns to a merged tree, with inheritance.
fn apply_global_secret(
    node: &mut SNode,
    segs: &mut Vec<String>,
    inherited: bool,
    patterns: &[Vec<String>],
) {
    node.secret = inherited || node.secret || segments_match(segs, patterns);
    let secret = node.secret;
    match &mut node.payload {
        SPayload::Array(items) => {
            for (i, item) in items.iter_mut().enumerate() {
                segs.push(i.to_string());
                apply_global_secret(item, segs, secret, patterns);
                segs.pop();
            }
        }
        SPayload::Map(entries) => {
            for (k, child) in entries {
                segs.push(k.clone());
                apply_global_secret(child, segs, secret, patterns);
                segs.pop();
            }
        }
        _ => {}
    }
}

/// Collects secret node paths (dot-joined, informational envelope field).
fn collect_secret_paths(node: &SNode, segs: &mut Vec<String>, out: &mut BTreeSet<String>) {
    if node.secret && !segs.is_empty() {
        out.insert(segs.join("."));
    }
    match &node.payload {
        SPayload::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                segs.push(i.to_string());
                collect_secret_paths(item, segs, out);
                segs.pop();
            }
        }
        SPayload::Map(entries) => {
            for (k, child) in entries {
                segs.push(k.clone());
                collect_secret_paths(child, segs, out);
                segs.pop();
            }
        }
        _ => {}
    }
}

/// Loads a descriptor array (JSON string) into a snapshot envelope JSON
/// using the trusted host runtime (process env + host filesystem).
///
/// On success returns
/// `{ok:true, value:<node>, layers:[{name,index,secret,secretPaths,optional,value:<node>}], secretPaths:[...], sources:[names]}`.
pub fn load_from_json(input: &str) -> Result<Json, ConfigCoreError> {
    load_from_json_with_runtime(input, &ConfigRuntime::process())
}

/// Maps a sanitized `SourceError` kind to the JS-facing envelope error.
fn source_error_to_core(e: &SourceError, src: &str) -> ConfigCoreError {
    match e.kind() {
        neotales_config::SourceErrorKind::Unavailable => ConfigCoreError::with_source(
            "VAEL_CONFIG_NOT_FOUND",
            format!("source '{src}' is unavailable"),
            src,
        ),
        neotales_config::SourceErrorKind::Unrepresentable => ConfigCoreError::with_source(
            "VAEL_CONFIG_PARSE_ERROR",
            format!("source '{src}' produced an unrepresentable value"),
            src,
        ),
        neotales_config::SourceErrorKind::Invalid => ConfigCoreError::with_source(
            "VAEL_CONFIG_PARSE_ERROR",
            format!("source '{src}' is invalid"),
            src,
        ),
        _ => ConfigCoreError::with_source(
            "VAEL_CONFIG_PARSE_ERROR",
            format!("source '{src}' is invalid"),
            src,
        ),
    }
}

/// Whether a loaded root stays within the value model (depth and finite
/// floats), checked iteratively so a hostile tree cannot overflow the stack.
fn within_model(root: &Value) -> bool {
    let mut stack: Vec<(&Value, usize)> = match root {
        Value::Map(m) => m.values().map(|v| (v, 1)).collect(),
        _ => Vec::new(),
    };
    while let Some((value, depth)) = stack.pop() {
        if depth > 128 {
            return false;
        }
        match value {
            Value::Float(n) => {
                if !n.is_finite() {
                    return false;
                }
            }
            Value::Array(items) => stack.extend(items.iter().map(|i| (i, depth + 1))),
            Value::Map(m) => stack.extend(m.values().map(|i| (i, depth + 1))),
            _ => {}
        }
    }
    true
}

/// Loads a descriptor array with an explicit runtime isolation port.
pub fn load_from_json_with_runtime(
    input: &str,
    runtime: &ConfigRuntime,
) -> Result<Json, ConfigCoreError> {
    // A virtual-filesystem runtime is fully isolated: never fall back to
    // the host process environment, even if the caller left `env` unset
    // (e.g. a minimal build with no env-store feature).
    let isolated_runtime;
    let runtime = if runtime.files.is_some() && runtime.env.is_none() {
        isolated_runtime = ConfigRuntime {
            env: Some(Vec::new()),
            files: runtime.files.clone(),
        };
        &isolated_runtime
    } else {
        runtime
    };
    let parsed: Json =
        serde_json::from_str(input).map_err(|_| invalid("request must be valid JSON"))?;
    let req = parsed
        .as_object()
        .ok_or_else(|| invalid("request must be an object"))?;
    let global_secret: Vec<Vec<String>> = opt_secret_paths(req, "secretPaths")?.unwrap_or_default();
    let descriptors = req
        .get("sources")
        .and_then(Json::as_array)
        .ok_or_else(|| invalid("sources must be an array"))?;

    // Sources are loaded directly, in registration order, keyed by index
    // rather than name: two layers may share a default name (e.g. two
    // `map()` layers), and provenance is disambiguated by index.
    let mut meta: Vec<Layer> = Vec::new();
    let mut sources: Vec<Arc<dyn Source>> = Vec::new();

    for (index, desc_json) in descriptors.iter().enumerate() {
        let Some(desc) = desc_json.as_object() else {
            return Err(invalid("each source must be an object"));
        };
        let kind = get_str(desc, "kind").ok_or_else(|| invalid("source.kind is required"))?;
        let name = match opt_str(desc, "name")? {
            Some(n) => n,
            None => default_name(kind, index),
        };
        if name.is_empty() {
            return Err(invalid("source name must not be empty"));
        }
        let secret_all = opt_bool(desc, "secret")?.unwrap_or(false) || kind == "keepass";
        let secret_paths = opt_secret_paths(desc, "secretPaths")?.unwrap_or_default();
        let optional = opt_bool(desc, "optional")?.unwrap_or(false);

        let source: Arc<dyn Source> = build_source(kind, desc, &name, optional, runtime)?;
        sources.push(Arc::new(Audited {
            inner: source,
            name: name.clone(),
            optional,
        }));
        meta.push(Layer {
            name,
            index,
            value: Value::Map(BTreeMap::new()),
            secret_all,
            secret_paths,
            optional,
        });
    }

    for (layer, source) in meta.iter_mut().zip(sources.iter()) {
        let value = source
            .load()
            .map_err(|e| source_error_to_core(&e, &layer.name))?;
        if !matches!(value, Value::Map(_)) {
            return Err(ConfigCoreError::with_source(
                "VAEL_CONFIG_PARSE_ERROR",
                format!("source '{}' produced a non-map root", layer.name),
                &layer.name.clone(),
            ));
        }
        if !within_model(&value) {
            return Err(ConfigCoreError::with_source(
                "VAEL_CONFIG_PARSE_ERROR",
                format!("source '{}' produced an unrepresentable value", layer.name),
                &layer.name.clone(),
            ));
        }
        reject_dangerous_keys(&value)?;
        layer.value.clone_from(&value);
    }

    // Fold layer trees into the merged structured tree. Each node's
    // origin is its winning layer and its secret flag comes from that
    // layer's marking (global patterns are applied afterwards), so
    // provenance always agrees with the merged shape.
    let mut merged: Option<SNode> = None;
    for layer in &meta {
        let node = build_snode(
            &layer.value,
            &mut Vec::new(),
            false,
            layer.secret_all,
            &layer.secret_paths,
            &layer.name,
            layer.index,
            false,
        );
        merged = Some(merge_snode(merged, node, &mut Vec::new()));
    }
    let mut merged = merged.unwrap_or(SNode {
        kind: "map",
        secret: false,
        origin: None,
        origin_index: None,
        payload: SPayload::Map(Vec::new()),
    });
    apply_global_secret(&mut merged, &mut Vec::new(), false, &global_secret);

    let mut secret_final: BTreeSet<String> = BTreeSet::new();
    collect_secret_paths(&merged, &mut Vec::new(), &mut secret_final);

    // Serialize layers with secret subtrees scrubbed to redacted markers.
    let mut layers_json: Vec<Json> = Vec::new();
    for layer in &meta {
        let combined: Vec<Vec<String>> = layer
            .secret_paths
            .iter()
            .chain(global_secret.iter())
            .cloned()
            .collect();
        let scrubbed = build_snode(
            &layer.value,
            &mut Vec::new(),
            false,
            layer.secret_all,
            &combined,
            &layer.name,
            layer.index,
            true,
        );
        let mut m = JsonMap::new();
        m.insert("name".into(), Json::String(layer.name.clone()));
        m.insert("index".into(), Json::Number(usize_to_json(layer.index)));
        m.insert("secret".into(), Json::Bool(layer.secret_all));
        m.insert(
            "secretPaths".into(),
            Json::Array(
                layer
                    .secret_paths
                    .iter()
                    .map(|p| secret_pattern_json(p))
                    .collect(),
            ),
        );
        m.insert("optional".into(), Json::Bool(layer.optional));
        m.insert("value".into(), scrubbed.to_json());
        layers_json.push(Json::Object(m));
    }

    let mut out = JsonMap::new();
    out.insert("ok".into(), Json::Bool(true));
    out.insert("value".into(), merged.to_json());
    out.insert("layers".into(), Json::Array(layers_json));
    out.insert(
        "secretPaths".into(),
        Json::Array(
            secret_final
                .iter()
                .map(|s| Json::String(s.clone()))
                .collect(),
        ),
    );
    out.insert(
        "sources".into(),
        Json::Array(meta.iter().map(|l| Json::String(l.name.clone())).collect()),
    );
    Ok(Json::Object(out))
}

fn usize_to_json(n: usize) -> serde_json::Number {
    u64::try_from(n).map_or_else(|_| 0.into(), serde_json::Number::from)
}

fn default_name(kind: &str, index: usize) -> String {
    format!("{kind}-{index}")
}

// ---------------------------------------------------------------------------
// Bounded file reads through the runtime port
// ---------------------------------------------------------------------------

#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml",
    all(feature = "config-keepass", not(target_arch = "wasm32"))
))]
fn vfs_key(path: &str) -> Option<String> {
    let mut segs: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => return None,
            s => segs.push(s),
        }
    }
    Some(format!("/{}", segs.join("/")))
}

/// Reads a source file through the runtime port (virtual map when active,
/// otherwise the host filesystem), enforcing `cap` by metadata before any
/// byte I/O and by a `take(cap + 1)` bound while reading.
#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml",
    all(feature = "config-keepass", not(target_arch = "wasm32"))
))]
fn read_bytes_limited(
    runtime: &ConfigRuntime,
    path: &str,
    cap: usize,
    optional: bool,
) -> Result<Option<Vec<u8>>, SourceError> {
    if let Some(files) = &runtime.files {
        let Some(key) = vfs_key(path) else {
            return Err(SourceError::unavailable());
        };
        let Some(bytes) = files.get(path).or_else(|| files.get(&key)) else {
            return if optional {
                Ok(None)
            } else {
                Err(SourceError::unavailable())
            };
        };
        if bytes.len() > cap {
            return Err(SourceError::invalid());
        }
        return Ok(Some(bytes.clone()));
    }
    let path_buf = PathBuf::from(path);
    match std::fs::metadata(&path_buf) {
        Ok(meta) if meta.file_type().is_file() => {
            if meta.len() > cap as u64 {
                return Err(SourceError::invalid());
            }
        }
        Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(SourceError::unavailable()),
    }
    let mut file = std::fs::File::open(&path_buf).map_err(|_| SourceError::unavailable())?;
    match file.metadata() {
        Ok(meta) if meta.file_type().is_file() => {}
        _ => return Err(SourceError::unavailable()),
    }
    let mut bytes = Vec::new();
    let limit = (cap as u64).saturating_add(1);
    file.by_ref()
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| SourceError::unavailable())?;
    if bytes.len() > cap {
        return Err(SourceError::invalid());
    }
    Ok(Some(bytes))
}

/// Reads a KeePass keyfile into a preallocated zeroizing buffer sized to
/// the bounded length, so the host allocation never grows (and earlier
/// allocations are never left unwiped). `cap` is already
/// `min(maxBytes, 64 KiB)` from the caller.
#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
fn read_key_file_zeroizing(
    runtime: &ConfigRuntime,
    path: &str,
    cap: usize,
) -> Result<zeroize::Zeroizing<Vec<u8>>, SourceError> {
    if let Some(files) = &runtime.files {
        let Some(key) = vfs_key(path) else {
            return Err(SourceError::unavailable());
        };
        let Some(raw) = files.get(path).or_else(|| files.get(&key)) else {
            return Err(SourceError::unavailable());
        };
        if raw.len() > cap {
            return Err(SourceError::invalid());
        }
        let mut bytes = zeroize::Zeroizing::new(vec![0u8; raw.len()]);
        bytes.copy_from_slice(raw);
        return Ok(bytes);
    }
    let path_buf = PathBuf::from(path);
    let meta = std::fs::metadata(&path_buf).map_err(|_| SourceError::unavailable())?;
    if !meta.file_type().is_file() || meta.len() > cap as u64 {
        return Err(if meta.file_type().is_file() {
            SourceError::invalid()
        } else {
            SourceError::unavailable()
        });
    }
    #[allow(clippy::cast_possible_truncation)]
    let size = meta.len() as usize;
    let mut bytes = zeroize::Zeroizing::new(vec![0u8; size]);
    let mut f = std::fs::File::open(&path_buf).map_err(|_| SourceError::unavailable())?;
    std::io::Read::read_exact(&mut f, &mut bytes).map_err(|_| SourceError::unavailable())?;
    // The file must not have grown past the preallocated bound.
    let mut extra = [0u8; 1];
    match f.read(&mut extra) {
        Ok(0) => Ok(bytes),
        _ => Err(SourceError::invalid()),
    }
}

/// Builds a file source that reads bounded bytes through the runtime port
/// and parses them directly in memory — no temporary files, so this works
/// identically on host and `wasm32` targets and never stages secrets to a
/// shared host scratch namespace.
#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml",
    all(feature = "config-keepass", not(target_arch = "wasm32"))
))]
fn bytes_file_source<F>(
    runtime: &ConfigRuntime,
    path: String,
    cap: usize,
    optional: bool,
    parse: F,
) -> Arc<dyn Source>
where
    F: Fn(&[u8]) -> Result<Value, SourceError> + Send + Sync + 'static,
{
    let runtime = runtime.clone();
    Arc::new(move || -> Result<Value, SourceError> {
        let Some(bytes) = read_bytes_limited(&runtime, &path, cap, optional)? else {
            return Ok(Value::Map(BTreeMap::new()));
        };
        parse(&bytes)
    })
}

#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml"
))]
fn utf8_text(bytes: &[u8]) -> Result<String, SourceError> {
    let text = std::str::from_utf8(bytes).map_err(|_| SourceError::invalid())?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text).to_owned())
}

// ---------------------------------------------------------------------------
// In-memory JSON / JSONC parsing (exact i128 integers, duplicate rejection)
// ---------------------------------------------------------------------------

#[cfg(any(feature = "config-json", feature = "config-jsonc"))]
struct JsonParser<'a> {
    input: &'a str,
    b: &'a [u8],
    pos: usize,
    depth: usize,
}

#[cfg(any(feature = "config-json", feature = "config-jsonc"))]
impl<'a> JsonParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            input: text,
            b: text.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }
    fn ws(&mut self) {
        while self.pos < self.b.len() && matches!(self.b[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }
    fn peek(&mut self) -> Result<u8, SourceError> {
        self.ws();
        self.b
            .get(self.pos)
            .copied()
            .ok_or_else(SourceError::invalid)
    }
    fn value(&mut self) -> Result<Value, SourceError> {
        self.depth += 1;
        if self.depth > 128 {
            return Err(SourceError::invalid());
        }
        let result = self.value_inner();
        self.depth -= 1;
        result
    }
    fn value_inner(&mut self) -> Result<Value, SourceError> {
        match self.peek()? {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => Ok(Value::String(self.string()?)),
            b't' => self.literal("true", Value::Bool(true)),
            b'f' => self.literal("false", Value::Bool(false)),
            b'n' => self.literal("null", Value::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(SourceError::invalid()),
        }
    }
    fn literal(&mut self, lit: &str, val: Value) -> Result<Value, SourceError> {
        if self.b[self.pos..].starts_with(lit.as_bytes()) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(SourceError::invalid())
        }
    }
    fn object(&mut self) -> Result<Value, SourceError> {
        self.pos += 1; // {
        let mut map = BTreeMap::new();
        if self.peek()? == b'}' {
            self.pos += 1;
            return Ok(Value::Map(map));
        }
        loop {
            if self.peek()? != b'"' {
                return Err(SourceError::invalid());
            }
            let key = self.string()?;
            if self.peek()? != b':' {
                return Err(SourceError::invalid());
            }
            self.pos += 1;
            let val = self.value()?;
            if map.insert(key, val).is_some() {
                return Err(SourceError::invalid());
            }
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Ok(Value::Map(map));
                }
                _ => return Err(SourceError::invalid()),
            }
        }
    }
    fn array(&mut self) -> Result<Value, SourceError> {
        self.pos += 1; // [
        let mut out = Vec::new();
        if self.peek()? == b']' {
            self.pos += 1;
            return Ok(Value::Array(out));
        }
        loop {
            out.push(self.value()?);
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Ok(Value::Array(out));
                }
                _ => return Err(SourceError::invalid()),
            }
        }
    }
    fn hex4(&mut self) -> Result<u32, SourceError> {
        let mut val: u32 = 0;
        for _ in 0..4 {
            let c = *self.b.get(self.pos).ok_or_else(SourceError::invalid)?;
            self.pos += 1;
            let digit = (c as char).to_digit(16).ok_or_else(SourceError::invalid)?;
            val = val * 16 + digit;
        }
        Ok(val)
    }
    fn string(&mut self) -> Result<String, SourceError> {
        // assumes current byte is the opening quote (after ws)
        self.ws();
        if self.b.get(self.pos).copied() != Some(b'"') {
            return Err(SourceError::invalid());
        }
        self.pos += 1;
        let mut out = String::new();
        // `input` is already validated UTF-8, so scan in chunks between
        // special bytes and slice directly — linear, never revalidating
        // the remaining suffix per character.
        let mut chunk_start = self.pos;
        loop {
            let c = *self.b.get(self.pos).ok_or_else(SourceError::invalid)?;
            match c {
                b'"' => {
                    out.push_str(&self.input[chunk_start..self.pos]);
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    out.push_str(&self.input[chunk_start..self.pos]);
                    self.pos += 1;
                    let e = *self.b.get(self.pos).ok_or_else(SourceError::invalid)?;
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let cp = self.hex4()?;
                            if (0xd800..0xdc00).contains(&cp) {
                                if self.b.get(self.pos..self.pos + 2) == Some(b"\\u") {
                                    self.pos += 2;
                                    let lo = self.hex4()?;
                                    let combined =
                                        0x10000 + ((cp - 0xd800) << 10) + lo.saturating_sub(0xdc00);
                                    out.push(
                                        char::from_u32(combined)
                                            .ok_or_else(SourceError::invalid)?,
                                    );
                                } else {
                                    return Err(SourceError::invalid());
                                }
                            } else if (0xdc00..0xe000).contains(&cp) {
                                return Err(SourceError::invalid());
                            } else {
                                out.push(char::from_u32(cp).ok_or_else(SourceError::invalid)?);
                            }
                        }
                        _ => return Err(SourceError::invalid()),
                    }
                    chunk_start = self.pos;
                }
                0x00..=0x1f => return Err(SourceError::invalid()),
                _ => self.pos += 1,
            }
        }
    }
    fn number(&mut self) -> Result<Value, SourceError> {
        let start = self.pos;
        if self.b.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match self.b.get(self.pos).copied() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(SourceError::invalid()),
        }
        let mut is_float = false;
        if self.b.get(self.pos) == Some(&b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                return Err(SourceError::invalid());
            }
            while matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.b.get(self.pos), Some(b'e') | Some(b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.b.get(self.pos), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if !matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                return Err(SourceError::invalid());
            }
            while matches!(self.b.get(self.pos), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let token =
            std::str::from_utf8(&self.b[start..self.pos]).map_err(|_| SourceError::invalid())?;
        if is_float {
            let f: f64 = token.parse().map_err(|_| SourceError::invalid())?;
            if !f.is_finite() {
                return Err(SourceError::unrepresentable());
            }
            Ok(Value::Float(f))
        } else {
            token
                .parse::<i128>()
                .map(Value::Integer)
                .map_err(|_| SourceError::unrepresentable())
        }
    }
    fn finish(mut self) -> Result<Value, SourceError> {
        let value = self.value()?;
        self.ws();
        if self.pos != self.b.len() {
            return Err(SourceError::invalid());
        }
        Ok(value)
    }
}

#[cfg(feature = "config-json")]
fn parse_json_bytes(bytes: &[u8]) -> Result<Value, SourceError> {
    let text = utf8_text(bytes)?;
    let value = JsonParser::new(&text).finish()?;
    if value.as_map().is_none() {
        return Err(SourceError::invalid());
    }
    Ok(value)
}

#[cfg(feature = "config-jsonc")]
fn strip_jsonc_comments(text: &str) -> Result<String, SourceError> {
    let b = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                out.push(b[i]);
                i += 1;
                while i < b.len() {
                    out.push(b[i]);
                    if b[i] == b'\\' && i + 1 < b.len() {
                        i += 1;
                        out.push(b[i]);
                    } else if b[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                out.push(b' ');
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                let mut closed = false;
                while i + 1 < b.len() {
                    if b[i] == b'*' && b[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    if b[i] == b'\n' {
                        out.push(b'\n');
                    }
                    i += 1;
                }
                if !closed {
                    return Err(SourceError::invalid());
                }
                out.push(b' ');
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| SourceError::invalid())
}

#[cfg(feature = "config-jsonc")]
fn parse_jsonc_bytes(bytes: &[u8]) -> Result<Value, SourceError> {
    let text = utf8_text(bytes)?;
    let stripped = strip_jsonc_comments(&text)?;
    let value = JsonParser::new(&stripped).finish()?;
    if value.as_map().is_none() {
        return Err(SourceError::invalid());
    }
    Ok(value)
}

// ---------------------------------------------------------------------------
// In-memory TOML / YAML parsing
// ---------------------------------------------------------------------------

#[cfg(feature = "config-toml")]
fn toml_to_value(v: &toml::Value) -> Result<Value, SourceError> {
    Ok(match v {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => Value::Integer(i128::from(*i)),
        toml::Value::Float(f) => {
            if !f.is_finite() {
                return Err(SourceError::unrepresentable());
            }
            Value::Float(*f)
        }
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(d) => Value::DateTime(neotales_config::DateTime::new(d.to_string())),
        toml::Value::Array(a) => {
            let mut out = Vec::with_capacity(a.len());
            for item in a {
                out.push(toml_to_value(item)?);
            }
            Value::Array(out)
        }
        toml::Value::Table(t) => {
            let mut out = BTreeMap::new();
            for (k, val) in t {
                out.insert(k.clone(), toml_to_value(val)?);
            }
            Value::Map(out)
        }
    })
}

#[cfg(feature = "config-toml")]
fn parse_toml_bytes(bytes: &[u8]) -> Result<Value, SourceError> {
    let text = utf8_text(bytes)?;
    let parsed: toml::Value = text
        .parse::<toml::Table>()
        .map(toml::Value::Table)
        .map_err(|_| SourceError::invalid())?;
    toml_to_value(&parsed)
}

#[cfg(feature = "config-yaml")]
fn yaml_integer_literal(text: &str) -> Option<Result<i128, ()>> {
    if let Some(digits) = text.strip_prefix("0x") {
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        return Some(i128::from_str_radix(digits, 16).map_err(|_| ()));
    }
    if let Some(digits) = text.strip_prefix("0o") {
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        if !digits.bytes().all(|byte| matches!(byte, b'0'..=b'7')) {
            return None;
        }
        return Some(i128::from_str_radix(digits, 8).map_err(|_| ()));
    }
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(text.parse::<i128>().map_err(|_| ()))
}

#[cfg(feature = "config-yaml")]
fn yaml_scalar_to_value(s: &saphyr::Scalar<'_>) -> Result<Value, SourceError> {
    Ok(match s {
        saphyr::Scalar::Null => Value::Null,
        saphyr::Scalar::Boolean(b) => Value::Bool(*b),
        saphyr::Scalar::Integer(i) => Value::Integer(i128::from(*i)),
        saphyr::Scalar::FloatingPoint(f) => {
            let v = f.into_inner();
            if !v.is_finite() {
                return Err(SourceError::unrepresentable());
            }
            Value::Float(v)
        }
        saphyr::Scalar::String(v) => Value::String(v.clone().into_owned()),
    })
}

#[cfg(feature = "config-yaml")]
fn yaml_to_value(node: &saphyr::Yaml<'_>) -> Result<Value, SourceError> {
    match node {
        saphyr::Yaml::Value(scalar) => yaml_scalar_to_value(scalar),
        saphyr::Yaml::Representation(text, style, tag) => {
            if *style != saphyr::ScalarStyle::Plain {
                return Ok(Value::String(text.clone().into_owned()));
            }
            if let Some(parsed) = yaml_integer_literal(text) {
                return parsed
                    .map(Value::Integer)
                    .map_err(|_| SourceError::unrepresentable());
            }
            let cow = std::borrow::Cow::Borrowed(text.as_ref());
            match saphyr::Scalar::parse_from_cow_and_metadata(cow, *style, tag.as_ref()) {
                Some(scalar) => yaml_scalar_to_value(&scalar),
                None => Err(SourceError::invalid()),
            }
        }
        saphyr::Yaml::Sequence(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(yaml_to_value(item)?);
            }
            Ok(Value::Array(out))
        }
        saphyr::Yaml::Mapping(map) => {
            let mut out = BTreeMap::new();
            for (k, v) in map {
                let converted = yaml_to_value(k)?;
                let Value::String(key) = &converted else {
                    return Err(SourceError::invalid());
                };
                let key = key.clone();
                if out.insert(key, yaml_to_value(v)?).is_some() {
                    return Err(SourceError::invalid());
                }
            }
            Ok(Value::Map(out))
        }
        saphyr::Yaml::Tagged(_, inner) => yaml_to_value(inner),
        saphyr::Yaml::Alias(_) | saphyr::Yaml::BadValue => Err(SourceError::invalid()),
    }
}

#[cfg(feature = "config-yaml")]
fn parse_yaml_bytes(bytes: &[u8]) -> Result<Value, SourceError> {
    use saphyr::LoadableYamlNode as _;
    let text = utf8_text(bytes)?;
    let mut docs = saphyr::Yaml::load_from_str(&text).map_err(|_| SourceError::invalid())?;
    if docs.len() != 1 {
        return Err(SourceError::invalid());
    }
    let value = yaml_to_value(&docs.pop().ok_or_else(SourceError::invalid)?)?;
    if value.as_map().is_none() {
        return Err(SourceError::invalid());
    }
    Ok(value)
}

// ---------------------------------------------------------------------------
// In-memory dotenv parsing
// ---------------------------------------------------------------------------

#[cfg(feature = "config-dotenv")]
fn dotenv_insert(
    root: &mut BTreeMap<String, Value>,
    components: &[String],
    value: Value,
) -> Result<(), SourceError> {
    let Some((last, parents)) = components.split_last() else {
        return Err(SourceError::invalid());
    };
    let mut current = root;
    for component in parents {
        if matches!(current.get(component), Some(Value::Map(_))) {
            if let Some(Value::Map(map)) = current.get_mut(component) {
                current = map;
                continue;
            }
            return Err(SourceError::invalid());
        }
        if current.get(component).is_some() {
            return Err(SourceError::invalid());
        }
        let Value::Map(map) = current
            .entry(component.clone())
            .or_insert(Value::Map(BTreeMap::new()))
        else {
            return Err(SourceError::invalid());
        };
        current = map;
    }
    match current.get_mut(last) {
        Some(Value::Map(_)) => Err(SourceError::invalid()),
        Some(leaf) => {
            *leaf = value;
            Ok(())
        }
        None => {
            current.insert(last.clone(), value);
            Ok(())
        }
    }
}

#[cfg(feature = "config-dotenv")]
#[allow(clippy::too_many_arguments)]
fn parse_dotenv_bytes(
    bytes: &[u8],
    cap: usize,
    prefix: &Option<String>,
    separator: &Option<String>,
    flat: bool,
    interpolate: bool,
    env_pairs: &Option<BTreeMap<String, String>>,
) -> Result<Value, SourceError> {
    use std::cell::RefCell;
    if separator.as_deref() == Some("") {
        return Err(SourceError::invalid());
    }
    let text = utf8_text(bytes)?;
    let document = neotales_dotenv::parse(&text);
    if document.first_invalid().is_some() {
        return Err(SourceError::invalid());
    }
    let scope: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::new());
    let mut root = BTreeMap::new();
    let mut expanded_total: usize = 0;
    let prefix_str = prefix.as_deref().unwrap_or("");
    for assignment in document.assignments() {
        let key = assignment.key();
        if key.is_empty() {
            return Err(SourceError::invalid());
        }
        let decoded = assignment.value();
        let expands = interpolate
            && matches!(
                assignment.quote(),
                neotales_dotenv::QuoteStyle::Unquoted | neotales_dotenv::QuoteStyle::Double
            );
        let value = if expands {
            let scope_ref = &scope;
            let env_ref = env_pairs;
            let mut options = neotales_env::ExpandOptions::new()
                .with_max_input_bytes(cap)
                .with_max_output_bytes(cap)
                .with_max_depth(16)
                .with_get(move |name: &str| {
                    if let Some(v) = scope_ref.borrow().get(name) {
                        return Some(v.clone());
                    }
                    match env_ref {
                        Some(pairs) => pairs.get(name).cloned(),
                        None => neotales_env::process::get_var(name),
                    }
                })
                .with_set(move |name: &str, val: &str| {
                    scope_ref
                        .borrow_mut()
                        .insert(name.to_owned(), val.to_owned());
                    Ok(())
                });
            let expanded = options
                .expand(decoded)
                .map_err(|_| SourceError::invalid())?;
            expanded_total = expanded_total
                .checked_add(expanded.len())
                .filter(|total| *total <= cap)
                .ok_or_else(SourceError::invalid)?;
            expanded
        } else {
            decoded.to_owned()
        };
        scope.borrow_mut().insert(key.to_owned(), value.clone());
        let Some(rest) = key.strip_prefix(prefix_str) else {
            continue;
        };
        if rest.is_empty() {
            return Err(SourceError::invalid());
        }
        let components: Vec<String> = if flat {
            vec![rest.to_owned()]
        } else {
            let sep = separator.as_deref().unwrap_or(".");
            let mut comps = Vec::new();
            for component in rest.split(sep) {
                if component.is_empty() {
                    return Err(SourceError::invalid());
                }
                comps.push(component.to_owned());
            }
            comps
        };
        dotenv_insert(&mut root, &components, Value::String(value))?;
    }
    Ok(Value::Map(root))
}

#[allow(clippy::too_many_lines)]
fn build_source(
    kind: &str,
    desc: &JsonMap<String, Json>,
    name: &str,
    optional: bool,
    runtime: &ConfigRuntime,
) -> CoreResult<Arc<dyn Source>> {
    match kind {
        "map" => {
            let v = map_data_to_value(desc, name)?;
            if !matches!(v, Value::Map(_)) {
                return Err(ConfigCoreError::with_source(
                    "VAEL_CONFIG_INVALID_OPTION",
                    format!("source '{name}': map data must be an object"),
                    name,
                ));
            }
            Ok(Arc::new(move || Ok(v.clone())))
        }
        "env" => {
            #[cfg(feature = "config-env")]
            {
                let _ = optional;
                // Explicit `vars` win; otherwise the runtime's isolated
                // store when present; otherwise the host process. An
                // explicit empty allowlist denies every variable.
                let explicit = opt_pairs(desc, "vars")?;
                let allow = match (desc.contains_key("allow"), desc.contains_key("allowlist")) {
                    (true, true) => {
                        let a = opt_strs_strict(desc, "allow")?.unwrap_or_default();
                        let b = opt_strs_strict(desc, "allowlist")?.unwrap_or_default();
                        if a != b {
                            return Err(invalid("env allow and allowlist disagree"));
                        }
                        Some(a)
                    }
                    (true, false) => opt_strs_strict(desc, "allow")?,
                    (false, true) => opt_strs_strict(desc, "allowlist")?,
                    (false, false) => None,
                };
                let base: Vec<(String, String)> = if let Some(vars) = explicit {
                    vars
                } else if let Some(isolated) = &runtime.env {
                    isolated.clone()
                } else {
                    std::env::vars_os()
                        .map(|(k, v)| {
                            (
                                k.to_string_lossy().into_owned(),
                                v.to_string_lossy().into_owned(),
                            )
                        })
                        .collect()
                };
                let filtered: Vec<(String, String)> = match &allow {
                    Some(list) => base
                        .into_iter()
                        .filter(|(k, _)| list.iter().any(|a| a == k))
                        .collect(),
                    None => base,
                };
                let mut src = neotales_config::Environment::from_pairs(filtered);
                if let Some(p) = opt_str(desc, "prefix")?.filter(|s| !s.is_empty()) {
                    src = src.prefix(p);
                }
                if let Some(s) = opt_str(desc, "separator")? {
                    src = src.separator(s);
                }
                if opt_bool(desc, "flat")?.unwrap_or(false) {
                    src = src.flat();
                }
                match opt_str(desc, "case")?.as_deref() {
                    Some("lower") => src = src.case(neotales_config::Case::Lower),
                    Some("upper") => src = src.case(neotales_config::Case::Upper),
                    Some("preserve") | None => {}
                    Some(_) => {
                        return Err(invalid("env case must be preserve, lower, or upper"));
                    }
                }
                Ok(Arc::new(src))
            }
            #[cfg(not(feature = "config-env"))]
            {
                let _ = (desc, optional, runtime);
                Err(disabled("env"))
            }
        }
        "dotenv" => {
            #[cfg(feature = "config-dotenv")]
            {
                let path = opt_str(desc, "path")?
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| invalid("dotenvFile requires path"))?;
                let cap = max_bytes(desc, name)?;
                // Interpolation flag: `interpolate:false` and
                // `noInterpolate:true` both disable; conflicting explicit
                // flags are rejected, never silently ignored.
                let interpolate = opt_bool_strict(desc, "interpolate")?;
                let no_interpolate = opt_bool_strict(desc, "noInterpolate")?;
                if matches!(
                    (interpolate, no_interpolate),
                    (Some(true), Some(true)) | (Some(false), Some(false))
                ) {
                    return Err(invalid("dotenvFile interpolate and noInterpolate conflict"));
                }
                let enabled = !(interpolate == Some(false) || no_interpolate == Some(true));
                // Interpolation environment: explicit env/vars win;
                // otherwise the runtime's isolated store when present
                // (never the host process); otherwise the upstream
                // process default.
                let env_pairs = match (opt_pairs(desc, "env")?, opt_pairs(desc, "vars")?) {
                    (Some(a), Some(b)) => {
                        if a != b {
                            return Err(invalid("dotenvFile env and vars disagree"));
                        }
                        Some(a)
                    }
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => runtime.env.clone(),
                };
                let prefix = opt_str(desc, "prefix")?;
                let separator = opt_str(desc, "separator")?;
                let flat = opt_bool(desc, "flat")?.unwrap_or(false);
                // In VFS/isolation mode an absent explicit env means an
                // authoritative empty store, never the host process.
                let env_map: Option<BTreeMap<String, String>> = match env_pairs {
                    Some(pairs) => Some(pairs.into_iter().collect()),
                    None => {
                        if runtime.files.is_some() {
                            Some(BTreeMap::new())
                        } else {
                            None
                        }
                    }
                };
                Ok(bytes_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    move |bytes: &[u8]| {
                        parse_dotenv_bytes(bytes, cap, &prefix, &separator, flat, enabled, &env_map)
                    },
                ))
            }
            #[cfg(not(feature = "config-dotenv"))]
            {
                let _ = (desc, optional, runtime);
                Err(disabled("dotenv"))
            }
        }
        "json" | "jsonc" | "toml" | "yaml" => {
            build_file_source(kind, desc, name, optional, runtime)
        }
        "keepass" => build_keepass_source(desc, name, optional, runtime),
        other => Err(invalid(&format!("unknown source kind '{other}'"))),
    }
}

#[allow(clippy::too_many_lines)]
fn build_file_source(
    kind: &str,
    desc: &JsonMap<String, Json>,
    name: &str,
    optional: bool,
    runtime: &ConfigRuntime,
) -> CoreResult<Arc<dyn Source>> {
    let path = opt_str(desc, "path")?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("file source requires path"))?;
    let cap = max_bytes(desc, name)?;
    match kind {
        "json" => {
            #[cfg(feature = "config-json")]
            {
                Ok(bytes_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    parse_json_bytes,
                ))
            }
            #[cfg(not(feature = "config-json"))]
            {
                let _ = (cap, &path, optional, runtime);
                Err(disabled("json"))
            }
        }
        "jsonc" => {
            #[cfg(feature = "config-jsonc")]
            {
                Ok(bytes_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    parse_jsonc_bytes,
                ))
            }
            #[cfg(not(feature = "config-jsonc"))]
            {
                let _ = (cap, &path, optional, runtime);
                Err(disabled("jsonc"))
            }
        }
        "toml" => {
            #[cfg(feature = "config-toml")]
            {
                Ok(bytes_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    parse_toml_bytes,
                ))
            }
            #[cfg(not(feature = "config-toml"))]
            {
                let _ = (cap, &path, optional, runtime);
                Err(disabled("toml"))
            }
        }
        "yaml" => {
            #[cfg(feature = "config-yaml")]
            {
                Ok(bytes_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    parse_yaml_bytes,
                ))
            }
            #[cfg(not(feature = "config-yaml"))]
            {
                let _ = (cap, &path, optional, runtime);
                Err(disabled("yaml"))
            }
        }
        _ => unreachable!(),
    }
}

/// KeePass credentials captured for the factory. The password is held in a
/// `Zeroizing<String>`; the keyfile is read (zeroizing) per load.
#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
struct KeepassCreds {
    password: Option<zeroize::Zeroizing<String>>,
    key_file: Option<String>,
    key_cap: usize,
    runtime: ConfigRuntime,
}

/// Private scratch file for VFS-mode KeePass vaults (the upstream source
/// accepts only a path). Created exclusively with owner-only permissions;
/// on drop — on every exit path, including validation errors — the file
/// is overwritten with zeros and removed.
#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
struct StagedVaultGuard {
    path: PathBuf,
    len: usize,
    file: Option<std::fs::File>,
}

#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
static VAULT_STAGE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
impl StagedVaultGuard {
    fn create(bytes: &[u8]) -> Result<Self, SourceError> {
        use std::io::Write as _;
        use std::sync::atomic::Ordering;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = VAULT_STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("vael-config-kp-{}-{nanos}-{seq}.kdbx", std::process::id());
        let path = std::env::temp_dir().join(name);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let file = opts.open(&path).map_err(|_| SourceError::unavailable())?;
        // Arm the RAII guard immediately, holding the open handle, so a
        // partial write/flush failure still zeroes & deletes via that
        // handle (never reopening by pathname) when this guard drops.
        let mut guard = Self {
            path,
            len: bytes.len(),
            file: Some(file),
        };
        {
            let file = guard
                .file
                .as_mut()
                .expect("staged vault guard holds its file handle");
            file.write_all(bytes)
                .map_err(|_| SourceError::unavailable())?;
            file.flush().map_err(|_| SourceError::unavailable())?;
        }
        Ok(guard)
    }
}

#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
impl Drop for StagedVaultGuard {
    fn drop(&mut self) {
        use std::io::{Seek as _, Write as _};
        if let Some(mut f) = self.file.take()
            && self.len > 0
        {
            let _ = f.seek(std::io::SeekFrom::Start(0));
            let zeros = vec![0u8; self.len];
            let _ = f.write_all(&zeros);
            let _ = f.flush();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
fn keepass_credentials(
    creds: &KeepassCreds,
) -> Result<neotales_keepass::KdbxCredentials, SourceError> {
    use neotales_keepass::{KdbxCredentials, KdbxKeyFile};
    match (&creds.password, &creds.key_file) {
        (Some(pw), Some(kf)) => {
            let bytes = read_key_file_zeroizing(&creds.runtime, kf, creds.key_cap)?;
            let parsed =
                KdbxKeyFile::parse(bytes.as_slice()).map_err(|_| SourceError::invalid())?;
            KdbxCredentials::from_parts(Some(pw.as_bytes()), vec![Box::new(parsed)])
                .map_err(|_| SourceError::invalid())
        }
        (Some(pw), None) => {
            KdbxCredentials::password(pw.as_bytes()).map_err(|_| SourceError::invalid())
        }
        (None, Some(kf)) => {
            let bytes = read_key_file_zeroizing(&creds.runtime, kf, creds.key_cap)?;
            let parsed =
                KdbxKeyFile::parse(bytes.as_slice()).map_err(|_| SourceError::invalid())?;
            KdbxCredentials::from_parts(None, vec![Box::new(parsed)])
                .map_err(|_| SourceError::invalid())
        }
        (None, None) => Err(SourceError::invalid()),
    }
}

fn build_keepass_source(
    desc: &JsonMap<String, Json>,
    name: &str,
    optional: bool,
    runtime: &ConfigRuntime,
) -> CoreResult<Arc<dyn Source>> {
    #[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
    {
        use neotales_config_keepass::{KeePassFile, Mapping};
        use neotales_keepass::KdbxReadLimits;
        let path = opt_str(desc, "path")?
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("keepassFile requires path"))?;
        let cap = max_bytes(desc, name)?;
        let _ = opt_bool(desc, "secret")?;
        let password: Option<zeroize::Zeroizing<String>> =
            opt_str(desc, "password")?.map(zeroize::Zeroizing::new);
        let key_file: Option<String> =
            match (opt_str(desc, "keyFile")?, opt_str(desc, "keyFilePath")?) {
                (Some(a), Some(b)) => {
                    if a != b {
                        return Err(invalid("keepassFile keyFile and keyFilePath disagree"));
                    }
                    Some(a)
                }
                (a, b) => a.or(b),
            };
        let mappings_raw: Vec<(String, String, String)> = match desc.get("mappings") {
            None | Some(Json::Null) => Vec::new(),
            Some(Json::Array(a)) => {
                let mut out = Vec::with_capacity(a.len());
                for m in a {
                    let Some(o) = m.as_object() else {
                        return Err(invalid("keepassFile mappings entries must be objects"));
                    };
                    let (Some(u), Some(f), Some(p)) = (
                        opt_str(o, "entryUuid")?,
                        opt_str(o, "field")?,
                        opt_str(o, "path")?,
                    ) else {
                        return Err(invalid(
                            "keepassFile mapping requires entryUuid, field, and path strings",
                        ));
                    };
                    out.push((u, f, p));
                }
                out
            }
            Some(_) => return Err(invalid("keepassFile mappings must be an array")),
        };

        let creds = Arc::new(KeepassCreds {
            password,
            key_file,
            key_cap: cap.min(64 * 1024),
            runtime: runtime.clone(),
        });
        let root_group = opt_str(desc, "rootGroup")?;
        let include_recycle_bin = opt_bool(desc, "includeRecycleBin")?.unwrap_or(false);
        let include_fields = opt_bool(desc, "includeFields")?.unwrap_or(false);
        let allow_fields = opt_strs(desc, "allowFields")?.unwrap_or_default();
        let include_paths = opt_strs(desc, "includePaths")?.unwrap_or_default();
        let runtime_for_load = runtime.clone();
        let vault_path = path.clone();
        Ok(Arc::new(move || -> Result<Value, SourceError> {
            let mut limits = KdbxReadLimits::default();
            #[allow(clippy::cast_possible_truncation)]
            let cap_u64 = cap as u64;
            limits.max_input_bytes = limits.max_input_bytes.min(cap_u64);
            // VFS mode: the upstream source accepts only a path, so stage
            // the bounded bytes into a private RAII-guarded scratch file
            // (zeroized and removed on every exit). Host mode: open the
            // vault path directly, no staging at all.
            let mut guard: Option<StagedVaultGuard> = None;
            let open_path: PathBuf = if runtime_for_load.files.is_some() {
                let Some(bytes) =
                    read_bytes_limited(&runtime_for_load, &vault_path, cap, optional)?
                else {
                    return Ok(Value::Map(BTreeMap::new()));
                };
                let staged = StagedVaultGuard::create(&bytes)?;
                let path = staged.path.clone();
                guard = Some(staged);
                path
            } else {
                if optional
                    && matches!(
                        std::fs::metadata(&vault_path),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound
                    )
                {
                    return Ok(Value::Map(BTreeMap::new()));
                }
                PathBuf::from(&vault_path)
            };
            let result = (|| {
                let factory_creds = Arc::clone(&creds);
                let mut src = KeePassFile::new(open_path.clone(), limits, move || {
                    keepass_credentials(&factory_creds)
                })
                .optional(false);
                if mappings_raw.is_empty() {
                    src = src.tree();
                    if let Some(rg) = &root_group {
                        src = src.root_group(rg.clone());
                    }
                    if include_recycle_bin {
                        src = src.include_recycle_bin(true);
                    }
                    if include_fields {
                        src = src.include_fields(true);
                    }
                    for f in &allow_fields {
                        src = src.allow_field(f.clone());
                    }
                    for p in &include_paths {
                        src = src.include_path(p.clone());
                    }
                } else {
                    for (uuid_text, field, target) in &mappings_raw {
                        let uuid =
                            parse_keepass_uuid(uuid_text).map_err(|_| SourceError::invalid())?;
                        src = src.mapping(Mapping::new(uuid, field.clone(), target.clone()));
                    }
                }
                src.load()
            })();
            drop(guard);
            result
        }))
    }
    #[cfg(not(all(feature = "config-keepass", not(target_arch = "wasm32"))))]
    {
        let _ = (desc, name, optional, runtime);
        Err(disabled("keepass"))
    }
}

#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
fn parse_keepass_uuid(text: &str) -> Result<neotales_keepass::KdbxUuid, ()> {
    // Hex (dashed or not) then KeePass base64.
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let mut bytes = [0u8; 16];
        for i in 0..16 {
            bytes[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| ())?;
        }
        return Ok(neotales_keepass::KdbxUuid::from_bytes(bytes));
    }
    neotales_keepass::KdbxUuid::from_base64(text).map_err(|_| ())
}

/// Entry point returning the JS envelope JSON string (host runtime).
#[must_use]
pub fn load_envelope(input: &str) -> String {
    load_envelope_with_runtime(input, &ConfigRuntime::process())
}

/// Entry point returning the JS envelope JSON string for an explicit
/// runtime isolation port.
#[must_use]
pub fn load_envelope_with_runtime(input: &str, runtime: &ConfigRuntime) -> String {
    match load_from_json_with_runtime(input, runtime) {
        Ok(v) => serde_json::to_string(&v).unwrap_or_else(|_| "{\"ok\":false,\"code\":\"VAEL_CONFIG_PROVIDER_ERROR\",\"message\":\"encode failed\"}".into()),
        Err(e) => serde_json::to_string(&e.to_json()).unwrap_or_else(|_| "{\"ok\":false}".into()),
    }
}

/// Decodes one structured node from an envelope (test helper).
#[cfg(test)]
fn node_value(v: &Json) -> &Json {
    &v["value"]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_at<'a>(root: &'a Json, segs: &[&str]) -> Option<&'a Json> {
        let mut cur = root;
        for seg in segs {
            let entries = cur["value"].as_array()?;
            let mut next = None;
            for pair in entries {
                let pair = pair.as_array()?;
                if pair[0].as_str() == Some(*seg) {
                    next = Some(&pair[1]);
                    break;
                }
            }
            cur = next?;
        }
        Some(cur)
    }

    #[test]
    fn map_merge_precedence() {
        let req = r#"{"sources":[{"kind":"map","name":"a","data":{"x":1,"n":{"a":1}}},{"kind":"map","name":"b","data":{"x":2,"n":{"b":2}}}]}"#;
        let out = load_from_json(req).expect("loads");
        assert_eq!(out["ok"], Json::Bool(true));
        assert_eq!(
            node_value(node_at(&out["value"], &["x"]).unwrap()).clone(),
            Json::String("2".into())
        );
        assert_eq!(
            node_value(node_at(&out["value"], &["n", "a"]).unwrap()).clone(),
            Json::String("1".into())
        );
        assert_eq!(
            node_value(node_at(&out["value"], &["n", "b"]).unwrap()).clone(),
            Json::String("2".into())
        );
        assert_eq!(
            node_at(&out["value"], &["n", "b"]).unwrap()["origin"],
            Json::String("b".into())
        );
        assert_eq!(out["sources"][0], Json::String("a".into()));
    }

    #[test]
    fn proto_key_rejected() {
        let req = r#"{"sources":[{"kind":"map","name":"a","data":{"__proto__":{"p":1}}]}]}"#;
        let e = load_from_json(req).expect_err("pollution rejected");
        assert_eq!(e.code, "VAEL_CONFIG_INVALID_OPTION");
    }

    #[test]
    fn secret_layer_scrubbed() {
        let req = r#"{"sources":[{"kind":"map","name":"a","secretPaths":["pw"],"data":{"pw":"hunter2","u":"bob"}}]}"#;
        let out = load_from_json(req).expect("loads");
        assert_eq!(out["secretPaths"][0], Json::String("pw".into()));
        let layer0 = &out["layers"][0]["value"];
        let pw = node_at(layer0, &["pw"]).expect("pw node");
        assert_eq!(pw["secret"], Json::Bool(true));
        assert_eq!(node_value(pw).clone(), Json::String("[REDACTED]".into()));
        let u = node_at(layer0, &["u"]).expect("u node");
        assert_eq!(node_value(u).clone(), Json::String("bob".into()));
    }

    #[test]
    fn secret_array_elements_carry_secret_flag() {
        let req = r#"{"sources":[{"kind":"map","name":"a","secretPaths":["tokens"],"data":{"tokens":[{"password":"TOPSECRET"}]}}]}"#;
        let out = load_from_json(req).expect("loads");
        let tokens = node_at(&out["value"], &["tokens"]).expect("tokens node");
        assert_eq!(tokens["secret"], Json::Bool(true));
        let items = tokens["value"].as_array().expect("array items");
        let elem = &items[0];
        assert_eq!(elem["secret"], Json::Bool(true));
        let pw = node_at(elem, &["password"]).expect("password node");
        assert_eq!(pw["secret"], Json::Bool(true));
    }

    #[test]
    fn big_int_encoded_losslessly() {
        let req = r#"{"sources":[{"kind":"map","name":"a","data":{"n":9007199254740993}}]}"#;
        let out = load_from_json(req).expect("loads");
        let n = node_at(&out["value"], &["n"]).expect("n node");
        assert_eq!(
            node_value(n).clone(),
            Json::String("9007199254740993".into())
        );
    }

    #[test]
    fn strict_secret_option_rejected() {
        let req = r#"{"sources":[{"kind":"map","name":"a","secret":"false","data":{"x":1}}]}"#;
        let e = load_from_json(req).expect_err("string secret rejected");
        assert_eq!(e.code, "VAEL_CONFIG_INVALID_OPTION");
    }

    #[test]
    fn empty_allow_denies_all() {
        let req = r#"{"sources":[{"kind":"env","name":"e","vars":{"A":"1"},"allow":[]}]}"#;
        #[cfg(feature = "config-env")]
        {
            let out = load_from_json(req).expect("loads");
            assert!(node_at(&out["value"], &["A"]).is_none());
        }
        #[cfg(not(feature = "config-env"))]
        let _ = req;
    }

    #[test]
    fn isolated_env_never_reads_process() {
        #[cfg(feature = "config-env")]
        {
            let runtime = ConfigRuntime::with_env(vec![("ONLY_ISO".into(), "iso".into())]);
            let req = r#"{"sources":[{"kind":"env","name":"e"}]}"#;
            let out = load_from_json_with_runtime(req, &runtime).expect("loads");
            // PATH exists in virtually every host process environment; an
            // isolated store that lacks it must not fall back to the host.
            assert!(node_at(&out["value"], &["PATH"]).is_none());
            let iso = node_at(&out["value"], &["ONLY_ISO"]).expect("iso node");
            assert_eq!(node_value(iso).clone(), Json::String("iso".into()));
        }
    }

    #[test]
    fn vfs_mode_reads_virtual_and_rejects_host_escape() {
        #[cfg(feature = "config-json")]
        {
            let mut files = BTreeMap::new();
            files.insert("/cfg/app.json".into(), br#"{"from":"vfs"}"#.to_vec());
            let runtime = ConfigRuntime::with_files(files);
            let req = r#"{"sources":[{"kind":"json","name":"j","path":"/cfg/app.json"}]}"#;
            let out = load_from_json_with_runtime(req, &runtime).expect("loads");
            let f = node_at(&out["value"], &["from"]).expect("from node");
            assert_eq!(node_value(f).clone(), Json::String("vfs".into()));
            // A host path that exists on disk must not leak through VFS mode.
            let host = std::env::temp_dir().join(format!(
                "vael-config-host-escape-{}.json",
                std::process::id()
            ));
            std::fs::write(&host, r#"{"from":"host"}"#).expect("write host file");
            let req2 = format!(
                r#"{{"sources":[{{"kind":"json","name":"j","path":"{}"}}]}}"#,
                host.display().to_string().replace('\\', "\\\\")
            );
            let e = load_from_json_with_runtime(&req2, &runtime).expect_err("host escape rejected");
            assert_eq!(e.code, "VAEL_CONFIG_NOT_FOUND");
            let _ = std::fs::remove_file(&host);
        }
    }

    #[test]
    fn shadowed_path_origin_follows_merged_tree() {
        let req = r#"{"sources":[{"kind":"map","name":"low","data":{"a":{"b":"old"}}},{"kind":"map","name":"high","data":{"a":3}}]}"#;
        let out = load_from_json(req).expect("loads");
        assert!(node_at(&out["value"], &["a", "b"]).is_none());
        let a = node_at(&out["value"], &["a"]).expect("a node");
        assert_eq!(a["origin"], Json::String("high".into()));
        let req2 = r#"{"sources":[{"kind":"map","name":"low","data":{"a":3}},{"kind":"map","name":"high","data":{"a":{"b":"new"}}}]}"#;
        let out2 = load_from_json(req2).expect("loads");
        let b = node_at(&out2["value"], &["a", "b"]).expect("b node");
        assert_eq!(b["origin"], Json::String("high".into()));
    }

    #[cfg(feature = "config-json")]
    #[test]
    fn json_file_and_optional() {
        let dir = std::env::temp_dir();
        let p = dir.join(format!("vael-config-test-{}.json", std::process::id()));
        std::fs::write(&p, "{\"a\":[1,2]}").expect("write");
        let req = format!(
            r#"{{"sources":[{{"kind":"json","name":"j","path":"{}"}}]}}"#,
            p.display().to_string().replace('\\', "\\\\")
        );
        let out = load_from_json(&req).expect("loads");
        let a = node_at(&out["value"], &["a"]).expect("a node");
        assert_eq!(a["value"][1]["value"].clone(), Json::String("2".into()));
        let _ = std::fs::remove_file(&p);
        let req2 = r#"{"sources":[{"kind":"json","name":"j","path":"/nonexistent-vael-config/x.json","optional":true}]}"#;
        assert!(load_from_json(req2).is_ok());
        let req3 =
            r#"{"sources":[{"kind":"json","name":"j","path":"/nonexistent-vael-config/x.json"}]}"#;
        let e = load_from_json(req3).expect_err("required missing");
        assert_eq!(e.code, "VAEL_CONFIG_NOT_FOUND");
    }

    #[cfg(feature = "config-yaml")]
    #[test]
    fn yaml_dangerous_key_rejected() {
        let dir = std::env::temp_dir();
        let p = dir.join(format!("vael-config-yaml-{}.yaml", std::process::id()));
        std::fs::write(&p, "__proto__:\n  polluted: true\n").expect("write");
        let req = format!(
            r#"{{"sources":[{{"kind":"yaml","name":"y","path":"{}"}}]}}"#,
            p.display().to_string().replace('\\', "\\\\")
        );
        let e = load_from_json(&req).expect_err("yaml proto rejected");
        assert_eq!(e.code, "VAEL_CONFIG_PARSE_ERROR");
        let _ = std::fs::remove_file(&p);
    }

    #[cfg(feature = "config-env")]
    #[test]
    fn env_prefix_separator() {
        let req = r#"{"sources":[{"kind":"env","name":"e","prefix":"APP_","separator":"__","case":"lower","vars":{"APP_HTTP__PORT":"8080","OTHER":"x"}}]}"#;
        let out = load_from_json(req).expect("loads");
        let port = node_at(&out["value"], &["http", "port"]).expect("port node");
        assert_eq!(node_value(port).clone(), Json::String("8080".into()));
    }

    #[test]
    fn node_encoding_has_no_bigint_collision() {
        // Explicit typed node encoding: a literal {"$vael_i128": "42"} map
        // stays a map, while an explicit int node decodes as an integer.
        let req = r#"{"sources":[{"kind":"map","name":"a","typedData":{"kind":"map","value":[["$vael_i128",{"kind":"string","value":"42"}],["n",{"kind":"int","value":"42"}]]}}]}"#;
        let out = load_from_json(req).expect("loads");
        let lit = node_at(&out["value"], &["$vael_i128"]).expect("literal node");
        assert_eq!(lit["kind"], Json::String("string".into()));
        assert_eq!(node_value(lit).clone(), Json::String("42".into()));
        let n = node_at(&out["value"], &["n"]).expect("int node");
        assert_eq!(n["kind"], Json::String("int".into()));
        // Out-of-range integer nodes are rejected, never silently retyped.
        let req2 = r#"{"sources":[{"kind":"map","name":"a","typedData":{"kind":"map","value":[["n",{"kind":"int","value":"999999999999999999999999999999999999999999"}]]}}]}"#;
        let e = load_from_json(req2).expect_err("out of range rejected");
        assert_eq!(e.code, "VAEL_CONFIG_INVALID_OPTION");
    }

    #[test]
    fn plain_data_kind_value_is_not_a_typed_node() {
        // Direct Rust callers: `{kind, value}` under `data` is an ordinary
        // map with those literal keys — never node decoding.
        let req = r#"{"sources":[{"kind":"map","name":"a","data":{"kind":"x","value":"y"}}]}"#;
        let out = load_from_json(req).expect("loads as plain map");
        let kind_node = node_at(&out["value"], &["kind"]).expect("kind key");
        assert_eq!(node_value(kind_node).clone(), Json::String("x".into()));
        let value_node = node_at(&out["value"], &["value"]).expect("value key");
        assert_eq!(node_value(value_node).clone(), Json::String("y".into()));
        // Even a shape that exactly matches a node stays a plain map.
        let req2 =
            r#"{"sources":[{"kind":"map","name":"a","data":{"kind":"string","value":"hi"}}]}"#;
        let out2 = load_from_json(req2).expect("loads as plain map");
        let kind_node2 = node_at(&out2["value"], &["kind"]).expect("kind key");
        assert_eq!(
            node_value(kind_node2).clone(),
            Json::String("string".into())
        );
    }

    #[cfg(feature = "config-json")]
    #[test]
    fn json_large_string_parses_linearly() {
        // 512 KiB string value: must complete cleanly (and, with the linear
        // chunk scan, far faster than the previous quadratic suffix checks).
        let big = "a".repeat(512 * 1024);
        let text = format!(r#"{{"s":"{big}"}}"#);
        let started = std::time::Instant::now();
        let value = parse_json_bytes(text.as_bytes()).expect("parses");
        let elapsed = started.elapsed();
        let map = value.as_map().expect("map root");
        assert_eq!(map["s"], Value::String(big));
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "512 KiB string parse took {elapsed:?}"
        );
    }

    #[test]
    fn duplicate_source_names_track_origin_index() {
        let req = r#"{"sources":[{"kind":"map","name":"map","data":{"x":1}},{"kind":"map","name":"map","data":{"x":2}}]}"#;
        let out = load_from_json(req).expect("loads");
        let x = node_at(&out["value"], &["x"]).expect("x node");
        assert_eq!(x["origin"], Json::String("map".into()));
        assert_eq!(x["originIndex"], Json::Number(1.into()));
        assert_eq!(out["layers"][0]["index"], Json::Number(0.into()));
        assert_eq!(out["layers"][1]["index"], Json::Number(1.into()));
    }

    #[test]
    fn segment_array_secret_paths_mark_literal_dotted_key() {
        let req = r#"{"sources":[{"kind":"map","name":"a","secretPaths":[["a.b"]],"data":{"a.b":"flat","a":{"b":"nested"}}}]}"#;
        let out = load_from_json(req).expect("loads");
        let flat = node_at(&out["value"], &["a.b"]).expect("flat node");
        assert_eq!(flat["secret"], Json::Bool(true));
        let nested = node_at(&out["value"], &["a", "b"]).expect("nested node");
        assert_eq!(nested["secret"], Json::Bool(false));
    }

    #[test]
    fn explicit_null_allow_and_interpolate_rejected() {
        #[cfg(feature = "config-env")]
        {
            let req = r#"{"sources":[{"kind":"env","name":"e","vars":{"A":"1"},"allow":null}]}"#;
            let e = load_from_json(req).expect_err("null allow rejected");
            assert_eq!(e.code, "VAEL_CONFIG_INVALID_OPTION");
        }
        #[cfg(feature = "config-dotenv")]
        {
            let req = r#"{"sources":[{"kind":"dotenv","name":"d","path":"/tmp/x.env","interpolate":null}]}"#;
            let e = load_from_json(req).expect_err("null interpolate rejected");
            assert_eq!(e.code, "VAEL_CONFIG_INVALID_OPTION");
        }
    }

    #[test]
    fn oversized_max_bytes_rejected() {
        #[cfg(feature = "config-json")]
        {
            let req = r#"{"sources":[{"kind":"json","name":"j","path":"/tmp/x.json","maxBytes":99999999}]}"#;
            let e = load_from_json(req).expect_err("limit");
            assert_eq!(e.code, "VAEL_CONFIG_LIMIT");
        }
    }
}
