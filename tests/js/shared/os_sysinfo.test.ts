import test from "vael:test";
import assert from "vael:assert";
import * as osSysinfo from "vael:os/sysinfo";
import {
    cpus,
    diskUsage,
    hostname,
    loadavg,
    memory,
    networkInterfaces,
    uptime,
} from "vael:os/sysinfo";

test("vael:os/sysinfo registry, list, and module namespace share frozen identity", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:os/sysinfo"));
    assert.ok(!list.includes("os/sysinfo"));

    const registry = Vael.getBuiltInModule("vael:os/sysinfo");
    const dynamic = await import("vael:os/sysinfo");
    const alias = await import("VAEL:os/sysinfo");

    assert.ok(registry !== undefined && typeof registry === "object");
    assert.strictEquals(Object.isFrozen(registry), true);
    assert.strictEquals(Object.isExtensible(osSysinfo), false);
    assert.ok(osSysinfo !== registry);
    assert.strictEquals(dynamic, osSysinfo);
    assert.strictEquals(alias, osSysinfo);
    assert.ok(!("default" in osSysinfo));

    assert.equals(Object.keys(osSysinfo).sort(), [
        "cpus",
        "diskUsage",
        "hostname",
        "loadavg",
        "memory",
        "networkInterfaces",
        "uptime",
    ]);
    assert.strictEquals(hostname, registry.hostname);
    assert.strictEquals(uptime, registry.uptime);
    assert.strictEquals(cpus, registry.cpus);
    assert.strictEquals(memory, registry.memory);
    assert.strictEquals(diskUsage, registry.diskUsage);
    assert.strictEquals(loadavg, registry.loadavg);
    assert.strictEquals(networkInterfaces, registry.networkInterfaces);
});

test("vael:os/sysinfo returns frozen null-prototype hardware and OS metrics", () => {
    const host = hostname();
    assert.strictEquals(typeof host, "string");
    assert.ok(host.trim().length > 0);

    const up = uptime();
    assert.strictEquals(typeof up, "number");
    assert.ok(Number.isFinite(up) && up >= 0);

    const cpuList = cpus();
    assert.ok(Array.isArray(cpuList) && Object.isFrozen(cpuList));
    assert.ok(cpuList.length >= 1);
    for (let i = 0; i < cpuList.length; i += 1) {
        const cpu = cpuList[i];
        assert.strictEquals(Object.getPrototypeOf(cpu), null);
        assert.strictEquals(Object.isFrozen(cpu), true);
        assert.strictEquals(typeof cpu.model, "string");
        assert.ok(cpu.model.length > 0);
        assert.strictEquals(typeof cpu.speedMHz, "number");
        assert.ok(Number.isFinite(cpu.speedMHz) && cpu.speedMHz >= 0);
        assert.strictEquals(cpu.logicalIndex, i);
    }

    const mem = memory();
    assert.strictEquals(Object.getPrototypeOf(mem), null);
    assert.strictEquals(Object.isFrozen(mem), true);
    assert.ok(mem.totalBytes > 0);
    assert.ok(mem.freeBytes >= 0 && mem.freeBytes <= mem.totalBytes);
    assert.ok(mem.availableBytes >= 0 && mem.availableBytes <= mem.totalBytes);
    assert.strictEquals(mem.usedBytes, mem.totalBytes - mem.availableBytes);
    assert.ok(mem.swapTotalBytes >= 0);
    assert.ok(mem.swapFreeBytes >= 0 && mem.swapFreeBytes <= mem.swapTotalBytes);

    const disk = diskUsage(".");
    assert.strictEquals(Object.getPrototypeOf(disk), null);
    assert.strictEquals(Object.isFrozen(disk), true);
    assert.strictEquals(disk.path, ".");
    assert.ok(disk.totalBytes > 0);
    assert.ok(disk.freeBytes >= 0 && disk.freeBytes <= disk.totalBytes);
    assert.ok(disk.availableBytes >= 0 && disk.availableBytes <= disk.totalBytes);
    assert.strictEquals(disk.usedBytes, disk.totalBytes - disk.freeBytes);

    const loads = loadavg();
    assert.ok(Array.isArray(loads) && Object.isFrozen(loads));
    assert.strictEquals(loads.length, 3);
    for (const val of loads) {
        assert.strictEquals(typeof val, "number");
        assert.ok(Number.isFinite(val) && val >= 0);
    }

    const ifaces = networkInterfaces();
    assert.strictEquals(Object.getPrototypeOf(ifaces), null);
    assert.strictEquals(Object.isFrozen(ifaces), true);
    const ifaceNames = Object.keys(ifaces);
    assert.ok(ifaceNames.length >= 1);
    for (const name of ifaceNames) {
        const entries = ifaces[name];
        assert.ok(Array.isArray(entries) && Object.isFrozen(entries));
        for (const entry of entries) {
            assert.strictEquals(Object.getPrototypeOf(entry), null);
            assert.strictEquals(Object.isFrozen(entry), true);
            assert.strictEquals(typeof entry.address, "string");
            assert.strictEquals(typeof entry.netmask, "string");
            assert.ok(entry.family === "IPv4" || entry.family === "IPv6");
            assert.strictEquals(typeof entry.mac, "string");
            assert.strictEquals(typeof entry.internal, "boolean");
            assert.ok(entry.cidr === null || typeof entry.cidr === "string");
            if (entry.family === "IPv6") {
                assert.strictEquals(typeof entry.scopeId, "number");
            }
        }
    }
});

test("vael:os/sysinfo validates arity and diskUsage path inputs", () => {
    assert.throws(() => {
        (hostname as unknown as (x: number) => string)(1);
    }, TypeError);
    assert.throws(() => {
        (uptime as unknown as (x: number) => number)(1);
    }, TypeError);
    assert.throws(() => {
        (cpus as unknown as (x: number) => unknown)(1);
    }, TypeError);
    assert.throws(() => {
        (memory as unknown as (x: number) => unknown)(1);
    }, TypeError);
    assert.throws(() => {
        (loadavg as unknown as (x: number) => unknown)(1);
    }, TypeError);
    assert.throws(() => {
        (networkInterfaces as unknown as (x: number) => unknown)(1);
    }, TypeError);
    assert.throws(() => {
        diskUsage("");
    }, TypeError);
    assert.throws(() => {
        diskUsage("bad\0path");
    }, TypeError);
    assert.throws(() => {
        (diskUsage as unknown as (x: number) => unknown)(42);
    }, TypeError);
});
