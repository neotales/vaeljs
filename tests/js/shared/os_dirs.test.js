import test from "vael:test";
import assert from "vael:assert";
import * as dirsNs from "vael:os/dirs";
import {
    cacheDir,
    configDir,
    dataDir,
    desktopDir,
    documentsDir,
    downloadsDir,
    homeDir,
    localDataDir,
    picturesDir,
    runtimeDir,
    specialFolder,
    stateDir,
    tempDir,
    xdgDirs,
} from "vael:os/dirs";

const EXPECTED_EXPORTS = [
    "cacheDir",
    "configDir",
    "dataDir",
    "desktopDir",
    "documentsDir",
    "downloadsDir",
    "homeDir",
    "localDataDir",
    "picturesDir",
    "runtimeDir",
    "specialFolder",
    "stateDir",
    "tempDir",
    "xdgDirs",
];

const SPECIAL_FOLDERS = [
    "UserProfile",
    "ApplicationData",
    "LocalApplicationData",
    "CommonApplicationData",
    "Desktop",
    "MyDocuments",
    "Personal",
    "Downloads",
    "MyPictures",
    "MyMusic",
    "MyVideos",
    "Templates",
    "Fonts",
    "ProgramFiles",
    "ProgramFilesX86",
    "System",
    "Windows",
    "Temp",
];

function assertStringOrNull(value, label) {
    assert.ok(
        value === null || (typeof value === "string" && value.length > 0),
        `${label} must be a non-empty string or null, got ${JSON.stringify(value)}`,
    );
}

test("vael:os/dirs exposes frozen module registry and identical named exports", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:os/dirs"), `vael:os/dirs missing from list: ${JSON.stringify(list)}`);
    assert.ok(!list.includes("os/dirs"), "bare os/dirs must not be listed");
    assert.strictEquals(Vael.getBuiltInModule("os/dirs"), undefined);

    const reg = Vael.getBuiltInModule("vael:os/dirs");
    assert.ok(reg !== undefined && typeof reg === "object" && reg !== null);
    assert.strictEquals(Vael.getBuiltInModule("vael:os/dirs"), reg);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.strictEquals(Object.isExtensible(dirsNs), false);
    assert.ok(dirsNs !== reg, "module namespace must be distinct from registry");
    assert.ok(!("default" in dirsNs), "vael:os/dirs must not have a default export");

    const dyn = await import("vael:os/dirs");
    assert.strictEquals(dyn, dirsNs);
    assert.equals(Object.keys(dirsNs).sort(), EXPECTED_EXPORTS);
    assert.equals(Object.keys(reg).sort(), EXPECTED_EXPORTS);

    const namedMap = {
        cacheDir,
        configDir,
        dataDir,
        desktopDir,
        documentsDir,
        downloadsDir,
        homeDir,
        localDataDir,
        picturesDir,
        runtimeDir,
        specialFolder,
        stateDir,
        tempDir,
        xdgDirs,
    };

    for (const name of EXPECTED_EXPORTS) {
        assert.strictEquals(typeof reg[name], "function", `${name} must be a function`);
        assert.strictEquals(dirsNs[name], reg[name], `${name} namespace identity mismatch`);
        assert.strictEquals(dyn[name], reg[name], `${name} dynamic import identity mismatch`);
        assert.strictEquals(namedMap[name], reg[name], `${name} named import identity mismatch`);
    }
});

test("vael:os/dirs standard directory getters return non-empty strings or null", () => {
    const tmp = tempDir();
    assert.strictEquals(typeof tmp, "string");
    assert.ok(tmp.length > 0, "tempDir() must return a non-empty string");

    assertStringOrNull(homeDir(), "homeDir()");
    assertStringOrNull(configDir(), "configDir()");
    assertStringOrNull(dataDir(), "dataDir()");
    assertStringOrNull(localDataDir(), "localDataDir()");
    assertStringOrNull(cacheDir(), "cacheDir()");
    assertStringOrNull(stateDir(), "stateDir()");
    assertStringOrNull(runtimeDir(), "runtimeDir()");
    assertStringOrNull(desktopDir(), "desktopDir()");
    assertStringOrNull(documentsDir(), "documentsDir()");
    assertStringOrNull(downloadsDir(), "downloadsDir()");
    assertStringOrNull(picturesDir(), "picturesDir()");
});

test("vael:os/dirs.xdgDirs returns frozen XdgDirs shape with frozen arrays", () => {
    const xdg = xdgDirs();
    assert.ok(xdg !== null && typeof xdg === "object");
    assert.strictEquals(Object.isFrozen(xdg), true);

    for (const key of ["configHome", "dataHome", "cacheHome", "stateHome", "runtimeDir"]) {
        assert.ok(key in xdg, `xdgDirs().${key} missing`);
        assertStringOrNull(xdg[key], `xdgDirs().${key}`);
    }

    for (const key of ["dataDirs", "configDirs"]) {
        assert.ok(Array.isArray(xdg[key]), `xdgDirs().${key} must be an array`);
        assert.strictEquals(Object.isFrozen(xdg[key]), true, `xdgDirs().${key} must be frozen`);
        for (const item of xdg[key]) {
            assert.strictEquals(typeof item, "string");
            assert.ok(item.length > 0, `xdgDirs().${key} item must not be empty`);
        }
    }

    assert.throws(() => {
        xdg.configHome = "/mutated";
    }, TypeError);
    assert.throws(() => {
        xdg.dataDirs.push("/mutated");
    }, TypeError);
});

test("vael:os/dirs.specialFolder resolves Temp and validates folder names", () => {
    const tempSpecial = specialFolder("Temp");
    assert.strictEquals(typeof tempSpecial, "string");
    assert.ok(tempSpecial !== null && tempSpecial.length > 0, "specialFolder('Temp') must be non-null");
    assert.strictEquals(tempSpecial, tempDir());

    for (const name of SPECIAL_FOLDERS) {
        assertStringOrNull(specialFolder(name), `specialFolder(${name})`);
    }

    assert.throws(() => specialFolder("NotARealFolder"), TypeError);
    assert.throws(() => specialFolder(""), TypeError);
    assert.throws(() => specialFolder(123), TypeError);
    assert.throws(() => specialFolder(), TypeError);
});
