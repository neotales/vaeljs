#![cfg(all(
    feature = "vael-ansi",
    feature = "vael-archive",
    feature = "vael-assert",
    feature = "vael-chars",
    feature = "vael-concurrency",
    feature = "vael-console",
    feature = "vael-crypto",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-dotenv",
    feature = "vael-env",
    feature = "vael-error",
    feature = "vael-exec",
    feature = "vael-fetch",
    feature = "vael-fmt",
    feature = "vael-freebsd",
    feature = "vael-fs",
    feature = "vael-html",
    feature = "vael-keepass",
    feature = "vael-linux",
    feature = "vael-os",
    feature = "vael-os-facades",
    feature = "vael-path",
    feature = "vael-resilience",
    feature = "vael-results",
    feature = "vael-slices",
    feature = "vael-ssh",
    feature = "vael-strings",
    feature = "vael-template",
    feature = "vael-test",
    feature = "vael-unix",
    feature = "vael-uuid",
    feature = "vael-win32",
    feature = "node-compat",
    feature = "node-ffi",
    feature = "node-sqlite"
))]

//! Live runtime CI drift test proving 1:1 parity between `vaeljs-dts` Lite
//! declarations (`Profile::Lite`) and the live QuickJS `Runtime::new()`
//! built-in globals and `vael:*` module exports.

use std::collections::BTreeSet;
use std::fs;

use vaeljs_dts::{
    Profile, expected_exports, globals_dts, module_dts, parse_declared_exports, render_bundle,
};
use vaeljs_lite_core::Runtime;

#[derive(Debug)]
struct ObservedModule {
    specifier: String,
    has_default: bool,
    ns_keys: Vec<String>,
    reg_type: String,
    reg_keys: Vec<String>,
}

#[derive(Debug)]
struct ObservedNodeModule {
    specifier: String,
    has_default: bool,
    ns_keys: Vec<String>,
}

#[derive(Debug)]
struct ObservedRuntime {
    engine: String,
    console_keys: Vec<String>,
    list: Vec<String>,
    modules: Vec<ObservedModule>,
    node_modules: Vec<ObservedNodeModule>,
}

fn parse_csv(text: &str) -> Vec<String> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split(',').map(str::to_string).collect()
    }
}

fn parse_report(text: &str) -> ObservedRuntime {
    let mut engine = None;
    let mut console_keys = None;
    let mut list = None;
    let mut modules = Vec::new();
    let mut node_modules = Vec::new();

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("ENGINE\t") {
            engine = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("CONSOLE\t") {
            console_keys = Some(parse_csv(rest));
        } else if let Some(rest) = line.strip_prefix("LIST\t") {
            list = Some(parse_csv(rest));
        } else if let Some(rest) = line.strip_prefix("MODULE\t") {
            let parts: Vec<&str> = rest.split('\t').collect();
            assert_eq!(parts.len(), 5, "unexpected MODULE line: {line:?}");
            let has_default = match parts[1] {
                "true" => true,
                "false" => false,
                other => panic!("unexpected has_default value: {other:?}"),
            };
            modules.push(ObservedModule {
                specifier: parts[0].to_string(),
                has_default,
                ns_keys: parse_csv(parts[2]),
                reg_type: parts[3].to_string(),
                reg_keys: parse_csv(parts[4]),
            });
        } else if let Some(rest) = line.strip_prefix("NODE\t") {
            let parts: Vec<&str> = rest.split('\t').collect();
            assert_eq!(parts.len(), 3, "unexpected NODE line: {line:?}");
            let has_default = match parts[1] {
                "true" => true,
                "false" => false,
                other => panic!("unexpected has_default value: {other:?}"),
            };
            node_modules.push(ObservedNodeModule {
                specifier: parts[0].to_string(),
                has_default,
                ns_keys: parse_csv(parts[2]),
            });
        } else {
            panic!("unexpected report line: {line:?}");
        }
    }

    ObservedRuntime {
        engine: engine.expect("ENGINE line"),
        console_keys: console_keys.expect("CONSOLE line"),
        list: list.expect("LIST line"),
        modules,
        node_modules,
    }
}

#[test]
fn lite_runtime_exports_match_vaeljs_dts_one_to_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let report_path = dir.path().join("lite-drift.tsv");
    let report_path_str = report_path.to_str().expect("UTF-8 path");
    let escaped_path = report_path_str.replace('\\', "\\\\").replace('"', "\\\"");

    let js = format!(
        r#"
import process from "node:process";
const {{ writeTextFileSync: writeTextFile }} = Vael.getBuiltInModule("vael:fs");
const list = Vael.getBuiltInModulesList();
const lines = [
    `ENGINE\t${{Vael.engine}}`,
    `CONSOLE\t${{Object.keys(globalThis.console).sort().join(",")}}`,
    `LIST\t${{Array.from(list).join(",")}}`,
];

for (const name of Object.keys(globalThis.console)) {{
    if (typeof globalThis.console[name] !== "function") {{
        throw new Error(`console.${{name}} is not a function`);
    }}
}}

for (const specifier of list.filter((s) => s.startsWith("vael:"))) {{
    const reg = Vael.getBuiltInModule(specifier);
    if (reg === undefined) {{
        throw new Error(`Vael.getBuiltInModule(${{specifier}}) returned undefined`);
    }}
    const ns = await import(specifier);
    const nsKeys = Object.keys(ns).sort();
    const hasDefault = Object.prototype.hasOwnProperty.call(ns, "default");
    const regKeys = Object.keys(reg).sort();

    // Verify identity between registry object and ESM namespace exports.
    for (const key of nsKeys) {{
        if (key === "default") {{
            if (specifier === "vael:assert") {{
                if (ns.default !== reg) throw new Error(`${{specifier}} default != reg`);
            }} else if (specifier === "vael:console") {{
                if (ns.default !== reg) throw new Error(`${{specifier}} default != reg`);
            }} else if (specifier === "vael:template") {{
                if (ns.default !== reg) throw new Error(`${{specifier}} default != reg`);
            }} else if (specifier === "vael:test") {{
                if (ns.default !== reg.test) throw new Error(`${{specifier}} default != reg.test`);
            }} else if (specifier === "vael:uuid/v4") {{
                if (ns.default !== reg.v4) throw new Error(`${{specifier}} default != reg.v4`);
            }} else if (specifier === "vael:uuid/v7") {{
                if (ns.default !== reg.v7) throw new Error(`${{specifier}} default != reg.v7`);
            }}
        }} else if (specifier === "vael:assert" && key === "assert") {{
            if (ns.assert !== reg) throw new Error("vael:assert.assert != reg");
        }} else if (ns[key] !== reg[key]) {{
            // Fresh-RegExp getters such as vael:path.SEPARATOR_PATTERN return a
            // new RegExp on every read. The ESM binding snapshots one instance
            // (wrapped so lastIndex mutation cannot leak); the registry getter
            // does not. Identity differs; source and flags must not.
            // Ordinary RegExp exports still require identity. This fallback
            // applies only when the registry property is an accessor that
            // returns a fresh RegExp on every read, and only for the known
            // vael:path.SEPARATOR_PATTERN export.
            const live = ns[key];
            const registered = reg[key];
            const desc = Object.getOwnPropertyDescriptor(reg, key);
            const isFreshRegExpGetter = typeof desc?.get === "function" && reg[key] instanceof RegExp && reg[key] !== reg[key];
            const sameFreshRegExp = live instanceof RegExp
                && registered instanceof RegExp
                && live.source === registered.source
                && live.flags === registered.flags
                && isFreshRegExpGetter
                && specifier === "vael:path"
                && key === "SEPARATOR_PATTERN";
            if (!sameFreshRegExp) {{
                throw new Error(`${{specifier}}.${{key}} differs between namespace and registry`);
            }}
        }}
    }}

    lines.push(
        `MODULE\t${{specifier}}\t${{hasDefault}}\t${{nsKeys.join(",")}}\t${{typeof reg}}\t${{regKeys.join(",")}}`
    );
}}

const nodeList = [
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
    ...(process.features.quic ? ["node:quic"] : []),
    ...(process.getBuiltinModule("node:ffi") ? ["node:ffi"] : []),
    "node:repl",
    "node:worker_threads",
    "node:zlib",
];
for (const specifier of nodeList) {{
    const ns = await import(specifier);
    const reg = Vael.getBuiltInModule(specifier);
    if (reg === undefined || reg !== ns.default || reg !== process.getBuiltinModule(specifier)) {{
        throw new Error(`Node registry identity mismatch for ${{specifier}}`);
    }}
    const nsKeys = Object.keys(ns).sort();
    const hasDefault = Object.prototype.hasOwnProperty.call(ns, "default");
    lines.push(`NODE\t${{specifier}}\t${{hasDefault}}\t${{nsKeys.join(",")}}`);
}}

writeTextFile("{escaped_path}", lines.join("\n"));
"#
    );

    let mut runtime = Runtime::new().expect("boot QuickJS Runtime");
    runtime
        .run_source("lite-drift.js", &js)
        .expect("run lite-drift.js");

    let raw = fs::read_to_string(&report_path).expect("read lite-drift.tsv");
    let observed = parse_report(&raw);

    // 1. Vael.engine & console parity against Profile::Lite globals.d.ts.
    assert_eq!(observed.engine, Profile::Lite.engine());
    let globals = globals_dts(Profile::Lite);
    assert!(globals.contains(&format!("readonly engine: \"{}\";", Profile::Lite.engine())));

    assert_eq!(
        observed.console_keys,
        vec!["debug", "error", "info", "log", "warn"],
        "QuickJS console keys drifted from Profile::Lite"
    );
    for method in ["log(", "debug(", "info(", "warn(", "error("] {
        assert!(
            globals.contains(method),
            "Lite globals.d.ts must declare console.{method}"
        );
    }

    // 2. Compare Vael.getBuiltInModulesList() against vael:* expected_exports and parse_declared_exports.
    let expected = expected_exports(Profile::Lite);
    let bundle = render_bundle(Profile::Lite);
    let declared = parse_declared_exports(&bundle);
    let v8_expected = expected_exports(Profile::V8);
    let v8_bundle = render_bundle(Profile::V8);
    let v8_declared = parse_declared_exports(&v8_bundle);

    let expected_specs: Vec<&str> = expected.iter().map(|m| m.specifier).collect();
    let expected_vael_all_modules: Vec<_> = expected
        .iter()
        .zip(declared.iter())
        .filter(|(exp, _)| exp.specifier.starts_with("vael:"))
        .collect();
    let optional_otel = cfg!(all(feature = "vael-otel", not(target_arch = "wasm32")));
    let expected_vael: Vec<_> = expected_vael_all_modules
        .iter()
        .copied()
        .filter(|(exp, _)| exp.specifier != "vael:otel" || optional_otel)
        .collect();
    let expected_node: Vec<_> = expected
        .iter()
        .zip(declared.iter())
        .filter(|(exp, _)| exp.specifier.starts_with("node:"))
        .collect();
    let expected_vael_specs: Vec<&str> = expected_vael.iter().map(|(m, _)| m.specifier).collect();
    let declared_specs: Vec<&str> = declared.iter().map(|m| m.specifier.as_str()).collect();
    let observed_specs: Vec<&str> = observed.list.iter().map(String::as_str).collect();
    let observed_lite_specs: Vec<&str> = observed_specs
        .iter()
        .copied()
        .filter(|s| s.starts_with("vael:"))
        .filter(|s| !(cfg!(feature = "vael-db") && (*s == "vael:db" || *s == "vael:db/migrate")))
        .collect();
    if cfg!(feature = "vael-db") {
        assert!(observed_specs.contains(&"vael:db"));
        assert!(observed_specs.contains(&"vael:db/migrate"));
    }

    assert_eq!(
        observed_lite_specs, expected_vael_specs,
        "Vael.getBuiltInModulesList() drifted from vaeljs_dts vael:* expected_exports(Profile::Lite)"
    );
    assert_eq!(
        declared_specs, expected_specs,
        "parse_declared_exports(render_bundle(Profile::Lite)) drifted from expected_exports"
    );

    for spec in observed_lite_specs.iter().copied().chain(
        observed_specs
            .iter()
            .copied()
            .filter(|s| s.starts_with("node:")),
    ) {
        assert!(
            globals.contains(&format!("\"{spec}\":")),
            "Lite globals.d.ts VaelBuiltInModuleMap missing `{spec}`"
        );
    }
    assert_eq!(
        observed_specs
            .iter()
            .copied()
            .filter(|s| s.starts_with("node:"))
            .collect::<BTreeSet<_>>(),
        expected_node.iter().map(|(exp, _)| exp.specifier).collect(),
        "Lite Node registry specifiers drifted from declarations"
    );

    // 3. Per-module 1:1 export parity across live ESM namespace, registry,
    //    expected_exports, bundle parse_declared_exports, and standalone module_dts.
    let expected_vael_all: Vec<_> = observed
        .modules
        .iter()
        .map(|live| {
            if cfg!(feature = "vael-db")
                && (live.specifier == "vael:db" || live.specifier == "vael:db/migrate")
            {
                let exp = v8_expected
                    .iter()
                    .find(|m| m.specifier == live.specifier)
                    .unwrap_or_else(|| panic!("missing {} in V8 expected_exports", live.specifier));
                let decl = v8_declared
                    .iter()
                    .find(|m| m.specifier == live.specifier)
                    .unwrap_or_else(|| panic!("missing {} in V8 declared_exports", live.specifier));
                (Profile::V8, exp, decl)
            } else {
                let (exp, decl) = expected_vael
                    .iter()
                    .find(|(m, _)| m.specifier == live.specifier)
                    .unwrap_or_else(|| {
                        panic!("missing {} in Lite expected_exports", live.specifier)
                    });
                (Profile::Lite, *exp, *decl)
            }
        })
        .collect();
    assert_eq!(
        observed
            .modules
            .iter()
            .filter(|m| !(cfg!(feature = "vael-db")
                && (m.specifier == "vael:db" || m.specifier == "vael:db/migrate")))
            .count(),
        expected_vael.len()
    );
    for (live, (profile, exp, decl)) in observed.modules.iter().zip(expected_vael_all.iter()) {
        assert_eq!(live.specifier, exp.specifier);
        assert_eq!(decl.specifier, exp.specifier);

        assert_eq!(
            live.has_default, exp.has_default,
            "{}: live default export ({}) != expected_exports ({})",
            live.specifier, live.has_default, exp.has_default
        );
        assert_eq!(
            decl.has_default, exp.has_default,
            "{}: declared default export ({}) != expected_exports ({})",
            live.specifier, decl.has_default, exp.has_default
        );

        let live_keys: Vec<&str> = live.ns_keys.iter().map(String::as_str).collect();
        let exp_keys = exp.runtime_keys();
        let decl_keys = decl.runtime_keys();

        assert_eq!(
            live_keys, exp_keys,
            "{}: live Object.keys(ns) drifted from vaeljs_dts::expected_exports(Profile::Lite)",
            live.specifier
        );
        assert_eq!(
            live_keys, decl_keys,
            "{}: live Object.keys(ns) drifted from vaeljs_dts::parse_declared_exports",
            live.specifier
        );

        let standalone_src = module_dts(*profile, exp.specifier)
            .unwrap_or_else(|| panic!("missing module_dts for {}", exp.specifier));
        let standalone_parsed = parse_declared_exports(standalone_src);
        assert_eq!(standalone_parsed.len(), 1);
        assert_eq!(
            standalone_parsed[0].runtime_keys(),
            live_keys,
            "{}: standalone module_dts runtime keys drifted",
            live.specifier
        );
        assert_eq!(standalone_parsed[0].has_default, live.has_default);

        // Check Vael.getBuiltInModule(specifier) shape matches declared VaelBuiltInModuleMap semantics.
        if live.specifier == "vael:assert" {
            assert_eq!(live.reg_type, "function");
            let reg_set: BTreeSet<&str> = live.reg_keys.iter().map(String::as_str).collect();
            for name in exp.exports {
                if *name != "assert" {
                    assert!(
                        reg_set.contains(name),
                        "vael:assert registry function missing property `{name}`"
                    );
                }
            }
        } else if live.specifier == "vael:console" {
            assert_eq!(live.reg_type, "object");
            let reg_set: BTreeSet<&str> = live.reg_keys.iter().map(String::as_str).collect();
            for name in exp.exports {
                assert!(
                    reg_set.contains(name),
                    "vael:console registry object missing method `{name}`"
                );
            }
        } else if live.specifier == "vael:uuid/v4" || live.specifier == "vael:uuid/v7" {
            assert_eq!(live.reg_type, "object", "{}", live.specifier);
            assert_eq!(
                live.reg_keys.iter().map(String::as_str).collect::<Vec<_>>(),
                exp_keys,
                "{}: Vael.getBuiltInModule keys drifted",
                live.specifier
            );
        } else {
            assert_eq!(live.reg_type, "object", "{}", live.specifier);
            let mut exp_named = exp.exports.to_vec();
            exp_named.sort_unstable();
            assert_eq!(
                live.reg_keys.iter().map(String::as_str).collect::<Vec<_>>(),
                exp_named,
                "{}: Vael.getBuiltInModule keys drifted",
                live.specifier
            );
        }
    }

    assert_eq!(observed.node_modules.len(), expected_node.len());
    for (live, (exp, decl)) in observed.node_modules.iter().zip(expected_node.iter()) {
        assert_eq!(live.specifier, exp.specifier);
        assert_eq!(decl.specifier, exp.specifier);
        assert_eq!(live.has_default, exp.has_default, "{}", live.specifier);
        assert_eq!(decl.has_default, exp.has_default, "{}", live.specifier);

        let live_keys: Vec<&str> = live.ns_keys.iter().map(String::as_str).collect();
        assert_eq!(
            live_keys,
            exp.runtime_keys(),
            "{}: live node:* Object.keys(ns) drifted from vaeljs_dts::expected_exports(Profile::Lite)",
            live.specifier
        );
        assert_eq!(
            live_keys,
            decl.runtime_keys(),
            "{}: live node:* Object.keys(ns) drifted from vaeljs_dts::parse_declared_exports",
            live.specifier
        );

        let standalone_src = module_dts(Profile::Lite, exp.specifier)
            .unwrap_or_else(|| panic!("missing module_dts for {}", exp.specifier));
        let standalone_parsed = parse_declared_exports(standalone_src);
        assert_eq!(standalone_parsed.len(), 1);
        assert_eq!(standalone_parsed[0].runtime_keys(), live_keys);
        assert_eq!(standalone_parsed[0].has_default, live.has_default);
    }
}
