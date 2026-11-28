//! Integration tests for `vael:os/dirs`, driven through `Runtime`.

use std::fs;

use vaeljs_core::Runtime;

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn exports_are_exact_cached_frozen_and_identity_shared() {
    run_js(
        r#"
import * as dirs from "vael:os/dirs";
import * as alias from "VAEL:os/dirs";

const registry = Vael.getBuiltInModule("vael:os/dirs");
if (dirs !== alias) throw new Error("os/dirs and VAEL:os/dirs namespaces differ");
if (alias !== (await import("vael:os/dirs"))) throw new Error("dynamic os/dirs namespace differs");
if (registry !== Vael.getBuiltInModule("vael:os/dirs")) throw new Error("registry not cached");
if (!Object.isFrozen(registry)) throw new Error("registry is not frozen");
if ("default" in dirs) throw new Error("vael:os/dirs must not have a default export");

const expected = [
    "cacheDir",
    "configDir",
    "dataDir",
    "desktopDir",
    "documentsDir",
    "downloadsDir",
    "homeDir",
    "localDataDir",
    "picturesDir",
    "runtimeDir",
    "specialFolder",
    "stateDir",
    "tempDir",
    "xdgDirs",
];
const exported = Object.keys(dirs).sort();
const registered = Object.keys(registry).sort();
if (JSON.stringify(exported) !== JSON.stringify(expected)) {
    throw new Error(`unexpected exports: ${JSON.stringify(exported)}`);
}
if (JSON.stringify(exported) !== JSON.stringify(registered)) {
    throw new Error("module exports and registry properties differ");
}
for (const name of expected) {
    if (typeof dirs[name] !== "function") throw new Error(`${name} is not a function`);
    if (dirs[name] !== registry[name]) throw new Error(`${name} identity mismatch`);
}

if (import.meta.resolve("vael:os/dirs") !== "vael:os/dirs") throw new Error("resolve failed");
if (import.meta.resolve("VAEL:os/dirs") !== "vael:os/dirs") throw new Error("case-fold failed");
if (Vael.getBuiltInModule("os/dirs") !== undefined) throw new Error("bare name accepted");

let bareRejected = false;
try {
    await import("os/dirs");
} catch (error) {
    bareRejected = error instanceof TypeError;
}
if (!bareRejected) throw new Error("bare os/dirs import was accepted");
"#,
    );
}

#[test]
fn directories_and_xdg_dirs_match_host_core() {
    let expected_temp = vaeljs_os_core::temp_dir().to_string_lossy().into_owned();
    let expected_home = vaeljs_os_core::home_dir().map(|p| p.to_string_lossy().into_owned());
    let expected_xdg = vaeljs_os_core::xdg_dirs();
    let expected_data_dirs: Vec<String> = expected_xdg
        .data_dirs
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let expected_config_dirs: Vec<String> = expected_xdg
        .config_dirs
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();

    let source = format!(
        r#"
import {{
    cacheDir, configDir, dataDir, desktopDir, documentsDir, downloadsDir,
    homeDir, localDataDir, picturesDir, runtimeDir, specialFolder, stateDir,
    tempDir, xdgDirs,
}} from "vael:os/dirs";

if (tempDir() !== {expected_temp}) throw new Error("tempDir mismatch");
if (homeDir() !== {expected_home}) throw new Error("homeDir mismatch");

for (const fn of [
    cacheDir, configDir, dataDir, desktopDir, documentsDir, downloadsDir,
    homeDir, localDataDir, picturesDir, runtimeDir, stateDir,
]) {{
    const val = fn();
    if (val !== null && typeof val !== "string") {{
        throw new Error(`unexpected return type: ${{typeof val}}`);
    }}
    let extraThrew = false;
    try {{
        fn("extra");
    }} catch (err) {{
        extraThrew = err instanceof TypeError;
    }}
    if (!extraThrew) throw new Error("zero-arg fn accepted extra arg");
}}

const xdg = xdgDirs();
if (!Object.isFrozen(xdg)) throw new Error("xdgDirs() must be frozen");
if (Object.getPrototypeOf(xdg) !== null) throw new Error("xdgDirs() must be null-prototype");
if (JSON.stringify(Object.keys(xdg).sort()) !== JSON.stringify([
    "cacheHome", "configDirs", "configHome", "dataDirs", "dataHome", "runtimeDir", "stateHome"
])) {{
    throw new Error(`unexpected xdg keys: ${{JSON.stringify(Object.keys(xdg).sort())}}`);
}}
if (!Object.isFrozen(xdg.dataDirs) || !Object.isFrozen(xdg.configDirs)) {{
    throw new Error("xdgDirs().dataDirs / configDirs must be frozen");
}}
if (JSON.stringify(xdg.dataDirs) !== JSON.stringify({expected_data_dirs})) {{
    throw new Error("dataDirs mismatch");
}}
if (JSON.stringify(xdg.configDirs) !== JSON.stringify({expected_config_dirs})) {{
    throw new Error("configDirs mismatch");
}}

if (specialFolder("Temp") !== tempDir()) throw new Error("specialFolder('Temp') mismatch");
if (specialFolder("temp") !== tempDir()) throw new Error("specialFolder('temp') mismatch");
if (specialFolder("UserProfile") !== homeDir()) throw new Error("specialFolder('UserProfile') mismatch");
if (specialFolder("application-data") !== configDir()) throw new Error("specialFolder('application-data') mismatch");

for (const bad of [123, null, undefined, {{}}, [], "UnknownFolder", ""]) {{
    let threw = false;
    try {{
        specialFolder(bad);
    }} catch (err) {{
        threw = err instanceof TypeError;
    }}
    if (!threw) throw new Error(`specialFolder(${{String(bad)}}) did not throw TypeError`);
}}
let arityThrew = false;
try {{
    specialFolder();
}} catch (err) {{
    arityThrew = err instanceof TypeError;
}}
if (!arityThrew) throw new Error("specialFolder() did not throw TypeError");
"#,
        expected_temp = serde_json::to_string(&expected_temp).unwrap(),
        expected_home = serde_json::to_string(&expected_home).unwrap(),
        expected_data_dirs = serde_json::to_string(&expected_data_dirs).unwrap(),
        expected_config_dirs = serde_json::to_string(&expected_config_dirs).unwrap(),
    );
    run_js(&source);
}
