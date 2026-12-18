//! Feature-surface tests for the QuickJS shared modules.
//!
//! The default feature set includes `vael-chars` and `vael-strings`. The
//! `--no-default-features` matrix run must show an empty registry/list and
//! unimportable specifiers. The shared text globals do not register a module.

use vaeljs_lite_core::Runtime;

#[cfg(not(target_arch = "wasm32"))]
use vaeljs_lite_core::RuntimeOptions;

#[cfg(not(all(feature = "vael-stdio", not(target_arch = "wasm32"))))]
#[test]
fn stdio_absent_when_disabled() {
    run(r#"
        if (Vael.getBuiltInModulesList().includes("vael:stdio")) throw new Error("listed");
        if (Vael.getBuiltInModule("vael:stdio") !== undefined) throw new Error("registered");
        for (const spec of ["vael:stdio", "VAEL:stdio"]) {
            let loaded = false;
            try { await import(spec); loaded = true; } catch {}
            if (loaded) throw new Error("importable");
        }
        "#)
    .unwrap();
}

fn run(source: &str) -> Result<(), vaeljs_lite_core::Error> {
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_source("memory.js", source)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_web_platform_probe(options: RuntimeOptions, check: &str) {
    let probe = include_str!("../../../tests/js/shared/native_web_platform.mjs");
    let mut runtime = Runtime::with_options(options).unwrap();
    runtime
        .run_source("native-web-platform.mjs", &format!("{probe}\n{check}"))
        .unwrap();
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(all(feature = "node-compat", feature = "vael-crypto"))
))]
#[test]
fn native_web_platform_without_node_obeys_compile_time_crypto_availability() {
    let check = if cfg!(any(feature = "vael-crypto", feature = "node-compat")) {
        "testTextEncoding(); testUrlAndSearchParams(); await testWebCrypto();"
    } else {
        r#"testTextEncoding(); testUrlAndSearchParams();
        for (const name of ["crypto", "Crypto", "CryptoKey", "SubtleCrypto"]) {
            if (name in globalThis) throw new Error(`${name} present in a text-only build`);
        }"#
    };
    run_web_platform_probe(RuntimeOptions::new().with_node_compat(false), check);
}

#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "node-compat",
    feature = "vael-crypto"
))]
#[test]
fn native_web_platform_without_node() {
    run_web_platform_probe(
        RuntimeOptions::new()
            .with_node_compat(false)
            .with_node_globals(false),
        "await run('N');",
    );
}

#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "node-compat",
    feature = "vael-crypto"
))]
#[test]
fn native_web_platform_with_node_modules_only() {
    run_web_platform_probe(
        RuntimeOptions::new()
            .with_node_compat(true)
            .with_node_globals(false),
        "await run('C');",
    );
}

#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "node-compat",
    feature = "vael-crypto"
))]
#[test]
fn native_web_platform_with_node_globals() {
    run_web_platform_probe(
        RuntimeOptions::new()
            .with_node_compat(true)
            .with_node_globals(true),
        "await run('G');",
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_web_platform_text_decode_byte_limit() {
    run_web_platform_probe(
        RuntimeOptions::new().with_node_compat(false),
        "await testTextDecodeByteLimit();",
    );
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-compat"))]
#[test]
fn native_web_platform_aes_unwrap_ignores_inherited_setters() {
    run_web_platform_probe(
        RuntimeOptions::new()
            .with_node_compat(true)
            .with_node_globals(false),
        "await testAesUnwrapHostResult();",
    );
}

/// The canonical list this build selected, in registration order.
fn expected_list() -> String {
    let mut entries = Vec::new();
    if cfg!(feature = "vael-ansi") {
        entries.push(r#""vael:ansi""#);
    }
    if cfg!(feature = "vael-archive") {
        entries.push(r#""vael:archive""#);
    }
    if cfg!(feature = "vael-assert") {
        entries.push(r#""vael:assert""#);
    }
    if cfg!(feature = "vael-chars") {
        entries.push(r#""vael:chars""#);
    }
    if cfg!(feature = "vael-concurrency") {
        entries.push(r#""vael:concurrency""#);
    }
    if cfg!(feature = "vael-config") {
        entries.push(r#""vael:config""#);
        entries.push(r#""vael:config/dotenv""#);
        entries.push(r#""vael:config/env""#);
        entries.push(r#""vael:config/json""#);
        entries.push(r#""vael:config/jsonc""#);
    }
    if cfg!(all(
        feature = "vael-config",
        feature = "config-keepass",
        not(target_arch = "wasm32")
    )) {
        entries.push(r#""vael:config/keepass""#);
    }
    if cfg!(feature = "vael-config") {
        entries.push(r#""vael:config/map""#);
        entries.push(r#""vael:config/toml""#);
        entries.push(r#""vael:config/yaml""#);
    }
    if cfg!(feature = "vael-console") {
        entries.push(r#""vael:console""#);
    }
    if cfg!(feature = "vael-crypto") {
        entries.push(r#""vael:crypto""#);
    }
    if cfg!(all(feature = "vael-darwin", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:darwin/keychain""#);
        entries.push(r#""vael:darwin/launchd""#);
    }
    if cfg!(any(feature = "vael-darwin", feature = "vael-darwin-plist")) {
        entries.push(r#""vael:darwin/plist""#);
    }
    if cfg!(feature = "vael-db") {
        entries.push(r#""vael:db""#);
        entries.push(r#""vael:db/migrate""#);
    }
    if cfg!(feature = "vael-dotenv") {
        entries.push(r#""vael:dotenv""#);
    }
    if cfg!(feature = "vael-error") {
        entries.push(r#""vael:error""#);
    }
    if cfg!(feature = "vael-exec") {
        entries.push(r#""vael:exec""#);
        entries.push(r#""vael:exec/script""#);
        entries.push(r#""vael:exec/sh""#);
        entries.push(r#""vael:exec/bash""#);
        entries.push(r#""vael:exec/pwsh""#);
        entries.push(r#""vael:exec/powershell""#);
        entries.push(r#""vael:exec/cmd""#);
        entries.push(r#""vael:exec/python""#);
        entries.push(r#""vael:exec/uv""#);
        entries.push(r#""vael:exec/node""#);
        entries.push(r#""vael:exec/deno""#);
        entries.push(r#""vael:exec/bun""#);
        entries.push(r#""vael:exec/go""#);
        entries.push(r#""vael:exec/dotnet""#);
        entries.push(r#""vael:exec/ruby""#);
    }
    if cfg!(feature = "vael-fetch") {
        entries.push(r#""vael:fetch""#);
    }
    if cfg!(feature = "vael-fmt") {
        entries.push(r#""vael:fmt""#);
        entries.push(r#""vael:fmt/bytes""#);
        entries.push(r#""vael:fmt/duration""#);
        entries.push(r#""vael:fmt/inspect""#);
        entries.push(r#""vael:fmt/printf""#);
        entries.push(r#""vael:fmt/strip-ansi-code""#);
    }
    if cfg!(all(feature = "vael-freebsd", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:freebsd/jails""#);
        entries.push(r#""vael:freebsd/rc""#);
    }
    if cfg!(feature = "vael-fs") {
        entries.push(r#""vael:fs""#);
        entries.push(r#""vael:fs/acl""#);
    }
    if cfg!(feature = "vael-html") {
        entries.push(r#""vael:html""#);
    }
    // Registered only off wasm32, matching `vael.rs` list construction.
    if cfg!(all(feature = "vael-keepass", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:keepass""#);
    }
    if cfg!(all(feature = "vael-linux", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:linux/keyring""#);
        entries.push(r#""vael:linux/libsecret""#);
        entries.push(r#""vael:linux/mounts""#);
        entries.push(r#""vael:linux/systemd""#);
    }
    if cfg!(feature = "vael-log") {
        entries.push(r#""vael:log""#);
    }
    if cfg!(all(feature = "vael-log", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:log/file""#);
    }
    if cfg!(feature = "vael-log") {
        entries.push(r#""vael:log/json""#);
    }
    if cfg!(feature = "vael-metrics") {
        entries.push(r#""vael:metrics""#);
    }
    if cfg!(feature = "vael-os") {
        entries.push(r#""vael:os""#);
        entries.push(r#""vael:os/dirs""#);
        if cfg!(feature = "vael-env") {
            entries.push(r#""vael:os/env""#);
        }
        if cfg!(all(
            feature = "vael-os-facades",
            not(target_arch = "wasm32")
        )) {
            entries.push(r#""vael:os/keyring""#);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            entries.push(r#""vael:os/proc""#);
            entries.push(r#""vael:os/release""#);
            if cfg!(feature = "vael-os-facades") {
                entries.push(r#""vael:os/service""#);
            }
            entries.push(r#""vael:os/signals""#);
            entries.push(r#""vael:os/sysinfo""#);
            entries.push(r#""vael:os/user""#);
        }
    } else {
        if cfg!(feature = "vael-env") {
            entries.push(r#""vael:os/env""#);
        }
        if cfg!(all(
            feature = "vael-os-facades",
            not(target_arch = "wasm32")
        )) {
            entries.push(r#""vael:os/keyring""#);
            entries.push(r#""vael:os/service""#);
        }
    }
    if cfg!(all(feature = "vael-otel", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:otel""#);
    }
    if cfg!(feature = "vael-path") {
        entries.push(r#""vael:path""#);
    }
    if cfg!(feature = "vael-resilience") {
        entries.push(r#""vael:resilience""#);
        entries.push(r#""vael:resilience/http""#);
    }
    if cfg!(feature = "vael-results") {
        entries.push(r#""vael:results""#);
    }
    if cfg!(all(feature = "vael-s3", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:s3""#);
    }
    if cfg!(feature = "vael-slices") {
        entries.push(r#""vael:slices""#);
    }
    if cfg!(feature = "vael-ssh") {
        entries.push(r#""vael:ssh""#);
    }
    if cfg!(all(feature = "vael-stdio", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:stdio""#);
    }
    if cfg!(feature = "vael-strings") {
        entries.push(r#""vael:strings""#);
    }
    if cfg!(feature = "vael-template") {
        entries.push(r#""vael:template""#);
    }
    if cfg!(feature = "vael-test") {
        entries.push(r#""vael:test""#);
    }
    if cfg!(feature = "vael-trace") {
        entries.push(r#""vael:trace""#);
    }
    if cfg!(all(feature = "vael-unix", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:unix/rlimit""#);
        entries.push(r#""vael:unix/signals""#);
        entries.push(r#""vael:unix/user""#);
    }
    if cfg!(feature = "vael-uuid") {
        entries.push(r#""vael:uuid""#);
        entries.push(r#""vael:uuid/v4""#);
        entries.push(r#""vael:uuid/v7""#);
    }
    if cfg!(all(feature = "vael-win32", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:win32/accounts""#);
        entries.push(r#""vael:win32/cred""#);
        entries.push(r#""vael:win32/env""#);
    }
    if cfg!(any(feature = "vael-win32", feature = "vael-win32-pe")) {
        entries.push(r#""vael:win32/pe""#);
    }
    if cfg!(all(feature = "vael-win32", not(target_arch = "wasm32"))) {
        entries.push(r#""vael:win32/registry""#);
        entries.push(r#""vael:win32/scheduler""#);
        entries.push(r#""vael:win32/service""#);
        entries.push(r#""vael:win32/shortcut""#);
    }
    format!("[{}]", entries.join(", "))
}

#[test]
fn the_module_list_matches_the_selected_features() {
    let source = format!(
        r#"
const list = Vael.getBuiltInModulesList();
if (JSON.stringify(list.filter((s) => !s.startsWith("node:"))) !== JSON.stringify({})) {{
    throw new Error(`unexpected list: ${{JSON.stringify(list)}}`);
}}
if (!Object.isFrozen(list)) throw new Error("the list is not frozen");
"#,
        expected_list()
    );
    run(&source).expect("feature list");
}

#[test]
#[cfg(feature = "vael-chars")]
fn chars_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:chars")) {
    throw new Error(`chars is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("chars")) {
    throw new Error(`a bare chars name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:chars");
if (registry === undefined || typeof registry !== "object") {
    throw new Error("the chars registry object is missing");
}
if (Vael.getBuiltInModule("chars") !== undefined) {
    throw new Error("the registry accepted a bare chars name");
}
const namespace = await import("vael:chars");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.isLetter !== registry.isLetter) {
    throw new Error("the namespace export is not the registry function");
}
if (namespace.isLetter(0x41) !== true) throw new Error("chars did not classify A");
"#)
    .expect("chars feature");
}

#[test]
#[cfg(not(feature = "vael-chars"))]
fn chars_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:chars") || list.includes("chars")) {
    throw new Error(`chars is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:chars") !== undefined) {
    throw new Error("the canonical chars registry object is still present");
}
if (Vael.getBuiltInModule("chars") !== undefined) {
    throw new Error("a bare chars name returned a module");
}
let imported = false;
try {
    await import("vael:chars");
    imported = true;
} catch {
    // Expected: the loader has no chars entry.
}
if (imported) throw new Error("vael:chars was importable while disabled");
"#)
    .expect("chars absent");
}

#[test]
#[cfg(feature = "vael-strings")]
fn strings_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:strings")) {
    throw new Error(`strings is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("strings")) {
    throw new Error(`a bare strings name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:strings");
if (registry === undefined || typeof registry !== "object") {
    throw new Error("the strings registry object is missing");
}
if (Vael.getBuiltInModule("strings") !== undefined) {
    throw new Error("the registry accepted a bare strings name");
}
const namespace = await import("vael:strings");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.equalFold !== registry.equalFold) {
    throw new Error("the namespace export is not the registry function");
}
if (!namespace.equalFold("K", "\u212A")) throw new Error("strings did not fold");
"#)
    .expect("strings feature");
}

#[test]
#[cfg(not(feature = "vael-strings"))]
fn strings_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:strings") || list.includes("strings")) {
    throw new Error(`strings is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:strings") !== undefined) {
    throw new Error("the canonical strings registry object is still present");
}
if (Vael.getBuiltInModule("strings") !== undefined) {
    throw new Error("a bare strings name returned a module");
}
let imported = false;
try {
    await import("vael:strings");
    imported = true;
} catch {
    // Expected: the loader has no strings entry.
}
if (imported) throw new Error("vael:strings was importable while disabled");
"#)
    .expect("strings absent");
}

#[test]
#[cfg(feature = "vael-assert")]
fn assert_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:assert")) {
    throw new Error(`assert is missing from the list: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:assert");
if (typeof registry !== "function" || !Object.isFrozen(registry)) {
    throw new Error("the assert registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("assert") !== undefined) {
    throw new Error("the registry accepted a bare assert name");
}
const namespace = await import("vael:assert");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.default !== registry || namespace.equals !== registry.equals) {
    throw new Error("the namespace exports do not match the registry");
}
namespace.equals({ a: [1, 2] }, { a: [1, 2] });
"#)
    .expect("assert feature");
}

#[test]
#[cfg(not(feature = "vael-assert"))]
fn assert_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:assert") || list.includes("assert")) {
    throw new Error(`assert is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:assert") !== undefined) {
    throw new Error("the canonical assert registry object is still present");
}
let imported = false;
try {
    await import("vael:assert");
    imported = true;
} catch {
    // Expected: the loader has no assert entry.
}
if (imported) throw new Error("vael:assert was importable while disabled");
"#)
    .expect("assert absent");
}

#[test]
#[cfg(feature = "vael-test")]
fn test_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:test")) {
    throw new Error(`test is missing from the list: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:test");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the test registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("test") !== undefined) {
    throw new Error("the registry accepted a bare test name");
}
const namespace = await import("vael:test");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.test !== registry.test || namespace.default !== registry.test) {
    throw new Error("the namespace exports do not match the registry");
}
"#)
    .expect("test feature");
}

#[test]
#[cfg(not(feature = "vael-test"))]
fn test_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:test") || list.includes("test")) {
    throw new Error(`test is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:test") !== undefined) {
    throw new Error("the canonical test registry object is still present");
}
let imported = false;
try {
    await import("vael:test");
    imported = true;
} catch {
    // Expected: the loader has no test entry.
}
if (imported) throw new Error("vael:test was importable while disabled");
"#)
    .expect("test absent");
}

#[test]
#[cfg(feature = "vael-os")]
fn os_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:os", "vael:os/dirs", "vael:os/proc", "vael:os/release", "vael:os/signals", "vael:os/sysinfo", "vael:os/user"]) {
    if (!list.includes(spec)) {
        throw new Error(`${spec} is missing from the list: ${JSON.stringify(list)}`);
    }
}
for (const bare of ["os", "os/dirs", "os/proc", "os/release", "os/signals", "os/sysinfo", "os/user"]) {
    if (list.includes(bare) || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`bare ${bare} leaked into list/registry`);
    }
}
const registry = Vael.getBuiltInModule("vael:os");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the os registry object is missing or unfrozen");
}
const namespace = await import("vael:os");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if ("default" in namespace) {
    throw new Error("vael:os must not have a default export");
}
const expectedOs = [
    "DARWIN",
    "DEV_NULL",
    "DIR_SEP",
    "EOL",
    "EXE_EXT",
    "FREEBSD",
    "LINUX",
    "PATH_SEP",
    "UNIX",
    "WINDOWS",
    "arch",
    "platform",
];
if (JSON.stringify(Object.keys(namespace).sort()) !== JSON.stringify(expectedOs)) {
    throw new Error(`unexpected vael:os keys: ${JSON.stringify(Object.keys(namespace).sort())}`);
}
if (JSON.stringify(Object.keys(registry).sort()) !== JSON.stringify(expectedOs)) {
    throw new Error(`unexpected vael:os registry keys: ${JSON.stringify(Object.keys(registry).sort())}`);
}
for (const name of expectedOs) {
    if (namespace[name] !== registry[name]) {
        throw new Error(`vael:os.${name} namespace/registry mismatch`);
    }
}

const relReg = Vael.getBuiltInModule("vael:os/release");
if (relReg === undefined || typeof relReg !== "object" || !Object.isFrozen(relReg)) {
    throw new Error("the os/release registry object is missing or unfrozen");
}
const relNs = await import("vael:os/release");
if (relNs === relReg || "default" in relNs) {
    throw new Error("vael:os/release namespace contract mismatch");
}
const rel = relNs.release();
if (!Object.isFrozen(rel) || typeof rel.id !== "string" || typeof rel.variant !== "string" || !Array.isArray(rel.idLike)) {
    throw new Error("vael:os/release.release() returned unexpected object");
}

const userReg = Vael.getBuiltInModule("vael:os/user");
if (userReg === undefined || typeof userReg !== "object" || !Object.isFrozen(userReg)) {
    throw new Error("the os/user registry object is missing or unfrozen");
}
const userNs = await import("vael:os/user");
if (userNs === userReg || "default" in userNs) {
    throw new Error("vael:os/user namespace contract mismatch");
}
const curUser = userNs.current();
if (!Object.isFrozen(curUser) || typeof curUser.username !== "string" || curUser.username.length === 0) {
    throw new Error("vael:os/user.current() returned unexpected object");
}

const dirsReg = Vael.getBuiltInModule("vael:os/dirs");
if (dirsReg === undefined || typeof dirsReg !== "object" || !Object.isFrozen(dirsReg)) {
    throw new Error("the os/dirs registry object is missing or unfrozen");
}
const dirsNs = await import("vael:os/dirs");
if (dirsNs === dirsReg || "default" in dirsNs) {
    throw new Error("vael:os/dirs namespace contract mismatch");
}
const expectedDirs = [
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
if (JSON.stringify(Object.keys(dirsNs).sort()) !== JSON.stringify(expectedDirs)) {
    throw new Error(`unexpected vael:os/dirs keys: ${JSON.stringify(Object.keys(dirsNs).sort())}`);
}
if (JSON.stringify(Object.keys(dirsReg).sort()) !== JSON.stringify(expectedDirs)) {
    throw new Error(`unexpected vael:os/dirs registry keys: ${JSON.stringify(Object.keys(dirsReg).sort())}`);
}
for (const name of expectedDirs) {
    if (dirsNs[name] !== dirsReg[name]) {
        throw new Error(`vael:os/dirs.${name} namespace/registry identity mismatch`);
    }
}
"#)
    .expect("os feature");
}

#[test]
#[cfg(not(feature = "vael-os"))]
fn os_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:os", "vael:os/dirs", "vael:os/proc", "vael:os/release", "vael:os/signals", "vael:os/sysinfo", "vael:os/user", "os", "os/dirs", "os/proc", "os/release", "os/signals", "os/sysinfo", "os/user"]) {
    if (list.includes(spec)) {
        throw new Error(`${spec} is still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} registry object is still present`);
    }
}
for (const spec of ["vael:os", "vael:os/dirs", "vael:os/proc", "vael:os/release", "vael:os/signals", "vael:os/sysinfo", "vael:os/user"]) {
    let imported = false;
    try {
        await import(spec);
        imported = true;
    } catch {
        // Expected: the loader has no os entry.
    }
    if (imported) throw new Error(`${spec} was importable while disabled`);
}
"#)
    .expect("os absent");
}

#[test]
#[cfg(feature = "vael-fs")]
fn fs_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:fs", "vael:fs/acl"]) {
    if (!list.includes(spec)) {
        throw new Error(`${spec} is missing from the list: ${JSON.stringify(list)}`);
    }
}
for (const bare of ["fs", "fs/acl"]) {
    if (list.includes(bare) || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`bare ${bare} leaked into list/registry`);
    }
}
const registry = Vael.getBuiltInModule("vael:fs");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the fs registry object is missing or unfrozen");
}
const namespace = await import("vael:fs");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.readFile !== registry.readFile || namespace.rm !== registry.rm) {
    throw new Error("the namespace exports do not match the registry");
}

const aclReg = Vael.getBuiltInModule("vael:fs/acl");
if (aclReg === undefined || typeof aclReg !== "object" || !Object.isFrozen(aclReg)) {
    throw new Error("the fs/acl registry object is missing or unfrozen");
}
const aclNs = await import("vael:fs/acl");
if (aclNs === aclReg || "default" in aclNs) {
    throw new Error("vael:fs/acl namespace contract mismatch");
}
const expectedAcl = [
    "AclError",
    "capabilities",
    "getAclSync",
    "getModeSync",
    "getXattrSync",
    "listXattrsSync",
    "removeXattrSync",
    "setAclSync",
    "setModeSync",
    "setXattrSync",
];
if (JSON.stringify(Object.keys(aclNs).sort()) !== JSON.stringify(expectedAcl)) {
    throw new Error(`unexpected vael:fs/acl keys: ${JSON.stringify(Object.keys(aclNs).sort())}`);
}
if (JSON.stringify(Object.keys(aclReg).sort()) !== JSON.stringify(expectedAcl)) {
    throw new Error(`unexpected vael:fs/acl registry keys: ${JSON.stringify(Object.keys(aclReg).sort())}`);
}
for (const name of expectedAcl) {
    if (aclNs[name] !== aclReg[name]) {
        throw new Error(`vael:fs/acl.${name} namespace/registry identity mismatch`);
    }
}
"#)
    .expect("fs feature");
}

#[test]
#[cfg(not(feature = "vael-fs"))]
fn fs_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:fs", "vael:fs/acl", "fs", "fs/acl"]) {
    if (list.includes(spec)) {
        throw new Error(`${spec} is still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} registry object is still present`);
    }
}
for (const spec of ["vael:fs", "vael:fs/acl"]) {
    let imported = false;
    try {
        await import(spec);
        imported = true;
    } catch {
        // Expected: the loader has no fs entry.
    }
    if (imported) throw new Error(`${spec} was importable while disabled`);
}
"#)
    .expect("fs absent");
}

#[test]
#[cfg(feature = "vael-uuid")]
fn uuid_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const specifier of ["vael:uuid", "vael:uuid/v4", "vael:uuid/v7"]) {
    if (!list.includes(specifier)) {
        throw new Error(`${specifier} is missing from the list: ${JSON.stringify(list)}`);
    }
    const registry = Vael.getBuiltInModule(specifier);
    if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
        throw new Error(`the ${specifier} registry object is missing or unfrozen`);
    }
    const bare = specifier.slice("vael:".length);
    if (list.includes(bare) || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`bare ${bare} leaked into registry or list`);
    }
}
const uuidNs = await import("vael:uuid");
const v4Ns = await import("vael:uuid/v4");
const v7Ns = await import("vael:uuid/v7");
const uuidReg = Vael.getBuiltInModule("vael:uuid");
if (uuidNs === uuidReg) throw new Error("namespace must be distinct from registry");
if (uuidNs.v4 !== uuidReg.v4 || v4Ns.v4 !== uuidReg.v4 || v4Ns.default !== uuidReg.v4) {
    throw new Error("v4 identity mismatch");
}
if (uuidNs.v7 !== uuidReg.v7 || v7Ns.v7 !== uuidReg.v7 || v7Ns.default !== uuidReg.v7) {
    throw new Error("v7 identity mismatch");
}
"#)
    .expect("uuid feature");
}

#[test]
#[cfg(not(feature = "vael-uuid"))]
fn uuid_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const specifier of ["vael:uuid", "vael:uuid/v4", "vael:uuid/v7"]) {
    const bare = specifier.slice("vael:".length);
    if (list.includes(specifier) || list.includes(bare)) {
        throw new Error(`${specifier} is still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(specifier) !== undefined || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`${specifier} registry object is still present`);
    }
    let imported = false;
    try {
        await import(specifier);
        imported = true;
    } catch {
        // Expected: the loader has no uuid entry.
    }
    if (imported) throw new Error(`${specifier} was importable while disabled`);
}
"#)
    .expect("uuid absent");
}

#[test]
#[cfg(feature = "vael-ssh")]
fn ssh_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:ssh")) {
    throw new Error(`ssh is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("ssh")) {
    throw new Error(`a bare ssh name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:ssh");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the ssh registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("ssh") !== undefined) {
    throw new Error("the registry accepted a bare ssh name");
}
const namespace = await import("vael:ssh");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (
    typeof namespace.connect !== "function" ||
    namespace.connect !== registry.connect ||
    typeof namespace.connectSync !== "function" ||
    namespace.connectSync !== registry.connectSync ||
    namespace.MAX_COMMAND_BYTES !== registry.MAX_COMMAND_BYTES ||
    namespace.MAX_OUTPUT_BYTES !== registry.MAX_OUTPUT_BYTES ||
    namespace.DEFAULT_CONNECT_TIMEOUT_MS !== registry.DEFAULT_CONNECT_TIMEOUT_MS ||
    namespace.DEFAULT_EXEC_TIMEOUT_MS !== registry.DEFAULT_EXEC_TIMEOUT_MS
) {
    throw new Error("the namespace exports do not match the registry");
}
"#)
    .expect("ssh feature");
}

#[test]
#[cfg(not(feature = "vael-ssh"))]
fn ssh_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:ssh") || list.includes("ssh")) {
    throw new Error(`ssh is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:ssh") !== undefined) {
    throw new Error("the canonical ssh registry object is still present");
}
if (Vael.getBuiltInModule("ssh") !== undefined) {
    throw new Error("a bare ssh name returned a module");
}
let imported = false;
try {
    await import("vael:ssh");
    imported = true;
} catch {
    // Expected: the loader has no ssh entry.
}
if (imported) throw new Error("vael:ssh was importable while disabled");
"#)
    .expect("ssh absent");
}

#[test]
#[cfg(feature = "vael-template")]
fn template_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:template")) {
    throw new Error(`template is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("template")) {
    throw new Error(`a bare template name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:template");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the template registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("template") !== undefined) {
    throw new Error("the registry accepted a bare template name");
}
const namespace = await import("vael:template");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.default !== registry) {
    throw new Error("the default export must mirror the template registry object");
}
if (
    namespace.render !== registry.render ||
    namespace.compile !== registry.compile ||
    namespace.createTemplateSet !== registry.createTemplateSet ||
    namespace.escapeHtml !== registry.escapeHtml
) {
    throw new Error("the namespace exports do not match the registry");
}
if (namespace.render("Hello {{.name}}!", { name: "Vael" }) !== "Hello Vael!") {
    throw new Error("template did not render");
}
"#)
    .expect("template feature");
}

#[test]
#[cfg(not(feature = "vael-template"))]
fn template_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:template") || list.includes("template")) {
    throw new Error(`template is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:template") !== undefined) {
    throw new Error("the canonical template registry object is still present");
}
if (Vael.getBuiltInModule("template") !== undefined) {
    throw new Error("a bare template name returned a module");
}
let imported = false;
try {
    await import("vael:template");
    imported = true;
} catch {
    // Expected: the loader has no template entry.
}
if (imported) throw new Error("vael:template was importable while disabled");
"#)
    .expect("template absent");
}

#[test]
#[cfg(feature = "vael-crypto")]
fn crypto_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:crypto")) {
    throw new Error(`crypto is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("crypto")) {
    throw new Error(`a bare crypto name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:crypto");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the crypto registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("crypto") !== undefined) {
    throw new Error("the registry accepted a bare crypto name");
}
const namespace = await import("vael:crypto");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
const expected = [
    "bcryptHash",
    "bcryptHashAsync",
    "bcryptVerify",
    "bcryptVerifyAsync",
    "blake2b",
    "blake2s",
    "blake3",
    "blake3DeriveKey",
    "blake3Keyed",
    "createDecryptor",
    "createEncryptor",
    "createHash",
    "createHmac",
    "decrypt",
    "encrypt",
    "generateEnvelopeKey",
    "hashAsync",
    "hmacAsync",
    "hmacVerify",
    "hmacVerifyAsync",
    "pbkdf2",
    "pbkdf2Async",
    "randomBytes",
    "randomInt",
    "scrypt",
    "scryptAsync",
    "shamirCombine",
    "shamirCombineAsync",
    "shamirSplit",
    "shamirSplitAsync",
    "timingSafeEqual",
];
if (JSON.stringify(Object.keys(registry).sort()) !== JSON.stringify(expected)) {
    throw new Error(`unexpected registry keys: ${JSON.stringify(Object.keys(registry).sort())}`);
}
if (JSON.stringify(Object.keys(namespace).sort()) !== JSON.stringify(expected)) {
    throw new Error(`unexpected namespace keys: ${JSON.stringify(Object.keys(namespace).sort())}`);
}
for (const name of expected) {
    if (namespace[name] !== registry[name]) {
        throw new Error(`the namespace export ${name} is not the registry function`);
    }
}
for (const asyncName of [
    "bcryptHashAsync",
    "bcryptVerifyAsync",
    "hashAsync",
    "hmacAsync",
    "hmacVerifyAsync",
    "pbkdf2Async",
    "scryptAsync",
    "shamirCombineAsync",
    "shamirSplitAsync",
]) {
    if (typeof registry[asyncName] !== "function" || typeof namespace[asyncName] !== "function") {
        throw new Error(`missing async export ${asyncName}`);
    }
}
"#)
    .expect("crypto feature");
}

#[test]
#[cfg(not(feature = "vael-crypto"))]
fn crypto_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:crypto") || list.includes("crypto")) {
    throw new Error(`crypto is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:crypto") !== undefined) {
    throw new Error("the canonical crypto registry object is still present");
}
if (Vael.getBuiltInModule("crypto") !== undefined) {
    throw new Error("a bare crypto name returned a module");
}
let imported = false;
try {
    await import("vael:crypto");
    imported = true;
} catch {
    // Expected: the loader has no crypto entry.
}
if (imported) throw new Error("vael:crypto was importable while disabled");
"#)
    .expect("crypto absent");
}

#[test]
#[cfg(feature = "vael-exec")]
fn exec_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:exec")) {
    throw new Error(`exec is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("exec")) {
    throw new Error(`a bare exec name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:exec");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the exec registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("exec") !== undefined) {
    throw new Error("the registry accepted a bare exec name");
}
const namespace = await import("vael:exec");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
const expected = [
    "ChildProcess",
    "Command",
    "CommandError",
    "FileLock",
    "NotFoundOnPathError",
    "Output",
    "PathFinder",
    "addLogger",
    "clearLoggers",
    "cmd",
    "exec",
    "execSync",
    "lockFile",
    "lockFileSync",
    "pathFinder",
    "run",
    "runSync",
    "spawn",
    "splitArgs",
    "which",
    "whichAll",
    "whichAllSync",
    "whichSync",
];
if (JSON.stringify(Object.keys(registry).sort()) !== JSON.stringify(expected)) {
    throw new Error(`unexpected exec registry keys: ${JSON.stringify(Object.keys(registry).sort())}`);
}
if (JSON.stringify(Object.keys(namespace).sort()) !== JSON.stringify(expected)) {
    throw new Error(`unexpected exec namespace keys: ${JSON.stringify(Object.keys(namespace).sort())}`);
}
if ("default" in namespace) {
    throw new Error("vael:exec must not have a default export");
}
for (const name of expected) {
    if (namespace[name] !== registry[name]) {
        throw new Error(`vael:exec.${name} namespace/registry identity mismatch`);
    }
}
"#)
    .expect("exec feature");
}

#[test]
#[cfg(not(feature = "vael-exec"))]
fn exec_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:exec") || list.includes("exec")) {
    throw new Error(`exec is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:exec") !== undefined || Vael.getBuiltInModule("exec") !== undefined) {
    throw new Error("exec registry entry is still present");
}
let imported = false;
try {
    await import("vael:exec");
    imported = true;
} catch {
    // Expected: the loader has no exec entry.
}
if (imported) throw new Error("vael:exec was importable while disabled");
"#)
    .expect("exec absent");
}

#[test]
#[cfg(feature = "vael-fetch")]
fn fetch_is_present_when_its_feature_is_enabled() {
    run(r#"
if (typeof globalThis.fetch !== "function") {
    throw new Error("globalThis.fetch must be installed when node-compat is enabled");
}
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:fetch")) {
    throw new Error(`fetch is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("fetch")) {
    throw new Error(`a bare fetch name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:fetch");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the fetch registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("fetch") !== undefined) {
    throw new Error("the registry accepted a bare fetch name");
}
const namespace = await import("vael:fetch");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
const expected = ["FetchError", "download", "downloadSync", "fetch", "fetchSync"];
if (JSON.stringify(Object.keys(registry).sort()) !== JSON.stringify(expected)) {
    throw new Error(`unexpected fetch registry keys: ${JSON.stringify(Object.keys(registry).sort())}`);
}
if (JSON.stringify(Object.keys(namespace).sort()) !== JSON.stringify(expected)) {
    throw new Error(`unexpected fetch namespace keys: ${JSON.stringify(Object.keys(namespace).sort())}`);
}
if ("default" in namespace) {
    throw new Error("vael:fetch must not have a default export");
}
for (const name of expected) {
    if (namespace[name] !== registry[name]) {
        throw new Error(`vael:fetch.${name} namespace/registry identity mismatch`);
    }
}
"#)
    .expect("fetch feature");
}

#[test]
#[cfg(not(feature = "vael-fetch"))]
fn fetch_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:fetch") || list.includes("fetch")) {
    throw new Error(`fetch is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:fetch") !== undefined || Vael.getBuiltInModule("fetch") !== undefined) {
    throw new Error("fetch registry entry is still present");
}
let imported = false;
try {
    await import("vael:fetch");
    imported = true;
} catch {
    // Expected: the loader has no fetch entry.
}
if (imported) throw new Error("vael:fetch was importable while disabled");
"#)
    .expect("fetch absent");
}

#[test]
#[cfg(all(not(feature = "vael-fetch"), feature = "node-compat"))]
fn global_fetch_exists_with_node_compat() {
    run(r#"
if (typeof globalThis.fetch !== "function") {
    throw new Error("globalThis.fetch must still exist when node-compat is enabled");
}
"#)
    .expect("global fetch");
}

#[test]
#[cfg(not(feature = "vael-test"))]
fn run_tests_returns_error_when_test_feature_is_disabled() {
    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime
        .run_tests()
        .expect_err("run_tests must fail when vael-test is disabled");
    assert!(
        matches!(error, vaeljs_lite_core::Error::TestRunner(ref message) if message.contains("vael-test")),
        "{error:?}"
    );
}

#[test]
#[cfg(feature = "vael-console")]
fn console_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:console") || list.includes("console")) {
    throw new Error(`unexpected console list entries: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:console");
if (registry !== globalThis.console || Object.isFrozen(registry)) {
    throw new Error("vael:console registry must be the live mutable global console");
}
if (Vael.getBuiltInModule("console") !== undefined) {
    throw new Error("the registry accepted a bare console name");
}
const namespace = await import("vael:console");
if (namespace === registry || namespace.default !== registry) {
    throw new Error("vael:console namespace/default contract mismatch");
}
for (const method of ["log", "debug", "info", "warn", "error"]) {
    if (namespace[method] !== registry[method]) {
        throw new Error(`vael:console.${method} mismatch`);
    }
}
"#)
    .expect("console feature");
}

#[test]
#[cfg(not(feature = "vael-console"))]
fn console_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:console") || list.includes("console")) {
    throw new Error(`console is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:console") !== undefined || Vael.getBuiltInModule("console") !== undefined) {
    throw new Error("console registry entry is still present");
}
let imported = false;
try {
    await import("vael:console");
    imported = true;
} catch {
    // Expected: the loader has no console entry.
}
if (imported) throw new Error("vael:console was importable while disabled");
"#)
    .expect("console absent");
}

#[test]
#[cfg(feature = "vael-path")]
fn path_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:path") || list.includes("path")) {
    throw new Error(`unexpected path list entries: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:path");
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the path registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("path") !== undefined) {
    throw new Error("the registry accepted a bare path name");
}
const namespace = await import("vael:path");
if (namespace === registry || namespace.join !== registry.join) {
    throw new Error("vael:path namespace/registry mismatch");
}
if (namespace.posix.join("a", "b") !== "a/b") {
    throw new Error("vael:path.posix.join failed");
}
"#)
    .expect("path feature");
}

#[test]
#[cfg(not(feature = "vael-path"))]
fn path_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:path") || list.includes("path")) {
    throw new Error(`path is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:path") !== undefined || Vael.getBuiltInModule("path") !== undefined) {
    throw new Error("path registry entry is still present");
}
let imported = false;
try {
    await import("vael:path");
    imported = true;
} catch {
    // Expected: the loader has no path entry.
}
if (imported) throw new Error("vael:path was importable while disabled");
"#)
    .expect("path absent");
}

#[test]
#[cfg(feature = "vael-slices")]
fn slices_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:slices") || list.includes("slices")) {
    throw new Error(`unexpected slices list entries: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:slices");
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the slices registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("slices") !== undefined) {
    throw new Error("the registry accepted a bare slices name");
}
const namespace = await import("vael:slices");
if (namespace === registry || namespace.slice !== registry.slice) {
    throw new Error("vael:slices namespace/registry mismatch");
}
if (namespace.CharSlice.fromString("ab").toUpper().toString() !== "AB") {
    throw new Error("vael:slices.CharSlice failed");
}
"#)
    .expect("slices feature");
}

#[test]
#[cfg(not(feature = "vael-slices"))]
fn slices_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:slices") || list.includes("slices")) {
    throw new Error(`slices is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:slices") !== undefined || Vael.getBuiltInModule("slices") !== undefined) {
    throw new Error("slices registry entry is still present");
}
let imported = false;
try {
    await import("vael:slices");
    imported = true;
} catch {
    // Expected: the loader has no slices entry.
}
if (imported) throw new Error("vael:slices was importable while disabled");
"#)
    .expect("slices absent");
}

#[test]
#[cfg(feature = "node-compat")]
fn node_compat_is_present_on_lite_and_respects_runtime_opt_out() {
    run(r#"
const list = Vael.getBuiltInModulesList();
const nodePath = await import("node:path");
if (!list.includes("node:path") || Vael.getBuiltInModule("node:path") !== nodePath.default) {
    throw new Error("Vael must list and return the enabled node:path singleton");
}
if (nodePath.posix.join("a", "b") !== "a/b") {
    throw new Error("node:path failed");
}
let promisesMod = await import("node:fs/promises");
if (typeof promisesMod.readFile !== "function") {
    throw new Error("node:fs/promises.readFile must be available in vaeljs-lite");
}
const net = await import("node:net");
if (net.isIP("127.0.0.1") !== 4) throw new Error("missing Lite native networking");
let bareImported = false;
try {
    await import("fs");
    bareImported = true;
} catch {
    // Expected: bare name never aliases node: or vael:.
}
if (bareImported) throw new Error("bare \"fs\" was importable");
"#)
    .expect("lite node-compat feature enabled");

    let mut disabled =
        Runtime::with_options(vaeljs_lite_core::RuntimeOptions::new().with_node_compat(false))
            .expect("runtime with node_compat disabled");
    let err = disabled
        .run_source("disabled.js", "import 'node:path';\n")
        .expect_err("node:path must fail when node_compat is disabled");
    assert!(err.to_string().contains("node:"), "{err}");

    let mut exit_rt = Runtime::new().expect("runtime");
    exit_rt
        .run_source(
            "exit.js",
            "import process from 'node:process';\nprocess.exit(19);\nthrow new Error('unreachable');\n",
        )
        .expect("process.exit terminates cleanly");
    assert_eq!(exit_rt.exit_code(), Some(19));

    let mut code_rt = Runtime::new().expect("runtime");
    code_rt
        .run_source(
            "exit_code.js",
            "import process from 'node:process';\nprocess.exitCode = 11;\n",
        )
        .expect("process.exitCode completes cleanly");
    assert_eq!(code_rt.exit_code(), Some(11));
}

#[test]
#[cfg(not(feature = "node-compat"))]
fn node_compat_is_absent_on_lite_when_feature_is_disabled() {
    run(r#"
if (Vael.getBuiltInModulesList().some((s) => s.startsWith("node:"))) throw new Error("node: leaked");
if (Vael.getBuiltInModule("node:path") !== undefined) {
    throw new Error("Vael.getBuiltInModule(\"node:path\") returned a module");
}
for (const spec of ["node:path", "node:fs", "node:process", "node:crypto"]) {
    let imported = false;
    try {
        await import(spec);
        imported = true;
    } catch {
        // Expected: node-compat feature is compiled out.
    }
    if (imported) throw new Error(`${spec} was importable while disabled`);
}
"#)
    .expect("lite node-compat absent");
}

#[test]
#[cfg(feature = "vael-ansi")]
fn ansi_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:ansi") || list.includes("ansi")) {
    throw new Error(`unexpected ansi list entries: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:ansi");
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the ansi registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("ansi") !== undefined) {
    throw new Error("the registry accepted a bare ansi name");
}
const namespace = await import("vael:ansi");
if (namespace === registry || namespace.red !== registry.red) {
    throw new Error("vael:ansi namespace/registry mismatch");
}
if (namespace.stripAnsi(namespace.red("hi")) !== "hi") {
    throw new Error("vael:ansi stripAnsi/red failed");
}
"#)
    .expect("ansi feature");
}

#[test]
#[cfg(not(feature = "vael-ansi"))]
fn ansi_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:ansi") || list.includes("ansi")) {
    throw new Error(`ansi is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:ansi") !== undefined || Vael.getBuiltInModule("ansi") !== undefined) {
    throw new Error("ansi registry entry is still present");
}
let imported = false;
try {
    await import("vael:ansi");
    imported = true;
} catch {
    // Expected: the loader has no ansi entry.
}
if (imported) throw new Error("vael:ansi was importable while disabled");
"#)
    .expect("ansi absent");
}

#[test]
#[cfg(feature = "vael-fmt")]
fn fmt_and_all_subpaths_are_present_when_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
const specs = [
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
];
for (const spec of specs) {
    if (!list.includes(spec)) {
        throw new Error(`${spec} missing from list: ${JSON.stringify(list)}`);
    }
    const registry = Vael.getBuiltInModule(spec);
    if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
        throw new Error(`${spec} registry missing or unfrozen`);
    }
    const ns = await import(spec);
    if (ns === registry) {
        throw new Error(`${spec} namespace must differ from registry`);
    }
}
for (const bare of ["fmt", "fmt/printf", "fmt/inspect", "fmt/strip-ansi-code", "fmt/bytes", "fmt/duration"]) {
    if (Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`bare ${bare} resolved in registry`);
    }
}
const fmt = await import("vael:fmt");
const fmtPrintf = await import("vael:fmt/printf");
const fmtBytes = await import("vael:fmt/bytes");
if (fmt.sprintf !== fmtPrintf.sprintf) {
    throw new Error("vael:fmt.sprintf !== vael:fmt/printf.sprintf");
}
if (fmtBytes.format(1024, { binary: true }) !== "1 kiB") {
    throw new Error("vael:fmt/bytes.format failed");
}
"#)
    .expect("fmt feature");
}

#[test]
#[cfg(not(feature = "vael-fmt"))]
fn fmt_and_all_subpaths_are_absent_when_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
const specs = [
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
];
for (const spec of specs) {
    if (list.includes(spec)) {
        throw new Error(`${spec} still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} registry still present`);
    }
    let imported = false;
    try {
        await import(spec);
        imported = true;
    } catch {
        // Expected: the loader has no fmt entry.
    }
    if (imported) throw new Error(`${spec} was importable while disabled`);
}
"#)
    .expect("fmt absent");
}

#[test]
#[cfg(feature = "vael-archive")]
fn archive_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:archive") || list.includes("archive")) {
    throw new Error(`unexpected archive list entries: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:archive");
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the archive registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("archive") !== undefined) {
    throw new Error("the registry accepted a bare archive name");
}
const namespace = await import("vael:archive");
if (namespace === registry || "default" in namespace) {
    throw new Error("vael:archive namespace contract mismatch");
}
const expected = [
    "ArchiveError",
    "create",
    "createSync",
    "detectFormat",
    "extract",
    "extractSync",
    "list",
    "listSync",
    "packBytesSync",
    "readEntry",
    "readEntrySync",
    "unpackBytesSync",
];
if (JSON.stringify(Object.keys(registry).sort()) !== JSON.stringify(expected)) {
    throw new Error(`unexpected archive registry keys: ${JSON.stringify(Object.keys(registry).sort())}`);
}
if (JSON.stringify(Object.keys(namespace).sort()) !== JSON.stringify(expected)) {
    throw new Error(`unexpected archive namespace keys: ${JSON.stringify(Object.keys(namespace).sort())}`);
}
for (const name of expected) {
    if (namespace[name] !== registry[name]) {
        throw new Error(`vael:archive.${name} namespace/registry identity mismatch`);
    }
}
const packed = namespace.packBytesSync(
    [{ path: "hello.txt", data: "hello archive" }],
    { format: "tar.gz" },
);
const unpacked = namespace.unpackBytesSync(packed);
if (unpacked.length !== 1 || unpacked[0].path !== "hello.txt") {
    throw new Error("vael:archive roundtrip failed in solo feature test");
}
"#)
    .expect("archive feature");
}

#[test]
#[cfg(not(feature = "vael-archive"))]
fn archive_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:archive") || list.includes("archive")) {
    throw new Error(`archive is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:archive") !== undefined || Vael.getBuiltInModule("archive") !== undefined) {
    throw new Error("archive registry entry is still present");
}
let imported = false;
try {
    await import("vael:archive");
    imported = true;
} catch {
    // Expected: the loader has no archive entry.
}
if (imported) throw new Error("vael:archive was importable while disabled");
"#)
    .expect("archive absent");
}

#[test]
#[cfg(feature = "vael-error")]
fn error_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:error")) {
    throw new Error(`error is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("error")) {
    throw new Error(`a bare error name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:error");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the error registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("error") !== undefined) {
    throw new Error("the registry accepted a bare error name");
}
const namespace = await import("vael:error");
if (namespace === registry || "default" in namespace) {
    throw new Error("vael:error namespace contract mismatch");
}
if (namespace.TaggedError !== registry.TaggedError || namespace.Panic !== registry.Panic) {
    throw new Error("vael:error namespace/registry identity mismatch");
}
class MyErr extends namespace.TaggedError("MyErr", { code: "E_MY" }) {}
const inst = new MyErr({ message: "boom" });
if (!MyErr.is(inst) || !namespace.hasCode(inst, "E_MY")) {
    throw new Error("vael:error TaggedError failed");
}
"#)
    .expect("error feature");
}

#[test]
#[cfg(not(feature = "vael-error"))]
fn error_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:error") || list.includes("error")) {
    throw new Error(`error is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:error") !== undefined || Vael.getBuiltInModule("error") !== undefined) {
    throw new Error("error registry entry is still present");
}
let imported = false;
try {
    await import("vael:error");
    imported = true;
} catch {}
if (imported) throw new Error("vael:error was importable while disabled");
"#)
    .expect("error absent");
}

#[test]
#[cfg(feature = "vael-results")]
fn results_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:results")) {
    throw new Error(`results is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("results")) {
    throw new Error(`a bare results name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:results");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the results registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("results") !== undefined) {
    throw new Error("the registry accepted a bare results name");
}
const namespace = await import("vael:results");
if (namespace === registry || "default" in namespace) {
    throw new Error("vael:results namespace contract mismatch");
}
if (namespace.ok !== registry.ok || namespace.gen !== registry.gen) {
    throw new Error("vael:results namespace/registry identity mismatch");
}
const r = namespace.gen(function* ($) {
    const a = yield* $(namespace.ok(2));
    return namespace.ok(a + 3);
});
if (!r.ok || r.value !== 5) throw new Error("vael:results gen failed");
"#)
    .expect("results feature");
}

#[test]
#[cfg(not(feature = "vael-results"))]
fn results_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:results") || list.includes("results")) {
    throw new Error(`results is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:results") !== undefined || Vael.getBuiltInModule("results") !== undefined) {
    throw new Error("results registry entry is still present");
}
let imported = false;
try {
    await import("vael:results");
    imported = true;
} catch {}
if (imported) throw new Error("vael:results was importable while disabled");
"#)
    .expect("results absent");
}

#[test]
#[cfg(feature = "vael-concurrency")]
fn concurrency_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:concurrency")) {
    throw new Error(`concurrency is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("concurrency")) {
    throw new Error(`a bare concurrency name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:concurrency");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the concurrency registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("concurrency") !== undefined) {
    throw new Error("the registry accepted a bare concurrency name");
}
const namespace = await import("vael:concurrency");
if (namespace === registry || "default" in namespace) {
    throw new Error("vael:concurrency namespace contract mismatch");
}
if (namespace.scoped !== registry.scoped || namespace.allSettled !== registry.allSettled) {
    throw new Error("vael:concurrency namespace/registry identity mismatch");
}
const settled = await namespace.allSettled([() => 1, () => { throw new Error("e"); }]);
if (settled.length !== 2 || !settled[0].ok || !settled[1].failed) {
    throw new Error("vael:concurrency allSettled with vael:results failed");
}
"#)
    .expect("concurrency feature");
}

#[test]
#[cfg(not(feature = "vael-concurrency"))]
fn concurrency_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:concurrency") || list.includes("concurrency")) {
    throw new Error(`concurrency is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:concurrency") !== undefined || Vael.getBuiltInModule("concurrency") !== undefined) {
    throw new Error("concurrency registry entry is still present");
}
let imported = false;
try {
    await import("vael:concurrency");
    imported = true;
} catch {}
if (imported) throw new Error("vael:concurrency was importable while disabled");
"#)
    .expect("concurrency absent");
}

#[test]
#[cfg(feature = "vael-resilience")]
fn resilience_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:resilience", "vael:resilience/http"]) {
    if (!list.includes(spec)) {
        throw new Error(`${spec} is missing from the list: ${JSON.stringify(list)}`);
    }
    const bare = spec.slice("vael:".length);
    if (list.includes(bare) || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`bare ${bare} leaked into list/registry`);
    }
    const reg = Vael.getBuiltInModule(spec);
    if (reg === undefined || typeof reg !== "object" || !Object.isFrozen(reg)) {
        throw new Error(`${spec} registry object is missing or unfrozen`);
    }
}
const resNs = await import("vael:resilience");
const resReg = Vael.getBuiltInModule("vael:resilience");
if (resNs === resReg || "default" in resNs || resNs.Pipeline !== resReg.Pipeline) {
    throw new Error("vael:resilience namespace/registry mismatch");
}
const httpNs = await import("vael:resilience/http");
const httpReg = Vael.getBuiltInModule("vael:resilience/http");
if (httpNs === httpReg || "default" in httpNs || httpNs.retryStatus !== httpReg.retryStatus) {
    throw new Error("vael:resilience/http namespace/registry mismatch");
}
if (!httpNs.mayRetryMethod("GET") || !httpNs.retryStatus(503)) {
    throw new Error("vael:resilience/http predicates failed");
}
"#)
    .expect("resilience feature");
}

#[test]
#[cfg(not(feature = "vael-resilience"))]
fn resilience_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:resilience", "vael:resilience/http", "resilience", "resilience/http"]) {
    if (list.includes(spec)) {
        throw new Error(`${spec} is still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} registry object is still present`);
    }
}
for (const spec of ["vael:resilience", "vael:resilience/http"]) {
    let imported = false;
    try {
        await import(spec);
        imported = true;
    } catch {}
    if (imported) throw new Error(`${spec} was importable while disabled`);
}
"#)
    .expect("resilience absent");
}

#[test]
#[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
fn win32_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of [
    "vael:win32/accounts",
    "vael:win32/cred",
    "vael:win32/env",
    "vael:win32/pe",
    "vael:win32/registry",
    "vael:win32/scheduler",
    "vael:win32/service",
    "vael:win32/shortcut",
]) {
    if (!list.includes(spec)) {
        throw new Error(`${spec} is missing from module list: ${JSON.stringify(list)}`);
    }
    const modObj = Vael.getBuiltInModule(spec);
    if (!modObj || typeof modObj !== "object" || !Object.isFrozen(modObj)) {
        throw new Error(`${spec} registry object invalid`);
    }
    const ns = await import(spec);
    if (typeof ns.isAvailable !== "function") {
        throw new Error(`${spec} missing isAvailable()`);
    }
}
const { parseRegistryPath } = await import("vael:win32/registry");
const parsed = parseRegistryPath("HKCU\\Software\\VaelJS");
if (parsed.root !== "HKCU" || parsed.subkey !== "Software\\VaelJS") {
    throw new Error(`unexpected parseRegistryPath result: ${JSON.stringify(parsed)}`);
}
const { buildTaskXml, parseTaskXml } = await import("vael:win32/scheduler");
const xml = buildTaskXml({
    name: "\\Vael\\Test",
    command: "C:\\Tools\\app.exe",
    trigger: { kind: "at-startup" },
});
const parsedTask = parseTaskXml("\\Vael\\Test", xml);
if (parsedTask.command !== "C:\\Tools\\app.exe" || parsedTask.name !== "\\Vael\\Test") {
    throw new Error(`unexpected parseTaskXml result: ${JSON.stringify(parsedTask)}`);
}
"#)
    .expect("win32 feature");
}

#[test]
#[cfg(all(feature = "vael-win32-pe", not(feature = "vael-win32")))]
fn win32_pe_only_exposes_pe_without_host_win32_modules() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:win32/pe")) {
    throw new Error(`vael:win32/pe missing in vael-win32-pe build: ${JSON.stringify(list)}`);
}
for (const hostSpec of [
    "vael:win32/accounts",
    "vael:win32/cred",
    "vael:win32/env",
    "vael:win32/registry",
    "vael:win32/scheduler",
    "vael:win32/service",
    "vael:win32/shortcut",
]) {
    if (list.includes(hostSpec) || Vael.getBuiltInModule(hostSpec) !== undefined) {
        throw new Error(`${hostSpec} must be absent in vael-win32-pe-only build`);
    }
    let imported = false;
    try {
        await import(hostSpec);
        imported = true;
    } catch {}
    if (imported) throw new Error(`${hostSpec} was importable in vael-win32-pe-only build`);
}
const pe = await import("vael:win32/pe");
if (typeof pe.parseVersionInfo !== "function" || pe.isAvailable() !== false) {
    throw new Error("vael:win32/pe contract mismatch in vael-win32-pe build");
}
"#)
    .expect("win32-pe-only feature");
}

#[test]
#[cfg(not(any(feature = "vael-win32", feature = "vael-win32-pe")))]
fn win32_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of [
    "vael:win32/accounts",
    "vael:win32/cred",
    "vael:win32/env",
    "vael:win32/pe",
    "vael:win32/registry",
    "vael:win32/scheduler",
    "vael:win32/service",
    "vael:win32/shortcut",
]) {
    if (list.includes(spec)) {
        throw new Error(`${spec} is still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} registry object is still present`);
    }
    let imported = false;
    try {
        await import(spec);
        imported = true;
    } catch {}
    if (imported) throw new Error(`${spec} was importable while disabled`);
}
"#)
    .expect("win32 absent");
}

#[test]
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
fn darwin_plist_is_present_when_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:darwin/plist")) {
    throw new Error(`vael:darwin/plist missing: ${JSON.stringify(list)}`);
}
const mod = await import("vael:darwin/plist");
if (mod.isAvailable() !== true) throw new Error("plist must report available");
const xml = mod.stringifyXml({ hello: "world", ok: true, count: 42 });
const parsed = mod.parse(xml);
if (parsed.hello !== "world" || parsed.ok !== true || parsed.count !== 42) {
    throw new Error("plist round-trip mismatch");
}
const bin = mod.encodeBinary(parsed);
const parsedBin = mod.parse(bin);
if (parsedBin.hello !== "world" || parsedBin.ok !== true || parsedBin.count !== 42) {
    throw new Error("bplist round-trip mismatch");
}
"#)
    .expect("darwin plist feature");
}

#[test]
#[cfg(all(feature = "vael-darwin-plist", not(feature = "vael-darwin")))]
fn darwin_plist_only_excludes_keychain_and_launchd() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const hostSpec of ["vael:darwin/keychain", "vael:darwin/launchd"]) {
    if (list.includes(hostSpec) || Vael.getBuiltInModule(hostSpec) !== undefined) {
        throw new Error(`${hostSpec} leaked in plist-only build`);
    }
    let imported = false;
    try { await import(hostSpec); imported = true; } catch {}
    if (imported) throw new Error(`${hostSpec} importable in plist-only build`);
}
"#)
    .expect("darwin plist-only isolation");
}

#[test]
#[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
fn unix_modules_are_present_when_enabled() {
    run(r#"
for (const spec of ["vael:unix/rlimit", "vael:unix/signals", "vael:unix/user"]) {
    if (!Vael.getBuiltInModulesList().includes(spec)) throw new Error(`missing ${spec}`);
    const ns = await import(spec);
    if (typeof ns.isAvailable !== "function") throw new Error(`${spec}.isAvailable missing`);
}
"#)
    .expect("unix feature");
}

#[test]
#[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
fn linux_modules_are_present_when_enabled() {
    run(r#"
for (const spec of ["vael:linux/keyring", "vael:linux/libsecret", "vael:linux/mounts", "vael:linux/systemd"]) {
    if (!Vael.getBuiltInModulesList().includes(spec)) throw new Error(`missing ${spec}`);
    const ns = await import(spec);
    if (typeof ns.isAvailable !== "function") throw new Error(`${spec}.isAvailable missing`);
}
"#)
    .expect("linux feature");
}

#[test]
#[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
fn freebsd_modules_are_present_when_enabled() {
    run(r#"
for (const spec of ["vael:freebsd/jails", "vael:freebsd/rc"]) {
    if (!Vael.getBuiltInModulesList().includes(spec)) throw new Error(`missing ${spec}`);
    const ns = await import(spec);
    if (typeof ns.isAvailable !== "function") throw new Error(`${spec}.isAvailable missing`);
}
"#)
    .expect("freebsd feature");
}

#[test]
#[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
fn os_facades_are_present_when_enabled() {
    run(r#"
for (const spec of ["vael:os/keyring", "vael:os/service"]) {
    if (!Vael.getBuiltInModulesList().includes(spec)) throw new Error(`missing ${spec}`);
    const ns = await import(spec);
    if (typeof ns.isAvailable !== "function") throw new Error(`${spec}.isAvailable missing`);
}
"#)
    .expect("os facades feature");
}

#[test]
#[cfg(feature = "vael-html")]
fn html_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:html")) throw new Error("vael:html missing from list");
if (list.includes("html")) throw new Error("bare html name listed");
const reg = Vael.getBuiltInModule("vael:html");
if (!reg || Object.getPrototypeOf(reg) !== null || !Object.isFrozen(reg)) {
    throw new Error("vael:html must be frozen null-prototype");
}
if (Vael.getBuiltInModule("html") !== undefined) {
    throw new Error("bare html accepted by registry");
}
const ns = await import("vael:html");
if (ns === reg || "default" in ns || ns.parse !== reg.parse || ns.HtmlDocument !== reg.HtmlDocument) {
    throw new Error("vael:html namespace/registry mismatch");
}
using doc = ns.parse("<p class='ok'>hello</p>");
if (doc.querySelector("p.ok")?.textContent !== "hello") {
    throw new Error("vael:html parse/querySelector failed");
}
// Unclosed documents that become unreachable must be reclaimed by Drop + GC
// before hitting MAX_OPEN_DOCUMENTS (4096).
for (let i = 0; i < 4200; i++) {
    const tmp = ns.parse(`<p>${i}</p>`);
    if (!tmp.querySelector("p")) throw new Error("missing p");
}
"#)
    .expect("html feature");
}

#[test]
#[cfg(not(feature = "vael-html"))]
fn html_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:html") || list.includes("html") || Vael.getBuiltInModule("vael:html") !== undefined) {
    throw new Error("vael:html still present while disabled");
}
let imported = false;
try { await import("vael:html"); imported = true; } catch {}
if (imported) throw new Error("vael:html importable while disabled");
"#)
    .expect("html absent");
}

#[cfg(not(all(feature = "vael-s3", not(target_arch = "wasm32"))))]
#[test]
fn s3_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:s3")) {
    throw new Error(`vael:s3 leaked into module list: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:s3") !== undefined) {
    throw new Error("Vael.getBuiltInModule('vael:s3') must be undefined when disabled");
}
let imported = false;
try {
    await import("vael:s3");
    imported = true;
} catch {
    // Expected when vael-s3 is disabled.
}
if (imported) {
    throw new Error("import('vael:s3') succeeded while vael-s3 feature was disabled");
}
"#)
    .expect("s3 absent");
}

#[test]
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
fn otel_present_when_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:otel")) throw new Error("otel missing");
if (Vael.getBuiltInModule("vael:otel") === undefined) throw new Error("otel registry missing");
const ns = await import("vael:otel");
if (ns.configureOtel === undefined) throw new Error("otel namespace missing");
"#)
    .unwrap();
}

#[test]
#[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
fn otel_absent_when_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:otel")) throw new Error("otel listed");
if (Vael.getBuiltInModule("vael:otel") !== undefined) throw new Error("otel registered");
let imported = false;
try { await import("vael:otel"); imported = true; } catch {}
if (imported) throw new Error("otel importable");
"#)
    .unwrap();
}

/// Lite FreeBSD `AbortSignal` brand hook without `vael-fs`: the
/// sealed `signalState` hook is stored on `VaelState` whenever
/// `node-compat` is enabled, and validation never reads a mutable
/// global. Compiled only in the no-`vael-fs` feature union; in
/// default builds (`vael-fs` on) this test is cfg'd out.
#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "vael-freebsd",
    feature = "node-compat",
    not(feature = "vael-fs"),
    not(feature = "virtual-fs")
))]
#[test]
fn freebsd_abort_signal_brand_hook_without_vael_fs() {
    run(
        r#"
        const rc = await import("vael:freebsd/rc");
        async function startErr(signal) {
            try { await rc.start("sshd", { signal }); return null; }
            catch (e) { return e; }
        }
        // Genuine, non-aborted signal is accepted (brand-check
        // passes; on a non-FreeBSD host dispatch then fails with
        // VAEL_UNSUPPORTED_PLATFORM, never a TypeError).
        const c = new AbortController();
        const okErr = await startErr(c.signal);
        if (!okErr || okErr instanceof TypeError) {
            throw new Error("genuine AbortSignal must be accepted, got " + okErr);
        }
        if (okErr.code !== "VAEL_UNSUPPORTED_PLATFORM") {
            throw new Error("expected unsupported-platform dispatch, got " + okErr.code);
        }
        // Genuine aborted signal yields AbortError.
        const c2 = new AbortController();
        c2.abort();
        const abortedErr = await startErr(c2.signal);
        if (!abortedErr || abortedErr.code !== "AbortError") {
            throw new Error("aborted AbortSignal must yield AbortError, got " + abortedErr);
        }
        // Forged/Proxy/plain-object signals fail closed (TypeError).
        const fakes = [
            Object.create(AbortSignal.prototype),
            { aborted: false },
            new Proxy(new AbortController().signal, {}),
        ];
        for (const fake of fakes) {
            const err = await startErr(fake);
            if (!err || !(err instanceof TypeError)) {
                throw new Error("forged AbortSignal must fail closed with TypeError, got " + err);
            }
        }
        // Replacing the mutable AbortSignal global afterwards must
        // not affect validation (no global is read).
        const realSignal = globalThis.AbortSignal;
        try { globalThis.AbortSignal = class {}; } catch {}
        const afterErr = await startErr(c.signal);
        try { globalThis.AbortSignal = realSignal; } catch {}
        if (!afterErr || afterErr instanceof TypeError) {
            throw new Error("genuine AbortSignal must work after global replacement, got " + afterErr);
        }
        "#,
    )
    .unwrap();
}

#[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
#[test]
fn blocked_log_file_or_fs_blocks_file_provider_even_via_vael_log() {
    for blocked in ["vael:log/file", "vael:fs"] {
        let options = RuntimeOptions::new().with_blocked_builtins(vec![blocked.to_owned()]);
        let mut runtime = Runtime::with_options(options).expect("runtime");
        runtime
            .run_source(
                "blocked-log-file.js",
                r#"
import { FileProvider, createFileLogger } from "vael:log";
let code1 = null;
try { new FileProvider({ path: "blocked.log" }); } catch (err) { code1 = err.code; }
if (code1 !== "VAEL_LOG_FILE_UNSUPPORTED") throw new Error(`FileProvider code ${code1}`);
let code2 = null;
try { createFileLogger({ path: "blocked.log" }); } catch (err) { code2 = err.code; }
if (code2 !== "VAEL_LOG_FILE_UNSUPPORTED") throw new Error(`createFileLogger code ${code2}`);
let mod = null;
try { mod = await import("vael:log/file"); } catch {}
if (mod !== null) {
    let code3 = null;
    try { new mod.FileProvider({ path: "blocked.log" }); } catch (err) { code3 = err.code; }
    if (code3 !== "VAEL_LOG_FILE_UNSUPPORTED") throw new Error(`vael:log/file code ${code3}`);
}
"#,
            )
            .expect("blocked log/file policy gates FileProvider via vael:log");
    }
}
