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
let constructed = false;
try {
    new keepass.Database();
    constructed = true;
} catch (error) {
    if (!(error instanceof TypeError)) throw error;
}
if (constructed) throw Error("Database must not be constructable");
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
const bytes = db.saveSync({{ password }});
if (!(bytes instanceof Uint8Array) || bytes.length === 0) throw Error("saveSync bytes");
const asyncBytes = await db.save({{ password }});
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
const bytes = db.saveSync({ password: "password" });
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
const bytes = owner.saveSync({ password: "password" });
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
const bytes = db.saveSync({{ password }});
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
db.saveFileSync({destination}, {{ password }});
const reopened = openFileSync({destination}, {{ password }});
if (reopened.revealPassword(reopened.listEntries()[0].uuid) !== password) throw Error("file round trip");
if ({symlink_created}) {{
    let unsafe = false;
    try {{ db.saveFileSync({link}, {{ password }}); }}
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
