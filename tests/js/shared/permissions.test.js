import test from "vael:test";
import assert from "vael:assert";
import { get } from "vael:os/env";
import process from "node:process";
import * as nfs from "node:fs";

function throwsWith(fn, predicate, message) {
    try {
        fn();
    } catch (error) {
        assert.ok(predicate(error), message + ": " + String(error && error.code));
        return;
    }
    throw new Error("expected throw: " + message);
}

async function rejectsWith(fn, predicate, message) {
    try {
        await fn();
    } catch (error) {
        assert.ok(predicate(error), message + ": " + String(error && error.code));
        return;
    }
    throw new Error("expected rejection: " + message);
}

// Default CLI runs are the sealed allow-all fast path: the facade reports
// granted/locked/sealed, descriptors are validated strictly in Rust, and
// revocation is refused once sealed. Scoped-engine enforcement (denied
// reads, paired error codes, revocation effects) is covered by the Rust
// suites in vaeljs-core/tests/permissions.rs and
// vaeljs-lite-core/tests/permissions.rs.
test("Vael.permissions facade surface and frozen snapshots", async () => {
    const perms = Vael.permissions;
    assert.strictEquals(typeof perms, "object");
    assert.strictEquals(Object.isFrozen(perms), true);
    assert.strictEquals(Object.isFrozen(Vael), true);
    assert.strictEquals(perms.status, perms.querySync);
    assert.strictEquals(perms.isLocked(), true);
    assert.strictEquals(perms.isSealed(), true);

    const status = perms.querySync({ domain: "env", verb: "read", target: "key:APP_X" });
    assert.strictEquals(status.state, "granted");
    assert.strictEquals(status.locked, true);
    assert.strictEquals(status.sealed, true);
    assert.strictEquals(typeof status.revision, "string");
    assert.strictEquals(Object.isFrozen(status), true);
    assert.strictEquals(Object.isFrozen(status.descriptor), true);
    assert.strictEquals(status.descriptor.domain, "env");
    assert.strictEquals(status.descriptor.verb, "read");
    assert.strictEquals(status.descriptor.target, "key:APP_X");

    const asyncStatus = await perms.query({ domain: "fs", verb: "read", target: "tree:./in" });
    assert.strictEquals(asyncStatus.state, "granted");
    assert.strictEquals(Object.isFrozen(asyncStatus), true);

    // The second snapshot is a fresh object, not a live view.
    const again = perms.querySync({ domain: "env", verb: "read", target: "key:APP_X" });
    assert.ok(again !== status, "fresh snapshot identity");
    assert.ok(again.descriptor !== status.descriptor, "fresh descriptor identity");
});

test("invalid permission descriptors throw TypeError", async () => {
    const perms = Vael.permissions;
    const invalid = [
        null,
        undefined,
        42,
        "env",
        [],
        { domain: 7 },
        { verb: "read" },
        { domain: "env", verb: "bogus" },
        { domain: "env", extra: 1 },
        { domain: "env", verb: 3 },
        { domain: "bogus" },
        Object.create({ domain: "env" }),
        new Proxy({}, {}),
    ];
    for (const descriptor of invalid) {
        throwsWith(
            () => perms.querySync(descriptor),
            (error) => error.name === "TypeError",
            "invalid descriptor",
        );
    }
    let getterCalled = false;
    const getterDesc = {};
    Object.defineProperty(getterDesc, "domain", {
        enumerable: true,
        get() {
            getterCalled = true;
            return "env";
        },
    });
    throwsWith(
        () => perms.querySync(getterDesc),
        (error) => error.name === "TypeError",
        "getter descriptor",
    );
    assert.strictEquals(getterCalled, false);
    await rejectsWith(
        () => perms.query({ domain: "env", bogus: true }),
        (error) => error.name === "TypeError",
        "async invalid descriptor",
    );
});

test("guest listener registration is locked and sealed revocation refuses", async () => {
    const perms = Vael.permissions;
    throwsWith(
        () => perms.on("env:read", () => true),
        (error) => error.code === "VAEL_PERMISSIONS_LOCKED",
        "on locked",
    );
    throwsWith(
        () => perms.once("env:read", () => true),
        (error) => error.code === "VAEL_PERMISSIONS_LOCKED",
        "once locked",
    );
    throwsWith(
        () => perms.revokeSync({ domain: "env", verb: "read", target: "key:APP_X" }),
        (error) => error.code === "VAEL_PERMISSIONS_SEALED",
        "sealed revokeSync",
    );
    await rejectsWith(
        () => perms.revoke({ domain: "env", verb: "read", target: "key:APP_X" }),
        (error) => error.code === "VAEL_PERMISSIONS_SEALED",
        "sealed revoke",
    );
    // lock/seal are idempotent no-ops on the sealed fast path.
    perms.lock();
    perms.seal();
    assert.strictEquals(perms.isLocked(), true);
    assert.strictEquals(perms.isSealed(), true);
});

test("default-open env access is unaffected", () => {
    process.env.VAEL_PERM_SHARED = "shared-value";
    assert.strictEquals(process.env.VAEL_PERM_SHARED, "shared-value");
    assert.strictEquals(get("VAEL_PERM_SHARED"), "shared-value");
    delete process.env.VAEL_PERM_SHARED;
    assert.strictEquals(get("VAEL_PERM_SHARED"), undefined);
});

test("fs constants omit O_ACCMODE (Node parity; numeric access modes)", () => {
    assert.strictEquals(nfs.constants.O_RDONLY, 0);
    assert.strictEquals(nfs.constants.O_WRONLY, 1);
    assert.strictEquals(nfs.constants.O_RDWR, 2);
    // Node never publishes O_ACCMODE; the numeric gate masks with
    // the literal 3 internally instead.
    assert.strictEquals(nfs.constants.O_ACCMODE, undefined);
});

test("process.env defineProperty pre-validates descriptors", () => {
    const key = "VAEL_PERM_SHARED_DEFINE";
    process.env[key] = "before";
    const bad = [
        { value: "x", configurable: false, enumerable: true, writable: true },
        { value: "x", configurable: true, enumerable: false, writable: true },
        { value: "x", configurable: true, enumerable: true, writable: false },
        { get() { return "x"; }, configurable: true, enumerable: true },
        { set(v) { void v; }, configurable: true, enumerable: true },
    ];
    for (const descriptor of bad) {
        throwsWith(
            () => Object.defineProperty(process.env, key, descriptor),
            (error) => error.name === "TypeError",
            "invalid env descriptor",
        );
        assert.strictEquals(process.env[key], "before");
    }
    Object.defineProperty(process.env, key, {
        value: "after",
        configurable: true,
        enumerable: true,
        writable: true,
    });
    assert.strictEquals(process.env[key], "after");
    delete process.env[key];
    assert.strictEquals(process.env[key], undefined);
});
