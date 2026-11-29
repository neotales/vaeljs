import test from "vael:test";
import assert from "vael:assert";
import * as sshNs from "vael:ssh";
import {
    DEFAULT_CONNECT_TIMEOUT_MS,
    DEFAULT_EXEC_TIMEOUT_MS,
    MAX_COMMAND_BYTES,
    MAX_OUTPUT_BYTES,
    connect,
} from "vael:ssh";

const EXPECTED_EXPORTS = [
    "DEFAULT_CONNECT_TIMEOUT_MS",
    "DEFAULT_EXEC_TIMEOUT_MS",
    "MAX_COMMAND_BYTES",
    "MAX_OUTPUT_BYTES",
    "connect",
];

// SSH wire-format Ed25519 host-key blob (4-byte len 11 + "ssh-ed25519" +
// 4-byte len 32 + RFC 8032 test vector #1 public key).
const TEST_ED25519_PUB = [
    0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7,
    0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07, 0x3a,
    0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25,
    0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07, 0x51, 0x1a,
];
const HOST_KEY_BLOB = Uint8Array.from([
    0, 0, 0, 11,
    0x73, 0x73, 0x68, 0x2d, 0x65, 0x64, 0x32, 0x35, 0x35, 0x31, 0x39,
    0, 0, 0, 32,
    ...TEST_ED25519_PUB,
]);
const KNOWN_HOSTS_LINE =
    "[127.0.0.1]:1 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINdamAGCsQq31Uv+08lkBzoO4XLz2qYjJa8CGmj3B1Ea";

function baseOptions(overrides = {}) {
    return {
        host: "127.0.0.1",
        port: 1,
        username: "fixture",
        hostKey: HOST_KEY_BLOB,
        password: "fixture-password",
        ...overrides,
    };
}

function assertTypeError(fn, label) {
    let caught;
    try {
        fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(
        caught instanceof TypeError,
        `${label}: expected TypeError, got ${caught?.constructor?.name}: ${caught}`,
    );
    assert.strictEquals(
        Object.getOwnPropertyDescriptor(caught, "code"),
        undefined,
        `${label}: TypeError must not carry a code property`,
    );
    return caught;
}

function assertRangeError(fn, label) {
    let caught;
    try {
        fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(
        caught instanceof RangeError,
        `${label}: expected RangeError, got ${caught?.constructor?.name}: ${caught}`,
    );
    return caught;
}

function assertSshError(fn, expectedCode, label) {
    let caught;
    try {
        fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(caught instanceof Error, `${label}: expected Error, got ${caught}`);
    assert.strictEquals(caught.name, "SshError", `${label}: expected SshError name`);
    assert.strictEquals(
        Object.getOwnPropertyDescriptor(caught, "code")?.value,
        expectedCode,
        `${label}: expected own code ${expectedCode}, got ${caught.code} (${caught.message})`,
    );
    assert.strictEquals(typeof caught.message, "string", `${label}: message must be a string`);
    assert.ok(caught.message.length > 0, `${label}: error message must not be empty`);
    return caught;
}

function assertSshErrorOneOf(fn, expectedCodes, label) {
    let caught;
    try {
        fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(caught instanceof Error, `${label}: expected Error, got ${caught}`);
    assert.strictEquals(caught.name, "SshError", `${label}: expected SshError name`);
    const code = Object.getOwnPropertyDescriptor(caught, "code")?.value;
    assert.ok(
        expectedCodes.includes(code),
        `${label}: expected code in ${JSON.stringify(expectedCodes)}, got ${code} (${caught.message})`,
    );
    assert.strictEquals(typeof caught.message, "string", `${label}: message must be a string`);
    assert.ok(caught.message.length > 0, `${label}: error message must not be empty`);
    return caught;
}

test("vael:ssh exposes frozen module registry, constants, and identical named exports", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:ssh"), `vael:ssh missing from list: ${JSON.stringify(list)}`);
    assert.ok(!list.includes("ssh"), "bare ssh must not be listed");
    assert.strictEquals(Vael.getBuiltInModule("ssh"), undefined);

    const reg = Vael.getBuiltInModule("vael:ssh");
    assert.ok(reg !== undefined && typeof reg === "object" && reg !== null);
    assert.strictEquals(Vael.getBuiltInModule("vael:ssh"), reg);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.strictEquals(Object.isExtensible(sshNs), false);
    assert.ok(sshNs !== reg, "module namespace must be distinct from registry");
    assert.ok(!("default" in sshNs), "vael:ssh must not have a default export");

    const dyn = await import("vael:ssh");
    assert.strictEquals(dyn, sshNs);
    assert.equals(Object.keys(sshNs).sort(), EXPECTED_EXPORTS);
    assert.equals(Object.keys(reg).sort(), EXPECTED_EXPORTS);

    assert.strictEquals(typeof reg.connect, "function");
    assert.strictEquals(sshNs.connect, reg.connect);
    assert.strictEquals(dyn.connect, reg.connect);
    assert.strictEquals(connect, reg.connect);

    assert.strictEquals(MAX_COMMAND_BYTES, 65536);
    assert.strictEquals(MAX_OUTPUT_BYTES, 8388608);
    assert.strictEquals(DEFAULT_CONNECT_TIMEOUT_MS, 15000);
    assert.strictEquals(DEFAULT_EXEC_TIMEOUT_MS, 30000);

    assert.strictEquals(reg.MAX_COMMAND_BYTES, 65536);
    assert.strictEquals(reg.MAX_OUTPUT_BYTES, 8388608);
    assert.strictEquals(reg.DEFAULT_CONNECT_TIMEOUT_MS, 15000);
    assert.strictEquals(reg.DEFAULT_EXEC_TIMEOUT_MS, 30000);
});

test("vael:ssh connect rejects wrong arity, non-plain options, unknown keys, and getters", () => {
    assertTypeError(() => connect(), "no argument");
    assertTypeError(() => connect(baseOptions(), baseOptions()), "two arguments");
    assertTypeError(() => connect(undefined), "undefined options");
    assertTypeError(() => connect(null), "null options");
    assertTypeError(() => connect([]), "array options");
    assertTypeError(() => connect("127.0.0.1"), "string options");
    assertTypeError(
        () => connect(baseOptions({ unknownOption: true })),
        "unknown option key",
    );

    let hostGetterRan = false;
    const withHostGetter = baseOptions();
    Object.defineProperty(withHostGetter, "host", {
        enumerable: true,
        configurable: true,
        get() {
            hostGetterRan = true;
            return "127.0.0.1";
        },
    });
    assertTypeError(() => connect(withHostGetter), "getter on host");
    assert.strictEquals(hostGetterRan, false, "host getter must not execute");

    let agentSocketGetterRan = false;
    const withAgentSocketGetter = baseOptions({ password: undefined });
    Object.defineProperty(withAgentSocketGetter, "agentSocket", {
        enumerable: true,
        configurable: true,
        get() {
            agentSocketGetterRan = true;
            return "/tmp/agent.sock";
        },
    });
    assertTypeError(() => connect(withAgentSocketGetter), "getter on agentSocket");
    assert.strictEquals(agentSocketGetterRan, false, "agentSocket getter must not execute");

    let sftpTimeoutGetterRan = false;
    const withSftpTimeoutGetter = baseOptions();
    Object.defineProperty(withSftpTimeoutGetter, "sftpTimeoutMs", {
        enumerable: true,
        configurable: true,
        get() {
            sftpTimeoutGetterRan = true;
            return 5000;
        },
    });
    assertTypeError(() => connect(withSftpTimeoutGetter), "getter on sftpTimeoutMs");
    assert.strictEquals(sftpTimeoutGetterRan, false, "sftpTimeoutMs getter must not execute");
});

test("vael:ssh enforces mandatory host-trust pinning", () => {
    assertSshError(
        () => connect(baseOptions({ hostKey: undefined })),
        "VAEL_SSH_HOST_KEY_REQUIRED",
        "missing hostKey and knownHosts",
    );
    assertSshError(
        () => connect(baseOptions({ knownHosts: KNOWN_HOSTS_LINE })),
        "VAEL_SSH_HOST_KEY_REQUIRED",
        "both hostKey and knownHosts provided",
    );
    assertSshError(
        () => connect(baseOptions({ hostKey: Uint8Array.from([1, 2, 3]) })),
        "VAEL_SSH_HOST_KEY",
        "invalid hostKey blob",
    );
    assertSshError(
        () => connect(baseOptions({ hostKey: undefined, knownHosts: "invalid known_hosts" })),
        "VAEL_SSH_KNOWN_HOSTS",
        "invalid knownHosts text",
    );
});

test("vael:ssh validates agentSocket type, bounds, and mutually exclusive auth combinations", () => {
    for (const badType of [123, null, true, false, {}, []]) {
        assertTypeError(
            () => connect(baseOptions({ password: undefined, agentSocket: badType })),
            `agentSocket wrong type (${typeof badType})`,
        );
    }

    assertSshError(
        () => connect(baseOptions({ password: undefined, agentSocket: "" })),
        "VAEL_SSH_ARGUMENT",
        "empty agentSocket",
    );
    assertSshError(
        () => connect(baseOptions({ password: undefined, agentSocket: "\0" })),
        "VAEL_SSH_ARGUMENT",
        "NUL-only agentSocket",
    );
    assertSshError(
        () => connect(baseOptions({ password: undefined, agentSocket: "/tmp/agent\0.sock" })),
        "VAEL_SSH_ARGUMENT",
        "embedded NUL in agentSocket",
    );
    assertSshError(
        () => connect(baseOptions({ password: undefined, agentSocket: "a".repeat(4097) })),
        "VAEL_SSH_LIMIT",
        "oversized agentSocket (>4096 bytes)",
    );

    assertSshError(
        () => connect(baseOptions({ agentSocket: "/tmp/agent.sock" })),
        "VAEL_SSH_AUTH_METHOD",
        "agentSocket combined with password",
    );
    assertSshError(
        () =>
            connect(
                baseOptions({
                    password: undefined,
                    privateKey: Uint8Array.from([1, 2, 3]),
                    agentSocket: "/tmp/agent.sock",
                }),
            ),
        "VAEL_SSH_AUTH_METHOD",
        "agentSocket combined with privateKey",
    );
    assertSshError(
        () =>
            connect(
                baseOptions({
                    password: undefined,
                    agent: false,
                    agentSocket: "/tmp/agent.sock",
                }),
            ),
        "VAEL_SSH_AUTH_METHOD",
        "agentSocket combined with agent: false",
    );
    assertSshErrorOneOf(
        () =>
            connect(
                baseOptions({
                    password: undefined,
                    agentSocket: "/tmp/agent.sock",
                    passphrase: "unused",
                }),
            ),
        ["VAEL_SSH_ARGUMENT", "VAEL_SSH_AUTH_METHOD"],
        "agentSocket combined with passphrase",
    );
});

test("vael:ssh validates sftpTimeoutMs type and range before connecting", () => {
    for (const badType of ["1000", null, true, false, {}, []]) {
        assertTypeError(
            () => connect(baseOptions({ sftpTimeoutMs: badType })),
            `sftpTimeoutMs wrong type (${typeof badType})`,
        );
    }

    for (const badRange of [0, -1, 1.5, 600001, Number.NaN, Infinity, -Infinity]) {
        assertRangeError(
            () => connect(baseOptions({ sftpTimeoutMs: badRange })),
            `sftpTimeoutMs out of range (${badRange})`,
        );
    }
});

test("vael:ssh connection failure on closed loopback port reports VAEL_SSH_CONNECT without leaking secrets or agentSocket", () => {
    const sentinelSocket = "/tmp/vael-sentinel-agent-sock-9f2c1a";
    const err = assertSshError(
        () =>
            connect(
                baseOptions({
                    password: undefined,
                    agentSocket: sentinelSocket,
                    // Windows Winsock sends TCP SYN retries (~2.0-2.5s) on closed loopback ports
                    // before returning WSAECONNREFUSED; keep timeout well above that window.
                    connectTimeoutMs: 10000,
                    sftpTimeoutMs: 5000,
                }),
            ),
        "VAEL_SSH_CONNECT",
        "connect to non-listening loopback port with agentSocket",
    );

    const rendered = [String(err), String(err.message), String(err.stack)].join("\n");
    assert.ok(
        !rendered.includes(sentinelSocket),
        "VAEL_SSH_CONNECT error must not leak agentSocket path",
    );

    const errKnownHosts = assertSshError(
        () =>
            connect(
                baseOptions({
                    hostKey: undefined,
                    knownHosts: KNOWN_HOSTS_LINE,
                    password: undefined,
                    agent: true,
                    agentSocket: sentinelSocket,
                    // Windows Winsock sends TCP SYN retries (~2.0-2.5s) on closed loopback ports
                    // before returning WSAECONNREFUSED; keep timeout well above that window.
                    connectTimeoutMs: 10000,
                    sftpTimeoutMs: 600000,
                }),
            ),
        "VAEL_SSH_CONNECT",
        "connect to non-listening loopback port with knownHosts + agent + agentSocket",
    );
    const renderedKnownHosts = [
        String(errKnownHosts),
        String(errKnownHosts.message),
        String(errKnownHosts.stack),
    ].join("\n");
    assert.ok(
        !renderedKnownHosts.includes(sentinelSocket),
        "VAEL_SSH_CONNECT error must not leak agentSocket path (knownHosts)",
    );

    const secretPassword = "UNIQUE-SSH-PASSWORD-7f3a9c";
    const secretPassphrase = "UNIQUE-SSH-PASSPHRASE-2b8d41";
    const pwErr = assertSshError(
        () =>
            connect(
                baseOptions({
                    password: secretPassword,
                    passphrase: secretPassphrase,
                }),
            ),
        "VAEL_SSH_ARGUMENT",
        "password + passphrase rejected without leaking secrets",
    );
    const pwRendered = [String(pwErr), String(pwErr.message), String(pwErr.stack)].join("\n");
    assert.ok(!pwRendered.includes(secretPassword), "error must not leak password");
    assert.ok(!pwRendered.includes(secretPassphrase), "error must not leak passphrase");
});

test("vael:ssh rejects SharedArrayBuffer-backed Uint8Array inputs with TypeError", () => {
    const sab = new SharedArrayBuffer(64);
    const sabHostKey = new Uint8Array(sab, 0, 51);
    const sabPrivKey = new Uint8Array(sab, 0, 32);
    assertTypeError(
        () => connect(baseOptions({ hostKey: sabHostKey })),
        "SharedArrayBuffer-backed hostKey",
    );
    assertTypeError(
        () => connect(baseOptions({ password: undefined, privateKey: sabPrivKey })),
        "SharedArrayBuffer-backed privateKey",
    );
});
