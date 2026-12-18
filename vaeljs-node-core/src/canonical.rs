//! Canonical `node:*` module registry and bare-specifier classification.
//!
//! Runtimes use [`SUPPORTED_NODE_MODULES`] to route canonical `node:*` imports
//! and [`is_known_bare_node_module`] to guarantee that bare Node module names
//! (such as `"fs"` or `"path"`) are never silently aliased to `vael:*` modules.

macro_rules! node_module_list {
    ($($extra:expr),* $(,)?) => {
        &[
            "node:path",
            "node:path/posix",
            "node:path/win32",
            "node:os",
            "node:fs",
            "node:fs/promises",
            "node:process",
            "node:child_process",
            "node:url",
            "node:buffer",
            "node:crypto",
            "node:events",
            "node:util",
            "node:sys",
            "node:util/types",
            "node:assert",
            "node:assert/strict",
            "node:timers",
            "node:timers/promises",
            "node:stream",
            "node:stream/promises",
            "node:stream/web",
            "node:stream/consumers",
            "node:string_decoder",
            "node:querystring",
            "node:zlib",
            "node:diagnostics_channel",
            "node:perf_hooks",
            "node:tty",
            "node:module",
            "node:console",
            "node:dgram",
            "node:net",
            "node:tls",
            "node:http",
            "node:https",
            "node:http2",
            "node:dns",
            "node:dns/promises",
            "node:readline",
            "node:readline/promises",
            "node:async_hooks",
            "node:constants",
            "node:v8",
            "node:vm",
            "node:punycode",
            "node:test",
            "node:test/reporters",
            "node:sqlite",
            "node:sea",
            "node:repl",
            "node:ffi",
            "node:worker_threads",
            $($extra,)*
        ]
    };
}

macro_rules! lite_node_module_list {
    ($($extra:expr),* $(,)?) => {
        &[
            "node:net",
            "node:tls",
            "node:http",
            "node:https",
            "node:http2",
            "node:dns",
            "node:dns/promises",
            "node:path",
            "node:path/posix",
            "node:path/win32",
            "node:os",
            "node:fs",
            "node:fs/promises",
            "node:process",
            "node:child_process",
            "node:url",
            "node:buffer",
            "node:crypto",
            "node:events",
            "node:util",
            "node:sys",
            "node:util/types",
            "node:assert",
            "node:assert/strict",
            "node:timers",
            "node:timers/promises",
            "node:stream",
            "node:stream/promises",
            "node:stream/web",
            "node:stream/consumers",
            "node:string_decoder",
            "node:querystring",
            "node:zlib",
            "node:diagnostics_channel",
            "node:perf_hooks",
            "node:tty",
            "node:module",
            "node:console",
            "node:dgram",
            "node:readline",
            "node:readline/promises",
            "node:async_hooks",
            "node:constants",
            "node:v8",
            "node:vm",
            "node:punycode",
            "node:test",
            "node:test/reporters",
            "node:sea",
            "node:repl",
            "node:sqlite",
            "node:ffi",
            "node:worker_threads",
            $($extra,)*
        ]
    };
}

/// Canonical `node:*` module specifiers backed by `vaeljs-node-core` in the V8 runtime.
///
/// `node:quic` is present only when the opt-in `node-quic` feature is compiled
/// on a non-`wasm32` target.
#[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
pub const SUPPORTED_NODE_MODULES: &[&str] = node_module_list!("node:quic");

/// Canonical `node:*` module specifiers backed by `vaeljs-node-core` in the V8 runtime.
#[cfg(not(all(feature = "node-quic", not(target_arch = "wasm32"))))]
pub const SUPPORTED_NODE_MODULES: &[&str] = node_module_list!();

/// Canonical `node:*` module specifiers supported in the QuickJS (`vaeljs-lite`) runtime.
///
/// Includes all Tier 1 synchronous, Web-compatible, and worker-offloaded async
/// entries from [`SUPPORTED_NODE_MODULES`], plus the pure-JavaScript
/// `"node:readline"`, `"node:readline/promises"`, and `"node:async_hooks"`,
/// including `node:sqlite` and the native-only `node:ffi` on native builds
/// (both excluded on `wasm32`), plus `node:sea` and the native `node:repl`.
#[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
pub const SUPPORTED_LITE_NODE_MODULES: &[&str] = lite_node_module_list!("node:quic");

/// Canonical `node:*` module specifiers supported in the QuickJS (`vaeljs-lite`) runtime.
#[cfg(not(all(feature = "node-quic", not(target_arch = "wasm32"))))]
pub const SUPPORTED_LITE_NODE_MODULES: &[&str] = lite_node_module_list!();

/// Bare Node.js built-in module names (sorted for binary search).
///
/// Any specifier matching one of these bare names must be rejected or resolved
/// as a bare/package import according to runtime policy—never silently
/// rewritten to `vael:*`.
const KNOWN_BARE_NODE_MODULES: &[&str] = &[
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

/// Tests whether a supported Node module name requires an explicit `node:` prefix.
#[must_use]
pub fn is_prefix_only_node_module(specifier: &str) -> bool {
    matches!(
        specifier,
        "node:sqlite" | "node:sea" | "node:ffi" | "node:test" | "node:test/reporters" | "node:quic"
    )
}

/// Returns `true` if `specifier` is in [`SUPPORTED_NODE_MODULES`].
///
/// # Example
///
/// ```
/// use vaeljs_node_core::canonical::is_supported_node_module;
///
/// assert!(is_supported_node_module("node:path"));
/// assert!(is_supported_node_module("node:fs/promises"));
/// assert!(!is_supported_node_module("path"));
/// assert!(!is_supported_node_module("vael:fs"));
/// ```
#[must_use]
pub fn is_supported_node_module(specifier: &str) -> bool {
    SUPPORTED_NODE_MODULES.contains(&specifier)
}

/// Returns `true` if `specifier` is in [`SUPPORTED_LITE_NODE_MODULES`].
///
/// # Example
///
/// ```
/// use vaeljs_node_core::canonical::is_supported_lite_node_module;
///
/// assert!(is_supported_lite_node_module("node:zlib"));
/// assert!(is_supported_lite_node_module("node:fs/promises"));
/// assert!(is_supported_lite_node_module("node:timers"));
/// assert!(is_supported_lite_node_module("node:sqlite"));
/// ```
#[must_use]
pub fn is_supported_lite_node_module(specifier: &str) -> bool {
    SUPPORTED_LITE_NODE_MODULES.contains(&specifier)
}

/// Returns `true` when `specifier` is a known bare Node.js built-in module
/// name (for example `"fs"`, `"path"`, `"child_process"`, or `"fs/promises"`).
///
/// Prefixed specifiers such as `"node:fs"`, `"vael:fs"`, or `"./fs"` return
/// `false`. Runtimes use this helper to ensure bare Node names are never
/// silently aliased to `vael:` built-ins.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::canonical::is_known_bare_node_module;
///
/// assert!(is_known_bare_node_module("fs"));
/// assert!(is_known_bare_node_module("fs/promises"));
/// assert!(is_known_bare_node_module("child_process"));
/// assert!(!is_known_bare_node_module("node:fs"));
/// assert!(!is_known_bare_node_module("vael:fs"));
/// assert!(!is_known_bare_node_module("./fs"));
/// ```
#[must_use]
pub fn is_known_bare_node_module(specifier: &str) -> bool {
    KNOWN_BARE_NODE_MODULES.binary_search(&specifier).is_ok()
}

fn normalize_blocked_entry(entry: &str) -> String {
    let mut normalized = entry.to_ascii_lowercase();
    while normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
}

fn blocked_aliases(specifier: &str) -> Option<String> {
    let (prefix, rest) = match specifier.strip_prefix("node:") {
        Some(rest) => ("node:", rest),
        None => ("", specifier),
    };
    for (from, to) in [("sys", "util"), ("util", "sys")] {
        let Some(tail) = rest.strip_prefix(from) else {
            continue;
        };
        if tail.is_empty() || tail.starts_with('/') {
            return Some(format!("{prefix}{to}{tail}"));
        }
    }
    None
}

fn blocked_variants(specifier: &str, include_prefixes: bool, out: &mut Vec<String>) {
    let mut current = specifier.to_owned();
    loop {
        let mut push = |value: String| {
            if !out.contains(&value) {
                out.push(value);
            }
        };
        push(current.clone());
        if let Some(bare) = current.strip_prefix("node:") {
            push(bare.to_owned());
        }
        if let Some(alias) = blocked_aliases(&current) {
            push(alias.clone());
            if let Some(bare) = alias.strip_prefix("node:") {
                push(bare.to_owned());
            }
        }
        if !include_prefixes {
            break;
        }
        let Some(pos) = current.rfind('/') else {
            break;
        };
        current.truncate(pos);
    }
}

/// Returns `true` when canonical builtin `canonical` is disabled by `blocked`.
///
/// Blocking a parent module also blocks every `/`-separated subpath
/// (`node:fs` blocks `node:fs/promises`, `vael:db` blocks `vael:db/migrate`),
/// bare and `node:`-prefixed forms match alike, and `node:sys` is treated as an
/// alias of `node:util` (including subpaths). Entries are normalized with ASCII
/// lowercasing and trailing `/` trimming, so `Node:FS/` and `fs/` behave like
/// `node:fs`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::canonical::is_blocked_builtin;
///
/// assert!(is_blocked_builtin("node:fs/promises", ["node:fs"]));
/// assert!(is_blocked_builtin("node:fs", ["Node:FS/"]));
/// assert!(is_blocked_builtin("node:sys", ["node:util"]));
/// assert!(!is_blocked_builtin("node:stream", ["node:fs"]));
/// ```
#[must_use]
pub fn is_blocked_builtin<'a, I>(canonical: &str, blocked: I) -> bool
where
    I: IntoIterator<Item = &'a str>,
{
    let canonical = normalize_blocked_entry(canonical);
    let mut canonical_forms = Vec::new();
    blocked_variants(&canonical, true, &mut canonical_forms);
    for entry in blocked {
        let entry = normalize_blocked_entry(entry);
        if entry.is_empty() {
            continue;
        }
        let mut entry_forms = Vec::new();
        blocked_variants(&entry, false, &mut entry_forms);
        if canonical_forms
            .iter()
            .any(|candidate| entry_forms.contains(candidate))
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_builtin_prefix_matching_is_parent_to_child_only() {
        // NPATH-03: blocking `node:path` also blocks its subpaths, in both
        // prefixed and bare forms.
        assert!(is_blocked_builtin("node:path/posix", ["node:path"]));
        assert!(is_blocked_builtin("node:path/win32", ["node:path"]));
        assert!(is_blocked_builtin("node:path/posix", ["path"]));
        assert!(is_blocked_builtin("node:path/win32", ["path"]));
        assert!(!is_blocked_builtin("node:path", ["node:path/posix"]));
        assert!(is_blocked_builtin("node:fs/promises", ["node:fs"]));
        assert!(is_blocked_builtin("vael:db/migrate", ["vael:db"]));
        assert!(is_blocked_builtin("node:util/types", ["node:util"]));
        assert!(is_blocked_builtin("node:util/types", ["node:sys"]));
        assert!(is_blocked_builtin("node:sys", ["node:util"]));
        assert!(!is_blocked_builtin("node:fs", ["node:fs/promises"]));
        assert!(!is_blocked_builtin("node:util", ["node:util/types"]));
    }

    #[test]
    fn blocked_builtins_normalize_case_and_trailing_slashes() {
        for entry in ["Node:FS/", "fs/", "FS", "node:fs/", "node:fs//"] {
            assert!(
                is_blocked_builtin("node:fs", [entry]),
                "`{entry}` must block node:fs"
            );
            assert!(
                is_blocked_builtin("node:fs/promises", [entry]),
                "`{entry}` must block node:fs/promises"
            );
            assert!(
                is_blocked_builtin("fs", [entry]),
                "`{entry}` must block bare fs"
            );
        }
        assert!(is_blocked_builtin("node:util", ["NODE:SYS/"]));
        assert!(!is_blocked_builtin("node:path", ["Node:FS/"]));
        assert!(!is_blocked_builtin("node:fs", ["/"]));
    }

    #[test]
    fn known_bare_modules_list_is_sorted_and_unique() {
        for pair in KNOWN_BARE_NODE_MODULES.windows(2) {
            assert!(
                pair[0] < pair[1],
                "KNOWN_BARE_NODE_MODULES must be strictly sorted: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn only_modules_that_allow_bare_specifiers_have_a_bare_name() {
        for spec in SUPPORTED_NODE_MODULES {
            let bare = spec
                .strip_prefix("node:")
                .expect("supported specifier must start with node:");
            assert_eq!(
                is_known_bare_node_module(bare),
                !is_prefix_only_node_module(spec),
                "bare name {bare:?} classification"
            );
            assert!(is_supported_node_module(spec));
            assert!(!is_known_bare_node_module(spec));
        }
    }

    #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
    #[test]
    fn quic_is_prefix_only() {
        assert!(is_prefix_only_node_module("node:quic"));
        assert!(is_supported_node_module("node:quic"));
        assert!(is_supported_lite_node_module("node:quic"));
        assert!(!is_known_bare_node_module("quic"));
    }

    #[test]
    fn ffi_is_prefix_only_and_supported_on_both_engines() {
        assert!(!is_known_bare_node_module("ffi"));
        assert!(is_prefix_only_node_module("node:ffi"));
        assert!(is_supported_node_module("node:ffi"));
        assert!(is_supported_lite_node_module("node:ffi"));
    }

    #[test]
    fn sea_is_prefix_only_and_repl_allows_bare_specifiers() {
        assert!(!is_known_bare_node_module("sea"));
        assert!(is_prefix_only_node_module("node:sea"));
        assert!(is_supported_node_module("node:sea"));
        assert!(is_supported_lite_node_module("node:sea"));

        assert!(is_known_bare_node_module("repl"));
        assert!(!is_prefix_only_node_module("node:repl"));
        assert!(is_supported_node_module("node:repl"));
        assert!(is_supported_lite_node_module("node:repl"));
    }

    #[test]
    fn lite_supported_list_matches_v8_on_native_builds() {
        assert_eq!(
            SUPPORTED_NODE_MODULES.len(),
            SUPPORTED_LITE_NODE_MODULES.len()
        );
        #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
        const EXPECTED: usize = 54;
        #[cfg(not(all(feature = "node-quic", not(target_arch = "wasm32"))))]
        const EXPECTED: usize = 53;
        assert_eq!(SUPPORTED_NODE_MODULES.len(), EXPECTED);
        for spec in SUPPORTED_LITE_NODE_MODULES {
            assert!(is_supported_node_module(spec));
            assert!(is_supported_lite_node_module(spec));
        }
        for spec in [
            "node:diagnostics_channel",
            "node:perf_hooks",
            "node:tty",
            "node:module",
            "node:console",
            "node:dgram",
        ] {
            assert!(is_supported_lite_node_module(spec));
        }
    }
}
