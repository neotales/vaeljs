#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_manifest::{Manifest, jsonc, normalize_specifier};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    if let Ok(parsed) = jsonc::parse(text)
        && let Ok(serialized) = serde_json::to_string(&parsed)
    {
        let reparsed = jsonc::parse(&serialized).expect("serialized JSONC must reparse");
        assert_eq!(parsed, reparsed);
    }

    let _ = Manifest::parse(text);
    let _ = normalize_specifier(text);
});
