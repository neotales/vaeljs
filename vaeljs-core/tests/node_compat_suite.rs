//! Consolidated `node:*` compatibility integration tests for `vaeljs-core`.

#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_audit_regressions.rs"]
mod node_audit_regressions;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_builtins.rs"]
mod node_builtins;
#[path = "node_compat_suite/node_compat.rs"]
mod node_compat;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_compat_tier1.rs"]
mod node_compat_tier1;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_compat_tier2.rs"]
mod node_compat_tier2;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_dgram.rs"]
mod node_dgram;
#[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
#[path = "node_compat_suite/node_ffi.rs"]
mod node_ffi;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_globals.rs"]
mod node_globals;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_quic.rs"]
mod node_quic;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_sea_repl.rs"]
mod node_sea_repl;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_vm.rs"]
mod node_vm;
