//! Feature-surface tests for the shared `chars` and `strings` modules and the
//! dependent `slices` module.
//!
//! The full V8 suite runs with the default features. These tests are intended
//! for the feature matrix: `--no-default-features`, one feature at a time, and
//! the default set. A disabled module must disappear
//! from the loader, the registry, and the introspection list, and its source
//! must not remain in the evaluated shim. Only canonical `vael:` specifiers are
//! importable and registry keys.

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
#[cfg(feature = "vael-slices")]
fn slices_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:slices")) {
    throw new Error(`slices is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("slices")) {
    throw new Error(`a bare slices name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:slices");
if (registry === undefined || typeof registry !== "object") {
    throw new Error("the slices registry object is missing");
}
if (Vael.getBuiltInModule("slices") !== undefined) {
    throw new Error("the registry accepted a bare slices name");
}
const namespace = await import("vael:slices");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.Slice !== registry.Slice) {
    throw new Error("the namespace class is not the registry class");
}
const view = new namespace.Slice([1, 2, 3], 1, 3);
if (view.length !== 2 || view.at(0) !== 2) throw new Error("Slice did not alias the target");
if (namespace.CharSlice !== registry.CharSlice) {
    throw new Error("the chars-dependent CharSlice is not the registry class");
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
if (Vael.getBuiltInModule("vael:slices") !== undefined) {
    throw new Error("the canonical slices registry object is still present");
}
if (Vael.getBuiltInModule("slices") !== undefined) {
    throw new Error("a bare slices name returned a module");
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
if (namespace.render !== registry.render) {
    throw new Error("the namespace export is not the registry function");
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
#[cfg(feature = "vael-db")]
fn db_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:db")) {
    throw new Error(`db is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("db")) {
    throw new Error(`a bare db name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:db");
if (registry === undefined || typeof registry !== "object") {
    throw new Error("the db registry object is missing");
}
if (Vael.getBuiltInModule("db") !== undefined) {
    throw new Error("the registry accepted a bare db name");
}
const namespace = await import("vael:db");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.openSqlite !== registry.openSqlite) {
    throw new Error("the namespace export is not the registry function");
}
if (!list.includes("vael:db/migrate")) {
    throw new Error(`db/migrate is missing from the list: ${JSON.stringify(list)}`);
}
const migRegistry = Vael.getBuiltInModule("vael:db/migrate");
if (migRegistry === undefined || typeof migRegistry !== "object") {
    throw new Error("the db/migrate registry object is missing");
}
if (Vael.getBuiltInModule("db/migrate") !== undefined) {
    throw new Error("the registry accepted a bare db/migrate name");
}
const migNamespace = await import("vael:db/migrate");
if (migNamespace === migRegistry) {
    throw new Error("the db/migrate ES module namespace must be distinct from the registry object");
}
if (migNamespace.up !== migRegistry.up) {
    throw new Error("the db/migrate namespace export is not the registry function");
}
"#)
    .expect("db feature");
}

#[test]
#[cfg(not(feature = "vael-db"))]
fn db_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:db") || list.includes("db") || list.includes("vael:db/migrate") || list.includes("db/migrate")) {
    throw new Error(`db is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:db") !== undefined || Vael.getBuiltInModule("vael:db/migrate") !== undefined) {
    throw new Error("the canonical db registry object is still present");
}
if (Vael.getBuiltInModule("db") !== undefined || Vael.getBuiltInModule("db/migrate") !== undefined) {
    throw new Error("a bare db name returned a module");
}
let imported = false;
try {
    await import("vael:db");
    imported = true;
} catch {
    // Expected: the loader has no db entry.
}
if (imported) throw new Error("vael:db was importable while disabled");
let importedMigrate = false;
try {
    await import("vael:db/migrate");
    importedMigrate = true;
} catch {
    // Expected: the loader has no db/migrate entry.
}
if (importedMigrate) throw new Error("vael:db/migrate was importable while disabled");
"#)
    .expect("db absent");
}

#[test]
#[cfg(feature = "node-compat")]
fn node_compat_exposes_canonical_modules_in_the_vael_registry() {
    run(r#"
const list = Vael.getBuiltInModulesList();
const nodePath = await import("node:path");
if (!list.includes("node:path") || Vael.getBuiltInModule("node:path") !== nodePath.default) {
    throw new Error("Vael must list node:path and return its ESM default");
}
if (list.includes("path") || Vael.getBuiltInModule("path") !== undefined) {
    throw new Error("The bare path alias must not appear in the Vael registry");
}
if (nodePath.posix.join("a", "b") !== "a/b") {
    throw new Error("node:path failed");
}
let bareImported = false;
try {
    await import("path");
    bareImported = true;
} catch {
    // Expected: bare name never aliases node: or vael:.
}
if (bareImported) throw new Error("bare \"path\" was importable");
"#)
    .expect("node-compat feature enabled");
}

#[test]
#[cfg(not(feature = "node-compat"))]
fn node_compat_is_absent_when_its_feature_is_disabled() {
    run(r#"
if (Vael.getBuiltInModule("node:path") !== undefined) {
    throw new Error("Vael.getBuiltInModule(\"node:path\") returned a module");
}
for (const spec of ["node:path", "node:fs", "node:fs/promises", "node:process"]) {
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
    .expect("node-compat absent");
}

#[test]
#[cfg(feature = "vael-http")]
fn http_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:http")) {
    throw new Error(`http is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("http")) {
    throw new Error(`a bare http name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:http");
if (registry === undefined || typeof registry !== "object") {
    throw new Error("the http registry object is missing");
}
if (Vael.getBuiltInModule("http") !== undefined) {
    throw new Error("the registry accepted a bare http name");
}
const namespace = await import("vael:http");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.createRouter !== registry.createRouter || namespace.serve !== registry.serve) {
    throw new Error("the namespace export is not the registry function");
}
const mux = namespace.createRouter().get("/ping", () => namespace.json({ pong: true }));
const res = await mux.fetch("/ping");
if (res.status !== 200 || res.json().pong !== true) {
    throw new Error("vael:http mux.fetch failed");
}
"#)
    .expect("http feature");
}

#[test]
#[cfg(not(feature = "vael-http"))]
fn http_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:http") || list.includes("http")) {
    throw new Error(`http is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:http") !== undefined) {
    throw new Error("the canonical http registry object is still present");
}
if (Vael.getBuiltInModule("http") !== undefined) {
    throw new Error("a bare http name returned a module");
}
let imported = false;
try {
    await import("vael:http");
    imported = true;
} catch {
    // Expected: the loader has no http entry.
}
if (imported) throw new Error("vael:http was importable while disabled");
"#)
    .expect("http absent");
}

#[test]
#[cfg(feature = "vael-fetch")]
fn fetch_is_present_when_its_feature_is_enabled() {
    run(r#"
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
if (globalThis.fetch === namespace.fetch) {
    throw new Error("globalThis.fetch must remain distinct from vael:fetch");
}
if (namespace.fetch !== registry.fetch || namespace.fetchSync !== registry.fetchSync) {
    throw new Error("the namespace export is not the registry function");
}
if (namespace.download !== registry.download || namespace.downloadSync !== registry.downloadSync) {
    throw new Error("the namespace download export is not the registry function");
}
if (namespace.FetchError !== registry.FetchError) {
    throw new Error("the namespace FetchError export is not the registry class");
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
if (Vael.getBuiltInModule("vael:fetch") !== undefined) {
    throw new Error("the canonical fetch registry object is still present");
}
if (Vael.getBuiltInModule("fetch") !== undefined) {
    throw new Error("a bare fetch name returned a module");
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
if (namespace.Command !== registry.Command || namespace.exec !== registry.exec) {
    throw new Error("the namespace export is not the registry export");
}
if (namespace.lockFile !== registry.lockFile || namespace.which !== registry.which) {
    throw new Error("the namespace lockFile/which export is not the registry export");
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
if (Vael.getBuiltInModule("vael:exec") !== undefined) {
    throw new Error("the canonical exec registry object is still present");
}
if (Vael.getBuiltInModule("exec") !== undefined) {
    throw new Error("a bare exec name returned a module");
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
#[cfg(feature = "vael-ansi")]
fn ansi_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:ansi")) {
    throw new Error(`ansi is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("ansi")) {
    throw new Error(`a bare ansi name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:ansi");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the ansi registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("ansi") !== undefined) {
    throw new Error("the registry accepted a bare ansi name");
}
const namespace = await import("vael:ansi");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if (namespace.red !== registry.red || namespace.detectColorLevel !== registry.detectColorLevel) {
    throw new Error("the namespace export is not the registry function");
}
if (namespace.stripAnsi(namespace.red("ok")) !== "ok") {
    throw new Error("vael:ansi stripAnsi/red round-trip failed");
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
if (Vael.getBuiltInModule("vael:ansi") !== undefined) {
    throw new Error("the canonical ansi registry object is still present");
}
if (Vael.getBuiltInModule("ansi") !== undefined) {
    throw new Error("a bare ansi name returned a module");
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
fn fmt_is_present_when_its_feature_is_enabled() {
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
        throw new Error(`${spec} is missing from the list: ${JSON.stringify(list)}`);
    }
    const bare = spec.slice("vael:".length);
    if (list.includes(bare)) {
        throw new Error(`a bare ${bare} name is listed: ${JSON.stringify(list)}`);
    }
    const registry = Vael.getBuiltInModule(spec);
    if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
        throw new Error(`${spec} registry object is missing or unfrozen`);
    }
    if (Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`the registry accepted bare name ${bare}`);
    }
    const namespace = await import(spec);
    if (namespace === registry) {
        throw new Error(`${spec} ES module namespace must be distinct from the registry object`);
    }
}
const fmt = await import("vael:fmt");
if (fmt.sprintf("%s:%d", "n", 7) !== "n:7") {
    throw new Error("vael:fmt sprintf failed");
}
const bytes = await import("vael:fmt/bytes");
if (bytes.format(1000) !== "1 kB") {
    throw new Error(`vael:fmt/bytes format failed: ${bytes.format(1000)}`);
}
const duration = await import("vael:fmt/duration");
if (typeof duration.format(1500) !== "string") {
    throw new Error("vael:fmt/duration format failed");
}
"#)
    .expect("fmt feature");
}

#[test]
#[cfg(not(feature = "vael-fmt"))]
fn fmt_is_absent_when_its_feature_is_disabled() {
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
    const bare = spec.slice("vael:".length);
    if (list.includes(spec) || list.includes(bare)) {
        throw new Error(`${spec} is still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`${spec} registry entry is still present`);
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
if (!list.includes("vael:archive")) {
    throw new Error(`archive is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("archive")) {
    throw new Error(`a bare archive name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:archive");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the archive registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("archive") !== undefined) {
    throw new Error("the registry accepted a bare archive name");
}
const namespace = await import("vael:archive");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if ("default" in namespace) {
    throw new Error("vael:archive must not have a default export");
}
if (namespace.packBytesSync !== registry.packBytesSync || namespace.ArchiveError !== registry.ArchiveError) {
    throw new Error("the namespace export is not the registry export");
}
if (namespace.detectFormat("hello.tar.zst") !== "tar.zst") {
    throw new Error("vael:archive detectFormat failed");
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
if (Vael.getBuiltInModule("vael:archive") !== undefined) {
    throw new Error("the canonical archive registry object is still present");
}
if (Vael.getBuiltInModule("archive") !== undefined) {
    throw new Error("a bare archive name returned a module");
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
#[cfg(feature = "vael-keepass")]
fn keepass_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:keepass")) {
    throw new Error(`keepass is missing from the list: ${JSON.stringify(list)}`);
}
if (list.includes("keepass")) {
    throw new Error(`a bare keepass name is listed: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:keepass");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the keepass registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("keepass") !== undefined) {
    throw new Error("the registry accepted a bare keepass name");
}
const namespace = await import("vael:keepass");
if (namespace === registry) {
    throw new Error("the ES module namespace must be distinct from the registry object");
}
if ("default" in namespace) {
    throw new Error("vael:keepass must not have a default export");
}
if (namespace.create !== registry.create || namespace.KeePassError !== registry.KeePassError) {
    throw new Error("the namespace export is not the registry export");
}
const db = namespace.create({ name: "vault" });
if (typeof db.meta().name !== "string") throw new Error("vael:keepass create/meta failed");
db.close();
"#)
    .expect("keepass feature");
}

#[test]
#[cfg(not(feature = "vael-keepass"))]
fn keepass_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:keepass") || list.includes("keepass")) {
    throw new Error(`keepass is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:keepass") !== undefined) {
    throw new Error("the canonical keepass registry object is still present");
}
if (Vael.getBuiltInModule("keepass") !== undefined) {
    throw new Error("a bare keepass name returned a module");
}
let imported = false;
try {
    await import("vael:keepass");
    imported = true;
} catch {
    // Expected: the loader has no keepass entry.
}
if (imported) throw new Error("vael:keepass was importable while disabled");
"#)
    .expect("keepass absent");
}

#[test]
#[cfg(feature = "vael-redis")]
fn redis_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:redis")) {
    throw new Error(`redis is missing from the list: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:redis");
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the redis registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("redis") !== undefined) {
    throw new Error("the registry accepted a bare redis name");
}
const ns = await import("vael:redis");
if (ns === registry || ns.connect !== registry.connect || ns.RedisError !== registry.RedisError) {
    throw new Error("vael:redis namespace/registry mismatch");
}
"#)
    .expect("redis feature");
}

#[test]
#[cfg(not(feature = "vael-redis"))]
fn redis_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:redis") || list.includes("redis")) {
    throw new Error(`redis is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:redis") !== undefined || Vael.getBuiltInModule("redis") !== undefined) {
    throw new Error("redis registry entry is still present");
}
let imported = false;
try { await import("vael:redis"); imported = true; } catch {}
if (imported) throw new Error("vael:redis was importable while disabled");
"#)
    .expect("redis absent");
}

#[test]
#[cfg(feature = "vael-nats")]
fn nats_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:nats")) {
    throw new Error(`nats is missing from the list: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:nats");
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the nats registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("nats") !== undefined) {
    throw new Error("the registry accepted a bare nats name");
}
const ns = await import("vael:nats");
if (ns === registry || ns.connect !== registry.connect || ns.NatsError !== registry.NatsError) {
    throw new Error("vael:nats namespace/registry mismatch");
}
"#)
    .expect("nats feature");
}

#[test]
#[cfg(not(feature = "vael-nats"))]
fn nats_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:nats") || list.includes("nats")) {
    throw new Error(`nats is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:nats") !== undefined || Vael.getBuiltInModule("nats") !== undefined) {
    throw new Error("nats registry entry is still present");
}
let imported = false;
try { await import("vael:nats"); imported = true; } catch {}
if (imported) throw new Error("vael:nats was importable while disabled");
"#)
    .expect("nats absent");
}

#[test]
#[cfg(feature = "vael-amqp")]
fn amqp_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:amqp")) {
    throw new Error(`amqp is missing from the list: ${JSON.stringify(list)}`);
}
const registry = Vael.getBuiltInModule("vael:amqp");
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the amqp registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("amqp") !== undefined) {
    throw new Error("the registry accepted a bare amqp name");
}
const ns = await import("vael:amqp");
if (ns === registry || ns.connect !== registry.connect || ns.AmqpError !== registry.AmqpError) {
    throw new Error("vael:amqp namespace/registry mismatch");
}
"#)
    .expect("amqp feature");
}

#[test]
#[cfg(not(feature = "vael-amqp"))]
fn amqp_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:amqp") || list.includes("amqp")) {
    throw new Error(`amqp is still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:amqp") !== undefined || Vael.getBuiltInModule("amqp") !== undefined) {
    throw new Error("amqp registry entry is still present");
}
let imported = false;
try { await import("vael:amqp"); imported = true; } catch {}
if (imported) throw new Error("vael:amqp was importable while disabled");
"#)
    .expect("amqp absent");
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
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the error registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("error") !== undefined) {
    throw new Error("the registry accepted a bare error name");
}
const ns = await import("vael:error");
if (ns === registry || ns.TaggedError !== registry.TaggedError || ns.Panic !== registry.Panic) {
    throw new Error("vael:error namespace/registry mismatch");
}
if ("default" in ns) {
    throw new Error("vael:error must not have a default export");
}
const E = ns.TaggedError("FeatureErr", { code: "VAEL_FEAT_ERR" });
const err = new E();
if (!(err instanceof Error) || !ns.isTaggedError(err, "FeatureErr") || err.code !== "VAEL_FEAT_ERR") {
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
try { await import("vael:error"); imported = true; } catch {}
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
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the results registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("results") !== undefined) {
    throw new Error("the registry accepted a bare results name");
}
const ns = await import("vael:results");
if (ns === registry || ns.ok !== registry.ok || ns.fail !== registry.fail) {
    throw new Error("vael:results namespace/registry mismatch");
}
if ("default" in ns) {
    throw new Error("vael:results must not have a default export");
}
const res = ns.ok(42);
if ("then" in res || !res.ok || res.value !== 42) {
    throw new Error("vael:results ok(42) failed");
}
const [err, val] = res.tuple;
if (err !== null || val !== 42) {
    throw new Error("vael:results tuple failed");
}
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
try { await import("vael:results"); imported = true; } catch {}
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
if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("the concurrency registry object is missing or unfrozen");
}
if (Vael.getBuiltInModule("concurrency") !== undefined) {
    throw new Error("the registry accepted a bare concurrency name");
}
const ns = await import("vael:concurrency");
if (ns === registry || ns.Scope !== registry.Scope || ns.sleep !== registry.sleep) {
    throw new Error("vael:concurrency namespace/registry mismatch");
}
if ("default" in ns) {
    throw new Error("vael:concurrency must not have a default export");
}
if (ns.hasTimers !== true) {
    throw new Error("vael:concurrency hasTimers must be true on V8");
}
await ns.sleep(1);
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
try { await import("vael:concurrency"); imported = true; } catch {}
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
    if (list.includes(bare)) {
        throw new Error(`a bare ${bare} name is listed: ${JSON.stringify(list)}`);
    }
    const registry = Vael.getBuiltInModule(spec);
    if (!registry || typeof registry !== "object" || !Object.isFrozen(registry)) {
        throw new Error(`${spec} registry object is missing or unfrozen`);
    }
    if (Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`the registry accepted bare name ${bare}`);
    }
    const ns = await import(spec);
    if (ns === registry) {
        throw new Error(`${spec} ES module namespace must be distinct from the registry object`);
    }
    if ("default" in ns) {
        throw new Error(`${spec} must not have a default export`);
    }
}
const res = await import("vael:resilience");
const http = await import("vael:resilience/http");
const t0 = res.SystemClock.nowMs();
if (typeof t0 !== "number" || !Number.isFinite(t0) || t0 < 0) {
    throw new Error(`unexpected SystemClock.nowMs(): ${t0}`);
}
if (!http.retryStatus(503) || http.retryStatus(400) || !http.mayRetryMethod("GET", false)) {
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
for (const spec of ["vael:resilience", "vael:resilience/http"]) {
    const bare = spec.slice("vael:".length);
    if (list.includes(spec) || list.includes(bare)) {
        throw new Error(`${spec} is still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`${spec} registry entry is still present`);
    }
    let imported = false;
    try { await import(spec); imported = true; } catch {}
    if (imported) throw new Error(`${spec} was importable while disabled`);
}
"#)
    .expect("resilience absent");
}

#[test]
#[cfg(feature = "vael-win32")]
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
        throw new Error(`${spec} missing from list: ${JSON.stringify(list)}`);
    }
    const bare = spec.slice("vael:".length);
    if (list.includes(bare) || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`bare ${bare} leaked into list/registry`);
    }
    const reg = Vael.getBuiltInModule(spec);
    if (!reg || Object.getPrototypeOf(reg) !== null || !Object.isFrozen(reg)) {
        throw new Error(`${spec} must be frozen null-prototype`);
    }
    const ns = await import(spec);
    if (ns === reg || "default" in ns || ns.isAvailable !== reg.isAvailable) {
        throw new Error(`${spec} namespace/registry mismatch`);
    }
}
"#)
    .expect("win32 feature");
}

#[test]
#[cfg(not(feature = "vael-win32"))]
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
    const bare = spec.slice("vael:".length);
    if (list.includes(spec) || list.includes(bare)) {
        throw new Error(`${spec} still listed: ${JSON.stringify(list)}`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined || Vael.getBuiltInModule(bare) !== undefined) {
        throw new Error(`${spec} registry entry still present`);
    }
    let imported = false;
    try { await import(spec); imported = true; } catch {}
    if (imported) throw new Error(`${spec} importable while disabled`);
}
"#)
    .expect("win32 absent");
}

#[test]
#[cfg(feature = "vael-unix")]
fn unix_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:unix/rlimit", "vael:unix/signals", "vael:unix/user"]) {
    if (!list.includes(spec)) throw new Error(`${spec} missing from list`);
    const reg = Vael.getBuiltInModule(spec);
    if (!reg || Object.getPrototypeOf(reg) !== null || !Object.isFrozen(reg)) {
        throw new Error(`${spec} must be frozen null-prototype`);
    }
    const ns = await import(spec);
    if (ns === reg || "default" in ns || ns.isAvailable !== reg.isAvailable) {
        throw new Error(`${spec} namespace/registry mismatch`);
    }
}
"#)
    .expect("unix feature");
}

#[test]
#[cfg(not(feature = "vael-unix"))]
fn unix_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:unix/rlimit", "vael:unix/signals", "vael:unix/user"]) {
    if (list.includes(spec) || Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} still present while disabled`);
    }
    let imported = false;
    try { await import(spec); imported = true; } catch {}
    if (imported) throw new Error(`${spec} importable while disabled`);
}
"#)
    .expect("unix absent");
}

#[test]
#[cfg(feature = "vael-linux")]
fn linux_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:linux/keyring", "vael:linux/libsecret", "vael:linux/mounts", "vael:linux/systemd"]) {
    if (!list.includes(spec)) throw new Error(`${spec} missing from list`);
    const reg = Vael.getBuiltInModule(spec);
    if (!reg || Object.getPrototypeOf(reg) !== null || !Object.isFrozen(reg)) {
        throw new Error(`${spec} must be frozen null-prototype`);
    }
    const ns = await import(spec);
    if (ns === reg || "default" in ns || ns.isAvailable !== reg.isAvailable) {
        throw new Error(`${spec} namespace/registry mismatch`);
    }
}
"#)
    .expect("linux feature");
}

#[test]
#[cfg(not(feature = "vael-linux"))]
fn linux_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:linux/keyring", "vael:linux/libsecret", "vael:linux/mounts", "vael:linux/systemd"]) {
    if (list.includes(spec) || Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} still present while disabled`);
    }
    let imported = false;
    try { await import(spec); imported = true; } catch {}
    if (imported) throw new Error(`${spec} importable while disabled`);
}
"#)
    .expect("linux absent");
}

#[test]
#[cfg(feature = "vael-darwin")]
fn darwin_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:darwin/keychain", "vael:darwin/launchd", "vael:darwin/plist"]) {
    if (!list.includes(spec)) throw new Error(`${spec} missing from list`);
    const reg = Vael.getBuiltInModule(spec);
    if (!reg || Object.getPrototypeOf(reg) !== null || !Object.isFrozen(reg)) {
        throw new Error(`${spec} must be frozen null-prototype`);
    }
    const ns = await import(spec);
    if (ns === reg || "default" in ns || ns.isAvailable !== reg.isAvailable) {
        throw new Error(`${spec} namespace/registry mismatch`);
    }
}
"#)
    .expect("darwin feature");
}

#[test]
#[cfg(not(feature = "vael-darwin"))]
fn darwin_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:darwin/keychain", "vael:darwin/launchd", "vael:darwin/plist"]) {
    if (list.includes(spec) || Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} still present while disabled`);
    }
    let imported = false;
    try { await import(spec); imported = true; } catch {}
    if (imported) throw new Error(`${spec} importable while disabled`);
}
"#)
    .expect("darwin absent");
}

#[test]
#[cfg(feature = "vael-freebsd")]
fn freebsd_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:freebsd/jails", "vael:freebsd/rc"]) {
    if (!list.includes(spec)) throw new Error(`${spec} missing from list`);
    const reg = Vael.getBuiltInModule(spec);
    if (!reg || Object.getPrototypeOf(reg) !== null || !Object.isFrozen(reg)) {
        throw new Error(`${spec} must be frozen null-prototype`);
    }
    const ns = await import(spec);
    if (ns === reg || "default" in ns || ns.isAvailable !== reg.isAvailable) {
        throw new Error(`${spec} namespace/registry mismatch`);
    }
}
"#)
    .expect("freebsd feature");
}

#[test]
#[cfg(not(feature = "vael-freebsd"))]
fn freebsd_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:freebsd/jails", "vael:freebsd/rc"]) {
    if (list.includes(spec) || Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} still present while disabled`);
    }
    let imported = false;
    try { await import(spec); imported = true; } catch {}
    if (imported) throw new Error(`${spec} importable while disabled`);
}
"#)
    .expect("freebsd absent");
}

#[test]
#[cfg(feature = "vael-os-facades")]
fn os_facades_are_present_when_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:os/keyring", "vael:os/service"]) {
    if (!list.includes(spec)) throw new Error(`${spec} missing from list`);
    const reg = Vael.getBuiltInModule(spec);
    if (!reg || Object.getPrototypeOf(reg) !== null || !Object.isFrozen(reg)) {
        throw new Error(`${spec} must be frozen null-prototype`);
    }
    const ns = await import(spec);
    if (ns === reg || "default" in ns || ns.isAvailable !== reg.isAvailable) {
        throw new Error(`${spec} namespace/registry mismatch`);
    }
}
"#)
    .expect("os facades feature");
}

#[test]
#[cfg(not(feature = "vael-os-facades"))]
fn os_facades_are_absent_when_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
for (const spec of ["vael:os/keyring", "vael:os/service"]) {
    if (list.includes(spec) || Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} still present while disabled`);
    }
    let imported = false;
    try { await import(spec); imported = true; } catch {}
    if (imported) throw new Error(`${spec} importable while disabled`);
}
"#)
    .expect("os facades absent");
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

#[test]
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
fn otel_is_present_when_its_feature_is_enabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:otel")) throw new Error(`otel missing: ${JSON.stringify(list)}`);
if (list.includes("otel")) throw new Error("bare otel listed");
const registry = Vael.getBuiltInModule("vael:otel");
if (registry === undefined || typeof registry !== "object" || !Object.isFrozen(registry)) {
    throw new Error("otel registry missing or unfrozen");
}
if (Vael.getBuiltInModule("otel") !== undefined) throw new Error("bare otel accepted");
const namespace = await import("vael:otel");
if (namespace.configureOtel !== registry.configureOtel) throw new Error("namespace differs");
"#)
    .expect("otel feature");
}

#[test]
#[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
fn otel_is_absent_when_its_feature_is_disabled() {
    run(r#"
const list = Vael.getBuiltInModulesList();
if (list.includes("vael:otel") || list.includes("otel")) {
    throw new Error(`otel still listed: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModule("vael:otel") !== undefined) {
    throw new Error("otel registry object present");
}
let imported = false;
try { await import("vael:otel"); imported = true; } catch {}
if (imported) throw new Error("otel importable while disabled");
"#)
    .expect("otel absent");
}
