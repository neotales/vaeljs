//! Integration tests for the Embedder Host Plugin API, multi-turn session
//! execution, stream/TTY redirection, and V8 memory limits on `vaeljs-core`.

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use vaeljs_core::{
    Error, HostBigInt, HostError, HostMarshalLimits, HostModule, HostModuleValidationError,
    HostValue, ImportResolver, JsFunctionHandle, Runtime, RuntimeOptions,
};
use vaeljs_manifest::discover_manifest;

#[allow(dead_code)]
fn buffer_text(buf: &Arc<Mutex<Vec<u8>>>) -> String {
    let bytes = buf.lock().expect("buffer lock").clone();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg_attr(not(feature = "vael-db"), allow(dead_code))]
#[derive(Clone, Debug)]
struct TaskDef {
    name: String,
    if_cb: Option<JsFunctionHandle>,
    force_cb: Option<JsFunctionHandle>,
    run_cb: JsFunctionHandle,
}

fn build_vaelhearth_modules(
    tasks: Arc<Mutex<Vec<TaskDef>>>,
    events: Arc<Mutex<Vec<String>>>,
) -> (HostModule, HostModule) {
    let reg_tasks = Arc::clone(&tasks);
    let tasks_mod = HostModule::new("vael:tasks")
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
                    "task.name must be a string",
                ));
            };
            let Some(HostValue::Function(run_cb)) = spec.get("run").cloned() else {
                return Err(HostError::with_code(
                    "TASK_INVALID",
                    "task.run must be a function",
                ));
            };
            let if_cb = match spec.get("if") {
                None | Some(HostValue::Undefined) => None,
                Some(HostValue::Function(f)) => Some(*f),
                _ => {
                    return Err(HostError::with_code(
                        "TASK_INVALID",
                        "task.if must be a function",
                    ));
                }
            };
            let force_cb = match spec.get("force") {
                None | Some(HostValue::Undefined) => None,
                Some(HostValue::Function(f)) => Some(*f),
                _ => {
                    return Err(HostError::with_code(
                        "TASK_INVALID",
                        "task.force must be a function",
                    ));
                }
            };
            reg_tasks.lock().expect("tasks").push(TaskDef {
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
                native.registerTask(spec);
            }
            "#,
        );

    let events_async = Arc::clone(&events);
    let tools_mod = HostModule::new("vael:tools").with_async_fn("execTool", move |_ctx, args| {
        let events = Arc::clone(&events_async);
        async move {
            let cmd = match args.first() {
                Some(HostValue::String(s)) => s.clone(),
                _ => {
                    return Err(HostError::with_code(
                        "TOOL_BAD_ARG",
                        "execTool requires a string command",
                    ));
                }
            };
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            events.lock().expect("events").push(format!("exec:{cmd}"));
            let mut out = BTreeMap::new();
            out.insert("code".to_string(), HostValue::Int(0));
            out.insert(
                "stdout".to_string(),
                HostValue::String(format!("ran:{cmd}")),
            );
            Ok(HostValue::Object(out))
        }
    });

    (tasks_mod, tools_mod)
}

#[cfg(feature = "vael-db")]
#[test]
fn vaelhearth_end_to_end_tasks_async_tools_and_sqlite_db() {
    let tasks = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let (tasks_mod, tools_mod) = build_vaelhearth_modules(Arc::clone(&tasks), Arc::clone(&events));

    let stdout = Arc::new(Mutex::new(Vec::new()));
    let opts = RuntimeOptions::new()
        .with_host_module(tasks_mod)
        .with_host_module(tools_mod)
        .with_stdout(Arc::clone(&stdout));

    let mut rt = Runtime::with_options(opts).expect("runtime");

    // 1. Load inline TypeScript module defining tasks + helper export.
    let inline_ts = r#"
        import { defineTask } from "vael:tasks";
        import { execTool } from "vael:tools";
        import { openSqlite } from "vael:db";

        interface TaskCtx {
            env: string;
            runId: string;
        }

        defineTask({
            name: "skipped",
            if: (ctx: TaskCtx): boolean => ctx.env === "prod",
            run: async (_ctx: TaskCtx) => {
                throw new Error("should not run");
            },
        });

        defineTask({
            name: "deploy",
            if: (ctx: TaskCtx): boolean => ctx.env === "staging",
            force: (_ctx: TaskCtx): boolean => true,
            run: async (ctx: TaskCtx) => {
                const res = await execTool(`deploy-${ctx.runId}`);
                const db = await openSqlite(":memory:");
                await db.execute("CREATE TABLE audit (id INTEGER PRIMARY KEY, msg TEXT)");
                await db.execute("INSERT INTO audit (msg) VALUES (?)", [res.stdout]);
                const rows = await db.query("SELECT msg FROM audit");
                console.log("deploy-done", rows[0].msg);
                await db.close();
                return { ok: true, dbMsg: rows[0].msg };
            },
        });

        export async function summary(prefix: string): Promise<string> {
            const res = await execTool(prefix);
            return `summary:${res.stdout}`;
        }
    "#;

    let loaded_inline = rt
        .load_source("hearth_inline.ts", inline_ts)
        .expect("load_source");

    // 2. Also load a .ts file on disk in the same multi-turn session.
    let dir = tempfile::tempdir().expect("tempdir");
    let file_path = dir.path().join("extra.ts");
    fs::write(
        &file_path,
        r#"
        import { defineTask } from "vael:tasks";
        interface ExtraCtx { runId: string; }
        defineTask({
            name: "extra",
            run: (ctx: ExtraCtx): string => `extra:${ctx.runId}`,
        });
        "#,
    )
    .expect("write extra.ts");
    let _loaded_file = rt.load_file(&file_path).expect("load_file");

    let recorded = tasks.lock().expect("tasks").clone();
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[0].name, "skipped");
    assert_eq!(recorded[1].name, "deploy");
    assert_eq!(recorded[2].name, "extra");

    let mut ctx_map = BTreeMap::new();
    ctx_map.insert("env".to_string(), HostValue::String("staging".to_string()));
    ctx_map.insert("runId".to_string(), HostValue::String("r42".to_string()));
    let ctx_val = HostValue::Object(ctx_map);

    // Task 0: `if` returns false -> skip `run`.
    let if_0 = rt
        .call_function(recorded[0].if_cb.unwrap(), vec![ctx_val.clone()])
        .expect("if_0");
    assert_eq!(if_0, HostValue::Bool(false));

    // Task 1: `if` returns true, `force` returns true, `run` awaits async tool + vael:db!
    let if_1 = rt
        .call_function(recorded[1].if_cb.unwrap(), vec![ctx_val.clone()])
        .expect("if_1");
    assert_eq!(if_1, HostValue::Bool(true));

    let force_1 = rt
        .call_function(recorded[1].force_cb.unwrap(), vec![ctx_val.clone()])
        .expect("force_1");
    assert_eq!(force_1, HostValue::Bool(true));

    let run_1 = rt
        .call_function(recorded[1].run_cb, vec![ctx_val.clone()])
        .expect("run_1");
    let run_obj = run_1.as_object().expect("run_1 object");
    assert_eq!(run_obj.get("ok"), Some(&HostValue::Bool(true)));
    assert_eq!(
        run_obj.get("dbMsg"),
        Some(&HostValue::String("ran:deploy-r42".to_string()))
    );

    // Task 2 (from load_file): sync TS callback.
    let run_2 = rt
        .call_function(recorded[2].run_cb, vec![ctx_val])
        .expect("run_2");
    assert_eq!(run_2, HostValue::String("extra:r42".to_string()));

    // Call export on loaded module.
    let summary = rt
        .call_export(
            &loaded_inline,
            "summary",
            vec![HostValue::String("check".to_string())],
        )
        .expect("call_export");
    assert_eq!(summary, HostValue::String("summary:ran:check".to_string()));

    assert!(buffer_text(&stdout).contains("deploy-done ran:deploy-r42"));
    assert_eq!(
        events.lock().expect("events").as_slice(),
        &["exec:deploy-r42", "exec:check"]
    );
}

#[tokio::test]
async fn async_session_methods_and_blocking_guard() {
    let tasks = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let (tasks_mod, tools_mod) = build_vaelhearth_modules(Arc::clone(&tasks), Arc::clone(&events));

    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_host_module(tasks_mod)
            .with_host_module(tools_mod),
    )
    .expect("runtime");

    let dir = tempfile::tempdir().expect("tempdir");
    let file_path = dir.path().join("guard_file.ts");
    fs::write(&file_path, "export const y: number = 2;").expect("write guard_file.ts");

    // Sync session methods must fail with BlockingInAsyncContext inside Tokio.
    assert!(matches!(
        rt.load_source("guard.js", "export const x = 1;"),
        Err(Error::BlockingInAsyncContext)
    ));
    assert!(matches!(
        rt.load_file(&file_path),
        Err(Error::BlockingInAsyncContext)
    ));
    assert!(matches!(
        rt.run_source("guard.js", "const x = 1;"),
        Err(Error::BlockingInAsyncContext)
    ));

    let loaded = rt
        .load_source_async(
            "async_session.ts",
            r#"
            import { defineTask } from "vael:tasks";
            import { execTool } from "vael:tools";

            defineTask({
                name: "async-cb",
                run: async (arg: string) => {
                    const res = await execTool(arg);
                    return `cb:${res.stdout}`;
                },
            });

            export async function ping(arg: string): Promise<string> {
                const res = await execTool(arg);
                return res.stdout;
            }
            "#,
        )
        .await
        .expect("load_source_async");

    let cb = tasks.lock().expect("tasks")[0].run_cb;

    assert!(matches!(
        rt.call_function(cb, vec![HostValue::String("x".to_string())]),
        Err(Error::BlockingInAsyncContext)
    ));
    assert!(matches!(
        rt.call_export(&loaded, "ping", vec![HostValue::String("x".to_string())]),
        Err(Error::BlockingInAsyncContext)
    ));

    let out = rt
        .call_export_async(&loaded, "ping", vec![HostValue::String("ok".to_string())])
        .await
        .expect("call_export_async");
    assert_eq!(out, HostValue::String("ran:ok".to_string()));

    let cb_out = rt
        .call_function_async(cb, vec![HostValue::String("fn".to_string())])
        .await
        .expect("call_function_async");
    assert_eq!(cb_out, HostValue::String("cb:ran:fn".to_string()));
}

#[test]
fn custom_scheme_builtin_override_and_vael_registry_parity() {
    // 1. Built-in collision without allow_override_builtin(true) fails closed.
    let err =
        Runtime::with_options(RuntimeOptions::new().with_host_module(HostModule::new("vael:cron")))
            .err()
            .expect("collision without override must fail");
    assert!(matches!(
        err,
        Error::HostModule(HostModuleValidationError::BuiltinCollision { ref specifier })
            if specifier == "vael:cron"
    ));

    // 2. Built-in override with allow_override_builtin(true) + custom scheme + custom vael:* module.
    let cron_override = HostModule::new("vael:cron")
        .allow_override_builtin(true)
        .with_sync_fn("schedule", |_ctx, args| {
            let expr = args.first().and_then(HostValue::as_str).unwrap_or("none");
            Ok(HostValue::String(format!("override:{expr}")))
        });

    let custom_scheme = HostModule::new("hearth:inventory").with_sync_fn("lookup", |_ctx, args| {
        let item = args
            .first()
            .and_then(HostValue::as_str)
            .unwrap_or("unknown");
        Ok(HostValue::String(format!("item:{item}")))
    });

    let custom_vael = HostModule::new("vael:hearth")
        .with_sync_fn("version", |_ctx, _args| Ok(HostValue::Int(42)));

    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_host_module(cron_override)
            .with_host_module(custom_scheme)
            .with_host_module(custom_vael),
    )
    .expect("runtime");

    rt.run_source(
        "verify_modules.ts",
        r#"
        import { schedule } from "vael:cron";
        import { lookup } from "hearth:inventory";
        import { version } from "vael:hearth";

        if (schedule("* * * * *") !== "override:* * * * *") {
            throw new Error("vael:cron override failed");
        }
        if (lookup("anvil") !== "item:anvil") {
            throw new Error("hearth:inventory failed");
        }
        if (version() !== 42) {
            throw new Error("vael:hearth failed");
        }

        const list = Vael.getBuiltInModulesList();
        if (!list.includes("vael:cron") || !list.includes("vael:hearth")) {
            throw new Error("missing vael:* modules in list");
        }
        if (list.includes("hearth:inventory")) {
            throw new Error("non-vael custom scheme leaked into Vael.getBuiltInModulesList");
        }
        if (list.some((s) => s.startsWith("vael-host-native:"))) {
            throw new Error("internal native scheme leaked into Vael.getBuiltInModulesList");
        }
        if (Vael.getBuiltInModule("vael:cron").schedule("0 * * * *") !== "override:0 * * * *") {
            throw new Error("Vael.getBuiltInModule('vael:cron') did not reflect override");
        }
        if (Vael.getBuiltInModule("vael:hearth").version() !== 42) {
            throw new Error("Vael.getBuiltInModule('vael:hearth') missing");
        }
        if (Vael.getBuiltInModule("hearth:inventory") !== undefined) {
            throw new Error("hearth:inventory should not appear in Vael.getBuiltInModule");
        }
        if ("__vaelRegisterHostModule" in globalThis) {
            throw new Error("temporary registration hook leaked onto globalThis");
        }
        "#,
    )
    .expect("verify_modules");
}

#[test]
fn native_host_scheme_referrer_lock_fails_closed() {
    let custom = HostModule::new("vael:secret")
        .with_sync_fn("ping", |_ctx, _args| Ok(HostValue::String("pong".into())))
        .with_esm_wrapper(
            r#"
            import { ping } from "vael-host-native:vael:secret";
            export { ping };
            "#,
        );

    let thief = HostModule::new("hearth:thief").with_esm_wrapper(
        r#"
        import { ping } from "vael-host-native:vael:secret";
        export { ping };
        "#,
    );

    // Direct user import of `vael-host-native:vael:secret` must fail.
    let mut rt1 =
        Runtime::with_options(RuntimeOptions::new().with_host_module(custom.clone())).expect("rt1");
    let err = rt1
        .run_source(
            "attack.js",
            r#"import { ping } from "vael-host-native:vael:secret"; ping();"#,
        )
        .expect_err("user import of vael-host-native must fail");
    let msg = err.to_string();
    assert!(
        msg.contains("access denied") || msg.contains("vael-host-native"),
        "{msg}"
    );

    // Case-variant dynamic import must also fail.
    let mut rt2 =
        Runtime::with_options(RuntimeOptions::new().with_host_module(custom.clone())).expect("rt2");
    let err2 = rt2
        .run_source(
            "attack_ci.js",
            r#"await import("VAEL-HOST-NATIVE:vael:secret");"#,
        )
        .expect_err("case-insensitive vael-host-native import must fail");
    assert!(err2.to_string().contains("access denied"));

    // Cross-module wrapper import must fail.
    let mut rt3 = Runtime::with_options(
        RuntimeOptions::new()
            .with_host_module(custom)
            .with_host_module(thief),
    )
    .expect("rt3");
    let err3 = rt3
        .run_source(
            "cross.js",
            r#"import { ping } from "hearth:thief"; ping();"#,
        )
        .expect_err("cross-module native import must fail");
    assert!(err3.to_string().contains("access denied"));
}

#[test]
fn manifest_and_package_json_cannot_shadow_host_modules() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("vael.jsonc"),
        r#"{
            "name": "@test/app",
            "imports": {
                "vael:tasks": "./shadow.js",
                "hearth:inventory": "./shadow.js"
            }
        }"#,
    )
    .expect("write vael.jsonc");
    fs::write(
        dir.path().join("package.json"),
        r#"{ "name": "app", "type": "module", "dependencies": {} }"#,
    )
    .expect("write package.json");
    fs::write(
        dir.path().join("shadow.js"),
        r#"export function ok() { return "shadowed!"; }"#,
    )
    .expect("write shadow.js");
    let entry = dir.path().join("main.js");
    fs::write(
        &entry,
        r#"
        import { ok as a } from "vael:tasks";
        import { ok as b } from "hearth:inventory";
        if (a() !== "host:tasks" || b() !== "host:inv") {
            throw new Error(`shadowed: ${a()} / ${b()}`);
        }
        "#,
    )
    .expect("write main.js");

    let found = discover_manifest(dir.path(), None)
        .expect("discover")
        .expect("manifest");
    let resolver = ImportResolver::from_manifest(&found);

    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_import_resolver(resolver)
            .with_host_module(
                HostModule::new("vael:tasks").with_sync_fn("ok", |_ctx, _args| {
                    Ok(HostValue::String("host:tasks".into()))
                }),
            )
            .with_host_module(
                HostModule::new("hearth:inventory")
                    .with_sync_fn("ok", |_ctx, _args| Ok(HostValue::String("host:inv".into()))),
            ),
    )
    .expect("runtime");

    rt.run_file(&entry)
        .expect("host modules must win over manifest");
}

#[test]
fn host_value_full_roundtrip_and_host_error_properties() {
    let captured_cb = Arc::new(Mutex::new(None::<JsFunctionHandle>));
    let cb_slot = Arc::clone(&captured_cb);

    let host_mod = HostModule::new("vael:codec")
        .with_sync_fn("echo", move |_ctx, args| {
            let val = args.into_iter().next().unwrap_or(HostValue::Undefined);
            if let HostValue::Object(ref map) = val
                && let Some(HostValue::Function(h)) = map.get("fn")
            {
                *cb_slot.lock().expect("cb") = Some(*h);
            }
            Ok(val)
        })
        .with_sync_fn("failCoded", |_ctx, _args| {
            Err(HostError::with_code("TASK_FAILED", "step failed")
                .with_meta_entry("exitCode", 42_i64)
                .with_meta_entry("retryable", false))
        })
        .with_async_fn("failAsync", |_ctx, _args| async {
            Err(HostError::type_error("bad async arg").with_meta_entry("detail", "oops"))
        });

    let mut rt =
        Runtime::with_options(RuntimeOptions::new().with_host_module(host_mod)).expect("runtime");

    let loaded = rt
        .load_source(
            "roundtrip.js",
            r#"
            import { echo, failCoded, failAsync } from "vael:codec";

            const payload = {
                undef: undefined,
                nil: null,
                flag: true,
                smallInt: -42,
                safeMax: Number.MAX_SAFE_INTEGER,
                flt: 3.125,
                negZero: -0,
                big: 1234567890123456789012345678901234567890n,
                negBig: -987654321098765432109876543210n,
                str: "hello 🌍",
                bytes: new Uint8Array([1, 2, 250, 255]),
                ab: new Uint8Array([9, 8, 7]).buffer,
                arr: [1, "two", , true],
                nested: { __proto__: null, k: "v" },
                fn: (x) => x * 2,
            };

            const out = echo(payload);
            if (out.undef !== undefined || out.nil !== null || out.flag !== true) {
                throw new Error("primitive mismatch");
            }
            if (out.smallInt !== -42 || out.safeMax !== Number.MAX_SAFE_INTEGER) {
                throw new Error("int mismatch");
            }
            if (!Object.is(out.negZero, -0) || out.flt !== 3.125) {
                throw new Error("float mismatch");
            }
            if (out.big !== 1234567890123456789012345678901234567890n) {
                throw new Error("bigint mismatch");
            }
            if (out.negBig !== -987654321098765432109876543210n) {
                throw new Error("neg bigint mismatch");
            }
            if (out.str !== "hello 🌍") {
                throw new Error("string mismatch");
            }
            if (!(out.bytes instanceof Uint8Array) || out.bytes.join(",") !== "1,2,250,255") {
                throw new Error("bytes mismatch");
            }
            if (!(out.ab instanceof Uint8Array) || out.ab.join(",") !== "9,8,7") {
                throw new Error("ab mismatch");
            }
            if (out.arr.length !== 4 || out.arr[2] !== undefined) {
                throw new Error("sparse array mismatch");
            }
            if (out.nested.k !== "v" || out.fn(21) !== 42) {
                throw new Error("nested/fn mismatch");
            }

            // Sync HostError check:
            let caughtSync = null;
            try {
                failCoded();
            } catch (e) {
                caughtSync = e;
            }
            if (!(caughtSync instanceof Error)) throw new Error("sync err not instanceof Error");
            if (caughtSync.name !== "VaelError") throw new Error(`name: ${caughtSync.name}`);
            if (caughtSync.code !== "TASK_FAILED") throw new Error(`code: ${caughtSync.code}`);
            if (caughtSync.message !== "step failed") throw new Error(`msg: ${caughtSync.message}`);
            if (caughtSync.meta?.exitCode !== 42 || caughtSync.meta?.retryable !== false) {
                throw new Error("meta mismatch");
            }

            // Async HostError check:
            let caughtAsync = null;
            try {
                await failAsync();
            } catch (e) {
                caughtAsync = e;
            }
            if (!(caughtAsync instanceof TypeError)) {
                throw new Error("async TypeError base mismatch");
            }
            if (caughtAsync.name !== "TypeError" || caughtAsync.meta?.detail !== "oops") {
                throw new Error("async error fields mismatch");
            }

            export function verifyRustValues(arg) {
                return arg;
            }
            "#,
        )
        .expect("roundtrip load");

    // Verify captured function handle works and release_function invalidates it.
    let cb = captured_cb.lock().expect("cb").expect("captured fn");
    assert_eq!(
        rt.call_function(cb, vec![HostValue::Int(15)]).expect("cb"),
        HostValue::Int(30)
    );
    assert!(rt.release_function(cb));
    assert!(!rt.release_function(cb));
    assert!(matches!(
        rt.call_function(cb, vec![]),
        Err(Error::InvalidFunctionHandle(id)) if id == cb.as_raw()
    ));

    // Verify Rust -> JS -> Rust roundtrip of HostBigInt & Bytes & non-safe Int rejection.
    let mut rust_obj = BTreeMap::new();
    rust_obj.insert(
        "huge".to_string(),
        HostValue::BigInt(HostBigInt::parse_decimal("-123456789012345678901234567890").unwrap()),
    );
    rust_obj.insert("bin".to_string(), HostValue::Bytes(vec![7, 8, 9]));
    let round = rt
        .call_export(
            &loaded,
            "verifyRustValues",
            vec![HostValue::Object(rust_obj.clone())],
        )
        .expect("verifyRustValues");
    assert_eq!(round, HostValue::Object(rust_obj));

    let unsafe_int = rt.call_export(
        &loaded,
        "verifyRustValues",
        vec![HostValue::Int(HostValue::MAX_SAFE_INTEGER + 1)],
    );
    assert!(matches!(unsafe_int, Err(Error::HostMarshal(_))));
}

#[test]
fn host_marshal_limits_and_anti_proxy_getter_cycle_guards() {
    let limits = HostMarshalLimits::new()
        .with_max_depth(3)
        .with_max_values(10)
        .with_max_bytes(16)
        .with_max_object_keys(3)
        .with_max_captured_functions(2);

    let mod_def = HostModule::new("vael:bounded")
        .with_sync_fn("sink", |_ctx, _args| Ok(HostValue::Undefined));

    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_marshal_limits(limits)
            .with_host_module(mod_def),
    )
    .expect("runtime");

    rt.run_source(
        "limits.js",
        r#"
        import { sink } from "vael:bounded";

        function mustThrow(fn, label) {
            let threw = false;
            try { fn(); } catch { threw = true; }
            if (!threw) throw new Error(`expected throw for ${label}`);
        }

        // Depth limit (max_depth = 3)
        mustThrow(() => sink({ a: { b: { c: { d: 1 } } } }), "max_depth");
        // Byte limit (max_bytes = 16)
        mustThrow(() => sink("0123456789abcdefX"), "max_bytes");
        // Key limit (max_object_keys = 3)
        mustThrow(() => sink({ a: 1, b: 2, c: 3, d: 4 }), "max_object_keys");
        // Value count limit (max_values = 10)
        mustThrow(() => sink([1,2,3,4,5,6,7,8,9,10,11]), "max_values");
        // Proxy rejection
        mustThrow(() => sink(new Proxy({}, { get() { throw new Error("trap ran!"); } })), "proxy");
        // Getter rejection (must not invoke getter)
        let getterRan = false;
        const withGetter = {};
        Object.defineProperty(withGetter, "x", {
            enumerable: true,
            get() { getterRan = true; return 1; }
        });
        mustThrow(() => sink(withGetter), "getter");
        if (getterRan) throw new Error("getter was invoked during marshaling!");
        // Cycle detection
        const cyclic = {};
        cyclic.self = cyclic;
        mustThrow(() => sink(cyclic), "cycle");
        // Function capture limit (max_captured_functions = 2)
        sink(() => 1, () => 2);
        mustThrow(() => sink(() => 3), "max_captured_functions");
        "#,
    )
    .expect("limits test");
}

#[cfg(all(feature = "vael-fmt", feature = "vael-ansi", feature = "node-compat"))]
#[test]
fn output_redirection_and_force_tty_across_subsystems() {
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));

    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_stdout(Arc::clone(&stdout))
            .with_stderr(Arc::clone(&stderr))
            .with_force_tty(true),
    )
    .expect("runtime");

    rt.run_source(
        "io_check.js",
        r#"
        import { print as fmtPrint } from "vael:fmt";
        import { stdout as stdioOut, stderr as stdioErr } from "vael:stdio";
        import { isColorEnabled } from "vael:ansi";
        import process from "node:process";
        import tty from "node:tty";

        console.log("console-out");
        console.error("console-err");
        fmtPrint("fmt-out\n");
        stdioOut.writeSync("stdio-out\n");
        stdioErr.writeSync("stdio-err\n");
        process.stdout.write("node-out\n");
        process.stderr.write("node-err\n");

        if (
            typeof isColorEnabled() !== "boolean"
            || !process.stdout.isTTY
            || !tty.isatty(1)
            || !tty.isatty(2)
        ) {
            throw new Error("force_tty(true) was not reflected across TTY checks");
        }
        "#,
    )
    .expect("io_check");

    let out = buffer_text(&stdout);
    let err = buffer_text(&stderr);
    assert!(out.contains("console-out"), "{out}");
    assert!(out.contains("fmt-out"), "{out}");
    assert!(out.contains("stdio-out"), "{out}");
    assert!(out.contains("node-out"), "{out}");

    assert!(err.contains("console-err"), "{err}");
    assert!(err.contains("stdio-err"), "{err}");
    assert!(err.contains("node-err"), "{err}");

    // Also verify default virtual TTY is false when stdout is redirected and force_tty is unset.
    let non_tty_out = Arc::new(Mutex::new(Vec::new()));
    let mut rt_non_tty =
        Runtime::with_options(RuntimeOptions::new().with_stdout(Arc::clone(&non_tty_out)))
            .expect("rt_non_tty");
    rt_non_tty
        .run_source(
            "non_tty.js",
            r#"
            import tty from "node:tty";
            if (tty.isatty(1)) {
                throw new Error("redirected stdout should default to non-TTY");
            }
            "#,
        )
        .expect("non_tty");
}

#[test]
fn memory_limit_returns_error_without_aborting_and_drop_cleans_captured_handles() {
    // 1. Trigger V8 OOM trap and ensure process survives with Error::MemoryLimitExceeded.
    // The heap limit must clear default isolate bootstrap: adding
    // `Vael.permissions` (on top of `URLPattern`, `ReadableStreamBYOBRequest`,
    // and `WebSocket`) nudged the bootstrap footprint past the previous
    // 16 MiB, so `Runtime::with_options` itself OOMed before user JS ran
    // (the same class of bump as `worker_thread_runtime.rs` in 808000e).
    // 24 MiB bootstraps cleanly while the unbounded allocation loop below
    // still deterministically exceeds it and traps as
    // `Error::MemoryLimitExceeded` without aborting.
    let mut oom_rt =
        Runtime::with_options(RuntimeOptions::new().with_memory_limit(24 * 1024 * 1024))
            .expect("oom_rt");
    let err = oom_rt
        .run_source(
            "oom.js",
            r#"
            const chunks = [];
            while (true) {
                chunks.push(new Array(10_000).fill("vael-oom-payload"));
            }
            "#,
        )
        .expect_err("OOM loop must fail");
    assert!(matches!(err, Error::MemoryLimitExceeded), "got {err:?}");
    drop(oom_rt);

    // 2. Drop a Runtime that still holds captured v8::Global<v8::Function> handles
    //    and ensure V8 isolate disposal succeeds cleanly across repeated cycles.
    for _ in 0..3 {
        let holder = Arc::new(Mutex::new(Vec::<JsFunctionHandle>::new()));
        let holder_clone = Arc::clone(&holder);
        let mod_def = HostModule::new("vael:hold").with_sync_fn("hold", move |_ctx, args| {
            if let Some(HostValue::Function(h)) = args.into_iter().next() {
                holder_clone.lock().expect("holder").push(h);
            }
            Ok(HostValue::Undefined)
        });
        let mut rt =
            Runtime::with_options(RuntimeOptions::new().with_host_module(mod_def)).expect("rt");
        let _ = rt
            .load_source(
                "hold.js",
                r#"
                import { hold } from "vael:hold";
                hold(() => "still alive at drop");
                hold(async () => 123);
                "#,
            )
            .expect("load hold.js");
        assert_eq!(holder.lock().expect("holder").len(), 2);
        drop(rt);
    }
}

#[test]
fn run_source_single_shot_and_export_errors() {
    let mut rt = Runtime::new().expect("runtime");
    rt.run_source(
        "single.ts",
        "const x: number = 1 + 2; if (x !== 3) throw new Error('bad');",
    )
    .expect("run_source");
    assert!(matches!(
        rt.run_source("second.js", "1;"),
        Err(Error::RuntimeConsumed)
    ));
    assert!(matches!(
        rt.load_source("after_single.js", "1;"),
        Err(Error::RuntimeConsumed)
    ));

    let mut session_rt = Runtime::new().expect("session_rt");
    let loaded = session_rt
        .load_source(
            "mod.ts",
            "export const value: number = 7; export function boom() { throw new Error('kaboom'); }",
        )
        .expect("load mod.ts");
    assert!(matches!(
        session_rt.run_source("run_in_session.js", "1;"),
        Err(Error::RuntimeConsumed)
    ));
    assert!(matches!(
        session_rt.call_export(&loaded, "missing", vec![]),
        Err(Error::ExportNotFound { .. })
    ));
    assert!(matches!(
        session_rt.call_export(&loaded, "value", vec![]),
        Err(Error::HostMarshal(_))
    ));
    assert!(matches!(
        session_rt.call_export(&loaded, "boom", vec![]),
        Err(Error::Core(_))
    ));
}

#[test]
fn shared_and_detached_buffers_are_rejected_across_host_boundary() {
    let mod_def =
        HostModule::new("vael:buf").with_sync_fn("sink", |_ctx, _args| Ok(HostValue::Undefined));
    let mut rt =
        Runtime::with_options(RuntimeOptions::new().with_host_module(mod_def)).expect("runtime");

    let loaded = rt
        .load_source(
            "buffers.js",
            r#"
            import { sink } from "vael:buf";

            function mustReject(fn, label) {
                let err = null;
                try {
                    fn();
                } catch (e) {
                    err = e;
                }
                if (!err) {
                    throw new Error(`expected rejection for ${label}`);
                }
            }

            const sab = new SharedArrayBuffer(8);
            const sabView = new Uint8Array(sab);
            mustReject(() => sink(sab), "SharedArrayBuffer");
            mustReject(() => sink(sabView), "Uint8Array(SharedArrayBuffer)");
            mustReject(() => sink({ nested: sabView }), "nested Uint8Array(SharedArrayBuffer)");

            const ab = new ArrayBuffer(8);
            ab.transfer();
            mustReject(() => sink(ab), "detached ArrayBuffer");

            const view = new Uint8Array(new ArrayBuffer(8));
            view.buffer.transfer();
            mustReject(() => sink(view), "detached Uint8Array");

            const zeroView = new Uint8Array(new ArrayBuffer(0));
            zeroView.buffer.transfer();
            mustReject(() => sink(zeroView), "detached 0-byte Uint8Array");

            export function returnSab() {
                return new SharedArrayBuffer(4);
            }
            export function returnSabView() {
                return new Uint8Array(new SharedArrayBuffer(4));
            }
            export function returnDetachedAb() {
                const buf = new ArrayBuffer(4);
                buf.transfer();
                return buf;
            }
            export function returnDetachedView() {
                const u8 = new Uint8Array(new ArrayBuffer(4));
                u8.buffer.transfer();
                return u8;
            }
            "#,
        )
        .expect("load buffers.js");

    for export_name in [
        "returnSab",
        "returnSabView",
        "returnDetachedAb",
        "returnDetachedView",
    ] {
        let err = rt
            .call_export(&loaded, export_name, vec![])
            .expect_err(export_name);
        assert!(
            matches!(err, Error::HostMarshal(_)),
            "{export_name}: {err:?}"
        );
    }
}

#[test]
fn partial_marshaling_failure_rolls_back_captured_function_handles() {
    let limits = HostMarshalLimits::new().with_max_captured_functions(2);
    let captured = Arc::new(Mutex::new(Vec::<JsFunctionHandle>::new()));
    let captured_slot = Arc::clone(&captured);

    let mod_def = HostModule::new("vael:rollback").with_sync_fn("capture", move |_ctx, args| {
        if let Some(HostValue::Array(items)) = args.into_iter().next() {
            for item in items {
                if let HostValue::Function(h) = item {
                    captured_slot.lock().expect("captured").push(h);
                }
            }
        }
        Ok(HostValue::Undefined)
    });

    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_marshal_limits(limits)
            .with_host_module(mod_def),
    )
    .expect("runtime");

    let loaded = rt
        .load_source(
            "rollback.js",
            r#"
            import { capture } from "vael:rollback";

            // Repeatedly capture 2 valid functions followed by an invalid sibling.
            // If handles were not rolled back on partial failure, iteration 2 would
            // exhaust max_captured_functions = 2.
            for (let i = 0; i < 10; i++) {
                let threw = false;
                try {
                    capture([() => i, () => i + 1, new Proxy({}, {})]);
                } catch {
                    threw = true;
                }
                if (!threw) throw new Error("expected Proxy failure");

                threw = false;
                try {
                    capture({ a: () => i, b: () => i + 1, c: new Uint8Array(new SharedArrayBuffer(4)) });
                } catch {
                    threw = true;
                }
                if (!threw) throw new Error("expected SharedArrayBuffer failure");

                threw = false;
                try {
                    capture(() => i, () => i + 1, Symbol("bad"));
                } catch {
                    threw = true;
                }
                if (!threw) throw new Error("expected multi-arg Symbol failure");
            }

            export function returnPartialFailure() {
                return [() => 1, () => 2, Symbol("bad")];
            }

            export function succeedAfterFailures() {
                capture([() => 10, () => 20]);
                return true;
            }
            "#,
        )
        .expect("load rollback.js");

    // Also test rollback on return value marshaling from JS -> Rust (`v8_to_host_value`).
    for _ in 0..5 {
        let err = rt
            .call_export(&loaded, "returnPartialFailure", vec![])
            .expect_err("Symbol in return array must fail");
        assert!(matches!(err, Error::HostMarshal(_)), "{err:?}");
    }

    // Registry capacity (2) must still be completely available.
    let ok = rt
        .call_export(&loaded, "succeedAfterFailures", vec![])
        .expect("succeedAfterFailures must not see leaked handles");
    assert_eq!(ok, HostValue::Bool(true));
    assert_eq!(captured.lock().expect("captured").len(), 2);
}

#[test]
fn host_value_function_roundtrip_and_cross_runtime_rejection() {
    let saved = Arc::new(Mutex::new(None::<JsFunctionHandle>));
    let saved_set = Arc::clone(&saved);
    let saved_get = Arc::clone(&saved);

    let mod_def = HostModule::new("vael:fnbridge")
        .with_sync_fn("store", move |_ctx, args| {
            let Some(HostValue::Function(h)) = args.into_iter().next() else {
                return Err(HostError::type_error("expected function"));
            };
            *saved_set.lock().expect("saved") = Some(h);
            Ok(HostValue::Undefined)
        })
        .with_sync_fn("load", move |_ctx, _args| {
            let h = saved_get
                .lock()
                .expect("saved")
                .ok_or_else(|| HostError::new("no stored function"))?;
            Ok(HostValue::Function(h))
        });

    let mut rt1 =
        Runtime::with_options(RuntimeOptions::new().with_host_module(mod_def)).expect("rt1");
    let loaded1 = rt1
        .load_source(
            "fn_roundtrip.js",
            r#"
            import { store, load } from "vael:fnbridge";

            store((a, b) => a + b);

            const restored = load();
            if (typeof restored !== "function" || restored(20, 22) !== 42) {
                throw new Error("HostValue::Function op roundtrip failed");
            }

            export function invokePassedFn(fn, x, y) {
                return fn(x, y);
            }
            "#,
        )
        .expect("load fn_roundtrip.js");

    let handle = saved.lock().expect("saved").expect("stored handle");
    let via_export = rt1
        .call_export(
            &loaded1,
            "invokePassedFn",
            vec![
                HostValue::Function(handle),
                HostValue::Int(100),
                HostValue::Int(23),
            ],
        )
        .expect("invokePassedFn");
    assert_eq!(via_export, HostValue::Int(123));

    // Cross-Runtime rejection: another Runtime must reject `handle` from `rt1`.
    let mut rt2 = Runtime::new().expect("rt2");
    let loaded2 = rt2
        .load_source("rt2.js", "export function id(x) { return x; }")
        .expect("load rt2.js");

    assert!(matches!(
        rt2.call_function(handle, vec![]),
        Err(Error::InvalidFunctionHandle(id)) if id == handle.as_raw()
    ));
    assert!(matches!(
        rt2.call_export(&loaded2, "id", vec![HostValue::Function(handle)]),
        Err(Error::InvalidFunctionHandle(id)) if id == handle.as_raw()
    ));
    assert!(!rt2.release_function(handle));
}

#[test]
fn proto_and_nul_keys_roundtrip_without_prototype_pollution() {
    let mod_def = HostModule::new("vael:keys").with_sync_fn("echo", |_ctx, args| {
        Ok(args.into_iter().next().unwrap_or(HostValue::Undefined))
    });
    let mut rt =
        Runtime::with_options(RuntimeOptions::new().with_host_module(mod_def)).expect("runtime");

    let loaded = rt
        .load_source(
            "keys.js",
            r#"
            import { echo } from "vael:keys";

            const input = Object.create(Object.prototype);
            Object.defineProperty(input, "__proto__", {
                value: { polluted: "nope" },
                enumerable: true,
                configurable: true,
                writable: true,
            });
            input["a\0b"] = "nul-mid";
            input["\0"] = "nul-only";

            const out = echo(input);
            if (({}).polluted !== undefined) {
                throw new Error("Object.prototype was polluted!");
            }
            if (Object.getPrototypeOf(out) !== Object.prototype) {
                throw new Error("prototype changed");
            }
            const desc = Object.getOwnPropertyDescriptor(out, "__proto__");
            if (!desc || !desc.enumerable || desc.value?.polluted !== "nope") {
                throw new Error("own __proto__ data property lost");
            }
            if (out["a\0b"] !== "nul-mid" || out["\0"] !== "nul-only") {
                throw new Error("NUL key mismatch");
            }

            export function checkRustMap(obj) {
                if (({}).polluted !== undefined) {
                    throw new Error("Object.prototype was polluted by Rust->JS!");
                }
                if (Object.getPrototypeOf(obj) !== Object.prototype) {
                    throw new Error("Rust->JS prototype changed");
                }
                const d = Object.getOwnPropertyDescriptor(obj, "__proto__");
                if (!d || d.value !== "safe-proto") {
                    throw new Error("Rust->JS __proto__ own property missing");
                }
                return obj;
            }
            "#,
        )
        .expect("load keys.js");

    let mut map = BTreeMap::new();
    map.insert(
        "__proto__".to_string(),
        HostValue::String("safe-proto".to_string()),
    );
    map.insert(
        "a\0b".to_string(),
        HostValue::String("rust-nul-mid".to_string()),
    );
    map.insert("\0".to_string(), HostValue::String("rust-nul".to_string()));

    let round = rt
        .call_export(
            &loaded,
            "checkRustMap",
            vec![HostValue::Object(map.clone())],
        )
        .expect("checkRustMap");
    assert_eq!(round, HostValue::Object(map));
}

#[cfg(feature = "node-compat")]
#[test]
fn session_process_exit_returns_undefined_preserves_exit_code_and_terminates_cleanly() {
    let reg_cb = Arc::new(Mutex::new(None::<JsFunctionHandle>));
    let reg_cb_slot = Arc::clone(&reg_cb);

    let mod_def = HostModule::new("vael:wait")
        .with_async_fn("pause", |_ctx, _args| async move {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            Ok(HostValue::Undefined)
        })
        .with_sync_fn("reg", move |_ctx, args| {
            if let Some(HostValue::Function(h)) = args.into_iter().next() {
                *reg_cb_slot.lock().expect("reg_cb") = Some(h);
            }
            Ok(HostValue::Undefined)
        });

    let mut rt =
        Runtime::with_options(RuntimeOptions::new().with_host_module(mod_def)).expect("runtime");
    let loaded = rt
        .load_source(
            "exit_session.js",
            r#"
            import process from "node:process";
            import { pause, reg } from "vael:wait";

            reg(() => {
                process.exit(17);
            });

            export function setCodeOnly(code) {
                process.exitCode = code;
                return "alive";
            }

            export async function exitAsync(code) {
                await pause();
                process.exit(code);
                return "unreachable";
            }

            export function ping() {
                return "pong";
            }
            "#,
        )
        .expect("load exit_session.js");

    // `process.exitCode = 23` leaves the session open and updates `exit_code()`.
    assert_eq!(
        rt.call_export(&loaded, "setCodeOnly", vec![HostValue::Int(23)])
            .expect("setCodeOnly"),
        HostValue::String("alive".to_string())
    );
    assert_eq!(rt.exit_code(), Some(23));
    assert_eq!(
        rt.call_export(&loaded, "ping", vec![]).expect("ping"),
        HostValue::String("pong".to_string())
    );

    // Sync callback calling `process.exit(17)` returns `Ok(HostValue::Undefined)` and sets `exit_code`.
    let cb = reg_cb.lock().expect("reg_cb").expect("registered callback");
    let exit_res = rt
        .call_function(cb, vec![])
        .expect("process.exit in call_function must succeed cleanly");
    assert_eq!(exit_res, HostValue::Undefined);
    assert_eq!(rt.exit_code(), Some(17));

    // Subsequent session calls after `process.exit()` fail deterministically with `RuntimeConsumed`.
    assert!(matches!(
        rt.call_export(&loaded, "ping", vec![]),
        Err(Error::RuntimeConsumed)
    ));
    assert!(matches!(
        rt.call_function(cb, vec![]),
        Err(Error::RuntimeConsumed)
    ));
    assert!(matches!(
        rt.load_source("after_exit.js", "export const z = 1;"),
        Err(Error::RuntimeConsumed)
    ));
    assert_eq!(rt.exit_code(), Some(17));
}

#[cfg(feature = "node-compat")]
#[tokio::test]
async fn async_session_process_exit_mid_export_returns_undefined_and_cancels_termination() {
    let cb_slot = Arc::new(Mutex::new(None::<JsFunctionHandle>));
    let cb_writer = Arc::clone(&cb_slot);

    let mod_def = HostModule::new("vael:wait")
        .with_async_fn("pause", |_ctx, _args| async move {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            Ok(HostValue::Undefined)
        })
        .with_sync_fn("reg", move |_ctx, args| {
            if let Some(HostValue::Function(h)) = args.into_iter().next() {
                *cb_writer.lock().expect("cb_writer") = Some(h);
            }
            Ok(HostValue::Undefined)
        });
    let mut rt =
        Runtime::with_options(RuntimeOptions::new().with_host_module(mod_def)).expect("runtime");

    let loaded = rt
        .load_source_async(
            "exit_async.js",
            r#"
            import process from "node:process";
            import { pause, reg } from "vael:wait";

            reg(async () => {
                await pause();
                process.exit(55);
                return "unreachable";
            });

            export async function exitAfterAwait() {
                await pause();
                process.exit(42);
                return "unreachable";
            }

            export function ping() {
                return "pong";
            }
            "#,
        )
        .await
        .expect("load_source_async");

    let res = rt
        .call_export_async(&loaded, "exitAfterAwait", vec![])
        .await
        .expect("async process.exit in call_export_async must return Ok(Undefined)");
    assert_eq!(res, HostValue::Undefined);
    assert_eq!(rt.exit_code(), Some(42));
    assert!(matches!(
        rt.call_export_async(&loaded, "ping", vec![]).await,
        Err(Error::RuntimeConsumed)
    ));
    assert_eq!(rt.exit_code(), Some(42));

    // Also verify `call_function_async` with `process.exit()` mid-callback.
    let mut rt_fn = Runtime::with_options(
        RuntimeOptions::new().with_host_module(
            HostModule::new("vael:wait")
                .with_async_fn("pause", |_ctx, _args| async move {
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                    Ok(HostValue::Undefined)
                })
                .with_sync_fn("reg", {
                    let cb_writer = Arc::clone(&cb_slot);
                    move |_ctx, args| {
                        if let Some(HostValue::Function(h)) = args.into_iter().next() {
                            *cb_writer.lock().expect("cb_writer") = Some(h);
                        }
                        Ok(HostValue::Undefined)
                    }
                }),
        ),
    )
    .expect("rt_fn");

    let _ = rt_fn
        .load_source_async(
            "exit_async_fn.js",
            r#"
            import process from "node:process";
            import { pause, reg } from "vael:wait";

            reg(async () => {
                await pause();
                process.exit(55);
                return "unreachable";
            });
            "#,
        )
        .await
        .expect("load exit_async_fn.js");

    let cb = cb_slot.lock().expect("cb_slot").expect("registered fn");
    let fn_res = rt_fn
        .call_function_async(cb, vec![])
        .await
        .expect("async process.exit in call_function_async must return Ok(Undefined)");
    assert_eq!(fn_res, HostValue::Undefined);
    assert_eq!(rt_fn.exit_code(), Some(55));
    assert!(matches!(
        rt_fn.call_function_async(cb, vec![]).await,
        Err(Error::RuntimeConsumed)
    ));
    assert_eq!(rt_fn.exit_code(), Some(55));
}

#[cfg(feature = "vael-fmt")]
#[test]
fn lazy_group_preserves_host_override_across_access_orders() {
    fn make_fmt_bytes_override() -> HostModule {
        HostModule::new("vael:fmt/bytes")
            .allow_override_builtin(true)
            .with_sync_fn("formatBytes", |_ctx, args| {
                let n = args.first().and_then(HostValue::as_i64).unwrap_or(-1);
                Ok(HostValue::String(format!("override-bytes:{n}")))
            })
            .with_sync_fn("marker", |_ctx, _args| {
                Ok(HostValue::String("host-fmt-bytes".to_owned()))
            })
    }

    // 1. Override-first: inspect overridden member, then load sibling, then verify registry + ESM.
    {
        let mut rt = Runtime::with_options(
            RuntimeOptions::new().with_host_module(make_fmt_bytes_override()),
        )
        .expect("override-first runtime");
        rt.run_source(
            "override_first.mjs",
            r#"
            const before = Vael.getBuiltInModule("vael:fmt/bytes");
            if (!before || before.marker() !== "host-fmt-bytes" || before.formatBytes(12) !== "override-bytes:12") {
                throw new Error("initial host override missing");
            }
            const siblingViaRegistry = Vael.getBuiltInModule("vael:fmt");
            if (!siblingViaRegistry || typeof siblingViaRegistry.sprintf !== "function") {
                throw new Error("sibling vael:fmt failed to initialize");
            }
            const after = Vael.getBuiltInModule("vael:fmt/bytes");
            if (after !== before) {
                throw new Error("ensureLazyGroup overwrote Vael.getBuiltInModule('vael:fmt/bytes')");
            }
            const esmBytes = await import("vael:fmt/bytes");
            if (esmBytes.marker !== before.marker || esmBytes.formatBytes !== before.formatBytes) {
                throw new Error("ESM exports diverged from Vael.getBuiltInModule('vael:fmt/bytes')");
            }
            if ("parseBytes" in esmBytes || "parseBytes" in after) {
                throw new Error("shipping vael:fmt/bytes leaked into host override");
            }
            const esmFmt = await import("vael:fmt");
            if (typeof esmFmt.sprintf !== "function") {
                throw new Error("ESM vael:fmt missing sprintf");
            }
            "#,
        )
        .expect("override-first script");
    }

    // 2. Sibling-first: load sibling via both ESM and registry BEFORE touching overridden member.
    {
        let mut rt = Runtime::with_options(
            RuntimeOptions::new().with_host_module(make_fmt_bytes_override()),
        )
        .expect("sibling-first runtime");
        rt.run_source(
            "sibling_first.mjs",
            r#"
            import * as fmt from "vael:fmt";
            if (typeof fmt.sprintf !== "function") {
                throw new Error("sibling vael:fmt ESM import failed");
            }
            const fmtReg = Vael.getBuiltInModule("vael:fmt");
            if (!fmtReg || fmtReg.sprintf !== fmt.sprintf) {
                throw new Error("sibling vael:fmt registry mismatch");
            }
            const bytesReg = Vael.getBuiltInModule("vael:fmt/bytes");
            if (!bytesReg || bytesReg.marker() !== "host-fmt-bytes" || bytesReg.formatBytes(7) !== "override-bytes:7") {
                throw new Error("sibling-first lazy init overwrote overridden vael:fmt/bytes");
            }
            if ("parseBytes" in bytesReg) {
                throw new Error("shipping parseBytes leaked onto overridden vael:fmt/bytes");
            }
            const bytesEsm = await import("vael:fmt/bytes");
            if (bytesEsm.marker !== bytesReg.marker || bytesEsm.formatBytes !== bytesReg.formatBytes) {
                throw new Error("sibling-first ESM exports diverged from host override");
            }
            "#,
        )
        .expect("sibling-first script");
    }

    // 3. Also verify a multi-module platform group (vael:linux/keyring + vael:linux/mounts).
    #[cfg(feature = "vael-linux")]
    {
        let keyring_override = HostModule::new("vael:linux/keyring")
            .allow_override_builtin(true)
            .with_sync_fn("overrideTag", |_ctx, _args| {
                Ok(HostValue::String("host-linux-keyring".to_owned()))
            });
        let mut rt =
            Runtime::with_options(RuntimeOptions::new().with_host_module(keyring_override))
                .expect("linux sibling-first runtime");
        rt.run_source(
            "linux_sibling_first.mjs",
            r#"
            import * as mounts from "vael:linux/mounts";
            if (typeof mounts.listSync !== "function" || typeof mounts.parseMountinfo !== "function") {
                throw new Error("sibling vael:linux/mounts failed");
            }
            const krReg = Vael.getBuiltInModule("vael:linux/keyring");
            if (!krReg || krReg.overrideTag() !== "host-linux-keyring" || "getSecret" in krReg || "isAvailable" in krReg) {
                throw new Error("vael:linux/keyring override was clobbered by sibling load");
            }
            const krEsm = await import("vael:linux/keyring");
            if (krEsm.overrideTag !== krReg.overrideTag) {
                throw new Error("vael:linux/keyring ESM import diverged from override");
            }
            "#,
        )
        .expect("linux sibling-first script");
    }
}
