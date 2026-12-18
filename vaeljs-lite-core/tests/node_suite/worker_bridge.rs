//! QuickJS `node:worker_threads` bridge: OS-thread runtimes, shared message
//! ports, budget/depth enforcement, and cooperative shutdown.

#![deny(unsafe_code)]

use std::sync::Arc;
use std::time::Duration;

use vaeljs_lite_core::Runtime;
use vaeljs_lite_core::RuntimeOptions;
use vaeljs_lite_core::worker_threads::{
    WorkerBudget, WorkerEntry, WorkerEvent, WorkerExit, WorkerGroupState, WorkerValue, spawn,
    spawn_runtime,
};

const WAIT: Duration = Duration::from_secs(30);

fn next_event(handle: &vaeljs_lite_core::worker_threads::WorkerHandle) -> WorkerEvent {
    handle
        .recv_event_timeout(WAIT)
        .expect("worker event did not arrive")
}

#[test]
fn spawn_runs_a_quickjs_runtime_on_the_worker_os_thread() {
    let group = Arc::new(WorkerGroupState::new());
    let budget = WorkerBudget::new();
    let mut handle = spawn(
        &group,
        &budget,
        1,
        Some(WorkerValue::String("payload".to_owned())),
        |thread| {
            assert!(thread.thread_id() > 0);
            assert_eq!(thread.depth(), 1);
            assert_eq!(
                thread.worker_data(),
                Some(&WorkerValue::String("payload".to_owned()))
            );
            let mut runtime = Runtime::new().expect("worker runtime");
            let module = runtime
                .load_source(
                    "<worker:eval>",
                    "export function computed() { return 6 * 7; }",
                )
                .expect("worker module");
            let answer = runtime
                .call_export(&module, "computed", Vec::new())
                .expect("worker computed answer");
            let value = match answer {
                vaeljs_lite_core::HostValue::Int(value) => value,
                other => panic!("worker answer was not an integer: {other:?}"),
            };
            assert_eq!(value, 42, "the worker must evaluate its JavaScript answer");
            thread
                .post_message(WorkerValue::String(value.to_string()))
                .expect("post worker message");
            WorkerExit::Code(0)
        },
    )
    .expect("spawn worker");

    assert!(matches!(next_event(&handle), WorkerEvent::Online { .. }));
    assert_eq!(
        handle
            .recv_message_timeout(WAIT)
            .map(|message| message.value),
        Some(WorkerValue::String("42".to_owned()))
    );
    assert_eq!(
        next_event(&handle),
        WorkerEvent::Exit {
            thread_id: handle.thread_id(),
            code: 0,
        }
    );
    handle.join().expect("join worker");
    assert!(handle.is_finished());
    assert_eq!(budget.active_workers(), 0);
}

#[test]
fn spawn_runtime_executes_an_eval_entry_and_exits_cleanly() {
    let group = Arc::new(WorkerGroupState::new());
    let budget = WorkerBudget::new();
    let mut handle = spawn_runtime(
        &group,
        &budget,
        1,
        None,
        WorkerEntry::Eval("globalThis.answer = 42;".to_owned()),
        |_thread| Runtime::new(),
    )
    .expect("spawn runtime worker");

    assert!(matches!(next_event(&handle), WorkerEvent::Online { .. }));
    assert_eq!(
        next_event(&handle),
        WorkerEvent::Exit {
            thread_id: handle.thread_id(),
            code: 0,
        }
    );
    handle.join().expect("join worker");
    assert_eq!(budget.active_workers(), 0);
}

#[test]
fn spawn_runtime_reports_an_uncaught_entry_error() {
    let group = Arc::new(WorkerGroupState::new());
    let budget = WorkerBudget::new();
    let mut handle = spawn_runtime(
        &group,
        &budget,
        1,
        None,
        WorkerEntry::Eval("throw new Error(\"worker boom\");".to_owned()),
        |_thread| Runtime::new(),
    )
    .expect("spawn runtime worker");

    assert!(matches!(next_event(&handle), WorkerEvent::Online { .. }));
    match next_event(&handle) {
        WorkerEvent::Error {
            thread_id, message, ..
        } => {
            assert_eq!(thread_id, handle.thread_id());
            assert!(
                message.contains("worker boom"),
                "unexpected message: {message}"
            );
        }
        other => panic!("expected Error event, got {other:?}"),
    }
    assert_eq!(
        next_event(&handle),
        WorkerEvent::Exit {
            thread_id: handle.thread_id(),
            code: 1,
        }
    );
    handle.join().expect("join worker");
}

#[test]
fn parent_posted_messages_reach_the_worker_port() {
    let group = Arc::new(WorkerGroupState::new());
    let budget = WorkerBudget::new();
    let mut handle = spawn(&group, &budget, 1, None, |thread| {
        let Some(message) = thread.recv_message_timeout(WAIT) else {
            return WorkerExit::Uncaught {
                name: "Error".to_owned(),
                message: "no message received".to_owned(),
                stack: None,
            };
        };
        thread.post_port_message(message).expect("echo message");
        WorkerExit::Code(0)
    })
    .expect("spawn worker");

    assert!(matches!(next_event(&handle), WorkerEvent::Online { .. }));
    handle
        .post_message(WorkerValue::Object(vec![(
            "ping".to_owned(),
            WorkerValue::Number(7.0),
        )]))
        .expect("post parent message");

    assert_eq!(
        handle
            .recv_message_timeout(WAIT)
            .map(|message| message.value),
        Some(WorkerValue::Object(vec![(
            "ping".to_owned(),
            WorkerValue::Number(7.0)
        )]))
    );
    assert_eq!(
        next_event(&handle),
        WorkerEvent::Exit {
            thread_id: handle.thread_id(),
            code: 0,
        }
    );
    handle.join().expect("join worker");
}

#[test]
fn worker_inherits_the_environment_snapshot() {
    let group = Arc::new(WorkerGroupState::new());
    group.set_environment_data("inherited".to_owned(), Some(WorkerValue::Bool(true)));
    let budget = WorkerBudget::new();
    let mut handle = spawn(&group, &budget, 1, None, |thread| {
        assert_eq!(
            thread.environment().get("inherited"),
            Some(&WorkerValue::Bool(true))
        );
        WorkerExit::Code(0)
    })
    .expect("spawn worker");

    assert!(matches!(next_event(&handle), WorkerEvent::Online { .. }));
    assert_eq!(
        next_event(&handle),
        WorkerEvent::Exit {
            thread_id: handle.thread_id(),
            code: 0,
        }
    );
    handle.join().expect("join worker");
}

#[test]
fn termination_stops_a_parked_worker_and_releases_the_budget() {
    let group = Arc::new(WorkerGroupState::new());
    let budget = WorkerBudget::new();
    let mut handle = spawn(&group, &budget, 1, None, |thread| {
        while !thread.is_terminated() {
            let _ = thread.recv_command_timeout(Duration::from_millis(5));
        }
        WorkerExit::Code(0)
    })
    .expect("spawn worker");

    assert!(matches!(next_event(&handle), WorkerEvent::Online { .. }));
    assert!(handle.terminate());
    assert!(!handle.terminate());
    handle.shutdown().expect("shutdown worker");
    assert!(handle.is_finished());
    assert_eq!(budget.active_workers(), 0);
    assert_eq!(
        next_event(&handle),
        WorkerEvent::Exit {
            thread_id: handle.thread_id(),
            code: 0,
        }
    );
}

#[test]
fn budget_rejects_out_of_range_depth() {
    let group = Arc::new(WorkerGroupState::new());
    let budget = WorkerBudget::new();
    let error = match spawn(&group, &budget, 0, None, |_thread| WorkerExit::Code(0)) {
        Ok(_) => panic!("depth 0 must fail"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        vaeljs_lite_core::worker_threads::WorkerBridgeError::Spawn(
            vaeljs_lite_core::worker_threads::WorkerSpawnError::DepthExceeded
        )
    ));
    assert_eq!(budget.active_workers(), 0);
}

#[test]
fn host_bridge_runs_eval_worker_messages_and_exit_end_to_end() {
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
        .expect("host-enabled runtime");
    runtime
        .run_source(
            "worker-host-e2e.mjs",
            r#"
import { Worker } from "node:worker_threads";

const program = `"use strict";
import { parentPort, isMainThread, threadId, threadName } from "node:worker_threads";
parentPort.on("message", (message) => {
    if (message && message.type === "run") {
        parentPort.postMessage({ isMainThread, threadId, threadName, echo: message.payload });
        parentPort.close();
    }
});
`;
const worker = new Worker(program, { eval: true, name: "e2e-worker" });
const inbox = new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
const exited = new Promise((resolve) => worker.once("exit", resolve));
worker.postMessage({ type: "run", payload: { n: 7 } });
const reply = await inbox;
if (reply.isMainThread !== false) throw new Error("isMainThread must be false");
if (!(reply.threadId > 0)) throw new Error("threadId must be non-zero");
if (reply.threadName !== "e2e-worker") throw new Error("threadName mismatch");
if (reply.echo.n !== 7) throw new Error("message payload mismatch");
const code = await exited;
if (code !== 0) throw new Error(`worker exit ${code}`);
"#,
        )
        .expect("worker host round trip");
}

#[cfg(feature = "timers")]
#[test]
fn host_bridge_terminate_stops_a_parked_worker_with_code_one() {
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
        .expect("host-enabled runtime");
    runtime
        .run_source(
            "worker-host-terminate.mjs",
            r#"
import { Worker } from "node:worker_threads";
import { setTimeout } from "node:timers";

const worker = new Worker(
    `import { parentPort } from "node:worker_threads";
     import { setInterval } from "node:timers";
     parentPort.on("message", () => {});
     setInterval(() => {}, 1000);
     parentPort.postMessage("armed");`,
    { eval: true },
);
const armed = new Promise((resolve) => {
    worker.once("message", (msg) => {
        if (msg === "armed") resolve();
    });
});
const exited = new Promise((resolve) => worker.once("exit", resolve));
await armed;
await new Promise((resolve) => setTimeout(resolve, 25));
const code = await worker.terminate();
if (code !== 1) throw new Error(`terminate code ${code}`);
await exited;
"#,
        )
        .expect("worker terminate");
}

#[cfg(feature = "timers")]
#[test]
fn timer_only_spawn_runtime_terminates_in_under_one_second() {
    use std::sync::mpsc;
    use vaeljs_lite_core::{HostModule, HostValue};

    let group = Arc::new(WorkerGroupState::new());
    let budget = WorkerBudget::new();
    let (armed_tx, armed_rx) = mpsc::channel();
    let mut handle = spawn_runtime(
        &group,
        &budget,
        1,
        None,
        WorkerEntry::Eval(
            r#"import { setTimeout } from "node:timers";
import { armed } from "test:signal";
setTimeout(() => {}, 60000);
armed();"#
                .to_owned(),
        ),
        move |_thread| {
            let tx = armed_tx.clone();
            let module = HostModule::new("test:signal").with_sync_fn("armed", move |_, _| {
                let _ = tx.send(());
                Ok(HostValue::Undefined)
            });
            Runtime::with_options(RuntimeOptions::new().with_host_module(module))
        },
    )
    .expect("spawn timer-only runtime worker");

    assert!(matches!(next_event(&handle), WorkerEvent::Online { .. }));
    armed_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("worker must signal after arming 60s timer");
    // Wait deterministically until the child's HostReactor has actually
    // entered its parked condvar wait on the 60s timer before terminating.
    let park_deadline = std::time::Instant::now() + Duration::from_secs(5);
    while handle.reactor_park_count() == 0 {
        assert!(
            std::time::Instant::now() < park_deadline,
            "child reactor did not enter parked condvar wait in time"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let started = std::time::Instant::now();
    assert!(handle.terminate());
    assert_eq!(
        next_event(&handle),
        WorkerEvent::Exit {
            thread_id: handle.thread_id(),
            code: 1,
        }
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "timer-only worker took {:?} to terminate",
        started.elapsed()
    );
    handle.join().expect("join terminated worker");
    assert_eq!(budget.active_workers(), 0);
}

#[cfg(feature = "timers")]
#[test]
fn host_bridge_timer_only_worker_wakes_and_terminates() {
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
        .expect("host-enabled runtime");
    runtime
        .run_source(
            "worker-timer-only-terminate.mjs",
            r#"
import { Worker } from "node:worker_threads";
import { setTimeout as hostSleep } from "node:timers";

const timerWorker = new Worker(
    `import { parentPort } from "node:worker_threads";
     import { setTimeout } from "node:timers";
     setTimeout(() => {}, 60000);
     parentPort.postMessage("armed");`,
    { eval: true },
);
await new Promise((resolve) => {
    timerWorker.once("message", (msg) => {
        if (msg === "armed") resolve();
    });
});
await new Promise((resolve) => hostSleep(resolve, 25));
const started = Date.now();
const exited = new Promise((resolve) => timerWorker.once("exit", resolve));
const termCode = await timerWorker.terminate();
const elapsed = Date.now() - started;
if (termCode !== 1 || (await exited) !== 1) {
    throw new Error(`unexpected timer-only termination code: ${termCode}`);
}
if (elapsed >= 1000) {
    throw new Error(`timer-only worker delayed terminate by ${elapsed}ms`);
}
"#,
        )
        .expect("timer-only terminate");
}

#[test]
fn host_bridge_port_transfer_waiter_revocation() {
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
        .expect("host-enabled runtime");
    runtime
        .run_source(
            "worker-port-transfer-revocation.mjs",
            r#"
import { MessageChannel, Worker } from "node:worker_threads";

// Port transfer atomically revokes sender's pending waiter and delivers to child.
const { port1, port2 } = new MessageChannel();
const leakedToOldOwner = [];
port1.on("message", (value) => leakedToOldOwner.push(value));
const worker = new Worker(
    `import { parentPort } from "node:worker_threads";
     parentPort.on("message", (msg) => {
         if (msg && msg.port) {
             msg.port.on("message", (inner) => {
                 parentPort.postMessage("child-got:" + inner);
                 msg.port.close();
                 parentPort.close();
             });
         }
     });`,
    { eval: true },
);
const reply = new Promise((resolve, reject) => {
    worker.once("message", resolve);
    worker.once("error", reject);
});
const workerExit = new Promise((resolve) => worker.once("exit", resolve));
worker.postMessage({ port: port1 }, [port1]);
port2.postMessage("after-transfer");
const received = await reply;
if (received !== "child-got:after-transfer") {
    throw new Error(`unexpected port transfer delivery: ${received}`);
}
port2.close();
const code = await workerExit;
if (code !== 0) throw new Error(`unexpected worker exit ${code}`);
if (leakedToOldOwner.length !== 0) {
    throw new Error(`revoked waiter leaked to previous owner: ${leakedToOldOwner.join(",")}`);
}
"#,
        )
        .expect("timer-only terminate and port waiter revocation");
}
