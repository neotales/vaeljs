use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use vaeljs_npm::{
    CasStore, DEFAULT_REGISTRY_ORIGIN, GithubPackageClient, InstallOptions, LifecycleArgs,
    LifecyclePolicy, Lockfile, NpmRegistry, NpmrcConfig, OfflineNpmRegistry, PackageName,
    Packument, ResolverError, add_packages_with_clients_and_policy,
    install_project_with_clients_and_policy, sha256_hex,
};

use super::{MockRegistry, add_opts};

const REVIEWER: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const PREFLIGHT_COMMAND: &str = ":";
const COMMAND: &str = "  touch hook-was-launched  ";
const EXPIRY: &str = "2099-01-01T00:00:00Z";

fn policy(flags: &[&str]) -> LifecyclePolicy {
    let mut args = LifecycleArgs::default();
    for flag in flags {
        assert!(args.push(flag).unwrap());
    }
    args.finish().unwrap()
}

struct NoTransport;

impl NpmRegistry for NoTransport {
    fn registry_origin(&self) -> &str {
        DEFAULT_REGISTRY_ORIGIN
    }

    fn fetch_packument(&self, _: &PackageName) -> Result<Packument, ResolverError> {
        panic!("offline/frozen must not request a packument")
    }

    fn fetch_tarball(&self, _: &str, _: &str) -> Result<Vec<u8>, ResolverError> {
        panic!("offline/frozen must not request a tarball")
    }
}

struct OnOriginRead<R, F> {
    registry: R,
    change: Cell<Option<F>>,
}

impl<R: NpmRegistry, F: FnOnce()> NpmRegistry for OnOriginRead<R, F> {
    fn registry_origin(&self) -> &str {
        if let Some(change) = self.change.take() {
            change();
        }
        self.registry.registry_origin()
    }

    fn fetch_packument(&self, name: &PackageName) -> Result<Packument, ResolverError> {
        self.registry.fetch_packument(name)
    }

    fn fetch_tarball(&self, url: &str, sri: &str) -> Result<Vec<u8>, ResolverError> {
        self.registry.fetch_tarball(url, sri)
    }
}

fn allow() -> LifecyclePolicy {
    policy(&["--allow-scripts", &format!("--script-key={REVIEWER}")])
}

fn signed_entry(
    lock_bytes: &[u8],
    pin: &vaeljs_npm::LockedPackage,
    origin: &str,
    instance: &str,
    hook: &str,
    command: &str,
    expiry: &str,
) -> serde_json::Value {
    // Publicly documented RFC 8032 test seed, not an operator signing key.
    let seed = [
        0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c,
        0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae,
        0x7f, 0x60,
    ];
    let signer = SigningKey::from_bytes(&seed);
    let public = signer.verifying_key();
    assert_eq!(
        public
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(""),
        REVIEWER
    );
    let payload = format!(
        "vaeljs-script-attestation-v1\nlock-sha256={}\ninstance={instance}\npackage=scripted\nversion=1.2.3\nregistry={origin}\ntarball-sri={}\ntree-sha256={}\nhook={hook}\nexecutor=sh\nscript-sha256={}\nkey-id={}\nexpires-at={expiry}\n",
        sha256_hex(lock_bytes),
        pin.integrity,
        pin.tree_sha256.as_deref().unwrap(),
        sha256_hex(command.as_bytes()),
        sha256_hex(public.as_bytes()),
    );
    json!({"instance": instance,"hook": hook,"expiresAt": expiry,"signature": STANDARD.encode(signer.sign(payload.as_bytes()).to_bytes())})
}

struct Fixture {
    _dir: tempfile::TempDir,
    options: InstallOptions,
    lock: Vec<u8>,
    manifest: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_cache(false)
    }

    fn with_cache(project_cache: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let cache = if project_cache { &project } else { dir.path() }.join("cache");
        fs::create_dir(&project).unwrap();
        let manifest = br#"{"name":"@test/app","compat":{"npmCjs":false}}"#.to_vec();
        fs::write(project.join("vael.json"), &manifest).unwrap();
        let mut registry = MockRegistry::new();
        registry.publish(
            "scripted", "1.2.3",
            &json!({"name":"scripted","version":"1.2.3","scripts":{"preinstall":PREFLIGHT_COMMAND,"install":COMMAND,"prepare":""}}).to_string(),
            &[("index.js", "export default 1;")],
        );
        let mut add = add_opts(&project, &cache, &["npm:scripted@1.2.3"]);
        add.package_name = None;
        let report = vaeljs_npm::add_packages(&add, Some(&registry)).unwrap();
        assert_eq!(
            report.stderr,
            "ignored lifecycle scripts in scripted@1.2.3: install, preinstall, prepare\n"
        );
        let manifest = fs::read(project.join("vael.json")).unwrap();
        let edited: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
        assert_eq!(edited["compat"]["npmCjs"], false);
        let lock = fs::read(project.join("vael.lock")).unwrap();
        Self {
            _dir: dir,
            options: InstallOptions {
                cwd: project,
                auto_install_peers: true,
                config: None,
                frozen_lockfile: true,
                offline: false,
                cache_root: cache,
            },
            lock,
            manifest,
        }
    }

    fn sidecar(&self, entries: &[serde_json::Value]) {
        // The test-supplied entry is checked after a valid preinstall hook.
        let mut entries_in_order = vec![signed_entry(
            &self.lock,
            &self.pinned_package(),
            NoTransport.registry_origin(),
            "scripted@1.2.3~0",
            "preinstall",
            PREFLIGHT_COMMAND,
            EXPIRY,
        )];
        entries_in_order.extend_from_slice(entries);
        fs::write(
            self.options.cwd.join("vael.scripts.lock"),
            json!({"version":1,"lockSha256":sha256_hex(&self.lock),"entries":entries_in_order})
                .to_string(),
        )
        .unwrap();
    }

    fn pinned_package(&self) -> vaeljs_npm::LockedPackage {
        Lockfile::parse(std::str::from_utf8(&self.lock).unwrap())
            .unwrap()
            .packages
            .remove("scripted@1.2.3")
            .unwrap()
    }

    fn error(&self, policy: &LifecyclePolicy, needle: &str) {
        let error = self.install(policy).unwrap_err().to_string();
        assert!(error.contains(needle), "{needle}: {error}");
        assert!(!error.contains(REVIEWER));
        assert!(!error.contains(COMMAND));
        assert_eq!(
            fs::read(self.options.cwd.join("vael.lock")).unwrap(),
            self.lock
        );
        assert_eq!(
            fs::read(self.options.cwd.join("vael.json")).unwrap(),
            self.manifest
        );
        assert!(!self.options.cwd.join("hook-was-launched").exists());
        assert!(!self.options.cwd.join("node_modules").exists());
    }

    fn install(
        &self,
        policy: &LifecyclePolicy,
    ) -> Result<vaeljs_npm::InstallReport, vaeljs_npm::InstallFailure> {
        install_project_with_clients_and_policy(
            &self.options,
            Some(&NoTransport),
            None,
            None::<&dyn GithubPackageClient>,
            policy,
        )
    }
}

#[test]
fn signed_frozen_install_verifies_then_fails_closed_and_deny_does_not_read_sidecar() {
    let fixture = Fixture::new();
    fs::write(fixture.options.cwd.join("vael.scripts.lock"), "not JSON").unwrap();
    let ignored = fixture.install(&LifecyclePolicy::default()).unwrap();
    assert_eq!(
        ignored.stderr,
        "ignored lifecycle scripts in scripted@1.2.3: install, preinstall, prepare\n"
    );
    fixture.error(
        &policy(&["--deny-lifecycle-scripts"]),
        "denied lifecycle script preinstall",
    );
    let key = format!("--script-key={REVIEWER}");
    let allow = policy(&["--allow-scripts=scripted@1.2.3", &key]);
    fixture.error(&allow, "invalid vael.scripts.lock");
    let pin = fixture.pinned_package();
    let other_origin = format!("{DEFAULT_REGISTRY_ORIGIN}:444");
    let entry = |origin, instance, hook, command, expires| {
        signed_entry(
            &fixture.lock,
            &pin,
            origin,
            instance,
            hook,
            command,
            expires,
        )
    };
    let origin = DEFAULT_REGISTRY_ORIGIN;
    let instance = "scripted@1.2.3~0";
    let valid = entry(origin, instance, "install", COMMAND, EXPIRY);
    let path = fixture.options.cwd.join("vael.scripts.lock");
    fs::write(
        &path,
        format!(
            r#"{{"version":1,"versi\u006fn":1,"lockSha256":"{}","entries":[]}}"#,
            sha256_hex(&fixture.lock)
        ),
    )
    .unwrap();
    fixture.error(&allow, "invalid vael.scripts.lock");
    fs::write(
        &path,
        json!({"version":1,"lockSha256": "0".repeat(64), "entries": []}).to_string(),
    )
    .unwrap();
    fixture.error(&allow, "does not match the original vael.lock digest");
    fixture.sidecar(&[valid.clone(), valid.clone()]);
    fixture.error(&allow, "duplicate lifecycle attestation");
    for wrong in [
        entry(&other_origin, instance, "install", COMMAND, EXPIRY),
        entry(origin, instance, "install", COMMAND.trim(), EXPIRY),
    ] {
        fixture.sidecar(&[wrong]);
        fixture.error(&allow, "invalid Ed25519");
    }
    for wrong in [
        entry(
            origin,
            "scripted@1.2.3~p00000000000000000000000000000000",
            "install",
            COMMAND,
            EXPIRY,
        ),
        entry(origin, instance, "postinstall", COMMAND, EXPIRY),
    ] {
        fixture.sidecar(&[wrong]);
        fixture.error(&allow, "missing attestation");
    }
    fixture.sidecar(&[entry(
        origin,
        instance,
        "install",
        COMMAND,
        "2000-01-01T00:00:00Z",
    )]);
    fixture.error(&allow, "expired lifecycle attestation");
    fixture.sidecar(std::slice::from_ref(&valid));
    fixture.error(&allow, "sandbox unsupported");
    let mut bounded = fs::read(&path).unwrap();
    bounded.resize(1024 * 1024, b' ');
    fs::write(&path, &bounded).unwrap();
    fixture.error(&allow, "sandbox unsupported");
    bounded.push(b' ');
    fs::write(&path, bounded).unwrap();
    fixture.error(&allow, "cannot read bounded vael.scripts.lock");
    fixture.sidecar(std::slice::from_ref(&valid));
    let other_key = SigningKey::from_bytes(&[7; 32])
        .verifying_key()
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    fixture.error(
        &policy(&["--allow-scripts", &format!("--script-key={other_key}")]),
        "invalid Ed25519",
    );
    fixture.error(&policy(&["--allow-scripts=absent", &key]), "did not match");

    let cas = CasStore::new(&fixture.options.cache_root);
    let tree = vaeljs_npm::tarball::PackageTree::load_verified(
        cas.cache_root(),
        origin,
        &pin.integrity,
        pin.tree_sha256.as_deref(),
    )
    .unwrap()
    .unwrap();
    let dirs = cas.npm_origin_dir(origin);
    let archive = fs::read_dir(dirs.join("archives"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tree_path = fs::read_dir(dirs.join("trees"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    for (path, expected) in [
        (archive, "invalid pinned lifecycle tarball"),
        (tree_path, "integrity mismatch"),
        (
            cas.blob_path(&tree.files["index.js"].sha256).unwrap(),
            "verify lifecycle package blob",
        ),
    ] {
        let original = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"tampered").unwrap();
        fixture.error(&allow, expected);
        fs::write(path, original).unwrap();
    }
}

#[test]
fn sidecar_replacement_after_snapshot_prevents_authorization() {
    let mut fixture = Fixture::new();
    let signed = signed_entry(
        &fixture.lock,
        &fixture.pinned_package(),
        NoTransport.registry_origin(),
        "scripted@1.2.3~0",
        "install",
        COMMAND,
        EXPIRY,
    );
    fixture.sidecar(&[signed]);
    fixture.options.frozen_lockfile = false;
    let path = fixture.options.cwd.join("vael.scripts.lock");
    let reg = OnOriginRead {
        registry: NoTransport,
        change: Cell::new(Some(|| {
            let mut bytes = fs::read(&path).unwrap();
            bytes.push(b'\n');
            fs::write(&path, bytes).unwrap();
        })),
    };
    let allow = policy(&["--allow-scripts", &format!("--script-key={REVIEWER}")]);
    let error = install_project_with_clients_and_policy(
        &fixture.options,
        Some(&reg),
        None,
        None::<&dyn GithubPackageClient>,
        &allow,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("vael.scripts.lock changed"), "{error}");
    assert_eq!(
        fs::read(fixture.options.cwd.join("vael.lock")).unwrap(),
        fixture.lock
    );
    assert!(!fixture.options.cwd.join("hook-was-launched").exists());
}

#[test]
fn allow_add_refuses_new_lock_pins_and_leaves_the_original_project() {
    let fixture = Fixture::new();
    fixture.sidecar(&[]);
    let mut registry = MockRegistry::new();
    registry.publish(
        "unpinned",
        "1.0.0",
        r#"{"name":"unpinned","version":"1.0.0","scripts":{"install":"touch hook-was-launched"}}"#,
        &[],
    );
    let mut add = add_opts(
        &fixture.options.cwd,
        &fixture.options.cache_root,
        &["npm:unpinned@1.0.0"],
    );
    add.package_name = None;
    let allow = policy(&["--allow-scripts", &format!("--script-key={REVIEWER}")]);
    let err = add_packages_with_clients_and_policy(
        &add,
        Some(&registry),
        None,
        None::<&dyn GithubPackageClient>,
        &allow,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("refuses to change vael.lock"),
        "{err}"
    );
    assert_eq!(
        fs::read(fixture.options.cwd.join("vael.lock")).unwrap(),
        fixture.lock
    );
    assert_eq!(
        fs::read(fixture.options.cwd.join("vael.json")).unwrap(),
        fixture.manifest
    );
    assert!(!fixture.options.cwd.join("hook-was-launched").exists());
}

#[test]
fn deny_add_rejects_transitive_prepare_and_refuses_non_npm_before_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir(&project).unwrap();
    let mut registry = MockRegistry::new();
    registry.publish(
        "parent",
        "1.0.0",
        r#"{"name":"parent","version":"1.0.0","dependencies":{"child":"1.0.0"}}"#,
        &[],
    );
    registry.publish(
        "child",
        "1.0.0",
        r#"{"name":"child","version":"1.0.0","scripts":{"prepare":""}}"#,
        &[],
    );
    let deny = policy(&["--deny-lifecycle-scripts"]);
    let add = |options, registry| {
        add_packages_with_clients_and_policy(
            options,
            registry,
            None,
            None::<&dyn GithubPackageClient>,
            &deny,
        )
    };
    let options = add_opts(&project, &dir.path().join("cache"), &["npm:parent@1.0.0"]);
    let err = add(&options, Some(&registry)).unwrap_err();
    assert!(
        err.to_string()
            .contains("denied lifecycle script prepare in child@1.0.0"),
        "{err}"
    );
    let mixed = add_opts(
        &project,
        &dir.path().join("cache"),
        &["npm:parent@1.0.0", "jsr:@org/dep@1.0.0"],
    );
    let err = add(&mixed, None).unwrap_err();
    assert!(
        err.is_usage() && err.to_string().contains("npm-only"),
        "{err}"
    );
    assert!(!project.join("vael.lock").exists());
    assert!(!project.join("vael.jsonc").exists());
}

#[test]
fn offline_add_preserves_noncanonical_v2_and_v1_lock_bytes() {
    for version in [1, 2] {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        let cache = dir.path().join("cache");
        let manifest = project.join("vael.jsonc");
        let lock_path = project.join("vael.lock");
        let mut registry = MockRegistry::new();
        registry.publish(
            "plain",
            "1.0.0",
            r#"{"name":"plain","version":"1.0.0"}"#,
            &[],
        );
        let mut add = add_opts(&project, &cache, &["npm:plain@1.0.0"]);
        vaeljs_npm::add_packages(&add, Some(&registry)).unwrap();
        fs::remove_file(&manifest).unwrap();
        let mut lock = Lockfile::read_from_path(&lock_path).unwrap();
        lock.version = version;
        let bytes = format!(" \n{}\t\n", lock.to_json_pretty().unwrap());
        fs::write(&lock_path, &bytes).unwrap();
        add.offline = true;
        let run = |args| {
            add_packages_with_clients_and_policy(
                args,
                Some(&NoTransport),
                None,
                None::<&dyn GithubPackageClient>,
                &policy(&["--deny-lifecycle-scripts"]),
            )
        };
        let mut missing = add_opts(&project, &cache, &["npm:plain@2.0.0"]);
        missing.offline = true;
        let error = run(&missing).unwrap_err().to_string();
        assert!(error.contains("is not in vael.lock"), "{error}");
        assert!(!manifest.exists());
        run(&add).unwrap();
        assert!(manifest.is_file());
        assert_eq!(fs::read_to_string(&lock_path).unwrap(), bytes);
    }
}

#[test]
fn mixed_pinned_and_fresh_closures_accept_omitted_optional_dependency() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let cache = dir.path().join("cache");
    fs::create_dir(&project).unwrap();
    let mut registry = MockRegistry::new();
    for parent in ["pinned", "fresh"] {
        registry.publish(
            parent,
            "1.0.0",
            &json!({
                "name": parent, "version": "1.0.0", "dependencies": {"shared":"1.0.0"}
            })
            .to_string(),
            &[],
        );
    }
    registry.publish(
        "shared",
        "1.0.0",
        r#"{"name":"shared","version":"1.0.0","optionalDependencies":{"incompatible":"1.0.0"}}"#,
        &[],
    );
    registry.publish(
        "incompatible",
        "1.0.0",
        r#"{"name":"incompatible","version":"1.0.0","os":["test-unsupported-os"]}"#,
        &[],
    );
    let add = add_opts(&project, &cache, &["npm:pinned@1.0.0"]);
    vaeljs_npm::add_packages(&add, Some(&registry)).unwrap();
    let lock_path = project.join("vael.lock");
    let lock_before = fs::read_to_string(&lock_path).unwrap();
    assert!(!lock_before.contains("incompatible@1.0.0"));
    fs::write(
        project.join("vael.jsonc"),
        r#"{"name":"@test/app","imports":{"pinned":"npm:pinned@1.0.0","fresh":"npm:fresh@1.0.0"}}"#,
    )
    .unwrap();
    let options = InstallOptions {
        cwd: project,
        auto_install_peers: true,
        cache_root: cache,
        config: None,
        offline: false,
        frozen_lockfile: false,
    };
    install_project_with_clients_and_policy(
        &options,
        Some(&registry),
        None,
        None::<&dyn GithubPackageClient>,
        &policy(&["--deny-lifecycle-scripts"]),
    )
    .unwrap();
    let lock_after = fs::read_to_string(lock_path).unwrap();
    assert!(lock_after.contains("fresh@1.0.0"));
    assert!(!lock_after.contains("incompatible@1.0.0"));
}

#[test]
fn mixed_pinned_and_fresh_closures_cannot_disagree_about_one_instance() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let cache = dir.path().join("cache");
    fs::create_dir(&project).unwrap();
    let mut registry = MockRegistry::new();
    for parent in ["pinned", "fresh"] {
        registry.publish(
            parent,
            "1.0.0",
            &json!({
                "name": parent, "version": "1.0.0", "dependencies": {"shared":"1.0.0"}
            })
            .to_string(),
            &[],
        );
    }
    registry.publish(
        "shared",
        "1.0.0",
        r#"{"name":"shared","version":"1.0.0"}"#,
        &[],
    );
    let add = add_opts(&project, &cache, &["npm:pinned@1.0.0"]);
    vaeljs_npm::add_packages(&add, Some(&registry)).unwrap();
    let lock_path = project.join("vael.lock");
    let lock = fs::read(&lock_path).unwrap();
    let manifest_path = project.join("vael.jsonc");
    let manifest =
        r#"{"name":"@test/app","imports":{"pinned":"npm:pinned@1.0.0","fresh":"npm:fresh@1.0.0"}}"#;
    fs::write(&manifest_path, manifest).unwrap();
    registry.publish(
        "shared",
        "1.0.0",
        r#"{"name":"shared","version":"1.0.0","scripts":{"install":":"}}"#,
        &[],
    );
    let options = InstallOptions {
        cwd: project,
        auto_install_peers: true,
        cache_root: cache,
        config: None,
        offline: false,
        frozen_lockfile: false,
    };
    let error = install_project_with_clients_and_policy(
        &options,
        Some(&registry),
        None,
        None::<&dyn GithubPackageClient>,
        &policy(&["--deny-lifecycle-scripts"]),
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("conflicting locked and fresh npm bindings for `shared@1.0.0~0`"),
        "{error}"
    );
    assert_eq!(fs::read(lock_path).unwrap(), lock);
    assert_eq!(fs::read_to_string(manifest_path).unwrap(), manifest);
}

#[test]
fn fresh_deny_checks_cached_tree_against_its_archive() {
    let fixture = Fixture::new();
    let mut registry = MockRegistry::new();
    let original = r#"{"name":"scripted","version":"1.2.3","scripts":{"install":":"}}"#;
    registry.publish("scripted", "1.2.3", original, &[]);
    let add = add_opts(
        &fixture.options.cwd,
        &fixture.options.cache_root,
        &["npm:scripted@1.2.3"],
    );
    let mut add = vaeljs_npm::AddOptions {
        package_name: None,
        ..add
    };
    add.name = Some("new-key".into());
    let cas = CasStore::new(&fixture.options.cache_root);
    let pack = registry
        .fetch_packument(&PackageName::parse("scripted").unwrap())
        .unwrap();
    let dist = &pack.versions["1.2.3"].dist;
    let sri = dist.integrity.as_deref().unwrap();
    let archive = registry.fetch_tarball(&dist.tarball, sri).unwrap();
    let mut tree = vaeljs_npm::TarballIngestor::new(cas.clone(), Default::default())
        .ingest(DEFAULT_REGISTRY_ORIGIN, sri, &archive)
        .unwrap();
    let digest = cas
        .write_verified(br#"{"name":"scripted","version":"1.2.3"}"#)
        .unwrap();
    *tree.files.get_mut("package.json").unwrap() = vaeljs_npm::TreeFileEntry {
        sha256: digest.sha256,
        size: digest.size,
    };
    // The add resolves scripted from its locked pin, so the tampered tree
    // must replace the LOCKED integrity's tree file (the republished
    // tarball's gzip bytes -- and SRI -- differ from the locked ones).
    // Locked loading verifies that file against the locked treeSha256.
    let trees = cas.npm_origin_dir(DEFAULT_REGISTRY_ORIGIN).join("trees");
    let locked_sri = fixture.pinned_package().integrity;
    let archive_key = vaeljs_npm::tarball::parse_sha512_sri(&locked_sri).unwrap();
    let key: String = archive_key
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let path = trees.join(format!("sha512-{key}.tree"));
    fs::remove_file(&path).unwrap();
    fs::write(&path, serde_json::to_vec_pretty(&tree).unwrap()).unwrap();
    let deny = policy(&["--deny-lifecycle-scripts"]);
    let error = add_packages_with_clients_and_policy(
        &add,
        Some(&registry),
        None,
        None::<&dyn GithubPackageClient>,
        &deny,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("integrity mismatch") || error.contains("size mismatch"),
        "{error}"
    );
    assert_eq!(
        fs::read(fixture.options.cwd.join("vael.lock")).unwrap(),
        fixture.lock
    );
    assert_eq!(
        fs::read(fixture.options.cwd.join("vael.json")).unwrap(),
        fixture.manifest
    );
}

fn directory_contents(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    fn collect(root: &Path, dir: &Path, entries: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let is_dir = path.is_dir();
            entries.push((
                path.strip_prefix(root).unwrap().into(),
                (!is_dir).then(|| fs::read(&path).unwrap()),
            ));
            if is_dir {
                collect(root, &path, entries);
            }
        }
    }
    let mut entries = Vec::new();
    collect(root, root, &mut entries);
    entries.sort_unstable();
    entries
}

#[test]
fn unsupported_allow_does_not_create_even_an_advisory_lock_in_the_project_cache() {
    let mut fixture = Fixture::with_cache(true);
    fixture.sidecar(&[signed_entry(
        &fixture.lock,
        &fixture.pinned_package(),
        DEFAULT_REGISTRY_ORIGIN,
        "scripted@1.2.3~0",
        "install",
        COMMAND,
        EXPIRY,
    )]);
    // Drop the advisory-lock directory populated by the unsigned fixture setup.
    fs::remove_dir_all(fixture.options.cache_root.join("locks")).unwrap();
    fixture.options.frozen_lockfile = false;
    let project = &fixture.options.cwd;
    let before = directory_contents(project);
    fixture.error(&allow(), "sandbox unsupported");
    let mut add = add_opts(
        project,
        &fixture.options.cache_root,
        &["npm:scripted@1.2.3"],
    );
    add.package_name = None;
    add.name = Some("another-import".into());
    let error = add_packages_with_clients_and_policy(
        &add,
        Some(&NoTransport),
        None,
        None::<&dyn GithubPackageClient>,
        &allow(),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("sandbox unsupported"), "{error}");
    assert_eq!(directory_contents(project), before);
}

#[test]
fn signed_add_never_invalidates_noncanonical_lock_bytes() {
    let mut fixture = Fixture::new();
    fixture.lock.extend_from_slice(b" \n\t");
    let lock_path = fixture.options.cwd.join("vael.lock");
    fs::write(&lock_path, &fixture.lock).unwrap();
    fixture.sidecar(&[signed_entry(
        &fixture.lock,
        &fixture.pinned_package(),
        DEFAULT_REGISTRY_ORIGIN,
        "scripted@1.2.3~0",
        "install",
        COMMAND,
        EXPIRY,
    )]);
    let mut add = add_opts(
        &fixture.options.cwd,
        &fixture.options.cache_root,
        &["npm:scripted@1.2.3"],
    );
    add.package_name = None;
    add.name = Some("another-import".into());
    for (offline, expected) in [
        (false, "refuses to change vael.lock"),
        (true, "sandbox unsupported"),
    ] {
        add.offline = offline;
        let error = add_packages_with_clients_and_policy(
            &add,
            Some(&NoTransport),
            None,
            None::<&dyn GithubPackageClient>,
            &allow(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains(expected), "{error}");
        assert_eq!(fs::read(&lock_path).unwrap(), fixture.lock);
        assert_eq!(
            fs::read(fixture.options.cwd.join("vael.json")).unwrap(),
            fixture.manifest,
        );
    }
}

#[test]
fn install_rechecks_manifest_bytes_lock_bytes_and_manifest_selection() {
    for (path, replacement, diagnostic) in [
        (
            "vael.json",
            r#"{"name":"@test/changed"}"#,
            "destination changed",
        ),
        ("vael.lock", "not the same lock", "destination changed"),
        (
            "vael.jsonc",
            r#"{"name":"@test/preferred"}"#,
            "manifest selection changed",
        ),
        ("package.json", "{}", "destination changed"),
    ] {
        let mut fixture = Fixture::new();
        fixture.options.frozen_lockfile = false;
        let project = &fixture.options.cwd;
        let reg = OnOriginRead {
            registry: NoTransport,
            change: Cell::new(Some(|| fs::write(project.join(path), replacement).unwrap())),
        };
        let error = install_project_with_clients_and_policy(
            &fixture.options,
            Some(&reg),
            None,
            None::<&dyn GithubPackageClient>,
            &LifecyclePolicy::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains(diagnostic), "{path}: {error}");
        assert_eq!(fs::read_to_string(project.join(path)).unwrap(), replacement);
        if path != "vael.lock" {
            assert_eq!(fs::read(project.join("vael.lock")).unwrap(), fixture.lock);
        }
    }
}

#[test]
fn signed_install_requires_existing_lock_and_tree_pins() {
    let fixture = Fixture::new();
    let path = fixture.options.cwd.join("vael.lock");
    fs::remove_file(&path).unwrap();
    let error = fixture.install(&allow()).unwrap_err().to_string();
    assert!(
        error.contains("requires existing vael.lock v2 pins"),
        "{error}"
    );
    let mut lock = Lockfile::parse(std::str::from_utf8(&fixture.lock).unwrap()).unwrap();
    lock.packages.get_mut("scripted@1.2.3").unwrap().tree_sha256 = None;
    lock.write_atomic(&path).unwrap();
    fixture.sidecar(&[]);
    let error = fixture.install(&allow()).unwrap_err().to_string();
    assert!(error.contains("missing required `treeSha256`"), "{error}");
}

#[test]
fn offline_add_and_offline_frozen_install_keep_scoped_origin_without_transport() {
    struct RoutingOnly(OfflineNpmRegistry);
    impl NpmRegistry for RoutingOnly {
        fn registry_origin(&self) -> &str {
            self.0.registry_origin()
        }
        fn registry_origin_for_package(&self, name: &PackageName) -> &str {
            self.0.registry_origin_for_package(name)
        }
        fn fetch_packument(&self, name: &PackageName) -> Result<Packument, ResolverError> {
            NoTransport.fetch_packument(name)
        }
        fn fetch_tarball(&self, url: &str, sri: &str) -> Result<Vec<u8>, ResolverError> {
            NoTransport.fetch_tarball(url, sri)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let cache = dir.path().join("cache");
    fs::create_dir(&project).unwrap();
    fs::write(project.join(".npmrc"), "registry=https://default.example.test/npm/\n@fixtures:registry=https://scoped.example.test/npm/\n").unwrap();
    let npmrc = NpmrcConfig::load_for_project(&project, None, &|_| None).unwrap();
    let reg = RoutingOnly(OfflineNpmRegistry::new(npmrc));
    let mut seed = MockRegistry::new();
    // The cache origin is independent of the archive URL's host.
    seed.publish(
        "@fixtures/plain",
        "1.0.0",
        r#"{"name":"@fixtures/plain","version":"1.0.0"}"#,
        &[],
    );
    let name = PackageName::parse("@fixtures/plain").unwrap();
    let pack = seed.fetch_packument(&name).unwrap();
    let dist = &pack.versions["1.0.0"].dist;
    let sri = dist.integrity.as_deref().unwrap();
    let tgz = seed.fetch_tarball(&dist.tarball, sri).unwrap();
    let origin = reg.registry_origin_for_package(&name);
    assert_eq!(origin, "https://scoped.example.test/npm");
    let tree = vaeljs_npm::TarballIngestor::new(CasStore::new(&cache), Default::default())
        .ingest(origin, sri, &tgz)
        .unwrap();
    let key = "@fixtures/plain@1.0.0";
    let mut lock = Lockfile::new();
    lock.specifiers.insert(key.into(), key.into());
    lock.packages.insert(
        key.into(),
        vaeljs_npm::LockedPackage {
            version: "1.0.0".into(),
            integrity: sri.into(),
            tree_sha256: Some(tree.tree_sha256),
            tarball_url: dist.tarball.clone(),
            dependencies: Default::default(),
        },
    );
    let path = project.join("vael.lock");
    lock.write_atomic(&path).unwrap();
    let before = fs::read(&path).unwrap();
    let mut add = add_opts(&project, &cache, &["npm:@fixtures/plain@1.0.0"]);
    add.offline = true;
    let deny = policy(&["--deny-lifecycle-scripts"]);
    add_packages_with_clients_and_policy(
        &add,
        Some(&reg),
        None,
        None::<&dyn GithubPackageClient>,
        &deny,
    )
    .unwrap();
    let install = |offline, frozen_lockfile| {
        install_project_with_clients_and_policy(
            &InstallOptions {
                cwd: project.clone(),
                auto_install_peers: true,
                config: None,
                offline,
                frozen_lockfile,
                cache_root: cache.clone(),
            },
            Some(&reg),
            None,
            None::<&dyn GithubPackageClient>,
            &deny,
        )
    };
    for (offline, frozen) in [(true, false), (false, true)] {
        install(offline, frozen).unwrap();
    }
    let trees = CasStore::new(&cache).npm_origin_dir(origin).join("trees");
    fs::remove_dir_all(trees).unwrap();
    for (offline, frozen) in [(true, false), (false, true)] {
        let error = install(offline, frozen).unwrap_err().to_string();
        assert!(
            error.contains("missing from the offline CAS cache"),
            "{error}"
        );
    }
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn fresh_and_cached_ignore_and_deny_cover_workspace_cycles_optional_peers_and_versions() {
    // Each case has its own scripted target so a deny on another branch cannot
    // accidentally satisfy the assertion. The hook body counts invocations
    // without depending on its working directory.
    for (imports, target, extra) in [
        ("cycle-a", "cycle-b", None),
        ("optional-root", "optional-leaf", None),
        ("peer-root", "peer-provider", None),
        ("multi-root", "multi", Some("2.0.0")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let member = project.join("members/selected");
        fs::create_dir_all(&member).unwrap();
        fs::write(
            project.join("vael.jsonc"),
            r#"{"name":"@test/root","workspaces":["members/*"]}"#,
        )
        .unwrap();
        fs::write(
            member.join("vael.jsonc"),
            json!({
                "name":"@test/member", "imports":{imports:format!("npm:{imports}@1.0.0")},
            })
            .to_string(),
        )
        .unwrap();
        let launches = dir.path().join("launches");
        fs::write(&launches, []).unwrap();
        let command = format!("printf x >> '{}'", launches.display());
        let mut registry = MockRegistry::new();
        for (name, version, edges) in [
            (
                "cycle-a",
                "1.0.0",
                json!({"dependencies":{"cycle-b":"1.0.0"}}),
            ),
            (
                "cycle-b",
                "1.0.0",
                json!({"dependencies":{"cycle-a":"1.0.0"}}),
            ),
            (
                "optional-root",
                "1.0.0",
                json!({"optionalDependencies":{"optional-leaf":"1.0.0"}}),
            ),
            ("optional-leaf", "1.0.0", json!({})),
            (
                "peer-root",
                "1.0.0",
                json!({"dependencies":{"peer-consumer":"1.0.0","peer-provider":"1.0.0"}}),
            ),
            (
                "peer-consumer",
                "1.0.0",
                json!({"peerDependencies":{"peer-provider":"1.0.0"}}),
            ),
            ("peer-provider", "1.0.0", json!({})),
            (
                "multi-root",
                "1.0.0",
                json!({"dependencies":{"multi":"1.0.0","branch":"1.0.0"}}),
            ),
            ("branch", "1.0.0", json!({"dependencies":{"multi":"2.0.0"}})),
            ("multi", "1.0.0", json!({})),
            ("multi", "2.0.0", json!({})),
        ] {
            let mut manifest = edges;
            manifest["name"] = json!(name);
            manifest["version"] = json!(version);
            if name == target && version == extra.unwrap_or("1.0.0") {
                manifest["scripts"] = json!({"install":command});
            }
            registry.publish_version(name, version, &manifest.to_string(), &[]);
        }
        let mut options = InstallOptions {
            cwd: project.clone(),
            auto_install_peers: true,
            cache_root: dir.path().join("cache"),
            offline: false,
            frozen_lockfile: false,
            config: None,
        };
        let deny = policy(&["--deny-lifecycle-scripts"]);
        let ignore = LifecyclePolicy::default();
        let run = |options, registry, policy| {
            install_project_with_clients_and_policy(
                options,
                Some(registry),
                None,
                None::<&dyn GithubPackageClient>,
                policy,
            )
        };
        let expected = format!("{target}@{}", extra.unwrap_or("1.0.0"));
        let error = run(&options, &registry, &deny).unwrap_err().to_string();
        assert!(
            error.contains(&format!("denied lifecycle script install in {expected}")),
            "{error}"
        );
        let path = project.join("vael.lock");
        assert!(!path.exists(), "{imports}");
        assert!(fs::read(&launches).unwrap().is_empty(), "{imports}");
        let report = run(&options, &registry, &ignore).unwrap();
        assert_eq!(
            report.stderr,
            format!("ignored lifecycle scripts in {expected}: install\n")
        );
        let mut lock = Lockfile::read_from_path(&path).unwrap();
        if imports == "peer-root" {
            // Replay with the peer consumer alone as a root. Its provider is
            // then reachable solely through the pinned peer edge.
            let consumer = lock.packages["peer-root@1.0.0"].dependencies["peer-consumer"].clone();
            assert_eq!(
                lock.packages[&consumer].dependencies["peer-provider"],
                "peer-provider@1.0.0"
            );
            lock.specifiers
                .insert("peer-consumer@1.0.0".into(), consumer);
            lock.write_atomic(&path).unwrap();
            fs::write(
                member.join("vael.jsonc"),
                r#"{"name":"@test/member","imports":{"only":"npm:peer-consumer@1.0.0"}}"#,
            )
            .unwrap();
        }
        if imports == "multi-root" {
            assert!(lock.packages.contains_key("multi@1.0.0"));
            assert!(lock.packages.contains_key("multi@2.0.0"));
        }
        let before = directory_contents(&project);
        for (offline, frozen_lockfile) in [(true, false), (false, true)] {
            options.offline = offline;
            options.frozen_lockfile = frozen_lockfile;
            let install = |policy| {
                install_project_with_clients_and_policy(
                    &options,
                    Some(&NoTransport),
                    None,
                    None::<&dyn GithubPackageClient>,
                    policy,
                )
            };
            let report = install(&ignore).unwrap();
            assert_eq!(
                report.stderr,
                format!("ignored lifecycle scripts in {expected}: install\n")
            );
            let error = install(&deny).unwrap_err().to_string();
            assert!(
                error.contains(&format!("denied lifecycle script install in {expected}")),
                "{error}"
            );
            assert_eq!(directory_contents(&project), before);
            assert!(fs::read(&launches).unwrap().is_empty(), "{imports}");
        }
    }
}

#[test]
fn add_and_install_recheck_workspace_membership_and_preferred_target() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let member = workspace.join("members/first");
    fs::create_dir_all(&member).unwrap();
    fs::write(
        workspace.join("vael.jsonc"),
        r#"{"name":"@test/root","workspaces":["members/*"]}"#,
    )
    .unwrap();
    fs::write(
        member.join("vael.json"),
        r#"{"name":"@test/first","imports":{"fixture":"npm:fixture@1.0.0"}}"#,
    )
    .unwrap();
    let mut registry = MockRegistry::new();
    registry.publish(
        "fixture",
        "1.0.0",
        r#"{"name":"fixture","version":"1.0.0"}"#,
        &[],
    );
    let cache = dir.path().join("cache");
    let new_member = workspace.join("members/second");
    let registry = OnOriginRead {
        registry,
        change: Cell::new(Some(|| {
            fs::create_dir(&new_member).unwrap();
            fs::write(new_member.join("vael.json"), r#"{"name":"@test/second"}"#).unwrap();
        })),
    };
    let install = InstallOptions {
        cwd: workspace.clone(),
        auto_install_peers: true,
        config: None,
        offline: false,
        frozen_lockfile: false,
        cache_root: cache.clone(),
    };
    let error = vaeljs_npm::install_project(&install, Some(&registry))
        .unwrap_err()
        .to_string();
    assert!(error.contains("manifest selection changed"), "{error}");
    let lock_path = workspace.join("vael.lock");
    assert!(!lock_path.exists());

    let registry = OnOriginRead {
        registry: registry.registry,
        change: Cell::new(Some(|| {
            fs::write(member.join("vael.jsonc"), r#"{"name":"@test/preferred"}"#).unwrap();
        })),
    };
    let mut add = add_opts(&member, &cache, &["npm:fixture@1.0.0"]);
    add.package_name = None;
    add.name = Some("new-key".into());
    let before = fs::read(member.join("vael.json")).unwrap();
    let error = vaeljs_npm::add_packages(&add, Some(&registry))
        .unwrap_err()
        .to_string();
    assert!(error.contains("manifest selection changed"), "{error}");
    assert!(!lock_path.exists());
    assert_eq!(fs::read(member.join("vael.json")).unwrap(), before);
}
