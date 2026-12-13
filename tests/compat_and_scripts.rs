use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run(path: &Path, args: &[&str]) -> Output {
    Command::new(super::B2_BIN)
        .current_dir(path)
        .env("XDG_CACHE_HOME", path.join("cache"))
        .env("HOME", path)
        .env("USERPROFILE", path)
        .env_remove("VAELJS_NODE_GLOBALS")
        .env_remove("VAELJS_ALLOW_REMOTE")
        .env_remove("VAEL_NPM_REGISTRY")
        .env_remove("VAEL_BIN")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn lifecycle_switches_only_belong_to_add_install_option_positions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for args in [
        ["--allow-scripts", "add", "a"].as_slice(),
        ["--deny-lifecycle-scripts", "-e", "0"].as_slice(),
        ["test", "--allow-scripts", "a.test.js"].as_slice(),
        ["tasks", "--deny-lifecycle-scripts"].as_slice(),
        ["install", "--allow-scripts", "./foo.js"].as_slice(),
        ["install", "--", "--deny-lifecycle-scripts"].as_slice(),
    ] {
        let out = run(root, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
    }
    const KEY_ARG: &str = "--script-key=redacted-value";
    for args in [
        ["types", KEY_ARG].as_slice(),
        ["types", "--profile", KEY_ARG].as_slice(),
        ["test", KEY_ARG, "a.test.js"].as_slice(),
        [KEY_ARG, "file.js"].as_slice(),
        [KEY_ARG, "-e", "0"].as_slice(),
        ["-e", "0", KEY_ARG].as_slice(),
        ["tasks", KEY_ARG].as_slice(),
    ] {
        let out = run(root, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("redacted-value"));
    }
    for args in [["lsp", KEY_ARG].as_slice(), ["db", KEY_ARG].as_slice()] {
        let out = run(root, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        if binary_name() == "vjs" {
            assert!(String::from_utf8_lossy(&out.stderr).contains("lifecycle policy options"));
        }
        assert!(!String::from_utf8_lossy(&out.stderr).contains("redacted-value"));
    }
    let file = "--script-key=literal.js";
    fs::write(root.join(file), "console.log('literal file');").unwrap();
    let out = run(root, &["--", file]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "literal file\n");
}

#[cfg(feature = "node-compat")]
#[test]
fn script_path_ends_config_and_compat_option_parsing() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("vael.jsonc"),
        r#"{"name":"@test/app","compat":{"nodeGlobals":true}}"#,
    )
    .unwrap();
    fs::write(
        root.join("script.js"),
        r#"import process from "node:process";
console.log(JSON.stringify([typeof globalThis.process, ...process.argv.slice(2)]));"#,
    )
    .unwrap();

    for (args, expected) in [
        (
            ["--no-config", "script.js", "--foo"].as_slice(),
            r#"["undefined","--foo"]"#,
        ),
        (
            ["script.js", "--no-config", "--allow-scripts"].as_slice(),
            r#"["object","--no-config","--allow-scripts"]"#,
        ),
        (
            [
                "--config",
                "vael.jsonc",
                "script.js",
                "--config",
                "missing.jsonc",
                "--no-node-globals",
                "--no-node-compat",
            ]
            .as_slice(),
            r#"["object","--config","missing.jsonc","--no-node-globals","--no-node-compat"]"#,
        ),
    ] {
        let out = run(root, args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
    }
}

fn binary_name() -> &'static str {
    Path::new(super::B2_BIN)
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap()
}

#[test]
fn add_and_install_help_match_the_lifecycle_cli_contract() {
    let temp = tempfile::tempdir().unwrap();
    for (subcommand, snapshot) in [
        ("add", include_str!("fixtures/add-help.txt")),
        ("install", include_str!("fixtures/install-help.txt")),
    ] {
        let expected = snapshot.replace("{prog}", binary_name());
        for option in ["--help", "-h"] {
            let out = run(temp.path(), &[subcommand, option]);
            assert!(out.status.success(), "{out:?}");
            assert!(out.stderr.is_empty(), "{out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
        }
    }
}

#[cfg(not(feature = "npm"))]
#[test]
fn reduced_build_rejects_add_install_lifecycle_switches() {
    let temp = tempfile::tempdir().unwrap();
    for args in [
        ["add", "--allow-scripts", "a"].as_slice(),
        ["install", "--deny-lifecycle-scripts"].as_slice(),
    ] {
        let out = run(temp.path(), args);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("feature"),
            "{out:?}"
        );
    }
}

#[cfg(not(feature = "node-compat"))]
#[test]
fn reduced_build_rejects_requested_globals_but_can_disable_them() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("vael.json"),
        r#"{"name":"@test/app","compat":{"nodeGlobals":true}}"#,
    )
    .unwrap();
    let out = run(root, &["-e", "0"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("node-compat"));
    let out = run(
        root,
        &["--no-node-globals", "-e", "console.log(typeof Buffer);"],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "undefined");
}

#[cfg(all(feature = "npm", feature = "node-compat"))]
#[test]
fn npm_cjs_is_gated_separately_and_lifecycle_deny_is_audited_from_cache() {
    use vaeljs_npm::{DEFAULT_REGISTRY_ORIGIN, Lockfile};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut lock = Lockfile::new();
    lock.version = vaeljs_npm::LOCKFILE_VERSION_V2;
    seed_npm(
        root,
        &mut lock,
        DEFAULT_REGISTRY_ORIGIN,
        "fixture",
        r#"{"name":"fixture","version":"1.2.3","main":"index.cjs","scripts":{"prepare":""}}"#,
        ("index.cjs", "module.exports = 42;"),
    );
    lock.write_atomic(&root.join("vael.lock")).unwrap();
    let write_manifest = |enabled| {
        fs::write(root.join("vael.json"), format!(r#"{{"name":"@test/app","imports":{{"fixture":"npm:fixture@1.2.3"}},"compat":{{"npmCjs":{enabled}}}}}"#)).unwrap()
    };
    write_manifest(true);
    let code = "import n from 'fixture'; console.log(n);";
    let good = run(root, &["--offline", "-e", code]);
    assert!(good.status.success(), "{good:?}");
    assert_eq!(String::from_utf8_lossy(&good.stdout).trim(), "42");
    let denied_cjs = run(root, &["--offline", "--no-npm-cjs", "-e", code]);
    assert!(!denied_cjs.status.success(), "{denied_cjs:?}");
    write_manifest(false);
    let denied_cjs = run(root, &["--offline", "-e", code]);
    assert!(!denied_cjs.status.success(), "{denied_cjs:?}");
    let ignored = run(root, &["install", "--offline"]);
    assert!(ignored.status.success(), "{ignored:?}");
    assert!(
        String::from_utf8_lossy(&ignored.stderr)
            .contains("ignored lifecycle scripts in fixture@1.2.3: prepare")
    );
    let deny = run(
        root,
        &["install", "--frozen-lockfile", "--deny-lifecycle-scripts"],
    );
    assert_eq!(deny.status.code(), Some(1), "{deny:?}");
    assert!(String::from_utf8_lossy(&deny.stderr).contains("denied lifecycle script prepare"));
    let no_key = run(root, &["install", "--allow-scripts"]);
    assert_eq!(no_key.status.code(), Some(2), "{no_key:?}");
    assert!(String::from_utf8_lossy(&no_key.stderr).contains("requires `--script-key`"));
}

#[cfg(feature = "npm")]
fn seed_npm(
    root: &Path,
    lock: &mut vaeljs_npm::Lockfile,
    origin: &str,
    name: &str,
    manifest: &str,
    (entry_path, entry_source): (&str, &str),
) {
    use base64::Engine as _;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha512};
    use std::collections::BTreeMap;
    use std::io::Write as _;
    use vaeljs_npm::{CasStore, LockedPackage, NpmLimits, TarballIngestor};
    let cas = CasStore::new(root.join("cache/vaeljs/packages"));
    let mut tar = Vec::new();
    for (path, contents) in [
        ("package/package.json".to_owned(), manifest),
        (format!("package/{entry_path}"), entry_source),
    ] {
        let mut header = [0u8; 512];
        header[..path.len()].copy_from_slice(path.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[124..136].copy_from_slice(format!("{:011o}\0", contents.len()).as_bytes());
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        let sum: u32 = header.iter().copied().map(u32::from).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(contents.as_bytes());
        tar.resize(tar.len().next_multiple_of(512), 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar).unwrap();
    let archive = gz.finish().unwrap();
    let sri = format!(
        "sha512-{}",
        base64::engine::general_purpose::STANDARD.encode(Sha512::digest(&archive))
    );
    let tree = TarballIngestor::new(cas, NpmLimits::default())
        .ingest(origin, &sri, &archive)
        .unwrap();
    let key = format!("{name}@1.2.3");
    lock.specifiers.insert(key.clone(), key.clone());
    lock.packages.insert(
        key,
        LockedPackage {
            version: "1.2.3".into(),
            integrity: sri,
            tree_sha256: Some(tree.tree_sha256),
            tarball_url: String::new(),
            dependencies: BTreeMap::new(),
        },
    );
}

#[cfg(feature = "npm")]
#[test]
fn no_config_uses_local_npm_and_jsr_pins_without_parsing_manifests() {
    use vaeljs_npm::{
        CasStore, DEFAULT_REGISTRY_ORIGIN, LOCKFILE_VERSION_V2, LockedFile, LockedJsrPackage,
        Lockfile, sha256_hex,
    };

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let member = root.join("member");
    fs::create_dir(&member).unwrap();
    let cas = CasStore::new(root.join("cache/vaeljs/packages"));
    let root_manifest = root.join("vael.jsonc");
    fs::write(
        &root_manifest,
        r#"{"name":"@test/root","workspaces":["member"]}"#,
    )
    .unwrap();
    fs::write(member.join("vael.json"), r#"{"name":"@test/member"}"#).unwrap();
    for (dir, value) in [(root, "workspace"), (member.as_path(), "local")] {
        let mut lock = Lockfile::new();
        lock.version = LOCKFILE_VERSION_V2;
        let module = format!("export default '{value}';");
        seed_npm(
            root,
            &mut lock,
            DEFAULT_REGISTRY_ORIGIN,
            "fixture",
            r#"{"name":"fixture","version":"1.2.3","type":"module","main":"index.js"}"#,
            ("index.js", &module),
        );
        let digest = cas.write_verified(module.as_bytes()).unwrap();
        lock.jsr.packages.insert(
            "@test/fixture@1.2.3".into(),
            LockedJsrPackage {
                version: "1.2.3".into(),
                meta_sha256: sha256_hex(b"fixture metadata"),
                version_meta_sha256: sha256_hex(b"fixture version metadata"),
                exports: [(".".into(), "./mod.js".into())].into(),
                files: [(
                    "/mod.js".into(),
                    LockedFile {
                        size: digest.size,
                        sha256: digest.sha256,
                    },
                )]
                .into(),
                dependencies: Default::default(),
            },
        );
        lock.write_atomic(&dir.join("vael.lock")).unwrap();
    }
    let lock_probe = |no_config: bool, specifier: &str, expected: &str| {
        fs::write(
            member.join("entry.js"),
            format!("import value from '{specifier}'; console.log(value);"),
        )
        .unwrap();
        let mut args = vec!["--offline", "--frozen-lockfile"];
        if no_config {
            args.push("--no-config");
        }
        args.push("member/entry.js");
        let out = run(root, &args);
        assert!(out.status.success(), "{specifier}: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
    };
    for specifier in ["npm:fixture@1.2.3", "jsr:@test/fixture@1.2.3"] {
        lock_probe(false, specifier, "workspace");
        lock_probe(true, specifier, "local");
    }
    fs::write(member.join("vael.jsonc"), "{ malformed").unwrap();
    for specifier in ["npm:fixture@1.2.3", "jsr:@test/fixture@1.2.3"] {
        lock_probe(true, specifier, "local");
        let out = run(root, &["--offline", "member/entry.js"]);
        assert!(
            !out.status.success(),
            "auto should reject the malformed manifest: {out:?}"
        );
    }
}

#[cfg(feature = "npm")]
#[test]
fn cli_offline_add_and_frozen_install_use_project_scoped_registry() {
    use vaeljs_npm::{LOCKFILE_VERSION_V2, Lockfile};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let origin = "https://scope.example.test/npm";
    fs::write(
        root.join(".npmrc"),
        format!("@fixtures:registry={origin}/\n"),
    )
    .unwrap();
    let mut lock = Lockfile::new();
    lock.version = LOCKFILE_VERSION_V2;
    seed_npm(
        root,
        &mut lock,
        origin,
        "@fixtures/pkg",
        r#"{"name":"@fixtures/pkg","version":"1.2.3","type":"module"}"#,
        ("index.js", "export default 42;"),
    );
    let path = root.join("vael.lock");
    let original = format!("\n{} \n", lock.to_json_pretty().unwrap());
    fs::write(&path, &original).unwrap();
    for args in [
        [
            "add",
            "--offline",
            "--package-name",
            "@test/app",
            "npm:@fixtures/pkg@1.2.3",
        ]
        .as_slice(),
        ["install", "--offline", "--deny-lifecycle-scripts"].as_slice(),
        ["install", "--frozen-lockfile", "--deny-lifecycle-scripts"].as_slice(),
    ] {
        let out = run(root, args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }
}

#[cfg(feature = "node-compat")]
#[test]
fn member_and_eval_select_imports_and_compat_together() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let member = root.join("member");
    fs::create_dir(&member).unwrap();
    fs::write(root.join("vael.jsonc"), r#"{"name":"@test/root","workspaces":["member"],"compat":{"nodeGlobals":true},"imports":{"value":"./value.js"}}"#).unwrap();
    fs::write(
        member.join("vael.json"),
        r#"{"name":"@test/member","compat":{"nodeGlobals":false}}"#,
    )
    .unwrap();
    fs::write(root.join("value.js"), "export default 42;").unwrap();
    let code = "import value from 'value'; import 'node:path'; console.log(value, typeof URL, typeof Buffer, typeof process);";
    let out = run(&member, &["-e", code]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "42 function undefined undefined"
    );
    let out = run(&member, &["VAELJS_NODE_GLOBALS=TrUe", "-e", code]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "42 function function object"
    );
    let out = run(
        &member,
        &["VAELJS_NODE_GLOBALS=1", "--no-node-globals", "-e", code],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "42 function undefined undefined"
    );
    let out = run(
        &member,
        &[
            "VAELJS_NODE_GLOBALS=private-marker",
            "--node-globals",
            "-e",
            code,
        ],
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private-marker"));
    fs::write(
        member.join("vael.jsonc"),
        r#"{"name":"@test/member","compat":{"nodeCompat":false}}"#,
    )
    .unwrap();
    let out = run(
        &member,
        &[
            "-e",
            "console.log(typeof URL, typeof fetch, typeof Buffer, typeof process);",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "function undefined undefined undefined"
    );
    let conflict = run(&member, &["--node-globals", "-e", "0"]);
    assert_eq!(conflict.status.code(), Some(2), "{conflict:?}");
    let disabled = run(&member, &["-e", "import 'node:path';"]);
    assert!(!disabled.status.success(), "{disabled:?}");
    let out = run(
        &member,
        &[
            "--config",
            "vael.json",
            "-e",
            "console.log(typeof URL, typeof Buffer);",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "function undefined"
    );
}

#[test]
fn a_late_invalid_manifest_prevents_all_test_execution() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("late")).unwrap();
    fs::write(root.join("first.test.js"), "console.log('first-file-ran');").unwrap();
    fs::write(
        root.join("late/second.test.js"),
        "console.log('second-file-ran');",
    )
    .unwrap();
    fs::write(
        root.join("late/vael.json"),
        r#"{"name":"@test/late","compat":null}"#,
    )
    .unwrap();
    let out = run(root, &["test", "first.test.js", "late/second.test.js"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("`compat`"));
    let out = run(root, &["--no-config", "late/second.test.js"]);
    assert!(out.status.success(), "{out:?}");
}

#[cfg(feature = "node-compat")]
#[test]
fn test_preflights_each_workspace_member_and_cli_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for member in ["one", "two"] {
        fs::create_dir(root.join(member)).unwrap();
    }
    fs::write(
        root.join("vael.jsonc"),
        r#"{"name":"@test/root","workspaces":["one","two"],"compat":{"nodeGlobals":true}}"#,
    )
    .unwrap();
    fs::write(root.join("one/vael.json"), r#"{"name":"@test/one"}"#).unwrap();
    fs::write(
        root.join("two/vael.json"),
        r#"{"name":"@test/two","compat":{"nodeGlobals":false}}"#,
    )
    .unwrap();
    for (file, expected) in [("one", "function"), ("two", "undefined")] {
        fs::write(
            root.join(file).join("check.test.js"),
            format!(
                "import test from 'vael:test'; test('compat', () => {{ if (typeof URL !== 'function' || typeof Buffer !== '{expected}') throw new Error('wrong globals'); }});"
            ),
        )
        .unwrap();
    }
    let out = run(root, &["test", "one/check.test.js", "two/check.test.js"]);
    assert!(out.status.success(), "{out:?}");

    fs::write(
        root.join("two/vael.json"),
        r#"{"name":"@test/two","compat":{"nodeCompat":false}}"#,
    )
    .unwrap();
    let out = run(
        root,
        &[
            "test",
            "one/check.test.js",
            "--node-globals",
            "two/check.test.js",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Node compatibility is disabled"));
}

#[cfg(all(feature = "npm", feature = "node-compat"))]
#[test]
fn url_auto_ignores_config_and_explicit_workspace_url_uses_root() {
    use vaeljs_remote::{RemoteClient, RemoteOptions, TestRemoteResponse, test_transport};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("member")).unwrap();
    fs::write(
        root.join("vael.jsonc"),
        r#"{"name":"@test/root","workspaces":["member"],"compat":{"nodeGlobals":true}}"#,
    )
    .unwrap();
    fs::write(
        root.join("member/vael.json"),
        r#"{"name":"@test/member","compat":{"nodeGlobals":false}}"#,
    )
    .unwrap();
    let url = "https://modules.example.test/entry.js";
    let client = RemoteClient::with_transport(
        RemoteOptions::new().with_cache_dir(root.join("cache/vaeljs/packages")),
        test_transport(move |requested, _, _, _| {
            assert_eq!(requested, url);
            Ok(TestRemoteResponse {
                status: 200,
                cache_control: Some("max-age=3600".into()),
                body: b"console.log(typeof Buffer);".to_vec(),
                ..Default::default()
            })
        }),
    );
    client.fetch_entry(&url.parse().unwrap()).unwrap();
    let auto = run(root, &["--allow-remote", "--offline", url]);
    assert!(auto.status.success(), "{auto:?}");
    assert_eq!(String::from_utf8_lossy(&auto.stdout), "undefined\n");
    let explicit = run(
        root,
        &["--config", "vael.jsonc", "--allow-remote", "--offline", url],
    );
    assert!(explicit.status.success(), "{explicit:?}");
    assert_eq!(String::from_utf8_lossy(&explicit.stdout), "function\n");
}

#[cfg(feature = "node-compat")]
#[test]
fn standalone_entry_and_task_child_ignore_unrelated_ancestor_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let child = root.join("child");
    fs::create_dir(&child).unwrap();
    let ancestor = serde_json::json!({
        "name": "@test/ancestor",
        "compat": {"nodeGlobals": true},
        "imports": {"value": "./value.js"},
        "tasks": {"launch": format!("echo \"$1\"; echo \"$2\"; {} child/entry.js", binary_name())},
    });
    fs::write(root.join("vael.json"), ancestor.to_string()).unwrap();
    fs::write(root.join("value.js"), "export default 'ancestor';").unwrap();
    fs::write(
        child.join("vael.json"),
        r#"{"name":"@test/child","imports":{"value":"./value.js"}}"#,
    )
    .unwrap();
    fs::write(child.join("value.js"), "export default 'child';").unwrap();
    fs::write(
        child.join("entry.js"),
        "import value from 'value'; console.log(value, typeof Buffer);",
    )
    .unwrap();
    let standalone = run(root, &["child/entry.js"]);
    assert!(standalone.status.success(), "{standalone:?}");
    assert_eq!(
        String::from_utf8_lossy(&standalone.stdout),
        "child undefined\n"
    );
    for args in [
        [
            "tasks",
            "launch",
            "--deny-lifecycle-scripts",
            "--script-key=task-data",
        ]
        .as_slice(),
        [
            "launch",
            "--deny-lifecycle-scripts",
            "--script-key=task-data",
        ]
        .as_slice(),
    ] {
        let out = run(root, args);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "--deny-lifecycle-scripts\n--script-key=task-data\nchild undefined\n"
        );
    }
}
