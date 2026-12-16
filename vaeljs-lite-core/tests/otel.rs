#![cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]

//! Native QuickJS integration tests for the opt-in `vael:otel` module.

use vaeljs_lite_core::{HostModule, HostValue, Runtime, RuntimeOptions};

fn run_with(options: RuntimeOptions, source: &str) -> Result<(), String> {
    let mut runtime = Runtime::with_options(options).map_err(|e| e.to_string())?;
    runtime
        .run_source("otel.js", source)
        .map_err(|e| e.to_string())
}

#[test]
fn module_surface_and_disabled_lifecycle_are_bounded() {
    run_with(
        RuntimeOptions::new(),
        r#"
import * as otel from "vael:otel";
const keys = Object.keys(otel).sort().join(",");
if (keys !== "OtelError,OtlpExporter,OtlpLogProvider,OtlpMeterProvider,OtlpTracerProvider,configureOtel,createOtlpExporter,flush,shutdown") {
    throw new Error(`keys: ${keys}`);
}
const registry = Vael.getBuiltInModule("vael:otel");
if (registry === undefined || Object.keys(registry).sort().join(",") !== keys) {
    throw new Error("registry surface mismatch");
}
if (Object.prototype.hasOwnProperty.call(otel, "default")) throw new Error("unexpected default export");
const dynamic = await import("VAEL:otel");
if (dynamic.configureOtel !== otel.configureOtel) throw new Error("case-normalized module differed");
const exporter = otel.createOtlpExporter({ disabled: true });
if (exporter.enabled !== false) throw new Error("disabled exporter enabled");
if (exporter.stats().state !== "disabled") throw new Error("disabled stats state");
await exporter.flush(1000);
await exporter.shutdown(1000);
await exporter[Symbol.asyncDispose]();
exporter[Symbol.dispose]();
"#,
    )
    .expect("disabled lifecycle");
}

#[test]
fn policy_and_lock_reject_before_creation() {
    run_with(
        RuntimeOptions::new(),
        r#"
import { createOtlpExporter } from "vael:otel";
let code = "";
try {
    createOtlpExporter({ endpoint: "http://127.0.0.1:4318" });
} catch (error) {
    code = error && error.code;
}
if (code !== "VAEL_OTEL_POLICY") throw new Error(`unexpected code: ${code}`);
"#,
    )
    .expect("policy rejection");

    run_with(
        RuntimeOptions::new().with_telemetry_provider_lock(true),
        r#"
import { createOtlpExporter } from "vael:otel";
let code = "";
try {
    createOtlpExporter({ disabled: true });
} catch (error) {
    code = error && error.code;
}
if (code !== "VAEL_TELEMETRY_PROVIDER_LOCKED") throw new Error(`unexpected code: ${code}`);
"#,
    )
    .expect("lock rejection");
}

#[cfg(feature = "virtual-fs")]
#[test]
fn virtual_fs_hides_and_rejects_otel() {
    run_with(
        RuntimeOptions::new().with_virtual_fs(Default::default()),
        r#"
if (Vael.getBuiltInModulesList().includes("vael:otel")) throw new Error("virtually listed");
if (Vael.getBuiltInModule("vael:otel") !== undefined) throw new Error("virtually registered");
let imported = false;
try { await import("vael:otel"); imported = true; } catch {}
if (imported) throw new Error("virtually importable");
"#,
    )
    .expect("virtual-fs rejection");
}

#[test]
fn blocked_builtin_removes_otel_surface() {
    run_with(
        RuntimeOptions::new().with_blocked_builtins(vec!["vael:otel".to_owned()]),
        r#"
import { getDefaultProvider } from "vael:log";
void getDefaultProvider();
if (Vael.getBuiltInModulesList().includes("vael:otel")) throw new Error("listed");
if (Vael.getBuiltInModule("vael:otel") !== undefined) throw new Error("registered");
let imported = false;
try { await import("vael:otel"); imported = true; } catch {}
if (imported) throw new Error("importable");
"#,
    )
    .expect("blocked otel");
}

#[test]
fn blocked_dependency_hides_otel_before_and_after_telemetry_sibling_import() {
    run_with(
        RuntimeOptions::new().with_blocked_builtins(vec!["vael:fetch".to_owned()]),
        r#"
import { getDefaultProvider } from "vael:log";
void getDefaultProvider();
if (Vael.getBuiltInModulesList().includes("vael:otel")) throw new Error("dependency-blocked listed");
if (Vael.getBuiltInModule("vael:otel") !== undefined) throw new Error("dependency-blocked registered");
let imported = false;
try { await import("vael:otel"); imported = true; } catch {}
if (imported) throw new Error("dependency-blocked importable");
"#,
    )
    .expect("blocked dependency otel");
}

#[test]
fn pre_import_intrinsic_tampering_does_not_break_lazy_otel_import() {
    run_with(
        RuntimeOptions::new(),
        r#"
const origDefine = Object.defineProperty;
const origApply = Function.prototype.apply;
const origCall = Function.prototype.call;
const origThen = Promise.prototype.then;
const origWeakGet = WeakMap.prototype.get;
const origWeakSet = WeakMap.prototype.set;
const origMapGet = Map.prototype.get;
const origMapSet = Map.prototype.set;
const origSetHas = Set.prototype.has;
const origPush = Array.prototype.push;
const origStringify = JSON.stringify;
let tamperedDispatch = false;
try {
    Object.defineProperty = function () { throw new Error("tampered defineProperty"); };
    Function.prototype.apply = function () { tamperedDispatch = true; throw new Error("tampered apply"); };
    Function.prototype.call = function () { tamperedDispatch = true; throw new Error("tampered call"); };
    Promise.prototype.then = function () { throw new Error("tampered then"); };
    WeakMap.prototype.get = function () { throw new Error("tampered weak get"); };
    WeakMap.prototype.set = function () { throw new Error("tampered weak set"); };
    Map.prototype.get = function () { throw new Error("tampered map get"); };
    Map.prototype.set = function () { throw new Error("tampered map set"); };
    Set.prototype.has = function () { throw new Error("tampered set has"); };
    Array.prototype.push = function () { throw new Error("tampered push"); };
    JSON.stringify = function () { throw new Error("tampered stringify"); };
    const otel = await import("vael:otel");
    const exporter = otel.createOtlpExporter({ disabled: true });
    if (exporter.enabled !== false) throw new Error("disabled exporter enabled");
    if (exporter.stats().state !== "disabled") throw new Error("disabled state mismatch");
    exporter[Symbol.dispose]();
    if (tamperedDispatch) throw new Error("tampered apply/call was invoked");
} finally {
    Object.defineProperty = origDefine;
    Function.prototype.apply = origApply;
    Function.prototype.call = origCall;
    Promise.prototype.then = origThen;
    WeakMap.prototype.get = origWeakGet;
    WeakMap.prototype.set = origWeakSet;
    Map.prototype.get = origMapGet;
    Map.prototype.set = origMapSet;
    Set.prototype.has = origSetHas;
    Array.prototype.push = origPush;
    JSON.stringify = origStringify;
}
"#,
    )
    .expect("tampered lazy import");
}

#[test]
fn locked_provider_dispatch_survives_intrinsic_tampering() {
    run_with(
        RuntimeOptions::new(),
        r#"
import { MemoryProvider, getDefaultProvider, setDefaultProvider } from "vael:log";
import { createOtlpExporter } from "vael:otel";
const memory = new MemoryProvider();
setDefaultProvider(memory, { lock: true });
const origApply = Function.prototype.apply;
const origCall = Function.prototype.call;
let tampered = false;
try {
    Function.prototype.apply = function () { tampered = true; throw new Error("tampered apply"); };
    Function.prototype.call = function () { tampered = true; throw new Error("tampered call"); };
    const provider = getDefaultProvider();
    provider.emit({
        timestamp: new Date().toISOString(),
        level: "info",
        target: "tamper.test",
        logger: "tamper.test",
        message: "still delivered",
        fields: {},
    });
    const detached = createOtlpExporter({ disabled: true });
    if (detached.enabled !== false) throw new Error("detached disabled creation failed under tamper");
    detached[Symbol.dispose]();
    if (tampered) throw new Error("tampered dispatch used");
} finally {
    Function.prototype.apply = origApply;
    Function.prototype.call = origCall;
}
if (memory.records.length !== 1) throw new Error(`records ${memory.records.length}`);
if (memory.records[0].message !== "still delivered") throw new Error("record content mismatch");
"#,
    )
    .expect("tampered locked dispatch");
}

#[test]
fn host_override_of_telemetry_dependency_hides_otel_surface() {
    let options = RuntimeOptions::new().with_host_module(
        HostModule::new("vael:fetch")
            .allow_override_builtin(true)
            .with_sync_fn("marker", |_ctx, _args| {
                Ok(HostValue::String("host-fetch".to_owned()))
            }),
    );
    run_with(
        options,
        r#"
import { getDefaultProvider } from "vael:log";
void getDefaultProvider();
if (Vael.getBuiltInModulesList().includes("vael:otel")) throw new Error("override listed");
if (Vael.getBuiltInModule("vael:otel") !== undefined) throw new Error("override registered");
let imported = false;
try { await import("vael:otel"); imported = true; } catch {}
if (imported) throw new Error("override importable");
"#,
    )
    .expect("host override dependency hides otel");
}
