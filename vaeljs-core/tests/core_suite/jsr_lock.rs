//! Offline `jsr:` load from `vael.lock` and the CAS. No network, no remote client.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use vaeljs_core::{RemoteOptions, Runtime, RuntimeOptions};
use vaeljs_manifest::{ImportResolver, discover_manifest};
use vaeljs_npm::{
    AddOptions, CasStore, JsrFetchError, JsrRegistry, Lockfile, NpmRegistry, PackageName,
    Packument, ResolverError, add_packages_with_jsr, sha256_hex,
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

struct NpmMock {
    packages: BTreeMap<String, Packument>,
    tarballs: BTreeMap<String, Vec<u8>>,
}

impl NpmRegistry for NpmMock {
    fn registry_origin(&self) -> &str {
        "https://registry.npmjs.org"
    }
    fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
        self.packages
            .get(package_name.as_str())
            .cloned()
            .ok_or_else(|| ResolverError::Registry {
                package: package_name.to_string(),
                reason: "missing".to_owned(),
            })
    }
    fn fetch_tarball(&self, url: &str, _: &str) -> Result<Vec<u8>, ResolverError> {
        self.tarballs
            .get(url)
            .cloned()
            .ok_or_else(|| ResolverError::Registry {
                package: url.to_owned(),
                reason: "missing tarball".to_owned(),
            })
    }
}

fn install(dir: &Path, cache: &Path) {
    install_jsr(dir, cache, Some("@app/demo".to_owned()));
}

fn install_jsr(dir: &Path, cache: &Path, package_name: Option<String>) {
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
    docs.insert("ver:@std/assert@1.0.13", version_meta(
        &[("/mod.ts", mod_ts), ("/assert.ts", assert_ts), ("/extra.ts", extra_ts), ("/assert_test.ts", test_ts)],
        r#"{ ".": "./mod.ts", "./extra": "./extra.ts" }"#,
        r#"{"/mod.ts":{"dependencies":[{"type":"static","specifier":"./assert.ts"}]},"/assert.ts":{"dependencies":[{"type":"static","specifier":"jsr:@std/internal@^1.0.6/format"}]},"/extra.ts":{},"/assert_test.ts":{"dependencies":[{"type":"static","specifier":"./assert.ts"}]}}"#,
    ));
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
    docs.insert("ver:@std/internal@1.0.6", version_meta(
        &[("/mod.ts", internal_mod), ("/format.ts", format_ts)],
        r#"{ ".": "./mod.ts", "./format": "./format.ts" }"#,
        r#"{"/mod.ts":{"dependencies":[{"type":"static","specifier":"./format.ts"}]},"/format.ts":{}}"#,
    ));
    for (path, body) in [("/mod.ts", internal_mod), ("/format.ts", format_ts)] {
        docs.insert(&format!("file:@std/internal@1.0.6{path}"), body);
    }
    let npm = NpmMock {
        packages: BTreeMap::new(),
        tarballs: BTreeMap::new(),
    };
    add_packages_with_jsr(
        &AddOptions {
            cwd: dir.to_path_buf(),
            auto_install_peers: true,
            config: None,
            name: None,
            package_name,
            dev: false,
            offline: false,
            specifiers: vec!["jsr:@std/assert@1.0.13".to_owned()],
            cache_root: cache.to_path_buf(),
        },
        Some(&npm),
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
fn locked_jsr_runs_offline_from_import_map_and_direct_specifier() {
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
    let found = discover_manifest(&dir, None).unwrap().expect("vael.jsonc");
    let resolver = ImportResolver::from_manifest(&found);
    Runtime::with_options(
        RuntimeOptions::new()
            .with_npm_cache_dir(&cache)
            .with_import_resolver(resolver),
    )
    .unwrap()
    .run_file(&mapped)
    .expect("import map jsr: loads from CAS");

    let direct = write_file(
        &dir,
        "direct.js",
        "import { assertEquals } from \"jsr:@std/assert@1.0.13\";\nassertEquals(1, 1);\n",
    );
    Runtime::with_options(
        RuntimeOptions::new()
            .with_npm_cache_dir(&cache)
            .without_npm(),
    )
    .unwrap()
    .run_file(&direct)
    .expect("--no-npm must not disable locked jsr:");
}

#[test]
fn tampered_cas_blob_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    install(&dir, &cache);
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    let file = lock
        .jsr
        .packages
        .get("@std/assert@1.0.13")
        .unwrap()
        .files
        .get("/mod.ts")
        .unwrap();
    let blob = CasStore::new(&cache).blob_path(&file.sha256).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&blob).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&blob, perms).unwrap();
    }
    fs::write(&blob, b"export const tampered = true;\n").unwrap();
    let direct = write_file(
        &dir,
        "tamper.js",
        "import { assertEquals } from \"jsr:@std/assert@1.0.13\";\nassertEquals(1, 1);\n",
    );
    let err = Runtime::with_options(RuntimeOptions::new().with_npm_cache_dir(&cache))
        .unwrap()
        .run_file(&direct)
        .expect_err("tampered CAS blob must fail closed");
    let message = err.to_string();
    assert!(
        message.contains("integrity") || message.contains("mismatch") || message.contains("CAS"),
        "{message}"
    );
}

#[test]
fn import_map_jsr_with_remote_offline_loads_from_cas_without_network() {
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
    let found = discover_manifest(&dir, None).unwrap().expect("vael.jsonc");
    let resolver = ImportResolver::from_manifest(&found);
    // A zero fetch deadline makes any registry call fail immediately, so a
    // successful run is evidence the import-map `jsr:` target stayed on the lock.
    let remote = RemoteOptions::new()
        .with_timeout(Duration::ZERO)
        .without_cache();
    Runtime::with_options(
        RuntimeOptions::new()
            .with_remote(remote)
            .with_offline(true)
            .with_frozen_lockfile(true)
            .with_npm_cache_dir(&cache)
            .with_import_resolver(resolver.clone()),
    )
    .unwrap()
    .run_file(&mapped)
    .expect("import-map jsr: with remote+offline loads from CAS");

    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    let file = lock
        .jsr
        .packages
        .get("@std/assert@1.0.13")
        .unwrap()
        .files
        .get("/mod.ts")
        .unwrap();
    let blob = CasStore::new(&cache).blob_path(&file.sha256).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&blob).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&blob, perms).unwrap();
    }
    fs::write(&blob, b"export const tampered = true;\n").unwrap();
    let err = Runtime::with_options(
        RuntimeOptions::new()
            .with_remote(
                RemoteOptions::new()
                    .with_timeout(Duration::ZERO)
                    .without_cache(),
            )
            .with_offline(true)
            .with_frozen_lockfile(true)
            .with_npm_cache_dir(&cache)
            .with_import_resolver(resolver),
    )
    .unwrap()
    .run_file(&mapped)
    .expect_err("tampered CAS must fail closed without network");
    let message = err.to_string();
    assert!(
        message.contains("integrity") || message.contains("mismatch") || message.contains("CAS"),
        "{message}"
    );
    let lower = message.to_ascii_lowercase();
    assert!(
        !lower.contains("timed out") && !lower.contains("deadline") && !lower.contains("dns"),
        "tamper must not fall through to the network: {message}"
    );
}

#[test]
fn locked_jsr_in_a_workspace_member_reads_the_root_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let member = root.join("packages/a");
    fs::create_dir_all(&member).unwrap();
    fs::write(
        root.join("vael.jsonc"),
        "{\n  \"name\": \"@app/root\",\n  \"workspaces\": [\"packages/*\"]\n}\n",
    )
    .unwrap();
    fs::write(member.join("vael.jsonc"), "{\n  \"name\": \"@app/a\"\n}\n").unwrap();
    let cache = tmp.path().join("cache");
    install_jsr(&member, &cache, None);
    assert!(root.join("vael.lock").is_file(), "root vael.lock missing");
    assert!(
        !member.join("vael.lock").exists(),
        "member must not get its own vael.lock"
    );
    // A nearer empty lock must not hide the workspace root pin.
    fs::write(
        member.join("vael.lock"),
        "{\"version\":2,\"specifiers\":{},\"packages\":{}}\n",
    )
    .unwrap();
    let direct = write_file(
        &member,
        "direct.js",
        "import { assertEquals } from \"jsr:@std/assert@1.0.13\";\nassertEquals(1, 1);\n",
    );
    Runtime::with_options(
        RuntimeOptions::new()
            .with_npm_cache_dir(&cache)
            .without_npm(),
    )
    .unwrap()
    .run_file(&direct)
    .expect("workspace member jsr: loads from the root vael.lock");
}
