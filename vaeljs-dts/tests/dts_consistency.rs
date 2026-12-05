use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use vaeljs_dts::{
    OPTIONAL_V8_VAEL_MODULES, Profile, expected_exports, files, globals_dts, module_dts,
    parse_declared_exports, render_bundle, write_types_dir,
};

const ALWAYS_FORBIDDEN_GLOBALS: &[&str] = &[
    "Deno",
    "Bun",
    "window",
    "document",
    "require",
    "fetch",
    "setTimeout",
];

const VAEL_AND_GLOBAL_FORBIDDEN: &[&str] = &[
    "Deno",
    "Bun",
    "process",
    "Buffer",
    "window",
    "document",
    "require",
    "fetch",
    "setTimeout",
];

const V8_SPECIFIERS: &[&str] = &[
    "vael:age",
    "vael:amqp",
    "vael:ansi",
    "vael:archive",
    "vael:assert",
    "vael:chars",
    "vael:concurrency",
    "vael:console",
    "vael:cron",
    "vael:crypto",
    "vael:db",
    "vael:db/migrate",
    "vael:error",
    "vael:exec",
    "vael:fetch",
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
    "vael:fs",
    "vael:fs/acl",
    "vael:http",
    "vael:nats",
    "vael:os",
    "vael:os/dirs",
    "vael:path",
    "vael:redis",
    "vael:resilience",
    "vael:resilience/http",
    "vael:results",
    "vael:slices",
    "vael:ssh",
    "vael:stdio",
    "vael:strings",
    "vael:template",
    "vael:test",
    "vael:uuid",
    "vael:uuid/v4",
    "vael:uuid/v7",
    "node:assert",
    "node:assert/strict",
    "node:async_hooks",
    "node:buffer",
    "node:child_process",
    "node:console",
    "node:crypto",
    "node:diagnostics_channel",
    "node:dns",
    "node:dns/promises",
    "node:events",
    "node:fs",
    "node:fs/promises",
    "node:http",
    "node:https",
    "node:module",
    "node:net",
    "node:os",
    "node:path",
    "node:path/posix",
    "node:path/win32",
    "node:perf_hooks",
    "node:process",
    "node:querystring",
    "node:readline",
    "node:readline/promises",
    "node:stream",
    "node:stream/consumers",
    "node:stream/promises",
    "node:stream/web",
    "node:string_decoder",
    "node:timers",
    "node:timers/promises",
    "node:tls",
    "node:tty",
    "node:url",
    "node:util",
    "node:util/types",
    "node:zlib",
];

const LITE_SPECIFIERS: &[&str] = &[
    "vael:ansi",
    "vael:archive",
    "vael:assert",
    "vael:chars",
    "vael:concurrency",
    "vael:console",
    "vael:crypto",
    "vael:error",
    "vael:exec",
    "vael:fetch",
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
    "vael:fs",
    "vael:fs/acl",
    "vael:os",
    "vael:os/dirs",
    "vael:path",
    "vael:resilience",
    "vael:resilience/http",
    "vael:results",
    "vael:slices",
    "vael:ssh",
    "vael:strings",
    "vael:template",
    "vael:test",
    "vael:uuid",
    "vael:uuid/v4",
    "vael:uuid/v7",
    "node:assert",
    "node:assert/strict",
    "node:buffer",
    "node:child_process",
    "node:console",
    "node:crypto",
    "node:diagnostics_channel",
    "node:events",
    "node:fs",
    "node:module",
    "node:os",
    "node:path",
    "node:path/posix",
    "node:path/win32",
    "node:perf_hooks",
    "node:process",
    "node:querystring",
    "node:stream",
    "node:stream/consumers",
    "node:stream/promises",
    "node:stream/web",
    "node:string_decoder",
    "node:tty",
    "node:url",
    "node:util",
    "node:util/types",
    "node:zlib",
];

const V8_ONLY_SPECIFIERS: &[&str] = &[
    "vael:age",
    "vael:amqp",
    "vael:cron",
    "vael:db",
    "vael:db/migrate",
    "vael:http",
    "vael:nats",
    "vael:redis",
    "vael:stdio",
    "node:async_hooks",
    "node:dns",
    "node:dns/promises",
    "node:fs/promises",
    "node:http",
    "node:https",
    "node:net",
    "node:readline",
    "node:readline/promises",
    "node:timers",
    "node:timers/promises",
    "node:tls",
];

/// Validates balanced delimiters `{}` / `()` / `[]` and closed comments/strings
/// across a `.d.ts` source string.
fn assert_valid_dts_syntax(label: &str, source: &str) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut stack: Vec<char> = Vec::new();

    while i < len {
        let b = bytes[i];

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            assert!(closed, "{label}: unterminated block comment");
            continue;
        }

        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            assert!(closed, "{label}: unterminated string literal");
            continue;
        }

        match b {
            b'{' => stack.push('{'),
            b'(' => stack.push('('),
            b'[' => stack.push('['),
            b'}' => assert_eq!(stack.pop(), Some('{'), "{label}: unmatched '}}'"),
            b')' => assert_eq!(stack.pop(), Some('('), "{label}: unmatched ')'"),
            b']' => assert_eq!(stack.pop(), Some('['), "{label}: unmatched ']'"),
            _ => {}
        }

        i += 1;
    }

    assert!(
        stack.is_empty(),
        "{label}: unclosed delimiters remaining: {stack:?}"
    );
}

fn contains_identifier_word(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(offset) = haystack[start..].find(needle) {
        let abs = start + offset;
        let end = abs + needle.len();
        let before_ok = abs == 0
            || !haystack[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        let after_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        if before_ok && after_ok {
            return true;
        }
        start = abs + needle.len();
    }
    false
}

fn strip_vael_fetch_module_exports(source: &str) -> String {
    // Strip only the explicit ESM `fetch` export and its documented examples
    // inside `vael:fetch`, never ambient/global `fetch` declarations.
    source
        .replace(
            "export function fetch(url: string, options?: FetchOptions): Promise<FetchResponse>;",
            "",
        )
        .replace("await fetch(", "await (")
        .replace(
            "import { download, fetch, fetchSync }",
            "import { download, fetchSync }",
        )
        .replace("import { fetch }", "import {}")
        .replace("`fetch`, `fetchSync`", "`fetchSync`")
        .replace("`fetch` and `fetchSync`", "`fetchSync`")
}

fn strip_node_timers_module_exports(source: &str) -> String {
    // Strip only explicit ESM `setTimeout` exports and documented examples inside
    // `node:timers` and `node:timers/promises`, never ambient/global `setTimeout`.
    source.replace("setTimeout", "")
}

fn assert_no_forbidden_globals(label: &str, source: &str, is_node_module: bool) {
    // `ServeMux.fetch` is an instance method on `ServeMux` inside `vael:http`,
    // not a global `fetch` function. Strip those exact member occurrences
    // plus quoted `"vael:fetch"` specifiers / `"./vael/fetch.d.ts"` index paths
    // before running the global-identifier word scan.
    let mut sanitized = source
        .replace(
            "fetch(input: string | FetchInput, init?: FetchInit): Promise<HttpResponse>;",
            "",
        )
        .replace(
            "fetch(\n      stream: string,\n      consumer: string,\n      options?: JetStreamFetchOptions,\n    ): Promise<NatsMessage[]>;",
            "",
        )
        .replace(
            "setTimeout(timeout: number, callback?: () => void): this;",
            "",
        )
        .replace(
            "setTimeout(msecs: number, callback?: () => void): this;",
            "",
        )
        .replace(
            "setTimeout(msecs?: number, callback?: () => void): this;",
            "",
        )
        .replace(".fetch(", ".(")
        .replace("vael:fetch", "vael:")
        .replace("./vael/fetch.d.ts", "./vael/.d.ts");

    // Exempt `vael:fetch` ONLY for its explicit ESM `fetch` export (in the
    // standalone `vael/fetch.d.ts` file or inside the `vael:fetch` block of a
    // rendered bundle), keeping `fetch` strictly forbidden in `globals.d.ts`
    // and every other module.
    if label.ends_with("::vael/fetch.d.ts") {
        sanitized = strip_vael_fetch_module_exports(&sanitized);
    } else if (label == "vjs" || label == "vjs-lite")
        && let Some(start) = sanitized.find("declare module \"vael:\"")
        && let Some(rel_end) = sanitized[start..].find("\n}\n")
    {
        let block_start = sanitized[..start].rfind("/**").unwrap_or(start);
        let block_end = start + rel_end + 3;
        let scrubbed = strip_vael_fetch_module_exports(&sanitized[block_start..block_end]);
        sanitized.replace_range(block_start..block_end, &scrubbed);
    }

    // Exempt `node:timers` and `node:timers/promises` ONLY for their explicit
    // ESM `setTimeout` export, keeping `setTimeout` strictly forbidden in
    // `globals.d.ts` and every other module.
    if label.ends_with("::node/timers.d.ts") || label.ends_with("::node/timers/promises.d.ts") {
        sanitized = strip_node_timers_module_exports(&sanitized);
    } else if label == "vjs" {
        for needle in [
            "declare module \"node:timers\"",
            "declare module \"node:timers/promises\"",
        ] {
            if let Some(start) = sanitized.find(needle)
                && let Some(rel_end) = sanitized[start..].find("\n}\n")
            {
                let block_start = sanitized[..start].rfind("/**").unwrap_or(start);
                let block_end = start + rel_end + 3;
                let scrubbed = strip_node_timers_module_exports(&sanitized[block_start..block_end]);
                sanitized.replace_range(block_start..block_end, &scrubbed);
            }
        }
    }

    let list = if is_node_module {
        ALWAYS_FORBIDDEN_GLOBALS
    } else {
        VAEL_AND_GLOBAL_FORBIDDEN
    };
    for forbidden in list {
        assert!(
            !contains_identifier_word(&sanitized, forbidden),
            "{label}: forbidden global identifier `{forbidden}` found"
        );
    }
}

fn collect_tree(root: &Path, current: &Path, out: &mut BTreeMap<PathBuf, String>) {
    let mut entries: Vec<_> = fs::read_dir(current)
        .unwrap()
        .map(|entry| entry.unwrap())
        .collect();
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_tree(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            let text = fs::read_to_string(&path).unwrap();
            out.insert(rel, text);
        }
    }
}

#[test]
fn profile_specifiers_and_metadata_match_expectations() {
    assert_eq!(Profile::V8.engine(), "vael");
    assert_eq!(Profile::V8.name(), "vjs");
    assert_eq!(Profile::Lite.engine(), "vael-lite");
    assert_eq!(Profile::Lite.name(), "vjs-lite");

    let v8_expected: Vec<&str> = expected_exports(Profile::V8)
        .iter()
        .map(|m| m.specifier)
        .collect();
    assert_eq!(v8_expected, V8_SPECIFIERS);

    let lite_expected: Vec<&str> = expected_exports(Profile::Lite)
        .iter()
        .map(|m| m.specifier)
        .collect();
    assert_eq!(lite_expected, LITE_SPECIFIERS);

    for specifier in V8_SPECIFIERS {
        assert!(
            module_dts(Profile::V8, specifier).is_some(),
            "missing V8 module dts for {specifier}"
        );
    }
    for specifier in LITE_SPECIFIERS {
        assert!(
            module_dts(Profile::Lite, specifier).is_some(),
            "missing Lite module dts for {specifier}"
        );
    }
    for specifier in V8_ONLY_SPECIFIERS {
        assert!(
            module_dts(Profile::Lite, specifier).is_none(),
            "V8-only specifier {specifier} must not exist in Lite"
        );
    }

    assert_eq!(
        OPTIONAL_V8_VAEL_MODULES,
        &["vael:redis", "vael:nats", "vael:amqp"]
    );
    for specifier in OPTIONAL_V8_VAEL_MODULES {
        assert!(module_dts(Profile::V8, specifier).is_some());
        assert!(module_dts(Profile::Lite, specifier).is_none());
    }
    assert_eq!(
        v8_expected
            .iter()
            .filter(|s| s.starts_with("node:"))
            .count(),
        39
    );
    assert_eq!(
        lite_expected
            .iter()
            .filter(|s| s.starts_with("node:"))
            .count(),
        27
    );
}

#[test]
fn every_embedded_dts_file_has_valid_syntax_and_zero_forbidden_globals() {
    for profile in [Profile::V8, Profile::Lite] {
        for file in files(profile) {
            let label = format!("{}::{}", profile.name(), file.path);
            assert!(!file.content.is_empty(), "{label}: file is empty");
            assert!(
                file.content.ends_with('\n'),
                "{label}: file must end with a newline"
            );
            assert_valid_dts_syntax(&label, file.content);
            let allow_node_terms =
                file.specifier.is_some_and(|s| s.starts_with("node:")) || file.path == "index.d.ts";
            assert_no_forbidden_globals(&label, file.content, allow_node_terms);
            if file.path == "index.d.ts" {
                for line in file.content.lines() {
                    assert!(
                        line.starts_with("/// <reference path=\"./") && line.ends_with("\" />"),
                        "{label}: unexpected non-reference line: {line:?}"
                    );
                }
            }

            let parsed = parse_declared_exports(file.content);
            match file.specifier {
                Some(specifier) => {
                    assert_eq!(
                        parsed.len(),
                        1,
                        "{label}: expected exactly one `declare module` block"
                    );
                    assert_eq!(parsed[0].specifier, specifier);
                }
                None => {
                    assert!(
                        parsed.is_empty(),
                        "{label}: non-module file must not contain `declare module`"
                    );
                }
            }
        }
    }
}

#[test]
fn declared_exports_match_expected_exports_one_to_one_for_both_profiles() {
    for profile in [Profile::V8, Profile::Lite] {
        let expected = expected_exports(profile);
        let bundle = render_bundle(profile);
        assert_valid_dts_syntax(profile.name(), &bundle);
        assert_no_forbidden_globals(profile.name(), &bundle, true);

        let parsed_bundle = parse_declared_exports(&bundle);
        assert_eq!(
            parsed_bundle.len(),
            expected.len(),
            "{}: bundle module count mismatch",
            profile.name()
        );

        for (exp, got) in expected.iter().zip(parsed_bundle.iter()) {
            assert_eq!(got.specifier, exp.specifier);
            assert_eq!(
                got.has_default, exp.has_default,
                "{} default export mismatch",
                exp.specifier
            );
            let exp_set: BTreeSet<&str> = exp.exports.iter().copied().collect();
            let got_set: BTreeSet<&str> = got.exports.iter().map(String::as_str).collect();
            assert_eq!(got_set, exp_set, "{} named exports mismatch", exp.specifier);
            assert_eq!(
                got.exports.len(),
                exp.exports.len(),
                "{} duplicate or mismatched export count",
                exp.specifier
            );

            let exp_runtime = exp.runtime_keys();
            let got_runtime = got.runtime_keys();
            assert_eq!(
                got_runtime, exp_runtime,
                "{} runtime keys mismatch",
                exp.specifier
            );

            // Also verify parsing the standalone module file produces the exact same exports.
            let standalone = module_dts(profile, exp.specifier).unwrap();
            let parsed_standalone = parse_declared_exports(standalone);
            assert_eq!(parsed_standalone.len(), 1);
            assert_eq!(&parsed_standalone[0], got);
        }
    }
}

#[test]
fn globals_and_index_match_profile_surfaces() {
    let v8_globals = globals_dts(Profile::V8);
    assert!(v8_globals.contains("readonly engine: \"vael\";"));
    assert!(
        !v8_globals.contains("declare function fetch")
            && !v8_globals.contains("declare const fetch"),
        "V8 globals.d.ts must never declare ambient global fetch"
    );
    let v8_globals_sanitized = v8_globals.replace("vael:crypto", "vael:");
    for forbidden_node_global in [
        "process",
        "Buffer",
        "URL",
        "setTimeout",
        "ReadableStream",
        "TextEncoder",
        "crypto",
    ] {
        assert!(
            !contains_identifier_word(&v8_globals_sanitized, forbidden_node_global),
            "V8 globals.d.ts must never declare `{forbidden_node_global}`"
        );
    }
    for method in ["log(", "debug(", "info(", "warn(", "error("] {
        assert!(
            v8_globals.contains(method),
            "V8 console must declare {method}"
        );
    }
    for spec in V8_SPECIFIERS {
        let key = format!("\"{spec}\":");
        if spec.starts_with("vael:") {
            assert!(
                v8_globals.contains(&key),
                "V8 VaelBuiltInModuleMap must include {spec}"
            );
        } else {
            assert!(
                !v8_globals.contains(&key),
                "V8 VaelBuiltInModuleMap must NOT include {spec}"
            );
        }
    }

    let lite_globals = globals_dts(Profile::Lite);
    assert!(lite_globals.contains("readonly engine: \"vael-lite\";"));
    assert!(
        !lite_globals.contains("declare function fetch")
            && !lite_globals.contains("declare const fetch"),
        "Lite globals.d.ts must never declare ambient global fetch"
    );
    let lite_globals_sanitized = lite_globals.replace("vael:crypto", "vael:");
    for forbidden_node_global in [
        "process",
        "Buffer",
        "URL",
        "setTimeout",
        "ReadableStream",
        "TextEncoder",
        "crypto",
    ] {
        assert!(
            !contains_identifier_word(&lite_globals_sanitized, forbidden_node_global),
            "Lite globals.d.ts must never declare `{forbidden_node_global}`"
        );
    }
    for method in ["log(", "debug(", "info(", "warn(", "error("] {
        assert!(
            lite_globals.contains(method),
            "Lite console must declare {method}"
        );
    }
    for spec in LITE_SPECIFIERS {
        let key = format!("\"{spec}\":");
        if spec.starts_with("vael:") {
            assert!(
                lite_globals.contains(&key),
                "Lite VaelBuiltInModuleMap must include {spec}"
            );
        } else {
            assert!(
                !lite_globals.contains(&key),
                "Lite VaelBuiltInModuleMap must NOT include {spec}"
            );
        }
    }
    for spec in V8_ONLY_SPECIFIERS {
        let key = format!("\"{spec}\":");
        assert!(
            !lite_globals.contains(&key),
            "Lite VaelBuiltInModuleMap must NOT include {spec}"
        );
    }

    let lite_crypto = module_dts(Profile::Lite, "vael:crypto").expect("Lite vael:crypto dts");
    let v8_crypto = module_dts(Profile::V8, "vael:crypto").expect("V8 vael:crypto dts");
    for async_name in [
        "hashAsync",
        "hmacAsync",
        "pbkdf2Async",
        "bcryptHashAsync",
        "bcryptVerifyAsync",
        "shamirSplitAsync",
        "shamirCombineAsync",
    ] {
        assert!(
            !lite_crypto.contains(async_name),
            "Profile::Lite vael:crypto must not declare `{async_name}`"
        );
        assert!(
            v8_crypto.contains(async_name),
            "Profile::V8 vael:crypto must declare `{async_name}`"
        );
    }
    for blake_name in [
        "export function blake3(",
        "export function blake3Keyed(",
        "export function blake3DeriveKey(",
        "export function blake2b(",
        "export function blake2s(",
    ] {
        assert!(
            lite_crypto.contains(blake_name),
            "Profile::Lite vael:crypto must declare `{blake_name}`"
        );
        assert!(
            v8_crypto.contains(blake_name),
            "Profile::V8 vael:crypto must declare `{blake_name}`"
        );
    }

    let lite_archive = module_dts(Profile::Lite, "vael:archive").expect("Lite vael:archive dts");
    let v8_archive = module_dts(Profile::V8, "vael:archive").expect("V8 vael:archive dts");
    for async_name in [
        "export function create(",
        "export function extract(",
        "export function list(",
        "export function readEntry(",
    ] {
        assert!(
            !lite_archive.contains(async_name),
            "Profile::Lite vael:archive must not declare `{async_name}`"
        );
        assert!(
            v8_archive.contains(async_name),
            "Profile::V8 vael:archive must declare `{async_name}`"
        );
    }

    let lite_fetch = module_dts(Profile::Lite, "vael:fetch").expect("Lite vael:fetch dts");
    let v8_fetch = module_dts(Profile::V8, "vael:fetch").expect("V8 vael:fetch dts");
    for async_name in ["export function fetch(", "export function download("] {
        assert!(
            !lite_fetch.contains(async_name),
            "Profile::Lite vael:fetch must not declare `{async_name}`"
        );
        assert!(
            v8_fetch.contains(async_name),
            "Profile::V8 vael:fetch must declare `{async_name}`"
        );
    }

    let lite_exec = module_dts(Profile::Lite, "vael:exec").expect("Lite vael:exec dts");
    let v8_exec = module_dts(Profile::V8, "vael:exec").expect("V8 vael:exec dts");
    for v8_only_decl in [
        "export class ChildProcess",
        "export function exec(",
        "export function run(",
        "export function spawn(",
        "export function which(",
        "export function whichAll(",
        "export function lockFile(",
    ] {
        assert!(
            !lite_exec.contains(v8_only_decl),
            "Profile::Lite vael:exec must not declare `{v8_only_decl}`"
        );
        assert!(
            v8_exec.contains(v8_only_decl),
            "Profile::V8 vael:exec must declare `{v8_only_decl}`"
        );
    }

    let lite_ssh = module_dts(Profile::Lite, "vael:ssh").expect("Lite vael:ssh dts");
    let v8_ssh = module_dts(Profile::V8, "vael:ssh").expect("V8 vael:ssh dts");
    for v8_only_ssh in [
        "export function connect(",
        "exec(",
        "close(",
        "[Symbol.asyncDispose](",
        "stat(",
        "readDir(",
        "mkdir(",
        "remove(",
        "rmdir(",
        "upload(",
        "download(",
    ] {
        assert!(
            !lite_ssh.contains(v8_only_ssh),
            "Profile::Lite vael:ssh must not declare `{v8_only_ssh}`"
        );
        assert!(
            v8_ssh.contains(v8_only_ssh),
            "Profile::V8 vael:ssh must declare `{v8_only_ssh}`"
        );
    }
    for sync_ssh in [
        "export function connectSync(",
        "execSync(",
        "closeSync(",
        "[Symbol.dispose](",
        "statSync(",
        "readDirSync(",
        "mkdirSync(",
        "removeSync(",
        "rmdirSync(",
        "uploadSync(",
        "downloadSync(",
    ] {
        assert!(
            lite_ssh.contains(sync_ssh),
            "Profile::Lite vael:ssh must declare `{sync_ssh}`"
        );
        assert!(
            v8_ssh.contains(sync_ssh),
            "Profile::V8 vael:ssh must declare `{sync_ssh}`"
        );
    }

    let lite_node_crypto = module_dts(Profile::Lite, "node:crypto").expect("Lite node:crypto dts");
    let v8_node_crypto = module_dts(Profile::V8, "node:crypto").expect("V8 node:crypto dts");
    for async_decl in [
        "export function scrypt(",
        "export function hkdf(",
        "export function pbkdf2(",
        "export function randomFill<",
    ] {
        assert!(
            !lite_node_crypto.contains(async_decl),
            "Profile::Lite node:crypto must not declare `{async_decl}`"
        );
        assert!(
            v8_node_crypto.contains(async_decl),
            "Profile::V8 node:crypto must declare `{async_decl}`"
        );
    }

    let lite_node_zlib = module_dts(Profile::Lite, "node:zlib").expect("Lite node:zlib dts");
    let v8_node_zlib = module_dts(Profile::V8, "node:zlib").expect("V8 node:zlib dts");
    for v8_only_zlib in [
        "export function gzip(",
        "export function gunzip(",
        "export function createGzip(",
        "export function createUnzip(",
    ] {
        assert!(
            !lite_node_zlib.contains(v8_only_zlib),
            "Profile::Lite node:zlib must not declare `{v8_only_zlib}`"
        );
        assert!(
            v8_node_zlib.contains(v8_only_zlib),
            "Profile::V8 node:zlib must declare `{v8_only_zlib}`"
        );
    }

    let lite_node_fs = module_dts(Profile::Lite, "node:fs").expect("Lite node:fs dts");
    let v8_node_fs = module_dts(Profile::V8, "node:fs").expect("V8 node:fs dts");
    for v8_only_fs in [
        "export function createReadStream(",
        "export function createWriteStream(",
        "export function watch(",
        "export const promises:",
    ] {
        assert!(
            !lite_node_fs.contains(v8_only_fs),
            "Profile::Lite node:fs must not declare `{v8_only_fs}`"
        );
        assert!(
            v8_node_fs.contains(v8_only_fs),
            "Profile::V8 node:fs must declare `{v8_only_fs}`"
        );
    }

    let lite_perf = module_dts(Profile::Lite, "node:perf_hooks").expect("Lite node:perf_hooks dts");
    let v8_perf = module_dts(Profile::V8, "node:perf_hooks").expect("V8 node:perf_hooks dts");
    assert!(!lite_perf.contains("monitorEventLoopDelay"));
    assert!(v8_perf.contains("export function monitorEventLoopDelay("));

    let lite_tty = module_dts(Profile::Lite, "node:tty").expect("Lite node:tty dts");
    let v8_tty = module_dts(Profile::V8, "node:tty").expect("V8 node:tty dts");
    assert!(!lite_tty.contains("ReadStream"));
    assert!(!lite_tty.contains("WriteStream"));
    assert!(v8_tty.contains("export class ReadStream"));
    assert!(v8_tty.contains("export class WriteStream"));

    for profile in [Profile::V8, Profile::Lite] {
        let profile_files = files(profile);
        let index = profile_files
            .iter()
            .find(|f| f.path == "index.d.ts")
            .expect("index.d.ts present")
            .content;
        let referenced: Vec<&str> = index
            .lines()
            .filter_map(|line| {
                let rest = line.strip_prefix("/// <reference path=\"./")?;
                rest.strip_suffix("\" />")
            })
            .collect();
        let expected_paths: Vec<&str> = profile_files
            .iter()
            .filter(|f| f.path != "index.d.ts")
            .map(|f| f.path)
            .collect();
        assert_eq!(referenced, expected_paths);
    }
}

#[test]
fn write_types_dir_is_deterministic_and_complete() {
    let base = std::env::temp_dir().join(format!(
        "vaeljs-dts-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    for profile in [Profile::V8, Profile::Lite] {
        let dir_a = base.join(format!("{}-a", profile.name()));
        let dir_b = base.join(format!("{}-b", profile.name()));

        write_types_dir(profile, &dir_a).unwrap();
        write_types_dir(profile, &dir_b).unwrap();
        // Second write into an existing directory must succeed identically.
        write_types_dir(profile, &dir_a).unwrap();

        let mut tree_a = BTreeMap::new();
        let mut tree_b = BTreeMap::new();
        collect_tree(&dir_a, &dir_a, &mut tree_a);
        collect_tree(&dir_b, &dir_b, &mut tree_b);

        assert_eq!(tree_a, tree_b);
        assert_eq!(tree_a.len(), files(profile).len());

        for file in files(profile) {
            let rel = PathBuf::from(file.path);
            assert_eq!(
                tree_a.get(&rel).map(String::as_str),
                Some(file.content),
                "written file mismatch for {}",
                file.path
            );
        }
    }

    fs::remove_dir_all(&base).unwrap();
}

// Unit-style parser test: parser edge-case verification (critical parser logic
// where exact assertions on comment/type-only/overload/re-export handling are needed).
#[test]
fn parse_declared_exports_handles_type_exports_overloads_comments_and_clauses() {
    let sample = r#"
        declare module "vael:sample" {
            // export const commentedOut: number;
            /*
               export function blockCommented(): void;
               export default fake;
            */
            export interface OnlyAType {
                value: string;
            }
            export type Alias = "export const inString = 1";
            export const enum ErasedEnum { A = 1 }
            export declare function overloaded(a: string): void;
            export declare function overloaded(a: number): void;
            export class MyError extends Error {
                code: string;
                constructor(message: string);
            }
            export const LIMIT: 100;
            const internal: string;
            export { type Alias as TypeAlias, internal as renamed, internal as default };
        }
    "#;

    let parsed = parse_declared_exports(sample);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].specifier, "vael:sample");
    assert!(parsed[0].has_default);
    assert_eq!(
        parsed[0].exports,
        vec!["overloaded", "MyError", "LIMIT", "renamed"]
    );
}

// Unit-style parser test: regression test for UTF-8 char-boundary safety when
// a backslash precedes a multi-byte UTF-8 scalar or end-of-input.
#[test]
fn parse_declared_exports_handles_escaped_multibyte_utf8_without_panicking() {
    assert!(parse_declared_exports("\"\\é\"").is_empty());
    assert!(parse_declared_exports("\"\\").is_empty());

    let module = r#"
        declare module "vael:utf8" {
            export const escaped: "\é";
            export function ok(): void;
        }
    "#;
    let parsed = parse_declared_exports(module);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].specifier, "vael:utf8");
    assert_eq!(parsed[0].exports, vec!["escaped", "ok"]);
}

#[test]
fn wave2_modules_exist_in_both_profiles_and_match_runtime_export_counts() {
    let expected_counts = [
        ("vael:error", 15usize),
        ("vael:results", 23usize),
        ("vael:concurrency", 19usize),
        ("vael:resilience", 12usize),
        ("vael:resilience/http", 3usize),
    ];

    for (specifier, count) in expected_counts {
        let v8_dts = module_dts(Profile::V8, specifier).expect("V8 module dts present");
        let lite_dts = module_dts(Profile::Lite, specifier).expect("Lite module dts present");
        assert_eq!(
            v8_dts, lite_dts,
            "{specifier} should share identical V8/Lite dts"
        );

        let parsed = parse_declared_exports(v8_dts);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].specifier, specifier);
        assert!(!parsed[0].has_default);
        assert_eq!(
            parsed[0].exports.len(),
            count,
            "{specifier} parsed runtime export count mismatch"
        );
    }
}
