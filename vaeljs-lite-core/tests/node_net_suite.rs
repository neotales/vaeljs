//! Consolidated `vaeljs-lite-core` node networking integration tests, grouped by shared `required-features = ["node-compat", "timers"]`.

#![cfg(all(feature = "node-compat", feature = "timers"))]

#[cfg(not(target_arch = "wasm32"))]
#[path = "node_net_suite/node_lite_net.rs"]
mod node_lite_net;

#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "node-compat",
    feature = "timers"
))]
#[path = "node_net_suite/node_net_tls_dns.rs"]
mod node_net_tls_dns;
