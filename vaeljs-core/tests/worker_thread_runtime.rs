//! Phase 1B worker behavior: a `Worker` is a dedicated OS thread that owns a
//! fresh V8 runtime, talks to its parent over bounded channels, and can spawn
//! nested workers from the same budget.
//!
//! These are integration tests for the thread/runtime foundation the
//! `node:worker_threads` glue sits on. `worker_threads.rs` keeps the
//! engine-neutral unit tests; this file proves the V8 runtime actually runs in
//! that shape.

#![deny(unsafe_code)]

use std::sync::mpsc;
use std::time::Duration;

const START_TIMEOUT: Duration = Duration::from_secs(120);

fn receive<T>(rx: &mpsc::Receiver<T>, what: &str) -> T {
    rx.recv_timeout(START_TIMEOUT)
        .unwrap_or_else(|_| panic!("{what} did not finish in time"))
}

#[test]
fn v8_runtime_runs_on_a_worker_os_thread() {
    let (ready_tx, ready_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut runtime = vaeljs_core::Runtime::new().expect("worker runtime");
        runtime
            .run_source("<vaeljs:worker-probe>", "globalThis.workerProbe = 6 * 7;")
            .expect("worker source");
        ready_tx.send(()).expect("signal worker completion");
    });
    receive(&ready_rx, "worker runtime");
    handle.join().expect("worker thread panicked");
}

#[test]
fn worker_runtimes_run_concurrently_with_isolated_globals() {
    const WORKERS: u32 = 3;
    let (done_tx, done_rx) = mpsc::channel();
    // Every worker writes its own marker, waits until all siblings have
    // written theirs, and only then checks that no sibling key is visible. The
    // check therefore depends on the keys the other workers actually wrote.
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(WORKERS as usize));
    let mut handles = Vec::new();
    for index in 0..WORKERS {
        let done_tx = done_tx.clone();
        let barrier = std::sync::Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            use vaeljs_core::HostValue;
            let mut runtime = vaeljs_core::Runtime::new().expect("worker runtime");
            let module = runtime
                .load_source(
                    "<vaeljs:worker-isolation>",
                    "export function write(index) { globalThis[\"workerKey\" + index] = index; }\n\
                     export function check(index, workers) {\n\
                       for (let other = 0; other < workers; other += 1) {\n\
                         if (other !== index && typeof globalThis[\"workerKey\" + other] !== \"undefined\") {\n\
                           throw new Error(\"worker globals leaked\");\n\
                         }\n\
                       }\n\
                       if (globalThis[\"workerKey\" + index] !== index) throw new Error(\"worker marker changed\");\n\
                     }",
                )
                .expect("worker isolation module");
            runtime
                .call_export(&module, "write", vec![HostValue::Int(i64::from(index))])
                .expect("worker isolation write");
            barrier.wait();
            runtime
                .call_export(
                    &module,
                    "check",
                    vec![
                        HostValue::Int(i64::from(index)),
                        HostValue::Int(i64::from(WORKERS)),
                    ],
                )
                .expect("isolated worker source");
            done_tx.send(index).expect("report worker completion");
        }));
    }
    drop(done_tx);
    let mut finished: Vec<u32> = Vec::new();
    for _ in 0..WORKERS {
        finished.push(receive(&done_rx, "concurrent worker runtime"));
    }
    finished.sort_unstable();
    assert_eq!(finished, (0..WORKERS).collect::<Vec<_>>());
    for handle in handles {
        handle.join().expect("worker thread panicked");
    }
}

#[test]
fn a_failed_entry_script_surfaces_the_error_and_consumes_the_worker_runtime() {
    let handle = std::thread::spawn(|| {
        let mut runtime = vaeljs_core::Runtime::new().expect("worker runtime");
        let error = runtime
            .run_source("<vaeljs:worker-error>", "throw new Error(\"worker-boom\");")
            .expect_err("worker entry script must fail");
        assert!(
            format!("{error}").contains("worker-boom"),
            "unexpected worker error: {error}"
        );
        // A single-shot runtime is consumed by its entry script, so the worker
        // reports the failure once and then exits instead of reusing it.
        assert!(
            matches!(
                runtime.load_source("<vaeljs:worker-after-error>", "1;"),
                Err(vaeljs_core::Error::RuntimeConsumed)
            ),
            "a consumed worker runtime must refuse further entries"
        );
    });
    handle.join().expect("worker thread panicked");
}

#[cfg(feature = "node-compat")]
mod node_compat {
    use std::sync::mpsc;
    use std::time::Duration;

    use vaeljs_core::Runtime;
    use vaeljs_node_core::worker_threads::{
        MAX_ACTIVE_WORKERS, MAX_WORKER_DEPTH, PortMessage, WorkerBudget, WorkerEntry,
        WorkerEntryError, WorkerEntryPolicy, WorkerGroupState, WorkerSpawnError, WorkerValue,
        resolve_worker_entry,
    };

    const START_TIMEOUT: Duration = Duration::from_secs(120);

    fn receive<T>(rx: &mpsc::Receiver<T>, what: &str) -> T {
        rx.recv_timeout(START_TIMEOUT)
            .unwrap_or_else(|_| panic!("{what} did not finish in time"))
    }

    #[test]
    fn worker_runtime_publishes_results_through_the_group_transport() {
        let group = WorkerGroupState::new();
        let (worker_end, parent_end) = group.create_message_channel();
        let budget = WorkerBudget::new();
        let worker_group = group.clone();
        let mut slot = budget
            .spawn(1, move |context| {
                let mut runtime = Runtime::new().expect("worker runtime");
                let module = runtime
                    .load_source(
                        "<vaeljs:worker-message>",
                        "export function computed() { return JSON.stringify({ answer: 6 * 7 }); }",
                    )
                    .expect("worker module");
                let answer = runtime
                    .call_export(&module, "computed", Vec::new())
                    .expect("worker computed answer");
                let vaeljs_core::HostValue::String(answer) = answer else {
                    panic!("worker computed answer was not a string: {answer:?}");
                };
                worker_group
                    .post_message(
                        worker_end,
                        PortMessage {
                            value: WorkerValue::String(answer),
                            transferred_ports: Vec::new(),
                        },
                    )
                    .expect("worker post");
                assert!(
                    !context.termination.is_terminated(),
                    "worker must not be terminated while posting"
                );
            })
            .expect("spawn worker");
        slot.join().expect("worker join");
        let received = group
            .receive_message_on_port(parent_end)
            .expect("parent receives the worker result");
        assert_eq!(
            received.value,
            WorkerValue::String("{\"answer\":42}".to_owned()),
            "the transported value must be the JS-evaluated answer"
        );
        assert_eq!(budget.active_workers(), 0, "worker slot must be released");
    }

    #[test]
    fn cooperative_termination_stops_a_worker_runtime() {
        let budget = WorkerBudget::new();
        let (started_tx, started_rx) = mpsc::channel();
        let mut slot = budget
            .spawn(1, move |context| {
                let mut runtime = Runtime::new().expect("worker runtime");
                runtime
                    .load_source("<vaeljs:worker-terminate:0>", "globalThis.ticks = 0;")
                    .expect("worker setup");
                started_tx.send(()).expect("signal worker start");
                let mut turn = 1u64;
                while !context.termination.is_terminated() {
                    runtime
                        .load_source(
                            &format!("<vaeljs:worker-terminate:{turn}>"),
                            "globalThis.ticks = (globalThis.ticks | 0) + 1;",
                        )
                        .expect("worker tick");
                    turn += 1;
                    std::thread::yield_now();
                }
            })
            .expect("spawn worker");
        receive(&started_rx, "worker start");
        assert!(slot.terminate(), "first terminate must win");
        assert!(!slot.terminate(), "second terminate must be a no-op");
        slot.join().expect("worker join");
        assert!(slot.is_finished(), "worker thread must be joined");
        assert!(
            slot.termination().is_terminated(),
            "termination token must stay set"
        );
        assert_eq!(budget.active_workers(), 0, "worker slot must be released");
    }

    #[test]
    fn nested_worker_runtimes_share_the_tree_budget() {
        let budget = WorkerBudget::new();
        let (done_tx, done_rx) = mpsc::channel();
        let mut outer = budget
            .spawn(1, move |context| {
                let mut runtime = Runtime::new().expect("outer worker runtime");
                runtime
                    .run_source("<vaeljs:outer-worker>", "globalThis.outer = true;")
                    .expect("outer worker source");
                assert_eq!(
                    context
                        .budget
                        .spawn(MAX_WORKER_DEPTH + 1, |_| {})
                        .unwrap_err(),
                    WorkerSpawnError::DepthExceeded,
                    "depth limit applies to nested spawns"
                );
                let outer_depth = context.depth;
                let mut inner = context
                    .budget
                    .spawn(outer_depth + 1, move |inner_context| {
                        let mut runtime = Runtime::new().expect("nested worker runtime");
                        runtime
                            .run_source("<vaeljs:nested-worker>", "globalThis.nested = true;")
                            .expect("nested worker source");
                        assert_eq!(inner_context.depth, outer_depth + 1);
                    })
                    .expect("spawn nested worker");
                inner.join().expect("nested worker join");
                done_tx
                    .send(context.thread_id)
                    .expect("report outer worker completion");
            })
            .expect("spawn outer worker");
        let outer_id = receive(&done_rx, "nested worker tree");
        outer.join().expect("outer worker join");
        assert!(
            outer_id > 0,
            "worker thread ids start above the main thread"
        );
        assert_eq!(budget.active_workers(), 0, "worker tree must release slots");
    }

    #[test]
    fn worker_tree_enforces_depth_and_active_caps_and_reuses_permits() {
        let budget = WorkerBudget::new();
        assert_eq!(
            budget.spawn(0, |_| {}).unwrap_err(),
            WorkerSpawnError::DepthExceeded,
            "depth zero is not a valid worker"
        );
        assert_eq!(
            budget.spawn(MAX_WORKER_DEPTH + 1, |_| {}).unwrap_err(),
            WorkerSpawnError::DepthExceeded,
            "nesting below the depth cap must be rejected"
        );

        let mut slots = Vec::new();
        for _ in 0..MAX_ACTIVE_WORKERS {
            slots.push(
                budget
                    .spawn(1, |context| {
                        while !context.termination.is_terminated() {
                            std::thread::yield_now();
                        }
                    })
                    .expect("spawn worker within the active cap"),
            );
        }
        assert_eq!(budget.active_workers(), MAX_ACTIVE_WORKERS);
        assert_eq!(
            budget.spawn(1, |_| {}).unwrap_err(),
            WorkerSpawnError::LimitReached,
            "the active cap must reject another worker"
        );
        assert_eq!(
            budget.active_workers(),
            MAX_ACTIVE_WORKERS,
            "a rejected spawn must not consume a permit"
        );

        let mut released = slots.pop().expect("a worker to release");
        released.shutdown().expect("release one worker");
        assert_eq!(budget.active_workers(), MAX_ACTIVE_WORKERS - 1);

        let mut replacement = budget
            .spawn(1, |_| {})
            .expect("a freed permit must be reusable");
        replacement.join().expect("replacement worker join");
        assert_eq!(budget.active_workers(), MAX_ACTIVE_WORKERS - 1);

        for slot in &mut slots {
            slot.shutdown().expect("shutdown remaining workers");
        }
        assert_eq!(budget.active_workers(), 0);

        let mut drained = budget
            .spawn(1, |_| {})
            .expect("a drained tree may spawn again");
        drained.join().expect("drained worker join");
        assert_eq!(budget.active_workers(), 0);
    }

    #[test]
    fn restricted_entry_policy_denies_file_workers() {
        // The spawn bridge must build this policy from the parent's capabilities.
        // With filesystem access restricted, path, `file:`, and `data:` entries
        // all fail closed while inline eval stays allowed.
        let restricted = WorkerEntryPolicy {
            allow_eval: true,
            ..WorkerEntryPolicy::deny_all()
        };
        assert_eq!(
            resolve_worker_entry("./worker.mjs", false, restricted),
            Err(WorkerEntryError::Forbidden),
            "a restricted parent must deny a file-path worker"
        );
        assert_eq!(
            resolve_worker_entry("file:///tmp/worker.mjs", false, restricted),
            Err(WorkerEntryError::Forbidden),
            "a restricted parent must deny a file-URL worker"
        );
        assert_eq!(
            resolve_worker_entry("data:text/javascript,1", false, restricted),
            Err(WorkerEntryError::Forbidden),
            "a restricted parent must deny a data-URL worker"
        );
        assert_eq!(
            resolve_worker_entry("1 + 1", true, restricted),
            Ok(WorkerEntry::Eval("1 + 1".into()))
        );
    }
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
mod v8_worker_bridge {
    use std::time::Duration;

    use vaeljs_core::worker_threads::{V8WorkerSpawn, spawn_worker};
    use vaeljs_core::{HostModule, HostValue, Runtime, RuntimeOptions};
    use vaeljs_node_core::worker_threads::{
        MAX_ACTIVE_WORKERS, WorkerBudget, WorkerEntry, WorkerEvent, WorkerGroupState, WorkerValue,
    };

    const EVENT_TIMEOUT: Duration = Duration::from_secs(120);

    fn object_field<'a>(value: &'a WorkerValue, key: &str) -> Option<&'a WorkerValue> {
        match value {
            WorkerValue::Object(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    fn next_event(worker: &vaeljs_core::worker_threads::V8Worker) -> WorkerEvent {
        worker
            .recv_timeout(EVENT_TIMEOUT)
            .expect("worker event did not arrive in time")
    }

    fn fixture(relative: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(relative)
    }

    #[test]
    fn host_worker_round_trips_worker_data_and_messages() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_file(fixture("worker_threads/main.mjs"))
            .expect("worker fixture");
    }

    #[test]
    fn worker_stays_unimplemented_without_the_host() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(false))
            .expect("default runtime");
        runtime
            .run_source(
                "default-worker.mjs",
                r#"
                import { Worker } from "node:worker_threads";
                try {
                    new Worker("./never-starts.mjs");
                    throw new Error("Worker must not start without the host");
                } catch (error) {
                    if (error.code !== "ERR_NOT_IMPLEMENTED") throw error;
                }
                "#,
            )
            .expect("the shared Phase 1A Worker must stay unavailable by default");
    }

    #[test]
    fn worker_native_envelopes_ignore_poisoned_prototype_fields() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_source(
                "poisoned-worker-envelopes.mjs",
                r#"
                import { Worker } from "node:worker_threads";
                let reads = 0;
                for (const key of ["threadId", "error", "kind", "hasMessage", "value"]) {
                    Object.defineProperty(Object.prototype, key, {
                        configurable: true,
                        get() { reads++; throw new Error("prototype getter: " + key); },
                    });
                }
                const worker = new Worker(
                    'import { parentPort, threadId } from "node:worker_threads"; parentPort.postMessage(threadId);',
                    { eval: true },
                );
                if (!(worker.threadId > 0)) throw new Error("invalid thread id");
                const workerExited = new Promise((resolve) => worker.once("exit", resolve));
                const received = await new Promise((resolve, reject) => {
                    worker.once("message", resolve);
                    worker.once("error", reject);
                });
                if (received !== worker.threadId) throw new Error("message corrupted");
                const code = await workerExited;
                if (code !== 0) throw new Error("exit corrupted");
                if (reads !== 0) throw new Error("poisoned prototype getter invoked");
                "#,
            )
            .expect("native worker envelopes must not consult Object.prototype");
    }

    #[test]
    fn node_module_does_not_read_optional_host_callbacks_from_prototype() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_node_compat(true))
            .expect("node-compatible runtime");
        runtime
            .run_source(
                "poisoned-module-host.mjs",
                r#"
                let reads = 0;
                Object.defineProperty(Object.prototype, "createRequire", {
                    configurable: true,
                    get() { reads++; throw new Error("inherited host callback read"); },
                });
                const module = await import("node:module");
                try { module.createRequire(import.meta.url); } catch {}
                if (reads !== 0) throw new Error("prototype getter invoked");
                if (Object.hasOwn(globalThis, "host")) throw new Error("private host leaked");
                "#,
            )
            .expect("optional host callbacks must be own properties");
    }

    #[test]
    fn rust_api_spawns_a_worker_with_identity_and_messages() {
        let budget = WorkerBudget::new();
        let group = WorkerGroupState::new();
        let source = r#"
            import { isMainThread, parentPort, threadId, workerData } from "node:worker_threads";
            if (isMainThread) throw new Error("worker expected");
            if (!(threadId > 0)) throw new Error("threadId must be nonzero");
            parentPort.postMessage({ threadId, n: workerData.n, list: [1, "two", true] });
            parentPort.on("message", (message) => {
                parentPort.postMessage({ echo: message });
                parentPort.close();
            });
        "#;
        let mut worker = spawn_worker(
            &budget,
            group,
            V8WorkerSpawn {
                entry: WorkerEntry::Eval(source.to_owned()),
                worker_data: WorkerValue::Object(vec![("n".into(), WorkerValue::Number(7.0))]),
                name: "probe".into(),
                memory_limit: None,
                node_globals: false,
                host_enabled: true,
                depth: 1,
            },
        )
        .expect("spawn v8 worker");

        assert!(matches!(next_event(&worker), WorkerEvent::Online { .. }));
        let ready = match next_event(&worker) {
            WorkerEvent::Message { value, .. } => value,
            other => panic!("expected ready message, got {other:?}"),
        };
        assert_eq!(object_field(&ready, "n"), Some(&WorkerValue::Number(7.0)));
        assert!(matches!(
            object_field(&ready, "threadId"),
            Some(WorkerValue::Number(id)) if *id > 0.0
        ));
        assert_eq!(
            object_field(&ready, "list"),
            Some(&WorkerValue::Array(vec![
                WorkerValue::Number(1.0),
                WorkerValue::String("two".into()),
                WorkerValue::Bool(true),
            ]))
        );

        worker
            .post_message(WorkerValue::String("ping".into()))
            .expect("post ping");
        let echo = match next_event(&worker) {
            WorkerEvent::Message { value, .. } => value,
            other => panic!("expected echo message, got {other:?}"),
        };
        assert_eq!(
            object_field(&echo, "echo"),
            Some(&WorkerValue::String("ping".into()))
        );

        match next_event(&worker) {
            WorkerEvent::Exit { code, .. } => assert_eq!(code, 0),
            other => panic!("expected clean exit, got {other:?}"),
        }
        worker.shutdown().expect("join clean worker");
        assert_eq!(budget.active_workers(), 0);
    }

    #[test]
    fn terminate_interrupts_a_running_isolate() {
        let budget = WorkerBudget::new();
        let group = WorkerGroupState::new();
        let mut worker = spawn_worker(
            &budget,
            group,
            V8WorkerSpawn {
                entry: WorkerEntry::Eval("while (true) {}".to_owned()),
                worker_data: WorkerValue::Undefined,
                name: "spin".into(),
                memory_limit: None,
                node_globals: false,
                host_enabled: false,
                depth: 1,
            },
        )
        .expect("spawn spinning worker");

        assert!(matches!(next_event(&worker), WorkerEvent::Online { .. }));
        worker.terminate();
        worker.shutdown().expect("join interrupted worker");
        assert!(
            worker.is_finished(),
            "worker thread must exit after termination"
        );

        let mut saw_exit = false;
        while let Some(event) = worker.try_recv() {
            if let WorkerEvent::Exit { code, .. } = event {
                assert_eq!(code, 1, "interrupted workers exit with code 1");
                saw_exit = true;
            }
        }
        assert!(saw_exit, "termination must report an exit event");
        assert_eq!(budget.active_workers(), 0);
    }

    #[test]
    fn accessor_backed_transfer_list_is_atomic_and_snapshots_once() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_source(
                "accessor-transfer-list.mjs",
                r#"
                import { Worker } from "node:worker_threads";

                // 1. Throwing accessor during spawn transferList validation leaves buffer attached.
                const spawnBuf = new ArrayBuffer(4);
                const throwingSpawnList = [spawnBuf];
                Object.defineProperty(throwingSpawnList, 1, {
                    enumerable: true,
                    get() {
                        throw new RangeError("spawn accessor boom");
                    },
                });
                let spawnThrew = false;
                try {
                    new Worker("while (true) {}", {
                        eval: true,
                        workerData: { spawnBuf },
                        transferList: throwingSpawnList,
                    });
                } catch (error) {
                    spawnThrew = error && error.message === "spawn accessor boom";
                }
                if (!spawnThrew) throw new Error("expected throwing spawn transferList accessor");
                if (spawnBuf.byteLength !== 4) throw new Error("throwing spawn transferList detached buf");

                // 2. Accessor tampering index 0 inside postMessage transferList only evaluates once
                //    and only transfers the originally captured handle at index 0.
                const worker = new Worker(
                    `
                    import { parentPort } from "node:worker_threads";
                    parentPort.on("message", (payload) => {
                        parentPort.postMessage({
                            byteLength: payload.a.byteLength,
                            firstByte: new Uint8Array(payload.a)[0],
                        });
                    });
                    `,
                    { eval: true },
                );
                try {
                    const received = [];
                    worker.on("message", (msg) => received.push(msg));

                    const primary = new ArrayBuffer(8);
                    new Uint8Array(primary)[0] = 42;
                    const decoy = new ArrayBuffer(8);
                    new Uint8Array(decoy)[0] = 99;
                    const trailing = new ArrayBuffer(4);

                    // Throwing accessor on postMessage must deliver nothing and keep primary attached.
                    const throwingPostList = [primary];
                    Object.defineProperty(throwingPostList, 1, {
                        enumerable: true,
                        get() {
                            throwingPostList[0] = decoy;
                            throw new Error("post accessor boom");
                        },
                    });
                    let postThrew = false;
                    try {
                        worker.postMessage({ a: primary }, throwingPostList);
                    } catch (error) {
                        postThrew = error && error.message === "post accessor boom";
                    }
                    if (!postThrew) throw new Error("expected throwing postMessage transferList accessor");
                    if (primary.byteLength !== 8 || decoy.byteLength !== 8) {
                        throw new Error("throwing postMessage transferList detached buffers");
                    }

                    // Mutating transferList[0] after index 0 capture cannot swap what gets detached.
                    let getterCalls = 0;
                    const swappedList = [primary];
                    Object.defineProperty(swappedList, 1, {
                        enumerable: true,
                        get() {
                            getterCalls += 1;
                            swappedList[0] = decoy;
                            return trailing;
                        },
                    });
                    worker.postMessage({ a: primary }, swappedList);
                    await new Promise((resolve, reject) => {
                        worker.once("message", resolve);
                        worker.once("error", reject);
                    });
                    if (getterCalls !== 1) throw new Error(`expected 1 getter call, got ${getterCalls}`);
                    if (primary.byteLength !== 0 || trailing.byteLength !== 0) {
                        throw new Error("captured transferList handles must be detached");
                    }
                    if (decoy.byteLength !== 8) {
                        throw new Error("decoy swapped in by getter must not be detached");
                    }
                    if (received.length !== 1 || received[0].byteLength !== 8 || received[0].firstByte !== 42) {
                        throw new Error(`unexpected delivered payload: ${JSON.stringify(received)}`);
                    }
                } finally {
                    await worker.terminate();
                }
                "#,
            )
            .expect("accessor-backed transferList test");
    }

    #[test]
    fn stateful_getter_and_weakset_poison_cannot_bypass_single_traversal_marks() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_source(
                "single-traversal-marks.mjs",
                r#"
                import {
                    Worker,
                    markAsUncloneable,
                    markAsUntransferable,
                    isMarkedAsUntransferable,
                } from "node:worker_threads";

                // Poison WeakSet prototype so any JS WeakSet-based bypass attempt would fail open.
                WeakSet.prototype.has = () => false;
                WeakSet.prototype.add = () => {
                    throw new Error("WeakSet.prototype.add should not gate native marks");
                };

                const sealedUncloneable = Object.freeze({ secret: 1 });
                markAsUncloneable(sealedUncloneable);

                let spawnGetterCalls = 0;
                const spawnPayload = {
                    get item() {
                        spawnGetterCalls += 1;
                        return spawnGetterCalls === 1 ? sealedUncloneable : { ok: true };
                    },
                };
                let spawnError = null;
                try {
                    new Worker("while (true) {}", { eval: true, workerData: spawnPayload });
                } catch (error) {
                    spawnError = error;
                }
                if (!spawnError || spawnError.name !== "DataCloneError") {
                    throw new Error(`expected DataCloneError on spawn, got ${spawnError}`);
                }
                if (spawnGetterCalls !== 1) {
                    throw new Error(`expected single traversal on spawn workerData, got ${spawnGetterCalls} getter calls`);
                }

                const worker = new Worker(
                    `
                    import { parentPort } from "node:worker_threads";
                    parentPort.on("message", (m) => parentPort.postMessage(m));
                    `,
                    { eval: true },
                );
                try {
                    const marked = Object.freeze({ nested: 7 });
                    markAsUncloneable(marked);
                    let postCalls = 0;
                    const postPayload = {
                        get value() {
                            postCalls += 1;
                            return postCalls === 1 ? marked : { ok: true };
                        },
                    };
                    let postError = null;
                    try {
                        worker.postMessage(postPayload);
                    } catch (error) {
                        postError = error;
                    }
                    if (!postError || postError.name !== "DataCloneError") {
                        throw new Error(`expected DataCloneError on postMessage, got ${postError}`);
                    }
                    if (postCalls !== 1) {
                        throw new Error(`expected single traversal on postMessage, got ${postCalls} getter calls`);
                    }

                    const frozenBuf = Object.freeze(new ArrayBuffer(8));
                    markAsUntransferable(frozenBuf);
                    if (!isMarkedAsUntransferable(frozenBuf)) {
                        throw new Error("frozen ArrayBuffer mark lost when WeakSet.prototype poisoned");
                    }
                    let transferErr = null;
                    try {
                        worker.postMessage({ buf: frozenBuf }, [frozenBuf]);
                    } catch (error) {
                        transferErr = error;
                    }
                    if (!transferErr || transferErr.name !== "DataCloneError") {
                        throw new Error(`expected DataCloneError on marked transferList, got ${transferErr}`);
                    }
                    if (frozenBuf.byteLength !== 8) {
                        throw new Error("untransferable ArrayBuffer must not be detached");
                    }
                } finally {
                    await worker.terminate();
                }
                "#,
            )
            .expect("single-traversal mark enforcement test");
    }

    #[test]
    fn user_termination_exception_error_is_not_suppressed_on_worker_or_parent() {
        // Worker-side entry & message handler errors named/containing TerminationException
        // must still reach the parent Worker 'error' event and emit exit(1).
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_source(
                "user-termination-exception-worker.mjs",
                r#"
                import { Worker } from "node:worker_threads";

                const entryWorker = new Worker(
                    `
                    const err = new Error("Uncaught TerminationException");
                    err.name = "TerminationException";
                    throw err;
                    `,
                    { eval: true },
                );
                const [entryErr, entryCode] = await Promise.all([
                    new Promise((resolve) => entryWorker.once("error", resolve)),
                    new Promise((resolve) => entryWorker.once("exit", resolve)),
                ]);
                if (!entryErr || !String(entryErr.message).includes("TerminationException")) {
                    throw new Error(`worker entry TerminationException suppressed: ${entryErr}`);
                }
                if (entryCode !== 1) throw new Error(`expected exit 1, got ${entryCode}`);

                const msgWorker = new Worker(
                    `
                    import { parentPort } from "node:worker_threads";
                    parentPort.on("message", () => {
                        const err = new Error("TerminationException from listener");
                        err.name = "TerminationException";
                        throw err;
                    });
                    `,
                    { eval: true },
                );
                msgWorker.postMessage("trigger");
                const [msgErr, msgCode] = await Promise.all([
                    new Promise((resolve) => msgWorker.once("error", resolve)),
                    new Promise((resolve) => msgWorker.once("exit", resolve)),
                ]);
                if (!msgErr || !String(msgErr.message).includes("TerminationException")) {
                    throw new Error(`worker listener TerminationException suppressed: ${msgErr}`);
                }
                if (msgCode !== 1) throw new Error(`expected exit 1, got ${msgCode}`);
                "#,
            )
            .expect("worker-side user TerminationException errors must propagate");

        // Parent listener throwing TerminationException must surface cleanly from the parent runtime.
        let mut parent_runtime =
            Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
                .expect("host-enabled runtime");
        let err = parent_runtime
            .run_source(
                "user-termination-exception-parent.mjs",
                r#"
                import { Worker } from "node:worker_threads";
                const worker = new Worker(
                    `
                    import { parentPort } from "node:worker_threads";
                    parentPort.postMessage("hello");
                    parentPort.close();
                    `,
                    { eval: true },
                );
                worker.on("message", () => {
                    const err = new Error("TerminationException");
                    err.name = "TerminationException";
                    throw err;
                });
                await new Promise((resolve) => worker.once("exit", resolve));
                "#,
            )
            .expect_err("parent listener throwing TerminationException must not be suppressed");
        assert!(
            err.to_string().contains("TerminationException"),
            "unexpected parent error: {err}"
        );
    }

    #[test]
    fn rust_try_recv_and_recv_timeout_deliver_messages_before_exit() {
        let budget = WorkerBudget::new();
        let group = WorkerGroupState::new();
        let source = r#"
            import { parentPort } from "node:worker_threads";
            parentPort.postMessage("first");
            parentPort.postMessage("second");
            parentPort.close();
        "#;

        // Exercise try_recv after the worker has completely finished.
        let mut w1 = spawn_worker(
            &budget,
            group.clone(),
            V8WorkerSpawn {
                entry: WorkerEntry::Eval(source.to_owned()),
                worker_data: WorkerValue::Undefined,
                name: "order-try-recv".into(),
                memory_limit: None,
                node_globals: false,
                host_enabled: true,
                depth: 1,
            },
        )
        .expect("spawn ordered worker 1");
        while !w1.is_finished() {
            std::thread::yield_now();
        }
        w1.shutdown().expect("join ordered worker 1");
        let mut events1 = Vec::new();
        while let Some(ev) = w1.try_recv() {
            events1.push(ev);
        }
        assert_eq!(
            events1.len(),
            4,
            "expected Online, 2 messages, Exit: {events1:?}"
        );
        assert!(
            matches!(events1[0], WorkerEvent::Online { .. }),
            "{events1:?}"
        );
        assert!(
            matches!(&events1[1], WorkerEvent::Message { value: WorkerValue::String(s), .. } if s == "first"),
            "{events1:?}"
        );
        assert!(
            matches!(&events1[2], WorkerEvent::Message { value: WorkerValue::String(s), .. } if s == "second"),
            "{events1:?}"
        );
        assert!(
            matches!(events1[3], WorkerEvent::Exit { code: 0, .. }),
            "{events1:?}"
        );

        // Exercise recv_timeout after the worker has completely finished.
        let mut w2 = spawn_worker(
            &budget,
            group,
            V8WorkerSpawn {
                entry: WorkerEntry::Eval(source.to_owned()),
                worker_data: WorkerValue::Undefined,
                name: "order-recv-timeout".into(),
                memory_limit: None,
                node_globals: false,
                host_enabled: true,
                depth: 1,
            },
        )
        .expect("spawn ordered worker 2");
        while !w2.is_finished() {
            std::thread::yield_now();
        }
        w2.shutdown().expect("join ordered worker 2");
        let mut events2 = Vec::new();
        while let Some(ev) = w2.recv_timeout(EVENT_TIMEOUT) {
            let done = matches!(ev, WorkerEvent::Exit { .. });
            events2.push(ev);
            if done {
                break;
            }
        }
        assert_eq!(
            events2.len(),
            4,
            "expected Online, 2 messages, Exit: {events2:?}"
        );
        assert!(
            matches!(events2[0], WorkerEvent::Online { .. }),
            "{events2:?}"
        );
        assert!(
            matches!(&events2[1], WorkerEvent::Message { value: WorkerValue::String(s), .. } if s == "first"),
            "{events2:?}"
        );
        assert!(
            matches!(&events2[2], WorkerEvent::Message { value: WorkerValue::String(s), .. } if s == "second"),
            "{events2:?}"
        );
        assert!(
            matches!(events2[3], WorkerEvent::Exit { code: 0, .. }),
            "{events2:?}"
        );
    }

    #[test]
    fn wire_to_tree_expanded_byte_cap_surfaces_error_and_literal_wire_prefix_survives() {
        let budget = WorkerBudget::new();
        let group = WorkerGroupState::new();
        let source = r#"
            import { parentPort } from "node:worker_threads";
            parentPort.postMessage('vaeljs-worker-wire-v1:{"v":1}');
            const leaf = new Uint8Array(1024 * 1024);
            const refs = new Array(80).fill(leaf);
            parentPort.postMessage(refs);
            parentPort.close();
        "#;
        let mut worker = spawn_worker(
            &budget,
            group,
            V8WorkerSpawn {
                entry: WorkerEntry::Eval(source.to_owned()),
                worker_data: WorkerValue::Undefined,
                name: "wire-expanded-cap".into(),
                memory_limit: None,
                node_globals: false,
                host_enabled: true,
                depth: 1,
            },
        )
        .expect("spawn wire cap worker");

        assert!(matches!(next_event(&worker), WorkerEvent::Online { .. }));
        assert_eq!(
            next_event(&worker),
            WorkerEvent::Message {
                thread_id: worker.thread_id(),
                value: WorkerValue::String("vaeljs-worker-wire-v1:{\"v\":1}".to_owned()),
            }
        );
        match next_event(&worker) {
            WorkerEvent::Error { name, .. } => assert_eq!(name, "DataCloneError"),
            other => panic!("expected DataCloneError from wire_to_tree cap, got {other:?}"),
        }
        assert!(matches!(
            next_event(&worker),
            WorkerEvent::Exit { code: 0, .. }
        ));
        worker.shutdown().expect("join wire cap worker");
    }

    #[test]
    fn poisoned_listener_count_and_promise_resolve_still_reap_worker_slots() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        let script = format!(
            r#"
            import {{ Worker }} from "node:worker_threads";
            Promise.resolve = () => {{
                throw new Error("poisoned Promise.resolve");
            }};
            for (let i = 0; i < {total}; i += 1) {{
                const worker = new Worker(
                    `import {{ parentPort }} from "node:worker_threads"; parentPort.postMessage(1); parentPort.close();`,
                    {{ eval: true }},
                );
                worker.listenerCount = () => {{
                    throw new Error("poisoned listenerCount");
                }};
                const exited = new Promise((resolve) => worker.once("exit", resolve));
                if ((await exited) !== 0) throw new Error("unexpected exit code");
            }}
            "#,
            total = MAX_ACTIVE_WORKERS + 2
        );
        runtime.run_source("poisoned-reap.mjs", &script).expect(
            "poisoned Promise.resolve and listenerCount must still reap native worker records",
        );
    }

    #[test]
    fn effective_v8_eight_mib_floor_and_clamping_are_reported() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_source(
                "v8-floor-limits.mjs",
                r#"
                import { Worker } from "node:worker_threads";

                // 1 MiB request is clamped to V8's 8 MiB floor (`MIN_V8_HEAP_LIMIT_BYTES`).
                // With the current bootstrap footprint, it must report `8` on
                // worker.resourceLimits and fail cleanly with heap limit exceeded + exit(1)
                // rather than silently dropping or widening the limit.
                const low = new Worker(
                    `
                    import { parentPort, resourceLimits } from "node:worker_threads";
                    parentPort.postMessage(resourceLimits.maxOldGenerationSizeMb);
                    parentPort.close();
                    `,
                    { eval: true, resourceLimits: { maxOldGenerationSizeMb: 1 } },
                );
                if (low.resourceLimits.maxOldGenerationSizeMb !== 8) {
                    throw new Error(`expected parent 8 MiB floor, got ${low.resourceLimits.maxOldGenerationSizeMb}`);
                }
                const [lowErr, lowExit] = await Promise.all([
                    new Promise((resolve) => low.once("error", resolve)),
                    new Promise((resolve) => low.once("exit", resolve)),
                ]);
                if (!lowErr || !/heap memory limit exceeded/i.test(String(lowErr.message))) {
                    throw new Error(`expected enforced 8 MiB heap limit error, got ${lowErr}`);
                }
                if (lowExit !== 1) {
                    throw new Error(`expected exit(1) on enforced 8 MiB floor OOM, got ${lowExit}`);
                }

                // A 24 MiB worker runs normally, reports 24 MiB inside both parent and child,
                // clamps larger nested requests down to 24 MiB, and clamps sub-floor requests up to 8 MiB.
                // 16 MiB no longer suffices: URLPattern + ReadableStreamBYOBRequest + WebSocket
                // increased V8's default built-in bootstrap footprint, and this worker also
                // spawns two nested workers, so it OOMs during bootstrap at 16 MiB.
                const capped = new Worker(
                    `
                    import { Worker, parentPort, resourceLimits } from "node:worker_threads";
                    const nestedLow = new Worker(
                        "while (true) {}",
                        { eval: true, resourceLimits: { maxOldGenerationSizeMb: 2 } },
                    );
                    const nestedLowLimit = nestedLow.resourceLimits.maxOldGenerationSizeMb;
                    const [nestedLowErr, nestedLowExit] = await Promise.all([
                        new Promise((resolve) => nestedLow.once("error", resolve)),
                        new Promise((resolve) => nestedLow.once("exit", resolve)),
                    ]);
                    if (nestedLowExit !== 1 || !nestedLowErr) {
                        throw new Error("nested sub-floor worker should fail cleanly");
                    }

                    const nestedHigh = new Worker(
                        "import { parentPort, resourceLimits } from 'node:worker_threads'; parentPort.postMessage(resourceLimits.maxOldGenerationSizeMb); parentPort.close();",
                        { eval: true, resourceLimits: { maxOldGenerationSizeMb: 64 } },
                    );
                    const nestedHighExited = new Promise((resolve) => nestedHigh.once("exit", resolve));
                    const highMb = await new Promise((r, j) => {
                        nestedHigh.once("message", r);
                        nestedHigh.once("error", j);
                    });
                    await nestedHighExited;
                    parentPort.postMessage({
                        own: resourceLimits.maxOldGenerationSizeMb,
                        lowMb: nestedLowLimit,
                        highMb,
                    });
                    parentPort.close();
                    `,
                    { eval: true, resourceLimits: { maxOldGenerationSizeMb: 24 } },
                );
                if (capped.resourceLimits.maxOldGenerationSizeMb !== 24) {
                    throw new Error(`expected parent 24 MiB limit, got ${capped.resourceLimits.maxOldGenerationSizeMb}`);
                }
                const cappedExited = new Promise((resolve) => capped.once("exit", resolve));
                const clamped = await new Promise((resolve, reject) => {
                    capped.once("message", resolve);
                    capped.once("error", reject);
                });
                if (clamped.own !== 24 || clamped.lowMb !== 8 || clamped.highMb !== 24) {
                    throw new Error(`unexpected clamped limits: ${JSON.stringify(clamped)}`);
                }
                await cappedExited;

                // A worker that can start at 24 MiB still runs with that limit.
                // Allocate incrementally so this exercises the terminating
                // callback, not V8's separate monolithic allocation path.
                // 512 * 16_384 elements deterministically hits OOM at 24 MiB.
                const growth = new Worker(
                    "const live = []; for (let i = 0; i < 512; i++) live.push(Array(16_384).fill(i));",
                    { eval: true, resourceLimits: { maxOldGenerationSizeMb: 24 } },
                );
                let growthError;
                growth.once("error", (err) => { growthError = err; });
                const growthExit = await new Promise((resolve) => growth.once("exit", resolve));
                if (growthExit !== 1 || !/heap memory limit exceeded/i.test(String(growthError?.message))) {
                    throw new Error(`expected enforced 24 MiB guest heap limit, got ${growthExit} / ${growthError}`);
                }
                "#,
            )
            .expect("effective V8 8 MiB floor test");
    }

    #[test]
    fn parent_builtin_override_is_not_restored_in_child_worker() {
        let env_override = HostModule::new("vael:os/env")
            .allow_override_builtin(true)
            .with_sync_fn("ping", |_, _| Ok(HostValue::from("host-override")));
        let cron_override = HostModule::new("vael:cron")
            .allow_override_builtin(true)
            .with_sync_fn("ping", |_, _| Ok(HostValue::from("cron-override")));
        let mut runtime = Runtime::with_options(
            RuntimeOptions::new()
                .with_worker_host(true)
                .with_host_module(env_override)
                .with_host_module(cron_override),
        )
        .expect("runtime with builtin overrides");
        runtime
            .run_source(
                "builtin-override-child.mjs",
                r#"
                import { ping } from "vael:os/env";
                import { Worker } from "node:worker_threads";

                if (ping() !== "host-override") {
                    throw new Error("parent did not see host module override");
                }
                const parentList = Vael.getBuiltInModulesList();
                if (!parentList.includes("vael:os/env") || Vael.getBuiltInModule("vael:os/env")?.ping?.() !== "host-override") {
                    throw new Error("parent Vael registry lost host module override");
                }

                const child = new Worker(
                    `
                    import { parentPort } from "node:worker_threads";
                    let envErr = null;
                    try {
                        await import("vael:os/env");
                    } catch (error) {
                        envErr = String(error && error.message ? error.message : error);
                    }
                    let cronErr = null;
                    try {
                        await import("vael:cron");
                    } catch (error) {
                        cronErr = String(error && error.message ? error.message : error);
                    }
                    const list = Vael.getBuiltInModulesList();
                    parentPort.postMessage({
                        envErr,
                        cronErr,
                        vaelEnvInRegistry: typeof Vael.getBuiltInModule("vael:os/env"),
                        vaelCronInRegistry: typeof Vael.getBuiltInModule("vael:cron"),
                        envListed: list.includes("vael:os/env"),
                        cronListed: list.includes("vael:cron"),
                    });
                    parentPort.close();
                    `,
                    { eval: true },
                );
                const childExited = new Promise((resolve) => child.once("exit", resolve));
                const report = await new Promise((resolve, reject) => {
                    child.once("message", resolve);
                    child.once("error", reject);
                });
                if (!report.envErr || !report.cronErr) {
                    throw new Error(`overridden builtin was silently restored: ${JSON.stringify(report)}`);
                }
                if (report.vaelEnvInRegistry !== "undefined" || report.vaelCronInRegistry !== "undefined") {
                    throw new Error(`overridden builtin leaked into Vael registry: ${JSON.stringify(report)}`);
                }
                if (report.envListed || report.cronListed) {
                    throw new Error(`overridden builtin stayed in Vael.builtInModuleList: ${JSON.stringify(report)}`);
                }
                await childExited;
                "#,
            )
            .expect("parent builtin overrides must stay blocked in child workers");
    }

    #[test]
    fn confined_cjs_caller_and_directory_entrypoint_are_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cjs_entry = dir.path().join("confined.cjs");
        std::fs::write(
            &cjs_entry,
            r#"
            const { Worker } = require("node:worker_threads");
            let caught = null;
            try {
                new Worker("1 + 1", { eval: true });
            } catch (error) {
                caught = error && error.code ? error.code : String(error);
            }
            if (caught !== "ERR_ACCESS_DENIED") {
                throw new Error("confined CJS spawned a worker: " + caught);
            }
            "#,
        )
        .expect("write cjs");
        Runtime::with_options(
            RuntimeOptions::new()
                .with_local_cjs_root(dir.path())
                .with_worker_host(true),
        )
        .expect("cjs runtime")
        .run_cjs_file(&cjs_entry)
        .expect("confined CJS worker spawn must fail with ERR_ACCESS_DENIED");

        let budget = WorkerBudget::new();
        let group = WorkerGroupState::new();
        let mut worker = spawn_worker(
            &budget,
            group,
            V8WorkerSpawn {
                entry: WorkerEntry::File(dir.path().to_string_lossy().into_owned()),
                worker_data: WorkerValue::Undefined,
                name: "dir-entry".into(),
                memory_limit: None,
                node_globals: false,
                host_enabled: false,
                depth: 1,
            },
        )
        .expect("spawn_worker reports entry failure asynchronously");
        assert!(matches!(next_event(&worker), WorkerEvent::Online { .. }));
        match next_event(&worker) {
            WorkerEvent::Error { message, .. } => assert!(
                message.contains("regular file"),
                "unexpected directory entrypoint error: {message}"
            ),
            other => panic!("expected regular-file error for directory entrypoint, got {other:?}"),
        }
        assert!(matches!(
            next_event(&worker),
            WorkerEvent::Exit { code: 1, .. }
        ));
        worker.shutdown().expect("join rejected directory worker");
    }

    #[test]
    fn worker_inherits_stdout_sink_and_force_tty() {
        // NWT-01: worker output (console + process.stdout) stays inside
        // the embedder's captured sinks, including the forced-TTY policy.
        let sink = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let mut runtime = Runtime::with_options(
            RuntimeOptions::new()
                .with_worker_host(true)
                .with_stdout(std::sync::Arc::clone(&sink))
                .with_force_tty(true),
        )
        .expect("sink runtime");
        runtime
            .run_source(
                "worker-io-sinks.mjs",
                r#"
                import { Worker } from "node:worker_threads";
                import process from "node:process";
                const worker = new Worker(`
                    import { parentPort } from "node:worker_threads";
                    import process from "node:process";
                    console.log("marker-from-worker");
                    parentPort.postMessage(process.stdout.isTTY === true);
                    parentPort.close();
                `, { eval: true });
                const isTty = await new Promise((resolve, reject) => {
                    worker.once("message", resolve);
                    worker.once("error", reject);
                });
                if (isTty !== true) throw new Error("worker did not inherit force_tty");
                const code = await new Promise((resolve) => worker.once("exit", resolve));
                if (code !== 0) throw new Error(`worker exit ${code}`);
                "#,
            )
            .expect("worker io sink inheritance");
        let captured = sink.lock().unwrap_or_else(|err| err.into_inner());
        let text = String::from_utf8_lossy(&captured);
        assert!(
            text.contains("marker-from-worker"),
            "worker console output bypassed the embedder sink: {text:?}"
        );
    }

    #[test]
    fn esm_caller_spawns_worker_after_loading_confined_cjs() {
        // NWT-09: loading a confined CJS module must not poison later
        // worker spawns from ordinary ESM code (sync or deferred),
        // while a spawn attempted from inside the CJS module itself
        // stays denied.
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("helper.cjs"),
            r#"
            const { Worker } = require("node:worker_threads");
            exports.value = 42;
            exports.trySpawn = () => {
                try {
                    new Worker("1 + 1", { eval: true });
                    return "spawned";
                } catch (error) {
                    return error && error.code ? error.code : String(error);
                }
            };
            "#,
        )
        .expect("write helper cjs");
        let main = dir.path().join("main.mjs");
        std::fs::write(
            &main,
            r#"
            import { Worker } from "node:worker_threads";
            import { createRequire } from "node:module";
            const requireFn = createRequire(import.meta.url);
            const helper = requireFn("./helper.cjs");
            if (helper.value !== 42) throw new Error("helper.cjs did not load");
            const fromCjs = helper.trySpawn();
            if (fromCjs !== "ERR_ACCESS_DENIED") {
                throw new Error("confined CJS spawn not denied: " + fromCjs);
            }
            const workerSource = `
                import { parentPort } from "node:worker_threads";
                parentPort.postMessage("alive");
                parentPort.close();
            `;
            const first = new Worker(workerSource, { eval: true });
            const firstMessage = await new Promise((resolve, reject) => {
                first.once("message", resolve);
                first.once("error", reject);
            });
            if (firstMessage !== "alive") throw new Error("bad first worker message");
            const firstCode = await new Promise((resolve) => first.once("exit", resolve));
            if (firstCode !== 0) throw new Error(`first worker exit ${firstCode}`);
            await new Promise((resolve) => setTimeout(resolve, 5));
            const second = new Worker(workerSource, { eval: true });
            const secondCode = await new Promise((resolve) => second.once("exit", resolve));
            if (secondCode !== 0) throw new Error(`second worker exit ${secondCode}`);
            "#,
        )
        .expect("write main mjs");
        let mut runtime = Runtime::with_options(
            RuntimeOptions::new()
                .with_local_cjs_root(dir.path())
                .with_worker_host(true),
        )
        .expect("esm+cjs runtime");
        runtime
            .run_file(&main)
            .expect("ESM spawns after confined CJS load must succeed");
    }

    #[test]
    fn confined_cjs_trampoline_vm_and_spoofed_name_spawns_stay_denied() {
        // R2 C1 (V8): a confined CJS module cannot launder a spawn
        // through an unconfined ESM trampoline, vm.compileFunction /
        // vm.runInThisContext code, or a forged function name. The
        // direct ESM spawn afterwards still succeeds.
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("helper.cjs"),
            r#"
            const { Worker } = require("node:worker_threads");
            exports.value = 42;
            exports.spawnViaEsm = (spawnFn) => {
                try { spawnFn(); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            exports.trySpawnViaVm = () => {
                try {
                    const vm = require("node:vm");
                    const compiled = vm.compileFunction(
                        "return new Worker('1 + 1', { eval: true });",
                        ["Worker"],
                        { filename: "vm-spawn.mjs" },
                    );
                    compiled(Worker);
                    return "spawned";
                } catch (error) {
                    return error && error.code ? error.code : String(error);
                }
            };
            exports.trySpawnViaRunInThisContext = () => {
                try {
                    const vm = require("node:vm");
                    vm.runInThisContext("globalThis.__vaelSpawnProbe = typeof Worker;");
                    return "spawned";
                } catch (error) {
                    return error && error.code ? error.code : String(error);
                }
            };
            const spoof = () => {
                try { new Worker("1 + 1", { eval: true }); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            Object.defineProperty(spoof, "name", {
                value: "f (file:///ok.mjs:1:1)\n    at g",
            });
            exports.trySpawnSpoofedName = spoof;
            // R3 C1/C2 (V8): C trampolines and deep ESM recursion.
            exports.spawnViaMap = (spawnFn) => {
                try { [0].map(spawnFn); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            exports.spawnViaReflectApply = (spawnFn) => {
                try { Reflect.apply(spawnFn, null, []); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            exports.spawnViaCall = (spawnFn) => {
                try { spawnFn.call(null); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            "#,
        )
        .expect("write helper cjs");
        let main = dir.path().join("main.mjs");
        std::fs::write(
            &main,
            r#"
            import { Worker } from "node:worker_threads";
            import { createRequire } from "node:module";
            const requireFn = createRequire(import.meta.url);
            const helper = requireFn("./helper.cjs");
            if (helper.value !== 42) throw new Error("helper.cjs did not load");
            const viaEsm = helper.spawnViaEsm(() => new Worker("1 + 1", { eval: true }));
            if (viaEsm !== "ERR_ACCESS_DENIED") {
                throw new Error("ESM trampoline spawn not denied: " + viaEsm);
            }
            const viaVm = helper.trySpawnViaVm();
            if (viaVm !== "ERR_ACCESS_DENIED") {
                throw new Error("vm.compileFunction spawn not denied: " + viaVm);
            }
            const spoofed = helper.trySpawnSpoofedName();
            if (spoofed !== "ERR_ACCESS_DENIED") {
                throw new Error("spoofed-name spawn not denied: " + spoofed);
            }
            const trampolineSpawn = () => new Worker("1 + 1", { eval: true });
            const viaMap = helper.spawnViaMap(trampolineSpawn);
            if (viaMap !== "ERR_ACCESS_DENIED") {
                throw new Error("[0].map trampoline spawn not denied: " + viaMap);
            }
            const viaReflect = helper.spawnViaReflectApply(trampolineSpawn);
            if (viaReflect !== "ERR_ACCESS_DENIED") {
                throw new Error("Reflect.apply trampoline spawn not denied: " + viaReflect);
            }
            const viaCall = helper.spawnViaCall(trampolineSpawn);
            if (viaCall !== "ERR_ACCESS_DENIED") {
                throw new Error(".call trampoline spawn not denied: " + viaCall);
            }
            // R3 C1: 130-frame ESM recursion from confined CJS hits
            // the inspection cap and fails closed.
            const dive = (n) => {
                if (n > 0) return dive(n - 1);
                return helper.spawnViaEsm(() => new Worker("1 + 1", { eval: true }));
            };
            const viaDeep = dive(130);
            if (viaDeep !== "ERR_ACCESS_DENIED") {
                throw new Error("deep ESM recursion spawn not denied: " + viaDeep);
            }
            const worker = new Worker("1 + 1", { eval: true });
            const code = await new Promise((resolve) => worker.once("exit", resolve));
            if (code !== 0) throw new Error(`direct ESM spawn exit ${code}`);
            "#,
        )
        .expect("write main mjs");
        let mut runtime = Runtime::with_options(
            RuntimeOptions::new()
                .with_local_cjs_root(dir.path())
                .with_worker_host(true),
        )
        .expect("esm+cjs runtime");
        runtime
            .run_file(&main)
            .expect("confined trampoline/vm/spoof spawns must stay denied; ESM spawn succeeds");
    }

    #[test]
    fn polluted_object_prototype_get_on_error_event_still_delivers_exit_and_reaps() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_source(
                "polluted-proto-error-exit.mjs",
                r#"
                import { Worker } from "node:worker_threads";

                Object.defineProperty(Object.prototype, "get", {
                    configurable: true,
                    get() {
                        throw new Error("polluted Object.prototype.get");
                    },
                });
                const worker = new Worker('throw new Error("boom");', {
                    eval: true,
                    env: Object.create(null),
                });
                let sawError = false;
                worker.once("error", (err) => {
                    sawError = err && err.message && err.message.includes("boom");
                });
                const code = await new Promise((resolve) => worker.once("exit", resolve));
                if (!sawError || code !== 1) {
                    throw new Error(`expected error and exit 1, got sawError=${sawError} code=${code}`);
                }
                // Confirm host table still accepts subsequent spawns cleanly.
                const followUp = new Worker('1 + 1', {
                    eval: true,
                    env: Object.create(null),
                });
                const code2 = await new Promise((resolve) => followUp.once("exit", resolve));
                if (code2 !== 0) {
                    throw new Error(`followUp worker exited ${code2}`);
                }
                "#,
            )
            .expect("polluted prototype error event must not prevent exit or reaping");
    }

    #[test]
    fn non_detachable_wasm_buffer_rejected_before_commit_on_v8() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_source(
                "non-detachable-wasm-buffer.mjs",
                r#"
                import { Worker } from "node:worker_threads";

                const mem = new WebAssembly.Memory({ initial: 1 });
                let spawnRejected = false;
                try {
                    new Worker('throw new Error("must-not-run");', {
                        eval: true,
                        transferList: [mem.buffer],
                    });
                } catch (err) {
                    spawnRejected = err && err.name === "DataCloneError";
                }
                if (!spawnRejected) {
                    throw new Error("non-detachable WebAssembly.Memory.buffer must fail spawn before commit");
                }
                const worker = new Worker('import { parentPort } from "node:worker_threads"; parentPort.on("message", () => {}); parentPort.close();', { eval: true });
                let postRejected = false;
                try {
                    worker.postMessage({ buf: mem.buffer }, [mem.buffer]);
                } catch (err) {
                    postRejected = err && err.name === "DataCloneError";
                }
                if (!postRejected) {
                    throw new Error("non-detachable WebAssembly.Memory.buffer must fail postMessage");
                }
                const code = await new Promise((resolve) => worker.once("exit", resolve));
                if (code !== 0) throw new Error(`unexpected worker exit ${code}`);
                "#,
            )
            .expect("non-detachable buffer rejection");
    }

    #[test]
    fn child_worker_disables_cjs_and_deep_cjs_stack_cannot_bypass_denial() {
        let dir = tempfile::tempdir().expect("tempdir");
        let deep_cjs = dir.path().join("deep.cjs");
        std::fs::write(
            &deep_cjs,
            r#"
            const { Worker } = require("node:worker_threads");
            function dive(n) {
                if (n > 0) return dive(n - 1);
                return new Worker("1 + 1", { eval: true });
            }
            let caught = null;
            try {
                dive(140);
            } catch (error) {
                caught = error && error.code ? error.code : String(error);
            }
            if (caught !== "ERR_ACCESS_DENIED") {
                throw new Error("deep confined CJS stack bypassed worker denial: " + caught);
            }
            "#,
        )
        .expect("write deep cjs");
        Runtime::with_options(
            RuntimeOptions::new()
                .with_local_cjs_root(dir.path())
                .with_worker_host(true),
        )
        .expect("cjs runtime")
        .run_cjs_file(&deep_cjs)
        .expect("deep CJS stack must remain denied");

        // Confirm V8 child worker keeps npm CJS disabled (`with_npm_cjs(false)`).
        let mut parent = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("parent runtime");
        parent
            .run_source(
                "child-no-cjs.mjs",
                r#"
                import { Worker } from "node:worker_threads";
                const worker = new Worker(
                    `
                    import { parentPort } from "node:worker_threads";
                    import { createRequire } from "node:module";
                    let errCode = null;
                    try {
                        const req = createRequire(import.meta.url);
                        req("./nonexistent.cjs");
                    } catch (err) {
                        errCode = err && err.code ? err.code : String(err);
                    }
                    parentPort.postMessage(errCode);
                    parentPort.close();
                    `,
                    { eval: true },
                );
                const workerExited = new Promise((resolve) => worker.once("exit", resolve));
                const msg = await new Promise((resolve) => worker.once("message", resolve));
                if (!msg) throw new Error("expected CJS failure in child worker");
                const code = await workerExited;
                if (code !== 0) throw new Error(`unexpected child exit ${code}`);
                "#,
            )
            .expect("child worker CJS disabled check");
    }

    #[cfg(unix)]
    #[test]
    fn unix_fifo_entrypoint_is_rejected_without_blocking() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fifo = dir.path().join("entry.mjs");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("invoke mkfifo");
        assert!(status.success(), "mkfifo failed");

        let budget = WorkerBudget::new();
        let group = WorkerGroupState::new();
        let started = std::time::Instant::now();
        let mut worker = spawn_worker(
            &budget,
            group,
            V8WorkerSpawn {
                entry: WorkerEntry::File(fifo.to_string_lossy().into_owned()),
                worker_data: WorkerValue::Undefined,
                name: "fifo-entry".into(),
                memory_limit: None,
                node_globals: false,
                host_enabled: false,
                depth: 1,
            },
        )
        .expect("spawn_worker starts cleanly");
        assert!(matches!(next_event(&worker), WorkerEvent::Online { .. }));
        match next_event(&worker) {
            WorkerEvent::Error { message, .. } => assert!(
                message.contains("regular file"),
                "unexpected FIFO error: {message}"
            ),
            other => panic!("expected regular-file error for FIFO, got {other:?}"),
        }
        assert!(matches!(
            next_event(&worker),
            WorkerEvent::Exit { code: 1, .. }
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
        worker.shutdown().expect("join rejected FIFO worker");
    }

    #[test]
    fn lazy_worker_threads_import_uses_bootstrap_intrinsics_and_local_port_start_accounting() {
        let mut rt = Runtime::new().expect("default isolate runtime");
        rt.run_source(
            "lazy-bootstrap-tamper.mjs",
            r#"
            const NativeSetTimeout = globalThis.setTimeout;
            const NativePromise = Promise;
            const NativeThen = Promise.prototype.then;
            const origCharCodeAt = String.prototype.charCodeAt;
            const origInt32Array = globalThis.Int32Array;
            const origUint8Array = globalThis.Uint8Array;
            const origArrayBuffer = globalThis.ArrayBuffer;
            const origDataView = globalThis.DataView;
            const origAbSlice = ArrayBuffer.prototype.slice;
            const origSpecies = Object.getOwnPropertyDescriptor(origArrayBuffer, Symbol.species);
            const origQueueMicrotask = globalThis.queueMicrotask;
            let tamperHits = 0;

            String.prototype.charCodeAt = function () { tamperHits += 1; throw new Error("poisoned charCodeAt"); };
            globalThis.Int32Array = function () { tamperHits += 1; throw new Error("poisoned Int32Array"); };
            globalThis.Uint8Array = function () { tamperHits += 1; throw new Error("poisoned Uint8Array"); };
            globalThis.ArrayBuffer = function () { tamperHits += 1; throw new Error("poisoned ArrayBuffer"); };
            globalThis.DataView = function () { tamperHits += 1; throw new Error("poisoned DataView"); };
            origAbSlice && (origArrayBuffer.prototype.slice = function () { tamperHits += 1; throw new Error("poisoned slice"); });
            Object.defineProperty(origArrayBuffer, Symbol.species, {
                configurable: true,
                get() { tamperHits += 1; throw new Error("poisoned species"); },
            });
            globalThis.queueMicrotask = function () { tamperHits += 1; throw new Error("poisoned queueMicrotask"); };
            Promise.prototype.then = function () { tamperHits += 1; throw new Error("poisoned Promise.then"); };

            try {
                const {
                    MessageChannel,
                    BroadcastChannel,
                    receiveMessageOnPort,
                } = await import("node:worker_threads");

                // 1. TypedArrays/DataView/ArrayBuffer/strings work with all globals & charCodeAt poisoned.
                const ch = new MessageChannel();
                const i32 = new origInt32Array([11, -22, 33]);
                const dv = new origDataView(new origUint8Array([5, 6, 7, 8]).buffer, 1, 2);
                const delivered = [];
                ch.port2.onmessage = (e) => delivered.push(e.data);
                ch.port1.postMessage({ s: "hello-€-🚀", i32, dv });

                // 2. BroadcastChannel also uses bootstrap scheduler and buffer cloning.
                const bc1 = new BroadcastChannel("tamper-bc");
                const bc2 = new BroadcastChannel("tamper-bc");
                const bcMsgs = [];
                bc2.onmessage = (e) => bcMsgs.push(e.data);
                bc1.postMessage({ text: "broadcast-✨", buf: new origUint8Array([9, 10]) });

                await NativeThen.call(new NativePromise((r) => NativeSetTimeout(r, 15)), () => {});
                if (delivered.length !== 1 || delivered[0].s !== "hello-€-🚀") {
                    throw new Error("local MessagePort tamper delivery mismatch");
                }
                if (!(delivered[0].i32 instanceof origInt32Array) || delivered[0].i32[1] !== -22) {
                    throw new Error("Int32Array clone under tamper mismatch");
                }
                if (!(delivered[0].dv instanceof origDataView) || delivered[0].dv.getUint8(1) !== 7) {
                    throw new Error("DataView clone under tamper mismatch");
                }
                if (bcMsgs.length !== 1 || bcMsgs[0].text !== "broadcast-✨" || bcMsgs[0].buf[1] !== 10) {
                    throw new Error("BroadcastChannel tamper delivery mismatch");
                }
                ch.port1.close();
                ch.port2.close();
                bc1.close();
                bc2.close();

                // 3. Local MessagePort.start() keeps queued count/bytes charged until actual delivery,
                //    and synchronous receiveMessageOnPort() drains cleanly without duplicate delivery.
                const startedCh = new MessageChannel();
                const receivedAsync = [];
                startedCh.port2.addEventListener("message", (e) => receivedAsync.push(e.data));
                startedCh.port2.start();
                for (let i = 0; i < 1024; i += 1) {
                    startedCh.port1.postMessage(i);
                }
                let queueFullErr = null;
                try {
                    startedCh.port1.postMessage(1024);
                } catch (err) {
                    queueFullErr = err;
                }
                if (!queueFullErr || queueFullErr.code !== "ERR_WORKER_MESSAGE_QUEUE_FULL") {
                    throw new Error("expected 1024-queue limit to hold synchronously after start()");
                }
                const drainedSync = [];
                for (let i = 0; i < 300; i += 1) {
                    const rec = receiveMessageOnPort(startedCh.port2);
                    if (!rec || rec.message !== i) {
                        throw new Error("expected receiveMessageOnPort sync drain order");
                    }
                    drainedSync.push(rec.message);
                }
                await NativeThen.call(new NativePromise((r) => NativeSetTimeout(r, 20)), () => {});
                if (drainedSync.length !== 300 || receivedAsync.length !== 724 || receivedAsync[0] !== 300) {
                    throw new Error(
                        `duplicate or missing delivery: sync=${drainedSync.length} async=${receivedAsync.length} first=${receivedAsync[0]}`,
                    );
                }
                // Check byte budget refund when draining started port synchronously (~16 MiB total budget).
                const eightMiB = new origUint8Array(8 * 1024 * 1024 - 1024);
                startedCh.port1.postMessage(eightMiB);
                startedCh.port1.postMessage(eightMiB);
                let byteFullErr = null;
                try {
                    startedCh.port1.postMessage(new origUint8Array(4096));
                } catch (err) {
                    byteFullErr = err;
                }
                if (!byteFullErr || byteFullErr.code !== "ERR_WORKER_MESSAGE_QUEUE_FULL") {
                    throw new Error("expected 16 MiB byte limit to hold synchronously after start()");
                }
                const recBig = receiveMessageOnPort(startedCh.port2);
                if (!recBig || recBig.message.byteLength !== 8 * 1024 * 1024 - 1024) {
                    throw new Error("expected big buffer sync drain");
                }
                startedCh.port1.postMessage(eightMiB);
                await NativeThen.call(new NativePromise((r) => NativeSetTimeout(r, 20)), () => {});
                if (receivedAsync.length !== 726) {
                    throw new Error("expected exact delivery count after byte drain: " + receivedAsync.length);
                }
                startedCh.port1.close();
                startedCh.port2.close();

                if (tamperHits !== 0) {
                    throw new Error("poisoned global/intrinsic invoked " + tamperHits + " times");
                }
            } finally {
                String.prototype.charCodeAt = origCharCodeAt;
                globalThis.Int32Array = origInt32Array;
                globalThis.Uint8Array = origUint8Array;
                globalThis.ArrayBuffer = origArrayBuffer;
                globalThis.DataView = origDataView;
                origArrayBuffer.prototype.slice = origAbSlice;
                if (origSpecies) Object.defineProperty(origArrayBuffer, Symbol.species, origSpecies);
                else delete origArrayBuffer[Symbol.species];
                globalThis.queueMicrotask = origQueueMicrotask;
                Promise.prototype.then = NativeThen;
            }
            "#,
        )
        .expect("lazy worker_threads import and local start() accounting must resist intrinsic tampering");

        // Also test host-port wire encode/decode (exercises boot-captured String.prototype.charCodeAt & TypedArray ctors).
        let mut host_rt = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host runtime");
        host_rt
            .run_source(
                "host-wire-bootstrap-tamper.mjs",
                r#"
                const NativeSetTimeout = globalThis.setTimeout;
                const NativePromise = Promise;
                const NativeThen = Promise.prototype.then;
                const origCharCodeAt = String.prototype.charCodeAt;
                const origInt32Array = globalThis.Int32Array;
                const origUint8Array = globalThis.Uint8Array;
                const origArrayBuffer = globalThis.ArrayBuffer;
                const origDataView = globalThis.DataView;
                const origAbSlice = origArrayBuffer.prototype.slice;
                const origSpecies = Object.getOwnPropertyDescriptor(origArrayBuffer, Symbol.species);
                const origQueueMicrotask = globalThis.queueMicrotask;
                let tamperHits = 0;

                String.prototype.charCodeAt = function () { tamperHits += 1; throw new Error("poisoned charCodeAt"); };
                globalThis.Int32Array = function () { tamperHits += 1; throw new Error("poisoned Int32Array"); };
                globalThis.Uint8Array = function () { tamperHits += 1; throw new Error("poisoned Uint8Array"); };
                globalThis.ArrayBuffer = function () { tamperHits += 1; throw new Error("poisoned ArrayBuffer"); };
                globalThis.DataView = function () { tamperHits += 1; throw new Error("poisoned DataView"); };
                origAbSlice && (origArrayBuffer.prototype.slice = function () { tamperHits += 1; throw new Error("poisoned slice"); });
                Object.defineProperty(origArrayBuffer, Symbol.species, {
                    configurable: true,
                    get() { tamperHits += 1; throw new Error("poisoned species"); },
                });
                globalThis.queueMicrotask = function () { tamperHits += 1; throw new Error("poisoned queueMicrotask"); };
                Promise.prototype.then = function () { tamperHits += 1; throw new Error("poisoned Promise.then"); };

                try {
                    const { MessageChannel, receiveMessageOnPort } = await import("node:worker_threads");
                    const ch = new MessageChannel();
                    ch.port1.postMessage({
                        s: "wire-€-✨-\ud800",
                        i32: new origInt32Array([7, -8, 9]),
                        dv: new origDataView(new origUint8Array([1, 2, 3, 4]).buffer, 1, 2),
                    });
                    let got = null;
                    for (let attempt = 0; attempt < 20 && !got; attempt += 1) {
                        got = receiveMessageOnPort(ch.port2);
                        if (!got) await NativeThen.call(new NativePromise((r) => NativeSetTimeout(r, 5)), () => {});
                    }
                    ch.port1.close();
                    ch.port2.close();
                    if (!got || !got.message || got.message.s !== "wire-€-✨-\ud800") {
                        throw new Error("host wire string mismatch");
                    }
                    if (!(got.message.i32 instanceof origInt32Array) || got.message.i32[1] !== -8) {
                        throw new Error("host wire Int32Array mismatch");
                    }
                    if (!(got.message.dv instanceof origDataView) || got.message.dv.getUint8(0) !== 2) {
                        throw new Error("host wire DataView mismatch");
                    }
                    if (tamperHits !== 0) {
                        throw new Error("poisoned global/intrinsic invoked " + tamperHits + " times");
                    }
                } finally {
                    String.prototype.charCodeAt = origCharCodeAt;
                    globalThis.Int32Array = origInt32Array;
                    globalThis.Uint8Array = origUint8Array;
                    globalThis.ArrayBuffer = origArrayBuffer;
                    globalThis.DataView = origDataView;
                    origArrayBuffer.prototype.slice = origAbSlice;
                    if (origSpecies) Object.defineProperty(origArrayBuffer, Symbol.species, origSpecies);
                    else delete origArrayBuffer[Symbol.species];
                    globalThis.queueMicrotask = origQueueMicrotask;
                    Promise.prototype.then = NativeThen;
                }
                "#,
            )
            .expect("host wire encode/decode before worker_threads import must use bootstrap intrinsics");
    }
}
