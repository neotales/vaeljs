use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

fn manifest(root: &Path, filename: &str, tasks: Value) {
    let manifest = json!({ "name": "@scope/tasks-args", "tasks": tasks });
    fs::write(root.join(filename), manifest.to_string()).unwrap();
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .current_dir(root)
        .env_remove("VAELJS_ALLOW_REMOTE")
        .env_remove("VAELJS_NODE_GLOBALS")
        .env_remove("VAEL_BIN")
        .env_remove("VAEL_TASK_MARKER")
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    // Match the CLI on Windows as well as Unix.
    String::from_utf8(output.stdout)
        .unwrap()
        .replace("\r\n", "\n")
}

fn startup_error(output: Output, message: &str) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(message), "{stderr}");
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
}

#[test]
fn test_task_receives_glob_through_all_three_entry_points() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.json",
        json!({ "test2": format!("{PROG} test") }),
    );
    fs::create_dir_all(root.join("tests/nested")).unwrap();
    for (file, title) in [
        ("tests/matching.test.js", "matching task test"),
        ("tests/nested/matching.test.js", "matching nested task test"),
        ("tests/other.spec.js", "wrong suffix"),
        ("outside.test.js", "wrong directory"),
    ] {
        fs::write(
            root.join(file),
            format!("import {{ test }} from 'vael:test'; test('{title}', () => {{}});"),
        )
        .unwrap();
    }
    for prefix in [
        ["tasks", "run", "test2"].as_slice(),
        ["tasks", "test2"].as_slice(),
        ["test2"].as_slice(),
    ] {
        let mut args = prefix.to_vec();
        // Prove the original spelling reaches `test` unchanged. That command
        // requires a recursive wildcard to occupy its own path component.
        args.push("tests/**.test.js");
        startup_error(
            run(root, &args),
            "invalid test glob `tests/**.test.js` at byte 8: recursive wildcards must form a single path component",
        );
        *args.last_mut().unwrap() = "tests/**/*.test.js";
        let stdout = success(run(root, &args));
        assert!(
            stdout.contains("ok 1 - matching task test"),
            "{args:?}: {stdout}"
        );
        assert!(
            stdout.contains("ok 1 - matching nested task test"),
            "{stdout}"
        );
        assert!(!stdout.contains("wrong suffix"), "{stdout}");
        assert!(!stdout.contains("wrong directory"), "{stdout}");
    }
}

#[cfg(feature = "node-compat")]
#[test]
fn appended_arguments_arrive_as_exact_argv() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({ "argv": format!("{PROG} argv.js") }),
    );
    fs::write(
        root.join("argv.js"),
        "import process from 'node:process'; console.log(JSON.stringify(process.argv.slice(2)));",
    )
    .unwrap();
    let expected = [
        "--filter=foo",
        "--filter=foo bar",
        "-v",
        "--",
        "hello world",
        "it's",
        "\"x\"",
        "",
        "$(echo pwned)",
        "$VAEL_TASK_MARKER",
        "; echo injected",
        "x | y && z > out.txt",
        "a\nb",
        "KEY=VALUE",
        "tests/**.test.js",
    ];
    let mut args = vec!["tasks", "run", "VAEL_TASK_MARKER=expanded", "argv"];
    args.extend(expected);
    let stdout = success(run(root, &args));
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&stdout).unwrap(),
        expected
    );
    assert!(!root.join("out.txt").exists());
}

#[test]
fn appends_only_to_final_command_and_preserves_redirection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({
            "chain": "echo first && echo last",
            "pipe": "echo first | cat | echo last",
            "redirect": "echo a > out.txt",
            "newline": "echo a\n",
            "comment": "echo a # comment $1\n # another comment",
            "semicolon": "echo a;",
            "invalid": "echo '",
            "trailing-backslash": "echo a\\",
        }),
    );
    assert_eq!(success(run(root, &["chain", "arg"])), "first\nlast arg\n");
    assert_eq!(success(run(root, &["pipe", "arg"])), "last arg\n");
    for name in ["newline", "comment", "semicolon"] {
        assert_eq!(success(run(root, &[name, "arg"])), "a arg\n");
    }
    assert_eq!(success(run(root, &["redirect", "arg"])), "");
    assert_eq!(fs::read_to_string(root.join("out.txt")).unwrap(), "a arg\n");
    startup_error(
        run(root, &["invalid", "arg"]),
        "parse error at 1:6: unterminated single-quoted string",
    );
    startup_error(
        run(root, &["trailing-backslash", "arg"]),
        "cannot append extra arguments",
    );
}

#[test]
fn explicit_references_suppress_appending_and_compound_shapes_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({
            "unbraced": "echo build:$1:$VAEL_TASK_MARKER",
            "braced": "echo ${1}",
            "fallback": "echo ${1:-default}",
            "literal": "echo '$1'",
            "escaped": r"echo \$1",
            "zero": "echo $0",
            "group": "(echo ok)",
            "condition": "if true { echo ok; }",
            "positional-group": "(echo $2)",
        }),
    );
    for name in ["unbraced", "braced", "fallback"] {
        let expected = if name == "unbraced" {
            "build:--watch:prod\n"
        } else {
            "--watch\n"
        };
        assert_eq!(
            success(run(
                root,
                &["tasks", "run", "VAEL_TASK_MARKER=prod", name, "--watch"]
            )),
            expected
        );
    }
    for name in ["literal", "escaped"] {
        assert_eq!(success(run(root, &[name, "arg"])), "$1 arg\n");
    }
    assert_eq!(success(run(root, &["zero", "arg"])), "vrun arg\n");
    for name in ["group", "condition"] {
        assert_eq!(success(run(root, &[name])), "ok\n");
        startup_error(
            run(root, &[name, "arg"]),
            "cannot append extra arguments to this task command; reference `$1` or `$2` explicitly",
        );
    }
    assert_eq!(
        success(run(root, &["positional-group", "first", "second"])),
        "second\n"
    );
}

#[test]
fn run_alias_resolves_the_target_after_config_and_inline_environment() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(
        success(run(root, &["tasks", "run", "--help"])),
        success(run(root, &["tasks", "--help"]))
    );
    startup_error(run(root, &["tasks", "run"]), "no task 'run'");
    manifest(
        root,
        "vael.json",
        json!({ "test2": "echo env:$VAEL_TASK_MARKER" }),
    );
    assert_eq!(
        success(run(
            root,
            &["tasks", "--config", "vael.json", "run", "test2", "--flag"]
        )),
        "env: --flag\n"
    );
    for args in [
        ["tasks", "VAEL_TASK_MARKER=prod", "run", "test2", "--flag"].as_slice(),
        ["tasks", "run", "VAEL_TASK_MARKER=prod", "test2", "--flag"].as_slice(),
        [
            "tasks",
            "VAEL_TASK_MARKER=pre",
            "run",
            "VAEL_TASK_MARKER=prod",
            "test2",
            "--flag",
        ]
        .as_slice(),
    ] {
        assert_eq!(success(run(root, args)), "env:prod --flag\n");
    }
    for flag in ["-h", "--help"] {
        let help = success(run(root, &["tasks", "VAEL_TASK_MARKER=prod", "run", flag]));
        assert_eq!(help, success(run(root, &["tasks", flag])));
        assert!(
            help.contains(&format!("{PROG} tasks [run] <name> [args...]")),
            "{help}"
        );
        assert!(!help.contains("prod"), "{help}");
    }
    for (args, message) in [
        (["tasks", "run", "missing"].as_slice(), "no task 'missing'"),
        (["tasks", "run"].as_slice(), "no task 'run'"),
        (
            ["tasks", "run", "KEY=VALUE"].as_slice(),
            "KEY=VALUE requires a task name",
        ),
        (
            ["tasks", "run", "--config", "vael.json", "test2"].as_slice(),
            "unknown option `--config`",
        ),
        (
            ["tasks", "run", ""].as_slice(),
            "task name must not be empty",
        ),
    ] {
        startup_error(run(root, args), message);
    }
    fs::write(root.join("run"), "console.log('file run');").unwrap();
    assert_eq!(success(run(root, &["run", "test2"])), "file run\n");
}

#[test]
fn literal_run_wins_and_only_the_requested_task_receives_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({
            "dep": "echo dependency",
            "run": { "command": "echo manifest-run", "dependencies": ["dep"] },
        }),
    );
    assert_eq!(
        success(run(root, &["tasks", "run", "--port", "8080"])),
        "dependency\nmanifest-run --port 8080\n"
    );
    assert_eq!(
        success(run(root, &["run", "--port", "8080"])),
        "dependency\nmanifest-run --port 8080\n"
    );
    fs::remove_file(root.join("vael.jsonc")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"run":"echo package-run"}}"#,
    )
    .unwrap();
    assert_eq!(
        success(run(root, &["tasks", "run", "--port", "8080"])),
        "package-run --port 8080\n"
    );
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"greet":"echo package-greet"}}"#,
    )
    .unwrap();
    assert_eq!(
        success(run(root, &["tasks", "run", "greet", "arg"])),
        "package-greet arg\n"
    );
}
