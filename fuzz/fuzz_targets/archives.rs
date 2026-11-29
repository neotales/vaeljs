#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_archive_core::{ArchiveFormat, ArchiveLimits, detect_format_from_bytes, unpack_bytes};

fuzz_target!(|data: &[u8]| {
    let _ = detect_format_from_bytes(data);
    let limits = ArchiveLimits {
        max_entries: 64,
        max_file_bytes: 256 * 1024,
        max_total_bytes: 512 * 1024,
        max_compression_ratio: 25,
        max_path_len: 512,
        max_depth: 32,
        allow_duplicate_entries: false,
    };

    for fmt in [
        None,
        Some(ArchiveFormat::Tar),
        Some(ArchiveFormat::TarGz),
        Some(ArchiveFormat::TarZst),
        Some(ArchiveFormat::Zip),
    ] {
        if let Ok(entries) = unpack_bytes(data, fmt, &limits) {
            assert!(entries.len() <= limits.max_entries);
            for entry in entries {
                assert!(!entry.path.starts_with('/'));
                assert!(!entry.path.contains('\0'));
                assert!(entry.path.split('/').all(|seg| seg != ".."));
            }
        }
    }
});
