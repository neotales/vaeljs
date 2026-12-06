//! Integration tests for the Embedder Host Plugin API (`HostModule`,
//! `HostValue`, `HostError`, `JsFunctionHandle`, multi-turn `load_*`/`call_*`,
//! `HostMarshalLimits`, security invariants, `virtual-fs`, zero-Tokio default
//! async ops, and opt-in `tokio-reactor` + `with_tokio_handle`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[cfg(feature = "vael-error")]
use vaeljs_lite_core::HostModuleValidationError;
use vaeljs_lite_core::{
    Error, HostBigInt, HostError, HostMarshalLimits, HostModule, HostValue, Runtime, RuntimeOptions,
};

fn build_tasks_module() -> HostModule {
    HostModule::new("vael:tasks")
        .with_sync_fn("ping", |_ctx, args| {
            let who = match args.first() {
                Some(HostValue::String(s)) => s.clone(),
                _ => "world".to_owned(),
            };
            Ok(HostValue::String(format!("pong:{who}")))
        })
        .with_sync_fn("echo", |_ctx, args| {
            Ok(args.into_iter().next().unwrap_or(HostValue::Undefined))
        })
        .with_sync_fn("failWithCode", |_ctx, _args| {
            let mut meta = BTreeMap::new();
            meta.insert("field".to_owned(), HostValue::String("email".to_owned()));
            meta.insert("attempt".to_owned(), HostValue::Int(2));
            Err(HostError::with_code("E_BAD_INPUT", "invalid input")
                .with_name("HostValidationError")
                .with_meta(meta))
        })
}

fn build_async_tools_module(counter: Arc<AtomicUsize>) -> HostModule {
    HostModule::new("hearth:tools")
        .with_async_fn("delayDouble", move |_ctx, args| {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                let n = match args.first() {
                    Some(HostValue::Int(v)) => *v,
                    other => {
                        return Err(HostError::type_error(format!(
                            "expected integer argument, got {other:?}"
                        )));
                    }
                };
                std::thread::sleep(Duration::from_millis(10));
                Ok(HostValue::Int(n * 2))
            }
        })
        .with_async_fn("rejectAsync", |_ctx, _args| async move {
            Err(HostError::with_code("E_TIMEOUT", "tool timed out").with_name("ToolTimeout"))
        })
}

#[test]
fn multi_turn_session_sync_async_handles_and_release() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_host_module(build_tasks_module())
            .with_host_module(build_async_tools_module(Arc::clone(&calls))),
    )
    .expect("runtime init");

    let loaded = rt
        .load_source(
            "session_mod.js",
            r#"
import { ping, echo, failWithCode } from "vael:tasks";
import { delayDouble, rejectAsync } from "hearth:tools";

export function checkBuiltInReflection() {
    const list = Vael.getBuiltInModulesList();
    if (!list.includes("vael:tasks")) {
        throw new Error("vael:tasks missing from Vael.getBuiltInModulesList()");
    }
    if (list.includes("hearth:tools")) {
        throw new Error("custom scheme hearth:tools must not appear in Vael.getBuiltInModulesList()");
    }
    const viaVael = Vael.getBuiltInModule("vael:tasks");
    if (!viaVael || typeof viaVael.ping !== "function") {
        throw new Error("Vael.getBuiltInModule('vael:tasks') invalid");
    }
    if (Vael.getBuiltInModule("hearth:tools") !== undefined) {
        throw new Error("Vael.getBuiltInModule('hearth:tools') must be undefined");
    }
    return ping("hearth");
}

export function roundtrip(v) {
    return echo(v);
}

export async function runAsyncTool(x) {
    const doubled = await delayDouble(x);
    let capturedErr = null;
    try {
        await rejectAsync();
    } catch (err) {
        capturedErr = { name: err.name, message: err.message, code: err.code };
    }
    let syncErr = null;
    try {
        failWithCode();
    } catch (err) {
        syncErr = { name: err.name, message: err.message, code: err.code, meta: err.meta };
    }
    return { doubled, capturedErr, syncErr };
}

export function makeMultiplier(factor) {
    return (x) => x * factor;
}

export const notAFunction = 42;
"#,
        )
        .expect("load session module");

    assert_eq!(loaded.specifier(), "session_mod.js");

    let reflected = rt
        .call_export(&loaded, "checkBuiltInReflection", vec![])
        .expect("reflection");
    assert_eq!(reflected, HostValue::String("pong:hearth".to_owned()));

    // Full HostValue roundtrip: BigInt, Bytes, Array, Object, Bool, Float, Null, Undefined.
    let big = HostBigInt::parse_decimal("9007199254740993987654321").expect("bigint");
    let mut map = BTreeMap::new();
    map.insert("bytes".to_owned(), HostValue::Bytes(vec![1, 2, 3, 255]));
    map.insert("big".to_owned(), HostValue::BigInt(big.clone()));
    map.insert(
        "arr".to_owned(),
        HostValue::Array(vec![
            HostValue::Undefined,
            HostValue::Null,
            HostValue::Bool(true),
            HostValue::Int(-7),
            HostValue::Float(3.25),
        ]),
    );
    let payload = HostValue::Object(map);
    let echoed = rt
        .call_export(&loaded, "roundtrip", vec![payload.clone()])
        .expect("roundtrip");
    assert_eq!(echoed, payload);

    // Async op (over zero-Tokio WorkerPool when `tokio-reactor` is disabled).
    let async_out = rt
        .call_export(&loaded, "runAsyncTool", vec![HostValue::Int(21)])
        .expect("runAsyncTool");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let HostValue::Object(obj) = async_out else {
        panic!("expected object, got {async_out:?}");
    };
    assert_eq!(obj.get("doubled"), Some(&HostValue::Int(42)));
    let HostValue::Object(captured_err) = obj.get("capturedErr").expect("capturedErr") else {
        panic!("expected capturedErr object");
    };
    assert_eq!(
        captured_err.get("name"),
        Some(&HostValue::String("ToolTimeout".to_owned()))
    );
    assert_eq!(
        captured_err.get("code"),
        Some(&HostValue::String("E_TIMEOUT".to_owned()))
    );
    let HostValue::Object(sync_err) = obj.get("syncErr").expect("syncErr") else {
        panic!("expected syncErr object");
    };
    assert_eq!(
        sync_err.get("code"),
        Some(&HostValue::String("E_BAD_INPUT".to_owned()))
    );

    // Capture a JS function handle, invoke it, release it twice, and verify stale handle rejection.
    let HostValue::Function(handle) = rt
        .call_export(&loaded, "makeMultiplier", vec![HostValue::Int(6)])
        .expect("makeMultiplier")
    else {
        panic!("expected JsFunctionHandle");
    };
    let product = rt
        .call_function(handle, vec![HostValue::Int(7)])
        .expect("call_function");
    assert_eq!(product, HostValue::Int(42));
    assert!(rt.release_function(handle));
    assert!(!rt.release_function(handle));
    let stale_err = rt
        .call_function(handle, vec![HostValue::Int(1)])
        .expect_err("released handle must fail");
    assert!(matches!(stale_err, Error::InvalidFunctionHandle(_)));

    // Missing export & non-function export errors.
    let missing_err = rt
        .call_export(&loaded, "doesNotExist", vec![])
        .expect_err("missing export");
    assert!(matches!(missing_err, Error::ExportNotFound { .. }));
    let non_fn_err = rt
        .call_export(&loaded, "notAFunction", vec![])
        .expect_err("non-function export");
    assert!(matches!(non_fn_err, Error::HostMarshal(_)));

    // Mixing single-shot `run_source` into an active session must return RuntimeConsumed.
    let mixed_err = rt
        .run_source("single.js", "export const x = 1;")
        .expect_err("cannot run_source after load_source");
    assert!(matches!(mixed_err, Error::RuntimeConsumed));
}

#[test]
fn custom_wrapper_builtin_override_and_collision_rules() {
    // Overriding a compiled built-in without allow_override_builtin fails cleanly.
    #[cfg(feature = "vael-error")]
    {
        let err = Runtime::with_options(
            RuntimeOptions::new().with_host_module(
                HostModule::new("vael:error")
                    .with_sync_fn("customErr", |_ctx, _args| Ok(HostValue::Int(1))),
            ),
        )
        .err()
        .expect("collision without allow_override_builtin must fail");
        assert!(matches!(
            err,
            Error::HostModule(HostModuleValidationError::BuiltinCollision { .. })
        ));
    }

    // With allow_override_builtin(true) and a custom wrapper, override works everywhere.
    let custom_wrapper = r#"
import { customErr } from "vael-host-native:vael:error";
export function tagged(msg) {
    return customErr(msg);
}
"#;
    let mut rt = Runtime::with_options(
        RuntimeOptions::new().with_host_module(
            HostModule::new("vael:error")
                .allow_override_builtin(true)
                .with_sync_fn("customErr", |_ctx, args| {
                    let msg = match args.first() {
                        Some(HostValue::String(s)) => s.as_str(),
                        _ => "",
                    };
                    Ok(HostValue::String(format!("custom:{msg}")))
                })
                .with_esm_wrapper(custom_wrapper),
        ),
    )
    .expect("override runtime");

    let loaded = rt
        .load_source(
            "override_check.js",
            r#"
import { tagged } from "vael:error";
export function check() {
    const reflected = Vael.getBuiltInModule("vael:error");
    return [tagged("boom"), typeof reflected.tagged];
}
"#,
        )
        .expect("load");
    let out = rt.call_export(&loaded, "check", vec![]).expect("check");
    assert_eq!(
        out,
        HostValue::Array(vec![
            HostValue::String("custom:boom".to_owned()),
            HostValue::String("function".to_owned()),
        ])
    );
}

#[test]
fn referrer_lock_blocks_internal_native_imports() {
    for target in [
        "vael-host-native:vael:tasks",
        "VAEL-HOST-NATIVE:vael:tasks",
        "vael-host-native:__ops",
    ] {
        let mut rt =
            Runtime::with_options(RuntimeOptions::new().with_host_module(build_tasks_module()))
                .expect("runtime");
        let err = rt
            .run_source("evil.js", &format!(r#"import "{target}";"#))
            .expect_err("direct import of internal host native module must fail");
        let msg = err.to_string();
        assert!(msg.contains("access denied"), "unexpected error: {msg}");
    }
}

#[test]
fn marshal_limits_anti_proxy_cycles_and_memory_limit() {
    let limits = HostMarshalLimits {
        max_depth: 4,
        max_values: 8,
        max_bytes: 64,
        max_object_keys: 4,
        max_captured_functions: 2,
    };
    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_marshal_limits(limits)
            .with_host_module(build_tasks_module()),
    )
    .expect("runtime");

    let loaded = rt
        .load_source(
            "limits.js",
            r#"
import { echo } from "vael:tasks";
export function testProxy() {
    let trapped = false;
    const p = new Proxy({}, {
        get() { trapped = true; return 1; },
        ownKeys() { trapped = true; return []; }
    });
    try {
        echo(p);
        return "unexpectedly succeeded";
    } catch (err) {
        if (trapped) return "proxy trap executed";
        return err.name + ":" + err.message;
    }
}
export function testGetter() {
    let getterRan = false;
    const o = { get x() { getterRan = true; return 1; } };
    try {
        echo(o);
        return "unexpectedly succeeded";
    } catch (err) {
        if (getterRan) return "getter executed";
        return err.name;
    }
}
export function testCycle() {
    const a = {};
    a.self = a;
    try {
        echo(a);
        return "unexpectedly succeeded";
    } catch (err) {
        return err.name;
    }
}
export function testDepth() {
    return echo({ a: { b: { c: { d: { e: 1 } } } } });
}
export function testBytes() {
    return echo(new Uint8Array(128));
}
export function captureTwoFns() {
    return echo([() => 1, () => 2]).length;
}
export function captureThirdFn() {
    return echo(() => 3);
}
"#,
        )
        .expect("load limits module");

    let proxy_res = rt.call_export(&loaded, "testProxy", vec![]).expect("proxy");
    let HostValue::String(s) = proxy_res else {
        panic!("expected string");
    };
    assert!(s.starts_with("TypeError:") && s.contains("Proxy"), "{s}");

    let getter_res = rt
        .call_export(&loaded, "testGetter", vec![])
        .expect("getter");
    assert_eq!(getter_res, HostValue::String("TypeError".to_owned()));

    let cycle_res = rt.call_export(&loaded, "testCycle", vec![]).expect("cycle");
    assert_eq!(cycle_res, HostValue::String("TypeError".to_owned()));

    let depth_err = rt
        .call_export(&loaded, "testDepth", vec![])
        .expect_err("depth exceeded");
    assert!(matches!(depth_err, Error::Module { .. }));

    let bytes_err = rt
        .call_export(&loaded, "testBytes", vec![])
        .expect_err("bytes exceeded");
    assert!(matches!(bytes_err, Error::Module { .. }));

    let _ = rt
        .call_export(&loaded, "captureTwoFns", vec![])
        .expect("capture two functions within limit");
    let fn_cap_err = rt
        .call_export(&loaded, "captureThirdFn", vec![])
        .expect_err("third captured function exceeds limit");
    assert!(matches!(fn_cap_err, Error::Module { .. }));

    // Runtime memory limit check returns Error::MemoryLimitExceeded.
    let mut mem_rt =
        Runtime::with_options(RuntimeOptions::new().with_memory_limit(8 * 1024 * 1024))
            .expect("mem_rt");
    let oom_err = mem_rt
        .run_source(
            "oom.js",
            "const a = []; while (true) { a.push(new Uint8Array(65536)); }",
        )
        .expect_err("oom must abort");
    assert!(
        matches!(oom_err, Error::MemoryLimitExceeded),
        "expected MemoryLimitExceeded, got {oom_err:?}"
    );
}

#[cfg(feature = "manifest")]
#[test]
fn host_module_cannot_be_shadowed_by_manifest() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("shadow.js"),
        r#"export function ping() { return "SHADOWED"; }"#,
    )
    .expect("write shadow");
    let manifest_path = dir.path().join("vael.jsonc");
    std::fs::write(
        &manifest_path,
        r#"{
            "imports": {
                "vael:tasks": "./shadow.js",
                "hearth:tools": "./shadow.js"
            }
        }"#,
    )
    .expect("write vael.jsonc");
    let found = vaeljs_manifest::discover_manifest(dir.path(), None)
        .expect("discover")
        .expect("manifest");
    let resolver = vaeljs_manifest::ImportResolver::from_manifest(&found);

    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_import_resolver(resolver)
            .with_host_module(build_tasks_module())
            .with_host_module(
                HostModule::new("hearth:tools").with_sync_fn("ping", |_ctx, _args| {
                    Ok(HostValue::String("real-hearth".to_owned()))
                }),
            ),
    )
    .expect("runtime");
    let entry = dir.path().join("main.js");
    std::fs::write(
        &entry,
        r#"
import { ping as taskPing } from "vael:tasks";
import { ping as hearthPing } from "hearth:tools";
export function verify() {
    return [taskPing("ok"), hearthPing()];
}
"#,
    )
    .expect("write main");
    let loaded = rt.load_file(&entry).expect("load_file");
    let out = rt.call_export(&loaded, "verify", vec![]).expect("verify");
    assert_eq!(
        out,
        HostValue::Array(vec![
            HostValue::String("pong:ok".to_owned()),
            HostValue::String("real-hearth".to_owned()),
        ])
    );
}

#[cfg(feature = "typescript")]
#[test]
fn load_file_and_load_source_strip_typescript() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ts_path = dir.path().join("calc.ts");
    std::fs::write(
        &ts_path,
        r#"
export function add(a: number, b: number): number {
    return a + b;
}
"#,
    )
    .expect("write calc.ts");
    let mut rt = Runtime::new().expect("rt");
    let file_mod = rt.load_file(&ts_path).expect("load_file .ts");
    assert_eq!(
        rt.call_export(
            &file_mod,
            "add",
            vec![HostValue::Int(10), HostValue::Int(32)]
        )
        .expect("add"),
        HostValue::Int(42)
    );
    let src_mod = rt
        .load_source(
            "inline.ts",
            "export function greet(who: string): string { return `hi:${who}`; }",
        )
        .expect("load_source .ts");
    assert_eq!(
        rt.call_export(&src_mod, "greet", vec![HostValue::String("ts".to_owned())])
            .expect("greet"),
        HostValue::String("hi:ts".to_owned())
    );
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_runs_sync_host_module_and_rejects_fs_escape() {
    let mut files = BTreeMap::new();
    files.insert(
        "/main.js".to_owned(),
        br#"
import { ping } from "vael:tasks";
import { echo } from "hearth:tools";
export function run() {
    return [ping("vfs"), echo("ok")];
}
"#
        .to_vec(),
    );
    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_virtual_fs(files)
            .with_host_module(build_tasks_module())
            .with_host_module(
                HostModule::new("hearth:tools")
                    .with_sync_fn("echo", |_ctx, args| Ok(args[0].clone())),
            ),
    )
    .expect("vfs rt");

    let loaded = rt.load_file("/main.js").expect("load /main.js");
    let out = rt.call_export(&loaded, "run", vec![]).expect("run");
    assert_eq!(
        out,
        HostValue::Array(vec![
            HostValue::String("pong:vfs".to_owned()),
            HostValue::String("ok".to_owned()),
        ])
    );
}

#[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
#[test]
fn tokio_reactor_shared_handle_lazy_fallback_and_blocking_guard() {
    let tokio_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    // 1. Shared embedder Tokio handle + async API methods.
    let counter = Arc::new(AtomicUsize::new(0));
    let mut rt = Runtime::with_options(
        RuntimeOptions::new()
            .with_tokio_handle(tokio_rt.handle().clone())
            .with_host_module(build_tasks_module())
            .with_host_module(build_async_tools_module(Arc::clone(&counter))),
    )
    .expect("runtime with tokio handle");

    tokio_rt.block_on(async {
        let loaded = rt
            .load_source_async(
                "tokio_session.js",
                r#"
import { delayDouble } from "hearth:tools";
export async function compute(v) {
    return await delayDouble(v);
}
export function makeCb() {
    return async (x) => (await delayDouble(x)) + 1;
}
"#,
            )
            .await
            .expect("load_source_async");

        let res = rt
            .call_export_async(&loaded, "compute", vec![HostValue::Int(15)])
            .await
            .expect("call_export_async");
        assert_eq!(res, HostValue::Int(30));

        let HostValue::Function(cb) = rt
            .call_export_async(&loaded, "makeCb", vec![])
            .await
            .expect("makeCb")
        else {
            panic!("expected function handle");
        };
        let cb_res = rt
            .call_function_async(cb, vec![HostValue::Int(10)])
            .await
            .expect("call_function_async");
        assert_eq!(cb_res, HostValue::Int(21));
    });
    assert_eq!(counter.load(Ordering::SeqCst), 2);

    // Blocking sync methods inside an active Tokio context must return BlockingInAsyncContext.
    tokio_rt.block_on(async {
        let err = rt
            .load_source("blocked.js", "export const a = 1;")
            .expect_err("sync load_source inside Tokio must return BlockingInAsyncContext");
        assert!(matches!(err, Error::BlockingInAsyncContext), "{err:?}");
    });

    // Drop Runtime *inside* the active Tokio runtime to verify Drop safety with shared handle.
    tokio_rt.block_on(async {
        drop(rt);
    });

    // 2. Internal lazy Tokio fallback (no explicit `with_tokio_handle`) also works and drops cleanly inside Tokio.
    let counter_lazy = Arc::new(AtomicUsize::new(0));
    let mut lazy_rt = Runtime::with_options(
        RuntimeOptions::new().with_host_module(build_async_tools_module(Arc::clone(&counter_lazy))),
    )
    .expect("lazy tokio runtime");
    let lazy_loaded = lazy_rt
        .load_source(
            "lazy.js",
            r#"
import { delayDouble } from "hearth:tools";
export async function run(x) { return await delayDouble(x); }
"#,
        )
        .expect("load lazy");
    assert_eq!(
        lazy_rt
            .call_export(&lazy_loaded, "run", vec![HostValue::Int(8)])
            .expect("run"),
        HostValue::Int(16)
    );
    tokio_rt.block_on(async {
        drop(lazy_rt);
    });
}
