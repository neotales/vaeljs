import test from "vael:test";
import assert from "vael:assert";
import { UNIX, WINDOWS } from "vael:os";
import * as osProc from "vael:os/proc";
import { current, findByName, get, isRunning, list } from "vael:os/proc";

function assertValidProcessInfo(info: osProc.ProcessInfo): void {
    assert.ok(info !== null && typeof info === "object");
    assert.strictEquals(Object.getPrototypeOf(info), null);
    assert.strictEquals(Object.isFrozen(info), true);
    assert.strictEquals(typeof info.pid, "number");
    assert.ok(Number.isSafeInteger(info.pid) && info.pid >= 1);
    assert.ok(info.ppid === null || (Number.isSafeInteger(info.ppid) && info.ppid >= 1));
    assert.strictEquals(typeof info.name, "string");
    assert.ok(info.exe === null || typeof info.exe === "string");
    assert.ok(Array.isArray(info.cmdline) && Object.isFrozen(info.cmdline));
    for (const arg of info.cmdline) {
        assert.strictEquals(typeof arg, "string");
    }
    assert.ok(info.uid === null || typeof info.uid === "number");
}

test("vael:os/proc registry, list, and module namespace share frozen identity", async () => {
    const modList = Vael.getBuiltInModulesList();
    assert.ok(modList.includes("vael:os/proc"));
    assert.ok(!modList.includes("os/proc"));

    const registry = Vael.getBuiltInModule("vael:os/proc");
    const dynamic = await import("vael:os/proc");
    const alias = await import("VAEL:os/proc");

    assert.ok(registry !== undefined && typeof registry === "object");
    assert.strictEquals(Object.isFrozen(registry), true);
    assert.strictEquals(Object.isExtensible(osProc), false);
    assert.ok(osProc !== registry);
    assert.strictEquals(dynamic, osProc);
    assert.strictEquals(alias, osProc);
    assert.ok(!("default" in osProc));

    assert.equals(Object.keys(osProc).sort(), [
        "current",
        "findByName",
        "get",
        "isRunning",
        "list",
    ]);
    assert.strictEquals(current, registry.current);
    assert.strictEquals(list, registry.list);
    assert.strictEquals(get, registry.get);
    assert.strictEquals(findByName, registry.findByName);
    assert.strictEquals(isRunning, registry.isRunning);
});

test("vael:os/proc queries current, list, get, findByName, and isRunning", () => {
    const me = current();
    assertValidProcessInfo(me);
    assert.ok(me.name.length > 0);
    if (UNIX) {
        assert.strictEquals(typeof me.uid, "number");
    }
    if (WINDOWS) {
        assert.strictEquals(me.uid, null);
    }
    assert.strictEquals(isRunning(me.pid), true);

    const fetched = get(me.pid);
    assert.ok(fetched !== null);
    assertValidProcessInfo(fetched);
    assert.strictEquals(fetched.pid, me.pid);
    assert.strictEquals(fetched.name, me.name);

    const all = list();
    assert.ok(Array.isArray(all) && Object.isFrozen(all));
    assert.ok(all.length > 0 && all.length <= 65_536);
    assert.ok(all.some((p) => p.pid === me.pid));
    assertValidProcessInfo(all[0]);

    const exact = findByName(me.name);
    assert.ok(Array.isArray(exact) && Object.isFrozen(exact));
    assert.ok(exact.some((p) => p.pid === me.pid));

    const upper = me.name.toUpperCase();
    const ci = findByName(upper, { caseSensitive: false });
    assert.ok(ci.some((p) => p.pid === me.pid));

    if (me.name !== upper) {
        const cs = findByName(upper, { caseSensitive: true });
        assert.ok(!cs.some((p) => p.pid === me.pid));
    }

    const nonexistentPid = WINDOWS ? 0xffff_fffd : 0x7fff_ffff;
    assert.strictEquals(get(nonexistentPid), null);
    assert.strictEquals(isRunning(nonexistentPid), false);
});

test("vael:os/proc validates inputs strictly", () => {
    assert.throws(() => {
        (current as unknown as (x: number) => unknown)(1);
    }, TypeError);
    assert.throws(() => {
        (list as unknown as (x: number) => unknown)(1);
    }, TypeError);
    assert.throws(() => {
        get(0);
    }, RangeError);
    assert.throws(() => {
        get(-1);
    }, RangeError);
    assert.throws(() => {
        get(1.5);
    }, RangeError);
    assert.throws(() => {
        (get as unknown as (x: string) => unknown)("1");
    }, TypeError);
    assert.throws(() => {
        isRunning(0);
    }, RangeError);
    assert.throws(() => {
        (isRunning as unknown as (x: string) => unknown)("1");
    }, TypeError);
    assert.throws(() => {
        findByName("bad\0name");
    }, TypeError);
    assert.throws(() => {
        (findByName as unknown as (x: number) => unknown)(123);
    }, TypeError);
    assert.throws(() => {
        findByName("sh", { caseSensitive: "yes" as never });
    }, TypeError);
    assert.throws(() => {
        findByName("sh", [] as never);
    }, TypeError);
    assert.throws(() => {
        findByName("sh", new Proxy({}, {}) as never);
    }, TypeError);
    assert.throws(() => {
        findByName("sh", (() => {}) as never);
    }, TypeError);
    assert.throws(() => {
        findByName("sh", { get caseSensitive() { return true; } } as never);
    }, TypeError);
});
