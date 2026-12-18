// Shared cross-engine CLI corpus for the interactive REPL.
//
// Included by both `vaeljs/tests/cli.rs` and `vaeljs-lite/tests/cli.rs` with
// per-binary `BIN` and `PROG` constants. Every case runs in an isolated temp
// directory with inherited compatibility, color, and history settings cleared.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

fn project() -> TempDir {
    tempfile::tempdir().expect("temp dir")
}

fn base_command(dir: &TempDir) -> Command {
    let mut command = Command::new(BIN);
    command
        .current_dir(dir.path())
        .env_remove("VAELJS_ALLOW_REMOTE")
        .env_remove("VAELJS_NODE_GLOBALS")
        .env_remove("VAEL_REPL_HISTORY")
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env("HOME", dir.path().join("home"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env("XDG_DATA_HOME", dir.path().join("data"))
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .env("TERM", "xterm");
    command
}

fn run_with_input_impl(dir: &TempDir, args: &[&str], input: &[u8], allow_broken_pipe: bool) -> Output {
    let mut child = base_command(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn binary");
    let mut stdin = child.stdin.take().expect("stdin");
    match stdin.write_all(input) {
        Ok(()) => {}
        Err(error) if allow_broken_pipe && error.kind() == std::io::ErrorKind::BrokenPipe => {}
        Err(error) => panic!("write stdin: {error}"),
    }
    drop(stdin);
    child.wait_with_output().expect("wait output")
}

fn run_with_input(dir: &TempDir, args: &[&str], input: &[u8]) -> Output {
    run_with_input_impl(dir, args, input, false)
}

/// Like [`run_with_input`], but tolerates `BrokenPipe` on stdin.
///
/// Use only where the caller asserts an expected non-zero early exit
/// (a startup failure that races the stdin write); never as a default,
/// or a child that died unexpectedly would be silently ignored.
fn run_with_input_allow_early_exit(dir: &TempDir, args: &[&str], input: &[u8]) -> Output {
    run_with_input_impl(dir, args, input, true)
}

fn run_repl(dir: &TempDir, extra: &[&str], input: &str) -> Output {
    let mut args = vec!["repl", "--no-config", "--no-history"];
    args.extend_from_slice(extra);
    run_with_input(dir, &args, input.as_bytes())
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write(dir: &TempDir, relative: &str, source: &str) {
    let path = dir.path().join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, source).expect("write file");
}

#[test]
fn bare_non_tty_preserves_exact_legacy_no_input_error() {
    let dir = project();
    let output = base_command(&dir)
        .stdin(Stdio::null())
        .output()
        .expect("run bare");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(out(&output), "");
    assert_eq!(
        err(&output),
        format!("{PROG}: no input file\nTry '{PROG} --help'.\n")
    );
}

#[test]
fn explicit_batch_typeawait_and_object_without_prompts() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "const x: number = await Promise.resolve(42);\nx + 1\n{ a: x }\n.exit\n99\n",
    );
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    assert_eq!(out(&output), "undefined\n43\n{ a: 42 }\n");
    assert_eq!(err(&output), "");
}

#[test]
fn batch_partial_line_empty_pipe_unfinished_and_break() {
    let dir = project();
    let partial = run_repl(&dir, &[], "1 + 2");
    assert_eq!(partial.status.code(), Some(0), "{}", err(&partial));
    assert_eq!(out(&partial), "3\n");
    assert_eq!(err(&partial), "");

    let empty = run_repl(&dir, &[], "");
    assert_eq!(empty.status.code(), Some(0), "{}", err(&empty));
    assert_eq!(out(&empty), "");
    assert_eq!(err(&empty), "");

    let unfinished = run_repl(&dir, &[], "function f() {\n");
    assert_eq!(unfinished.status.code(), Some(1), "{}", err(&unfinished));
    assert_eq!(out(&unfinished), "");
    assert!(err(&unfinished).contains("REPL_INCOMPLETE"), "{}", err(&unfinished));

    let broken = run_repl(
        &dir,
        &[],
        "function f() {\n.break\n1 + 1\n.exit\n9 + 9\n",
    );
    assert_eq!(broken.status.code(), Some(0), "{}", err(&broken));
    assert_eq!(out(&broken), "2\n");
    assert_eq!(err(&broken), "");
}

#[test]
fn batch_syntax_failure_then_success_is_sticky_status_one() {
    let dir = project();
    let output = run_repl(&dir, &[], "const = {\n1 + 1\n.exit\n");
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert_eq!(out(&output), "2\n");
    assert!(err(&output).contains("REPL_SYNTAX"), "{}", err(&output));
}

#[test]
fn batch_no_node_compat_still_supports_typescript_imports_and_commands() {
    let dir = project();
    let output = run_repl(
        &dir,
        &["--no-node-compat"],
        "const x: number = 1\nx\nimport * as fs from \"vael:fs\"\nfs === await import(\"vael:fs\")\n.modules\n.exit\n",
    );
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let stdout = out(&output);
    assert!(stdout.starts_with("undefined\n1\nundefined\ntrue\n"), "{stdout}");
    assert!(stdout.contains("vael:fs\n"), "{stdout}");
    assert!(!stdout.contains("node:"), "{stdout}");
    assert_eq!(err(&output), "");
}

#[test]
fn batch_closures_classes_blocks_and_destructuring() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "\
let n = 0; function inc() { return ++n }
n = 4
inc()
const twice = () => n * 2
twice()
const oldInc = inc
const newInc = () => inc()
newInc()
oldInc()
n
class Box { #v; constructor(v) { this.#v = v } get v() { return this.#v } }
const box = new Box(5)
box.v
{ var leaked = 9; let hidden = 1; leaked }
leaked
hidden
const { a: answer, ...rest } = { a: 47, b: 2, c: 3 }
answer
rest.b
rest.c
let { p = 5, q: [r, ...s] = [7, 8] } = {}
p
r
s.length
s[0]
let m = 1
({ m } = { m: 9 })
m
.exit
",
    );
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    let stdout = out(&output);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        vec![
            "undefined",
            "4",
            "5",
            "undefined",
            "10",
            "undefined",
            "undefined",
            "6",
            "7",
            "7",
            "undefined",
            "undefined",
            "5",
            "undefined",
            "9",
            "undefined",
            "47",
            "2",
            "3",
            "undefined",
            "5",
            "7",
            "1",
            "8",
            "undefined",
            "{ m: 9 }",
            "9",
        ],
        "stdout={stdout}\nstderr={}",
        err(&output)
    );
    assert!(err(&output).contains("hidden is not defined"), "{}", err(&output));
}

#[test]
fn failed_turn_publishes_no_ghost_preserves_side_effects_and_error_slot() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "\
let n = 0
const ghost = 1; n++; throw new Error(\"boom\")
_error.message
n
ghost
.exit
",
    );
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    let stdout = out(&output);
    assert_eq!(stdout, "undefined\n'boom'\n1\n", "{stdout}");
    let stderr = err(&output);
    assert!(stderr.contains("Error: boom"), "{stderr}");
    assert!(stderr.contains("ghost is not defined"), "{stderr}");
}

#[test]
fn automatic_slots_value_exception_assignment_declaration_and_clear() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "\
1 + 1
_
2 + 2
_
throw new Error(\"e\")
_
_error.message
_ = 99
3 + 3
_
let _ = 5
7 + 7
_
.clear
_
_error
.exit
",
    );
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert_eq!(
        out(&output),
        "2\n2\n4\n4\n4\n'e'\n99\n6\n99\nundefined\n14\n5\nundefined\nundefined\n",
        "stderr={}",
        err(&output)
    );
    assert!(err(&output).contains("Error: e"), "{}", err(&output));
}

#[test]
fn rejected_promise_missing_import_and_syntax_error_keep_bindings() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "\
const kept = 41
await Promise.reject(new Error(\"rej\"))
kept + 1
import { missing } from \"vael:fs\"
kept
import * as bad from \"./does-not-exist.vts\"
kept
const = {
kept
.exit
",
    );
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert_eq!(out(&output), "undefined\n42\n41\n41\n41\n");
    let stderr = err(&output);
    assert!(stderr.contains("Error: rej"), "{stderr}");
    assert!(stderr.contains("REPL_SYNTAX"), "{stderr}");
    assert!(stderr.contains("does-not-exist"), "{stderr}");
}

#[test]
fn loader_static_dynamic_live_counter_and_single_evaluation() {
    let dir = project();
    write(
        &dir,
        "fixture.vts",
        "globalThis.fixtureLoads = (globalThis.fixtureLoads || 0) + 1;\n\
         export let counter = 0;\n\
         export function bump() { return ++counter; }\n\
         export default \"def\";\n",
    );
    let output = run_repl(
        &dir,
        &[],
        "\
import def, { counter, bump } from \"./fixture.vts\"
def
counter
bump()
counter
import * as ns from \"./fixture.vts\"
ns === await import(\"./fixture.vts\")
ns.counter
globalThis.fixtureLoads
.exit
",
    );
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    assert_eq!(
        out(&output),
        "undefined\n'def'\n0\n1\n1\nundefined\ntrue\n1\n1\n",
        "stderr={}",
        err(&output)
    );
    assert_eq!(err(&output), "");
}

#[test]
fn loader_import_type_missing_file_and_node_path_when_enabled() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "\
import type { Missing } from \"./does-not-exist.vts\"
1 + 1
.exit
",
    );
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    assert_eq!(out(&output), "undefined\n2\n");

    if cfg!(feature = "node-compat") {
        let output = run_repl(
            &dir,
            &[],
            "import path from \"node:path\"\npath.join(\"a\", \"b\")\n.exit\n",
        );
        assert_eq!(output.status.code(), Some(0), "{}", err(&output));
        assert_eq!(
            out(&output),
            if cfg!(windows) {
                "undefined\n'a\\\\b'\n"
            } else {
                "undefined\n'a/b'\n"
            }
        );
    }
}

#[test]
fn dot_load_with_spaces_and_hash_publishes_binding_and_save_transcript() {
    let dir = project();
    write(&dir, "sub dir/dep.vts", "export default 41;\n");
    write(
        &dir,
        "sub dir/load me #1.vts",
        "const dep = (await import(\"./dep.vts\")).default;\nconst loadedValue = dep + 1;\nloadedValue\n",
    );
    let output = run_repl(
        &dir,
        &[],
        "\
.load \"sub dir/load me #1.vts\"
loadedValue
.save saved.vts
.save saved.vts
.exit
",
    );
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert_eq!(out(&output), "42\n42\n", "stderr={}", err(&output));
    let stderr = err(&output);
    assert!(stderr.contains("REPL_SAVE"), "{stderr}");
    let saved = fs::read_to_string(dir.path().join("saved.vts")).expect("saved transcript");
    assert!(saved.contains("loadedValue = dep + 1"), "{saved}");
    assert!(saved.ends_with('\n'));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(dir.path().join("saved.vts"))
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn dot_editor_requires_full_tty_in_batch() {
    let dir = project();
    let output = run_repl(&dir, &[], ".editor\n.exit\n");
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert_eq!(out(&output), "");
    assert!(err(&output).contains("REPL_TTY_REQUIRED"), "{}", err(&output));
}

#[test]
fn help_lists_eight_commands_and_modules_lists_sorted_specifiers() {
    let dir = project();
    let output = run_repl(&dir, &[], ".help\n.modules\n.exit\n");
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let stdout = out(&output);
    for command in [
        ".help", ".exit", ".clear", ".break", ".editor", ".load", ".save", ".modules",
    ] {
        assert!(stdout.contains(command), "missing {command}: {stdout}");
    }
    assert!(stdout.contains(".editor"), "{stdout}");
    assert!(stdout.contains("vael:fs\n"), "{stdout}");
    let lines: Vec<&str> = stdout.lines().collect();
    let module_lines: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| line.starts_with("vael:") || line.starts_with("node:"))
        .collect();
    let mut sorted = module_lines.clone();
    sorted.sort_unstable();
    assert_eq!(module_lines, sorted);
}

#[test]
fn unknown_and_invalid_dot_commands_are_errors_without_stopping() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        ".nope\n.help extra\n5 + 5\n.exit\n",
    );
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert_eq!(out(&output), "10\n");
    let stderr = err(&output);
    assert!(stderr.contains("REPL_COMMAND"), "{stderr}");
    assert!(stderr.contains(".help"), "{stderr}");
}

#[test]
fn event_loop_promises_jobs_timers_and_import_await() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "\
import { setTimeout } from \"node:timers\"
await Promise.resolve().then(() => Promise.resolve().then(() => 7))
await import(\"vael:fs\") === await import(\"vael:fs\")
const later = new Promise(r => setTimeout(() => r(9), 120))
1 + 1
await later
.exit
",
    );
    if cfg!(feature = "node-compat") {
        assert_eq!(output.status.code(), Some(0), "{}", err(&output));
        assert_eq!(
            out(&output),
            "undefined\n7\ntrue\nundefined\n2\n9\n",
            "stderr={}",
            err(&output)
        );
    }
}

#[test]
fn timers_and_host_io_and_exit_code() {
    let dir = project();
    write(&dir, "data.txt", "host-data");
    let output = run_repl(
        &dir,
        &[],
        "\
import { readTextFile } from \"vael:fs\"
await readTextFile(\"./data.txt\")
import { setTimeout } from \"node:timers\"
const handle = setTimeout(() => {}, 10000)
4 + 4
clearTimeout(handle)
.exit
",
    );
    if cfg!(feature = "node-compat") {
        assert_eq!(output.status.code(), Some(0), "{}", err(&output));
        assert_eq!(
            out(&output),
            "undefined\n'host-data'\nundefined\nundefined\n8\nundefined\n",
            "stderr={}",
            err(&output)
        );
    }
}

#[test]
fn process_exit_is_immediate_and_exit_code_applies_on_eof() {
    let dir = project();
    if cfg!(feature = "node-compat") {
        let exited = run_repl(
            &dir,
            &[],
            "import process from \"node:process\"\n1 + 1\nprocess.exit(7)\n2 + 2\n",
        );
        assert_eq!(exited.status.code(), Some(7), "{}", err(&exited));
        assert_eq!(out(&exited), "undefined\n2\n");
        assert_eq!(err(&exited), "");

        let code = run_repl(
            &dir,
            &[],
            "import process from \"node:process\"\nprocess.exitCode = 5\n1 + 1\n",
        );
        assert_eq!(code.status.code(), Some(5), "{}", err(&code));
        assert_eq!(out(&code), "undefined\n5\n2\n");

        let cleared = run_repl(
            &dir,
            &[],
            "import process from \"node:process\"\nprocess.exitCode = 5\n1 + 1\n.clear\n2 + 2\n",
        );
        assert_eq!(cleared.status.code(), Some(0), "{}", err(&cleared));
        assert_eq!(out(&cleared), "undefined\n5\n2\n4\n");
    }
}

#[test]
fn pending_pipe_without_work_is_unsettled_and_clear_recreates() {
    let dir = project();
    let output = run_repl(&dir, &[], "await new Promise(() => {})\n1 + 1\n");
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert_eq!(out(&output), "");
    assert!(err(&output).contains("REPL_UNSETTLED"), "{}", err(&output));

    let cleared = run_repl(
        &dir,
        &[],
        "let value = 1\n.clear\nlet value = 2\nvalue\n.exit\n",
    );
    assert_eq!(cleared.status.code(), Some(0), "{}", err(&cleared));
    assert_eq!(out(&cleared), "undefined\nundefined\n2\n");
}

#[test]
fn modules_snapshot_and_no_implicit_node_globals() {
    let dir = project();
    let output = run_repl(
        &dir,
        &["--no-node-compat", "--no-node-globals"],
        "\
typeof process
typeof Buffer
Vael.getBuiltInModulesList().includes(\"vael:fs\")
.exit
",
    );
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    assert_eq!(out(&output), "'undefined'\n'undefined'\ntrue\n");
}

#[test]
fn config_env_and_policy_errors_are_startup_failures_without_echo() {
    let dir = project();
    write(&dir, "vael.jsonc", "{ invalid jsonc");
    let bad_config = run_with_input_allow_early_exit(
        &dir,
        &["repl", "--no-history", "--config", "vael.jsonc"],
        b"1 + 1\n.exit\n",
    );
    assert_eq!(bad_config.status.code(), Some(2), "{}", err(&bad_config));
    assert_eq!(out(&bad_config), "");
    assert!(!err(&bad_config).is_empty());
    fs::remove_file(dir.path().join("vael.jsonc")).expect("remove invalid config");

    let mut bad_remote = base_command(&dir);
    let output = bad_remote
        .env("VAELJS_ALLOW_REMOTE", "secret-value")
        .args(["repl", "--no-config", "--no-history"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            let mut stdin = child.stdin.take().expect("stdin");
            // The child exits with status 2 on the invalid env var before
            // reading stdin, so this write can race its exit and hit
            // BrokenPipe. Ignore only that error; the status and stderr
            // assertions below are unchanged.
            match stdin.write_all(b"1+1\n") {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {}
                Err(error) => return Err(error),
            }
            drop(stdin);
            child.wait_with_output()
        })
        .expect("run invalid env");
    assert_eq!(output.status.code(), Some(2), "{}", err(&output));
    assert!(!err(&output).contains("secret-value"), "{}", err(&output));

    if HAS_NATIVE_ADDONS {
        // With native addons, `--allow-native` succeeds instead of
        // failing at startup, so the child reads stdin normally:
        // use the strict helper and do NOT tolerate BrokenPipe.
        let native = run_with_input(
            &dir,
            &["repl", "--no-config", "--no-history", "--allow-native"],
            b"1 + 1\n.exit\n",
        );
        assert_eq!(native.status.code(), Some(0), "{}", err(&native));
        assert_eq!(out(&native), "2\n");
    } else {
        // Without native addons, startup fails immediately and can
        // race the stdin write, so BrokenPipe is tolerable here.
        let native = run_with_input_allow_early_exit(
            &dir,
            &["repl", "--no-config", "--no-history", "--allow-native"],
            b"1 + 1\n.exit\n",
        );
        assert_eq!(native.status.code(), Some(2), "{}", err(&native));
        assert!(err(&native).contains("ERR_NATIVE"), "{}", err(&native));
    }

    let local_root = run_with_input_allow_early_exit(
        &dir,
        &["repl", "--no-config", "--no-history", "--local-cjs-root", "."],
        b"1+1\n",
    );
    assert_eq!(local_root.status.code(), Some(2), "{}", err(&local_root));

    let eval_conflict = run_with_input(
        &dir,
        &["-e", "1", "--", "repl"],
        b"",
    );
    assert_eq!(eval_conflict.status.code(), Some(0), "{}", err(&eval_conflict));
    assert_eq!(out(&eval_conflict), "");

    let suffix_env = run_with_input(
        &dir,
        &["repl", "--no-config", "--no-history", "SECRET=value"],
        b"",
    );
    assert_eq!(suffix_env.status.code(), Some(2), "{}", err(&suffix_env));
    assert!(!err(&suffix_env).contains("value"), "{}", err(&suffix_env));
}

#[test]
fn repl_argv_and_reserved_script_paths() {
    let dir = project();
    if cfg!(feature = "node-compat") {
        write(
            &dir,
            "app.vts",
            "import { current } from \"vael:os/proc\";\n\
             const argv = current().cmdline;\n\
             console.log(argv[argv.length - 1]);\n",
        );
        let output = base_command(&dir)
            .args(["app.vts", "repl"])
            .output()
            .expect("run app");
        assert_eq!(output.status.code(), Some(0), "{}", err(&output));
        assert_eq!(out(&output), "repl\n");
    }
    write(&dir, "repl", "console.log(\"file-repl\");\n");
    let dotted = base_command(&dir).arg("./repl").output().expect("run ./repl");
    assert_eq!(dotted.status.code(), Some(0), "{}", err(&dotted));
    assert_eq!(out(&dotted), "file-repl\n");
    let dashed = base_command(&dir)
        .args(["--", "repl"])
        .output()
        .expect("run -- repl");
    assert_eq!(dashed.status.code(), Some(0), "{}", err(&dashed));
    assert_eq!(out(&dashed), "file-repl\n");
}

#[test]
fn proxy_display_and_guest_formatting_hooks_do_not_execute() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "\
globalThis.hits = 0;
const handler = { ownKeys(t) { globalThis.hits++; return Reflect.ownKeys(t); }, get(t, k) { globalThis.hits++; return Reflect.get(t, k); }, getOwnPropertyDescriptor(t, k) { globalThis.hits++; return Reflect.getOwnPropertyDescriptor(t, k); }, getPrototypeOf(t) { globalThis.hits++; return null; }, has(t, k) { globalThis.hits++; return false; } };
new Proxy({ x: 1 }, handler)
hits
const rev = Proxy.revocable({ y: 2 }, handler); rev.revoke(); rev.proxy
hits
new Proxy(function () {}, handler)
hits
const custom = { visible: 1, get secret() { globalThis.hits++; return 2; } };
custom[Symbol.for(\"nodejs.util.inspect.custom\")] = () => { globalThis.hits++; return \"CUSTOM_INSPECT\"; };
custom.toString = () => { globalThis.hits++; return \"CUSTOM_TOSTRING\"; };
custom
hits
.exit
",
    );
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let stdout = out(&output);
    assert!(!stdout.contains("CUSTOM_INSPECT"), "{stdout}");
    assert!(!stdout.contains("CUSTOM_TOSTRING"), "{stdout}");
    assert_eq!(stdout.matches("[Proxy]").count(), 3, "{stdout}");
    assert_eq!(
        stdout.lines().filter(|line| *line == "0").count(),
        5,
        "{stdout}"
    );
    assert!(stdout.contains("visible"), "{stdout}");
    assert!(stdout.contains("[Getter]"), "{stdout}");
    assert_eq!(err(&output), "");
}

#[test]
fn poisoned_prototypes_huge_indexed_values_and_bigints_stay_bounded() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        "\
globalThis.hits = 0;
Object.defineProperty(Object.prototype, \"get\", { get() { globalThis.hits++; }, configurable: true });
Object.defineProperty(Object.prototype, \"set\", { get() { globalThis.hits++; }, configurable: true });
String.prototype[Symbol.split] = function () { globalThis.hits++; return []; };
({ visible: 1, nested: { alpha: 2 } })
new Uint8Array(1000000)
1n << 20000n
Symbol(\"x\".repeat(10000))
hits
.exit
",
    );
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let stdout = out(&output);
    assert!(stdout.contains("visible"), "{stdout}");
    assert!(stdout.contains("Uint8Array"), "{stdout}");
    assert!(stdout.contains("[BigInt (oversized)]"), "{stdout}");
    assert!(stdout.lines().any(|line| line == "0"), "{stdout}");
    assert_eq!(err(&output), "");
}

#[test]
fn diagnostics_escape_control_and_bidi_characters() {
    let dir = project();
    let output = run_repl(
        &dir,
        &[],
        ".load \"missing\u{1b}[31mname.vts\"\n.exit\n",
    );
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    let stderr = err(&output);
    assert!(!stderr.contains('\u{1b}'), "{stderr:?}");
    assert!(stderr.contains("\\x1b"), "{stderr:?}");
}

#[test]
fn help_page_has_no_side_effects_and_lists_shell_flags() {
    let dir = project();
    let mut command = base_command(&dir);
    let output = command
        .env("VAELJS_ALLOW_REMOTE", "not-a-boolean")
        .env("VAEL_REPL_HISTORY", dir.path().join("history"))
        .args(["repl", "--help"])
        .output()
        .expect("repl --help");
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let text = out(&output);
    assert!(text.contains("--history-file"), "{text}");
    assert!(text.contains("--no-history"), "{text}");
    assert!(text.contains("--no-color"), "{text}");
    assert!(text.contains("Ctrl+C"), "{text}");
    assert!(!dir.path().join("history").exists());
    assert!(!dir.path().join("state").join("vaeljs").exists());
    let _ = Path::new(".");
}
