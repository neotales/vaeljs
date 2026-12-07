//! Integration tests for `vael:os`, `vael:os/release`, and `vael:os/user`,
//! driven through `Runtime`.
//!
//! The JavaScript modules assert on their own and throw on failure, so a test
//! is one module plus the Rust call that runs it.

use std::fs;

use vaeljs_core::Runtime;

/// Runs a JavaScript module whose own assertions throw on failure.
fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn imports_are_cached_frozen_and_identity_shared() {
    run_js(
        r#"
import * as os from "vael:os";
import * as alias from "VAEL:os";

const registry = Vael.getBuiltInModule("vael:os");

if (os !== alias) throw new Error("os and VAEL:os namespaces differ");
if (alias !== (await import("vael:os"))) throw new Error("dynamic os namespace differs");
if (registry !== Vael.getBuiltInModule("vael:os")) throw new Error("registry lookup is not cached");
if (Object.isFrozen(registry) !== true) throw new Error("registry is not frozen");
if (Object.isExtensible(os) !== false) throw new Error("namespace is extensible");
if ("default" in os) throw new Error("unexpected default export");
if ("release" in os || "release" in registry) throw new Error("release must not be on vael:os");

const expected = [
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
const exported = Object.keys(os).sort();
const registered = Object.keys(registry).sort();
if (JSON.stringify(exported) !== JSON.stringify(expected)) {
    throw new Error(`unexpected exports: ${JSON.stringify(exported)}`);
}
if (JSON.stringify(exported) !== JSON.stringify(registered)) {
    throw new Error("module exports and registry properties differ");
}
for (const name of exported) {
    if (os[name] !== registry[name]) throw new Error(`${name} is not the registry value`);
}
if (typeof os.platform !== "string" || typeof os.arch !== "string") {
    throw new Error("unexpected export types");
}
if (os.platform.length === 0 || os.arch.length === 0) {
    throw new Error("a constant is empty");
}
for (const boolName of ["WINDOWS", "LINUX", "DARWIN", "FREEBSD", "UNIX"]) {
    if (typeof os[boolName] !== "boolean") throw new Error(`${boolName} must be boolean`);
}
for (const strName of ["EOL", "PATH_SEP", "DIR_SEP", "DEV_NULL", "EXE_EXT"]) {
    if (typeof os[strName] !== "string") throw new Error(`${strName} must be string`);
}

if (import.meta.resolve("vael:os") !== "vael:os") throw new Error("canonical os specifier");
if (import.meta.resolve("VAEL:os") !== "vael:os") throw new Error("scheme is not case-insensitive");

if (Vael.getBuiltInModule("os") !== undefined) {
    throw new Error("registry accepted a bare name");
}
let bareRejected = false;
try {
    await import("os");
} catch (error) {
    bareRejected = error instanceof TypeError;
}
if (!bareRejected) throw new Error("bare os import was accepted");
for (const name of ["os", "__vaelOs", "__VAEL_OS_PLATFORM__", "__VAEL_OS_ARCH__"]) {
    if (name in globalThis) throw new Error(`${name} leaked onto globalThis`);
}
"#,
    );
}

#[test]
fn exports_equal_the_normalized_build_target_constants() {
    let expected_platform = vaeljs_builtins::os::platform();
    let expected_arch = vaeljs_builtins::os::arch();
    let source = format!(
        r#"
import {{
    platform, arch, WINDOWS, LINUX, DARWIN, FREEBSD, UNIX,
    EOL, PATH_SEP, DIR_SEP, DEV_NULL, EXE_EXT
}} from "vael:os";
const registry = Vael.getBuiltInModule("vael:os");
if (platform !== {platform:?}) throw new Error(`platform: expected {platform:?}, got ${{platform}}`);
if (arch !== {arch:?}) throw new Error(`arch: expected {arch:?}, got ${{arch}}`);
if (WINDOWS !== {windows}) throw new Error("WINDOWS mismatch");
if (LINUX !== {linux}) throw new Error("LINUX mismatch");
if (DARWIN !== {darwin}) throw new Error("DARWIN mismatch");
if (FREEBSD !== {freebsd}) throw new Error("FREEBSD mismatch");
if (UNIX !== {unix}) throw new Error("UNIX mismatch");
if (EOL !== {eol:?}) throw new Error("EOL mismatch");
if (PATH_SEP !== {path_sep:?}) throw new Error("PATH_SEP mismatch");
if (DIR_SEP !== {dir_sep:?}) throw new Error("DIR_SEP mismatch");
if (DEV_NULL !== {dev_null:?}) throw new Error("DEV_NULL mismatch");
if (EXE_EXT !== {exe_ext:?}) throw new Error("EXE_EXT mismatch");
if (platform !== registry.platform || arch !== registry.arch) throw new Error("registry mismatch");
"#,
        platform = expected_platform,
        arch = expected_arch,
        windows = vaeljs_builtins::os::WINDOWS,
        linux = vaeljs_builtins::os::LINUX,
        darwin = vaeljs_builtins::os::DARWIN,
        freebsd = vaeljs_builtins::os::FREEBSD,
        unix = vaeljs_builtins::os::UNIX,
        eol = vaeljs_builtins::os::EOL,
        path_sep = vaeljs_builtins::os::PATH_SEP,
        dir_sep = vaeljs_builtins::os::DIR_SEP,
        dev_null = vaeljs_builtins::os::DEV_NULL,
        exe_ext = vaeljs_builtins::os::EXE_EXT,
    );
    run_js(&source);
}

#[test]
fn os_release_and_os_user_work_end_to_end() {
    run_js(
        r#"
import * as relMod from "vael:os/release";
import * as userMod from "vael:os/user";

if (relMod !== (await import("VAEL:os/release"))) throw new Error("os/release alias mismatch");
if (userMod !== (await import("VAEL:os/user"))) throw new Error("os/user alias mismatch");

const rel = relMod.release();
if (!Object.isFrozen(rel) || Object.getPrototypeOf(rel) !== null) {
    throw new Error("release() result must be frozen null-proto");
}
if (!Array.isArray(rel.idLike) || !Object.isFrozen(rel.idLike)) {
    throw new Error("idLike must be frozen array");
}
for (const k of [
    "id", "name", "prettyName", "version", "versionId", "displayVersion",
    "codename", "build", "ubr", "edition", "variant", "kernelVersion", "architecture"
]) {
    if (typeof rel[k] !== "string") throw new Error(`missing string field ${k}`);
}
const parsed = relMod.parseOsRelease('ID=ubuntu\nID_LIKE="debian"\nVERSION_ID="24.04"\n', "6.8.0");
if (parsed.id !== "ubuntu" || parsed.idLike[0] !== "debian" || parsed.kernelVersion !== "6.8.0") {
    throw new Error("parseOsRelease mismatch");
}
const plistXml = '<?xml version="1.0"?><plist version="1.0"><dict><key>ProductName</key><string>macOS</string><key>ProductVersion</key><string>15.2</string><key>ProductBuildVersion</key><string>24C101</string></dict></plist>';
const mac = relMod.parseSystemVersionPlist(plistXml);
if (mac.id !== "darwin" || mac.codename !== "Sequoia" || mac.build !== "24C101") {
    throw new Error("parseSystemVersionPlist mismatch");
}

const cur = userMod.current();
if (!Object.isFrozen(cur) || Object.getPrototypeOf(cur) !== null) {
    throw new Error("current() result must be frozen null-proto");
}
if (typeof cur.username !== "string" || cur.username.length === 0) {
    throw new Error("current().username must be non-empty");
}
const found = userMod.lookup(cur.username);
if (!found || found.username !== cur.username) {
    throw new Error("lookup(current.username) failed");
}
if (userMod.lookup("__vael_nonexistent_user_987654__") !== null) {
    throw new Error("missing user should return null");
}
if (userMod.lookupGroup("__vael_nonexistent_group_987654__") !== null) {
    throw new Error("missing group should return null");
}
const grps = userMod.groups();
if (!Array.isArray(grps) || !Object.isFrozen(grps) || grps.length === 0) {
    throw new Error("groups() must return non-empty frozen array");
}
if (typeof userMod.isElevated() !== "boolean") {
    throw new Error("isElevated() must return boolean");
}
"#,
    );
}

#[test]
fn frozen_values_resist_replacement() {
    run_js(
        r#"
import * as os from "vael:os";

for (const name of ["platform", "arch", "WINDOWS", "EOL"]) {
    let assignmentFailed = false;
    try {
        os[name] = "replaced";
    } catch (error) {
        assignmentFailed = error instanceof TypeError;
    }
    if (!assignmentFailed) throw new Error(`${name} assignment did not throw TypeError`);

    let redefineFailed = false;
    try {
        Object.defineProperty(Vael.getBuiltInModule("vael:os"), name, { value: "replaced" });
    } catch (error) {
        redefineFailed = error instanceof TypeError;
    }
    if (!redefineFailed) throw new Error(`${name} redefinition did not throw TypeError`);
}

if (os.platform === "replaced" || os.arch === "replaced") {
    throw new Error("a value was replaced");
}
"#,
    );
}

#[test]
fn lookup_ignores_replaced_intrinsics() {
    run_js(
        r#"
const os = Vael.getBuiltInModule("vael:os");
const originalGet = Map.prototype.get;
const originalFreeze = Object.freeze;
let replacedGetCalls = 0;
Map.prototype.get = function () {
    replacedGetCalls += 1;
    return "hijacked";
};
Object.freeze = () => "not frozen";
try {
    if (Vael.getBuiltInModule("vael:os") !== os) {
        throw new Error("known lookup did not return the cached module");
    }
    if (Vael.getBuiltInModule("missing") !== undefined) {
        throw new Error("unknown lookup exposed the registry");
    }
    if (os.platform !== Vael.getBuiltInModule("vael:os").platform) {
        throw new Error("lookup returned replaced values");
    }
} finally {
    Map.prototype.get = originalGet;
    Object.freeze = originalFreeze;
}
if (replacedGetCalls !== 0) throw new Error("lookup called the replaced Map.prototype.get");
if (Object.isFrozen(os) !== true) throw new Error("module is no longer frozen");
"#,
    );
}

#[test]
fn module_does_not_add_an_os_global() {
    run_js(
        r#"
import "vael:os";

for (const name of ["os", "__vaelOs", "__VAEL_OS_PLATFORM__", "__VAEL_OS_ARCH__"]) {
    if (name in globalThis) {
        throw new Error(`${name} was installed globally`);
    }
}
"#,
    );
}
