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
        .env_remove("REVIEW_UNSET")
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
    let message = "parse error at 1:6: unterminated single-quoted string";
    startup_error(run(root, &["invalid"]), message);
    startup_error(run(root, &["invalid", "arg"]), message);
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
            "count": "echo $#",
            "zero-and-first": "echo $0 $1",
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
    // $0 is bound to `vrun` at index zero by the 0.1.2 runner.
    assert_eq!(success(run(root, &["zero", "arg"])), "vrun arg\n");
    // $# expands to the argument count and suppresses argument appending.
    assert_eq!(success(run(root, &["count", "arg1", "arg2"])), "2\n");
    assert_eq!(success(run(root, &["count"])), "0\n");
    assert_eq!(success(run(root, &["zero-and-first", "arg"])), "vrun arg\n");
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
fn assignment_only_tasks_never_promote_an_argument_to_program() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({
            "assignment": "MODE=dev",
            "expanded-assignment": r#"A=1 B="$MODE""#,
            "prefixed": "MODE=dev echo ok",
        }),
    );
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"package-assignment":"MODE=dev","package-prefixed":"MODE=dev echo ok"}}"#,
    )
    .unwrap();
    for name in ["assignment", "expanded-assignment", "package-assignment"] {
        assert_eq!(success(run(root, &[name])), "");
        startup_error(
            run(root, &["tasks", "run", name, "echo", "must-not-run"]),
            "cannot append extra arguments",
        );
    }
    for name in ["prefixed", "package-prefixed"] {
        assert_eq!(success(run(root, &[name, "arg"])), "ok arg\n");
    }
}

#[test]
fn dotenv_only_sees_forwarded_args_in_positional_mode() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({
            "append": r#"dotenv .env; echo "$FROM_DOTENV""#,
            "bind": r#"dotenv .env; echo "$FROM_DOTENV" "$1""#,
        }),
    );
    fs::write(root.join(".env"), "FROM_DOTENV=$1\n").unwrap();
    // neotales-exec-script 0.1.2 expands unbound numeric references to
    // empty strings instead of rejecting them, so append mode succeeds
    // with an empty FROM_DOTENV. If append mode also bound args, the
    // value would be "arg" instead of empty.
    assert_eq!(success(run(root, &["append", "arg"])), " arg\n");
    assert_eq!(success(run(root, &["bind", "arg"])), "arg arg\n");

    // With a literal dotenv value, only the final command receives the arg.
    fs::write(root.join(".env"), "FROM_DOTENV='$1'\n").unwrap();
    assert_eq!(success(run(root, &["append", "arg"])), "$1 arg\n");
}

#[test]
fn assign_fallback_expands_but_named_defaults_use_positionals() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({
            "assign": "echo ${REVIEW_UNSET:=$1}",
            "default": "echo ${REVIEW_UNSET:-$1}",
            "colon": "echo ${REVIEW_UNSET:$1}",
            "numeric-assign": "echo ${1:=unused}",
        }),
    );
    // neotales-env 0.1 `:=` stores the expanded operand, so the unbound
    // `$1` in append mode expands to empty (the alpha stored it raw).
    assert_eq!(
        success(run(root, &["assign", "echo", "sample"])),
        " echo sample\n"
    );
    for name in ["default", "colon"] {
        assert_eq!(success(run(root, &[name, "echo", "sample"])), "echo\n");
    }
    // neotales-env 0.1 rejects assignment to a positional parameter
    // (`PositionalAssignment`) where the alpha runner expanded it.
    startup_error(
        run(root, &["numeric-assign", "echo", "sample"]),
        "environment expansion failed",
    );
}

#[test]
fn invalid_target_arguments_are_rejected_before_dependencies_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({
            "dep": "echo ran > dependency.txt",
            "assignment": { "command": "MODE=dev", "dependencies": ["dep"] },
            "group": { "command": "(echo ok)", "dependencies": ["dep"] },
        }),
    );
    for name in ["assignment", "group"] {
        startup_error(
            run(root, &["tasks", "run", name, "echo", "arg"]),
            "cannot append extra arguments",
        );
        assert!(!root.join("dependency.txt").exists(), "{name}");
    }
}

#[test]
fn task_startup_diagnostics_do_not_echo_inline_environment_values() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    manifest(
        root,
        "vael.jsonc",
        json!({ "bad-exit": "exit $SECRET_CODE", "missing-dotenv": "dotenv $SECRET_CODE" }),
    );
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"package-bad-exit":"exit $SECRET_CODE"}}"#,
    )
    .unwrap();
    for name in ["bad-exit", "missing-dotenv", "package-bad-exit"] {
        let output = run(root, &["tasks", "run", "SECRET_CODE=topsecret-999", name]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("topsecret-999"), "{stderr}");
        startup_error(output, &format!("task '{name}' failed to start:"));
    }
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
        let help = success(run(
            root,
            &["tasks", "VAEL_TASK_MARKER=not-in-help", "run", flag],
        ));
        assert_eq!(help, success(run(root, &["tasks", flag])));
        assert!(
            help.contains(&format!("{PROG} tasks [run] <name> [args...]")),
            "{help}"
        );
        assert!(
            help.contains(&format!(
                "{PROG} tasks --config vael.json run MODE=prod build --watch"
            )),
            "{help}"
        );
        assert!(
            help.contains("assignment-only statement or compound block"),
            "{help}"
        );
        assert!(!help.contains("not-in-help"), "{help}");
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
fn literal_run_forwards_local_cjs_root_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let args = ["run", "--local-cjs-root", ".", "other.mjs"];
    fs::write(root.join("other.mjs"), "console.log('other file');").unwrap();
    manifest(
        root,
        "vael.jsonc",
        json!({ "run": "echo manifest-run" }),
    );
    assert_eq!(
        success(run(root, &args)),
        "manifest-run --local-cjs-root . other.mjs\n"
    );
    fs::remove_file(root.join("vael.jsonc")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"scripts":{"run":"echo package-run"}}"#,
    )
    .unwrap();
    assert_eq!(
        success(run(root, &args)),
        "package-run --local-cjs-root . other.mjs\n"
    );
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
