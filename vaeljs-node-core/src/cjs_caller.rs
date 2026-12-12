//! Shared classification of the script that called `createRequire`.
//!
//! V8 reads script names from native stack frames and does not consult
//! `Error.prepareStackTrace`. QuickJS does: constructing an `Error` calls that
//! hook and stores the return value, which the stack getter then echoes. The
//! runtime refuses to build that string while the hook or a short
//! `stackTraceLimit` is installed. This parser still stops on `<input>`,
//! `<eval>`, and other unknown frames so a rewritten string cannot be walked
//! past to an outer ESM caller.
//!
//! Missing provenance is never authorization for public `createRequire`.
//! Host entrypoints authorize their local file separately.

/// Caller identity for an eval, `new Function`, or unknown frame.
///
/// Not a script URL. Ownership checks reject it.
pub const UNTRUSTED_CALLER: &str = "<eval>";

/// Fail closed when the stack supplies no identifiable external caller.
#[must_use]
pub fn public_caller(name: Option<String>) -> String {
    name.filter(|name| !is_untrusted_frame(name))
        .unwrap_or_else(|| UNTRUSTED_CALLER.to_owned())
}

/// Returns whether `name` is a VaelJS bootstrap frame that may be skipped.
///
/// Only `<vaeljs:*>` (including `<vaeljs:node>` and `<vaeljs:npm-cjs>`),
/// `vael-npm-cjs:*`, and `node:` builtin wrappers. Eval, `<input>`, and empty
/// names are not internal: skipping them would treat the caller of `eval` /
/// `new Function` as the owner.
#[must_use]
pub fn is_internal_frame(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    if name.starts_with("<vaeljs:") && name.ends_with('>') {
        return true;
    }
    if name == "vael-npm-cjs:runtime" || name.starts_with("vael-npm-cjs:") {
        return true;
    }
    name.starts_with("node:")
}

/// Returns whether `name` is a frame the stack walk must not skip past.
///
/// `<input>` is QuickJS `eval` / `new Function` (including CJS module bodies).
/// `<eval>` and `eval` are the same class. An empty or `<anonymous>` script
/// name is not a caller URL.
#[must_use]
pub fn is_untrusted_frame(name: &str) -> bool {
    let name = name.trim();
    name.is_empty()
        || matches!(
            name,
            "<input>" | "<eval>" | "eval" | "<anonymous>" | "evalcode"
        )
        || name.starts_with(crate::vm::ORIGIN_PREFIX)
}

/// Returns whether `name` is an internal bootstrap or QuickJS engine placeholder.
///
/// Placeholders (`eval_script`, `native`, `missing`) sit between the runtime
/// and the caller. They are not user `eval`: that filename is `<input>`.
/// [`is_untrusted_frame`] names must not be added here.
#[must_use]
pub fn is_internal_caller_frame(name: &str) -> bool {
    let name = name.trim();
    is_internal_frame(name) || is_quickjs_engine_placeholder(name)
}

/// First caller script name in a QuickJS `Error` stack string.
///
/// Frames look like `    at name (script:line:col)` or `    at script:line:col`.
/// Bootstrap and engine-placeholder frames are skipped. `<input>`, `<eval>`,
/// and other unknown frames stop the walk and return [`UNTRUSTED_CALLER`].
/// They are never skipped to an outer ESM caller. `None` means the trace
/// did not supply an external caller (including empty or truncated traces).
#[must_use]
pub fn first_external_caller(stack: &str) -> Option<String> {
    for line in stack.lines() {
        let Some(name) = script_name_from_stack_line(line) else {
            continue;
        };
        if is_untrusted_frame(&name) {
            return Some(UNTRUSTED_CALLER.to_owned());
        }
        if is_internal_caller_frame(&name) {
            continue;
        }
        return Some(name);
    }
    None
}

/// Extracts the raw script names seen in a QuickJS stack trace string.
#[must_use]
pub fn script_names(stack: &str) -> Vec<String> {
    stack
        .lines()
        .take(64)
        .filter_map(script_name_from_stack_line)
        .collect()
}

/// Extracts the script name from a single QuickJS stack trace line (`at ...`).
#[must_use]
pub fn script_name_from_line(line: &str) -> Option<String> {
    script_name_from_stack_line(line)
}

fn is_quickjs_engine_placeholder(name: &str) -> bool {
    matches!(
        name,
        "eval_script" | "native" | "<native>" | "<null>" | "missing" | "(missing)"
    )
}

fn script_name_from_stack_line(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("at ")?.trim();
    if rest.is_empty() {
        return None;
    }
    if let Some(open) = rest.rfind('(')
        && let Some(close) = rest.rfind(')')
        && close > open
    {
        return Some(strip_line_col(rest[open + 1..close].trim()));
    }
    Some(strip_line_col(rest))
}

/// Drops a trailing `:line:col` without eating `://` in `file:` / `npm:` URLs.
fn strip_line_col(location: &str) -> String {
    let mut name = location.trim();
    if let Some((head, col)) = name.rsplit_once(':')
        && !col.is_empty()
        && col.bytes().all(|byte| byte.is_ascii_digit())
    {
        name = head;
        if let Some((head, line)) = name.rsplit_once(':')
            && !line.is_empty()
            && line.bytes().all(|byte| byte.is_ascii_digit())
        {
            name = head;
        }
    }
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_caller_rejects_missing_provenance() {
        // Native capture failure and a textual trace that ends in bootstrap
        // frames are indistinguishable from an engine-only dispatch.
        assert_eq!(public_caller(None), UNTRUSTED_CALLER);
        assert_eq!(public_caller(Some(String::new())), UNTRUSTED_CALLER);
        assert_eq!(
            public_caller(first_external_caller("    at gate (eval_script:1:1)\n")),
            UNTRUSTED_CALLER
        );
    }

    #[test]
    fn quickjs_stack_skips_internal_frames_and_keeps_npm_caller() {
        let stack = "\
    at gateOrThrow (<vaeljs:npm-cjs>:40:9)\n\
    at createRequireForParent (<vaeljs:npm-cjs>:55:12)\n\
    at <anonymous> (native)\n\
    at <anonymous> (npm://registry.npmjs.org/pkg-a/1.0.0/0/index.mjs:3:20)\n\
    at <anonymous> (file:///tmp/main.mjs:1:1)\n";
        assert_eq!(
            first_external_caller(stack).as_deref(),
            Some("npm://registry.npmjs.org/pkg-a/1.0.0/0/index.mjs")
        );
    }

    #[test]
    fn eval_and_empty_frames_are_not_callers() {
        let stack = "\
    at <anonymous> (eval_script:1:1)\n\
    at <anonymous> (<eval>:2:2)\n\
    at <anonymous> (native)\n\
    at <anonymous> (<vaeljs:node>:1:1)\n";
        assert_eq!(
            first_external_caller(stack).as_deref(),
            Some(UNTRUSTED_CALLER)
        );
        assert!(!is_internal_caller_frame(""));
        assert!(!is_internal_frame("<input>"));
        assert!(!is_internal_frame("<eval>"));
        assert!(is_untrusted_frame("<input>"));
        assert!(is_untrusted_frame("<eval>"));
        assert!(is_internal_caller_frame("eval_script"));
        assert!(is_internal_caller_frame("vael-npm-cjs:runtime"));
        assert!(is_internal_caller_frame("node:module"));
        assert!(is_internal_frame("<vaeljs:npm-cjs>"));
        assert!(!is_internal_caller_frame(
            "npm://registry.npmjs.org/pkg-a/1.0.0/0/index.mjs"
        ));
    }

    #[test]
    fn input_and_eval_frames_stop_before_an_outer_npm_caller() {
        let input = "\
    at gateOrThrow (eval_script:40:9)\n\
    at <anonymous> (<input>:1:1)\n\
    at own (npm://registry.npmjs.org/pkg-a/1.0.0/0/index.mjs:3:20)\n";
        assert_eq!(
            first_external_caller(input).as_deref(),
            Some(UNTRUSTED_CALLER)
        );
        let eval_frame = "\
    at createRequireForParent (<vaeljs:npm-cjs>:12:1)\n\
    at <anonymous> (eval:1:1)\n\
    at own (npm://registry.npmjs.org/pkg-a/1.0.0/0/index.mjs:3:20)\n";
        assert_eq!(
            first_external_caller(eval_frame).as_deref(),
            Some(UNTRUSTED_CALLER)
        );
        let unknown = "\
    at <anonymous> (native)\n\
    at <anonymous> (<anonymous>:1:1)\n\
    at own (file:///tmp/main.mjs:1:1)\n";
        assert_eq!(
            first_external_caller(unknown).as_deref(),
            Some(UNTRUSTED_CALLER)
        );
    }

    #[test]
    fn bare_location_line_strips_line_and_column() {
        let stack = "    at /tmp/root/esm.mjs:4:8\n";
        assert_eq!(
            first_external_caller(stack).as_deref(),
            Some("/tmp/root/esm.mjs")
        );
    }

    #[test]
    fn parser_ignores_non_frames_and_keeps_url_ports_and_schemes() {
        // Text that is not an `at` frame is not a caller, even if it looks
        // like one after the three-space indent QuickJS emits.
        assert_eq!(
            first_external_caller("garbage\n    at <anonymous> (<input>:1:1)\n").as_deref(),
            Some(UNTRUSTED_CALLER)
        );
        // A function name may be `at`; the parenthesised location still wins.
        assert_eq!(
            first_external_caller("    at at (npm://registry.npmjs.org/pkg/1.0.0/0/x.mjs:1:1)\n")
                .as_deref(),
            Some("npm://registry.npmjs.org/pkg/1.0.0/0/x.mjs")
        );
        // The line/column stripper must not eat a registry port.
        assert_eq!(
            first_external_caller(
                "    at x (npm://registry.npmjs.org:443/pkg/1.0.0/0/x.mjs:1:1)\n"
            )
            .as_deref(),
            Some("npm://registry.npmjs.org:443/pkg/1.0.0/0/x.mjs")
        );
        // An untrusted frame is returned immediately; a real frame behind it
        // is never treated as the caller.
        let stack = "\
    at x (<input>:1:1)\n\
    at y (npm://registry.npmjs.org/pkg/1.0.0/0/x.mjs:1:1)\n";
        assert_eq!(
            first_external_caller(stack).as_deref(),
            Some(UNTRUSTED_CALLER)
        );
    }
}
