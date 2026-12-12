use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run(path: &Path, args: &[&str]) -> Output {
    Command::new(super::B2_BIN)
        .current_dir(path)
        .env("XDG_CACHE_HOME", path.join("cache"))
        .env_remove("VAELJS_NODE_GLOBALS")
        .env_remove("VAELJS_ALLOW_REMOTE")
        .env_remove("VAEL_NPM_REGISTRY")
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
        ["file.js", "--allow-scripts"].as_slice(),
        ["install", "--allow-scripts", "./foo.js"].as_slice(),
        ["install", "--", "--deny-lifecycle-scripts"].as_slice(),
    ] {
        let out = run(root, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
    }
    let out = run(root, &["--script-key=redacted-value", "-e", "0"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("redacted-value"));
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
    use base64::Engine as _;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha512};
    use std::collections::BTreeMap;
    use std::io::Write as _;
    use vaeljs_npm::{
        CasStore, DEFAULT_REGISTRY_ORIGIN, LockedPackage, Lockfile, NpmLimits, TarballIngestor,
    };

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cas = CasStore::new(root.join("cache/vaeljs/packages"));
    let mut tar = Vec::new();
    for (path, contents) in [
        (
            "package/package.json",
            r#"{"name":"fixture","version":"1.2.3","main":"index.cjs","scripts":{"prepare":""}}"#,
        ),
        ("package/index.cjs", "module.exports = 42;"),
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
        .ingest(DEFAULT_REGISTRY_ORIGIN, &sri, &archive)
        .unwrap();
    let mut lock = Lockfile::new();
    lock.version = vaeljs_npm::LOCKFILE_VERSION_V2;
    lock.specifiers
        .insert("fixture@1.2.3".into(), "fixture@1.2.3".into());
    lock.packages.insert(
        "fixture@1.2.3".into(),
        LockedPackage {
            version: "1.2.3".into(),
            integrity: sri,
            tree_sha256: Some(tree.tree_sha256),
            tarball_url: String::new(),
            dependencies: BTreeMap::new(),
        },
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
            "console.log(typeof URL, typeof Buffer, typeof process);",
        ],
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "undefined undefined undefined"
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
