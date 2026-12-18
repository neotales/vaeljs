use std::fs;
use std::io::Write;
use std::path::Path;

use flate2::write::{DeflateEncoder, GzEncoder};
use flate2::{Compression, Crc};
use tempfile::tempdir;
use vaeljs_std::archive::{
    ArchiveEntryKind, ArchiveErrorCode, ArchiveFormat, ArchiveLimits, CreateOptions, CreateSource,
    ExtractOptions, PackEntry, create_file, detect_format_from_bytes, detect_format_from_path,
    extract_file, list_file, pack_bytes, read_entry_file, unpack_bytes,
};

const ALL_FORMATS: [ArchiveFormat; 4] = [
    ArchiveFormat::Tar,
    ArchiveFormat::TarGz,
    ArchiveFormat::TarZst,
    ArchiveFormat::Zip,
];

fn build_raw_tar_entry(
    name: &[u8],
    typeflag: u8,
    payload: &[u8],
    declared_size: Option<u64>,
) -> Vec<u8> {
    let mut header = [0u8; 512];
    let n = name.len().min(100);
    header[0..n].copy_from_slice(&name[..n]);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size = declared_size.unwrap_or(payload.len() as u64);
    let size_str = format!("{size:011o}\0");
    header[124..136].copy_from_slice(size_str.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].fill(b' ');
    header[156] = typeflag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");

    let csum: u64 = header.iter().map(|&b| u64::from(b)).sum();
    let csum_str = format!("{csum:06o}\0 ");
    header[148..156].copy_from_slice(csum_str.as_bytes());

    let mut out = header.to_vec();
    out.extend_from_slice(payload);
    let pad = (512 - (payload.len() % 512)) % 512;
    out.resize(out.len() + pad, 0);
    out.resize(out.len() + 1024, 0);
    out
}

fn wrap_tar_for_format(raw_tar: &[u8], format: ArchiveFormat) -> Vec<u8> {
    match format {
        ArchiveFormat::Tar => raw_tar.to_vec(),
        ArchiveFormat::TarGz => {
            let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
            gz.write_all(raw_tar).unwrap();
            gz.finish().unwrap()
        }
        ArchiveFormat::TarZst => {
            let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
            enc.write_all(raw_tar).unwrap();
            enc.finish().unwrap()
        }
        ArchiveFormat::Zip => unreachable!("use build_raw_zip_entry for Zip"),
    }
}

fn build_raw_zip_entries(entries: &[(&[u8], &[u8], u16, u32)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd_records = Vec::new();

    for &(name, payload, method, external_attrs) in entries {
        let local_offset = out.len() as u32;
        let mut crc = Crc::new();
        crc.update(payload);
        let crc32 = crc.sum();

        let comp_payload = match method {
            0 => payload.to_vec(),
            8 => {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
                enc.write_all(payload).unwrap();
                enc.finish().unwrap()
            }
            _ => panic!("unsupported test method"),
        };

        let mut lfh = [0u8; 30];
        lfh[0..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
        lfh[4..6].copy_from_slice(&20u16.to_le_bytes());
        lfh[6..8].copy_from_slice(&0x0800u16.to_le_bytes());
        lfh[8..10].copy_from_slice(&method.to_le_bytes());
        lfh[14..18].copy_from_slice(&crc32.to_le_bytes());
        lfh[18..22].copy_from_slice(&(comp_payload.len() as u32).to_le_bytes());
        lfh[22..26].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        lfh[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&lfh);
        out.extend_from_slice(name);
        out.extend_from_slice(&comp_payload);

        let mut cd = [0u8; 46];
        cd[0..4].copy_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd[4..6].copy_from_slice(&((3u16 << 8) | 20u16).to_le_bytes());
        cd[6..8].copy_from_slice(&20u16.to_le_bytes());
        cd[8..10].copy_from_slice(&0x0800u16.to_le_bytes());
        cd[10..12].copy_from_slice(&method.to_le_bytes());
        cd[16..20].copy_from_slice(&crc32.to_le_bytes());
        cd[20..24].copy_from_slice(&(comp_payload.len() as u32).to_le_bytes());
        cd[24..28].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        cd[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
        cd[38..42].copy_from_slice(&external_attrs.to_le_bytes());
        cd[42..46].copy_from_slice(&local_offset.to_le_bytes());
        cd_records.extend_from_slice(&cd);
        cd_records.extend_from_slice(name);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd_records.len() as u32;
    out.extend_from_slice(&cd_records);

    let count = entries.len() as u16;
    let mut eocd = [0u8; 22];
    eocd[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
    eocd[8..10].copy_from_slice(&count.to_le_bytes());
    eocd[10..12].copy_from_slice(&count.to_le_bytes());
    eocd[12..16].copy_from_slice(&cd_size.to_le_bytes());
    eocd[16..20].copy_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&eocd);
    out
}

fn build_malicious_archive(name: &[u8], format: ArchiveFormat) -> Vec<u8> {
    match format {
        ArchiveFormat::Zip => build_raw_zip_entries(&[(name, b"evil", 0, 0o100644 << 16)]),
        _ => wrap_tar_for_format(&build_raw_tar_entry(name, b'0', b"evil", None), format),
    }
}

#[test]
fn format_parsing_and_detection() {
    assert_eq!(ArchiveFormat::parse("tar").unwrap(), ArchiveFormat::Tar);
    assert_eq!(
        ArchiveFormat::parse("TAR.GZ").unwrap(),
        ArchiveFormat::TarGz
    );
    assert_eq!(ArchiveFormat::parse(" tgz ").unwrap(), ArchiveFormat::TarGz);
    assert_eq!(
        ArchiveFormat::parse("tar.zst").unwrap(),
        ArchiveFormat::TarZst
    );
    assert_eq!(ArchiveFormat::parse("tzst").unwrap(), ArchiveFormat::TarZst);
    assert_eq!(ArchiveFormat::parse("zip").unwrap(), ArchiveFormat::Zip);
    assert_eq!(
        ArchiveFormat::parse("rar").unwrap_err().code(),
        ArchiveErrorCode::InvalidFormat
    );

    assert_eq!(
        detect_format_from_bytes(&[0x1f, 0x8b, 0x08]),
        Some(ArchiveFormat::TarGz)
    );
    assert_eq!(
        detect_format_from_bytes(&[0x28, 0xb5, 0x2f, 0xfd]),
        Some(ArchiveFormat::TarZst)
    );
    assert_eq!(
        detect_format_from_bytes(&[0x50, 0x4b, 0x03, 0x04]),
        Some(ArchiveFormat::Zip)
    );
    assert_eq!(
        detect_format_from_bytes(&[0x50, 0x4b, 0x05, 0x06]),
        Some(ArchiveFormat::Zip)
    );
    let mut ustar = [0u8; 265];
    ustar[257..262].copy_from_slice(b"ustar");
    assert_eq!(detect_format_from_bytes(&ustar), Some(ArchiveFormat::Tar));
    assert_eq!(detect_format_from_bytes(b"plain text"), None);

    assert_eq!(
        detect_format_from_path(Path::new("/tmp/a.tar.gz")),
        Some(ArchiveFormat::TarGz)
    );
    assert_eq!(
        detect_format_from_path(Path::new("BUNDLE.TGZ")),
        Some(ArchiveFormat::TarGz)
    );
    assert_eq!(
        detect_format_from_path(Path::new("a.tar.zst")),
        Some(ArchiveFormat::TarZst)
    );
    assert_eq!(
        detect_format_from_path(Path::new("a.tzst")),
        Some(ArchiveFormat::TarZst)
    );
    assert_eq!(
        detect_format_from_path(Path::new("a.tar")),
        Some(ArchiveFormat::Tar)
    );
    assert_eq!(
        detect_format_from_path(Path::new("a.zip")),
        Some(ArchiveFormat::Zip)
    );
    assert_eq!(detect_format_from_path(Path::new("a.json")), None);
}

#[test]
fn round_trip_pack_unpack_all_formats_including_long_paths_empty_and_binary() {
    let long_component = "segment_".repeat(16); // 128 chars (>100 USTAR limit)
    let long_path = format!("pkg/deep/nested/{long_component}.bin");
    let binary_data: Vec<u8> = (0u8..=255).cycle().take(4096).collect();

    let entries = vec![
        PackEntry::dir("pkg"),
        PackEntry::dir("pkg/deep/nested"),
        PackEntry::file("pkg/empty.txt", Vec::new()),
        PackEntry::file("pkg/hello.txt", b"hello vael:archive\n".to_vec()),
        PackEntry::file(long_path.clone(), binary_data.clone()),
    ];

    for fmt in ALL_FORMATS {
        let packed = pack_bytes(&entries, fmt, None).unwrap();
        assert_eq!(
            detect_format_from_bytes(&packed),
            Some(fmt),
            "magic detection failed for {fmt}"
        );

        let unpacked = unpack_bytes(&packed, None, &ArchiveLimits::default()).unwrap();
        assert_eq!(
            unpacked.len(),
            entries.len(),
            "entry count mismatch for {fmt}"
        );
        assert_eq!(unpacked[0].path, "pkg");
        assert_eq!(unpacked[0].kind, ArchiveEntryKind::Directory);
        assert_eq!(unpacked[1].path, "pkg/deep/nested");
        assert_eq!(unpacked[1].kind, ArchiveEntryKind::Directory);
        assert_eq!(unpacked[2].path, "pkg/empty.txt");
        assert!(unpacked[2].data.is_empty());
        assert_eq!(unpacked[3].path, "pkg/hello.txt");
        assert_eq!(unpacked[3].data, b"hello vael:archive\n");
        assert_eq!(unpacked[4].path, long_path);
        assert_eq!(unpacked[4].data, binary_data);
    }
}

#[test]
fn round_trip_file_ops_list_read_extract_create_and_strip_components() {
    let tmp = tempdir().unwrap();
    let src_dir = tmp.path().join("src_pkg");
    fs::create_dir_all(src_dir.join("sub")).unwrap();
    fs::write(src_dir.join("empty.dat"), b"").unwrap();
    fs::write(src_dir.join("sub/data.bin"), b"\x00\x01\xfe\xffvael").unwrap();
    let long_name = format!("{}.txt", "x".repeat(125));
    fs::write(src_dir.join(&long_name), b"pax-or-zip-long-path").unwrap();

    for (idx, fmt) in ALL_FORMATS.iter().enumerate() {
        let ext = match fmt {
            ArchiveFormat::Tar => "tar",
            ArchiveFormat::TarGz => "tar.gz",
            ArchiveFormat::TarZst => "tar.zst",
            ArchiveFormat::Zip => "zip",
        };
        let archive_path = tmp.path().join(format!("bundle_{idx}.{ext}"));
        let create_res = create_file(
            &archive_path,
            &[CreateSource::new(&src_dir)],
            &CreateOptions::default(),
        )
        .unwrap();
        assert_eq!(create_res.format, *fmt);
        assert_eq!(create_res.files_written, 3);
        assert_eq!(create_res.dirs_created, 2);

        // overwrite=false must refuse clobbering existing archive file
        let dup_create = create_file(
            &archive_path,
            &[CreateSource::new(&src_dir)],
            &CreateOptions::default(),
        )
        .unwrap_err();
        assert_eq!(dup_create.code(), ArchiveErrorCode::AlreadyExists);

        let listed = list_file(&archive_path, None, &ArchiveLimits::default()).unwrap();
        assert_eq!(listed.len(), 5);

        let read_back = read_entry_file(
            &archive_path,
            "src_pkg/sub/data.bin",
            None,
            &ArchiveLimits::default(),
        )
        .unwrap();
        assert_eq!(read_back, b"\x00\x01\xfe\xffvael");

        let read_long = read_entry_file(
            &archive_path,
            &format!("src_pkg/{long_name}"),
            None,
            &ArchiveLimits::default(),
        )
        .unwrap();
        assert_eq!(read_long, b"pax-or-zip-long-path");

        let missing = read_entry_file(
            &archive_path,
            "src_pkg/nope.txt",
            None,
            &ArchiveLimits::default(),
        )
        .unwrap_err();
        assert_eq!(missing.code(), ArchiveErrorCode::EntryNotFound);

        // Extract with strip_components = 1
        let extract_dir = tmp.path().join(format!("out_{idx}"));
        let extract_res = extract_file(
            &archive_path,
            &extract_dir,
            &ExtractOptions {
                strip_components: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(extract_res.format, *fmt);
        assert_eq!(extract_res.files_extracted, 3);
        assert_eq!(fs::read(extract_dir.join("empty.dat")).unwrap(), b"");
        assert_eq!(
            fs::read(extract_dir.join("sub/data.bin")).unwrap(),
            b"\x00\x01\xfe\xffvael"
        );
        assert_eq!(
            fs::read(extract_dir.join(&long_name)).unwrap(),
            b"pax-or-zip-long-path"
        );

        // Re-extract with overwrite=false must fail with AlreadyExists
        let conflict = extract_file(
            &archive_path,
            &extract_dir,
            &ExtractOptions {
                strip_components: 1,
                overwrite: false,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(conflict.code(), ArchiveErrorCode::AlreadyExists);

        // Re-extract with overwrite=true succeeds
        let ok_overwrite = extract_file(
            &archive_path,
            &extract_dir,
            &ExtractOptions {
                strip_components: 1,
                overwrite: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ok_overwrite.files_extracted, 3);
    }
}

#[test]
fn adversarial_unsafe_paths_rejected_in_every_format() {
    let evil_paths: &[&[u8]] = &[
        b"../escape",
        b"/etc/passwd",
        b"C:\\evil",
        b"C:/evil",
        b"a/../../escape",
        b"evil\0.txt",
        b"dir\\file.txt",
        b"CON",
        b"sub/nul.txt",
        b"COM1",
    ];

    let tmp = tempdir().unwrap();
    for fmt in ALL_FORMATS {
        for (i, evil) in evil_paths.iter().enumerate() {
            let bytes = build_malicious_archive(evil, fmt);
            let err = unpack_bytes(&bytes, Some(fmt), &ArchiveLimits::default()).unwrap_err();
            assert_eq!(
                err.code(),
                ArchiveErrorCode::UnsafePath,
                "expected UnsafePath for {:?} in {fmt}",
                String::from_utf8_lossy(evil)
            );

            let archive_file = tmp.path().join(format!("evil_{i}_{fmt}.bin"));
            fs::write(&archive_file, &bytes).unwrap();
            let dest = tmp.path().join(format!("dest_{i}_{fmt}"));
            let ext_err = extract_file(
                &archive_file,
                &dest,
                &ExtractOptions {
                    format: Some(fmt),
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert_eq!(ext_err.code(), ArchiveErrorCode::UnsafePath);
        }
    }
}

#[test]
fn adversarial_special_tar_entries_and_zip_symlink_rejected() {
    let special_tar_types = *b"12346";
    for fmt in [
        ArchiveFormat::Tar,
        ArchiveFormat::TarGz,
        ArchiveFormat::TarZst,
    ] {
        for typeflag in special_tar_types {
            let raw = build_raw_tar_entry(b"evil_entry", typeflag, b"", None);
            let bytes = wrap_tar_for_format(&raw, fmt);
            let err = unpack_bytes(&bytes, Some(fmt), &ArchiveLimits::default()).unwrap_err();
            assert_eq!(
                err.code(),
                ArchiveErrorCode::UnsupportedEntryType,
                "tar type `{}` not rejected in {fmt}",
                typeflag as char
            );
        }
    }

    // ZIP Unix symlink external attributes (0o120000 << 16)
    let zip_symlink = build_raw_zip_entries(&[(b"link", b"/etc/passwd", 0, 0o120777 << 16)]);
    let err = unpack_bytes(
        &zip_symlink,
        Some(ArchiveFormat::Zip),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::UnsupportedEntryType);
}

#[test]
fn adversarial_duplicate_entries_rejected_and_opt_in_allowed() {
    for fmt in ALL_FORMATS {
        let bytes = match fmt {
            ArchiveFormat::Zip => build_raw_zip_entries(&[
                (b"dup.txt", b"first", 0, 0o100644 << 16),
                (b"dup.txt", b"second", 0, 0o100644 << 16),
            ]),
            _ => {
                let mut e1 = build_raw_tar_entry(b"dup.txt", b'0', b"first", None);
                e1.truncate(e1.len() - 1024);
                let e2 = build_raw_tar_entry(b"dup.txt", b'0', b"second", None);
                e1.extend_from_slice(&e2);
                wrap_tar_for_format(&e1, fmt)
            }
        };

        let err = unpack_bytes(&bytes, Some(fmt), &ArchiveLimits::default()).unwrap_err();
        assert_eq!(err.code(), ArchiveErrorCode::DuplicateEntry);

        let allowed = ArchiveLimits {
            allow_duplicate_entries: true,
            ..Default::default()
        };
        let unpacked = unpack_bytes(&bytes, Some(fmt), &allowed).unwrap();
        assert_eq!(unpacked.len(), 2);
    }
}

#[cfg(unix)]
#[test]
fn adversarial_preplanted_symlink_inside_dest_dir_refused() {
    use std::os::unix::fs::symlink;

    let tmp = tempdir().unwrap();
    let outside = tmp.path().join("outside_secret.txt");
    fs::write(&outside, b"ORIGINAL_SECRET").unwrap();

    for (idx, fmt) in ALL_FORMATS.iter().enumerate() {
        // 1. Pre-planted intermediate directory symlink
        let dest_dir_link = tmp.path().join(format!("dest_dir_{idx}"));
        let escape_target = tmp.path().join(format!("escape_target_{idx}"));
        fs::create_dir_all(&dest_dir_link).unwrap();
        fs::create_dir_all(&escape_target).unwrap();
        symlink(&escape_target, dest_dir_link.join("sub")).unwrap();

        let archive_bytes = pack_bytes(
            &[PackEntry::file("sub/pwned.txt", b"pwn".to_vec())],
            *fmt,
            None,
        )
        .unwrap();
        let archive_path = tmp.path().join(format!("dir_sym_{idx}.bin"));
        fs::write(&archive_path, &archive_bytes).unwrap();

        let err = extract_file(
            &archive_path,
            &dest_dir_link,
            &ExtractOptions {
                format: Some(*fmt),
                overwrite: true,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code(), ArchiveErrorCode::UnsafePath);
        assert!(!escape_target.join("pwned.txt").exists());

        // 2. Pre-planted file symlink at extraction target
        let dest_file_link = tmp.path().join(format!("dest_file_{idx}"));
        fs::create_dir_all(&dest_file_link).unwrap();
        symlink(&outside, dest_file_link.join("target.txt")).unwrap();

        let archive_file_bytes = pack_bytes(
            &[PackEntry::file("target.txt", b"OVERWRITTEN".to_vec())],
            *fmt,
            None,
        )
        .unwrap();
        let archive_file_path = tmp.path().join(format!("file_sym_{idx}.bin"));
        fs::write(&archive_file_path, &archive_file_bytes).unwrap();

        let err2 = extract_file(
            &archive_file_path,
            &dest_file_link,
            &ExtractOptions {
                format: Some(*fmt),
                overwrite: true,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err2.code(), ArchiveErrorCode::UnsafePath);
        assert_eq!(fs::read(&outside).unwrap(), b"ORIGINAL_SECRET");
    }
}

#[cfg(unix)]
#[test]
fn create_file_skips_symlinks_by_default() {
    use std::os::unix::fs::symlink;

    let tmp = tempdir().unwrap();
    let secret = tmp.path().join("host_secret.txt");
    fs::write(&secret, b"TOP_SECRET").unwrap();

    let src = tmp.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("ok.txt"), b"safe").unwrap();
    symlink(&secret, src.join("leak.txt")).unwrap();

    let archive = tmp.path().join("out.tar.zst");
    let res = create_file(
        &archive,
        &[CreateSource::new(&src)],
        &CreateOptions::default(),
    )
    .unwrap();
    assert_eq!(res.files_written, 1);

    let listed = list_file(&archive, None, &ArchiveLimits::default()).unwrap();
    assert!(!listed.iter().any(|e| e.path.ends_with("leak.txt")));

    // Direct symlink source is rejected when follow_symlinks == false
    let direct_err = create_file(
        &tmp.path().join("direct.tar"),
        &[CreateSource::new(src.join("leak.txt"))],
        &CreateOptions::default(),
    )
    .unwrap_err();
    assert_eq!(direct_err.code(), ArchiveErrorCode::UnsafePath);
}

#[test]
fn adversarial_truncated_huge_header_does_not_oom() {
    // TAR header declaring 50 MiB file in a 512-byte truncated archive
    let mut huge_tar = build_raw_tar_entry(b"huge.bin", b'0', b"", Some(50 * 1024 * 1024));
    huge_tar.truncate(512);
    let err = unpack_bytes(
        &huge_tar,
        Some(ArchiveFormat::Tar),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::InvalidArchive);

    // ZIP header declaring 50 MiB Stored file in a truncated archive
    let mut huge_zip = build_raw_zip_entries(&[(b"huge.bin", b"short", 0, 0o100644 << 16)]);
    // Patch CD uncompressed_size & compressed_size to 50 MiB while keeping archive tiny
    let total_len = huge_zip.len();
    let cd_start = total_len - (22 + 46 + 8);
    let huge_u32 = (50u32 * 1024 * 1024).to_le_bytes();
    huge_zip[cd_start + 20..cd_start + 24].copy_from_slice(&huge_u32);
    huge_zip[cd_start + 24..cd_start + 28].copy_from_slice(&huge_u32);
    let zip_err = unpack_bytes(
        &huge_zip,
        Some(ArchiveFormat::Zip),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(zip_err.code(), ArchiveErrorCode::InvalidArchive);
}

#[test]
fn adversarial_limits_enforced() {
    let entries = vec![
        PackEntry::file("a.txt", vec![1u8; 100]),
        PackEntry::file("b.txt", vec![2u8; 100]),
        PackEntry::file("c.txt", vec![3u8; 100]),
    ];

    for fmt in ALL_FORMATS {
        let bytes = pack_bytes(&entries, fmt, None).unwrap();

        let err_entries = unpack_bytes(
            &bytes,
            Some(fmt),
            &ArchiveLimits {
                max_entries: 2,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err_entries.code(), ArchiveErrorCode::LimitExceeded);

        let err_file = unpack_bytes(
            &bytes,
            Some(fmt),
            &ArchiveLimits {
                max_file_bytes: 50,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err_file.code(), ArchiveErrorCode::LimitExceeded);

        let err_total = unpack_bytes(
            &bytes,
            Some(fmt),
            &ArchiveLimits {
                max_total_bytes: 250,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err_total.code(), ArchiveErrorCode::LimitExceeded);
    }
}

#[test]
fn adversarial_compression_bombs_rejected_without_small_file_false_positive() {
    // 1. Small compressible file (< 1 MiB floor): 256 KiB of zeros must succeed!
    let small_zeros = vec![0u8; 256 * 1024];
    for fmt in [
        ArchiveFormat::TarGz,
        ArchiveFormat::TarZst,
        ArchiveFormat::Zip,
    ] {
        let ok_bytes = pack_bytes(
            &[PackEntry::file("small_zeros.bin", small_zeros.clone())],
            fmt,
            Some(9),
        )
        .unwrap();
        let unpacked = unpack_bytes(&ok_bytes, Some(fmt), &ArchiveLimits::default()).unwrap();
        assert_eq!(unpacked.len(), 1);
        assert_eq!(unpacked[0].data.len(), small_zeros.len());
    }

    // 2. Real high-ratio bomb (>2 MiB zeros, >100x compression ratio) must fail with ZipBombDetected
    let bomb_zeros = vec![0u8; 3 * 1024 * 1024];
    let tmp = tempdir().unwrap();

    for fmt in [
        ArchiveFormat::TarGz,
        ArchiveFormat::TarZst,
        ArchiveFormat::Zip,
    ] {
        let bomb_bytes = pack_bytes(
            &[PackEntry::file("bomb.bin", bomb_zeros.clone())],
            fmt,
            Some(9),
        )
        .unwrap();
        assert!(
            bomb_bytes.len() < 30_000,
            "expected high compression ratio for {fmt}, got {} bytes",
            bomb_bytes.len()
        );

        // ARCHIVE-14: the default ratio (10_000x over the floor) accepts this
        // module's own output; an explicit tight ratio still catches bombs.
        let bomb_limits = ArchiveLimits {
            max_compression_ratio: 100,
            ..Default::default()
        };
        let err = unpack_bytes(&bomb_bytes, Some(fmt), &bomb_limits).unwrap_err();
        assert_eq!(
            err.code(),
            ArchiveErrorCode::ZipBombDetected,
            "bomb not detected for {fmt}: {err}"
        );

        let bomb_file = tmp.path().join(format!("bomb_{fmt}.bin"));
        fs::write(&bomb_file, &bomb_bytes).unwrap();
        let extract_err = extract_file(
            &bomb_file,
            &tmp.path().join(format!("bomb_out_{fmt}")),
            &ExtractOptions {
                format: Some(fmt),
                limits: bomb_limits.clone(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(extract_err.code(), ArchiveErrorCode::ZipBombDetected);
    }

    // 3. Split-entry ZIP bomb (4 x 512 KiB zeros = 2 MiB total) also caught!
    let half_meg = vec![0u8; 512 * 1024];
    let split_zip = pack_bytes(
        &[
            PackEntry::file("p1.bin", half_meg.clone()),
            PackEntry::file("p2.bin", half_meg.clone()),
            PackEntry::file("p3.bin", half_meg.clone()),
            PackEntry::file("p4.bin", half_meg),
        ],
        ArchiveFormat::Zip,
        Some(9),
    )
    .unwrap();
    let split_err = unpack_bytes(
        &split_zip,
        Some(ArchiveFormat::Zip),
        &ArchiveLimits {
            max_compression_ratio: 100,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(split_err.code(), ArchiveErrorCode::ZipBombDetected);
}

#[test]
fn corrupted_tar_checksum_and_zip_crc_rejected() {
    let mut tar_bytes = pack_bytes(
        &[PackEntry::file("a.txt", b"hello".to_vec())],
        ArchiveFormat::Tar,
        None,
    )
    .unwrap();
    tar_bytes[148] ^= 0x01;
    let err = unpack_bytes(
        &tar_bytes,
        Some(ArchiveFormat::Tar),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::InvalidArchive);

    let mut zip_bytes = pack_bytes(
        &[PackEntry::file("a.txt", b"hello".to_vec())],
        ArchiveFormat::Zip,
        Some(0),
    )
    .unwrap();
    // Corrupt one byte of Stored payload
    let payload_pos = zip_bytes.iter().position(|&b| b == b'h').unwrap();
    zip_bytes[payload_pos] ^= 0xff;
    let zip_err = unpack_bytes(
        &zip_bytes,
        Some(ArchiveFormat::Zip),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(zip_err.code(), ArchiveErrorCode::InvalidArchive);
}

#[test]
fn error_messages_never_echo_host_paths() {
    let tmp = tempdir().unwrap();
    let secret_dir_name = "super_secret_host_marker_xyz";
    let missing_archive = tmp.path().join(secret_dir_name).join("missing.tar.gz");
    let err = list_file(&missing_archive, None, &ArchiveLimits::default()).unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::Io);
    let msg = err.to_string();
    assert!(
        !msg.contains(secret_dir_name),
        "error echoed host path: {msg}"
    );
}

#[test]
fn security_hardening_ads_case_dup_limits_trailing_slash_and_gzip_header() {
    use vaeljs_std::archive::{HARD_MAX_COMPRESSION_RATIO, HARD_MAX_DEPTH, HARD_MAX_PATH_LEN};

    // 1. ARCHIVE-19: `:` is a POSIX filename byte; only Windows rejects
    // colon/ADS segments. Reserved device names stay rejected everywhere.
    #[cfg(windows)]
    for bad in ["CON:stream", "notes.txt:hidden:$DATA", "dir/sub:ads"] {
        let err = pack_bytes(
            &[PackEntry::file(bad, b"x".to_vec())],
            ArchiveFormat::Tar,
            None,
        )
        .unwrap_err();
        assert_eq!(err.code(), ArchiveErrorCode::UnsafePath, "for {bad}");
    }
    #[cfg(not(windows))]
    {
        let ok = pack_bytes(
            &[PackEntry::file("logs/12:30.log", b"x".to_vec())],
            ArchiveFormat::Tar,
            None,
        )
        .unwrap();
        assert!(!ok.is_empty());
        for bad in ["CON", "NUL.txt", "aux .c", "CONIN$", "NUL .txt"] {
            let err = pack_bytes(
                &[PackEntry::file(bad, b"x".to_vec())],
                ArchiveFormat::Tar,
                None,
            )
            .unwrap_err();
            assert_eq!(err.code(), ArchiveErrorCode::UnsafePath, "for {bad}");
        }
    }

    // 2. ARCHIVE-18: case-distinct entries are valid on case-sensitive
    // targets; case-folded duplicates only collide on Windows/macOS.
    for fmt in [ArchiveFormat::Tar, ArchiveFormat::Zip] {
        let packed = pack_bytes(
            &[
                PackEntry::file("foo.txt", b"a".to_vec()),
                PackEntry::file("FOO.TXT", b"b".to_vec()),
            ],
            fmt,
            None,
        );
        if cfg!(any(windows, target_os = "macos")) {
            assert_eq!(packed.unwrap_err().code(), ArchiveErrorCode::DuplicateEntry);
        } else {
            assert!(packed.is_ok(), "case-distinct POSIX entries must pack");
        }
    }

    // 3. Hard ArchiveLimits ceilings enforced
    assert_eq!(
        ArchiveLimits {
            max_path_len: HARD_MAX_PATH_LEN + 1,
            ..Default::default()
        }
        .validate()
        .unwrap_err()
        .code(),
        ArchiveErrorCode::LimitExceeded
    );
    assert_eq!(
        ArchiveLimits {
            max_depth: HARD_MAX_DEPTH + 1,
            ..Default::default()
        }
        .validate()
        .unwrap_err()
        .code(),
        ArchiveErrorCode::LimitExceeded
    );
    assert_eq!(
        ArchiveLimits {
            max_compression_ratio: HARD_MAX_COMPRESSION_RATIO + 1,
            ..Default::default()
        }
        .validate()
        .unwrap_err()
        .code(),
        ArchiveErrorCode::LimitExceeded
    );

    // 4. Trailing slash on directory archivePath works without //
    let tmp = tempdir().unwrap();
    let src_dir = tmp.path().join("src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("hello.txt"), b"hi").unwrap();
    let arch = tmp.path().join("pkg.tar");
    create_file(
        &arch,
        &[CreateSource {
            source_path: src_dir,
            archive_path: Some("pkg/".to_owned()),
        }],
        &CreateOptions {
            format: Some(ArchiveFormat::Tar),
            ..Default::default()
        },
    )
    .unwrap();
    let listed = list_file(&arch, None, &ArchiveLimits::default()).unwrap();
    assert!(
        listed
            .iter()
            .any(|e| e.path == "pkg" && e.kind == ArchiveEntryKind::Directory)
    );
    assert!(listed.iter().any(|e| e.path == "pkg/hello.txt"));

    // 5. Unterminated > 64 KiB gzip FNAME header rejected cleanly without OOM
    let mut bad_gz = vec![0x1f, 0x8b, 0x08, 0x08, 0, 0, 0, 0, 0, 3];
    bad_gz.resize(10 + 70 * 1024, b'A');
    let gz_err = unpack_bytes(
        &bad_gz,
        Some(ArchiveFormat::TarGz),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    // ARCHIVE-23: a gzip header over the 64 KiB cap is a limit, not a format error.
    assert_eq!(gz_err.code(), ArchiveErrorCode::LimitExceeded);
}
