//! Import-map `jsr:` load from `vael.lock` on QuickJS.
//!
//! This is its own test target with `required-features = ["manifest", "npm"]`
//! so `cargo test --test jsr_lock_manifest` does not compile the assertion out
//! when the `manifest` feature is off (the moved `jsr_lock` tests now live in
//! `npm_suite`). Cargo skips this target until that feature is enabled, which
//! `cargo test --features manifest` does.

#![cfg(all(feature = "manifest", feature = "npm"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use vaeljs_lite_core::{Runtime, RuntimeOptions};
use vaeljs_npm::{
    AddOptions, JsrFetchError, JsrRegistry, NpmRegistry, PackageName, Packument, ResolverError,
    add_packages_with_jsr, sha256_hex,
};
use vaeljs_remote::jsr::{PackageId, PackageVersion};

fn write_file(root: &Path, relative: &str, content: &str) -> PathBuf {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, content).unwrap();
    path
}

struct Docs {
    bodies: BTreeMap<String, Vec<u8>>,
    fetched: Mutex<Vec<String>>,
}

impl Docs {
    fn insert(&mut self, key: &str, bytes: impl AsRef<[u8]>) {
        self.bodies.insert(key.to_owned(), bytes.as_ref().to_vec());
    }

    fn get(&self, key: &str) -> Result<Vec<u8>, JsrFetchError> {
        self.fetched.lock().unwrap().push(key.to_owned());
        self.bodies.get(key).cloned().ok_or(JsrFetchError::NotFound)
    }
}

impl JsrRegistry for Docs {
    fn package_metadata(&self, package: &PackageId) -> Result<Vec<u8>, JsrFetchError> {
        self.get(&format!("meta:{package}"))
    }
    fn version_metadata(&self, package: &PackageVersion) -> Result<Vec<u8>, JsrFetchError> {
        self.get(&format!("ver:{package}"))
    }
    fn file(&self, package: &PackageVersion, path: &str) -> Result<Vec<u8>, JsrFetchError> {
        self.get(&format!("file:{package}{path}"))
    }
}

struct NpmMock;

impl NpmRegistry for NpmMock {
    fn registry_origin(&self) -> &str {
        "https://registry.npmjs.org"
    }
    fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
        Err(ResolverError::Registry {
            package: package_name.to_string(),
            reason: "unused".to_owned(),
        })
    }
    fn fetch_tarball(&self, url: &str, _: &str) -> Result<Vec<u8>, ResolverError> {
        Err(ResolverError::Registry {
            package: url.to_owned(),
            reason: "unused".to_owned(),
        })
    }
}

fn install(dir: &Path, cache: &Path) {
    let mod_ts = "export { assertEquals } from \"./assert.ts\";\n";
    let assert_ts = "import { equal } from \"jsr:@std/internal@^1.0.6/format\";\nexport function assertEquals(actual, expected) { if (!equal(actual, expected)) throw new Error(\"not equal\"); }\n";
    let extra_ts = "export const extra = 1;\n";
    let test_ts = "export const leaked = true;\n";
    let internal_mod = "export { equal } from \"./format.ts\";\n";
    let format_ts = "export function equal(a, b) { return a === b; }\n";
    let mut docs = Docs {
        bodies: BTreeMap::new(),
        fetched: Mutex::new(Vec::new()),
    };
    docs.insert(
        "meta:@std/assert",
        r#"{"scope":"std","name":"assert","versions":{"1.0.13":{}}}"#,
    );
    docs.insert(
        "ver:@std/assert@1.0.13",
        version_meta(
            &[
                ("/mod.ts", mod_ts),
                ("/assert.ts", assert_ts),
                ("/extra.ts", extra_ts),
                ("/assert_test.ts", test_ts),
            ],
            r#"{ ".": "./mod.ts", "./extra": "./extra.ts" }"#,
            r#"{"/mod.ts":{"dependencies":[{"type":"static","specifier":"./assert.ts"}]},"/assert.ts":{"dependencies":[{"type":"static","specifier":"jsr:@std/internal@^1.0.6/format"}]},"/extra.ts":{},"/assert_test.ts":{"dependencies":[{"type":"static","specifier":"./assert.ts"}]}}"#,
        ),
    );
    for (path, body) in [
        ("/mod.ts", mod_ts),
        ("/assert.ts", assert_ts),
        ("/extra.ts", extra_ts),
        ("/assert_test.ts", test_ts),
    ] {
        docs.insert(&format!("file:@std/assert@1.0.13{path}"), body);
    }
    docs.insert(
        "meta:@std/internal",
        r#"{"scope":"std","name":"internal","versions":{"1.0.6":{}}}"#,
    );
    docs.insert(
        "ver:@std/internal@1.0.6",
        version_meta(
            &[("/mod.ts", internal_mod), ("/format.ts", format_ts)],
            r#"{ ".": "./mod.ts", "./format": "./format.ts" }"#,
            r#"{"/mod.ts":{"dependencies":[{"type":"static","specifier":"./format.ts"}]},"/format.ts":{}}"#,
        ),
    );
    for (path, body) in [("/mod.ts", internal_mod), ("/format.ts", format_ts)] {
        docs.insert(&format!("file:@std/internal@1.0.6{path}"), body);
    }
    add_packages_with_jsr(
        &AddOptions {
            cwd: dir.to_path_buf(),
            auto_install_peers: true,
            config: None,
            name: None,
            package_name: Some("@app/demo".to_owned()),
            dev: false,
            offline: false,
            specifiers: vec!["jsr:@std/assert@1.0.13".to_owned()],
            cache_root: cache.to_path_buf(),
        },
        Some(&NpmMock),
        Some(&docs),
    )
    .expect("install fixture");
}

fn version_meta(files: &[(&str, &str)], exports: &str, graph: &str) -> String {
    let mut manifest = String::new();
    for (index, (path, body)) in files.iter().enumerate() {
        if index > 0 {
            manifest.push(',');
        }
        manifest.push_str(&format!(
            r#""{path}":{{"size":{},"checksum":"sha256-{}"}}"#,
            body.len(),
            sha256_hex(body.as_bytes())
        ));
    }
    format!(r#"{{"manifest":{{{manifest}}},"exports":{exports},"moduleGraph2":{graph}}}"#)
}

#[test]
fn locked_jsr_runs_offline_from_import_map() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    install(&dir, &cache);
    let mapped = write_file(
        &dir,
        "mapped.js",
        "import { assertEquals } from \"@std/assert\";\nassertEquals(1, 1);\n",
    );
    let found = vaeljs_manifest::discover_manifest(&dir, None)
        .unwrap()
        .expect("vael.jsonc");
    let resolver = vaeljs_manifest::ImportResolver::from_manifest(&found);
    Runtime::with_options(
        RuntimeOptions::new()
            .with_npm_cache_dir(&cache)
            .with_import_resolver(resolver),
    )
    .unwrap()
    .run_file(&mapped)
    .expect("import map jsr: loads from CAS");
}
