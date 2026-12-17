import test from "vael:test";
import assert from "vael:assert";
import { UNIX, WINDOWS } from "vael:os";
import * as osUser from "vael:os/user";
import { current, groups, isElevated, lookup, lookupGroup } from "vael:os/user";

function assertValidOsGroupShape(grp: osUser.OsGroup): void {
    assert.ok(grp !== null && typeof grp === "object");
    assert.strictEquals(Object.getPrototypeOf(grp), null);
    assert.strictEquals(Object.isFrozen(grp), true);
    assert.strictEquals(typeof grp.name, "string");
    assert.ok(grp.name.length > 0);
    assert.ok(grp.gid === null || typeof grp.gid === "number");
    assert.ok(grp.sid === null || typeof grp.sid === "string");
    assert.ok(grp.domain === null || typeof grp.domain === "string");
}

function assertValidOsUserShape(user: osUser.OsUser): void {
    assert.ok(user !== null && typeof user === "object");
    assert.strictEquals(Object.getPrototypeOf(user), null);
    assert.strictEquals(Object.isFrozen(user), true);
    assert.strictEquals(typeof user.username, "string");
    assert.ok(user.username.length > 0);
    assert.ok(user.uid === null || typeof user.uid === "number");
    assert.ok(user.gid === null || typeof user.gid === "number");
    assert.ok(user.sid === null || typeof user.sid === "string");
    assert.ok(user.domain === null || typeof user.domain === "string");
    assert.ok(user.fullName === null || typeof user.fullName === "string");
    assert.ok(user.homeDir === null || typeof user.homeDir === "string");
    assert.ok(user.shell === null || typeof user.shell === "string");
    if (user.primaryGroup !== null) {
        assertValidOsGroupShape(user.primaryGroup);
    }
}

test("vael:os/user registry, list, and module namespace share frozen identity", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:os/user"));
    assert.ok(!list.includes("os/user"));

    const registry = Vael.getBuiltInModule("vael:os/user");
    const dynamic = await import("vael:os/user");
    const alias = await import("VAEL:os/user");

    assert.ok(registry !== undefined && typeof registry === "object");
    assert.strictEquals(Object.isFrozen(registry), true);
    assert.strictEquals(Object.isExtensible(osUser), false);
    assert.ok(osUser !== registry);
    assert.strictEquals(dynamic, osUser);
    assert.strictEquals(alias, osUser);
    assert.ok(!("default" in osUser));

    assert.equals(Object.keys(osUser).sort(), [
        "current",
        "currentAsync",
        "groups",
        "groupsAsync",
        "isElevated",
        "lookup",
        "lookupAsync",
        "lookupGroup",
        "lookupGroupAsync",
    ]);
    assert.strictEquals(current, registry.current);
    assert.strictEquals(lookup, registry.lookup);
    assert.strictEquals(lookupGroup, registry.lookupGroup);
    assert.strictEquals(groups, registry.groups);
    assert.strictEquals(isElevated, registry.isElevated);
});

test("vael:os/user queries current user, lookups, groups, and elevation", () => {
    const me = current();
    assertValidOsUserShape(me);

    const byName = lookup(me.username);
    assert.ok(byName !== null);
    assertValidOsUserShape(byName);
    assert.strictEquals(byName.username, me.username);

    if (UNIX) {
        assert.strictEquals(typeof me.uid, "number");
        assert.strictEquals(typeof me.gid, "number");
        assert.strictEquals(me.sid, null);
        const byUid = lookup(me.uid as number);
        assert.ok(byUid !== null);
        assert.strictEquals(byUid.uid, me.uid);

        if (me.primaryGroup !== null && me.primaryGroup.gid !== null) {
            const byGid = lookupGroup(me.primaryGroup.gid);
            assert.ok(byGid !== null);
            assertValidOsGroupShape(byGid);
            assert.strictEquals(byGid.gid, me.primaryGroup.gid);

            const byGroupName = lookupGroup(me.primaryGroup.name);
            assert.ok(byGroupName !== null);
            assert.strictEquals(byGroupName.gid, me.primaryGroup.gid);
        }
    }

    if (WINDOWS) {
        assert.strictEquals(me.uid, null);
        assert.strictEquals(me.gid, null);
        assert.strictEquals(typeof me.sid, "string");
        const bySid = lookup(me.sid as string);
        assert.ok(bySid !== null);
        assert.strictEquals(bySid.sid, me.sid);

        assert.strictEquals(lookup("S-1-5-18"), null);
        const sysGroup = lookupGroup("S-1-5-18");
        assert.ok(sysGroup !== null);
        assertValidOsGroupShape(sysGroup);
        const admins = lookupGroup("S-1-5-32-544");
        assert.ok(admins !== null);
        assertValidOsGroupShape(admins);
        assert.strictEquals(lookup("S-1-5-32-544"), null);
    }

    const curGroups = groups();
    assert.ok(Array.isArray(curGroups) && Object.isFrozen(curGroups));
    assert.ok(curGroups.length > 0);
    for (const grp of curGroups) {
        assertValidOsGroupShape(grp);
    }

    const namedGroups = groups(me.username);
    assert.ok(Array.isArray(namedGroups) && Object.isFrozen(namedGroups));
    assert.ok(namedGroups.length > 0);

    assert.strictEquals(typeof isElevated(), "boolean");
});

test("vael:os/user returns null/empty for unknown accounts and validates inputs", () => {
    assert.strictEquals(lookup("__vael_nonexistent_user_987654__"), null);
    assert.strictEquals(lookupGroup("__vael_nonexistent_group_987654__"), null);
    assert.equals([...groups("__vael_nonexistent_user_987654__")], []);

    assert.throws(() => {
        (current as unknown as (x: number) => unknown)(1);
    }, TypeError);
    assert.throws(() => {
        (isElevated as unknown as (x: number) => unknown)(1);
    }, TypeError);
    assert.throws(() => {
        (lookup as unknown as (x: boolean) => unknown)(true);
    }, TypeError);
    assert.throws(() => {
        lookup(-1);
    }, RangeError);
    assert.throws(() => {
        lookup("bad\0user");
    }, TypeError);
    assert.throws(() => {
        lookupGroup(-1);
    }, RangeError);
    assert.throws(() => {
        (groups as unknown as (x: number) => unknown)(123);
    }, TypeError);
    assert.throws(() => {
        groups("bad\0user");
    }, TypeError);
});
