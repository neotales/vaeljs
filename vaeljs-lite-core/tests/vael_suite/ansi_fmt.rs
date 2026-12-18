//! Integration tests for `vael:ansi`, `vael:fmt`, and all 5 `vael:fmt/*` subpaths
//! in `vaeljs-lite-core`, including captured stdout and feature-flag opt-out.

#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
use std::sync::{Arc, Mutex};

use vaeljs_lite_core::Runtime;
#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
use vaeljs_lite_core::RuntimeOptions;

#[cfg(any(feature = "vael-ansi", feature = "vael-fmt"))]
fn run_with_captured_stdout(source: &str) -> String {
    let buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut runtime = Runtime::with_options(RuntimeOptions::new().with_stdout(Arc::clone(&buffer)))
        .expect("runtime");
    runtime
        .run_source("ansi_fmt.js", source)
        .expect("run_source");
    let bytes = buffer.lock().expect("lock stdout buffer").clone();
    String::from_utf8(bytes).expect("captured stdout is UTF-8")
}

#[cfg(feature = "vael-ansi")]
#[test]
fn ansi_module_exports_styling_width_and_color_detection() {
    let out = run_with_captured_stdout(
        r#"
import * as ansi from "vael:ansi";
import {
    ColorLevel,
    CursorShape,
    bold,
    cursorShape,
    detectColorLevel,
    isColorEnabled,
    red,
    stripAnsi,
    truncate,
    visibleWidth,
    wrap,
} from "vael:ansi";
import { red as legacyRed } from "VAEL:ansi";

const list = Vael.getBuiltInModulesList();
if (!list.includes("vael:ansi") || list.includes("ansi")) {
    throw new Error(`unexpected list: ${JSON.stringify(list)}`);
}
const reg = Vael.getBuiltInModule("vael:ansi");
if (!reg || !Object.isFrozen(reg)) {
    throw new Error("vael:ansi registry missing or unfrozen");
}
if (ansi === reg || ansi.red !== reg.red || legacyRed !== reg.red) {
    throw new Error("vael:ansi identity mismatch");
}
if (Object.prototype.hasOwnProperty.call(ansi, "default")) {
    throw new Error("vael:ansi must not have a default export");
}

const styled = bold(red("hello"));
if (stripAnsi(styled) !== "hello") {
    throw new Error(`stripAnsi mismatch: ${styled}`);
}
if (visibleWidth(styled) !== 5 || visibleWidth("日本語") !== 6) {
    throw new Error("visibleWidth mismatch");
}
if (stripAnsi(truncate(red("hello world"), 8, { ellipsis: "..." })) !== "hello...") {
    throw new Error("truncate mismatch");
}
const wrapped = wrap(red("hello world"), 6).split("\n");
if (wrapped.length !== 2 || stripAnsi(wrapped[0]) !== "hello" || stripAnsi(wrapped[1]) !== "world") {
    throw new Error(`wrap mismatch: ${JSON.stringify(wrapped)}`);
}
if (cursorShape(CursorShape.BAR) !== "\x1b[6 q") {
    throw new Error("cursorShape mismatch");
}

const level = detectColorLevel();
if (
    level !== ColorLevel.NONE &&
    level !== ColorLevel.BASIC &&
    level !== ColorLevel.ANSI256 &&
    level !== ColorLevel.TRUECOLOR
) {
    throw new Error(`unexpected detectColorLevel(): ${level}`);
}
if (isColorEnabled() !== (level > 0)) {
    throw new Error("isColorEnabled() disagrees with detectColorLevel()");
}
console.log("ansi-ok");
"#,
    );
    assert_eq!(out, "ansi-ok\n");
}

#[cfg(feature = "vael-fmt")]
#[test]
fn fmt_and_all_subpaths_capture_raw_stdout_and_format_values() {
    let out = run_with_captured_stdout(
        r#"
import * as fmt from "vael:fmt";
import * as fmtBytes from "vael:fmt/bytes";
import * as fmtDuration from "vael:fmt/duration";
import * as fmtInspect from "vael:fmt/inspect";
import * as fmtPrintf from "vael:fmt/printf";
import * as fmtStrip from "vael:fmt/strip-ansi-code";
import { echo, echof, errorf, inspect, print, printf, setNoColor, sprintf, stripAnsiCode } from "vael:fmt";
import { sprintf as subSprintf } from "VAEL:fmt/printf";

const specs = [
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
];
const list = Vael.getBuiltInModulesList();
for (const spec of specs) {
    if (!list.includes(spec)) throw new Error(`missing ${spec}`);
    const reg = Vael.getBuiltInModule(spec);
    if (!reg || !Object.isFrozen(reg)) throw new Error(`${spec} not frozen`);
}

if (
    fmt.sprintf !== fmtPrintf.sprintf ||
    sprintf !== subSprintf ||
    fmt.inspect !== fmtInspect.inspect ||
    fmt.stripAnsiCode !== fmtStrip.stripAnsiCode
) {
    throw new Error("cross-subpath identity mismatch");
}

// printf and print must NOT append a newline; echo and echof MUST append '\n'.
printf("p1:%s", "a");
print("|p2:", 2, "|");
echo();
echo("e1", 3, true);
echof("ef:%04x|utf8:%s", 0x2a, "日本語");

if (sprintf("%[2]s-%[1]d", 7, "hi") !== "hi-7") {
    throw new Error("positional sprintf failed");
}
const err = errorf("boom %d", 9);
if (!(err instanceof Error) || err.message !== "boom 9") {
    throw new Error("errorf failed");
}

setNoColor(true);
try {
    const plain = fmtPrintf.sprintf("%I", { a: 1 });
    if (plain !== "{ a: 1 }" || plain.includes("\x1b[")) {
        throw new Error(`setNoColor did not propagate across subpaths: ${plain}`);
    }
} finally {
    setNoColor(false);
}

if (inspect({ b: 1, a: 2 }, { sorted: true }) !== "{ a: 2, b: 1 }") {
    throw new Error("inspect sorted failed");
}
if (stripAnsiCode("\x1b[31mred\x1b[0m") !== "red") {
    throw new Error("stripAnsiCode failed");
}
if (fmtBytes.format(1024, { binary: true }) !== "1 kiB") {
    throw new Error("fmt/bytes failed");
}
if (fmtDuration.format(90_061_001, { ignoreZero: true }) !== "1d 1h 1m 1s 1ms") {
    throw new Error("fmt/duration failed");
}
"#,
    );
    assert_eq!(out, "p1:a|p2:2|\ne1 3 true\nef:002a|utf8:日本語\n");
}

#[cfg(not(feature = "vael-ansi"))]
#[test]
fn ansi_opted_out_is_unavailable() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "no_ansi.js",
            r#"
if (Vael.getBuiltInModulesList().includes("vael:ansi")) {
    throw new Error("vael:ansi must not be listed");
}
if (Vael.getBuiltInModule("vael:ansi") !== undefined) {
    throw new Error("vael:ansi registry must be undefined");
}
let failed = false;
try {
    await import("vael:ansi");
} catch {
    failed = true;
}
if (!failed) throw new Error("vael:ansi import should fail when disabled");
"#,
        )
        .expect("vael:ansi absent when disabled");
}

#[cfg(not(feature = "vael-fmt"))]
#[test]
fn fmt_opted_out_is_unavailable() {
    let mut runtime = Runtime::new().expect("runtime");
    runtime
        .run_source(
            "no_fmt.js",
            r#"
const specs = [
    "vael:fmt",
    "vael:fmt/bytes",
    "vael:fmt/duration",
    "vael:fmt/inspect",
    "vael:fmt/printf",
    "vael:fmt/strip-ansi-code",
];
for (const spec of specs) {
    if (Vael.getBuiltInModulesList().includes(spec)) {
        throw new Error(`${spec} must not be listed`);
    }
    if (Vael.getBuiltInModule(spec) !== undefined) {
        throw new Error(`${spec} registry must be undefined`);
    }
    let failed = false;
    try {
        await import(spec);
    } catch {
        failed = true;
    }
    if (!failed) throw new Error(`${spec} import should fail when disabled`);
}
"#,
        )
        .expect("vael:fmt* absent when disabled");
}
