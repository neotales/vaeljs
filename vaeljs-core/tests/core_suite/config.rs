//! `vael:config` inventory and runtime-isolation tests for the V8 engine:
//! a worker's isolated environment store is authoritative for config
//! loads (the host process environment is never consulted), and the
//! `vael:config/keepass` specifier is registered only when the KeePass
//! provider feature is compiled in for a native target.

use std::fs;

use vaeljs_core::Runtime;

fn run(source: &str) -> Result<(), vaeljs_core::Error> {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file)
}

#[test]
fn config_inventory_matches_feature_gating() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:config")) throw new Error("vael:config missing from list: " + JSON.stringify(list));
const registry = Vael.getBuiltInModule("vael:config");
if (registry === undefined || typeof registry.buildConfig !== "function") throw new Error("vael:config registry incomplete");
if (typeof registry.ConfigBuilder !== "function" || typeof registry.createBuilder !== "function") {
    throw new Error("ConfigBuilder/createBuilder missing from vael:config");
}
for (const spec of ["vael:config/json", "vael:config/jsonc", "vael:config/toml", "vael:config/yaml", "vael:config/dotenv", "vael:config/env", "vael:config/map"]) {
    if (!list.includes(spec)) throw new Error(spec + " missing from list: " + JSON.stringify(list));
    if (Vael.getBuiltInModule(spec) === undefined) throw new Error(spec + " registry missing");
}
if (Vael.getBuiltInModule("vael:config/json").jsonFile !== registry.jsonFile) throw new Error("vael:config/json identity mismatch");
if (Vael.getBuiltInModule("vael:config/map").map !== registry.map) throw new Error("vael:config/map identity mismatch");
if (Vael.getBuiltInModule("vael:config/env").env !== registry.env) throw new Error("vael:config/env identity mismatch");
"#)
    .expect("config inventory");
    if cfg!(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    )) {
        run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:config/keepass")) throw new Error("vael:config/keepass missing from list");
"#)
        .expect("config/keepass inventory (enabled)");
    } else {
        run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:config/keepass")) throw new Error("vael:config/keepass must not be registered without config-keepass");
"#)
        .expect("config/keepass inventory (disabled)");
    }
}

#[test]
#[cfg(all(feature = "vael-config", feature = "node-compat"))]
fn worker_config_env_is_isolated_from_host_process() {
    run(r#"
import { Worker } from "node:worker_threads";
const source = `
    import { parentPort } from "node:worker_threads";
    import { buildConfigSync, env } from "vael:config";
    const cfg = buildConfigSync({ sources: [env({ name: "env" })] });
    parentPort.postMessage({
        iso: cfg.has("VAEL_CFG_ISO_ONLY") ? cfg.get("VAEL_CFG_ISO_ONLY") : undefined,
        hasPath: cfg.has("PATH"),
    });
`;
const worker = new Worker(source, { eval: true, env: { VAEL_CFG_ISO_ONLY: "yes" } });
const value = await new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
await new Promise((resolve) => worker.once("exit", resolve));
if (value.iso !== "yes" || value.hasPath !== false) {
    throw new Error("worker config env isolation failed: " + JSON.stringify(value));
}
"#)
    .expect("worker config env isolation");
}
