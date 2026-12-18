//! Shared metadata, ECMAScript source, and the Rust `tracing` bridge for the
//! `vael:log`, `vael:trace`, and `vael:metrics` engine-neutral modules.
//!
//! The runtime logic for all three modules lives in `telemetry.js` as a
//! single self-contained factory function
//! `(function installVaelTelemetry(host, promiseHooks) { ... })` returning frozen
//! `{ log, trace, metrics }` module objects over one intrinsic
//! async-context carrier. Neither file depends on V8 or QuickJS and neither
//! pulls in Tokio, so the modules are available identically on the V8
//! runtime, the zero-Tokio QuickJS runtime, and `wasm32`.
//!
//! # Rust `tracing` bridge
//!
//! Libraries in this workspace never install a global `tracing` subscriber.
//! Embedders that *have* installed one (service binaries via
//! `tracing_subscriber`) can forward host events into it with
//! [`emit_tracing_event`], which compiles to a cheap no-op when no
//! subscriber is active or the `vael-trace` feature is disabled. Hosts that
//! want JavaScript telemetry locked against script replacement pass
//! `RuntimeOptions::with_telemetry_provider_lock(true)` on either engine;
//! the JavaScript factories then start with every default provider locked.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:log` module specifier and registry key.
pub const LOG_SPECIFIER: &str = "vael:log";
/// The canonical `vael:trace` module specifier and registry key.
pub const TRACE_SPECIFIER: &str = "vael:trace";
/// The canonical `vael:metrics` module specifier and registry key.
pub const METRICS_SPECIFIER: &str = "vael:metrics";

/// The named exports of `vael:log`, matching `telemetry_log.esm.js`.
pub const LOG_EXPORTS: &[&str] = &[
    "ConsoleProvider",
    "FileLogger",
    "FileProvider",
    "JsonProvider",
    "LogLevel",
    "Logger",
    "MemoryProvider",
    "NoopProvider",
    "SecretRedactor",
    "TelemetryError",
    "createFileLogger",
    "createJsonLogger",
    "createLogFilter",
    "createLogger",
    "defineLogProvider",
    "getDefaultProvider",
    "getGlobalLogger",
    "getLogFilter",
    "parseLogFilter",
    "resetDefaultProvider",
    "resetGlobalLogger",
    "resetLogFilter",
    "setDefaultProvider",
    "setGlobalLogger",
    "setLogFilter",
];

/// The canonical `vael:log/json` module specifier and registry key.
pub const LOG_JSON_SPECIFIER: &str = "vael:log/json";

/// The named exports of `vael:log/json`, matching `telemetry_log_json.esm.js`.
pub const LOG_JSON_EXPORTS: &[&str] = &[
    "JsonProvider",
    "createJsonLogger",
    "formatJson",
    "formatNdjson",
];

/// The canonical `vael:log/file` module specifier and registry key.
#[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
pub const LOG_FILE_SPECIFIER: &str = "vael:log/file";

/// The named exports of `vael:log/file`, matching `telemetry_log_file.esm.js`.
#[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
pub const LOG_FILE_EXPORTS: &[&str] = &["FileLogger", "FileProvider", "createFileLogger"];

/// The named exports of `vael:trace`, matching `telemetry_trace.esm.js`.
pub const TRACE_EXPORTS: &[&str] = &[
    "ConsoleTracerProvider",
    "MemoryTracerProvider",
    "NoopTracerProvider",
    "Span",
    "Tracer",
    "activeContext",
    "defineTracerProvider",
    "disableAutoInstrumentation",
    "enableAutoInstrumentation",
    "extractBaggage",
    "extractTraceContext",
    "formatBaggage",
    "formatTraceparent",
    "getActiveSpan",
    "getBaggage",
    "getBaggageEntry",
    "getTracer",
    "getTracerProvider",
    "injectBaggageHeader",
    "injectTraceHeaders",
    "parseBaggage",
    "parseTraceparent",
    "parseTracestate",
    "setTracerProvider",
    "startSpan",
    "withBaggage",
    "withContext",
    "withSpan",
];

/// The named exports of `vael:metrics`, matching `telemetry_metrics.esm.js`.
pub const METRICS_EXPORTS: &[&str] = &[
    "ConsoleMeterProvider",
    "MemoryMeterProvider",
    "NoopMeterProvider",
    "createMeter",
    "defineMeterProvider",
    "getMeter",
    "getMeterProvider",
    "renderConsoleSummary",
    "renderPrometheus",
    "setMeterProvider",
    "snapshotMetrics",
];

/// Factory expression `(function installVaelTelemetry(host, promiseHooks) { ... })`
/// returning the frozen `{ log, trace, metrics }` module-object bundle.
pub const INSTALLER_SOURCE: &str = concat!("(\n", include_str!("telemetry.js"), "\n)");

/// ECMAScript module source for `vael:log`.
pub const LOG_ESM_SOURCE: &str = include_str!("telemetry_log.esm.js");
/// ECMAScript module source for `vael:log/json`.
pub const LOG_JSON_ESM_SOURCE: &str = include_str!("telemetry_log_json.esm.js");
/// ECMAScript module source for `vael:log/file`.
#[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
pub const LOG_FILE_ESM_SOURCE: &str = include_str!("telemetry_log_file.esm.js");
/// ECMAScript module source for `vael:trace`.
pub const TRACE_ESM_SOURCE: &str = include_str!("telemetry_trace.esm.js");
/// ECMAScript module source for `vael:metrics`.
pub const METRICS_ESM_SOURCE: &str = include_str!("telemetry_metrics.esm.js");

/// The canonical `vael:otel` module specifier and registry key.
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
pub const OTEL_SPECIFIER: &str = "vael:otel";

/// The named exports of `vael:otel`, matching `telemetry_otel.esm.js`.
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
pub const OTEL_EXPORTS: &[&str] = &[
    "OtelError",
    "OtlpExporter",
    "OtlpLogProvider",
    "OtlpMeterProvider",
    "OtlpTracerProvider",
    "configureOtel",
    "createOtlpExporter",
    "flush",
    "shutdown",
];

/// Factory expression `(function installOtel(ops, internals) { ... })`.
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
pub const OTEL_INSTALLER_SOURCE: &str = concat!("(\n", include_str!("otel.js"), "\n)");

/// ECMAScript module source for `vael:otel`.
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
pub const OTEL_ESM_SOURCE: &str = include_str!("telemetry_otel.esm.js");

/// Shared descriptor for `vael:log`.
pub const LOG_MODULE: BuiltinModule = BuiltinModule {
    specifier: LOG_SPECIFIER,
    exports: LOG_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:log/json`.
pub const LOG_JSON_MODULE: BuiltinModule = BuiltinModule {
    specifier: LOG_JSON_SPECIFIER,
    exports: LOG_JSON_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:log/file`.
#[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
pub const LOG_FILE_MODULE: BuiltinModule = BuiltinModule {
    specifier: LOG_FILE_SPECIFIER,
    exports: LOG_FILE_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:trace`.
pub const TRACE_MODULE: BuiltinModule = BuiltinModule {
    specifier: TRACE_SPECIFIER,
    exports: TRACE_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:metrics`.
pub const METRICS_MODULE: BuiltinModule = BuiltinModule {
    specifier: METRICS_SPECIFIER,
    exports: METRICS_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:otel`.
#[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
pub const OTEL_MODULE: BuiltinModule = BuiltinModule {
    specifier: OTEL_SPECIFIER,
    exports: OTEL_EXPORTS,
    backend: Backend::Ecmascript,
};

/// Severity of a host event forwarded through [`emit_tracing_event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TracingSeverity {
    /// Verbose diagnostic detail.
    Trace,
    /// Developer-facing diagnostics.
    Debug,
    /// Normal operational event.
    Info,
    /// Recoverable failure or degraded state.
    Warn,
    /// Operation failure.
    Error,
}

impl TracingSeverity {
    /// Parses a case-insensitive level name; unknown names map to `Info`.
    pub fn parse(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "trace" => Self::Trace,
            "debug" => Self::Debug,
            "warn" | "warning" => Self::Warn,
            "error" => Self::Error,
            _ => Self::Info,
        }
    }

    /// The lowercase level name used in structured records.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

/// Emits one structured host event through the process-wide `tracing`
/// dispatcher when a subscriber is installed by the host application.
///
/// This bridge never installs a subscriber itself: with no subscriber (or
/// without the `vael-trace` feature) every call is a fixed-cost no-op beyond
/// the level check, satisfying the library rule that embeddable runtimes
/// must not pollute the host's global tracing state. The message is treated
/// as untrusted text and is only ever a field value, never a format string.
pub fn emit_tracing_event(
    severity: TracingSeverity,
    #[allow(unused_variables)] target: &str,
    message: &str,
) {
    #[cfg(feature = "vael-trace")]
    {
        match severity {
            TracingSeverity::Trace => {
                tracing::trace!(vael_target = %target, vael_message = %message)
            }
            TracingSeverity::Debug => {
                tracing::debug!(vael_target = %target, vael_message = %message)
            }
            TracingSeverity::Info => {
                tracing::info!(vael_target = %target, vael_message = %message)
            }
            TracingSeverity::Warn => {
                tracing::warn!(vael_target = %target, vael_message = %message)
            }
            TracingSeverity::Error => {
                tracing::error!(vael_target = %target, vael_message = %message)
            }
        }
    }
    #[cfg(not(feature = "vael-trace"))]
    {
        let _ = (severity, target, message);
    }
}

/// Reports whether a `tracing` subscriber with at least `severity` enabled
/// is currently installed by the host. Always `false` when the `vael-trace`
/// feature is disabled, because the dispatcher is never consulted.
pub fn tracing_subscriber_active(severity: TracingSeverity) -> bool {
    #[cfg(feature = "vael-trace")]
    {
        use tracing::level_filters::LevelFilter;
        let max = LevelFilter::current();
        let wanted = match severity {
            TracingSeverity::Trace => LevelFilter::TRACE,
            TracingSeverity::Debug => LevelFilter::DEBUG,
            TracingSeverity::Info => LevelFilter::INFO,
            TracingSeverity::Warn => LevelFilter::WARN,
            TracingSeverity::Error => LevelFilter::ERROR,
        };
        wanted <= max
    }
    #[cfg(not(feature = "vael-trace"))]
    {
        let _ = severity;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_are_sorted_unique_and_match_esm() {
        for (exports, esm, module) in [
            (LOG_EXPORTS, LOG_ESM_SOURCE, &LOG_MODULE),
            (LOG_JSON_EXPORTS, LOG_JSON_ESM_SOURCE, &LOG_JSON_MODULE),
            (TRACE_EXPORTS, TRACE_ESM_SOURCE, &TRACE_MODULE),
            (METRICS_EXPORTS, METRICS_ESM_SOURCE, &METRICS_MODULE),
            #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
            (LOG_FILE_EXPORTS, LOG_FILE_ESM_SOURCE, &LOG_FILE_MODULE),
            #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
            (OTEL_EXPORTS, OTEL_ESM_SOURCE, &OTEL_MODULE),
        ] {
            for pair in exports.windows(2) {
                assert!(
                    pair[0] < pair[1],
                    "EXPORTS not strictly sorted: {} >= {}",
                    pair[0],
                    pair[1]
                );
            }
            for name in exports {
                let binding = format!("export const {name} =");
                assert!(
                    esm.contains(&binding),
                    "missing ESM export binding: {binding}"
                );
            }
            assert_eq!(module.exports, exports);
        }
        assert!(INSTALLER_SOURCE.contains("function installVaelTelemetry(host, promiseHooks)"));
        assert_eq!(LOG_MODULE.specifier, "vael:log");
        assert_eq!(LOG_JSON_MODULE.specifier, "vael:log/json");
        #[cfg(all(feature = "vael-log", not(target_arch = "wasm32")))]
        assert_eq!(LOG_FILE_MODULE.specifier, "vael:log/file");
        assert_eq!(TRACE_MODULE.specifier, "vael:trace");
        assert_eq!(METRICS_MODULE.specifier, "vael:metrics");
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        {
            assert_eq!(OTEL_MODULE.specifier, "vael:otel");
            assert!(OTEL_INSTALLER_SOURCE.contains("function installOtel(ops, internals)"));
            assert_eq!(OTEL_EXPORTS.len(), 9);
        }
    }

    #[test]
    fn severity_names_round_trip() {
        for (name, severity) in [
            ("trace", TracingSeverity::Trace),
            ("DEBUG", TracingSeverity::Debug),
            ("Warn", TracingSeverity::Warn),
            ("error", TracingSeverity::Error),
            ("other", TracingSeverity::Info),
        ] {
            assert_eq!(TracingSeverity::parse(name), severity);
        }
        // Without a host-installed subscriber this must stay a quiet no-op.
        emit_tracing_event(TracingSeverity::Info, "vaeljs_builtins::telemetry", "probe");
        let _ = tracing_subscriber_active(TracingSeverity::Info);
    }
}
