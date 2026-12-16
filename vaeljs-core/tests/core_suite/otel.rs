//! Native V8 integration tests for the opt-in `vael:otel` module.

use std::fs;

use vaeljs_core::{Runtime, RuntimeOptions};

fn run_with(options: RuntimeOptions, source: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::with_options(options).map_err(|e| e.to_string())?;
    runtime.run_file(&file).map_err(|e| e.to_string())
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
const exporter = otel.createOtlpExporter({ disabled: true });
if (exporter.enabled !== false) throw new Error("disabled exporter enabled");
if (exporter.stats().state !== "disabled") throw new Error("disabled stats state");
await exporter.flush(1000);
await exporter.shutdown(1000);
await exporter[Symbol.asyncDispose]();
exporter[Symbol.dispose]();
if (exporter.stats().state !== "disabled") throw new Error("disabled state changed");
await otel.flush(1000);
await otel.shutdown(1000);
"#,
    )
    .expect("disabled lifecycle");
}

#[test]
fn policy_rejects_plaintext_loopback_without_explicit_opt_in() {
    let error = run_with(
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
    );
    error.expect("policy rejection");
}

#[test]
fn host_provider_lock_denies_even_detached_creation() {
    let error = run_with(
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
    );
    error.expect("lock rejection");
}

#[test]
fn blocked_builtin_and_missing_signal_remove_otel_surface() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(
        &file,
        r#"
if (Vael.getBuiltInModulesList().includes("vael:otel")) throw new Error("blocked listed");
if (Vael.getBuiltInModule("vael:otel") !== undefined) throw new Error("blocked registered");
let imported = false;
try { await import("vael:otel"); imported = true; } catch {}
if (imported) throw new Error("blocked importable");
"#,
    )
    .expect("write source");
    let options = RuntimeOptions::new().with_blocked_builtins(vec!["vael:fetch".to_owned()]);
    let mut runtime = Runtime::with_options(options).expect("runtime");
    runtime
        .run_file(&file)
        .expect("blocked otel via fetch policy");
}
