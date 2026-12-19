//! Workspace lockfile placement for `add` / `install`. No network.
//!
//! The registry is in-memory. `package.json` `"workspaces"` is not traversed.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha512};
use vaeljs_npm::{
    AddOptions, InstallOptions, JsrFetchError, JsrRegistry, LOCKFILE_NAME, Lockfile, NpmRegistry,
    PackageName, Packument, PackumentDist, PackumentVersion, ResolverError, add_packages,
    add_packages_with_jsr, install_project, install_project_with_jsr, sha256_hex,
    workspace_lock_dir,
};
use vaeljs_remote::jsr::{PackageId, PackageVersion};

struct MockRegistry {
    origin: String,
    packages: BTreeMap<String, Packument>,
    tarballs: BTreeMap<String, Vec<u8>>,
    fetched: RefCell<Vec<String>>,
}

impl MockRegistry {
    fn new() -> Self {
        Self {
            origin: "https://registry.npmjs.org".to_owned(),
            packages: BTreeMap::new(),
            tarballs: BTreeMap::new(),
            fetched: RefCell::new(Vec::new()),
        }
    }

    fn publish(&mut self, name: &str, version: &str) {
        let pkg_json = format!(
            r#"{{"name":"{name}","version":"{version}","type":"module","exports":"./index.js"}}"#
        );
        let (tgz, sri) = build_tgz(&pkg_json, &[("index.js", "export const value = 1;\n")]);
        let url = format!("{}/{name}/-/{name}-{version}.tgz", self.origin);
        self.tarballs.insert(url.clone(), tgz);
        let pack = self
            .packages
            .entry(name.to_owned())
            .or_insert_with(|| Packument {
                name: name.to_owned(),
                dist_tags: BTreeMap::new(),
                versions: BTreeMap::new(),
            });
        pack.versions.insert(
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
        pack.dist_tags
            .insert("latest".to_owned(), version.to_owned());
    }

    fn fetched(&self) -> Vec<String> {
        self.fetched.borrow().clone()
    }
}

impl NpmRegistry for MockRegistry {
    fn registry_origin(&self) -> &str {
        &self.origin
    }

    fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
        self.fetched.borrow_mut().push(package_name.to_string());
        self.packages
            .get(package_name.as_str())
            .cloned()
            .ok_or_else(|| ResolverError::Registry {
                package: package_name.to_string(),
                reason: "HTTP 404".to_owned(),
            })
    }

    fn fetch_tarball(&self, tarball_url: &str, _integrity: &str) -> Result<Vec<u8>, ResolverError> {
        self.tarballs
            .get(tarball_url)
            .cloned()
            .ok_or_else(|| ResolverError::Registry {
                package: "<tarball>".to_owned(),
                reason: "HTTP 404".to_owned(),
            })
    }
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

fn write_manifest(dir: &Path, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("vael.jsonc"), body).unwrap();
}

fn install_opts(cwd: &Path, cache: &Path, config: Option<PathBuf>) -> InstallOptions {
    InstallOptions {
        cwd: cwd.to_path_buf(),
        auto_install_peers: true,
        config,
        frozen_lockfile: false,
        offline: false,
        cache_root: cache.to_path_buf(),
    }
}

fn add_opts(cwd: &Path, cache: &Path, config: Option<PathBuf>, specifiers: &[&str]) -> AddOptions {
    AddOptions {
        cwd: cwd.to_path_buf(),
        auto_install_peers: true,
        config,
        name: None,
        package_name: None,
        dev: false,
        offline: false,
        specifiers: specifiers.iter().map(|spec| (*spec).to_owned()).collect(),
        cache_root: cache.to_path_buf(),
    }
}

fn assert_one_root_lock(root: &Path) {
    assert!(root.join(LOCKFILE_NAME).is_file(), "missing root vael.lock");
    assert!(
        !root.join("packages/a").join(LOCKFILE_NAME).exists(),
        "member a must not have vael.lock"
    );
    assert!(
        !root.join("packages/b").join(LOCKFILE_NAME).exists(),
        "member b must not have vael.lock"
    );
    assert!(!root.join("node_modules").exists());
}

fn workspace_fixture(root: &Path) {
    write_manifest(
        root,
        r#"{
  "name": "@app/root",
  "workspaces": ["packages/*"]
}
"#,
    );
    write_manifest(
        &root.join("packages/a"),
        r#"{
  // keep-member-a
  "name": "@app/a",
  "imports": {
    "pad-a": "npm:left-pad@1.2.3"
  }
}
"#,
    );
    write_manifest(
        &root.join("packages/b"),
        r#"{
  // keep-member-b
  "name": "@app/b",
  "imports": {
    "pad-b": "npm:left-pad@1.3.0"
  }
}
"#,
    );
    fs::write(
        root.join("package.json"),
        r#"{"name":"root","dependencies":{"root-pad":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/a/package.json"),
        r#"{"name":"a","dependencies":{"secret-pad":"9.9.9"}}"#,
    )
    .unwrap();
    fs::create_dir_all(root.join("packages/a/src")).unwrap();
}

fn registry_for_workspace() -> MockRegistry {
    let mut registry = MockRegistry::new();
    registry.publish("left-pad", "1.2.3");
    registry.publish("left-pad", "1.3.0");
    registry.publish("root-pad", "1.0.0");
    registry
}

fn assert_workspace_pins(root: &Path) {
    let lock = Lockfile::read_from_path(&root.join(LOCKFILE_NAME)).unwrap();
    assert_eq!(lock.version, vaeljs_npm::LOCKFILE_VERSION_V2);
    assert!(
        lock.specifiers.contains_key("left-pad@1.2.3"),
        "missing 1.2.3 pin: {:?}",
        lock.specifiers
    );
    assert!(
        lock.specifiers.contains_key("left-pad@1.3.0"),
        "missing 1.3.0 pin: {:?}",
        lock.specifiers
    );
    assert!(
        lock.specifiers.contains_key("root-pad@1.0.0"),
        "missing root package.json pin: {:?}",
        lock.specifiers
    );
}

#[test]
fn install_collects_members_into_one_root_lockfile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    workspace_fixture(&root);
    let cache = tmp.path().join("cache");
    let registry = registry_for_workspace();

    install_project(&install_opts(&root, &cache, None), Some(&registry)).unwrap();
    assert_one_root_lock(&root);
    assert_workspace_pins(&root);
    assert!(
        !registry.fetched().iter().any(|name| name == "secret-pad"),
        "member package.json was fetched: {:?}",
        registry.fetched()
    );

    let member_src = root.join("packages/a/src");
    install_project(&install_opts(&member_src, &cache, None), Some(&registry)).unwrap();
    assert_one_root_lock(&root);

    let elsewhere = tmp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    install_project(
        &install_opts(&elsewhere, &cache, Some(root.join("packages/a/vael.jsonc"))),
        Some(&registry),
    )
    .unwrap();
    assert_one_root_lock(&root);
    assert_workspace_pins(&root);
}

#[test]
fn add_in_a_member_edits_that_manifest_and_the_root_lockfile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    write_manifest(&root, r#"{"name":"@app/root","workspaces":["packages/*"]}"#);
    let member_before = "{\n  // keep-member-b\n  \"name\": \"@app/b\"\n}\n";
    write_manifest(&root.join("packages/a"), r#"{"name":"@app/a"}"#);
    write_manifest(&root.join("packages/b"), member_before);
    let cache = tmp.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish("right-pad", "1.0.0");
    registry.publish("left-pad", "1.2.3");

    let report = add_packages(
        &add_opts(
            &root.join("packages/b"),
            &cache,
            None,
            &["npm:right-pad@1.0.0"],
        ),
        Some(&registry),
    )
    .unwrap();
    assert!(
        report
            .stdout
            .contains("added right-pad -> npm:right-pad@1.0.0")
    );
    let member = fs::read_to_string(root.join("packages/b/vael.jsonc")).unwrap();
    assert!(member.contains("keep-member-b"), "{member}");
    assert!(
        member.contains("\"right-pad\": \"npm:right-pad@1.0.0\""),
        "{member}"
    );
    assert_one_root_lock(&root);
    let lock = Lockfile::read_from_path(&root.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.specifiers.contains_key("right-pad@1.0.0"),
        "{:?}",
        lock.specifiers
    );

    let report = add_packages(
        &add_opts(
            tmp.path(),
            &cache,
            Some(root.join("packages/a/vael.jsonc")),
            &["npm:left-pad@1.2.3"],
        ),
        Some(&registry),
    )
    .unwrap();
    assert!(report.stdout.contains("left-pad"));
    let member_a = fs::read_to_string(root.join("packages/a/vael.jsonc")).unwrap();
    assert!(
        member_a.contains("\"left-pad\": \"npm:left-pad@1.2.3\""),
        "{member_a}"
    );
    assert_one_root_lock(&root);
    let lock = Lockfile::read_from_path(&root.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.specifiers.contains_key("left-pad@1.2.3"),
        "{:?}",
        lock.specifiers
    );
    assert!(
        lock.specifiers.contains_key("right-pad@1.0.0"),
        "root lock dropped the other member pin: {:?}",
        lock.specifiers
    );
}

#[test]
fn package_json_workspaces_are_not_traversed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("pkg");
    fs::create_dir_all(root.join("packages/a")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"root","workspaces":["packages/*"],"dependencies":{"left-pad":"1.2.3"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/a/package.json"),
        r#"{"name":"a","dependencies":{"right-pad":"1.0.0"}}"#,
    )
    .unwrap();
    let cache = tmp.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish("left-pad", "1.2.3");
    registry.publish("right-pad", "1.0.0");

    install_project(&install_opts(&root, &cache, None), Some(&registry)).unwrap();
    assert!(root.join(LOCKFILE_NAME).is_file());
    assert!(!root.join("packages/a").join(LOCKFILE_NAME).exists());
    assert!(!root.join("vael.jsonc").exists());
    let fetched = registry.fetched();
    assert!(fetched.iter().any(|name| name == "left-pad"), "{fetched:?}");
    assert!(
        !fetched.iter().any(|name| name == "right-pad"),
        "package.json workspaces fetched a sibling: {fetched:?}"
    );
    let lock = Lockfile::read_from_path(&root.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.specifiers.contains_key("left-pad@1.2.3"),
        "{:?}",
        lock.specifiers
    );
    assert!(!lock.specifiers.contains_key("right-pad@1.0.0"));
}

#[test]
fn member_import_conflicts_with_root_package_json() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    write_manifest(&root, r#"{"name":"@app/root","workspaces":["packages/*"]}"#);
    write_manifest(
        &root.join("packages/a"),
        r#"{"name":"@app/a","imports":{"left-pad":"npm:left-pad@1.0.0"}}"#,
    );
    fs::write(
        root.join("package.json"),
        r#"{"name":"root","dependencies":{"left-pad":"2.0.0"}}"#,
    )
    .unwrap();
    let cache = tmp.path().join("cache");
    let err = install_project(
        &install_opts(&root.join("packages/a"), &cache, None),
        None::<&MockRegistry>,
    )
    .unwrap_err();
    assert!(err.is_usage(), "{err}");
    let message = err.to_string();
    let member_manifest = fs::canonicalize(root.join("packages/a/vael.jsonc")).unwrap();
    let root_package = fs::canonicalize(root.join("package.json")).unwrap();
    assert!(
        message.contains("import key `left-pad`")
            && message.contains(&member_manifest.display().to_string())
            && message.contains(&root_package.display().to_string())
            && !message.contains("in vael.jsonc "),
        "{message}"
    );
    assert!(!root.join(LOCKFILE_NAME).exists());
    assert!(!root.join("packages/a").join(LOCKFILE_NAME).exists());
}

#[test]
fn workspace_limits_are_not_bypassed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    write_manifest(&root, r#"{"name":"@app/root","workspaces":["packages/*"]}"#);
    fs::create_dir_all(root.join("packages")).unwrap();
    for index in 0..=256 {
        write_manifest(
            &root.join(format!("packages/p{index:03}")),
            &format!(r#"{{"name":"@app/p{index:03}"}}"#),
        );
    }
    let cache = tmp.path().join("cache");
    let err =
        install_project(&install_opts(&root, &cache, None), None::<&MockRegistry>).unwrap_err();
    assert!(err.is_usage(), "{err}");
    assert!(err.to_string().contains("more than 256 members"), "{err}");
    assert!(!root.join(LOCKFILE_NAME).exists());

    let err = add_packages(
        &add_opts(&root, &cache, None, &["npm:left-pad@1.2.3"]),
        None::<&MockRegistry>,
    )
    .unwrap_err();
    assert!(err.to_string().contains("more than 256 members"), "{err}");
    assert!(!root.join(LOCKFILE_NAME).exists());
}

#[cfg(unix)]
#[test]
fn workspace_symlink_escape_is_not_bypassed() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    write_manifest(&outside, r#"{"name":"@evil/outside"}"#);
    let root = tmp.path().join("ws");
    write_manifest(&root, r#"{"name":"@app/root","workspaces":["packages/*"]}"#);
    fs::create_dir_all(root.join("packages")).unwrap();
    symlink(&outside, root.join("packages/escaped")).unwrap();
    let cache = tmp.path().join("cache");
    let err =
        install_project(&install_opts(&root, &cache, None), None::<&MockRegistry>).unwrap_err();
    assert!(err.is_usage(), "{err}");
    assert!(err.to_string().contains("escapes"), "{err}");
    assert!(!err.to_string().contains("outside"), "{err}");
    assert!(!root.join(LOCKFILE_NAME).exists());
}

#[cfg(unix)]
#[test]
fn sibling_members_share_the_workspace_root_advisory_lock() {
    use std::os::unix::ffi::OsStrExt;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    write_manifest(&root, r#"{"name":"@app/root","workspaces":["packages/*"]}"#);
    write_manifest(&root.join("packages/a"), r#"{"name":"@app/a"}"#);
    write_manifest(&root.join("packages/b"), r#"{"name":"@app/b"}"#);
    let cache = tmp.path().join("cache");
    fs::create_dir_all(cache.join("locks")).unwrap();
    let canon = fs::canonicalize(&root).unwrap();
    let digest = sha256_hex(canon.as_os_str().as_bytes());
    let lock_path = cache.join("locks").join(format!("project-{digest}.lock"));
    let held = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    held.try_lock().unwrap();
    let mut registry = MockRegistry::new();
    registry.publish("left-pad", "1.2.3");
    let err = add_packages(
        &add_opts(
            &root.join("packages/a"),
            &cache,
            None,
            &["npm:left-pad@1.2.3"],
        ),
        Some(&registry),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("vael.lock is locked by another process"),
        "{err}"
    );
    assert!(!root.join("packages/a").join(LOCKFILE_NAME).exists());
    assert!(!root.join(LOCKFILE_NAME).exists());
    drop(held);
}

#[test]
fn github_in_a_member_fails_before_a_lockfile_write() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    write_manifest(&root, r#"{"name":"@app/root","workspaces":["packages/*"]}"#);
    write_manifest(
        &root.join("packages/a"),
        r#"{"name":"@app/a","imports":{"widget":"github:owner/repo@v1.2.3"}}"#,
    );
    let cache = tmp.path().join("cache");
    let err = install_project(
        &install_opts(&root.join("packages/a"), &cache, None),
        None::<&MockRegistry>,
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("github package install requires a GitHub client"),
        "{err}"
    );
    assert!(!root.join(LOCKFILE_NAME).exists());
    assert!(!root.join("packages/a").join(LOCKFILE_NAME).exists());

    let err = add_packages(
        &add_opts(
            &root.join("packages/a"),
            &cache,
            None,
            &["github:owner/repo@v1.2.3"],
        ),
        None::<&MockRegistry>,
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("github package install requires a GitHub client"),
        "{err}"
    );
    assert!(!root.join(LOCKFILE_NAME).exists());
    assert!(!root.join("packages/a").join(LOCKFILE_NAME).exists());

    let invalid = tmp.path().join("bad");
    write_manifest(&invalid, r#"{"name":"@app/bad"}"#);
    let err = add_packages(
        &add_opts(&invalid, &cache, None, &["github:not a package"]),
        None::<&MockRegistry>,
    )
    .unwrap_err();
    assert!(!invalid.join(LOCKFILE_NAME).exists(), "{err}");
}

#[test]
fn workspace_member_github_package_writes_the_root_lockfile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    write_manifest(&root, r#"{"name":"@app/root","workspaces":["packages/*"]}"#);
    write_manifest(&root.join("packages/a"), r#"{"name":"@app/a"}"#);
    let cache = tmp.path().join("cache");
    let client = StaticGithub {
        fetched: github_archive(&[
            (
                "vael.jsonc",
                r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
            ),
            ("mod.ts", "export const value = 1;\n"),
        ]),
    };
    vaeljs_npm::add_packages_with_github(
        &add_opts(
            &root.join("packages/a"),
            &cache,
            None,
            &["github:acme/widgets@v1"],
        ),
        Some(&MockRegistry::new()),
        Some(&client),
    )
    .unwrap();
    assert!(root.join(LOCKFILE_NAME).is_file());
    assert!(!root.join("packages/a").join(LOCKFILE_NAME).exists());
    let lock = Lockfile::read_from_path(&root.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.github
            .packages
            .contains_key("acme/widgets@0123456789abcdef0123456789abcdef01234567"),
        "{lock:?}"
    );
    let member = fs::read_to_string(root.join("packages/a").join("vael.jsonc")).unwrap();
    assert!(member.contains("github:acme/widgets@v1"), "{member}");
}

/// One-file JSR package with `moduleGraph2`. No npm edges.
struct JsrDocs {
    bodies: BTreeMap<String, Vec<u8>>,
}

impl JsrDocs {
    fn tiny() -> Self {
        let body = "export const value = 1;\n";
        let digest = sha256_hex(body.as_bytes());
        let version = format!(
            r#"{{"manifest":{{"/mod.ts":{{"size":{},"checksum":"sha256-{digest}"}}}},"exports":{{".":"./mod.ts"}},"moduleGraph2":{{"/mod.ts":{{}}}}}}"#,
            body.len()
        );
        let mut bodies = BTreeMap::new();
        bodies.insert(
            "meta:@std/assert".to_owned(),
            br#"{"scope":"std","name":"assert","versions":{"1.0.13":{}}}"#.to_vec(),
        );
        bodies.insert("ver:@std/assert@1.0.13".to_owned(), version.into_bytes());
        bodies.insert(
            "file:@std/assert@1.0.13/mod.ts".to_owned(),
            body.as_bytes().to_vec(),
        );
        Self { bodies }
    }

    fn get(&self, key: &str) -> Result<Vec<u8>, JsrFetchError> {
        self.bodies.get(key).cloned().ok_or(JsrFetchError::NotFound)
    }
}

impl JsrRegistry for JsrDocs {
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

#[test]
fn jsr_in_a_member_resolves_into_the_root_lockfile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    write_manifest(
        &root,
        r#"{
  "name": "@app/root",
  "workspaces": ["packages/*"],
  "imports": { "pad-root": "npm:left-pad@1.2.3" }
}
"#,
    );
    write_manifest(
        &root.join("packages/a"),
        r#"{"name":"@app/a","imports":{"std":"jsr:@std/assert@1.0.13"}}"#,
    );
    write_manifest(
        &root.join("packages/b"),
        r#"{"name":"@app/b","imports":{"pad-b":"npm:left-pad@1.3.0"}}"#,
    );
    let cache = tmp.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish("left-pad", "1.2.3");
    registry.publish("left-pad", "1.3.0");
    let docs = JsrDocs::tiny();

    install_project_with_jsr(
        &install_opts(&root.join("packages/a"), &cache, None),
        Some(&registry),
        Some(&docs),
    )
    .unwrap();
    assert_one_root_lock(&root);
    let lock = Lockfile::read_from_path(&root.join(LOCKFILE_NAME)).unwrap();
    assert_eq!(lock.version, vaeljs_npm::LOCKFILE_VERSION_V2);
    assert_eq!(
        lock.jsr
            .specifiers
            .get("@std/assert@1.0.13")
            .map(String::as_str),
        Some("@std/assert@1.0.13"),
        "{:?}",
        lock.jsr.specifiers
    );
    assert!(
        lock.jsr.packages.contains_key("@std/assert@1.0.13"),
        "{:?}",
        lock.jsr.packages.keys().collect::<Vec<_>>()
    );
    assert!(
        lock.specifiers.contains_key("left-pad@1.2.3"),
        "root npm import missing: {:?}",
        lock.specifiers
    );
    assert!(
        lock.specifiers.contains_key("left-pad@1.3.0"),
        "sibling npm import missing: {:?}",
        lock.specifiers
    );
}

#[test]
fn add_jsr_in_a_member_edits_that_manifest_and_the_root_lockfile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    write_manifest(&root, r#"{"name":"@app/root","workspaces":["packages/*"]}"#);
    let member_before = "{\n  // keep-member-a\n  \"name\": \"@app/a\"\n}\n";
    write_manifest(&root.join("packages/a"), member_before);
    write_manifest(&root.join("packages/b"), r#"{"name":"@app/b"}"#);
    let cache = tmp.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish("left-pad", "1.2.3");
    let docs = JsrDocs::tiny();

    let npm = add_packages(
        &add_opts(
            &root.join("packages/b"),
            &cache,
            None,
            &["npm:left-pad@1.2.3"],
        ),
        Some(&registry),
    )
    .unwrap();
    assert!(npm.stdout.contains("left-pad"), "{}", npm.stdout);

    let report = add_packages_with_jsr(
        &add_opts(
            &root.join("packages/a"),
            &cache,
            None,
            &["jsr:@std/assert@1.0.13"],
        ),
        Some(&registry),
        Some(&docs),
    )
    .unwrap();
    assert!(
        report
            .stdout
            .contains("added @std/assert -> jsr:@std/assert@1.0.13"),
        "{}",
        report.stdout
    );
    let member = fs::read_to_string(root.join("packages/a/vael.jsonc")).unwrap();
    assert!(member.contains("keep-member-a"), "{member}");
    assert!(
        member.contains("\"@std/assert\": \"jsr:@std/assert@1.0.13\""),
        "{member}"
    );
    assert_one_root_lock(&root);
    let lock = Lockfile::read_from_path(&root.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.jsr.specifiers.contains_key("@std/assert@1.0.13"),
        "{:?}",
        lock.jsr.specifiers
    );
    assert!(
        lock.specifiers.contains_key("left-pad@1.2.3"),
        "jsr add dropped the sibling npm pin: {:?}",
        lock.specifiers
    );
}

#[test]
fn non_member_jsr_add_does_not_use_the_parent_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let (manifest, package_json) = seed_workspace_root(&root);
    let neighbor = root.join("neighbor");
    write_manifest(&neighbor, r#"{"name":"@app/neighbor"}"#);
    let cache = tmp.path().join("cache");
    let registry = MockRegistry::new();
    let docs = JsrDocs::tiny();
    let added = add_packages_with_jsr(
        &add_opts(&neighbor, &cache, None, &["jsr:@std/assert@1.0.13"]),
        Some(&registry),
        Some(&docs),
    )
    .unwrap();
    assert!(added.stdout.contains("@std/assert"), "{}", added.stdout);
    assert_parent_isolated(&root, &manifest, &package_json, &registry);
    assert!(neighbor.join(LOCKFILE_NAME).is_file());
    assert!(!root.join("packages/a").join(LOCKFILE_NAME).exists());
    let lock = Lockfile::read_from_path(&neighbor.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.jsr.specifiers.contains_key("@std/assert@1.0.13"),
        "{:?}",
        lock.jsr.specifiers
    );
}

fn seed_workspace_root(root: &Path) -> (String, String) {
    write_manifest(
        root,
        "{\n  \"name\": \"@app/root\",\n  \"workspaces\": [\"packages/*\"]\n}\n",
    );
    write_manifest(&root.join("packages/a"), r#"{"name":"@app/a"}"#);
    fs::create_dir_all(root.join("packages/a/src")).unwrap();
    fs::write(
        root.join("package.json"),
        "{\"name\":\"root\",\"dependencies\":{\"root-pad\":\"1.0.0\"}}\n",
    )
    .unwrap();
    (
        fs::read_to_string(root.join("vael.jsonc")).unwrap(),
        fs::read_to_string(root.join("package.json")).unwrap(),
    )
}

fn assert_parent_isolated(
    root: &Path,
    manifest: &str,
    package_json: &str,
    registry: &MockRegistry,
) {
    assert!(
        !root.join(LOCKFILE_NAME).exists(),
        "parent vael.lock was created"
    );
    assert_eq!(
        fs::read_to_string(root.join("vael.jsonc")).unwrap(),
        manifest
    );
    assert_eq!(
        fs::read_to_string(root.join("package.json")).unwrap(),
        package_json
    );
    assert!(
        !registry.fetched().iter().any(|name| name == "root-pad"),
        "parent dependency was resolved: {:?}",
        registry.fetched()
    );
}

fn assert_lock_home(root: &Path, neighbor: &Path) {
    let canon = fs::canonicalize(root).unwrap();
    assert_eq!(
        workspace_lock_dir(root).unwrap().as_deref(),
        Some(canon.as_path()),
        "workspace root must own vael.lock"
    );
    assert_eq!(
        workspace_lock_dir(&root.join("packages/a"))
            .unwrap()
            .as_deref(),
        Some(canon.as_path())
    );
    assert_eq!(
        workspace_lock_dir(&root.join("packages/a/src"))
            .unwrap()
            .as_deref(),
        Some(canon.as_path())
    );
    assert_eq!(
        workspace_lock_dir(neighbor).unwrap(),
        None,
        "non-member must not inherit the parent lock"
    );
}

#[test]
fn non_member_package_json_does_not_use_the_parent_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let (manifest, package_json) = seed_workspace_root(&root);
    let neighbor = root.join("neighbor");
    fs::create_dir_all(&neighbor).unwrap();
    fs::write(
        neighbor.join("package.json"),
        "{\"name\":\"neighbor\",\"dependencies\":{\"near-pad\":\"1.0.0\"}}\n",
    )
    .unwrap();
    let cache = tmp.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish("root-pad", "1.0.0");
    registry.publish("near-pad", "1.0.0");
    registry.publish("other-pad", "1.0.0");
    registry.publish("third-pad", "1.0.0");
    assert_lock_home(&root, &neighbor);

    install_project(&install_opts(&neighbor, &cache, None), Some(&registry)).unwrap();
    assert_parent_isolated(&root, &manifest, &package_json, &registry);
    let lock = Lockfile::read_from_path(&neighbor.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.specifiers.contains_key("near-pad@1.0.0"),
        "{:?}",
        lock.specifiers
    );
    assert!(!lock.specifiers.contains_key("root-pad@1.0.0"));

    install_project(
        &install_opts(&root, &cache, Some(neighbor.join("package.json"))),
        Some(&registry),
    )
    .unwrap();
    assert_parent_isolated(&root, &manifest, &package_json, &registry);

    let added = add_packages(
        &add_opts(&neighbor, &cache, None, &["npm:other-pad@1.0.0"]),
        Some(&registry),
    )
    .unwrap();
    assert!(added.stdout.contains("other-pad"), "{}", added.stdout);
    assert!(
        fs::read_to_string(neighbor.join("package.json"))
            .unwrap()
            .contains("other-pad")
    );
    assert_parent_isolated(&root, &manifest, &package_json, &registry);

    let configured = add_packages(
        &add_opts(
            &root,
            &cache,
            Some(neighbor.join("package.json")),
            &["npm:third-pad@1.0.0"],
        ),
        Some(&registry),
    )
    .unwrap();
    assert!(
        configured.stdout.contains("third-pad"),
        "{}",
        configured.stdout
    );
    let neighbor_pkg = fs::read_to_string(neighbor.join("package.json")).unwrap();
    assert!(neighbor_pkg.contains("third-pad"), "{neighbor_pkg}");
    assert_parent_isolated(&root, &manifest, &package_json, &registry);
    let lock = Lockfile::read_from_path(&neighbor.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.specifiers.contains_key("third-pad@1.0.0"),
        "{:?}",
        lock.specifiers
    );
    assert!(!lock.specifiers.contains_key("root-pad@1.0.0"));
}

#[test]
fn non_member_vael_jsonc_does_not_use_the_parent_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let (manifest, package_json) = seed_workspace_root(&root);
    let neighbor = root.join("neighbor");
    write_manifest(
        &neighbor,
        r#"{"name":"@app/neighbor","imports":{"near-pad":"npm:near-pad@1.0.0"}}"#,
    );
    let cache = tmp.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish("root-pad", "1.0.0");
    registry.publish("near-pad", "1.0.0");
    registry.publish("other-pad", "1.0.0");
    registry.publish("third-pad", "1.0.0");
    assert_lock_home(&root, &neighbor);

    install_project(&install_opts(&neighbor, &cache, None), Some(&registry)).unwrap();
    assert_parent_isolated(&root, &manifest, &package_json, &registry);
    let lock = Lockfile::read_from_path(&neighbor.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.specifiers.contains_key("near-pad@1.0.0"),
        "{:?}",
        lock.specifiers
    );
    assert!(!lock.specifiers.contains_key("root-pad@1.0.0"));

    install_project(
        &install_opts(&root, &cache, Some(neighbor.join("vael.jsonc"))),
        Some(&registry),
    )
    .unwrap();
    assert_parent_isolated(&root, &manifest, &package_json, &registry);

    let added = add_packages(
        &add_opts(&neighbor, &cache, None, &["npm:other-pad@1.0.0"]),
        Some(&registry),
    )
    .unwrap();
    assert!(added.stdout.contains("other-pad"), "{}", added.stdout);
    let neighbor_manifest = fs::read_to_string(neighbor.join("vael.jsonc")).unwrap();
    assert!(
        neighbor_manifest.contains("\"other-pad\": \"npm:other-pad@1.0.0\""),
        "{neighbor_manifest}"
    );
    assert_parent_isolated(&root, &manifest, &package_json, &registry);

    let configured = add_packages(
        &add_opts(
            &root,
            &cache,
            Some(neighbor.join("vael.jsonc")),
            &["npm:third-pad@1.0.0"],
        ),
        Some(&registry),
    )
    .unwrap();
    assert!(
        configured.stdout.contains("third-pad"),
        "{}",
        configured.stdout
    );
    assert_parent_isolated(&root, &manifest, &package_json, &registry);
    let lock = Lockfile::read_from_path(&neighbor.join(LOCKFILE_NAME)).unwrap();
    assert!(
        lock.specifiers.contains_key("third-pad@1.0.0"),
        "{:?}",
        lock.specifiers
    );
    assert!(!root.join("packages/a").join(LOCKFILE_NAME).exists());
}

#[test]
fn install_config_is_validated_before_workspace_classification() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let (manifest, package_json) = seed_workspace_root(&root);
    fs::create_dir_all(root.join("neighbor")).unwrap();
    fs::write(root.join("not-a-manifest.txt"), "nope\n").unwrap();
    fs::write(root.join("packages/a/notes.txt"), "notes\n").unwrap();
    let cache = tmp.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish("root-pad", "1.0.0");

    let cases = [
        (
            PathBuf::from("./not-a-manifest.txt"),
            "`--config` must name vael.jsonc, vael.json, or package.json",
        ),
        (
            root.join("not-a-manifest.txt"),
            "`--config` must name vael.jsonc, vael.json, or package.json",
        ),
        (
            root.join("packages/a/notes.txt"),
            "`--config` must name vael.jsonc, vael.json, or package.json",
        ),
        (
            root.join("neighbor/vael.jsonc"),
            "could not read the manifest: file not found",
        ),
        (
            PathBuf::from("not-a-manifest.txt"),
            "`--config` must name vael.jsonc, vael.json, or package.json",
        ),
    ];
    for (config, needle) in cases {
        let err = install_project(
            &install_opts(&root, &cache, Some(config.clone())),
            Some(&registry),
        )
        .unwrap_err();
        assert!(err.is_usage(), "{config:?}: {err}");
        let message = err.to_string();
        assert!(message.contains(needle), "{config:?}: {message}");
        assert!(
            !message.contains("manifest path has no parent directory"),
            "{config:?}: {message}"
        );
        assert_parent_isolated(&root, &manifest, &package_json, &registry);
    }
}

fn assert_package_json_config_does_not_replace_vael_jsonc(dir: &Path) {
    let cache = dir.join("cache");
    let err = install_project(
        &install_opts(dir, &cache, Some(dir.join("package.json"))),
        None::<&MockRegistry>,
    )
    .unwrap_err();
    assert!(err.is_usage(), "{err}");
    let message = err.to_string();
    assert!(
        message.contains("manifest path is not a regular file"),
        "{message}"
    );
    assert!(!message.contains("from-json"), "{message}");
    assert!(!dir.join(LOCKFILE_NAME).exists());
}

#[test]
fn install_config_package_json_does_not_replace_a_non_regular_vael_jsonc() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("app");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("package.json"), "{\"name\":\"app\"}\n").unwrap();
    fs::create_dir(dir.join("vael.jsonc")).unwrap();
    fs::write(
        dir.join("vael.json"),
        "{\"name\":\"@app/json\",\"imports\":{\"from-json\":\"npm:from-json@1.0.0\"}}\n",
    )
    .unwrap();
    assert_package_json_config_does_not_replace_vael_jsonc(&dir);
}

#[cfg(unix)]
#[test]
fn install_config_package_json_does_not_replace_a_symlink_vael_jsonc() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("app");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("package.json"), "{\"name\":\"app\"}\n").unwrap();
    fs::write(dir.join("real.jsonc"), "{\"name\":\"@app/real\"}\n").unwrap();
    symlink(dir.join("real.jsonc"), dir.join("vael.jsonc")).unwrap();
    fs::write(
        dir.join("vael.json"),
        "{\"name\":\"@app/json\",\"imports\":{\"from-json\":\"npm:from-json@1.0.0\"}}\n",
    )
    .unwrap();
    assert_package_json_config_does_not_replace_vael_jsonc(&dir);
}

struct StaticGithub {
    fetched: vaeljs_npm::FetchedGithubPackage,
}

impl vaeljs_npm::GithubPackageClient for StaticGithub {
    fn fetch_package(
        &self,
        _owner: &str,
        _repo: &str,
        _requested_ref: Option<&str>,
    ) -> Result<vaeljs_npm::FetchedGithubPackage, String> {
        Ok(self.fetched.clone())
    }
}

fn github_archive(files: &[(&str, &str)]) -> vaeljs_npm::FetchedGithubPackage {
    let mut tar = Vec::new();
    for (rel, body) in files {
        let name = format!("repo/{rel}");
        let bytes = body.as_bytes();
        tar.extend_from_slice(&tar_header(&name, bytes.len()));
        tar.extend_from_slice(bytes);
        let pad = (512 - (bytes.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).unwrap();
    let compressed = gz.finish().unwrap();
    vaeljs_npm::FetchedGithubPackage {
        commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        requested_ref: Some("v1".to_owned()),
        archive_sha256: sha256_hex(&compressed),
        compressed,
    }
}
