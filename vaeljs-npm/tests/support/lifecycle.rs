use std::cell::Cell;
use std::fs;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use vaeljs_npm::{
    CasStore, DEFAULT_REGISTRY_ORIGIN, GithubPackageClient, InstallOptions, LifecycleArgs,
    LifecyclePolicy, Lockfile, NpmRegistry, PackageName, Packument, ResolverError,
    add_packages_with_clients_and_policy, install_project_with_clients_and_policy, sha256_hex,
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
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let cache = dir.path().join("cache");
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
    struct ReplacingRegistry(Cell<Option<std::path::PathBuf>>);
    impl NpmRegistry for ReplacingRegistry {
        fn registry_origin(&self) -> &str {
            if let Some(path) = self.0.take() {
                let mut bytes = fs::read(&path).unwrap();
                bytes.push(b'\n');
                fs::write(path, bytes).unwrap();
            }
            NoTransport.registry_origin()
        }

        fn fetch_packument(&self, name: &PackageName) -> Result<Packument, ResolverError> {
            NoTransport.fetch_packument(name)
        }

        fn fetch_tarball(&self, url: &str, sri: &str) -> Result<Vec<u8>, ResolverError> {
            NoTransport.fetch_tarball(url, sri)
        }
    }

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
    let reg = ReplacingRegistry(Cell::new(Some(
        fixture.options.cwd.join("vael.scripts.lock"),
    )));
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
