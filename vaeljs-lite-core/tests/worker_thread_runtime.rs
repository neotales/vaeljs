//! Phase 1B worker behavior: a `Worker` is a dedicated OS thread that owns a
//! fresh QuickJS runtime, talks to its parent over bounded channels, and can
//! spawn nested workers from the same budget.
//!
//! These are integration tests for the thread/runtime foundation the
//! `node:worker_threads` glue sits on. `worker_threads.rs` keeps the
//! engine-neutral unit tests; this file proves the QuickJS runtime actually
//! runs in that shape, matching `vaeljs-core/tests/worker_thread_runtime.rs`.

#![deny(unsafe_code)]

use std::sync::mpsc;
use std::time::Duration;

const START_TIMEOUT: Duration = Duration::from_secs(120);

fn receive<T>(rx: &mpsc::Receiver<T>, what: &str) -> T {
    rx.recv_timeout(START_TIMEOUT)
        .unwrap_or_else(|_| panic!("{what} did not finish in time"))
}

#[test]
fn quickjs_runtime_runs_on_a_worker_os_thread() {
    let (ready_tx, ready_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut runtime = vaeljs_lite_core::Runtime::new().expect("worker runtime");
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
    // Each worker writes its own key, synchronizes with its siblings, then
    // checks the exact keys the other workers wrote. A sibling leak fails.
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(WORKERS as usize));
    let mut handles = Vec::new();
    for index in 0..WORKERS {
        let done_tx = done_tx.clone();
        let barrier = std::sync::Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            use vaeljs_lite_core::HostValue;
            let mut runtime = vaeljs_lite_core::Runtime::new().expect("worker runtime");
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
        let mut runtime = vaeljs_lite_core::Runtime::new().expect("worker runtime");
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
                Err(vaeljs_lite_core::Error::RuntimeConsumed)
            ),
            "a consumed worker runtime must refuse further entries"
        );
    });
    handle.join().expect("worker thread panicked");
}

#[cfg(feature = "node-compat")]
#[test]
fn node_module_does_not_read_optional_host_callbacks_from_prototype() {
    let mut runtime = vaeljs_lite_core::Runtime::new().expect("node-compatible runtime");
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

#[cfg(feature = "node-compat")]
mod node_compat {
    use std::sync::mpsc;
    use std::time::Duration;

    use vaeljs_lite_core::Runtime;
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
                let vaeljs_lite_core::HostValue::String(answer) = answer else {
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

    #[test]
    fn parent_builtin_override_is_not_restored_in_child_worker() {
        use vaeljs_lite_core::{HostModule, HostValue, RuntimeOptions};

        let env_override = HostModule::new("vael:env")
            .allow_override_builtin(true)
            .with_sync_fn("ping", |_, _| Ok(HostValue::from("host-override")));
        let assert_override = HostModule::new("vael:assert")
            .allow_override_builtin(true)
            .with_sync_fn("ping", |_, _| Ok(HostValue::from("assert-override")));
        let mut runtime = Runtime::with_options(
            RuntimeOptions::new()
                .with_worker_host(true)
                .with_host_module(env_override)
                .with_host_module(assert_override),
        )
        .expect("runtime with builtin overrides");
        runtime
            .run_source(
                "builtin-override-child.mjs",
                r#"
                import { ping } from "vael:env";
                import { Worker } from "node:worker_threads";

                if (ping() !== "host-override") {
                    throw new Error("parent did not see host module override");
                }
                const parentList = Vael.getBuiltInModulesList();
                if (!parentList.includes("vael:env") || Vael.getBuiltInModule("vael:env")?.ping?.() !== "host-override") {
                    throw new Error("parent Vael registry lost host module override");
                }

                const child = new Worker(
                    `
                    import { parentPort } from "node:worker_threads";
                    let envErr = null;
                    try {
                        await import("vael:env");
                    } catch (error) {
                        envErr = String(error && error.message ? error.message : error);
                    }
                    let assertErr = null;
                    try {
                        await import("vael:assert");
                    } catch (error) {
                        assertErr = String(error && error.message ? error.message : error);
                    }
                    const list = Vael.getBuiltInModulesList();
                    parentPort.postMessage({
                        envErr,
                        assertErr,
                        vaelEnvInRegistry: typeof Vael.getBuiltInModule("vael:env"),
                        vaelAssertInRegistry: typeof Vael.getBuiltInModule("vael:assert"),
                        envListed: list.includes("vael:env"),
                        assertListed: list.includes("vael:assert"),
                    });
                    parentPort.close();
                    `,
                    { eval: true },
                );
                const report = await new Promise((resolve, reject) => {
                    child.once("message", resolve);
                    child.once("error", reject);
                });
                if (!report.envErr || !report.assertErr) {
                    throw new Error("overridden builtin was silently restored: " + JSON.stringify(report));
                }
                if (report.vaelEnvInRegistry !== "undefined" || report.vaelAssertInRegistry !== "undefined") {
                    throw new Error("overridden builtin leaked into Vael registry: " + JSON.stringify(report));
                }
                if (report.envListed || report.assertListed) {
                    throw new Error("overridden builtin stayed in Vael.getBuiltInModulesList: " + JSON.stringify(report));
                }
                await new Promise((resolve) => child.once("exit", resolve));
                "#,
            )
            .expect("parent builtin overrides must stay blocked in child workers");
    }

    #[test]
    fn worker_entry_policy_is_inherited_by_child_workers() {
        use vaeljs_lite_core::RuntimeOptions;

        let dir = tempfile::tempdir().expect("tempdir");
        let child_file = dir.path().join("child.mjs");
        std::fs::write(
            &child_file,
            r#"
            import { Worker, parentPort } from "node:worker_threads";
            let evalDenied = null;
            try {
                new Worker("1 + 1", { eval: true });
            } catch (error) {
                evalDenied = error && error.code ? error.code : String(error);
            }
            let dataDenied = null;
            try {
                new Worker("data:text/javascript,1 + 1");
            } catch (error) {
                dataDenied = error && error.code ? error.code : String(error);
            }
            parentPort.postMessage({ evalDenied, dataDenied });
            parentPort.close();
            "#,
        )
        .expect("write child worker");

        let mut runtime = Runtime::with_options(
            RuntimeOptions::new()
                .with_worker_host(true)
                .with_worker_entry_policy(WorkerEntryPolicy {
                    allow_eval: false,
                    allow_file: true,
                    allow_data_url: false,
                    ..WorkerEntryPolicy::deny_all()
                }),
        )
        .expect("policy-configured runtime");
        let source = format!(
            r#"
            import {{ Worker }} from "node:worker_threads";
            let parentEvalDenied = null;
            try {{
                new Worker("1 + 1", {{ eval: true }});
            }} catch (error) {{
                parentEvalDenied = error && error.code ? error.code : String(error);
            }}
            if (parentEvalDenied !== "ERR_ACCESS_DENIED") {{
                throw new Error("parent eval worker was not denied: " + parentEvalDenied);
            }}
            const worker = new Worker({child_path:?});
            const report = await new Promise((resolve, reject) => {{
                worker.once("message", resolve);
                worker.once("error", reject);
            }});
            if (report.evalDenied !== "ERR_ACCESS_DENIED" || report.dataDenied !== "ERR_ACCESS_DENIED") {{
                throw new Error("child worker escaped entry policy: " + JSON.stringify(report));
            }}
            const code = await new Promise((resolve) => worker.once("exit", resolve));
            if (code !== 0) throw new Error("unexpected child exit " + code);
            "#,
            child_path = child_file.to_string_lossy().as_ref(),
        );
        runtime
            .run_source("worker-entry-policy.mjs", &source)
            .expect("entry policy must be enforced across parent and child workers");
    }

    #[test]
    fn confined_cjs_caller_and_directory_entrypoint_are_rejected() {
        use vaeljs_lite_core::RuntimeOptions;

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

        let mut dir_runtime =
            Runtime::with_options(RuntimeOptions::new().with_worker_host(true)).expect("runtime");
        let dir_check = format!(
            r#"
            import {{ Worker }} from "node:worker_threads";
            const worker = new Worker({dir_path:?});
            const [err] = await Promise.all([
                new Promise((resolve) => worker.once("error", resolve)),
                new Promise((resolve) => worker.once("exit", resolve)),
            ]);
            if (!err || !String(err.message).includes("regular file")) {{
                throw new Error("unexpected directory entrypoint error: " + (err && err.message));
            }}
            "#,
            dir_path = dir.path().to_string_lossy().as_ref(),
        );
        dir_runtime
            .run_source("dir-entrypoint.mjs", &dir_check)
            .expect("directory entrypoint must be rejected");
    }

    #[test]
    fn deep_confined_cjs_stack_cannot_bypass_worker_denial() {
        use vaeljs_lite_core::RuntimeOptions;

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
    }

    #[cfg(unix)]
    #[test]
    fn unix_fifo_entrypoint_is_rejected_without_blocking() {
        use vaeljs_lite_core::RuntimeOptions;

        let dir = tempfile::tempdir().expect("tempdir");
        let fifo = dir.path().join("entry.mjs");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("invoke mkfifo");
        assert!(status.success(), "mkfifo failed");

        let mut rt =
            Runtime::with_options(RuntimeOptions::new().with_worker_host(true)).expect("runtime");
        let started = std::time::Instant::now();
        let src = format!(
            r#"
            import {{ Worker }} from "node:worker_threads";
            const worker = new Worker({fifo_path:?});
            const [err, code] = await Promise.all([
                new Promise((resolve) => worker.once("error", resolve)),
                new Promise((resolve) => worker.once("exit", resolve)),
            ]);
            if (code !== 1 || !err || !String(err.message).includes("regular file")) {{
                throw new Error("unexpected FIFO result code=" + code + " err=" + (err && err.message));
            }}
            "#,
            fifo_path = fifo.to_string_lossy().as_ref(),
        );
        rt.run_source("fifo-entrypoint.mjs", &src)
            .expect("FIFO entrypoint must be rejected without blocking");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn confined_cjs_calling_deep_unconfined_helper_is_denied() {
        use vaeljs_lite_core::RuntimeOptions;

        let dir = tempfile::tempdir().expect("tempdir");
        let entry_mjs = dir.path().join("entry.mjs");
        let caller_cjs = dir.path().join("caller.cjs");
        std::fs::write(
            &caller_cjs,
            r#"
            module.exports = function invoke(depth) {
                let caught = null;
                try {
                    globalThis.unconfinedDive(depth);
                } catch (err) {
                    caught = err && err.code ? err.code : String(err);
                }
                if (caught !== "ERR_ACCESS_DENIED") {
                    throw new Error(
                        "confined CJS calling unconfined helper (" + depth + ") bypassed denial: " + caught
                    );
                }
            };
            "#,
        )
        .expect("write caller.cjs");
        std::fs::write(
            &entry_mjs,
            r#"
            import { Worker } from "node:worker_threads";
            import { createRequire } from "node:module";

            function dive(n) {
                if (n > 0) return dive(n - 1);
                return new Worker("1 + 1", { eval: true });
            }
            globalThis.unconfinedDive = dive;

            // Unconfined ESM at 80 frames (< 128 limit) still succeeds.
            const okWorker = dive(80);
            const okCode = await new Promise((resolve) => okWorker.once("exit", resolve));
            if (okCode !== 0) {
                throw new Error("unexpected unconfined worker exit: " + okCode);
            }

            // Confined CJS invoking an >64-frame (80) or >=128-frame (150) unconfined
            // recursive helper must fail closed with ERR_ACCESS_DENIED.
            const req = createRequire(import.meta.url);
            const invoke = req("./caller.cjs");
            invoke(80);
            invoke(150);
            "#,
        )
        .expect("write entry.mjs");

        Runtime::with_options(
            RuntimeOptions::new()
                .with_local_cjs_root(dir.path())
                .with_worker_host(true),
        )
        .expect("runtime")
        .run_file(&entry_mjs)
        .expect("confined CJS calling deep unconfined helper must fail closed");
    }

    #[test]
    fn array_prototype_zero_pollution_does_not_corrupt_wire_decode_or_grant_reclaim() {
        use vaeljs_lite_core::RuntimeOptions;

        let mut rt =
            Runtime::with_options(RuntimeOptions::new().with_worker_host(true)).expect("runtime");
        rt.run_source(
            "wire-proto-zero.mjs",
            r#"
            import { Worker, MessageChannel } from "node:worker_threads";

            Object.defineProperty(Array.prototype, "0", {
                value: 1,
                configurable: true,
                writable: true,
            });
            try {
                // Sparse array elements & unconsumed grant discard must not misread Array.prototype[0].
                const ch = new MessageChannel();
                const worker = new Worker(
                    `
                    import { workerData, parentPort } from "node:worker_threads";
                    if (workerData.arr[0] !== undefined || workerData.arr[1] !== "b") {
                        throw new Error("sparse array decode failed");
                    }
                    workerData.live.postMessage("ok:" + workerData.arr.length);
                    parentPort.postMessage("done");
                    `,
                    {
                        eval: true,
                        workerData: {
                            arr: [, "b"],
                            live: ch.port1,
                        },
                        transferList: [ch.port1],
                    },
                );
                // Re-run transfer of ports directly while Array.prototype[0] is polluted.
                const unused = new MessageChannel();
                const worker2 = new Worker(
                    `
                    import { parentPort, MessageChannel } from "node:worker_threads";
                    const drop = new MessageChannel();
                    parentPort.postMessage("ignored-grants-dropped", [drop.port1]);
                    // Wait for parent ack; by the time parent fires worker2.once("message"),
                    // decodeWorkerMessage() has already discarded unreferenced drop.port1 synchronously.
                    await new Promise((resolve) => parentPort.once("message", resolve));
                    let peerClosed = false;
                    try {
                        drop.port2.postMessage("probe");
                    } catch (err) {
                        if (err && err.code === "ERR_CLOSED_MESSAGE_PORT") {
                            peerClosed = true;
                        } else {
                            throw err;
                        }
                    }
                    drop.port2.close();
                    parentPort.close();
                    if (!peerClosed) {
                        throw new Error("parent decode did not discard unreferenced grant 0 under Array.prototype[0] pollution");
                    }
                    `,
                    {
                        eval: true,
                        workerData: { onlyMeta: "no-grant-referenced" },
                        transferList: [unused.port1],
                    },
                );
                const pMsg1 = new Promise((resolve, reject) => {
                    worker.once("message", resolve);
                    worker.once("error", reject);
                });
                const pChMsg = new Promise((resolve) => ch.port2.once("message", resolve));
                const pExit1 = new Promise((resolve) => worker.once("exit", resolve));
                const pMsg2 = new Promise((resolve, reject) => {
                    worker2.once("message", (msg) => {
                        worker2.postMessage("ack");
                        resolve(msg);
                    });
                    worker2.once("error", reject);
                });
                const pExit2 = new Promise((resolve) => worker2.once("exit", resolve));
                const [msg1, chMsg, c1, msg2, c2] = await Promise.all([
                    pMsg1,
                    pChMsg,
                    pExit1,
                    pMsg2,
                    pExit2,
                ]);
                if (msg1 !== "done" || chMsg !== "ok:2" || msg2 !== "ignored-grants-dropped" || c1 !== 0 || c2 !== 0) {
                    throw new Error("unexpected result: " + JSON.stringify({ msg1, chMsg, msg2, c1, c2 }));
                }
                let rejected = false;
                try {
                    unused.port2.postMessage("should-fail");
                } catch (err) {
                    if (err && err.code === "ERR_CLOSED_MESSAGE_PORT") {
                        rejected = true;
                    } else {
                        throw err;
                    }
                }
                if (!rejected) {
                    throw new Error("discarded unconsumed grant failed to close unused peer under Array.prototype[0] pollution");
                }
                ch.port2.close();
                unused.port2.close();
            } finally {
                delete Array.prototype[0];
            }
            "#,
        )
        .expect("Array.prototype[0] pollution must not affect decode reachability or grant discard");
    }
}
