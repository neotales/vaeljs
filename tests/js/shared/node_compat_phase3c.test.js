import test from "vael:test";
import assert from "vael:assert";
import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import os, { networkInterfaces, userInfo } from "node:os";
import process from "node:process";
import { Stream, Readable, Writable, Transform, Duplex } from "node:stream";
import url, { URL, Url, format, parse, resolve } from "node:url";
import util, { debug, debuglog, inherits } from "node:util";

test("node:url legacy parse, format, and resolve", () => {
    assert.strictEquals(url.parse, parse);
    assert.strictEquals(url.format, format);
    assert.strictEquals(url.resolve, resolve);
    assert.strictEquals(url.Url, Url);

    const absolute = parse("http://user:pass@host:8080/a/b?x=1#h");
    assert.strictEquals(absolute instanceof Url, true);
    assert.strictEquals(absolute.protocol, "http:");
    assert.strictEquals(absolute.slashes, true);
    assert.strictEquals(absolute.auth, "user:pass");
    assert.strictEquals(absolute.host, "host:8080");
    assert.strictEquals(absolute.port, "8080");
    assert.strictEquals(absolute.hostname, "host");
    assert.strictEquals(absolute.hash, "#h");
    assert.strictEquals(absolute.search, "?x=1");
    assert.strictEquals(absolute.query, "x=1");
    assert.strictEquals(absolute.pathname, "/a/b");
    assert.strictEquals(absolute.path, "/a/b?x=1");
    assert.strictEquals(absolute.href, "http://user:pass@host:8080/a/b?x=1#h");

    const relative = parse("/a/b?x=1#h");
    assert.strictEquals(relative.protocol, null);
    assert.strictEquals(relative.pathname, "/a/b");
    assert.strictEquals(relative.search, "?x=1");
    assert.strictEquals(relative.query, "x=1");
    assert.strictEquals(relative.hash, "#h");
    assert.strictEquals(relative.href, "/a/b?x=1#h");

    const denied = parse("//host/path", false, false);
    assert.strictEquals(denied.host, null);
    assert.strictEquals(denied.pathname, "//host/path");

    const denoted = parse("//host/path", false, true);
    assert.strictEquals(denoted.slashes, true);
    assert.strictEquals(denoted.hostname, "host");
    assert.strictEquals(denoted.pathname, "/path");
    assert.strictEquals(denoted.href, "//host/path");

    const queried = parse("http://example.com/a?x=1&x=2&y", true);
    assert.strictEquals(Object.getPrototypeOf(queried.query), null);
    assert.equals(queried.query.x, ["1", "2"]);
    assert.strictEquals(queried.query.y, "");

    assert.strictEquals(format(absolute), absolute.href);
    assert.strictEquals(format(new URL("https://example.com/docs")), "https://example.com/docs");
    assert.strictEquals(format(new URL("https://user:pw@example.com/p?q=1#h"), { auth: false, fragment: false, search: false }), "https://example.com/p");
    assert.strictEquals(resolve("http://example.com/a/b", "../c"), "http://example.com/c");
    assert.strictEquals(resolve("http://example.com/a", "//other.com/x"), "http://other.com/x");

    const polluted = Object.create({ protocol: "javascript:", host: "evil" });
    polluted.pathname = "/ok";
    const safe = format(polluted);
    assert.strictEquals(safe.includes("javascript"), false);
    assert.strictEquals(safe.includes("evil"), false);

    const parseErr = assert.throws(() => parse(1), TypeError);
    assert.strictEquals(parseErr.code, "ERR_INVALID_ARG_TYPE");
    const tooLong = assert.throws(() => parse("http://example.com/" + "a".repeat(70000)), RangeError);
    assert.strictEquals(tooLong.code, "ERR_OUT_OF_RANGE");
    assert.strictEquals(typeof globalThis.URL, "function");
    assert.strictEquals(globalThis.URL, URL);
});

test("node:util debuglog honors NODE_DEBUG sections", () => {
    assert.strictEquals(util.debuglog, debuglog);
    assert.strictEquals(util.debug, debug);
    const previous = process.env.NODE_DEBUG;
    process.env.NODE_DEBUG = "http,net*";
    try {
        const httpLog = debuglog("http");
        const netLog = debug("network");
        const fsLog = debuglog("fs");
        assert.strictEquals(httpLog.enabled, true);
        assert.strictEquals(netLog.enabled, true);
        assert.strictEquals(fsLog.enabled, false);
        let seen = 0;
        const lazy = debuglog("http", (fn) => {
            seen += 1;
            assert.strictEquals(typeof fn, "function");
            assert.strictEquals(fn.enabled, true);
        });
        assert.strictEquals(seen, 0);
        lazy("hello %s", "world");
        lazy("again");
        assert.strictEquals(seen, 1);
        fsLog("silent");
    } finally {
        if (previous === undefined) delete process.env.NODE_DEBUG;
        else process.env.NODE_DEBUG = previous;
    }
    const debugErr = assert.throws(() => debuglog(1), TypeError);
    assert.strictEquals(debugErr.code, "ERR_INVALID_ARG_TYPE");
});

test("node:util debuglog NODE_DEBUG glob match is linear", () => {
    const previous = process.env.NODE_DEBUG;
    process.env.NODE_DEBUG = "*".repeat(24) + "b";
    try {
        const started = Date.now();
        const log = debuglog("a".repeat(22));
        assert.strictEquals(log.enabled, false);
        assert.strictEquals(Date.now() - started < 50, true);
    } finally {
        if (previous === undefined) delete process.env.NODE_DEBUG;
        else process.env.NODE_DEBUG = previous;
    }
});

test("node:stream legacy util.inherits and Stream.call", () => {
    assert.strictEquals(Stream.Stream, Stream);
    assert.strictEquals(typeof Stream.prototype.pipe, "function");

    function MyStream() {
        Stream.call(this);
    }
    inherits(MyStream, Stream);
    const stream = new MyStream();
    assert.strictEquals(stream instanceof Stream, true);
    assert.strictEquals(stream instanceof EventEmitter, true);
    assert.strictEquals(typeof stream.pipe, "function");
    const dest = { writable: true, write() { return true; }, on() {}, emit() {} };
    assert.strictEquals(stream.pipe(dest), dest);

    function MyEmitter() {
        EventEmitter.call(this);
    }
    inherits(MyEmitter, EventEmitter);
    const emitter = new MyEmitter();
    emitter.on("ping", () => {});
    assert.strictEquals(emitter.listenerCount("ping"), 1);

    function MyReadable(opts) {
        Readable.call(this, opts);
    }
    inherits(MyReadable, Readable);
    const readable = new MyReadable({ read() {} });
    assert.strictEquals(readable instanceof Readable, true);
    assert.strictEquals(typeof readable.push, "function");

    function MyWritable(opts) {
        Writable.call(this, opts);
    }
    inherits(MyWritable, Writable);
    const writable = new MyWritable({ write(_chunk, _enc, cb) { cb(); } });
    assert.strictEquals(writable instanceof Writable, true);
    assert.strictEquals(typeof writable.write, "function");

    function MyTransform(opts) {
        Transform.call(this, opts);
    }
    inherits(MyTransform, Transform);
    const transform = new MyTransform({ transform(chunk, _enc, cb) { cb(null, chunk); } });
    assert.strictEquals(transform instanceof Transform, true);
    assert.strictEquals(typeof transform._transform, "function");
});

test("node:buffer is callable without new and preserves instanceof", () => {
    const fromCall = Buffer("hi");
    const fromNew = new Buffer("hi");
    const sized = Buffer(4);
    const listed = Buffer([1, 2, 3]);
    const copied = Buffer(Uint8Array.from([4, 5]));
    const fromStatic = Buffer.from("hi");
    const allocated = Buffer.alloc(4);
    for (const buf of [fromCall, fromNew, sized, listed, copied, fromStatic, allocated]) {
        assert.strictEquals(buf instanceof Buffer, true);
        assert.strictEquals(buf instanceof Uint8Array, true);
        assert.strictEquals(Buffer.isBuffer(buf), true);
    }
    assert.strictEquals(fromCall.toString("utf8"), "hi");
    assert.strictEquals(fromNew.toString("utf8"), "hi");
    assert.strictEquals(sized.length, 4);
    assert.equals(Array.from(listed), [1, 2, 3]);
    assert.equals(Array.from(copied), [4, 5]);
    assert.strictEquals(allocated instanceof Uint8Array, true);
    class Sub extends Buffer {}
    const sub = new Sub(2);
    assert.strictEquals(sub instanceof Buffer, true);
    assert.strictEquals(sub instanceof Uint8Array, true);
    assert.strictEquals(sub.length, 2);
    assert.strictEquals(typeof Buffer.concat, "function");
    assert.strictEquals(typeof Buffer.allocUnsafe, "function");
    assert.strictEquals(typeof Buffer.byteLength, "function");
    assert.strictEquals(typeof Buffer.isEncoding, "function");
    assert.strictEquals(typeof Buffer.compare, "function");
    const arrayLike = { 0: 65, 1: 66, length: 2 };
    const fromNewLike = new Buffer(arrayLike);
    const fromCallLike = Buffer(arrayLike);
    assert.strictEquals(fromNewLike instanceof Buffer, true);
    assert.strictEquals(fromCallLike instanceof Buffer, true);
    assert.equals(Array.from(fromNewLike), [65, 66]);
    assert.equals(Array.from(fromCallLike), [65, 66]);
    assert.equals(Array.from(new Buffer({ 0: 256, 1: -1, length: 2 })), [0, 255]);
});

async function flushMicrotasks() {
    await Promise.resolve();
    await Promise.resolve();
}

test("paused Readable push(null) delays end until read or resume", async () => {
    const paused = new Readable({ read() {} });
    paused.pause();
    let pausedEnds = 0;
    paused.on("end", () => {
        pausedEnds += 1;
    });
    paused.push(null);
    await flushMicrotasks();
    assert.strictEquals(pausedEnds, 0);
    assert.strictEquals(paused.read(), null);
    await flushMicrotasks();
    assert.strictEquals(pausedEnds, 1);
    paused.resume();
    await flushMicrotasks();
    assert.strictEquals(pausedEnds, 1);

    const resumed = new Readable({ read() {} });
    resumed.pause();
    let resumeEnds = 0;
    resumed.on("end", () => {
        resumeEnds += 1;
    });
    resumed.push(null);
    await flushMicrotasks();
    assert.strictEquals(resumeEnds, 0);
    resumed.resume();
    await flushMicrotasks();
    assert.strictEquals(resumeEnds, 1);
    resumed.read();
    await flushMicrotasks();
    assert.strictEquals(resumeEnds, 1);

    const initial = new Readable({ read() {} });
    let initialEnds = 0;
    initial.on("end", () => {
        initialEnds += 1;
    });
    assert.strictEquals(initial.readableFlowing, null);
    initial.push(null);
    await flushMicrotasks();
    assert.strictEquals(initialEnds, 0);
    initial.read();
    await flushMicrotasks();
    assert.strictEquals(initialEnds, 1);
});

test("paused Duplex allowHalfOpen false push(null) waits to finish", async () => {
    const viaRead = new Duplex({
        allowHalfOpen: false,
        read() {},
        write(_c, _e, cb) {
            cb();
        },
    });
    viaRead.pause();
    let ends = 0;
    let finishes = 0;
    let closes = 0;
    viaRead.on("end", () => {
        ends += 1;
    });
    viaRead.on("finish", () => {
        finishes += 1;
    });
    viaRead.on("close", () => {
        closes += 1;
    });
    viaRead.push(null);
    await flushMicrotasks();
    assert.strictEquals(ends, 0);
    assert.strictEquals(viaRead.destroyed, false);
    assert.strictEquals(viaRead.writableEnded, false);
    assert.strictEquals(viaRead.readableEnded, false);
    viaRead.read();
    await flushMicrotasks();
    assert.strictEquals(ends, 1);
    assert.strictEquals(finishes, 1);
    assert.strictEquals(closes, 1);
    assert.strictEquals(viaRead.destroyed, true);
    assert.strictEquals(viaRead.writableEnded, true);
    assert.strictEquals(viaRead.readableEnded, true);
    viaRead.read();
    viaRead.resume();
    await flushMicrotasks();
    assert.strictEquals(ends, 1);

    const viaResume = new Duplex({
        allowHalfOpen: false,
        read() {},
        write(_c, _e, cb) {
            cb();
        },
    });
    viaResume.pause();
    let resumeEnds = 0;
    let resumeFinishes = 0;
    let resumeCloses = 0;
    viaResume.on("end", () => {
        resumeEnds += 1;
    });
    viaResume.on("finish", () => {
        resumeFinishes += 1;
    });
    viaResume.on("close", () => {
        resumeCloses += 1;
    });
    viaResume.push(null);
    await flushMicrotasks();
    assert.strictEquals(resumeEnds, 0);
    assert.strictEquals(viaResume.destroyed, false);
    viaResume.resume();
    await flushMicrotasks();
    assert.strictEquals(resumeEnds, 1);
    assert.strictEquals(resumeFinishes, 1);
    assert.strictEquals(resumeCloses, 1);
    assert.strictEquals(viaResume.destroyed, true);
    assert.strictEquals(viaResume.writableEnded, true);
    assert.strictEquals(viaResume.readableEnded, true);
    viaResume.read();
    viaResume.resume();
    await flushMicrotasks();
    assert.strictEquals(resumeEnds, 1);

    // flowing === null must not finish before read()/resume() either.
    const initial = new Duplex({
        allowHalfOpen: false,
        read() {},
        write(_c, _e, cb) {
            cb();
        },
    });
    let initialEnds = 0;
    let initialCloses = 0;
    initial.on("end", () => {
        initialEnds += 1;
    });
    initial.on("close", () => {
        initialCloses += 1;
    });
    assert.strictEquals(initial.readableFlowing, null);
    initial.push(null);
    await flushMicrotasks();
    assert.strictEquals(initialEnds, 0);
    assert.strictEquals(initialCloses, 0);
    assert.strictEquals(initial.destroyed, false);
    assert.strictEquals(initial.writableEnded, false);
    assert.strictEquals(initial.readableEnded, false);
    initial.read();
    await flushMicrotasks();
    assert.strictEquals(initialEnds, 1);
    assert.strictEquals(initialCloses, 1);
    assert.strictEquals(initial.destroyed, true);
    initial.read();
    await flushMicrotasks();
    assert.strictEquals(initialEnds, 1);
});

test("empty EOF with a readable listener ends after the listener returns", async () => {
    const readable = new Readable({ read() {} });
    readable.pause();
    let ends = 0;
    let insideEnds = -1;
    readable.on("end", () => {
        ends += 1;
    });
    const sawReadable = new Promise((resolve) => {
        readable.on("readable", () => {
            insideEnds = ends;
            resolve();
        });
    });
    readable.push(null);
    await sawReadable;
    assert.strictEquals(insideEnds, 0);
    assert.strictEquals(ends, 1);
    assert.strictEquals(readable.readableEnded, true);
    await flushMicrotasks();
    assert.strictEquals(readable.destroyed, true);
    readable.read();
    readable.resume();
    await flushMicrotasks();
    assert.strictEquals(ends, 1);

    const duplex = new Duplex({
        allowHalfOpen: false,
        read() {},
        write(_c, _e, cb) {
            cb();
        },
    });
    duplex.pause();
    let duplexEnds = 0;
    let duplexFinishes = 0;
    let duplexCloses = 0;
    let duplexInside = -1;
    duplex.on("end", () => {
        duplexEnds += 1;
    });
    duplex.on("finish", () => {
        duplexFinishes += 1;
    });
    duplex.on("close", () => {
        duplexCloses += 1;
    });
    const sawDuplexReadable = new Promise((resolve) => {
        duplex.on("readable", () => {
            duplexInside = duplexEnds;
            resolve();
        });
    });
    duplex.push(null);
    await sawDuplexReadable;
    assert.strictEquals(duplexInside, 0);
    assert.strictEquals(duplexEnds, 1);
    assert.strictEquals(duplex.readableEnded, true);
    await flushMicrotasks();
    assert.strictEquals(duplexFinishes, 1);
    assert.strictEquals(duplexCloses, 1);
    assert.strictEquals(duplex.destroyed, true);
    assert.strictEquals(duplex.writableEnded, true);
    duplex.read();
    duplex.resume();
    await flushMicrotasks();
    assert.strictEquals(duplexEnds, 1);
});

test("paused net.Socket empty EOF matches readable-listener rule", async () => {
    if (typeof Vael !== "undefined" && Vael.engine === "vael-lite") return;
    const net = await import("node:net");
    const { setTimeout: delay } = await import("node:timers/promises");

    function track(socket) {
        const rec = { ends: 0, finishes: 0, closes: 0 };
        socket.on("end", () => {
            rec.ends += 1;
        });
        socket.on("finish", () => {
            rec.finishes += 1;
        });
        socket.on("close", () => {
            rec.closes += 1;
        });
        return rec;
    }

    function listen(onConnection) {
        return new Promise((resolve, reject) => {
            const server = net.createServer((sock) => {
                onConnection(sock);
            });
            server.on("error", reject);
            server.listen(0, "127.0.0.1", () => resolve(server));
        });
    }

    function serverFinished(server) {
        return new Promise((resolve, reject) => {
            server.on("connection", (sock) => {
                sock.on("error", reject);
                sock.on("finish", () => resolve());
            });
        });
    }

    const deferred = await listen((sock) => {
        sock.end();
    });
    const deferredFinished = serverFinished(deferred);
    try {
        const paused = net.connect({ host: "127.0.0.1", port: deferred.address().port });
        paused.pause();
        const rec = track(paused);
        await new Promise((resolve, reject) => {
            paused.on("connect", resolve);
            paused.on("error", reject);
        });
        await deferredFinished;
        await delay(50);
        assert.strictEquals(rec.ends, 0);
        assert.strictEquals(rec.finishes, 0);
        assert.strictEquals(rec.closes, 0);
        assert.strictEquals(paused.destroyed, false);
        assert.strictEquals(paused.readableEnded, false);
        assert.strictEquals(paused.writableEnded, false);
        assert.strictEquals(paused.read(), null);
        await new Promise((resolve, reject) => {
            paused.on("error", reject);
            paused.on("close", resolve);
        });
        assert.strictEquals(rec.ends, 1);
        assert.strictEquals(rec.finishes, 1);
        assert.strictEquals(rec.closes, 1);
        assert.strictEquals(paused.destroyed, true);
        assert.strictEquals(paused.readableEnded, true);
        assert.strictEquals(paused.writableEnded, true);
        paused.read();
        paused.resume();
        await delay(20);
        assert.strictEquals(rec.ends, 1);
    } finally {
        deferred.close();
    }

    const resumed = await listen((sock) => {
        sock.end();
    });
    const resumedFinished = serverFinished(resumed);
    try {
        const socket = net.connect({ host: "127.0.0.1", port: resumed.address().port });
        socket.pause();
        const rec = track(socket);
        await new Promise((resolve, reject) => {
            socket.on("connect", resolve);
            socket.on("error", reject);
        });
        await resumedFinished;
        await delay(50);
        assert.strictEquals(rec.ends, 0);
        assert.strictEquals(socket.destroyed, false);
        socket.resume();
        await new Promise((resolve, reject) => {
            socket.on("error", reject);
            socket.on("close", resolve);
        });
        assert.strictEquals(rec.ends, 1);
        assert.strictEquals(rec.finishes, 1);
        assert.strictEquals(rec.closes, 1);
        assert.strictEquals(socket.destroyed, true);
        socket.read();
        await delay(20);
        assert.strictEquals(rec.ends, 1);
    } finally {
        resumed.close();
    }

    const withReadable = await listen((sock) => {
        sock.end();
    });
    try {
        const socket = net.connect({ host: "127.0.0.1", port: withReadable.address().port });
        socket.pause();
        const rec = track(socket);
        let insideEnds = -1;
        await new Promise((resolve, reject) => {
            socket.on("error", reject);
            socket.on("readable", () => {
                insideEnds = rec.ends;
                resolve();
            });
        });
        assert.strictEquals(insideEnds, 0);
        assert.strictEquals(rec.ends, 1);
        assert.strictEquals(socket.readableEnded, true);
        if (rec.closes === 0) {
            await new Promise((resolve, reject) => {
                socket.on("error", reject);
                socket.on("close", resolve);
            });
        }
        assert.strictEquals(rec.ends, 1);
        assert.strictEquals(rec.finishes, 1);
        assert.strictEquals(rec.closes, 1);
        assert.strictEquals(socket.destroyed, true);
        assert.strictEquals(socket.readableEnded, true);
        assert.strictEquals(socket.writableEnded, true);
        socket.read();
        socket.resume();
        await delay(20);
        assert.strictEquals(rec.ends, 1);
    } finally {
        withReadable.close();
    }
});

test("node:os userInfo and networkInterfaces", () => {
    assert.strictEquals(os.userInfo, userInfo);
    assert.strictEquals(os.networkInterfaces, networkInterfaces);
    const user = userInfo();
    assert.strictEquals(typeof user.uid, "number");
    assert.strictEquals(typeof user.gid, "number");
    assert.strictEquals(typeof user.username, "string");
    assert.strictEquals(user.username.length > 0, true);
    assert.strictEquals(typeof user.homedir, "string");
    assert.strictEquals(user.homedir.length > 0, true);
    assert.strictEquals(user.shell === null || typeof user.shell === "string", true);
    const buffered = userInfo({ encoding: "buffer" });
    assert.strictEquals(Buffer.isBuffer(buffered.username), true);
    assert.strictEquals(buffered.username.toString("utf8"), user.username);
    const ifaces = networkInterfaces();
    assert.strictEquals(Object.getPrototypeOf(ifaces), Object.prototype);
    const names = Object.keys(ifaces);
    assert.strictEquals(names.length > 0, true);
    const first = ifaces[names[0]][0];
    assert.strictEquals(typeof first.address, "string");
    assert.strictEquals(typeof first.netmask, "string");
    assert.strictEquals(first.family === "IPv4" || first.family === "IPv6", true);
    assert.strictEquals(typeof first.mac, "string");
    assert.strictEquals(typeof first.internal, "boolean");
    // Node treats non-object options as defaults and decodes with any
    // Buffer-supported encoding (NOS-11).
    assert.strictEquals(userInfo("utf8").username, user.username);
    assert.strictEquals(userInfo(null).username, user.username);
    assert.strictEquals(userInfo({ encoding: "latin1" }).username, user.username);
    const userValueErr = assert.throws(() => userInfo({ encoding: "bogus-enc" }), TypeError);
    assert.strictEquals(userValueErr.code, "ERR_UNKNOWN_ENCODING");
});
