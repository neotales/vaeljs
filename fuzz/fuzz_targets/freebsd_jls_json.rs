#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_std::freebsd::jails::{MAX_JAIL_FIELDS, MAX_JLS_JSON_BYTES, parse_jls_json};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    // The parser must be linear-time (FREEBSD-01) with O(1) object
    // index lookups: libfuzzer's own per-input timeout catches
    // quadratic regressions. Per-jail field counts are bounded by
    // `MAX_JAIL_FIELDS` in the parser itself.
    if let Ok(jails) = parse_jls_json(text) {
        for jail in &jails {
            assert!(jail.raw.len() <= MAX_JAIL_FIELDS);
        }
    }
    assert!(text.len() <= MAX_JLS_JSON_BYTES || parse_jls_json(text).is_err());
});
