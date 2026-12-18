//! V8 integration tests for `vael:keepass`.
//!
//! These run real ECMAScript modules through [`Runtime`], so the registry, the
//! loader, the ESM facade, the host ops, and the JS `Database` class are
//! exercised together. The crate-level tests in `vaeljs-std/tests/keepass.rs`
//! cover the document model.

use std::fs;

use vaeljs_core::Runtime;

const CANARY: &str = "s3cret-canary-value";

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn namespace_identity_and_export_order() {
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
const constructedDb = new keepass.Database();
if (constructedDb.opened !== true || constructedDb.closed !== false) throw Error("new Database() must be immediately open");
constructedDb.close();
if (constructedDb.opened !== false || constructedDb.closed !== true) throw Error("close must clear opened");
const db = keepass.create({ name: "vault" });
if (db.closed !== false) throw Error("new database is closed");
if (Object.keys(db).length !== 0) throw Error("Database has enumerable own keys");
if (Object.prototype.toString.call(db) !== "[object KeePassDatabase]") throw Error("toStringTag");
if (!String(db).includes('name: "vault"')) throw Error("toString must include the name");
const summary = JSON.parse(JSON.stringify(db));
if (summary.name !== "vault" || summary.closed !== false || summary.entries !== 0) {
    throw Error("toJSON must include name, closed, and entries");
}
db.close();
if (db.closed !== true) throw Error("close did not mark the handle");
db.close();
"#,
    );
}

#[test]
fn round_trip_redaction_and_reveal() {
    run_js(&format!(
        r#"
import {{ create, open, openSync }} from "vael:keepass";
const password = "{CANARY}";
const db = create({{ name: "vault" }});
const root = db.rootGroup();
if (root.path !== "" || root.parentUuid !== null) throw Error("root shape");
const entry = db.createEntry(root.uuid, {{
    title: "mail-canary",
    username: "alice-canary",
    password,
    notes: "notes-canary",
    fields: [{{ key: "pin", value: "pin-canary", protected: true }}],
    tags: ["tag-canary"],
}});
if (entry.password.protected !== true || entry.password.length !== password.length) {{
    throw Error("password snapshot is not a protected length");
}}
const listed = db.listEntries();
if (listed.length !== 1) throw Error("list entries");
const text = JSON.stringify(listed[0]);
for (const canary of [password, "pin-canary"]) {{
    if (text.includes(canary)) throw Error(`snapshot leaked ${{canary}}`);
}}
if (!text.includes("mail-canary")) throw Error("title must be present");
if (listed[0].fields[0].protected !== true || listed[0].fields[0].key !== "pin") {{
    throw Error("protected field shape");
}}
if (listed[0].hasOtp !== false) throw Error("hasOtp must be false without a field");
if (db.revealPassword(entry.uuid) !== password) throw Error("revealPassword");
if (db.revealField(entry.uuid, "pin") !== "pin-canary") throw Error("revealField");
if (db.revealField(entry.uuid, "UserName") !== "alice-canary") throw Error("reveal standard field");
const rendered = String(db);
const json = JSON.stringify(db.toJSON());
for (const canary of [password, "mail-canary", "alice-canary", "notes-canary"]) {{
    if (rendered.includes(canary) || json.includes(canary)) throw Error("handle leaked a secret");
}}
const bytes = db.toBytesSync({{ password }});
if (!(bytes instanceof Uint8Array) || bytes.length === 0) throw Error("saveSync bytes");
const asyncBytes = await db.toBytes({{ password }});
if (!(asyncBytes instanceof Uint8Array) || asyncBytes.length === 0) throw Error("async save bytes");
const asyncDb = await open(asyncBytes, {{ password }});
if (asyncDb.revealPassword(entry.uuid) !== password) throw Error("async open round trip");
asyncDb.close();
const reopened = openSync(bytes, {{ password }});
if (reopened.revealPassword(entry.uuid) !== password) throw Error("round trip reveal");
const wrong = (() => {{
    try {{ openSync(bytes, {{ password: "wrong-password" }}); }}
    catch (error) {{
        if (!(error instanceof Error) || error.code !== "VAEL_KEEPASS_AUTH") throw error;
        if (error.message !== "KDBX authentication failed") throw Error("auth message");
        if (error.message.includes(password)) throw Error("auth message leaked");
        return true;
    }}
    return false;
}})();
if (!wrong) throw Error("wrong password must fail");
reopened.close();
let closed = false;
try {{ reopened.meta(); }}
catch (error) {{
    if (!(error instanceof Error) || error.code !== "VAEL_KEEPASS_CLOSED") throw error;
    closed = true;
}}
if (!closed) throw Error("closed handle did not reject");
"#
    ));
}

#[test]
fn reverses_recycle_move_delete_and_merge() {
    run_js(&format!(
        r#"
import {{ create }} from "vael:keepass";
const password = "{CANARY}";
const db = create();
const root = db.rootGroup();
const outer = db.createGroup(root.uuid, {{ name: "outer" }});
const inner = db.createGroup(outer.uuid, {{ name: "inner" }});
const entry = db.createEntry(inner.uuid, {{ title: "mobile", password }});
if (db.findEntryByPath("OUTER/INNER/MOBILE") === null) throw Error("path lookup");
if (db.findEntryByPath("OUTER/INNER/MOBILE", {{ comparison: "ordinal" }}) !== null) throw Error("ordinal path lookup");
let cycle = false;
try {{ db.move(outer.uuid, inner.uuid); }}
catch (error) {{
    if (error.code !== "VAEL_KEEPASS_CYCLE") throw error;
    cycle = true;
}}
if (!cycle) throw Error("cycle not rejected");
db.deleteEntry(entry.uuid, {{ mode: "recycle" }});
if (db.findByUuid(entry.uuid) === null) throw Error("recycled entry disappeared");
if (db.emptyRecycleBin() !== 1) throw Error("empty recycle count");
if (db.findByUuid(entry.uuid) !== null) throw Error("purged entry survived");
const source = create();
const sourceRoot = source.rootGroup();
const merged = source.createEntry(sourceRoot.uuid, {{ title: "merged" }});
db.merge(source, "keep-target");
if (db.findEntryByPath("merged") === null) throw Error("merge did not copy entry");
if (db.revealField(merged.uuid, "Title") !== "merged") throw Error("merged reveal");
source.close();
let closedSource = false;
try {{ db.merge(source, "keep-target"); }}
catch (error) {{
    if (error.code !== "VAEL_KEEPASS_CLOSED") throw error;
    closedSource = true;
}}
if (!closedSource) throw Error("closed merge source accepted");
"#
    ));
}

#[test]
fn otp_functions_and_attachments() {
    run_js(
        r#"
import {
    create,
    hotp,
    parseOtpUri,
    totp,
    verifyHotp,
    verifyTotp,
} from "vael:keepass";
const uri = "otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example";
const config = parseOtpUri(uri);
if ("secret" in config) throw Error("OTP config leaked a secret");
if (config.secretLength !== 20 || config.kind !== "totp") throw Error("OTP config shape");
const params = { secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ" };
if (totp(params, 59) !== "287082") throw Error("RFC 6238 vector");
if (!verifyTotp("287082", params, 59, 1)) throw Error("verifyTotp");
const hotpParams = { secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", counter: 0 };
const code = hotp(hotpParams);
if (typeof code !== "string" || code.length !== 6) throw Error("hotp code");
if (!verifyHotp(code, hotpParams, 0)) throw Error("verifyHotp");
const db = create();
const root = db.rootGroup();
const entry = db.createEntry(root.uuid, { title: "otp" });
db.setOtp(entry.uuid, uri);
if (db.totp(entry.uuid, 59) !== "287082") throw Error("entry totp");
db.setOtpParams(entry.uuid, { secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", account: "bob" });
if (typeof db.totp(entry.uuid, 59) !== "string") throw Error("setOtpParams");
if (db.clearOtp(entry.uuid) !== true) throw Error("clearOtp");
if (db.clearOtp(entry.uuid) !== false) throw Error("clearOtp again");
db.setAttachment(entry.uuid, "note.txt", new Uint8Array([1, 2, 3]), { protected: true });
const revealed = db.revealAttachment(entry.uuid, "note.txt");
if (!(revealed instanceof Uint8Array) || revealed.length !== 3 || revealed[2] !== 3) {
    throw Error("revealAttachment");
}
db.removeAttachment(entry.uuid, "note.txt");
let missing = false;
try { db.revealAttachment(entry.uuid, "note.txt"); }
catch (error) { if (error.code !== "VAEL_KEEPASS_NOT_FOUND") throw error; missing = true; }
if (!missing) throw Error("removed attachment survived");
"#,
    );
}

#[test]
fn strict_option_validation() {
    run_js(
        r#"
import { create, openSync, parseOtpUri } from "vael:keepass";
function expectTypeError(fn, label) {
    try { fn(); }
    catch (error) {
        if (!(error instanceof TypeError)) throw error;
        if ("code" in error) throw Error(label + ": unexpected code");
        return;
    }
    throw Error(label + ": expected TypeError");
}
const db = create();
const bytes = db.toBytesSync({ password: "password" });
expectTypeError(() => create({ unknown: true }), "unknown key");
expectTypeError(() => create(null), "null options");
expectTypeError(() => create([]), "array options");
expectTypeError(() => create(new Date()), "class instance");
expectTypeError(() => create(Object.create({ inherited: 1 })), "inherited prototype");
const getter = {};
Object.defineProperty(getter, "name", { enumerable: true, get: () => "x" });
expectTypeError(() => create(getter), "getter");
const symbol = {};
symbol[Symbol("x")] = 1;
expectTypeError(() => create(symbol), "symbol key");
expectTypeError(() => openSync([], { password: "password" }), "non Uint8Array");
expectTypeError(() => openSync(bytes, { password: "password" }, { nope: true }), "unknown open key");
expectTypeError(() => openSync(bytes, { password: "password" }, {}, 1), "extra open argument");
expectTypeError(() => parseOtpUri(), "missing uri");
expectTypeError(() => parseOtpUri("x", "y"), "extra uri");
expectTypeError(() => db.listEntries({ group: 1 }), "uuid type");
expectTypeError(() => db.listEntries({ recursive: "yes" }), "boolean type");
"#,
    );
}

#[test]
fn async_save_preserves_writer_settings() {
    run_js(&format!(
        r#"
import {{ create, openSync }} from "vael:keepass";
const password = "{CANARY}";
const seed = create();
const aes = seed.toBytesSync({{ password }}, {{ preset: "compatible" }});
seed.close();
const db = openSync(aes, {{ password }});
if (db.meta().loadedKdf !== "aes") throw Error(`expected aes-kdf, got ${{db.meta().loadedKdf}}`);
await db.toBytes({{ password }}, {{ preset: "recommended" }});
const after = db.toBytesSync({{ password }});
db.close();
const reopened = openSync(after, {{ password }});
if (reopened.meta().loadedKdf !== "argon2id") {{
    throw Error(`async save dropped writer settings: ${{reopened.meta().loadedKdf}}`);
}}
reopened.close();
"#
    ));
}

#[test]
fn shared_array_buffer_and_proxy_inputs_are_rejected() {
    run_js(
        r#"
import { create, openSync } from "vael:keepass";
function expectTypeError(fn, label) {
    try { fn(); }
    catch (error) {
        if (!(error instanceof TypeError)) throw error;
        if ("code" in error) throw Error(label + ": unexpected code");
        return;
    }
    throw Error(label + ": expected TypeError");
}
const owner = create();
const bytes = owner.toBytesSync({ password: "password" });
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
void bytes;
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
try { create(); }
catch (error) {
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
    run_js(&format!(
        r#"
import {{ create, openSync }} from "vael:keepass";
const seed = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
const password = "{CANARY}";
const db = create();
const root = db.rootGroup();
const entry = db.createEntry(root.uuid, {{ title: "otp" }});
db.setField(entry.uuid, {{ key: "otp", value: "otpauth://totp/Example:alice?secret=" + seed, protected: false }});
db.setField(entry.uuid, {{ key: "TimeOtp-Secret-Base32", value: seed, protected: false }});
db.updateEntry(entry.uuid, {{ notes: "changed" }});
const listed = JSON.stringify(db.listEntries());
const found = JSON.stringify(db.findEntryByPath("otp"));
const history = JSON.stringify(db.history(entry.uuid));
for (const text of [listed, found, history]) {{
    if (text.includes(seed)) throw Error("snapshot leaked an OTP seed");
}}
if (!listed.includes('"hasOtp":true')) throw Error("hasOtp must be true while OTP fields exist");
if (db.clearOtp(entry.uuid) !== true) throw Error("clearOtp must report removal");
if (db.listEntries()[0].hasOtp) throw Error("hasOtp must be false after clearOtp");
if (JSON.stringify(db.listEntries()).includes(seed)) throw Error("clearOtp left the seed");
let missing = false;
try {{ db.totp(entry.uuid, 59); }}
catch (error) {{ if (error.code !== "VAEL_KEEPASS_NOT_FOUND") throw error; missing = true; }}
if (!missing) throw Error("totp survived clearOtp");
const bytes = db.toBytesSync({{ password }});
db.close();
const reopened = openSync(bytes, {{ password }});
if (reopened.listEntries()[0].hasOtp) throw Error("saved file kept OTP");
let revealFailed = false;
try {{ reopened.revealField(entry.uuid, "TimeOtp-Secret-Base32"); }}
catch (error) {{ if (error.code !== "VAEL_KEEPASS_NOT_FOUND") throw error; revealFailed = true; }}
if (!revealFailed) throw Error("saved file kept a fallback OTP field");
reopened.close();
"#
    ));
}

#[test]
fn save_file_is_0600_and_refuses_symlinks() {
    let dir = tempfile::tempdir().expect("temp dir");
    let destination = dir.path().join("vault.kdbx");
    let link = dir.path().join("link.kdbx");
    // Unix always creates the link. Windows returns false when the process
    // lacks SeCreateSymbolicLinkPrivilege, so the rejection check is skipped
    // instead of treating a missing link as an accepted destination.
    let symlink_created = create_test_symlink(&destination, &link);
    let destination = destination.to_str().expect("path").to_owned();
    let link = link.to_str().expect("path").to_owned();
    let script = format!(
        r#"
import {{ create, openFileSync }} from "vael:keepass";
const password = "{CANARY}";
const db = create();
const root = db.rootGroup();
db.createEntry(root.uuid, {{ title: "file", password }});
db.saveAsSync({destination}, {{ password }});
const reopened = openFileSync({destination}, {{ password }});
if (reopened.revealPassword(reopened.listEntries()[0].uuid) !== password) throw Error("file round trip");
if ({symlink_created}) {{
    let unsafe = false;
    try {{ db.saveAsSync({link}, {{ password }}); }}
    catch (error) {{ if (error.code !== "VAEL_KEEPASS_UNSAFE_PATH") throw error; unsafe = true; }}
    if (!unsafe) throw Error("symlink destination accepted");
}}
"#,
        destination = serde_json::to_string(&destination).expect("json"),
        link = serde_json::to_string(&link).expect("json"),
        symlink_created = if symlink_created { "true" } else { "false" },
    );
    run_js(&script);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&destination)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}

/// Points `link` at `destination`.
///
/// Returns true when the symlink exists. Callers must skip the JS rejection
/// assertion when this returns false, or a missing link is treated as accepted.
#[cfg(unix)]
fn create_test_symlink(destination: &std::path::Path, link: &std::path::Path) -> bool {
    std::os::unix::fs::symlink(destination, link).expect("symlink");
    true
}

#[cfg(windows)]
fn create_test_symlink(destination: &std::path::Path, link: &std::path::Path) -> bool {
    match std::os::windows::fs::symlink_file(destination, link) {
        Ok(()) => true,
        // ERROR_PRIVILEGE_NOT_HELD: no SeCreateSymbolicLinkPrivilege.
        Err(err) if err.raw_os_error() == Some(1314) => false,
        Err(err) => panic!("create symlink: {err}"),
    }
}

#[cfg(not(any(unix, windows)))]
fn create_test_symlink(destination: &std::path::Path, link: &std::path::Path) -> bool {
    let _ = (destination, link);
    false
}

#[test]
fn constructable_database_pending_try_and_bound_save_flows() {
    run_js(
        r#"
import { Database, create } from "vael:keepass";
import { Fail, Ok, isFail, isOk, isResult } from "vael:results";
import * as fs from "vael:fs";

const password = "pw-constructable";
const seed = create();
seed.createEntry(seed.rootGroup().uuid, { title: "mail", password: "entry-pw" });
const bytes = seed.toBytesSync({ password });
seed.close();

const empty = new Database();
if (!empty.opened || empty.closed) throw Error("new Database() must be open");
empty.close();

const pending = new Database(bytes, { password: "wrong" });
if (pending.opened || pending.closed) throw Error("pending handle state");
let notOpen = false;
try { pending.meta(); } catch (error) {
    if (error.code === "VAEL_KEEPASS_INVALID" && error.message.includes("not open")) notOpen = true;
    else throw error;
}
if (!notOpen) throw Error("pending meta must throw VAEL_KEEPASS_INVALID not-open");
const failed = pending.tryOpenSync();
if (!isResult(failed) || !isFail(failed) || !(failed instanceof Fail)) throw Error("tryOpenSync must be a genuine Fail");
if (failed.ok !== false || failed.failed !== true || failed.error.code !== "VAEL_KEEPASS_AUTH") throw Error("Fail shape");
if (failed.then !== undefined) throw Error("Fail must not be thenable");
pending.close();

const db = new Database(bytes, { password });
const opened = await db.tryOpen();
if (!isOk(opened) || !(opened instanceof Ok) || opened.value !== undefined) throw Error("tryOpen must be a genuine Ok");
if (!db.opened) throw Error("db must be opened after tryOpen");
if (db.findEntryByPath("mail") === null) throw Error("entry missing after open");
const retained = db.tryToBytesSync();
if (!retained.ok || !(retained.value instanceof Uint8Array)) throw Error("tryToBytesSync retained");
const explicit = await db.toBytes({ password });
if (!(explicit instanceof Uint8Array)) throw Error("async toBytes");
db.close();

let disposed;
{
    await using handle = new Database(bytes, { password });
    disposed = handle;
    await handle.open();
    if (!handle.opened) throw Error("await using handle must open");
}
if (!disposed.closed || disposed.opened) throw Error("await using must close");

const dir = fs.mkdtempSync();
try {
    const vault = dir + "/vault.kdbx";
    const created = new Database();
    created.saveAsSync(vault, { password });
    created.createEntry(created.rootGroup().uuid, { title: "bound-entry" });
    created.saveSync();
    created.close();
    const fromFile = new Database(vault, { password });
    if (fromFile.opened) throw Error("file handle must start pending");
    fromFile.openSync();
    if (fromFile.findEntryByPath("bound-entry") === null) throw Error("bound save roundtrip");
    const saved = await fromFile.trySave();
    if (!isOk(saved)) throw Error("trySave retained must be Ok");
    fromFile.close();
    const unbound = new Database();
    const unboundFail = unbound.trySaveSync();
    if (!isFail(unboundFail) || unboundFail.error.code !== "VAEL_KEEPASS_INVALID") throw Error("unbound trySaveSync must Fail");
    unbound.close();
} finally {
    fs.rmSync(dir, { recursive: true });
}
"#,
    );
}

#[test]
fn r2_polish_regressions_envelope_concurrency_and_format() {
    run_js(
        r#"
import { Database, KeePassError, create, openFileSync, openSync } from "vael:keepass";
import * as fs from "vael:fs";

const password = "pw-r2-core";
const seed = create();
seed.createEntry(seed.rootGroup().uuid, { title: "mail", password: "entry-pw" });
const bytes = seed.toBytesSync({ password });
seed.close();

// Object.prototype envelope poisoning cannot forge limit/reason or rename
// the error into a TypeError.
try {
    Object.prototype.limit = { parameter: "argon2Memory", actual: 1, maximum: 2 };
    Object.prototype.reason = "poisoned";
    Object.prototype.name = "TypeError";
    const wrong = new Database(bytes, { password: "wrong-r2" });
    const fail = wrong.tryOpenSync();
    if (!fail.failed || fail.error.code !== "VAEL_KEEPASS_AUTH") throw Error("poisoned tryOpenSync");
    if (Object.prototype.hasOwnProperty.call(fail.error, "limit")) throw Error("forged limit");
    if (Object.prototype.hasOwnProperty.call(fail.error, "reason")) throw Error("forged reason");
    if (fail.error.name !== "KeePassError") throw Error("forged name");
    wrong.close();
} finally {
    delete Object.prototype.limit;
    delete Object.prototype.reason;
    delete Object.prototype.name;
}

// Error[Symbol.hasInstance] poisoning cannot suppress or spoof detection.
{
    const db = new Database(bytes, { password });
    db.openSync();
    try {
        Object.defineProperty(Error, Symbol.hasInstance, { configurable: true, writable: true, value: () => false });
        let caught;
        try { db.tryToBytesSync({ password: "" }); } catch (e) { caught = e; }
        if (caught) throw Error(`tryToBytesSync rethrew under hasInstance=false: ${caught}`);
        const failAgain = db.tryToBytesSync({ password: "" });
        if (!failAgain.failed) throw Error("tryToBytesSync must Fail under hasInstance=false");
        Object.defineProperty(Error, Symbol.hasInstance, { configurable: true, writable: true, value: () => true });
        const fake = Object.setPrototypeOf({}, KeePassError.prototype);
        if (fake instanceof KeePassError) throw Error("forged instanceof under hasInstance=true");
    } finally {
        delete Error[Symbol.hasInstance];
        db.close();
    }
}

// Resizable views are rejected without invoking a shadowed buffer getter.
{
    let called = false;
    const view = new Uint8Array(new ArrayBuffer(16, { maxByteLength: 16 }));
    Object.defineProperty(view, "buffer", { configurable: true, get() { called = true; throw Error("evil"); } });
    let caught;
    try { new Database(view, { password }); } catch (e) { caught = e; }
    if (!(caught instanceof TypeError)) throw Error("resizable view must TypeError");
    if (called) throw Error("shadowed buffer getter invoked");
}

// Prototype-laundered Date rejected as credentials.
{
    const evil = Object.setPrototypeOf(new Date(), null);
    evil.password = password;
    let caught;
    try { new Database(bytes, evil); } catch (e) { caught = e; }
    if (!(caught instanceof TypeError)) throw Error("laundered Date credentials must TypeError");
}

const dir = fs.mkdtempSync();
try {
    const vault = dir + "/vault.kdbx";
    const db = new Database();
    db.saveAsSync(vault, { password });
    if (db.meta().loadedVersion !== "4.1") throw Error("expected a 4.1 vault after saveAsSync");
    let caught;
    try { db.saveAsSync(dir + "/missing/v.kdbx", undefined, { preset: "kdbx3" }); } catch (e) { caught = e; }
    if (!(caught instanceof KeePassError)) throw Error("failed kdbx3 saveAsSync must throw KeePassError");
    if (db.meta().loadedVersion !== "4.1") throw Error("failed kdbx3 write downgraded the vault");

    // Overlapping saves are rejected; close cancels an in-flight save.
    const flight = db.save();
    let busy;
    try { db.saveSync(); } catch (e) { busy = e; }
    if (!busy || busy.code !== "VAEL_KEEPASS_INVALID") throw Error("saveSync during async save must be VAEL_KEEPASS_INVALID");
    db.close();
    let cancelled;
    try { await flight; } catch (e) { cancelled = e; }
    if (!cancelled || cancelled.code !== "VAEL_KEEPASS_CLOSED") throw Error("close during save must reject VAEL_KEEPASS_CLOSED");

    const reopened = openFileSync(vault, { password });
    if (reopened.meta().loadedVersion !== "4.1") throw Error("persisted vault must remain 4.1");
    reopened.close();
} finally {
    fs.rmSync(dir, { recursive: true });
}
"#,
    );
}

#[test]
fn prototype_laundered_string_iterator_rejected_on_v8() {
    run_js(
        r#"
import { create } from "vael:keepass";
const laundered = Object.setPrototypeOf("abc"[Symbol.iterator](), null);
let createErr;
try { create(laundered); } catch (e) { createErr = e; }
if (!(createErr instanceof TypeError)) throw Error("laundered string iterator create options must TypeError");
const db = create();
let bytesErr;
try { db.toBytesSync({ password: "pw" }, laundered); } catch (e) { bytesErr = e; }
if (!(bytesErr instanceof TypeError)) throw Error("laundered string iterator save options must TypeError");
let credsErr;
try { db.toBytesSync(laundered); } catch (e) { credsErr = e; }
if (!(credsErr instanceof TypeError)) throw Error("laundered string iterator credentials must TypeError");
db.close();
"#,
    );
}

#[test]
fn weakset_add_tamper_before_keepass_import_does_not_hijack_results_on_v8() {
    // No static `vael:keepass`/`vael:results` import: tamper first, then
    // resolve both through the registry. Eager bootstrap of
    // `vael:results` (before any user code) means the installer already
    // ran under pristine globals, so the poisoned `WeakSet.prototype.add`
    // cannot hijack `Ok` branding.
    run_js(
        r#"
const originalAdd = WeakSet.prototype.add;
WeakSet.prototype.add = function () { throw new Error("weakset-add hijack"); };
let db;
try {
    const keepass = Vael.getBuiltInModule("vael:keepass");
    if (!keepass || typeof keepass.create !== "function") throw Error("keepass registry missing");
    const results = Vael.getBuiltInModule("vael:results");
    db = keepass.create();
    const result = db.tryToBytesSync({ password: "pw-tamper" });
    if (!results.isResult(result)) throw Error("tryToBytesSync result must be a genuine Result after WeakSet tamper");
    if (!results.isOk(result)) throw Error("tryToBytesSync result must be Ok after WeakSet tamper");
    if (result.ok !== true || result.failed !== false || result.status !== "ok") throw Error("Ok flags after tamper");
    if (!(result.value instanceof Uint8Array) || result.value.length === 0) throw Error("Ok value after tamper");
    if (result.tuple[0] !== null || !(result.tuple[1] instanceof Uint8Array)) throw Error("Ok tuple after tamper");
    if (result.valueOrThrow() !== result.value) throw Error("valueOrThrow after tamper");
} finally {
    WeakSet.prototype.add = originalAdd;
    if (db) db.close();
}
"#,
    );
}
