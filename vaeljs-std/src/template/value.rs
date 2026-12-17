//! Value conversion between `serde_json`, `neotales_gotmpl`, and `neotales_sprig`.

use std::collections::{BTreeMap, HashSet};

use neotales_gotmpl::{Error as GotmplError, FuncMap, Value as GotmplValue};
use neotales_sprig::Value as SprigValue;

use crate::template::{TemplateError, TemplateOptions, html};

#[derive(Clone, Copy)]
struct SprigLimits {
    output_length: usize,
    iterations: usize,
    nesting_depth: usize,
}

impl SprigLimits {
    fn from_options(options: &TemplateOptions) -> Self {
        Self {
            output_length: options.effective_max_output_length(),
            iterations: options.effective_max_iterations(),
            nesting_depth: options.effective_max_nesting_depth(),
        }
    }
}

#[derive(Default)]
struct ValueBudget {
    nodes: usize,
    bytes: usize,
}

impl ValueBudget {
    fn add_bytes(&mut self, add: usize, max_bytes: usize) -> Result<(), GotmplError> {
        let Some(next) = self
            .bytes
            .checked_add(add)
            .filter(|total| *total <= max_bytes)
        else {
            return Err(GotmplError::ResourceLimitExceeded);
        };
        self.bytes = next;
        Ok(())
    }

    fn add_nodes(&mut self, add: usize, max_nodes: usize) -> Result<(), GotmplError> {
        let Some(next) = self
            .nodes
            .checked_add(add)
            .filter(|total| *total <= max_nodes)
        else {
            return Err(GotmplError::ResourceLimitExceeded);
        };
        self.nodes = next;
        Ok(())
    }
}

/// Converts a [`serde_json::Value`] into a [`neotales_gotmpl::Value`].
///
/// JSON integers (`i64` / `u64`) map to [`neotales_gotmpl::Value::Int`] /
/// [`neotales_gotmpl::Value::Uint`] (exact, no `f64` precision loss),
/// floating-point JSON numbers map to [`neotales_gotmpl::Value::Float`],
/// preserving Go `text/template` and Sprig `kindOf` semantics. Arrays map to
/// [`neotales_gotmpl::Value::List`] and objects map to
/// [`neotales_gotmpl::Value::Map`].
///
/// ```
/// use vaeljs_std::template::json_to_template_value;
/// use neotales_gotmpl::Value;
/// use serde_json::json;
///
/// assert_eq!(json_to_template_value(&json!(null)), Value::Null);
/// assert_eq!(json_to_template_value(&json!(true)), Value::Bool(true));
/// assert_eq!(json_to_template_value(&json!(42)), Value::Int(42));
/// assert_eq!(json_to_template_value(&json!(3.5)), Value::Float(3.5));
/// assert_eq!(
///     json_to_template_value(&json!("hi")),
///     Value::String("hi".to_owned())
/// );
/// ```
#[must_use]
pub fn json_to_template_value(value: &serde_json::Value) -> GotmplValue {
    match value {
        serde_json::Value::Null => GotmplValue::Null,
        serde_json::Value::Bool(b) => GotmplValue::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                GotmplValue::Int(i)
            } else if let Some(u) = n.as_u64() {
                GotmplValue::Uint(u)
            } else if let Some(f) = n.as_f64() {
                GotmplValue::Float(f)
            } else {
                GotmplValue::String(n.to_string())
            }
        }
        serde_json::Value::String(s) => GotmplValue::String(s.clone()),
        serde_json::Value::Array(items) => {
            GotmplValue::List(items.iter().map(json_to_template_value).collect())
        }
        serde_json::Value::Object(entries) => GotmplValue::Map(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), json_to_template_value(v)))
                .collect(),
        ),
    }
}

/// Converts a root JSON object into a template context map.
///
/// Returns [`TemplateError::InvalidData`] if `data` is not a JSON object.
pub(crate) fn json_object_to_map(
    data: &serde_json::Value,
) -> Result<BTreeMap<String, GotmplValue>, TemplateError> {
    let serde_json::Value::Object(entries) = data else {
        return Err(TemplateError::InvalidData(
            "template data must be a JSON object".to_owned(),
        ));
    };
    Ok(entries
        .iter()
        .map(|(k, v)| (k.clone(), json_to_template_value(v)))
        .collect())
}

/// Dispatches a `neotales-sprig` helper from [`neotales_gotmpl`].
///
/// Honors [`neotales_sprig::takes_rendered_strings`] so text-oriented helpers
/// receive rendered string arguments while collection, numeric, and inspection
/// helpers receive typed values. Enforces default [`TemplateOptions`] safety
/// bounds on conversion depth, node counts, and string allocations.
///
/// # Errors
///
/// Returns a [`neotales_gotmpl::Error`] if `neotales_sprig::call` rejects the
/// helper name, argument count, or argument values, or if default resource
/// bounds are exceeded.
///
/// ```
/// use vaeljs_std::template::sprig_call;
/// use neotales_gotmpl::Value;
///
/// let out = sprig_call("upper", &[Value::String("hello".to_owned())]).unwrap();
/// assert_eq!(out, Value::String("HELLO".to_owned()));
/// ```
pub fn sprig_call(name: &str, arguments: &[GotmplValue]) -> Result<GotmplValue, GotmplError> {
    if matches!(name, "env" | "expandenv") {
        return Err(GotmplError::Function {
            name: name.to_owned(),
            message: format!("unknown template function: {name}"),
        });
    }
    sprig_call_bounded(
        name,
        arguments,
        SprigLimits::from_options(&TemplateOptions::default()),
    )
}

fn gotmpl_to_sprig_value_bounded(
    value: &GotmplValue,
    limits: SprigLimits,
    depth: usize,
    budget: &mut ValueBudget,
) -> Result<SprigValue, GotmplError> {
    if depth > limits.nesting_depth {
        return Err(GotmplError::ResourceLimitExceeded);
    }
    Ok(match value {
        GotmplValue::String(s) => {
            budget.add_bytes(s.len(), limits.output_length)?;
            SprigValue::String(s.clone())
        }
        GotmplValue::Bool(b) => SprigValue::Bool(*b),
        GotmplValue::Int(n) => SprigValue::Int(*n),
        GotmplValue::Uint(n) => SprigValue::Uint(*n),
        GotmplValue::Float(f) => SprigValue::Float(*f),
        GotmplValue::Null => SprigValue::Null,
        GotmplValue::List(items) => {
            budget.add_nodes(items.len(), limits.iterations)?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(gotmpl_to_sprig_value_bounded(
                    item,
                    limits,
                    depth + 1,
                    budget,
                )?);
            }
            SprigValue::List(out)
        }
        GotmplValue::Map(entries) => {
            budget.add_nodes(entries.len(), limits.iterations)?;
            let mut out = BTreeMap::new();
            for (k, v) in entries {
                budget.add_bytes(k.len(), limits.output_length)?;
                out.insert(
                    k.clone(),
                    gotmpl_to_sprig_value_bounded(v, limits, depth + 1, budget)?,
                );
            }
            SprigValue::Map(out)
        }
        GotmplValue::Object { display, members } => {
            budget.add_bytes(display.len(), limits.output_length)?;
            budget.add_nodes(members.len(), limits.iterations)?;
            let mut out = BTreeMap::new();
            for (k, v) in members {
                budget.add_bytes(k.len(), limits.output_length)?;
                out.insert(
                    k.clone(),
                    gotmpl_to_sprig_value_bounded(v, limits, depth + 1, budget)?,
                );
            }
            SprigValue::Object {
                display: display.clone(),
                members: out,
            }
        }
        GotmplValue::Method { helper, receiver } => {
            budget.add_bytes(helper.len(), limits.output_length)?;
            budget.add_nodes(1, limits.iterations)?;
            SprigValue::Method {
                helper: helper.clone(),
                receiver: Box::new(gotmpl_to_sprig_value_bounded(
                    receiver,
                    limits,
                    depth + 1,
                    budget,
                )?),
            }
        }
        // `Value` is `#[non_exhaustive]` in both 0.1 crates; future
        // variants degrade to null rather than failing conversion.
        _ => SprigValue::Null,
    })
}

fn sprig_to_gotmpl_value_bounded(
    value: SprigValue,
    limits: SprigLimits,
    depth: usize,
    budget: &mut ValueBudget,
) -> Result<GotmplValue, GotmplError> {
    if depth > limits.nesting_depth {
        return Err(GotmplError::ResourceLimitExceeded);
    }
    Ok(match value {
        SprigValue::String(s) => {
            budget.add_bytes(s.len(), limits.output_length)?;
            GotmplValue::String(s)
        }
        SprigValue::Bool(b) => GotmplValue::Bool(b),
        SprigValue::Int(n) => GotmplValue::Int(n),
        SprigValue::Uint(n) => GotmplValue::Uint(n),
        SprigValue::Float(f) => GotmplValue::Float(f),
        SprigValue::Null => GotmplValue::Null,
        SprigValue::List(items) => {
            budget.add_nodes(items.len(), limits.iterations)?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(sprig_to_gotmpl_value_bounded(
                    item,
                    limits,
                    depth + 1,
                    budget,
                )?);
            }
            GotmplValue::List(out)
        }
        SprigValue::Map(entries) => {
            budget.add_nodes(entries.len(), limits.iterations)?;
            let mut out = BTreeMap::new();
            for (k, v) in entries {
                budget.add_bytes(k.len(), limits.output_length)?;
                out.insert(
                    k,
                    sprig_to_gotmpl_value_bounded(v, limits, depth + 1, budget)?,
                );
            }
            GotmplValue::Map(out)
        }
        SprigValue::Object { display, members } => {
            budget.add_bytes(display.len(), limits.output_length)?;
            budget.add_nodes(members.len(), limits.iterations)?;
            let mut out = BTreeMap::new();
            for (k, v) in members {
                budget.add_bytes(k.len(), limits.output_length)?;
                out.insert(
                    k,
                    sprig_to_gotmpl_value_bounded(v, limits, depth + 1, budget)?,
                );
            }
            GotmplValue::Object {
                display,
                members: out,
            }
        }
        SprigValue::Method { helper, receiver } => {
            budget.add_bytes(helper.len(), limits.output_length)?;
            budget.add_nodes(1, limits.iterations)?;
            GotmplValue::Method {
                helper,
                receiver: Box::new(sprig_to_gotmpl_value_bounded(
                    *receiver,
                    limits,
                    depth + 1,
                    budget,
                )?),
            }
        }
        _ => GotmplValue::Null,
    })
}

fn check_gotmpl_value_budget(
    value: &GotmplValue,
    limits: SprigLimits,
    depth: usize,
    budget: &mut ValueBudget,
) -> Result<(), GotmplError> {
    if depth > limits.nesting_depth {
        return Err(GotmplError::ResourceLimitExceeded);
    }
    match value {
        GotmplValue::String(s) => budget.add_bytes(s.len(), limits.output_length)?,
        GotmplValue::List(items) => {
            budget.add_nodes(items.len(), limits.iterations)?;
            for item in items {
                check_gotmpl_value_budget(item, limits, depth + 1, budget)?;
            }
        }
        GotmplValue::Map(entries) => {
            budget.add_nodes(entries.len(), limits.iterations)?;
            for (k, v) in entries {
                budget.add_bytes(k.len(), limits.output_length)?;
                check_gotmpl_value_budget(v, limits, depth + 1, budget)?;
            }
        }
        GotmplValue::Object { display, members } => {
            budget.add_bytes(display.len(), limits.output_length)?;
            budget.add_nodes(members.len(), limits.iterations)?;
            for (k, v) in members {
                budget.add_bytes(k.len(), limits.output_length)?;
                check_gotmpl_value_budget(v, limits, depth + 1, budget)?;
            }
        }
        GotmplValue::Method { helper, receiver } => {
            budget.add_bytes(helper.len(), limits.output_length)?;
            budget.add_nodes(1, limits.iterations)?;
            check_gotmpl_value_budget(receiver, limits, depth + 1, budget)?;
        }
        GotmplValue::Bool(_)
        | GotmplValue::Int(_)
        | GotmplValue::Uint(_)
        | GotmplValue::Float(_)
        | GotmplValue::Null => {}
        _ => {}
    }
    Ok(())
}

/// Validates Sprig helper return values against configured output, iteration,
/// and nesting ceilings before they re-enter template evaluation.
fn check_sprig_output(value: &GotmplValue, limits: SprigLimits) -> Result<(), GotmplError> {
    let mut budget = ValueBudget::default();
    check_gotmpl_value_budget(value, limits, 0, &mut budget)
}

fn push_bounded(out: &mut String, slice: &str, max_len: usize) -> Result<(), GotmplError> {
    let Some(next) = out
        .len()
        .checked_add(slice.len())
        .filter(|total| *total <= max_len)
    else {
        return Err(GotmplError::ResourceLimitExceeded);
    };
    out.reserve(next.saturating_sub(out.capacity()));
    out.push_str(slice);
    Ok(())
}

fn bounded_render_into(
    value: &GotmplValue,
    out: &mut String,
    max_len: usize,
) -> Result<(), GotmplError> {
    match value {
        GotmplValue::String(s) => push_bounded(out, s, max_len),
        GotmplValue::Bool(b) => push_bounded(out, if *b { "true" } else { "false" }, max_len),
        GotmplValue::Int(_) | GotmplValue::Uint(_) | GotmplValue::Float(_) | GotmplValue::Null => {
            push_bounded(out, &value.render(), max_len)
        }
        GotmplValue::Object { display, .. } => push_bounded(out, display, max_len),
        GotmplValue::Method { helper, .. } => push_bounded(out, helper, max_len),
        GotmplValue::List(items) => {
            push_bounded(out, "[", max_len)?;
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    push_bounded(out, " ", max_len)?;
                }
                bounded_render_into(item, out, max_len)?;
            }
            push_bounded(out, "]", max_len)
        }
        GotmplValue::Map(entries) => {
            push_bounded(out, "map[", max_len)?;
            for (idx, (k, v)) in entries.iter().enumerate() {
                if idx > 0 {
                    push_bounded(out, " ", max_len)?;
                }
                push_bounded(out, k, max_len)?;
                push_bounded(out, ":", max_len)?;
                bounded_render_into(v, out, max_len)?;
            }
            push_bounded(out, "]", max_len)
        }
        _ => push_bounded(out, &value.render(), max_len),
    }
}

fn bounded_render_gotmpl_value(value: &GotmplValue, max_len: usize) -> Result<String, GotmplError> {
    let mut out = String::new();
    bounded_render_into(value, &mut out, max_len)?;
    Ok(out)
}

fn add_bounded_len(total: &mut usize, add: usize, max_len: usize) -> Result<(), GotmplError> {
    let Some(next) = total.checked_add(add).filter(|t| *t <= max_len) else {
        return Err(GotmplError::ResourceLimitExceeded);
    };
    *total = next;
    Ok(())
}

fn bounded_rendered_len(value: &GotmplValue, max_len: usize) -> Result<usize, GotmplError> {
    fn visit(value: &GotmplValue, total: &mut usize, max_len: usize) -> Result<(), GotmplError> {
        match value {
            GotmplValue::String(s) => add_bounded_len(total, s.len(), max_len),
            GotmplValue::Bool(b) => add_bounded_len(total, if *b { 4 } else { 5 }, max_len),
            GotmplValue::Null => add_bounded_len(total, 10, max_len),
            GotmplValue::Int(_) | GotmplValue::Uint(_) | GotmplValue::Float(_) => {
                add_bounded_len(total, value.render().len(), max_len)
            }
            GotmplValue::Object { display, .. } => add_bounded_len(total, display.len(), max_len),
            GotmplValue::Method { helper, .. } => add_bounded_len(total, helper.len(), max_len),
            GotmplValue::List(items) => {
                add_bounded_len(total, 2 + items.len().saturating_sub(1), max_len)?;
                for item in items {
                    visit(item, total, max_len)?;
                }
                Ok(())
            }
            GotmplValue::Map(entries) => {
                add_bounded_len(total, 5 + entries.len().saturating_sub(1), max_len)?;
                for (k, v) in entries {
                    add_bounded_len(total, k.len() + 1, max_len)?;
                    visit(v, total, max_len)?;
                }
                Ok(())
            }
            _ => add_bounded_len(total, value.render().len(), max_len),
        }
    }

    let mut total = 0usize;
    visit(value, &mut total, max_len)?;
    Ok(total)
}

/// Truncates an `f64` to `i64` with `neotales_sprig` 0.1's exact bounds:
/// finite floats outside `[-2^63, 2^63)` are out of range (`None`), never
/// saturated like Rust's `as` cast.
#[allow(clippy::cast_possible_truncation)]
fn truncated_i64(value: f64) -> Option<i64> {
    if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&value) {
        return None;
    }
    Some(value as i64)
}

/// Coerces a template value to `i64` matching `neotales_sprig`'s integer coercion
/// rules so sequence and repeat pre-checks cannot diverge from helper execution.
#[allow(clippy::cast_possible_truncation)]
fn value_as_i64(value: &GotmplValue) -> Option<i64> {
    match value {
        GotmplValue::Int(n) => Some(*n),
        // Mirrors `neotales_sprig`'s signed coercion: a `u64` above
        // `i64::MAX` is out of range, not saturated.
        GotmplValue::Uint(n) => i64::try_from(*n).ok(),
        // Finite but out-of-`i64`-range floats (e.g. `1e30`) are out of
        // range, not saturated to `i64::MAX`.
        GotmplValue::Float(n) if n.is_finite() => truncated_i64(*n),
        GotmplValue::Bool(b) => Some(i64::from(*b)),
        GotmplValue::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// Like [`value_as_i64`], but rejects non-finite floats (`1e500`, `NaN`, `+/-Inf`)
/// with [`GotmplError::ResourceLimitExceeded`] so callers cannot hit
/// `neotales_sprig`'s saturating `f64 as i64` coercion.
fn checked_int_arg(value: &GotmplValue) -> Result<Option<i64>, GotmplError> {
    if matches!(value, GotmplValue::Float(n) if !n.is_finite()) {
        return Err(GotmplError::ResourceLimitExceeded);
    }
    Ok(value_as_i64(value))
}

/// Parses a `regexFindAll` / `regexSplit` count matching `neotales_sprig`'s
/// `match_count` coercion (supports `bool`, finite `f64`, integer strings, and
/// finite float strings).
///
/// Out-of-range counts (`1e30`, or an overflowing pure-digit string such as
/// `"18446744073709551615"`) return `None` so the unchanged argument reaches
/// `neotales_sprig::call`, which fails with `"match count out of range"`,
/// instead of saturating to `i64::MAX` or float-rounding into range.
#[allow(clippy::cast_possible_truncation)]
fn regex_count_as_i64(value: &GotmplValue) -> Option<i64> {
    match value {
        GotmplValue::Bool(flag) => Some(i64::from(*flag)),
        GotmplValue::Int(n) => Some(*n),
        GotmplValue::Uint(n) => i64::try_from(*n).ok(),
        GotmplValue::Float(n) if n.is_finite() => truncated_i64(n.trunc()),
        GotmplValue::String(text) => {
            let trimmed = text.trim();
            match trimmed.parse::<i64>() {
                Ok(count) => return Some(count),
                // Do not let float rounding turn an overflowing integer
                // spelling into a valid count (mirrors `neotales_sprig`).
                Err(error)
                    if matches!(
                        error.kind(),
                        std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow
                    ) && trimmed
                        .strip_prefix(['-', '+'])
                        .unwrap_or(trimmed)
                        .bytes()
                        .all(|byte| byte.is_ascii_digit()) =>
                {
                    return None;
                }
                Err(_) => {}
            }
            trimmed
                .parse::<f64>()
                .ok()
                .filter(|count| count.is_finite())
                .and_then(|count| truncated_i64(count.trunc()))
        }
        _ => None,
    }
}

/// Executes `trimAll` / `trimall` directly in Rust using a `HashSet<char>` so
/// lookup is `O(|cutset| + |value|)` instead of `neotales_sprig`'s `O(|cutset| * |value|)`.
fn bounded_trim_all(
    arguments: &[GotmplValue],
    max_output_length: usize,
) -> Result<GotmplValue, GotmplError> {
    let cutset_text = bounded_render_gotmpl_value(&arguments[0], max_output_length)?;
    let value = bounded_render_gotmpl_value(&arguments[1], max_output_length)?;
    let cutset: HashSet<char> = cutset_text.chars().collect();
    Ok(GotmplValue::String(
        value.trim_matches(|c| cutset.contains(&c)).to_owned(),
    ))
}

/// Executes `replace` directly in Rust while checking the cumulative output
/// byte count before each appended slice so exponential string growth stops
/// cleanly at `max_output_length`.
fn bounded_replace(
    arguments: &[GotmplValue],
    max_output_length: usize,
) -> Result<GotmplValue, GotmplError> {
    let from = bounded_render_gotmpl_value(&arguments[0], max_output_length)?;
    let to = bounded_render_gotmpl_value(&arguments[1], max_output_length)?;
    let value = bounded_render_gotmpl_value(&arguments[2], max_output_length)?;
    let mut out = String::new();
    let mut last = 0usize;
    for (idx, matched) in value.match_indices(&from) {
        let chunk = &value[last..idx];
        if out
            .len()
            .saturating_add(chunk.len())
            .saturating_add(to.len())
            > max_output_length
        {
            return Err(GotmplError::ResourceLimitExceeded);
        }
        out.push_str(chunk);
        out.push_str(&to);
        last = idx + matched.len();
    }
    let tail = &value[last..];
    if out.len().saturating_add(tail.len()) > max_output_length {
        return Err(GotmplError::ResourceLimitExceeded);
    }
    out.push_str(tail);
    Ok(GotmplValue::String(out))
}

fn check_argument_budgets(
    name: &str,
    arguments: &[GotmplValue],
    limits: SprigLimits,
) -> Result<(), GotmplError> {
    match name {
        "list" | "tuple" => {
            let mut budget = ValueBudget::default();
            budget.add_nodes(arguments.len(), limits.iterations)?;
            for arg in arguments {
                check_gotmpl_value_budget(arg, limits, 1, &mut budget)?;
            }
        }
        "append" | "push" | "prepend" | "mustAppend" | "mustPush" | "mustPrepend"
            if arguments.len() == 2 =>
        {
            let mut budget = ValueBudget::default();
            let (list_arg, elem_arg) = (&arguments[0], &arguments[1]);
            let list_depth = usize::from(!matches!(list_arg, GotmplValue::List(_)));
            if list_depth == 1 {
                budget.add_nodes(1, limits.iterations)?;
            }
            check_gotmpl_value_budget(list_arg, limits, list_depth, &mut budget)?;
            budget.add_nodes(1, limits.iterations)?;
            check_gotmpl_value_budget(elem_arg, limits, 1, &mut budget)?;
        }
        "concat" if !arguments.is_empty() => {
            let mut budget = ValueBudget::default();
            for arg in arguments {
                let depth = usize::from(!matches!(arg, GotmplValue::List(_)));
                if depth == 1 {
                    budget.add_nodes(1, limits.iterations)?;
                }
                check_gotmpl_value_budget(arg, limits, depth, &mut budget)?;
            }
        }
        "dict" => {
            let mut budget = ValueBudget::default();
            budget.add_nodes(arguments.len().div_ceil(2), limits.iterations)?;
            for pair in arguments.chunks(2) {
                let mut key_budget = ValueBudget::default();
                check_gotmpl_value_budget(&pair[0], limits, 0, &mut key_budget)?;
                let key_len = bounded_rendered_len(&pair[0], limits.output_length)?;
                budget.add_bytes(key_len, limits.output_length)?;
                if let Some(val) = pair.get(1) {
                    check_gotmpl_value_budget(val, limits, 1, &mut budget)?;
                }
            }
        }
        _ => {
            let combined_limits = SprigLimits {
                output_length: limits.output_length.saturating_mul(2),
                iterations: limits.iterations.saturating_mul(2),
                nesting_depth: limits.nesting_depth,
            };
            let mut combined = ValueBudget::default();
            for arg in arguments {
                let mut per_arg = ValueBudget::default();
                check_gotmpl_value_budget(arg, limits, 0, &mut per_arg)?;
                combined.add_nodes(per_arg.nodes, combined_limits.iterations)?;
                combined.add_bytes(per_arg.bytes, combined_limits.output_length)?;
            }
        }
    }
    Ok(())
}

fn check_sequence_bounds(
    name: &str,
    arguments: &[GotmplValue],
    seq_limit: usize,
) -> Result<(), GotmplError> {
    match name {
        "until" if arguments.len() == 1 => {
            if let Some(stop) = checked_int_arg(&arguments[0])?
                && stop.unsigned_abs() > seq_limit as u64
            {
                return Err(GotmplError::ResourceLimitExceeded);
            }
        }
        "untilStep" if arguments.len() == 3 => {
            let start = checked_int_arg(&arguments[0])?;
            let stop = checked_int_arg(&arguments[1])?;
            let stride = checked_int_arg(&arguments[2])?;
            if let (Some(start), Some(stop), Some(stride)) = (start, stop, stride)
                && stride != 0
                && ((stride > 0 && start < stop) || (stride < 0 && start > stop))
            {
                let diff = (i128::from(stop) - i128::from(start)).abs();
                let stride_abs = i128::from(stride).abs();
                let count = ((diff - 1) / stride_abs) + 1;
                if count > i128::from(seq_limit as u64) {
                    return Err(GotmplError::ResourceLimitExceeded);
                }
            }
        }
        "seq" if (1..=3).contains(&arguments.len()) => {
            let mut ints = [None; 3];
            for (slot, arg) in ints.iter_mut().zip(arguments) {
                *slot = checked_int_arg(arg)?;
            }
            let parsed = match arguments.len() {
                1 => ints[0].map(|end| {
                    let step = if 1 <= end { 1 } else { -1 };
                    (1i64, step, end)
                }),
                2 => ints[0].and_then(|start| {
                    ints[1].map(|end| {
                        let step = if start <= end { 1 } else { -1 };
                        (start, step, end)
                    })
                }),
                _ => ints[0].and_then(|start| {
                    ints[1].and_then(|step| ints[2].map(|end| (start, step, end)))
                }),
            };
            if let Some((start, step, end)) = parsed
                && step != 0
                && ((step > 0 && start <= end) || (step < 0 && start >= end))
            {
                let diff = (i128::from(end) - i128::from(start)).abs();
                let step_abs = i128::from(step).abs();
                let count = (diff / step_abs) + 1;
                if count > i128::from(seq_limit as u64) {
                    return Err(GotmplError::ResourceLimitExceeded);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Counts `(literal_bytes, capture_references)` in a `regexReplaceAll`
/// replacement template matching `neotales_sprig`'s `$name` / `${name}` rules.
///
/// Since regex matches are non-overlapping, every capture reference across all
/// matches sums to at most `subject.len()`, while literal text repeats at most
/// `subject.len() + 1` times.
fn regex_replacement_bounds(replacement: &str, literal: bool) -> (usize, usize) {
    if literal {
        return (replacement.len(), 0);
    }
    let chars: Vec<char> = replacement.chars().collect();
    let mut lit_bytes = 0usize;
    let mut capture_refs = 0usize;
    let mut idx = 0usize;
    while idx < chars.len() {
        if chars[idx] != '$' {
            lit_bytes += chars[idx].len_utf8();
            idx += 1;
            continue;
        }
        if idx + 1 == chars.len() {
            lit_bytes += 1;
            idx += 1;
            continue;
        }
        if chars[idx + 1] == '$' {
            lit_bytes += 1;
            idx += 2;
            continue;
        }
        if chars[idx + 1] == '{' {
            if let Some(rel_end) = chars[idx + 2..].iter().position(|c| *c == '}') {
                capture_refs += 1;
                idx = idx + 2 + rel_end + 1;
                continue;
            }
            lit_bytes += 1;
            idx += 1;
            continue;
        }
        if chars[idx + 1].is_alphanumeric() || chars[idx + 1] == '_' {
            capture_refs += 1;
            idx += 2;
            while idx < chars.len() && (chars[idx].is_alphanumeric() || chars[idx] == '_') {
                idx += 1;
            }
            continue;
        }
        lit_bytes += 1;
        idx += 1;
    }
    (lit_bytes, capture_refs)
}

fn check_regex_replace_bounds(
    arguments: &[GotmplValue],
    literal: bool,
    max_output_length: usize,
) -> Result<(), GotmplError> {
    if arguments
        .iter()
        .any(|arg| matches!(arg, GotmplValue::List(_) | GotmplValue::Map(_)))
    {
        return Ok(());
    }
    let repl = bounded_render_gotmpl_value(&arguments[1], max_output_length)?;
    let subj = bounded_render_gotmpl_value(&arguments[2], max_output_length)?;
    let (lit_bytes, capture_refs) = regex_replacement_bounds(&repl, literal);
    let worst_case = subj
        .len()
        .saturating_add(subj.len().saturating_add(1).saturating_mul(lit_bytes))
        .saturating_add(capture_refs.saturating_mul(subj.len()));
    if worst_case > max_output_length {
        return Err(GotmplError::ResourceLimitExceeded);
    }
    Ok(())
}

fn split_pieces_within_limit(
    val: &str,
    sep: &str,
    limit: Option<usize>,
    max_iterations: usize,
) -> Result<(), GotmplError> {
    if max_iterations == 0 {
        if limit == Some(0) || (sep.is_empty() && val.is_empty()) {
            return Ok(());
        }
        return Err(GotmplError::ResourceLimitExceeded);
    }
    if sep.is_empty() {
        if limit.is_some_and(|l| l <= max_iterations) {
            return Ok(());
        }
        if val.chars().take(max_iterations + 1).count() > max_iterations {
            return Err(GotmplError::ResourceLimitExceeded);
        }
        return Ok(());
    }
    if limit.is_some_and(|l| l <= max_iterations) {
        return Ok(());
    }
    if val.match_indices(sep).nth(max_iterations - 1).is_some() {
        return Err(GotmplError::ResourceLimitExceeded);
    }
    Ok(())
}

fn check_json_nesting_depth(text: &str, max_nesting_depth: usize) -> Result<(), GotmplError> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '[' | '{' => {
                depth += 1;
                if depth > max_nesting_depth {
                    return Err(GotmplError::ResourceLimitExceeded);
                }
            }
            ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

fn check_pretty_json_lower_bound(
    value: &GotmplValue,
    max_output_length: usize,
) -> Result<(), GotmplError> {
    fn visit(
        value: &GotmplValue,
        depth: usize,
        total: &mut usize,
        max_len: usize,
    ) -> Result<(), GotmplError> {
        match value {
            GotmplValue::Null | GotmplValue::Bool(_) => add_bounded_len(
                total,
                if matches!(value, GotmplValue::Bool(false)) {
                    5
                } else {
                    4
                },
                max_len,
            ),
            GotmplValue::Int(_) | GotmplValue::Uint(_) | GotmplValue::Float(_) => {
                add_bounded_len(total, 1, max_len)
            }
            GotmplValue::String(s) | GotmplValue::Object { display: s, .. } => {
                add_bounded_len(total, s.len().saturating_add(2), max_len)
            }
            GotmplValue::Method { helper, .. } => {
                add_bounded_len(total, helper.len().saturating_add(2), max_len)
            }
            GotmplValue::List(items) => {
                if items.is_empty() {
                    return add_bounded_len(total, 2, max_len);
                }
                let overhead = 2usize
                    .saturating_add(items.len() - 1)
                    .saturating_add(items.len().saturating_mul(1 + (depth + 1) * 2))
                    .saturating_add(1 + depth * 2);
                add_bounded_len(total, overhead, max_len)?;
                for item in items {
                    visit(item, depth + 1, total, max_len)?;
                }
                Ok(())
            }
            GotmplValue::Map(entries) => {
                if entries.is_empty() {
                    return add_bounded_len(total, 2, max_len);
                }
                let overhead = 2usize
                    .saturating_add(entries.len() - 1)
                    .saturating_add(entries.len().saturating_mul(1 + (depth + 1) * 2 + 4))
                    .saturating_add(1 + depth * 2);
                add_bounded_len(total, overhead, max_len)?;
                for (k, v) in entries {
                    add_bounded_len(total, k.len(), max_len)?;
                    visit(v, depth + 1, total, max_len)?;
                }
                Ok(())
            }
            _ => add_bounded_len(total, 1, max_len),
        }
    }

    let mut total = 0usize;
    visit(value, 0, &mut total, max_output_length)
}

fn check_repeat_bounds(arguments: &[GotmplValue], limits: SprigLimits) -> Result<(), GotmplError> {
    if let Some(count) = checked_int_arg(&arguments[0])?
        && count > 0
    {
        let count_u = usize::try_from(count).unwrap_or(usize::MAX);
        let elem_len = bounded_rendered_len(&arguments[1], limits.output_length)?;
        let exceeds = if elem_len > 0 {
            count_u
                .checked_mul(elem_len)
                .is_none_or(|total| total > limits.output_length)
        } else {
            count_u > limits.iterations
        };
        if exceeds {
            return Err(GotmplError::ResourceLimitExceeded);
        }
    }
    Ok(())
}

fn check_indent_bounds(
    name: &str,
    arguments: &[GotmplValue],
    max_out: usize,
) -> Result<(), GotmplError> {
    if let Some(spaces) = checked_int_arg(&arguments[0])?
        && spaces >= 0
    {
        let spaces_u = usize::try_from(spaces).unwrap_or(usize::MAX);
        if spaces_u > max_out {
            return Err(GotmplError::ResourceLimitExceeded);
        }
        let text = bounded_render_gotmpl_value(&arguments[1], max_out)?;
        let lines = text.split('\n').count();
        let extra = usize::from(name == "nindent");
        if lines
            .saturating_mul(spaces_u)
            .saturating_add(text.len())
            .saturating_add(extra)
            > max_out
        {
            return Err(GotmplError::ResourceLimitExceeded);
        }
    }
    Ok(())
}

fn check_wrap_bounds(
    name: &str,
    arguments: &[GotmplValue],
    max_out: usize,
) -> Result<(), GotmplError> {
    match name {
        "wrap" if arguments.len() == 2 => {
            if let Some(width) = checked_int_arg(&arguments[0])?
                && width >= 1
            {
                let text = bounded_render_gotmpl_value(&arguments[1], max_out)?;
                let words = text.split_whitespace().count();
                if text.len().saturating_add(words.saturating_sub(1)) > max_out {
                    return Err(GotmplError::ResourceLimitExceeded);
                }
            }
        }
        "wrapWith" if arguments.len() == 3 => {
            if let Some(width) = checked_int_arg(&arguments[0])?
                && width >= 1
            {
                let sep_len = bounded_rendered_len(&arguments[1], max_out)?;
                let text = bounded_render_gotmpl_value(&arguments[2], max_out)?;
                let words = text.split_whitespace().count();
                if text
                    .len()
                    .saturating_add(words.saturating_sub(1).saturating_mul(sep_len))
                    > max_out
                {
                    return Err(GotmplError::ResourceLimitExceeded);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_join_cat_quote_bounds(
    name: &str,
    arguments: &[GotmplValue],
    max_out: usize,
) -> Result<(), GotmplError> {
    match name {
        "join" if arguments.len() == 2 => {
            if let GotmplValue::List(items) = &arguments[1] {
                let sep_len = bounded_rendered_len(&arguments[0], max_out)?;
                let mut total = 0usize;
                for (present, item) in items
                    .iter()
                    .filter(|v| !matches!(v, GotmplValue::Null))
                    .enumerate()
                {
                    let item_len = bounded_rendered_len(item, max_out)?;
                    if present > 0 {
                        add_bounded_len(&mut total, sep_len, max_out)?;
                    }
                    add_bounded_len(&mut total, item_len, max_out)?;
                }
            }
        }
        "cat" => {
            let mut total = 0usize;
            for arg in arguments {
                let len = bounded_rendered_len(arg, max_out)?;
                let sep = usize::from(total > 0);
                add_bounded_len(&mut total, sep.saturating_add(len), max_out)?;
            }
        }
        "quote" | "squote" => {
            let mut total = 0usize;
            for arg in arguments.iter().filter(|v| !matches!(v, GotmplValue::Null)) {
                let len = bounded_rendered_len(arg, max_out)?;
                if len > 0 {
                    let sep = usize::from(total > 0);
                    add_bounded_len(
                        &mut total,
                        sep.saturating_add(len).saturating_add(2),
                        max_out,
                    )?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_split_and_regex_count_bounds(
    name: &str,
    arguments: &[GotmplValue],
    limits: SprigLimits,
) -> Result<(), GotmplError> {
    let max_out = limits.output_length;
    match name {
        "split" if arguments.len() == 2 => {
            let sep = bounded_render_gotmpl_value(&arguments[0], max_out)?;
            let val = bounded_render_gotmpl_value(&arguments[1], max_out)?;
            split_pieces_within_limit(&val, &sep, None, limits.iterations)?;
        }
        "splitList" if arguments.len() == 2 => {
            if !matches!(arguments[0], GotmplValue::List(_) | GotmplValue::Map(_))
                && !matches!(arguments[1], GotmplValue::List(_) | GotmplValue::Map(_))
            {
                let sep = bounded_render_gotmpl_value(&arguments[0], max_out)?;
                let val = bounded_render_gotmpl_value(&arguments[1], max_out)?;
                split_pieces_within_limit(&val, &sep, None, limits.iterations)?;
            }
        }
        "splitn" if arguments.len() == 3 => {
            if let Some(count) = checked_int_arg(&arguments[1])?
                && count > 0
            {
                let limit = usize::try_from(count).unwrap_or(usize::MAX);
                let sep = bounded_render_gotmpl_value(&arguments[0], max_out)?;
                let val = bounded_render_gotmpl_value(&arguments[2], max_out)?;
                split_pieces_within_limit(&val, &sep, Some(limit), limits.iterations)?;
            }
        }
        "regexSplit" | "mustRegexSplit" if arguments.len() == 3 => {
            check_empty_regex_subject_limit(
                arguments,
                max_out,
                limits.iterations,
                limits.iterations.saturating_add(1),
            )?;
        }
        "regexFindAll" | "mustRegexFindAll" if arguments.len() == 3 => {
            check_empty_regex_subject_limit(
                arguments,
                max_out,
                limits.iterations,
                limits.iterations,
            )?;
        }
        _ => {}
    }
    Ok(())
}

fn check_empty_regex_subject_limit(
    arguments: &[GotmplValue],
    max_out: usize,
    max_iterations: usize,
    min_chars: usize,
) -> Result<(), GotmplError> {
    if !matches!(arguments[0], GotmplValue::List(_) | GotmplValue::Map(_))
        && !matches!(arguments[1], GotmplValue::List(_) | GotmplValue::Map(_))
        && bounded_render_gotmpl_value(&arguments[0], max_out)?.is_empty()
        && regex_count_as_i64(&arguments[2])
            .is_some_and(|c| c < 0 || !usize::try_from(c).is_ok_and(|u| u <= max_iterations))
    {
        let subj = bounded_render_gotmpl_value(&arguments[1], max_out)?;
        if subj.chars().take(min_chars).count() >= min_chars {
            return Err(GotmplError::ResourceLimitExceeded);
        }
    }
    Ok(())
}

fn check_helper_pre_bounds(
    name: &str,
    arguments: &[GotmplValue],
    limits: SprigLimits,
) -> Result<(), GotmplError> {
    let max_out = limits.output_length;
    let seq_limit = limits.iterations.min(10_000);
    match name {
        "repeat" if arguments.len() == 2 => check_repeat_bounds(arguments, limits)?,
        "until" | "untilStep" | "seq" => check_sequence_bounds(name, arguments, seq_limit)?,
        "indent" | "nindent" if arguments.len() == 2 => {
            check_indent_bounds(name, arguments, max_out)?;
        }
        "regexReplaceAll" | "mustRegexReplaceAll" if arguments.len() == 3 => {
            check_regex_replace_bounds(arguments, false, max_out)?;
        }
        "regexReplaceAllLiteral" | "mustRegexReplaceAllLiteral" if arguments.len() == 3 => {
            check_regex_replace_bounds(arguments, true, max_out)?;
        }
        "wrap" | "wrapWith" => check_wrap_bounds(name, arguments, max_out)?,
        "join" | "cat" | "quote" | "squote" => {
            check_join_cat_quote_bounds(name, arguments, max_out)?;
        }
        "split" | "splitList" | "splitn" | "regexSplit" | "mustRegexSplit" | "regexFindAll"
        | "mustRegexFindAll" => check_split_and_regex_count_bounds(name, arguments, limits)?,
        "fromJson" | "mustFromJson" if arguments.len() == 1 => {
            let text = bounded_render_gotmpl_value(&arguments[0], max_out)?;
            check_json_nesting_depth(&text, limits.nesting_depth)?;
        }
        "toPrettyJson" | "mustToPrettyJson" if arguments.len() == 1 => {
            check_pretty_json_lower_bound(&arguments[0], max_out)?;
        }
        _ => {}
    }
    Ok(())
}

/// Dispatches a Sprig helper with pre- and post-execution resource bounds
/// enforcing `max_output_length`, `max_iterations`, and `max_nesting_depth`.
fn sprig_call_bounded(
    name: &str,
    arguments: &[GotmplValue],
    limits: SprigLimits,
) -> Result<GotmplValue, GotmplError> {
    check_argument_budgets(name, arguments, limits)?;
    if name == "replace" && arguments.len() == 3 {
        return bounded_replace(arguments, limits.output_length);
    }
    if matches!(name, "trimAll" | "trimall") && arguments.len() == 2 {
        return bounded_trim_all(arguments, limits.output_length);
    }
    check_helper_pre_bounds(name, arguments, limits)?;

    let mut sprig_args: Vec<SprigValue> = if neotales_sprig::takes_rendered_strings(name) {
        let mut rendered = Vec::with_capacity(arguments.len());
        for arg in arguments {
            rendered.push(SprigValue::String(bounded_render_gotmpl_value(
                arg,
                limits.output_length,
            )?));
        }
        rendered
    } else {
        let arg_limits = SprigLimits {
            output_length: limits.output_length.saturating_mul(2),
            iterations: limits.iterations.saturating_mul(2),
            nesting_depth: limits.nesting_depth,
        };
        let mut budget = ValueBudget::default();
        let mut converted = Vec::with_capacity(arguments.len());
        for arg in arguments {
            converted.push(gotmpl_to_sprig_value_bounded(
                arg,
                arg_limits,
                0,
                &mut budget,
            )?);
        }
        converted
    };

    if matches!(
        name,
        "regexFindAll" | "mustRegexFindAll" | "regexSplit" | "mustRegexSplit"
    ) && sprig_args.len() == 3
        && let Some(count) = regex_count_as_i64(&arguments[2])
        && (count < 0 || !usize::try_from(count).is_ok_and(|u| u <= limits.iterations))
    {
        let clamp = if matches!(name, "regexFindAll" | "mustRegexFindAll") {
            limits.iterations.saturating_add(1)
        } else {
            limits.iterations.saturating_add(2)
        };
        sprig_args[2] = SprigValue::Int(i64::try_from(clamp).unwrap_or(i64::MAX));
    }

    let raw_result = neotales_sprig::call(name, &sprig_args).map_err(|err| match err {
        // neotales-sprig 0.1 enforces its own per-call ceilings (e.g. regex
        // work) as a typed `ResourceLimit` error; surface those as the
        // gotmpl resource-limit error so callers see `LimitExceeded`.
        neotales_sprig::Error::ResourceLimit { .. } => GotmplError::ResourceLimitExceeded,
        other => GotmplError::from(other.to_string()),
    })?;
    let mut out_budget = ValueBudget::default();
    let result = sprig_to_gotmpl_value_bounded(raw_result, limits, 0, &mut out_budget)?;
    check_sprig_output(&result, limits)?;
    Ok(result)
}

/// Builds the [`FuncMap`] corresponding to `options`.
pub(crate) fn build_func_map(options: &TemplateOptions) -> FuncMap {
    let mut functions = FuncMap::new();
    let limits = SprigLimits::from_options(options);
    let bounded_call =
        move |name: &str, arguments: &[GotmplValue]| sprig_call_bounded(name, arguments, limits);
    if options.sprig {
        // TMPL-18: `env`/`expandenv` dispatch through a context with no
        // environment, so they would silently return "". Do not register
        // them; templates fail loudly with an unknown-function error.
        let not_env = |names: Vec<&'static str>| -> Vec<&'static str> {
            names
                .into_iter()
                .filter(|n| !matches!(*n, "env" | "expandenv"))
                .collect()
        };
        if options.hermetic {
            let names = not_env(neotales_sprig::hermetic_names());
            functions
                .register_group("sprig-hermetic", &names, bounded_call)
                .expect("group name is non-empty");
        } else {
            let names = not_env(neotales_sprig::helper_names());
            functions
                .register_group("sprig", &names, bounded_call)
                .expect("group name is non-empty");
        }
    }
    html::register_html_helpers(&mut functions, options.html_escape);
    functions
}
