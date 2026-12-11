//! Private-branch accounting test: the fallback queue and scheduler are not
//! observable through a public API, and native ports bypass this JS branch.
use std::process::Command;

#[test]
fn local_ports_schedule_one_drain_and_release_closed_payloads() {
    let source = include_str!("../src/js/channels.js");
    let worker_source = include_str!("../src/js/worker_threads.js");
    let receive_start = worker_source
        .find("    function receiveMessageOnPort(")
        .unwrap();
    let receive_end = worker_source
        .find("    function markAsUncloneable(")
        .unwrap();
    let receive_source = &worker_source[receive_start..receive_end];
    let harness = r#"
const assert = require("node:assert/strict");
const jobs = [];
class PrivatePromise {
    constructor(resolve) { resolve(() => {}); }
    then(fn) { jobs.push(fn); }
}
const fnCallBind = (fn) => Function.prototype.call.bind(fn);
const objectCreate = Object.create;
const objectFreeze = Object.freeze;
const objectDefineProperty = Object.defineProperty;
const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
const getPrototypeOf = Object.getPrototypeOf;
const defineDataProp = (o, k, v) => Object.defineProperty(o, k, { value: v, writable: true, configurable: true });
const bootProtos = null;
const host = {};
const { AsyncLocalStorage, AsyncResource } = require("node:async_hooks");
const storage = new AsyncLocalStorage();
const bindAsyncContinuation = (fn) => AsyncResource.bind(fn);
const makeError = Error;
const makeTypeError = TypeError;
const makeNodeError = (Ctor, code, message) => Object.assign(new Ctor(message), { code });
const ownOpt = (o, k) => Object.hasOwn(o, k) ? o[k] : undefined;
const arrayIsArray = Array.isArray;
const numberIsInteger = Number.isInteger;
const channels = new Function(
    "fnCallBind", "objectCreate", "objectFreeze", "objectDefineProperty", "getOwnPropertyDescriptor",
    "getPrototypeOf", "defineDataProp", "bootProtos", "host", "bindAsyncContinuation",
    "makeError", "makeTypeError", "makeNodeError", "ownOpt", "arrayIsArray", "numberIsInteger", "Promise",
    process.argv[1] + "\nreturn _channels;"
)(fnCallBind, objectCreate, objectFreeze, objectDefineProperty, getOwnPropertyDescriptor,
  getPrototypeOf, defineDataProp, bootProtos, host, bindAsyncContinuation,
  makeError, makeTypeError, makeNodeError, ownOpt, arrayIsArray, numberIsInteger, PrivatePromise);
channels.setWtTransportHooks({
    prepareWorkerValue(value) { return { cloned: value, detach() {} }; },
    measureWorkerValue() { return 1024; },
});
const receiveMessageOnPort = new Function("channels", `
const { isMessagePortBrand, lookupPortState, workerQueueShift } = channels;
const makeTypeError = TypeError;
const hostPortReceive = null;
${process.argv[2]}
return receiveMessageOnPort;
`)(channels);
const { port1, port2 } = new channels.MessageChannel();
const state = channels.lookupPortState(port2);
const delivered = [];
port2.onmessage = (e) => delivered.push(e.data);
for (let i = 0; i < 10000; i += 1) {
    port1.postMessage(i);
    assert.equal(receiveMessageOnPort(port2).message, i);
    assert.equal(state.queueBytes, 0);
    assert.equal(jobs.length, 1);
}
port1.postMessage("first");
port1.postMessage("second");
assert.equal(state.queueBytes, 2048);
jobs.shift()();
assert.deepEqual(delivered, ["first", "second"]);
assert.equal(jobs.length, 0);
assert.equal(state.drainScheduled, false);
port1.postMessage("cancelled");
assert.equal(jobs.length, 1);
port2.close();
assert.equal(state.queue.length, 0);
assert.equal(state.queueBytes, 0);
jobs.shift()();
assert.equal(state.drainScheduled, false);
assert.deepEqual(delivered, ["first", "second"]);
port1.close();
const unstarted = new channels.MessageChannel();
const unstartedState = channels.lookupPortState(unstarted.port2);
unstarted.port1.postMessage("unstarted payload");
assert.equal(unstartedState.queueBytes, 1024);
unstarted.port2.close();
assert.equal(unstartedState.queue.length, 0);
assert.equal(unstartedState.queueBytes, 0);
unstarted.port1.close();
const scoped = new channels.MessageChannel();
const stores = [];
scoped.port2.onmessage = () => stores.push(storage.getStore());
storage.run("first", () => scoped.port1.postMessage(1));
storage.run("second", () => scoped.port1.postMessage(2));
assert.equal(jobs.length, 1);
jobs.shift()();
assert.deepEqual(stores, ["first", "second"]);
const order = [];
scoped.port2.onmessage = (e) => {
    order.push(e.data);
    if (e.data === "initial") {
        jobs.push(() => order.push("microtask"));
        scoped.port1.postMessage("reentrant");
    }
};
scoped.port1.postMessage("initial");
jobs.shift()();
assert.deepEqual(order, ["initial"]);
assert.equal(jobs.length, 2);
jobs.shift()();
jobs.shift()();
assert.deepEqual(order, ["initial", "microtask", "reentrant"]);
const mixedOrder = [];
scoped.port2.onmessage = (e) => {
    mixedOrder.push(e.data);
    if (e.data === 1) {
        assert.equal(receiveMessageOnPort(scoped.port2).message, 2);
        jobs.push(() => mixedOrder.push("microtask"));
        scoped.port1.postMessage(3);
    }
};
scoped.port1.postMessage(1);
scoped.port1.postMessage(2);
jobs.shift()();
assert.deepEqual(mixedOrder, [1]);
assert.equal(jobs.length, 2);
jobs.shift()();
jobs.shift()();
assert.deepEqual(mixedOrder, [1, "microtask", 3]);
scoped.port2.onmessage = (e) => {
    if (e.data === "throw") throw new Error("listener failure");
    order.push(e.data);
};
scoped.port1.postMessage("throw");
scoped.port1.postMessage("after throw");
assert.throws(() => jobs.shift()(), /listener failure/);
assert.equal(jobs.length, 1);
assert.equal(channels.lookupPortState(scoped.port2).drainScheduled, true);
jobs.shift()();
assert.equal(order.at(-1), "after throw");
scoped.port1.close();
scoped.port2.close();
"#;
    let output = Command::new("node")
        .args(["-e", harness, source, receive_source])
        .output()
        .expect("node is required for the engine-free channel harness");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
