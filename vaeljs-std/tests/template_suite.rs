//! Consolidated `vaeljs-std` template integration tests (`template` + fuzz harness), grouped by shared `required-features = ["template"]`.

#![cfg(feature = "template")]

#[path = "template_suite/template.rs"]
mod template;

#[path = "template_suite/fuzz_templates.rs"]
mod fuzz_templates;
