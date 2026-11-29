//! Value conversion between `serde_json`, `neotales_gotmpl`, and `neotales_sprig`.

use std::collections::BTreeMap;

use neotales_gotmpl::{Error as GotmplError, FuncMap, Value as GotmplValue};
use neotales_sprig::Value as SprigValue;

use crate::{TemplateError, TemplateOptions, html};

/// Converts a [`serde_json::Value`] into a [`neotales_gotmpl::Value`].
///
/// JSON integers (`i64` / `u64`) map to [`neotales_gotmpl::Value::Number`],
/// floating-point JSON numbers map to [`neotales_gotmpl::Value::Float`],
/// preserving Go `text/template` and Sprig `kindOf` semantics. Arrays map to
/// [`neotales_gotmpl::Value::List`] and objects map to
/// [`neotales_gotmpl::Value::Map`].
///
/// ```
/// use vaeljs_template_core::json_to_template_value;
/// use neotales_gotmpl::Value;
/// use serde_json::json;
///
/// assert_eq!(json_to_template_value(&json!(null)), Value::Null);
/// assert_eq!(json_to_template_value(&json!(true)), Value::Bool(true));
/// assert_eq!(json_to_template_value(&json!(42)), Value::Number(42.0));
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
        serde_json::Value::Number(n) =>
        {
            #[allow(clippy::cast_precision_loss)]
            if let Some(i) = n.as_i64() {
                GotmplValue::Number(i as f64)
            } else if let Some(u) = n.as_u64() {
                GotmplValue::Number(u as f64)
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
/// helpers receive typed values.
///
/// # Errors
///
/// Returns a [`neotales_gotmpl::Error`] if `neotales_sprig::call` rejects the
/// helper name, argument count, or argument values.
///
/// ```
/// use vaeljs_template_core::sprig_call;
/// use neotales_gotmpl::Value;
///
/// let out = sprig_call("upper", &[Value::String("hello".to_owned())]).unwrap();
/// assert_eq!(out, Value::String("HELLO".to_owned()));
/// ```
pub fn sprig_call(name: &str, arguments: &[GotmplValue]) -> Result<GotmplValue, GotmplError> {
    let sprig_args: Vec<SprigValue> = if neotales_sprig::takes_rendered_strings(name) {
        arguments
            .iter()
            .map(|arg| SprigValue::String(arg.render()))
            .collect()
    } else {
        arguments.iter().map(gotmpl_to_sprig_value).collect()
    };

    neotales_sprig::call(name, &sprig_args)
        .map(sprig_to_gotmpl_value)
        .map_err(|err| GotmplError::from(err.to_string()))
}

fn gotmpl_to_sprig_value(value: &GotmplValue) -> SprigValue {
    match value {
        GotmplValue::String(s) => SprigValue::String(s.clone()),
        GotmplValue::Bool(b) => SprigValue::Bool(*b),
        GotmplValue::Number(n) => SprigValue::Number(*n),
        GotmplValue::Float(f) => SprigValue::Float(*f),
        GotmplValue::Null => SprigValue::Null,
        GotmplValue::List(items) => {
            SprigValue::List(items.iter().map(gotmpl_to_sprig_value).collect())
        }
        GotmplValue::Map(entries) => SprigValue::Map(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), gotmpl_to_sprig_value(v)))
                .collect(),
        ),
        GotmplValue::Object { display, members } => SprigValue::Object {
            display: display.clone(),
            members: members
                .iter()
                .map(|(k, v)| (k.clone(), gotmpl_to_sprig_value(v)))
                .collect(),
        },
        GotmplValue::Method { helper, receiver } => SprigValue::Method {
            helper: helper.clone(),
            receiver: Box::new(gotmpl_to_sprig_value(receiver)),
        },
    }
}

fn sprig_to_gotmpl_value(value: SprigValue) -> GotmplValue {
    match value {
        SprigValue::String(s) => GotmplValue::String(s),
        SprigValue::Bool(b) => GotmplValue::Bool(b),
        SprigValue::Number(n) => GotmplValue::Number(n),
        SprigValue::Float(f) => GotmplValue::Float(f),
        SprigValue::Null => GotmplValue::Null,
        SprigValue::List(items) => {
            GotmplValue::List(items.into_iter().map(sprig_to_gotmpl_value).collect())
        }
        SprigValue::Map(entries) => GotmplValue::Map(
            entries
                .into_iter()
                .map(|(k, v)| (k, sprig_to_gotmpl_value(v)))
                .collect(),
        ),
        SprigValue::Object { display, members } => GotmplValue::Object {
            display,
            members: members
                .into_iter()
                .map(|(k, v)| (k, sprig_to_gotmpl_value(v)))
                .collect(),
        },
        SprigValue::Method { helper, receiver } => GotmplValue::Method {
            helper,
            receiver: Box::new(sprig_to_gotmpl_value(*receiver)),
        },
    }
}

/// Coerces a template value to `i64` matching `neotales_sprig`'s integer coercion
/// rules so sequence and repeat pre-checks cannot diverge from helper execution.
#[allow(clippy::cast_possible_truncation)]
fn value_as_i64(value: &GotmplValue) -> Option<i64> {
    match value {
        GotmplValue::Number(n) | GotmplValue::Float(n) => Some(*n as i64),
        GotmplValue::Bool(b) => Some(i64::from(*b)),
        GotmplValue::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// Executes `replace` directly in Rust while checking the cumulative output
/// byte count before each appended slice so exponential string growth stops
/// cleanly at `max_output_length`.
fn bounded_replace(
    arguments: &[GotmplValue],
    max_output_length: usize,
) -> Result<GotmplValue, GotmplError> {
    let from = arguments[0].render();
    let to = arguments[1].render();
    let value = arguments[2].render();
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
            return Err(GotmplError::from(format!(
                "template helper \"replace\" output exceeds max_output_length ({max_output_length})"
            )));
        }
        out.push_str(chunk);
        out.push_str(&to);
        last = idx + matched.len();
    }
    let tail = &value[last..];
    if out.len().saturating_add(tail.len()) > max_output_length {
        return Err(GotmplError::from(format!(
            "template helper \"replace\" output exceeds max_output_length ({max_output_length})"
        )));
    }
    out.push_str(tail);
    Ok(GotmplValue::String(out))
}

/// Validates Sprig helper return values against configured output and iteration
/// ceilings before they re-enter template evaluation.
fn check_sprig_output(
    name: &str,
    value: &GotmplValue,
    max_output_length: usize,
    max_iterations: usize,
) -> Result<(), GotmplError> {
    match value {
        GotmplValue::String(s) => {
            if s.len() > max_output_length {
                return Err(GotmplError::from(format!(
                    "template helper \"{name}\" output exceeds max_output_length ({max_output_length})"
                )));
            }
        }
        GotmplValue::List(items) => {
            if items.len() > max_iterations {
                return Err(GotmplError::from(format!(
                    "template helper \"{name}\" list length exceeds max_iterations ({max_iterations})"
                )));
            }
            for item in items {
                check_sprig_output(name, item, max_output_length, max_iterations)?;
            }
        }
        GotmplValue::Map(entries) => {
            for (k, v) in entries {
                if k.len() > max_output_length {
                    return Err(GotmplError::from(format!(
                        "template helper \"{name}\" map key exceeds max_output_length ({max_output_length})"
                    )));
                }
                check_sprig_output(name, v, max_output_length, max_iterations)?;
            }
        }
        GotmplValue::Object { display, members } => {
            if display.len() > max_output_length {
                return Err(GotmplError::from(format!(
                    "template helper \"{name}\" output exceeds max_output_length ({max_output_length})"
                )));
            }
            for (k, v) in members {
                if k.len() > max_output_length {
                    return Err(GotmplError::from(format!(
                        "template helper \"{name}\" object key exceeds max_output_length ({max_output_length})"
                    )));
                }
                check_sprig_output(name, v, max_output_length, max_iterations)?;
            }
        }
        GotmplValue::Method { receiver, .. } => {
            check_sprig_output(name, receiver, max_output_length, max_iterations)?;
        }
        GotmplValue::Bool(_)
        | GotmplValue::Number(_)
        | GotmplValue::Float(_)
        | GotmplValue::Null => {}
    }
    Ok(())
}

/// Dispatches a Sprig helper with pre- and post-execution resource bounds
/// enforcing `max_output_length` and `max_iterations`.
fn sprig_call_bounded(
    name: &str,
    arguments: &[GotmplValue],
    max_output_length: usize,
    max_iterations: usize,
) -> Result<GotmplValue, GotmplError> {
    let seq_limit = max_iterations.min(10_000);
    match name {
        "repeat" if arguments.len() == 2 => {
            if let Some(count) = value_as_i64(&arguments[0])
                && count > 0
            {
                let count_u = usize::try_from(count).unwrap_or(usize::MAX);
                let elem_len = arguments[1].render().len();
                let exceeds = if elem_len > 0 {
                    count_u
                        .checked_mul(elem_len)
                        .is_none_or(|total| total > max_output_length)
                } else {
                    count_u > max_iterations
                };
                if exceeds {
                    return Err(GotmplError::from(format!(
                        "template helper \"repeat\" output exceeds max_output_length ({max_output_length})"
                    )));
                }
            }
        }
        "until" if arguments.len() == 1 => {
            if let Some(stop) = value_as_i64(&arguments[0])
                && stop.unsigned_abs() > seq_limit as u64
            {
                return Err(GotmplError::from(format!(
                    "template helper \"until\" length exceeds limit ({seq_limit})"
                )));
            }
        }
        "untilStep" if arguments.len() == 3 => {
            if let (Some(start), Some(stop), Some(stride)) = (
                value_as_i64(&arguments[0]),
                value_as_i64(&arguments[1]),
                value_as_i64(&arguments[2]),
            ) && stride != 0
                && ((stride > 0 && start < stop) || (stride < 0 && start > stop))
            {
                let diff = (i128::from(stop) - i128::from(start)).abs();
                let step = i128::from(stride).abs();
                let count = ((diff - 1) / step) + 1;
                if count > i128::from(seq_limit as u64) {
                    return Err(GotmplError::from(format!(
                        "template helper \"untilStep\" length exceeds limit ({seq_limit})"
                    )));
                }
            }
        }
        "seq" if (1..=3).contains(&arguments.len()) => {
            let parsed = match arguments.len() {
                1 => value_as_i64(&arguments[0]).map(|end| {
                    let step = if 1 <= end { 1 } else { -1 };
                    (1i64, step, end)
                }),
                2 => value_as_i64(&arguments[0]).and_then(|start| {
                    value_as_i64(&arguments[1]).map(|end| {
                        let step = if start <= end { 1 } else { -1 };
                        (start, step, end)
                    })
                }),
                _ => value_as_i64(&arguments[0]).and_then(|start| {
                    value_as_i64(&arguments[1])
                        .and_then(|step| value_as_i64(&arguments[2]).map(|end| (start, step, end)))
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
                    return Err(GotmplError::from(format!(
                        "template helper \"seq\" length exceeds limit ({seq_limit})"
                    )));
                }
            }
        }
        "replace" if arguments.len() == 3 => {
            return bounded_replace(arguments, max_output_length);
        }
        _ => {}
    }

    let result = sprig_call(name, arguments)?;
    check_sprig_output(name, &result, max_output_length, max_iterations)?;
    Ok(result)
}

/// Builds the [`FuncMap`] corresponding to `options`.
pub(crate) fn build_func_map(options: &TemplateOptions) -> FuncMap {
    let mut functions = FuncMap::new();
    let max_output_length = options.max_output_length;
    let max_iterations = options.max_iterations;
    let bounded_call = move |name: &str, arguments: &[GotmplValue]| {
        sprig_call_bounded(name, arguments, max_output_length, max_iterations)
    };
    if options.sprig {
        if options.hermetic {
            let names = neotales_sprig::hermetic_names();
            functions
                .register_group("sprig-hermetic", &names, bounded_call)
                .expect("group name is non-empty");
        } else {
            let names = neotales_sprig::helper_names();
            functions
                .register_group("sprig", &names, bounded_call)
                .expect("group name is non-empty");
        }
    }
    html::register_html_helpers(&mut functions, options.html_escape);
    functions
}
