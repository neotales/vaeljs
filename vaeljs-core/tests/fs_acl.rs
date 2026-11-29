//! V8 integration tests for `vael:fs/acl`.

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
fn exports_identity_and_error_contract() {
    run_js(
        r#"
import * as acl from "vael:fs/acl";
import * as alias from "VAEL:fs/acl";

const registry = Vael.getBuiltInModule("vael:fs/acl");
if (acl !== alias) throw new Error("fs/acl and VAEL:fs/acl differ");
if (alias !== (await import("vael:fs/acl"))) throw new Error("dynamic import differs");
if (registry !== Vael.getBuiltInModule("vael:fs/acl")) throw new Error("registry not cached");
if (!Object.isFrozen(registry)) throw new Error("registry not frozen");
if ("default" in acl) throw new Error("vael:fs/acl must not have a default export");

const expected = [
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
const exported = Object.keys(acl).sort();
const registered = Object.keys(registry).sort();
if (JSON.stringify(exported) !== JSON.stringify(expected)) {
    throw new Error(`unexpected exports: ${JSON.stringify(exported)}`);
}
if (JSON.stringify(exported) !== JSON.stringify(registered)) {
    throw new Error("exports differ from registry");
}
for (const name of expected) {
    if (acl[name] !== registry[name]) throw new Error(`${name} identity mismatch`);
}

if (Vael.getBuiltInModule("fs/acl") !== undefined) {
    throw new Error("bare fs/acl accepted by registry");
}

const err = new acl.AclError("VAEL_FS_ACL_NOT_FOUND", "missing");
if (!(err instanceof Error) || !(err instanceof acl.AclError)) {
    throw new Error("AclError inheritance");
}
if (err.name !== "AclError" || err.code !== "VAEL_FS_ACL_NOT_FOUND") {
    throw new Error("AclError properties");
}
let mutated = false;
try {
    err.code = "OTHER";
    mutated = true;
} catch (e) {
    if (!(e instanceof TypeError)) throw e;
}
if (mutated) throw new Error("AclError.code must be readonly");
"#,
    );
}

#[test]
fn mode_acl_xattr_and_strict_validation() {
    let temp = tempfile::tempdir().expect("temp dir");
    let target = temp.path().join("target.txt");
    fs::write(&target, b"acl test").expect("write target");
    let link = temp.path().join("link.txt");
    let target_str = serde_json::to_string(target.to_str().unwrap()).unwrap();
    #[cfg(unix)]
    let link_str = {
        std::os::unix::fs::symlink(&target, &link).expect("create symlink");
        serde_json::to_string(link.to_str().unwrap()).unwrap()
    };
    #[cfg(windows)]
    let link_str = match std::os::windows::fs::symlink_file(&target, &link) {
        Ok(()) => serde_json::to_string(link.to_str().unwrap()).unwrap(),
        Err(err) if err.raw_os_error() == Some(1314) => "null".to_owned(),
        Err(err) => panic!("create symlink: {err}"),
    };
    let missing_str =
        serde_json::to_string(temp.path().join("missing.txt").to_str().unwrap()).unwrap();

    let script = format!(
        r#"
import {{
    AclError,
    capabilities,
    getAclSync,
    getModeSync,
    getXattrSync,
    listXattrsSync,
    removeXattrSync,
    setAclSync,
    setModeSync,
    setXattrSync,
}} from "vael:fs/acl";

const target = {target_str};
const link = {link_str};
const missing = {missing_str};

const caps = capabilities();
if (!Object.isFrozen(caps) || Object.getPrototypeOf(caps) !== null) throw new Error("caps shape");
if (JSON.stringify(Object.keys(caps).sort()) !== JSON.stringify([
    "platform", "posixAcl", "posixMode", "windowsDacl", "xattr"
])) {{
    throw new Error("caps keys mismatch");
}}

if (caps.posixMode) {{
    setModeSync(target, 0o640);
    const info = getModeSync(target);
    if (!Object.isFrozen(info) || Object.getPrototypeOf(info) !== null) throw new Error("mode shape");
    if (info.permissions !== 0o640) throw new Error(`expected 0o640, got ${{info.permissions}}`);
    if (typeof info.owner !== "number" || typeof info.group !== "number") throw new Error("uid/gid expected");
}}

// Symlink refused when followSymlinks is false
if (link !== null) {{
    let symErr = null;
    try {{
        setModeSync(link, 0o600);
    }} catch (err) {{
        symErr = err;
    }}
    if (!(symErr instanceof AclError) || symErr.code !== "VAEL_FS_ACL_SYMLINK_REFUSED") {{
        throw new Error(`expected VAEL_FS_ACL_SYMLINK_REFUSED, got ${{symErr}}`);
    }}
}}

// Invalid mode > 0o7777 -> VAEL_FS_ACL_INVALID_ARGUMENT
let modeErr = null;
try {{
    setModeSync(target, 0o10000);
}} catch (err) {{
    modeErr = err;
}}
if (!(modeErr instanceof AclError) || modeErr.code !== "VAEL_FS_ACL_INVALID_ARGUMENT") {{
    throw new Error(`expected VAEL_FS_ACL_INVALID_ARGUMENT, got ${{modeErr}}`);
}}

// Missing path -> VAEL_FS_ACL_NOT_FOUND
let notFoundErr = null;
try {{
    getModeSync(missing);
}} catch (err) {{
    notFoundErr = err;
}}
if (!(notFoundErr instanceof AclError) || notFoundErr.code !== "VAEL_FS_ACL_NOT_FOUND") {{
    throw new Error(`expected VAEL_FS_ACL_NOT_FOUND, got ${{notFoundErr}}`);
}}

// ACL inspection & roundtrip
const aclInfo = getAclSync(target);
if (!Object.isFrozen(aclInfo) || Object.getPrototypeOf(aclInfo) !== null) throw new Error("aclInfo shape");
if (JSON.stringify(Object.keys(aclInfo).sort()) !== JSON.stringify(["entries", "mode", "scheme"])) {{
    throw new Error("aclInfo keys");
}}
for (const entry of aclInfo.entries) {{
    if (!Object.isFrozen(entry) || Object.getPrototypeOf(entry) !== null) throw new Error("entry shape");
    if (JSON.stringify(Object.keys(entry).sort()) !== JSON.stringify(["allow", "execute", "principal", "rawMask", "read", "write"])) {{
        throw new Error("entry keys");
    }}
}}

if (aclInfo.scheme === "posix") {{
    setAclSync(target, [
        {{ principal: "owner", allow: true, read: true, write: true, execute: false }},
        {{ principal: "group", allow: true, read: true, write: false, execute: false }},
        {{ principal: "other", allow: true, read: false, write: false, execute: false }},
    ]);
    if (getModeSync(target).permissions !== 0o640) throw new Error("setAclSync mode mismatch");

    let denyErr = null;
    try {{
        setAclSync(target, [{{ principal: "owner", allow: false, read: true, write: false, execute: false }}]);
    }} catch (err) {{
        denyErr = err;
    }}
    if (!(denyErr instanceof AclError) || denyErr.code !== "VAEL_FS_ACL_UNSUPPORTED") {{
        throw new Error(`expected VAEL_FS_ACL_UNSUPPORTED for deny ACE, got ${{denyErr}}`);
    }}

    let winErr = null;
    try {{
        setAclSync(target, [], {{ scheme: "windows" }});
    }} catch (err) {{
        winErr = err;
    }}
    if (!(winErr instanceof AclError) || winErr.code !== "VAEL_FS_ACL_UNSUPPORTED") {{
        throw new Error(`expected VAEL_FS_ACL_UNSUPPORTED for windows scheme, got ${{winErr}}`);
    }}
}}

// Xattr roundtrip (or graceful VAEL_FS_ACL_UNSUPPORTED on filesystems without xattrs)
if (caps.xattr) {{
    try {{
        setXattrSync(target, "user.vael_acl_test", Uint8Array.from([1, 2, 3]));
        const names = listXattrsSync(target);
        if (!names.includes("user.vael_acl_test")) throw new Error("missing xattr in list");
        const val = getXattrSync(target, "user.vael_acl_test");
        if (!(val instanceof Uint8Array) || JSON.stringify(Array.from(val)) !== JSON.stringify([1, 2, 3])) {{
            throw new Error("xattr value mismatch");
        }}
        if (getXattrSync(target, "user.vael_absent") !== null) {{
            throw new Error("absent xattr must return null");
        }}
        removeXattrSync(target, "user.vael_acl_test");
        if (getXattrSync(target, "user.vael_acl_test") !== null) {{
            throw new Error("removed xattr still present");
        }}
        let rmMissingErr = null;
        try {{
            removeXattrSync(target, "user.vael_acl_test");
        }} catch (err) {{
            rmMissingErr = err;
        }}
        if (!(rmMissingErr instanceof AclError) || rmMissingErr.code !== "VAEL_FS_ACL_NOT_FOUND") {{
            throw new Error(`expected VAEL_FS_ACL_NOT_FOUND, got ${{rmMissingErr}}`);
        }}
    }} catch (err) {{
        if (!(err instanceof AclError) || err.code !== "VAEL_FS_ACL_UNSUPPORTED") {{
            throw err;
        }}
    }}
}}

// Strict own-property options & buffer checks
const shared = new SharedArrayBuffer(4);
const sharedView = new Uint8Array(shared);
const resizable = new ArrayBuffer(4, {{ maxByteLength: 8 }});
const resView = new Uint8Array(resizable);
const det = new ArrayBuffer(4);
const detView = new Uint8Array(det);
det.transfer();

for (const fn of [
    () => getModeSync(target, {{ unknown: true }}),
    () => getModeSync(target, Object.create({{ followSymlinks: true }})),
    () => getModeSync(target, new Proxy({{}}, {{}})),
    () => getModeSync(target, {{ get followSymlinks() {{ return false; }} }}),
    () => setXattrSync(target, "user.k", sharedView),
    () => setXattrSync(target, "user.k", resView),
    () => setXattrSync(target, "user.k", detView),
]) {{
    let threw = false;
    try {{
        fn();
    }} catch (err) {{
        threw = err instanceof TypeError;
    }}
    if (!threw) throw new Error("expected TypeError for invalid option/buffer");
}}
"#,
    );
    run_js(&script);
}
