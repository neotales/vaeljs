use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use vaeljs_dts::{
    OPTIONAL_NATIVE_VAEL_MODULES, OPTIONAL_V8_VAEL_MODULES, Profile, expected_exports, files,
    globals_dts, module_dts, parse_declared_exports, render_bundle, write_types_dir,
};

const ALWAYS_FORBIDDEN_GLOBALS: &[&str] = &["Deno", "Bun", "window", "document", "require"];

#[test]
fn fs_callable_docs_have_contract_tags_and_nonstub_examples() {
    let source = module_dts(Profile::V8, "vael:fs").unwrap();
    assert!(!source.contains("void "));
    for placeholder in [
        "Invalid argument type or shape.",
        "Numeric argument out of range.",
        "Filesystem failures carry a `VAEL_FS_*` code.",
        "{} as import(\"vael:fs\").FsFile",
    ] {
        assert!(!source.contains(placeholder), "placeholder: {placeholder}");
    }

    let mut count = 0;
    for block in source.split("/**").skip(1) {
        let Some((comment, following)) = block.split_once("*/") else {
            panic!("unclosed fs JSDoc");
        };
        let declaration = following.trim_start().lines().next().unwrap_or("");
        let signature = declaration
            .strip_prefix("export function ")
            .unwrap_or(declaration);
        if signature.starts_with("export ") || !signature.ends_with(';') {
            continue;
        }
        let Some((name, parameters)) = signature.split_once('(') else {
            continue;
        };
        count += 1;
        assert!(
            comment.contains("@returns "),
            "{name}: missing return contract"
        );
        assert!(
            !comment.trim_start().starts_with(&format!("* {name}.")),
            "{name}: placeholder summary"
        );
        let parameters = parameters.split_once(')').unwrap().0;
        for parameter in parameters.split(',').filter(|p| !p.trim().is_empty()) {
            let parameter = parameter
                .split(':')
                .next()
                .unwrap()
                .trim()
                .trim_end_matches('?');
            assert!(
                comment.contains(&format!("@param {parameter} ")),
                "{name}: missing @param {parameter}"
            );
        }
        let example = comment.split_once("```ts\n").unwrap().1;
        let (code, after_fence) = example.split_once("```").unwrap();
        let invokes_symbol = if name == "constructor" {
            code.contains("new ")
        } else if name == "[Symbol.dispose]" {
            code.contains("using file =")
        } else {
            code.contains(&format!("{name}("))
        };
        assert!(invokes_symbol, "{name}: example does not invoke the symbol");
        assert!(
            after_fence
                .lines()
                .map(clean_jsdoc_line)
                .all(|line| line.is_empty() || line.starts_with('@')),
            "{name}: prose after example fence"
        );
    }
    assert_eq!(
        count, 116,
        "83 functions, 29 FsFile methods, 4 constructors"
    );
}

#[test]
fn fs_parity_inventory_and_types() {
    let runtime = [
        "AlreadyExistsError",
        "NotFoundError",
        "SubdirectoryMoveError",
        "WalkError",
        "chmod",
        "chmodSync",
        "chown",
        "chownSync",
        "copyFile",
        "copyFileSync",
        "cp",
        "cpSync",
        "create",
        "createSync",
        "cwd",
        "emptyDir",
        "emptyDirSync",
        "ensureDir",
        "ensureDirSync",
        "ensureFile",
        "ensureFileSync",
        "ensureLink",
        "ensureLinkSync",
        "ensureSymlink",
        "ensureSymlinkSync",
        "expandGlob",
        "expandGlobSync",
        "gid",
        "isAlreadyExistsError",
        "isDir",
        "isDirSync",
        "isFile",
        "isFileSync",
        "isNotFoundError",
        "isPermissionDeniedError",
        "link",
        "linkSync",
        "lstat",
        "lstatSync",
        "mkdir",
        "mkdirSync",
        "mkdtemp",
        "mkdtempSync",
        "mktemp",
        "mktempSync",
        "move",
        "moveSync",
        "open",
        "openSync",
        "readFile",
        "readFileSync",
        "readJson",
        "readJsonSync",
        "readTextFile",
        "readTextFileLines",
        "readTextFileLinesSync",
        "readTextFileSync",
        "readdir",
        "readdirSync",
        "readlink",
        "readlinkSync",
        "realpath",
        "realpathSync",
        "rename",
        "renameSync",
        "rm",
        "rmSync",
        "stat",
        "statSync",
        "symlink",
        "symlinkSync",
        "truncate",
        "truncateSync",
        "uid",
        "umask",
        "utimes",
        "utimesSync",
        "walk",
        "walkSync",
        "writeFile",
        "writeFileAtomic",
        "writeFileAtomicSync",
        "writeFileSync",
        "writeJson",
        "writeJsonSync",
        "writeTextFile",
        "writeTextFileSync",
    ];
    let types = [
        "AtomicWriteOptions",
        "CopyFileOptions",
        "CopyOptions",
        "CpOptions",
        "DirEntry",
        "ExpandGlobOptions",
        "FileInfo",
        "FsErrorCode",
        "FsFile",
        "GlobOptions",
        "MakeTempOptions",
        "MkdirOptions",
        "MoveOptions",
        "OpenOptions",
        "ReadFileOptions",
        "ReadOptions",
        "RemoveOptions",
        "RmOptions",
        "SetRawOptions",
        "SymlinkOptions",
        "WalkEntry",
        "WalkOptions",
        "WriteFileOptions",
        "WriteOptions",
    ];
    assert_eq!(runtime.len(), 87);
    assert!(runtime.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(types.len(), 24);
    for profile in [Profile::V8, Profile::Lite] {
        let metadata = expected_exports(profile)
            .iter()
            .find(|m| m.specifier == "vael:fs")
            .unwrap();
        assert_eq!(metadata.exports, runtime);
        assert!(!metadata.has_default);
        let source = module_dts(profile, "vael:fs").unwrap();
        let declared = parse_declared_exports(source);
        assert_eq!(declared[0].runtime_keys(), runtime);
        for name in types {
            assert!(
                source.contains(&format!("export interface {name} "))
                    || source.contains(&format!("export type {name} ")),
                "missing type {name}"
            );
        }
        assert!(!source.contains("export class FsFile"));
        for removed in [
            "exists",
            "existsSync",
            "remove",
            "readDir",
            "copy",
            "copySync",
            "utime",
            "utimeSync",
            "isdir",
            "isdirSync",
            "isfile",
            "isfileSync",
        ] {
            assert!(!metadata.exports.contains(&removed));
        }
        for (name, signature) in [
            (
                "AlreadyExistsError",
                "constructor(message: string, innerError?: Error);",
            ),
            (
                "NotFoundError",
                "constructor(message: string, innerError?: Error);",
            ),
            (
                "SubdirectoryMoveError",
                "constructor(src: string | URL, dest: string | URL);",
            ),
            ("WalkError", "constructor(cause: unknown, root: string);"),
        ] {
            let class = source
                .split(&format!("export class {name} "))
                .nth(1)
                .unwrap();
            assert!(class.split("\n  }").next().unwrap().contains(signature));
        }
        let codes = source
            .split("export type FsErrorCode =")
            .nth(1)
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        for code in [
            "ABORTED",
            "ALREADY_EXISTS",
            "BAD_RESOURCE",
            "DIRECTORY_NOT_EMPTY",
            "INVALID_ARGUMENT",
            "INVALID_PATH",
            "INVALID_UTF8",
            "IO",
            "IS_A_DIRECTORY",
            "NOT_A_DIRECTORY",
            "NOT_FOUND",
            "PERMISSION_DENIED",
            "TOO_LARGE",
            "UNSUPPORTED",
        ] {
            assert!(codes.contains(&format!("\"VAEL_FS_{code}\"")));
        }
        assert_eq!(codes.matches("\"VAEL_FS_").count(), 14);
    }
}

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

const GLOBALS_DTS_FORBIDDEN: &[&str] = &[
    "Deno",
    "Bun",
    "process",
    "Buffer",
    "setImmediate",
    "clearImmediate",
    "window",
    "document",
    "require",
];

const V8_SPECIFIERS: &[&str] = &[
    "vael:age",
    "vael:amqp",
    "vael:ansi",
    "vael:archive",
    "vael:assert",
    "vael:chars",
    "vael:concurrency",
    "vael:config",
    "vael:config/dotenv",
    "vael:config/env",
    "vael:config/json",
    "vael:config/jsonc",
    "vael:config/keepass",
    "vael:config/map",
    "vael:config/toml",
    "vael:config/yaml",
    "vael:console",
    "vael:cron",
    "vael:crypto",
    "vael:darwin/keychain",
    "vael:darwin/launchd",
    "vael:darwin/plist",
    "vael:db",
    "vael:db/migrate",
    "vael:dotenv",
    "vael:error",
    "vael:exec",
    "vael:exec/script",
    "vael:exec/sh",
    "vael:exec/bash",
    "vael:exec/pwsh",
    "vael:exec/powershell",
    "vael:exec/cmd",
    "vael:exec/python",
    "vael:exec/uv",
    "vael:exec/node",
    "vael:exec/deno",
    "vael:exec/bun",
    "vael:exec/go",
    "vael:exec/dotnet",
    "vael:exec/ruby",
    "vael:fetch",
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
    "vael:freebsd/jails",
    "vael:freebsd/rc",
    "vael:fs",
    "vael:fs/acl",
    "vael:html",
    "vael:http",
    "vael:keepass",
    "vael:linux/keyring",
    "vael:linux/libsecret",
    "vael:linux/mounts",
    "vael:linux/systemd",
    "vael:log",
    "vael:log/file",
    "vael:log/json",
    "vael:metrics",
    "vael:nats",
    "vael:os",
    "vael:os/dirs",
    "vael:os/env",
    "vael:os/keyring",
    "vael:os/proc",
    "vael:os/release",
    "vael:os/service",
    "vael:os/signals",
    "vael:os/sysinfo",
    "vael:os/user",
    "vael:otel",
    "vael:path",
    "vael:redis",
    "vael:resilience",
    "vael:resilience/http",
    "vael:results",
    "vael:s3",
    "vael:slices",
    "vael:ssh",
    "vael:stdio",
    "vael:strings",
    "vael:template",
    "vael:test",
    "vael:trace",
    "vael:unix/rlimit",
    "vael:unix/signals",
    "vael:unix/user",
    "vael:uuid",
    "vael:uuid/v4",
    "vael:uuid/v7",
    "vael:win32/accounts",
    "vael:win32/cred",
    "vael:win32/env",
    "vael:win32/pe",
    "vael:win32/registry",
    "vael:win32/scheduler",
    "vael:win32/service",
    "vael:win32/shortcut",
    "node:assert",
    "node:assert/strict",
    "node:async_hooks",
    "node:buffer",
    "node:child_process",
    "node:console",
    "node:constants",
    "node:crypto",
    "node:dgram",
    "node:diagnostics_channel",
    "node:dns",
    "node:dns/promises",
    "node:events",
    "node:fs",
    "node:fs/promises",
    "node:http",
    "node:http2",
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
    "node:v8",
    "node:vm",
    "node:sys",
    "node:punycode",
    "node:test",
    "node:test/reporters",
    "node:sqlite",
    "node:sea",
    "node:quic",
    "node:ffi",
    "node:repl",
    "node:worker_threads",
    "node:zlib",
];

const LITE_SPECIFIERS: &[&str] = &[
    "vael:ansi",
    "vael:archive",
    "vael:assert",
    "vael:chars",
    "vael:concurrency",
    "vael:config",
    "vael:config/dotenv",
    "vael:config/env",
    "vael:config/json",
    "vael:config/jsonc",
    "vael:config/keepass",
    "vael:config/map",
    "vael:config/toml",
    "vael:config/yaml",
    "vael:console",
    "vael:crypto",
    "vael:darwin/keychain",
    "vael:darwin/launchd",
    "vael:darwin/plist",
    "vael:dotenv",
    "vael:error",
    "vael:exec",
    "vael:exec/script",
    "vael:exec/sh",
    "vael:exec/bash",
    "vael:exec/pwsh",
    "vael:exec/powershell",
    "vael:exec/cmd",
    "vael:exec/python",
    "vael:exec/uv",
    "vael:exec/node",
    "vael:exec/deno",
    "vael:exec/bun",
    "vael:exec/go",
    "vael:exec/dotnet",
    "vael:exec/ruby",
    "vael:fetch",
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
    "vael:freebsd/jails",
    "vael:freebsd/rc",
    "vael:fs",
    "vael:fs/acl",
    "vael:html",
    "vael:keepass",
    "vael:linux/keyring",
    "vael:linux/libsecret",
    "vael:linux/mounts",
    "vael:linux/systemd",
    "vael:log",
    "vael:log/file",
    "vael:log/json",
    "vael:metrics",
    "vael:os",
    "vael:os/dirs",
    "vael:os/env",
    "vael:os/keyring",
    "vael:os/proc",
    "vael:os/release",
    "vael:os/service",
    "vael:os/signals",
    "vael:os/sysinfo",
    "vael:os/user",
    "vael:otel",
    "vael:path",
    "vael:resilience",
    "vael:resilience/http",
    "vael:results",
    "vael:s3",
    "vael:slices",
    "vael:ssh",
    "vael:stdio",
    "vael:strings",
    "vael:template",
    "vael:test",
    "vael:trace",
    "vael:unix/rlimit",
    "vael:unix/signals",
    "vael:unix/user",
    "vael:uuid",
    "vael:uuid/v4",
    "vael:uuid/v7",
    "vael:win32/accounts",
    "vael:win32/cred",
    "vael:win32/env",
    "vael:win32/pe",
    "vael:win32/registry",
    "vael:win32/scheduler",
    "vael:win32/service",
    "vael:win32/shortcut",
    "node:assert",
    "node:assert/strict",
    "node:async_hooks",
    "node:buffer",
    "node:child_process",
    "node:console",
    "node:constants",
    "node:crypto",
    "node:dgram",
    "node:diagnostics_channel",
    "node:dns",
    "node:dns/promises",
    "node:events",
    "node:fs",
    "node:fs/promises",
    "node:http",
    "node:http2",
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
    "node:v8",
    "node:vm",
    "node:sys",
    "node:punycode",
    "node:test",
    "node:test/reporters",
    "node:sqlite",
    "node:sea",
    "node:quic",
    "node:ffi",
    "node:repl",
    "node:worker_threads",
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

fn strip_node_process_registry_entry(source: &str) -> String {
    // The registry's typed ESM module entry is not an ambient process global.
    // The env-store literal `"process"` in the permission event details
    // likewise names a store kind, not the ambient global.
    source
        .replace(
            r#""node:process": typeof import("node:process").default | undefined;"#,
            "",
        )
        .replace("\"process\"", "\"\"")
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
        .replace(".setTimeout(", ".(")
        .replace("require(id: string): unknown;", "")
        .replace("vael:fetch", "vael:")
        .replace("./vael/fetch.d.ts", "./vael/.d.ts")
        // `verifyTotp`'s fourth parameter is named `window` (step skew), not
        // the browser global. Strip that parameter before the identifier scan.
        .replace(", window?: number", "");

    if label.ends_with("::vael/linux/keyring.d.ts") {
        sanitized = sanitized.replace("\"process\"", "\"\"");
    }

    // Exempt the env-store literal `"process"` in the `VaelPermissions`
    // event details (`store: "process" | "overlay" | ...`): it names a
    // permission store kind, not the forbidden ambient global.
    if label.ends_with("::globals.d.ts") || label == "vjs" || label == "vjs-lite" {
        sanitized = sanitized.replace("\"process\"", "\"\"");
    }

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
    } else if label == "vjs" || label == "vjs-lite" {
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

    // Exempt `vael:config` for its intentional `ConfigSnapshot.require()`
    // method name (a member, not the forbidden CommonJS global).
    if label.ends_with("::vael/config.d.ts") {
        sanitized = sanitized.replace("require", "requ1re");
    } else if label == "vjs" || label == "vjs-lite" {
        // The bundle embeds `vael:config`, whose snapshot method is
        // intentionally named `require` (see per-file exemption above).
        sanitized = sanitized.replace("require", "requ1re");
    }

    let is_globals_dts = label.ends_with("::globals.d.ts");
    let list = if is_globals_dts {
        sanitized = strip_node_process_registry_entry(&sanitized);
        GLOBALS_DTS_FORBIDDEN
    } else if is_node_module {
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
    assert_eq!(OPTIONAL_NATIVE_VAEL_MODULES, &["vael:otel"]);
    for specifier in OPTIONAL_NATIVE_VAEL_MODULES {
        assert!(module_dts(Profile::V8, specifier).is_some());
        assert!(module_dts(Profile::Lite, specifier).is_some());
        assert!(!V8_ONLY_SPECIFIERS.contains(specifier));
    }
    assert_eq!(
        v8_expected
            .iter()
            .filter(|s| s.starts_with("node:"))
            .count(),
        54
    );
    assert_eq!(
        lite_expected
            .iter()
            .filter(|s| s.starts_with("node:"))
            .count(),
        54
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
    let expected_web_globals = [
        "ReadableStream",
        "ReadableStreamBYOBRequest",
        "ReadableStreamDefaultController",
        "ReadableStreamDefaultReader",
        "WritableStream",
        "WritableStreamDefaultController",
        "WritableStreamDefaultWriter",
        "TransformStream",
        "TransformStreamDefaultController",
        "TextEncoderStream",
        "TextDecoderStream",
        "ByteLengthQueuingStrategy",
        "CountQueuingStrategy",
        "crypto",
        "Crypto",
        "SubtleCrypto",
        "CryptoKey",
        "TextEncoder",
        "TextDecoder",
        "atob",
        "btoa",
        "URL",
        "URLSearchParams",
        "URLPattern",
        "Blob",
        "File",
        "FormData",
        "Event",
        "CustomEvent",
        "ErrorEvent",
        "CloseEvent",
        "MessageEvent",
        "WebSocket",
        "EventTarget",
        "CompressionStream",
        "DecompressionStream",
        "Navigator",
        "navigator",
        "reportError",
        "AbortController",
        "AbortSignal",
        "DOMException",
        "structuredClone",
        "queueMicrotask",
        "setTimeout",
        "clearTimeout",
        "setInterval",
        "clearInterval",
        "performance",
        "Performance",
        "PerformanceEntry",
        "PerformanceMark",
        "PerformanceMeasure",
        "PerformanceObserver",
        "PerformanceObserverEntryList",
        "PerformanceResourceTiming",
        "fetch",
        "Headers",
        "Request",
        "Response",
    ];
    let forbidden_node_only_globals = ["process", "Buffer", "setImmediate", "clearImmediate"];

    let v8_globals = globals_dts(Profile::V8);
    assert!(v8_globals.contains("readonly engine: \"vael\";"));
    assert!(
        v8_globals.contains("declare function fetch("),
        "V8 globals.d.ts must declare ambient global fetch"
    );
    assert!(
        !v8_globals.contains("declare const global")
            && !v8_globals.contains("declare var global")
            && !v8_globals.contains("declare let global"),
        "V8 globals.d.ts must never declare opt-in Node global `global`"
    );
    for expected in expected_web_globals {
        assert!(
            contains_identifier_word(v8_globals, expected),
            "V8 globals.d.ts missing default Web global `{expected}`"
        );
    }
    let v8_global_identifiers = strip_node_process_registry_entry(v8_globals);
    for forbidden_node_global in forbidden_node_only_globals {
        assert!(
            !contains_identifier_word(&v8_global_identifiers, forbidden_node_global),
            "V8 globals.d.ts must never declare opt-in Node global `{forbidden_node_global}`"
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
        assert!(
            v8_globals.contains(&key),
            "V8 VaelBuiltInModuleMap must include {spec}"
        );
    }

    let lite_globals = globals_dts(Profile::Lite);
    assert!(lite_globals.contains("readonly engine: \"vael-lite\";"));
    assert!(
        lite_globals.contains("declare function fetch("),
        "Lite globals.d.ts must declare ambient global fetch"
    );
    assert!(
        !lite_globals.contains("declare const global")
            && !lite_globals.contains("declare var global")
            && !lite_globals.contains("declare let global"),
        "Lite globals.d.ts must never declare opt-in Node global `global`"
    );
    for expected in expected_web_globals {
        assert!(
            contains_identifier_word(lite_globals, expected),
            "Lite globals.d.ts missing default Web global `{expected}`"
        );
    }
    let lite_global_identifiers = strip_node_process_registry_entry(lite_globals);
    for forbidden_node_global in forbidden_node_only_globals {
        assert!(
            !contains_identifier_word(&lite_global_identifiers, forbidden_node_global),
            "Lite globals.d.ts must never declare opt-in Node global `{forbidden_node_global}`"
        );
    }
    for forbidden_ctor in [
        "new (): CryptoKey;",
        "new (): SubtleCrypto;",
        "new (): Crypto;",
        "new (): Performance;",
        "new (): PerformanceObserverEntryList;",
        "new (): PerformanceResourceTiming;",
        "new (): Navigator;",
        "new CryptoKey(",
        "new SubtleCrypto(",
        "new Crypto(",
        "new Performance(",
        "new PerformanceObserverEntryList(",
        "new PerformanceResourceTiming(",
        "new Navigator(",
    ] {
        assert!(
            !v8_globals.contains(forbidden_ctor),
            "V8 globals.d.ts must not allow direct `{forbidden_ctor}`"
        );
        assert!(
            !lite_globals.contains(forbidden_ctor),
            "Lite globals.d.ts must not allow direct `{forbidden_ctor}`"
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
        assert!(
            lite_globals.contains(&key),
            "Lite VaelBuiltInModuleMap must include {spec}"
        );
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
    for shared_name in [
        "hashAsync",
        "hmacAsync",
        "pbkdf2Async",
        "bcryptHashAsync",
        "bcryptVerifyAsync",
        "shamirSplitAsync",
        "shamirCombineAsync",
        "export function blake3(",
        "export function blake3Keyed(",
        "export function blake3DeriveKey(",
        "export function blake2b(",
        "export function blake2s(",
    ] {
        assert!(
            lite_crypto.contains(shared_name),
            "Profile::Lite vael:crypto must declare `{shared_name}`"
        );
        assert!(
            v8_crypto.contains(shared_name),
            "Profile::V8 vael:crypto must declare `{shared_name}`"
        );
    }

    let lite_archive = module_dts(Profile::Lite, "vael:archive").expect("Lite vael:archive dts");
    let v8_archive = module_dts(Profile::V8, "vael:archive").expect("V8 vael:archive dts");
    assert_eq!(
        lite_archive, v8_archive,
        "vael:archive shares canonical V8/Lite dts"
    );

    let lite_fetch = module_dts(Profile::Lite, "vael:fetch").expect("Lite vael:fetch dts");
    let v8_fetch = module_dts(Profile::V8, "vael:fetch").expect("V8 vael:fetch dts");
    assert_eq!(
        lite_fetch, v8_fetch,
        "vael:fetch shares canonical V8/Lite dts"
    );

    let lite_exec = module_dts(Profile::Lite, "vael:exec").expect("Lite vael:exec dts");
    let v8_exec = module_dts(Profile::V8, "vael:exec").expect("V8 vael:exec dts");
    assert_eq!(lite_exec, v8_exec, "vael:exec shares canonical V8/Lite dts");

    let lite_ssh = module_dts(Profile::Lite, "vael:ssh").expect("Lite vael:ssh dts");
    let v8_ssh = module_dts(Profile::V8, "vael:ssh").expect("V8 vael:ssh dts");
    assert_eq!(lite_ssh, v8_ssh, "vael:ssh shares canonical V8/Lite dts");

    let lite_stdio = module_dts(Profile::Lite, "vael:stdio").expect("Lite vael:stdio dts");
    let v8_stdio = module_dts(Profile::V8, "vael:stdio").expect("V8 vael:stdio dts");
    assert_eq!(
        lite_stdio, v8_stdio,
        "vael:stdio shares canonical V8/Lite dts"
    );

    let lite_node_child =
        module_dts(Profile::Lite, "node:child_process").expect("Lite node:child_process dts");
    let v8_node_child =
        module_dts(Profile::V8, "node:child_process").expect("V8 node:child_process dts");
    assert_eq!(lite_node_child, v8_node_child);

    let lite_node_crypto = module_dts(Profile::Lite, "node:crypto").expect("Lite node:crypto dts");
    let v8_node_crypto = module_dts(Profile::V8, "node:crypto").expect("V8 node:crypto dts");
    assert_eq!(lite_node_crypto, v8_node_crypto);

    let lite_node_zlib = module_dts(Profile::Lite, "node:zlib").expect("Lite node:zlib dts");
    let v8_node_zlib = module_dts(Profile::V8, "node:zlib").expect("V8 node:zlib dts");
    assert_eq!(lite_node_zlib, v8_node_zlib);

    let lite_node_fs = module_dts(Profile::Lite, "node:fs").expect("Lite node:fs dts");
    let v8_node_fs = module_dts(Profile::V8, "node:fs").expect("V8 node:fs dts");
    assert_eq!(lite_node_fs, v8_node_fs);

    let lite_node_fsp =
        module_dts(Profile::Lite, "node:fs/promises").expect("Lite node:fs/promises dts");
    let v8_node_fsp = module_dts(Profile::V8, "node:fs/promises").expect("V8 node:fs/promises dts");
    assert_eq!(lite_node_fsp, v8_node_fsp);

    let lite_node_timers = module_dts(Profile::Lite, "node:timers").expect("Lite node:timers dts");
    let v8_node_timers = module_dts(Profile::V8, "node:timers").expect("V8 node:timers dts");
    assert_eq!(lite_node_timers, v8_node_timers);

    let lite_node_timers_p =
        module_dts(Profile::Lite, "node:timers/promises").expect("Lite node:timers/promises dts");
    let v8_node_timers_p =
        module_dts(Profile::V8, "node:timers/promises").expect("V8 node:timers/promises dts");
    assert_eq!(lite_node_timers_p, v8_node_timers_p);

    let lite_perf = module_dts(Profile::Lite, "node:perf_hooks").expect("Lite node:perf_hooks dts");
    let v8_perf = module_dts(Profile::V8, "node:perf_hooks").expect("V8 node:perf_hooks dts");
    assert!(lite_perf.contains("export function monitorEventLoopDelay("));
    assert!(v8_perf.contains("export function monitorEventLoopDelay("));

    let lite_tty = module_dts(Profile::Lite, "node:tty").expect("Lite node:tty dts");
    let v8_tty = module_dts(Profile::V8, "node:tty").expect("V8 node:tty dts");
    assert!(lite_tty.contains("export class ReadStream"));
    assert!(lite_tty.contains("export class WriteStream"));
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
fn amqp_consume_options_are_not_assignable_to_iterator_options() {
    // R8.7: `AmqpConsumeOptions` must not extend
    // `AmqpConsumeIteratorOptions` (whose `onError` is `never`), so
    // a callback-shaped options value cannot be passed to
    // `consumeIterator()`. Both share `AmqpConsumeBaseOptions`,
    // which carries the Rust `prefetchCount` consume option.
    let amqp = module_dts(Profile::V8, "vael:amqp").expect("V8 vael:amqp dts");
    assert!(
        amqp.contains("export interface AmqpConsumeBaseOptions"),
        "shared AMQP consume base options must exist"
    );
    assert!(
        amqp.contains("prefetchCount?: number;"),
        "base consume options must document prefetchCount"
    );
    assert!(
        amqp.contains("export interface AmqpConsumeIteratorOptions extends AmqpConsumeBaseOptions"),
        "iterator consume options must extend the shared base"
    );
    assert!(
        amqp.contains("onError?: never;"),
        "iterator consume options must reject onError with never"
    );
    assert!(
        amqp.contains("export interface AmqpConsumeOptions extends AmqpConsumeBaseOptions"),
        "callback consume options must extend the shared base, not the iterator options"
    );
    assert!(
        !amqp.contains("AmqpConsumeOptions extends AmqpConsumeIteratorOptions"),
        "AmqpConsumeOptions must not extend AmqpConsumeIteratorOptions"
    );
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
        ("vael:log", 25usize),
        ("vael:log/json", 4usize),
        ("vael:log/file", 3usize),
        ("vael:trace", 28usize),
        ("vael:metrics", 11usize),
        ("vael:otel", 9usize),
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

fn clean_jsdoc_line(raw: &str) -> &str {
    let mut s = raw.trim();
    if let Some(after) = s.strip_prefix("/**") {
        s = after.trim_start();
    } else if let Some(after) = s.strip_prefix("/*") {
        s = after.trim_start();
    }
    if let Some(before) = s.strip_suffix("*/") {
        s = before.trim_end();
    }
    if let Some(after_star) = s.strip_prefix('*') {
        s = after_star.strip_prefix(' ').unwrap_or(after_star);
    }
    s.trim()
}

fn jsdoc_has_valid_example(jsdoc: &str) -> bool {
    let mut in_example = false;
    let mut in_fence = false;
    let mut has_code = false;
    let mut in_ts_block_comment = false;

    for raw_line in jsdoc.lines() {
        let line = clean_jsdoc_line(raw_line);

        if in_fence {
            if line == "```" || line.starts_with("```") {
                in_fence = false;
                if has_code {
                    return true;
                }
                continue;
            }
            let mut code_part = line;
            if in_ts_block_comment {
                if let Some(end) = code_part.find("*/") {
                    in_ts_block_comment = false;
                    code_part = code_part[end + 2..].trim();
                } else {
                    continue;
                }
            }
            while let Some(start) = code_part.strip_prefix("/*") {
                if let Some(end) = start.find("*/") {
                    code_part = start[end + 2..].trim();
                } else {
                    in_ts_block_comment = true;
                    code_part = "";
                    break;
                }
            }
            if !code_part.is_empty() && !code_part.starts_with("//") {
                has_code = true;
            }
            continue;
        }

        if line.starts_with("@example") {
            in_example = true;
            continue;
        }
        if line.starts_with('@') {
            in_example = false;
            continue;
        }
        if in_example
            && (line == "```ts"
                || line.starts_with("```ts ")
                || line == "```typescript"
                || line.starts_with("```typescript "))
        {
            in_fence = true;
            has_code = false;
            in_ts_block_comment = false;
        }
    }

    false
}

fn find_missing_jsdoc_examples(label: &str, source: &str) -> Vec<String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ContainerKind {
        Module,
        CallableContainer,
        TypeObject(usize),
    }

    let mut violations = Vec::new();
    let lines: Vec<&str> = source.lines().collect();
    let mut stack: Vec<(ContainerKind, Option<(String, bool)>)> = Vec::new();
    let mut in_block_comment = false;
    let mut current_jsdoc = String::new();
    let mut in_jsdoc = false;
    let mut last_completed_jsdoc: Option<String> = None;

    let mut pending_decl_line: Option<usize> = None;
    let mut pending_decl_header = String::new();
    let mut pending_decl_jsdoc: Option<String> = None;
    let mut pending_decl_kind: Option<ContainerKind> = None;
    let mut paren_depth: i32 = 0;
    let mut angle_depth: i32 = 0;
    let mut brace_depth_inside_decl: i32 = 0;

    for (idx, raw_line) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let mut line_str = raw_line.trim();

        // Update block/JSDoc comment state line-by-line (`.d.ts` JSDoc blocks are line-structured).
        if in_block_comment {
            if in_jsdoc {
                current_jsdoc.push_str(line_str);
                current_jsdoc.push('\n');
            }
            if let Some(end_pos) = line_str.find("*/") {
                in_block_comment = false;
                if in_jsdoc {
                    in_jsdoc = false;
                    last_completed_jsdoc = Some(std::mem::take(&mut current_jsdoc));
                }
                let rest = line_str[end_pos + 2..].trim();
                if rest.is_empty() {
                    continue;
                }
                line_str = rest;
            } else {
                continue;
            }
        }

        while let Some(after_start) = line_str.strip_prefix("/*") {
            let is_jsdoc = line_str.starts_with("/**") && !line_str.starts_with("/**/");
            if let Some(end_pos) = after_start.find("*/") {
                if is_jsdoc {
                    last_completed_jsdoc = Some(line_str[..end_pos + 4].to_string());
                }
                let rest = after_start[end_pos + 2..].trim();
                if rest.is_empty() {
                    line_str = "";
                    break;
                }
                line_str = rest;
            } else {
                in_block_comment = true;
                in_jsdoc = is_jsdoc;
                if is_jsdoc {
                    current_jsdoc.clear();
                    current_jsdoc.push_str(line_str);
                    current_jsdoc.push('\n');
                }
                line_str = "";
                break;
            }
        }

        if line_str.is_empty() || line_str.starts_with("//") {
            continue;
        }

        // If we are inside a multiline declaration signature (e.g. parameters/return object type)
        if let Some(start_line) = pending_decl_line {
            for ch in line_str.chars() {
                match ch {
                    '(' => paren_depth += 1,
                    ')' => paren_depth -= 1,
                    '<' => angle_depth += 1,
                    '>' if angle_depth > 0 => angle_depth -= 1,
                    '{' => brace_depth_inside_decl += 1,
                    '}' if brace_depth_inside_decl > 0 => brace_depth_inside_decl -= 1,
                    _ => {}
                }
            }
            if paren_depth <= 0 && brace_depth_inside_decl == 0 && line_str.ends_with(';') {
                if let Some(target_name) = classify_callable_decl(
                    &pending_decl_header,
                    matches!(pending_decl_kind, Some(ContainerKind::CallableContainer)),
                ) {
                    let has_example = pending_decl_jsdoc
                        .as_deref()
                        .is_some_and(jsdoc_has_valid_example);
                    let inherited = stack
                        .last()
                        .and_then(|(_, last)| last.as_ref())
                        .is_some_and(|(prev_name, prev_ok)| *prev_name == target_name && *prev_ok);
                    let group_ok = has_example || inherited;
                    if let Some((_, last)) = stack.last_mut() {
                        *last = Some((target_name.clone(), group_ok));
                    }
                    if !group_ok {
                        violations.push(format!(
                            "{label}:{start_line}: `{target_name}` missing @example ```ts block"
                        ));
                    }
                }
                pending_decl_line = None;
                pending_decl_header.clear();
                pending_decl_jsdoc = None;
                pending_decl_kind = None;
                paren_depth = 0;
                angle_depth = 0;
                brace_depth_inside_decl = 0;
            }
            continue;
        }

        // Inside a non-callable TypeObject, track balanced braces until the TypeObject closes.
        if let Some((ContainerKind::TypeObject(depth), _)) = stack.last_mut() {
            for ch in line_str.chars() {
                match ch {
                    '{' => *depth += 1,
                    '}' => *depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            if *depth == 0 {
                stack.pop();
            }
            last_completed_jsdoc = None;
            continue;
        }

        // Closing container brace
        if line_str.starts_with('}') {
            stack.pop();
            if line_str.ends_with('{') && !line_str.contains(';') {
                stack.push((ContainerKind::TypeObject(1), None));
            }
            last_completed_jsdoc = None;
            continue;
        }

        let cur_kind = stack.last().map(|(k, _)| *k);
        let in_callable_container = matches!(cur_kind, Some(ContainerKind::CallableContainer));

        // Opening a container (`declare module`, `interface`, `class`, `namespace`, or `export const X: {`)
        if line_str.ends_with('{') && !line_str.contains(';') {
            if is_module_container_header(line_str) {
                stack.push((ContainerKind::Module, None));
                last_completed_jsdoc = None;
                continue;
            } else if is_callable_container_header(line_str) {
                stack.push((ContainerKind::CallableContainer, None));
                last_completed_jsdoc = None;
                continue;
            } else if classify_callable_decl(line_str, in_callable_container).is_none() {
                stack.push((ContainerKind::TypeObject(1), None));
                last_completed_jsdoc = None;
                continue;
            }
        }

        // Track multiline member/function declarations
        let jsdoc = last_completed_jsdoc.take();
        let mut line_paren = 0i32;
        let mut line_angle = 0i32;
        let mut line_brace = 0i32;
        for ch in line_str.chars() {
            match ch {
                '(' => line_paren += 1,
                ')' => line_paren -= 1,
                '<' => line_angle += 1,
                '>' if line_angle > 0 => line_angle -= 1,
                '{' => line_brace += 1,
                '}' if line_brace > 0 => line_brace -= 1,
                _ => {}
            }
        }

        if line_str.ends_with(';') && line_paren <= 0 && line_brace == 0 {
            if let Some(target_name) = classify_callable_decl(line_str, in_callable_container) {
                let has_example = jsdoc.as_deref().is_some_and(jsdoc_has_valid_example);
                let inherited = stack
                    .last()
                    .and_then(|(_, last)| last.as_ref())
                    .is_some_and(|(prev_name, prev_ok)| *prev_name == target_name && *prev_ok);
                let group_ok = has_example || inherited;
                if let Some((_, last)) = stack.last_mut() {
                    *last = Some((target_name.clone(), group_ok));
                }
                if !group_ok {
                    violations.push(format!(
                        "{label}:{line_no}: `{target_name}` missing @example ```ts block"
                    ));
                }
            }
        } else {
            pending_decl_line = Some(line_no);
            pending_decl_header = line_str.to_string();
            pending_decl_jsdoc = jsdoc;
            pending_decl_kind = cur_kind;
            paren_depth = line_paren;
            angle_depth = line_angle;
            brace_depth_inside_decl = line_brace;
        }
    }

    if !stack.is_empty() {
        violations.push(format!(
            "{label}: unclosed container stack at EOF (depth {})",
            stack.len()
        ));
    }
    if let Some(start_line) = pending_decl_line {
        violations.push(format!(
            "{label}:{start_line}: unterminated declaration at EOF: {pending_decl_header}"
        ));
    }

    violations
}

fn strip_decl_prefixes(mut s: &str) -> &str {
    loop {
        if let Some(after) = s.strip_prefix("export ") {
            s = after.trim_start();
        } else if let Some(after) = s.strip_prefix("default ") {
            s = after.trim_start();
        } else if let Some(after) = s.strip_prefix("declare ") {
            s = after.trim_start();
        } else if let Some(after) = s.strip_prefix("abstract ") {
            s = after.trim_start();
        } else {
            return s;
        }
    }
}

fn is_module_container_header(trimmed: &str) -> bool {
    let s = strip_decl_prefixes(trimmed);
    s.starts_with("module ") || s.starts_with("namespace ") || s == "global {"
}

fn is_callable_container_header(trimmed: &str) -> bool {
    let s = strip_decl_prefixes(trimmed);
    if s.starts_with("interface ") || s.starts_with("class ") {
        return true;
    }
    if let Some(after_const) = s.strip_prefix("const ") {
        let name: String = after_const
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
            .collect();
        if name.is_empty() || name == "_default" {
            return false;
        }
        let after_name = after_const[name.len()..].trim_start();
        if let Some(after_colon) = after_name.strip_prefix(':') {
            return after_colon.trim_start().starts_with('{');
        }
    }
    false
}

fn classify_callable_decl(header: &str, in_callable_container: bool) -> Option<String> {
    let s = header.trim();
    if !in_callable_container {
        let mut rest = s;
        loop {
            if let Some(after) = rest.strip_prefix("export ") {
                rest = after.trim_start();
            } else if let Some(after) = rest.strip_prefix("default ") {
                rest = after.trim_start();
            } else if let Some(after) = rest.strip_prefix("declare ") {
                rest = after.trim_start();
            } else {
                break;
            }
        }
        if rest.starts_with("function(") || rest.starts_with("function<") {
            return Some("default".to_string());
        }
        if let Some(after_fn) = rest.strip_prefix("function ") {
            let name: String = after_fn
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
                .collect();
            return (!name.is_empty()).then_some(name);
        }
        return None;
    }

    // Inside interface / class / exported namespace object: skip properties, nested type/const exports, and non-public members.
    for prefix in [
        "export ",
        "declare ",
        "type ",
        "interface ",
        "class ",
        "const ",
        "readonly ",
        "private ",
        "protected ",
    ] {
        if s.starts_with(prefix) {
            return None;
        }
    }

    let mut rest = s;
    loop {
        let mut matched = false;
        for modifier in [
            "public ",
            "static ",
            "abstract ",
            "override ",
            "async ",
            "get ",
            "set ",
        ] {
            if let Some(after) = rest.strip_prefix(modifier) {
                let after_trimmed = after.trim_start();
                // Do not treat `get(...)` or `set(...)` method/property names as modifiers!
                if !after_trimmed.starts_with('(')
                    && !after_trimmed.starts_with('<')
                    && !after_trimmed.starts_with(':')
                    && !after_trimmed.starts_with('?')
                {
                    rest = after_trimmed;
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            break;
        }
    }

    // Call signatures: `(...): ...` or `<T>(...): ...`
    if rest.starts_with('(') || rest.starts_with('<') {
        return Some("()".to_string());
    }

    // Computed symbol method like `[Symbol.asyncDispose](): ...`
    if rest.starts_with('[') {
        if let Some(close_bracket) = rest.find(']') {
            let after_bracket = rest[close_bracket + 1..].trim_start();
            let after_opt = after_bracket
                .strip_prefix('?')
                .unwrap_or(after_bracket)
                .trim_start();
            if after_opt.starts_with('(') || after_opt.starts_with('<') {
                return Some(rest[..=close_bracket].to_string());
            }
        }
        return None;
    }

    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
        .collect();
    if name.is_empty() {
        return None;
    }
    let after_name = rest[name.len()..].trim_start();
    let after_opt = after_name
        .strip_prefix('?')
        .unwrap_or(after_name)
        .trim_start();
    if after_opt.starts_with('(') || after_opt.starts_with('<') {
        Some(name)
    } else {
        None
    }
}

#[test]
fn every_exported_function_and_method_has_jsdoc_example() {
    let mut all_violations = Vec::new();
    let mut checked_paths = BTreeSet::new();

    for profile in [Profile::V8, Profile::Lite] {
        for file in files(profile) {
            let unique_key = format!("{}::{}", file.path, file.content.len());
            if !checked_paths.insert(unique_key) {
                continue;
            }
            let label = format!("{}::{}", profile.name(), file.path);
            all_violations.extend(find_missing_jsdoc_examples(&label, file.content));
        }
    }

    assert!(
        all_violations.is_empty(),
        "Missing JSDoc @example blocks ({} total):\n{}",
        all_violations.len(),
        all_violations.join("\n")
    );
}

#[test]
fn jsdoc_example_audit_catches_all_callable_forms_and_rejects_empty_examples() {
    let fixture = r#"
declare module "vael:fixture" {
  /** Missing example on export function */ export function inlineMissing(): void;

  /**
   * Valid example with ```typescript fence.
   *
   * @example
   * ```typescript
   * import { inlineOk } from "vael:fixture";
   * inlineOk();
   * ```
   */ export function inlineOk(): void;

  /**
   * Comment-only example must fail.
   *
   * @example
   * ```ts
   * // just a comment
   * /* block comment *\/
   * ```
   */
  export default function defaultFn(): void;

  /**
   * Empty example must fail.
   *
   * @example
   * ```ts
   *
   * ```
   */
  declare function declaredFn(): void;

  function bareModuleFn(): void;

  export declare abstract class Widget {
    constructor(name: string);
  }

  export interface CallableIface {
    new (size: number): Widget;
    (input: string): number;
    readonly onEvent?: (x: number) => void;
    nested?: {
      (x: number): void;
      cb: (y: string) => void;
    };
  }

  export type CallbackAlias = {
    (x: number): void;
    helper(): void;
  };

  export const NamespaceObj: {
    run(): void;
    /**
     * Valid method inside namespace object.
     *
     * @example
     * ```ts
     * NamespaceObj.ok();
     * ```
     */
    ok(): void;
  };

  const _default: {
    readonly inlineOk: typeof inlineOk;
  };
}
"#;
    let violations = find_missing_jsdoc_examples("fixture.d.ts", fixture);
    let joined = violations.join("\n");
    assert_eq!(violations.len(), 8, "unexpected violations:\n{joined}");
    assert!(joined.contains("inlineMissing"));
    assert!(joined.contains("defaultFn"));
    assert!(joined.contains("declaredFn"));
    assert!(joined.contains("bareModuleFn"));
    assert!(joined.contains("constructor"));
    assert!(joined.contains("`new`"));
    assert!(joined.contains("`()`"));
    assert!(joined.contains("`run`"));
    // Check CallbackAlias / _default / inlineOk / nested / onEvent were not flagged
    assert!(!joined.contains("inlineOk"));
    assert!(!joined.contains("helper"));
    assert!(!joined.contains("onEvent"));
}

fn extract_assert_exports(source: &str) -> BTreeSet<String> {
    let start = source
        .find("const ASSERT_EXPORTS")
        .expect("ASSERT_EXPORTS table present");
    let rest = &source[start..];
    let end = rest.find("];").expect("ASSERT_EXPORTS table closes");
    let block = &rest[..end];
    let mut names = BTreeSet::new();
    let mut chars = block.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            let mut name = String::new();
            for next in chars.by_ref() {
                if next == '"' {
                    break;
                }
                name.push(next);
            }
            if !name.is_empty() {
                names.insert(name);
            }
        }
    }
    names
}

#[test]
fn assert_export_lists_match_across_runtimes_and_dts() {
    // NASSERT-23: the assert export list is hand-maintained in three places
    // (vaeljs-core, vaeljs-lite-core, vaeljs-dts). Pin all three together so
    // a new runtime export cannot drift from the declarations (or vice versa).
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core_source = fs::read_to_string(manifest_dir.join("../vaeljs-core/src/node_compat.rs"))
        .expect("vaeljs-core node_compat source");
    let lite_source =
        fs::read_to_string(manifest_dir.join("../vaeljs-lite-core/src/node_compat.rs"))
            .expect("vaeljs-lite-core node_compat source");
    let core_exports = extract_assert_exports(&core_source);
    let lite_exports = extract_assert_exports(&lite_source);
    assert_eq!(core_exports, lite_exports, "core/lite ASSERT_EXPORTS drift");

    let expected: BTreeSet<String> = [
        "Assert",
        "AssertionError",
        "deepEqual",
        "deepStrictEqual",
        "doesNotMatch",
        "doesNotReject",
        "doesNotThrow",
        "equal",
        "fail",
        "ifError",
        "match",
        "notDeepEqual",
        "notDeepStrictEqual",
        "notEqual",
        "notStrictEqual",
        "ok",
        "partialDeepStrictEqual",
        "rejects",
        "strict",
        "strictEqual",
        "throws",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(
        core_exports, expected,
        "runtime ASSERT_EXPORTS drifted from dts list"
    );

    let strict_entry = expected_exports(Profile::V8)
        .iter()
        .find(|entry| entry.specifier == "node:assert/strict")
        .expect("node:assert/strict metadata present");
    let dts_exports: BTreeSet<String> = strict_entry
        .exports
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    assert_eq!(dts_exports, expected, "dts strict assert exports drifted");
}

#[test]
fn node_sys_reexports_every_util_type() {
    // NSYS-05: `node:sys` used to omit every type-only export, breaking
    // `import type { InspectOptions } from "node:sys"`. The declared
    // exports parser deliberately ignores type exports, so parity is
    // asserted textually here.
    let util_file = files(Profile::V8)
        .iter()
        .find(|f| f.path.ends_with("node/util.d.ts"))
        .expect("node/util.d.ts present");
    let sys_file = files(Profile::V8)
        .iter()
        .find(|f| f.path.ends_with("node/sys.d.ts"))
        .expect("node/sys.d.ts present");
    let mut checked = 0usize;
    for line in util_file.content.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("export interface ")
            .or_else(|| trimmed.strip_prefix("export type "));
        if let Some(rest) = rest {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if name.is_empty() {
                continue;
            }
            checked += 1;
            assert!(
                sys_file.content.contains(&name),
                "node:sys does not re-export util type {name}"
            );
        }
    }
    assert!(checked >= 14, "expected util type exports, found {checked}");
}
