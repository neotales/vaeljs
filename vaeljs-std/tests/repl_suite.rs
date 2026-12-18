//! Consolidated `vaeljs-std` REPL integration tests (editor + history), grouped by shared `required-features = ["repl"]`.

#![cfg(feature = "repl")]

#[path = "repl_suite/repl_editor.rs"]
mod repl_editor;

#[path = "repl_suite/repl_history.rs"]
mod repl_history;
