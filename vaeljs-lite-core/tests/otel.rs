#![cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]

//! Native QuickJS integration tests for the opt-in `vael:otel` module.

use vaeljs_lite_core::{Runtime, RuntimeOptions};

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

#[cfg(all(feature = "node-compat", feature = "vael-otel"))]
#[test]
fn blocked_builtin_removes_otel_surface() {
    run_with(
        RuntimeOptions::new().with_blocked_builtins(vec!["vael:otel".to_owned()]),
        r#"
if (Vael.getBuiltInModulesList().includes("vael:otel")) throw new Error("listed");
if (Vael.getBuiltInModule("vael:otel") !== undefined) throw new Error("registered");
let imported = false;
try { await import("vael:otel"); imported = true; } catch {}
if (imported) throw new Error("importable");
"#,
    )
    .expect("blocked otel");
}
