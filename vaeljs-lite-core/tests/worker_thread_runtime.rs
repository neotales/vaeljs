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

        let env_override = HostModule::new("vael:os/env")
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
                        vaelEnvInRegistry: typeof Vael.getBuiltInModule("vael:os/env"),
                        vaelAssertInRegistry: typeof Vael.getBuiltInModule("vael:assert"),
                        envListed: list.includes("vael:os/env"),
                        assertListed: list.includes("vael:assert"),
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
                if (!report.envErr || !report.assertErr) {
                    throw new Error("overridden builtin was silently restored: " + JSON.stringify(report));
                }
                if (report.vaelEnvInRegistry !== "undefined" || report.vaelAssertInRegistry !== "undefined") {
                    throw new Error("overridden builtin leaked into Vael registry: " + JSON.stringify(report));
                }
                if (report.envListed || report.assertListed) {
                    throw new Error("overridden builtin stayed in Vael.getBuiltInModulesList: " + JSON.stringify(report));
                }
                await childExited;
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
            const workerExited = new Promise((resolve) => worker.once("exit", resolve));
            const report = await new Promise((resolve, reject) => {{
                worker.once("message", resolve);
                worker.once("error", reject);
            }});
            if (report.evalDenied !== "ERR_ACCESS_DENIED" || report.dataDenied !== "ERR_ACCESS_DENIED") {{
                throw new Error("child worker escaped entry policy: " + JSON.stringify(report));
            }}
            const code = await workerExited;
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
        // Debug builds (especially MSVC) need room for native QuickJS frames.
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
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
                        .with_max_stack_size(12 * 1024 * 1024)
                        .with_local_cjs_root(dir.path())
                        .with_worker_host(true),
                )
                .expect("cjs runtime")
                .run_cjs_file(&deep_cjs)
                .expect("deep CJS stack must remain denied");
            })
            .expect("spawn deep-stack test")
            .join()
            .expect("deep-stack test panicked");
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
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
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

            // Before any CJS is loaded, even a truncated unconfined stack succeeds.
            const okWorker = dive(80);
            const okCode = await new Promise((resolve) => okWorker.once("exit", resolve));
            if (okCode !== 0) {
                throw new Error("unexpected unconfined worker exit: " + okCode);
            }

            // Confined CJS invoking an >64-frame (80 or 150) unconfined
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
                        .with_max_stack_size(12 * 1024 * 1024)
                        .with_local_cjs_root(dir.path())
                        .with_worker_host(true),
                )
                .expect("runtime")
                .run_file(&entry_mjs)
                .expect("confined CJS calling deep unconfined helper must fail closed");
            })
            .expect("spawn deep-stack test")
            .join()
            .expect("deep-stack test panicked");
    }

    #[test]
    fn confined_cjs_calling_separate_deep_unconfined_esm_module_is_denied() {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                use vaeljs_lite_core::RuntimeOptions;

                let dir = tempfile::tempdir().expect("tempdir");
                let entry_mjs = dir.path().join("entry.mjs");
                std::fs::write(
                    dir.path().join("helper.mjs"),
                    r#"
            import { Worker } from "node:worker_threads";
            export function deepSpawn(n) {
                if (n > 0) return deepSpawn(n - 1);
                return new Worker("1 + 1", { eval: true });
            }
            "#,
                )
                .expect("write helper.mjs");
                std::fs::write(
                    dir.path().join("caller.cjs"),
                    r#"
            module.exports = function invoke(depth) {
                let caught = null;
                try {
                    globalThis.deepSpawn(depth);
                } catch (err) {
                    caught = err && err.code ? err.code : String(err);
                }
                if (caught !== "ERR_ACCESS_DENIED") {
                    throw new Error("separate ESM helper bypassed denial at depth " + depth + ": " + caught);
                }
            };
            "#,
                )
                .expect("write caller.cjs");
                std::fs::write(
                    &entry_mjs,
                    r#"
            import { deepSpawn } from "./helper.mjs";
            import { createRequire } from "node:module";
            globalThis.deepSpawn = deepSpawn;
            // Only entry.mjs is authorized by createRequire, never helper.mjs.
            const req = createRequire(import.meta.url);
            const invoke = req("./caller.cjs");
            invoke(64);
            invoke(80);
            "#,
                )
                .expect("write entry.mjs");

                Runtime::with_options(
                    RuntimeOptions::new()
                        .with_max_stack_size(12 * 1024 * 1024)
                        .with_local_cjs_root(dir.path())
                        .with_worker_host(true),
                )
                .expect("runtime")
                .run_file(&entry_mjs)
                .expect("confined CJS calling separate deep ESM helper must fail closed");
            })
            .expect("spawn deep-stack test")
            .join()
            .expect("deep-stack test panicked");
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

    #[test]
    fn lazy_worker_threads_import_uses_bootstrap_intrinsics_and_local_port_start_accounting() {
        let mut rt = Runtime::new().expect("default runtime");
        rt.run_source(
            "lazy-bootstrap-tamper.mjs",
            r#"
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
            // Local ports and broadcasts drain on microtasks, not host timers.
            const flushMicrotasks = () => new NativePromise((resolve) =>
                origQueueMicrotask(() => origQueueMicrotask(resolve)));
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

                const ch = new MessageChannel();
                const i32 = new origInt32Array([11, -22, 33]);
                const dv = new origDataView(new origUint8Array([5, 6, 7, 8]).buffer, 1, 2);
                const delivered = [];
                ch.port2.onmessage = (e) => delivered.push(e.data);
                ch.port1.postMessage({ s: "hello-€-🚀", i32, dv });

                const bc1 = new BroadcastChannel("tamper-bc");
                const bc2 = new BroadcastChannel("tamper-bc");
                const bcMsgs = [];
                bc2.onmessage = (e) => bcMsgs.push(e.data);
                bc1.postMessage({ text: "broadcast-✨", buf: new origUint8Array([9, 10]) });

                await NativeThen.call(flushMicrotasks(), () => {});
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
                await NativeThen.call(flushMicrotasks(), () => {});
                if (drainedSync.length !== 300 || receivedAsync.length !== 724 || receivedAsync[0] !== 300) {
                    throw new Error(
                        `duplicate or missing delivery: sync=${drainedSync.length} async=${receivedAsync.length} first=${receivedAsync[0]}`,
                    );
                }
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
                await NativeThen.call(flushMicrotasks(), () => {});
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

        use vaeljs_lite_core::RuntimeOptions;
        let mut host_rt = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host runtime");
        host_rt
            .run_source(
                "host-wire-bootstrap-tamper.mjs",
                r#"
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
                    // Both endpoints are in this isolate: host enqueue is synchronous.
                    const got = receiveMessageOnPort(ch.port2);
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
