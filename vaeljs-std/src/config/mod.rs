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
//! Features (all opt-in, forwarded by the engines):
//! `config` (core), `config-env`, `config-dotenv`, `config-json`,
//! `config-jsonc`, `config-toml`, `config-yaml`, `config-keepass`.
//! A descriptor naming a compiled-out provider fails with
//! `VAEL_CONFIG_PROVIDER_DISABLED` naming the missing feature.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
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

/// Providers compiled into this build, as JS-facing kind names.
#[must_use]
pub fn enabled_providers() -> Vec<&'static str> {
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

/// Audited wrapper: records each source's loaded tree.
struct Audited {
    inner: Arc<dyn Source>,
    layers: Arc<Mutex<Vec<(String, Value)>>>,
    name: String,
    optional: bool,
}
impl Source for Audited {
    fn load(&self) -> Result<Value, SourceError> {
        // File providers honour `optional` themselves (a true not-found
        // becomes an empty map inside neotales-config); here we only record.
        let _ = self.optional;
        let v = self.inner.load()?;
        if let Ok(mut g) = self.layers.lock() {
            g.push((self.name.clone(), v.clone()));
        }
        Ok(v)
    }
    fn watch_paths(&self) -> Vec<PathBuf> {
        self.inner.watch_paths()
    }
}

fn get_str<'a>(o: &'a JsonMap<String, Json>, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Json::as_str)
}
fn get_bool(o: &JsonMap<String, Json>, k: &str) -> bool {
    o.get(k).and_then(Json::as_bool).unwrap_or(false)
}
fn get_strs(o: &JsonMap<String, Json>, k: &str) -> Vec<String> {
    o.get(k)
        .and_then(Json::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Json::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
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

/// Converts a `Value` to JSON. Integers outside i64/u64 range and
/// datetimes are tagged so the facade can restore exact JS types.
fn value_to_json(v: &Value) -> Json {
    match v {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Integer(i) => {
            if let Ok(x) = i64::try_from(*i) {
                Json::Number(x.into())
            } else if let Ok(x) = u64::try_from(*i) {
                Json::Number(x.into())
            } else {
                let mut m = JsonMap::new();
                m.insert("$vael_i128".into(), Json::String(i.to_string()));
                Json::Object(m)
            }
        }
        Value::Float(f) => serde_json::Number::from_f64(*f).map_or(Json::Null, Json::Number),
        Value::String(s) => Json::String(s.clone()),
        Value::DateTime(d) => {
            let mut m = JsonMap::new();
            m.insert("$vael_datetime".into(), Json::String(d.as_str().to_owned()));
            Json::Object(m)
        }
        Value::Array(a) => Json::Array(a.iter().map(value_to_json).collect()),
        Value::Map(m) => Json::Object(
            m.iter()
                .map(|(k, val)| (k.clone(), value_to_json(val)))
                .collect(),
        ),
        _ => Json::Null,
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Integer(_) => "int",
        Value::Float(_) => "float",
        Value::String(_) => "string",
        Value::DateTime(_) => "datetime",
        Value::Array(_) => "array",
        Value::Map(_) => "map",
        _ => "null",
    }
}

fn path_matches_secret(path: &str, patterns: &[String], all: bool) -> bool {
    if all {
        return true;
    }
    for p in patterns {
        if let Some(prefix) = p.strip_suffix(".*") {
            if path == prefix || path.starts_with(&format!("{prefix}.")) {
                return true;
            }
        } else if path == p {
            return true;
        }
    }
    false
}

fn collect_leaves(v: &Value, prefix: &str, out: &mut Vec<(String, String)>) {
    match v {
        Value::Map(m) => {
            if m.is_empty() && !prefix.is_empty() {
                out.push((prefix.to_owned(), "map".into()));
            }
            for (k, val) in m {
                let p = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                collect_leaves(val, &p, out);
            }
        }
        Value::Array(a) => {
            out.push((prefix.to_owned(), "array".into()));
            let _ = a;
        }
        other => out.push((prefix.to_owned(), type_name(other).into())),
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

/// Loads a descriptor array (JSON string) into a snapshot envelope JSON.
///
/// On success returns `{ok:true, value, layers:[{name,index,secretPaths?,secret,paths...}], secretPaths:[...paths], sources:[names]}`.
/// Provenance per layer is recomputed by the facade from per-layer trees:
/// each layer entry carries its own loaded `value` tree (redaction is the
/// facade's job for secrets; layer trees for secret paths are replaced
/// with a marker by `layer_preview` below). To keep secrets out of the
/// cross-boundary preview, layer trees are included verbatim only for
/// non-secret leaves — secret leaves are replaced with `{"$vael_secret":true}`.
pub fn load_from_json(input: &str) -> Result<Json, ConfigCoreError> {
    let parsed: Json =
        serde_json::from_str(input).map_err(|_| invalid("request must be valid JSON"))?;
    let req = parsed
        .as_object()
        .ok_or_else(|| invalid("request must be an object"))?;
    let global_secret: Vec<String> = get_strs(req, "secretPaths");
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
        let name =
            get_str(desc, "name").map_or_else(|| default_name(kind, index), ToOwned::to_owned);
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
        let secret_all = get_bool(desc, "secret") || kind == "keepass";
        let secret_paths = get_strs(desc, "secretPaths");
        let optional = get_bool(desc, "optional");

        let source: Arc<dyn Source> = build_source(kind, desc, &name, optional)?;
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
    let recorded = layers_meta.lock().map_err(|_| {
        ConfigCoreError::new("VAEL_CONFIG_PROVIDER_ERROR", "internal layer lock poisoned")
    })?;
    for (rec_name, rec_value) in recorded.iter() {
        if let Some(layer) = meta.iter_mut().find(|l| &l.name == rec_name) {
            layer.value.clone_from(rec_value);
        }
    }
    drop(recorded);

    // Final secret paths: leaves of merged tree whose winning layer (or a
    // global pattern) marks them secret. Winning origin via Config.
    let merged = config
        .value()
        .cloned()
        .unwrap_or(Value::Map(BTreeMap::new()));
    let mut leaves: Vec<(String, String)> = Vec::new();
    if let Some(root) = merged.as_map() {
        for (k, v) in root {
            collect_leaves(v, k, &mut leaves);
        }
    }
    let mut secret_final: BTreeSet<String> = BTreeSet::new();
    for (path, _ty) in &leaves {
        if path_matches_secret(path, &global_secret, false) {
            secret_final.insert(path.clone());
            continue;
        }
        if let Ok(origin) = config.origin(path)
            && let Some(layer) = meta.iter().find(|l| l.name == origin)
            && path_matches_secret(path, &layer.secret_paths, layer.secret_all)
        {
            secret_final.insert(path.clone());
        }
    }

    // Serialize layers with secret leaves scrubbed.
    let mut layers_json: Vec<Json> = Vec::new();
    for layer in &meta {
        let scrubbed = scrub_value(
            &layer.value,
            "",
            &layer.secret_paths,
            layer.secret_all,
            &global_secret,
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
        // Full (scrubbed) tree lets the facade compute explain() previews
        // without ever seeing secret leaves from lower layers.
        m.insert("value".into(), value_to_json(&scrubbed));
        layers_json.push(Json::Object(m));
    }

    let mut out = JsonMap::new();
    out.insert("ok".into(), Json::Bool(true));
    out.insert("value".into(), value_to_json(&merged));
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

fn scrub_value(
    v: &Value,
    prefix: &str,
    patterns: &[String],
    all: bool,
    global: &[String],
) -> Value {
    if !prefix.is_empty() && path_matches_secret(prefix, patterns, all)
        || (!prefix.is_empty() && path_matches_secret(prefix, global, false))
    {
        // Marker map; facade turns this back into a redacted leaf marker.
        let mut m = BTreeMap::new();
        m.insert("$vael_secret".into(), Value::Bool(true));
        return Value::Map(m);
    }
    match v {
        Value::Map(m) => {
            let mut out = BTreeMap::new();
            for (k, val) in m {
                let p = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                out.insert(k.clone(), scrub_value(val, &p, patterns, all, global));
            }
            Value::Map(out)
        }
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|x| scrub_value(x, prefix, patterns, all, global))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[allow(clippy::too_many_lines)]
fn build_source(
    kind: &str,
    desc: &JsonMap<String, Json>,
    name: &str,
    optional: bool,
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
                let vars: Vec<(String, String)> = match desc.get("vars") {
                    Some(Json::Object(m)) => m
                        .iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                        .collect(),
                    _ => Vec::new(),
                };
                let allowlist: Vec<String> = get_strs(desc, "allow");
                let mut src = if desc.contains_key("vars") {
                    neotales_config::Environment::from_pairs(vars)
                } else {
                    neotales_config::Environment::process()
                };
                if let Some(p) = get_str(desc, "prefix") {
                    src = src.prefix(p.to_owned());
                }
                if let Some(s) = get_str(desc, "separator") {
                    src = src.separator(s.to_owned());
                }
                if get_bool(desc, "flat") {
                    src = src.flat();
                }
                match get_str(desc, "case") {
                    Some("lower") => src = src.case(neotales_config::Case::Lower),
                    Some("upper") => src = src.case(neotales_config::Case::Upper),
                    Some("preserve") | None => {}
                    Some(_) => {
                        return Err(invalid("envSource case must be preserve, lower, or upper"));
                    }
                }
                if !allowlist.is_empty() {
                    // Filter by original names before mapping.
                    let filtered: Vec<(String, String)> = match desc.get("vars") {
                        Some(Json::Object(m)) => m
                            .iter()
                            .filter(|(k, _)| allowlist.contains(k))
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                            .collect(),
                        _ => std::env::vars_os()
                            .filter_map(|(k, v)| {
                                let ks = k.to_string_lossy().into_owned();
                                allowlist
                                    .contains(&ks)
                                    .then(|| (ks, v.to_string_lossy().into_owned()))
                            })
                            .collect(),
                    };
                    src = neotales_config::Environment::from_pairs(filtered);
                    if let Some(p) = get_str(desc, "prefix") {
                        src = src.prefix(p.to_owned());
                    }
                    if let Some(s) = get_str(desc, "separator") {
                        src = src.separator(s.to_owned());
                    }
                    if get_bool(desc, "flat") {
                        src = src.flat();
                    }
                    match get_str(desc, "case") {
                        Some("lower") => {
                            src = src.case(neotales_config::Case::Lower);
                        }
                        Some("upper") => {
                            src = src.case(neotales_config::Case::Upper);
                        }
                        _ => {}
                    }
                }
                Ok(Arc::new(src))
            }
            #[cfg(not(feature = "config-env"))]
            {
                let _ = (desc, optional);
                Err(disabled("env"))
            }
        }
        "dotenv" => {
            #[cfg(feature = "config-dotenv")]
            {
                let path =
                    get_str(desc, "path").ok_or_else(|| invalid("dotenvSource requires path"))?;
                let mut src = neotales_config::DotenvFile::new(PathBuf::from(path))
                    .optional(optional)
                    .max_bytes(max_bytes(desc, name)?);
                if let Some(p) = get_str(desc, "prefix") {
                    src = src.prefix(p.to_owned());
                }
                if let Some(s) = get_str(desc, "separator") {
                    src = src.separator(s.to_owned());
                }
                if get_bool(desc, "flat") {
                    src = src.flat();
                }
                src = src.interpolate(!get_bool(desc, "noInterpolate"));
                if let Some(Json::Object(m)) = desc.get("env").or_else(|| desc.get("vars")) {
                    src = src.with_environment(
                        m.iter()
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned())),
                    );
                }
                Ok(Arc::new(src))
            }
            #[cfg(not(feature = "config-dotenv"))]
            {
                let _ = (desc, optional);
                Err(disabled("dotenv"))
            }
        }
        "json" | "jsonc" | "toml" | "yaml" => build_file_source(kind, desc, name, optional),
        "keepass" => build_keepass_source(desc, name, optional),
        other => Err(invalid(&format!("unknown source kind '{other}'"))),
    }
}

#[allow(clippy::too_many_lines)]
fn build_file_source(
    kind: &str,
    desc: &JsonMap<String, Json>,
    name: &str,
    optional: bool,
) -> CoreResult<Arc<dyn Source>> {
    let path = get_str(desc, "path")
        .ok_or_else(|| invalid("file source requires path"))?
        .to_owned();
    let cap = max_bytes(desc, name)?;
    match kind {
        "json" => {
            #[cfg(feature = "config-json")]
            {
                Ok(Arc::new(
                    neotales_config::JsonFile::new(path)
                        .optional(optional)
                        .max_bytes(cap),
                ))
            }
            #[cfg(not(feature = "config-json"))]
            {
                let _ = cap;
                Err(disabled("json"))
            }
        }
        "jsonc" => {
            #[cfg(feature = "config-jsonc")]
            {
                Ok(Arc::new(
                    neotales_config::JsoncFile::new(path)
                        .optional(optional)
                        .max_bytes(cap),
                ))
            }
            #[cfg(not(feature = "config-jsonc"))]
            {
                let _ = cap;
                Err(disabled("jsonc"))
            }
        }
        "toml" => {
            #[cfg(feature = "config-toml")]
            {
                Ok(Arc::new(
                    neotales_config::TomlFile::new(path)
                        .optional(optional)
                        .max_bytes(cap),
                ))
            }
            #[cfg(not(feature = "config-toml"))]
            {
                let _ = cap;
                Err(disabled("toml"))
            }
        }
        "yaml" => {
            #[cfg(feature = "config-yaml")]
            {
                Ok(Arc::new(
                    neotales_config::YamlFile::new(path)
                        .optional(optional)
                        .max_bytes(cap),
                ))
            }
            #[cfg(not(feature = "config-yaml"))]
            {
                let _ = cap;
                Err(disabled("yaml"))
            }
        }
        _ => unreachable!(),
    }
}

fn build_keepass_source(
    desc: &JsonMap<String, Json>,
    name: &str,
    optional: bool,
) -> CoreResult<Arc<dyn Source>> {
    #[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
    {
        use neotales_config_keepass::{KeePassFile, Mapping};
        use neotales_keepass::{KdbxCredentials, KdbxKeyFile, KdbxReadLimits};
        let path = get_str(desc, "path")
            .ok_or_else(|| invalid("keepassSource requires path"))?
            .to_owned();
        let password: Option<zeroize::Zeroizing<String>> =
            get_str(desc, "password").map(|s| zeroize::Zeroizing::new(s.to_owned()));
        let key_file: Option<PathBuf> = get_str(desc, "keyFilePath")
            .or_else(|| get_str(desc, "keyFile"))
            .map(PathBuf::from);
        let mappings_raw: Vec<(String, String, String)> = desc
            .get("mappings")
            .and_then(Json::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|m| {
                        let o = m.as_object()?;
                        Some((
                            get_str(o, "entryUuid")?.to_owned(),
                            get_str(o, "field")?.to_owned(),
                            get_str(o, "path")?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Credential factory capturing Zeroizing credentials.
        let factory = move || -> Result<KdbxCredentials, SourceError> {
            match (&password, &key_file) {
                (Some(pw), Some(kf)) => {
                    let bytes = read_key_file(kf)?;
                    let parsed =
                        KdbxKeyFile::parse(bytes.as_slice()).map_err(|_| SourceError::invalid())?;
                    KdbxCredentials::from_parts(Some(pw.as_bytes()), vec![Box::new(parsed)])
                        .map_err(|_| SourceError::invalid())
                }
                (Some(pw), None) => {
                    KdbxCredentials::password(pw.as_bytes()).map_err(|_| SourceError::invalid())
                }
                (None, Some(kf)) => {
                    let bytes = read_key_file(kf)?;
                    let parsed =
                        KdbxKeyFile::parse(bytes.as_slice()).map_err(|_| SourceError::invalid())?;
                    KdbxCredentials::from_parts(None, vec![Box::new(parsed)])
                        .map_err(|_| SourceError::invalid())
                }
                (None, None) => Err(SourceError::invalid()),
            }
        };
        let _ = name;
        let mut src = KeePassFile::new(PathBuf::from(&path), KdbxReadLimits::default(), factory)
            .optional(optional);
        if mappings_raw.is_empty() {
            src = src.tree();
            if let Some(rg) = get_str(desc, "rootGroup") {
                src = src.root_group(rg.to_owned());
            }
            if get_bool(desc, "includeRecycleBin") {
                src = src.include_recycle_bin(true);
            }
            if get_bool(desc, "includeFields") {
                src = src.include_fields(true);
            }
            for f in get_strs(desc, "allowFields") {
                src = src.allow_field(f);
            }
            for p in get_strs(desc, "includePaths") {
                src = src.include_path(p);
            }
        } else {
            for (uuid_text, field, target) in &mappings_raw {
                let uuid = parse_keepass_uuid(uuid_text)
                    .map_err(|_| invalid("keepass mapping entryUuid is invalid"))?;
                src = src.mapping(Mapping::new(uuid, field.clone(), target.clone()));
            }
        }
        Ok(Arc::new(src))
    }
    #[cfg(not(all(feature = "config-keepass", not(target_arch = "wasm32"))))]
    {
        let _ = (desc, name, optional);
        Err(disabled("keepass"))
    }
}

#[cfg(all(feature = "config-keepass", not(target_arch = "wasm32")))]
fn read_key_file(path: &std::path::Path) -> Result<neotales_keepass::SecretBytes, SourceError> {
    use std::io::Read as _;
    let meta = std::fs::metadata(path).map_err(|_| SourceError::unavailable())?;
    if !meta.file_type().is_file() {
        return Err(SourceError::unavailable());
    }
    let mut f = std::fs::File::open(path).map_err(|_| SourceError::unavailable())?;
    let mut bytes = Vec::new();
    let limit = (64 * 1024 + 1) as u64;
    f.by_ref()
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| SourceError::unavailable())?;
    if bytes.len() > 64 * 1024 {
        return Err(SourceError::invalid());
    }
    Ok(neotales_keepass::SecretBytes::from_vec(bytes))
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

/// Entry point returning the JS envelope JSON string.
#[must_use]
pub fn load_envelope(input: &str) -> String {
    match load_from_json(input) {
        Ok(v) => serde_json::to_string(&v).unwrap_or_else(|_| "{\"ok\":false,\"code\":\"VAEL_CONFIG_PROVIDER_ERROR\",\"message\":\"encode failed\"}".into()),
        Err(e) => serde_json::to_string(&e.to_json()).unwrap_or_else(|_| "{\"ok\":false}".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_merge_precedence() {
        let req = r#"{"sources":[{"kind":"map","name":"a","data":{"x":1,"n":{"a":1}}},{"kind":"map","name":"b","data":{"x":2,"n":{"b":2}}}]}"#;
        let out = load_from_json(req).expect("loads");
        assert_eq!(out["ok"], Json::Bool(true));
        assert_eq!(out["value"]["x"], Json::from(2));
        assert_eq!(out["value"]["n"]["a"], Json::from(1));
        assert_eq!(out["value"]["n"]["b"], Json::from(2));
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
        assert_eq!(layer0["pw"]["$vael_secret"], Json::Bool(true));
        assert_eq!(layer0["u"], Json::String("bob".into()));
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
        assert_eq!(out["value"]["a"][1], Json::from(2));
        let _ = std::fs::remove_file(&p);
        let req2 = r#"{"sources":[{"kind":"json","name":"j","path":"/nonexistent-vael-config/x.json","optional":true}]}"#;
        assert!(load_from_json(req2).is_ok());
        let req3 =
            r#"{"sources":[{"kind":"json","name":"j","path":"/nonexistent-vael-config/x.json"}]}"#;
        let e = load_from_json(req3).expect_err("required missing");
        assert_eq!(e.code, "VAEL_CONFIG_NOT_FOUND");
    }

    #[cfg(feature = "config-env")]
    #[test]
    fn env_prefix_separator() {
        let req = r#"{"sources":[{"kind":"env","name":"e","prefix":"APP_","separator":"__","case":"lower","vars":{"APP_HTTP__PORT":"8080","OTHER":"x"}}]}"#;
        let out = load_from_json(req).expect("loads");
        assert_eq!(out["value"]["http"]["port"], Json::String("8080".into()));
    }

    #[test]
    fn oversized_max_bytes_rejected() {
        let req = r#"{"sources":[{"kind":"map","name":"a","data":{},"maxBytes":999999999}]}"#;
        // map ignores maxBytes; file kinds enforce. Use json kind if enabled.
        #[cfg(feature = "config-json")]
        {
            let req = r#"{"sources":[{"kind":"json","name":"j","path":"/tmp/x.json","maxBytes":99999999}]}"#;
            let e = load_from_json(req).expect_err("limit");
            assert_eq!(e.code, "VAEL_CONFIG_LIMIT");
        }
        let _ = req;
    }
}
