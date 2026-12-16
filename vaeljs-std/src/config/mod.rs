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
#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml",
    all(feature = "config-keepass", not(target_arch = "wasm32"))
))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use neotales_config::{Builder, Config, Source, SourceError, Value};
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
    "loadConfig",
    "loadConfigSync",
    "mapSource",
    "envSource",
    "dotenvSource",
    "jsonSource",
    "jsoncSource",
    "tomlSource",
    "yamlSource",
    "defineProvider",
];
/// Named exports of `vael:config/keepass`.
pub const KEEPASS_EXPORTS: &[&str] = &["keepassSource"];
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
    /// A runtime with a virtual filesystem (host environment remains available).
    #[must_use]
    pub fn with_files(files: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            env: None,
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
    secret_paths: Vec<String>,
    optional: bool,
}

/// Audited wrapper: records each source's loaded tree and rejects
/// dangerous keys from every provider uniformly, before merge.
struct Audited {
    inner: Arc<dyn Source>,
    layers: Arc<Mutex<Vec<(String, Value)>>>,
    name: String,
    optional: bool,
}
impl Source for Audited {
    fn load(&self) -> Result<Value, SourceError> {
        let _ = self.optional;
        let v = self.inner.load()?;
        reject_dangerous_keys(&v).map_err(|_| SourceError::invalid())?;
        if let Ok(mut g) = self.layers.lock() {
            g.push((self.name.clone(), v.clone()));
        }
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
        Json::Object(m) if m.len() == 1 => {
            // JS-input encoding for bigint map/custom data (sanitizeData):
            // a lone {"$vael_i128": "<decimal>"} decodes to an exact integer.
            // File/KeePass data never passes through here, so ordinary keys
            // in those sources cannot collide with the output wire protocol.
            if let Some(Json::String(text)) = m.get("$vael_i128")
                && let Ok(v) = text.parse::<i128>()
            {
                return Ok(Value::Integer(v));
            }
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

// ---------------------------------------------------------------------------
// Structured-node tree (the wire protocol)
// ---------------------------------------------------------------------------

/// One node of the structured wire tree.
#[derive(Clone)]
struct SNode {
    kind: &'static str,
    secret: bool,
    origin: Option<String>,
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
fn segments_match(segs: &[String], patterns: &[String]) -> bool {
    for p in patterns {
        let pat: Vec<&str> = p.split('.').collect();
        if pat.last().is_some_and(|last| *last == "*") {
            let prefix = &pat[..pat.len() - 1];
            if segs.len() >= prefix.len()
                && segs
                    .iter()
                    .zip(prefix.iter())
                    .all(|(s, p)| s.as_str() == *p)
            {
                return true;
            }
        } else if segs.len() == pat.len()
            && segs.iter().zip(pat.iter()).all(|(s, p)| s.as_str() == *p)
        {
            return true;
        }
    }
    false
}

/// Builds a structured node from a config `Value`, stamping secrecy (with
/// ancestor inheritance) and, when `scrub` is set, replacing secret
/// scalar/array subtrees with a redacted string node (layer previews).
fn build_snode(
    v: &Value,
    segs: &mut Vec<String>,
    inherited: bool,
    all: bool,
    patterns: &[String],
    origin: &str,
    scrub: bool,
) -> SNode {
    let secret = inherited || all || segments_match(segs, patterns);
    if scrub && secret && !matches!(v, Value::Map(_)) {
        return SNode {
            kind: "string",
            secret: true,
            origin: Some(origin.to_owned()),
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
            let items = a
                .iter()
                .map(|item| build_snode(item, segs, secret, all, patterns, origin, scrub))
                .collect();
            ("array", SPayload::Array(items))
        }
        Value::Map(m) => {
            let mut entries = Vec::with_capacity(m.len());
            for (k, val) in m {
                segs.push(k.clone());
                let child = build_snode(val, segs, secret, all, patterns, origin, scrub);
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
    patterns: &[String],
) {
    node.secret = inherited || node.secret || segments_match(segs, patterns);
    let secret = node.secret;
    match &mut node.payload {
        SPayload::Array(items) => {
            for item in items {
                apply_global_secret(item, segs, secret, patterns);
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
            for item in items {
                collect_secret_paths(item, segs, out);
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

fn map_source_error(e: &neotales_config::Error) -> ConfigCoreError {
    // Sanitized: never echo e's Display beyond kind classification.
    if e.is_source_failure() {
        match e.source_kind() {
            Some(neotales_config::SourceErrorKind::Unavailable) => {
                let src = e.source_name().unwrap_or("source").to_owned();
                ConfigCoreError::with_source(
                    "VAEL_CONFIG_NOT_FOUND",
                    format!("source '{src}' is unavailable"),
                    &src,
                )
            }
            Some(neotales_config::SourceErrorKind::Unrepresentable) => {
                let src = e.source_name().unwrap_or("source").to_owned();
                ConfigCoreError::with_source(
                    "VAEL_CONFIG_PARSE_ERROR",
                    format!("source '{src}' produced an unrepresentable value"),
                    &src,
                )
            }
            _ => {
                let src = e.source_name().unwrap_or("source").to_owned();
                ConfigCoreError::with_source(
                    "VAEL_CONFIG_PARSE_ERROR",
                    format!("source '{src}' is invalid"),
                    &src,
                )
            }
        }
    } else if e.is_invalid_path() {
        ConfigCoreError::new("VAEL_CONFIG_INVALID_OPTION", "invalid configuration path")
    } else if e.is_duplicate_source() || e.is_empty_source_name() {
        ConfigCoreError::new(
            "VAEL_CONFIG_INVALID_OPTION",
            "duplicate or empty source name",
        )
    } else if e.is_unrepresentable() {
        ConfigCoreError::new(
            "VAEL_CONFIG_PARSE_ERROR",
            "unrepresentable configuration value",
        )
    } else {
        ConfigCoreError::new("VAEL_CONFIG_PROVIDER_ERROR", "configuration load failed")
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

/// Loads a descriptor array with an explicit runtime isolation port.
pub fn load_from_json_with_runtime(
    input: &str,
    runtime: &ConfigRuntime,
) -> Result<Json, ConfigCoreError> {
    let parsed: Json =
        serde_json::from_str(input).map_err(|_| invalid("request must be valid JSON"))?;
    let req = parsed
        .as_object()
        .ok_or_else(|| invalid("request must be an object"))?;
    let global_secret: Vec<String> = opt_strs(req, "secretPaths")?.unwrap_or_default();
    let descriptors = req
        .get("sources")
        .and_then(Json::as_array)
        .ok_or_else(|| invalid("sources must be an array"))?;

    let layers_meta: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let mut builder = Builder::new();
    let mut meta: Vec<Layer> = Vec::new();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();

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
        if !seen_names.insert(name.clone()) {
            return Err(ConfigCoreError::with_source(
                "VAEL_CONFIG_INVALID_OPTION",
                format!("duplicate source name '{name}'"),
                &name,
            ));
        }
        let secret_all = opt_bool(desc, "secret")?.unwrap_or(false) || kind == "keepass";
        let secret_paths = opt_strs(desc, "secretPaths")?.unwrap_or_default();
        let optional = opt_bool(desc, "optional")?.unwrap_or(false);

        let source: Arc<dyn Source> = build_source(kind, desc, &name, optional, runtime)?;
        let audited = Audited {
            inner: source,
            layers: Arc::clone(&layers_meta),
            name: name.clone(),
            optional,
        };
        builder = builder.source(name.clone(), audited);
        meta.push(Layer {
            name,
            index,
            value: Value::Map(BTreeMap::new()),
            secret_all,
            secret_paths,
            optional,
        });
    }

    let config: Config = builder.build().map_err(|e| map_source_error(&e))?;
    let _ = config;
    let recorded = layers_meta.lock().map_err(|_| {
        ConfigCoreError::new("VAEL_CONFIG_PROVIDER_ERROR", "internal layer lock poisoned")
    })?;
    for (rec_name, rec_value) in recorded.iter() {
        reject_dangerous_keys(rec_value)?;
        if let Some(layer) = meta.iter_mut().find(|l| &l.name == rec_name) {
            layer.value.clone_from(rec_value);
        }
    }
    drop(recorded);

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
            false,
        );
        merged = Some(merge_snode(merged, node, &mut Vec::new()));
    }
    let mut merged = merged.unwrap_or(SNode {
        kind: "map",
        secret: false,
        origin: None,
        payload: SPayload::Map(Vec::new()),
    });
    apply_global_secret(&mut merged, &mut Vec::new(), false, &global_secret);

    let mut secret_final: BTreeSet<String> = BTreeSet::new();
    collect_secret_paths(&merged, &mut Vec::new(), &mut secret_final);

    // Serialize layers with secret subtrees scrubbed to redacted markers.
    let mut layers_json: Vec<Json> = Vec::new();
    for layer in &meta {
        let combined: Vec<String> = layer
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
                    .map(|s| Json::String(s.clone()))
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

/// Reads a KeePass keyfile into a zeroizing buffer from allocation through
/// every exit (success and all error paths drop it zeroized).
#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
fn read_key_file_zeroizing(
    runtime: &ConfigRuntime,
    path: &str,
) -> Result<zeroize::Zeroizing<Vec<u8>>, SourceError> {
    const KEY_FILE_CAP: usize = 64 * 1024;
    let mut bytes: zeroize::Zeroizing<Vec<u8>> = zeroize::Zeroizing::new(Vec::new());
    if let Some(files) = &runtime.files {
        let Some(key) = vfs_key(path) else {
            return Err(SourceError::unavailable());
        };
        let Some(raw) = files.get(path).or_else(|| files.get(&key)) else {
            return Err(SourceError::unavailable());
        };
        if raw.len() > KEY_FILE_CAP {
            bytes.extend_from_slice(&raw[..KEY_FILE_CAP.min(raw.len())]);
            return Err(SourceError::invalid());
        }
        bytes.extend_from_slice(raw);
        return Ok(bytes);
    }
    let path_buf = PathBuf::from(path);
    let meta = std::fs::metadata(&path_buf).map_err(|_| SourceError::unavailable())?;
    if !meta.file_type().is_file() {
        return Err(SourceError::unavailable());
    }
    if meta.len() > KEY_FILE_CAP as u64 {
        return Err(SourceError::invalid());
    }
    let mut f = std::fs::File::open(&path_buf).map_err(|_| SourceError::unavailable())?;
    let limit = (KEY_FILE_CAP as u64).saturating_add(1);
    f.by_ref()
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| SourceError::unavailable())?;
    if bytes.len() > KEY_FILE_CAP {
        return Err(SourceError::invalid());
    }
    Ok(bytes)
}

#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml",
    all(feature = "config-keepass", not(target_arch = "wasm32"))
))]
static STAGE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Stages already-bounded source bytes to a private scratch file so the
/// upstream parsers (which take paths) can consume them; the staged file
/// is removed by the caller after parsing. Bytes always originate from
/// the runtime port — never from the requested host path directly.
#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml",
    all(feature = "config-keepass", not(target_arch = "wasm32"))
))]
fn stage_bytes(bytes: &[u8], ext: &str) -> Result<PathBuf, SourceError> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = STAGE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!(
        "vael-config-stage-{}-{nanos}-{seq}.{ext}",
        std::process::id()
    );
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, bytes).map_err(|_| SourceError::unavailable())?;
    Ok(path)
}

/// Builds a file source that reads bounded bytes through the runtime port
/// and parses them with `make` (which receives the staged scratch path).
#[cfg(any(
    feature = "config-dotenv",
    feature = "config-json",
    feature = "config-jsonc",
    feature = "config-toml",
    feature = "config-yaml",
    all(feature = "config-keepass", not(target_arch = "wasm32"))
))]
fn staged_file_source<F>(
    runtime: &ConfigRuntime,
    path: String,
    cap: usize,
    optional: bool,
    ext: &'static str,
    make: F,
) -> Arc<dyn Source>
where
    F: Fn(PathBuf) -> Result<Arc<dyn Source>, ConfigCoreError> + Send + Sync + 'static,
{
    let runtime = runtime.clone();
    Arc::new(move || -> Result<Value, SourceError> {
        let Some(bytes) = read_bytes_limited(&runtime, &path, cap, optional)? else {
            return Ok(Value::Map(BTreeMap::new()));
        };
        let staged = stage_bytes(&bytes, ext)?;
        let result = (|| {
            let inner = make(staged.clone()).map_err(|_| SourceError::invalid())?;
            inner.load()
        })();
        let _ = std::fs::remove_file(&staged);
        result
    })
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
            let data = desc
                .get("data")
                .ok_or_else(|| invalid("mapSource requires data"))?;
            let v = json_to_value(data, name)?;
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
                        let a = opt_strs(desc, "allow")?.unwrap_or_default();
                        let b = opt_strs(desc, "allowlist")?.unwrap_or_default();
                        if a != b {
                            return Err(invalid("envSource allow and allowlist disagree"));
                        }
                        Some(a)
                    }
                    (true, false) => opt_strs(desc, "allow")?,
                    (false, true) => opt_strs(desc, "allowlist")?,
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
                        return Err(invalid("envSource case must be preserve, lower, or upper"));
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
                    .ok_or_else(|| invalid("dotenvSource requires path"))?;
                let cap = max_bytes(desc, name)?;
                // Interpolation flag: `interpolate:false` and
                // `noInterpolate:true` both disable; conflicting explicit
                // flags are rejected, never silently ignored.
                let interpolate = opt_bool(desc, "interpolate")?;
                let no_interpolate = opt_bool(desc, "noInterpolate")?;
                if matches!(
                    (interpolate, no_interpolate),
                    (Some(true), Some(true)) | (Some(false), Some(false))
                ) {
                    return Err(invalid(
                        "dotenvSource interpolate and noInterpolate conflict",
                    ));
                }
                let enabled = !(interpolate == Some(false) || no_interpolate == Some(true));
                // Interpolation environment: explicit env/vars win;
                // otherwise the runtime's isolated store when present
                // (never the host process); otherwise the upstream
                // process default.
                let env_pairs = match (opt_pairs(desc, "env")?, opt_pairs(desc, "vars")?) {
                    (Some(a), Some(b)) => {
                        if a != b {
                            return Err(invalid("dotenvSource env and vars disagree"));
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
                Ok(staged_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    "env",
                    move |staged| {
                        let mut src = neotales_config::DotenvFile::new(staged)
                            .optional(false)
                            .max_bytes(cap)
                            .interpolate(enabled);
                        if let Some(p) = &prefix {
                            src = src.prefix(p.clone());
                        }
                        if let Some(s) = &separator {
                            src = src.separator(s.clone());
                        }
                        if flat {
                            src = src.flat();
                        }
                        if let Some(pairs) = &env_pairs {
                            src = src.with_environment(pairs.iter().cloned());
                        }
                        Ok(Arc::new(src) as Arc<dyn Source>)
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
                Ok(staged_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    "json",
                    move |staged| {
                        Ok(Arc::new(
                            neotales_config::JsonFile::new(staged)
                                .optional(false)
                                .max_bytes(cap),
                        ) as Arc<dyn Source>)
                    },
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
                Ok(staged_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    "jsonc",
                    move |staged| {
                        Ok(Arc::new(
                            neotales_config::JsoncFile::new(staged)
                                .optional(false)
                                .max_bytes(cap),
                        ) as Arc<dyn Source>)
                    },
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
                Ok(staged_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    "toml",
                    move |staged| {
                        Ok(Arc::new(
                            neotales_config::TomlFile::new(staged)
                                .optional(false)
                                .max_bytes(cap),
                        ) as Arc<dyn Source>)
                    },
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
                Ok(staged_file_source(
                    runtime,
                    path,
                    cap,
                    optional,
                    "yaml",
                    move |staged| {
                        Ok(Arc::new(
                            neotales_config::YamlFile::new(staged)
                                .optional(false)
                                .max_bytes(cap),
                        ) as Arc<dyn Source>)
                    },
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
    runtime: ConfigRuntime,
}

#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
fn keepass_credentials(
    creds: &KeepassCreds,
) -> Result<neotales_keepass::KdbxCredentials, SourceError> {
    use neotales_keepass::{KdbxCredentials, KdbxKeyFile};
    match (&creds.password, &creds.key_file) {
        (Some(pw), Some(kf)) => {
            let bytes = read_key_file_zeroizing(&creds.runtime, kf)?;
            let parsed =
                KdbxKeyFile::parse(bytes.as_slice()).map_err(|_| SourceError::invalid())?;
            KdbxCredentials::from_parts(Some(pw.as_bytes()), vec![Box::new(parsed)])
                .map_err(|_| SourceError::invalid())
        }
        (Some(pw), None) => {
            KdbxCredentials::password(pw.as_bytes()).map_err(|_| SourceError::invalid())
        }
        (None, Some(kf)) => {
            let bytes = read_key_file_zeroizing(&creds.runtime, kf)?;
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
            .ok_or_else(|| invalid("keepassSource requires path"))?;
        let cap = max_bytes(desc, name)?;
        let _ = opt_bool(desc, "secret")?;
        let password: Option<zeroize::Zeroizing<String>> =
            opt_str(desc, "password")?.map(zeroize::Zeroizing::new);
        let key_file: Option<String> =
            match (opt_str(desc, "keyFile")?, opt_str(desc, "keyFilePath")?) {
                (Some(a), Some(b)) => {
                    if a != b {
                        return Err(invalid("keepassSource keyFile and keyFilePath disagree"));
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
                        return Err(invalid("keepassSource mappings entries must be objects"));
                    };
                    let (Some(u), Some(f), Some(p)) = (
                        opt_str(o, "entryUuid")?,
                        opt_str(o, "field")?,
                        opt_str(o, "path")?,
                    ) else {
                        return Err(invalid(
                            "keepassSource mapping requires entryUuid, field, and path strings",
                        ));
                    };
                    out.push((u, f, p));
                }
                out
            }
            Some(_) => return Err(invalid("keepassSource mappings must be an array")),
        };

        let creds = Arc::new(KeepassCreds {
            password,
            key_file,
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
            let Some(bytes) = read_bytes_limited(&runtime_for_load, &vault_path, cap, optional)?
            else {
                return Ok(Value::Map(BTreeMap::new()));
            };
            let staged = stage_bytes(&bytes, "kdbx")?;
            let factory_creds = Arc::clone(&creds);
            let mut src = KeePassFile::new(staged.clone(), limits, move || {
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
                    let uuid = parse_keepass_uuid(uuid_text).map_err(|_| SourceError::invalid())?;
                    src = src.mapping(Mapping::new(uuid, field.clone(), target.clone()));
                }
            }
            let result = src.load();
            let _ = std::fs::remove_file(&staged);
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
    fn oversized_max_bytes_rejected() {
        #[cfg(feature = "config-json")]
        {
            let req = r#"{"sources":[{"kind":"json","name":"j","path":"/tmp/x.json","maxBytes":99999999}]}"#;
            let e = load_from_json(req).expect_err("limit");
            assert_eq!(e.code, "VAEL_CONFIG_LIMIT");
        }
    }
}
