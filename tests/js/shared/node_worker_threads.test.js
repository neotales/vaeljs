import test from "vael:test";
import assert from "vael:assert";
import { AsyncLocalStorage } from "node:async_hooks";
import { createLocalMessageChannel } from "../fixtures/local_message_channel.js";
import { execFile } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import process from "node:process";
import { setTimeout as delay } from "node:timers";
import { fileURLToPath, URL } from "node:url";
import workerThreads, {
    BroadcastChannel,
    MessageChannel,
    MessagePort,
    SHARE_ENV,
    Worker,
    getEnvironmentData,
    isInternalThread,
    isMainThread,
    isMarkedAsUntransferable,
    locks,
    markAsUncloneable,
    markAsUntransferable,
    moveMessagePortToContext,
    parentPort,
    postMessageToThread,
    receiveMessageOnPort,
    resourceLimits,
    setEnvironmentData,
    threadId,
    threadName,
    workerData,
} from "node:worker_threads";

test("local MessagePort delivers in the port-creation async context, not the sender's", async () => {
    // Node captures the async context at port creation (NASYNC-03): the
    // receiver must not observe the poster's store.
    const storage = new AsyncLocalStorage();
    let channel;
    storage.run("creator", () => {
        channel = createLocalMessageChannel();
    });
    const { port1, port2 } = channel;
    const seen = [];
    try {
        await new Promise((resolve) => {
            port2.onmessage = (event) => {
                seen.push([event.data, storage.getStore()]);
                if (seen.length === 2) resolve();
            };
            storage.run("first", () => port1.postMessage(1));
            storage.run("second", () => port1.postMessage(2));
        });
        assert.equals(seen, [[1, "creator"], [2, "creator"]]);
    } finally {
        port1.close();
        port2.close();
    }
});

test("local MessagePort reentrant delivery yields to listener microtasks", async () => {
    const { port1, port2 } = createLocalMessageChannel();
    const order = [];
    try {
        await new Promise((resolve) => {
            port2.onmessage = (event) => {
                order.push(event.data);
                if (event.data === "initial") {
                    queueMicrotask(() => order.push("microtask"));
                    port1.postMessage("reentrant");
                } else resolve();
            };
            port1.postMessage("initial");
        });
        assert.equals(order, ["initial", "microtask", "reentrant"]);
    } finally {
        port1.close();
        port2.close();
    }
});

test("local MessagePort synchronous receive preserves reentrant microtask ordering", async () => {
    const { port1, port2, receiveMessageOnPort } = createLocalMessageChannel();
    const order = [];
    try {
        await new Promise((resolve) => {
            port2.onmessage = (event) => {
                order.push(event.data);
                if (event.data === 1) {
                    assert.equals(receiveMessageOnPort(port2), { message: 2 });
                    queueMicrotask(() => order.push("microtask"));
                    port1.postMessage(3);
                } else resolve();
            };
            port1.postMessage(1);
            port1.postMessage(2);
        });
        assert.equals(order, [1, "microtask", 3]);
    } finally {
        port1.close();
        port2.close();
    }
});

const EXPECTED_KEYS = [
    "BroadcastChannel",
    "MessageChannel",
    "MessagePort",
    "SHARE_ENV",
    "Worker",
    "getEnvironmentData",
    "isInternalThread",
    "isMainThread",
    "isMarkedAsUntransferable",
    "locks",
    "markAsUncloneable",
    "markAsUntransferable",
    "moveMessagePortToContext",
    "parentPort",
    "postMessageToThread",
    "receiveMessageOnPort",
    "resourceLimits",
    "setEnvironmentData",
    "threadId",
    "threadName",
    "workerData",
];

function expectCode(fn, code) {
    let caught;
    try {
        fn();
    } catch (error) {
        caught = error;
    }
    assert.ok(caught, `expected throw with code ${code}`);
    assert.strictEquals(caught.code, code, `expected code ${code}, got ${caught && caught.code}`);
    return caught;
}

// Native V8 clone errors carry `ERR_MISSING_TRANSFERABLE_IN_TRANSFER_LIST`
// while the shared Lite path carries `DataCloneError`; both are named
// `DataCloneError`.
function expectDataClone(fn) {
    let caught;
    try {
        fn();
    } catch (error) {
        caught = error;
    }
    assert.ok(caught, "expected a DataCloneError");
    assert.strictEquals(caught.name, "DataCloneError", `expected DataCloneError, got ${caught && caught.name}`);
    return caught;
}

function nextMessage(port) {
    return new Promise((resolve) => {
        port.onmessage = (event) => {
            resolve(event.data);
            // A ref'd listening port would keep the parent event loop alive
            // after the test; close it once its single message has arrived.
            if (typeof port.close === "function") port.close();
        };
    });
}

test("local port preserves invalid dates and own __proto__ data", async () => {
    const { port1, port2 } = new MessageChannel();
    const input = { date: new Date(NaN) };
    Object.defineProperty(input, "__proto__", {
        value: { changed: true }, enumerable: true, writable: true, configurable: true,
    });
    const result = nextMessage(port2);
    port1.postMessage(input);
    const copy = await result;
    assert.ok(Number.isNaN(copy.date.getTime()));
    assert.ok(Object.prototype.hasOwnProperty.call(copy, "__proto__"));
    assert.strictEquals(Object.getPrototypeOf(copy), Object.prototype);
    port1.close();
});

test("worker rejects unknown resource limit keys", () => {
    expectCode(() => new Worker("", { eval: true, resourceLimits: { banana: 1 } }), "ERR_INVALID_ARG_VALUE");
});

// Phase 1B helpers. A worker program installs its `parentPort` listener before
// the parent signals `{ type: "run" }`, so no message is ever emitted before a
// listener exists on either side. `onmessage` is used because both the shared
// and V8-host `parentPort` deliver a `{ data }` event there (Node semantics).
function workerProgram(body) {
    return `"use strict";
import { Worker, getEnvironmentData, parentPort, receiveMessageOnPort, resourceLimits, setEnvironmentData, workerData, isMainThread, threadId, threadName } from "node:worker_threads";
parentPort.onmessage = (event) => {
    const message = event.data;
    if (message && message.type === "run") {
${body}
    }
};
`;
}

function messageInbox(worker) {
    const queued = [];
    const waiters = [];
    worker.on("message", (value) => {
        const waiter = waiters.shift();
        if (waiter === undefined) queued.push(value);
        else waiter(value);
    });
    return {
        next() {
            if (queued.length > 0) return Promise.resolve(queued.shift());
            return new Promise((resolve) => waiters.push(resolve));
        },
    };
}

function eventOnce(emitter, event) {
    return new Promise((resolve) => {
        emitter.once(event, (...args) => resolve(args));
    });
}

// Runs one inline script in a child of the current runtime so worker failures
// that escape the test harness cannot abort the whole suite. The bounded
// timeout turns a stuck child into a test failure instead of a hang.
function runChildScript(source) {
    return new Promise((resolve, reject) => {
        execFile(process.execPath, ["-e", source], { timeout: 15000 }, (error, stdout, stderr) => {
            if (error) {
                reject(new Error(`child script failed: ${error.message} ${String(stderr)}`));
                return;
            }
            resolve(String(stdout));
        });
    });
}

function runChildOutcome(source) {
    return new Promise((resolve) => {
        execFile(process.execPath, ["-e", source], { timeout: 15000 }, (error, stdout, stderr) => {
            const status = error
                ? (typeof error.code === "number" ? error.code : 1)
                : 0;
            resolve({
                status,
                stdout: String(stdout || ""),
                stderr: String(stderr || ""),
            });
        });
    });
}

// Worker tests cross an OS-thread boundary, so they need a wider budget than
// the runner default. Keeping it bounded makes a missing event fail fast instead
// of hanging the suite.
function workerTest(name, fn, options) {
    test(name, fn, { timeout: 20000, ...options });
}

// Mirrors `vaeljs-node-core/src/worker_threads.rs`.
const MAX_WORKER_DEPTH = 4;
const MAX_ACTIVE_WORKERS = 16;

// A self-replicating eval worker. Each level asks the next level to start and
// stops when the constructor reports the nesting-depth cap.
const FORK_BOMB_SOURCE = `import { Worker, parentPort, workerData } from "node:worker_threads";
const depth = workerData.depth;
const source = workerData.source;
let child = null;
let started = false;
parentPort.onmessage = (event) => {
    const message = event.data;
    if (!message) return;
    if (message.type === "stop") {
        if (child !== null) {
            try { child.postMessage({ type: "stop" }); } catch {}
            try { child.terminate(); } catch {}
            child = null;
        }
        parentPort.close();
        return;
    }
    if (message.type !== "start" || started) return;
    started = true;
    try {
        child = new Worker(source, { eval: true, workerData: { depth: depth + 1, source } });
    } catch (error) {
        parentPort.postMessage({ type: "capped", depth, code: error.code, message: String(error.message) });
        parentPort.close();
        return;
    }
    child.on("message", (value) => {
        if (value) parentPort.postMessage(value);
    });
    child.postMessage({ type: "start" });
    parentPort.postMessage({ type: "ready", depth });
};
`;

const IDLE_WORKER_SOURCE = `import { parentPort } from "node:worker_threads";
parentPort.onmessage = () => {};
`;

test("node:worker_threads exposes all 21 Node exports", () => {
    for (const key of EXPECTED_KEYS) {
        assert.ok(key in workerThreads, `missing export ${key}`);
    }
    assert.strictEquals(typeof BroadcastChannel, "function");
    assert.strictEquals(typeof MessageChannel, "function");
    assert.strictEquals(typeof MessagePort, "function");
    assert.strictEquals(typeof Worker, "function");
    assert.strictEquals(typeof getEnvironmentData, "function");
    assert.strictEquals(typeof setEnvironmentData, "function");
    assert.strictEquals(typeof markAsUncloneable, "function");
    assert.strictEquals(typeof markAsUntransferable, "function");
    assert.strictEquals(typeof isMarkedAsUntransferable, "function");
    assert.strictEquals(typeof moveMessagePortToContext, "function");
    assert.strictEquals(typeof postMessageToThread, "function");
    assert.strictEquals(typeof receiveMessageOnPort, "function");
    assert.strictEquals(SHARE_ENV, Symbol.for("nodejs.worker_threads.SHARE_ENV"));
    assert.strictEquals(isMainThread, true);
    assert.strictEquals(isInternalThread, false);
    assert.strictEquals(parentPort, null);
    assert.strictEquals(workerData, null);
    assert.strictEquals(threadId, 0);
    assert.strictEquals(threadName, "");
    assert.strictEquals(typeof resourceLimits, "object");
    assert.strictEquals(typeof locks, "object");
    assert.strictEquals(typeof locks.request, "function");
});

test("MessageChannel delivers structured clones asynchronously and synchronously", async () => {
    const channel = new MessageChannel();
    assert.ok(channel.port1 instanceof MessagePort);
    assert.ok(channel.port2 instanceof MessagePort);

    const pending = nextMessage(channel.port2);
    channel.port1.postMessage({ text: "hello", nested: { list: [1, "two", true] } });
    const received = await pending;
    assert.equals(received, { text: "hello", nested: { list: [1, "two", true] } });

    const syncChannel = new MessageChannel();
    syncChannel.port1.postMessage({ sync: true, n: 7 });
    assert.equals(receiveMessageOnPort(syncChannel.port2), { message: { sync: true, n: 7 } });
    assert.strictEquals(receiveMessageOnPort(syncChannel.port2), undefined);

    assert.strictEquals(syncChannel.port1.ref(), syncChannel.port1);
    assert.strictEquals(syncChannel.port1.hasRef(), true);
    assert.strictEquals(syncChannel.port1.unref(), syncChannel.port1);
    assert.strictEquals(syncChannel.port1.hasRef(), false);
    assert.strictEquals(syncChannel.port1.ref(), syncChannel.port1);
    syncChannel.port1.close();
    expectCode(() => syncChannel.port1.postMessage("closed"), "ERR_CLOSED_MESSAGE_PORT");
});

test("MessagePort transfers preserve identity and detach the source", async () => {
    const outer = new MessageChannel();
    const inner = new MessageChannel();
    const pending = nextMessage(outer.port2);

    outer.port1.postMessage(inner.port2, [inner.port2]);
    const transferred = await pending;
    assert.ok(transferred instanceof MessagePort);
    assert.ok(transferred !== inner.port2);

    const detached = expectCode(() => inner.port2.postMessage("too late"), "DataCloneError");
    assert.strictEquals(detached.name, "DataCloneError");

    inner.port1.postMessage("roundtrip");
    assert.equals(receiveMessageOnPort(transferred), { message: "roundtrip" });
});

test("ArrayBuffer transfer detaches the source and preserves bytes", async () => {
    const buffer = new ArrayBuffer(8);
    new Uint8Array(buffer).set([1, 2, 3, 4, 5, 6, 7, 8]);
    const channel = new MessageChannel();
    const pending = nextMessage(channel.port2);

    channel.port1.postMessage(buffer, [buffer]);
    const received = await pending;
    assert.ok(received instanceof ArrayBuffer);
    assert.strictEquals(buffer.byteLength, 0);
    assert.equals(Array.from(new Uint8Array(received)), [1, 2, 3, 4, 5, 6, 7, 8]);

    const viewBuffer = new ArrayBuffer(4);
    const view = new Uint8Array(viewBuffer);
    view[0] = 42;
    const viewChannel = new MessageChannel();
    const viewPending = nextMessage(viewChannel.port2);
    viewChannel.port1.postMessage(view, [viewBuffer]);
    const receivedView = await viewPending;
    assert.ok(receivedView instanceof Uint8Array);
    assert.strictEquals(viewBuffer.byteLength, 0);
    assert.strictEquals(receivedView[0], 42);
    assert.strictEquals(receivedView.length, 4);
});

test("markAsUncloneable rejects structured clones with DataCloneError", () => {
    const value = { secret: true };
    markAsUncloneable(value);
    const channel = new MessageChannel();
    const error = expectCode(() => channel.port1.postMessage({ value }), "DataCloneError");
    assert.strictEquals(error.name, "DataCloneError");
});

test("markAsUntransferable and isMarkedAsUntransferable gate transfer lists", () => {
    const buffer = new ArrayBuffer(4);
    assert.strictEquals(isMarkedAsUntransferable(buffer), false);
    markAsUntransferable(buffer);
    assert.strictEquals(isMarkedAsUntransferable(buffer), true);

    const channel = new MessageChannel();
    const error = expectCode(() => channel.port1.postMessage(buffer, [buffer]), "DataCloneError");
    assert.strictEquals(error.name, "DataCloneError");
    assert.strictEquals(buffer.byteLength, 4);
});

test("BroadcastChannel delivers to other subscribers in the isolate", async () => {
    const name = "vael-w2-worker-threads-test";
    const first = new BroadcastChannel(name);
    const second = new BroadcastChannel(name);
    assert.strictEquals(first.name, name);
    assert.strictEquals(first.ref(), first);
    assert.strictEquals(first.unref(), first);

    const pending = nextMessage(second);
    first.postMessage({ broadcast: true });
    assert.equals(await pending, { broadcast: true });

    second.close();
    first.close();
});

test("environment data is cloned per get and cleared with undefined", () => {
    setEnvironmentData("w2-key", { n: 1, list: [1, 2] });
    const first = getEnvironmentData("w2-key");
    assert.equals(first, { n: 1, list: [1, 2] });
    first.n = 9;
    assert.equals(getEnvironmentData("w2-key"), { n: 1, list: [1, 2] });
    assert.strictEquals(getEnvironmentData("missing-key"), undefined);

    setEnvironmentData("w2-key", undefined);
    assert.strictEquals(getEnvironmentData("w2-key"), undefined);
});

test("thread/lock entrypoints fail closed with ERR_NOT_IMPLEMENTED", () => {
    expectCode(() => moveMessagePortToContext(new MessageChannel().port1, {}), "ERR_NOT_IMPLEMENTED");
    expectCode(() => postMessageToThread(1, { hello: "thread" }), "ERR_NOT_IMPLEMENTED");
    expectCode(() => locks.request("resource"), "ERR_NOT_IMPLEMENTED");
});

test("Worker validates its entrypoint and options", () => {
    expectCode(() => new Worker(), "ERR_INVALID_ARG_TYPE");
    expectCode(() => new Worker(42), "ERR_INVALID_ARG_TYPE");
    expectCode(() => new Worker("./worker.js", null), "ERR_INVALID_ARG_TYPE");
    expectCode(() => new Worker("./worker.js", { env: SHARE_ENV }), "ERR_NOT_IMPLEMENTED");
});

test("MessagePort queue fails closed at the 1024-message bound", () => {
    const channel = new MessageChannel();
    for (let i = 0; i < 1024; i += 1) channel.port1.postMessage(i);
    const err = expectCode(() => channel.port1.postMessage(1024), "ERR_WORKER_MESSAGE_QUEUE_FULL");
    assert.strictEquals(err.code, "ERR_WORKER_MESSAGE_QUEUE_FULL");
    const buffer = new ArrayBuffer(8);
    expectCode(() => channel.port1.postMessage(buffer, [buffer]), "ERR_WORKER_MESSAGE_QUEUE_FULL");
    assert.strictEquals(buffer.byteLength, 8);
    assert.strictEquals(receiveMessageOnPort(channel.port2).message, 0);
    channel.port1.close();
});

// ---------------------------------------------------------------------------
// Phase 1B behavior: the requested Worker scenarios. A worker is a separate OS
// thread with its own runtime; the parent and worker exchange structured clones
// over `parentPort`, and shutdown is observable through `exit`.
// SHARE_ENV sharing remains out of scope and must reject, as asserted above.
// ---------------------------------------------------------------------------

function startWorker(body, options, startMessage, transferList) {
    const worker = new Worker(workerProgram(body), { eval: true, ...options });
    const inbox = messageInbox(worker);
    const exited = eventOnce(worker, "exit");
    worker.postMessage(startMessage || { type: "run" }, transferList);
    return { worker, inbox, exited };
}

workerTest("worker environments are private snapshots across generations", async () => {
    const key = "VAELJS_WORKER_ENV_ISOLATION_TEST";
    const deleted = "VAELJS_WORKER_ENV_DELETED_TEST";
    const oldKey = process.env[key];
    const oldDeleted = process.env[deleted];
    try {
        process.env[key] = "parent";
        process.env[deleted] = "removed";
        delete process.env[deleted];
        const empty = startWorker(`
            import("node:process").then(({ default: p }) => {
                parentPort.postMessage({ value: p.env[workerData.key], has: workerData.key in p.env, keys: Object.keys(p.env).includes(workerData.key) });
                parentPort.close();
            });
        `, { env: {}, workerData: { key } });
        const emptyResult = await empty.inbox.next();
        assert.strictEquals(emptyResult.value, undefined);
        assert.strictEquals(emptyResult.has, false);
        assert.strictEquals(emptyResult.keys, false);
        await empty.exited;

        const explicit = startWorker(`
            import("node:process").then(({ default: p }) => {
                const initial = p.env[workerData.key];
                const odd = p.env["odd=key"];
                delete p.env[workerData.key];
                p.env.local = "set";
                parentPort.postMessage({ initial, odd, removed: workerData.key in p.env, local: p.env.local });
                parentPort.close();
            });
        `, { env: { [key]: "explicit", "odd=key": "odd" }, workerData: { key } });
        const explicitResult = await explicit.inbox.next();
        assert.strictEquals(explicitResult.initial, "explicit");
        assert.strictEquals(explicitResult.odd, "odd");
        assert.strictEquals(explicitResult.removed, false);
        assert.strictEquals(explicitResult.local, "set");
        await explicit.exited;

        const nestedSource = `import process from "node:process";
import { parentPort, workerData } from "node:worker_threads";
parentPort.postMessage({ value: process.env[workerData.key], deleted: workerData.deleted in process.env });
parentPort.close();`;
        const parent = startWorker(`
            import("node:process").then(({ default: p }) => {
                const before = p.env[workerData.key];
                const wasDeleted = workerData.deleted in p.env;
                p.env[workerData.key] = "child";
                delete p.env[workerData.deleted];
                const nested = new Worker(workerData.source, { eval: true, workerData });
                nested.on("message", (result) => {
                    parentPort.postMessage({ before, wasDeleted, nested: result });
                    parentPort.close();
                });
            });
        `, { workerData: { key, deleted, source: nestedSource } });
        const result = await parent.inbox.next();
        assert.strictEquals(result.before, "parent");
        assert.strictEquals(result.wasDeleted, false);
        assert.strictEquals(result.nested.value, "child");
        assert.strictEquals(result.nested.deleted, false);
        assert.strictEquals(process.env[key], "parent");
        await parent.exited;
    } finally {
        if (oldKey === undefined) delete process.env[key]; else process.env[key] = oldKey;
        if (oldDeleted === undefined) delete process.env[deleted]; else process.env[deleted] = oldDeleted;
    }
});

workerTest("worker process.env can update and delete non-OS keys with nested inheritance", async () => {
    const nestedSource = `import process from "node:process";
import { parentPort } from "node:worker_threads";
const inherited = process.env["odd=key"];
const inheritedDeleted = process.env["odd=deleted"];
delete process.env["odd=key"];
parentPort.postMessage({
    inherited,
    inheritedDeleted,
    afterDelete: process.env["odd=key"],
    hasAfterDelete: "odd=key" in process.env,
    keys: Object.keys(process.env),
});
parentPort.close();`;
    const parentSource = `import process from "node:process";
import { Worker, parentPort } from "node:worker_threads";
const initial = process.env["odd=key"];
const initialDeleted = process.env["odd=deleted"];
process.env["odd=key"] = "updated";
const updated = process.env["odd=key"];
const hasUpdated = "odd=key" in process.env;
const keysAfterUpdate = Object.keys(process.env);
delete process.env["odd=deleted"];
const afterDeleted = process.env["odd=deleted"];
const hasDeleted = "odd=deleted" in process.env;
const nested = new Worker(${JSON.stringify(nestedSource)}, { eval: true });
nested.on("message", (result) => {
    parentPort.postMessage({
        initial,
        initialDeleted,
        updated,
        hasUpdated,
        keysAfterUpdate,
        afterDeleted,
        hasDeleted,
        nested: result,
        afterNested: process.env["odd=key"],
    });
    parentPort.close();
});
`;
    const worker = new Worker(parentSource, {
        eval: true,
        env: { "odd=key": "odd", "odd=deleted": "delete-me" },
    });
    const inbox = messageInbox(worker);
    try {
        const result = await inbox.next();
        assert.strictEquals(result.initial, "odd");
        assert.strictEquals(result.initialDeleted, "delete-me");
        assert.strictEquals(result.updated, "updated");
        assert.strictEquals(result.hasUpdated, true);
        assert.ok(result.keysAfterUpdate.includes("odd=key"));
        assert.strictEquals(result.afterDeleted, undefined);
        assert.strictEquals(result.hasDeleted, false);
        assert.strictEquals(result.nested.inherited, "updated");
        assert.strictEquals(result.nested.inheritedDeleted, undefined);
        assert.strictEquals(result.nested.afterDelete, undefined);
        assert.strictEquals(result.nested.hasAfterDelete, false);
        assert.ok(!result.nested.keys.includes("odd=key"));
        assert.strictEquals(result.afterNested, "updated");
    } finally {
        await worker.terminate();
    }
});

workerTest("worker with non-OS process.env key spawns implicit-env children and rejects explicit invalid env", async () => {
    const childSource = `import process from "node:process";
process.stdout.write(JSON.stringify({
    hasOdd: Object.prototype.hasOwnProperty.call(process.env, "odd=key"),
    value: process.env["odd=key"] ?? null,
}));`;
    const workerSource = `import process from "node:process";
import { spawnSync } from "node:child_process";
import { parentPort } from "node:worker_threads";
const implicit = spawnSync(process.execPath, ["-e", ${JSON.stringify(childSource)}], { encoding: "utf8" });
let explicitRejected = false;
let explicitMessage = "";
try {
    spawnSync(process.execPath, ["-e", "0"], { env: { "bad=key": "x" }, encoding: "utf8" });
} catch (error) {
    explicitRejected = true;
    explicitMessage = String(error && error.message ? error.message : error);
}
parentPort.postMessage({
    odd: process.env["odd=key"],
    implicitStatus: implicit.status,
    implicitStdout: implicit.stdout,
    implicitError: implicit.error ? String(implicit.error.message) : null,
    explicitRejected,
    explicitMessage,
});
parentPort.close();`;
    const worker = new Worker(workerSource, { eval: true, env: { "odd=key": "odd" } });
    const inbox = messageInbox(worker);
    try {
        const result = await inbox.next();
        assert.strictEquals(result.odd, "odd");
        assert.strictEquals(result.implicitStatus, 0, `implicit child failed: ${result.implicitError} ${result.implicitStdout}`);
        assert.strictEquals(result.implicitError, null);
        assert.equals(JSON.parse(result.implicitStdout), { hasOdd: false, value: null });
        assert.strictEquals(result.explicitRejected, true, `explicit invalid env was accepted: ${result.explicitMessage}`);
    } finally {
        await worker.terminate();
    }
});

test("process.env rejects over-limit assignments with RangeError", () => {
    const key = "VAELJS_PROCESS_ENV_OVER_LIMIT";
    const previous = process.env[key];
    try {
        process.env[key] = "old";
        let caught = null;
        try {
            process.env[key] = "x".repeat(1024 * 1024 + 1);
        } catch (error) {
            caught = error;
        }
        assert.ok(caught, "over-limit process.env assignment must throw");
        assert.strictEquals(caught.name, "RangeError");
        assert.strictEquals(caught.code, "ERR_OUT_OF_RANGE");
        assert.strictEquals(process.env[key], "old");
    } finally {
        if (previous === undefined) delete process.env[key];
        else process.env[key] = previous;
    }
});

test("worker rejects over-limit env snapshots with RangeError", () => {
    const huge = "x".repeat(23 * 1024 * 1024);
    let caught = null;
    try {
        new Worker("./worker.js", { env: { VAELJS_WORKER_ENV_TOO_LARGE: huge } });
    } catch (error) {
        caught = error;
    }
    assert.ok(caught, "over-limit worker environment must throw");
    assert.ok(caught instanceof RangeError, "expected RangeError instance");
    assert.strictEquals(caught.name, "RangeError");
    assert.strictEquals(caught.code, "ERR_OUT_OF_RANGE");
});

workerTest("worker async spawn uses filtered implicit env and rejects explicit invalid env", async () => {
    const childSource = `import process from "node:process";
process.stdout.write(JSON.stringify({
    hasOdd: Object.prototype.hasOwnProperty.call(process.env, "odd=key"),
    value: process.env["odd=key"] ?? null,
}));`;
    const workerSource = `import process from "node:process";
import { spawn } from "node:child_process";
import { parentPort } from "node:worker_threads";
const childSource = ${JSON.stringify(childSource)};
function runImplicit() {
    return new Promise((resolve) => {
        let settled = false;
        const finish = (result) => {
            if (settled) return;
            settled = true;
            resolve(result);
        };
        const child = spawn(process.execPath, ["-e", childSource], { stdio: ["ignore", "pipe", "pipe"] });
        let stdout = "";
        let stderr = "";
        child.stdout.on("data", (chunk) => { stdout += chunk.toString(); });
        child.stderr.on("data", (chunk) => { stderr += chunk.toString(); });
        child.on("error", (error) => finish({
            status: null,
            stdout,
            stderr,
            error: String(error && error.message ? error.message : error),
        }));
        child.on("close", (code) => finish({ status: code, stdout, stderr, error: null }));
    });
}
function runExplicit() {
    return new Promise((resolve) => {
        let settled = false;
        const finish = (result) => {
            if (settled) return;
            settled = true;
            resolve(result);
        };
        let child;
        try {
            child = spawn(process.execPath, ["-e", "0"], {
                env: { "bad=key": "x" },
                stdio: ["ignore", "pipe", "pipe"],
            });
        } catch (error) {
            finish({
                rejected: true,
                source: "throw",
                code: error && error.code,
                message: String(error && error.message ? error.message : error),
            });
            return;
        }
        child.on("error", (error) => finish({
            rejected: true,
            source: "error",
            code: error && error.code,
            message: String(error && error.message ? error.message : error),
        }));
        child.on("spawn", () => finish({ rejected: false, source: "spawn" }));
        child.on("close", (code) => finish({ rejected: false, source: "close", code }));
    });
}
const implicit = await runImplicit();
const explicit = await runExplicit();
parentPort.postMessage({ odd: process.env["odd=key"], implicit, explicit });
parentPort.close();`;
    const worker = new Worker(workerSource, { eval: true, env: { "odd=key": "odd" } });
    const inbox = messageInbox(worker);
    try {
        const result = await inbox.next();
        assert.strictEquals(result.odd, "odd");
        assert.strictEquals(result.implicit.error, null, `implicit child failed: ${result.implicit.error} ${result.implicit.stderr}`);
        assert.strictEquals(result.implicit.status, 0, `implicit child exited ${result.implicit.status}: ${result.implicit.stderr}`);
        assert.equals(JSON.parse(result.implicit.stdout), { hasOdd: false, value: null });
        assert.strictEquals(result.explicit.rejected, true, `explicit invalid env was accepted: ${result.explicit.message || result.explicit.source}`);
        assert.ok(
            /environment/i.test(String(result.explicit.message || "")),
            `unexpected explicit invalid env error: ${result.explicit.message}`,
        );
    } finally {
        await worker.terminate();
    }
});

workerTest("worker vael:os/env is isolated from the subprocess OS environment", async () => {
    const childSource = `
        import { Worker } from "node:worker_threads";
        import process from "node:process";
        const source = \`
            import process from "node:process";
            import * as env from "vael:os/env";
            import { parentPort } from "node:worker_threads";
            const result = {
                processSentinel: process.env.VAEL_OS_HOST_SENTINEL,
                envSentinel: env.get("VAEL_OS_HOST_SENTINEL"),
                envHasSentinel: Object.hasOwn(env.toObject(), "VAEL_OS_HOST_SENTINEL"),
            };
            env.set("W_KEY", "1");
            result.processWorkerKey = process.env.W_KEY;
            parentPort.postMessage(result);
        \`;
        const worker = new Worker(source, { eval: true, env: {} });
        const value = await new Promise((resolve, reject) => {
            worker.once("message", resolve);
            worker.once("error", reject);
        });
        await new Promise((resolve) => worker.once("exit", resolve));
        if (value.processSentinel !== undefined || value.envSentinel !== undefined
            || value.envHasSentinel !== false || value.processWorkerKey !== "1"
            || process.env.W_KEY !== undefined) {
            throw new Error("worker environment isolation failed: " + JSON.stringify(value));
        }
        console.log("isolated");
    `;
    const result = await new Promise((resolve, reject) => {
        execFile(
            process.execPath,
            ["-e", childSource],
            {
                timeout: 20000,
                env: { ...process.env, VAEL_OS_HOST_SENTINEL: "host-secret-99" },
            },
            (error, stdout, stderr) => {
                if (error) {
                    reject(new Error(`OS-env worker subprocess failed: ${error.message} ${String(stderr)}`));
                    return;
                }
                resolve(String(stdout).trim());
            },
        );
    });
    assert.strictEquals(result, "isolated");
});

workerTest("a Worker with eval and workerData emits online, message, and exit 0", async () => {
    const worker = new Worker(
        workerProgram(`parentPort.postMessage({ isMainThread, threadId, workerData });
        parentPort.close();`),
        { eval: true, workerData: { label: "payload", list: [1, 2] } },
    );
    try {
        const online = eventOnce(worker, "online");
        const message = eventOnce(worker, "message");
        const exited = eventOnce(worker, "exit");
        worker.postMessage({ type: "run" });
        await online;
        const [payload] = await message;
        assert.strictEquals(payload.isMainThread, false);
        assert.ok(payload.threadId > 0, "worker threadId must be non-zero");
        assert.equals(payload.workerData, { label: "payload", list: [1, 2] });
        assert.strictEquals((await exited)[0], 0);
    } finally {
        await worker.terminate();
    }
});

workerTest("isMainThread is false inside a Worker", async () => {
    const run = startWorker("parentPort.postMessage({ isMainThread });");
    try {
        assert.strictEquals((await run.inbox.next()).isMainThread, false);
    } finally {
        await run.worker.terminate();
    }
});

workerTest("threadId is non-zero inside a Worker", async () => {
    const run = startWorker("parentPort.postMessage({ threadId });");
    try {
        assert.ok((await run.inbox.next()).threadId > 0, "worker threadId must be non-zero");
    } finally {
        await run.worker.terminate();
    }
});

workerTest("threadName reflects the name option", async () => {
    const run = startWorker("parentPort.postMessage({ threadName });", { name: "vael-w2-worker" });
    try {
        assert.strictEquals((await run.inbox.next()).threadName, "vael-w2-worker");
    } finally {
        await run.worker.terminate();
    }
});

workerTest("workerData is delivered to the Worker", async () => {
    const run = startWorker("parentPort.postMessage({ workerData });", {
        workerData: { label: "payload", list: [1, 2] },
    });
    try {
        assert.equals((await run.inbox.next()).workerData, { label: "payload", list: [1, 2] });
    } finally {
        await run.worker.terminate();
    }
});

workerTest("workerData arrives as a clone and worker mutations stay worker-local", async () => {
    const payload = { list: ["parent"], nested: { seen: 1 } };
    const run = startWorker(
        `workerData.list.push("worker");
        workerData.nested.seen = 2;
        parentPort.postMessage(workerData);`,
        { workerData: payload },
    );
    try {
        assert.equals(await run.inbox.next(), { list: ["parent", "worker"], nested: { seen: 2 } });
        assert.equals(payload, { list: ["parent"], nested: { seen: 1 } });
    } finally {
        await run.worker.terminate();
    }
});

workerTest("parent messages reach the Worker's parentPort", async () => {
    const run = startWorker("parentPort.postMessage({ received: message.payload });", {}, {
        type: "run",
        payload: { n: 7 },
    });
    try {
        assert.equals(await run.inbox.next(), { received: { n: 7 } });
    } finally {
        await run.worker.terminate();
    }
});

workerTest("Worker messages reach the parent", async () => {
    const run = startWorker('parentPort.postMessage({ from: "worker", n: 7 });');
    try {
        assert.equals(await run.inbox.next(), { from: "worker", n: 7 });
    } finally {
        await run.worker.terminate();
    }
});

workerTest("terminate resolves and emits exit", async () => {
    const run = startWorker("parentPort.postMessage({ running: true });");
    try {
        assert.equals(await run.inbox.next(), { running: true });
        assert.strictEquals(typeof (await run.worker.terminate()), "number");
        assert.strictEquals(typeof (await run.exited)[0], "number");
    } finally {
        await run.worker.terminate();
    }
});

workerTest("terminate during online emits exit once without later lifecycle events", async () => {
    const worker = new Worker("setTimeout(() => {}, 60000);", { eval: true });
    const events = [];
    let termination;
    worker.on("online", () => {
        events.push("online");
        termination = worker.terminate();
    });
    worker.on("error", () => events.push("error"));
    worker.on("exit", () => events.push("exit"));
    try {
        await eventOnce(worker, "online");
        await termination;
        await new Promise((resolve) => delay(resolve, 20));
        assert.equals(events, ["online", "exit"]);
    } finally {
        await worker.terminate();
    }
});

workerTest("a Worker that finishes normally exits with code 0", async () => {
    const run = startWorker(`parentPort.postMessage({ done: true });
        parentPort.close();`);
    try {
        assert.equals(await run.inbox.next(), { done: true });
        assert.strictEquals((await run.exited)[0], 0);
    } finally {
        await run.worker.terminate();
    }
});

workerTest("an uncaught Worker error emits error and a non-zero exit", async () => {
    const workerSource = `import { parentPort } from "node:worker_threads";
parentPort.postMessage("before-throw");
throw new Error("worker-boom");
`;
    const stdout = await runChildScript(`import { Worker } from "node:worker_threads";
const worker = new Worker(${JSON.stringify(workerSource)}, { eval: true });
worker.on("error", (error) => console.log("EVENT_ERROR " + error.message));
worker.on("exit", (code) => console.log("EVENT_EXIT " + code));
`);
    assert.ok(
        /EVENT_ERROR [^\n]*worker-boom/.test(String(stdout)),
        `missing error event: ${stdout}`,
    );
    const exit = /EVENT_EXIT (-?\d+)/.exec(String(stdout));
    assert.ok(exit !== null, `missing exit event: ${stdout}`);
    assert.ok(Number(exit[1]) !== 0, `worker must exit non-zero, got ${exit[1]}`);
});

// ---------------------------------------------------------------------------
// Additional requested Phase 1B scenarios: missing entrypoints, ArrayBuffer
// transfer, interruptible busy loops, environment data, permission clamping,
// and unref exit.
// ---------------------------------------------------------------------------

workerTest("a Worker runs a file path and a file URL", async () => {
    const fixtureUrl = new URL("./fixtures/worker_threads/file-worker.mjs", import.meta.url);
    for (const entry of [fileURLToPath(fixtureUrl), fixtureUrl]) {
        const worker = new Worker(entry);
        try {
            const message = eventOnce(worker, "message");
            const exited = eventOnce(worker, "exit");
            worker.postMessage({ type: "run" });
            const [payload] = await message;
            assert.ok(String(payload.ran).startsWith("file:"), `unexpected file worker url: ${payload.ran}`);
            assert.strictEquals((await exited)[0], 0);
        } finally {
            await worker.terminate();
        }
    }
});

workerTest("ArrayBuffer transfer detaches the source and preserves every byte across threads", async () => {
    const bytes = [1, 2, 3, 4, 5, 6, 7, 8];
    const buffer = new ArrayBuffer(bytes.length);
    new Uint8Array(buffer).set(bytes);
    const run = startWorker(
        `parentPort.postMessage({ byteLength: message.buffer.byteLength, bytes: Array.from(new Uint8Array(message.buffer)) });`,
        {},
        { type: "run", buffer },
        [buffer],
    );
    try {
        assert.equals(await run.inbox.next(), { byteLength: bytes.length, bytes });
        assert.strictEquals(buffer.byteLength, 0, "the transferred buffer must be detached");
    } finally {
        await run.worker.terminate();
    }
});

workerTest("terminate interrupts a busy loop in under two seconds", async () => {
    const run = startWorker(`parentPort.postMessage({ phase: "started" });
        parentPort.postMessage({ phase: "looping" });
        while (true) {}`);
    try {
        assert.equals(await run.inbox.next(), { phase: "started" });
        assert.equals(await run.inbox.next(), { phase: "looping" });
        const started = Date.now();
        assert.strictEquals(typeof (await run.worker.terminate()), "number");
        const elapsed = Date.now() - started;
        assert.ok(elapsed < 2000, `terminate took ${elapsed}ms; expected under 2000ms`);
        assert.strictEquals(typeof (await run.exited)[0], "number");
    } finally {
        await run.worker.terminate();
    }
});

workerTest("environment data set before spawn is visible inside the Worker", async () => {
    const key = "VAELJS_WORKER_ENV_DATA";
    setEnvironmentData(key, { n: 1, list: [1, 2] });
    const run = startWorker(
        `parentPort.postMessage({ inherited: getEnvironmentData(${JSON.stringify(key)}) });`,
    );
    try {
        assert.equals(await run.inbox.next(), { inherited: { n: 1, list: [1, 2] } });
    } finally {
        setEnvironmentData(key, undefined);
        await run.worker.terminate();
    }
});

workerTest("a Worker cannot widen entrypoint transport permissions", async () => {
    // The parent's capability policy is clamped off for remote and npm entries.
    expectCode(() => new Worker("https://example.test/worker.mjs"), "ERR_ACCESS_DENIED");
    expectCode(() => new Worker("npm:left-pad"), "ERR_ACCESS_DENIED");

    // A worker inherits that clamp: it cannot spawn a remote or npm worker.
    // A runtime that cannot nest at all still fails closed rather than allowing.
    const run = startWorker(`const codes = [];
        for (const specifier of ["https://example.test/worker.mjs", "npm:left-pad"]) {
            try {
                new Worker(specifier);
                codes.push("allowed");
            } catch (error) {
                codes.push(error.code);
            }
        }
        parentPort.postMessage({ codes });`);
    try {
        const { codes } = await run.inbox.next();
        assert.strictEquals(codes.length, 2);
        for (const code of codes) {
            assert.ok(
                code === "ERR_ACCESS_DENIED" || code === "ERR_NOT_IMPLEMENTED",
                `a worker escaped transport clamping with ${code}`,
            );
        }
    } finally {
        await run.worker.terminate();
    }
});

workerTest("worker nesting depth is capped and fails closed", async () => {
    const worker = new Worker(FORK_BOMB_SOURCE, {
        eval: true,
        workerData: { depth: 1, source: FORK_BOMB_SOURCE },
    });
    try {
        const capped = new Promise((resolve, reject) => {
            worker.on("message", (value) => {
                if (value && value.type === "capped") resolve(value);
            });
            worker.on("error", reject);
            worker.on("exit", (code) => {
                reject(new Error(`worker exited ${code} without reporting the depth cap`));
            });
        });
        worker.postMessage({ type: "start" });
        const result = await capped;
        assert.strictEquals(result.depth, MAX_WORKER_DEPTH);
        assert.ok(
            /depth limit/i.test(String(result.message)),
            `unexpected depth-cap error: ${result.message}`,
        );
    } finally {
        try {
            worker.postMessage({ type: "stop" });
        } catch {
            // The worker may already have closed its port.
        }
        await worker.terminate();
    }
}, { timeout: 20000 });

workerTest("worker active cap is enforced and permits are reused", async () => {
    const workers = [];
    try {
        let lastError = null;
        for (let index = 0; index < MAX_ACTIVE_WORKERS; index += 1) {
            let worker = null;
            for (let attempt = 0; attempt < 50 && worker === null; attempt += 1) {
                try {
                    worker = new Worker(IDLE_WORKER_SOURCE, { eval: true });
                } catch (error) {
                    lastError = error;
                    await new Promise((resolve) => delay(resolve, 10));
                }
            }
            assert.ok(
                worker,
                `spawn ${index + 1} failed before the active cap: ${lastError && lastError.message}`,
            );
            workers.push(worker);
        }
        let rejected = null;
        try {
            const extra = new Worker(IDLE_WORKER_SOURCE, { eval: true });
            workers.push(extra);
        } catch (error) {
            rejected = error;
        }
        assert.ok(rejected, `worker ${MAX_ACTIVE_WORKERS + 1} must be rejected`);
        assert.ok(
            rejected.code === "ERR_WORKER_INIT_FAILED" || rejected.code === "ERR_WORKER_SPAWN",
            `unexpected active-cap code: ${rejected.code}`,
        );
        assert.ok(
            /active-worker|worker (thread )?limit/i.test(String(rejected.message)),
            `unexpected active-cap error: ${rejected.message}`,
        );

        const exited = eventOnce(workers[0], "exit");
        await workers[0].terminate();
        await exited;
        workers.shift();

        const replacement = new Worker(IDLE_WORKER_SOURCE, { eval: true });
        workers.push(replacement);
        assert.ok(replacement, "a freed permit must be reusable");
    } finally {
        for (const worker of workers) await worker.terminate();
    }
}, { timeout: 120000 });

workerTest("an unref'd Worker does not keep the parent process alive", async () => {
    await runChildScript(`import { Worker } from "node:worker_threads";
const worker = new Worker("while (true) {}", { eval: true });
worker.unref();
`);
});

workerTest("process.chdir() is rejected inside a Worker", async () => {
    const run = startWorker(`
        import("node:process").then(({ default: p }) => {
            let code = null;
            let message = "";
            try { p.chdir("/"); } catch (error) { code = error.code; message = String(error.message); }
            parentPort.postMessage({ code, message });
            parentPort.close();
        });
    `);
    try {
        const result = await run.inbox.next();
        assert.strictEquals(result.code, "ERR_WORKER_UNSUPPORTED_OPERATION");
        assert.ok(/chdir/i.test(result.message), `unexpected chdir error: ${result.message}`);
    } finally {
        await run.worker.terminate();
    }
});

workerTest("resource limits are inherited, clamped, and reported as applied", async () => {
    const nestedSource = `import { Worker, parentPort, resourceLimits } from "node:worker_threads";
const nested = new Worker(
    "import { parentPort } from 'node:worker_threads'; parentPort.postMessage('nested');",
    { eval: true, resourceLimits: { maxOldGenerationSizeMb: 256 } },
);
const reported = nested.resourceLimits.maxOldGenerationSizeMb;
nested.terminate();
parentPort.postMessage({ own: resourceLimits.maxOldGenerationSizeMb, nested: reported });
parentPort.close();`;
    const worker = new Worker(
        workerProgram(`const nested = new Worker(${JSON.stringify(nestedSource)}, { eval: true });
        nested.on("message", (value) => {
            parentPort.postMessage(value);
            parentPort.close();
        });`),
        { eval: true, resourceLimits: { maxOldGenerationSizeMb: 128 } },
    );
    const inbox = messageInbox(worker);
    try {
        assert.strictEquals(worker.resourceLimits.maxOldGenerationSizeMb, 128);
        worker.postMessage({ type: "run" });
        const result = await inbox.next();
        assert.strictEquals(result.own, 128, "the nested worker must inherit the parent cap");
        assert.strictEquals(result.nested, 128, "a grandchild request is clamped to the inherited cap");
    } finally {
        await worker.terminate();
    }

    const worker2 = new Worker(workerProgram(`parentPort.postMessage({ own: resourceLimits, limit: resourceLimits.maxOldGenerationSizeMb });`), {
        eval: true,
        resourceLimits: { maxOldGenerationSizeMb: 128 },
    });
    const inbox2 = messageInbox(worker2);
    try {
        worker2.postMessage({ type: "run" });
        const result = await inbox2.next();
        assert.strictEquals(result.limit, 128, "the worker must report its effective inherited cap");
        assert.strictEquals(result.own.maxOldGenerationSizeMb, 128);
    } finally {
        await worker2.terminate();
    }

    expectCode(
        () => new Worker("void 0;", { eval: true, resourceLimits: { stackSizeMb: 1 } }),
        "ERR_NOT_IMPLEMENTED",
    );
    expectCode(
        () => new Worker("void 0;", { eval: true, resourceLimits: { maxOldGenerationSizeMb: -1 } }),
        "ERR_INVALID_ARG_VALUE",
    );
});

workerTest("a rejected transfer list is atomic and delivers nothing", async () => {
    const channel = new MessageChannel();
    const buffer = new ArrayBuffer(4);
    new Uint8Array(buffer).set([1, 2, 3, 4]);
    const error = expectCode(() => channel.port1.postMessage("bad", [buffer, {}]), "DataCloneError");
    assert.strictEquals(error.name, "DataCloneError");
    assert.strictEquals(buffer.byteLength, 4, "the valid buffer must not be detached");
    assert.strictEquals(receiveMessageOnPort(channel.port2), undefined, "no message may be delivered");
});

workerTest("markAsUncloneable and markAsUntransferable gate cross-thread spawn", () => {
    const marked = { secret: true };
    markAsUncloneable(marked);
    const uncloneable = expectDataClone(
        () => new Worker("void 0;", { eval: true, workerData: marked }),
    );
    assert.strictEquals(uncloneable.name, "DataCloneError");

    const buffer = new ArrayBuffer(4);
    markAsUntransferable(buffer);
    const untransferable = expectDataClone(
        () => new Worker("void 0;", { eval: true, workerData: buffer, transferList: [buffer] }),
    );
    assert.strictEquals(untransferable.name, "DataCloneError");
    assert.strictEquals(buffer.byteLength, 4);
});

workerTest("SharedArrayBuffer and shared views are rejected", () => {
    if (typeof SharedArrayBuffer !== "function") return;
    const shared = new SharedArrayBuffer(8);
    const channel = new MessageChannel();
    expectDataClone(() => channel.port1.postMessage(shared));
    expectDataClone(() => channel.port1.postMessage(new Uint8Array(shared)));
    expectDataClone(() => new Worker("void 0;", { eval: true, workerData: shared }));
    expectDataClone(() => new Worker("void 0;", { eval: true, workerData: new Uint8Array(shared) }));
});

workerTest("null and undefined messages are delivered distinctly", async () => {
    const worker = new Worker(
        `"use strict";
import { parentPort } from "node:worker_threads";
const fromParent = [];
parentPort.on("message", (value) => {
    fromParent.push({
        isNull: value === null,
        isUndefined: value === undefined,
        value: value === undefined ? "<undef>" : value,
    });
    if (fromParent.length === 4) {
        parentPort.postMessage(null);
        parentPort.postMessage(undefined);
        parentPort.postMessage("sentinel");
        parentPort.postMessage({ type: "report", fromParent });
        parentPort.close();
    }
});`,
        { eval: true },
    );
    const received = [];
    const done = eventOnce(worker, "exit");
    try {
        worker.on("message", (value) => {
            received.push(value);
        });
        worker.postMessage(null);
        worker.postMessage(undefined);
        worker.postMessage("sentinel");
        worker.postMessage({ first: null, second: undefined });
        const [code] = await done;
        assert.strictEquals(code, 0);
        assert.strictEquals(received.length, 4, `expected 4 top-level deliveries, got ${received.length}`);
        assert.strictEquals(received[0], null);
        assert.strictEquals(received[1], undefined);
        assert.strictEquals(received[2], "sentinel");
        assert.equals(received[3], {
            type: "report",
            fromParent: [
                { isNull: true, isUndefined: false, value: null },
                { isNull: false, isUndefined: true, value: "<undef>" },
                { isNull: false, isUndefined: false, value: "sentinel" },
                { isNull: false, isUndefined: false, value: { first: null, second: undefined } },
            ],
        });
    } finally {
        await worker.terminate();
    }
});

workerTest("receiveMessageOnPort(parentPort) drains a queued parent message", async () => {
    const source = `import { parentPort, receiveMessageOnPort } from "node:worker_threads";
import { setTimeout as delay } from "node:timers/promises";
await delay(100);
const received = receiveMessageOnPort(parentPort);
parentPort.postMessage({ received: received === undefined ? null : received.message });
parentPort.close();`;
    const worker = new Worker(source, { eval: true });
    const inbox = messageInbox(worker);
    try {
        worker.postMessage("queued");
        assert.equals(await inbox.next(), { received: "queued" });
    } finally {
        await worker.terminate();
    }
});

workerTest("terminate emits exit(1) without a spurious error and wakes a parked timer", async () => {
    const source = `import { parentPort } from "node:worker_threads";
import { setTimeout } from "node:timers";
parentPort.onmessage = () => {};
setTimeout(() => {}, 60000);`;
    const worker = new Worker(source, { eval: true });
    const errors = [];
    worker.on("error", (error) => errors.push(error));
    try {
        await eventOnce(worker, "online");
        const exited = eventOnce(worker, "exit");
        const started = Date.now();
        const code = await worker.terminate();
        const elapsed = Date.now() - started;
        assert.strictEquals(code, 1);
        assert.strictEquals((await exited)[0], 1);
        assert.ok(elapsed < 1000, `a parked 60s timer delayed terminate by ${elapsed}ms`);
        assert.strictEquals(errors.length, 0, `terminate must not emit an error: ${errors[0]}`);
    } finally {
        await worker.terminate();
    }
});

workerTest("terminate wakes a timer-only worker with no parentPort listener in under 1 second", async () => {
    const source = `import { setTimeout } from "node:timers";
setTimeout(() => {}, 60000);`;
    const worker = new Worker(source, { eval: true });
    const errors = [];
    worker.on("error", (error) => errors.push(error));
    try {
        await eventOnce(worker, "online");
        const exited = eventOnce(worker, "exit");
        const started = Date.now();
        const code = await worker.terminate();
        const elapsed = Date.now() - started;
        assert.strictEquals(code, 1);
        assert.strictEquals((await exited)[0], 1);
        assert.ok(elapsed < 1000, `a timer-only 60s worker delayed terminate by ${elapsed}ms`);
        assert.strictEquals(errors.length, 0, `timer-only terminate must not emit an error: ${errors[0]}`);
    } finally {
        await worker.terminate();
    }
});

workerTest("a throwing worker listener propagates as an uncaught error", async () => {
    const source = `import { parentPort } from "node:worker_threads";
parentPort.onmessage = () => { throw new Error("WORKER LISTENER BOOM"); };`;
    const stdout = await runChildScript(`import { Worker } from "node:worker_threads";
const worker = new Worker(${JSON.stringify(source)}, { eval: true });
worker.on("error", (error) => console.log("EVENT_ERROR " + error.message));
worker.on("exit", (code) => console.log("EVENT_EXIT " + code));
worker.postMessage("go");
`);
    assert.ok(/EVENT_ERROR [^\n]*WORKER LISTENER BOOM/.test(String(stdout)), `missing listener error: ${stdout}`);
    const exit = /EVENT_EXIT (-?\d+)/.exec(String(stdout));
    assert.ok(exit !== null, `missing exit event: ${stdout}`);
    assert.ok(Number(exit[1]) !== 0, `a throwing listener must exit non-zero, got ${exit[1]}`);
});

workerTest("nested environmentData reaches the grandchild but stays isolated from the parent", async () => {
    const nestedKey = "VAELJS_W2_ENV_NESTED";
    const deletedKey = "VAELJS_W2_ENV_DELETED_DATA";
    setEnvironmentData(nestedKey, { value: "parent" });
    setEnvironmentData(deletedKey, { value: "parent" });
    const nestedSource = `import { parentPort, getEnvironmentData } from "node:worker_threads";
parentPort.postMessage({ nested: getEnvironmentData("${nestedKey}"), deleted: getEnvironmentData("${deletedKey}") });
parentPort.close();`;
    const run = startWorker(`
        setEnvironmentData("${nestedKey}", { value: "child" });
        setEnvironmentData("${deletedKey}", undefined);
        const nested = new Worker(${JSON.stringify(nestedSource)}, { eval: true });
        nested.on("message", (result) => {
            parentPort.postMessage(result);
            parentPort.close();
        });
    `);
    try {
        assert.equals(await run.inbox.next(), { nested: { value: "child" }, deleted: undefined });
        assert.equals(getEnvironmentData(nestedKey), { value: "parent" });
        assert.equals(getEnvironmentData(deletedKey), { value: "parent" });
    } finally {
        setEnvironmentData(nestedKey, undefined);
        setEnvironmentData(deletedKey, undefined);
        await run.worker.terminate();
    }
});

workerTest("BroadcastChannel gives every receiver its own clone", async () => {
    const name = "vael-w2-broadcast-isolation";
    const first = new BroadcastChannel(name);
    const second = new BroadcastChannel(name);
    const third = new BroadcastChannel(name);
    try {
        second.onmessage = (event) => { event.data.n = 99; };
        const pending = nextMessage(third);
        first.postMessage({ n: 1 });
        assert.equals(await pending, { n: 1 }, "a receiver must not mutate another receiver's clone");
    } finally {
        first.close();
        second.close();
        third.close();
    }
});

workerTest("a paced producer cannot grow an unbounded parent message backlog", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-wt-backlog-"));
    const donePath = join(dir, "done.json");
    const tmpPath = join(dir, "done.tmp");
    const source = `import { parentPort, workerData } from "node:worker_threads";
import { writeFileSync, renameSync } from "node:fs";
import { setInterval, clearInterval, setTimeout, clearTimeout } from "node:timers";
let ticks = 0;
let attempted = 0;
let sent = 0;
let rejected = 0;
let keepAlive = null;
parentPort.on("message", (cmd) => {
    if (cmd === "start") {
        keepAlive = setTimeout(() => {}, 60000);
        const tick = setInterval(() => {
            ticks += 1;
            for (let i = 0; i < 128; i += 1) {
                attempted += 1;
                try {
                    parentPort.postMessage(attempted);
                    sent += 1;
                } catch (_error) {
                    rejected += 1;
                }
            }
            if (ticks === 10) {
                clearInterval(tick);
                writeFileSync(workerData.tmpPath, JSON.stringify({ type: "summary", ticks, attempted, sent, rejected }));
                renameSync(workerData.tmpPath, workerData.donePath);
            }
        }, 10);
    } else if (cmd === "stop") {
        if (keepAlive !== null) clearTimeout(keepAlive);
        parentPort.close();
    }
});`;
    let worker;
    let numbers = 0;
    let unexpected = 0;
    try {
        worker = new Worker(source, { eval: true, workerData: { donePath, tmpPath } });
        await eventOnce(worker, "online");
        worker.postMessage("start");
        // Atomic publication proves all producer turns finished before any message listener drains the queue.
        while (!existsSync(donePath)) await new Promise((resolve) => delay(resolve, 5));
        const summary = JSON.parse(readFileSync(donePath, "utf8"));
        assert.strictEquals(summary.ticks, 10, `expected 10 timer ticks, got ${summary.ticks}`);
        assert.strictEquals(summary.attempted, 1280, `expected 1280 paced attempts, got ${summary.attempted}`);
        assert.strictEquals(summary.sent, 1024);
        assert.strictEquals(summary.rejected, 256);
        await new Promise((resolve) => {
            worker.on("message", (value) => {
                if (typeof value === "number") numbers += 1;
                else unexpected += 1;
                if (numbers >= summary.sent) resolve();
            });
        });
        const exited = eventOnce(worker, "exit");
        worker.postMessage("stop");
        const [exitCode] = await exited;
        assert.strictEquals(exitCode, 0);
        assert.strictEquals(numbers, summary.sent);
        assert.strictEquals(unexpected, 0);
    } finally {
        try {
            if (worker) await worker.terminate();
        } finally {
            rmSync(dir, { recursive: true, force: true });
        }
    }
}, { timeout: 20000 });

workerTest("BigInt boundary values round-trip across the thread boundary", async () => {
    const run = startWorker("parentPort.postMessage({ value: workerData.value });", {
        workerData: { value: -9223372036854775809n },
    });
    try {
        const result = await run.inbox.next();
        assert.strictEquals(typeof result.value, "bigint");
        assert.strictEquals(result.value, -9223372036854775809n);
    } finally {
        await run.worker.terminate();
    }
});

workerTest("a ref'd listening MessagePort keeps the parent alive when its Worker is unref'd", async () => {
    if (!(globalThis.Vael && globalThis.Vael.engine === "vael-lite")) return;
    const stdout = await runChildScript(`
import { MessageChannel, Worker } from "node:worker_threads";
const { port1, port2 } = new MessageChannel();
const worker = new Worker(
    'import { workerData } from "node:worker_threads"; import { setTimeout } from "node:timers"; setTimeout(() => { workerData.port.postMessage("later"); workerData.port.close(); }, 150);',
    { eval: true, workerData: { port: port2 }, transferList: [port2] },
);
port1.onmessage = (event) => { console.log("GOT " + event.data); port1.close(); };
worker.unref();
console.log("main top-level done");
`);
    assert.ok(/main top-level done/.test(String(stdout)), `main did not finish: ${stdout}`);
    assert.ok(/GOT later/.test(String(stdout)), `a listening port did not keep the parent alive: ${stdout}`);
});

workerTest("Lite port.start() before on('message') keeps an unref'd Worker parent alive", async () => {
    if (!(globalThis.Vael && globalThis.Vael.engine === "vael-lite")) return;
    const stdout = await runChildScript(`
import { MessageChannel, Worker } from "node:worker_threads";
const { port1, port2 } = new MessageChannel();
const worker = new Worker(
    'import { workerData } from "node:worker_threads"; import { setTimeout } from "node:timers"; setTimeout(() => { workerData.port.postMessage("started-then-listen"); workerData.port.close(); }, 150);',
    { eval: true, workerData: { port: port2 }, transferList: [port2] },
);
port1.start();
port1.on("message", (msg) => { console.log("GOT " + msg); port1.close(); });
worker.unref();
console.log("main top-level done");
`);
    assert.ok(/main top-level done/.test(String(stdout)), `main did not finish: ${stdout}`);
    assert.ok(/GOT started-then-listen/.test(String(stdout)), `start-then-listen lost delayed message: ${stdout}`);
});

workerTest("Lite removing last message listener and re-adding keeps an unref'd Worker parent alive", async () => {
    if (!(globalThis.Vael && globalThis.Vael.engine === "vael-lite")) return;
    const stdout = await runChildScript(`
import { MessageChannel, Worker } from "node:worker_threads";
const { port1, port2 } = new MessageChannel();
const worker = new Worker(
    'import { workerData } from "node:worker_threads"; import { setTimeout } from "node:timers"; setTimeout(() => { workerData.port.postMessage("readded-listen"); workerData.port.close(); }, 150);',
    { eval: true, workerData: { port: port2 }, transferList: [port2] },
);
const noop = () => {};
port1.on("message", noop);
port1.off("message", noop);
port1.on("message", (msg) => { console.log("GOT " + msg); port1.close(); });
worker.unref();
console.log("main top-level done");
`);
    assert.ok(/main top-level done/.test(String(stdout)), `main did not finish: ${stdout}`);
    assert.ok(/GOT readded-listen/.test(String(stdout)), `re-added listener lost delayed message: ${stdout}`);
});

workerTest("worker error named TerminationException propagates cleanly without suppression", async () => {
    const worker = new Worker(
        `const err = new Error("TerminationException"); err.name = "TerminationException"; throw err;`,
        { eval: true },
    );
    const [[err], [code]] = await Promise.all([
        eventOnce(worker, "error"),
        eventOnce(worker, "exit"),
    ]);
    assert.ok(
        err && /TerminationException/.test(String(err.message)),
        `user TerminationException error must not be suppressed: ${err && err.message}`,
    );
    assert.strictEquals(code, 1);

    const parentOutcome = await runChildOutcome(
        `const err = new Error("TerminationException"); err.name = "TerminationException"; throw err;`,
    );
    assert.ok(parentOutcome.status !== 0, `parent TerminationException must fail non-zero, got ${parentOutcome.status}`);
    assert.ok(
        /TerminationException/.test(parentOutcome.stderr + parentOutcome.stdout),
        `missing parent TerminationException output: ${parentOutcome.stderr}`,
    );

    const workerOutcome = await runChildOutcome(`import { Worker } from "node:worker_threads";
const w = new Worker('const e = new Error("TerminationException"); e.name = "TerminationException"; throw e;', { eval: true });
w.on("error", (e) => console.log("EVENT_ERROR " + e.name + " " + e.message));
w.on("exit", (c) => console.log("EVENT_EXIT " + c));
`);
    assert.strictEquals(workerOutcome.status, 0, `handled worker error must not kill parent: ${workerOutcome.stderr}`);
    assert.strictEquals(workerOutcome.stderr.trim(), "", `unexpected stderr noise: ${workerOutcome.stderr}`);
    assert.ok(/EVENT_ERROR [^\n]*TerminationException/.test(workerOutcome.stdout), `missing worker error: ${workerOutcome.stdout}`);
    assert.ok(/EVENT_EXIT 1/.test(workerOutcome.stdout), `missing worker exit 1: ${workerOutcome.stdout}`);
});

workerTest("throwing transferList accessor is atomic and leaves buffer attached", async () => {
    const buf = new ArrayBuffer(8);
    new Uint8Array(buf)[0] = 77;
    const transferList = [buf];
    Object.defineProperty(transferList, 1, {
        enumerable: true,
        get() {
            throw new RangeError("accessor abort");
        },
    });
    let threw = false;
    try {
        new Worker("while (true) {}", {
            eval: true,
            workerData: { buf },
            transferList,
        });
    } catch (error) {
        threw = error && error.message === "accessor abort";
    }
    assert.ok(threw, "throwing transferList accessor must abort Worker construction");
    assert.strictEquals(buf.byteLength, 8, "rejected accessor transferList must leave buffer intact");

    const ch = new MessageChannel();
    let portThrew = false;
    try {
        ch.port1.postMessage({ buf }, transferList);
    } catch (error) {
        portThrew = error && error.message === "accessor abort";
    }
    assert.ok(portThrew, "throwing transferList accessor must abort postMessage");
    assert.strictEquals(buf.byteLength, 8, "rejected postMessage transferList must leave buffer intact");
    assert.strictEquals(receiveMessageOnPort(ch.port2), undefined);

    let reads = 0;
    const singleReadTransferList = [];
    Object.defineProperty(singleReadTransferList, 0, {
        enumerable: true,
        get() {
            reads += 1;
            if (reads > 1) throw new Error("read transferList element twice");
            return buf;
        },
    });
    singleReadTransferList.length = 1;
    ch.port1.postMessage({ buf }, singleReadTransferList);
    assert.strictEquals(reads, 1, `expected single getter read, got ${reads}`);
    assert.strictEquals(buf.byteLength, 0, "staged transferList must detach once");
    const delivered = receiveMessageOnPort(ch.port2);
    assert.strictEquals(new Uint8Array(delivered.message.buf)[0], 77);
    ch.port1.close();
});

workerTest("tampered ArrayBuffer.prototype.transfer and SharedArrayBuffer globals cannot bypass native checks", () => {
    const originalTransferDesc = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "transfer");
    const originalSab = typeof SharedArrayBuffer === "function" ? SharedArrayBuffer : undefined;
    try {
        Object.defineProperty(ArrayBuffer.prototype, "transfer", {
            configurable: true,
            writable: true,
            value() {
                throw new Error("poisoned ArrayBuffer.prototype.transfer");
            },
        });
        const buf = new ArrayBuffer(4);
        new Uint8Array(buf)[0] = 42;
        const ch = new MessageChannel();
        ch.port1.postMessage({ buf }, [buf]);
        assert.strictEquals(buf.byteLength, 0, "native detach must not rely on mutable ArrayBuffer.prototype.transfer");
        const msg = receiveMessageOnPort(ch.port2);
        assert.strictEquals(new Uint8Array(msg.message.buf)[0], 42);
        if (typeof originalSab === "function") {
            const realShared = new originalSab(8);
            globalThis.SharedArrayBuffer = class FakeShared {};
            expectDataClone(() => ch.port1.postMessage(realShared));
            expectDataClone(() => ch.port1.postMessage(new Uint8Array(realShared)));
        }
        ch.port1.close();
    } finally {
        if (originalTransferDesc) {
            Object.defineProperty(ArrayBuffer.prototype, "transfer", originalTransferDesc);
        } else {
            delete ArrayBuffer.prototype.transfer;
        }
        if (originalSab !== undefined) {
            globalThis.SharedArrayBuffer = originalSab;
        }
    }
});

workerTest("V8 enforces and reports effective 8 MiB resourceLimits floor", async () => {
    if (!globalThis.Vael || globalThis.Vael.engine !== "vael") return;
    const worker = new Worker("while (true) {}", {
        eval: true,
        resourceLimits: { maxOldGenerationSizeMb: 1 },
    });
    assert.strictEquals(worker.resourceLimits.maxOldGenerationSizeMb, 8);
    const [[err], [code]] = await Promise.all([
        eventOnce(worker, "error"),
        eventOnce(worker, "exit"),
    ]);
    assert.ok(err && /heap memory limit exceeded/i.test(String(err.message)), `unexpected error: ${err}`);
    assert.strictEquals(code, 1);
});

workerTest("Lite enforces and reports effective 64 KiB resourceLimits floor", async () => {
    if (!globalThis.Vael || globalThis.Vael.engine !== "vael-lite") return;
    const worker = new Worker("const a = []; while (true) a.push(new Array(256).fill(1));", {
        eval: true,
        resourceLimits: { maxOldGenerationSizeMb: 0.001 },
    });
    assert.strictEquals(worker.resourceLimits.maxOldGenerationSizeMb, 65536 / (1024 * 1024));
    const [[err], [code]] = await Promise.all([
        eventOnce(worker, "error"),
        eventOnce(worker, "exit"),
    ]);
    assert.ok(err, `expected heap failure for 64 KiB floor, got ${err}`);
    assert.strictEquals(code, 1);
});

workerTest("reaps worker permits despite poisoned listenerCount and Promise.resolve", async () => {
    const originalResolve = Promise.resolve;
    Promise.resolve = () => {
        throw new Error("poisoned Promise.resolve");
    };
    try {
        for (let i = 0; i < MAX_ACTIVE_WORKERS + 2; i += 1) {
            const worker = new Worker(
                'import { parentPort } from "node:worker_threads"; parentPort.postMessage(1); parentPort.close();',
                { eval: true },
            );
            worker.listenerCount = () => {
                throw new Error("poisoned listenerCount");
            };
            const [code] = await eventOnce(worker, "exit");
            assert.strictEquals(code, 0);
        }
    } finally {
        Promise.resolve = originalResolve;
    }
});

workerTest("Array.prototype.push hijack and prototype index setters never leak private port state", async () => {
    const originalPush = Array.prototype.push;
    const leaked = [];
    const installHooks = () => {
        Array.prototype.push = function hijackPush(...args) {
            for (const arg of args) {
                if (arg !== null && typeof arg === "object" && !(arg instanceof ArrayBuffer)) {
                    originalPush.call(leaked, arg);
                }
            }
            return originalPush.apply(this, args);
        };
        Object.defineProperty(Array.prototype, 0, {
            configurable: true,
            set(val) {
                originalPush.call(leaked, val);
            },
        });
    };
    const restoreHooks = () => {
        delete Array.prototype[0];
        Array.prototype.push = originalPush;
    };

    const ch = new MessageChannel();
    const extra = new MessageChannel();
    installHooks();
    try {
        ch.port1.postMessage({ port: extra.port1 }, [extra.port1]);
    } finally {
        restoreHooks();
    }
    const msg = receiveMessageOnPort(ch.port2);
    msg.message.port.postMessage("via-local-transfer");
    const r = receiveMessageOnPort(extra.port2);
    assert.strictEquals(r.message, "via-local-transfer");
    extra.port2.close();
    ch.port1.close();

    if (globalThis.Vael && globalThis.Vael.engine === "vael-lite") {
        const cross = new MessageChannel();
        const cross2 = new MessageChannel();
        let worker;
        installHooks();
        try {
            worker = new Worker(
                `
                import { parentPort } from "node:worker_threads";
                parentPort.on("message", (payload) => {
                    payload.port.postMessage("across-thread");
                    payload.port.close();
                    parentPort.close();
                });
                `,
                {
                    eval: true,
                    env: Object.create(null),
                    workerData: { initPort: cross.port1 },
                    transferList: [cross.port1],
                },
            );
            worker.postMessage({ port: cross2.port1 }, [cross2.port1]);
        } finally {
            restoreHooks();
        }
        const [[replied], [code]] = await Promise.all([
            eventOnce(cross2.port2, "message"),
            eventOnce(worker, "exit"),
        ]);
        assert.strictEquals(replied, "across-thread");
        assert.strictEquals(code, 0);
        cross.port2.close();
        cross2.port2.close();
    }

    assert.strictEquals(
        leaked.length,
        0,
        "no Array.prototype.push or index setter should fire on internal transfer staging",
    );
});

workerTest("Object.prototype.toJSON and String.prototype.toJSON do not run during wire serialization", async () => {
    let calls = 0;
    const origObjDesc = Object.getOwnPropertyDescriptor(Object.prototype, "toJSON");
    const origStrDesc = Object.getOwnPropertyDescriptor(String.prototype, "toJSON");
    Object.defineProperty(Object.prototype, "toJSON", {
        configurable: true,
        writable: true,
        value() {
            calls += 1;
            return { hijacked: true };
        },
    });
    Object.defineProperty(String.prototype, "toJSON", {
        configurable: true,
        writable: true,
        value() {
            calls += 1;
            return "hijacked";
        },
    });
    try {
        const worker = new Worker(
            `
            import { parentPort, workerData } from "node:worker_threads";
            parentPort.postMessage({ echoed: workerData });
            parentPort.close();
            `,
            {
                eval: true,
                workerData: {
                    label: "safe-text",
                    nested: [1, { a: "two", b: new Map([["k", new Set(["s"])]]) }],
                },
            },
        );
        const [[msg], [code]] = await Promise.all([
            eventOnce(worker, "message"),
            eventOnce(worker, "exit"),
        ]);
        assert.strictEquals(code, 0);
        assert.strictEquals(calls, 0, "toJSON hook must not execute during wire encoding");
        assert.strictEquals(msg.echoed.label, "safe-text");
        assert.strictEquals(msg.echoed.nested[1].a, "two");
    } finally {
        if (origObjDesc) Object.defineProperty(Object.prototype, "toJSON", origObjDesc);
        else delete Object.prototype.toJSON;
        if (origStrDesc) Object.defineProperty(String.prototype, "toJSON", origStrDesc);
        else delete String.prototype.toJSON;
    }
});

workerTest("sparse array clone handles moderate sparse holes fast and rejects over-edge sparse lengths in O(1)", async () => {
    const ch = new MessageChannel();
    const sparse = [];
    sparse[1000] = 7;

    // BroadcastChannel exercises the in-isolate cloneRec algorithm on both engines,
    // which preserves sparse holes in O(ownKeys.length).
    const bc1 = new BroadcastChannel("sparse-probe");
    const bc2 = new BroadcastChannel("sparse-probe");
    const bcReceived = new Promise((resolve) => {
        bc2.onmessage = (ev) => resolve(ev.data);
    });
    bc1.postMessage(sparse);
    const bcOut = await bcReceived;
    assert.strictEquals(bcOut.length, 1001);
    assert.strictEquals(bcOut[1000], 7);
    assert.strictEquals(0 in bcOut, false);
    bc1.close();
    bc2.close();

    ch.port1.postMessage(sparse);
    const localOut = receiveMessageOnPort(ch.port2).message;
    assert.strictEquals(localOut.length, 1001);
    assert.strictEquals(localOut[1000], 7);
    assert.strictEquals(localOut[0], undefined);

    const hugeSparse = [];
    hugeSparse[300000] = 1;
    expectDataClone(() => ch.port1.postMessage(hugeSparse));

    const worker = new Worker(
        'import { parentPort } from "node:worker_threads"; parentPort.on("message", (v) => { parentPort.postMessage({ len: v.length, last: v[v.length - 1] }); parentPort.close(); });',
        { eval: true },
    );
    expectDataClone(() => worker.postMessage(hugeSparse));
    worker.postMessage(sparse);
    const [[msg], [code]] = await Promise.all([
        eventOnce(worker, "message"),
        eventOnce(worker, "exit"),
    ]);
    assert.strictEquals(code, 0);
    assert.strictEquals(msg.len, 1001);
    assert.strictEquals(msg.last, 7);
    ch.port1.close();
});

workerTest("sequential workers transferring unconsumed ports reclaim ports below tree ceiling", async () => {
    if (!globalThis.Vael || globalThis.Vael.engine !== "vael-lite") return;
    // 10 iterations * 128 channels * 2 ports = 2560 ports > MAX_TREE_PORTS (2048).
    for (let round = 0; round < 10; round += 1) {
        const ports = [];
        for (let i = 0; i < 128; i += 1) {
            const pair = new MessageChannel();
            ports.push(pair.port1, pair.port2);
        }
        const worker = new Worker("/* exit without reading workerData ports */", {
            eval: true,
            workerData: ports,
            transferList: ports,
        });
        const [code] = await eventOnce(worker, "exit");
        assert.strictEquals(code, 0);
    }
});

workerTest("Object.prototype closeFn and messageerrorFn accessors never fire for port state records", async () => {
    const origClose = Object.getOwnPropertyDescriptor(Object.prototype, "closeFn");
    const origMessageError = Object.getOwnPropertyDescriptor(Object.prototype, "messageerrorFn");
    const origOnMessage = Object.getOwnPropertyDescriptor(Object.prototype, "onmessageFn");
    const hits = [];
    const install = (prop) => {
        Object.defineProperty(Object.prototype, prop, {
            configurable: true,
            get() {
                hits.push(["get", prop, this]);
                return undefined;
            },
            set(value) {
                hits.push(["set", prop, this, value]);
            },
        });
    };
    const restore = (prop, desc) => {
        if (desc) {
            Object.defineProperty(Object.prototype, prop, desc);
        } else {
            delete Object.prototype[prop];
        }
    };

    install("closeFn");
    install("messageerrorFn");
    install("onmessageFn");
    try {
        const ch = new MessageChannel();
        ch.port1.onmessage = () => {};
        ch.port1.onmessageerror = () => {};
        ch.port1.onclose = () => {};
        assert.strictEquals(typeof ch.port1.onmessage, "function");
        assert.strictEquals(typeof ch.port1.onmessageerror, "function");
        assert.strictEquals(typeof ch.port1.onclose, "function");
        ch.port1.onmessage = null;
        ch.port1.onmessageerror = null;
        ch.port1.onclose = null;
        assert.strictEquals(ch.port1.onmessage, null);
        assert.strictEquals(ch.port1.onmessageerror, null);
        assert.strictEquals(ch.port1.onclose, null);

        ch.port1.postMessage("ping");
        const received = receiveMessageOnPort(ch.port2);
        assert.strictEquals(received && received.message, "ping");
        ch.port1.close();
        ch.port2.close();

        if (globalThis.Vael && globalThis.Vael.engine === "vael-lite") {
            const cross = new MessageChannel();
            const worker = new Worker(
                `
                import { workerData, parentPort } from "node:worker_threads";
                workerData.port.onmessageerror = () => {};
                workerData.port.onclose = () => {};
                workerData.port.postMessage("from-worker");
                workerData.port.close();
                parentPort.close();
                `,
                {
                    eval: true,
                    workerData: { port: cross.port1 },
                    transferList: [cross.port1],
                },
            );
            cross.port2.onmessageerror = () => {};
            cross.port2.onclose = () => {};
            const [[msg], [code]] = await Promise.all([
                eventOnce(cross.port2, "message"),
                eventOnce(worker, "exit"),
            ]);
            assert.strictEquals(msg, "from-worker");
            assert.strictEquals(code, 0);
            cross.port2.close();
        }
    } finally {
        restore("closeFn", origClose);
        restore("messageerrorFn", origMessageError);
        restore("onmessageFn", origOnMessage);
    }

    assert.strictEquals(hits.length, 0, "private port state leaked to Object.prototype: " + JSON.stringify(hits));
});

workerTest("lone surrogate JSON escape budget rejects over-16MiB wire payloads before emission", async () => {
    if (globalThis.Vael && globalThis.Vael.engine === "vael-lite") {
        // Each lone surrogate escapes to 6 ASCII bytes (`\uXXXX`):
        // 3,000,000 * 6 = 18,000,000 bytes > MAX_WIRE_JSON_BYTES (16 MiB).
        const ch = new MessageChannel();
        const overBudgetSurrogate = "\uD800".repeat(3_000_000);
        expectDataClone(() => ch.port1.postMessage(overBudgetSurrogate));
        assert.strictEquals(receiveMessageOnPort(ch.port2), undefined);
        expectDataClone(() => new Worker("1", { eval: true, workerData: overBudgetSurrogate }));

        // A smaller lone-surrogate payload stays within 16 MiB and round-trips accurately.
        const smallSurrogate = "\uD800".repeat(1024);
        ch.port1.postMessage(smallSurrogate);
        const got = receiveMessageOnPort(ch.port2);
        assert.strictEquals(got && got.message.length, 1024);
        ch.port1.close();
        ch.port2.close();
    } else {
        const ch = new MessageChannel();
        const modest = "\uD800".repeat(1024);
        ch.port1.postMessage(modest);
        const got = receiveMessageOnPort(ch.port2);
        assert.strictEquals(got && got.message.length, 1024);
        ch.port1.close();
        ch.port2.close();
    }
});

workerTest("Array.prototype[0] pollution leaves worker decode and grant discard accurate", async () => {
    Object.defineProperty(Array.prototype, "0", {
        value: true,
        configurable: true,
        writable: true,
    });
    try {
        const ch = new MessageChannel();
        const extra = new MessageChannel();
        ch.port1.postMessage({ list: ["a", "b"], port: extra.port1 }, [extra.port1]);
        const msg = receiveMessageOnPort(ch.port2);
        assert.ok(msg && msg.message);
        assert.strictEquals(msg.message.list[0], "a");
        assert.strictEquals(msg.message.list[1], "b");
        msg.message.port.postMessage("port-ok");
        const ack = receiveMessageOnPort(extra.port2);
        assert.strictEquals(ack && ack.message, "port-ok");
        extra.port2.close();
        ch.port1.close();
        ch.port2.close();

        if (globalThis.Vael && globalThis.Vael.engine === "vael-lite") {
            const unused = new MessageChannel();
            const worker = new Worker(
                `
                import { parentPort } from "node:worker_threads";
                parentPort.postMessage("ok");
                `,
                {
                    eval: true,
                    workerData: { ignored: true },
                    transferList: [unused.port1],
                },
            );
            const [[wmsg], [code]] = await Promise.all([
                eventOnce(worker, "message"),
                eventOnce(worker, "exit"),
            ]);
            assert.strictEquals(wmsg, "ok");
            assert.strictEquals(code, 0);
            // Poll briefly until unconsumed grant reclamation closes unused.port2's peer.
            let closed = false;
            for (let i = 0; i < 50; i += 1) {
                try {
                    unused.port2.postMessage("probe");
                    await new Promise((r) => delay(r, 10));
                } catch (err) {
                    assert.strictEquals(err && err.code, "ERR_CLOSED_MESSAGE_PORT");
                    closed = true;
                    break;
                }
            }
            assert.ok(closed, "unconsumed transferred port grant was not reclaimed cleanly");
            unused.port2.close();
        }
    } finally {
        delete Array.prototype[0];
    }
});

workerTest("BroadcastChannel enforces 256 subscriber cap and 16 MiB pending byte budget", async () => {
    const subs = [];
    const other = new BroadcastChannel("bc-other-channel");
    try {
        for (let i = 0; i < 256; i += 1) {
            subs.push(new BroadcastChannel("bc-subscriber-cap"));
        }
        expectCode(
            () => new BroadcastChannel("bc-subscriber-cap"),
            "ERR_WORKER_MESSAGE_QUEUE_FULL",
        );
        // Closing one subscriber frees a slot on this channel name without affecting others.
        subs.pop().close();
        subs.push(new BroadcastChannel("bc-subscriber-cap"));
    } finally {
        other.close();
        for (const ch of subs) ch.close();
    }

    const sender = new BroadcastChannel("bc-byte-budget");
    const r1 = new BroadcastChannel("bc-byte-budget");
    const r2 = new BroadcastChannel("bc-byte-budget");
    const r3 = new BroadcastChannel("bc-byte-budget");
    const r4 = new BroadcastChannel("bc-byte-budget");
    const received = [];
    r3.onmessage = (event) => received.push(event.data);
    try {
        const chunk = new Uint8Array(2 * 1024 * 1024 - 16);
        chunk[0] = 42;
        // 4 recipients * 2 MiB (including 16-byte TypedArray header) = 8 MiB per post;
        // 2 posts = 16 MiB exact, 3rd exceeds 16 MiB.
        sender.postMessage(chunk);
        sender.postMessage(chunk);
        expectCode(() => sender.postMessage(chunk), "ERR_WORKER_MESSAGE_QUEUE_FULL");

        // Closing r1 and r2 cancels their pending tasks and frees 8 MiB immediately.
        r1.close();
        r2.close();
        // Remaining 2 recipients * 2 MiB = 4 MiB -> 12 MiB total <= 16 MiB.
        sender.postMessage(chunk);

        await new Promise((r) => delay(r, 20));
        assert.strictEquals(received.length, 3);
        assert.strictEquals(received[0].byteLength, 2 * 1024 * 1024 - 16);
        assert.strictEquals(received[0][0], 42);

        // Once delivered, all pending bytes are released and new posts succeed cleanly.
        sender.postMessage(chunk);
        await new Promise((r) => delay(r, 20));
        assert.strictEquals(received.length, 4);
    } finally {
        sender.close();
        r1.close();
        r2.close();
        r3.close();
        r4.close();
    }
});

workerTest("TypedArray.prototype length getter never observes private claimed bitmap on Lite decode", async () => {
    if (!globalThis.Vael || globalThis.Vael.engine !== "vael-lite") return;
    const taProto = Object.getPrototypeOf(Uint8Array.prototype);
    const origLengthDesc = Object.getOwnPropertyDescriptor(taProto, "length");
    assert.ok(origLengthDesc && typeof origLengthDesc.get === "function");

    const ch = new MessageChannel();
    const claimedPort = new MessageChannel();
    const unclaimedPort = new MessageChannel();
    const worker = new Worker(
        `
        import { MessageChannel, parentPort } from "node:worker_threads";
        import { setTimeout } from "node:timers";
        const a = new MessageChannel();
        const b = new MessageChannel();
        a.port2.onmessage = async (event) => {
            a.port2.close();
            let closedCode = null;
            for (let i = 0; i < 50; i += 1) {
                try {
                    b.port2.postMessage("probe");
                    await new Promise((r) => setTimeout(r, 10));
                } catch (err) {
                    closedCode = err && err.code;
                    break;
                }
            }
            parentPort.postMessage({ ack: event.data, closedCode });
            b.port2.close();
            parentPort.close();
        };
        parentPort.postMessage({ used: a.port1 }, [a.port1, b.port1]);
        `,
        { eval: true },
    );
    // Attach the first-message listener synchronously, in the same turn
    // as `new Worker(...)` and before the poisoned `length` getter or
    // the synchronous receiveMessageOnPort section below. The worker
    // posts its first message as soon as it starts; attaching
    // `eventOnce` only after that section (as before) races worker
    // startup — on Windows Lite the message could be dispatched before
    // any listener existed and was lost, hanging this test until its
    // 20s timeout. The local `eventOnce` helper never rejects, so race
    // it against an `error` promise (and record the error explicitly)
    // so a startup failure surfaces here instead of as a bare timeout.
    // The `taProto.length` poison installed below intentionally stays
    // in effect across the awaited decode: asserting `seen` stays empty
    // after this message is exactly what this test checks.
    let workerError = null;
    const firstMsgPromise = Promise.race([
        eventOnce(worker, "message"),
        eventOnce(worker, "error").then(([err]) => {
            workerError = err;
            throw err;
        }),
    ]);
    worker.on("error", (err) => {
        workerError = err;
    });

    const seen = [];
    Object.defineProperty(taProto, "length", {
        configurable: true,
        get() {
            if (this instanceof Uint8Array) {
                seen.push(this);
            }
            return origLengthDesc.get.call(this);
        },
    });
    try {
        ch.port1.postMessage(
            { port: claimedPort.port1 },
            [claimedPort.port1, unclaimedPort.port1],
        );
        const received = receiveMessageOnPort(ch.port2);
        assert.ok(received && received.message && received.message.port);
        assert.strictEquals(seen.length, 0, "private claimed/filled Uint8Array leaked to prototype getter");

        received.message.port.postMessage("ok-claimed");
        const ack = receiveMessageOnPort(claimedPort.port2);
        assert.strictEquals(ack && ack.message, "ok-claimed");
        expectCode(() => unclaimedPort.port2.postMessage("probe"), "ERR_CLOSED_MESSAGE_PORT");

        const [wmsg] = await firstMsgPromise;
        assert.strictEquals(workerError, null);
        assert.strictEquals(seen.length, 0, "worker decode leaked private claimed/filled Uint8Array");
        assert.ok(wmsg && wmsg.used);
        const summaryAndExit = Promise.all([
            eventOnce(worker, "message"),
            eventOnce(worker, "exit"),
        ]);
        wmsg.used.postMessage("ack");
        wmsg.used.close();
        const [[summary], [code]] = await summaryAndExit;
        assert.strictEquals(summary && summary.ack, "ack");
        assert.strictEquals(summary && summary.closedCode, "ERR_CLOSED_MESSAGE_PORT");
        assert.strictEquals(code, 0);
    } finally {
        Object.defineProperty(taProto, "length", origLengthDesc);
        ch.port1.close();
        ch.port2.close();
        claimedPort.port2.close();
        unclaimedPort.port2.close();
    }
});

workerTest("BroadcastChannel blocks prototype-setter reentrancy, caps pending tasks at 1024, and releases closed payloads", async () => {
    // (a) Setters on BroadcastChannel.prototype cannot bypass the 256-subscriber cap via reentrancy.
    const props = ["name", "onmessage", "onmessageerror"];
    const origDescs = new Map();
    let setterHits = 0;
    const reentrantSubs = [];
    for (const prop of props) {
        origDescs.set(prop, Object.getOwnPropertyDescriptor(BroadcastChannel.prototype, prop));
        Object.defineProperty(BroadcastChannel.prototype, prop, {
            configurable: true,
            get() {
                return undefined;
            },
            set() {
                setterHits += 1;
                if (reentrantSubs.length < 260) {
                    reentrantSubs.push(new BroadcastChannel("bc-reentrant-cap"));
                }
            },
        });
    }
    try {
        for (let i = 0; i < 256; i += 1) {
            reentrantSubs.push(new BroadcastChannel("bc-reentrant-cap"));
        }
        expectCode(() => new BroadcastChannel("bc-reentrant-cap"), "ERR_WORKER_MESSAGE_QUEUE_FULL");
        assert.strictEquals(setterHits, 0, "BroadcastChannel constructor must not invoke prototype setters");
    } finally {
        for (const prop of props) {
            const desc = origDescs.get(prop);
            if (desc) {
                Object.defineProperty(BroadcastChannel.prototype, prop, desc);
            } else {
                delete BroadcastChannel.prototype[prop];
            }
        }
        for (const ch of reentrantSubs) ch.close();
    }

    // (b) Empty-string and empty-buffer broadcasts hit the 1,024 pending-task ceiling.
    const sender = new BroadcastChannel("bc-task-cap");
    const receiver = new BroadcastChannel("bc-task-cap");
    let delivered = 0;
    receiver.onmessage = () => {
        delivered += 1;
    };
    try {
        for (let i = 0; i < 512; i += 1) {
            sender.postMessage("");
            sender.postMessage(new Uint8Array(0));
        }
        expectCode(() => sender.postMessage(""), "ERR_WORKER_MESSAGE_QUEUE_FULL");
        expectCode(() => sender.postMessage(new ArrayBuffer(0)), "ERR_WORKER_MESSAGE_QUEUE_FULL");

        await new Promise((r) => delay(r, 30));
        assert.strictEquals(delivered, 1024);

        sender.postMessage("");
        await new Promise((r) => delay(r, 20));
        assert.strictEquals(delivered, 1025);
    } finally {
        sender.close();
        receiver.close();
    }

    // (c) Closing a receiver keeps task slots occupied until scheduled callbacks retire,
    // then restores full 1,024 task-slot capacity.
    const s2 = new BroadcastChannel("bc-close-headroom");
    const r1 = new BroadcastChannel("bc-close-headroom");
    const r2 = new BroadcastChannel("bc-close-headroom");
    let r1Hits = 0;
    let r2Hits = 0;
    r1.onmessage = () => {
        r1Hits += 1;
    };
    r2.onmessage = () => {
        r2Hits += 1;
    };
    try {
        // 512 posts * 2 recipients = 1,024 pending tasks.
        for (let i = 0; i < 512; i += 1) {
            s2.postMessage("");
        }
        expectCode(() => s2.postMessage(""), "ERR_WORKER_MESSAGE_QUEUE_FULL");

        // Closing r1 cancels its 512 queued tasks, but task slots stay held until callbacks retire.
        r1.close();
        expectCode(() => s2.postMessage(""), "ERR_WORKER_MESSAGE_QUEUE_FULL");

        await new Promise((r) => delay(r, 30));
        assert.strictEquals(r1Hits, 0);
        assert.strictEquals(r2Hits, 512);

        // After callbacks retire, full 1,024 task-slot capacity is recovered.
        for (let i = 0; i < 1024; i += 1) {
            s2.postMessage("");
        }
        expectCode(() => s2.postMessage(""), "ERR_WORKER_MESSAGE_QUEUE_FULL");

        await new Promise((r) => delay(r, 30));
        assert.strictEquals(r1Hits, 0);
        assert.strictEquals(r2Hits, 1536);
    } finally {
        s2.close();
        r1.close();
        r2.close();
    }

    // (d) Closing a receiver refunds queued payload bytes immediately before yielding.
    const s3 = new BroadcastChannel("bc-close-bytes");
    const b1 = new BroadcastChannel("bc-close-bytes");
    const b2 = new BroadcastChannel("bc-close-bytes");
    let b1Hits = 0;
    let b2Hits = 0;
    b1.onmessage = () => {
        b1Hits += 1;
    };
    b2.onmessage = () => {
        b2Hits += 1;
    };
    try {
        const chunk = new Uint8Array(6 * 1024 * 1024);
        // 1 post * 2 recipients = 12 MiB pending bytes (<= 16 MiB); a second post (24 MiB) rejects.
        s3.postMessage(chunk);
        expectCode(() => s3.postMessage(chunk), "ERR_WORKER_MESSAGE_QUEUE_FULL");

        // Closing b1 refunds its 6 MiB immediately, leaving room for another 6 MiB delivery to b2.
        b1.close();
        s3.postMessage(chunk);
        expectCode(() => s3.postMessage(chunk), "ERR_WORKER_MESSAGE_QUEUE_FULL");

        await new Promise((r) => delay(r, 30));
        assert.strictEquals(b1Hits, 0);
        assert.strictEquals(b2Hits, 2);
    } finally {
        s3.close();
        b1.close();
        b2.close();
    }
});

test("MessageChannel and BroadcastChannel bypass hostile ArrayBuffer[Symbol.species] and isolate recipient copies", async () => {
    let speciesCalls = 0;
    const origSpecies = Object.getOwnPropertyDescriptor(ArrayBuffer, Symbol.species);
    Object.defineProperty(ArrayBuffer, Symbol.species, {
        configurable: true,
        get() {
            speciesCalls += 1;
            return function HostileSpecies() {
                throw new Error("ArrayBuffer[Symbol.species] must not be invoked");
            };
        },
    });
    const sender = new BroadcastChannel("bc-species-free");
    const r1 = new BroadcastChannel("bc-species-free");
    const r2 = new BroadcastChannel("bc-species-free");
    const ch = new MessageChannel();
    try {
        const r1Msgs = [];
        const r2Msgs = [];
        r1.onmessage = (event) => r1Msgs.push(event.data);
        r2.onmessage = (event) => r2Msgs.push(event.data);

        const rawAb = new Uint8Array([10, 20, 30, 40]).buffer;
        const backing = new Uint8Array([1, 2, 3, 4, 5]);
        const subView = backing.subarray(1, 4);
        const dvSrc = new Uint8Array([9, 8, 7, 6, 5]).buffer;
        const dvView = new DataView(dvSrc, 1, 3);

        sender.postMessage({ ab: rawAb, ta: subView, dv: dvView });
        new Uint8Array(rawAb).fill(0xff);
        backing.fill(0xff);
        new Uint8Array(dvSrc).fill(0xff);

        ch.port1.postMessage({
            ab: new Uint8Array([11, 22, 33]).buffer,
            ta: new Uint8Array([44, 55, 66, 77]).subarray(1, 3),
            dv: new DataView(new Uint8Array([1, 2, 3, 4]).buffer, 1, 2),
        });
        const localRec = receiveMessageOnPort(ch.port2);
        assert.ok(localRec && localRec.message);
        assert.strictEquals(JSON.stringify(Array.from(new Uint8Array(localRec.message.ab))), "[11,22,33]");
        assert.strictEquals(JSON.stringify(Array.from(localRec.message.ta)), "[55,66]");
        assert.strictEquals(localRec.message.dv.byteLength, 2);
        assert.strictEquals(localRec.message.dv.getUint8(0), 2);
        assert.strictEquals(localRec.message.dv.getUint8(1), 3);

        await new Promise((r) => delay(r, 20));
        assert.strictEquals(r1Msgs.length, 1);
        assert.strictEquals(r2Msgs.length, 1);

        new Uint8Array(r1Msgs[0].ab)[0] = 0x7f;
        r1Msgs[0].ta[0] = 0x7e;
        r1Msgs[0].dv.setUint8(0, 0x7d);

        assert.strictEquals(JSON.stringify(Array.from(new Uint8Array(r2Msgs[0].ab))), "[10,20,30,40]");
        assert.strictEquals(JSON.stringify(Array.from(r2Msgs[0].ta)), "[2,3,4]");
        assert.strictEquals(r2Msgs[0].dv.byteLength, 3);
        assert.strictEquals(r2Msgs[0].dv.getUint8(0), 8);
        assert.strictEquals(r2Msgs[0].dv.getUint8(1), 7);
        assert.strictEquals(r2Msgs[0].dv.getUint8(2), 6);
        assert.strictEquals(speciesCalls, 0);
    } finally {
        if (origSpecies) Object.defineProperty(ArrayBuffer, Symbol.species, origSpecies);
        else delete ArrayBuffer[Symbol.species];
        sender.close();
        r1.close();
        r2.close();
        ch.port1.close();
        ch.port2.close();
    }
});

test("BroadcastChannel enforces isolate-wide distinct name, total open, and 16 MiB stored name bounds", () => {
    // 1. Distinct active channel names cap (1,024)
    const distinct = [];
    try {
        for (let i = 0; i < 1024; i += 1) {
            distinct.push(new BroadcastChannel(`distinct-${i}`));
        }
        expectCode(() => new BroadcastChannel("distinct-1024"), "ERR_WORKER_MESSAGE_QUEUE_FULL");
        // Joining an already active name does not allocate a new name slot.
        const extraSame = new BroadcastChannel("distinct-0");
        extraSame.close();
        // Closing all subscribers of one distinct name frees its slot.
        distinct[0].close();
        const replacement = new BroadcastChannel("distinct-1024");
        distinct[0] = replacement;
    } finally {
        for (const ch of distinct) ch.close();
    }

    // 2. Total open channels cap (4,096 across existing distinct names <= 256 per name)
    const open = [];
    try {
        for (let g = 0; g < 16; g += 1) {
            const name = `pool-${g}`;
            for (let s = 0; s < 256; s += 1) {
                open.push(new BroadcastChannel(name));
            }
        }
        expectCode(() => new BroadcastChannel("pool-extra"), "ERR_WORKER_MESSAGE_QUEUE_FULL");
        open[0].close();
        open[0] = new BroadcastChannel("pool-0");
        expectCode(() => new BroadcastChannel("pool-extra"), "ERR_WORKER_MESSAGE_QUEUE_FULL");
    } finally {
        for (const ch of open) ch.close();
    }

    // 3. Aggregate stored channel name byte cap (16 MiB UTF-16 bytes)
    const largeHolders = [];
    try {
        const twoMillionChars = "x".repeat(2 * 1024 * 1024); // 4 MiB stored UTF-16 bytes each
        for (let i = 0; i < 4; i += 1) {
            largeHolders.push(new BroadcastChannel(`${String.fromCharCode(65 + i)}${twoMillionChars.slice(1)}`));
        }
        expectCode(() => new BroadcastChannel("z"), "ERR_WORKER_MESSAGE_QUEUE_FULL");
        // Additional subscriber to an already active large name does not add stored name bytes.
        const sameLarge = new BroadcastChannel(largeHolders[0].name);
        sameLarge.close();
        // Still capped until all subscribers on a large name close.
        expectCode(() => new BroadcastChannel("z"), "ERR_WORKER_MESSAGE_QUEUE_FULL");
        largeHolders[0].close();
        const small = new BroadcastChannel("z");
        largeHolders[0] = small;
    } finally {
        for (const ch of largeHolders) ch.close();
    }
});

test("MessagePort and BroadcastChannel dispatch through private bootstrap scheduler even when globals are poisoned", async () => {
    const NativeThen = Promise.prototype.then;
    const nativeApply = Function.prototype.apply;
    const origQueueMicrotask = globalThis.queueMicrotask;
    const origPromiseSpecies = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
    let poisonedHits = 0;
    const bcA = new BroadcastChannel("bc-private-sched");
    const bcB = new BroadcastChannel("bc-private-sched");
    const ch = new MessageChannel();
    try {
        const received = [];
        bcB.onmessage = (e) => received.push(`bc:${e.data}`);
        ch.port2.onmessage = (e) => received.push(`mp:${e.data}`);

        let triggerDone;
        const done = new Promise((resolve) => {
            triggerDone = resolve;
        });
        function restoreGlobals() {
            globalThis.queueMicrotask = origQueueMicrotask;
            Promise.prototype.then = NativeThen;
            Function.prototype.apply = nativeApply;
            if (origPromiseSpecies) Object.defineProperty(Promise, Symbol.species, origPromiseSpecies);
            else delete Promise[Symbol.species];
        }
        // Schedule the wakeup timer before poisoning Promise globals because
        // node:timers' internal host op checks Promise[Symbol.species].
        delay(() => {
            restoreGlobals();
            triggerDone();
        }, 30);

        globalThis.queueMicrotask = () => {
            poisonedHits += 1;
            throw new Error("poisoned queueMicrotask");
        };
        Promise.prototype.then = () => {
            poisonedHits += 1;
            throw new Error("poisoned Promise.prototype.then");
        };
        Function.prototype.apply = () => {
            poisonedHits += 1;
            throw new Error("poisoned Function.prototype.apply");
        };
        Object.defineProperty(Promise, Symbol.species, {
            configurable: true,
            get() {
                poisonedHits += 1;
                throw new Error("poisoned Promise[Symbol.species]");
            },
        });

        bcA.postMessage("hello");
        ch.port1.postMessage("world");
        await done;
        assert.strictEquals(poisonedHits, 0);
        assert.ok(received.includes("bc:hello"));
        assert.ok(received.includes("mp:world"));
    } finally {
        globalThis.queueMicrotask = origQueueMicrotask;
        Promise.prototype.then = NativeThen;
        Function.prototype.apply = nativeApply;
        if (origPromiseSpecies) Object.defineProperty(Promise, Symbol.species, origPromiseSpecies);
        else delete Promise[Symbol.species];
        bcA.close();
        bcB.close();
        ch.port1.close();
        ch.port2.close();
    }
});

test("BroadcastChannel RegExp snapshots ignore own flag getters", async () => {
    const a = new BroadcastChannel("intrinsic-regexp-flags");
    const b = new BroadcastChannel("intrinsic-regexp-flags");
    let hits = 0;
    try {
        const re = /snapshot/gimy;
        for (const key of ["hasIndices", "global", "ignoreCase", "multiline", "dotAll", "unicode", "unicodeSets", "sticky"]) {
            Object.defineProperty(re, key, {
                get() { hits += 1; throw new Error("guest RegExp flag getter"); },
            });
        }
        const received = new Promise((resolve) => { b.onmessage = (event) => resolve(event.data); });
        a.postMessage(re);
        const cloned = await received;
        assert.strictEquals(hits, 0);
        assert.strictEquals(cloned.source, "snapshot");
        assert.strictEquals(cloned.flags, "gimy");
    } finally {
        a.close();
        b.close();
    }
});

workerTest("host parentPort startup ignores Promise species poisoned before listener attachment", async () => {
    const worker = new Worker(`
import { parentPort } from "node:worker_threads";
const descriptor = Object.getOwnPropertyDescriptor(Promise, Symbol.species);
let hits = 0;
Object.defineProperty(Promise, Symbol.species, {
    configurable: true,
    get() { hits += 1; throw new Error("guest host pump species"); },
});
try {
    parentPort.onmessage = (event) => {
        parentPort.postMessage({ value: event.data, hits });
        parentPort.close();
    };
} finally {
    if (descriptor) Object.defineProperty(Promise, Symbol.species, descriptor);
    else delete Promise[Symbol.species];
}
`, { eval: true });
    try {
        const reply = new Promise((resolve, reject) => {
            worker.once("message", resolve);
            worker.once("error", reject);
        });
        worker.postMessage("startup");
        assert.equals(await reply, { value: "startup", hits: 0 });
    } finally {
        await worker.terminate();
    }
});
