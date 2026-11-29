#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_npm::NpmrcConfig;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    if let Ok(cfg) = NpmrcConfig::parse_project(text) {
        assert_eq!(cfg.default_registry().scheme(), "https");
    }

    if let Ok(cfg) = NpmrcConfig::parse(text, &|name| {
        if name == "NPM_TOKEN" {
            Some("fuzz_token".to_owned())
        } else {
            None
        }
    }) {
        assert_eq!(cfg.default_registry().scheme(), "https");
    }
});
