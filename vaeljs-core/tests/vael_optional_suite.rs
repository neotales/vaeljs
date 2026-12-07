//! Consolidated optional-feature `vael:*` integration tests for `vaeljs-core`.

#[path = "vael_optional_suite/ansi_fmt.rs"]
mod ansi_fmt;
#[cfg(feature = "vael-archive")]
#[path = "vael_optional_suite/archive.rs"]
mod archive;
#[cfg(feature = "vael-exec")]
#[path = "vael_optional_suite/exec.rs"]
mod exec;
#[cfg(feature = "vael-fetch")]
#[path = "vael_optional_suite/fetch.rs"]
mod fetch;
#[path = "vael_optional_suite/http.rs"]
mod http;
#[cfg(feature = "vael-resilience")]
#[path = "vael_optional_suite/resilience_oracle.rs"]
mod resilience_oracle;
