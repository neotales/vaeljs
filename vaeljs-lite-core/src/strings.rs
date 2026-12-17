//! Native `vael:strings` binding for the QuickJS runtime.
//!
//! Folded matching and trimming logic lives in the engine-neutral
//! `vaeljs_builtins::strings` module. This file creates QuickJS function objects
//! that call it and exports them from a native QuickJS module. There is no
//! ECMAScript implementation and no ECMAScript module wrapper.
//!
//! The binding converts through QuickJS's UTF-16 accessors, not through a Rust
//! `String`. A lone surrogate is preserved, so it is compared as itself and
//! never matches half of a surrogate pair.

use std::slice;

use rquickjs::function::This;
use rquickjs::{
    Ctx, Exception, Function, Object, Result, Value, function::Opt, module::ModuleDef, qjs,
};

use vaeljs_builtins::strings as logic;

/// Counts engine text units copied for the streaming-search tests.
#[cfg(feature = "test-support")]
static TEXT_UNITS_READ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts engine windows copied for the streaming-search tests.
#[cfg(feature = "test-support")]
static TEXT_WINDOWS_READ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts every source read attempt, including the one that fails.
#[cfg(feature = "test-support")]
static TEXT_READ_ATTEMPTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Number of successful windows before an injected read failure.
#[cfg(feature = "test-support")]
static FAIL_AFTER_LOADS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(usize::MAX);

/// Sentinel for no injected read failure.
#[cfg(feature = "test-support")]
const NO_INJECTED_FAILURE: usize = usize::MAX;

/// Returns `(units, windows)` copied from QuickJS strings by the streaming
/// search.
#[cfg(feature = "test-support")]
pub(crate) fn test_reads() -> (usize, usize) {
    (
        TEXT_UNITS_READ.load(std::sync::atomic::Ordering::Relaxed),
        TEXT_WINDOWS_READ.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Returns the number of source read attempts, including a failed one.
#[cfg(feature = "test-support")]
pub(crate) fn test_attempts() -> usize {
    TEXT_READ_ATTEMPTS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Resets the streaming-search read counters and injected failure.
#[cfg(feature = "test-support")]
pub(crate) fn reset_test_reads() {
    TEXT_UNITS_READ.store(0, std::sync::atomic::Ordering::Relaxed);
    TEXT_WINDOWS_READ.store(0, std::sync::atomic::Ordering::Relaxed);
    TEXT_READ_ATTEMPTS.store(0, std::sync::atomic::Ordering::Relaxed);
    FAIL_AFTER_LOADS.store(NO_INJECTED_FAILURE, std::sync::atomic::Ordering::Relaxed);
}

/// Makes the read after `loads` successful windows fail with a guest-visible
/// exception.
#[cfg(feature = "test-support")]
pub(crate) fn fail_after_loads(loads: usize) {
    FAIL_AFTER_LOADS.store(loads, std::sync::atomic::Ordering::Relaxed);
}

/// Returns whether the current load should be the injected failure.
#[cfg(feature = "test-support")]
fn should_fail_load() -> bool {
    let remaining = FAIL_AFTER_LOADS.load(std::sync::atomic::Ordering::Relaxed);
    if remaining == NO_INJECTED_FAILURE {
        return false;
    }
    if remaining == 0 {
        FAIL_AFTER_LOADS.store(NO_INJECTED_FAILURE, std::sync::atomic::Ordering::Relaxed);
        return true;
    }
    FAIL_AFTER_LOADS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    false
}

/// Creates the frozen public module object.
///
/// The object is created once per context. The registry and the native module
/// both use this same object, so each named export is the same function object
/// as the matching registry property.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    crate::native::define_own_method(
        ctx,
        &object,
        "equalFold",
        Function::new(ctx.clone(), equal_fold)?,
        2,
    )?;
    crate::native::define_own_method(
        ctx,
        &object,
        "startsWithFold",
        Function::new(ctx.clone(), starts_with_fold)?,
        2,
    )?;
    crate::native::define_own_method(
        ctx,
        &object,
        "endsWithFold",
        Function::new(ctx.clone(), ends_with_fold)?,
        2,
    )?;
    crate::native::define_own_method(
        ctx,
        &object,
        "indexOfFold",
        Function::new(ctx.clone(), index_of_fold)?,
        3,
    )?;
    crate::native::define_own_method(
        ctx,
        &object,
        "lastIndexOfFold",
        Function::new(ctx.clone(), last_index_of_fold)?,
        3,
    )?;
    crate::native::define_own_method(ctx, &object, "trim", Function::new(ctx.clone(), trim)?, 2)?;
    crate::native::define_own_method(
        ctx,
        &object,
        "trimStart",
        Function::new(ctx.clone(), trim_start)?,
        2,
    )?;
    crate::native::define_own_method(
        ctx,
        &object,
        "trimEnd",
        Function::new(ctx.clone(), trim_end)?,
        2,
    )?;
    super::vael::freeze(ctx, &object)?;
    Ok(object)
}

/// Reads a required string argument as UTF-16 code units.
///
/// A missing argument is `undefined` and reports the same `TypeError` as any
/// other non-string value.
fn required_string<'js>(
    ctx: &Ctx<'js>,
    value: &Opt<Value<'js>>,
    message: &str,
    budget: &logic::ScratchBudget,
) -> Result<Vec<u16>> {
    let Some(value) = value.0.as_ref() else {
        return Err(Exception::throw_type(ctx, message));
    };
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, message));
    }
    js_units(ctx, value, budget)
}

/// Reads a required string argument without copying it.
fn required_string_value<'js>(
    ctx: &Ctx<'js>,
    value: &Opt<Value<'js>>,
    message: &str,
) -> Result<Value<'js>> {
    let Some(value) = value.0.as_ref() else {
        return Err(Exception::throw_type(ctx, message));
    };
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, message));
    }
    Ok(value.clone())
}

/// Returns the UTF-16 length of a string primitive without converting it.
fn js_length<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<usize> {
    let raw = unsafe {
        qjs::JS_GetProperty(
            ctx.as_raw().as_ptr(),
            value.as_raw(),
            qjs::JS_ATOM_length as qjs::JSAtom,
        )
    };
    if unsafe { qjs::JS_IsException(raw) } {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    let length = unsafe { Value::from_raw(ctx.clone(), raw) };
    length
        .as_number()
        .map(|length| length as usize)
        .ok_or(rquickjs::Error::Unknown)
}

/// A forward-readable QuickJS string that copies bounded windows on demand.
///
/// QuickJS has no public per-code-unit accessor. The adapter calls the
/// captured `String.prototype.slice` intrinsic and converts only one bounded
/// window at a time, so a small `fromIndex` does not copy the whole string.
struct Utf16Text<'a, 'js> {
    budget: &'a logic::ScratchBudget,
    ctx: Ctx<'js>,
    text: Value<'js>,
    slice: Function<'js>,
    length: usize,
    read_limit: usize,
    window_start: usize,
    window: Vec<u16>,
}

impl<'a, 'js> Utf16Text<'a, 'js> {
    fn new(ctx: &Ctx<'js>, text: &Value<'js>, budget: &'a logic::ScratchBudget) -> Result<Self> {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let slice = state
            .slice
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?;
        let length = js_length(ctx, text)?;
        let window_bytes = logic::WINDOW_UNITS
            .checked_mul(2)
            .ok_or_else(|| Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE))?;
        if !budget.charge(window_bytes) {
            return Err(Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE));
        }
        let mut window = Vec::new();
        if window.try_reserve_exact(logic::WINDOW_UNITS).is_err() {
            return Err(Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE));
        }
        Ok(Self {
            budget,
            ctx: ctx.clone(),
            text: text.clone(),
            slice,
            length,
            read_limit: usize::MAX,
            window_start: 0,
            window,
        })
    }

    fn load(&mut self, requested: usize) -> Result<()> {
        #[cfg(feature = "test-support")]
        if should_fail_load() {
            return Err(Exception::throw_message(
                &self.ctx,
                "injected strings read failure",
            ));
        }
        // Align loads to fixed block boundaries so backward scans reuse each
        // window instead of reloading on every code unit.
        let start = requested & !(logic::WINDOW_UNITS - 1);
        let end = (start + logic::WINDOW_UNITS)
            .min(self.length)
            .min(self.read_limit.max(requested + 1));
        // The QuickJS UTF-16 conversion buffer is live at the same time as the
        // retained window slice, so charge that conversion peak before
        // allocating it and release it once the C buffer is dropped.
        let temp_units = end.saturating_sub(start).min(logic::WINDOW_UNITS);
        let temp_bytes = temp_units
            .checked_mul(2)
            .ok_or_else(|| Exception::throw_range(&self.ctx, logic::SCRATCH_LIMIT_MESSAGE))?;
        if !self.budget.charge(temp_bytes) {
            return Err(Exception::throw_range(
                &self.ctx,
                logic::SCRATCH_LIMIT_MESSAGE,
            ));
        }
        let piece: Value<'js> = match self.slice.call((This(self.text.clone()), start, end)) {
            Ok(piece) => piece,
            Err(error) => {
                self.budget.release(temp_bytes);
                return Err(error);
            }
        };
        {
            let mut length: qjs::size_t = 0;
            let raw = unsafe {
                qjs::JS_ToCStringLenUTF16(self.ctx.as_raw().as_ptr(), &mut length, piece.as_raw())
            };
            if raw.is_null() {
                self.budget.release(temp_bytes);
                return Err(if self.ctx.has_exception() {
                    rquickjs::Error::Exception
                } else {
                    rquickjs::Error::Unknown
                });
            }
            // SAFETY: QuickJS returns `length` initialized UTF-16 code units
            // valid until `JS_FreeCStringUTF16`.
            let units = unsafe { slice::from_raw_parts(raw, length as usize) };
            if units.len() > logic::WINDOW_UNITS || units.len() > temp_units {
                unsafe { qjs::JS_FreeCStringUTF16(self.ctx.as_raw().as_ptr(), raw) };
                self.budget.release(temp_bytes);
                return Err(Exception::throw_range(
                    &self.ctx,
                    logic::SCRATCH_LIMIT_MESSAGE,
                ));
            }
            self.window.clear();
            self.window.extend_from_slice(units);
            unsafe { qjs::JS_FreeCStringUTF16(self.ctx.as_raw().as_ptr(), raw) };
        }
        self.budget.release(temp_bytes);
        self.window_start = start;
        #[cfg(feature = "test-support")]
        {
            TEXT_UNITS_READ.fetch_add(self.window.len(), std::sync::atomic::Ordering::Relaxed);
            TEXT_WINDOWS_READ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }
}

impl logic::Utf16Source for Utf16Text<'_, '_> {
    type Error = rquickjs::Error;

    fn len(&self) -> usize {
        self.length
    }

    fn set_read_limit(&mut self, end: usize) -> std::result::Result<(), Self::Error> {
        self.read_limit = end;
        Ok(())
    }

    fn unit(&mut self, index: usize) -> std::result::Result<u16, Self::Error> {
        #[cfg(feature = "test-support")]
        TEXT_READ_ATTEMPTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if index < self.window_start || index >= self.window_start + self.window.len() {
            self.load(index)?;
        }
        self.window
            .get(index - self.window_start)
            .copied()
            .ok_or(rquickjs::Error::Unknown)
    }
}

/// Reads an optional string argument, distinguishing `undefined` from a
/// non-string value.
fn optional_string<'js>(
    ctx: &Ctx<'js>,
    value: &Opt<Value<'js>>,
    message: &str,
    budget: &logic::ScratchBudget,
) -> Result<Option<Vec<u16>>> {
    let Some(value) = value.0.as_ref() else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    required_string(ctx, &Opt(Some(value.clone())), message, budget).map(Some)
}

/// Reads an optional numeric index argument.
fn optional_index<'js>(ctx: &Ctx<'js>, value: &Opt<Value<'js>>) -> Result<Option<f64>> {
    let Some(value) = value.0.as_ref() else {
        return Ok(None);
    };
    if value.is_undefined() {
        return Ok(None);
    }
    if !value.is_number() {
        return Err(Exception::throw_type(ctx, logic::FROM_INDEX_NOT_NUMBER));
    }
    value
        .as_number()
        .map(Some)
        .ok_or_else(|| Exception::throw_type(ctx, logic::FROM_INDEX_NOT_NUMBER))
}

/// Converts a JavaScript string to UTF-16 code units without replacing lone
/// surrogates, enforcing the bounded scratch limit and fallible reservation.
fn js_units<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    budget: &logic::ScratchBudget,
) -> Result<Vec<u16>> {
    let length = js_length(ctx, value)?;
    if length > logic::MAX_SCRATCH_UNITS {
        return Err(Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE));
    }
    let bytes = length
        .checked_mul(2)
        .ok_or_else(|| Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE))?;
    // Charge the owned Rust UTF-16 vector.
    if !budget.charge(bytes) {
        return Err(Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE));
    }
    // The QuickJS conversion buffer is live at the same time as the Rust
    // vector, so charge that peak as well and release it once the C buffer is
    // dropped.
    if !budget.charge(bytes) {
        budget.release(bytes);
        return Err(Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE));
    }
    let mut unit_count: qjs::size_t = 0;
    let raw = unsafe {
        qjs::JS_ToCStringLenUTF16(ctx.as_raw().as_ptr(), &mut unit_count, value.as_raw())
    };
    if raw.is_null() {
        budget.release(bytes);
        budget.release(bytes);
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    // SAFETY: QuickJS returns `length` initialized UTF-16 code units that stay
    // valid until `JS_FreeCStringUTF16`.
    let units = unsafe { slice::from_raw_parts(raw, unit_count as usize) };
    if units.len() > length {
        unsafe { qjs::JS_FreeCStringUTF16(ctx.as_raw().as_ptr(), raw) };
        budget.release(bytes);
        budget.release(bytes);
        return Err(Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE));
    }
    let mut out = Vec::new();
    if out.try_reserve_exact(units.len()).is_err() {
        unsafe { qjs::JS_FreeCStringUTF16(ctx.as_raw().as_ptr(), raw) };
        budget.release(bytes);
        budget.release(bytes);
        return Err(Exception::throw_range(ctx, logic::SCRATCH_LIMIT_MESSAGE));
    }
    out.extend_from_slice(units);
    unsafe { qjs::JS_FreeCStringUTF16(ctx.as_raw().as_ptr(), raw) };
    // The conversion buffer is gone; keep only the owned vector charged.
    budget.release(bytes);
    Ok(out)
}

/// Converts UTF-16 code units to a JavaScript string, preserving lone
/// surrogates.
fn js_string<'js>(ctx: &Ctx<'js>, units: &[u16]) -> Result<Value<'js>> {
    let raw = unsafe {
        qjs::JS_NewStringUTF16(
            ctx.as_raw().as_ptr(),
            units.as_ptr(),
            units.len() as qjs::size_t,
        )
    };
    if unsafe { qjs::JS_IsException(raw) } {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    // SAFETY: the value is a fresh string owned by this context.
    Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
}

/// Returns a found index, or `-1` when nothing matched.
fn index_value(index: Option<usize>) -> f64 {
    index.map_or(-1.0, |index| index as f64)
}

fn ascii_only_option<'js>(ctx: &Ctx<'js>, value: &Opt<Value<'js>>) -> Result<bool> {
    let Some(value) = value.0.as_ref() else {
        return Ok(false);
    };
    if value.is_undefined() {
        return Ok(false);
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(Exception::throw_type(ctx, "options must be a plain object"));
    }
    let Some(object) = value.as_object() else {
        return Err(Exception::throw_type(ctx, "options must be a plain object"));
    };
    let raw = ctx.as_raw().as_ptr();
    let atom = unsafe { qjs::JS_NewAtom(raw, c"asciiOnly".as_ptr()) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(Exception::throw_type(ctx, "options must be a plain object"));
    }
    let found = unsafe { qjs::JS_GetOwnProperty(raw, std::ptr::null_mut(), object.as_raw(), atom) };
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    if found < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            Exception::throw_type(ctx, "options must be a plain object")
        });
    }
    if found == 0 {
        return Ok(false);
    }
    let field: Value<'js> = object.get("asciiOnly")?;
    if field.is_undefined() {
        return Ok(false);
    }
    field
        .as_bool()
        .ok_or_else(|| Exception::throw_type(ctx, "options.asciiOnly must be a boolean"))
}

fn equal_fold<'js>(
    ctx: Ctx<'js>,
    text: Opt<Value<'js>>,
    other: Opt<Value<'js>>,
    options: Opt<Value<'js>>,
) -> Result<bool> {
    let text_value = required_string_value(&ctx, &text, logic::TEXT_MESSAGE)?;
    let other_value = required_string_value(&ctx, &other, logic::OTHER_MESSAGE)?;
    let ascii_only = ascii_only_option(&ctx, &options)?;
    let text_length = js_length(&ctx, &text_value)?;
    let other_length = js_length(&ctx, &other_value)?;
    let budget = logic::ScratchBudget::new();
    if text_length >= other_length {
        let other_units = js_units(&ctx, &other_value, &budget)?;
        let mut source = Utf16Text::new(&ctx, &text_value, &budget)?;
        logic::equal_fold_source_slice(&mut source, &other_units, ascii_only)
    } else {
        let text_units = js_units(&ctx, &text_value, &budget)?;
        let mut source = Utf16Text::new(&ctx, &other_value, &budget)?;
        logic::equal_fold_source_slice(&mut source, &text_units, ascii_only)
    }
}

fn starts_with_fold<'js>(
    ctx: Ctx<'js>,
    text: Opt<Value<'js>>,
    prefix: Opt<Value<'js>>,
    options: Opt<Value<'js>>,
) -> Result<bool> {
    let text_value = required_string_value(&ctx, &text, logic::TEXT_MESSAGE)?;
    let prefix_value = required_string_value(&ctx, &prefix, logic::PREFIX_MESSAGE)?;
    // Validate options before copying the needle: a reentrant `asciiOnly`
    // getter can then never overlap multiple independently budgeted copies.
    let ascii_only = ascii_only_option(&ctx, &options)?;
    let budget = logic::ScratchBudget::new();
    let prefix = js_units(&ctx, &prefix_value, &budget)?;
    let mut source = Utf16Text::new(&ctx, &text_value, &budget)?;
    logic::starts_with_fold_source(&mut source, &prefix, ascii_only)
}

fn ends_with_fold<'js>(
    ctx: Ctx<'js>,
    text: Opt<Value<'js>>,
    suffix: Opt<Value<'js>>,
    options: Opt<Value<'js>>,
) -> Result<bool> {
    let text_value = required_string_value(&ctx, &text, logic::TEXT_MESSAGE)?;
    let suffix_value = required_string_value(&ctx, &suffix, logic::SUFFIX_MESSAGE)?;
    // Validate options before copying the needle: a reentrant `asciiOnly`
    // getter can then never overlap multiple independently budgeted copies.
    let ascii_only = ascii_only_option(&ctx, &options)?;
    let budget = logic::ScratchBudget::new();
    let suffix = js_units(&ctx, &suffix_value, &budget)?;
    let mut source = Utf16Text::new(&ctx, &text_value, &budget)?;
    logic::ends_with_fold_source(&mut source, &suffix, ascii_only)
}

fn index_of_fold<'js>(
    ctx: Ctx<'js>,
    text: Opt<Value<'js>>,
    search: Opt<Value<'js>>,
    from_index: Opt<Value<'js>>,
) -> Result<f64> {
    let text = required_string_value(&ctx, &text, logic::TEXT_MESSAGE)?;
    let budget = logic::ScratchBudget::new();
    let search = required_string(&ctx, &search, logic::SEARCH_MESSAGE, &budget)?;
    let from_index = optional_index(&ctx, &from_index)?;
    let mut source = Utf16Text::new(&ctx, &text, &budget)?;
    match logic::index_of_fold_source_with_budget(&mut source, &search, from_index, &budget) {
        Ok(index) => Ok(index_value(index)),
        Err(logic::SearchError::Index(error)) => Err(Exception::throw_range(&ctx, error.message())),
        Err(logic::SearchError::Limit) => {
            Err(Exception::throw_range(&ctx, logic::SCRATCH_LIMIT_MESSAGE))
        }
        Err(logic::SearchError::Source(error)) => Err(error),
    }
}

fn last_index_of_fold<'js>(
    ctx: Ctx<'js>,
    text: Opt<Value<'js>>,
    search: Opt<Value<'js>>,
    from_index: Opt<Value<'js>>,
) -> Result<f64> {
    let text = required_string_value(&ctx, &text, logic::TEXT_MESSAGE)?;
    let budget = logic::ScratchBudget::new();
    let search = required_string(&ctx, &search, logic::SEARCH_MESSAGE, &budget)?;
    let from_index = optional_index(&ctx, &from_index)?;
    let mut source = Utf16Text::new(&ctx, &text, &budget)?;
    match logic::last_index_of_fold_source_with_budget(&mut source, &search, from_index, &budget) {
        Ok(index) => Ok(index_value(index)),
        Err(logic::SearchError::Index(error)) => Err(Exception::throw_range(&ctx, error.message())),
        Err(logic::SearchError::Limit) => {
            Err(Exception::throw_range(&ctx, logic::SCRATCH_LIMIT_MESSAGE))
        }
        Err(logic::SearchError::Source(error)) => Err(error),
    }
}

fn trim<'js>(ctx: Ctx<'js>, text: Opt<Value<'js>>, chars: Opt<Value<'js>>) -> Result<Value<'js>> {
    let original = required_string_value(&ctx, &text, logic::TEXT_MESSAGE)?;
    let budget = logic::ScratchBudget::new();
    let text = required_string(&ctx, &text, logic::TEXT_MESSAGE, &budget)?;
    let chars = optional_string(&ctx, &chars, logic::CHARS_MESSAGE, &budget)?;
    match logic::trim_opt_with_budget(&text, chars.as_deref(), &budget) {
        Ok(Some(result)) => js_string(&ctx, &result),
        Ok(None) => Ok(original),
        Err(logic::ScratchLimit) => Err(Exception::throw_range(&ctx, logic::SCRATCH_LIMIT_MESSAGE)),
    }
}

fn trim_start<'js>(
    ctx: Ctx<'js>,
    text: Opt<Value<'js>>,
    chars: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    let original = required_string_value(&ctx, &text, logic::TEXT_MESSAGE)?;
    let budget = logic::ScratchBudget::new();
    let text = required_string(&ctx, &text, logic::TEXT_MESSAGE, &budget)?;
    let chars = optional_string(&ctx, &chars, logic::CHARS_MESSAGE, &budget)?;
    match logic::trim_start_opt_with_budget(&text, chars.as_deref(), &budget) {
        Ok(Some(result)) => js_string(&ctx, &result),
        Ok(None) => Ok(original),
        Err(logic::ScratchLimit) => Err(Exception::throw_range(&ctx, logic::SCRATCH_LIMIT_MESSAGE)),
    }
}

fn trim_end<'js>(
    ctx: Ctx<'js>,
    text: Opt<Value<'js>>,
    chars: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    let original = required_string_value(&ctx, &text, logic::TEXT_MESSAGE)?;
    let budget = logic::ScratchBudget::new();
    let text = required_string(&ctx, &text, logic::TEXT_MESSAGE, &budget)?;
    let chars = optional_string(&ctx, &chars, logic::CHARS_MESSAGE, &budget)?;
    match logic::trim_end_opt_with_budget(&text, chars.as_deref(), &budget) {
        Ok(Some(result)) => js_string(&ctx, &result),
        Ok(None) => Ok(original),
        Err(logic::ScratchLimit) => Err(Exception::throw_range(&ctx, logic::SCRATCH_LIMIT_MESSAGE)),
    }
}

/// The native QuickJS module served for `vael:strings`.
pub(super) struct StringsModule;

impl ModuleDef for StringsModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in logic::EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, logic::SPECIFIER, logic::EXPORTS, false)
    }
}
