use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn profile(cwd: &Path, name: &str) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.current_dir(cwd)
        .env_remove("VAELJS_NODE_GLOBALS")
        .env_remove("VAELJS_ALLOW_REMOTE")
        .args(["--no-config", "--no-allow-remote"]);
    if cfg!(feature = "npm") {
        cmd.arg("--no-npm");
    }
    cmd.args(match name {
        "N" => &["--no-node-compat", "--no-node-globals"][..],
        "C" => &["--no-node-globals"],
        "G" => &["--node-globals"],
        _ => panic!("unknown profile"),
    });
    cmd
}

fn success(output: Output, expected: &str) {
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}

#[test]
fn atlas_0008_node_builtin_registry() {
    let dir = tempfile::tempdir().unwrap();
    let source = include_str!("node_builtin_lookup.mjs");
    fs::write(dir.path().join("probe.mjs"), source).unwrap();
    for lane in ["N", "C", "G"] {
        let output = profile(dir.path(), lane)
            .args(["probe.mjs", lane])
            .output()
            .unwrap();
        let expected = match lane {
            "N" => {
                "node:fs undefined\nnode:assert undefined\nnode:crypto undefined\nnode:process undefined\nnode:does-not-exist undefined"
            }
            _ => {
                "node:fs object\nnode:assert function\nnode:crypto object\nnode:process object\nnode:does-not-exist undefined"
            }
        };
        success(output, expected);
        println!("{PROG} {lane} 0008:\n{expected}");
    }
}

#[test]
fn atlas_0005_local_cjs_root_is_explicit_and_confined() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    fs::create_dir_all(root.join("nested")).unwrap();
    fs::write(
        root.join("helper.cjs"),
        "module.exports = require('./nested/data.json');",
    )
    .unwrap();
    fs::write(root.join("nested/data.json"), r#"{"answer":42}"#).unwrap();
    fs::write(root.join("esm.mjs"), "export default 42;").unwrap();
    fs::write(root.join("native.node"), "").unwrap();
    fs::write(dir.path().join("outside.cjs"), "module.exports = 0;").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("outside.cjs"), root.join("escape.cjs")).unwrap();
    fs::write(
        dir.path().join("outside.mjs"),
        r#"
import { createRequire } from "node:module";
export function outside(inside) { return createRequire(inside); }
"#,
    )
    .unwrap();
    fs::write(root.join("main.mjs"), include_str!("local_cjs_root.mjs")).unwrap();
    fs::write(
        root.join("worker.mjs"),
        r#"
import { createRequire } from "node:module";
import { parentPort } from "node:worker_threads";

let code;
try {
    createRequire(import.meta.url);
} catch (error) {
    code = error.code;
}
parentPort.postMessage(code);
"#,
    )
    .unwrap();
    for lane in ["C", "G"] {
        success(
            profile(dir.path(), lane)
                .args(["project/main.mjs", "no-root"])
                .output()
                .unwrap(),
            "ERR_UNSUPPORTED",
        );
        let symlink = if cfg!(unix) { "symlink" } else { "no-symlink" };
        success(
            profile(dir.path(), lane)
                .args([
                    "run",
                    "--local-cjs-root",
                    "project",
                    "--",
                    "project/main.mjs",
                    symlink,
                ])
                .output()
                .unwrap(),
            "local CJS confined",
        );
        success(
            profile(dir.path(), lane)
                .args(["--local-cjs-root", "project", "project/main.mjs", symlink])
                .output()
                .unwrap(),
            "local CJS confined",
        );
        println!("{PROG} {lane} 0005: ERR_UNSUPPORTED without root; local CJS confined with root");
    }
    let output = profile(dir.path(), "N")
        .args(["run", "--local-cjs-root", "project", "project/main.mjs"])
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("`--local-cjs-root` requires enabled Node compatibility"),
        "{stderr}"
    );
    println!("{PROG} N 0005: {}", stderr.trim());
}

#[test]
fn atlas_0005_local_cjs_root_rejects_invalid_cli_grants() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.mjs"), "").unwrap();
    for (args, message) in [
        (
            &["run", "--local-cjs-root"][..],
            "requires a non-empty directory",
        ),
        (
            &["run", "--local-cjs-root", "", "main.mjs"],
            "requires a non-empty directory",
        ),
        (
            &[
                "run",
                "--local-cjs-root",
                ".",
                "--local-cjs-root",
                ".",
                "main.mjs",
            ],
            "cannot be specified more than once",
        ),
        (
            &["run", "--local-cjs-root", "missing", "main.mjs"],
            "requires an existing directory",
        ),
        (
            &["run", "--local-cjs-root", "main.mjs", "main.mjs"],
            "requires an existing directory",
        ),
        (
            &["--local-cjs-root", ".", "test", "main.mjs"],
            "only valid when running a local script file",
        ),
        (
            &["--local-cjs-root", ".", "--eval", "1"],
            "only valid when running a local script file",
        ),
    ] {
        let output = profile(dir.path(), "C").args(args).output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            !output.status.success() && stderr.contains(message),
            "{args:?}: {stderr}"
        );
    }
    success(
        profile(dir.path(), "C")
            .args(["--local-cjs-root", ".", "--", "main.mjs"])
            .output()
            .unwrap(),
        "",
    );
    fs::write(
        dir.path().join("vael.json"),
        r#"{"name":"@example/local-cjs-run","compat":{"nodeCompat":false}}"#,
    )
    .unwrap();
    let output = Command::new(BIN)
        .current_dir(dir.path())
        .args([
            "run",
            "--config",
            "vael.json",
            "--no-node-globals",
            "--local-cjs-root",
            ".",
            "main.mjs",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("requires enabled Node compatibility"),
        "{stderr}"
    );
}
