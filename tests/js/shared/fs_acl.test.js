import test from "vael:test";
import assert from "vael:assert";
import { tmpdir } from "node:os";
import { platform } from "vael:os";
import { join } from "vael:path";
import { isNotFoundError, statSync, mkdirSync, rmSync, writeTextFileSync } from "vael:fs";
/** Return whether a path exists; propagate other filesystem errors. */
function pathExists(path) {
    try {
        statSync(path);
        return true;
    } catch (error) {
        if (isNotFoundError(error)) return false;
        throw error;
    }
}
import { execSync, whichSync } from "vael:exec";
import { v4 } from "vael:uuid";
import * as aclMod from "vael:fs/acl";
import {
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
} from "vael:fs/acl";

const EXPECTED_EXPORTS = [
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

function withTempDir(fn) {
    const root = join(tmpdir(), `vaeljs-acl-test-${v4()}`);
    mkdirSync(root, { recursive: true });
    let threw = false;
    try {
        return fn(root);
    } catch (err) {
        threw = true;
        throw err;
    } finally {
        if (pathExists(root)) {
            if (threw) {
                try {
                    rmSync(root, { recursive: true });
                } catch {
                    // Never mask the original failure thrown by `fn`.
                }
            } else {
                rmSync(root, { recursive: true });
            }
        }
    }
}

function assertAclError(fn, expectedCode) {
    let caught;
    try {
        fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(caught instanceof Error, `expected Error (${expectedCode}), got ${caught}`);
    assert.ok(caught instanceof AclError, `expected AclError, got ${caught?.constructor?.name}`);
    assert.strictEquals(caught.name, "AclError");
    assert.strictEquals(
        caught.code,
        expectedCode,
        `expected ${expectedCode}, got ${caught.code} (${caught.message})`,
    );
    assert.strictEquals(typeof caught.message, "string");
    assert.ok(caught.message.length > 0, "AclError message must not be empty");
    return caught;
}

function tryCreateSymlink(target, link) {
    if (platform === "windows") {
        return false;
    }
    const lnPath = whichSync("ln");
    if (lnPath === null) {
        return false;
    }
    const out = execSync([lnPath, "-s", target, link]);
    return out.exitCode === 0;
}

test("vael:fs/acl exposes frozen module shape and AclError prototype", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:fs/acl"), "vael:fs/acl missing from Vael.getBuiltInModulesList()");
    assert.ok(!list.includes("fs/acl"), "bare fs/acl must not be listed");
    assert.strictEquals(Vael.getBuiltInModule("fs/acl"), undefined);

    const reg = Vael.getBuiltInModule("vael:fs/acl");
    assert.ok(reg !== undefined && typeof reg === "object" && reg !== null);
    assert.strictEquals(Vael.getBuiltInModule("vael:fs/acl"), reg);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.strictEquals(Object.isExtensible(aclMod), false);
    assert.ok(!("default" in aclMod), "vael:fs/acl must not have a default export");

    const dyn = await import("vael:fs/acl");
    assert.strictEquals(dyn, aclMod);
    assert.ok(aclMod !== reg, "module namespace must be distinct from registry");
    assert.equals(Object.keys(aclMod).sort(), EXPECTED_EXPORTS);
    assert.equals(Object.keys(reg).sort(), EXPECTED_EXPORTS);

    const namedMap = {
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
    };
    for (const name of EXPECTED_EXPORTS) {
        assert.strictEquals(namedMap[name], reg[name], `${name} named import mismatch`);
        assert.strictEquals(aclMod[name], reg[name], `${name} namespace mismatch`);
        assert.strictEquals(dyn[name], reg[name], `${name} dynamic import mismatch`);
    }

    assert.ok(AclError.prototype instanceof Error);
    const err = new AclError("VAEL_FS_ACL_NOT_FOUND", "missing target");
    assert.ok(err instanceof Error);
    assert.ok(err instanceof AclError);
    assert.strictEquals(err.name, "AclError");
    assert.strictEquals(err.code, "VAEL_FS_ACL_NOT_FOUND");
});

test("vael:fs/acl.capabilities reports frozen platform capability flags", () => {
    const caps = capabilities();
    assert.ok(caps !== null && typeof caps === "object");
    assert.strictEquals(Object.isFrozen(caps), true);
    assert.strictEquals(typeof caps.platform, "string");
    assert.ok(caps.platform.length > 0);
    assert.strictEquals(typeof caps.posixMode, "boolean");
    assert.strictEquals(typeof caps.posixAcl, "boolean");
    assert.strictEquals(typeof caps.xattr, "boolean");
    assert.strictEquals(typeof caps.windowsDacl, "boolean");

    if (platform === "linux") {
        assert.strictEquals(caps.posixMode, true);
        assert.strictEquals(caps.posixAcl, true);
        assert.strictEquals(caps.xattr, true);
        assert.strictEquals(caps.windowsDacl, false);
    } else if (platform === "darwin") {
        assert.strictEquals(caps.posixMode, true);
        assert.strictEquals(caps.posixAcl, false);
        assert.strictEquals(caps.xattr, true);
        assert.strictEquals(caps.windowsDacl, false);
    } else if (platform === "windows") {
        assert.strictEquals(caps.posixMode, false);
        assert.strictEquals(caps.posixAcl, false);
        assert.strictEquals(caps.xattr, false);
        assert.strictEquals(caps.windowsDacl, true);
    }
});

test("vael:fs/acl getModeSync, setModeSync, getAclSync, and setAclSync round-trip on temp file", () => {
    withTempDir((root) => {
        const file = join(root, "acl-target.txt");
        writeTextFileSync(file, "acl test payload");
        const caps = capabilities();

        if (caps.posixMode) {
            setModeSync(file, 0o640);
            const m1 = getModeSync(file);
            assert.strictEquals(m1.permissions, 0o640);
            assert.strictEquals(typeof m1.owner, "number");
            assert.strictEquals(typeof m1.group, "number");
            assert.strictEquals(m1.readonly, false);

            setModeSync(file, 0o444);
            assert.strictEquals(getModeSync(file).readonly, true);

            setModeSync(file, 0o644);
            assert.strictEquals(getModeSync(file).readonly, false);
        } else {
            setModeSync(file, 0o444);
            assert.strictEquals(getModeSync(file).readonly, true);
            setModeSync(file, 0o644);
            assert.strictEquals(getModeSync(file).readonly, false);
        }

        assertAclError(() => setModeSync(file, 0o10000), "VAEL_FS_ACL_INVALID_ARGUMENT");
        assertAclError(() => getModeSync(join(root, "missing.txt")), "VAEL_FS_ACL_NOT_FOUND");

        const acl = getAclSync(file);
        assert.ok(acl !== null && typeof acl === "object");
        assert.ok(Array.isArray(acl.entries) && acl.entries.length > 0);
        for (const entry of acl.entries) {
            assert.strictEquals(typeof entry.principal, "string");
            assert.strictEquals(typeof entry.allow, "boolean");
            assert.strictEquals(typeof entry.read, "boolean");
            assert.strictEquals(typeof entry.write, "boolean");
            assert.strictEquals(typeof entry.execute, "boolean");
            assert.ok(entry.rawMask === null || typeof entry.rawMask === "number");
        }

        if (caps.posixMode) {
            assert.strictEquals(acl.scheme, "posix");
            assert.strictEquals(typeof acl.mode, "number");

            setAclSync(file, [
                { principal: "owner", allow: true, read: true, write: true, execute: false },
                { principal: "group", allow: true, read: true, write: false, execute: false },
                { principal: "other", allow: true, read: false, write: false, execute: false },
            ]);
            assert.strictEquals(getModeSync(file).permissions, 0o640);

            assertAclError(
                () =>
                    setAclSync(file, [
                        { principal: "owner", allow: false, read: true, write: false, execute: false },
                    ]),
                "VAEL_FS_ACL_UNSUPPORTED",
            );
        } else {
            assert.strictEquals(acl.scheme, "windows");
            assert.strictEquals(acl.mode, null);
            setAclSync(file, acl.entries);
        }

        const link = join(root, "acl-link");
        if (tryCreateSymlink(file, link)) {
            assertAclError(
                () => setModeSync(link, 0o600, { followSymlinks: false }),
                "VAEL_FS_ACL_SYMLINK_REFUSED",
            );
            assertAclError(
                () => setAclSync(link, acl.entries, { followSymlinks: false }),
                "VAEL_FS_ACL_SYMLINK_REFUSED",
            );

            // Restore writable mode before cleanup if needed
            setModeSync(file, 0o644);
        }
    });
});

test("vael:fs/acl xattr operations round-trip or report VAEL_FS_ACL_UNSUPPORTED gracefully", () => {
    withTempDir((root) => {
        const file = join(root, "xattr-target.txt");
        writeTextFileSync(file, "xattr test");

        const attrName = "user.vael_test_attr";
        const attrValue = Uint8Array.from([1, 2, 3, 4, 5]);

        let listed;
        try {
            listed = listXattrsSync(file);
        } catch (err) {
            assert.ok(err instanceof AclError, `expected AclError, got ${err}`);
            assert.strictEquals(err.code, "VAEL_FS_ACL_UNSUPPORTED");
            assertAclError(() => getXattrSync(file, attrName), "VAEL_FS_ACL_UNSUPPORTED");
            assertAclError(() => setXattrSync(file, attrName, attrValue), "VAEL_FS_ACL_UNSUPPORTED");
            assertAclError(() => removeXattrSync(file, attrName), "VAEL_FS_ACL_UNSUPPORTED");
            return;
        }

        assert.ok(Array.isArray(listed));

        try {
            setXattrSync(file, attrName, attrValue);
        } catch (err) {
            // Filesystems such as Linux tmpfs may allow listxattr yet reject `user.*` xattrs with ENOTSUP.
            assert.ok(err instanceof AclError, `expected AclError, got ${err}`);
            assert.strictEquals(err.code, "VAEL_FS_ACL_UNSUPPORTED");
            return;
        }

        const afterSet = listXattrsSync(file);
        assert.ok(afterSet.includes(attrName), "set xattr missing from listXattrsSync");

        const readBack = getXattrSync(file, attrName);
        assert.ok(readBack instanceof Uint8Array);
        assert.equals(Array.from(readBack), [1, 2, 3, 4, 5]);
        assert.strictEquals(getXattrSync(file, "user.vael_nonexistent_attr"), null);

        const link = join(root, "xattr-link");
        if (tryCreateSymlink(file, link)) {
            assertAclError(
                () => setXattrSync(link, attrName, attrValue, { followSymlinks: false }),
                "VAEL_FS_ACL_SYMLINK_REFUSED",
            );
            assertAclError(
                () => removeXattrSync(link, attrName, { followSymlinks: false }),
                "VAEL_FS_ACL_SYMLINK_REFUSED",
            );
        }

        removeXattrSync(file, attrName);
        assert.strictEquals(getXattrSync(file, attrName), null);
        assertAclError(() => removeXattrSync(file, attrName), "VAEL_FS_ACL_NOT_FOUND");
    });
});

test("vael:fs/acl frozen entries, required booleans, sparse OOM guard, and getter rejection", () => {
    withTempDir((root) => {
        const file = join(root, "acl-parity.txt");
        writeTextFileSync(file, "parity");

        const caps = capabilities();
        const modeInfo = getModeSync(file);
        const aclInfo = getAclSync(file);
        assert.strictEquals(Object.getPrototypeOf(caps), null);
        assert.strictEquals(Object.getPrototypeOf(modeInfo), null);
        assert.strictEquals(Object.getPrototypeOf(aclInfo), null);
        assert.strictEquals(Object.isFrozen(aclInfo.entries), true);
        if (aclInfo.entries.length > 0) {
            assert.strictEquals(Object.getPrototypeOf(aclInfo.entries[0]), null);
        }

        // Required read/write/execute booleans
        assert.throws(() => setAclSync(file, [{ principal: "owner" }]), TypeError);

        // Sparse array OOM guard (5000 & 0x7fffffff > 4096)
        const sparse5k = [];
        sparse5k.length = 5000;
        assertAclError(() => setAclSync(file, sparse5k), "VAEL_FS_ACL_LIMIT_EXCEEDED");
        const sparseHuge = [];
        sparseHuge.length = 0x7fffffff;
        assertAclError(() => setAclSync(file, sparseHuge), "VAEL_FS_ACL_LIMIT_EXCEEDED");

        // Getter rejection on input entries array without invoking getter
        let getterCalled = 0;
        const trapEntries = [];
        Object.defineProperty(trapEntries, "0", {
            enumerable: true,
            configurable: true,
            get() {
                getterCalled += 1;
                return { principal: "owner", allow: true, read: true, write: false, execute: false };
            },
        });
        assert.throws(() => setAclSync(file, trapEntries), TypeError);
        assert.strictEquals(getterCalled, 0);
    });
});
