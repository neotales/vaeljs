#![forbid(unsafe_code)]
//! Standalone Vaelhearth-inspired task runner embedding `vaeljs-lite-core`
//! (QuickJS) on the embedder's existing Tokio runtime.
//!
//! Demonstrates:
//! - Sharing the host's Tokio runtime into QuickJS via
//!   `RuntimeOptions::new().with_tokio_handle(tokio::runtime::Handle::current())`
//!   (zero second Tokio runtime)
//! - Async `Runtime` session methods (`load_file_async`,
//!   `call_function_async`, `release_function`) driven from `#[tokio::main]`
//! - `HostModule` registration with ESM wrappers (`vael:tasks`), sync + async
//!   Tokio-backed host ops (`vael:tools`), and custom host scheduling (`vael:cron`)
//! - Capturing `JsFunctionHandle` callbacks (`if`, `force`, `run`), evaluating
//!   them across multiple turns, and releasing them back to QuickJS
//! - Redirecting `stdout`/`stderr` and enforcing a 64 MiB QuickJS heap ceiling
//! - Awaiting `tokio::time::sleep` host ops, `vael:db` SQLite queries, and
//!   `vael:results` composition from erasable TypeScript

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use vaeljs_lite_core::{
    Error, HostError, HostModule, HostValue, JsFunctionHandle, Runtime, RuntimeOptions,
};

const DEFAULT_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;

fn buffer_text(buf: &Arc<Mutex<Vec<u8>>>) -> String {
    let bytes = buf.lock().expect("buffer lock").clone();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Task definition captured from JS via `vael:tasks` (`defineTask`).
#[derive(Clone, Debug)]
struct TaskDef {
    name: String,
    if_cb: Option<JsFunctionHandle>,
    force_cb: Option<JsFunctionHandle>,
    run_cb: JsFunctionHandle,
}

/// Cron schedule entry captured by the `vael:cron` host module.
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
    /// Schedules recorded by the `vael:cron` `schedule` host op.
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
                HostValue::String("vaelhearth-embed-lite-tokio".to_string()),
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
                // Awaits directly on the embedder's shared Tokio handle.
                tokio::time::sleep(Duration::from_millis(2)).await;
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

fn build_cron_module(scheduled_jobs: Arc<Mutex<Vec<ScheduledJob>>>) -> HostModule {
    // On `vaeljs-lite-core`, `vael:cron` is not a compiled built-in module,
    // so `.allow_override_builtin(true)` is not required here.
    HostModule::new("vael:cron").with_sync_fn("schedule", move |_ctx, args| {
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

async fn eval_predicate(
    runtime: &mut Runtime,
    handle: Option<JsFunctionHandle>,
    ctx: &HostValue,
    default_value: bool,
) -> Result<bool, Error> {
    let Some(cb) = handle else {
        return Ok(default_value);
    };
    let val = runtime.call_function_async(cb, vec![ctx.clone()]).await?;
    Ok(val.as_bool().unwrap_or(false))
}

fn default_tasks_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tasks.ts")
}

/// Runs the embedded QuickJS + Tokio task pipeline against the bundled `tasks.ts` file.
pub async fn run_example() -> Result<RunSummary, Error> {
    run_example_from_path(&default_tasks_path()).await
}

/// Runs the embedded QuickJS + Tokio task pipeline against the specified TypeScript/JS file.
pub async fn run_example_from_path(tasks_path: &Path) -> Result<RunSummary, Error> {
    let tasks = Arc::new(Mutex::new(Vec::new()));
    let installed_tools = Arc::new(Mutex::new(Vec::new()));
    let scheduled_jobs = Arc::new(Mutex::new(Vec::new()));
    let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr = Arc::new(Mutex::new(Vec::<u8>::new()));

    let options = RuntimeOptions::new()
        .with_tokio_handle(tokio::runtime::Handle::current())
        .with_host_module(build_tasks_module(Arc::clone(&tasks)))
        .with_host_module(build_tools_module(Arc::clone(&installed_tools)))
        .with_host_module(build_cron_module(Arc::clone(&scheduled_jobs)))
        .with_stdout(Arc::clone(&stdout))
        .with_stderr(Arc::clone(&stderr))
        .with_memory_limit(DEFAULT_MEMORY_LIMIT_BYTES);

    let mut runtime = Runtime::with_options(options)?;
    let _loaded = runtime.load_file_async(tasks_path).await?;

    let recorded_tasks = tasks.lock().expect("tasks lock").clone();
    let ctx = build_task_context();

    let mut executed_tasks = Vec::new();
    let mut skipped_tasks = Vec::new();
    let mut forced_tasks = Vec::new();
    let mut task_results = BTreeMap::new();
    let mut released_handles = 0_usize;

    for task in &recorded_tasks {
        let should_run = eval_predicate(&mut runtime, task.if_cb, &ctx, true).await?;
        let forced = if should_run {
            false
        } else {
            eval_predicate(&mut runtime, task.force_cb, &ctx, false).await?
        };

        if should_run || forced {
            let result = runtime
                .call_function_async(task.run_cb, vec![ctx.clone()])
                .await?;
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
        stdout: buffer_text(&stdout),
        stderr: buffer_text(&stderr),
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    let custom_path = std::env::args_os().nth(1).map(PathBuf::from);
    let summary = match custom_path.as_deref() {
        Some(path) => run_example_from_path(path).await,
        None => run_example().await,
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
            eprintln!("embed-lite-tokio failed: {err}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vaeljs_lite_core::HostModuleValidationError;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn end_to_end_task_pipeline_with_shared_tokio_handle_and_sqlite_db() {
        let summary = run_example().await.expect("run_example should succeed");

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
        assert_eq!(
            bootstrap.get("dbTools"),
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
    fn zero_tokio_default_vs_tokio_handle_override_behavior() {
        // 1. Overriding a compiled Lite built-in (`vael:os`) without opt-in fails closed.
        let collision = Runtime::with_options(
            RuntimeOptions::new().with_host_module(HostModule::new("vael:os")),
        )
        .err()
        .expect("overriding built-in vael:os without opt-in must fail");
        assert!(matches!(
            collision,
            Error::HostModule(HostModuleValidationError::BuiltinCollision { ref specifier })
                if specifier == "vael:os"
        ));

        // 2. Explicit `.allow_override_builtin(true)` replaces the Lite built-in `vael:os`
        //    both for ESM imports and `Vael.getBuiltInModule("vael:os")`, while `vael:cron`
        //    registers without an override flag because it is not a Lite built-in.
        let scheduled = Arc::new(Mutex::new(Vec::new()));
        let mut sync_rt = Runtime::with_options(
            RuntimeOptions::new()
                .with_host_module(
                    HostModule::new("vael:os")
                        .allow_override_builtin(true)
                        .with_sync_fn("platformTag", |_ctx, _args| {
                            Ok(HostValue::String("custom-os-override".to_string()))
                        }),
                )
                .with_host_module(build_cron_module(Arc::clone(&scheduled))),
        )
        .expect("override runtime");

        sync_rt
            .run_source(
                "verify_lite_override.ts",
                r#"
                import { platformTag } from "vael:os";
                import { schedule } from "vael:cron";

                if (platformTag() !== "custom-os-override") {
                    throw new Error("vael:os override did not take effect");
                }
                const viaGlobal = Vael.getBuiltInModule("vael:os");
                if (!viaGlobal || viaGlobal.platformTag() !== "custom-os-override") {
                    throw new Error("Vael.getBuiltInModule('vael:os') did not reflect override");
                }
                const job = schedule("verify", "*/15 * * * *");
                if (!job.scheduled || job.task !== "verify") {
                    throw new Error("unexpected vael:cron schedule result");
                }
                "#,
            )
            .expect("sync run_source outside Tokio succeeds");

        assert_eq!(
            scheduled.lock().expect("scheduled lock").as_slice(),
            &[ScheduledJob {
                task: "verify".to_string(),
                expr: "*/15 * * * *".to_string(),
            }]
        );

        // 3. Inside an active Tokio runtime, blocking sync calls fail closed with
        //    `Error::BlockingInAsyncContext`, whereas `.with_tokio_handle(...)` +
        //    `*_async` drives async Tokio ops cleanly on the caller's handle.
        let tokio_rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime");

        let installed = Arc::new(Mutex::new(Vec::new()));
        let mut async_rt = Runtime::with_options(
            RuntimeOptions::new()
                .with_tokio_handle(tokio_rt.handle().clone())
                .with_host_module(build_tools_module(Arc::clone(&installed))),
        )
        .expect("runtime with shared tokio handle");

        tokio_rt.block_on(async {
            let blocked = async_rt
                .run_source("blocked.ts", "export const blocked = true;")
                .expect_err("sync run_source inside active Tokio runtime must fail closed");
            assert!(
                matches!(blocked, Error::BlockingInAsyncContext),
                "expected BlockingInAsyncContext, got {blocked:?}"
            );

            let loaded = async_rt
                .load_source_async(
                    "shared_handle.ts",
                    r#"
                    import { installTool } from "vael:tools";
                    export async function install(): Promise<string> {
                        const res = await installTool("sqlite3");
                        return `${res.name}@${res.version}`;
                    }
                    "#,
                )
                .await
                .expect("load_source_async");

            let out = async_rt
                .call_export_async(&loaded, "install", vec![])
                .await
                .expect("call_export_async");
            assert_eq!(out, HostValue::String("sqlite3@3.47.0".to_string()));
        });

        assert_eq!(
            installed.lock().expect("installed lock").as_slice(),
            &["sqlite3"]
        );

        // Drop Runtime inside the active Tokio context to verify Drop safety with shared handle.
        tokio_rt.block_on(async {
            drop(async_rt);
        });
    }
}
