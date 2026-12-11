//! Integration tests for the `vael:keepass` built-in through the QuickJS
//! [`Runtime`]. The crate-level tests in `vaeljs-std/tests/keepass.rs` cover the
//! document model; these cover the native binding, the shared JS facade,
//! redaction, the closed-handle lifecycle, and virtual-fs refusal.

#![cfg(feature = "vael-keepass")]

use vaeljs_lite_core::Runtime;

const CANARY: &str = "s3cret-canary-value";

fn run_js(source: &str) {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source("keepass-test.js", source)
        .expect("module assertions");
}

#[test]
fn export_surface_and_identity() {
    run_js(
        r#"
import * as keepass from "vael:keepass";
const registry = Vael.getBuiltInModule("vael:keepass");
if (registry === undefined || typeof registry !== "object") throw Error("missing registry");
if (registry !== Vael.getBuiltInModule("vael:keepass")) throw Error("not cached");
if (!Object.isFrozen(registry)) throw Error("registry not frozen");
if ("default" in keepass) throw Error("keepass must not have a default export");
const expected = [
    "KeePassError",
    "create",
    "open",
    "openSync",
    "openFile",
    "openFileSync",
    "parseOtpUri",
    "totp",
    "hotp",
    "verifyTotp",
    "verifyHotp",
    "Database",
];
const exported = Object.keys(keepass);
const registered = Object.keys(registry);
const sortedExpected = [...expected].sort();
if (JSON.stringify([...exported].sort()) !== JSON.stringify(sortedExpected)) {
    throw Error(`unexpected exports: ${JSON.stringify(exported)}`);
}
if (JSON.stringify(registered) !== JSON.stringify(expected)) {
    throw Error(`registry order drifted from spec §2.1: ${JSON.stringify(registered)}`);
}
for (const name of expected) {
    if (keepass[name] !== registry[name]) throw Error(`${name} identity mismatch`);
}
let constructed = false;
try { new keepass.Database(); constructed = true; } catch (error) {
    if (!(error instanceof TypeError)) throw error;
}
if (constructed) throw Error("Database must not be constructable");
const named = keepass.create({ name: "vault" });
if (!String(named).includes('name: "vault"')) throw Error("toString must include the name");
const summary = JSON.parse(JSON.stringify(named));
if (summary.name !== "vault" || summary.closed !== false || summary.entries !== 0) {
    throw Error("toJSON must include name, closed, and entries");
}
named.close();
"#,
    );
}

#[test]
fn byte_round_trip_redaction_and_close() {
    let source = format!(
        r#"
import {{ create, open, openSync }} from "vael:keepass";
const password = "{CANARY}";
const db = create({{ name: "vault" }});
if (db.closed !== false) throw Error("new handle is closed");
if (Object.keys(db).length !== 0) throw Error("enumerable own keys");
if (Object.prototype.toString.call(db) !== "[object KeePassDatabase]") throw Error("tag");
const root = db.rootGroup();
const entry = db.createEntry(root.uuid, {{
    title: "mail",
    username: "alice",
    password,
    fields: [{{ key: "pin", value: "pin-canary", protected: true }}],
}});
const listed = db.listEntries();
if (listed.length !== 1) throw Error("list");
const text = JSON.stringify(listed[0]);
for (const canary of [password, "pin-canary"]) {{
    if (text.includes(canary)) throw Error(`snapshot leaked ${{canary}}`);
}}
if (db.revealPassword(entry.uuid) !== password) throw Error("revealPassword");
if (db.revealField(entry.uuid, "pin") !== "pin-canary") throw Error("revealField");
if (db.revealField(entry.uuid, "UserName") !== "alice") throw Error("reveal standard");
const rendered = String(db);
const json = JSON.stringify(db.toJSON());
for (const canary of [password, "mail", "alice"]) {{
    if (rendered.includes(canary) || json.includes(canary)) throw Error("handle leaked");
}}
const bytes = db.saveSync({{ password }});
if (!(bytes instanceof Uint8Array) || bytes.length === 0) throw Error("save bytes");
const asyncBytes = await db.save({{ password }});
if (!(asyncBytes instanceof Uint8Array)) throw Error("async save bytes");
const asyncDb = await open(asyncBytes, {{ password }});
if (asyncDb.revealPassword(entry.uuid) !== password) throw Error("async open round trip");
asyncDb.close();
const reopened = openSync(bytes, {{ password }});
if (reopened.revealPassword(entry.uuid) !== password) throw Error("round trip");
reopened.close();
reopened.close();
let closed = false;
try {{ reopened.meta(); }}
catch (error) {{
    if (!(error instanceof Error) || error.code !== "VAEL_KEEPASS_CLOSED") throw error;
    closed = true;
}}
if (!closed) throw Error("closed handle did not reject");
let wrong = false;
try {{ openSync(bytes, {{ password: "wrong" }}); }}
catch (error) {{
    if (error.code !== "VAEL_KEEPASS_AUTH") throw error;
    if (error.message !== "KDBX authentication failed") throw Error("auth message");
    if (error.message.includes(password)) throw Error("auth message leaked");
    wrong = true;
}}
if (!wrong) throw Error("wrong password accepted");
"#
    );
    run_js(&source);
}

#[test]
fn strict_option_validation() {
    run_js(
        r#"
import { create, openSync } from "vael:keepass";
function expectTypeError(fn, label) {
    try { fn(); } catch (error) {
        if (!(error instanceof TypeError)) throw error;
        return;
    }
    throw Error(label + ": expected TypeError");
}
const db = create();
const bytes = db.saveSync({ password: "password" });
expectTypeError(() => create({ unknown: true }), "unknown key");
expectTypeError(() => create([]), "array options");
const getter = {};
Object.defineProperty(getter, "name", { enumerable: true, get: () => "x" });
expectTypeError(() => create(getter), "getter");
expectTypeError(() => openSync([], { password: "password" }), "non Uint8Array");
expectTypeError(() => openSync(bytes, { password: "password" }, { nope: true }), "unknown open key");
"#,
    );
}

#[test]
fn otp_and_attachments() {
    run_js(
        r#"
import { create, hotp, parseOtpUri, totp, verifyHotp, verifyTotp } from "vael:keepass";
const uri = "otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example";
const config = parseOtpUri(uri);
if ("secret" in config || config.secretLength !== 20) throw Error("OTP config");
const params = { secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ" };
if (totp(params, 59) !== "287082") throw Error("RFC 6238");
if (!verifyTotp("287082", params, 59, 1)) throw Error("verifyTotp");
const hotpParams = { secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", counter: 0 };
if (!verifyHotp(hotp(hotpParams), hotpParams, 0)) throw Error("verifyHotp");
const db = create();
const entry = db.createEntry(db.rootGroup().uuid, { title: "otp" });
db.setOtp(entry.uuid, uri);
if (db.totp(entry.uuid, 59) !== "287082") throw Error("entry totp");
db.setAttachment(entry.uuid, "note.txt", new Uint8Array([1, 2, 3]));
const bytes = db.revealAttachment(entry.uuid, "note.txt");
if (!(bytes instanceof Uint8Array) || bytes.length !== 3 || bytes[2] !== 3) throw Error("attachment");
db.removeAttachment(entry.uuid, "note.txt");
"#,
    );
}

#[test]
fn async_save_preserves_writer_settings() {
    let source = format!(
        r#"
import {{ create, openSync }} from "vael:keepass";
const password = "{CANARY}";
const seed = create();
const aes = seed.saveSync({{ password }}, {{ preset: "compatible" }});
seed.close();
const db = openSync(aes, {{ password }});
if (db.meta().loadedKdf !== "aes") throw Error(`expected aes-kdf, got ${{db.meta().loadedKdf}}`);
await db.save({{ password }}, {{ preset: "recommended" }});
const after = db.saveSync({{ password }});
db.close();
const reopened = openSync(after, {{ password }});
if (reopened.meta().loadedKdf !== "argon2id") {{
    throw Error(`async save dropped writer settings: ${{reopened.meta().loadedKdf}}`);
}}
reopened.close();
"#
    );
    run_js(&source);
}

#[test]
fn shared_array_buffer_and_proxy_inputs_are_rejected() {
    run_js(
        r#"
import { create, openSync } from "vael:keepass";
function expectTypeError(fn, label) {
    try { fn(); } catch (error) {
        if (!(error instanceof TypeError)) throw error;
        return;
    }
    throw Error(label + ": expected TypeError");
}
const owner = create();
owner.saveSync({ password: "password" });
owner.close();
expectTypeError(
    () => openSync(new Uint8Array(new SharedArrayBuffer(8)), { password: "password" }),
    "SharedArrayBuffer bytes",
);
if (typeof ArrayBuffer === "function" && "resize" in ArrayBuffer.prototype) {
    const buffer = new ArrayBuffer(8, { maxByteLength: 16 });
    expectTypeError(
        () => openSync(new Uint8Array(buffer), { password: "password" }),
        "resizable ArrayBuffer",
    );
}
expectTypeError(() => create(new Proxy({}, {})), "proxy options");
expectTypeError(() => create({ limits: new Proxy({}, {}) }), "proxy limits");
"#,
    );
}

#[test]
fn open_database_table_is_bounded() {
    run_js(
        r#"
import { create } from "vael:keepass";
const dbs = [];
for (let index = 0; index < 256; index += 1) dbs.push(create());
let limited = false;
try { create(); } catch (error) {
    if (error.code !== "VAEL_KEEPASS_LIMIT") throw error;
    limited = true;
}
if (!limited) throw Error("handle table is unbounded");
dbs[0].close();
const recycled = create();
recycled.close();
for (const db of dbs.slice(1)) db.close();
"#,
    );
}

#[test]
fn unprotected_otp_fields_are_redacted_and_cleared() {
    let source = format!(
        r#"
import {{ create, openSync }} from "vael:keepass";
const seed = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
const password = "{CANARY}";
const db = create();
const entry = db.createEntry(db.rootGroup().uuid, {{ title: "otp" }});
db.setField(entry.uuid, {{ key: "otp", value: "otpauth://totp/Example:alice?secret=" + seed, protected: false }});
db.setField(entry.uuid, {{ key: "TimeOtp-Secret-Base32", value: seed, protected: false }});
db.updateEntry(entry.uuid, {{ notes: "changed" }});
const listed = JSON.stringify(db.listEntries());
const history = JSON.stringify(db.history(entry.uuid));
for (const text of [listed, history]) {{
    if (text.includes(seed)) throw Error("snapshot leaked an OTP seed");
}}
if (!listed.includes('"hasOtp":true')) throw Error("hasOtp must be true");
if (db.clearOtp(entry.uuid) !== true) throw Error("clearOtp");
if (db.listEntries()[0].hasOtp) throw Error("hasOtp must be false after clearOtp");
const bytes = db.saveSync({{ password }});
db.close();
const reopened = openSync(bytes, {{ password }});
if (reopened.listEntries()[0].hasOtp) throw Error("saved file kept OTP");
reopened.close();
"#
    );
    run_js(&source);
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_file_helpers_are_unsupported() {
    use std::collections::BTreeMap;
    use vaeljs_lite_core::RuntimeOptions;

    let mut files = BTreeMap::new();
    files.insert(
        "/main.js".to_owned(),
        br#"
import { create } from "vael:keepass";
const db = create();
let openRefused = false;
try { db.saveFileSync("/vault.kdbx", { password: "pw" }); }
catch (error) {
    if (error.code !== "VAEL_KEEPASS_UNSUPPORTED") throw error;
    openRefused = true;
}
if (!openRefused) throw Error("saveFileSync must be unsupported in virtual-fs");
"#
        .to_vec(),
    );
    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_virtual_fs(files)).expect("runtime");
    runtime
        .run_virtual_file("/main.js")
        .expect("virtual module");
}

#[test]
fn poisoned_json_parse_and_object_freeze_at_first_import_do_not_leak() {
    run_js(
        r#"
let parseCalls = 0;
let stringifyCalls = 0;
let freezeCalls = 0;
const realParse = JSON.parse;
const realStringify = JSON.stringify;
const realFreeze = Object.freeze;

JSON.parse = (...args) => {
    parseCalls += 1;
    return realParse(...args);
};
JSON.stringify = (...args) => {
    stringifyCalls += 1;
    return realStringify(...args);
};
Object.freeze = (value) => {
    freezeCalls += 1;
    return value;
};

let kp;
try {
    kp = await import("vael:keepass");
} finally {
    JSON.parse = realParse;
    JSON.stringify = realStringify;
    Object.freeze = realFreeze;
}

if (parseCalls !== 0 || stringifyCalls !== 0 || freezeCalls !== 0) {
    throw new Error(
        `first import invoked poisoned globals: parse=${parseCalls}, stringify=${stringifyCalls}, freeze=${freezeCalls}`,
    );
}

const reg = Vael.getBuiltInModule("vael:keepass");
if (
    !Object.isFrozen(reg) ||
    !Object.isFrozen(kp.Database) ||
    !Object.isFrozen(kp.Database.prototype) ||
    !Object.isFrozen(kp.KeePassError)
) {
    throw new Error("vael:keepass exports were not frozen with bootstrap Object.freeze");
}

const db = kp.create({ name: "sec-vault" });
const root = db.rootGroup();
const entry = db.createEntry(root.uuid, { title: "app", username: "alice", password: "canary-password" });
const listed = db.listEntries();
if (!entry || entry.title !== "app" || listed.length !== 1 || db.revealPassword(entry.uuid) !== "canary-password") {
    throw new Error("vael:keepass entry roundtrip failed after poisoned import");
}

// Also poison JSON globals again around binary save/open, String(), toJSON(), and OTP parsing.
JSON.parse = () => {
    parseCalls += 1;
    throw new Error("poisoned JSON.parse reached");
};
JSON.stringify = () => {
    stringifyCalls += 1;
    throw new Error("poisoned JSON.stringify reached");
};
try {
    const summaryText = String(db);
    if (!summaryText.includes("sec-vault")) {
        throw new Error(`unexpected db summary: ${summaryText}`);
    }
    const kdbxBytes = db.saveSync({ password: "master-password" });
    const reopened = kp.openSync(kdbxBytes, { password: "master-password" });
    if (reopened.revealPassword(entry.uuid) !== "canary-password") {
        throw new Error("reopened password mismatch");
    }
    reopened.close();
    const parsedOtp = kp.parseOtpUri("otpauth://totp/Vael:alice?secret=JBSWY3DPEHPK3PXP");
    if ("secret" in parsedOtp || parsedOtp.secretLength !== 10) {
        throw new Error(`parseOtpUri mismatch: ${realStringify(parsedOtp)}`);
    }
} finally {
    JSON.parse = realParse;
    JSON.stringify = realStringify;
    db.close();
}

if (parseCalls !== 0 || stringifyCalls !== 0 || freezeCalls !== 0) {
    throw new Error(
        `subsequent calls invoked poisoned globals: parse=${parseCalls}, stringify=${stringifyCalls}, freeze=${freezeCalls}`,
    );
}
"#,
    );
}

#[test]
fn poisoned_define_property_and_multi_vault_isolation() {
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
        `vael:keepass first import invoked poisoned intrinsics: define=${defineCalls}, create=${createCalls}, wm=${wmCalls}, then=${thenCalls}`,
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
    const bytesB = vaultB.saveSync({ password: "pw-b" });
    reopenedB = kp.openSync(bytesB, { password: "pw-b" });
    const asyncBytesB = await realThen.call(vaultB.save({ password: "pw-b" }), (v) => v);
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
if (entryA.title !== "a") {
    throw new Error("entryA mismatch");
}
vaultB.close();
"#,
    );
}

#[test]
fn async_open_and_open_file_ignore_object_then_and_promise_species() {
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
const bytes = seed.saveSync({{ password }});
seed.saveFileSync({vault_path_json}, {{ password }});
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
    saved1 = await db1.save({{ password }});
    await Promise.resolve(saved1);
    await db1.saveFile({save_path_json}, {{ password }});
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
    savedBytes = await db3.save({{ password }});
    await db3.saveFile({save_path_json}, {{ password }});
}} finally {{
    restorePromiseSpecies();
}}
assertNoLeak("species-only");
if (!(savedBytes instanceof Uint8Array) || savedBytes.length === 0) {{
    throw new Error("species-only: save did not return Uint8Array");
}}
if (db3.revealPassword(entry.uuid) !== secretValue || db4.revealPassword(entry.uuid) !== secretValue) {{
    throw new Error("species-only: opened database revealPassword mismatch");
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
    saved5 = await db5.save({{ password }});
    await db5.saveFile({save_path_json}, {{ password }});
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
    saved7 = await db7.save({{ password }});
    await db7.saveFile({save_path_json}, {{ password }});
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
