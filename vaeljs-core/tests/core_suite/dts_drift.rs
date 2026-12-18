//! Live runtime CI drift test proving 1:1 parity between `vaeljs-dts` V8
//! declarations (`Profile::V8`) and the live V8 `Runtime::new()` built-in
//! globals and `vael:*` module exports.

use std::collections::BTreeSet;
use std::fs;

use serde_json::Value;
use vaeljs_core::Runtime;
use vaeljs_dts::{
    Profile, expected_exports, globals_dts, module_dts, parse_declared_exports, render_bundle,
};

#[derive(Debug)]
struct ObservedModule {
    specifier: String,
    ns_keys: Vec<String>,
    has_default: bool,
    reg_type: String,
    reg_keys: Vec<String>,
}

#[derive(Debug)]
struct ObservedNodeModule {
    specifier: String,
    ns_keys: Vec<String>,
    has_default: bool,
}

#[derive(Debug)]
struct ObservedRuntime {
    engine: String,
    console_keys: Vec<String>,
    console_methods: Vec<String>,
    list: Vec<String>,
    modules: Vec<ObservedModule>,
    node_modules: Vec<ObservedNodeModule>,
}

fn parse_observed(json_text: &str) -> ObservedRuntime {
    let root: Value = serde_json::from_str(json_text).expect("valid runtime JSON report");
    let engine = root["engine"].as_str().expect("engine string").to_string();
    let console_keys = root["consoleKeys"]
        .as_array()
        .expect("consoleKeys array")
        .iter()
        .map(|v| v.as_str().expect("console key string").to_string())
        .collect();
    let console_methods = root["consoleMethods"]
        .as_array()
        .expect("consoleMethods array")
        .iter()
        .map(|v| v.as_str().expect("console method string").to_string())
        .collect();
    let list = root["list"]
        .as_array()
        .expect("list array")
        .iter()
        .map(|v| v.as_str().expect("specifier string").to_string())
        .collect();
    let modules = root["modules"]
        .as_array()
        .expect("modules array")
        .iter()
        .map(|m| ObservedModule {
            specifier: m["specifier"].as_str().expect("specifier").to_string(),
            ns_keys: m["nsKeys"]
                .as_array()
                .expect("nsKeys")
                .iter()
                .map(|v| v.as_str().expect("key").to_string())
                .collect(),
            has_default: m["hasDefault"].as_bool().expect("hasDefault"),
            reg_type: m["regType"].as_str().expect("regType").to_string(),
            reg_keys: m["regKeys"]
                .as_array()
                .expect("regKeys")
                .iter()
                .map(|v| v.as_str().expect("reg key").to_string())
                .collect(),
        })
        .collect();

    let node_modules = root["nodeModules"]
        .as_array()
        .expect("nodeModules array")
        .iter()
        .map(|m| ObservedNodeModule {
            specifier: m["specifier"].as_str().expect("specifier").to_string(),
            ns_keys: m["nsKeys"]
                .as_array()
                .expect("nsKeys")
                .iter()
                .map(|v| v.as_str().expect("key").to_string())
                .collect(),
            has_default: m["hasDefault"].as_bool().expect("hasDefault"),
        })
        .collect();

    ObservedRuntime {
        engine,
        console_keys,
        console_methods,
        list,
        modules,
        node_modules,
    }
}

#[test]
fn v8_runtime_exports_match_vaeljs_dts_one_to_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let report_path = dir.path().join("v8-drift.json");
    let entry_path = dir.path().join("inspect.js");

    let js = format!(
        r#"
import {{ writeTextFileSync as writeTextFile }} from "vael:fs";
import processForDrift from "node:process";

const reportPath = {report_path};
const list = Vael.getBuiltInModulesList();
const modules = [];

for (const specifier of list.filter((s) => s.startsWith("vael:"))) {{
    const reg = Vael.getBuiltInModule(specifier);
    if (reg === undefined) {{
        throw new Error(`Vael.getBuiltInModule(${{specifier}}) returned undefined`);
    }}
    const ns = await import(specifier);
    const nsKeys = Object.keys(ns).sort();
    const hasDefault = Object.prototype.hasOwnProperty.call(ns, "default");
    const regKeys = Object.keys(reg).sort();
    modules.push({{
        specifier,
        nsKeys,
        hasDefault,
        regType: typeof reg,
        regKeys,
    }});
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
    ...(processForDrift.getBuiltinModule("node:sqlite") ? ["node:sqlite"] : []),
    "node:sea",
    ...(processForDrift.features.quic ? ["node:quic"] : []),
    ...(processForDrift.getBuiltinModule("node:ffi") ? ["node:ffi"] : []),
    "node:repl",
    "node:worker_threads",
    "node:zlib",
];
const nodeModules = [];
for (const specifier of nodeList) {{
    const ns = await import(specifier);
    const reg = Vael.getBuiltInModule(specifier);
    if (reg === undefined || reg !== ns.default || reg !== processForDrift.getBuiltinModule(specifier)) {{
        throw new Error(`Node registry identity mismatch for ${{specifier}}`);
    }}
    const nsKeys = Object.keys(ns).sort();
    const hasDefault = Object.prototype.hasOwnProperty.call(ns, "default");
    nodeModules.push({{ specifier, nsKeys, hasDefault }});
}}

const documentedConsoleMethods = ["log", "debug", "info", "warn", "error"];
const consoleMethods = documentedConsoleMethods.filter(
    (name) => typeof globalThis.console[name] === "function"
);

const report = {{
    engine: Vael.engine,
    consoleKeys: Object.keys(globalThis.console).sort(),
    consoleMethods,
    list: Array.from(list),
    modules,
    nodeModules,
}};

writeTextFile(reportPath, JSON.stringify(report));
"#,
        report_path = serde_json::to_string(report_path.to_str().expect("UTF-8 path"))
            .expect("serialize path"),
    );

    fs::write(&entry_path, js).expect("write inspect.js");
    let mut runtime = Runtime::new().expect("boot V8 Runtime");
    runtime.run_file(&entry_path).expect("run inspect.js");

    let raw = fs::read_to_string(&report_path).expect("read v8-drift.json");
    let observed = parse_observed(&raw);

    // 1. Vael.engine & console parity against Profile::V8 globals.d.ts.
    assert_eq!(observed.engine, Profile::V8.engine());
    let globals = globals_dts(Profile::V8);
    assert!(globals.contains(&format!("readonly engine: \"{}\";", Profile::V8.engine())));

    let expected_console = ["log", "debug", "info", "warn", "error"];
    assert_eq!(observed.console_methods, expected_console);
    for method in expected_console {
        assert!(
            observed.console_keys.iter().any(|k| k == method),
            "V8 globalThis.console missing own key `{method}` in {:?}",
            observed.console_keys
        );
        assert!(
            globals.contains(&format!("{method}(")),
            "V8 globals.d.ts missing console.{method}"
        );
    }

    // 2. Compare Vael.getBuiltInModulesList() against vael:* expected_exports and parse_declared_exports.
    let expected = expected_exports(Profile::V8);
    let bundle = render_bundle(Profile::V8);
    let declared = parse_declared_exports(&bundle);

    let vael_enabled = |spec: &str| {
        if vaeljs_dts::OPTIONAL_NATIVE_VAEL_MODULES.contains(&spec) {
            spec == "vael:otel" && cfg!(all(feature = "vael-otel", not(target_arch = "wasm32")))
        } else if vaeljs_dts::OPTIONAL_V8_VAEL_MODULES.contains(&spec) {
            (spec == "vael:redis" && cfg!(feature = "vael-redis"))
                || (spec == "vael:nats" && cfg!(feature = "vael-nats"))
                || (spec == "vael:amqp" && cfg!(feature = "vael-amqp"))
        } else {
            true
        }
    };
    let expected_specs: Vec<&str> = expected.iter().map(|m| m.specifier).collect();
    let expected_vael: Vec<_> = expected
        .iter()
        .zip(declared.iter())
        .filter(|(exp, _)| exp.specifier.starts_with("vael:") && vael_enabled(exp.specifier))
        .collect();
    let expected_node: Vec<_> = expected
        .iter()
        .zip(declared.iter())
        .filter(|(exp, _)| {
            exp.specifier.starts_with("node:")
                && (exp.specifier != "node:sqlite" || cfg!(feature = "node-sqlite"))
                && (exp.specifier != "node:ffi"
                    || cfg!(all(feature = "node-ffi", not(target_arch = "wasm32"))))
        })
        .collect();
    let expected_vael_specs: Vec<&str> = expected_vael.iter().map(|(m, _)| m.specifier).collect();
    let declared_specs: Vec<&str> = declared.iter().map(|m| m.specifier.as_str()).collect();
    let observed_specs: Vec<&str> = observed.list.iter().map(String::as_str).collect();
    let observed_vael_specs: Vec<_> = observed_specs
        .iter()
        .copied()
        .filter(|s| s.starts_with("vael:"))
        .collect();

    assert_eq!(
        observed_vael_specs, expected_vael_specs,
        "Vael.getBuiltInModulesList() drifted from vaeljs_dts vael:* expected_exports(Profile::V8)"
    );
    assert_eq!(
        declared_specs, expected_specs,
        "parse_declared_exports(render_bundle(Profile::V8)) drifted from expected_exports"
    );

    for spec in &observed_specs {
        assert!(
            globals.contains(&format!("\"{spec}\":")),
            "V8 globals.d.ts VaelBuiltInModuleMap missing `{spec}`"
        );
    }
    assert_eq!(
        observed_specs
            .iter()
            .copied()
            .filter(|s| s.starts_with("node:"))
            .collect::<BTreeSet<_>>(),
        expected_node.iter().map(|(exp, _)| exp.specifier).collect(),
        "V8 Node registry specifiers drifted from declarations"
    );

    // 3. Per-module 1:1 export parity across live ESM namespace, expected_exports,
    //    bundle parse_declared_exports, and standalone module_dts.
    assert_eq!(observed.modules.len(), expected_vael.len());
    for (live, (exp, decl)) in observed.modules.iter().zip(expected_vael.iter()) {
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
            "{}: live Object.keys(ns) drifted from vaeljs_dts::expected_exports(Profile::V8)",
            live.specifier
        );
        assert_eq!(
            live_keys, decl_keys,
            "{}: live Object.keys(ns) drifted from vaeljs_dts::parse_declared_exports",
            live.specifier
        );

        // Standalone module_dts must also parse identically.
        let standalone_src = module_dts(Profile::V8, exp.specifier)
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
            "{}: live node:* Object.keys(ns) drifted from vaeljs_dts::expected_exports(Profile::V8)",
            live.specifier
        );
        assert_eq!(
            live_keys,
            decl.runtime_keys(),
            "{}: live node:* Object.keys(ns) drifted from vaeljs_dts::parse_declared_exports",
            live.specifier
        );

        let standalone_src = module_dts(Profile::V8, exp.specifier)
            .unwrap_or_else(|| panic!("missing module_dts for {}", exp.specifier));
        let standalone_parsed = parse_declared_exports(standalone_src);
        assert_eq!(standalone_parsed.len(), 1);
        assert_eq!(standalone_parsed[0].runtime_keys(), live_keys);
        assert_eq!(standalone_parsed[0].has_default, live.has_default);
    }
}

#[test]
fn net_tls_declared_members_exist_at_runtime() {
    // NNET-22/NTLS-15: class members declared in the .d.ts files must exist
    // at runtime (the export-level drift checks above only compare module
    // keys). This pins the members added by the 6A-1 batch.
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "net-tls-members.mjs",
            r#"
            import net from "node:net";
            import tls from "node:tls";
            function need(cond, label) {
                if (!cond) throw new Error(`missing or wrong: ${label}`);
            }
            for (const name of ["resetAndDestroy", "destroySoon", "address", "setKeepAlive", "setNoDelay", "connect"]) {
                need(typeof net.Socket.prototype[name] === "function", `net.Socket.${name}`);
            }
            need(typeof net.Socket.prototype[Symbol.asyncDispose] === "function", "net.Socket[Symbol.asyncDispose]");
            need(typeof new net.Socket().bufferSize === "number", "net.Socket.bufferSize");
            need(new net.Server().connections === undefined, "net.Server.connections must stay undefined");
            need(typeof net.Server.prototype[Symbol.asyncDispose] === "function", "net.Server[Symbol.asyncDispose]");
            need(typeof net.Server.prototype.closeAllConnections === "function", "net.Server.closeAllConnections");
            for (const name of ["getCipher", "getSession", "isSessionReused", "renegotiate", "setMaxSendFragment", "getCertificate", "getEphemeralKeyInfo", "getSharedSigalgs", "setServername", "disableRenegotiation", "exportKeyingMaterial", "setNoDelay", "setKeepAlive", "destroySoon", "resetAndDestroy"]) {
                need(typeof tls.TLSSocket.prototype[name] === "function", `tls.TLSSocket.${name}`);
            }
            for (const name of ["addContext", "setSecureContext", "getTicketKeys", "setTicketKeys", "getConnections", "closeAllConnections"]) {
                need(typeof tls.Server.prototype[name] === "function", `tls.Server.${name}`);
            }
            need(typeof tls.Server.prototype[Symbol.asyncDispose] === "function", "tls.Server[Symbol.asyncDispose]");
            need(Array.isArray(tls.rootCertificates) && tls.rootCertificates.length > 50, "tls.rootCertificates real roots");
            need(tls.rootCertificates[0].startsWith("-----BEGIN CERTIFICATE-----"), "tls.rootCertificates PEM shape");
            "#,
        )
        .expect("net/tls declared members must exist at runtime");
}
