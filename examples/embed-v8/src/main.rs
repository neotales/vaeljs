//! Standalone Vaelhearth-inspired task runner embedding `vaeljs-core` (V8).
//!
//! Demonstrates:
//! - Sync `Runtime` session methods (`load_file`, `call_function`,
//!   `release_function`) called directly from plain `fn main()` without `tokio`
//! - `HostModule` registration with ESM wrappers (`vael:tasks`), sync + async
//!   host ops (`vael:tools`), and explicit opt-in built-in override (`vael:cron`)
//! - Capturing `JsFunctionHandle` callbacks (`if`, `force`, `run`), invoking
//!   them across multiple turns, and releasing them back to V8
//! - Redirecting `stdout`/`stderr` and enforcing a 128 MiB V8 heap ceiling
//! - Awaiting both async host ops and `vael:db` SQLite queries from TypeScript

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use vaeljs_core::{
    Error, HostError, HostModule, HostValue, JsFunctionHandle, Runtime, RuntimeOptions,
};

const DEFAULT_MEMORY_LIMIT_BYTES: usize = 128 * 1024 * 1024;

/// Thread-safe in-memory buffer for capturing runtime `stdout` / `stderr`.
#[derive(Clone, Default)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedBuffer {
    fn text(&self) -> String {
        let bytes = self.0.lock().expect("buffer lock").clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

impl io::Write for SharedBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("buffer lock").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Task definition captured from JS via `vael:tasks` (`defineTask`).
#[derive(Clone, Debug)]
struct TaskDef {
    name: String,
    if_cb: Option<JsFunctionHandle>,
    force_cb: Option<JsFunctionHandle>,
    run_cb: JsFunctionHandle,
}

/// Cron schedule entry captured by the overridden `vael:cron` host module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledJob {
    /// Task or job identifier passed to `schedule(task, expr)`.
    pub task: String,
    /// Cron expression passed to `schedule(task, expr)`.
    pub expr: String,
}

/// Structured summary returned by [`run_example`] and [`run_example_from_path`].
#[derive(Clone, Debug)]
pub struct RunSummary {
    /// Tasks whose `run(ctx)` callback executed.
    pub executed_tasks: Vec<String>,
    /// Tasks skipped because `if(ctx)` returned `false` and `force(ctx)` was not `true`.
    pub skipped_tasks: Vec<String>,
    /// Tasks executed despite `if(ctx)` returning `false` because `force(ctx)` returned `true`.
    pub forced_tasks: Vec<String>,
    /// Tool names installed via the async `vael:tools` `installTool` host op.
    pub installed_tools: Vec<String>,
    /// Schedules recorded by the overridden `vael:cron` `schedule` host op.
    pub scheduled_jobs: Vec<ScheduledJob>,
    /// Structured return values from each executed task, keyed by task name.
    pub task_results: BTreeMap<String, HostValue>,
    /// Number of captured [`JsFunctionHandle`]s released via `Runtime::release_function`.
    pub released_handles: usize,
    /// Captured standard output emitted by TypeScript (`console.log`, etc.).
    pub stdout: String,
    /// Captured standard error emitted by TypeScript (`console.error`, etc.).
    pub stderr: String,
}

/// Pure-`std` async delay future so `vael:tools` can perform genuine async
/// suspension on `vaeljs-core`'s internal Tokio reactor without this example
/// crate depending on `tokio`.
fn async_delay(duration: Duration) -> impl Future<Output = ()> + Send {
    struct Delay {
        done: Arc<AtomicBool>,
        waker: Arc<Mutex<Option<Waker>>>,
        started: bool,
        duration: Duration,
    }

    impl Future for Delay {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.done.load(Ordering::Acquire) {
                return Poll::Ready(());
            }
            *self.waker.lock().expect("waker lock") = Some(cx.waker().clone());
            if self.done.load(Ordering::Acquire) {
                return Poll::Ready(());
            }
            if !self.started {
                self.started = true;
                let done = Arc::clone(&self.done);
                let waker = Arc::clone(&self.waker);
                let duration = self.duration;
                std::thread::spawn(move || {
                    std::thread::sleep(duration);
                    done.store(true, Ordering::Release);
                    if let Some(w) = waker.lock().expect("waker lock").take() {
                        w.wake();
                    }
                });
            }
            Poll::Pending
        }
    }

    Delay {
        done: Arc::new(AtomicBool::new(false)),
        waker: Arc::new(Mutex::new(None)),
        started: false,
        duration,
    }
}

fn tool_version(name: &str) -> &'static str {
    match name {
        "ripgrep" => "14.1.1",
        "sqlite3" => "3.47.0",
        "cache-sync" => "0.4.2",
        _ => "1.0.0",
    }
}

fn build_tasks_module(tasks: Arc<Mutex<Vec<TaskDef>>>) -> HostModule {
    HostModule::new("vael:tasks")
        .with_sync_fn("registerTask", move |_ctx, args| {
            let Some(HostValue::Object(spec)) = args.into_iter().next() else {
                return Err(HostError::with_code(
                    "TASK_INVALID",
                    "defineTask requires a plain object",
                ));
            };
            let Some(HostValue::String(name)) = spec.get("name").cloned() else {
                return Err(HostError::with_code(
                    "TASK_INVALID",
                    "task.name must be a non-empty string",
                ));
            };
            if name.trim().is_empty() {
                return Err(HostError::with_code(
                    "TASK_INVALID",
                    "task.name cannot be blank",
                ));
            }
            let Some(HostValue::Function(run_cb)) = spec.get("run").cloned() else {
                return Err(HostError::with_code(
                    "TASK_INVALID",
                    "task.run must be a function",
                ));
            };
            let if_cb = match spec.get("if") {
                None | Some(HostValue::Undefined) => None,
                Some(HostValue::Function(handle)) => Some(*handle),
                _ => {
                    return Err(HostError::with_code(
                        "TASK_INVALID",
                        "task.if must be a function when provided",
                    ));
                }
            };
            let force_cb = match spec.get("force") {
                None | Some(HostValue::Undefined) => None,
                Some(HostValue::Function(handle)) => Some(*handle),
                _ => {
                    return Err(HostError::with_code(
                        "TASK_INVALID",
                        "task.force must be a function when provided",
                    ));
                }
            };

            tasks.lock().expect("tasks lock").push(TaskDef {
                name,
                if_cb,
                force_cb,
                run_cb,
            });
            Ok(HostValue::Undefined)
        })
        .with_esm_wrapper(
            r#"
            import * as native from "vael-host-native:vael:tasks";

            export function defineTask(spec) {
                if (!spec || typeof spec !== "object") {
                    throw new TypeError("defineTask requires a task specification object");
                }
                native.registerTask(spec);
            }

            export function isEnv(ctx, expected) {
                return Boolean(ctx && ctx.env === expected);
            }

            export function hasFlag(ctx, flag) {
                return Boolean(ctx && ctx.flags && ctx.flags[flag] === true);
            }

            export function ctxLabel(ctx) {
                if (!ctx || typeof ctx !== "object") {
                    return "unknown";
                }
                return `${String(ctx.env)}:${String(ctx.runId)}`;
            }
            "#,
        )
}

fn build_tools_module(installed_tools: Arc<Mutex<Vec<String>>>) -> HostModule {
    HostModule::new("vael:tools")
        .with_sync_fn("envInfo", |_ctx, _args| {
            let mut info = BTreeMap::new();
            info.insert(
                "os".to_string(),
                HostValue::String(std::env::consts::OS.to_string()),
            );
            info.insert(
                "arch".to_string(),
                HostValue::String(std::env::consts::ARCH.to_string()),
            );
            info.insert(
                "runner".to_string(),
                HostValue::String("vaelhearth-embed-v8".to_string()),
            );
            Ok(HostValue::Object(info))
        })
        .with_async_fn("installTool", move |_ctx, args| {
            let installed = Arc::clone(&installed_tools);
            async move {
                let name = match args.first() {
                    Some(HostValue::String(s)) if !s.trim().is_empty() => s.clone(),
                    _ => {
                        return Err(HostError::with_code(
                            "TOOL_BAD_ARG",
                            "installTool(name) requires a non-empty string",
                        ));
                    }
                };
                async_delay(Duration::from_millis(2)).await;
                installed.lock().expect("installed lock").push(name.clone());

                let mut res = BTreeMap::new();
                res.insert("name".to_string(), HostValue::String(name.clone()));
                res.insert(
                    "version".to_string(),
                    HostValue::String(tool_version(&name).to_string()),
                );
                res.insert(
                    "status".to_string(),
                    HostValue::String("installed".to_string()),
                );
                Ok(HostValue::Object(res))
            }
        })
}

fn build_cron_override_module(scheduled_jobs: Arc<Mutex<Vec<ScheduledJob>>>) -> HostModule {
    HostModule::new("vael:cron")
        .allow_override_builtin(true)
        .with_sync_fn("schedule", move |_ctx, args| {
            let Some(HostValue::String(task)) = args.first().cloned() else {
                return Err(HostError::with_code(
                    "CRON_BAD_ARG",
                    "schedule(task, expr) requires a string task name",
                ));
            };
            let Some(HostValue::String(expr)) = args.get(1).cloned() else {
                return Err(HostError::with_code(
                    "CRON_BAD_ARG",
                    "schedule(task, expr) requires a cron expression string",
                ));
            };

            scheduled_jobs
                .lock()
                .expect("scheduled lock")
                .push(ScheduledJob {
                    task: task.clone(),
                    expr: expr.clone(),
                });

            let mut out = BTreeMap::new();
            out.insert("scheduled".to_string(), HostValue::Bool(true));
            out.insert("task".to_string(), HostValue::String(task));
            out.insert("expr".to_string(), HostValue::String(expr));
            Ok(HostValue::Object(out))
        })
}

fn build_task_context() -> HostValue {
    let mut flags = BTreeMap::new();
    flags.insert("cacheWarm".to_string(), HostValue::Bool(true));
    flags.insert("forceAudit".to_string(), HostValue::Bool(true));

    let mut ctx = BTreeMap::new();
    ctx.insert("env".to_string(), HostValue::String("staging".to_string()));
    ctx.insert(
        "runId".to_string(),
        HostValue::String("run-001".to_string()),
    );
    ctx.insert("flags".to_string(), HostValue::Object(flags));
    HostValue::Object(ctx)
}

fn eval_predicate(
    runtime: &mut Runtime,
    handle: Option<JsFunctionHandle>,
    ctx: &HostValue,
    default_value: bool,
) -> Result<bool, Error> {
    let Some(cb) = handle else {
        return Ok(default_value);
    };
    let val = runtime.call_function(cb, vec![ctx.clone()])?;
    Ok(val.as_bool().unwrap_or(false))
}

fn default_tasks_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tasks.ts")
}

/// Runs the embedded V8 task pipeline against the bundled `tasks.ts` file.
pub fn run_example() -> Result<RunSummary, Error> {
    run_example_from_path(&default_tasks_path())
}

/// Runs the embedded V8 task pipeline against the specified TypeScript/JS file.
pub fn run_example_from_path(tasks_path: &Path) -> Result<RunSummary, Error> {
    let tasks = Arc::new(Mutex::new(Vec::new()));
    let installed_tools = Arc::new(Mutex::new(Vec::new()));
    let scheduled_jobs = Arc::new(Mutex::new(Vec::new()));
    let stdout = SharedBuffer::default();
    let stderr = SharedBuffer::default();

    let options = RuntimeOptions::new()
        .with_host_module(build_tasks_module(Arc::clone(&tasks)))
        .with_host_module(build_tools_module(Arc::clone(&installed_tools)))
        .with_host_module(build_cron_override_module(Arc::clone(&scheduled_jobs)))
        .with_stdout(stdout.clone())
        .with_stderr(stderr.clone())
        .with_memory_limit(DEFAULT_MEMORY_LIMIT_BYTES);

    let mut runtime = Runtime::with_options(options)?;
    let _loaded = runtime.load_file(tasks_path)?;

    let recorded_tasks = tasks.lock().expect("tasks lock").clone();
    let ctx = build_task_context();

    let mut executed_tasks = Vec::new();
    let mut skipped_tasks = Vec::new();
    let mut forced_tasks = Vec::new();
    let mut task_results = BTreeMap::new();
    let mut released_handles = 0_usize;

    for task in &recorded_tasks {
        let should_run = eval_predicate(&mut runtime, task.if_cb, &ctx, true)?;
        let forced = if should_run {
            false
        } else {
            eval_predicate(&mut runtime, task.force_cb, &ctx, false)?
        };

        if should_run || forced {
            let result = runtime.call_function(task.run_cb, vec![ctx.clone()])?;
            executed_tasks.push(task.name.clone());
            if forced {
                forced_tasks.push(task.name.clone());
            }
            task_results.insert(task.name.clone(), result);
        } else {
            skipped_tasks.push(task.name.clone());
        }

        if let Some(cb) = task.if_cb
            && runtime.release_function(cb)
        {
            released_handles += 1;
        }
        if let Some(cb) = task.force_cb
            && runtime.release_function(cb)
        {
            released_handles += 1;
        }
        if runtime.release_function(task.run_cb) {
            released_handles += 1;
        }
    }

    Ok(RunSummary {
        executed_tasks,
        skipped_tasks,
        forced_tasks,
        installed_tools: installed_tools.lock().expect("installed lock").clone(),
        scheduled_jobs: scheduled_jobs.lock().expect("scheduled lock").clone(),
        task_results,
        released_handles,
        stdout: stdout.text(),
        stderr: stderr.text(),
    })
}

fn main() -> ExitCode {
    let custom_path = std::env::args_os().nth(1).map(PathBuf::from);
    let summary = match custom_path.as_deref() {
        Some(path) => run_example_from_path(path),
        None => run_example(),
    };

    match summary {
        Ok(summary) => {
            println!("=== Captured stdout ===");
            print!("{}", summary.stdout);
            if !summary.stderr.is_empty() {
                eprintln!("=== Captured stderr ===");
                eprint!("{}", summary.stderr);
            }
            println!("=== Execution summary ===");
            println!("executed: {:?}", summary.executed_tasks);
            println!("skipped:  {:?}", summary.skipped_tasks);
            println!("forced:   {:?}", summary.forced_tasks);
            println!("tools:    {:?}", summary.installed_tools);
            println!("cron:     {:?}", summary.scheduled_jobs);
            println!("released: {} handles", summary.released_handles);
            for (task, result) in &summary.task_results {
                println!("result[{task}]: {result:?}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("embed-v8 failed: {err}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vaeljs_core::HostModuleValidationError;

    #[test]
    fn end_to_end_task_pipeline_runs_and_cleans_up() {
        let summary = run_example().expect("run_example should succeed");

        assert_eq!(
            summary.executed_tasks,
            vec!["bootstrap-tools", "refresh-audit-cache"]
        );
        assert_eq!(summary.skipped_tasks, vec!["prod-only-rotate-keys"]);
        assert_eq!(summary.forced_tasks, vec!["refresh-audit-cache"]);
        assert_eq!(
            summary.installed_tools,
            vec!["ripgrep", "sqlite3", "cache-sync"]
        );
        assert_eq!(
            summary.scheduled_jobs,
            vec![
                ScheduledJob {
                    task: "nightly-prune".to_string(),
                    expr: "0 3 * * *".to_string(),
                },
                ScheduledJob {
                    task: "refresh-audit-cache".to_string(),
                    expr: "0 */6 * * *".to_string(),
                },
            ]
        );
        assert_eq!(summary.released_handles, 7);
        assert!(
            summary.stderr.is_empty(),
            "unexpected stderr: {}",
            summary.stderr
        );

        let bootstrap = summary
            .task_results
            .get("bootstrap-tools")
            .and_then(HostValue::as_object)
            .expect("bootstrap-tools result object");
        assert_eq!(bootstrap.get("rowCount"), Some(&HostValue::Int(2)));
        assert_eq!(
            bootstrap.get("tools"),
            Some(&HostValue::Array(vec![
                HostValue::String("ripgrep@14.1.1".to_string()),
                HostValue::String("sqlite3@3.47.0".to_string()),
            ]))
        );

        let refresh = summary
            .task_results
            .get("refresh-audit-cache")
            .and_then(HostValue::as_object)
            .expect("refresh-audit-cache result object");
        assert_eq!(refresh.get("forced"), Some(&HostValue::Bool(true)));
        assert_eq!(
            refresh.get("scheduledExpr"),
            Some(&HostValue::String("0 */6 * * *".to_string()))
        );
        assert_eq!(refresh.get("snapshotCount"), Some(&HostValue::Int(1)));

        assert!(
            summary
                .stdout
                .contains("[tasks.ts] registered schedule nightly-prune")
        );
        assert!(summary.stdout.contains("[bootstrap-tools] staging:run-001"));
        assert!(summary.stdout.contains("persisted 2 tools"));
        assert!(
            summary
                .stdout
                .contains("[refresh-audit-cache] forced=true scheduled=0 */6 * * *")
        );
    }

    #[test]
    fn vael_cron_override_requires_opt_in_and_replaces_builtin() {
        let collision = Runtime::with_options(
            RuntimeOptions::new().with_host_module(HostModule::new("vael:cron")),
        )
        .err()
        .expect("overriding built-in vael:cron without opt-in must fail");
        assert!(matches!(
            collision,
            Error::HostModule(HostModuleValidationError::BuiltinCollision { ref specifier })
                if specifier == "vael:cron"
        ));

        let scheduled = Arc::new(Mutex::new(Vec::new()));
        let mut rt = Runtime::with_options(
            RuntimeOptions::new()
                .with_host_module(build_cron_override_module(Arc::clone(&scheduled))),
        )
        .expect("override runtime");

        rt.run_source(
            "verify_cron_override.ts",
            r#"
            import { schedule } from "vael:cron";

            const job = schedule("verify", "*/15 * * * *");
            if (!job.scheduled || job.task !== "verify") {
                throw new Error("unexpected schedule return value");
            }
            const viaGlobal = Vael.getBuiltInModule("vael:cron").schedule("global", "0 * * * *");
            if (!viaGlobal.scheduled || viaGlobal.task !== "global") {
                throw new Error("Vael.getBuiltInModule('vael:cron') did not reflect override");
            }
            "#,
        )
        .expect("verify overridden vael:cron");

        assert_eq!(
            scheduled.lock().expect("scheduled lock").as_slice(),
            &[
                ScheduledJob {
                    task: "verify".to_string(),
                    expr: "*/15 * * * *".to_string(),
                },
                ScheduledJob {
                    task: "global".to_string(),
                    expr: "0 * * * *".to_string(),
                },
            ]
        );
    }
}
