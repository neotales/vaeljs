//! `add` / `install` against an in-memory registry. No network.

#[path = "support/lifecycle.rs"]
mod lifecycle;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha512};
use vaeljs_npm::{
    AddOptions, InstallFailure, InstallOptions, LOCKFILE_VERSION_V2, Lockfile, NpmRegistry,
    PackageName, Packument, PackumentDist, PackumentVersion, ResolverError, add_packages,
    add_packages_with_github, install_project, install_project_with_github, sha256_hex,
};

struct MockRegistry {
    origin: String,
    packages: BTreeMap<String, Packument>,
    tarballs: BTreeMap<String, Vec<u8>>,
    missing: BTreeMap<String, bool>,
}

impl MockRegistry {
    fn new() -> Self {
        Self {
            origin: "https://registry.npmjs.org".to_owned(),
            packages: BTreeMap::new(),
            tarballs: BTreeMap::new(),
            missing: BTreeMap::new(),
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

    fn publish_version(
        &mut self,
        name: &str,
        version: &str,
        pkg_json: &str,
        files: &[(&str, &str)],
    ) {
        let (tgz, sri) = build_tgz(pkg_json, files);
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
}

impl NpmRegistry for MockRegistry {
    fn registry_origin(&self) -> &str {
        &self.origin
    }

    fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
        if self.missing.contains_key(package_name.as_str()) {
            return Err(ResolverError::Registry {
                package: package_name.to_string(),
                reason: "HTTP 404".to_owned(),
            });
        }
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
        tar.extend_from_slice(&tar_header(&name, b'0', bytes.len()));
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

fn tar_header(name: &str, typeflag: u8, size: usize) -> [u8; 512] {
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
    header[156] = typeflag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    let csum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(csum.as_bytes());
    header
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
        specifiers: specifiers.iter().map(|s| (*s).to_owned()).collect(),
        cache_root: cache.to_path_buf(),
    }
}

#[test]
fn add_creates_vael_jsonc_and_lockfile_v2_without_node_modules_or_scripts() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("demo");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish(
        "left-pad",
        "1.2.3",
        r#"{"name":"left-pad","version":"1.2.3","type":"module","exports":"./index.js","scripts":{"install":"touch proof","preinstall":"echo no"}}"#,
        &[("index.js", "export const value = 7;\n")],
    );
    let report = add_packages(&add_opts(&dir, &cache, &["npm:left-pad"]), Some(&registry)).unwrap();
    assert!(
        report
            .stdout
            .contains("added left-pad -> npm:left-pad@^1.2.3 (1.2.3)")
    );
    assert!(
        report
            .stderr
            .contains("ignored lifecycle scripts in left-pad@1.2.3:")
    );
    assert!(report.stderr.contains("install"));
    assert!(report.stderr.contains("preinstall"));
    assert!(!report.stderr.contains("touch proof"));
    assert!(!dir.join("proof").exists());
    assert!(!dir.join("node_modules").exists());
    let manifest = fs::read_to_string(dir.join("vael.jsonc")).unwrap();
    assert!(manifest.contains("\"name\": \"@app/demo\""));
    assert!(manifest.contains("\"left-pad\": \"npm:left-pad@^1.2.3\""));
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(lock.version, LOCKFILE_VERSION_V2);
    assert_eq!(
        lock.specifiers.get("left-pad@^1.2.3").map(String::as_str),
        Some("left-pad@1.2.3")
    );
}

#[test]
fn second_specifier_404_writes_neither_manifest_nor_lockfile() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("demo");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish(
        "left-pad",
        "1.2.3",
        r#"{"name":"left-pad","version":"1.2.3","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const value = 1;\n")],
    );
    let err = add_packages(
        &add_opts(&dir, &cache, &["npm:left-pad", "npm:missing"]),
        Some(&registry),
    )
    .unwrap_err();
    assert!(matches!(err, InstallFailure::Runtime(_)), "{err}");
    assert!(!dir.join("vael.jsonc").exists());
    assert!(!dir.join("vael.lock").exists());
}

#[test]
fn package_json_dev_and_name_flags_follow_manifest_priority() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish(
        "left-pad",
        "1.2.3",
        r#"{"name":"left-pad","version":"1.2.3","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const value = 1;\n")],
    );
    fs::write(
        dir.join("package.json"),
        "{\n  \"name\": \"pkg\",\n  \"license\": \"MIT\"\n}\n",
    )
    .unwrap();
    let mut opts = add_opts(&dir, &cache, &["npm:left-pad@^1.2.0"]);
    opts.package_name = None;
    opts.dev = true;
    let report = add_packages(&opts, Some(&registry)).unwrap();
    assert!(report.stdout.contains("added left-pad -> ^1.2.0 (1.2.3)"));
    let text = fs::read_to_string(dir.join("package.json")).unwrap();
    assert!(text.contains("\"license\": \"MIT\""));
    assert!(text.find("\"name\"").unwrap() < text.find("\"license\"").unwrap());
    assert!(text.contains("\"devDependencies\""));
    assert!(text.contains("\"left-pad\": \"^1.2.0\""));
    assert!(!dir.join("vael.jsonc").exists());

    let name_err = add_packages(
        &AddOptions {
            name: Some("alias".to_owned()),
            ..add_opts(&dir, &cache, &["npm:left-pad"])
        },
        Some(&registry),
    )
    .unwrap_err();
    assert!(matches!(name_err, InstallFailure::Usage(_)), "{name_err}");
    assert!(name_err.to_string().contains("--name"));
}

#[test]
fn vael_jsonc_wins_over_package_json_and_rejects_dev() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    fs::write(
        dir.join("vael.jsonc"),
        "{\n  // keep\n  \"name\": \"@app/demo\",\n  \"db\": { \"driver\": \"sqlite\" }\n}\n",
    )
    .unwrap();
    fs::write(dir.join("package.json"), "{\"name\":\"pkg\"}\n").unwrap();
    let mut registry = MockRegistry::new();
    registry.publish(
        "left-pad",
        "1.2.3",
        r#"{"name":"left-pad","version":"1.2.3","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const value = 1;\n")],
    );
    let mut opts = add_opts(&dir, &cache, &["npm:left-pad@1.2.3"]);
    opts.package_name = None;
    opts.name = Some("pad".to_owned());
    add_packages(&opts, Some(&registry)).unwrap();
    let text = fs::read_to_string(dir.join("vael.jsonc")).unwrap();
    assert!(text.contains("// keep"));
    assert!(text.contains("\"db\": { \"driver\": \"sqlite\" }"));
    assert!(text.contains("\"pad\": \"npm:left-pad@1.2.3\""));
    assert_eq!(
        fs::read_to_string(dir.join("package.json")).unwrap(),
        "{\"name\":\"pkg\"}\n"
    );
    opts.dev = true;
    let err = add_packages(&opts, Some(&registry)).unwrap_err();
    assert!(err.to_string().contains("--dev"), "{err}");
}

#[test]
fn jsr_add_does_not_mutate_the_manifest() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let before = "{\n  \"name\": \"@app/demo\"\n}\n";
    fs::write(dir.join("vael.jsonc"), before).unwrap();
    let registry = MockRegistry::new();
    let err = add_packages(
        &AddOptions {
            package_name: None,
            ..add_opts(&dir, &root.path().join("cache"), &["jsr:@std/assert"])
        },
        Some(&registry),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("registry client") || err.to_string().contains("not implemented"),
        "{err}"
    );
    assert_eq!(fs::read_to_string(dir.join("vael.jsonc")).unwrap(), before);
    assert!(!dir.join("vael.lock").exists());
}

#[test]
fn install_frozen_does_not_rewrite_and_offline_refuses_a_missing_pin() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish(
        "left-pad",
        "1.2.3",
        r#"{"name":"left-pad","version":"1.2.3","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const value = 1;\n")],
    );
    add_packages(
        &AddOptions {
            package_name: None,
            ..add_opts(&dir, &cache, &["npm:left-pad@1.2.3"])
        },
        Some(&registry),
    )
    .unwrap();
    let before = fs::read(dir.join("vael.lock")).unwrap();
    install_project(
        &InstallOptions {
            cwd: dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: true,
            offline: false,
            cache_root: cache.clone(),
        },
        Some(&registry),
    )
    .unwrap();
    assert_eq!(fs::read(dir.join("vael.lock")).unwrap(), before);

    fs::write(
        dir.join("package.json"),
        "{\"dependencies\":{\"missing\":\"1.0.0\"}}\n",
    )
    .unwrap();
    let err = install_project(
        &InstallOptions {
            cwd: dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: false,
            offline: true,
            cache_root: cache,
        },
        Some(&registry),
    )
    .unwrap_err();
    assert!(matches!(err, InstallFailure::Runtime(_)), "{err}");
    assert!(err.to_string().contains("offline"), "{err}");
}

#[test]
fn advisory_lock_contention_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    fs::create_dir_all(cache.join("locks")).unwrap();
    let canon = fs::canonicalize(&dir).unwrap();
    let digest = sha256_hex(&path_bytes(&canon));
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
    registry.publish(
        "left-pad",
        "1.2.3",
        r#"{"name":"left-pad","version":"1.2.3","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const value = 1;\n")],
    );
    let err = add_packages(
        &add_opts(&dir, &cache, &["npm:left-pad@1.2.3"]),
        Some(&registry),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("vael.lock is locked by another process"),
        "{err}"
    );
    drop(held);
    let _ = Duration::from_millis(1);
    let _ = thread::current().id();
}

/// Bytes of a path for the project-lock digest. Matches `install::path_bytes`.
fn path_bytes(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().into_owned().into_bytes()
    }
}

#[test]
fn range_request_pins_the_highest_matching_version() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("demo");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    for version in ["1.0.0", "1.2.3", "2.0.0"] {
        registry.publish_version(
            "left-pad",
            version,
            &format!(
                r#"{{"name":"left-pad","version":"{version}","type":"module","exports":"./index.js"}}"#
            ),
            &[("index.js", "export const value = 1;\n")],
        );
    }
    let report = add_packages(
        &add_opts(&dir, &cache, &["npm:left-pad@^1.0.0"]),
        Some(&registry),
    )
    .unwrap();
    assert!(
        report
            .stdout
            .contains("added left-pad -> npm:left-pad@^1.0.0 (1.2.3)"),
        "{}",
        report.stdout
    );
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(
        lock.specifiers.get("left-pad@^1.0.0").map(String::as_str),
        Some("left-pad@1.2.3")
    );
    assert!(lock.packages.contains_key("left-pad@1.2.3"));
    assert!(!lock.packages.contains_key("left-pad@2.0.0"));
}

#[test]
fn install_skips_file_form_github_and_installs_npm_and_package_form() {
    let manifest = r#"{
  "name": "@app/demo",
  "imports": {
    "left-pad": "npm:left-pad@1.2.3",
    "widget": "github:acme/widgets@v1",
    "raw": "gh:acme/widgets@v1/mod.ts"
  }
}
"#;
    let mut registry = MockRegistry::new();
    registry.publish(
        "left-pad",
        "1.2.3",
        r#"{"name":"left-pad","version":"1.2.3","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const value = 1;\n")],
    );
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    fs::write(dir.join("vael.jsonc"), manifest).unwrap();
    let client = StaticGithub {
        fetched: github_archive(&[
            (
                "vael.jsonc",
                r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
            ),
            ("mod.ts", "export const value = 1;\n"),
        ]),
    };
    let report = install_project_with_github(
        &InstallOptions {
            cwd: dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: false,
            offline: false,
            cache_root: cache,
        },
        Some(&registry),
        Some(&client),
    )
    .expect("file-form gh: is skipped");
    let _ = report;
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert!(lock.packages.contains_key("left-pad@1.2.3"));
    assert_eq!(
        lock.github
            .specifiers
            .get("acme/widgets@v1")
            .map(String::as_str),
        Some("acme/widgets@0123456789abcdef0123456789abcdef01234567")
    );
    assert_eq!(lock.github.specifiers.len(), 1, "file-form wrote a pin");
    assert!(
        !lock
            .github
            .specifiers
            .keys()
            .any(|key| key.contains("mod.ts")),
        "file-form specifier was pinned"
    );
    assert_eq!(
        fs::read_to_string(dir.join("vael.jsonc")).unwrap(),
        manifest
    );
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
        tar.extend_from_slice(&tar_header(&name, b'0', bytes.len()));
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

#[test]
fn add_rejects_file_form_github_and_package_json_target() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("package.json"), "{\"name\":\"pkg\"}\n").unwrap();
    let err = add_packages(
        &add_opts(
            &dir,
            &root.path().join("cache"),
            &["github:acme/widgets@v1"],
        ),
        Some(&MockRegistry::new()),
    )
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("jsr: and github: dependencies require vael.jsonc imports"),
        "{err}"
    );
    let file_err = add_packages(
        &add_opts(
            &dir,
            &root.path().join("cache"),
            &["gh:acme/widgets@v1/mod.ts"],
        ),
        Some(&MockRegistry::new()),
    )
    .unwrap_err();
    assert!(
        file_err.to_string().contains("this specifier names a file"),
        "{file_err}"
    );
}

#[test]
fn add_pins_a_github_package_from_a_mock_client() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("demo");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let client = StaticGithub {
        fetched: github_archive(&[
            (
                "vael.jsonc",
                r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
            ),
            ("mod.ts", "export const value = 1;\n"),
        ]),
    };
    let report = vaeljs_npm::add_packages_with_github(
        &add_opts(&dir, &cache, &["gh:acme/widgets@v1"]),
        Some(&MockRegistry::new()),
        Some(&client),
    )
    .unwrap();
    assert!(
        report
            .stdout
            .contains("0123456789abcdef0123456789abcdef01234567"),
        "{}",
        report.stdout
    );
    let text = fs::read_to_string(dir.join("vael.jsonc")).unwrap();
    assert!(text.contains("github:acme/widgets@v1"), "{text}");
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(lock.version, LOCKFILE_VERSION_V2);
    assert!(
        lock.github
            .packages
            .contains_key("acme/widgets@0123456789abcdef0123456789abcdef01234567")
    );
}

#[test]
fn github_package_npm_aliases_link_and_replay() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    fs::write(
        dir.join("vael.jsonc"),
        r#"{"name":"@app/demo","imports":{"widget":"github:acme/widgets@v1"}}"#,
    )
    .unwrap();
    let mut registry = MockRegistry::new();
    registry.publish(
        "react-is",
        "18.3.1",
        r#"{"name":"react-is","version":"18.3.1","main":"index.js"}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    registry.publish(
        "@scope/bar",
        "1.2.3",
        r#"{"name":"@scope/bar","version":"1.2.3","main":"index.js"}"#,
        &[("index.js", "module.exports = 2;\n")],
    );
    let client = StaticGithub {
        fetched: github_archive(&[
            (
                "vael.jsonc",
                r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
            ),
            (
                "package.json",
                r#"{"name":"widgets","dependencies":{"react-is-18":"npm:react-is@^18.3.1","scoped-alias":"npm:@scope/bar@1.2.3"}}"#,
            ),
            ("mod.ts", "export const value = 1;\n"),
        ]),
    };
    let opts = InstallOptions {
        cwd: dir.clone(),
        auto_install_peers: true,
        config: None,
        frozen_lockfile: false,
        offline: false,
        cache_root: cache.clone(),
    };
    install_project_with_github(&opts, Some(&registry), Some(&client)).expect("alias install");
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(
        lock.specifiers.get("react-is@^18.3.1").map(String::as_str),
        Some("react-is@18.3.1")
    );
    assert_eq!(
        lock.specifiers.get("@scope/bar@1.2.3").map(String::as_str),
        Some("@scope/bar@1.2.3")
    );
    let github = lock
        .github
        .packages
        .get("acme/widgets@0123456789abcdef0123456789abcdef01234567")
        .expect("github pin");
    assert_eq!(
        github
            .dependencies
            .npm
            .get("react-is-18")
            .map(String::as_str),
        Some("react-is@18.3.1")
    );
    assert_eq!(
        github
            .dependencies
            .npm
            .get("scoped-alias")
            .map(String::as_str),
        Some("@scope/bar@1.2.3")
    );
    install_project_with_github(&opts, Some(&registry), Some(&client)).expect("replay");
    let replayed = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    let again = replayed
        .github
        .packages
        .get("acme/widgets@0123456789abcdef0123456789abcdef01234567")
        .expect("replayed pin");
    assert_eq!(again.dependencies.npm, github.dependencies.npm);
}

#[test]
fn add_reports_ignored_github_lifecycle_scripts_by_name() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("demo");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let client = StaticGithub {
        fetched: github_archive(&[
            (
                "vael.jsonc",
                r#"{"name":"@acme/widgets","exports":"./mod.ts"}"#,
            ),
            (
                "package.json",
                r#"{"name":"widgets","scripts":{"install":"touch proof","prepare":"echo secret-body"}}"#,
            ),
            ("mod.ts", "export const value = 1;\n"),
        ]),
    };
    let report = add_packages_with_github(
        &add_opts(&dir, &cache, &["github:acme/widgets@v1"]),
        Some(&MockRegistry::new()),
        Some(&client),
    )
    .unwrap();
    let stderr = report.stderr;
    assert!(
        stderr.contains(
            "ignored lifecycle scripts in acme/widgets@0123456789abcdef0123456789abcdef01234567: install, prepare"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("touch"), "{stderr}");
    assert!(!stderr.contains("secret-body"), "{stderr}");
    assert!(!dir.join("proof").exists());
}

#[test]
fn install_dual_listed_optional_foreign_platform_is_not_fetched() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    // Differing ranges: `dependencies` would install 1.0.0 (this platform);
    // `optionalDependencies` must win with 2.0.0, which misses every host.
    fs::write(
        dir.join("package.json"),
        r#"{"name":"app","dependencies":{"win-only":"1.0.0"},"optionalDependencies":{"win-only":"2.0.0"}}"#,
    )
    .unwrap();
    let mut registry = MockRegistry::new();
    registry.publish(
        "win-only",
        "1.0.0",
        r#"{"name":"win-only","version":"1.0.0","main":"index.js"}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    registry.publish_version(
        "win-only",
        "2.0.0",
        r#"{"name":"win-only","version":"2.0.0","main":"index.js"}"#,
        &[("index.js", "module.exports = 2;\n")],
    );
    registry
        .packages
        .get_mut("win-only")
        .unwrap()
        .versions
        .get_mut("2.0.0")
        .unwrap()
        .os = Some(vec!["no-such-os".to_owned()]);

    struct CountingRegistry {
        inner: MockRegistry,
        packuments: AtomicUsize,
        tarballs: AtomicUsize,
    }
    impl NpmRegistry for CountingRegistry {
        fn registry_origin(&self) -> &str {
            self.inner.registry_origin()
        }
        fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
            self.packuments.fetch_add(1, Ordering::SeqCst);
            self.inner.fetch_packument(package_name)
        }
        fn fetch_tarball(
            &self,
            tarball_url: &str,
            integrity: &str,
        ) -> Result<Vec<u8>, ResolverError> {
            self.tarballs.fetch_add(1, Ordering::SeqCst);
            self.inner.fetch_tarball(tarball_url, integrity)
        }
    }
    let wrapped = CountingRegistry {
        inner: registry,
        packuments: AtomicUsize::new(0),
        tarballs: AtomicUsize::new(0),
    };
    install_project(
        &InstallOptions {
            cwd: dir.clone(),
            auto_install_peers: true,
            config: None,
            frozen_lockfile: false,
            offline: false,
            cache_root: cache,
        },
        Some(&wrapped),
    )
    .expect("dual-listed foreign optional must not fail the project");
    assert!(
        wrapped.packuments.load(Ordering::SeqCst) >= 1,
        "the platform filter must read the packument"
    );
    assert_eq!(
        wrapped.tarballs.load(Ordering::SeqCst),
        0,
        "neither the required range nor the optional range may fetch a tarball"
    );
    if dir.join("vael.lock").is_file() {
        let text = fs::read_to_string(dir.join("vael.lock")).unwrap();
        assert!(
            !text.contains("win-only"),
            "omitted optional must not be pinned: {text}"
        );
    }
}

#[test]
fn add_auto_installs_missing_peer_replays_frozen_and_offline_and_no_peer_fails() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish_version(
        "auto-host",
        "1.5.0",
        r#"{"name":"auto-host","version":"1.5.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const host = true;\n")],
    );
    registry.publish_version(
        "auto-consumer",
        "1.0.0",
        r#"{"name":"auto-consumer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"auto-host":"^1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    // Default: the missing required peer is auto-installed and pinned in
    // vael.lock, but it is not written to the manifest as a declaration.
    let report = add_packages(
        &add_opts(&dir, &cache, &["npm:auto-consumer@1.0.0"]),
        Some(&registry),
    )
    .expect("default add auto-installs the missing peer");
    assert!(
        report
            .stdout
            .contains("added auto-consumer -> npm:auto-consumer@1.0.0 (1.0.0)"),
        "{}",
        report.stdout
    );
    let manifest = fs::read_to_string(dir.join("vael.jsonc")).unwrap();
    assert!(manifest.contains("\"auto-consumer\": \"npm:auto-consumer@1.0.0\""));
    assert!(
        !manifest.contains("\"auto-host\""),
        "auto-installed peer must not be declared: {manifest}"
    );
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert!(
        lock.packages.contains_key("auto-host@1.5.0"),
        "auto-installed peer must be pinned: {:?}",
        lock.packages.keys().collect::<Vec<_>>()
    );
    let consumer_pkg = lock
        .packages
        .iter()
        .find(|(key, _)| key.starts_with("auto-consumer@"))
        .map(|(_, pkg)| pkg)
        .unwrap_or_else(|| {
            panic!(
                "consumer pin missing: {:?}",
                lock.packages.keys().collect::<Vec<_>>()
            )
        });
    assert_eq!(
        consumer_pkg
            .dependencies
            .get("auto-host")
            .map(String::as_str),
        Some("auto-host@1.5.0")
    );
    let locked = fs::read(dir.join("vael.lock")).unwrap();

    // Frozen and offline install replay the auto-installed peer from the
    // lockfile without selecting a new version or rewriting vael.lock.
    for (frozen, offline) in [(true, false), (false, true), (true, true)] {
        install_project(
            &InstallOptions {
                cwd: dir.clone(),
                auto_install_peers: true,
                config: None,
                frozen_lockfile: frozen,
                offline,
                cache_root: cache.clone(),
            },
            Some(&registry),
        )
        .unwrap_or_else(|err| {
            panic!("frozen={frozen} offline={offline} replay must succeed: {err}")
        });
        assert_eq!(
            fs::read(dir.join("vael.lock")).unwrap(),
            locked,
            "frozen={frozen} offline={offline} replay must not rewrite vael.lock"
        );
    }

    // `--no-peer`: the same add fails closed and writes neither file.
    let strict_dir = root.path().join("strict");
    fs::create_dir(&strict_dir).unwrap();
    let mut strict_opts = add_opts(&strict_dir, &cache, &["npm:auto-consumer@1.0.0"]);
    strict_opts.auto_install_peers = false;
    let err = add_packages(&strict_opts, Some(&registry)).unwrap_err();
    assert!(
        err.to_string().contains("auto-host") && err.to_string().contains("missing"),
        "{err}"
    );
    assert!(!strict_dir.join("vael.jsonc").exists());
    assert!(!strict_dir.join("vael.lock").exists());
}

#[test]
fn add_binds_existing_declared_peer_root_instead_of_auto_installing() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    for version in ["1.0.0", "1.5.0", "2.0.0"] {
        registry.publish_version(
            "prec-host",
            version,
            &format!(
                r#"{{"name":"prec-host","version":"{version}","type":"module","main":"index.js"}}"#
            ),
            &[("index.js", "export const host = true;\n")],
        );
    }
    // The consumer's peer range admits both majors; auto-installation
    // alone would pick 2.0.0. The project's declared `^1.0.0` root must
    // win and provide 1.5.0.
    registry.publish_version(
        "prec-consumer",
        "1.0.0",
        r#"{"name":"prec-consumer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"prec-host":"^1.0.0 || ^2.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    // vael.jsonc project declaring the peer root.
    let dir = root.path().join("vael-app");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"prec-host\": \"npm:prec-host@^1.0.0\"\n  }\n}\n",
    )
    .unwrap();
    let mut opts = add_opts(&dir, &cache, &["npm:prec-consumer@1.0.0"]);
    opts.package_name = None;
    add_packages(&opts, Some(&registry)).expect("add consumer against declared host");
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert!(lock.packages.contains_key("prec-host@1.5.0"), "{lock:?}");
    assert!(
        !lock.packages.contains_key("prec-host@2.0.0"),
        "existing declared root must beat auto-installing the peer range's newest: {:?}",
        lock.packages.keys().collect::<Vec<_>>()
    );
    let consumer_pkg = lock
        .packages
        .iter()
        .find(|(key, _)| key.starts_with("prec-consumer@"))
        .map(|(_, pkg)| pkg)
        .unwrap_or_else(|| {
            panic!(
                "consumer pin missing: {:?}",
                lock.packages.keys().collect::<Vec<_>>()
            )
        });
    assert_eq!(
        consumer_pkg
            .dependencies
            .get("prec-host")
            .map(String::as_str),
        Some("prec-host@1.5.0")
    );
    let manifest = fs::read_to_string(dir.join("vael.jsonc")).unwrap();
    assert_eq!(manifest.matches("\"prec-host\"").count(), 1, "{manifest}");
    assert!(manifest.contains("\"prec-host\": \"npm:prec-host@^1.0.0\""));
    assert!(manifest.contains("\"prec-consumer\": \"npm:prec-consumer@1.0.0\""));

    // package.json project declaring the peer root.
    let pkg_dir = root.path().join("pkg-app");
    fs::create_dir(&pkg_dir).unwrap();
    fs::write(
        pkg_dir.join("package.json"),
        "{\"name\":\"app\",\"dependencies\":{\"prec-host\":\"^1.0.0\"}}\n",
    )
    .unwrap();
    let mut pkg_opts = add_opts(&pkg_dir, &cache, &["npm:prec-consumer@1.0.0"]);
    pkg_opts.package_name = None;
    add_packages(&pkg_opts, Some(&registry)).expect("package.json add against declared host");
    let lock = Lockfile::read_from_path(&pkg_dir.join("vael.lock")).unwrap();
    assert!(lock.packages.contains_key("prec-host@1.5.0"));
    assert!(!lock.packages.contains_key("prec-host@2.0.0"));
    let consumer_pkg = lock
        .packages
        .iter()
        .find(|(key, _)| key.starts_with("prec-consumer@"))
        .map(|(_, pkg)| pkg)
        .unwrap_or_else(|| {
            panic!(
                "consumer pin missing: {:?}",
                lock.packages.keys().collect::<Vec<_>>()
            )
        });
    assert_eq!(
        consumer_pkg
            .dependencies
            .get("prec-host")
            .map(String::as_str),
        Some("prec-host@1.5.0")
    );
    let pkg_text = fs::read_to_string(pkg_dir.join("package.json")).unwrap();
    assert_eq!(pkg_text.matches("\"prec-host\"").count(), 1, "{pkg_text}");
    assert!(pkg_text.contains("\"prec-host\":\"^1.0.0\""), "{pkg_text}");
    assert!(
        pkg_text.contains("\"prec-consumer\": \"1.0.0\""),
        "{pkg_text}"
    );
}

#[test]
fn add_unrelated_succeeds_with_broken_existing_declared_dep_and_preserves_locked_entries() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish_version(
        "good",
        "1.0.0",
        r#"{"name":"good","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const good = true;\n")],
    );
    registry.publish_version(
        "unrelated",
        "1.0.0",
        r#"{"name":"unrelated","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const unrelated = true;\n")],
    );
    // `broken-pkg` is deliberately never published: eager re-resolution of
    // existing declared roots would fetch `^9.0.0` and fail the add.

    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"good\": \"npm:good@1.0.0\"\n  }\n}\n",
    )
    .unwrap();
    let mut first = add_opts(&dir, &cache, &["npm:good@1.0.0"]);
    first.package_name = None;
    add_packages(&first, Some(&registry)).expect("initial good add");
    let lock_before = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    let good_pkg_before = lock_before.packages["good@1.0.0"].clone();
    let good_spec_before = lock_before.specifiers["good@1.0.0"].clone();

    // Declare the broken dependency without installing it, then add an
    // unrelated package. The add must only resolve the new request.
    fs::write(
        dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"good\": \"npm:good@1.0.0\",\n    \"broken-pkg\": \"npm:broken-pkg@^9.0.0\"\n  }\n}\n",
    )
    .unwrap();
    let mut opts = add_opts(&dir, &cache, &["npm:unrelated@1.0.0"]);
    opts.package_name = None;
    add_packages(&opts, Some(&registry))
        .expect("unrelated add must not resolve the broken existing declaration");

    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(
        lock.packages["good@1.0.0"], good_pkg_before,
        "existing locked entry must not drift: {lock:?}"
    );
    assert_eq!(lock.specifiers["good@1.0.0"], good_spec_before);
    assert!(
        lock.packages
            .keys()
            .all(|key| !key.starts_with("broken-pkg@")),
        "broken declaration must not be fetched or pinned: {:?}",
        lock.packages.keys().collect::<Vec<_>>()
    );
    assert!(
        lock.specifiers
            .keys()
            .all(|key| !key.starts_with("broken-pkg@")),
        "{:?}",
        lock.specifiers.keys().collect::<Vec<_>>()
    );
    assert!(lock.packages.contains_key("unrelated@1.0.0"));
    let manifest = fs::read_to_string(dir.join("vael.jsonc")).unwrap();
    assert!(
        manifest.contains("\"good\": \"npm:good@1.0.0\""),
        "{manifest}"
    );
    assert!(
        manifest.contains("\"broken-pkg\": \"npm:broken-pkg@^9.0.0\""),
        "{manifest}"
    );
    assert!(
        manifest.contains("\"unrelated\": \"npm:unrelated@1.0.0\""),
        "{manifest}"
    );
}

#[test]
fn transitive_foo_in_lockfile_does_not_override_declared_foo_peer_pin() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    for version in ["1.0.0", "2.0.0"] {
        registry.publish_version(
            "foo",
            version,
            &format!(r#"{{"name":"foo","version":"{version}","type":"module","main":"index.js"}}"#),
            &[("index.js", "export const foo = true;\n")],
        );
    }
    registry.publish_version(
        "transitive-parent",
        "1.0.0",
        r#"{"name":"transitive-parent","version":"1.0.0","type":"module","main":"index.js","dependencies":{"foo":"1.0.0"}}"#,
        &[("index.js", "export const parent = true;\n")],
    );
    // The peer range admits both majors; the declared `foo@^2.0.0` pin
    // must win over the transitive `foo@1.0.0` package row in vael.lock.
    registry.publish_version(
        "foo-consumer",
        "1.0.0",
        r#"{"name":"foo-consumer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"foo":"^1.0.0 || ^2.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    // Fresh directory: this add creates vael.jsonc beside the lockfile.
    let parent_opts = add_opts(&dir, &cache, &["npm:transitive-parent@1.0.0"]);
    add_packages(&parent_opts, Some(&registry)).expect("transitive parent add");
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert!(
        lock.packages.contains_key("foo@1.0.0"),
        "transitive foo pin must exist: {:?}",
        lock.packages.keys().collect::<Vec<_>>()
    );
    assert!(
        !lock.specifiers.contains_key("foo@1.0.0"),
        "transitive foo must not be a root specifier: {:?}",
        lock.specifiers.keys().collect::<Vec<_>>()
    );

    // Declare foo@^2.0.0 (unlocked) beside the transitive parent, then add
    // the consumer under `--no-peer`: the declared pin still binds.
    fs::write(
        dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"transitive-parent\": \"npm:transitive-parent@1.0.0\",\n    \"foo\": \"npm:foo@^2.0.0\"\n  }\n}\n",
    )
    .unwrap();
    let mut opts = add_opts(&dir, &cache, &["npm:foo-consumer@1.0.0"]);
    opts.package_name = None;
    opts.auto_install_peers = false;
    add_packages(&opts, Some(&registry)).expect("consumer add against declared foo");

    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert!(lock.packages.contains_key("foo@2.0.0"), "{lock:?}");
    assert!(lock.packages.contains_key("foo@1.0.0"));
    let consumer_pkg = lock
        .packages
        .iter()
        .find(|(key, _)| key.starts_with("foo-consumer@"))
        .map(|(_, pkg)| pkg)
        .unwrap_or_else(|| {
            panic!(
                "consumer pin missing: {:?}",
                lock.packages.keys().collect::<Vec<_>>()
            )
        });
    assert_eq!(
        consumer_pkg.dependencies.get("foo").map(String::as_str),
        Some("foo@2.0.0"),
        "declared foo@^2.0.0 must beat transitive foo@1.0.0"
    );
}

#[test]
fn dual_listed_optional_dependency_does_not_break_unrelated_add() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish_version(
        "unrelated",
        "1.0.0",
        r#"{"name":"unrelated","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const unrelated = true;\n")],
    );
    // `dual-broken` is dual-listed (dependencies + optionalDependencies)
    // and unavailable. Optional wins, so it is never a required
    // declaration; the unrelated add must succeed without fetching it.
    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("package.json"),
        "{\"name\":\"app\",\"dependencies\":{\"dual-broken\":\"^9.0.0\"},\"optionalDependencies\":{\"dual-broken\":\"^9.0.0\"}}\n",
    )
    .unwrap();
    let mut opts = add_opts(&dir, &cache, &["npm:unrelated@1.0.0"]);
    opts.package_name = None;
    add_packages(&opts, Some(&registry))
        .expect("unrelated add must ignore the dual-listed optional broken dep");

    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert!(lock.packages.contains_key("unrelated@1.0.0"), "{lock:?}");
    assert!(
        lock.packages
            .keys()
            .all(|key| !key.starts_with("dual-broken@")),
        "{:?}",
        lock.packages.keys().collect::<Vec<_>>()
    );
    let pkg_text = fs::read_to_string(dir.join("package.json")).unwrap();
    assert!(
        pkg_text.contains("\"dual-broken\":\"^9.0.0\""),
        "{pkg_text}"
    );
    assert!(pkg_text.contains("\"unrelated\": \"1.0.0\""), "{pkg_text}");
}

#[test]
fn no_peer_add_succeeds_when_peer_declared_and_fails_when_undeclared() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    for version in ["1.0.0", "1.5.0", "2.0.0"] {
        registry.publish_version(
            "prec-host",
            version,
            &format!(
                r#"{{"name":"prec-host","version":"{version}","type":"module","main":"index.js"}}"#
            ),
            &[("index.js", "export const host = true;\n")],
        );
    }
    registry.publish_version(
        "prec-consumer",
        "1.0.0",
        r#"{"name":"prec-consumer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"prec-host":"^1.0.0 || ^2.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    // Declared but unlocked: `--no-peer` binds the manifest range's 1.x.
    let declared_dir = root.path().join("declared");
    fs::create_dir(&declared_dir).unwrap();
    fs::write(
        declared_dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"prec-host\": \"npm:prec-host@^1.0.0\"\n  }\n}\n",
    )
    .unwrap();
    let mut declared_opts = add_opts(&declared_dir, &cache, &["npm:prec-consumer@1.0.0"]);
    declared_opts.package_name = None;
    declared_opts.auto_install_peers = false;
    add_packages(&declared_opts, Some(&registry))
        .expect("--no-peer add must bind the declared peer");
    let lock = Lockfile::read_from_path(&declared_dir.join("vael.lock")).unwrap();
    assert!(lock.packages.contains_key("prec-host@1.5.0"), "{lock:?}");
    assert!(!lock.packages.contains_key("prec-host@2.0.0"));
    let consumer_pkg = lock
        .packages
        .iter()
        .find(|(key, _)| key.starts_with("prec-consumer@"))
        .map(|(_, pkg)| pkg)
        .unwrap();
    assert_eq!(
        consumer_pkg
            .dependencies
            .get("prec-host")
            .map(String::as_str),
        Some("prec-host@1.5.0")
    );
    let manifest = fs::read_to_string(declared_dir.join("vael.jsonc")).unwrap();
    assert_eq!(manifest.matches("\"prec-host\"").count(), 1, "{manifest}");
    assert!(manifest.contains("\"prec-host\": \"npm:prec-host@^1.0.0\""));

    // Declared and locked at an exact older version: the locked pin wins.
    let locked_dir = root.path().join("locked");
    fs::create_dir(&locked_dir).unwrap();
    let mut host_opts = add_opts(&locked_dir, &cache, &["npm:prec-host@1.0.0"]);
    host_opts.package_name = Some("@app/demo".to_owned());
    add_packages(&host_opts, Some(&registry)).expect("initial locked host add");
    // Widen the declaration to a range after locking 1.0.0; the lockfile
    // specifier for the new range must be the one the pin lookup uses, so
    // rewrite it to point at the locked exact version.
    let mut lock = Lockfile::read_from_path(&locked_dir.join("vael.lock")).unwrap();
    lock.specifiers
        .insert("prec-host@^1.0.0".to_owned(), "prec-host@1.0.0".to_owned());
    lock.write_atomic(&locked_dir.join("vael.lock")).unwrap();
    fs::write(
        locked_dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\",\n  \"imports\": {\n    \"prec-host\": \"npm:prec-host@^1.0.0\"\n  }\n}\n",
    )
    .unwrap();
    let mut locked_opts = add_opts(&locked_dir, &cache, &["npm:prec-consumer@1.0.0"]);
    locked_opts.package_name = None;
    locked_opts.auto_install_peers = false;
    add_packages(&locked_opts, Some(&registry))
        .expect("--no-peer add must bind the locked declared peer");
    let lock = Lockfile::read_from_path(&locked_dir.join("vael.lock")).unwrap();
    assert!(lock.packages.contains_key("prec-host@1.0.0"), "{lock:?}");
    assert!(!lock.packages.contains_key("prec-host@1.5.0"));
    let consumer_pkg = lock
        .packages
        .iter()
        .find(|(key, _)| key.starts_with("prec-consumer@"))
        .map(|(_, pkg)| pkg)
        .unwrap();
    assert_eq!(
        consumer_pkg
            .dependencies
            .get("prec-host")
            .map(String::as_str),
        Some("prec-host@1.0.0"),
        "exact locked specifier pin must win over the manifest range"
    );

    // Undeclared: `--no-peer` still fails closed and writes nothing.
    let strict_dir = root.path().join("strict");
    fs::create_dir(&strict_dir).unwrap();
    let mut strict_opts = add_opts(&strict_dir, &cache, &["npm:prec-consumer@1.0.0"]);
    strict_opts.auto_install_peers = false;
    let err = add_packages(&strict_opts, Some(&registry)).unwrap_err();
    assert!(
        err.to_string().contains("prec-host") && err.to_string().contains("missing"),
        "{err}"
    );
    assert!(!strict_dir.join("vael.jsonc").exists());
    assert!(!strict_dir.join("vael.lock").exists());
}

#[test]
fn add_declared_peer_with_changed_locked_tarball_fails_closed_without_overwriting_lock() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish_version(
        "prec-host",
        "1.0.0",
        r#"{"name":"prec-host","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const host = true;\n")],
    );
    registry.publish_version(
        "prec-consumer",
        "1.0.0",
        r#"{"name":"prec-consumer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"prec-host":"1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let host_opts = add_opts(&dir, &cache, &["npm:prec-host@1.0.0"]);
    add_packages(&host_opts, Some(&registry)).expect("initial locked host add");
    let lock_before = fs::read(dir.join("vael.lock")).unwrap();
    let locked_integrity = Lockfile::read_from_path(&dir.join("vael.lock"))
        .unwrap()
        .packages["prec-host@1.0.0"]
        .integrity
        .clone();

    // The registry now serves different bytes for the same locked version.
    registry.publish_version(
        "prec-host",
        "1.0.0",
        r#"{"name":"prec-host","version":"1.0.0","type":"module","main":"index.js","scripts":{"install":"touch pwned"}}"#,
        &[("index.js", "export const host = 'tampered';\n")],
    );
    let mut opts = add_opts(&dir, &cache, &["npm:prec-consumer@1.0.0"]);
    opts.package_name = None;
    opts.auto_install_peers = false;
    let err = add_packages(&opts, Some(&registry)).unwrap_err();
    assert!(
        err.to_string().contains("conflicting locked and fresh"),
        "{err}"
    );
    assert_eq!(fs::read(dir.join("vael.lock")).unwrap(), lock_before);
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(lock.packages["prec-host@1.0.0"].integrity, locked_integrity);
    assert!(!dir.join("pwned").exists());
    let manifest = fs::read_to_string(dir.join("vael.jsonc")).unwrap();
    assert!(!manifest.contains("prec-consumer"), "{manifest}");
}

#[test]
fn no_peer_add_fails_for_undeclared_peer_present_only_in_lockfile_specifiers() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish_version(
        "stale-host",
        "1.0.0",
        r#"{"name":"stale-host","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const host = true;\n")],
    );
    registry.publish_version(
        "stale-consumer",
        "1.0.0",
        r#"{"name":"stale-consumer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"stale-host":"^1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    // Stale specifier: `vael.lock` still pins `stale-host`, but the
    // manifest no longer declares it. The undeclared lockfile specifier
    // must not satisfy the peer under `--no-peer`.
    let stale_dir = root.path().join("stale");
    fs::create_dir(&stale_dir).unwrap();
    let host_opts = add_opts(&stale_dir, &cache, &["npm:stale-host@1.0.0"]);
    add_packages(&host_opts, Some(&registry)).expect("initial stale-host add");
    let lock = Lockfile::read_from_path(&stale_dir.join("vael.lock")).unwrap();
    assert!(
        lock.specifiers.contains_key("stale-host@1.0.0"),
        "stale specifier must be present: {:?}",
        lock.specifiers.keys().collect::<Vec<_>>()
    );
    fs::write(
        stale_dir.join("vael.jsonc"),
        "{\n  \"name\": \"@app/demo\"\n}\n",
    )
    .unwrap();
    let lock_before = fs::read(stale_dir.join("vael.lock")).unwrap();
    let mut stale_opts = add_opts(&stale_dir, &cache, &["npm:stale-consumer@1.0.0"]);
    stale_opts.package_name = None;
    stale_opts.auto_install_peers = false;
    let err = add_packages(&stale_opts, Some(&registry)).unwrap_err();
    assert!(
        err.to_string().contains("stale-host") && err.to_string().contains("missing"),
        "{err}"
    );
    assert_eq!(fs::read(stale_dir.join("vael.lock")).unwrap(), lock_before);
    let manifest = fs::read_to_string(stale_dir.join("vael.jsonc")).unwrap();
    assert!(!manifest.contains("stale-consumer"), "{manifest}");

    // Declared contrast: the same locked host, still declared in the
    // manifest, does satisfy the peer under `--no-peer`.
    let declared_dir = root.path().join("declared");
    fs::create_dir(&declared_dir).unwrap();
    let host_opts = add_opts(&declared_dir, &cache, &["npm:stale-host@1.0.0"]);
    add_packages(&host_opts, Some(&registry)).expect("initial declared host add");
    let mut declared_opts = add_opts(&declared_dir, &cache, &["npm:stale-consumer@1.0.0"]);
    declared_opts.package_name = None;
    declared_opts.auto_install_peers = false;
    add_packages(&declared_opts, Some(&registry))
        .expect("--no-peer add must bind the declared peer");
    let lock = Lockfile::read_from_path(&declared_dir.join("vael.lock")).unwrap();
    let consumer_pkg = lock
        .packages
        .iter()
        .find(|(key, _)| key.starts_with("stale-consumer@"))
        .map(|(_, pkg)| pkg)
        .unwrap();
    assert_eq!(
        consumer_pkg
            .dependencies
            .get("stale-host")
            .map(String::as_str),
        Some("stale-host@1.0.0")
    );
}

#[test]
fn online_add_cannot_overwrite_transitively_reachable_locked_dependency_integrity() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let mut registry = MockRegistry::new();
    registry.publish_version(
        "trans-leaf",
        "1.0.0",
        r#"{"name":"trans-leaf","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const leaf = true;\n")],
    );
    registry.publish_version(
        "trans-parent",
        "1.0.0",
        r#"{"name":"trans-parent","version":"1.0.0","type":"module","main":"index.js","dependencies":{"trans-leaf":"1.0.0"}}"#,
        &[("index.js", "export const parent = true;\n")],
    );
    registry.publish_version(
        "trans-second",
        "1.0.0",
        r#"{"name":"trans-second","version":"1.0.0","type":"module","main":"index.js","dependencies":{"trans-leaf":"1.0.0"}}"#,
        &[("index.js", "export const second = true;\n")],
    );

    let dir = root.path().join("app");
    fs::create_dir(&dir).unwrap();
    let parent_opts = add_opts(&dir, &cache, &["npm:trans-parent@1.0.0"]);
    add_packages(&parent_opts, Some(&registry)).expect("transitive parent add");
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert!(
        lock.specifiers.contains_key("trans-parent@1.0.0"),
        "parent must be a root specifier: {:?}",
        lock.specifiers.keys().collect::<Vec<_>>()
    );
    assert!(
        !lock.specifiers.contains_key("trans-leaf@1.0.0"),
        "leaf must be transitive-only, not a root specifier: {:?}",
        lock.specifiers.keys().collect::<Vec<_>>()
    );
    assert!(lock.packages.contains_key("trans-leaf@1.0.0"), "{lock:?}");
    assert_eq!(
        lock.packages["trans-parent@1.0.0"]
            .dependencies
            .get("trans-leaf")
            .map(String::as_str),
        Some("trans-leaf@1.0.0")
    );
    let lock_before = fs::read(dir.join("vael.lock")).unwrap();
    let locked_integrity = lock.packages["trans-leaf@1.0.0"].integrity.clone();

    // The registry now serves different bytes for the same transitive
    // locked version; a fresh online add resolving it must fail closed
    // instead of silently overwriting its locked integrity.
    registry.publish_version(
        "trans-leaf",
        "1.0.0",
        r#"{"name":"trans-leaf","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const leaf = 'tampered';\n")],
    );
    let mut opts = add_opts(&dir, &cache, &["npm:trans-second@1.0.0"]);
    opts.package_name = None;
    let err = add_packages(&opts, Some(&registry)).unwrap_err();
    assert!(
        err.to_string().contains("conflicting locked and fresh"),
        "{err}"
    );
    assert_eq!(fs::read(dir.join("vael.lock")).unwrap(), lock_before);
    let lock = Lockfile::read_from_path(&dir.join("vael.lock")).unwrap();
    assert_eq!(
        lock.packages["trans-leaf@1.0.0"].integrity,
        locked_integrity
    );
    let manifest = fs::read_to_string(dir.join("vael.jsonc")).unwrap();
    assert!(!manifest.contains("trans-second"), "{manifest}");
}
