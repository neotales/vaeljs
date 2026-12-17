//! Integration tests for `vael:ansi` and `vael:fmt` (+ 5 subpaths) on V8 `Runtime`.

use std::fs;
#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
use std::process::Command;

use vaeljs_core::Runtime;

#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
const BEGIN_MARKER: &str = "<<VAEL_ANSI_FMT_BEGIN>>";
#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
const END_MARKER: &str = "<<VAEL_ANSI_FMT_END>>";

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

/// Child entry invoked by [`run_isolated_env`] so environment variables and
/// piped stdout (`std::io::stdout()`) are tested cleanly without mutating the
/// parent test process environment. Returns immediately when invoked in a
/// normal test run without `VAEL_ANSI_FMT_CHILD_SCRIPT`.
#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
#[test]
fn child_runner() {
    let Ok(script) = std::env::var("VAEL_ANSI_FMT_CHILD_SCRIPT") else {
        return;
    };
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("child.js");
    fs::write(&file, script).expect("write child script");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("child script failed");
}

#[cfg(not(any(feature = "vael-ansi", feature = "vael-fmt")))]
#[test]
fn ansi_and_fmt_absent_when_features_disabled() {
    run_js(
        r#"
const list = Vael.getBuiltInModulesList();
for (const spec of [
    "vael:ansi",
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
]) {
    if (list.includes(spec)) throw new Error(`unexpected ${spec}`);
    if (Vael.getBuiltInModule(spec) !== undefined) throw new Error(`unexpected registry ${spec}`);
}
"#,
    );
}

/// Runs `script` in a clean child test process with the specified environment
/// overrides and returns the exact raw UTF-8 bytes written between the markers
/// on stdout.
#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
fn run_isolated_env(script: &str, set_env: &[(&str, &str)], unset_env: &[&str]) -> String {
    let exe = std::env::current_exe().expect("current test binary");
    let mut cmd = Command::new(exe);
    cmd.arg("--exact")
        .arg("ansi_fmt::child_runner")
        .arg("--nocapture")
        .env("VAEL_ANSI_FMT_CHILD_SCRIPT", script);
    for key in unset_env {
        cmd.env_remove(key);
    }
    for (key, value) in set_env {
        cmd.env(key, value);
    }
    let output = cmd.output().expect("spawn child_runner");
    assert!(
        output.status.success(),
        "child_runner failed: status={:?}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let raw = String::from_utf8(output.stdout).expect("stdout must be valid UTF-8");
    let start = raw
        .find(BEGIN_MARKER)
        .unwrap_or_else(|| panic!("missing BEGIN_MARKER in stdout:\n{raw}"))
        + BEGIN_MARKER.len();
    let end = raw[start..]
        .find(END_MARKER)
        .unwrap_or_else(|| panic!("missing END_MARKER in stdout:\n{raw}"))
        + start;
    raw[start..end].to_string()
}

#[cfg(feature = "vael-ansi")]
#[test]
fn ansi_module_surface_and_style_helpers() {
    run_js(
        r##"
import * as ansi from "vael:ansi";
import * as alias from "VAEL:ansi";
import {
    BEL,
    CSI,
    ColorLevel,
    CursorShape,
    ESC,
    OSC,
    RESET,
    ST,
    bgHex,
    bgRgb24,
    bold,
    cursorMove,
    cursorShape,
    cursorTo,
    eraseLines,
    hex,
    hyperlink,
    red,
    rgb24,
    rgb256,
    stripAnsi,
    style,
    syncOutput,
    truncate,
    visibleWidth,
    wrap,
} from "vael:ansi";

const reg = Vael.getBuiltInModule("vael:ansi");
if (!reg || !Object.isFrozen(reg)) throw new Error("vael:ansi registry missing or unfrozen");
if (Vael.getBuiltInModule("vael:ansi") !== reg) throw new Error("vael:ansi registry not cached");
if (Vael.getBuiltInModule("ansi") !== undefined) throw new Error("bare ansi accepted");
if (ansi === reg) throw new Error("namespace must differ from registry");
if (ansi !== alias) throw new Error("case-folded scheme namespace mismatch");
if (ansi !== (await import("vael:ansi"))) throw new Error("dynamic import mismatch");
if ("default" in ansi || "default" in reg) throw new Error("unexpected default export");
if (import.meta.resolve("vael:ansi") !== "vael:ansi") throw new Error("resolve failed");
if (import.meta.resolve("VAEL:ansi") !== "vael:ansi") throw new Error("scheme fold failed");

for (const key of Object.keys(reg)) {
    if (ansi[key] !== reg[key]) throw new Error(`identity mismatch for ${key}`);
}

if (ESC !== "\x1b" || CSI !== "\x1b[" || OSC !== "\x1b]" || ST !== "\x1b\\" || BEL !== "\x07" || RESET !== "\x1b[0m") {
    throw new Error("ANSI constants mismatch");
}
if (!Object.isFrozen(ColorLevel) || ColorLevel.NONE !== 0 || ColorLevel.TRUECOLOR !== 3) {
    throw new Error("ColorLevel enum mismatch");
}
if (!Object.isFrozen(CursorShape) || CursorShape.DEFAULT !== 0 || CursorShape.BAR !== 6) {
    throw new Error("CursorShape enum mismatch");
}

const styled = bold(red("alert"));
if (styled !== "\x1b[1m\x1b[31malert\x1b[39m\x1b[22m") {
    throw new Error(`unexpected styled string: ${JSON.stringify(styled)}`);
}
if (stripAnsi(styled) !== "alert") throw new Error("stripAnsi failed");
if (visibleWidth(styled) !== 5) throw new Error("visibleWidth failed");
const composed = style("hi", { fg: "cyan", underline: true });
if (stripAnsi(composed) !== "hi" || !composed.includes("36") || !composed.includes("4")) {
    throw new Error(`style helper failed: ${JSON.stringify(composed)}`);
}
if (rgb256(196, "x") !== "\x1b[38;5;196mx\x1b[39m") throw new Error("rgb256 failed");
if (rgb24(1, 2, 3, "x") !== "\x1b[38;2;1;2;3mx\x1b[39m") throw new Error("rgb24 failed");
if (bgRgb24(4, 5, 6, "x") !== "\x1b[48;2;4;5;6mx\x1b[49m") throw new Error("bgRgb24 failed");
if (hex("#ff00aa", "x") !== "\x1b[38;2;255;0;170mx\x1b[39m") throw new Error("hex failed");
if (bgHex("#00ff00", "x") !== "\x1b[48;2;0;255;0mx\x1b[49m") throw new Error("bgHex failed");
if (cursorTo(5, 10) !== "\x1b[10;5H") throw new Error("cursorTo failed");
const moved = cursorMove(2, -1);
if (!moved.includes("\x1b[2C") || !moved.includes("\x1b[1A")) throw new Error("cursorMove failed");
if (cursorShape(CursorShape.BAR) !== "\x1b[6 q") throw new Error("cursorShape failed");
const erased = eraseLines(2);
if (!erased.includes("\x1b[2K") || !erased.includes("\x1b[1A")) throw new Error("eraseLines failed");
const link = hyperlink("link", "https://example.com");
if (!link.includes("\x1b]8;;https://example.com") || !link.includes("link")) {
    throw new Error("hyperlink failed");
}
if (syncOutput("ab") !== "\x1b[?2026hab\x1b[?2026l") throw new Error("syncOutput failed");
if (stripAnsi(truncate(red("hello world"), 5)) !== "hell…") throw new Error("truncate failed");
if (stripAnsi(wrap(red("one two three"), 7)) !== "one two\nthree") throw new Error("wrap failed");
"##,
    );
}

#[cfg(feature = "vael-ansi")]
#[test]
fn ansi_detect_color_level_respects_no_color_force_color_and_piped_tty() {
    let script = format!(
        r#"
import {{ ColorLevel, detectColorLevel, isColorEnabled }} from "vael:ansi";
import {{ stdout }} from "vael:stdio";
stdout.writeSync("{BEGIN_MARKER}" + JSON.stringify({{
    level: detectColorLevel(),
    enabled: isColorEnabled(),
    isNone: detectColorLevel() === ColorLevel.NONE,
}}) + "{END_MARKER}");
"#
    );

    // 1. Non-TTY piped stdout with no overrides -> NONE (0)
    let piped = run_isolated_env(
        &script,
        &[],
        &[
            "NO_COLOR",
            "FORCE_COLOR",
            "COLORTERM",
            "TERM",
            "CI",
            "GITHUB_ACTIONS",
        ],
    );
    assert_eq!(piped, r#"{"level":0,"enabled":false,"isNone":true}"#);

    // 2. NO_COLOR=1 -> NONE (0)
    let no_color = run_isolated_env(
        &script,
        &[("NO_COLOR", "1")],
        &["FORCE_COLOR", "COLORTERM", "TERM"],
    );
    assert_eq!(no_color, r#"{"level":0,"enabled":false,"isNone":true}"#);

    // 3. FORCE_COLOR=0 / false -> NONE (0)
    for val in ["0", "false"] {
        let forced_off = run_isolated_env(&script, &[("FORCE_COLOR", val)], &["NO_COLOR"]);
        assert_eq!(
            forced_off, r#"{"level":0,"enabled":false,"isNone":true}"#,
            "FORCE_COLOR={val}"
        );
    }

    // 4. FORCE_COLOR=1/2/3 override non-TTY stdout and NO_COLOR
    for (val, expected_level) in [("1", 1), ("2", 2), ("3", 3), ("yes", 1)] {
        let forced = run_isolated_env(
            &script,
            &[("NO_COLOR", "1"), ("FORCE_COLOR", val)],
            &["COLORTERM", "TERM"],
        );
        assert_eq!(
            forced,
            format!(r#"{{"level":{expected_level},"enabled":true,"isNone":false}}"#),
            "FORCE_COLOR={val}"
        );
    }
}

#[cfg(feature = "vael-fmt")]
#[test]
fn fmt_and_all_five_subpaths_work_and_capture_stdout() {
    run_js(
        r#"
import * as fmt from "vael:fmt";
import * as fmtBytes from "vael:fmt/bytes";
import * as fmtDuration from "vael:fmt/duration";
import * as fmtInspect from "vael:fmt/inspect";
import * as fmtPrintf from "vael:fmt/printf";
import * as fmtStrip from "vael:fmt/strip-ansi-code";
import { errorf, inspect, setNoColor, sprintf, stripAnsiCode } from "vael:fmt";
import { format as formatBytes } from "vael:fmt/bytes";
import { format as formatDuration } from "vael:fmt/duration";

const expected = {
    "vael:fmt": [
        "echo", "echof", "eerrorf", "eprint", "eprintf", "errorf", "formatBytes", "formatDuration",
        "inspect", "print", "printf", "setNoColor", "sprintf", "stripAnsiCode", "write", "writeLine",
    ],
    "vael:fmt/bytes": ["format", "formatBytes"],
    "vael:fmt/duration": ["format", "formatDuration"],
    "vael:fmt/inspect": ["inspect", "setNoColor"],
    "vael:fmt/printf": [
        "echo", "echof", "eerrorf", "eprint", "eprintf", "errorf", "print", "printf", "setNoColor",
        "sprintf", "write", "writeLine",
    ],
    "vael:fmt/strip-ansi-code": ["stripAnsiCode"],
};
const namespaces = {
    "vael:fmt": fmt,
    "vael:fmt/bytes": fmtBytes,
    "vael:fmt/duration": fmtDuration,
    "vael:fmt/inspect": fmtInspect,
    "vael:fmt/printf": fmtPrintf,
    "vael:fmt/strip-ansi-code": fmtStrip,
};

for (const [spec, keys] of Object.entries(expected)) {
    const reg = Vael.getBuiltInModule(spec);
    const ns = namespaces[spec];
    if (!reg || !Object.isFrozen(reg)) throw new Error(`${spec} registry missing/unfrozen`);
    if (ns === reg) throw new Error(`${spec} namespace must differ from registry`);
    if (ns !== (await import(spec))) throw new Error(`${spec} dynamic import mismatch`);
    if ("default" in ns || "default" in reg) throw new Error(`${spec} unexpected default`);
    if (JSON.stringify(Object.keys(ns).sort()) !== JSON.stringify(keys)) {
        throw new Error(`${spec} keys mismatch`);
    }
    for (const k of keys) {
        if (ns[k] !== reg[k]) throw new Error(`${spec}.${k} identity mismatch`);
    }
}

if (fmt.printf !== fmtPrintf.printf || inspect !== fmtInspect.inspect || stripAnsiCode !== fmtStrip.stripAnsiCode) {
    throw new Error("cross-subpath identity mismatch");
}
if (sprintf("%04d|%s|%.1f", 7, "vael", 2.5) !== "0007|vael|2.5") {
    throw new Error("sprintf mismatch");
}
const err = errorf("bad %s", "input");
if (!(err instanceof Error) || err.message !== "bad input") {
    throw new Error("errorf mismatch");
}
if (stripAnsiCode("\x1b[32mok\x1b[0m") !== "ok") throw new Error("stripAnsiCode mismatch");
if (formatBytes(1024, { binary: true }) !== "1 kiB") {
    throw new Error(`bytes mismatch: ${formatBytes(1024, { binary: true })}`);
}
if (formatDuration(65000, { ignoreZero: true }) !== "1m 5s") {
    throw new Error(`duration mismatch: ${formatDuration(65000, { ignoreZero: true })}`);
}

setNoColor(true);
const plain = inspect({ a: 1, b: "x" });
if (plain.includes("\x1b[")) throw new Error(`inspect leaked ANSI under setNoColor(true): ${plain}`);
"#,
    );

    // Capture raw stdout from printf, print, echo, echof (verifying exact newlines)
    let stdout_script = format!(
        r#"
import {{ echo, echof, print, printf }} from "vael:fmt";
import {{ stdout }} from "vael:stdio";
stdout.writeSync("{BEGIN_MARKER}");
printf("%s:%d", "count", 3);
print("|", "raw", 4);
echo();
echo("a", "b");
echof("done=%s", true);
printf("tail");
stdout.writeSync("{END_MARKER}");
"#
    );
    let captured = run_isolated_env(&stdout_script, &[("NO_COLOR", "1")], &["FORCE_COLOR"]);
    assert_eq!(captured, "count:3|raw4\na b\ndone=true\ntail");

    // Verify NO_COLOR suppresses ANSI color escapes in %I at module init
    let color_script = format!(
        r#"
import {{ printf, sprintf }} from "vael:fmt";
import {{ stdout }} from "vael:stdio";
stdout.writeSync("{BEGIN_MARKER}" + JSON.stringify({{
    insp: sprintf("%I", {{ k: 1 }}),
}}) + "{END_MARKER}");
printf("");
"#
    );
    let no_color_out = run_isolated_env(&color_script, &[("NO_COLOR", "1")], &["COLOR"]);
    assert!(
        !no_color_out.contains("\\u001b["),
        "NO_COLOR=1 should suppress ANSI codes: {no_color_out}"
    );

    let color_out = run_isolated_env(
        &color_script,
        &[("FORCE_COLOR", "1")],
        &["NO_COLOR", "COLOR"],
    );
    assert!(
        color_out.contains("\\u001b["),
        "FORCE_COLOR=1 should emit ANSI codes for %I: {color_out}"
    );
}
