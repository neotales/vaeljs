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
