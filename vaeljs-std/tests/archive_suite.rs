//! Consolidated `vaeljs-std` archive integration tests (archive suite + fuzz archives), grouped by shared `required-features = ["archive"]`.

#![cfg(feature = "archive")]

#[path = "archive_suite/archive.rs"]
mod archive;

#[path = "archive_suite/fuzz_archives.rs"]
mod fuzz_archives;
