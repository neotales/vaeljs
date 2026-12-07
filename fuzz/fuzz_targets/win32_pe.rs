#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_std::win32::pe::parse_pe_version;

fuzz_target!(|data: &[u8]| {
    let _ = parse_pe_version(data);
});
