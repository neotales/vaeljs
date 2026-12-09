//! Engine-neutral embedder host plugin API contract.
//!
//! This module defines the shared data types, error contract, marshal resource
//! bounds, host function signatures, and module registration/validation rules
//! implemented identically by both VaelJS runtimes (`vaeljs-core` on V8 and
//! `vaeljs-lite-core` on QuickJS).
//!
//! Everything here is pure Rust with zero external dependencies and
//! `#![forbid(unsafe_code)]`, compiling identically with `--no-default-features`
//! and on `wasm32-unknown-unknown`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::num::NonZeroU64;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;

/// Internal module specifier prefix reserved for the runtime-generated native
/// bridge backing a [`HostModule`].
///
/// Embedder ESM wrappers passed to [`HostModule::with_esm_wrapper`] may import
/// from `vael-host-native:<specifier>`, while user/external modules attempting to
/// import or register this scheme are rejected.
pub const NATIVE_HOST_SCHEME_PREFIX: &str = "vael-host-native:";

/// Reserved schemes that cannot be registered as embedder [`HostModule`]s.
const RESERVED_HOST_SCHEMES: &[&str] = &[
    "file",
    "http",
    "https",
    "data",
    "blob",
    "npm",
    "jsr",
    "gh",
    "github",
    "github-pkg",
    "node",
    "vael-host-native",
];

/// ECMAScript keywords, strict-mode reserved words, and hazardous property
/// names rejected as [`HostModule`] op/export identifiers.
const DISALLOWED_JS_OP_NAMES: &[&str] = &[
    // Reserved keywords
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    // Strict-mode and ESM contextual reserved words
    "await",
    "enum",
    "implements",
    "interface",
    "let",
    "package",
    "private",
    "protected",
    "public",
    "static",
    "yield",
    // Restricted bindings / Object.prototype hazard names
    "eval",
    "arguments",
    "__proto__",
    "constructor",
    "prototype",
];

/// Opaque, non-zero handle referencing a captured JavaScript function inside a
/// specific runtime instance.
///
/// Handles are bound to the runtime that captured them and are never reused
/// after release so stale handles fail cleanly rather than aliasing a later
/// callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JsFunctionHandle(NonZeroU64);

impl JsFunctionHandle {
    /// Creates a handle from a non-zero raw `u64` identifier.
    ///
    /// Returns `None` when `id == 0`.
    #[must_use]
    pub const fn from_raw(id: u64) -> Option<Self> {
        match NonZeroU64::new(id) {
            Some(non_zero) => Some(Self(non_zero)),
            None => None,
        }
    }

    /// Creates a handle directly from a [`NonZeroU64`].
    #[must_use]
    pub const fn from_non_zero(id: NonZeroU64) -> Self {
        Self(id)
    }

    /// Returns the underlying non-zero `u64` handle identifier.
    #[must_use]
    pub const fn id(self) -> u64 {
        self.0.get()
    }

    /// Alias for [`Self::id`], returning the underlying raw `u64` identifier.
    #[must_use]
    pub const fn as_raw(self) -> u64 {
        self.0.get()
    }

    /// Returns the underlying [`NonZeroU64`] identifier.
    #[must_use]
    pub const fn as_non_zero(self) -> NonZeroU64 {
        self.0
    }
}

impl fmt::Display for JsFunctionHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JsFunctionHandle({})", self.0)
    }
}

/// Exact signed arbitrary-precision integer exchanged with JavaScript `BigInt`.
///
/// Stored in canonical normalized base-10 form (`"0"` or optional `"-"` followed
/// by non-zero-led ASCII digits) so values beyond JavaScript's safe integer
/// range (`±(2^53 - 1)`) cross V8 and QuickJS without precision loss or a
/// third-party bigint dependency.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HostBigInt {
    decimal: String,
}

impl HostBigInt {
    /// Constructs a [`HostBigInt`] from a signed 64-bit integer.
    #[must_use]
    pub fn from_i64(value: i64) -> Self {
        Self {
            decimal: value.to_string(),
        }
    }

    /// Constructs a [`HostBigInt`] from an unsigned 64-bit integer.
    #[must_use]
    pub fn from_u64(value: u64) -> Self {
        Self {
            decimal: value.to_string(),
        }
    }

    /// Constructs a [`HostBigInt`] from a signed 128-bit integer.
    #[must_use]
    pub fn from_i128(value: i128) -> Self {
        Self {
            decimal: value.to_string(),
        }
    }

    /// Constructs a [`HostBigInt`] from an unsigned 128-bit integer.
    #[must_use]
    pub fn from_u128(value: u128) -> Self {
        Self {
            decimal: value.to_string(),
        }
    }

    /// Parses and normalizes a signed base-10 integer string.
    ///
    /// Accepts an optional leading `+` or `-` followed by one or more ASCII
    /// digits. Leading zeros and `"-0"` / `"+0"` normalize to `"0"`.
    pub fn parse_decimal(input: &str) -> Result<Self, HostError> {
        if input.is_empty() {
            return Err(HostError::range_error(
                "BigInt decimal string cannot be empty",
            ));
        }

        let (negative, digits) = if let Some(rest) = input.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = input.strip_prefix('+') {
            (false, rest)
        } else {
            (false, input)
        };

        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(HostError::range_error(
                "BigInt decimal string must contain only optional sign and ASCII digits",
            ));
        }

        let trimmed = digits.trim_start_matches('0');
        if trimmed.is_empty() {
            return Ok(Self {
                decimal: "0".to_string(),
            });
        }

        let mut decimal = String::with_capacity(trimmed.len() + usize::from(negative));
        if negative {
            decimal.push('-');
        }
        decimal.push_str(trimmed);
        Ok(Self { decimal })
    }

    /// Returns the canonical normalized base-10 representation.
    #[must_use]
    pub fn as_decimal(&self) -> &str {
        &self.decimal
    }

    /// Returns `true` if this integer equals zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.decimal == "0"
    }

    /// Returns `true` if this integer is strictly less than zero.
    #[must_use]
    pub fn is_negative(&self) -> bool {
        self.decimal.starts_with('-')
    }

    /// Converts to `i64` if the value fits in `[i64::MIN, i64::MAX]`.
    #[must_use]
    pub fn to_i64(&self) -> Option<i64> {
        self.decimal.parse::<i64>().ok()
    }

    /// Converts to `u64` if the value fits in `[0, u64::MAX]`.
    #[must_use]
    pub fn to_u64(&self) -> Option<u64> {
        self.decimal.parse::<u64>().ok()
    }

    /// Converts to `i128` if the value fits in `[i128::MIN, i128::MAX]`.
    #[must_use]
    pub fn to_i128(&self) -> Option<i128> {
        self.decimal.parse::<i128>().ok()
    }

    /// Converts to `u128` if the value fits in `[0, u128::MAX]`.
    #[must_use]
    pub fn to_u128(&self) -> Option<u128> {
        self.decimal.parse::<u128>().ok()
    }
}

impl Ord for HostBigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.is_negative(), other.is_negative()) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => self
                .decimal
                .len()
                .cmp(&other.decimal.len())
                .then_with(|| self.decimal.cmp(&other.decimal)),
            (true, true) => {
                let lhs = &self.decimal[1..];
                let rhs = &other.decimal[1..];
                rhs.len().cmp(&lhs.len()).then_with(|| rhs.cmp(lhs))
            }
        }
    }
}

impl PartialOrd for HostBigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for HostBigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.decimal)
    }
}

impl FromStr for HostBigInt {
    type Err = HostError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_decimal(s)
    }
}

impl From<i64> for HostBigInt {
    fn from(value: i64) -> Self {
        Self::from_i64(value)
    }
}

impl From<u64> for HostBigInt {
    fn from(value: u64) -> Self {
        Self::from_u64(value)
    }
}

impl From<i128> for HostBigInt {
    fn from(value: i128) -> Self {
        Self::from_i128(value)
    }
}

impl From<u128> for HostBigInt {
    fn from(value: u128) -> Self {
        Self::from_u128(value)
    }
}

/// Engine-neutral value representation crossing the JavaScript <-> Rust host
/// plugin boundary.
#[derive(Debug, Clone, PartialEq)]
pub enum HostValue {
    /// JavaScript `undefined`.
    Undefined,
    /// JavaScript `null`.
    Null,
    /// JavaScript `boolean`.
    Bool(bool),
    /// Exact signed 64-bit integer.
    ///
    /// Runtimes marshal JavaScript integers within `[-MAX_SAFE_INTEGER,
    /// MAX_SAFE_INTEGER]` (`±(2^53 - 1)`) as `Int`, and reject Rust-to-JS
    /// `Int` values outside that range so callers use [`Self::BigInt`] instead
    /// of silently losing precision.
    Int(i64),
    /// IEEE-754 64-bit floating-point number.
    Float(f64),
    /// Arbitrary-precision JavaScript `BigInt`.
    BigInt(HostBigInt),
    /// UTF-8 string.
    String(String),
    /// Binary byte buffer (`Uint8Array` / `ArrayBuffer` on the JS side).
    Bytes(Vec<u8>),
    /// Ordered array of [`HostValue`]s.
    Array(Vec<HostValue>),
    /// String-keyed plain object with deterministic key order.
    Object(BTreeMap<String, HostValue>),
    /// Opaque handle to a captured JavaScript function.
    Function(JsFunctionHandle),
}

impl HostValue {
    /// Maximum integer exactly representable as a JavaScript `number` (`2^53 - 1`).
    pub const MAX_SAFE_INTEGER: i64 = (1_i64 << 53) - 1;
    /// Minimum integer exactly representable as a JavaScript `number` (`-(2^53 - 1)`).
    pub const MIN_SAFE_INTEGER: i64 = -Self::MAX_SAFE_INTEGER;

    /// Returns `true` if the value is [`HostValue::Undefined`].
    #[must_use]
    pub const fn is_undefined(&self) -> bool {
        matches!(self, Self::Undefined)
    }

    /// Returns `true` if the value is [`HostValue::Null`].
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Returns `true` if the value is [`HostValue::Null`] or [`HostValue::Undefined`].
    #[must_use]
    pub const fn is_null_or_undefined(&self) -> bool {
        matches!(self, Self::Null | Self::Undefined)
    }

    /// Returns the inner string slice if this value is [`HostValue::String`].
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns the inner boolean if this value is [`HostValue::Bool`].
    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns the inner `i64` if this value is [`HostValue::Int`].
    #[must_use]
    pub const fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// Returns a floating-point number for [`HostValue::Float`] or [`HostValue::Int`].
    ///
    /// Whole JavaScript numbers (`0`, `1`, `42`) marshal across the boundary as
    /// [`HostValue::Int`], so `as_f64` widens `Int` to `f64` just like
    /// `serde_json::Value::as_f64`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            Self::Int(n) => Some(*n as f64),
            _ => None,
        }
    }

    /// Returns the inner [`HostBigInt`] if this value is [`HostValue::BigInt`].
    #[must_use]
    pub const fn as_bigint(&self) -> Option<&HostBigInt> {
        match self {
            Self::BigInt(b) => Some(b),
            _ => None,
        }
    }

    /// Returns the inner byte slice if this value is [`HostValue::Bytes`].
    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(bytes) => Some(bytes.as_slice()),
            _ => None,
        }
    }

    /// Returns the inner slice if this value is [`HostValue::Array`].
    #[must_use]
    pub fn as_array(&self) -> Option<&[HostValue]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    /// Returns the inner map if this value is [`HostValue::Object`].
    #[must_use]
    pub const fn as_object(&self) -> Option<&BTreeMap<String, HostValue>> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    /// Returns the inner [`JsFunctionHandle`] if this value is [`HostValue::Function`].
    #[must_use]
    pub const fn as_function(&self) -> Option<JsFunctionHandle> {
        match self {
            Self::Function(handle) => Some(*handle),
            _ => None,
        }
    }
}

impl From<bool> for HostValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i8> for HostValue {
    fn from(value: i8) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<i16> for HostValue {
    fn from(value: i16) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<i32> for HostValue {
    fn from(value: i32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<i64> for HostValue {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<u8> for HostValue {
    fn from(value: u8) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<u16> for HostValue {
    fn from(value: u16) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<u32> for HostValue {
    fn from(value: u32) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<f32> for HostValue {
    fn from(value: f32) -> Self {
        Self::Float(f64::from(value))
    }
}

impl From<f64> for HostValue {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<HostBigInt> for HostValue {
    fn from(value: HostBigInt) -> Self {
        Self::BigInt(value)
    }
}

impl From<String> for HostValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for HostValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<Vec<u8>> for HostValue {
    fn from(value: Vec<u8>) -> Self {
        Self::Bytes(value)
    }
}

impl From<&[u8]> for HostValue {
    fn from(value: &[u8]) -> Self {
        Self::Bytes(value.to_vec())
    }
}

impl From<Vec<HostValue>> for HostValue {
    fn from(value: Vec<HostValue>) -> Self {
        Self::Array(value)
    }
}

impl From<BTreeMap<String, HostValue>> for HostValue {
    fn from(value: BTreeMap<String, HostValue>) -> Self {
        Self::Object(value)
    }
}

impl From<JsFunctionHandle> for HostValue {
    fn from(value: JsFunctionHandle) -> Self {
        Self::Function(value)
    }
}

/// Resource limits enforced symmetrically on every JS <-> Rust [`HostValue`]
/// boundary conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostMarshalLimits {
    /// Maximum nesting depth across arrays and objects. Default: `64`.
    pub max_depth: usize,
    /// Maximum total visited values per marshaling call. Default: `65_536`.
    pub max_values: usize,
    /// Maximum cumulative string and `Bytes` payload bytes per call. Default: `16 MiB`.
    pub max_bytes: usize,
    /// Maximum own enumerable keys permitted on any single object. Default: `16_384`.
    pub max_object_keys: usize,
    /// Maximum simultaneously live [`JsFunctionHandle`] slots per runtime. Default: `65_536`.
    pub max_captured_functions: usize,
}

impl HostMarshalLimits {
    /// Default maximum nesting depth.
    pub const DEFAULT_MAX_DEPTH: usize = 64;
    /// Default maximum values per marshaling call.
    pub const DEFAULT_MAX_VALUES: usize = 65_536;
    /// Default maximum cumulative payload bytes per marshaling call (16 MiB).
    pub const DEFAULT_MAX_BYTES: usize = 16 * 1024 * 1024;
    /// Default maximum own keys on any single object.
    pub const DEFAULT_MAX_OBJECT_KEYS: usize = 16_384;
    /// Default maximum live captured function handles per runtime.
    pub const DEFAULT_MAX_CAPTURED_FUNCTIONS: usize = 65_536;

    /// Creates limits initialized to the bounded spec defaults.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_depth: Self::DEFAULT_MAX_DEPTH,
            max_values: Self::DEFAULT_MAX_VALUES,
            max_bytes: Self::DEFAULT_MAX_BYTES,
            max_object_keys: Self::DEFAULT_MAX_OBJECT_KEYS,
            max_captured_functions: Self::DEFAULT_MAX_CAPTURED_FUNCTIONS,
        }
    }

    /// Sets [`Self::max_depth`].
    #[must_use]
    pub const fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Sets [`Self::max_values`].
    #[must_use]
    pub const fn with_max_values(mut self, max_values: usize) -> Self {
        self.max_values = max_values;
        self
    }

    /// Sets [`Self::max_bytes`].
    #[must_use]
    pub const fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Sets [`Self::max_object_keys`].
    #[must_use]
    pub const fn with_max_object_keys(mut self, max_object_keys: usize) -> Self {
        self.max_object_keys = max_object_keys;
        self
    }

    /// Sets [`Self::max_captured_functions`].
    #[must_use]
    pub const fn with_max_captured_functions(mut self, max_captured_functions: usize) -> Self {
        self.max_captured_functions = max_captured_functions;
        self
    }
}

impl Default for HostMarshalLimits {
    fn default() -> Self {
        Self::new()
    }
}

/// Structured error returned by host plugin operations to JavaScript.
#[derive(Debug, Clone, PartialEq)]
pub struct HostError {
    /// JavaScript `error.name` (defaults to `"Error"`, `"VaelError"` for
    /// [`Self::with_code`], `"TypeError"`, or `"RangeError"`).
    pub name: String,
    /// Optional structured error code (for example `"TASK_FAILED"`), compatible
    /// with `vael:error` conventions.
    pub code: Option<String>,
    /// Human-readable error message.
    pub message: String,
    /// Optional structured metadata attached to the thrown JS error.
    pub meta: Option<BTreeMap<String, HostValue>>,
}

impl HostError {
    /// Creates an error named `"Error"` with the given message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            name: "Error".to_string(),
            code: None,
            message: message.into(),
            meta: None,
        }
    }

    /// Creates a coded error named `"VaelError"` matching `vael:error` conventions.
    #[must_use]
    pub fn with_code(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            name: "VaelError".to_string(),
            code: Some(code.into()),
            message: message.into(),
            meta: None,
        }
    }

    /// Creates an error named `"TypeError"`.
    #[must_use]
    pub fn type_error(message: impl Into<String>) -> Self {
        Self {
            name: "TypeError".to_string(),
            code: None,
            message: message.into(),
            meta: None,
        }
    }

    /// Creates an error named `"RangeError"`.
    #[must_use]
    pub fn range_error(message: impl Into<String>) -> Self {
        Self {
            name: "RangeError".to_string(),
            code: None,
            message: message.into(),
            meta: None,
        }
    }

    /// Overrides the error's JavaScript `name` property.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Attaches structured metadata (`meta`) to this error.
    #[must_use]
    pub fn with_meta(mut self, meta: BTreeMap<String, HostValue>) -> Self {
        self.meta = Some(meta);
        self
    }

    /// Inserts a single metadata entry into [`Self::meta`], creating the map if absent.
    #[must_use]
    pub fn with_meta_entry(mut self, key: impl Into<String>, value: impl Into<HostValue>) -> Self {
        self.meta
            .get_or_insert_with(BTreeMap::new)
            .insert(key.into(), value.into());
        self
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.code {
            Some(code) => write!(f, "{} [{code}]: {}", self.name, self.message),
            None => write!(f, "{}: {}", self.name, self.message),
        }
    }
}

impl std::error::Error for HostError {}

impl From<String> for HostError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for HostError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

/// Invocation metadata passed to synchronous and asynchronous host operations.
///
/// Intentionally omits any `&mut Runtime` or JS engine handle so host ops cannot
/// synchronously re-enter JavaScript while the engine lock or context borrow is
/// held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCallContext {
    module_specifier: Arc<str>,
    op_name: Arc<str>,
    marshal_limits: HostMarshalLimits,
}

impl HostCallContext {
    /// Creates a new call context for `(module_specifier, op_name)` under `marshal_limits`.
    #[must_use]
    pub fn new(
        module_specifier: impl Into<Arc<str>>,
        op_name: impl Into<Arc<str>>,
        marshal_limits: HostMarshalLimits,
    ) -> Self {
        Self {
            module_specifier: module_specifier.into(),
            op_name: op_name.into(),
            marshal_limits,
        }
    }

    /// Canonical specifier of the [`HostModule`] being invoked (e.g. `"vael:tasks"`).
    #[must_use]
    pub fn module_specifier(&self) -> &str {
        &self.module_specifier
    }

    /// Name of the host operation being invoked (e.g. `"registerTask"`).
    #[must_use]
    pub fn op_name(&self) -> &str {
        &self.op_name
    }

    /// Resource limits active for this runtime's value marshaling boundary.
    #[must_use]
    pub const fn marshal_limits(&self) -> &HostMarshalLimits {
        &self.marshal_limits
    }
}

/// Boxed `Send + 'static` future returned by asynchronous host operations.
pub type HostAsyncFuture =
    Pin<Box<dyn Future<Output = Result<HostValue, HostError>> + Send + 'static>>;

/// Shared thread-safe handler signature for synchronous host operations.
pub type HostSyncFn = Arc<
    dyn Fn(&HostCallContext, Vec<HostValue>) -> Result<HostValue, HostError>
        + Send
        + Sync
        + 'static,
>;

/// Shared thread-safe handler signature for asynchronous host operations.
pub type HostAsyncFn =
    Arc<dyn Fn(&HostCallContext, Vec<HostValue>) -> HostAsyncFuture + Send + Sync + 'static>;

/// Errors produced when validating a [`HostModule`], its specifier, its
/// operations, or a set of registered host modules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostModuleValidationError {
    /// The module specifier is malformed (empty, missing scheme, bad characters,
    /// empty path segment, or path traversal).
    InvalidSpecifier {
        /// The offending module specifier.
        specifier: String,
        /// Human-readable reason the specifier was rejected.
        reason: String,
    },
    /// The module specifier uses a reserved scheme (`file:`, `http:`, `https:`,
    /// `data:`, `blob:`, `npm:`, `jsr:`, `gh:`, `github:`, `github-pkg:`, `node:`, or
    /// `vael-host-native:`).
    ReservedScheme {
        /// The offending module specifier.
        specifier: String,
        /// The reserved scheme prefix (without `:`).
        scheme: String,
    },
    /// A registered op/export name is not a valid ECMAScript identifier or is a
    /// reserved/hazardous identifier.
    InvalidOpName {
        /// Specifier of the module defining the op.
        specifier: String,
        /// The invalid op/export name.
        op_name: String,
        /// Human-readable reason the op name was rejected.
        reason: String,
    },
    /// A module registered the same op name as both synchronous and asynchronous.
    DuplicateOpName {
        /// Specifier of the module defining the duplicate op.
        specifier: String,
        /// The colliding op/export name.
        op_name: String,
    },
    /// A [`HostModule`] collides with an active built-in module without
    /// [`HostModule::allow_override_builtin`]`(true)`.
    BuiltinCollision {
        /// The colliding built-in specifier.
        specifier: String,
    },
    /// Two [`HostModule`]s in the same registration batch share the same specifier.
    DuplicateModule {
        /// The duplicated module specifier.
        specifier: String,
    },
}

impl HostModuleValidationError {
    /// Returns the specifier associated with this validation error.
    #[must_use]
    pub fn specifier(&self) -> &str {
        match self {
            Self::InvalidSpecifier { specifier, .. }
            | Self::ReservedScheme { specifier, .. }
            | Self::InvalidOpName { specifier, .. }
            | Self::DuplicateOpName { specifier, .. }
            | Self::BuiltinCollision { specifier }
            | Self::DuplicateModule { specifier } => specifier,
        }
    }
}

impl fmt::Display for HostModuleValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSpecifier { specifier, reason } => {
                write!(f, "invalid host module specifier `{specifier}`: {reason}")
            }
            Self::ReservedScheme { specifier, scheme } => write!(
                f,
                "host module specifier `{specifier}` uses reserved scheme `{scheme}:`"
            ),
            Self::InvalidOpName {
                specifier,
                op_name,
                reason,
            } => write!(
                f,
                "invalid host op name `{op_name}` in module `{specifier}`: {reason}"
            ),
            Self::DuplicateOpName { specifier, op_name } => write!(
                f,
                "duplicate host op name `{op_name}` registered as both sync and async in `{specifier}`"
            ),
            Self::BuiltinCollision { specifier } => write!(
                f,
                "host module `{specifier}` collides with an active built-in module without `allow_override_builtin(true)`"
            ),
            Self::DuplicateModule { specifier } => {
                write!(f, "duplicate host module registration for `{specifier}`")
            }
        }
    }
}

impl std::error::Error for HostModuleValidationError {}

/// Validates an embedder [`HostModule`] specifier.
///
/// Accepts:
/// - `vael:<name>` where `<name>` consists of non-empty `/`-separated segments
///   of lowercase ASCII letters, digits, and hyphens (`[a-z0-9-]+`).
/// - Custom `<scheme>:<path>` where `<scheme>` is `[a-z][a-z0-9-]*` (not in the
///   reserved scheme set) and `<path>` consists of non-empty `/`-separated
///   segments without `.` / `..`, percent-encoding, control characters, or
///   whitespace.
///
/// Rejects `"vael-host-native:*"`, `"file:"`, `"http:"`, `"https:"`, `"data:"`,
/// `"blob:"`, `"npm:"`, `"jsr:"`, `"gh:"`, `"github:"`, `"github-pkg:"`, and `"node:"`.
pub fn validate_host_specifier(specifier: &str) -> Result<(), HostModuleValidationError> {
    let invalid = |reason: &str| HostModuleValidationError::InvalidSpecifier {
        specifier: specifier.to_string(),
        reason: reason.to_string(),
    };

    if specifier.is_empty() {
        return Err(invalid("specifier cannot be empty"));
    }
    if specifier.chars().any(char::is_control) {
        return Err(invalid("specifier must not contain control characters"));
    }

    let Some((scheme, path)) = specifier.split_once(':') else {
        return Err(invalid("specifier must have `<scheme>:<path>` form"));
    };

    if scheme.is_empty() {
        return Err(invalid("scheme prefix before `:` cannot be empty"));
    }
    let mut scheme_bytes = scheme.bytes();
    let Some(first) = scheme_bytes.next() else {
        return Err(invalid("scheme cannot be empty"));
    };
    if !first.is_ascii_lowercase()
        || !scheme_bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(invalid(
            "scheme must start with a lowercase ASCII letter and contain only `[a-z0-9-]`",
        ));
    }

    if RESERVED_HOST_SCHEMES.contains(&scheme) {
        return Err(HostModuleValidationError::ReservedScheme {
            specifier: specifier.to_string(),
            scheme: scheme.to_string(),
        });
    }

    if specifier.chars().any(char::is_whitespace) {
        return Err(invalid("specifier must not contain whitespace"));
    }
    if specifier.contains('%') {
        return Err(invalid("specifier must not contain percent-encoding"));
    }
    if specifier.contains('\\') || specifier.contains('?') || specifier.contains('#') {
        return Err(invalid(
            "specifier must not contain backslashes, query strings, or fragments",
        ));
    }

    if path.is_empty() {
        return Err(invalid("module path after `:` cannot be empty"));
    }
    if path.starts_with('/') || path.ends_with('/') {
        return Err(invalid("module path must not start or end with `/`"));
    }
    if path.contains("..") {
        return Err(invalid("module path must not contain `..`"));
    }

    for segment in path.split('/') {
        if segment.is_empty() {
            return Err(invalid("module path must not contain empty segments"));
        }
        if segment == "." || segment == ".." {
            return Err(invalid(
                "module path must not contain `.` or `..` traversal segments",
            ));
        }
        if scheme == "vael" {
            if !segment
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(invalid(
                    "`vael:` module segments must use only lowercase ASCII letters, digits, and `-`",
                ));
            }
        } else if !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        {
            return Err(invalid(
                "custom scheme path segments may contain only ASCII letters, digits, `-`, `_`, and `.`",
            ));
        }
    }

    Ok(())
}

/// Validates that `op_name` is a safe ECMAScript identifier for a host export
/// within `specifier`.
///
/// Accepts ASCII identifiers matching `[A-Za-z_$][A-Za-z0-9_$]*` and rejects
/// ECMAScript keywords, strict-mode reserved words, and hazardous names such as
/// `default`, `eval`, `arguments`, `__proto__`, `constructor`, and `prototype`.
pub fn validate_host_op_name(
    specifier: &str,
    op_name: &str,
) -> Result<(), HostModuleValidationError> {
    let invalid = |reason: &str| HostModuleValidationError::InvalidOpName {
        specifier: specifier.to_string(),
        op_name: op_name.to_string(),
        reason: reason.to_string(),
    };

    let mut bytes = op_name.bytes();
    let Some(first) = bytes.next() else {
        return Err(invalid("op name cannot be empty"));
    };
    let valid_start = first.is_ascii_alphabetic() || first == b'_' || first == b'$';
    let valid_rest = bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$');
    if !valid_start || !valid_rest {
        return Err(invalid("op name must match `[A-Za-z_$][A-Za-z0-9_$]*`"));
    }

    if DISALLOWED_JS_OP_NAMES.contains(&op_name) {
        return Err(invalid(
            "op name is a reserved JavaScript keyword or restricted property identifier",
        ));
    }

    Ok(())
}

/// Validates a collection of [`HostModule`] registrations together against
/// `active_builtins`.
///
/// Enforces per-module specifier and op validation, rejects duplicate
/// [`HostModule`] specifiers, and rejects any module whose specifier matches
/// `active_builtins` unless [`HostModule::allows_override_builtin`] is `true`.
pub fn validate_host_modules<'a, M, B, S>(
    modules: M,
    active_builtins: B,
) -> Result<(), HostModuleValidationError>
where
    M: IntoIterator<Item = &'a HostModule>,
    B: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let builtins: Vec<String> = active_builtins
        .into_iter()
        .map(|s| s.as_ref().to_owned())
        .collect();
    let mut seen = BTreeSet::new();

    for module in modules {
        module.validate()?;
        if !seen.insert(module.specifier()) {
            return Err(HostModuleValidationError::DuplicateModule {
                specifier: module.specifier().to_string(),
            });
        }
        module.check_builtin_collision(&builtins)?;
    }

    Ok(())
}

/// Declarative definition of an embedder-provided ECMAScript module backed by
/// synchronous and/or asynchronous Rust host functions.
#[derive(Clone)]
pub struct HostModule {
    specifier: String,
    allow_override_builtin: bool,
    sync_fns: BTreeMap<String, HostSyncFn>,
    async_fns: BTreeMap<String, HostAsyncFn>,
    esm_wrapper: Option<String>,
}

impl HostModule {
    /// Creates a new [`HostModule`] registered at `specifier` (for example
    /// `"vael:tasks"` or `"hearth:inventory"`).
    ///
    /// Built-in overrides are disabled by default (`allow_override_builtin = false`).
    #[must_use]
    pub fn new(specifier: impl Into<String>) -> Self {
        Self {
            specifier: specifier.into(),
            allow_override_builtin: false,
            sync_fns: BTreeMap::new(),
            async_fns: BTreeMap::new(),
            esm_wrapper: None,
        }
    }

    /// Registers a synchronous host operation exported under `name`.
    #[must_use]
    pub fn with_sync_fn<F>(mut self, name: impl Into<String>, f: F) -> Self
    where
        F: Fn(&HostCallContext, Vec<HostValue>) -> Result<HostValue, HostError>
            + Send
            + Sync
            + 'static,
    {
        self.sync_fns.insert(name.into(), Arc::new(f));
        self
    }

    /// Registers an asynchronous host operation exported under `name`, returning
    /// a `Send + 'static` future whose outcome resolves or rejects a JS `Promise`.
    #[must_use]
    pub fn with_async_fn<F, Fut>(mut self, name: impl Into<String>, f: F) -> Self
    where
        F: Fn(&HostCallContext, Vec<HostValue>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HostValue, HostError>> + Send + 'static,
    {
        self.async_fns.insert(
            name.into(),
            Arc::new(move |ctx, args| Box::pin(f(ctx, args))),
        );
        self
    }

    /// Sets an optional custom ECMAScript wrapper module source executed as the
    /// public entry module for [`Self::specifier`].
    ///
    /// Inside the wrapper, embedder code can import raw native ops from
    /// [`Self::native_specifier`] (`"vael-host-native:<specifier>"`).
    #[must_use]
    pub fn with_esm_wrapper(mut self, source: impl Into<String>) -> Self {
        self.esm_wrapper = Some(source.into());
        self
    }

    /// Explicitly permits replacing an active built-in module (such as
    /// `"vael:cron"`).
    ///
    /// Defaults to `false` (fail-closed).
    #[must_use]
    pub const fn allow_override_builtin(mut self, allow: bool) -> Self {
        self.allow_override_builtin = allow;
        self
    }

    /// Returns the registered module specifier.
    #[must_use]
    pub fn specifier(&self) -> &str {
        &self.specifier
    }

    /// Returns the registered synchronous host operations keyed by export name.
    #[must_use]
    pub const fn sync_fns(&self) -> &BTreeMap<String, HostSyncFn> {
        &self.sync_fns
    }

    /// Returns the registered asynchronous host operations keyed by export name.
    #[must_use]
    pub const fn async_fns(&self) -> &BTreeMap<String, HostAsyncFn> {
        &self.async_fns
    }

    /// Returns the optional custom ESM wrapper source, if configured.
    #[must_use]
    pub fn esm_wrapper(&self) -> Option<&str> {
        self.esm_wrapper.as_deref()
    }

    /// Returns whether this module is explicitly permitted to override an
    /// active built-in module.
    #[must_use]
    pub const fn allows_override_builtin(&self) -> bool {
        self.allow_override_builtin
    }

    /// Returns the internal native bridge specifier `"vael-host-native:<specifier>"`.
    #[must_use]
    pub fn native_specifier(&self) -> String {
        format!("{NATIVE_HOST_SCHEME_PREFIX}{}", self.specifier)
    }

    /// Generates a default ESM wrapper module source that directly re-exports
    /// all registered sync and async operations from [`Self::native_specifier`].
    ///
    /// Runtimes use this when [`Self::esm_wrapper`] is `None` so embedders do
    /// not have to write boilerplate JS when direct named exports suffice.
    #[must_use]
    pub fn generate_default_esm_wrapper(&self) -> String {
        let mut names = BTreeSet::new();
        for name in self.sync_fns.keys() {
            names.insert(name.as_str());
        }
        for name in self.async_fns.keys() {
            names.insert(name.as_str());
        }

        if names.is_empty() {
            return "export {};\n".to_string();
        }

        let native = self.native_specifier();
        let escaped_native = native.replace('\\', "\\\\").replace('"', "\\\"");
        let export_list: Vec<&str> = names.into_iter().collect();
        format!(
            "export {{ {} }} from \"{escaped_native}\";\n",
            export_list.join(", ")
        )
    }

    /// Validates this module's specifier, op names, and absence of sync/async
    /// op name collisions.
    pub fn validate(&self) -> Result<(), HostModuleValidationError> {
        validate_host_specifier(&self.specifier)?;

        for name in self.sync_fns.keys() {
            validate_host_op_name(&self.specifier, name)?;
            if self.async_fns.contains_key(name) {
                return Err(HostModuleValidationError::DuplicateOpName {
                    specifier: self.specifier.clone(),
                    op_name: name.clone(),
                });
            }
        }
        for name in self.async_fns.keys() {
            validate_host_op_name(&self.specifier, name)?;
        }

        Ok(())
    }

    /// Validates this module and checks that it does not collide with
    /// `active_builtins` unless [`Self::allows_override_builtin`] is `true`.
    pub fn validate_against_builtins<B, S>(
        &self,
        active_builtins: B,
    ) -> Result<(), HostModuleValidationError>
    where
        B: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.validate()?;
        let builtins: Vec<String> = active_builtins
            .into_iter()
            .map(|s| s.as_ref().to_owned())
            .collect();
        self.check_builtin_collision(&builtins)
    }

    fn check_builtin_collision(
        &self,
        active_builtins: &[String],
    ) -> Result<(), HostModuleValidationError> {
        if self.allow_override_builtin {
            return Ok(());
        }

        let is_vael_scheme = self.specifier.starts_with("vael:");
        let collides = active_builtins.iter().any(|builtin| {
            if is_vael_scheme {
                builtin.eq_ignore_ascii_case(&self.specifier)
            } else {
                builtin == &self.specifier
            }
        });

        if collides {
            return Err(HostModuleValidationError::BuiltinCollision {
                specifier: self.specifier.clone(),
            });
        }
        Ok(())
    }
}

impl fmt::Debug for HostModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sync_names: Vec<&str> = self.sync_fns.keys().map(String::as_str).collect();
        let async_names: Vec<&str> = self.async_fns.keys().map(String::as_str).collect();
        f.debug_struct("HostModule")
            .field("specifier", &self.specifier)
            .field("allow_override_builtin", &self.allow_override_builtin)
            .field("sync_fns", &sync_names)
            .field("async_fns", &async_names)
            .field("has_esm_wrapper", &self.esm_wrapper.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn types_are_send_and_sync() {
        assert_send_sync::<JsFunctionHandle>();
        assert_send_sync::<HostBigInt>();
        assert_send_sync::<HostValue>();
        assert_send_sync::<HostMarshalLimits>();
        assert_send_sync::<HostError>();
        assert_send_sync::<HostCallContext>();
        assert_send_sync::<HostModule>();
        assert_send_sync::<HostModuleValidationError>();
    }

    #[test]
    fn js_function_handle_invariants_and_formatting() {
        assert_eq!(JsFunctionHandle::from_raw(0), None);
        let h1 = JsFunctionHandle::from_raw(1).expect("non-zero handle");
        let h2 = JsFunctionHandle::from_raw(42).expect("non-zero handle");
        let nz = NonZeroU64::new(7).expect("non-zero");
        let h3 = JsFunctionHandle::from_non_zero(nz);

        assert_eq!(h1.id(), 1);
        assert_eq!(h1.as_raw(), 1);
        assert_eq!(h3.as_non_zero(), nz);
        assert!(h1 < h2);
        assert_eq!(h2.to_string(), "JsFunctionHandle(42)");

        let mut set = HashSet::new();
        set.insert(h1);
        set.insert(h2);
        assert!(set.contains(&h1));
        assert!(!set.contains(&h3));
    }

    #[test]
    fn host_bigint_constructors_parsing_and_numeric_ordering() {
        let a = HostBigInt::from_i64(-9_007_199_254_740_993);
        let b = HostBigInt::from_u64(u64::MAX);
        let c = HostBigInt::from_i128(i128::MIN);
        let d = HostBigInt::from_u128(u128::MAX);

        assert_eq!(a.to_i64(), Some(-9_007_199_254_740_993));
        assert_eq!(b.to_i64(), None);
        assert_eq!(b.to_u64(), Some(u64::MAX));
        assert_eq!(c.to_i128(), Some(i128::MIN));
        assert_eq!(d.to_i128(), None);
        assert_eq!(d.to_u128(), Some(u128::MAX));

        assert_eq!(HostBigInt::parse_decimal("-0").unwrap().as_decimal(), "0");
        assert_eq!(HostBigInt::parse_decimal("+000").unwrap().as_decimal(), "0");
        assert_eq!(
            HostBigInt::parse_decimal("+0042").unwrap().as_decimal(),
            "42"
        );
        assert_eq!(
            HostBigInt::parse_decimal("-0042").unwrap().as_decimal(),
            "-42"
        );
        assert!(HostBigInt::parse_decimal("0").unwrap().is_zero());
        assert!(!HostBigInt::parse_decimal("0").unwrap().is_negative());
        assert!(HostBigInt::parse_decimal("-1").unwrap().is_negative());

        for bad in ["", "-", "+", "12a", " 12", "12_000", "1.5"] {
            assert!(HostBigInt::parse_decimal(bad).is_err(), "{bad}");
        }

        // Numeric ordering, not ASCII string ordering
        let n100 = HostBigInt::from_i64(-100);
        let n2 = HostBigInt::from_i64(-2);
        let zero = HostBigInt::from_i64(0);
        let p2 = HostBigInt::from_i64(2);
        let p100 = HostBigInt::from_i64(100);
        assert!(n100 < n2);
        assert!(n2 < zero);
        assert!(zero < p2);
        assert!(p2 < p100);
    }

    #[test]
    fn host_value_from_impls_and_accessors() {
        assert!(HostValue::Undefined.is_undefined());
        assert!(HostValue::Undefined.is_null_or_undefined());
        assert!(!HostValue::Undefined.is_null());

        assert!(HostValue::Null.is_null());
        assert!(HostValue::Null.is_null_or_undefined());
        assert!(!HostValue::Null.is_undefined());

        assert_eq!(HostValue::from(true).as_bool(), Some(true));
        assert_eq!(HostValue::from(7_i8).as_i64(), Some(7));
        assert_eq!(HostValue::from(-8_i16).as_i64(), Some(-8));
        assert_eq!(HostValue::from(42_i32).as_i64(), Some(42));
        assert_eq!(HostValue::from(99_i64).as_i64(), Some(99));
        assert_eq!(HostValue::from(3_u8).as_i64(), Some(3));
        assert_eq!(HostValue::from(4_u16).as_i64(), Some(4));
        assert_eq!(HostValue::from(5_u32).as_i64(), Some(5));
        assert_eq!(HostValue::from(42_i64).as_f64(), Some(42.0));
        assert_eq!(HostValue::from(1.5_f32).as_f64(), Some(1.5));
        assert_eq!(HostValue::from(2.25_f64).as_f64(), Some(2.25));

        let bi = HostBigInt::from_i128(123_456_789_012_345_678_901);
        assert_eq!(HostValue::from(bi.clone()).as_bigint(), Some(&bi));

        assert_eq!(HostValue::from("hello").as_str(), Some("hello"));
        assert_eq!(HostValue::from("world".to_string()).as_str(), Some("world"));
        assert_eq!(
            HostValue::from(&[1_u8, 2, 3][..]).as_bytes(),
            Some(&[1, 2, 3][..])
        );
        assert_eq!(HostValue::from(vec![4_u8, 5]).as_bytes(), Some(&[4, 5][..]));

        let arr = HostValue::from(vec![HostValue::from(1), HostValue::from("two")]);
        assert_eq!(arr.as_array().map(<[HostValue]>::len), Some(2));

        let mut map = BTreeMap::new();
        map.insert("k".to_string(), HostValue::from(true));
        let obj = HostValue::from(map);
        assert_eq!(
            obj.as_object().and_then(|m| m.get("k")),
            Some(&HostValue::Bool(true))
        );

        let handle = JsFunctionHandle::from_raw(9).unwrap();
        assert_eq!(HostValue::from(handle).as_function(), Some(handle));
        assert_eq!(HostValue::from(true).as_str(), None);
        assert_eq!(HostValue::from("x").as_bool(), None);
        assert_eq!(HostValue::from(1.5).as_i64(), None);
        assert_eq!(HostValue::from("x").as_f64(), None);
        assert_eq!(HostValue::from("x").as_bytes(), None);
        assert_eq!(HostValue::from("x").as_array(), None);
        assert_eq!(HostValue::from("x").as_object(), None);
        assert_eq!(HostValue::from("x").as_function(), None);
    }

    #[test]
    fn host_marshal_limits_defaults_and_builders() {
        let defaults = HostMarshalLimits::default();
        assert_eq!(defaults.max_depth, 64);
        assert_eq!(defaults.max_values, 65_536);
        assert_eq!(defaults.max_bytes, 16 * 1024 * 1024);
        assert_eq!(defaults.max_object_keys, 16_384);
        assert_eq!(defaults.max_captured_functions, 65_536);

        let custom = HostMarshalLimits::new()
            .with_max_depth(16)
            .with_max_values(1024)
            .with_max_bytes(4096)
            .with_max_object_keys(128)
            .with_max_captured_functions(32);
        assert_eq!(custom.max_depth, 16);
        assert_eq!(custom.max_values, 1024);
        assert_eq!(custom.max_bytes, 4096);
        assert_eq!(custom.max_object_keys, 128);
        assert_eq!(custom.max_captured_functions, 32);
    }

    #[test]
    fn host_error_constructors_formatting_and_conversions() {
        let err = HostError::new("boom");
        assert_eq!(err.name, "Error");
        assert_eq!(err.code, None);
        assert_eq!(err.message, "boom");
        assert_eq!(err.to_string(), "Error: boom");

        let coded =
            HostError::with_code("TASK_FAILED", "step exited 1").with_meta_entry("exitCode", 1_i64);
        assert_eq!(coded.name, "VaelError");
        assert_eq!(coded.code.as_deref(), Some("TASK_FAILED"));
        assert_eq!(coded.to_string(), "VaelError [TASK_FAILED]: step exited 1");
        assert_eq!(
            coded.meta.as_ref().and_then(|m| m.get("exitCode")),
            Some(&HostValue::Int(1))
        );

        let type_err = HostError::type_error("expected string");
        assert_eq!(type_err.name, "TypeError");
        let range_err = HostError::range_error("out of bounds").with_name("CustomRange");
        assert_eq!(range_err.name, "CustomRange");

        let mut meta = BTreeMap::new();
        meta.insert("detail".to_string(), HostValue::from("x"));
        let with_meta = HostError::from("oops").with_meta(meta);
        assert_eq!(with_meta.meta.as_ref().map(BTreeMap::len), Some(1));
        assert_eq!(HostError::from("str".to_string()).message, "str");
    }

    #[test]
    fn host_module_builder_and_default_esm_wrapper() {
        let empty = HostModule::new("hearth:empty");
        assert_eq!(empty.specifier(), "hearth:empty");
        assert_eq!(empty.native_specifier(), "vael-host-native:hearth:empty");
        assert!(!empty.allows_override_builtin());
        assert_eq!(empty.esm_wrapper(), None);
        assert_eq!(empty.generate_default_esm_wrapper(), "export {};\n");

        let module = HostModule::new("vael:tasks")
            .with_sync_fn("registerTask", |ctx, args| {
                assert_eq!(ctx.module_specifier(), "vael:tasks");
                assert_eq!(ctx.op_name(), "registerTask");
                assert_eq!(ctx.marshal_limits().max_depth, 64);
                Ok(HostValue::from(args.len() as i64))
            })
            .with_async_fn("execCommand", |ctx, _args| {
                let spec = ctx.module_specifier().to_owned();
                async move { Ok(HostValue::String(spec)) }
            });

        assert_eq!(module.sync_fns().len(), 1);
        assert_eq!(module.async_fns().len(), 1);
        assert_eq!(
            module.generate_default_esm_wrapper(),
            "export { execCommand, registerTask } from \"vael-host-native:vael:tasks\";\n"
        );

        let ctx = HostCallContext::new("vael:tasks", "registerTask", HostMarshalLimits::default());
        let res = (module.sync_fns()["registerTask"])(&ctx, vec![HostValue::Null]).unwrap();
        assert_eq!(res, HostValue::Int(1));

        let custom = HostModule::new("vael:cron")
            .allow_override_builtin(true)
            .with_esm_wrapper("export const custom = true;");
        assert!(custom.allows_override_builtin());
        assert_eq!(custom.esm_wrapper(), Some("export const custom = true;"));
    }

    #[test]
    fn specifier_validation_accepts_valid_and_rejects_invalid_or_reserved() {
        for valid in [
            "vael:tasks",
            "vael:fmt/strip-ansi-code",
            "vael:v2/run-1",
            "hearth:tasks",
            "hearth:inventory/v1.beta_2",
            "acme-app:plugin",
        ] {
            assert!(
                validate_host_specifier(valid).is_ok(),
                "expected `{valid}` to be valid"
            );
        }

        for reserved in [
            "vael-host-native:vael:tasks",
            "file:///etc/passwd",
            "http://example.com/a.js",
            "https://example.com/a.js",
            "data:text/javascript,export default 1",
            "blob:https://example.com/123",
            "npm:lodash",
            "jsr:@std/path",
            "gh:owner/repo",
            "github:owner/repo",
            "github-pkg:owner/repo",
            "node:fs",
        ] {
            let err = validate_host_specifier(reserved).expect_err(reserved);
            assert!(
                matches!(err, HostModuleValidationError::ReservedScheme { .. }),
                "expected ReservedScheme for `{reserved}`, got {err:?}"
            );
        }

        for invalid in [
            "",
            "bare",
            "./relative.js",
            "/abs/path.js",
            ":empty-scheme",
            "VAEL:tasks",
            "vael:",
            "vael:/leading",
            "vael:trailing/",
            "vael:a//b",
            "vael:../escape",
            "vael:a/../b",
            "vael:a..b",
            "vael:.",
            "vael:Upper",
            "vael:under_score",
            "vael:a%20b",
            "vael:a?b",
            "vael:a#b",
            "vael:a\nb",
            "vael:a b",
            "hearth:",
            "hearth:../escape",
            "hearth:a//b",
            "hearth:a%2fb",
            "hearth:a\\b",
        ] {
            assert!(
                validate_host_specifier(invalid).is_err(),
                "expected `{invalid}` to be rejected"
            );
        }
    }

    #[test]
    fn op_name_validation_and_duplicate_op_rejection() {
        for valid in ["run", "registerTask", "_internal", "$helper1", "v2_init"] {
            assert!(
                validate_host_op_name("vael:tasks", valid).is_ok(),
                "expected `{valid}` to be valid"
            );
        }

        for invalid in [
            "",
            "1bad",
            "kebab-case",
            "with space",
            "default",
            "class",
            "function",
            "await",
            "eval",
            "arguments",
            "__proto__",
            "constructor",
            "prototype",
        ] {
            let err = validate_host_op_name("vael:tasks", invalid).expect_err(invalid);
            assert!(
                matches!(err, HostModuleValidationError::InvalidOpName { .. }),
                "expected InvalidOpName for `{invalid}`, got {err:?}"
            );
        }

        let colliding = HostModule::new("vael:tasks")
            .with_sync_fn("exec", |_, _| Ok(HostValue::Undefined))
            .with_async_fn("exec", |_, _| async { Ok(HostValue::Undefined) });
        assert!(matches!(
            colliding.validate(),
            Err(HostModuleValidationError::DuplicateOpName { .. })
        ));
    }

    #[test]
    fn builtin_collision_fail_closed_vs_opt_in_and_duplicates() {
        let builtins = ["vael:cron", "vael:fs", "vael:console"];

        let fail_closed =
            HostModule::new("vael:cron").with_sync_fn("schedule", |_, _| Ok(HostValue::Undefined));
        assert_eq!(
            fail_closed.validate_against_builtins(builtins),
            Err(HostModuleValidationError::BuiltinCollision {
                specifier: "vael:cron".to_string(),
            })
        );

        let opt_in = HostModule::new("vael:cron")
            .allow_override_builtin(true)
            .with_sync_fn("schedule", |_, _| Ok(HostValue::Undefined));
        assert!(opt_in.validate_against_builtins(builtins).is_ok());

        let custom = HostModule::new("vael:tasks")
            .with_sync_fn("registerTask", |_, _| Ok(HostValue::Undefined));
        assert!(validate_host_modules([&opt_in, &custom], builtins).is_ok());

        let dup_a = HostModule::new("hearth:tasks");
        let dup_b = HostModule::new("hearth:tasks");
        let dup_err = validate_host_modules([&dup_a, &dup_b], builtins).unwrap_err();
        assert_eq!(
            dup_err,
            HostModuleValidationError::DuplicateModule {
                specifier: "hearth:tasks".to_string(),
            }
        );
        assert_eq!(dup_err.specifier(), "hearth:tasks");
        assert!(dup_err.to_string().contains("duplicate"));

        // Verify BTreeSet and HashSet inputs work ergonomically for active_builtins.
        let builtin_btree: BTreeSet<String> = ["vael:cron".to_string()].into_iter().collect();
        assert!(
            fail_closed
                .validate_against_builtins(&builtin_btree)
                .is_err()
        );

        let builtin_hash: HashSet<&str> = ["vael:cron"].into_iter().collect();
        assert!(opt_in.validate_against_builtins(&builtin_hash).is_ok());
    }

    #[test]
    fn host_bigint_traits_and_error_traits_work() {
        let parsed: HostBigInt = "18446744073709551616".parse().unwrap();
        assert_eq!(parsed.to_string(), "18446744073709551616");
        assert_eq!(HostBigInt::from(-5_i64).to_i64(), Some(-5));
        assert_eq!(HostBigInt::from(5_u64).to_u64(), Some(5));
        assert_eq!(HostBigInt::from(-5_i128).to_i128(), Some(-5));
        assert_eq!(HostBigInt::from(5_u128).to_u128(), Some(5));

        assert_eq!(HostValue::MAX_SAFE_INTEGER, 9_007_199_254_740_991);
        assert_eq!(HostValue::MIN_SAFE_INTEGER, -9_007_199_254_740_991);

        let err: Box<dyn std::error::Error> = Box::new(HostError::new("fail"));
        assert_eq!(err.to_string(), "Error: fail");

        let val_err: Box<dyn std::error::Error> =
            Box::new(validate_host_specifier("vael:../bad").unwrap_err());
        assert!(val_err.to_string().contains("vael:../bad"));

        let module =
            HostModule::new("vael:demo").with_sync_fn("ping", |_, _| Ok(HostValue::from("pong")));
        let dbg = format!("{module:?}");
        assert!(dbg.contains("vael:demo"));
        assert!(dbg.contains("ping"));
    }
}
