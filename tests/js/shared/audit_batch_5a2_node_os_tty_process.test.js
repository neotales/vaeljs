import test from "vael:test";
import assert from "node:assert/strict";
import process from "node:process";
import os from "node:os";
import tty from "node:tty";
import { EventEmitter } from "node:events";
import { spawn, spawnSync } from "node:child_process";
import { Buffer } from "node:buffer";
import fs from "node:fs";
import path from "node:path";

const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function runChild(code) {
    return spawnSync(process.execPath, ["-e", code], { encoding: "utf8", timeout: 8000 });
}

// ---------------------------------------------------------------------------
// node:os (NOS-01..NOS-19)
// ---------------------------------------------------------------------------

test("NOS-01: node:os exposes the full Node v26 surface", () => {
    const expected = [
        "EOL", "arch", "availableParallelism", "constants", "cpus", "devNull",
        "endianness", "freemem", "getPriority", "homedir", "hostname", "loadavg",
        "machine", "networkInterfaces", "platform", "release", "setPriority",
        "tmpdir", "totalmem", "type", "uptime", "userInfo", "version",
    ].sort();
    assert.deepEqual(Object.keys(os).sort(), expected);
    for (const name of ["totalmem", "freemem", "uptime", "loadavg", "version", "getPriority", "setPriority"]) {
        assert.equal(typeof os[name], "function", name);
    }
    assert.ok(os.totalmem() > 0);
    assert.ok(os.freemem() > 0);
    assert.ok(os.freemem() <= os.totalmem());
    assert.ok(os.uptime() >= 0 && Number.isFinite(os.uptime()));
    const avg = os.loadavg();
    assert.equal(avg.length, 3);
    assert.ok(avg.every((v) => typeof v === "number" && v >= 0));
    assert.equal(typeof os.version(), "string");
    if (os.platform() === "linux") {
        assert.ok(os.version().length > 0);
        assert.ok(os.release().length > 0);
    }
});

test("NOS-01: getPriority/setPriority validation and ESRCH mapping", () => {
    const self = os.getPriority();
    assert.equal(typeof self, "number");
    assert.equal(os.getPriority(process.pid), self);
    // Round-tripping the current value needs no privilege.
    os.setPriority(self);
    assert.throws(() => os.getPriority(1.5), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => os.getPriority("x"), { code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => os.getPriority(2 ** 31), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => os.setPriority(20), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => os.setPriority(-21), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => os.setPriority(1.5), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => os.getPriority(999999999), { code: "ERR_SYSTEM_ERROR" });
});

test("NOS-02/NOS-03: os.constants are complete and platform-derived", () => {
    assert.equal(Object.getPrototypeOf(os.constants), null);
    assert.equal(Object.isFrozen(os.constants), false);
    assert.equal(Object.isFrozen(os.constants.errno), false);
    assert.equal(Object.isFrozen(os.constants.priority), false);
    assert.equal(Object.isFrozen(os.constants.dlopen), false);
    assert.equal(Object.isFrozen(os.constants.signals), true);
    assert.equal(typeof os.constants.signals.SIGINT, "number");
    assert.equal(typeof os.constants.errno.ENOENT, "number");
    assert.equal(os.constants.UV_UDP_REUSEADDR, 4);
    if (os.platform() === "linux") {
        assert.equal(Object.keys(os.constants.signals).length, 33);
        assert.equal(Object.keys(os.constants.errno).length, 79);
        assert.equal(os.constants.signals.SIGWINCH, 28);
        assert.equal(os.constants.signals.SIGPOLL, 29);
        assert.equal(os.constants.errno.ECONNRESET, 104);
        assert.equal(os.constants.errno.EAGAIN, 11);
        assert.equal(os.constants.errno.ENXIO, 6);
        assert.equal(os.constants.dlopen.RTLD_DEEPBIND, 8);
        assert.equal(os.constants.dlopen.RTLD_GLOBAL, 256);
    }
    if (os.platform() === "darwin") {
        assert.equal(os.constants.signals.SIGUSR1, 30);
        assert.equal(os.constants.errno.EAGAIN, 35);
        assert.equal(os.constants.dlopen.RTLD_GLOBAL, 8);
        assert.equal(os.constants.dlopen.RTLD_DEEPBIND, undefined);
    }
    if (os.platform() === "win32") {
        assert.equal(os.constants.signals.SIGABRT, 22);
        assert.equal(os.constants.signals.SIGBREAK, 21);
        assert.equal(os.constants.signals.SIGUSR1, undefined);
        assert.equal(os.constants.errno.WSAECONNRESET, 10054);
        assert.deepEqual(Object.keys(os.constants.dlopen), []);
    }
});

test("NOS-10: os module object is mutable with configurable EOL (Node semantics)", () => {
    assert.equal(Object.isFrozen(os), false);
    const desc = Object.getOwnPropertyDescriptor(os, "EOL");
    assert.equal(desc.writable, false);
    assert.equal(desc.configurable, true);
    assert.equal(desc.enumerable, true);
    const original = os.EOL;
    try {
        Object.defineProperties(os, {
            EOL: { configurable: true, enumerable: true, writable: false, value: "foo" },
        });
        assert.equal(os.EOL, "foo");
    } finally {
        Object.defineProperties(os, {
            EOL: { configurable: true, enumerable: true, writable: false, value: original },
        });
    }
    assert.equal(os.EOL, original);
    // errno table stays patchable like Node.
    os.constants.errno.EVAEL_TEST_MARKER = 4242;
    assert.equal(os.constants.errno.EVAEL_TEST_MARKER, 4242);
    delete os.constants.errno.EVAEL_TEST_MARKER;
});

test("NOS-04: cpus() returns real enumeration with cumulative times", () => {
    const cpus = os.cpus();
    assert.ok(Array.isArray(cpus) && cpus.length >= 1);
    assert.equal(typeof cpus[0].model, "string");
    assert.equal(typeof cpus[0].speed, "number");
    for (const key of ["user", "nice", "sys", "idle", "irq"]) {
        assert.equal(typeof cpus[0].times[key], "number", key);
        assert.ok(cpus[0].times[key] >= 0, key);
    }
    if (os.platform() === "linux") {
        assert.notEqual(cpus[0].model, "unknown");
        assert.ok(cpus[0].times.idle > 0);
    }
    // Fresh array per call.
    assert.notEqual(os.cpus(), os.cpus());
});

test("NOS-12: cpus()/userInfo(buffer) resist Array.from and Buffer.from tampering", () => {
    const origFrom = Array.from;
    Array.from = () => ["tampered"];
    try {
        const cpus = os.cpus();
        assert.ok(cpus.length >= 1);
        assert.notEqual(cpus[0], "tampered");
    } finally {
        Array.from = origFrom;
    }
    const origBufferFrom = Buffer.from;
    Buffer.from = () => { throw new Error("tampered"); };
    try {
        const info = os.userInfo({ encoding: "buffer" });
        assert.ok(Buffer.isBuffer(info.username) || info.username instanceof Uint8Array);
    } finally {
        Buffer.from = origBufferFrom;
    }
});

test("NOS-05/NOS-09/NOS-16: homedir/tmpdir behaviour", () => {
    assert.equal(typeof os.homedir(), "string");
    if (process.platform === "win32") {
        if (typeof process.env.USERPROFILE === "string" && process.env.USERPROFILE !== "") {
            assert.equal(os.homedir(), process.env.USERPROFILE);
        }
    } else if (typeof process.env.HOME === "string" && process.env.HOME !== "") {
        assert.equal(os.homedir(), process.env.HOME);
    }
    const tmp = os.tmpdir();
    assert.equal(typeof tmp, "string");
    assert.ok(tmp.length > 0);
    assert.ok(!tmp.endsWith("//"), tmp);
});

test("NOS-11: userInfo follows Node argument/encoding semantics", () => {
    const user = os.userInfo();
    assert.equal(os.userInfo(null).username, user.username);
    assert.equal(os.userInfo(42).username, user.username);
    assert.equal(os.userInfo("x").username, user.username);
    assert.equal(os.userInfo({ encoding: "utf16le" }).username.length > 0, true);
    assert.equal(os.userInfo({ encoding: "hex" }).username, Buffer.from(user.username, "utf8").toString("hex"));
    assert.equal(os.userInfo({ encoding: "latin1" }).username, user.username);
    assert.throws(() => os.userInfo({ encoding: "bogus-enc" }), { code: "ERR_UNKNOWN_ENCODING" });
});

test("NOS-15: networkInterfaces returns a plain object in enumeration order", () => {
    const ifaces = os.networkInterfaces();
    assert.equal(Object.getPrototypeOf(ifaces), Object.prototype);
    const names = Object.keys(ifaces);
    assert.ok(names.length >= 1);
    // Plain-object method access works (would throw on a null-prototype map).
    assert.equal(typeof ifaces.hasOwnProperty, "function");
    assert.equal(ifaces.hasOwnProperty(names[0]), true);
    const first = ifaces[names[0]][0];
    assert.equal(typeof first.address, "string");
    assert.equal(typeof first.netmask, "string");
    assert.ok(first.family === "IPv4" || first.family === "IPv6");
});

test("NOS-06/NOS-13: hostname/release never trust env spoofing", () => {
    const saved = process.env.HOSTNAME;
    try {
        process.env.HOSTNAME = "spoofed-hostname";
        assert.notEqual(os.hostname(), "spoofed-hostname");
    } finally {
        if (saved === undefined) delete process.env.HOSTNAME;
        else process.env.HOSTNAME = saved;
    }
    assert.equal(typeof os.release(), "string");
});

// ---------------------------------------------------------------------------
// node:tty (NTTY-01..NTTY-13)
// ---------------------------------------------------------------------------

test("NTTY-01: isatty bounds never wrap onto stdio", () => {
    assert.equal(tty.isatty(-1), false);
    assert.equal(tty.isatty(1.5), false);
    assert.equal(tty.isatty("1"), false);
    assert.equal(tty.isatty(2 ** 31), false);
    assert.equal(tty.isatty(2 ** 32), false);
    assert.equal(tty.isatty(2 ** 32 + 1), false);
    assert.equal(tty.isatty(2 ** 53), false);
    assert.equal(tty.isatty(99999), false);
});

test("NTTY-07: stream constructors validate fd and terminal-ness", () => {
    assert.throws(() => new tty.WriteStream(-1), { code: "ERR_INVALID_FD" });
    assert.throws(() => new tty.WriteStream(1.5), { code: "ERR_INVALID_FD" });
    assert.throws(() => new tty.WriteStream("1"), { code: "ERR_INVALID_FD" });
    assert.throws(() => new tty.WriteStream(2 ** 31), { code: "ERR_INVALID_FD" });
    if (typeof tty.ReadStream === "function") {
        assert.throws(() => new tty.ReadStream(-1), { code: "ERR_INVALID_FD" });
        assert.throws(() => new tty.ReadStream("0"), { code: "ERR_INVALID_FD" });
    }
    if (!tty.isatty(1)) {
        assert.throws(() => new tty.WriteStream(1), { code: "ERR_TTY_INIT_FAILED" });
        assert.throws(() => tty.WriteStream(1), { code: "ERR_TTY_INIT_FAILED" });
    }
    if (!tty.isatty(0) && typeof tty.ReadStream === "function") {
        assert.throws(() => new tty.ReadStream(0), { code: "ERR_TTY_INIT_FAILED" });
    }
});

test("NTTY-04/NTTY-05: WriteStream and process stdio TTY surface", () => {
    assert.equal(typeof tty.WriteStream, "function");
    assert.equal(typeof tty.ReadStream, "function");
    if (tty.isatty(1)) {
        const ws = new tty.WriteStream(1);
        assert.equal(ws.isTTY, true);
        assert.equal(typeof ws.columns, "number");
        assert.equal(typeof ws.rows, "number");
        assert.ok(ws.columns > 0 && ws.rows > 0);
        assert.deepEqual(ws.getWindowSize(), [ws.columns, ws.rows]);
        assert.equal(typeof ws.cursorTo, "function");
        assert.equal(typeof process.stdout.cursorTo, "function");
        assert.equal(typeof process.stdout.getWindowSize, "function");
        assert.equal(typeof process.stderr.clearLine, "function");
        assert.equal(process.stdout.columns, ws.columns);
        // Callable without new.
        const ws2 = tty.WriteStream(1);
        assert.equal(ws2.isTTY, true);
        ws.destroy();
        ws2.destroy();
    } else {
        assert.equal(process.stdout.isTTY, false);
        assert.equal(process.stdout.cursorTo, undefined);
        assert.equal(process.stdout.getWindowSize, undefined);
        assert.equal(process.stdout.columns, undefined);
    }
});

test("NTTY-06/NTTY-09/NTTY-10: color depth follows Node precedence and validation", () => {
    if (!tty.isatty(1)) return;
    const ws = new tty.WriteStream(1);
    try {
        assert.equal(ws.getColorDepth({}), 1);
        assert.equal(ws.getColorDepth({ TERM: "dumb", COLORTERM: "truecolor" }), 1);
        assert.equal(ws.getColorDepth({ FORCE_COLOR: "4", TERM: "xterm-256color" }), 1);
        assert.equal(ws.getColorDepth({ NO_COLOR: "1", FORCE_COLOR: "3" }), 24);
        assert.equal(ws.getColorDepth({ NODE_DISABLE_COLORS: "1", TERM: "xterm-256color" }), 1);
        assert.equal(ws.getColorDepth({ TMUX: "/tmp/tmux", TERM: "xterm-256color" }), 24);
        assert.equal(ws.getColorDepth({ CI: "true", TERM: "xterm-256color" }), 1);
        assert.equal(ws.getColorDepth({ TERM: "xterm-kitty" }), 24);
        assert.equal(ws.getColorDepth({ TERM: "screen-256color" }), 4);
        assert.equal(ws.getColorDepth({ TERM: "xterm-256color" }), 8);
        assert.throws(() => ws.hasColors(2.5), { code: "ERR_OUT_OF_RANGE" });
        assert.throws(() => ws.hasColors("256", { TERM: "xterm-256color" }), { code: "ERR_INVALID_ARG_TYPE" });
        assert.throws(() => ws.hasColors(undefined, { FORCE_COLOR: "3" }), { code: "ERR_INVALID_ARG_TYPE" });
        assert.throws(() => ws.hasColors(1), { code: "ERR_OUT_OF_RANGE" });
        // Captured intrinsics: tampering String.prototype.toLowerCase
        // must not change the decision.
        const origLower = String.prototype.toLowerCase;
        String.prototype.toLowerCase = () => { throw new Error("tamper"); };
        try {
            assert.equal(ws.getColorDepth({ TERM: "xterm-256color" }), 8);
        } finally {
            String.prototype.toLowerCase = origLower;
        }
    } finally {
        ws.destroy();
    }
});

test("NTTY-08: cursor argument semantics match Node callbacks", () => {
    if (!tty.isatty(1)) return;
    const ws = new tty.WriteStream(1);
    try {
        const writes = [];
        const origWrite = ws.write.bind(ws);
        ws.write = (chunk, cb) => { writes.push(String(chunk)); return true; };
        try {
            assert.equal(ws.cursorTo(), true);
            assert.deepEqual(writes, []);
            assert.throws(() => ws.cursorTo(NaN), { code: "ERR_INVALID_ARG_VALUE" });
            ws.cursorTo(1.7);
            assert.deepEqual(writes, ["\x1b[2.7G"]);
            writes.length = 0;
            assert.throws(() => ws.cursorTo(1, 2, "nope"), { code: "ERR_INVALID_ARG_TYPE" });
            ws.moveCursor(2, -1);
            assert.deepEqual(writes, ["\x1b[2C\x1b[1A"]);
            writes.length = 0;
            ws.clearLine(0);
            assert.deepEqual(writes, ["\x1b[2K"]);
        } finally {
            ws.write = origWrite;
        }
    } finally {
        ws.destroy();
    }
});

// ---------------------------------------------------------------------------
// node:process (NPROC-01..NPROC-25)
// ---------------------------------------------------------------------------

test("NPROC-01/NPROC-02: process.env and vael:os/env share one store", async () => {
    const ve = await import("vael:os/env");
    const saved = process.env.VAEL_5A2_MARKER;
    try {
        process.env.VAEL_5A2_MARKER = "via-process";
        assert.equal(ve.get("VAEL_5A2_MARKER"), "via-process");
        ve.set("VAEL_5A2_MARKER", "via-vael");
        assert.equal(process.env.VAEL_5A2_MARKER, "via-vael");
        delete process.env.VAEL_5A2_MARKER;
        assert.equal(ve.get("VAEL_5A2_MARKER"), undefined);
        ve.set("VAEL_5A2_MARKER", "again");
        ve.remove("VAEL_5A2_MARKER");
        assert.equal(process.env.VAEL_5A2_MARKER, undefined);
        // child_process sees the same scrubbed view.
        process.env.VAEL_5A2_MARKER = "child-marker";
        const child = spawnSync(process.execPath, ["-e", "import process from \"node:process\"; process.stdout.write(process.env.VAEL_5A2_MARKER ?? 'missing')"], { encoding: "utf8", timeout: 8000 });
        assert.equal(child.stdout, "child-marker");
        delete process.env.VAEL_5A2_MARKER;
        const child2 = spawnSync(process.execPath, ["-e", "import process from \"node:process\"; process.stdout.write(process.env.VAEL_5A2_MARKER ?? 'missing')"], { encoding: "utf8", timeout: 8000 });
        assert.equal(child2.stdout, "missing");
    } finally {
        if (saved === undefined) delete process.env.VAEL_5A2_MARKER;
        else process.env.VAEL_5A2_MARKER = saved;
    }
});

test("NPROC-04: process.env traps resist Map/Set prototype tampering", () => {
    const origHas = Map.prototype.has;
    const origGet = Map.prototype.get;
    const expected = process.env.PATH;
    Map.prototype.has = () => true;
    Map.prototype.get = () => "TAMPERED";
    try {
        assert.equal(process.env.PATH, expected);
    } finally {
        Map.prototype.has = origHas;
        Map.prototype.get = origGet;
    }
});

test("NPROC-15/NPROC-10: invalid env writes are ignored/truncated and never poison spawns", () => {
    process.env["A=B"] = "x";
    process.env[""] = "y";
    assert.equal(process.env["A=B"], undefined);
    assert.equal(process.env[""], undefined);
    process.env.VAEL_5A2_NUL = "a\0b";
    assert.equal(process.env.VAEL_5A2_NUL, "a");
    delete process.env.VAEL_5A2_NUL;
    const child = spawnSync(process.execPath, ["-e", "import process from \"node:process\"; process.stdout.write('spawned')"], { encoding: "utf8", timeout: 8000 });
    assert.equal(child.status, 0, child.stderr);
    assert.equal(child.stdout, "spawned");
});

test("NPROC-20: env enumeration keys match named reads", () => {
    const keys = Object.keys(process.env);
    assert.ok(Array.isArray(keys));
    // Windows enumerates the environment block verbatim (usually
    // "Path"), so PATH must be matched case-insensitively there.
    if (process.platform === "win32") {
        if (process.env.PATH !== undefined) {
            assert.ok(keys.some((k) => k.toUpperCase() === "PATH"), `PATH not enumerated in ${JSON.stringify(keys)}`);
        }
    } else if (process.env.PATH !== undefined) {
        assert.ok(keys.includes("PATH"));
    }
    for (const k of keys) {
        assert.notStrictEqual(process.env[k], undefined, `enumerated env key ${JSON.stringify(k)} must resolve`);
    }
});

test("NPROC-22: exitCode validation matches Node", () => {
    const saved = process.exitCode;
    try {
        assert.throws(() => { process.exitCode = 1.5; }, { code: "ERR_OUT_OF_RANGE" });
        assert.throws(() => { process.exitCode = 1n; }, { code: "ERR_INVALID_ARG_TYPE" });
        assert.throws(() => { process.exitCode = NaN; }, { code: "ERR_OUT_OF_RANGE" });
        assert.throws(() => { process.exitCode = true; }, { code: "ERR_INVALID_ARG_TYPE" });
        process.exitCode = "2";
        assert.equal(process.exitCode, 2);
        process.exitCode = 300;
        assert.equal(process.exitCode, 300);
        process.exitCode = undefined;
        assert.equal(process.exitCode, undefined);
        process.exitCode = null;
        assert.equal(process.exitCode, undefined);
    } finally {
        process.exitCode = saved;
    }
});

test("NPROC-23/NPROC-21: process is an EventEmitter, argv mutable, versions complete", () => {
    assert.equal(process instanceof EventEmitter, true);
    assert.equal(typeof process.setMaxListeners, "function");
    assert.equal(typeof process.rawListeners, "function");
    assert.equal(Object.isFrozen(process.argv), false);
    const before = process.argv.length;
    process.argv.push("vael-5a2-marker");
    assert.equal(process.argv.length, before + 1);
    process.argv.pop();
    assert.equal(process.argv.length, before);
    assert.equal(typeof process.versions.node, "string");
    assert.equal(typeof process.versions.vjs, "string");
    assert.equal(process.versions.vaeljs, process.versions.vjs);
});

test("NPROC-17: extended process surface", () => {
    assert.equal(typeof process.ppid, "number");
    assert.ok(process.ppid >= 0);
    assert.equal(typeof process.umask, "function");
    const before = process.umask();
    assert.equal(typeof before, "number");
    const prev = process.umask(0o027);
    assert.equal(prev, before);
    assert.equal(process.umask(), 0o027);
    process.umask(before);
    assert.throws(() => process.umask(-1), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => process.umask("x"), { code: "ERR_INVALID_ARG_VALUE" });
    const mem = process.memoryUsage();
    assert.equal(typeof mem.rss, "number");
    assert.ok(mem.rss > 0);
    assert.equal(typeof mem.heapTotal, "number");
    const cpu = process.cpuUsage();
    assert.equal(typeof cpu.user, "number");
    assert.equal(typeof cpu.system, "number");
    const usage = process.resourceUsage();
    for (const key of ["userCPUTime", "systemCPUTime", "maxRSS", "minorPageFault", "voluntaryContextSwitches"]) {
        assert.equal(typeof usage[key], "number", key);
    }
    assert.equal(typeof process.threadCpuUsage().user, "number");
    assert.ok(process.availableMemory() > 0);
    assert.ok(process.constrainedMemory() > 0);
    assert.equal(process.release.name, "node");
    assert.equal(typeof process.config.variables.node_prefix, "string");
    assert.ok(process.allowedNodeEnvironmentFlags instanceof Set);
    assert.equal(process.debugPort, 9229);
    assert.equal(process.channel, undefined);
    assert.equal(process.hasUncaughtExceptionCaptureCallback(), false);
    assert.equal(typeof process.kill, "function");
    assert.equal(typeof process.abort, "function");
    assert.equal(typeof process.reallyExit, "function");
    assert.equal(process.openStdin(), process.stdin);
    assert.ok(Array.isArray(process.getActiveResourcesInfo()));
    assert.equal(typeof process.title, "string");
    const savedTitle = process.title;
    process.title = "vael-5a2-title";
    assert.equal(process.title, "vael-5a2-title");
    process.title = savedTitle;
    assert.throws(() => process.binding("http_parser"), /No such module: http_parser/);
    assert.throws(() => process.execve("/bin/true", [], {}), { code: "ERR_UNSUPPORTED" });
});

test("NPROC-17: kill validation and liveness probe", () => {
    assert.equal(process.kill(process.pid, 0), true);
    assert.throws(() => process.kill("x"), { code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => process.kill(2 ** 31, "SIGTERM"), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => process.kill(process.pid, "SIGWAT"), { code: "ERR_UNKNOWN_SIGNAL" });
    assert.throws(() => process.kill(999999999, "SIGTERM"), { code: "ESRCH" });
});

test("NPROC-17: credential setters validate without mutating", () => {
    if (typeof process.setuid !== "function") return;
    assert.throws(() => process.setuid(-1), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => process.setuid(1.5), { code: "ERR_OUT_OF_RANGE" });
    assert.throws(() => process.setgroups("x"), { code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => process.setgroups([-1]), { code: "ERR_OUT_OF_RANGE" });
});

test("NPROC-17: loadEnvFile loads without overwriting", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-5a2-env-"));
    try {
        const file = path.join(dir, ".env");
        fs.writeFileSync(file, "VAEL_5A2_NEW=hello\nVAEL_5A2_EXISTING=from-file\nVAEL_5A2_QUOTED=\"a b\"\n# comment\nEMPTY=\n");
        const savedExisting = process.env.VAEL_5A2_EXISTING;
        process.env.VAEL_5A2_EXISTING = "original";
        try {
            process.loadEnvFile(file);
            assert.equal(process.env.VAEL_5A2_NEW, "hello");
            assert.equal(process.env.VAEL_5A2_EXISTING, "original");
            assert.equal(process.env.VAEL_5A2_QUOTED, "a b");
            assert.equal(process.env.EMPTY, "");
        } finally {
            delete process.env.VAEL_5A2_NEW;
            delete process.env.VAEL_5A2_QUOTED;
            delete process.env.EMPTY;
            if (savedExisting === undefined) delete process.env.VAEL_5A2_EXISTING;
            else process.env.VAEL_5A2_EXISTING = savedExisting;
        }
        assert.throws(() => process.loadEnvFile(path.join(dir, "missing.env")), { code: "ENOENT" });
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test("NPROC-07: hrtime forms agree and stay monotonic", () => {
    const [sec, nsec] = process.hrtime();
    assert.equal(typeof sec, "number");
    assert.equal(typeof nsec, "number");
    assert.ok(nsec >= 0 && nsec < 1e9);
    assert.equal(typeof process.hrtime.bigint(), "bigint");
    const start = process.hrtime.bigint();
    const diff = process.hrtime([0, 0]);
    assert.ok(diff[0] >= 0);
    assert.ok(process.hrtime.bigint() >= start);
    assert.ok(process.uptime() >= 0);
});

test("NPROC-16: nextTick drains before promise reactions in both orders", async () => {
    const order1 = [];
    Promise.resolve().then(() => order1.push("promise"));
    process.nextTick(() => order1.push("tick"));
    await delay(20);
    assert.deepEqual(order1, ["tick", "promise"]);
    const order2 = [];
    process.nextTick(() => order2.push("tick"));
    Promise.resolve().then(() => order2.push("promise"));
    await delay(20);
    assert.deepEqual(order2, ["tick", "promise"]);
});

test("NPROC-18: signal listeners fire and suppress default termination (child)", async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-5a2-signal-"));
    try {
        const file = path.join(dir, "sig.mjs");
        fs.writeFileSync(file, `
            import process from "node:process";
            process.on("SIGINT", () => console.log("HANDLER INT"));
            process.on("SIGTERM", () => { console.log("HANDLER TERM"); process.exit(42); });
            console.log("ready");
            setInterval(() => {}, 1000);
        `);
        const child = spawn(process.execPath, [file], { stdio: ["ignore", "pipe", "pipe"] });
        let output = "";
        child.stdout.on("data", (chunk) => { output += chunk.toString(); });
        const waitFor = async (needle) => {
            const deadline = Date.now() + 5000;
            while (!output.includes(needle)) {
                if (Date.now() > deadline) throw new Error("timed out waiting for " + needle + "; got: " + output);
                await delay(25);
            }
        };
        try {
            await waitFor("ready");
            if (process.platform === "win32") {
                // POSIX signal delivery (SIGINT/SIGTERM handlers) is not
                // available on Windows; a hard kill must still terminate.
                child.kill("SIGKILL");
                const [code] = await new Promise((resolve) => child.on("exit", (c, s) => resolve([c, s])));
                assert.notEqual(code, 42);
            } else {
                process.kill(child.pid, "SIGINT");
                await waitFor("HANDLER INT");
                process.kill(child.pid, "SIGTERM");
                const code = await new Promise((resolve) => child.on("exit", resolve));
                assert.equal(code, 42);
                assert.ok(output.includes("HANDLER TERM"), output);
            }
        } finally {
            try { child.kill("SIGKILL"); } catch { /* already exited */ }
        }
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
    assert.throws(() => process.on("SIGKILL", () => {}), { code: "EINVAL" });
    process.removeAllListeners("SIGKILL");
});

test("NPROC-19: process.stdin read/encoding surface does not block", () => {
    assert.equal(process.stdin.fd, 0);
    assert.equal(typeof process.stdin.read, "function");
    assert.equal(process.stdin.setEncoding("utf8"), process.stdin);
    const first = process.stdin.read(8);
    assert.ok(first === null || typeof first === "string" || first instanceof Uint8Array);
    assert.equal(process.stdin.pause(), process.stdin);
    assert.equal(process.stdin.resume(), process.stdin);
    process.stdin.pause();
});

test("NPROC-12/NPROC-13: process.exit terminates with pending handles (child)", () => {
    const interval = runChild(`
        import process from "node:process";
        setInterval(() => console.log("tick"), 30);
        setTimeout(() => { console.log("exiting"); process.exit(7); console.log("after"); }, 20);
    `);
    assert.equal(interval.status, 7, interval.stderr);
    assert.ok(interval.stdout.includes("exiting"));
    assert.ok(!interval.stdout.includes("after"));

    const pending = runChild(`
        import process from "node:process";
        setTimeout(() => console.log("late"), 2000);
        setTimeout(() => process.exit(9), 20);
    `);
    assert.equal(pending.status, 9, pending.stderr);
    assert.ok(!pending.stdout.includes("late"));

    const promised = runChild(`
        import process from "node:process";
        Promise.resolve().then(() => { console.log("in-promise"); process.exit(9); });
        setTimeout(() => { console.log("late-timer"); }, 100);
        setInterval(() => {}, 1000);
    `);
    assert.equal(promised.status, 9, promised.stderr);
    assert.ok(promised.stdout.includes("in-promise"));
    assert.ok(!promised.stdout.includes("late-timer"));
});

test("NPROC-13: beforeExit/exit fire on completion and explicit exit (child)", () => {
    const normal = runChild(`
        import process from "node:process";
        process.on("beforeExit", (c) => console.log("BEFORE " + c));
        process.on("exit", (c) => console.log("EXIT " + c));
        console.log("main");
    `);
    assert.equal(normal.status, 0, normal.stderr);
    assert.ok(normal.stdout.includes("BEFORE 0"), normal.stdout);
    assert.ok(normal.stdout.includes("EXIT 0"), normal.stdout);

    const explicit = runChild(`
        import process from "node:process";
        process.on("beforeExit", (c) => console.log("BEFORE " + c));
        process.on("exit", (c) => { console.log("EXIT " + c); process.exitCode = 99; });
        setTimeout(() => process.exit(3), 10);
    `);
    assert.equal(explicit.status, 99, explicit.stderr);
    assert.ok(explicit.stdout.includes("EXIT 3"), explicit.stdout);
    assert.ok(!explicit.stdout.includes("BEFORE"), explicit.stdout);
});

test("NPROC-14: uncaughtException and unhandledRejection dispatch (child)", () => {
    const uncaught = runChild(`
        import process from "node:process";
        process.on("uncaughtException", (e) => console.log("HANDLED " + e.message));
        throw new Error("boom");
    `);
    assert.equal(uncaught.status, 0, uncaught.stderr);
    assert.ok(uncaught.stdout.includes("HANDLED boom"), uncaught.stdout);

    const timerThrow = runChild(`
        import process from "node:process";
        process.on("uncaughtException", (e) => console.log("HANDLED " + e.message));
        setTimeout(() => { throw new Error("timer-boom"); }, 10);
        setTimeout(() => console.log("after"), 40);
    `);
    assert.equal(timerThrow.status, 0, timerThrow.stderr);
    assert.ok(timerThrow.stdout.includes("HANDLED timer-boom"), timerThrow.stdout);
    assert.ok(timerThrow.stdout.includes("after"), timerThrow.stdout);

    const rejection = runChild(`
        import process from "node:process";
        process.on("unhandledRejection", (e) => console.log("REJ " + e.message));
        Promise.reject(new Error("nope"));
        setTimeout(() => console.log("done"), 50);
    `);
    assert.equal(rejection.status, 0, rejection.stderr);
    assert.ok(rejection.stdout.includes("REJ nope"), rejection.stdout);
    assert.ok(rejection.stdout.includes("done"), rejection.stdout);

    const fatal = runChild(`
        import process from "node:process";
        throw new Error("fatal-boom");
    `);
    assert.equal(fatal.status, 1, fatal.stderr);
});

test("NPROC-12: worker exit with a live interval terminates the worker (child)", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-5a2-worker-"));
    try {
        const workerFile = path.join(dir, "worker.mjs");
        const mainFile = path.join(dir, "main.mjs");
        fs.writeFileSync(workerFile, `
            import process from "node:process";
            setInterval(() => {}, 50);
            setTimeout(() => process.exit(7), 20);
        `);
        fs.writeFileSync(mainFile, `
            import process from "node:process";
            import { Worker } from "node:worker_threads";
            const worker = new Worker(${JSON.stringify(workerFile)});
            worker.on("exit", (code) => { console.log("worker-exit " + code); process.exit(code === 7 ? 0 : 1); });
            worker.on("error", (e) => { console.log("worker-error " + e.message); process.exit(2); });
        `);
        const result = spawnSync(process.execPath, [mainFile], { encoding: "utf8", timeout: 8000 });
        assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
        assert.ok(result.stdout.includes("worker-exit 7"), result.stdout);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

// ---------------------------------------------------------------------------
// R2 regression suite (security-auditor R1 + reviewer R1)
// ---------------------------------------------------------------------------

test("R2-SEC-C1: forged tty receivers and out-of-range fds fail closed", () => {
    assert.equal(tty.isatty(2 ** 32 + 1), false);
    assert.throws(() => new tty.WriteStream(2 ** 32 + 1), { code: "ERR_INVALID_FD" });
    if (typeof tty.ReadStream === "function") {
        assert.throws(() => new tty.ReadStream(2 ** 32 + 1), { code: "ERR_INVALID_FD" });
        assert.throws(
            () => tty.ReadStream.prototype._read.call({ fd: 1 }, 10),
            /incompatible|ERR_INVALID_THIS/,
        );
        assert.throws(
            () => tty.ReadStream.prototype.setRawMode.call({ fd: 0 }, true),
            /incompatible|ERR_INVALID_THIS/,
        );
    }
    assert.throws(
        () => tty.WriteStream.prototype._write.call({ fd: 1 }, "x", "utf8", () => {}),
        /incompatible|ERR_INVALID_THIS/,
    );
    assert.throws(
        () => tty.WriteStream.prototype.getWindowSize.call({ fd: 1 }),
        /incompatible|ERR_INVALID_THIS/,
    );
    assert.throws(
        () => tty.WriteStream.prototype._refreshSize.call({ fd: 1 }),
        /incompatible|ERR_INVALID_THIS/,
    );
});

test("R2-SEC-H3/REV-3: setRawMode(false) is idempotent and WriteStream resize needs no user SIGWINCH listener", async () => {
    if (typeof tty.ReadStream === "function" && tty.isatty(0)) {
        const rs = new tty.ReadStream(0);
        try {
            assert.equal(rs.setRawMode(false), rs);
            rs.setRawMode(false);
            rs.setRawMode(true);
            rs.setRawMode(true);
            assert.equal(rs.isRaw, true);
            rs.setRawMode(false);
            assert.equal(rs.isRaw, false);
            rs.setRawMode(false);
        } finally {
            try { rs.setRawMode(false); } catch { /* best-effort */ }
            rs.destroy();
        }
    }
    if (tty.isatty(1)) {
        const before = process.listenerCount("SIGWINCH");
        const ws = new tty.WriteStream(1);
        try {
            assert.equal(process.listenerCount("SIGWINCH"), before);
        } finally {
            ws.destroy();
        }
        await delay(10);
        assert.equal(process.listenerCount("SIGWINCH"), before);
    }
});

test("R2-SEC-H2: worker threads reject abort/umask-write/credential changes", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-5a2-worker-conf-"));
    try {
        const workerFile = path.join(dir, "worker.mjs");
        const mainFile = path.join(dir, "main.mjs");
        fs.writeFileSync(workerFile, `
            import process from "node:process";
            import { parentPort } from "node:worker_threads";
            const results = {};
            const ops = [
                ["abort", () => process.abort()],
                ["umaskSet", () => process.umask(0o22)],
                ["umaskGet", () => process.umask()],
            ];
            // POSIX credential setters are intentionally undefined (not
            // exposed) on Windows, matching Node.js; only exercise them
            // where they exist.
            if (process.platform !== "win32") {
                ops.push(
                    ["setuid", () => process.setuid(1000)],
                    ["seteuid", () => process.seteuid(1000)],
                    ["setgid", () => process.setgid(1000)],
                    ["setegid", () => process.setegid(1000)],
                    ["setgroups", () => process.setgroups([])],
                    ["initgroups", () => process.initgroups("root", 0)],
                );
            }
            for (const [name, fn] of ops) {
                try { results[name] = "ok"; fn(); } catch (e) { results[name] = e.code; }
            }
            parentPort.postMessage(results);
        `);
        fs.writeFileSync(mainFile, `
            import { Worker } from "node:worker_threads";
            const worker = new Worker(${JSON.stringify(workerFile)});
            worker.on("message", (m) => console.log(JSON.stringify(m)));
            worker.on("error", (e) => { console.log("worker-error " + e.message); process.exit(2); });
        `);
        const result = spawnSync(process.execPath, [mainFile], { encoding: "utf8", timeout: 8000 });
        assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
        const line = result.stdout.trim().split("\n").find((l) => l.startsWith("{"));
        assert.ok(line, result.stdout);
        const results = JSON.parse(line);
        const rejected = ["abort", "umaskSet"];
        if (process.platform !== "win32") {
            rejected.push("setuid", "seteuid", "setgid", "setegid", "setgroups", "initgroups");
        }
        for (const name of rejected) {
            assert.equal(results[name], "ERR_WORKER_UNSUPPORTED_OPERATION", name);
        }
        assert.equal(results.umaskGet, "ok");
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test("R2-SEC-H4: process exposes no __vaelDispatchUnhandled hook", () => {
    assert.equal(Object.getOwnPropertyDescriptor(process, "__vaelDispatchUnhandled"), undefined);
});

test("R2-REV-5/6/7/9: cpuUsage/threadCpuUsage object prevValue, constrainedMemory, umask octal", () => {
    const cpu = process.cpuUsage();
    const since = process.cpuUsage(cpu);
    assert.equal(typeof since.user, "number");
    assert.ok(since.user >= -1 && since.system >= -1);
    assert.throws(() => process.cpuUsage({ user: -1, system: 0 }), { code: "ERR_INVALID_ARG_VALUE" });
    assert.throws(() => process.cpuUsage({ user: 0 }), { code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => process.cpuUsage([0, 0]), { code: "ERR_INVALID_ARG_TYPE" });
    assert.throws(() => process.cpuUsage("x"), { code: "ERR_INVALID_ARG_TYPE" });
    const thread = process.threadCpuUsage();
    assert.equal(typeof thread.user, "number");
    const threadSince = process.threadCpuUsage(thread);
    assert.equal(typeof threadSince.system, "number");
    assert.throws(() => process.threadCpuUsage({ user: 0, system: -1 }), { code: "ERR_INVALID_ARG_VALUE" });
    const constrained = process.constrainedMemory();
    assert.equal(typeof constrained, "number");
    assert.ok(constrained >= 0);
    const before = process.umask();
    try {
        // `umask(mask)` returns the *previous* mask.
        assert.equal(process.umask("22"), before);
        assert.equal(process.umask(), 0o22);
        assert.throws(() => process.umask("0o22"), { code: "ERR_INVALID_ARG_VALUE" });
        assert.throws(() => process.umask("18"), { code: "ERR_INVALID_ARG_VALUE" });
        assert.throws(() => process.umask(" 22"), { code: "ERR_INVALID_ARG_VALUE" });
    } finally {
        process.umask(before);
    }
});

test("R2-REV-8/SEC-M7: loadEnvFile Node dotenv syntax via internal read helper", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-5a2-env2-"));
    const keys = ["VAEL_R2_A", "VAEL_R2_B", "VAEL_R2_C", "VAEL_R2_D", "VAEL_R2_E", "VAEL_R2_F", "VAEL_R2_G", "VAEL_R2_EMPTY"];
    try {
        const file = path.join(dir, ".env");
        fs.writeFileSync(file, "VAEL_R2_A=abc#comment\nVAEL_R2_B=\"line1\nline2\"\nVAEL_R2_C=3\nVAEL_R2_D=\"a\\nb\"\nexport VAEL_R2_E=val\nVAEL_R2_F='sq # x'\nVAEL_R2_G=`bt`\nVAEL_R2_EMPTY=\n");
        let patched = false;
        const origRead = fs.readFileSync;
        try {
            fs.readFileSync = () => { throw new Error("patched-readFileSync"); };
            patched = fs.readFileSync !== origRead;
        } catch { patched = false; }
        try {
            process.loadEnvFile(file);
        } finally {
            if (patched) { try { fs.readFileSync = origRead; } catch { /* best-effort */ } }
        }
        assert.equal(process.env.VAEL_R2_A, "abc");
        assert.equal(process.env.VAEL_R2_B, "line1\nline2");
        assert.equal(process.env.VAEL_R2_C, "3");
        assert.equal(process.env.VAEL_R2_D, "a\nb");
        assert.equal(process.env.VAEL_R2_E, "val");
        assert.equal(process.env.VAEL_R2_F, "sq # x");
        assert.equal(process.env.VAEL_R2_G, "bt");
        assert.equal(process.env.VAEL_R2_EMPTY, "");
    } finally {
        for (const key of keys) delete process.env[key];
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test("R2-SEC-M10: SIGKILL/SIGSTOP registration throws before adding a listener", () => {
    for (const method of ["on", "addListener", "once", "prependListener", "prependOnceListener"]) {
        assert.throws(() => process[method]("SIGKILL", () => {}), { code: "EINVAL" }, method);
        assert.equal(process.listenerCount("SIGKILL"), 0, method);
        assert.throws(() => process[method]("SIGSTOP", () => {}), { code: "EINVAL" }, method);
        assert.equal(process.listenerCount("SIGSTOP"), 0, method);
    }
});

test("R3-SEC-L3: signal registration coerces eventName before SIGKILL check", () => {
    const fakeName = { toString: () => "SIGKILL" };
    for (const method of ["on", "addListener", "once", "prependListener", "prependOnceListener"]) {
        assert.throws(() => process[method](fakeName, () => {}), { code: "EINVAL" }, method);
        assert.equal(process.listenerCount("SIGKILL"), 0, method);
    }
});

test("R3-SEC-M2: globalThis toFsPath/isNpmFsPath pollution cannot hijack loadEnvFile", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vael-5a2-env3-"));
    const key = "VAEL_R3_POLLUTION";
    try {
        const file = path.join(dir, ".env");
        fs.writeFileSync(file, `${key}=clean\n`);
        globalThis.toFsPath = () => "/etc/passwd";
        globalThis.isNpmFsPath = () => true;
        try {
            process.loadEnvFile(file);
        } finally {
            delete globalThis.toFsPath;
            delete globalThis.isNpmFsPath;
        }
        assert.equal(process.env[key], "clean");
    } finally {
        delete process.env[key];
        delete globalThis.toFsPath;
        delete globalThis.isNpmFsPath;
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test("R2-SEC-L13: nextTick queue continues draining after a caught throw", async () => {
    const order = [];
    process.once("uncaughtException", () => order.push("caught"));
    process.nextTick(() => { order.push("first"); throw new Error("boom-tick"); });
    process.nextTick(() => order.push("second"));
    await delay(30);
    assert.ok(order.includes("first"), order.join(","));
    assert.ok(order.includes("caught"), order.join(","));
    assert.ok(order.includes("second"), order.join(","));
});

test("R2-SEC-M6: os.homedir/os.tmpdir follow process.env scrubbing", () => {
    const homeKey = process.platform === "win32" ? "USERPROFILE" : "HOME";
    const savedHome = process.env[homeKey];
    const savedTmp = process.env.TMPDIR;
    try {
        process.env[homeKey] = "/sentinel-home-5a2";
        assert.equal(os.homedir(), "/sentinel-home-5a2");
        delete process.env[homeKey];
        assert.notEqual(os.homedir(), "/sentinel-home-5a2");
        if (process.platform !== "win32") {
            process.env.TMPDIR = "/sentinel-tmp-5a2/";
            assert.equal(os.tmpdir(), "/sentinel-tmp-5a2");
            delete process.env.TMPDIR;
            assert.notEqual(os.tmpdir(), "/sentinel-tmp-5a2");
        }
    } finally {
        if (savedHome === undefined) delete process.env[homeKey];
        else process.env[homeKey] = savedHome;
        if (savedTmp === undefined) delete process.env.TMPDIR;
        else process.env.TMPDIR = savedTmp;
    }
});

test("R2-SEC-L15: non-Error thrown values are preserved on fatal exit (child)", () => {
    const result = runChild(`throw "fatal-string-5a2";`);
    assert.notEqual(result.status, 0, `${result.stdout}\n${result.stderr}`);
    assert.ok(`${result.stdout}\n${result.stderr}`.includes("fatal-string-5a2"), `${result.stdout}\n${result.stderr}`);
});
