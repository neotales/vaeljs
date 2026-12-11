//! V8 worker bridge: cycles, shared references, and inherited entry policy.
//!
//! These tests exercise the graph wire format end to end (parent isolate →
//! worker isolate and back) and prove that a worker cannot widen the parent's
//! worker-entry transport policy. They intentionally live in their own file so
//! the shared and QuickJS suites stay independently owned.

#![cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#![deny(unsafe_code)]

use vaeljs_core::{Runtime, RuntimeOptions};
use vaeljs_node_core::worker_threads::WorkerEntryPolicy;

const GRAPH_MAIN: &str = r#"
import { Worker } from "node:worker_threads";

const shared = { tag: 1 };
const root = { a: shared, b: shared, list: [] };
root.self = root;
root.list.push(root, shared);

const source = `
import { parentPort, workerData } from "node:worker_threads";
if (workerData.a !== workerData.b) throw new Error("worker lost shared identity");
if (workerData.self !== workerData) throw new Error("worker lost the object cycle");
if (workerData.list[0] !== workerData) throw new Error("worker lost the list cycle");
if (workerData.list[1] !== workerData.a) throw new Error("worker lost list identity");
parentPort.postMessage(workerData);
parentPort.close();
`;
const worker = new Worker(source, { eval: true, workerData: root });
const workerExited = new Promise((resolve) => worker.once("exit", resolve));
const echoed = await new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
if (echoed.a !== echoed.b) throw new Error("parent lost shared identity");
if (echoed.self !== echoed) throw new Error("parent lost the object cycle");
if (echoed.list[0] !== echoed) throw new Error("parent lost the list cycle");
if (echoed.list[1] !== echoed.a) throw new Error("parent lost list identity");
await workerExited;
"#;

const MESSAGE_GRAPH_MAIN: &str = r#"
import { Worker } from "node:worker_threads";

const shared = { n: 7 };
const root = { left: shared, right: shared };
root.self = root;

const source = `
import { parentPort } from "node:worker_threads";
parentPort.onmessage = (event) => {
    const message = event.data;
    if (message.left !== message.right) throw new Error("message lost shared identity");
    if (message.self !== message) throw new Error("message lost the cycle");
    parentPort.postMessage(true);
    parentPort.close();
};
`;
const worker = new Worker(source, { eval: true });
const workerExited = new Promise((resolve) => worker.once("exit", resolve));
const verified = new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
worker.postMessage(root);
if ((await verified) !== true) throw new Error("worker did not verify the message graph");
await workerExited;
"#;

const RESTRICTED_POLICY_MAIN: &str = r#"
import { Worker } from "node:worker_threads";

const codes = [];
for (const specifier of [
    "tests/fixtures/worker_threads/echo.mjs",
    "file:///tmp/vael-worker-not-allowed.mjs",
    "data:text/javascript,1",
]) {
    try {
        new Worker(specifier);
        codes.push("allowed");
    } catch (error) {
        codes.push(error.code);
    }
}
const expected = "ERR_ACCESS_DENIED,ERR_ACCESS_DENIED,ERR_ACCESS_DENIED";
if (codes.join(",") !== expected) {
    throw new Error(`unexpected entry policy: ${codes.join(",")}`);
}

const nested = `import { Worker, parentPort } from "node:worker_threads";
let code = "allowed";
try {
    new Worker("tests/fixtures/worker_threads/echo.mjs");
} catch (error) {
    code = error.code;
}
parentPort.postMessage(code);
parentPort.close();
`;
const worker = new Worker(nested, { eval: true });
const workerExited = new Promise((resolve) => worker.once("exit", resolve));
const nestedCode = await new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
if (nestedCode !== "ERR_ACCESS_DENIED") {
    throw new Error(`a nested worker widened the parent policy: ${nestedCode}`);
}
await workerExited;

const evalWorker = new Worker(
    "import { parentPort } from 'node:worker_threads'; parentPort.postMessage('ok'); parentPort.close();",
    { eval: true },
);
const evalWorkerExited = new Promise((resolve) => evalWorker.once("exit", resolve));
const value = await new Promise((resolve, reject) => {
    evalWorker.once("message", resolve);
    evalWorker.once("error", reject);
});
if (value !== "ok") throw new Error("inline eval must stay allowed");
await evalWorkerExited;
"#;

fn restricted_policy() -> WorkerEntryPolicy {
    WorkerEntryPolicy {
        allow_eval: true,
        ..WorkerEntryPolicy::deny_all()
    }
}

#[test]
fn runtime_new_enables_the_worker_host_without_opt_in() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "worker-default-enabled.mjs",
            r#"
            import { Worker } from "node:worker_threads";
            const worker = new Worker(
                "import { parentPort } from 'node:worker_threads'; parentPort.postMessage(1); parentPort.close();",
                { eval: true },
            );
            const workerExited = new Promise((resolve) => worker.once("exit", resolve));
            const value = await new Promise((resolve, reject) => {
                worker.once("message", resolve);
                worker.once("error", reject);
            });
            if (value !== 1) throw new Error("default Worker did not run");
            await workerExited;
            "#,
        )
        .expect("Runtime::new must start a Worker without an opt-in");
}

#[test]
fn worker_data_preserves_cycles_and_shared_identity() {
    let mut runtime = Runtime::with_options(RuntimeOptions::new()).expect("runtime");
    runtime
        .run_source("worker-graph-main.mjs", GRAPH_MAIN)
        .expect("workerData graph roundtrip");
}

#[test]
fn messages_preserve_cycles_and_shared_identity() {
    let mut runtime = Runtime::with_options(RuntimeOptions::new()).expect("runtime");
    runtime
        .run_source("worker-message-graph.mjs", MESSAGE_GRAPH_MAIN)
        .expect("message graph roundtrip");
}

#[test]
fn workers_inherit_and_cannot_widen_the_entry_policy() {
    let mut runtime =
        Runtime::with_options(RuntimeOptions::new().with_worker_entry_policy(restricted_policy()))
            .expect("restricted runtime");
    runtime
        .run_source("worker-restricted-policy.mjs", RESTRICTED_POLICY_MAIN)
        .expect("restricted entry policy");
}
