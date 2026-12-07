import test from "vael:test";
import assert from "vael:assert";
import * as os from "vael:os";
import {
    arch,
    DARWIN,
    DEV_NULL,
    DIR_SEP,
    EOL,
    EXE_EXT,
    FREEBSD,
    LINUX,
    PATH_SEP,
    platform,
    UNIX,
    WINDOWS,
} from "vael:os";

// Documented Deno.build.os and normalized OCI/Go-style target arch vocabulary.
const DENO_OS_VOCABULARY = new Set([
    "darwin",
    "linux",
    "windows",
    "freebsd",
    "netbsd",
    "aix",
    "solaris",
    "illumos",
    "android",
]);

const NORMALIZED_ARCH_VOCABULARY = new Set([
    "amd64",
    "arm64",
    "386",
    "arm",
    "riscv64",
    "ppc64le",
    "ppc64",
    "s390x",
    "loong64",
]);

const EXPECTED_OS_EXPORTS = [
    "DARWIN",
    "DEV_NULL",
    "DIR_SEP",
    "EOL",
    "EXE_EXT",
    "FREEBSD",
    "LINUX",
    "PATH_SEP",
    "UNIX",
    "WINDOWS",
    "arch",
    "platform",
];

test("vael:os registry, list, and module namespace share frozen identity", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:os"), `vael:os missing from list: ${JSON.stringify(list)}`);
    assert.ok(!list.includes("os"), "bare os must not be listed");

    const registry = Vael.getBuiltInModule("vael:os");
    const dynamic = await import("vael:os");
    const again = await import("vael:os");

    assert.ok(registry !== undefined && typeof registry === "object");
    assert.strictEquals(Vael.getBuiltInModule("vael:os"), registry);
    assert.strictEquals(Object.isFrozen(registry), true);
    assert.strictEquals(Object.isExtensible(os), false);
    assert.ok(os !== registry, "module namespace must be distinct from registry");
    assert.strictEquals(dynamic, again);
    assert.strictEquals(dynamic, os);
    assert.ok(!("default" in os), "vael:os must not have a default export");
    assert.ok(!("release" in os), "release() must not be on vael:os");
    assert.ok(!("release" in registry), "release() must not be on vael:os registry");

    const exported = Object.keys(os).sort();
    const registered = Object.keys(registry).sort();
    assert.equals(exported, EXPECTED_OS_EXPORTS);
    assert.equals(registered, EXPECTED_OS_EXPORTS);

    assert.strictEquals(platform, os.platform);
    assert.strictEquals(arch, os.arch);
    assert.strictEquals(WINDOWS, os.WINDOWS);
    assert.strictEquals(LINUX, os.LINUX);
    assert.strictEquals(DARWIN, os.DARWIN);
    assert.strictEquals(FREEBSD, os.FREEBSD);
    assert.strictEquals(UNIX, os.UNIX);
    assert.strictEquals(EOL, os.EOL);
    assert.strictEquals(PATH_SEP, os.PATH_SEP);
    assert.strictEquals(DIR_SEP, os.DIR_SEP);
    assert.strictEquals(DEV_NULL, os.DEV_NULL);
    assert.strictEquals(EXE_EXT, os.EXE_EXT);

    for (const key of EXPECTED_OS_EXPORTS) {
        assert.strictEquals(os[key], registry[key], `${key} differs from registry`);
    }
});

test("vael:os exposes consistent compile-time constants", () => {
    assert.strictEquals(typeof os.platform, "string");
    assert.strictEquals(typeof os.arch, "string");
    assert.ok(os.platform.length > 0, "platform must not be empty");
    assert.ok(os.arch.length > 0, "arch must not be empty");

    assert.ok(!["macos", "win32"].includes(os.platform), `unexpected non-Deno OS name: ${os.platform}`);
    assert.ok(
        !["x86_64", "aarch64", "x64", "ia32"].includes(os.arch),
        `unexpected non-normalized arch name: ${os.arch}`,
    );
    assert.ok(DENO_OS_VOCABULARY.has(os.platform), `unexpected Deno OS constant: ${os.platform}`);
    assert.ok(
        NORMALIZED_ARCH_VOCABULARY.has(os.arch),
        `unexpected normalized ARCH constant: ${os.arch}`,
    );

    assert.strictEquals(WINDOWS, platform === "windows");
    assert.strictEquals(LINUX, platform === "linux");
    assert.strictEquals(DARWIN, platform === "darwin");
    assert.strictEquals(FREEBSD, platform === "freebsd");
    assert.strictEquals(typeof UNIX, "boolean");
    if (WINDOWS) {
        assert.strictEquals(UNIX, false);
        assert.strictEquals(EOL, "\r\n");
        assert.strictEquals(PATH_SEP, ";");
        assert.strictEquals(DIR_SEP, "\\");
        assert.strictEquals(DEV_NULL, "\\\\.\\nul");
        assert.strictEquals(EXE_EXT, ".exe");
    } else {
        assert.strictEquals(EOL, "\n");
        assert.strictEquals(PATH_SEP, ":");
        assert.strictEquals(DIR_SEP, "/");
        assert.strictEquals(DEV_NULL, "/dev/null");
        assert.strictEquals(EXE_EXT, "");
    }
});

test("vael:os resists mutation and rejects bare specifiers", async () => {
    const registry = Vael.getBuiltInModule("vael:os");

    for (const name of EXPECTED_OS_EXPORTS) {
        assert.throws(() => {
            os[name] = "replaced";
        }, TypeError);
        assert.throws(() => {
            Object.defineProperty(registry, name, { value: "replaced" });
        }, TypeError);
    }

    assert.strictEquals(Vael.getBuiltInModule("os"), undefined);
    await assert.rejects(() => import("os"));

    for (const name of ["os", "__vaelOs", "__VAEL_OS_PLATFORM__", "__VAEL_OS_ARCH__"]) {
        assert.ok(!(name in globalThis), `${name} leaked onto globalThis`);
    }
});
