//! Offline package-form GitHub loading. No network and no `RemoteClient`.

use std::fs;
use std::path::Path;

use vaeljs_core::{ImportResolver, NpmOptions, Runtime, RuntimeOptions};
use vaeljs_manifest::discover_manifest;
use vaeljs_npm::{
    CasStore, LockedEcosystemDependencies, LockedFile, LockedGithubPackage, Lockfile, sha256_hex,
};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn write(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, body).unwrap();
    path
}

fn seed(project: &Path, cache: &Path) -> CasStore {
    let cas = CasStore::new(cache);
    let mod_ts = b"import { util } from \"./util.ts\";\nexport const value = util;\n";
    let util_ts = b"export const util = 7;\n";
    let manifest = br#"{"name":"@acme/widgets","exports":{".:"./mod.ts","./util":"./util.ts"}}"#;
    // The manifest bytes above are only stored; the lockfile exports are authoritative.
    let _ = manifest;
    let mod_digest = cas.write_verified(mod_ts).unwrap();
    let util_digest = cas.write_verified(util_ts).unwrap();
    let mut files = std::collections::BTreeMap::new();
    files.insert(
        "mod.ts".to_owned(),
        LockedFile {
            size: mod_digest.size,
            sha256: mod_digest.sha256,
        },
    );
    files.insert(
        "util.ts".to_owned(),
        LockedFile {
            size: util_digest.size,
            sha256: util_digest.sha256,
        },
    );
    let mut exports = std::collections::BTreeMap::new();
    exports.insert(".".to_owned(), "./mod.ts".to_owned());
    exports.insert("./util".to_owned(), "./util.ts".to_owned());
    let mut lock = Lockfile::new();
    lock.version = 2;
    lock.github
        .specifiers
        .insert("acme/widgets@v1".to_owned(), format!("acme/widgets@{SHA}"));
    lock.github.packages.insert(
        format!("acme/widgets@{SHA}"),
        LockedGithubPackage {
            commit: SHA.to_owned(),
            requested_ref: Some("v1".to_owned()),
            archive_sha256: sha256_hex(b"archive-not-loaded"),
            exports,
            files,
            dependencies: LockedEcosystemDependencies::default(),
        },
    );
    lock.write_atomic(&project.join("vael.lock")).unwrap();
    write(
        project,
        "vael.jsonc",
        r#"{
  "name": "@app/demo",
  "imports": { "widget": "github:acme/widgets@v1" }
}
"#,
    );
    cas
}

fn runtime(project: &Path, cache: &Path, npm_enabled: bool) -> Runtime {
    let discovered = discover_manifest(project, None).unwrap().expect("manifest");
    let resolver = ImportResolver::from_manifest(&discovered);
    Runtime::with_options(
        RuntimeOptions::new()
            .with_import_resolver(resolver)
            .with_npm(
                NpmOptions::new()
                    .with_enabled(npm_enabled)
                    .with_cache_dir(cache),
            ),
    )
    .unwrap()
}

#[test]
fn locked_github_package_runs_offline_without_remote() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    seed(project.path(), cache.path());
    let main = write(
        project.path(),
        "main.ts",
        r#"
import { value } from "widget";
import { util } from "widget/util";
if (value !== 7 || util !== 7) throw new Error("github package failed");
"#,
    );
    runtime(project.path(), cache.path(), true)
        .run_file(&main)
        .expect("locked github package");
    runtime(project.path(), cache.path(), false)
        .run_file(&main)
        .expect("--no-npm must not disable github:");
}

#[test]
fn user_github_pkg_import_is_rejected() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    seed(project.path(), cache.path());
    let main = write(
        project.path(),
        "direct.ts",
        &format!("import \"github-pkg://acme/widgets/{SHA}/mod.ts\";\n"),
    );
    let err = runtime(project.path(), cache.path(), true)
        .run_file(&main)
        .expect_err("user github-pkg");
    let message = err.to_string();
    assert!(
        message.contains("github-pkg") && message.contains("cannot be imported"),
        "{message}"
    );
}

#[test]
fn tampered_cas_blob_fails_closed() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let cas = seed(project.path(), cache.path());
    let lock = Lockfile::read_from_path(&project.path().join("vael.lock")).unwrap();
    let file = lock
        .github
        .packages
        .values()
        .next()
        .unwrap()
        .files
        .get("mod.ts")
        .unwrap();
    let blob = cas.blob_path(&file.sha256).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&blob).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&blob, perms).unwrap();
    }
    fs::write(&blob, b"export const value = 9;\n").unwrap();
    let main = write(
        project.path(),
        "main.ts",
        "import { value } from \"widget\";\nif (value !== 7) throw new Error(\"no\");\n",
    );
    let err = runtime(project.path(), cache.path(), true)
        .run_file(&main)
        .expect_err("tamper");
    assert!(
        err.to_string().contains("CAS") || err.to_string().contains("verification"),
        "{err}"
    );
}

#[test]
fn file_form_does_not_alias_the_locked_package() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    seed(project.path(), cache.path());
    let main = write(
        project.path(),
        "fileform.ts",
        "import { value } from \"gh:acme/widgets@v1/mod.ts\";\nconsole.log(value);\n",
    );
    let err = runtime(project.path(), cache.path(), true)
        .run_file(&main)
        .expect_err("file form stays remote");
    let message = err.to_string();
    assert!(
        message.contains("remote") || message.contains("allow-remote") || message.contains("https"),
        "{message}"
    );
    assert!(!message.contains("github-pkg"), "{message}");
}

fn seed_npm_and_github(project: &Path, cache: &Path, module: &str) {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha512};
    use std::io::Write;
    use vaeljs_npm::{DEFAULT_REGISTRY_ORIGIN, LockedPackage, NpmLimits, TarballIngestor};

    let cas = CasStore::new(cache);
    let pkg_json =
        r#"{"name":"left-pad","version":"1.0.0","type":"module","exports":"./index.js"}"#;
    let index = "export const value = 3;\n";
    let mut tar = Vec::new();
    for (rel, body) in [("package.json", pkg_json), ("index.js", index)] {
        let name = format!("package/{rel}");
        let bytes = body.as_bytes();
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_str = format!("{:011o}\0", bytes.len());
        header[124..136].copy_from_slice(size_str.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
        let csum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(csum.as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(bytes);
        let pad = (512 - (bytes.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).unwrap();
    let tgz = gz.finish().unwrap();
    let sri = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&tgz)));
    let tree = TarballIngestor::new(cas.clone(), NpmLimits::default())
        .ingest(DEFAULT_REGISTRY_ORIGIN, &sri, &tgz)
        .unwrap();
    let mod_bytes = module.as_bytes();
    let mod_digest = cas.write_verified(mod_bytes).unwrap();
    let mut files = std::collections::BTreeMap::new();
    files.insert(
        "mod.ts".to_owned(),
        LockedFile {
            size: mod_digest.size,
            sha256: mod_digest.sha256,
        },
    );
    let mut exports = std::collections::BTreeMap::new();
    exports.insert(".".to_owned(), "./mod.ts".to_owned());
    let mut deps = LockedEcosystemDependencies::default();
    deps.npm
        .insert("left-pad".to_owned(), "left-pad@1.0.0".to_owned());
    let mut lock = Lockfile::new();
    lock.version = 2;
    lock.specifiers
        .insert("left-pad@1.0.0".to_owned(), "left-pad@1.0.0".to_owned());
    lock.packages.insert(
        "left-pad@1.0.0".to_owned(),
        LockedPackage {
            version: "1.0.0".to_owned(),
            integrity: sri,
            tree_sha256: Some(tree.tree_sha256),
            tarball_url: "https://registry.npmjs.org/left-pad/-/left-pad-1.0.0.tgz".to_owned(),
            dependencies: std::collections::BTreeMap::new(),
        },
    );
    lock.github
        .specifiers
        .insert("acme/widgets@v1".to_owned(), format!("acme/widgets@{SHA}"));
    lock.github.packages.insert(
        format!("acme/widgets@{SHA}"),
        LockedGithubPackage {
            commit: SHA.to_owned(),
            requested_ref: Some("v1".to_owned()),
            archive_sha256: sha256_hex(b"archive-not-loaded"),
            exports,
            files,
            dependencies: deps,
        },
    );
    lock.write_atomic(&project.join("vael.lock")).unwrap();
    write(
        project,
        "vael.jsonc",
        r#"{
  "name": "@app/demo",
  "imports": { "widget": "github:acme/widgets@v1" }
}
"#,
    );
}

#[test]
fn locked_github_package_imports_node_and_pinned_npm_offline() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    seed_npm_and_github(
        project.path(),
        cache.path(),
        r#"
import { join, sep } from "node:path";
import { value } from "npm:left-pad@1.0.0";
const joined = join("a", "b");
if (joined !== "a" + sep + "b") throw new Error("node:path " + joined);
if (value !== 3) throw new Error("npm " + value);
export const ok = true;
"#,
    );
    let main = write(
        project.path(),
        "main.ts",
        "import { ok } from \"widget\";\nif (ok !== true) throw new Error(\"no\");\n",
    );
    runtime(project.path(), cache.path(), true)
        .run_file(&main)
        .expect("github-pkg node: and pinned npm:");
}

#[test]
fn locked_github_package_rejects_escaping_imports_offline() {
    for source in [
        "import \"file:///tmp/secret.js\";\n",
        "import \"https://example.com/mod.js\";\n",
        &format!("import \"github-pkg://acme/other/{SHA}/mod.ts\";\n"),
        "import { value } from \"npm:other@1.0.0\";\n",
    ] {
        let project = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        seed_npm_and_github(project.path(), cache.path(), source);
        let main = write(project.path(), "main.ts", "import \"widget\";\n");
        let err = runtime(project.path(), cache.path(), true)
            .run_file(&main)
            .expect_err(source);
        let message = err.to_string();
        assert!(
            message.contains("cannot leave")
                || message.contains("not pinned")
                || message.contains("github-pkg"),
            "{source}: {message}"
        );
    }
}
