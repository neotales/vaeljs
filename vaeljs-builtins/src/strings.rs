//! The engine-neutral `vael:strings` implementation.
//!
//! This module is Rust, not ECMAScript. Both runtimes bind these functions
//! directly: the V8 runtime installs them as native V8 function objects, and the
//! QuickJS runtime exports them from a native QuickJS module. There is no
//! JavaScript implementation and no JavaScript module wrapper in this crate.
//!
//! The functions operate on UTF-16 code units, not Rust `str` values. A
//! JavaScript string can contain a lone surrogate, and this module preserves
//! it: a lone surrogate is one code point that folds to itself and never
//! matches half of a surrogate pair. Indices are UTF-16 code unit offsets, like
//! `String.prototype.indexOf`, not Unicode code point offsets.
//!
//! Folded matching compares Unicode simple case-folding equivalence from the
//! generated table in `case_fold`. That is the same relation the previous
//! ECMAScript implementation obtained from the engine's `/iu`
//! canonicalization. It is locale-independent and is not a `toLowerCase()`
//! comparison: `"K"` equals U+212A KELVIN SIGN and `"s"` equals U+017F LATIN
//! SMALL LETTER LONG S, while `"ss"` does not equal `"ß"` (that is full
//! folding) and `"I"` does not equal U+0131 DOTLESS I. The table is Unicode
//! 16.0, the release the current V8 build's `/iu` canonicalization follows,
//! fixed at build time so both engines agree instead of following their own
//! Unicode release.
//!
//! Fold-equivalence is wider than ASCII case-insensitivity: confusable
//! code points such as U+017F (`ſ`), U+212A (`K`), U+212B (`Å`), and U+00B5
//! (`µ`) fold to ASCII or common letters. Do not use it as an allow-list,
//! identifier, or authentication check unless the ASCII-only option is set, and
//! note that comparison is not Unicode normalization: canonically equivalent
//! strings such as NFC `"é"` and NFD `"e\u{301}"` compare unequal unless
//! normalized first. `trim`, `trimStart`, and `trimEnd` treat `chars` as a
//! code-point cutset (not a prefix), `indexOfFold` rejects non-integer
//! `fromIndex` values instead of coercing, and a non-empty search never starts
//! inside a surrogate pair.
//!
//! The KMP scan examines the text and the search string linearly over the
//! fold-equivalence relation and uses O(search) extra memory plus the engine
//! adapter's fixed window, so a repeated prefix cannot make the scan
//! quadratic. `last_index_of_fold` stops as soon as no pending or future match
//! can begin at or before its limit, so a small limit does not scan or copy a
//! long tail. This is algorithmic scan work: the module bounds copied units and
//! retained window memory, not an engine's internal time for traversing a rope
//! or other non-flat string.
//!
//! With no `chars`, trimming is exactly JavaScript's `String.prototype.trim`,
//! `trimStart`, and `trimEnd`: that whitespace set contains U+FEFF and excludes
//! U+0085. It is deliberately not the Go-derived `vael:chars` `isSpace`. The
//! module has no host operation, no capability, and no I/O. It is not a
//! sandbox.

use std::cell::Cell;
use std::collections::HashSet;
use std::convert::Infallible;

use unicode_general_category::{GeneralCategory, get_general_category};

mod case_fold;
#[cfg(test)]
mod case_fold_test;

/// The canonical import specifier and registry key.
pub const SPECIFIER: &str = "vael:strings";

/// The named exports, in the module object's property order.
pub const EXPORTS: &[&str] = &[
    "equalFold",
    "startsWithFold",
    "endsWithFold",
    "indexOfFold",
    "lastIndexOfFold",
    "trim",
    "trimStart",
    "trimEnd",
];

/// The error message a binding reports when `text` is not a string.
pub const TEXT_MESSAGE: &str = "text must be a string";

/// The error message a binding reports when the second comparison argument is
/// not a string.
pub const OTHER_MESSAGE: &str = "other must be a string";

/// The error message a binding reports when `prefix` is not a string.
pub const PREFIX_MESSAGE: &str = "prefix must be a string";

/// The error message a binding reports when `suffix` is not a string.
pub const SUFFIX_MESSAGE: &str = "suffix must be a string";

/// The error message a binding reports when `search` is not a string.
pub const SEARCH_MESSAGE: &str = "search must be a string";

/// The error message a binding reports when `chars` is not a string.
pub const CHARS_MESSAGE: &str = "chars must be a string";

/// The error message a binding reports for a non-number `fromIndex`.
pub const FROM_INDEX_NOT_NUMBER: &str = "fromIndex must be a number";

/// The error message a binding reports for a non-integer `fromIndex`.
///
/// This is also the implementation marker the artifact scans look for: a build
/// with the `strings` feature cannot contain the Rust binding without this
/// string.
pub const FROM_INDEX_NOT_INTEGER: &str = "fromIndex must be an integer";

/// The error message a binding reports when a folded-search scratch allocation
/// would exceed the bounded native budget.
pub const SCRATCH_LIMIT_MESSAGE: &str = "search exceeds the maximum native scratch allocation";

/// Maximum bytes one operation may reserve in native scratch buffers.
///
/// The budget covers every simultaneously live buffer in one operation: the
/// copied UTF-16 needle, every engine read window, the three KMP arrays, the
/// trim cutset, and the trim result buffer.
pub const MAX_SCRATCH_BYTES: usize = 16 * 1024 * 1024;

/// Maximum UTF-16 code units copied into one native scratch buffer.
pub const MAX_SCRATCH_UNITS: usize = MAX_SCRATCH_BYTES / 2;

/// Bytes per pattern code point for the folded-search scratch arrays:
/// `u32` pattern, `u32` prefix function, and `usize` ring offsets.
const KMP_SCRATCH_BYTES_PER_CODE_POINT: usize =
    std::mem::size_of::<u32>() * 2 + std::mem::size_of::<usize>();

/// Maximum code points in a folded-search pattern before scratch allocation is
/// rejected; three arrays (pattern, prefix, ring) are retained.
const MAX_PATTERN_CODE_POINTS: usize = MAX_SCRATCH_BYTES / KMP_SCRATCH_BYTES_PER_CODE_POINT;

/// Tracks the combined bytes reserved by one operation across every live
/// scratch buffer.
///
/// Engine adapters charge their own buffers (needle copies and read windows)
/// and pass the same budget to the shared search and trim functions so the
/// combined live allocation cannot exceed [`MAX_SCRATCH_BYTES`].
#[derive(Debug, Default)]
pub struct ScratchBudget {
    used: Cell<usize>,
}

impl ScratchBudget {
    /// Creates an empty budget.
    #[must_use]
    pub const fn new() -> Self {
        Self { used: Cell::new(0) }
    }

    /// Returns the number of bytes still available in this budget.
    #[must_use]
    pub fn remaining(&self) -> usize {
        MAX_SCRATCH_BYTES - self.used.get()
    }

    /// Charges `bytes` against the budget.
    ///
    /// Returns `false` when the combined live allocation would exceed
    /// [`MAX_SCRATCH_BYTES`] or the byte count overflows.
    #[must_use = "a refused charge must be handled"]
    pub fn charge(&self, bytes: usize) -> bool {
        let used = self.used.get();
        match used.checked_add(bytes) {
            Some(total) if total <= MAX_SCRATCH_BYTES => {
                self.used.set(total);
                true
            }
            _ => false,
        }
    }

    /// Releases `bytes` previously charged against the budget.
    ///
    /// Adapters use this when an engine conversion buffer is dropped while
    /// the operation continues with its owned copy, so the budget tracks the
    /// current live peak rather than the lifetime high-water mark.
    pub fn release(&self, bytes: usize) {
        let used = self.used.get();
        self.used.set(used.saturating_sub(bytes));
    }
}

/// A scratch allocation was refused by the combined budget or allocator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScratchLimit;

/// The ways an index argument or scratch limit can be invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexError {
    /// The value is present but is not a JavaScript number.
    NotNumber,
    /// The value is a number but is not an integer; `NaN` is in this class.
    NotInteger,
    /// The folded search would allocate more native scratch than allowed.
    ScratchLimit,
}

impl IndexError {
    /// The message a binding reports for this error.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::NotNumber => FROM_INDEX_NOT_NUMBER,
            Self::NotInteger => FROM_INDEX_NOT_INTEGER,
            Self::ScratchLimit => SCRATCH_LIMIT_MESSAGE,
        }
    }
}

/// Clamps an optional `fromIndex` argument to `0..=length`.
///
/// `None` is an absent or `undefined` argument and uses `fallback`. `Infinity`
/// and `-Infinity` clamp like the corresponding `String.prototype` arguments.
/// Any other non-integer, including `NaN`, is [`IndexError::NotInteger`]; this
/// module does not coerce its arguments.
#[must_use = "an out-of-range index is a documented error"]
pub fn to_index(value: Option<f64>, length: usize, fallback: usize) -> Result<usize, IndexError> {
    let Some(value) = value else {
        return Ok(fallback);
    };
    if value == f64::INFINITY {
        return Ok(length);
    }
    if value == f64::NEG_INFINITY {
        return Ok(0);
    }
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(IndexError::NotInteger);
    }
    if value <= 0.0 {
        return Ok(0);
    }
    if value >= length as f64 {
        return Ok(length);
    }
    Ok(value as usize)
}

/// The maximum number of UTF-16 code units an engine adapter copies per read.
///
/// The streaming search uses this as an upper bound on its working buffer, not
/// as a bound on the text it may examine. A search with a small `fromIndex`
/// reads only the windows it needs and stops at the algorithm's early bound.
pub const WINDOW_UNITS: usize = 1024;

/// A forward-readable UTF-16 text used by the streaming search functions.
///
/// An engine adapter implements this trait without copying the whole string.
/// `unit` is called with an index below [`Utf16Source::len`]. The search moves
/// forward, but boundary adjustment may read one code unit before the first
/// requested index, so an adapter must handle any in-range index and may cache
/// a bounded window internally.
pub trait Utf16Source {
    /// The engine error a read can return.
    type Error;

    /// Returns the number of UTF-16 code units in the text.
    fn len(&self) -> usize;

    /// Returns whether the text has no code units.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Narrows the prefix a search expects to examine.
    ///
    /// This is a performance hint, not a change to the text: `unit` must still
    /// answer any in-range index. The default keeps the whole text available.
    fn set_read_limit(&mut self, _end: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Returns the code unit at `index`, which is below [`Self::len`].
    ///
    /// A read failure stops the search immediately and is returned to the
    /// engine binding unchanged, so a pending engine exception is preserved.
    fn unit(&mut self, index: usize) -> Result<u16, Self::Error>;
}

/// A search failure: an argument error, an engine read error, or a bounded
/// native scratch allocation refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchError<E> {
    /// The clamped index argument is invalid.
    Index(IndexError),
    /// The engine adapter could not read the text. The adapter's error is
    /// carried unchanged; a binding must propagate it without substituting one
    /// of its own, so a pending engine exception is preserved.
    Source(E),
    /// The pattern would require more native scratch than the bounded budget.
    Limit,
}

impl<E> From<IndexError> for SearchError<E> {
    fn from(error: IndexError) -> Self {
        Self::Index(error)
    }
}

/// A source over an existing UTF-16 slice.
struct SliceSource<'a> {
    units: &'a [u16],
}

impl<'a> SliceSource<'a> {
    fn new(units: &'a [u16]) -> Self {
        Self { units }
    }
}

impl Utf16Source for SliceSource<'_> {
    type Error = Infallible;

    fn len(&self) -> usize {
        self.units.len()
    }

    fn unit(&mut self, index: usize) -> Result<u16, Self::Error> {
        Ok(self.units[index])
    }
}

/// Decodes the code point at a UTF-16 index.
///
/// A well-formed surrogate pair is one code point of width two. A lone
/// surrogate is the code unit itself, of width one. The caller must pass an
/// index below `units.len()`.
fn code_point_at(units: &[u16], index: usize) -> (u32, usize) {
    let unit = units[index];
    if (0xD800..=0xDBFF).contains(&unit)
        && index + 1 < units.len()
        && (0xDC00..=0xDFFF).contains(&units[index + 1])
    {
        let high = u32::from(unit) - 0xD800;
        let low = u32::from(units[index + 1]) - 0xDC00;
        (0x1_0000 + (high << 10) + low, 2)
    } else {
        (u32::from(unit), 1)
    }
}

/// Decodes the code point that ends just before `end`, returning its start.
///
/// The caller must pass `end > 0`.
fn code_point_before(units: &[u16], end: usize) -> (u32, usize) {
    let unit = units[end - 1];
    if (0xDC00..=0xDFFF).contains(&unit) && end >= 2 {
        let high = units[end - 2];
        if (0xD800..=0xDBFF).contains(&high) {
            let high = u32::from(high) - 0xD800;
            let low = u32::from(unit) - 0xDC00;
            return (0x1_0000 + (high << 10) + low, end - 2);
        }
    }
    (u32::from(unit), end - 1)
}

/// Decodes the code point at a UTF-16 index in a streaming source.
fn code_point_at_source<S: Utf16Source>(
    source: &mut S,
    length: usize,
    index: usize,
) -> Result<(u32, usize), S::Error> {
    let unit = source.unit(index)?;
    if (0xD800..=0xDBFF).contains(&unit) && index + 1 < length {
        let next = source.unit(index + 1)?;
        if (0xDC00..=0xDFFF).contains(&next) {
            let high = u32::from(unit) - 0xD800;
            let low = u32::from(next) - 0xDC00;
            return Ok((0x1_0000 + (high << 10) + low, 2));
        }
    }
    Ok((u32::from(unit), 1))
}

/// Moves a streaming index forward off the trailing half of a surrogate pair.
fn code_point_start_source<S: Utf16Source>(
    source: &mut S,
    length: usize,
    index: usize,
) -> Result<usize, S::Error> {
    if index == 0 || index >= length {
        return Ok(index);
    }
    let unit = source.unit(index)?;
    if (0xDC00..=0xDFFF).contains(&unit) {
        let previous = source.unit(index - 1)?;
        if (0xD800..=0xDBFF).contains(&previous) {
            return Ok(index + 1);
        }
    }
    Ok(index)
}

/// Returns the canonical Unicode 16.0 simple-case-fold mapping for one code
/// point. Unassigned points and lone surrogates map to themselves.
#[must_use]
pub fn simple_fold_code_point(point: u32) -> u32 {
    case_fold::simple_fold(point)
}

/// True when two code points are equivalent under simple case folding.
fn fold_equal(left: u32, right: u32) -> bool {
    left == right || case_fold::simple_fold(left) == case_fold::simple_fold(right)
}

/// Counts the code points in `text`.
fn code_point_count(text: &[u16]) -> usize {
    let mut count = 0;
    let mut index = 0;
    while index < text.len() {
        let (_, width) = code_point_at(text, index);
        index += width;
        count += 1;
    }
    count
}

/// Copies the code points of `text` into a vector with fallible reservation
/// charged against `budget`.
fn code_points_of(text: &[u16], budget: &ScratchBudget) -> Option<Vec<u32>> {
    let count = code_point_count(text);
    if count > MAX_PATTERN_CODE_POINTS {
        return None;
    }
    let bytes = count.checked_mul(std::mem::size_of::<u32>())?;
    if !budget.charge(bytes) {
        return None;
    }
    let mut points = Vec::new();
    points.try_reserve_exact(count).ok()?;
    let mut index = 0;
    while index < text.len() {
        let (point, width) = code_point_at(text, index);
        points.push(point);
        index += width;
    }
    Some(points)
}

/// Allocates a zeroed `u32` scratch vector fallibly.
fn try_zeroed_u32(len: usize) -> Option<Vec<u32>> {
    let mut values = Vec::new();
    values.try_reserve_exact(len).ok()?;
    values.resize(len, 0);
    Some(values)
}

/// Allocates a zeroed `usize` scratch vector fallibly.
fn try_zeroed_usize(len: usize) -> Option<Vec<usize>> {
    let mut values = Vec::new();
    values.try_reserve_exact(len).ok()?;
    values.resize(len, 0);
    Some(values)
}

/// Computes the KMP prefix function under fold equivalence.
///
/// Fold equivalence is established by a single canonical mapping, so it is
/// reflexive, symmetric, and transitive. The usual prefix-function recurrence
/// is therefore valid even when the pattern contains different code points
/// from one fold class, such as `"K"` and U+212A.
fn fold_prefix(pattern: &[u32], budget: &ScratchBudget) -> Option<Vec<u32>> {
    let bytes = pattern.len().checked_mul(std::mem::size_of::<u32>())?;
    if !budget.charge(bytes) {
        return None;
    }
    let mut prefix = try_zeroed_u32(pattern.len())?;
    let mut matched = 0usize;
    for index in 1..pattern.len() {
        let point = pattern[index];
        while matched > 0 && !fold_equal(point, pattern[matched]) {
            matched = prefix[matched - 1] as usize;
        }
        if fold_equal(point, pattern[matched]) {
            matched += 1;
        }
        prefix[index] = matched as u32;
    }
    Some(prefix)
}

/// True when `text` contains only ASCII code units.
fn is_ascii_units(text: &[u16]) -> bool {
    text.iter().all(|&unit| unit < 0x80)
}

/// True when two strings are equal under simple case folding.
///
/// Locale-independent: this is not a `toLowerCase()` comparison and does not
/// apply Turkish or other locale rules. Fold-equivalence is wider than ASCII
/// case-insensitivity (`ſ` folds to `s`), and no Unicode normalization is
/// applied; normalize first if canonically equivalent text must match. This is
/// equivalent to [`equal_fold_with`] with `ascii_only = false`.
#[must_use]
pub fn equal_fold(text: &[u16], other: &[u16]) -> bool {
    equal_fold_with(text, other, false)
}

/// True when two strings are equal under simple case folding.
///
/// With `ascii_only`, any non-ASCII code unit in either input makes the
/// comparison `false`, so a look-alike such as `ſ` cannot match `s`.
#[must_use]
pub fn equal_fold_with(text: &[u16], other: &[u16], ascii_only: bool) -> bool {
    if ascii_only && !(is_ascii_units(text) && is_ascii_units(other)) {
        return false;
    }
    if text == other {
        return true;
    }
    let mut text_index = 0;
    let mut other_index = 0;
    while text_index < text.len() && other_index < other.len() {
        let (text_point, text_width) = code_point_at(text, text_index);
        let (other_point, other_width) = code_point_at(other, other_index);
        if !fold_equal(text_point, other_point) {
            return false;
        }
        text_index += text_width;
        other_index += other_width;
    }
    text_index == text.len() && other_index == other.len()
}

/// Compare two streaming sources under simple case folding.
///
/// Reads only the code points needed to find the first difference. With
/// `ascii_only`, any code unit `>= 0x80` makes the comparison `false`.
///
/// # Errors
///
/// Returns the adapter's error unchanged when a text read fails.
pub fn equal_fold_sources<S: Utf16Source>(
    left: &mut S,
    right: &mut S,
    ascii_only: bool,
) -> Result<bool, S::Error> {
    let left_length = left.len();
    let right_length = right.len();
    if ascii_only && (!source_is_ascii(left)? || !source_is_ascii(right)?) {
        return Ok(false);
    }
    let mut left_index = 0;
    let mut right_index = 0;
    while left_index < left_length && right_index < right_length {
        let (left_point, left_width) = code_point_at_source(left, left_length, left_index)?;
        let (right_point, right_width) = code_point_at_source(right, right_length, right_index)?;
        if !fold_equal(left_point, right_point) {
            return Ok(false);
        }
        left_index += left_width;
        right_index += right_width;
    }
    Ok(left_index == left_length && right_index == right_length)
}

/// Compare a streaming source with a slice under simple case folding.
///
/// # Errors
///
/// Returns the adapter's error unchanged when a text read fails.
pub fn equal_fold_source_slice<S: Utf16Source>(
    left: &mut S,
    right: &[u16],
    ascii_only: bool,
) -> Result<bool, S::Error> {
    let left_length = left.len();
    if ascii_only && (!is_ascii_units(right) || !source_is_ascii(left)?) {
        return Ok(false);
    }
    let mut left_index = 0;
    let mut right_index = 0;
    while left_index < left_length && right_index < right.len() {
        let (left_point, left_width) = code_point_at_source(left, left_length, left_index)?;
        let (right_point, right_width) = code_point_at(right, right_index);
        if !fold_equal(left_point, right_point) {
            return Ok(false);
        }
        left_index += left_width;
        right_index += right_width;
    }
    Ok(left_index == left_length && right_index == right.len())
}

fn source_is_ascii<S: Utf16Source>(source: &mut S) -> Result<bool, S::Error> {
    let length = source.len();
    let mut index = 0;
    while index < length {
        if source.unit(index)? >= 0x80 {
            return Ok(false);
        }
        index += 1;
    }
    Ok(true)
}

/// True when `text` begins with `prefix`, ignoring case.
///
/// Equivalent to [`starts_with_fold_with`] with `ascii_only = false`.
#[must_use]
pub fn starts_with_fold(text: &[u16], prefix: &[u16]) -> bool {
    starts_with_fold_with(text, prefix, false)
}

/// True when `text` begins with `prefix`, ignoring case.
///
/// With `ascii_only`, non-ASCII code units in the prefix or the examined text
/// make the result `false`.
#[must_use]
pub fn starts_with_fold_with(text: &[u16], prefix: &[u16], ascii_only: bool) -> bool {
    if ascii_only && !is_ascii_units(prefix) {
        return false;
    }
    let mut text_index = 0;
    let mut prefix_index = 0;
    while prefix_index < prefix.len() {
        if text_index >= text.len() {
            return false;
        }
        let (text_point, text_width) = code_point_at(text, text_index);
        let (prefix_point, prefix_width) = code_point_at(prefix, prefix_index);
        if ascii_only && text_point >= 0x80 {
            return false;
        }
        if !fold_equal(text_point, prefix_point) {
            return false;
        }
        text_index += text_width;
        prefix_index += prefix_width;
    }
    true
}

/// Streaming form of [`starts_with_fold_with`], reading only the prefix.
///
/// # Errors
///
/// Returns the adapter's error unchanged when a text read fails.
pub fn starts_with_fold_source<S: Utf16Source>(
    text: &mut S,
    prefix: &[u16],
    ascii_only: bool,
) -> Result<bool, S::Error> {
    if ascii_only && !is_ascii_units(prefix) {
        return Ok(false);
    }
    let length = text.len();
    let mut text_index = 0;
    let mut prefix_index = 0;
    while prefix_index < prefix.len() {
        if text_index >= length {
            return Ok(false);
        }
        let (text_point, text_width) = code_point_at_source(text, length, text_index)?;
        let (prefix_point, prefix_width) = code_point_at(prefix, prefix_index);
        if ascii_only && text_point >= 0x80 {
            return Ok(false);
        }
        if !fold_equal(text_point, prefix_point) {
            return Ok(false);
        }
        text_index += text_width;
        prefix_index += prefix_width;
    }
    Ok(true)
}

/// True when `text` ends with `suffix`, ignoring case.
///
/// A final newline is part of the text: `"a\n"` does not end with `"a"`.
/// Equivalent to [`ends_with_fold_with`] with `ascii_only = false`.
#[must_use]
pub fn ends_with_fold(text: &[u16], suffix: &[u16]) -> bool {
    ends_with_fold_with(text, suffix, false)
}

/// True when `text` ends with `suffix`, ignoring case.
///
/// With `ascii_only`, non-ASCII code units in the suffix or examined text make
/// the result `false`.
#[must_use]
pub fn ends_with_fold_with(text: &[u16], suffix: &[u16], ascii_only: bool) -> bool {
    if ascii_only && !is_ascii_units(suffix) {
        return false;
    }
    let mut text_index = text.len();
    let mut suffix_index = suffix.len();
    while suffix_index > 0 {
        if text_index == 0 {
            return false;
        }
        let (text_point, text_start) = code_point_before(text, text_index);
        let (suffix_point, suffix_start) = code_point_before(suffix, suffix_index);
        if ascii_only && text_point >= 0x80 {
            return false;
        }
        if !fold_equal(text_point, suffix_point) {
            return false;
        }
        text_index = text_start;
        suffix_index = suffix_start;
    }
    true
}

/// Decodes the code point that ends before `index` in a streaming source.
fn code_point_before_source<S: Utf16Source>(
    source: &mut S,
    index: usize,
) -> Result<(u32, usize), S::Error> {
    let unit = source.unit(index - 1)?;
    if (0xDC00..=0xDFFF).contains(&unit) && index >= 2 {
        let high = source.unit(index - 2)?;
        if (0xD800..=0xDBFF).contains(&high) {
            let high = u32::from(high) - 0xD800;
            let low = u32::from(unit) - 0xDC00;
            return Ok((0x1_0000 + (high << 10) + low, index - 2));
        }
    }
    Ok((u32::from(unit), index - 1))
}

/// Streaming form of [`ends_with_fold_with`], reading only the suffix.
///
/// # Errors
///
/// Returns the adapter's error unchanged when a text read fails.
pub fn ends_with_fold_source<S: Utf16Source>(
    text: &mut S,
    suffix: &[u16],
    ascii_only: bool,
) -> Result<bool, S::Error> {
    if ascii_only && !is_ascii_units(suffix) {
        return Ok(false);
    }
    let mut text_index = text.len();
    let mut suffix_index = suffix.len();
    while suffix_index > 0 {
        if text_index == 0 {
            return Ok(false);
        }
        let (text_point, text_start) = code_point_before_source(text, text_index)?;
        let (suffix_point, suffix_start) = code_point_before(suffix, suffix_index);
        if ascii_only && text_point >= 0x80 {
            return Ok(false);
        }
        if !fold_equal(text_point, suffix_point) {
            return Ok(false);
        }
        text_index = text_start;
        suffix_index = suffix_start;
    }
    Ok(true)
}

/// Finds the first occurrence of `search` in `text`, ignoring case.
///
/// Returns a UTF-16 code unit index, or `None` when no match starts at or after
/// the clamped `from_index`. An empty search returns the clamped index. The
/// scan uses KMP over code points, so the result stays linear when the search
/// string has a repeated prefix.
///
/// # Errors
///
/// Returns [`IndexError`] when `from_index` is present but is not an integer
/// number. `Infinity` and `-Infinity` are accepted and clamp.
pub fn index_of_fold(
    text: &[u16],
    search: &[u16],
    from_index: Option<f64>,
) -> Result<Option<usize>, IndexError> {
    let mut source = SliceSource::new(text);
    match index_of_fold_source(&mut source, search, from_index) {
        Ok(index) => Ok(index),
        Err(SearchError::Index(error)) => Err(error),
        Err(SearchError::Limit) => Err(IndexError::ScratchLimit),
        Err(SearchError::Source(never)) => match never {},
    }
}

/// Finds the first occurrence of `search` in a forward-readable text.
///
/// This is the streaming form of [`index_of_fold`]. The adapter is asked only
/// for the code units the KMP scan reaches, so a large text is not copied
/// whole.
///
/// # Errors
///
/// Returns [`SearchError::Index`] under the same conditions as
/// [`index_of_fold`], and [`SearchError::Source`] with the adapter's error
/// unchanged when a text read fails. A read failure stops the scan
/// immediately. A binding must propagate either variant unchanged rather than
/// replacing it with a generic error.
pub fn index_of_fold_source<S: Utf16Source>(
    text: &mut S,
    search: &[u16],
    from_index: Option<f64>,
) -> Result<Option<usize>, SearchError<S::Error>> {
    let budget = ScratchBudget::new();
    index_of_fold_source_with_budget(text, search, from_index, &budget)
}

/// Finds the first occurrence of `search` in a forward-readable text using a
/// caller-supplied combined scratch budget.
///
/// The budget must already account for any needle copy or read window held by
/// the adapter; this function charges its own three KMP arrays against it.
///
/// # Errors
///
/// Returns the same errors as [`index_of_fold_source`], including
/// [`SearchError::Limit`] when the combined budget or allocator refuses a
/// scratch buffer.
pub fn index_of_fold_source_with_budget<S: Utf16Source>(
    text: &mut S,
    search: &[u16],
    from_index: Option<f64>,
    budget: &ScratchBudget,
) -> Result<Option<usize>, SearchError<S::Error>> {
    let length = text.len();
    let from = to_index(from_index, length, 0)?;
    if search.is_empty() {
        return Ok(Some(from));
    }
    let mut offset = code_point_start_source(text, length, from).map_err(SearchError::Source)?;
    if offset >= length {
        return Ok(None);
    }
    let pattern_length = code_point_count(search);
    if pattern_length > length - offset {
        return Ok(None);
    }
    if pattern_length > MAX_PATTERN_CODE_POINTS {
        return Err(SearchError::Limit);
    }
    let pattern = code_points_of(search, budget).ok_or(SearchError::Limit)?;
    let prefix = fold_prefix(&pattern, budget).ok_or(SearchError::Limit)?;
    let starts_bytes = pattern_length
        .checked_mul(std::mem::size_of::<usize>())
        .ok_or(SearchError::Limit)?;
    if !budget.charge(starts_bytes) {
        return Err(SearchError::Limit);
    }
    let mut starts = try_zeroed_usize(pattern_length).ok_or(SearchError::Limit)?;
    let mut matched = 0;
    let mut slot = 0;
    while offset < length {
        let (point, width) =
            code_point_at_source(text, length, offset).map_err(SearchError::Source)?;
        starts[slot] = offset;
        slot += 1;
        if slot == pattern_length {
            slot = 0;
        }
        while matched > 0 && !fold_equal(pattern[matched], point) {
            matched = prefix[matched - 1] as usize;
        }
        if fold_equal(pattern[matched], point) {
            matched += 1;
        }
        // The ring holds the last `pattern_length` start offsets. After the
        // increment above, `starts[slot]` is the oldest of them, which is the
        // start of the match that has just completed.
        if matched == pattern_length {
            return Ok(Some(starts[slot]));
        }
        offset += width;
    }
    Ok(None)
}

/// Finds the last occurrence of `search` in `text`, ignoring case.
///
/// Overlapping occurrences are found, like `String.prototype.lastIndexOf`:
/// `last_index_of_fold("aaa", "aa", None)` is `Some(1)`. A match must start at
/// or before the clamped `from_index`; the default is the end of the text.
///
/// The scan is the same KMP walk as [`index_of_fold`]. It stops as soon as no
/// pending or future match can begin at or before the limit, so a small limit
/// does not read the rest of a long text.
///
/// # Errors
///
/// Returns [`IndexError`] when `from_index` is present but is not an integer
/// number. `Infinity` and `-Infinity` are accepted and clamp.
pub fn last_index_of_fold(
    text: &[u16],
    search: &[u16],
    from_index: Option<f64>,
) -> Result<Option<usize>, IndexError> {
    let mut source = SliceSource::new(text);
    match last_index_of_fold_source(&mut source, search, from_index) {
        Ok(index) => Ok(index),
        Err(SearchError::Index(error)) => Err(error),
        Err(SearchError::Limit) => Err(IndexError::ScratchLimit),
        Err(SearchError::Source(never)) => match never {},
    }
}

/// Finds the last occurrence of `search` in a forward-readable text.
///
/// This is the streaming form of [`last_index_of_fold`]. The adapter is asked
/// only for the code units the scan examines before the early-stop condition
/// fires, so a small `from_index` does not force a whole-text copy. Memory is
/// O(search) plus the adapter's bounded window.
///
/// # Errors
///
/// Returns [`SearchError::Index`] under the same conditions as
/// [`last_index_of_fold`], and [`SearchError::Source`] with the adapter's
/// error unchanged when a text read fails. A read failure stops the scan
/// immediately. A binding must propagate either variant unchanged rather than
/// replacing it with a generic error.
pub fn last_index_of_fold_source<S: Utf16Source>(
    text: &mut S,
    search: &[u16],
    from_index: Option<f64>,
) -> Result<Option<usize>, SearchError<S::Error>> {
    let budget = ScratchBudget::new();
    last_index_of_fold_source_with_budget(text, search, from_index, &budget)
}

/// Finds the last occurrence of `search` in a forward-readable text using a
/// caller-supplied combined scratch budget.
///
/// The budget must already account for any needle copy or read window held by
/// the adapter; this function charges its own three KMP arrays against it.
///
/// # Errors
///
/// Returns the same errors as [`last_index_of_fold_source`], including
/// [`SearchError::Limit`] when the combined budget or allocator refuses a
/// scratch buffer.
pub fn last_index_of_fold_source_with_budget<S: Utf16Source>(
    text: &mut S,
    search: &[u16],
    from_index: Option<f64>,
    budget: &ScratchBudget,
) -> Result<Option<usize>, SearchError<S::Error>> {
    let length = text.len();
    let limit = to_index(from_index, length, length)?;
    if search.is_empty() {
        return Ok(Some(limit));
    }
    let pattern_length = code_point_count(search);
    if pattern_length > length {
        return Ok(None);
    }
    if pattern_length > MAX_PATTERN_CODE_POINTS {
        return Err(SearchError::Limit);
    }
    let pattern = code_points_of(search, budget).ok_or(SearchError::Limit)?;
    let prefix = fold_prefix(&pattern, budget).ok_or(SearchError::Limit)?;
    let starts_bytes = pattern_length
        .checked_mul(std::mem::size_of::<usize>())
        .ok_or(SearchError::Limit)?;
    if !budget.charge(starts_bytes) {
        return Err(SearchError::Limit);
    }
    let mut starts = try_zeroed_usize(pattern_length).ok_or(SearchError::Limit)?;
    // A match that starts at or before `limit` can consume at most two code
    // units per code point of the search, plus one more code point to discover
    // that a pending match fails. This prefix, not the whole text, is the most
    // an engine adapter can need to copy.
    let read_limit = limit
        .saturating_add(search.len().saturating_mul(2))
        .saturating_add(8)
        .min(length);
    text.set_read_limit(read_limit)
        .map_err(SearchError::Source)?;
    let mut last = None;
    let mut matched = 0;
    let mut offset = 0;
    let mut slot = 0;
    while offset < length {
        let (point, width) =
            code_point_at_source(text, length, offset).map_err(SearchError::Source)?;
        starts[slot] = offset;
        slot += 1;
        if slot == pattern_length {
            slot = 0;
        }
        while matched > 0 && !fold_equal(pattern[matched], point) {
            matched = prefix[matched - 1] as usize;
        }
        if fold_equal(pattern[matched], point) {
            matched += 1;
        }
        if matched == pattern_length {
            let start = starts[slot];
            if start > limit {
                break;
            }
            last = Some(start);
            matched = prefix[matched - 1] as usize;
        }
        // The earliest match that can still complete begins at the start of
        // the surviving partial match, or at the next code point when no
        // partial match survives. Start offsets only increase with the scan,
        // so once that candidate is past the limit no match can be recorded
        // and the rest of the text need not be read.
        if matched > 0 {
            let candidate = (slot + pattern_length - matched) % pattern_length;
            if starts[candidate] > limit {
                break;
            }
        } else if offset + width > limit {
            break;
        }
        offset += width;
    }
    Ok(last)
}

/// The set of code points a trim operation removes, or JavaScript whitespace.
enum TrimSet<'a> {
    /// The set `String.prototype.trim` uses when no `chars` argument is given.
    Whitespace,
    /// The caller-supplied code point set.
    Points(&'a PointSet),
    /// A fixed-size scalar bitset used when the cutset exceeds the budget.
    Bitmap(&'a ScalarBitmap),
}

/// Number of `u64` words covering every Unicode scalar value `0..=0x10FFFF`.
const SCALAR_BITMAP_WORDS: usize = 0x11_0000 / 64;

/// A 136 KiB bitset of Unicode scalars for O(1) cutset membership.
///
/// The non-fallible trim wrappers allocate this once when the budgeted cutset
/// allocation is refused, keeping trimming strictly O(text + cutset).
struct ScalarBitmap {
    words: Box<[u64]>,
}

impl ScalarBitmap {
    fn from_units(units: &[u16]) -> Self {
        let mut words = vec![0u64; SCALAR_BITMAP_WORDS];
        let mut index = 0;
        while index < units.len() {
            let (point, width) = code_point_at(units, index);
            let bit = point as usize;
            if bit < 0x11_0000 {
                words[bit >> 6] |= 1u64 << (bit & 63);
            }
            index += width;
        }
        Self {
            words: words.into_boxed_slice(),
        }
    }

    fn contains(&self, point: u32) -> bool {
        let bit = point as usize;
        bit < 0x11_0000 && (self.words[bit >> 6] & (1u64 << (bit & 63))) != 0
    }
}

/// A caller-supplied cutset. Small sets (the common case) stay on the stack
/// with linear lookup; larger sets fall back to a hash set.
enum PointSet {
    Small(Vec<u32>),
    Large(HashSet<u32>),
}

impl PointSet {
    fn contains(&self, point: u32) -> bool {
        match self {
            Self::Small(points) => points.contains(&point),
            Self::Large(points) => points.contains(&point),
        }
    }
}

impl TrimSet<'_> {
    fn contains(&self, point: u32) -> bool {
        match self {
            Self::Whitespace => is_js_whitespace(point),
            Self::Points(points) => points.contains(point),
            Self::Bitmap(bitmap) => bitmap.contains(point),
        }
    }
}

/// True for the ECMAScript `WhiteSpace` and `LineTerminator` code points.
///
/// This includes U+FEFF and excludes U+0085. It is not `vael:chars`' Go-derived
/// `is_space`.
fn is_js_whitespace(point: u32) -> bool {
    match point {
        0x09..=0x0D | 0x20 | 0xA0 | 0x2028 | 0x2029 | 0xFEFF => true,
        _ => char::from_u32(point).is_some_and(|character| {
            get_general_category(character) == GeneralCategory::SpaceSeparator
        }),
    }
}

/// Builds the caller-supplied code point set with fallible reservation charged
/// against `budget`.
fn code_point_set(text: &[u16], budget: &ScratchBudget) -> Result<PointSet, ScratchLimit> {
    let count = code_point_count(text);
    if count <= 8 {
        let bytes = count
            .checked_mul(std::mem::size_of::<u32>())
            .ok_or(ScratchLimit)?;
        if !budget.charge(bytes) {
            return Err(ScratchLimit);
        }
        let mut points = Vec::new();
        points.try_reserve_exact(count).map_err(|_| ScratchLimit)?;
        let mut index = 0;
        while index < text.len() {
            let (point, width) = code_point_at(text, index);
            if !points.contains(&point) {
                points.push(point);
            }
            index += width;
        }
        Ok(PointSet::Small(points))
    } else {
        // Charge a conservative per-entry cost for hash table storage.
        let bytes = count.checked_mul(24).ok_or(ScratchLimit)?;
        if !budget.charge(bytes) {
            return Err(ScratchLimit);
        }
        let mut points = HashSet::new();
        points.try_reserve(count).map_err(|_| ScratchLimit)?;
        let mut index = 0;
        while index < text.len() {
            let (point, width) = code_point_at(text, index);
            points.insert(point);
            index += width;
        }
        Ok(PointSet::Large(points))
    }
}

/// Copies the trimmed range into a new buffer with fallible reservation
/// charged against `budget`.
fn copy_trim_result(
    text: &[u16],
    start: usize,
    end: usize,
    budget: &ScratchBudget,
) -> Result<Vec<u16>, ScratchLimit> {
    let count = end - start;
    let bytes = count.checked_mul(2).ok_or(ScratchLimit)?;
    if !budget.charge(bytes) {
        return Err(ScratchLimit);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_| ScratchLimit)?;
    out.extend_from_slice(&text[start..end]);
    Ok(out)
}

/// Returns the first code unit that is not in the set.
fn trim_start_offset(text: &[u16], set: &TrimSet<'_>) -> usize {
    let mut start = 0;
    while start < text.len() {
        let (point, width) = code_point_at(text, start);
        if !set.contains(point) {
            break;
        }
        start += width;
    }
    start
}

/// Returns the end offset after the last code unit that is in the set.
fn trim_end_offset(text: &[u16], set: &TrimSet<'_>, floor: usize) -> usize {
    let mut end = text.len();
    while end > floor {
        let (point, start) = code_point_before(text, end);
        if !set.contains(point) {
            break;
        }
        end = start;
    }
    end
}

/// Computes the trimmed range without charging a scratch budget.
fn trim_range_unbudgeted(text: &[u16], chars: Option<&[u16]>) -> Option<(usize, usize)> {
    let (start, end) = match chars {
        None => {
            let set = TrimSet::Whitespace;
            let start = trim_start_offset(text, &set);
            (start, trim_end_offset(text, &set, start))
        }
        Some([]) => return None,
        Some(chars) => {
            let bitmap = ScalarBitmap::from_units(chars);
            let set = TrimSet::Bitmap(&bitmap);
            let start = trim_start_offset(text, &set);
            (start, trim_end_offset(text, &set, start))
        }
    };
    if start == 0 && end == text.len() {
        None
    } else {
        Some((start, end))
    }
}

fn trim_opt_unbudgeted(text: &[u16], chars: Option<&[u16]>) -> Option<Vec<u16>> {
    trim_range_unbudgeted(text, chars).map(|(start, end)| text[start..end].to_vec())
}

/// Computes the leading trim offset without charging a scratch budget.
fn trim_start_offset_unbudgeted(text: &[u16], chars: Option<&[u16]>) -> usize {
    match chars {
        None => trim_start_offset(text, &TrimSet::Whitespace),
        Some([]) => 0,
        Some(chars) => {
            let bitmap = ScalarBitmap::from_units(chars);
            trim_start_offset(text, &TrimSet::Bitmap(&bitmap))
        }
    }
}

fn trim_start_opt_unbudgeted(text: &[u16], chars: Option<&[u16]>) -> Option<Vec<u16>> {
    let start = trim_start_offset_unbudgeted(text, chars);
    if start == 0 {
        None
    } else {
        Some(text[start..].to_vec())
    }
}

/// Computes the trailing trim end without charging a scratch budget.
fn trim_end_offset_unbudgeted(text: &[u16], chars: Option<&[u16]>) -> usize {
    match chars {
        None => trim_end_offset(text, &TrimSet::Whitespace, 0),
        Some([]) => text.len(),
        Some(chars) => {
            let bitmap = ScalarBitmap::from_units(chars);
            trim_end_offset(text, &TrimSet::Bitmap(&bitmap), 0)
        }
    }
}

fn trim_end_opt_unbudgeted(text: &[u16], chars: Option<&[u16]>) -> Option<Vec<u16>> {
    let end = trim_end_offset_unbudgeted(text, chars);
    if end == text.len() {
        None
    } else {
        Some(text[..end].to_vec())
    }
}

/// Removes leading and trailing code points that occur in `chars`.
///
/// With no `chars`, this is exactly `String.prototype.trim`, including
/// JavaScript's whitespace set. With `chars`, the argument is a set of Unicode
/// code points, not a prefix: `trim("xyhelloyx", "xy")` is `"hello"`. An empty
/// `chars` string removes nothing.
#[must_use]
pub fn trim(text: &[u16], chars: Option<&[u16]>) -> Vec<u16> {
    trim_opt(text, chars).unwrap_or_else(|| text.to_vec())
}

/// Like [`trim`], but returns `None` when the input is unchanged.
///
/// The engine bindings use this to return the original JavaScript value
/// without copying or allocating a new string. When the cutset exceeds the
/// scratch budget, this falls back to a fixed-size linear cutset bitmap scan
/// with the same trimming result rather than returning the input unchanged.
#[must_use]
pub fn trim_opt(text: &[u16], chars: Option<&[u16]>) -> Option<Vec<u16>> {
    let budget = ScratchBudget::new();
    match trim_opt_with_budget(text, chars, &budget) {
        Ok(result) => result,
        Err(ScratchLimit) => trim_opt_unbudgeted(text, chars),
    }
}

/// Like [`trim_opt`], charging the cutset and result buffer against a shared
/// combined scratch budget and returning [`ScratchLimit`] on refusal.
///
/// Engine bindings should also charge any copied text/chars buffers against
/// the same budget before calling this function.
///
/// # Errors
///
/// Returns [`ScratchLimit`] when the combined budget or allocator refuses the
/// cutset or result buffer.
pub fn trim_opt_with_budget(
    text: &[u16],
    chars: Option<&[u16]>,
    budget: &ScratchBudget,
) -> Result<Option<Vec<u16>>, ScratchLimit> {
    let (start, end) = match chars {
        None => {
            let set = TrimSet::Whitespace;
            let start = trim_start_offset(text, &set);
            (start, trim_end_offset(text, &set, start))
        }
        Some([]) => return Ok(None),
        Some(chars) => {
            let points = code_point_set(chars, budget)?;
            let set = TrimSet::Points(&points);
            let start = trim_start_offset(text, &set);
            (start, trim_end_offset(text, &set, start))
        }
    };
    if start == 0 && end == text.len() {
        Ok(None)
    } else {
        Ok(Some(copy_trim_result(text, start, end, budget)?))
    }
}

/// Removes leading code points that occur in `chars`.
///
/// With no `chars`, this is exactly `String.prototype.trimStart`.
#[must_use]
pub fn trim_start(text: &[u16], chars: Option<&[u16]>) -> Vec<u16> {
    trim_start_opt(text, chars).unwrap_or_else(|| text.to_vec())
}

/// Like [`trim_start`], but returns `None` when the input is unchanged. When
/// the cutset exceeds the scratch budget, this falls back to a
/// fixed-size linear cutset bitmap scan with the same trimming result.
#[must_use]
pub fn trim_start_opt(text: &[u16], chars: Option<&[u16]>) -> Option<Vec<u16>> {
    let budget = ScratchBudget::new();
    match trim_start_opt_with_budget(text, chars, &budget) {
        Ok(result) => result,
        Err(ScratchLimit) => trim_start_opt_unbudgeted(text, chars),
    }
}

/// Like [`trim_start_opt`], charging the cutset and result buffer against a
/// shared combined scratch budget.
///
/// # Errors
///
/// Returns [`ScratchLimit`] when the combined budget or allocator refuses the
/// cutset or result buffer.
pub fn trim_start_opt_with_budget(
    text: &[u16],
    chars: Option<&[u16]>,
    budget: &ScratchBudget,
) -> Result<Option<Vec<u16>>, ScratchLimit> {
    let start = match chars {
        None => {
            let set = TrimSet::Whitespace;
            trim_start_offset(text, &set)
        }
        Some([]) => return Ok(None),
        Some(chars) => {
            let points = code_point_set(chars, budget)?;
            let set = TrimSet::Points(&points);
            trim_start_offset(text, &set)
        }
    };
    if start == 0 {
        Ok(None)
    } else {
        Ok(Some(copy_trim_result(text, start, text.len(), budget)?))
    }
}

/// Removes trailing code points that occur in `chars`.
///
/// With no `chars`, this is exactly `String.prototype.trimEnd`.
#[must_use]
pub fn trim_end(text: &[u16], chars: Option<&[u16]>) -> Vec<u16> {
    trim_end_opt(text, chars).unwrap_or_else(|| text.to_vec())
}

/// Like [`trim_end`], but returns `None` when the input is unchanged. When the
/// cutset exceeds the scratch budget, this falls back to a fixed-size linear
/// cutset bitmap scan with the same trimming result.
#[must_use]
pub fn trim_end_opt(text: &[u16], chars: Option<&[u16]>) -> Option<Vec<u16>> {
    let budget = ScratchBudget::new();
    match trim_end_opt_with_budget(text, chars, &budget) {
        Ok(result) => result,
        Err(ScratchLimit) => trim_end_opt_unbudgeted(text, chars),
    }
}

/// Like [`trim_end_opt`], charging the cutset and result buffer against a
/// shared combined scratch budget.
///
/// # Errors
///
/// Returns [`ScratchLimit`] when the combined budget or allocator refuses the
/// cutset or result buffer.
pub fn trim_end_opt_with_budget(
    text: &[u16],
    chars: Option<&[u16]>,
    budget: &ScratchBudget,
) -> Result<Option<Vec<u16>>, ScratchLimit> {
    let end = match chars {
        None => {
            let set = TrimSet::Whitespace;
            trim_end_offset(text, &set, 0)
        }
        Some([]) => return Ok(None),
        Some(chars) => {
            let points = code_point_set(chars, budget)?;
            let set = TrimSet::Points(&points);
            trim_end_offset(text, &set, 0)
        }
    };
    if end == text.len() {
        Ok(None)
    } else {
        Ok(Some(copy_trim_result(text, 0, end, budget)?))
    }
}

/// The shared module descriptor.
pub const MODULE: crate::BuiltinModule = crate::BuiltinModule {
    specifier: SPECIFIER,
    exports: EXPORTS,
    backend: crate::Backend::Rust,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn text(units: &[u16]) -> String {
        String::from_utf16(units).expect("test output is well formed")
    }

    #[test]
    fn simple_folding_pins_the_documented_equivalences() {
        assert_eq!(case_fold::simple_fold(0x41), 0x61);
        assert_eq!(case_fold::simple_fold(0x61), 0x61);
        assert_eq!(case_fold::simple_fold(0x212A), 0x6B);
        assert_eq!(case_fold::simple_fold(0x17F), 0x73);
        assert_eq!(case_fold::simple_fold(0x3C2), 0x3C3);
        assert_eq!(case_fold::simple_fold(0x3C3), 0x3C3);
        assert_eq!(case_fold::simple_fold(0x1E9E), 0xDF);
        assert_eq!(case_fold::simple_fold(0xDF), 0xDF);
        assert_eq!(case_fold::simple_fold(0x130), 0x130);
        assert_eq!(case_fold::simple_fold(0x131), 0x131);
        assert_eq!(case_fold::simple_fold(0xB5), 0x3BC);
        assert_eq!(case_fold::simple_fold(0xD800), 0xD800);
        assert_eq!(case_fold::simple_fold(0x1F600), 0x1F600);
        // Unicode 17 additions are unassigned in the pinned release, so they
        // stay identity, matching the engine's `/iu` behavior.
        assert_eq!(case_fold::simple_fold(0xA7CE), 0xA7CE);
        assert_eq!(case_fold::simple_fold(0x16EA0), 0x16EA0);
    }

    #[test]
    fn simple_folding_is_idempotent_and_covers_the_table() {
        for &(start, end, _) in case_fold::RANGES {
            assert!(start <= end);
            let mut point = start;
            loop {
                let folded = case_fold::simple_fold(point);
                assert_eq!(case_fold::simple_fold(folded), folded, "{point:#X}");
                if point == end {
                    break;
                }
                point += 1;
            }
        }
        let mut previous_end = 0;
        for &(start, end, _) in case_fold::RANGES {
            assert!(start > previous_end, "ranges overlap at {start:#X}");
            previous_end = end;
        }
    }

    #[test]
    fn equal_fold_matches_the_documented_cases() {
        let cases = [
            ("Hello", "HELLO", true),
            ("café", "CAFÉ", true),
            ("K", "\u{212A}", true),
            ("\u{212A}", "k", true),
            ("S", "\u{17F}", true),
            ("\u{3C3}", "\u{3C2}", true),
            ("I", "\u{131}", false),
            ("i", "\u{130}", false),
            ("ss", "\u{DF}", false),
            ("a\n", "A\n", true),
            ("\u{1F600}", "\u{1F600}", true),
            ("", "", true),
            ("", "\0", false),
            ("a.b", "a.b", true),
            ("a.b", "axb", false),
            ("[a-z]", "[a-z]", true),
            ("\\d", "\\d", true),
            ("a*", "aaa", false),
        ];
        for (left, right, expected) in cases {
            assert_eq!(
                equal_fold(&units(left), &units(right)),
                expected,
                "{left:?}"
            );
            assert_eq!(
                equal_fold(&units(right), &units(left)),
                expected,
                "symmetry for {left:?}"
            );
        }

        let lone = vec![u16::from(b'a'), 0xD800];
        let a = vec![u16::from(b'a')];
        assert!(equal_fold(&lone, &lone));
        assert!(!equal_fold(&lone, &a));
        assert!(!equal_fold(&[0xD83D], &units("\u{1F600}")));
    }

    #[test]
    fn ascii_only_and_normalization_contract() {
        assert!(equal_fold(&units("\u{17F}"), &units("s")));
        assert!(!equal_fold_with(&units("\u{17F}"), &units("s"), true));
        assert!(equal_fold_with(&units("stop"), &units("STOP"), true));
        assert!(starts_with_fold_with(
            &units("\u{17F}top"),
            &units("stop"),
            false
        ));
        assert!(!starts_with_fold_with(
            &units("\u{17F}top"),
            &units("stop"),
            true
        ));
        assert!(ends_with_fold_with(
            &units("top\u{17F}"),
            &units("tops"),
            false
        ));
        assert!(!ends_with_fold_with(
            &units("top\u{17F}"),
            &units("tops"),
            true
        ));
        // No normalization is applied.
        assert!(!equal_fold(&units("\u{E9}"), &units("e\u{301}")));
        // Huge needle vs tiny haystack is rejected before scratch allocation.
        let huge = units(&"a".repeat(200_000));
        assert_eq!(index_of_fold(&units("x"), &huge, None), Ok(None));
        assert_eq!(last_index_of_fold(&units("x"), &huge, None), Ok(None));
    }

    #[test]
    fn non_fallible_trim_falls_back_exactly_for_oversized_cutsets() {
        let huge_cutset = units(&"a".repeat(800_000));
        assert_eq!(text(&trim(&units("aaXbb"), Some(&huge_cutset))), "Xbb");
        assert_eq!(
            text(&trim_start(&units("aaXbb"), Some(&huge_cutset))),
            "Xbb"
        );
        assert_eq!(text(&trim_end(&units("bbXaa"), Some(&huge_cutset))), "bbX");
        // The bounded fallback remains linear for long text and preserves
        // supplementary scalar membership.
        let long_text = units(&format!("{}X{}", "a".repeat(100_000), "b".repeat(100_000)));
        assert_eq!(
            text(&trim(&long_text, Some(&huge_cutset))),
            format!("X{}", "b".repeat(100_000))
        );
        let mut huge_supplementary = units(&"a".repeat(800_000));
        huge_supplementary.extend(units("\u{1F600}"));
        assert_eq!(
            text(&trim(
                &units("\u{1F600}X\u{1F600}"),
                Some(&huge_supplementary)
            )),
            "X"
        );
    }

    #[test]
    fn trim_identity_and_small_cutset_behaviour() {
        let unchanged = units("hello");
        assert_eq!(trim_opt(&unchanged, None), None);
        assert_eq!(trim_opt(&unchanged, Some(&units(""))), None);
        assert_eq!(trim_opt(&unchanged, Some(&units("xyz"))), None);
        assert_eq!(trim_start_opt(&unchanged, None), None);
        assert_eq!(trim_end_opt(&unchanged, None), None);
        assert_eq!(
            text(&trim(&units("xyhelloyx"), Some(&units("xy")))),
            "hello"
        );
        // A cutset larger than the small-set threshold still behaves the same.
        let big_cutset = units("abcdefghij");
        assert_eq!(
            text(&trim(&units("abcdefghijXabcdefghij"), Some(&big_cutset))),
            "X"
        );
    }

    #[test]
    fn prefix_and_suffix_matching_keep_newline_rules() {
        assert!(starts_with_fold(&units("Hello World"), &units("HELLO")));
        assert!(!starts_with_fold(&units("Hello"), &units("World")));
        assert!(starts_with_fold(&units("abc"), &units("")));
        assert!(starts_with_fold(&units("(x)"), &units("(x)")));
        assert!(starts_with_fold(&units("|x"), &units("|")));

        assert!(ends_with_fold(&units("Hello World"), &units("WORLD")));
        assert!(!ends_with_fold(&units("Hello"), &units("Hell")));
        assert!(ends_with_fold(&units("abc"), &units("")));
        assert!(!ends_with_fold(&units("a\n"), &units("a")));
        assert!(ends_with_fold(&units("a\n"), &units("\n")));
        assert!(ends_with_fold(&units("a\n"), &units("a\n")));
        assert!(!ends_with_fold(&units("a\r\n"), &units("a")));
    }

    #[test]
    fn index_arguments_clamp_and_reject_non_integers() {
        assert_eq!(to_index(None, 3, 0), Ok(0));
        assert_eq!(to_index(None, 3, 3), Ok(3));
        assert_eq!(to_index(Some(2.0), 3, 0), Ok(2));
        assert_eq!(to_index(Some(2.9), 3, 0), Err(IndexError::NotInteger));
        assert_eq!(to_index(Some(1.5), 3, 0), Err(IndexError::NotInteger));
        assert_eq!(to_index(Some(f64::NAN), 3, 0), Err(IndexError::NotInteger));
        assert_eq!(to_index(Some(f64::INFINITY), 3, 0), Ok(3));
        assert_eq!(to_index(Some(f64::NEG_INFINITY), 3, 0), Ok(0));
        assert_eq!(to_index(Some(-5.0), 3, 0), Ok(0));
        assert_eq!(to_index(Some(-0.0), 3, 0), Ok(0));
        assert_eq!(to_index(Some(99.0), 3, 0), Ok(3));
    }

    #[test]
    fn indices_are_utf16_and_last_index_finds_overlaps() {
        let cases = [
            ("\u{1F600}a", "A", None, Some(2)),
            ("a\u{1F600}b", "B", None, Some(3)),
            ("abc", "z", None, None),
            ("abc", "", None, Some(0)),
            ("abc", "", Some(2.0), Some(2)),
            ("\u{1F600}", "", Some(1.0), Some(1)),
            ("\u{1F600}a", "a", Some(1.0), Some(2)),
            ("abc", "b", Some(-5.0), Some(1)),
            ("abc", "c", Some(f64::INFINITY), None),
            ("abc", "", Some(f64::INFINITY), Some(3)),
            ("abc", "a", Some(99.0), None),
            ("x.a.y", "a.", None, Some(2)),
        ];
        for (haystack, needle, from, expected) in cases {
            assert_eq!(
                index_of_fold(&units(haystack), &units(needle), from),
                Ok(expected),
                "{haystack:?} {needle:?} {from:?}"
            );
        }

        let last_cases = [
            ("aaa", "aa", None, Some(1)),
            ("aaaa", "aa", None, Some(2)),
            ("aAa", "a", None, Some(2)),
            ("a\u{1F600}b\u{1F600}", "B", None, Some(3)),
            ("abc", "z", None, None),
            ("abc", "", None, Some(3)),
            ("abc", "", Some(1.0), Some(1)),
            ("aaaa", "aa", Some(2.0), Some(2)),
            ("aaaa", "aa", Some(1.0), Some(1)),
            ("aaa", "a", Some(0.0), Some(0)),
            ("aaa", "a", Some(-4.0), Some(0)),
            ("\u{212A}\u{212A}", "k", None, Some(1)),
        ];
        for (haystack, needle, from, expected) in last_cases {
            assert_eq!(
                last_index_of_fold(&units(haystack), &units(needle), from),
                Ok(expected),
                "{haystack:?} {needle:?} {from:?}"
            );
        }

        let overlap = units("aaaa");
        for (limit, expected) in [
            (-1.0, 0),
            (0.0, 0),
            (1.0, 1),
            (2.0, 2),
            (3.0, 2),
            (4.0, 2),
            (5.0, 2),
        ] {
            assert_eq!(
                last_index_of_fold(&overlap, &units("aa"), Some(limit)),
                Ok(Some(expected)),
                "limit {limit}"
            );
        }
    }

    #[test]
    fn trim_removes_a_code_point_set_and_defaults_to_js_whitespace() {
        let trim_cases = [
            ("...hi...", ".", "hi"),
            ("##a##", "#", "a"),
            ("xyhelloyx", "xy", "hello"),
            ("\u{1F600}x\u{1F600}", "\u{1F600}", "x"),
            ("  a  ", "", "  a  "),
            ("....", ".", ""),
            ("abc", ".", "abc"),
            ("", ".", ""),
            ("a.b", ".", "a.b"),
        ];
        for (value, chars, expected) in trim_cases {
            assert_eq!(
                text(&trim(&units(value), Some(&units(chars)))),
                expected,
                "{value:?} {chars:?}"
            );
        }

        let lone_text = vec![0xD800, u16::from(b'x'), 0xD800];
        assert_eq!(trim(&lone_text, Some(&[0xD800])), vec![u16::from(b'x')]);

        assert_eq!(
            text(&trim_start(&units("///a/b"), Some(&units("/")))),
            "a/b"
        );
        assert_eq!(text(&trim_end(&units("a/b///"), Some(&units("/")))), "a/b");
        assert_eq!(
            text(&trim_start(&units("\u{1F600}a"), Some(&units("\u{1F600}")))),
            "a"
        );
        assert_eq!(
            text(&trim_end(&units("a\u{1F600}"), Some(&units("\u{1F600}")))),
            "a"
        );

        let js_whitespace = units("\u{FEFF}\t a \n\u{85}");
        assert_eq!(trim(&js_whitespace, None), units("a \n\u{85}"));
        assert_eq!(trim(&units("\u{FEFF} a \u{FEFF}"), None), units("a"));
        assert_eq!(trim(&units("\u{85}a\u{85}"), None), units("\u{85}a\u{85}"));
        assert_eq!(trim_start(&units("  a  "), None), units("a  "));
        assert_eq!(trim_end(&units("  a  "), None), units("  a"));
    }

    /// A source that records how much of the text the search asks for.
    struct TrackingSource<'a> {
        units: &'a [u16],
        reads: usize,
        max_index: Option<usize>,
        hint: Option<usize>,
    }

    impl<'a> TrackingSource<'a> {
        fn new(units: &'a [u16]) -> Self {
            Self {
                units,
                reads: 0,
                max_index: None,
                hint: None,
            }
        }
    }

    impl Utf16Source for TrackingSource<'_> {
        type Error = Infallible;

        fn len(&self) -> usize {
            self.units.len()
        }

        fn set_read_limit(&mut self, end: usize) -> Result<(), Self::Error> {
            self.hint = Some(end);
            Ok(())
        }

        fn unit(&mut self, index: usize) -> Result<u16, Self::Error> {
            self.reads += 1;
            self.max_index = Some(self.max_index.map_or(index, |max| max.max(index)));
            Ok(self.units[index])
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct InjectedFailure;

    struct FailingSource<'a> {
        units: &'a [u16],
        fail_at: usize,
        attempts: usize,
    }

    impl Utf16Source for FailingSource<'_> {
        type Error = InjectedFailure;

        fn len(&self) -> usize {
            self.units.len()
        }

        fn unit(&mut self, index: usize) -> Result<u16, Self::Error> {
            self.attempts += 1;
            if self.attempts >= self.fail_at {
                return Err(InjectedFailure);
            }
            Ok(self.units[index])
        }
    }

    fn as_index_error(
        result: Result<Option<usize>, SearchError<Infallible>>,
    ) -> Result<Option<usize>, IndexError> {
        result.map_err(|error| match error {
            SearchError::Index(error) => error,
            SearchError::Limit => IndexError::ScratchLimit,
            SearchError::Source(never) => match never {},
        })
    }

    #[test]
    fn streaming_search_reads_only_the_relevant_prefix() {
        // Mutation guard: removing the early break in the zero-limit case
        // reads all 1,000,001 text units and fails the assertions below.
        let mut text = units(&"a".repeat(1_000_000));
        text.push(b'z' as u16);

        let mut source = TrackingSource::new(&text);
        assert_eq!(
            last_index_of_fold_source(&mut source, &units("q"), Some(0.0)),
            Ok(None)
        );
        assert_eq!(source.reads, 1, "a zero limit read {} units", source.reads);
        assert_eq!(source.max_index, Some(0));
        assert_eq!(source.hint, Some(10), "the zero-limit read hint changed");

        let mut source = TrackingSource::new(&text);
        assert_eq!(
            last_index_of_fold_source(&mut source, &units("q"), Some(10_000.0)),
            Ok(None)
        );
        assert!(
            source.reads <= 10_002,
            "a limit of 10000 read {} units",
            source.reads
        );
        assert!(source.max_index.is_some_and(|index| index <= 10_001));
        assert_eq!(source.hint, Some(10_010), "the 10000 read hint changed");

        let astral = units(&"\u{1F600}a".repeat(100_000));
        let mut source = TrackingSource::new(&astral);
        assert_eq!(
            last_index_of_fold_source(&mut source, &units("q"), Some(0.0)),
            Ok(None)
        );
        assert_eq!(
            source.reads, 2,
            "a pair boundary read {} units",
            source.reads
        );
        assert_eq!(source.max_index, Some(1));

        let mut source = TrackingSource::new(&astral);
        assert_eq!(
            last_index_of_fold_source(&mut source, &units("q"), Some(1.0)),
            Ok(None)
        );
        assert_eq!(
            source.reads, 2,
            "a mid-pair limit read {} units",
            source.reads
        );
    }

    #[test]
    fn a_source_error_stops_the_scan_immediately() {
        let text = units(&"a".repeat(1_000_000));
        let mut source = FailingSource {
            units: &text,
            fail_at: 2,
            attempts: 0,
        };
        assert_eq!(
            last_index_of_fold_source(&mut source, &units("q"), Some(1.0)),
            Err(SearchError::Source(InjectedFailure))
        );
        assert_eq!(
            source.attempts, 2,
            "the scan attempted {} reads including the failed one",
            source.attempts
        );
    }

    #[test]
    fn streaming_search_matches_the_slice_search() {
        let texts = [
            units(""),
            units("a"),
            units("abc"),
            units("aaaa"),
            units("abababab"),
            units("\u{1F600}a\u{1F600}a"),
            vec![0xD800, 0x0061, 0xDC00, 0x0061],
            vec![0xD800],
            units("\u{03C3}\u{03A3}x\u{03C3}"),
        ];
        let searches = [
            units(""),
            units("a"),
            units("abab"),
            units("A"),
            units("\u{1F600}"),
            vec![0xDE00],
            units("q"),
        ];
        let limits = [
            None,
            Some(-1.0),
            Some(0.0),
            Some(1.0),
            Some(2.0),
            Some(3.0),
            Some(4.0),
            Some(5.0),
            Some(f64::INFINITY),
        ];
        for text in &texts {
            for search in &searches {
                for limit in limits {
                    let expected = last_index_of_fold(text, search, limit);
                    let mut source = TrackingSource::new(text);
                    assert_eq!(
                        as_index_error(last_index_of_fold_source(&mut source, search, limit)),
                        expected,
                        "lastIndexOfFold {text:?} {search:?} {limit:?}"
                    );
                    let expected = index_of_fold(text, search, limit);
                    let mut source = TrackingSource::new(text);
                    assert_eq!(
                        as_index_error(index_of_fold_source(&mut source, search, limit)),
                        expected,
                        "indexOfFold {text:?} {search:?} {limit:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn folded_search_stays_linear_on_repeated_prefixes() {
        let ascii_prefix = units(&"a".repeat(100_000));
        let mut miss = ascii_prefix.clone();
        miss.push(b'c' as u16);
        let mut needle = ascii_prefix.clone();
        needle.push(b'b' as u16);
        assert_eq!(index_of_fold(&miss, &needle, None), Ok(None));
        assert_eq!(last_index_of_fold(&miss, &needle, None), Ok(None));

        let mut hit = ascii_prefix.clone();
        hit.extend_from_slice(&ascii_prefix);
        hit.push(b'b' as u16);
        assert_eq!(index_of_fold(&hit, &needle, None), Ok(Some(100_000)));
        assert_eq!(last_index_of_fold(&hit, &needle, None), Ok(Some(100_000)));

        let astral = units(&"\u{1F600}".repeat(50_000));
        let mut astral_text = astral.clone();
        astral_text.push(b'x' as u16);
        let mut astral_needle = astral.clone();
        astral_needle.push(b'y' as u16);
        assert_eq!(index_of_fold(&astral_text, &astral_needle, None), Ok(None));
        assert_eq!(
            last_index_of_fold(&astral_text, &astral_needle, None),
            Ok(None)
        );

        let folded_block = units(&"\u{3C3}".repeat(50_000));
        let mut folded_needle = units(&"\u{3A3}".repeat(50_000));
        folded_needle.push(b'y' as u16);
        let mut folded_hit = folded_block.clone();
        folded_hit.extend_from_slice(&folded_needle[..folded_needle.len() - 1]);
        folded_hit.push(b'y' as u16);
        assert_eq!(
            index_of_fold(&folded_hit, &folded_needle, None),
            Ok(Some(50_000))
        );
        assert_eq!(
            last_index_of_fold(&folded_hit, &folded_needle, None),
            Ok(Some(50_000))
        );
    }

    #[test]
    fn folded_search_keeps_unicode_and_overlap_semantics() {
        let index_cases = [
            ("aaaa", "aa", Some(0)),
            ("aaab", "aab", Some(1)),
            ("xabab", "abA", Some(1)),
            ("kK", "K\u{212A}", Some(0)),
            ("\u{3A3}\u{3A3}x\u{3A3}\u{3A3}y", "\u{3A3}\u{3A3}y", Some(3)),
            ("\u{1F600}a\u{1F600}a", "A\u{1F600}", Some(2)),
        ];
        for (haystack, needle, expected) in index_cases {
            assert_eq!(
                index_of_fold(&units(haystack), &units(needle), None),
                Ok(expected),
                "{haystack:?} {needle:?}"
            );
        }
        assert_eq!(
            index_of_fold(&units("\u{1F600}a"), &units("a"), Some(1.0)),
            Ok(Some(2))
        );
        assert_eq!(
            index_of_fold(&units("\u{1F600}"), &[0xDE00], None),
            Ok(None)
        );

        let last_cases = [
            ("aaaa", "aa", Some(2)),
            ("aaa", "aa", Some(1)),
            ("xababA", "abA", Some(3)),
            ("\u{1F600}\u{1F600}", "\u{1F600}", Some(2)),
        ];
        for (haystack, needle, expected) in last_cases {
            assert_eq!(
                last_index_of_fold(&units(haystack), &units(needle), None),
                Ok(expected),
                "{haystack:?} {needle:?}"
            );
        }
        let folded = units(&"\u{3C3}".repeat(1000));
        assert_eq!(
            last_index_of_fold(&folded, &units("\u{3C3}\u{3C3}"), None),
            Ok(Some(998))
        );
    }

    #[test]
    fn last_index_stops_at_a_small_limit() {
        let astral = units(&format!("{}needle", "\u{1F600}".repeat(1_000_000)));
        assert_eq!(
            last_index_of_fold(&astral, &units("zzz"), Some(0.0)),
            Ok(None)
        );
        assert_eq!(
            last_index_of_fold(&astral, &units("NEEDLE"), Some(0.0)),
            Ok(None)
        );

        let trailing = units(&format!("needle{}", "x".repeat(1_000_000)));
        assert_eq!(
            last_index_of_fold(&trailing, &units("NEEDLE"), Some(0.0)),
            Ok(Some(0))
        );
        let at_limit = units(&format!("{}b", "a".repeat(1_000_000)));
        assert_eq!(
            last_index_of_fold(&at_limit, &units("B"), Some(1_000_000.0)),
            Ok(Some(1_000_000))
        );
        assert_eq!(
            last_index_of_fold(&at_limit, &units("B"), Some(999_999.0)),
            Ok(None)
        );

        let pending = units(&format!("ab{}", "x".repeat(1_000_000)));
        assert_eq!(
            last_index_of_fold(&pending, &units("abc"), Some(0.0)),
            Ok(None)
        );
        let mid_pair = units(&format!("\u{1F600}{}", "a".repeat(1_000_000)));
        assert_eq!(
            last_index_of_fold(&mid_pair, &units("a"), Some(1.0)),
            Ok(None)
        );
        assert_eq!(
            last_index_of_fold(&pending, &units("ab"), Some(0.0)),
            Ok(Some(0))
        );

        let folded = units(&format!("{}x", "\u{3C3}".repeat(1_000_000)));
        assert_eq!(
            last_index_of_fold(&folded, &units("\u{3A3}"), Some(0.0)),
            Ok(Some(0))
        );
        let folded_tail = units(&format!("\u{3C3}{}", "\u{3A3}".repeat(1_000_000)));
        assert_eq!(
            last_index_of_fold(&folded_tail, &units("z"), Some(0.0)),
            Ok(None)
        );
    }
}
