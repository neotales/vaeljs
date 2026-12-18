//! Consolidated `vaeljs-std` HTTP integration tests (`http` + fuzz harness), grouped by shared `required-features = ["http"]`.

#![cfg(feature = "http")]

#[path = "http_suite/http.rs"]
mod http;

#[path = "http_suite/fuzz_http_router_cookies.rs"]
mod fuzz_http_router_cookies;
