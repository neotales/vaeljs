//! Consolidated `node:*` compatibility integration tests for `vaeljs-core`.

#[path = "node_compat_suite/node_compat.rs"]
mod node_compat;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_compat_tier1.rs"]
mod node_compat_tier1;
#[cfg(feature = "node-compat")]
#[path = "node_compat_suite/node_compat_tier2.rs"]
mod node_compat_tier2;
