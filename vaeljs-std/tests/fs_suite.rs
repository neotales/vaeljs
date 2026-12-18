//! Consolidated `vaeljs-std` filesystem integration tests (`fs` + `fs_acl`), grouped by shared `required-features = ["fs"]`. `fs_parity` stays separate because it self-spawns by `--exact` name.

#![cfg(feature = "fs")]

#[path = "fs_suite/fs.rs"]
mod fs;

#[path = "fs_suite/fs_acl.rs"]
mod fs_acl;
