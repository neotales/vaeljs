//! Consolidated `vaeljs-lite-core` `node:*` integration tests, grouped by shared `required-features = ["node-compat"]`.

#![cfg(feature = "node-compat")]

#[cfg(feature = "node-compat")]
#[path = "node_suite/node_compat_tier2.rs"]
mod node_compat_tier2;

#[cfg(feature = "node-compat")]
#[path = "node_suite/worker_bridge.rs"]
mod worker_bridge;

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[path = "node_suite/node_vm.rs"]
mod node_vm;

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[path = "node_suite/node_dgram.rs"]
mod node_dgram;
