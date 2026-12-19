//! Integration tests for the `Vael` introspection surface.
//!
//! These run real ECMAScript modules through [`Runtime`], so they cover the
//! installed global, the registry, and the loader together. The JavaScript
//! modules assert on their own and throw on failure.
//!
//! The exact list is built from the enabled features, so this file runs in the
//! default build and in each reduced feature-matrix build. `feature_flags.rs`
//! additionally checks that a disabled module's source is absent.

use std::fs;

use vaeljs_core::Runtime;

/// Builds the JS array literal for the modules this build selected.
fn expected_specifiers() -> String {
    let mut entries = vec!["vael:age"];
    if cfg!(feature = "vael-amqp") {
        entries.push("vael:amqp");
    }
    if cfg!(feature = "vael-ansi") {
        entries.push("vael:ansi");
    }
    if cfg!(feature = "vael-archive") {
        entries.push("vael:archive");
    }
    entries.push("vael:assert");
    if cfg!(feature = "vael-chars") {
        entries.push("vael:chars");
    }
    if cfg!(feature = "vael-concurrency") {
        entries.push("vael:concurrency");
    }
    if cfg!(feature = "vael-config") {
        entries.push("vael:config");
        entries.push("vael:config/dotenv");
        entries.push("vael:config/env");
        entries.push("vael:config/json");
        entries.push("vael:config/jsonc");
        if cfg!(all(feature = "config-keepass", not(target_arch = "wasm32"))) {
            entries.push("vael:config/keepass");
        }
        entries.push("vael:config/map");
        entries.push("vael:config/toml");
        entries.push("vael:config/yaml");
    }
    entries.extend(["vael:console", "vael:cron", "vael:crypto"]);
    if cfg!(feature = "vael-darwin") {
        entries.extend([
            "vael:darwin/keychain",
            "vael:darwin/launchd",
            "vael:darwin/plist",
        ]);
    }
    if cfg!(feature = "vael-db") {
        entries.push("vael:db");
        entries.push("vael:db/migrate");
    }
    if cfg!(feature = "vael-dotenv") {
        entries.push("vael:dotenv");
    }
    if cfg!(feature = "vael-error") {
        entries.push("vael:error");
    }
    if cfg!(feature = "vael-exec") {
        entries.push("vael:exec");
        entries.extend([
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
        ]);
    }
    if cfg!(feature = "vael-fetch") {
        entries.push("vael:fetch");
    }
    if cfg!(feature = "vael-fmt") {
        entries.extend([
            "vael:fmt",
            "vael:fmt/bytes",
            "vael:fmt/duration",
            "vael:fmt/inspect",
            "vael:fmt/printf",
            "vael:fmt/strip-ansi-code",
        ]);
    }
    if cfg!(feature = "vael-freebsd") {
        entries.extend(["vael:freebsd/jails", "vael:freebsd/rc"]);
    }
    entries.extend(["vael:fs", "vael:fs/acl"]);
    if cfg!(feature = "vael-html") {
        entries.push("vael:html");
    }
    if cfg!(feature = "vael-http") {
        entries.push("vael:http");
    }
    if cfg!(feature = "vael-keepass") {
        entries.push("vael:keepass");
    }
    if cfg!(feature = "vael-linux") {
        entries.extend([
            "vael:linux/keyring",
            "vael:linux/libsecret",
            "vael:linux/mounts",
            "vael:linux/systemd",
        ]);
    }
    if cfg!(feature = "vael-log") {
        entries.push("vael:log");
    }
    if cfg!(all(feature = "vael-log", not(target_arch = "wasm32"))) {
        entries.push("vael:log/file");
    }
    if cfg!(feature = "vael-log") {
        entries.push("vael:log/json");
    }
    if cfg!(feature = "vael-metrics") {
        entries.push("vael:metrics");
    }
    if cfg!(feature = "vael-nats") {
        entries.push("vael:nats");
    }
    entries.extend(["vael:os", "vael:os/dirs"]);
    if cfg!(feature = "vael-env") {
        entries.push("vael:os/env");
    }
    if cfg!(feature = "vael-os-facades") {
        entries.push("vael:os/keyring");
    }
    entries.extend(["vael:os/proc", "vael:os/release"]);
    if cfg!(feature = "vael-os-facades") {
        entries.push("vael:os/service");
    }
    entries.extend(["vael:os/signals", "vael:os/sysinfo", "vael:os/user"]);
    if cfg!(all(feature = "vael-otel", not(target_arch = "wasm32"))) {
        entries.push("vael:otel");
    }
    entries.push("vael:path");
    if cfg!(feature = "vael-redis") {
        entries.push("vael:redis");
    }
    if cfg!(feature = "vael-resilience") {
        entries.extend(["vael:resilience", "vael:resilience/http"]);
    }
    if cfg!(feature = "vael-results") {
        entries.push("vael:results");
    }
    if cfg!(feature = "vael-s3") {
        entries.push("vael:s3");
    }
    if cfg!(feature = "vael-slices") {
        entries.push("vael:slices");
    }
    entries.extend(["vael:ssh", "vael:stdio"]);
    if cfg!(feature = "vael-strings") {
        entries.push("vael:strings");
    }
    if cfg!(feature = "vael-template") {
        entries.push("vael:template");
    }
    entries.push("vael:test");
    if cfg!(feature = "vael-trace") {
        entries.push("vael:trace");
    }
    if cfg!(feature = "vael-unix") {
        entries.extend(["vael:unix/rlimit", "vael:unix/signals", "vael:unix/user"]);
    }
    entries.extend(["vael:uuid", "vael:uuid/v4", "vael:uuid/v7"]);
    if cfg!(feature = "vael-win32") {
        entries.extend([
            "vael:win32/accounts",
            "vael:win32/cred",
            "vael:win32/env",
            "vael:win32/pe",
            "vael:win32/registry",
            "vael:win32/scheduler",
            "vael:win32/service",
            "vael:win32/shortcut",
        ]);
    }
    format!(
        "[{}]",
        entries
            .iter()
            .map(|entry| format!("\"{entry}\""))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Runs a JavaScript module whose own assertions throw on failure.
fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn engine_and_module_list_are_frozen_exact_and_stable() {
    let source = r#"
const list = Vael.getBuiltInModulesList();
const expected = __EXPECTED_LIST__;

if (Vael.engine !== "vael") throw new Error(`engine: ${Vael.engine}`);
if (JSON.stringify(list.filter((s) => !s.startsWith("node:"))) !== JSON.stringify(expected)) {
    throw new Error(`unexpected list: ${JSON.stringify(list)}`);
}
if (Vael.getBuiltInModulesList() !== list) {
    throw new Error("repeated calls returned different arrays");
}
if (Object.isFrozen(list) !== true) throw new Error("list is not frozen");
if (Object.isExtensible(list) !== false) throw new Error("list is extensible");

const descriptor = Object.getOwnPropertyDescriptor(globalThis, "Vael");
if (!descriptor) throw new Error("Vael is not an own global property");
if (descriptor.writable !== false) throw new Error("Vael is writable");
if (descriptor.enumerable !== false) throw new Error("Vael is enumerable");
if (descriptor.configurable !== false) throw new Error("Vael is configurable");
if (Object.isFrozen(Vael) !== true) throw new Error("Vael is not frozen");
if (typeof Vael.getBuiltInModule !== "function") throw new Error("missing getBuiltInModule");
if (Object.keys(Vael).sort().join(",") !== "engine,getBuiltInModule,getBuiltInModulesList,permissions") {
    throw new Error(`unexpected Vael keys: ${Object.keys(Vael).sort().join(",")}`);
}

const attempts = [
    () => { list[0] = "changed"; },
    () => { list.length = 0; },
    () => { list.push("changed"); },
    () => { delete list[0]; },
    () => { Object.defineProperty(list, 0, { value: "changed" }); },
];
for (const attempt of attempts) {
    let threw = false;
    try {
        attempt();
    } catch (error) {
        threw = error instanceof TypeError;
    }
    if (!threw) throw new Error("a mutation attempt did not throw TypeError");
}
if (JSON.stringify(list.filter((s) => !s.startsWith("node:"))) !== JSON.stringify(expected)) {
    throw new Error("list changed");
}
"#;
    run_js(&source.replace("__EXPECTED_LIST__", &expected_specifiers()));
}

#[test]
fn every_listed_specifier_resolves_to_one_importable_module() {
    run_js(
        r#"
const list = Vael.getBuiltInModulesList();

for (const specifier of list) {
    if (typeof specifier !== "string" || !/^(vael|node):/.test(specifier)) {
        throw new Error(`not a canonical specifier: ${String(specifier)}`);
    }
    if (Vael.getBuiltInModule(specifier) === undefined) {
        throw new Error(`registry is missing ${specifier}`);
    }
    if (import.meta.resolve(specifier) !== specifier) {
        throw new Error(`${specifier} did not resolve to itself`);
    }
    const namespace = await import(specifier);
    if (namespace === null || typeof namespace !== "object") {
        throw new Error(`${specifier} did not produce a module namespace`);
    }
}

for (const name of ["node:unknown", "NODE:fs", "fs", "process", "version"]) {
    if (list.includes(name)) throw new Error(`list claims ${name}`);
    if (Vael.getBuiltInModule(name) !== undefined) {
        throw new Error(`registry returns a module for ${name}`);
    }
}
"#,
    );
}

#[test]
#[cfg(not(feature = "node-compat"))]
fn v8_node_compat_is_absent_when_feature_is_disabled() {
    run_js(
        r#"
if (Vael.getBuiltInModulesList().some((s) => s.startsWith("node:"))) throw new Error("node: leaked");
for (const spec of ["node:path", "node:fs", "node:process", "node:events", "node:timers", "node:zlib"]) {
    if (Vael.getBuiltInModule(spec) !== undefined) throw new Error(`registry exposed ${spec}`);
    let imported = false;
    try {
        await import(spec);
        imported = true;
    } catch (error) {
        if (!String(error).includes("Node.js built-in")) throw error;
    }
    if (imported) throw new Error(`loader exposed ${spec}`);
}
"#,
    );
}

#[test]
fn bare_registry_names_are_not_importable() {
    run_js(
        r#"
// Every name behind a canonical specifier is also a bare string. None of the
// bare forms is a built-in module: the loader must reject them and the registry
// must not expose them. This is the negative half of the canonical-only rule.
const names = Vael.getBuiltInModulesList()
    .filter((s) => s.startsWith("vael:")).map((s) => s.slice("vael:".length));

for (const name of names) {
    if (Vael.getBuiltInModule(name) !== undefined) {
        throw new Error(`registry accepted bare name ${name}`);
    }
    let accepted = false;
    try {
        await import(name);
        accepted = true;
    } catch (error) {
        if (!(error instanceof TypeError)) throw error;
    }
    if (accepted) throw new Error(`loader imported bare name ${name}`);
}
"#,
    );
}

#[cfg(feature = "vael-chars")]
#[test]
fn a_bare_built_in_name_is_rejected_with_the_canonical_suggestion() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, "import { isLetter } from \"chars\";\n").expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    let error = runtime.run_file(&file).expect_err("a bare name must fail");
    let message = error.to_string();

    assert!(message.contains("chars"), "{message}");
    assert!(
        message.contains("canonical `vael:` specifier") && message.contains("vael:chars"),
        "{message}"
    );
    assert!(message.contains("Bare module specifiers"), "{message}");
}

#[test]
fn v8_lazy_installer_bags_isolate_object_prototype_accessors() {
    let mut specs = vec!["vael:test", "vael:assert"];
    if cfg!(feature = "vael-results") {
        specs.push("vael:results");
    }
    if cfg!(feature = "vael-concurrency") {
        specs.push("vael:concurrency");
    }
    if cfg!(feature = "vael-resilience") {
        specs.push("vael:resilience");
    }
    if cfg!(feature = "vael-slices") {
        specs.push("vael:slices");
    }
    if cfg!(feature = "vael-s3") {
        specs.push("vael:s3");
    }
    let specs_json = format!(
        "[{}]",
        specs
            .iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let source = format!(
        r#"
const hookKeys = [
    "ops",
    "getModule",
    "flushUnhandledRejections",
    "registerExitHook",
    "resetTimers",
    "runHookWithTimeout",
    "createCancellationSource",
    "nowMs",
    "createTimer",
    "cancelTimer",
    "unpatched",
    "clear",
    "errorMod",
    "resultsMod",
    "concurrencyMod",
    "fetchMod",
];
const hits = [];
for (const key of hookKeys) {{
    Object.defineProperty(Object.prototype, key, {{
        configurable: true,
        get() {{
            hits.push(`get:${{key}}`);
            return undefined;
        }},
        set(value) {{
            hits.push(`set:${{key}}:${{typeof value}}`);
        }},
    }});
}}

let imported = {{}};
try {{
    for (const spec of {specs_json}) {{
        imported[spec] = await import(spec);
    }}
}} finally {{
    for (const key of hookKeys) {{
        delete Object.prototype[key];
    }}
}}

if (hits.length > 0) {{
    throw new Error(`Object.prototype hook observed lazy installer bag: ${{JSON.stringify(hits)}}`);
}}
const testMod = imported["vael:test"];
if (typeof testMod.default !== "function") {{
    throw new Error("vael:test default export missing");
}}
testMod.default("installer-bag-probe", () => {{}});
if (imported["vael:results"]) {{
    const res = imported["vael:results"].ok(42);
    if (!res.ok || res.value !== 42) throw new Error("vael:results ok failed");
}}
"#
    );
    run_js(&source);
}

#[cfg(feature = "vael-fetch")]
#[test]
fn v8_fetch_body_defensive_copy_ignores_post_bootstrap_uint8array_prototype() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    let port = listener.local_addr().expect("local_addr").port();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept loopback client");
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf);
            let body = b"vael-fetch-copy";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nX-Vael-Case: MixedCase\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream
                .write_all(response.as_bytes())
                .expect("write response headers");
            stream.write_all(body).expect("write response body");
        }
    });

    let source = format!(
        r#"
let protoHits = 0;
const taProto = Object.getPrototypeOf(Uint8Array.prototype);
const origSlice = Uint8Array.prototype.slice;
const origSet = Uint8Array.prototype.set;
const origIndexOf = taProto.indexOf;
const origByteLenDesc = Object.getOwnPropertyDescriptor(taProto, "byteLength");
const origToLower = String.prototype.toLowerCase;

function installProtoPoison() {{
    Uint8Array.prototype.slice = function (...args) {{
        protoHits += 1;
        return origSlice.apply(this, args);
    }};
    Uint8Array.prototype.set = function (...args) {{
        protoHits += 1;
        return origSet.apply(this, args);
    }};
    taProto.indexOf = function (...args) {{
        protoHits += 1;
        return origIndexOf.apply(this, args);
    }};
    if (origByteLenDesc && origByteLenDesc.configurable && typeof origByteLenDesc.get === "function") {{
        Object.defineProperty(taProto, "byteLength", {{
            configurable: true,
            get() {{
                protoHits += 1;
                return origByteLenDesc.get.call(this);
            }},
        }});
    }}
    String.prototype.toLowerCase = function () {{
        protoHits += 1;
        return origToLower.call(this);
    }};
}}

function restoreProto() {{
    Uint8Array.prototype.slice = origSlice;
    Uint8Array.prototype.set = origSet;
    taProto.indexOf = origIndexOf;
    if (origByteLenDesc) {{
        Object.defineProperty(taProto, "byteLength", origByteLenDesc);
    }}
    String.prototype.toLowerCase = origToLower;
}}

installProtoPoison();
let fetchMod;
try {{
    fetchMod = await import("vael:fetch");
}} finally {{
    restoreProto();
}}
if (protoHits !== 0) {{
    throw new Error(`vael:fetch first import touched post-bootstrap prototypes: ${{protoHits}}`);
}}

const url = "http://127.0.0.1:{port}/copy";
const syncRes = fetchMod.fetchSync(url, {{ allowPrivateIps: true }});
const asyncRes = await fetchMod.fetch(url, {{ allowPrivateIps: true }});

let b1;
let b2;
let ab1;
let hdr;
installProtoPoison();
try {{
    b1 = syncRes.body;
    b2 = syncRes.bytes();
    ab1 = asyncRes.bytes();
    hdr = syncRes.header("X-Vael-Case");
}} finally {{
    restoreProto();
}}

if (protoHits !== 0) {{
    throw new Error(`vael:fetch response copy/header touched post-bootstrap prototypes: ${{protoHits}}`);
}}
if (b1 === b2 || hdr !== "MixedCase") {{
    throw new Error(`unexpected response copy or header: sameRef=${{b1 === b2}}, hdr=${{hdr}}`);
}}
const decoded = new TextDecoder().decode(ab1);
if (decoded !== "vael-fetch-copy" || new TextDecoder().decode(b1) !== "vael-fetch-copy") {{
    throw new Error(`unexpected body text: ${{decoded}}`);
}}
"#
    );

    run_js(&source);
    server.join().expect("loopback server join");
}

#[cfg(feature = "vael-keepass")]
#[test]
fn v8_keepass_isolates_vaults_and_ignores_poisoned_define_property() {
    run_js(
        r#"
let defineCalls = 0;
let createCalls = 0;
let wmCalls = 0;
let thenCalls = 0;
const seenTargets = [];

const realDefineProperty = Object.defineProperty;
const realCreate = Object.create;
const realWmGet = WeakMap.prototype.get;
const realWmSet = WeakMap.prototype.set;
const realWmDelete = WeakMap.prototype.delete;
const realThen = Promise.prototype.then;

function installPoison() {
    Object.defineProperty = function (target, key, desc) {
        defineCalls += 1;
        seenTargets.push(target);
        return realDefineProperty.call(Object, target, key, desc);
    };
    Object.create = function (proto, props) {
        createCalls += 1;
        return realCreate.call(Object, proto, props);
    };
    WeakMap.prototype.get = function (key) {
        wmCalls += 1;
        return realWmGet.call(this, key);
    };
    WeakMap.prototype.set = function (key, value) {
        wmCalls += 1;
        return realWmSet.call(this, key, value);
    };
    WeakMap.prototype.delete = function (key) {
        wmCalls += 1;
        return realWmDelete.call(this, key);
    };
    Promise.prototype.then = function (onFulfilled, onRejected) {
        thenCalls += 1;
        return realThen.call(this, onFulfilled, onRejected);
    };
}

function restorePoison() {
    Object.defineProperty = realDefineProperty;
    Object.create = realCreate;
    WeakMap.prototype.get = realWmGet;
    WeakMap.prototype.set = realWmSet;
    WeakMap.prototype.delete = realWmDelete;
    Promise.prototype.then = realThen;
}

installPoison();
let kp;
try {
    kp = await import("vael:keepass");
} finally {
    restorePoison();
}

if (defineCalls !== 0 || createCalls !== 0 || wmCalls !== 0 || thenCalls !== 0 || seenTargets.length !== 0) {
    throw new Error(
        `vael:keepass first import called poisoned intrinsics: define=${defineCalls}, create=${createCalls}, wm=${wmCalls}, then=${thenCalls}`,
    );
}
if (Object.prototype.toString.call(realCreate(kp.Database.prototype)) !== "[object KeePassDatabase]") {
    throw new Error("Database.prototype[Symbol.toStringTag] missing after poisoned import");
}

let vaultA;
let entryA;
let vaultB;
let entryB;
let reopenedB;
installPoison();
try {
    vaultA = kp.create({ name: "vault-a" });
    entryA = vaultA.createEntry(vaultA.rootGroup().uuid, { title: "a", password: "secret-a" });
    vaultB = kp.create({ name: "vault-b" });
    entryB = vaultB.createEntry(vaultB.rootGroup().uuid, { title: "b", password: "secret-b" });
    const bytesB = vaultB.toBytesSync({ password: "pw-b" });
    reopenedB = kp.openSync(bytesB, { password: "pw-b" });
    const asyncBytesB = await realThen.call(vaultB.toBytes({ password: "pw-b" }), (v) => v);
    const asyncOpenedB = await realThen.call(kp.open(asyncBytesB, { password: "pw-b" }), (v) => v);
    asyncOpenedB.close();
} finally {
    restorePoison();
}

if (
    defineCalls !== 0 ||
    createCalls !== 0 ||
    wmCalls !== 0 ||
    thenCalls !== 0 ||
    seenTargets.includes(vaultA) ||
    seenTargets.includes(vaultB) ||
    seenTargets.includes(reopenedB)
) {
    throw new Error(
        `vael:keepass operations invoked poisoned intrinsics: define=${defineCalls}, create=${createCalls}, wm=${wmCalls}, then=${thenCalls}`,
    );
}
reopenedB.close();

if (
    Object.getOwnPropertySymbols(vaultA).length !== 0 ||
    Object.getOwnPropertyNames(vaultA).length !== 0 ||
    Reflect.ownKeys(vaultA).length !== 0
) {
    throw new Error("Database instance leaked own properties or symbols");
}

function expectTypeError(fn, label) {
    try {
        fn();
    } catch (err) {
        if (!(err instanceof TypeError) || !err.message.includes("invalid KeePass database handle")) {
            throw new Error(`${label}: expected invalid KeePass database handle TypeError, got ${err}`);
        }
        return;
    }
    throw new Error(`${label}: expected TypeError`);
}

const protoFake = Object.create(kp.Database.prototype);
const delegateFake = Object.create(vaultA);
const symbolForged = Object.assign(Object.create(kp.Database.prototype), {
    [Symbol("vael.keepass.handle")]: 2,
});
const proxyFake = new Proxy(vaultB, {});
const closedDesc = Object.getOwnPropertyDescriptor(kp.Database.prototype, "closed");

for (const [label, receiver] of [
    ["plain", {}],
    ["protoFake", protoFake],
    ["delegateFake", delegateFake],
    ["symbolForged", symbolForged],
    ["proxyFake", proxyFake],
    ["null", null],
]) {
    expectTypeError(() => closedDesc.get.call(receiver), `${label}.closed`);
    expectTypeError(() => kp.Database.prototype.meta.call(receiver), `${label}.meta`);
    expectTypeError(() => kp.Database.prototype.listEntries.call(receiver), `${label}.listEntries`);
    expectTypeError(() => kp.Database.prototype.revealPassword.call(receiver, entryB.uuid), `${label}.revealPassword`);
    expectTypeError(() => kp.Database.prototype.toString.call(receiver), `${label}.toString`);
    expectTypeError(() => kp.Database.prototype.toJSON.call(receiver), `${label}.toJSON`);
    expectTypeError(() => kp.Database.prototype.close.call(receiver), `${label}.close`);
}

let mergeRejected = false;
try {
    vaultA.merge(protoFake, "keep-target");
} catch (err) {
    if (err instanceof TypeError && err.message.includes("merge requires a Database")) {
        mergeRejected = true;
    } else {
        throw err;
    }
}
if (!mergeRejected) {
    throw new Error("vaultA.merge accepted a forged Database prototype fake");
}

let crossReadBlocked = false;
try {
    vaultA.revealPassword(entryB.uuid);
} catch (err) {
    if (err && err.code === "VAEL_KEEPASS_NOT_FOUND") {
        crossReadBlocked = true;
    } else {
        throw err;
    }
}
if (!crossReadBlocked) {
    throw new Error("vaultA accessed entryB");
}

vaultA.close();
if (!vaultA.closed || vaultB.closed) {
    throw new Error("closing vaultA affected vaultB state");
}
if (vaultB.revealPassword(entryB.uuid) !== "secret-b") {
    throw new Error("vaultB failed after vaultA close");
}
if (vaultA.revealPassword.toString().length === 0 && entryA.title !== "a") {
    throw new Error("entryA mismatch");
}
vaultB.close();
"#,
    );
}

#[cfg(feature = "vael-keepass")]
#[test]
fn v8_keepass_async_open_and_open_file_ignore_object_then_and_promise_species() {
    let dir = tempfile::tempdir().expect("temp dir");
    let vault_path = dir.path().join("async-open-vault.kdbx");
    let vault_path_json =
        serde_json::to_string(vault_path.to_str().expect("utf8 path")).expect("path json");
    let save_path = dir.path().join("async-save-vault.kdbx");
    let save_path_json =
        serde_json::to_string(save_path.to_str().expect("utf8 path")).expect("save path json");
    let source = format!(
        r#"
import * as kp from "vael:keepass";

const password = "pw-async-canary";
const secretValue = "entry-secret-canary";
const seed = kp.create({{ name: "async-open-vault" }});
const entry = seed.createEntry(seed.rootGroup().uuid, {{
    title: "item",
    password: secretValue,
}});
const bytes = seed.toBytesSync({{ password }});
seed.saveAsSync({vault_path_json}, {{ password }});
seed.close();

const seen = [];
const speciesSeen = [];
const realThenDesc = Object.getOwnPropertyDescriptor(Object.prototype, "then");
const realPromise = globalThis.Promise;
const realSpeciesDesc = Object.getOwnPropertyDescriptor(realPromise, Symbol.species);
const realProtoThen = realPromise.prototype.then;

function installObjectThen() {{
    Object.defineProperty(Object.prototype, "then", {{
        configurable: true,
        get() {{
            seen.push(this);
            return undefined;
        }},
    }});
}}

function restoreObjectThen() {{
    if (realThenDesc) {{
        Object.defineProperty(Object.prototype, "then", realThenDesc);
    }} else {{
        delete Object.prototype.then;
    }}
}}

function installPromiseSpecies() {{
    Object.defineProperty(realPromise, Symbol.species, {{
        configurable: true,
        value: class FakePromise extends realPromise {{
            constructor(exec) {{
                super((res, rej) => exec((v) => {{
                    speciesSeen.push(v);
                    res(v);
                }}, rej));
            }}
        }},
    }});
}}

function restorePromiseSpecies() {{
    if (realSpeciesDesc) {{
        Object.defineProperty(realPromise, Symbol.species, realSpeciesDesc);
    }} else {{
        delete realPromise[Symbol.species];
    }}
}}

function assertNoLeak(label) {{
    if (seen.length !== 0) {{
        throw new Error(`${{label}}: Object.prototype.then fired ${{seen.length}} times`);
    }}
    if (speciesSeen.length !== 0) {{
        throw new Error(`${{label}}: Promise[Symbol.species] fired ${{speciesSeen.length}} times`);
    }}
}}

// 1. Object.prototype.then alone
installObjectThen();
let db1;
let db2;
let saved1;
try {{
    db1 = await kp.open(bytes, {{ password }});
    db2 = await kp.openFile({vault_path_json}, {{ password }});
    saved1 = await db1.toBytes({{ password }});
    await Promise.resolve(saved1);
    await db1.saveAs({save_path_json}, {{ password }});
}} finally {{
    restoreObjectThen();
}}
assertNoLeak("object-then-only");
const thenDesc = Object.getOwnPropertyDescriptor(kp.Database.prototype, "then");
if (
    !thenDesc ||
    thenDesc.value !== undefined ||
    thenDesc.writable !== false ||
    thenDesc.enumerable !== false ||
    thenDesc.configurable !== false
) {{
    throw new Error(`Database.prototype.then descriptor not hardened: ${{JSON.stringify(thenDesc)}}`);
}}
const savedThenDesc = Object.getOwnPropertyDescriptor(saved1, "then");
if (
    !savedThenDesc ||
    savedThenDesc.value !== undefined ||
    savedThenDesc.writable !== false ||
    savedThenDesc.enumerable !== false ||
    savedThenDesc.configurable !== false
) {{
    throw new Error(`saved Uint8Array.then descriptor not hardened: ${{JSON.stringify(savedThenDesc)}}`);
}}
if (!(saved1 instanceof Uint8Array) || saved1.length === 0) {{
    throw new Error("object-then-only: save did not return Uint8Array");
}}
if (db1.revealPassword(entry.uuid) !== secretValue || db2.revealPassword(entry.uuid) !== secretValue) {{
    throw new Error("object-then-only: opened database revealPassword mismatch");
}}
db1.close();
db2.close();

// 2. Promise[Symbol.species] alone
seen.length = 0;
speciesSeen.length = 0;
installPromiseSpecies();
let db3;
let db4;
let savedBytes;
try {{
    db3 = await kp.open(bytes, {{ password }});
    db4 = await kp.openFile({vault_path_json}, {{ password }});
    savedBytes = await db3.toBytes({{ password }});
    await db3.saveAs({save_path_json}, {{ password }});
}} finally {{
    restorePromiseSpecies();
}}
assertNoLeak("species-only");
if (db3.revealPassword(entry.uuid) !== secretValue || db4.revealPassword(entry.uuid) !== secretValue) {{
    throw new Error("species-only: opened database revealPassword mismatch");
}}
if (!(savedBytes instanceof Uint8Array) || savedBytes.length === 0) {{
    throw new Error("species-only: save did not return Uint8Array");
}}
db3.close();
db4.close();

// 3. Combined Object.prototype.then + Promise[Symbol.species] + Promise.prototype.then + globalThis.Promise
seen.length = 0;
speciesSeen.length = 0;
installObjectThen();
installPromiseSpecies();
realPromise.prototype.then = function (onFulfilled, onRejected) {{
    seen.push(this);
    return realProtoThen.call(this, onFulfilled, onRejected);
}};
globalThis.Promise = class FakeGlobalPromise {{
    constructor() {{
        throw new Error("globalThis.Promise must not be consulted");
    }}
}};
let db5;
let db6;
let saved5;
let openRejected = false;
let openFileRejected = false;
try {{
    db5 = await kp.open(bytes, {{ password }});
    db6 = await kp.openFile({vault_path_json}, {{ password }});
    saved5 = await db5.toBytes({{ password }});
    await db5.saveAs({save_path_json}, {{ password }});
    try {{
        await kp.open(bytes, {{ password: "wrong" }});
    }} catch (err) {{
        if (err && err.code === "VAEL_KEEPASS_AUTH") {{
            openRejected = true;
        }} else {{
            throw err;
        }}
    }}
    try {{
        await kp.openFile({vault_path_json}, {{ password: "wrong" }});
    }} catch (err) {{
        if (err && err.code === "VAEL_KEEPASS_AUTH") {{
            openFileRejected = true;
        }} else {{
            throw err;
        }}
    }}
}} finally {{
    globalThis.Promise = realPromise;
    realPromise.prototype.then = realProtoThen;
    restorePromiseSpecies();
    restoreObjectThen();
}}
assertNoLeak("combined");
if (!openRejected || !openFileRejected) {{
    throw new Error("combined: expected auth rejection for wrong password");
}}
if (!(saved5 instanceof Uint8Array) || saved5.length === 0) {{
    throw new Error("combined: save did not return Uint8Array");
}}
if (db5.revealPassword(entry.uuid) !== secretValue || db6.revealPassword(entry.uuid) !== secretValue) {{
    throw new Error("combined: opened database revealPassword mismatch");
}}
db5.close();
db6.close();

// 4. Throwing Promise[Symbol.species] getter + Object.prototype.then getter
seen.length = 0;
speciesSeen.length = 0;
installObjectThen();
Object.defineProperty(realPromise, Symbol.species, {{
    configurable: true,
    get() {{
        throw new Error("species boom");
    }},
}});
let db7;
let db8;
let saved7;
let wrongRejected = false;
try {{
    db7 = await kp.open(bytes, {{ password }});
    db8 = await kp.openFile({vault_path_json}, {{ password }});
    saved7 = await db7.toBytes({{ password }});
    await db7.saveAs({save_path_json}, {{ password }});
    try {{
        await kp.open(bytes, {{ password: "wrong" }});
    }} catch (err) {{
        if (err && err.code === "VAEL_KEEPASS_AUTH") {{
            wrongRejected = true;
        }} else {{
            throw err;
        }}
    }}
}} finally {{
    restorePromiseSpecies();
    restoreObjectThen();
}}
assertNoLeak("throwing-species");
if (!(saved7 instanceof Uint8Array) || saved7.length === 0 || !wrongRejected) {{
    throw new Error("throwing-species: save or wrong-password check failed");
}}
const reopened7 = kp.openSync(saved7, {{ password }});
if (reopened7.revealPassword(entry.uuid) !== secretValue || db8.revealPassword(entry.uuid) !== secretValue) {{
    throw new Error("throwing-species: opened database revealPassword mismatch");
}}
reopened7.close();
db7.close();
db8.close();
"#
    );
    run_js(&source);
}

#[cfg(feature = "vael-keepass")]
#[test]
fn v8_keepass_unstarted_worker_drop_settles_promise_and_drains_surviving_runtime() {
    let dir = tempfile::tempdir().expect("temp dir");
    let vault_path = dir.path().join("pool-shutdown-vault.kdbx");
    let vault_path_json =
        serde_json::to_string(vault_path.to_str().expect("utf8 path")).expect("vault path json");
    let save_path = dir.path().join("pool-shutdown-save.kdbx");
    let save_path_json =
        serde_json::to_string(save_path.to_str().expect("utf8 path")).expect("save path json");

    let embedder_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("embedder runtime");
    let pool_rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("worker pool runtime");
    let pool_handle = pool_rt.handle().clone();
    pool_rt.shutdown_background();

    let mut runtime = Runtime::new().expect("runtime");
    let source = format!(
        r#"
import * as kp from "vael:keepass";

const seed = kp.create({{ name: "pool-shutdown-vault" }});
const bytes = seed.toBytesSync({{ password: "pw-cancel-test" }});
seed.saveAsSync({vault_path_json}, {{ password: "pw-cancel-test" }});

async function captureCancellation(label, promise) {{
    try {{
        await promise;
    }} catch (err) {{
        if (
            err &&
            err.name === "KeePassError" &&
            err.code === "VAEL_KEEPASS_INTERNAL" &&
            err.message.includes("KeePass worker cancelled before execution")
        ) {{
            return;
        }}
        throw new Error(`${{label}}: unexpected error ${{err}}`);
    }}
    throw new Error(`${{label}}: expected promise rejection`);
}}

export async function runCancelledOps() {{
    await captureCancellation("open", kp.open(bytes, {{ password: "pw-cancel-test" }}));
    await captureCancellation(
        "openFile",
        kp.openFile({vault_path_json}, {{ password: "pw-cancel-test" }}),
    );
    await captureCancellation("toBytes", seed.toBytes({{ password: "pw-cancel-test" }}));
    await captureCancellation(
        "saveAs",
        seed.saveAs({save_path_json}, {{ password: "pw-cancel-test" }}),
    );
    seed.close();
    return "settled";
}}

export async function runFollowupOpen() {{
    const db = await kp.open(bytes, {{ password: "pw-cancel-test" }});
    const name = db.meta().name;
    db.close();
    return name;
}}
"#
    );
    let module = embedder_rt
        .block_on(runtime.load_source_async("keepass-pool-shutdown.js", &source))
        .expect("load module");

    let cancelled_result = embedder_rt
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(60), async {
                let _pool_guard = pool_handle.enter();
                runtime
                    .call_export_async(&module, "runCancelledOps", Vec::new())
                    .await
            })
            .await
        })
        .expect("call_export_async must not hang when blocking worker drops unstarted")
        .expect("cancelled ops module assertion");
    assert_eq!(
        cancelled_result,
        vaeljs_core::HostValue::String("settled".to_owned())
    );

    let followup_result = embedder_rt
        .block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(60),
                runtime.call_export_async(&module, "runFollowupOpen", Vec::new()),
            )
            .await
        })
        .expect("followup open must not hang on surviving runtime")
        .expect("followup open");
    assert_eq!(
        followup_result,
        vaeljs_core::HostValue::String("pool-shutdown-vault".to_owned())
    );
}

#[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
#[test]
fn blocked_log_file_or_fs_blocks_file_provider_even_via_vael_log() {
    for blocked in ["vael:log/file", "vael:fs"] {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("main.js");
        fs::write(
            &file,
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
        .expect("write source");
        let options =
            vaeljs_core::RuntimeOptions::new().with_blocked_builtins(vec![blocked.to_owned()]);
        let mut runtime = Runtime::with_options(options).expect("runtime");
        runtime
            .run_file(&file)
            .expect("blocked log/file policy gates FileProvider via vael:log");
    }
}
