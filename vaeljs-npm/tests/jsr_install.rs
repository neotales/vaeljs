//! Phase 2 JSR install against an in-memory registry. No network.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha512};
use vaeljs_npm::{
    AddOptions, InstallFailure, InstallOptions, JsrFetchError, JsrRegistry, LOCKFILE_VERSION_V1,
    LOCKFILE_VERSION_V2, Lockfile, NpmRegistry, PackageName, Packument, PackumentDist,
    PackumentVersion, ResolverError, add_packages_with_jsr, install_project_with_jsr, sha256_hex,
};
use vaeljs_remote::jsr::{PackageId, PackageVersion};

const PACKAGE_JSON_MESSAGE: &str = "\
jsr: and github: dependencies require vael.jsonc imports.
This directory has package.json and no vael.jsonc.
vjs add will not create vael.jsonc beside package.json, and will not write
jsr: or github: into package.json. Create vael.jsonc, then re-run add.";

struct Docs {
    bodies: BTreeMap<String, Vec<u8>>,
    fetched: Mutex<Vec<String>>,
}

impl Docs {
    fn new() -> Self {
        Self {
            bodies: BTreeMap::new(),
            fetched: Mutex::new(Vec::new()),
        }
    }

    fn insert(&mut self, key: &str, bytes: Vec<u8>) {
        self.bodies.insert(key.to_owned(), bytes);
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
    origin: String,
    packages: BTreeMap<String, Packument>,
    tarballs: BTreeMap<String, Vec<u8>>,
}

impl NpmMock {
    fn new() -> Self {
        Self {
            origin: "https://registry.npmjs.org".to_owned(),
            packages: BTreeMap::new(),
            tarballs: BTreeMap::new(),
        }
    }

    fn publish(&mut self, name: &str, version: &str, pkg_json: &str, files: &[(&str, &str)]) {
        let (tgz, sri) = build_tgz(pkg_json, files);
        let url = format!("{}/{name}/-/{name}-{version}.tgz", self.origin);
        self.tarballs.insert(url.clone(), tgz);
        let mut versions = BTreeMap::new();
        versions.insert(
            version.to_owned(),
            PackumentVersion {
                version: version.to_owned(),
                dist: PackumentDist {
                    tarball: url,
                    integrity: Some(sri),
                    shasum: None,
                },
                dependencies: BTreeMap::new(),
                optional_dependencies: BTreeMap::new(),
                peer_dependencies: BTreeMap::new(),
                peer_dependencies_meta: BTreeMap::new(),
                os: None,
                cpu: None,
                libc: None,
            },
        );
        let mut tags = BTreeMap::new();
        tags.insert("latest".to_owned(), version.to_owned());
        self.packages.insert(
            name.to_owned(),
            Packument {
                name: name.to_owned(),
                dist_tags: tags,
                versions,
            },
        );
    }
}

impl NpmRegistry for NpmMock {
    fn registry_origin(&self) -> &str {
        &self.origin
    }

    fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
        self.packages
            .get(package_name.as_str())
            .cloned()
            .ok_or_else(|| ResolverError::Registry {
                package: package_name.to_string(),
                reason: "package not found".to_owned(),
            })
    }

    fn fetch_tarball(&self, tarball_url: &str, _integrity: &str) -> Result<Vec<u8>, ResolverError> {
        self.tarballs
            .get(tarball_url)
            .cloned()
            .ok_or_else(|| ResolverError::Registry {
                package: tarball_url.to_owned(),
                reason: "tarball missing".to_owned(),
            })
    }
}

fn meta_json(scope: &str, name: &str, version: &str) -> Vec<u8> {
    format!(r#"{{"scope":"{scope}","name":"{name}","versions":{{"{version}":{{}}}}}}"#).into_bytes()
}

fn version_meta(files: &[(&str, &str)], exports: &str, graph: &str) -> Vec<u8> {
    let mut manifest = String::new();
    for (index, (path, body)) in files.iter().enumerate() {
        if index > 0 {
            manifest.push(',');
        }
        let digest = sha256_hex(body.as_bytes());
        manifest.push_str(&format!(
            r#""{path}":{{"size":{},"checksum":"sha256-{digest}"}}"#,
            body.len()
        ));
    }
    format!(r#"{{"manifest":{{{manifest}}},"exports":{exports},"moduleGraph2":{graph}}}"#)
        .into_bytes()
}

fn standard_fixture() -> (Docs, NpmMock) {
    let mod_ts = "export { assertEquals } from \"./assert.ts\";\n";
    let assert_ts = "import { equal } from \"jsr:@std/internal@^1.0.6/format\";\nexport function assertEquals(actual, expected) { if (!equal(actual, expected)) throw new Error(\"not equal\"); }\n";
    let extra_ts = "import \"npm:left-pad@1.0.0\";\nexport const extra = 1;\n";
    let test_ts = "import { assertEquals } from \"./assert.ts\";\n";
    let license = "license\n";
    let internal_mod = "export { equal } from \"./format.ts\";\n";
    let format_ts = "export function equal(a, b) { return a === b; }\n";
    let assert_files = [
        ("/mod.ts", mod_ts),
        ("/assert.ts", assert_ts),
        ("/extra.ts", extra_ts),
        ("/assert_test.ts", test_ts),
        ("/LICENSE", license),
    ];
    let assert_graph = r#"{
        "/mod.ts":{"dependencies":[{"type":"static","kind":"export","specifier":"./assert.ts"}]},
        "/assert.ts":{"dependencies":[{"type":"static","kind":"import","specifier":"jsr:@std/internal@^1.0.6/format"}]},
        "/extra.ts":{"dependencies":[{"type":"static","kind":"import","specifier":"npm:left-pad@1.0.0"}]},
        "/assert_test.ts":{"dependencies":[{"type":"static","kind":"import","specifier":"./assert.ts"}]},
        "/LICENSE":{}
    }"#;
    let internal_files = [("/mod.ts", internal_mod), ("/format.ts", format_ts)];
    let internal_graph = r#"{
        "/mod.ts":{"dependencies":[{"type":"static","kind":"export","specifier":"./format.ts"}]},
        "/format.ts":{}
    }"#;
    let mut docs = Docs::new();
    docs.insert("meta:@std/assert", meta_json("std", "assert", "1.0.13"));
    docs.insert(
        "ver:@std/assert@1.0.13",
        version_meta(
            &assert_files,
            r#"{ ".": "./mod.ts", "./extra": "./extra.ts" }"#,
            assert_graph,
        ),
    );
    for (path, body) in assert_files {
        docs.insert(
            &format!("file:@std/assert@1.0.13{path}"),
            body.as_bytes().to_vec(),
        );
    }
    docs.insert("meta:@std/internal", meta_json("std", "internal", "1.0.6"));
    docs.insert(
        "ver:@std/internal@1.0.6",
        version_meta(
            &internal_files,
            r#"{ ".": "./mod.ts", "./format": "./format.ts" }"#,
            internal_graph,
        ),
    );
    for (path, body) in internal_files {
        docs.insert(
            &format!("file:@std/internal@1.0.6{path}"),
            body.as_bytes().to_vec(),
        );
    }
    let mut npm = NpmMock::new();
    npm.publish(
        "left-pad",
        "1.0.0",
        r#"{"name":"left-pad","version":"1.0.0","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const pad = 1;\n")],
    );
    (docs, npm)
}

fn add_opts(dir: &Path, cache: &Path, specifiers: &[&str]) -> AddOptions {
    AddOptions {
        cwd: dir.to_path_buf(),
        auto_install_peers: true,
        config: None,
        name: None,
        package_name: Some("@app/demo".to_owned()),
        dev: false,
        offline: false,
        specifiers: specifiers.iter().map(|item| (*item).to_owned()).collect(),
        cache_root: cache.to_path_buf(),
    }
}

#[test]
fn add_pins_reachable_jsr_files_and_skips_tests() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let (docs, npm) = standard_fixture();
    let report = add_packages_with_jsr(
        &add_opts(&dir, &cache, &["jsr:@std/assert@1.0.13"]),
        Some(&npm),
        Some(&docs),
    )
    .unwrap();
    assert!(
        report
            .stdout
            .contains("added @std/assert -> jsr:@std/assert@1.0.13 (1.0.13)"),
        "{}",
        report.stdout
    );
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(lock.version, LOCKFILE_VERSION_V2);
    assert_eq!(
        lock.jsr
            .specifiers
            .get("@std/assert@1.0.13")
            .map(String::as_str),
        Some("@std/assert@1.0.13")
    );
    assert!(lock.jsr.packages.contains_key("@std/internal@1.0.6"));
    let assert_pkg = lock.jsr.packages.get("@std/assert@1.0.13").unwrap();
    assert!(assert_pkg.files.contains_key("/mod.ts"));
    assert!(assert_pkg.files.contains_key("/assert.ts"));
    assert!(assert_pkg.files.contains_key("/extra.ts"));
    assert!(!assert_pkg.files.contains_key("/assert_test.ts"));
    assert!(!assert_pkg.files.contains_key("/LICENSE"));
    assert_eq!(
        assert_pkg
            .dependencies
            .jsr
            .get("@std/internal")
            .map(String::as_str),
        Some("@std/internal@1.0.6")
    );
    assert_eq!(
        assert_pkg
            .dependencies
            .npm
            .get("left-pad")
            .map(String::as_str),
        Some("left-pad@1.0.0")
    );
    assert!(lock.packages.contains_key("left-pad@1.0.0"));
    let fetched = docs.fetched.lock().unwrap();
    assert!(
        fetched.iter().all(|key| !key.contains("assert_test")),
        "{fetched:?}"
    );
    assert!(fetched.iter().any(|key| key.ends_with("/mod.ts")));
}

#[test]
fn missing_module_graph_node_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let body = "export const value = 1;\n";
    let mut docs = Docs::new();
    docs.insert("meta:@std/assert", meta_json("std", "assert", "1.0.13"));
    docs.insert(
        "ver:@std/assert@1.0.13",
        version_meta(&[("/mod.ts", body)], r#"{ ".": "./mod.ts" }"#, "{}"),
    );
    docs.insert("file:@std/assert@1.0.13/mod.ts", body.as_bytes().to_vec());
    let err = add_packages_with_jsr(
        &add_opts(
            &dir,
            &root.path().join("cache"),
            &["jsr:@std/assert@1.0.13"],
        ),
        Some(&NpmMock::new()),
        Some(&docs),
    )
    .unwrap_err();
    let message = err.to_string();
    assert!(
        message.contains("moduleGraph2")
            && message.contains("no node")
            && message.contains("/mod.ts"),
        "{message}"
    );
    assert!(!dir.join("vael.lock").exists());
    assert!(!dir.join("vael.jsonc").exists());
}

#[test]
fn offline_frozen_install_verifies_transitive_npm_cas() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let (docs, npm) = standard_fixture();
    add_packages_with_jsr(
        &add_opts(&dir, &cache, &["jsr:@std/assert@1.0.13"]),
        Some(&npm),
        Some(&docs),
    )
    .expect("warm install");
    let lock_before = fs::read_to_string(dir.join("vael.lock")).unwrap();
    install_project_with_jsr(
        &InstallOptions {
            cwd: dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: true,
            offline: true,
            cache_root: cache.clone(),
        },
        Some(&npm),
        Some(&docs),
    )
    .expect("warm JSR and npm caches satisfy frozen offline install");

    let npm_cache = cache.join("npm");
    assert!(
        npm_cache.is_dir(),
        "expected an npm CAS partition to remove"
    );
    fs::remove_dir_all(&npm_cache).unwrap();

    let frozen = install_project_with_jsr(
        &InstallOptions {
            cwd: dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: true,
            offline: false,
            cache_root: cache.clone(),
        },
        Some(&npm),
        Some(&docs),
    )
    .unwrap_err();
    let frozen_message = frozen.to_string();
    assert!(
        frozen_message.contains("frozen lockfile violation"),
        "{frozen_message}"
    );
    assert!(
        frozen_message.contains("left-pad") || frozen_message.contains("CAS"),
        "{frozen_message}"
    );
    assert_eq!(
        fs::read_to_string(dir.join("vael.lock")).unwrap(),
        lock_before,
        "a failed frozen install must not rewrite vael.lock"
    );

    let offline = install_project_with_jsr(
        &InstallOptions {
            cwd: dir,
            auto_install_peers: true,
            config: None,
            frozen_lockfile: false,
            offline: true,
            cache_root: cache,
        },
        Some(&npm),
        Some(&docs),
    )
    .unwrap_err();
    let offline_message = offline.to_string();
    assert!(
        offline_message.contains("offline") || offline_message.contains("CAS"),
        "{offline_message}"
    );
    assert!(
        !offline_message.contains("frozen lockfile violation"),
        "{offline_message}"
    );
}

#[test]
fn missing_module_graph_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let mut docs = Docs::new();
    docs.insert("meta:@std/assert", meta_json("std", "assert", "1.0.13"));
    let body = b"export const value = 1;\n";
    let digest = sha256_hex(body);
    docs.insert(
        "ver:@std/assert@1.0.13",
        format!(
            r#"{{"manifest":{{"/mod.ts":{{"size":{},"checksum":"sha256-{digest}"}}}},"exports":"./mod.ts"}}"#,
            body.len()
        )
        .into_bytes(),
    );
    let err = add_packages_with_jsr(
        &add_opts(&dir, &root.path().join("cache"), &["jsr:@std/assert"]),
        Some(&NpmMock::new()),
        Some(&docs),
    )
    .unwrap_err();
    assert!(err.to_string().contains("no moduleGraph2"), "{err}");
    assert!(!dir.join("vael.lock").exists());
    assert!(!dir.join("vael.jsonc").exists());
}

#[test]
fn checksum_mismatch_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let (mut docs, npm) = standard_fixture();
    docs.insert(
        "file:@std/assert@1.0.13/mod.ts",
        b"export const tampered = true;\n".to_vec(),
    );
    let err = add_packages_with_jsr(
        &add_opts(
            &dir,
            &root.path().join("cache"),
            &["jsr:@std/assert@1.0.13"],
        ),
        Some(&npm),
        Some(&docs),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("verification failed")
            || err.to_string().contains("checksum")
            || err.to_string().contains("Integrity"),
        "{err}"
    );
    assert!(!dir.join("vael.lock").exists());
}

#[test]
fn disallowed_module_graph_edge_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let body = b"export const value = 1;\n";
    let digest = sha256_hex(body);
    let mut docs = Docs::new();
    docs.insert("meta:@std/assert", meta_json("std", "assert", "1.0.13"));
    docs.insert(
        "ver:@std/assert@1.0.13",
        format!(
            r#"{{"manifest":{{"/mod.ts":{{"size":{},"checksum":"sha256-{digest}"}}}},"exports":"./mod.ts","moduleGraph2":{{"/mod.ts":{{"dependencies":[{{"type":"static","specifier":"https://example.test/mod.ts"}}]}}}}}}"#,
            body.len()
        )
        .into_bytes(),
    );
    docs.insert("file:@std/assert@1.0.13/mod.ts", body.to_vec());
    let err = add_packages_with_jsr(
        &add_opts(
            &dir,
            &root.path().join("cache"),
            &["jsr:@std/assert@1.0.13"],
        ),
        Some(&NpmMock::new()),
        Some(&docs),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("not an installable package dependency"),
        "{err}"
    );
    assert!(!dir.join("vael.lock").exists());
}

#[test]
fn jsr_is_rejected_against_package_json() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("package.json"), "{\"name\":\"pkg\"}\n").unwrap();
    let err = add_packages_with_jsr(
        &add_opts(&dir, &root.path().join("cache"), &["jsr:@std/assert"]),
        Some(&NpmMock::new()),
        Some(&Docs::new()),
    )
    .unwrap_err();
    assert!(matches!(err, InstallFailure::Usage(_)), "{err}");
    assert_eq!(err.to_string(), PACKAGE_JSON_MESSAGE);
    assert!(!dir.join("vael.jsonc").exists());
}

#[test]
fn v1_lockfile_plus_jsr_import_fails_frozen_and_upgrades_otherwise() {
    let (docs, npm) = standard_fixture();
    let frozen_root = tempfile::tempdir().unwrap();
    let frozen_dir = frozen_root.path().join("app");
    fs::create_dir(&frozen_dir).unwrap();
    fs::write(
        frozen_dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"@std/assert\": \"jsr:@std/assert@1.0.13\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        frozen_dir.join("vael.lock"),
        "{\n  \"version\": 1,\n  \"specifiers\": {},\n  \"packages\": {}\n}\n",
    )
    .unwrap();
    let err = install_project_with_jsr(
        &InstallOptions {
            cwd: frozen_dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: true,
            offline: false,
            cache_root: frozen_root.path().join("cache"),
        },
        Some(&npm),
        Some(&docs),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("frozen lockfile violation"),
        "{err}"
    );
    let frozen_text = fs::read_to_string(frozen_dir.join("vael.lock")).unwrap();
    assert!(frozen_text.contains("\"version\": 1"));
    assert_eq!(
        Lockfile::parse(&frozen_text).unwrap().version,
        LOCKFILE_VERSION_V1
    );

    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"@std/assert\": \"jsr:@std/assert@1.0.13\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("vael.lock"),
        "{\n  \"version\": 1,\n  \"specifiers\": {},\n  \"packages\": {}\n}\n",
    )
    .unwrap();
    install_project_with_jsr(
        &InstallOptions {
            cwd: dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: false,
            offline: false,
            cache_root: root.path().join("cache"),
        },
        Some(&npm),
        Some(&docs),
    )
    .unwrap();
    let upgraded = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(upgraded.version, LOCKFILE_VERSION_V2);
    assert!(upgraded.jsr.packages.contains_key("@std/assert@1.0.13"));
    assert!(upgraded.jsr.packages.contains_key("@std/internal@1.0.6"));
}

#[test]
fn github_install_still_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"widget\": \"github:owner/repo@v1.2.3\"\n  }\n}\n",
    )
    .unwrap();
    let err = install_project_with_jsr(
        &InstallOptions {
            cwd: dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: false,
            offline: false,
            cache_root: root.path().join("cache"),
        },
        Some(&NpmMock::new()),
        Some(&Docs::new()),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("github package install requires a GitHub client"),
        "{err}"
    );
    assert!(!dir.join("vael.lock").exists());

    let invalid = root.path().join("bad");
    fs::create_dir(&invalid).unwrap();
    fs::write(
        invalid.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"widget\": \"github:not a package\"\n  }\n}\n",
    )
    .unwrap();
    let err = install_project_with_jsr(
        &InstallOptions {
            cwd: invalid.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: false,
            offline: false,
            cache_root: root.path().join("cache"),
        },
        Some(&NpmMock::new()),
        Some(&Docs::new()),
    )
    .unwrap_err();
    assert!(!invalid.join("vael.lock").exists(), "{err}");
}

fn build_tgz(pkg_json: &str, files: &[(&str, &str)]) -> (Vec<u8>, String) {
    let mut entries = vec![("package.json", pkg_json)];
    entries.extend_from_slice(files);
    let mut tar = Vec::new();
    for (rel, body) in entries {
        let name = format!("package/{rel}");
        let bytes = body.as_bytes();
        tar.extend_from_slice(&tar_header(&name, bytes.len()));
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

fn tar_header(name: &str, size: usize) -> [u8; 512] {
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    header[..name_bytes.len().min(100)].copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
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
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    let csum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(csum.as_bytes());
    header
}

#[allow(dead_code)]
fn _fetched_set(docs: &Docs) -> BTreeSet<String> {
    docs.fetched.lock().unwrap().iter().cloned().collect()
}

#[test]
fn jsr_transitive_npm_peer_honors_no_peer_on_add_and_install() {
    let root = tempfile::tempdir().unwrap();
    // JSR package whose only file imports an npm package that declares a
    // required peer (§S-M1): the peer policy must reach the transitive
    // npm resolution for both `add` and `install`.
    let mod_ts = "import \"npm:peer-consumer@1.0.0\";\nexport const ok = 1;\n";
    let graph = r#"{
        "/mod.ts":{"dependencies":[{"type":"static","kind":"import","specifier":"npm:peer-consumer@1.0.0"}]}
    }"#;
    let mut docs = Docs::new();
    docs.insert("meta:@std/peeruser", meta_json("std", "peeruser", "1.0.0"));
    docs.insert(
        "ver:@std/peeruser@1.0.0",
        version_meta(&[("/mod.ts", mod_ts)], r#"{ ".": "./mod.ts" }"#, graph),
    );
    docs.insert(
        "file:@std/peeruser@1.0.0/mod.ts",
        mod_ts.as_bytes().to_vec(),
    );
    let mut npm = NpmMock::new();
    npm.publish(
        "peer-host",
        "1.5.0",
        r#"{"name":"peer-host","version":"1.5.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const host = true;\n")],
    );
    npm.publish(
        "peer-consumer",
        "1.0.0",
        r#"{"name":"peer-consumer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"peer-host":"^1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    // Default `add`: the transitive npm peer is auto-installed and pinned.
    let dir = root.path().join("default-add");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    add_packages_with_jsr(
        &add_opts(&dir, &cache, &["jsr:@std/peeruser@1.0.0"]),
        Some(&npm),
        Some(&docs),
    )
    .expect("default JSR add must auto-install the transitive npm peer");
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert!(
        lock.packages.contains_key("peer-host@1.5.0"),
        "transitive auto-peer must be pinned: {:?}",
        lock.packages.keys().collect::<Vec<_>>()
    );

    // `--no-peer` `add`: fails closed, writes neither manifest nor lock.
    let strict_dir = root.path().join("strict-add");
    fs::create_dir(&strict_dir).unwrap();
    let mut strict_opts = add_opts(&strict_dir, &cache, &["jsr:@std/peeruser@1.0.0"]);
    strict_opts.auto_install_peers = false;
    let err = add_packages_with_jsr(&strict_opts, Some(&npm), Some(&docs)).unwrap_err();
    assert!(
        err.to_string().contains("peer-host") && err.to_string().contains("missing"),
        "{err}"
    );
    assert!(!strict_dir.join("vael.jsonc").exists());
    assert!(!strict_dir.join("vael.lock").exists());

    // `--no-peer` `install` of the same JSR import also fails closed;
    // the default install then succeeds and pins the peer.
    let install_dir = root.path().join("install-app");
    fs::create_dir(&install_dir).unwrap();
    fs::write(
        install_dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"@std/peeruser\": \"jsr:@std/peeruser@1.0.0\"\n  }\n}\n",
    )
    .unwrap();
    let err = install_project_with_jsr(
        &InstallOptions {
            cwd: install_dir.clone(),
            auto_install_peers: false,
            config: None,
            frozen_lockfile: false,
            offline: false,
            cache_root: cache.clone(),
        },
        Some(&npm),
        Some(&docs),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("peer-host") && err.to_string().contains("missing"),
        "{err}"
    );
    assert!(!install_dir.join("vael.lock").exists());
    install_project_with_jsr(
        &InstallOptions {
            cwd: install_dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: false,
            offline: false,
            cache_root: cache,
        },
        Some(&npm),
        Some(&docs),
    )
    .expect("default JSR install must auto-install the transitive npm peer");
    let lock = Lockfile::read_from_path(&install_dir.join("vael.lock")).unwrap();
    assert!(lock.packages.contains_key("peer-host@1.5.0"));
}
