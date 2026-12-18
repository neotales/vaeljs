//! Consolidated `vaeljs-std` HTML integration tests (`html` + fuzz harness), grouped by shared `required-features = ["html"]`.

#![cfg(feature = "html")]

#[path = "html_suite/html.rs"]
mod html;

#[path = "html_suite/fuzz_html.rs"]
mod fuzz_html;
