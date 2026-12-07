#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_std::darwin::plist::{
    parse_binary_plist, parse_plist, parse_xml_plist, to_binary, to_xml,
};

fuzz_target!(|data: &[u8]| {
    if let Ok(val) = parse_plist(data) {
        let _ = to_xml(&val);
        let _ = to_binary(&val);
    }
    let _ = parse_binary_plist(data);
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = parse_xml_plist(text);
    }
});
