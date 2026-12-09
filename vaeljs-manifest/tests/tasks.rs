//! Schema and schedule tests for `vael.jsonc` tasks.
//!
//! These tests do not spawn a process. A cycle or a missing dependency must
//! still parse, because import discovery must not fail on a task the runtime
//! never runs.

use vaeljs_manifest::{
    Error, MAX_TASK_COMMAND_BYTES, MAX_TASK_DEPENDENCIES, MAX_TASK_DESCRIPTION_BYTES,
    MAX_TASK_NAME_BYTES, MAX_TASKS, Manifest, TaskName,
};

fn manifest(tasks: &str) -> Result<Manifest, Error> {
    Manifest::parse(&format!(r#"{{"name":"@scope/pkg","tasks":{tasks}}}"#))
}

fn names(manifest: &Manifest, root: &str) -> Vec<String> {
    manifest
        .tasks
        .schedule(root)
        .expect("schedule")
        .iter()
        .map(TaskName::as_str)
        .map(str::to_owned)
        .collect()
}

#[test]
fn absent_tasks_are_an_empty_map_and_an_array_is_invalid() {
    let parsed = Manifest::parse(r#"{"name":"@scope/pkg"}"#).expect("valid");
    assert!(parsed.tasks.is_empty());
    assert_eq!(parsed.tasks.len(), 0);

    let error = manifest("[]").expect_err("array");
    assert!(matches!(error, Error::InvalidField { field: "tasks", .. }));
    assert!(!error.to_string().contains("[]"), "{error}");
}

#[test]
fn accepts_string_shorthand_and_object_form() {
    let parsed = manifest(
        r#"{
            "build": "  vjs build.ts  ",
            "ci:lint": {
                "command": "vjs test.ts",
                "description": "lint and test",
                "dependencies": ["build"],
                "cwd": "crates/app"
            }
        }"#,
    )
    .expect("valid");

    let build = parsed.tasks.get("build").expect("build");
    assert_eq!(build.command, "  vjs build.ts  ");
    assert!(build.description.is_none());
    assert!(build.dependencies.is_empty());
    assert!(build.cwd.is_none());

    let lint = parsed.tasks.get("ci:lint").expect("lint");
    assert_eq!(lint.command, "vjs test.ts");
    assert_eq!(lint.description.as_deref(), Some("lint and test"));
    assert_eq!(
        lint.dependencies
            .iter()
            .map(TaskName::as_str)
            .collect::<Vec<_>>(),
        vec!["build"]
    );
    assert_eq!(lint.cwd.as_deref(), Some("crates/app"));
    assert!(parsed.tasks.get("missing").is_none());
}

#[test]
fn rejects_missing_empty_and_oversized_commands_without_echoing_them() {
    let missing = manifest(r#"{"build":{}}"#).expect_err("missing command");
    assert!(matches!(
        missing,
        Error::InvalidField { field: "tasks", .. }
    ));
    assert!(
        missing.to_string().contains("command is required"),
        "{missing}"
    );

    let secret = "secret-command-token";
    let empty = manifest(&format!(r#"{{"build":"   {secret}   "}}"#));
    assert!(empty.is_ok(), "untrimmed non-empty command is stored");

    let blank = manifest(r#"{"build":"   "}"#).expect_err("blank");
    assert!(!blank.to_string().contains("secret"), "{blank}");
    assert!(blank.to_string().contains("must not be empty"), "{blank}");

    let huge = "x".repeat(MAX_TASK_COMMAND_BYTES + 1);
    let over = manifest(&format!(r#"{{"build":"{huge}"}}"#)).expect_err("over");
    let text = over.to_string();
    assert!(text.contains("4096"), "{text}");
    assert!(!text.contains(&huge[..32]), "{text}");
    assert!(!text.contains("xxxx"), "{text}");
}

#[test]
fn rejects_an_oversized_description_without_echoing_it() {
    let huge = "d".repeat(MAX_TASK_DESCRIPTION_BYTES + 1);
    let error = manifest(&format!(
        r#"{{"build":{{"command":"echo","description":"{huge}"}}}}"#
    ))
    .expect_err("description");
    let text = error.to_string();
    assert!(text.contains("4096"), "{text}");
    assert!(!text.contains(&huge[..16]), "{text}");
}

#[test]
fn rejects_unknown_task_fields_without_echoing_the_key_or_command() {
    for key in ["env", "dotenv", "templates", "args"] {
        let error = manifest(&format!(
            r#"{{"build":{{"command":"echo secret-command-token","{key}":"super-secret"}}}}"#
        ))
        .expect_err(key);
        let text = error.to_string();
        assert!(
            matches!(error, Error::InvalidField { field: "tasks", .. }),
            "{key}: {text}"
        );
        assert!(!text.contains(key), "{key}: {text}");
        assert!(!text.contains("secret"), "{key}: {text}");
        assert!(!text.contains("echo"), "{key}: {text}");
    }
}

#[test]
fn accepts_documented_names_and_rejects_the_rest_without_echoing_them() {
    let parsed = manifest(
        r#"{
            "build": "echo",
            "test:all": "echo",
            "ci:lint": "echo",
            "dev-server": "echo",
            "_private": "echo",
            "test": "echo"
        }"#,
    )
    .expect("names");
    assert_eq!(parsed.tasks.len(), 6);

    for name in [
        "",
        " build",
        "-build",
        "build.ts",
        "a/b",
        "a\\b",
        "ビルド",
        "bülid",
    ] {
        let escaped = name.replace('\\', "\\\\");
        let error = manifest(&format!(r#"{{"{escaped}":"echo secret"}}"#)).expect_err(name);
        let text = error.to_string();
        assert!(
            matches!(error, Error::InvalidField { field: "tasks", .. }),
            "{name:?}: {text}"
        );
        assert!(!text.contains("secret"), "{name:?}: {text}");
        if !name.is_empty() && name.is_ascii() && !name.contains('\\') {
            assert!(!text.contains(name), "{name:?}: {text}");
        }
    }

    let long = "a".repeat(MAX_TASK_NAME_BYTES + 1);
    let error = manifest(&format!(r#"{{"{long}":"echo"}}"#)).expect_err("long name");
    assert!(!error.to_string().contains(&long), "{error}");
}

#[test]
fn enforces_task_dependency_and_count_bounds() {
    let mut body = String::from("{");
    for index in 0..MAX_TASKS {
        if index > 0 {
            body.push(',');
        }
        body.push_str(&format!(r#""t{index}":"echo""#));
    }
    body.push('}');
    assert!(manifest(&body).is_ok(), "256 tasks");

    body.pop();
    body.push_str(r#","t256":"echo"}"#);
    let error = manifest(&body).expect_err("257");
    assert!(error.to_string().contains("256"), "{error}");
    assert!(!error.to_string().contains("echo"), "{error}");

    let mut deps = String::from("[");
    for index in 0..MAX_TASK_DEPENDENCIES {
        if index > 0 {
            deps.push(',');
        }
        deps.push_str(&format!(r#""d{index}""#));
    }
    deps.push(']');
    assert!(
        manifest(&format!(
            r#"{{"build":{{"command":"echo","dependencies":{deps}}}}}"#
        ))
        .is_ok(),
        "32 dependencies"
    );

    deps.pop();
    deps.push_str(r#","d32"]"#);
    let error = manifest(&format!(
        r#"{{"build":{{"command":"echo","dependencies":{deps}}}}}"#
    ))
    .expect_err("33");
    assert!(error.to_string().contains("32"), "{error}");

    let duplicate = manifest(r#"{"build":{"command":"echo","dependencies":["a","a"]}}"#)
        .expect_err("duplicate");
    assert!(duplicate.to_string().contains("duplicated"), "{duplicate}");
    assert!(!duplicate.to_string().contains("'a'"), "{duplicate}");
}

#[test]
fn accepts_a_relative_cwd_and_rejects_escape_and_glob_forms() {
    let parsed = manifest(r#"{"build":{"command":"echo","cwd":"src/app"}}"#).expect("cwd");
    assert_eq!(
        parsed.tasks.get("build").expect("build").cwd.as_deref(),
        Some("src/app")
    );

    for cwd in [
        "/tmp",
        "../x",
        "a/../../b",
        "a\\b",
        "*",
        "?",
        "a[b]",
        "{src}",
        "!",
        "src/!/a",
        ".",
        "..",
        "src/./app",
        "src//app",
        "src/../app",
        "C:foo",
        " src",
        "src ",
        "",
    ] {
        let error = manifest(&format!(
            r#"{{"build":{{"command":"echo secret","cwd":"{cwd}"}}}}"#
        ))
        .expect_err(cwd);
        let text = error.to_string();
        assert!(
            matches!(error, Error::InvalidField { field: "tasks", .. }),
            "{cwd}: {text}"
        );
        assert!(!text.contains("secret"), "{cwd}: {text}");
        assert!(!text.contains("echo"), "{cwd}: {text}");
    }
}

#[test]
fn schedules_a_chain_and_a_diamond_once() {
    let parsed = manifest(
        r#"{
            "a": {"command":"echo a","dependencies":["b","c"]},
            "b": {"command":"echo b","dependencies":["c"]},
            "c": "echo c"
        }"#,
    )
    .expect("chain");
    assert_eq!(names(&parsed, "a"), vec!["c", "b", "a"]);

    let diamond = manifest(
        r#"{
            "a": {"command":"echo","dependencies":["b","c"]},
            "b": {"command":"echo","dependencies":["d"]},
            "c": {"command":"echo","dependencies":["d"]},
            "d": "echo"
        }"#,
    )
    .expect("diamond");
    assert_eq!(names(&diamond, "a"), vec!["d", "b", "c", "a"]);
}

#[test]
fn schedule_reports_cycles_and_missing_dependencies_without_running() {
    let cycle =
        manifest(r#"{"a":{"command":"echo secret","dependencies":["a"]}}"#).expect("parses");
    let error = cycle.tasks.schedule("a").expect_err("self cycle");
    assert_eq!(error.to_string(), "task dependency cycle: a -> a");
    assert!(!error.to_string().contains("secret"));
    match error {
        Error::TaskCycle { cycle } => assert_eq!(cycle, vec!["a", "a"]),
        other => panic!("unexpected {other}"),
    }

    let hop = manifest(
        r#"{
            "a": {"command":"echo","dependencies":["b"]},
            "b": {"command":"echo","dependencies":["c"]},
            "c": {"command":"echo","dependencies":["a"]}
        }"#,
    )
    .expect("parses cycle");
    match hop.tasks.schedule("a").expect_err("cycle") {
        Error::TaskCycle { cycle } => assert_eq!(cycle, vec!["a", "b", "c", "a"]),
        other => panic!("unexpected {other}"),
    }

    let missing = manifest(r#"{"a":{"command":"echo","dependencies":["b"]}}"#).expect("parses");
    match missing.tasks.schedule("a").expect_err("missing") {
        Error::TaskMissingDependency { task, missing } => {
            assert_eq!(task, "a");
            assert_eq!(missing, "b");
        }
        other => panic!("unexpected {other}"),
    }
    assert_eq!(
        missing.tasks.schedule("a").unwrap_err().to_string(),
        "task 'a' depends on missing task 'b'"
    );

    let absent = manifest(r#"{"a":"echo"}"#).expect("parses");
    match absent.tasks.schedule("missing").expect_err("root") {
        Error::TaskMissingDependency { task, missing } => {
            assert_eq!(task, "missing");
            assert_eq!(missing, "missing");
        }
        other => panic!("unexpected {other}"),
    }
}

#[test]
fn a_command_may_contain_newline_tab_and_cr_but_not_other_controls() {
    let parsed = manifest(r#"{"build":"echo\n\tok\r"}"#).expect("controls");
    assert_eq!(
        parsed.tasks.get("build").expect("build").command,
        "echo\n\tok\r"
    );
    let error = manifest(r#"{"build":"echo\u0001secret"}"#).expect_err("control");
    assert!(!error.to_string().contains("secret"), "{error}");
}
