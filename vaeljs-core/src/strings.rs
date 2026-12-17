//! Native V8 binding for `vael:strings`.
//!
//! The folded matching and trimming logic lives in the engine-neutral
//! `vaeljs_builtins::strings` module. This file creates V8 function objects that
//! call it, registers an eagerly evaluated ESM facade with those named exports,
//! and installs the same object in the realm's built-in registry. There is no
//! ECMAScript implementation.
//!
//! The binding reads and writes UTF-16 code units directly. Converting through
//! a Rust `String` would replace a lone surrogate with U+FFFD and break the
//! module's documented identity rule for lone surrogates.
//!
//! `indexOfFold` and `lastIndexOfFold` copy bounded windows instead of the
//! whole string. V8's `write_v2` may traverse a rope's internal structure, so
//! this binding claims bounded copied units and retained window memory, not a
//! time bound for that internal traversal.

use deno_core::JsRuntime;
use deno_core::v8;

use vaeljs_builtins::strings as logic;

/// Counts engine text reads for the streaming-search tests.
#[cfg(feature = "test-support")]
static TEXT_UNITS_READ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts engine windows read for the streaming-search tests.
#[cfg(feature = "test-support")]
static TEXT_WINDOWS_READ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Returns `(units, windows)` copied from V8 strings by the streaming search.
#[cfg(feature = "test-support")]
pub(crate) fn test_reads() -> (usize, usize) {
    (
        TEXT_UNITS_READ.load(std::sync::atomic::Ordering::Relaxed),
        TEXT_WINDOWS_READ.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Resets the streaming-search read counters.
#[cfg(feature = "test-support")]
pub(crate) fn reset_test_reads() {
    TEXT_UNITS_READ.store(0, std::sync::atomic::Ordering::Relaxed);
    TEXT_WINDOWS_READ.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// The global that carries the native built-in entry to the realm shim.
///
/// The shim reads it once, builds the registry, and the runtime removes it
/// immediately afterwards. It is not a user-facing global.
pub(crate) const NATIVE_ENTRIES_GLOBAL: &str = "__vaelNativeStrings";

/// Installs the native `vael:strings` object, its module, and the shim entry.
///
/// The object is frozen. Every named export is a native V8 function object and
/// the same function object is the matching registry property and module
/// export. The ESM facade is registered and evaluated eagerly in the normal
/// module map, so static imports, dynamic imports, and the loader all see one
/// module instance.
pub(crate) fn install(js: &mut JsRuntime) -> Result<(), String> {
    let context = js.main_context();
    {
        v8::scope!(let scope, js.v8_isolate());
        let context_local = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context_local);
        let object = v8::Object::new(scope);
        export_functions(scope, &object);
        freeze(scope, &object)?;
        install_entries_global(scope, &object)?;
    }
    let facade = crate::runtime::build_esm_facade(
        &format!("globalThis.{NATIVE_ENTRIES_GLOBAL}[0][1]"),
        logic::EXPORTS,
        false,
    );
    if let Err(error) =
        crate::runtime::register_native_esm_module(js, logic::SPECIFIER, facade.into())
    {
        let _ = remove_entries_global(js);
        return Err(error);
    }
    Ok(())
}

/// Removes the internal entries global after the realm shim has read it.
///
/// The registry and the native module already hold the object, so the internal
/// global is not needed after installation.
pub(crate) fn remove_entries_global(js: &mut JsRuntime) -> Result<(), String> {
    let context = js.main_context();
    v8::scope!(let scope, js.v8_isolate());
    let context_local = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context_local);
    let global = scope.get_current_context().global(scope);
    let key = v8::String::new(scope, NATIVE_ENTRIES_GLOBAL)
        .ok_or_else(|| "cannot allocate the native strings entries key".to_string())?;
    global
        .delete(scope, key.into())
        .ok_or_else(|| "cannot remove the native strings entries global".to_string())?;
    Ok(())
}

/// Creates one native function per export on the module object.
fn export_functions<'s>(scope: &mut v8::PinScope<'s, '_>, object: &v8::Local<'s, v8::Object>) {
    macro_rules! export {
        ($name:literal, $function:ident, $length:literal) => {{
            let function = v8::Function::new(scope, $function)
                .expect("a native strings function allocation failed");
            set_function_metadata(scope, &function, $name, $length);
            set_export(scope, object, $name, function);
        }};
    }
    export!("equalFold", equal_fold, 2);
    export!("startsWithFold", starts_with_fold, 2);
    export!("endsWithFold", ends_with_fold, 2);
    export!("indexOfFold", index_of_fold, 3);
    export!("lastIndexOfFold", last_index_of_fold, 3);
    export!("trim", trim, 2);
    export!("trimStart", trim_start, 2);
    export!("trimEnd", trim_end, 2);
}

/// Restores the function `name` and `length` the ECMAScript implementation had.
///
/// `v8::Function::new` creates an anonymous callback with length zero. Both are
/// configurable own properties, so the binding replaces them with the declared
/// name and parameter count. They stay non-writable and non-enumerable.
fn set_function_metadata(
    scope: &mut v8::PinScope<'_, '_>,
    function: &v8::Local<'_, v8::Function>,
    name: &str,
    length: i32,
) {
    let name_value = v8::String::new(scope, name).expect("a function name fits a V8 string");
    set_function_property(scope, function, "name", name_value.into());
    let length_value = v8::Integer::new(scope, length);
    set_function_property(scope, function, "length", length_value.into());
}

/// Defines one non-writable, non-enumerable, configurable function property.
fn set_function_property(
    scope: &mut v8::PinScope<'_, '_>,
    function: &v8::Local<'_, v8::Function>,
    key: &str,
    value: v8::Local<'_, v8::Value>,
) {
    let key = v8::String::new(scope, key).expect("a function property key fits a V8 string");
    let mut descriptor = v8::PropertyDescriptor::new_from_value_writable(value, false);
    descriptor.set_configurable(true);
    descriptor.set_enumerable(false);
    assert!(
        function.define_property(scope, key.into(), &descriptor) == Some(true),
        "setting a native function property failed"
    );
}

/// Sets one named export on the object.
fn set_export<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: &v8::Local<'s, v8::Object>,
    name: &str,
    function: v8::Local<'s, v8::Function>,
) {
    let key = v8::String::new(scope, name).expect("an export name is a valid V8 string");
    let value: v8::Local<'s, v8::Value> = function.into();
    assert!(
        object.set(scope, key.into(), value) == Some(true),
        "setting a native export property failed"
    );
}

/// Returns a required string argument as UTF-16 code units.
///
/// A missing argument is `undefined` and is not a string, so it reports the
/// same `TypeError` as any other non-string value.
fn string_argument<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
    index: i32,
    message: &str,
    budget: &logic::ScratchBudget,
) -> Option<Vec<u16>> {
    let value = args.get(index);
    if !value.is_string() {
        throw_type(scope, message);
        return None;
    }
    let text: v8::Local<v8::String> = value.cast();
    match copy_string_units(scope, text, budget) {
        Some(units) => Some(units),
        None => {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            None
        }
    }
}

/// Returns a required string argument as a V8 string without copying it.
///
/// The caller builds a [`Utf16Text`] over this value so the streaming search
/// reads only the windows it needs.
fn string_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
    index: i32,
    message: &str,
) -> Option<v8::Local<'s, v8::String>> {
    let value = args.get(index);
    if !value.is_string() {
        throw_type(scope, message);
        return None;
    }
    Some(value.cast())
}

/// Copies a V8 string into UTF-16 code units with a bounded, fallible
/// reservation. Returns `None` instead of aborting when the scratch limit or
/// allocator refuses the buffer.
fn copy_string_units<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    text: v8::Local<'s, v8::String>,
    budget: &logic::ScratchBudget,
) -> Option<Vec<u16>> {
    let length = text.length();
    if length > logic::MAX_SCRATCH_UNITS {
        return None;
    }
    let bytes = length.checked_mul(2)?;
    if !budget.charge(bytes) {
        return None;
    }
    let mut units = Vec::new();
    units.try_reserve_exact(length).ok()?;
    units.resize(length, 0);
    text.write_v2(&*scope, 0, &mut units, v8::WriteFlags::default());
    Some(units)
}

/// A forward-readable V8 string that copies bounded windows on demand.
///
/// The buffer is allocated once with [`logic::WINDOW_UNITS`] capacity. A search
/// with a small limit therefore reads a small prefix instead of the whole
/// string, and a full search keeps only one window alive.
struct Utf16Text<'a, 's, 'i> {
    scope: &'a mut v8::PinScope<'s, 'i>,
    text: v8::Local<'s, v8::String>,
    length: usize,
    read_limit: usize,
    window_start: usize,
    window: Vec<u16>,
}

impl<'a, 's, 'i> Utf16Text<'a, 's, 'i> {
    fn new(
        scope: &'a mut v8::PinScope<'s, 'i>,
        text: v8::Local<'s, v8::String>,
        budget: &logic::ScratchBudget,
    ) -> Option<Self> {
        let window_bytes = logic::WINDOW_UNITS.checked_mul(2)?;
        if !budget.charge(window_bytes) {
            return None;
        }
        let mut window = Vec::new();
        if window.try_reserve_exact(logic::WINDOW_UNITS).is_err() {
            return None;
        }
        Some(Self {
            scope,
            text,
            length: text.length(),
            read_limit: usize::MAX,
            window_start: 0,
            window,
        })
    }

    fn load(&mut self, requested: usize) {
        // Align loads to fixed block boundaries so a backward scan
        // (`endsWithFold`) reuses each window instead of reloading on every
        // code unit.
        let start = requested & !(logic::WINDOW_UNITS - 1);
        let end = (start + logic::WINDOW_UNITS)
            .min(self.length)
            .min(self.read_limit.max(requested + 1));
        self.window.resize(end - start, 0);
        self.text.write_v2(
            &*self.scope,
            start as u32,
            &mut self.window,
            v8::WriteFlags::default(),
        );
        self.window_start = start;
        #[cfg(feature = "test-support")]
        {
            TEXT_UNITS_READ.fetch_add(self.window.len(), std::sync::atomic::Ordering::Relaxed);
            TEXT_WINDOWS_READ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl logic::Utf16Source for Utf16Text<'_, '_, '_> {
    type Error = std::convert::Infallible;

    fn len(&self) -> usize {
        self.length
    }

    fn set_read_limit(&mut self, end: usize) -> Result<(), Self::Error> {
        self.read_limit = end;
        Ok(())
    }

    fn unit(&mut self, index: usize) -> Result<u16, Self::Error> {
        if index < self.window_start || index >= self.window_start + self.window.len() {
            self.load(index);
        }
        Ok(self.window[index - self.window_start])
    }
}

/// Returns an optional string argument, distinguishing `undefined` from a
/// non-string value.
fn optional_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
    index: i32,
    message: &str,
    budget: &logic::ScratchBudget,
) -> Result<Option<Vec<u16>>, ()> {
    if args.get(index).is_undefined() {
        return Ok(None);
    }
    string_argument(scope, args, index, message, budget)
        .map(Some)
        .ok_or(())
}

/// Returns an optional numeric index argument.
fn optional_index<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
    index: i32,
) -> Result<Option<f64>, ()> {
    let value = args.get(index);
    if value.is_undefined() {
        return Ok(None);
    }
    if !value.is_number() {
        throw_type(scope, logic::FROM_INDEX_NOT_NUMBER);
        return Err(());
    }
    match value.number_value(&*scope) {
        Some(number) => Ok(Some(number)),
        None => {
            throw_type(scope, logic::FROM_INDEX_NOT_NUMBER);
            Err(())
        }
    }
}

/// Reads the optional `{ asciiOnly?: boolean }` comparison option.
fn ascii_only_option<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
    index: i32,
) -> Result<bool, ()> {
    let value = args.get(index);
    if value.is_undefined() {
        return Ok(false);
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        throw_type(scope, "options must be a plain object");
        return Err(());
    }
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
        throw_type(scope, "options must be a plain object");
        return Err(());
    };
    let Some(key) = v8::String::new(scope, "asciiOnly") else {
        throw_type(scope, "options must be a plain object");
        return Err(());
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => {
            // Probe inside a TryCatch so a throwing own getter can be rethrown
            // unchanged, matching Lite; validation errors are thrown after the
            // TryCatch scope closes so they are not swallowed.
            let outcome = {
                v8::tc_scope!(let tc, scope);
                match object.get(tc, key.into()) {
                    None => {
                        if tc.has_caught() {
                            tc.rethrow();
                            Err(true)
                        } else {
                            Err(false)
                        }
                    }
                    Some(field) => {
                        if field.is_undefined() {
                            Ok(false)
                        } else if !field.is_boolean() {
                            Err(false)
                        } else {
                            Ok(field.boolean_value(tc))
                        }
                    }
                }
            };
            match outcome {
                Ok(value) => Ok(value),
                Err(true) => Err(()),
                Err(false) => {
                    throw_type(scope, "options.asciiOnly must be a boolean");
                    Err(())
                }
            }
        }
        Some(false) => Ok(false),
        None => {
            throw_type(scope, "options must be a plain object");
            Err(())
        }
    }
}

/// Sets a found index, or `-1` when nothing matched.
fn set_index(rv: &mut v8::ReturnValue<'_, v8::Value>, index: Option<usize>) {
    match index {
        Some(index) => rv.set_double(index as f64),
        None => rv.set_int32(-1),
    }
}

/// Sets a string result from UTF-16 code units, preserving lone surrogates.
fn set_string(
    scope: &mut v8::PinScope<'_, '_>,
    rv: &mut v8::ReturnValue<'_, v8::Value>,
    units: &[u16],
) {
    let text = v8::String::new_from_two_byte(scope, units, v8::NewStringType::Normal)
        .expect("a strings result fits a V8 string");
    rv.set(text.into());
}

fn equal_fold<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let Some(text) = string_value(scope, &args, 0, logic::TEXT_MESSAGE) else {
        return;
    };
    let Some(other) = string_value(scope, &args, 1, logic::OTHER_MESSAGE) else {
        return;
    };
    let ascii_only = match ascii_only_option(scope, &args, 2) {
        Ok(value) => value,
        Err(()) => return,
    };
    // Compare the longer string through a bounded window and copy only the
    // shorter one, so a huge haystack with a short needle is not copied whole.
    let budget = logic::ScratchBudget::new();
    let result = if text.length() >= other.length() {
        let Some(other_units) = copy_string_units(scope, other, &budget) else {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            return;
        };
        let Some(mut left) = Utf16Text::new(scope, text, &budget) else {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            return;
        };
        logic::equal_fold_source_slice(&mut left, &other_units, ascii_only)
    } else {
        let Some(text_units) = copy_string_units(scope, text, &budget) else {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            return;
        };
        let Some(mut right) = Utf16Text::new(scope, other, &budget) else {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            return;
        };
        logic::equal_fold_source_slice(&mut right, &text_units, ascii_only)
    };
    match result {
        Ok(value) => rv.set_bool(value),
        Err(never) => match never {},
    }
}

fn starts_with_fold<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let Some(text) = string_value(scope, &args, 0, logic::TEXT_MESSAGE) else {
        return;
    };
    let Some(prefix) = string_value(scope, &args, 1, logic::PREFIX_MESSAGE) else {
        return;
    };
    // Validate options before copying the needle: a reentrant `asciiOnly`
    // getter can then never overlap multiple independently budgeted copies.
    let ascii_only = match ascii_only_option(scope, &args, 2) {
        Ok(value) => value,
        Err(()) => return,
    };
    let budget = logic::ScratchBudget::new();
    let Some(prefix) = copy_string_units(scope, prefix, &budget) else {
        throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
        return;
    };
    let result = {
        let Some(mut source) = Utf16Text::new(scope, text, &budget) else {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            return;
        };
        logic::starts_with_fold_source(&mut source, &prefix, ascii_only)
    };
    match result {
        Ok(value) => rv.set_bool(value),
        Err(never) => match never {},
    }
}

fn ends_with_fold<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let Some(text) = string_value(scope, &args, 0, logic::TEXT_MESSAGE) else {
        return;
    };
    let Some(suffix) = string_value(scope, &args, 1, logic::SUFFIX_MESSAGE) else {
        return;
    };
    // Validate options before copying the needle: a reentrant `asciiOnly`
    // getter can then never overlap multiple independently budgeted copies.
    let ascii_only = match ascii_only_option(scope, &args, 2) {
        Ok(value) => value,
        Err(()) => return,
    };
    let budget = logic::ScratchBudget::new();
    let Some(suffix) = copy_string_units(scope, suffix, &budget) else {
        throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
        return;
    };
    let result = {
        let Some(mut source) = Utf16Text::new(scope, text, &budget) else {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            return;
        };
        logic::ends_with_fold_source(&mut source, &suffix, ascii_only)
    };
    match result {
        Ok(value) => rv.set_bool(value),
        Err(never) => match never {},
    }
}

fn index_of_fold<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let Some(text) = string_value(scope, &args, 0, logic::TEXT_MESSAGE) else {
        return;
    };
    let budget = logic::ScratchBudget::new();
    let Some(search) = string_argument(scope, &args, 1, logic::SEARCH_MESSAGE, &budget) else {
        return;
    };
    let from = match optional_index(scope, &args, 2) {
        Ok(from) => from,
        Err(()) => return,
    };
    let result = {
        let Some(mut source) = Utf16Text::new(scope, text, &budget) else {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            return;
        };
        logic::index_of_fold_source_with_budget(&mut source, &search, from, &budget)
    };
    match result {
        Ok(index) => set_index(&mut rv, index),
        Err(logic::SearchError::Index(error)) => throw_range(scope, error.message()),
        Err(logic::SearchError::Limit) => throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE),
        Err(logic::SearchError::Source(never)) => match never {},
    }
}

fn last_index_of_fold<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let Some(text) = string_value(scope, &args, 0, logic::TEXT_MESSAGE) else {
        return;
    };
    let budget = logic::ScratchBudget::new();
    let Some(search) = string_argument(scope, &args, 1, logic::SEARCH_MESSAGE, &budget) else {
        return;
    };
    let from = match optional_index(scope, &args, 2) {
        Ok(from) => from,
        Err(()) => return,
    };
    let result = {
        let Some(mut source) = Utf16Text::new(scope, text, &budget) else {
            throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE);
            return;
        };
        logic::last_index_of_fold_source_with_budget(&mut source, &search, from, &budget)
    };
    match result {
        Ok(index) => set_index(&mut rv, index),
        Err(logic::SearchError::Index(error)) => throw_range(scope, error.message()),
        Err(logic::SearchError::Limit) => throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE),
        Err(logic::SearchError::Source(never)) => match never {},
    }
}

fn trim<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let Some(original) = string_value(scope, &args, 0, logic::TEXT_MESSAGE) else {
        return;
    };
    let budget = logic::ScratchBudget::new();
    let Some(text) = string_argument(scope, &args, 0, logic::TEXT_MESSAGE, &budget) else {
        return;
    };
    let chars = match optional_string(scope, &args, 1, logic::CHARS_MESSAGE, &budget) {
        Ok(chars) => chars,
        Err(()) => return,
    };
    match logic::trim_opt_with_budget(&text, chars.as_deref(), &budget) {
        Ok(Some(result)) => set_string(scope, &mut rv, &result),
        Ok(None) => rv.set(original.into()),
        Err(logic::ScratchLimit) => throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE),
    }
}

fn trim_start<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let Some(original) = string_value(scope, &args, 0, logic::TEXT_MESSAGE) else {
        return;
    };
    let budget = logic::ScratchBudget::new();
    let Some(text) = string_argument(scope, &args, 0, logic::TEXT_MESSAGE, &budget) else {
        return;
    };
    let chars = match optional_string(scope, &args, 1, logic::CHARS_MESSAGE, &budget) {
        Ok(chars) => chars,
        Err(()) => return,
    };
    match logic::trim_start_opt_with_budget(&text, chars.as_deref(), &budget) {
        Ok(Some(result)) => set_string(scope, &mut rv, &result),
        Ok(None) => rv.set(original.into()),
        Err(logic::ScratchLimit) => throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE),
    }
}

fn trim_end<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue<'s, v8::Value>,
) {
    let Some(original) = string_value(scope, &args, 0, logic::TEXT_MESSAGE) else {
        return;
    };
    let budget = logic::ScratchBudget::new();
    let Some(text) = string_argument(scope, &args, 0, logic::TEXT_MESSAGE, &budget) else {
        return;
    };
    let chars = match optional_string(scope, &args, 1, logic::CHARS_MESSAGE, &budget) {
        Ok(chars) => chars,
        Err(()) => return,
    };
    match logic::trim_end_opt_with_budget(&text, chars.as_deref(), &budget) {
        Ok(Some(result)) => set_string(scope, &mut rv, &result),
        Ok(None) => rv.set(original.into()),
        Err(logic::ScratchLimit) => throw_range(scope, logic::SCRATCH_LIMIT_MESSAGE),
    }
}

fn throw_type(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    let message = v8::String::new(scope, message).expect("an error message fits a V8 string");
    let exception = v8::Exception::type_error(scope, message);
    scope.throw_exception(exception);
}

fn throw_range(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    let message = v8::String::new(scope, message).expect("an error message fits a V8 string");
    let exception = v8::Exception::range_error(scope, message);
    scope.throw_exception(exception);
}

/// Freezes the public module object.
fn freeze(
    scope: &mut v8::PinScope<'_, '_>,
    object: &v8::Local<'_, v8::Object>,
) -> Result<(), String> {
    if object.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err("cannot freeze the native strings object".to_string());
    }
    Ok(())
}

/// Installs `globalThis.__vaelNativeStrings` as `[specifier, object]`.
fn install_entries_global(
    scope: &mut v8::PinScope<'_, '_>,
    object: &v8::Local<'_, v8::Object>,
) -> Result<(), String> {
    let entry = v8::Array::new(scope, 2);
    let specifier = v8::String::new(scope, logic::SPECIFIER)
        .ok_or_else(|| "cannot allocate the strings specifier".to_string())?;
    entry
        .set_index(scope, 0, specifier.into())
        .ok_or_else(|| "cannot set the native entry specifier".to_string())?;
    entry
        .set_index(scope, 1, (*object).into())
        .ok_or_else(|| "cannot set the native entry object".to_string())?;
    let entries = v8::Array::new(scope, 1);
    entries
        .set_index(scope, 0, entry.into())
        .ok_or_else(|| "cannot set the native entry".to_string())?;
    let global = scope.get_current_context().global(scope);
    let key = v8::String::new(scope, NATIVE_ENTRIES_GLOBAL)
        .ok_or_else(|| "cannot allocate the native entries key".to_string())?;
    global
        .set(scope, key.into(), entries.into())
        .ok_or_else(|| "cannot install the native entries global".to_string())?;
    Ok(())
}
