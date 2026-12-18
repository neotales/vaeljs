//! Consolidated `vaeljs-lite-core` runtime integration tests with no feature gate (runtime, top-level await, timers/modules, embedder host, worker threads, import attributes, feature flags).

#[path = "runtime_suite/runtime.rs"]
mod runtime;

#[path = "runtime_suite/top_level_await.rs"]
mod top_level_await;

#[path = "runtime_suite/timers_and_modules.rs"]
mod timers_and_modules;

#[path = "runtime_suite/embedder_host.rs"]
mod embedder_host;

#[path = "runtime_suite/worker_thread_runtime.rs"]
mod worker_thread_runtime;

#[path = "runtime_suite/import_with.rs"]
mod import_with;

#[path = "runtime_suite/feature_flags.rs"]
mod feature_flags;
