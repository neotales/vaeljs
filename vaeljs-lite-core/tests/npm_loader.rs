//! End-to-end QuickJS integration tests for the WinterTC `"vael"` condition in
//! npm package `"exports"` and `"imports"`, including cross-condition fallback.

#![cfg(feature = "npm")]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha512};
use tempfile::TempDir;
use vaeljs_lite_core::{Runtime, RuntimeOptions};
use vaeljs_npm::{
    CasStore, DEFAULT_REGISTRY_ORIGIN, LockedPackage, Lockfile, NpmLimits, TarballIngestor,
};

fn write_file(root: &Path, relative: &str, content: &str) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(&path, content).expect("write file");
    path
}

fn write_tar_header(name: &str, size: usize) -> [u8; 512] {
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    let copy_len = name_bytes.len().min(100);
    header[..copy_len].copy_from_slice(&name_bytes[..copy_len]);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_str = format!("{size:011o}\0");
    header[124..136].copy_from_slice(size_str.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        ");
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum: u32 = header.iter().map(|&byte| u32::from(byte)).sum();
    let csum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(csum.as_bytes());
    header
}

fn build_package_tgz(files: &[(&str, &str)]) -> (Vec<u8>, String) {
    let mut tar = Vec::new();
    for (rel_path, content) in files {
        let full_path = format!("package/{rel_path}");
        let bytes = content.as_bytes();
        tar.extend_from_slice(&write_tar_header(&full_path, bytes.len()));
        tar.extend_from_slice(bytes);
        let pad = (512 - (bytes.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).unwrap();
    let tgz = gz.finish().unwrap();
    let sri = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&tgz)));
    (tgz, sri)
}

fn seed_cas_package(cas: &CasStore, pkg_json: &str, files: &[(&str, &str)]) -> (String, String) {
    let mut all = vec![("package.json", pkg_json)];
    all.extend_from_slice(files);
    let (tgz, sri) = build_package_tgz(&all);
    let tree = TarballIngestor::new(cas.clone(), NpmLimits::default())
        .ingest(DEFAULT_REGISTRY_ORIGIN, &sri, &tgz)
        .expect("ingest package into CAS");
    (sri, tree.tree_sha256)
}

#[test]
fn vael_wintertc_condition_runs_imports_and_requires_on_lite() {
    let project = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let cas = CasStore::new(cache.path());

    let (vael_sri, vael_tree) = seed_cas_package(
        &cas,
        r##"{
            "name": "vael-cond",
            "version": "1.0.0",
            "type": "module",
            "exports": {
                ".": {
                    "vael": {
                        "types": "./types/vael.d.ts",
                        "import": "./esm/vael.mjs",
                        "require": "./cjs/vael.cjs"
                    },
                    "bun": "./esm/bun.mjs",
                    "deno": "./esm/deno.mjs",
                    "node": "./esm/node.cjs",
                    "import": "./esm/import.mjs",
                    "default": "./esm/default.mjs"
                },
                "./sub": {
                    "vael": "./esm/sub-vael.mjs",
                    "node": "./esm/sub-node.mjs",
                    "default": "./esm/sub-default.mjs"
                },
                "./probe.cjs": "./probe.cjs"
            },
            "imports": {
                "#helper": {
                    "vael": "./esm/helper-vael.mjs",
                    "node": "./esm/helper-node.mjs",
                    "default": "./esm/helper-default.mjs"
                }
            }
        }"##,
        &[
            ("types/vael.d.ts", "export declare const side: string;\n"),
            (
                "esm/vael.mjs",
                "import { kind } from '#helper';\nexport const side = 'vael-esm';\nexport const helper = kind;\n",
            ),
            ("cjs/vael.cjs", "exports.side = 'vael-cjs';\n"),
            (
                "esm/helper-vael.mjs",
                "export const kind = 'helper-vael';\n",
            ),
            ("esm/sub-vael.mjs", "export const side = 'sub-vael';\n"),
            (
                "probe.cjs",
                "const root = require('.');\nexports.side = root.side;\n",
            ),
        ],
    );

    let (plain_sri, plain_tree) = seed_cas_package(
        &cas,
        r#"{
            "name": "plain-cond",
            "version": "1.0.0",
            "type": "module",
            "exports": {
                ".": {
                    "node": "./node.cjs",
                    "import": "./esm/import.mjs",
                    "default": "./esm/default.mjs"
                },
                "./probe.cjs": "./probe.cjs"
            }
        }"#,
        &[
            ("node.cjs", "exports.side = 'node';\n"),
            ("esm/import.mjs", "export const side = 'import';\n"),
            ("esm/default.mjs", "export const side = 'default';\n"),
            (
                "probe.cjs",
                "const root = require('.');\nexports.side = root.side;\n",
            ),
        ],
    );

    let (import_sri, import_tree) = seed_cas_package(
        &cas,
        r#"{
            "name": "import-cond",
            "version": "1.0.0",
            "type": "module",
            "exports": {
                ".": {
                    "import": "./esm/import.mjs",
                    "default": "./esm/default.mjs"
                }
            }
        }"#,
        &[
            ("esm/import.mjs", "export const side = 'import';\n"),
            ("esm/default.mjs", "export const side = 'default';\n"),
        ],
    );

    let mut lock = Lockfile::new();
    for (name, sri, tree) in [
        ("vael-cond", vael_sri, vael_tree),
        ("plain-cond", plain_sri, plain_tree),
        ("import-cond", import_sri, import_tree),
    ] {
        lock.specifiers
            .insert(format!("{name}@^1.0.0"), format!("{name}@1.0.0"));
        lock.packages.insert(
            format!("{name}@1.0.0"),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: sri,
                tree_sha256: Some(tree),
                tarball_url: format!("https://registry.npmjs.org/{name}/-/1.0.0.tgz"),
                dependencies: BTreeMap::new(),
            },
        );
    }
    lock.write_atomic(&project.path().join("vael.lock"))
        .unwrap();

    write_file(
        project.path(),
        "package.json",
        r##"{
            "name": "cond-app",
            "version": "0.1.0",
            "type": "module",
            "imports": {
                "#backend": {
                    "vael": "./src/vael.js",
                    "node": "./src/node.js",
                    "default": "./src/default.js"
                }
            }
        }"##,
    );
    write_file(
        project.path(),
        "src/vael.js",
        "export const backend = 'vael';\n",
    );
    write_file(
        project.path(),
        "src/node.js",
        "export const backend = 'node';\n",
    );
    write_file(
        project.path(),
        "src/default.js",
        "export const backend = 'default';\n",
    );

    let main = write_file(
        project.path(),
        "main.mjs",
        r##"
import { side, helper } from "npm:vael-cond@^1.0.0";
import probe from "npm:vael-cond@^1.0.0/probe.cjs";
import * as sub from "npm:vael-cond@^1.0.0/sub";
import plain from "npm:plain-cond@^1.0.0";
import plainProbe from "npm:plain-cond@^1.0.0/probe.cjs";
import * as importOnly from "npm:import-cond@^1.0.0";
import { backend } from "#backend";

if (side !== "vael-esm") throw new Error("vael exports import: " + side);
if (helper !== "helper-vael") throw new Error("vael package #imports: " + helper);
if (sub.side !== "sub-vael") throw new Error("vael subpath: " + sub.side);
if (probe.side !== "vael-cjs") throw new Error("vael exports require: " + probe.side);
if (backend !== "vael") throw new Error("project #imports: " + backend);
if (plain.side !== "node") throw new Error("plain node fallback: " + plain.side);
if (plainProbe.side !== "node") throw new Error("plain require fallback: " + plainProbe.side);
if (importOnly.side !== "import") throw new Error("import fallback: " + importOnly.side);
"##,
    );

    Runtime::with_options(RuntimeOptions::new().with_npm_cache_dir(cache.path()))
        .unwrap()
        .run_file(&main)
        .expect("vael condition runs on QuickJS import and require paths");
    assert!(!project.path().join("node_modules").exists());
}
