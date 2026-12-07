#![no_main]

use std::path::Path;

use libfuzzer_sys::fuzz_target;
use vaeljs_std::linux::mounts::{
    MAX_MOUNT_ENTRIES, find_mount_in, parse_mountinfo, unescape_mountinfo_field,
};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let _ = unescape_mountinfo_field(text);
    if let Ok(entries) = parse_mountinfo(text) {
        assert!(entries.len() <= MAX_MOUNT_ENTRIES);
        let _ = find_mount_in(&entries, Path::new("/var/log/test"));
    }
});
