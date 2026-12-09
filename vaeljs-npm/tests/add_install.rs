//! `add` / `install` against an in-memory registry. No network.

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
    install_project, sha256_hex,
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
    let digest = sha256_hex(std::os::unix::ffi::OsStrExt::as_bytes(canon.as_os_str()));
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
fn github_install_fails_closed_before_writing_vael_lock() {
    let sentinel = "{\"version\":1,\"specifiers\":{},\"packages\":{}}\n";
    let github_only = r#"{
  "name": "@app/demo",
  "imports": {
    "widget": "github:owner/repo@v1.2.3/src/mod.ts"
  }
}
"#;
    let mixed = r#"{
  "name": "@app/demo",
  "imports": {
    "left-pad": "npm:left-pad@1.2.3",
    "widget": "github:owner/repo@v1.2.3/src/mod.ts"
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

    for (label, manifest) in [("github-only", github_only), ("mixed", mixed)] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("app");
        fs::create_dir(&dir).unwrap();
        let cache = root.path().join("cache");
        fs::write(dir.join("vael.jsonc"), manifest).unwrap();
        fs::write(dir.join("vael.lock"), sentinel).unwrap();
        let err = install_project(
            &InstallOptions {
                cwd: dir.clone(),
                config: None,
                frozen_lockfile: false,
                offline: false,
                cache_root: cache,
            },
            Some(&registry),
        )
        .unwrap_err();
        assert!(matches!(err, InstallFailure::Usage(_)), "{label}: {err}");
        assert!(
            err.to_string()
                .contains("`github:` install is not implemented"),
            "{label}: {err}"
        );
        assert_eq!(
            fs::read_to_string(dir.join("vael.lock")).unwrap(),
            sentinel,
            "{label} wrote vael.lock"
        );
        assert_eq!(
            fs::read_to_string(dir.join("vael.jsonc")).unwrap(),
            manifest,
            "{label} wrote the manifest"
        );
    }
}
