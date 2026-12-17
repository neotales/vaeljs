#![no_main]

use std::cell::RefCell;

use libfuzzer_sys::fuzz_target;
use vaeljs_builtins::{ansi, fmt};
use vaeljs_lite_core::{HostValue, LoadedModule, Runtime};

const PRODUCTION_HELPER: &str = r#"
import * as ansi from "vael:ansi";
import * as fmt from "vael:fmt";

function assert(condition, message) {
    if (!condition) throw new Error(message);
}

export function exercise(input) {
    try {
        try {
            const direct = fmt.sprintf(input, 42, "abc", 123n, { a: 1 }, [1, 2]);
            assert(typeof direct === "string", "direct sprintf type");
            assert(direct.length <= 4 * 1024 * 1024, "direct sprintf length");
        } catch (error) {
            if (error instanceof RangeError || error instanceof TypeError) {
                // Expected bounded-output and type-validation failures.
            } else if (
                error instanceof Error &&
                typeof error.message === "string" &&
                error.message.startsWith("Cannot handle less than '<' flag")
            ) {
                // The scalar first argument makes a generated `%<` format
                // deliberately fail its array requirement.
            } else {
                throw error;
            }
        }
        const stripped = ansi.stripAnsi(input);
        const fmtStripped = fmt.stripAnsiCode(input);
        assert(stripped === fmtStripped, "stripAnsi and stripAnsiCode diverged");
        assert(ansi.stripAnsi(stripped) === stripped, "stripAnsi is not idempotent");
        const width = ansi.visibleWidth(input);
        assert(Number.isInteger(width) && width >= 0, "visibleWidth invalid");
        const truncated = ansi.truncate(input, 12, { ellipsis: "..." });
        assert(typeof truncated === "string", "truncate type");
        const wrapped = ansi.wrap(input, 7);
        assert(typeof wrapped === "string", "wrap type");
        const link = ansi.hyperlink("label", input);
        assert(typeof link === "string", "hyperlink type");
        const formatted = fmt.sprintf("%s|%j|%.20s|%<.2f", input, { data: input }, input, [1.5]);
        assert(typeof formatted === "string", "sprintf type");
        const bytes = fmt.formatBytes((input.length + 1) * 1.5);
        assert(typeof bytes === "string", "formatBytes type");
        const duration = fmt.formatDuration(input.length * 1000 + 1);
        assert(typeof duration === "string", "formatDuration type");
        const inspected = fmt.inspect({ input, list: [input, 1, true] }, { colors: false });
        assert(typeof inspected === "string", "inspect type");
    } catch (error) {
        if (error instanceof RangeError) return "range-error";
        throw error;
    }
    return "ok";
}
"#;

thread_local! {
    static PRODUCTION_SESSION: RefCell<Option<(Runtime, LoadedModule)>> =
        const { RefCell::new(None) };
}

fn exercise_production(input: &str) {
    PRODUCTION_SESSION.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let mut runtime = Runtime::new().expect("create Lite runtime for fuzz parser target");
            let loaded = runtime
                .load_source("fuzz_fmt_ansi_parsers.js", PRODUCTION_HELPER)
                .expect("load production vael:ansi/vael:fmt helper");
            *slot = Some((runtime, loaded));
        }
        let (runtime, loaded) = slot.as_mut().expect("production session exists");
        match runtime.call_export(
            loaded,
            "exercise",
            vec![HostValue::String(input.to_owned())],
        ) {
            Ok(HostValue::String(result)) if result == "ok" || result == "range-error" => {}
            Ok(other) => panic!("unexpected production fuzz result: {other:?}"),
            Err(error) => panic!("production vael:ansi/vael:fmt call failed: {error:?}"),
        }
    });
}

fn preserved_c0(code: u8) -> bool {
    matches!(code, 0x08 | 0x09 | 0x0A | 0x0D | 0x7F)
}

fn scan_osc(bytes: &[u8], mut index: usize) -> usize {
    let start = index;
    while index < bytes.len() {
        match bytes[index] {
            0x07 | 0x9C | 0x18 | 0x1A => return index + 1 - start,
            0x1B => {
                if index + 1 < bytes.len() && bytes[index + 1] == b'\\' {
                    return index + 2 - start;
                }
                return index - start;
            }
            _ => index += 1,
        }
    }
    0
}

fn scan_csi(bytes: &[u8]) -> usize {
    let mut index = 1;
    while index < bytes.len() {
        match bytes[index] {
            0x18 | 0x1A => return index + 1,
            0x1B => return index,
            0x00..=0x1F | 0x7F => index += 1,
            0x30..=0x3F => index += 1,
            _ => break,
        }
    }
    while index < bytes.len() {
        match bytes[index] {
            0x18 | 0x1A => return index + 1,
            0x1B => return index,
            0x00..=0x1F | 0x7F => index += 1,
            0x20..=0x2F => index += 1,
            _ => break,
        }
    }
    if index < bytes.len() && (0x40..=0x7E).contains(&bytes[index]) {
        index + 1
    } else {
        0
    }
}

fn model_strip(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let code = bytes[index];
        if code == 0x1B || (0x80..=0x9F).contains(&code) {
            let length = if code == 0x9B {
                scan_csi(&bytes[index..])
            } else if code == 0x9D {
                scan_osc(bytes, index + 1)
            } else if code == 0x1B && index + 1 < bytes.len() {
                match bytes[index + 1] {
                    b'[' => scan_csi(&bytes[index + 1..]),
                    b']' => scan_osc(bytes, index + 2),
                    b'P' | b'X' | b'^' | b'_' => scan_osc(bytes, index + 2),
                    next if (0x30..=0x7E).contains(&next) => 2,
                    _ => 1,
                }
            } else {
                0
            };
            index += if length == 0 { 1 } else { length };
            continue;
        }
        if code < 0x20 && !preserved_c0(code) {
            index += 1;
            continue;
        }
        out.push(code);
        index += 1;
    }
    out
}

fn parse_printf(format: &[u8]) {
    let mut index = 0;
    while index < format.len() {
        if format[index] != b'%' {
            index += 1;
            continue;
        }
        index += 1;
        if index < format.len() && format[index] == b'%' {
            index += 1;
            continue;
        }
        let mut width: u32 = 0;
        while index < format.len() {
            match format[index] {
                b'*' | b'.' | b'+' | b'-' | b'#' | b' ' | b'<' | b'[' | b']' => index += 1,
                b'0'..=b'9' => {
                    width = width.saturating_mul(10).saturating_add(u32::from(format[index] - b'0'));
                    width = width.min(100_001);
                    index += 1;
                }
                b's' | b'd' | b'x' | b'X' | b'f' | b'e' | b'E' | b'g' | b'G' | b'j' | b'I'
                | b'i' | b'v' | b'c' | b't' | b'b' | b'o' | b'T' => {
                    let _ = width;
                    index += 1;
                    break;
                }
                _ => break,
            }
        }
    }
}

fn model_duration_nanos(value: f64) -> (u64, u64) {
    let millis = value.abs().min(1e12);
    let nanos = (millis * 1_000_000.0) as u64;
    (nanos / 1_000_000_000, nanos % 1_000_000_000)
}

fuzz_target!(|data: &[u8]| {
    assert!(!fmt::EXPORTS.is_empty());
    assert!(!ansi::EXPORTS.is_empty());
    assert!(fmt::EXPORTS.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(ansi::EXPORTS.windows(2).all(|pair| pair[0] < pair[1]));

    let production_input = String::from_utf8_lossy(data);
    exercise_production(&production_input);

    let stripped = model_strip(data);
    let stripped_again = model_strip(&stripped);
    assert_eq!(stripped, stripped_again);
    assert!(stripped.iter().all(|&b| {
        b != 0x1B && !(0x80..=0x9F).contains(&b) && (b >= 0x20 || preserved_c0(b))
    }));

    parse_printf(data);

    if data.len() >= 8 {
        let value = f64::from_le_bytes([
            data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
        ]);
        if value.is_finite() {
            let (seconds, nanos) = model_duration_nanos(value);
            assert!(nanos < 1_000_000_000);
            assert!(seconds <= 1_000_000_000);
        }
    }
});
