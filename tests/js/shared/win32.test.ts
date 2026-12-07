import test from "vael:test";
import assert from "vael:assert";
import { WINDOWS } from "vael:os";
import * as accounts from "vael:win32/accounts";
import * as cred from "vael:win32/cred";
import * as env from "vael:win32/env";
import * as pe from "vael:win32/pe";
import * as registry from "vael:win32/registry";
import * as scheduler from "vael:win32/scheduler";
import * as service from "vael:win32/service";
import * as shortcut from "vael:win32/shortcut";

const MOD_SPECS = [
    ["vael:win32/accounts", accounts],
    ["vael:win32/cred", cred],
    ["vael:win32/env", env],
    ["vael:win32/pe", pe],
    ["vael:win32/registry", registry],
    ["vael:win32/scheduler", scheduler],
    ["vael:win32/service", service],
    ["vael:win32/shortcut", shortcut],
] as const;

async function assertAsyncUnsupported(fn: () => Promise<unknown>): Promise<void> {
    let err: unknown = null;
    try {
        await fn();
    } catch (e) {
        err = e;
    }
    assert.ok(err instanceof Error);
    const rec = err as { code?: unknown };
    assert.strictEquals(rec.code, "VAEL_UNSUPPORTED_PLATFORM");
    const desc = Object.getOwnPropertyDescriptor(err, "code");
    assert.ok(desc !== undefined && desc.enumerable === true);
}

function assertSyncUnsupported(fn: () => unknown): void {
    let err: unknown = null;
    try {
        fn();
    } catch (e) {
        err = e;
    }
    assert.ok(err instanceof Error);
    const rec = err as { code?: unknown };
    assert.strictEquals(rec.code, "VAEL_UNSUPPORTED_PLATFORM");
    const desc = Object.getOwnPropertyDescriptor(err, "code");
    assert.ok(desc !== undefined && desc.enumerable === true);
}

test("all 8 vael:win32/* modules share frozen registry identity and isAvailable()", async () => {
    const list = Vael.getBuiltInModulesList();
    for (const [spec, ns] of MOD_SPECS) {
        assert.ok(list.includes(spec), `missing ${spec}`);
        const reg = Vael.getBuiltInModule(spec);
        assert.ok(reg !== undefined && typeof reg === "object");
        assert.strictEquals(Object.isFrozen(reg), true);
        assert.strictEquals(Object.isExtensible(ns), false);

        const dyn = await import(spec);
        const alias = await import(spec.replace(/^vael:/, "VAEL:"));
        assert.strictEquals(dyn, ns);
        assert.strictEquals(alias, ns);
        assert.strictEquals((ns as { isAvailable(): boolean }).isAvailable(), WINDOWS);
    }
});

test("pure-JS / cross-platform helpers and Proxy options rejection", async () => {
    const parsed = registry.parseRegistryPath("HKCU\\Software\\VaelJS\\Test");
    assert.strictEquals(parsed.root, "HKCU");
    assert.strictEquals(parsed.subkey, "Software\\VaelJS\\Test");
    assert.strictEquals(Object.isFrozen(parsed), true);

    const xml = scheduler.buildTaskXml({
        name: "\\Vael\\Test",
        command: "C:\\Program Files\\Vael\\vjs.exe",
        arguments: "--version",
        description: "VaelJS test task",
        trigger: { kind: "at-startup" },
    });
    assert.ok(xml.includes("vjs.exe"));
    const decoded = scheduler.parseTaskXml("\\Vael\\Test", xml);
    assert.strictEquals(decoded.name, "\\Vael\\Test");
    assert.strictEquals(decoded.command, "C:\\Program Files\\Vael\\vjs.exe");
    assert.strictEquals(decoded.arguments, "--version");
    assert.strictEquals(decoded.enabled, true);

    // Proxy options MUST be rejected with TypeError on both sync & async entrypoints
    const proxyOpts = new Proxy({}, {});
    assert.throws(() => {
        registry.getValueSync("HKCU", "Software", "Missing", proxyOpts as registry.RegistryOptions);
    }, TypeError);
    let asyncProxyThrew = false;
    try {
        await registry.getValue("HKCU", "Software", "Missing", proxyOpts as registry.RegistryOptions);
    } catch (e) {
        asyncProxyThrew = e instanceof TypeError;
    }
    assert.ok(asyncProxyThrew, "async Proxy options must reject with TypeError");

    let verifyProxyThrew = false;
    try {
        await pe.verifySignature("dummy.exe", proxyOpts as pe.VerifySignatureOptions);
    } catch (e) {
        verifyProxyThrew = e instanceof TypeError;
    }
    assert.ok(verifyProxyThrew, "pe.verifySignature Proxy options must reject with TypeError");

    // Required plain-object parameters MUST throw TypeError on `undefined` (V8 & QuickJS)
    const syncRequiredCalls: [string, () => unknown][] = [
        ["cred.getSecretSync", () => cred.getSecretSync(undefined as unknown as cred.CredTarget)],
        [
            "cred.getSecretStringSync",
            () => cred.getSecretStringSync(undefined as unknown as cred.CredTarget),
        ],
        [
            "cred.removeSecretSync",
            () => cred.removeSecretSync(undefined as unknown as cred.CredTarget),
        ],
        [
            "cred.saveSecretSync",
            () => cred.saveSecretSync(undefined as unknown as cred.SaveSecretOptions, "x"),
        ],
        [
            "registry.setValueSync",
            () =>
                registry.setValueSync(
                    "HKCU",
                    "Software",
                    "Missing",
                    undefined as unknown as registry.RegValue,
                ),
        ],
        [
            "accounts.createUserSync",
            () => accounts.createUserSync(undefined as unknown as accounts.CreateUserOptions),
        ],
        [
            "accounts.updateUserSync",
            () =>
                accounts.updateUserSync(
                    "nobody",
                    undefined as unknown as accounts.UpdateUserOptions,
                ),
        ],
        [
            "shortcut.createSync",
            () => shortcut.createSync(undefined as unknown as shortcut.CreateShortcutOptions),
        ],
        [
            "service.createSync",
            () => service.createSync(undefined as unknown as service.CreateServiceOptions),
        ],
        [
            "scheduler.registerSync",
            () => scheduler.registerSync(undefined as unknown as scheduler.RegisterTaskOptions),
        ],
        [
            "scheduler.buildTaskXml",
            () => scheduler.buildTaskXml(undefined as unknown as scheduler.RegisterTaskOptions),
        ],
        [
            "scheduler.buildTaskXml(trigger)",
            () =>
                scheduler.buildTaskXml({
                    name: "\\Vael\\Test",
                    command: "vjs.exe",
                    trigger: undefined as unknown as scheduler.TaskTrigger,
                }),
        ],
    ];
    for (const [label, fn] of syncRequiredCalls) {
        assert.throws(fn, TypeError, `${label}(undefined) must throw TypeError`);
    }

    const asyncRequiredCalls: [string, () => Promise<unknown>][] = [
        ["cred.getSecret", () => cred.getSecret(undefined as unknown as cred.CredTarget)],
        [
            "cred.getSecretString",
            () => cred.getSecretString(undefined as unknown as cred.CredTarget),
        ],
        ["cred.removeSecret", () => cred.removeSecret(undefined as unknown as cred.CredTarget)],
        [
            "cred.saveSecret",
            () => cred.saveSecret(undefined as unknown as cred.SaveSecretOptions, "x"),
        ],
        [
            "registry.setValue",
            () =>
                registry.setValue(
                    "HKCU",
                    "Software",
                    "Missing",
                    undefined as unknown as registry.RegValue,
                ),
        ],
        [
            "accounts.createUser",
            () => accounts.createUser(undefined as unknown as accounts.CreateUserOptions),
        ],
        [
            "accounts.updateUser",
            () =>
                accounts.updateUser(
                    "nobody",
                    undefined as unknown as accounts.UpdateUserOptions,
                ),
        ],
        [
            "shortcut.create",
            () => shortcut.create(undefined as unknown as shortcut.CreateShortcutOptions),
        ],
        [
            "service.create",
            () => service.create(undefined as unknown as service.CreateServiceOptions),
        ],
        [
            "scheduler.register",
            () => scheduler.register(undefined as unknown as scheduler.RegisterTaskOptions),
        ],
    ];
    for (const [label, fn] of asyncRequiredCalls) {
        let threwTypeError = false;
        try {
            await fn();
        } catch (e) {
            threwTypeError = e instanceof TypeError;
        }
        assert.ok(threwTypeError, `${label}(undefined) must reject with TypeError`);
    }
});

if (!WINDOWS) {
    test("Windows-only operations throw VAEL_UNSUPPORTED_PLATFORM on non-Windows", async () => {
        assertSyncUnsupported(() => accounts.listUsersSync());
        assertSyncUnsupported(() => cred.getSecretSync({ targetName: "vaeljs-test" }));
        assertSyncUnsupported(() => env.broadcastChangeSync());
        assertSyncUnsupported(() => pe.verifySignatureSync("dummy.exe"));
        assertSyncUnsupported(() => registry.openKeySync("HKCU", "Software"));
        assertSyncUnsupported(() => scheduler.listSync());
        assertSyncUnsupported(() => service.listSync());
        assertSyncUnsupported(() => shortcut.readSync("dummy.lnk"));

        await assertAsyncUnsupported(() => accounts.listUsers());
        await assertAsyncUnsupported(() => cred.getSecret({ targetName: "vaeljs-test" }));
        await assertAsyncUnsupported(() => env.broadcastChange());
        await assertAsyncUnsupported(() => pe.verifySignature("dummy.exe"));
        await assertAsyncUnsupported(() => registry.openKey("HKCU", "Software"));
        await assertAsyncUnsupported(() => scheduler.list());
        await assertAsyncUnsupported(() => service.list());
        await assertAsyncUnsupported(() => shortcut.read("dummy.lnk"));
    });
} else {
    test("Windows read-only accounts/service and disposable HKCU + cred roundtrip", async () => {
        const users = await accounts.listUsers();
        assert.ok(Array.isArray(users) && users.length > 0);
        const services = await service.list();
        assert.ok(Array.isArray(services) && services.length > 0);

        const suffix = `${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
        const subkey = `Software\\VaelJSTest_${suffix}`;
        {
            using key = registry.createKeySync("HKCU", subkey, { rights: "all-access" }).key;
            assert.strictEquals(key.closed, false);
            key.setValueSync("hello", { type: "sz", value: "world" });
            assert.strictEquals(key.getValueSync("hello")?.value, "world");
            await key.setValue("count", { type: "dword", value: 42 });
            assert.strictEquals((await key.getValue("count"))?.value, 42);
        }
        {
            const key = registry.openKeySync("HKCU", subkey, { rights: "read" });
            assert.throws(() => (key.close as (...a: unknown[]) => void)(1), TypeError);
            assert.throws(() => key.getValueSync.call({}, "hello"), TypeError);
            key.close();
            assert.strictEquals(key.closed, true);
            assert.throws(() => key.getValueSync("hello"), Error);
            let asyncFailed = false;
            try {
                await key.getValue("hello");
            } catch {
                asyncFailed = true;
            }
            assert.strictEquals(asyncFailed, true);
        }
        await registry.deleteKey("HKCU", subkey);

        const targetName = `vaeljs-test-${suffix}`;
        await cred.saveSecret(
            { targetName, persistence: "session" },
            "s3cr3t",
        );
        const loaded = await cred.getSecretString({ targetName });
        assert.strictEquals(loaded, "s3cr3t");
        assert.strictEquals(cred.getSecretStringSync({ targetName }), "s3cr3t");
        const loadedSecret = await cred.getSecret({ targetName });
        assert.ok(loadedSecret !== null);
        assert.ok(loadedSecret.secret instanceof Uint8Array);
        assert.strictEquals(String.fromCharCode(...loadedSecret.secret), "s3cr3t");
        assert.strictEquals(await cred.removeSecret({ targetName }), true);
    });
}
